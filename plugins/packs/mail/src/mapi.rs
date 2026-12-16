//! MAPI properties (MS-OXPROPS), the data model of both `.msg` and TNEF.
//! Each reader gives the properties of one object through [`Properties`],
//! and the functions here make the message fields from them.

use crate::model::{Body, Mail, RecipientKind, Recipients, clean, mailbox};
use crate::{MailError, date, strings};

/// The property types of MS-OXCDATA that the readers use.
pub(crate) mod kind {
    pub(crate) const INT16: u16 = 0x0002;
    pub(crate) const LONG: u16 = 0x0003;
    pub(crate) const FLOAT: u16 = 0x0004;
    pub(crate) const DOUBLE: u16 = 0x0005;
    pub(crate) const CURRENCY: u16 = 0x0006;
    pub(crate) const APP_TIME: u16 = 0x0007;
    pub(crate) const ERROR: u16 = 0x000A;
    pub(crate) const BOOLEAN: u16 = 0x000B;
    pub(crate) const OBJECT: u16 = 0x000D;
    pub(crate) const INT64: u16 = 0x0014;
    pub(crate) const STRING8: u16 = 0x001E;
    pub(crate) const UNICODE: u16 = 0x001F;
    pub(crate) const SYSTIME: u16 = 0x0040;
    pub(crate) const GUID: u16 = 0x0048;
    pub(crate) const BINARY: u16 = 0x0102;
}

/// The property IDs of MS-OXPROPS that the readers use.
pub(crate) mod id {
    pub(crate) const SUBJECT: u16 = 0x0037;
    pub(crate) const CLIENT_SUBMIT_TIME: u16 = 0x0039;
    pub(crate) const SENT_REPRESENTING_NAME: u16 = 0x0042;
    pub(crate) const SENT_REPRESENTING_EMAIL: u16 = 0x0065;
    pub(crate) const RECIPIENT_TYPE: u16 = 0x0C15;
    pub(crate) const SENDER_NAME: u16 = 0x0C1A;
    pub(crate) const SENDER_EMAIL: u16 = 0x0C1F;
    pub(crate) const DISPLAY_CC: u16 = 0x0E03;
    pub(crate) const DISPLAY_TO: u16 = 0x0E04;
    pub(crate) const DELIVERY_TIME: u16 = 0x0E06;
    pub(crate) const BODY: u16 = 0x1000;
    pub(crate) const HTML: u16 = 0x1013;
    pub(crate) const INTERNET_MESSAGE_ID: u16 = 0x1035;
    pub(crate) const DISPLAY_NAME: u16 = 0x3001;
    pub(crate) const EMAIL_ADDRESS: u16 = 0x3003;
    pub(crate) const ATTACH_DATA: u16 = 0x3701;
    pub(crate) const ATTACH_FILENAME: u16 = 0x3704;
    pub(crate) const ATTACH_LONG_FILENAME: u16 = 0x3707;
    pub(crate) const ATTACH_MIME_TAG: u16 = 0x370E;
    pub(crate) const SMTP_ADDRESS: u16 = 0x39FE;
    pub(crate) const INTERNET_CODEPAGE: u16 = 0x3FDE;
    pub(crate) const MESSAGE_CODEPAGE: u16 = 0x3FFD;
    pub(crate) const SENDER_SMTP: u16 = 0x5D01;
    pub(crate) const SENT_REPRESENTING_SMTP: u16 = 0x5D02;
}

pub(crate) trait Properties {
    fn string(&self, id: u16) -> Result<Option<String>, MailError>;
    fn binary(&self, id: u16) -> Result<Option<Vec<u8>>, MailError>;
    fn long(&self, id: u16) -> Option<u32>;
    /// Returns the time property `id`, in 100-nanosecond ticks since 1601.
    fn time(&self, id: u16) -> Option<u64>;

    fn first_string(&self, ids: &[u16]) -> Result<Option<String>, MailError> {
        for &id in ids {
            if let Some(text) = self.string(id)? {
                return Ok(Some(text));
            }
        }
        Ok(None)
    }
}

pub(crate) fn codepage(message: &dyn Properties) -> Option<u32> {
    message
        .long(id::INTERNET_CODEPAGE)
        .or_else(|| message.long(id::MESSAGE_CODEPAGE))
}

pub(crate) fn message(
    message: &dyn Properties,
    recipients: &Recipients,
) -> Result<Mail, MailError> {
    let sender_name = message.first_string(&[id::SENDER_NAME, id::SENT_REPRESENTING_NAME])?;
    let sender_address = message.first_string(&[
        id::SENDER_SMTP,
        id::SENDER_EMAIL,
        id::SENT_REPRESENTING_SMTP,
        id::SENT_REPRESENTING_EMAIL,
    ])?;
    let to = match recipients.list(RecipientKind::To) {
        Some(list) => Some(list),
        None => message.string(id::DISPLAY_TO)?,
    };
    let cc = match recipients.list(RecipientKind::Cc) {
        Some(list) => Some(list),
        None => message.string(id::DISPLAY_CC)?,
    };
    Ok(Mail {
        subject: message.string(id::SUBJECT)?,
        from: mailbox(sender_name, sender_address),
        to,
        cc,
        date: message
            .time(id::CLIENT_SUBMIT_TIME)
            .or_else(|| message.time(id::DELIVERY_TIME))
            .and_then(date::from_filetime),
        message_id: message.string(id::INTERNET_MESSAGE_ID)?,
        body: body(message)?,
        attachments: Vec::new(),
    })
}

/// The HTML body is binary in the code page of the message, or a string.
fn body(message: &dyn Properties) -> Result<Body, MailError> {
    if let Some(text) = message.string(id::BODY)? {
        return Ok(Body::Text(text));
    }
    let html = match message.binary(id::HTML)? {
        Some(bytes) => clean(strings::ansi(&bytes, codepage(message))),
        None => message.string(id::HTML)?,
    };
    Ok(html.map_or(Body::Empty, Body::Html))
}

pub(crate) fn recipient(
    recipient: &dyn Properties,
) -> Result<Option<(RecipientKind, String)>, MailError> {
    let kind = recipient
        .long(id::RECIPIENT_TYPE)
        .map_or(Some(RecipientKind::To), RecipientKind::from_mapi);
    let name = recipient.string(id::DISPLAY_NAME)?;
    let address = recipient.first_string(&[id::SMTP_ADDRESS, id::EMAIL_ADDRESS])?;
    Ok(kind.zip(mailbox(name, address)))
}

pub(crate) fn attachment_name(attachment: &dyn Properties) -> Result<Option<String>, MailError> {
    attachment.first_string(&[
        id::ATTACH_LONG_FILENAME,
        id::ATTACH_FILENAME,
        id::DISPLAY_NAME,
    ])
}
