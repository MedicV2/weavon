//! TNEF files such as `winmail.dat` (MS-OXTNEF).
//!
//! After the signature and a 2-byte key, the file is a list of attribute
//! records. Each record has a level (1 for the message, 2 for an
//! attachment), a 32-bit attribute ID, a 32-bit length, the value, and a
//! 16-bit checksum of the value. Each attachment starts with the attribute
//! `attAttachRendData` at level 2, so an attachment record before it is
//! malformed. The attributes `attMsgProps`, `attRecipTable` and
//! `attAttachment` hold MAPI properties, and those properties replace the
//! fields of the plain attributes.

use std::collections::BTreeMap;

use weavon_core::byte_source::{ByteSource, SliceSource};

use crate::mapi::{self, Properties, id, kind};
use crate::model::{Attachment, Body, Mail, Recipients, clean, mailbox};
use crate::source::Cursor;
use crate::{MAX_ATTACHMENTS, MAX_VALUE_BYTES, MailError, date, strings};

pub(crate) const SIGNATURE: [u8; 4] = 0x223E_9F78_u32.to_le_bytes();

const MAX_RECORDS: usize = 1 << 16;
const PIECE: usize = 4 << 10;
const MAX_PROPERTIES: u32 = 1 << 16;

#[derive(Debug, Clone, Copy)]
enum Level {
    Message,
    Attachment,
}

impl Level {
    fn parse(byte: u8) -> Option<Level> {
        match byte {
            1 => Some(Level::Message),
            2 => Some(Level::Attachment),
            _ => None,
        }
    }
}

/// The attribute IDs of MS-OXTNEF section 2.1.3.2 that the reader uses.
mod att {
    pub(super) const FROM: u32 = 0x0000_8000;
    pub(super) const SUBJECT: u32 = 0x0001_8004;
    pub(super) const DATE_SENT: u32 = 0x0003_8005;
    pub(super) const BODY: u32 = 0x0002_800C;
    pub(super) const MSG_PROPS: u32 = 0x0006_9003;
    pub(super) const RECIP_TABLE: u32 = 0x0006_9004;
    pub(super) const OEM_CODEPAGE: u32 = 0x0006_9007;
    pub(super) const ATTACH_DATA: u32 = 0x0006_800F;
    pub(super) const ATTACH_TITLE: u32 = 0x0001_8010;
    pub(super) const ATTACH_TRANSPORT_FILENAME: u32 = 0x0006_9001;
    pub(super) const ATTACH_REND_DATA: u32 = 0x0006_9002;
    pub(super) const ATTACHMENT: u32 = 0x0006_9005;
}

const ATTRIBUTES_READ: [u32; 11] = [
    att::FROM,
    att::SUBJECT,
    att::DATE_SENT,
    att::BODY,
    att::MSG_PROPS,
    att::RECIP_TABLE,
    att::OEM_CODEPAGE,
    att::ATTACH_TITLE,
    att::ATTACH_TRANSPORT_FILENAME,
    att::ATTACH_REND_DATA,
    att::ATTACHMENT,
];

pub(crate) fn read(source: &dyn ByteSource) -> Result<Mail, MailError> {
    let mut cursor = Cursor::new(source, 0, source.len());
    cursor.skip(SIGNATURE.len() as u64 + 2)?;
    let mut tnef = Tnef::default();
    let mut records = 0;
    while cursor.remaining() > 0 {
        records += 1;
        if records > MAX_RECORDS {
            return Err(MailError::Limit);
        }
        let level = Level::parse(cursor.u8()?).ok_or(MailError::Malformed)?;
        let attribute = cursor.u32()?;
        let len = u64::from(cursor.u32()?);
        if len + 2 > cursor.remaining() {
            return Err(MailError::Malformed);
        }
        let (sum, value) = if ATTRIBUTES_READ.contains(&attribute) {
            let value = cursor.bytes(len, MAX_VALUE_BYTES)?;
            (checksum(0, &value), Some(value))
        } else {
            (checksum_in_pieces(&mut cursor, len)?, None)
        };
        if sum != cursor.u16()? {
            return Err(MailError::Malformed);
        }
        match (level, value) {
            (Level::Message, Some(value)) => tnef.message_attribute(attribute, &value)?,
            (Level::Message, None) => {}
            (Level::Attachment, Some(value)) => tnef.attachment_attribute(attribute, &value)?,
            (Level::Attachment, None) => {
                let attachment = tnef.attachment()?;
                if attribute == att::ATTACH_DATA {
                    attachment.size = Some(len);
                }
            }
        }
    }
    tnef.finish()
}

