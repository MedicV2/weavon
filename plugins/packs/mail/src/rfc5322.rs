//! RFC 5322 messages with MIME parts, through
//! `weavon_archive::message`.

use weavon_archive::message::{AttachmentBodies, Message, MessageError, MessageLimits};
use weavon_core::byte_source::ByteSource;

use crate::model::{Attachment, Body, Mail, clean};
use crate::{MAX_ATTACHMENTS, MAX_MESSAGE_BYTES, MailError, date};

fn limits() -> MessageLimits {
    MessageLimits {
        max_input_bytes: MAX_MESSAGE_BYTES,
        max_headers: 4_096,
        max_header_bytes: 256 << 10,
        max_parts: MAX_ATTACHMENTS + 64,
        max_depth: 8,
        max_decoded_bytes: MAX_MESSAGE_BYTES,
        max_part_bytes: MAX_MESSAGE_BYTES,
    }
}

fn message_error(error: MessageError) -> MailError {
    match error {
        MessageError::Io { .. } => MailError::Input,
        _ => MailError::Limit,
    }
}

/// A header field name is printable ASCII other than the colon, as RFC 5322
/// section 2.2 defines. Spaces and tabs can come before the colon, by the
/// obsolete syntax of section 4.5.
pub(crate) fn starts_with_header_field(head: &[u8]) -> bool {
    let name_len = head
        .iter()
        .take_while(|&&byte| byte.is_ascii_graphic() && byte != b':')
        .count();
    let mut after_name = head
        .iter()
        .skip(name_len)
        .skip_while(|&&byte| matches!(byte, b' ' | b'\t'));
    name_len > 0 && after_name.next() == Some(&b':')
}

pub(crate) fn read(source: &dyn ByteSource) -> Result<Mail, MailError> {
    if source.len() > MAX_MESSAGE_BYTES as u64 {
        return Err(MailError::Limit);
    }
    let message = Message::parse_source_with(source, limits(), AttachmentBodies::Skip)
        .map_err(message_error)?;
    mail(&message)
}

pub(crate) fn parse(bytes: &[u8]) -> Result<Mail, MailError> {
    let message =
        Message::parse_with(bytes, limits(), AttachmentBodies::Skip).map_err(message_error)?;
    mail(&message)
}

fn mail(message: &Message) -> Result<Mail, MailError> {
    let date = message.date().and_then(clean);
    let body = match (message.text_body(), message.html_body()) {
        (Some(part), _) => Body::Text(part.text()),
        (None, Some(part)) => Body::Html(part.text()),
        (None, None) => Body::Empty,
    };
    let mut mail = Mail {
        subject: message.subject().and_then(clean),
        from: message.from().and_then(clean),
        to: message.to().and_then(clean),
        cc: message.cc().and_then(clean),
        date: date.map(|text| date::from_rfc5322(&text).unwrap_or(text)),
        message_id: message.message_id().and_then(clean),
        body,
        attachments: Vec::new(),
    };
    for part in message.parts().iter().filter(|part| part.is_attachment()) {
        let content_type = &part.content_type;
        mail.add_attachment(Attachment {
            name: part
                .filename
                .as_deref()
                .and_then(clean)
                .unwrap_or_else(|| "(no name)".to_owned()),
            media_type: Some(format!(
                "{}/{}",
                content_type.media_type, content_type.subtype
            )),
            size: Some(part.body_len as u64),
        })?;
    }
    Ok(mail)
}
