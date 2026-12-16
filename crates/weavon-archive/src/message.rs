//! Bounded parser of Internet messages (RFC 5322) with MIME bodies
//! (RFC 2045, RFC 2046), for `.eml` files, Maildir items, and messages in
//! messages.
//!
//! [`Message::parse`] splits each header section, decodes RFC 2047 encoded
//! words and RFC 2231 parameters, walks the multipart tree without
//! recursion, and decodes the base64 and quoted-printable bodies.
//! [`Message::parse_with`] can skip the bodies of the attachments and keep
//! only their decoded lengths. The parse is lenient. A fault in the input
//! gives a [`MessageWarning`] and keeps the bytes of the part. Only a limit
//! of [`MessageLimits`] or a failed read gives a [`MessageError`].
//!
//! Each part has a path. The top part is `1`, and child `N` of the part
//! with path `P` is `P.N`. The message in a `message/rfc822` part with path
//! `P` has the top part `P.1`.

use weavon_core::Limits;
use weavon_core::byte_source::ByteSource;

mod charset;
mod encoded_word;
mod error;
mod headers;
mod multipart;
mod params;
mod parse;
mod transfer;
mod word_scan;

pub use error::{MessageError, MessageWarning};
pub use headers::Header;
pub use params::{ContentType, Disposition};
pub use transfer::TransferEncoding;

const MAX_DEPTH_CAP: usize = 16;

/// What a parse keeps of the body of each attachment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AttachmentBodies {
    /// Keep the decoded body in [`Part::body`].
    #[default]
    Keep,
    /// Decode the body without keeping it. [`Part::body`] stays empty, and
    /// [`Part::body_len`], the limits and the warnings are the same as with
    /// [`AttachmentBodies::Keep`]. A `message/rfc822` attachment keeps its
    /// body, because the parse reads its message.
    Skip,
}

/// Resource bounds of one parse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MessageLimits {
    /// The largest input, in bytes.
    pub max_input_bytes: usize,
    /// The largest number of header fields, in all parts together.
    pub max_headers: usize,
    /// The largest header section of one part, in bytes.
    pub max_header_bytes: usize,
    /// The largest number of parts, in all nested messages together.
    pub max_parts: usize,
    /// The deepest nesting of multiparts and encapsulated messages. The top
    /// part has depth 0.
    pub max_depth: usize,
    /// The largest sum of the decoded bodies, in bytes.
    pub max_decoded_bytes: usize,
    /// The largest decoded body of one part, in bytes.
    pub max_part_bytes: usize,
}

impl MessageLimits {
    /// Derives the bounds from [`weavon_core::Limits`]. The depth is at
    /// most 16, and the header limits are fixed.
    pub fn from_limits(limits: &Limits) -> Self {
        let size = |bytes: u64| usize::try_from(bytes).unwrap_or(usize::MAX);
        MessageLimits {
            max_input_bytes: size(limits.max_input_size),
            max_headers: 1 << 16,
            max_header_bytes: 256 << 10,
            max_parts: limits.max_archive_entries,
            max_depth: limits.max_nesting_depth.min(MAX_DEPTH_CAP),
            max_decoded_bytes: size(limits.max_archive_size),
            max_part_bytes: size(limits.max_resource_size.min(limits.max_archive_size)),
        }
    }
}

impl Default for MessageLimits {
    fn default() -> Self {
        Self::from_limits(&Limits::default())
    }
}

/// One MIME part.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Part {
    /// The path of the part, for example `1.2`.
    pub path: String,
    /// The header fields of the part.
    pub headers: Vec<Header>,
    /// The `Content-Type`. A part without a valid one has `text/plain`, or
    /// `message/rfc822` in a `multipart/digest`.
    pub content_type: ContentType,
    /// The `charset` parameter of the `Content-Type`.
    pub charset: Option<String>,
    /// The type of the `Content-Disposition`.
    pub disposition: Option<Disposition>,
    /// The `filename` of the `Content-Disposition`, or else the `name` of the
    /// `Content-Type`.
    pub filename: Option<String>,
    /// The `Content-ID` without its angle brackets.
    pub content_id: Option<String>,
    /// The `Content-Transfer-Encoding`.
    pub transfer_encoding: TransferEncoding,
    /// The decoded body. It is empty for a multipart, whose children are
    /// the next parts, and for an attachment that the parse skipped with
    /// [`AttachmentBodies::Skip`]. A `message/rfc822` part keeps the decoded
    /// bytes of its message.
    pub body: Vec<u8>,
    /// The length of the decoded body in bytes. When the parse skips the
    /// body, `body_len` keeps the length that [`Part::body`] has without
    /// the skip.
    pub body_len: usize,
    /// The message of a `message/rfc822` part.
    pub nested_message: Option<Box<Message>>,
}

impl Part {
    /// Returns the first header field named `name`, which matches without
    /// case.
    pub fn header(&self, name: &str) -> Option<&Header> {
        headers::find(&self.headers, name)
    }

    /// Returns the body as text in the character set of the part. A part
    /// without a `charset` is US-ASCII, which decodes as UTF-8.
    pub fn text(&self) -> String {
        charset::decode(self.charset.as_deref().unwrap_or("us-ascii"), &self.body)
    }