fn checksum(sum: u16, bytes: &[u8]) -> u16 {
    bytes
        .iter()
        .fold(sum, |sum, &byte| sum.wrapping_add(u16::from(byte)))
}

fn checksum_in_pieces(cursor: &mut Cursor<'_>, len: u64) -> Result<u16, MailError> {
    let mut piece = [0; PIECE];
    let mut sum = 0;
    let mut left = len;
    while left > 0 {
        let take = usize::try_from(left).map_or(PIECE, |left| left.min(PIECE));
        let piece = piece.get_mut(..take).unwrap_or_default();
        cursor.fill(piece)?;
        sum = checksum(sum, piece);
        left -= take as u64;
    }
    Ok(sum)
}

#[derive(Default)]
struct Tnef {
    codepage: Option<u32>,
    subject: Option<String>,
    from: Option<String>,
    date: Option<String>,
    body: Option<String>,
    properties: PropertyMap,
    recipients: Recipients,
    attachments: Vec<Attachment>,
    current: Option<PendingAttachment>,
}

#[derive(Default)]
struct PendingAttachment {
    title: Option<String>,
    transport_name: Option<String>,
    properties: PropertyMap,
    size: Option<u64>,
}

impl Tnef {
    fn message_attribute(&mut self, attribute: u32, value: &[u8]) -> Result<(), MailError> {
        match attribute {
            att::OEM_CODEPAGE => {
                self.codepage = value.first_chunk().map(|&code| u32::from_le_bytes(code));
            }
            att::FROM => self.from = trp_mailbox(value, self.codepage),
            att::SUBJECT => self.subject = text(value, self.codepage),
            att::BODY => self.body = text(value, self.codepage),
            att::DATE_SENT => self.date = date_record(value),
            att::MSG_PROPS => {
                self.properties = PropertyMap::read(value, self.codepage)?;
            }
            att::RECIP_TABLE => self.recipient_table(value)?,
            _ => {}
        }
        Ok(())
    }

    fn attachment_attribute(&mut self, attribute: u32, value: &[u8]) -> Result<(), MailError> {
        if attribute == att::ATTACH_REND_DATA {
            self.finish_attachment()?;
            self.current = Some(PendingAttachment::default());
            return Ok(());
        }
        let codepage = self.codepage;
        let attachment = self.attachment()?;
        match attribute {
            att::ATTACH_TITLE => attachment.title = text(value, codepage),
            att::ATTACH_TRANSPORT_FILENAME => attachment.transport_name = text(value, codepage),
            att::ATTACHMENT => attachment.properties = PropertyMap::read(value, codepage)?,
            _ => {}
        }
        Ok(())
    }

    fn attachment(&mut self) -> Result<&mut PendingAttachment, MailError> {
        self.current.as_mut().ok_or(MailError::Malformed)
    }

    fn finish_attachment(&mut self) -> Result<(), MailError> {
        let Some(pending) = self.current.take() else {
            return Ok(());
        };
        if self.attachments.len() == MAX_ATTACHMENTS {
            return Err(MailError::Limit);
        }
        let properties = &pending.properties;
        let name = match (
            properties.string(id::ATTACH_LONG_FILENAME)?,
            pending.transport_name,
        ) {
            (Some(name), _) | (None, Some(name)) => Some(name),
            (None, None) => mapi::attachment_name(properties)?.or(pending.title),
        };
        self.attachments.push(Attachment {
            name: name.unwrap_or_else(|| "(no name)".to_owned()),
            media_type: properties.string(id::ATTACH_MIME_TAG)?,
            size: pending.size,
        });
        Ok(())
    }

    fn recipient_table(&mut self, value: &[u8]) -> Result<(), MailError> {
        let source = SliceSource(value);
        let mut cursor = Cursor::new(&source, 0, value.len() as u64);
        let rows = cursor.u32()?;
        if u64::from(rows) * 4 > cursor.remaining() {
            return Err(MailError::Malformed);
        }
        for _ in 0..rows {
            let row = PropertyMap::from_cursor(&mut cursor, self.codepage)?;
            if let Some((kind, mailbox)) = mapi::recipient(&row)? {
                self.recipients.push(kind, mailbox)?;
            }
        }
        Ok(())
    }

    fn finish(mut self) -> Result<Mail, MailError> {
        self.finish_attachment()?;
        let mail = mapi::message(&self.properties, &self.recipients)?;
        Ok(Mail {
            subject: mail.subject.or(self.subject),
            from: mail.from.or(self.from),
            date: mail.date.or(self.date),
            body: match (mail.body, self.body) {
                (Body::Empty, Some(text)) => Body::Text(text),
                (body, _) => body,
            },
            attachments: self.attachments,
            ..mail
        })
    }
}

fn text(value: &[u8], codepage: Option<u32>) -> Option<String> {
    clean(strings::ansi(value, codepage))
}

/// `attFrom` holds a TRP structure (MS-OXTNEF section 2.1.3.3.3). It starts
/// with the ID `0x0004`, the length of the structure, the length of the
/// name, and the length of the address, as 16-bit values. The name and the
/// address follow with NUL terminators. The address has a type prefix such
/// as `SMTP:`.
fn trp_mailbox(value: &[u8], codepage: Option<u32>) -> Option<String> {
    let field = |at: usize| {
        let bytes = value.get(at..)?.first_chunk()?;
        Some(usize::from(u16::from_le_bytes(*bytes)))
    };
    let name_len = field(4)?;
    let address_len = field(6)?;
    let name = value.get(8..8 + name_len)?;
    let address = value.get(8 + name_len..8 + name_len + address_len)?;
    let address = strings::ansi(address, codepage);
    let address = address
        .split_once(':')
        .map_or(address.as_str(), |(_, address)| address);
    mailbox(clean(strings::ansi(name, codepage)), clean(address))
}

/// A DTR structure (MS-OXTNEF section 2.1.3.3.4) holds the year, month,
/// day, hour, minute, second and day of the week as 16-bit values.
fn date_record(value: &[u8]) -> Option<String> {
    let mut fields = [0u16; 6];
    for (field, &bytes) in fields.iter_mut().zip(value.get(..12)?.as_chunks().0) {
        *field = u16::from_le_bytes(bytes);
    }
    date::from_record(fields)
}

#[derive(Debug)]
enum Value {
    Long(u32),
    Time(u64),
    Text(String),
    Binary(Vec<u8>),
}

#[derive(Debug, Default)]
struct PropertyMap(BTreeMap<u16, Value>);

impl PropertyMap {
    fn read(value: &[u8], codepage: Option<u32>) -> Result<Self, MailError> {
        let source = SliceSource(value);
        let mut cursor = Cursor::new(&source, 0, value.len() as u64);
        PropertyMap::from_cursor(&mut cursor, codepage)
    }

    /// Reads a property count and the properties, as MS-OXTNEF section
    /// 2.1.3.4 defines.
    fn from_cursor(cursor: &mut Cursor<'_>, codepage: Option<u32>) -> Result<Self, MailError> {
        let count = cursor.u32()?;
        if count > MAX_PROPERTIES || u64::from(count) * 4 > cursor.remaining() {
            return Err(MailError::Malformed);
        }
        let mut map = PropertyMap::default();
        for _ in 0..count {
            let property_kind = cursor.u16()?;
            let property_id = cursor.u16()?;
            if property_id >= 0x8000 {
                skip_name(cursor)?;
            }
            if let Some(value) = read_value(cursor, property_kind, codepage)? {
                map.0.insert(property_id, value);
            }
        }
        Ok(map)
    }
}