    /// Returns `true` when the disposition is `attachment`, or when the part
    /// has a file name and no `inline` disposition.
    pub fn is_attachment(&self) -> bool {
        match self.disposition {
            Some(Disposition::Attachment) => true,
            Some(Disposition::Inline) => false,
            _ => self.filename.is_some(),
        }
    }

    fn is_text_body(&self, subtype: &str) -> bool {
        self.content_type.is("text", subtype) && !self.is_attachment()
    }
}

/// A parsed message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    parts: Vec<Part>,
    warnings: Vec<MessageWarning>,
}

impl Message {
    /// Parses the message in `bytes`. Line breaks can be CR LF or LF.
    ///
    /// # Errors
    ///
    /// The input or a part passes a limit of `limits`.
    pub fn parse(bytes: &[u8], limits: MessageLimits) -> Result<Message, MessageError> {
        Message::parse_with(bytes, limits, AttachmentBodies::Keep)
    }

    /// Parses the message in `bytes` as [`Message::parse`] does, and keeps
    /// the body of each attachment as `bodies` says.
    ///
    /// # Errors
    ///
    /// The errors of [`Message::parse`].
    pub fn parse_with(
        bytes: &[u8],
        limits: MessageLimits,
        bodies: AttachmentBodies,
    ) -> Result<Message, MessageError> {
        if bytes.len() > limits.max_input_bytes {
            return Err(MessageError::InputTooLarge {
                size: bytes.len() as u64,
                limit: limits.max_input_bytes,
            });
        }
        parse::parse(bytes, &limits, bodies)
    }

    /// Reads the message from `source` and parses it.
    ///
    /// # Errors
    ///
    /// The source is larger than `max_input_bytes`, the read fails, or a
    /// part passes a limit.
    pub fn parse_source(
        source: &dyn ByteSource,
        limits: MessageLimits,
    ) -> Result<Message, MessageError> {
        Message::parse_source_with(source, limits, AttachmentBodies::Keep)
    }

    /// Reads the message from `source` and parses it as
    /// [`Message::parse_with`] does.
    ///
    /// # Errors
    ///
    /// The errors of [`Message::parse_source`].
    pub fn parse_source_with(
        source: &dyn ByteSource,
        limits: MessageLimits,
        bodies: AttachmentBodies,
    ) -> Result<Message, MessageError> {
        let size = source.len();
        let len = usize::try_from(size)
            .ok()
            .filter(|&len| len <= limits.max_input_bytes)
            .ok_or(MessageError::InputTooLarge {
                size,
                limit: limits.max_input_bytes,
            })?;
        let mut bytes = vec![0; len];
        source
            .read_exact_at(0, &mut bytes)
            .map_err(|error| MessageError::Io {
                detail: error.to_string(),
            })?;
        Message::parse_with(&bytes, limits, bodies)
    }

    /// Returns the top part. Its header fields are the header fields of the
    /// message.
    pub fn root(&self) -> &Part {
        &self.parts[0]
    }

    /// Returns each part of the message in depth-first order, the top part
    /// first. The parts of a nested message are in its
    /// [`Part::nested_message`].
    pub fn parts(&self) -> &[Part] {
        &self.parts
    }

    /// Returns the header fields of the message.
    pub fn headers(&self) -> &[Header] {
        &self.root().headers
    }

    /// Returns the first header field named `name`, which matches without
    /// case.
    pub fn header(&self, name: &str) -> Option<&Header> {
        self.root().header(name)
    }

    fn decoded(&self, name: &str) -> Option<&str> {
        self.header(name)
            .map(|header| header.decoded_value.as_str())
    }

    /// Returns the decoded `Subject`.
    pub fn subject(&self) -> Option<&str> {
        self.decoded("Subject")
    }

    /// Returns the decoded `From`.
    pub fn from(&self) -> Option<&str> {
        self.decoded("From")
    }

    /// Returns the decoded `To`.
    pub fn to(&self) -> Option<&str> {
        self.decoded("To")
    }

    /// Returns the decoded `Cc`.
    pub fn cc(&self) -> Option<&str> {
        self.decoded("Cc")
    }

    /// Returns the `Date`.
    pub fn date(&self) -> Option<&str> {
        self.decoded("Date")
    }

    /// Returns the `Message-ID`.
    pub fn message_id(&self) -> Option<&str> {
        self.decoded("Message-ID")
    }

    /// Returns the `In-Reply-To`.
    pub fn in_reply_to(&self) -> Option<&str> {
        self.decoded("In-Reply-To")
    }

    /// Returns the `Content-Type` of the top part.
    pub fn content_type(&self) -> &ContentType {
        &self.root().content_type
    }

    /// Returns the first `text/plain` part that is not an attachment.
    pub fn text_body(&self) -> Option<&Part> {
        self.parts.iter().find(|part| part.is_text_body("plain"))
    }

    /// Returns the first `text/html` part that is not an attachment.
    pub fn html_body(&self) -> Option<&Part> {
        self.parts.iter().find(|part| part.is_text_body("html"))
    }

    /// Returns each part after the top part that is an attachment, by
    /// [`Part::is_attachment`].
    pub fn attachments(&self) -> impl Iterator<Item = &Part> {
        self.parts
            .iter()
            .skip(1)
            .filter(|part| part.is_attachment())
    }

    /// Returns the faults that the parser worked around in the parts of
    /// this message. A nested message has its own warnings.
    pub fn warnings(&self) -> &[MessageWarning] {
        &self.warnings
    }
}

#[cfg(test)]
mod tests;