/// The name of a named property is a GUID, a kind, and a 32-bit ID or a
/// UTF-16 name with its length (MS-OXTNEF section 2.1.3.4).
fn skip_name(cursor: &mut Cursor<'_>) -> Result<(), MailError> {
    cursor.skip(16)?;
    match cursor.u32()? {
        0 => cursor.skip(4),
        1 => {
            let len = u64::from(cursor.u32()?);
            cursor.skip(len)?;
            cursor.skip_padding(len)
        }
        _ => Err(MailError::Malformed),
    }
}

fn fixed_size(property_kind: u16) -> Option<u64> {
    match property_kind {
        kind::INT16 | kind::BOOLEAN => Some(2),
        kind::LONG | kind::FLOAT | kind::ERROR => Some(4),
        kind::DOUBLE | kind::CURRENCY | kind::APP_TIME | kind::INT64 | kind::SYSTIME => Some(8),
        kind::GUID => Some(16),
        _ => None,
    }
}

fn read_value(
    cursor: &mut Cursor<'_>,
    property_kind: u16,
    codepage: Option<u32>,
) -> Result<Option<Value>, MailError> {
    const MULTIPLE: u16 = 0x1000;
    let base = property_kind & !MULTIPLE;
    if let Some(size) = fixed_size(base) {
        if property_kind & MULTIPLE != 0 {
            let count = u64::from(cursor.u32()?);
            let padded = size.next_multiple_of(4);
            cursor.skip(count.checked_mul(padded).ok_or(MailError::Malformed)?)?;
            return Ok(None);
        }
        let value = match base {
            kind::INT16 | kind::BOOLEAN => Some(Value::Long(u32::from(cursor.u16()?))),
            kind::LONG => Some(Value::Long(cursor.u32()?)),
            kind::SYSTIME => Some(Value::Time(cursor.u64()?)),
            _ => {
                cursor.skip(size)?;
                None
            }
        };
        cursor.skip_padding(size)?;
        return Ok(value);
    }
    if !matches!(
        base,
        kind::STRING8 | kind::UNICODE | kind::BINARY | kind::OBJECT
    ) {
        return Err(MailError::Malformed);
    }
    let count = cursor.u32()?;
    if u64::from(count) * 4 > cursor.remaining() {
        return Err(MailError::Malformed);
    }
    let mut first = None;
    for index in 0..count {
        let len = u64::from(cursor.u32()?);
        if index > 0 || property_kind & MULTIPLE != 0 || base == kind::OBJECT {
            cursor.skip(len)?;
        } else {
            let bytes = cursor.bytes(len, MAX_VALUE_BYTES)?;
            first = Some(match base {
                kind::UNICODE => Value::Text(strings::utf16(&bytes)),
                kind::STRING8 => Value::Text(strings::ansi(&bytes, codepage)),
                _ => Value::Binary(bytes),
            });
        }
        cursor.skip_padding(len)?;
    }
    Ok(first)
}

impl Properties for PropertyMap {
    fn string(&self, id: u16) -> Result<Option<String>, MailError> {
        Ok(match self.0.get(&id) {
            Some(Value::Text(text)) => clean(text),
            _ => None,
        })
    }

    fn binary(&self, id: u16) -> Result<Option<Vec<u8>>, MailError> {
        Ok(match self.0.get(&id) {
            Some(Value::Binary(bytes)) => Some(bytes.clone()),
            _ => None,
        })
    }

    fn long(&self, id: u16) -> Option<u32> {
        match self.0.get(&id) {
            Some(Value::Long(value)) => Some(*value),
            _ => None,
        }
    }

    fn time(&self, id: u16) -> Option<u64> {
        match self.0.get(&id) {
            Some(Value::Time(value)) => Some(*value),
            _ => None,
        }
    }
}
