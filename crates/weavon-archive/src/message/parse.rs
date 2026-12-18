use std::borrow::Cow;
use std::ops::Range;

use super::headers::{self, Header};
use super::params::{self, ContentType};
use super::transfer::{self, Decoded, TransferEncoding};
use super::{
    AttachmentBodies, Message, MessageError, MessageLimits, MessageWarning, Part, charset,
    multipart,
};

struct Pending {
    range: Range<usize>,
    path: String,
    depth: usize,
    in_digest: bool,
}

struct Frame<'a> {
    source: Cow<'a, [u8]>,
    message: Message,
    pending: Vec<Pending>,
    part_in_parent: usize,
}

impl<'a> Frame<'a> {
    fn new(source: Cow<'a, [u8]>, path: String, depth: usize, part_in_parent: usize) -> Self {
        let range = 0..source.len();
        Frame {
            source,
            message: Message {
                parts: Vec::new(),
                warnings: Vec::new(),
            },
            pending: vec![Pending {
                range,
                path,
                depth,
                in_digest: false,
            }],
            part_in_parent,
        }
    }
}

enum Next {
    Leaf,
    Children(Vec<Pending>),
    Nested(Vec<u8>),
}

struct Budget<'l> {
    limits: &'l MessageLimits,
    parts: usize,
    headers: usize,
    decoded: usize,
}

impl Budget<'_> {
    fn reserve_parts(&mut self, count: usize) -> Result<(), MessageError> {
        if count > self.limits.max_parts - self.parts {
            return Err(MessageError::TooManyParts {
                limit: self.limits.max_parts,
            });
        }
        self.parts += count;
        Ok(())
    }
}

pub(super) fn parse(
    input: &[u8],
    limits: &MessageLimits,
    bodies: AttachmentBodies,
) -> Result<Message, MessageError> {
    let mut budget = Budget {
        limits,
        parts: 0,
        headers: 0,
        decoded: 0,
    };
    budget.reserve_parts(1)?;
    let mut current = Frame::new(Cow::Borrowed(input), "1".to_owned(), 0, 0);
    let mut parents: Vec<Frame<'_>> = Vec::new();
    loop {
        let Some(pending) = current.pending.pop() else {
            let Some(mut parent) = parents.pop() else {
                return Ok(current.message);
            };
            let part = &mut parent.message.parts[current.part_in_parent];
            part.body = current.source.into_owned();
            part.nested_message = Some(Box::new(current.message));
            current = parent;
            continue;
        };
        let (part, next) = read_part(
            &current.source,
            &pending,
            bodies,
            &mut budget,
            &mut current.message.warnings,
        )?;
        current.message.parts.push(part);
        match next {
            Next::Leaf => {}
            Next::Children(children) => current.pending.extend(children.into_iter().rev()),
            Next::Nested(bytes) => {
                let part_in_parent = current.message.parts.len() - 1;
                let path = weavon_ast::join_text!(pending.path, ".1");
                let child = Frame::new(Cow::Owned(bytes), path, pending.depth + 1, part_in_parent);
                parents.push(std::mem::replace(&mut current, child));
            }
        }
    }
}

fn read_part(
    source: &[u8],
    pending: &Pending,
    bodies: AttachmentBodies,
    budget: &mut Budget<'_>,
    warnings: &mut Vec<MessageWarning>,
) -> Result<(Part, Next), MessageError> {
    let limits = budget.limits;
    let path = &pending.path;
    let bytes = &source[pending.range.clone()];
    let section = headers::split(bytes, limits, limits.max_headers - budget.headers, path)?;
    budget.headers += section.headers.len();
    if section.malformed {
        warnings.push(MessageWarning::MalformedHeader { path: path.clone() });
    }
    let body = &bytes[section.body_start..];
    let mut part = part_from_headers(section.headers, section.unknown_charsets, pending, warnings);
    let is_multipart = part.content_type.media_type == "multipart";
    let room = limits.max_parts - budget.parts;
    let split = is_multipart
        .then(|| part.content_type.param("boundary"))
        .flatten()
        .filter(|boundary| !boundary.is_empty())
        .and_then(|boundary| multipart::split(body, boundary.as_bytes(), room));
    if let Some(split) = split {
        if pending.depth >= limits.max_depth {
            return Err(too_deep(path, limits));
        }
        budget.reserve_parts(split.parts.len())?;
        if !split.closed {
            warnings.push(MessageWarning::MissingCloseDelimiter { path: path.clone() });
        }
        let offset = pending.range.start + section.body_start;
        let in_digest = part.content_type.subtype == "digest";
        let children = split
            .parts
            .into_iter()
            .enumerate()
            .map(|(index, range)| Pending {
                range: range.start + offset..range.end + offset,
                path: format!("{path}.{}", index + 1),
                depth: pending.depth + 1,
                in_digest,
            })
            .collect();
        return Ok((part, Next::Children(children)));
    }
    if is_multipart {
        warnings.push(MessageWarning::MissingBoundary { path: path.clone() });
    }
    let is_message = part.content_type.is("message", "rfc822");
    if is_message {
        if pending.depth >= limits.max_depth {
            return Err(too_deep(path, limits));
        }
        budget.reserve_parts(1)?;
    }
    let body_mode = if is_message || !part.is_attachment() {
        AttachmentBodies::Keep
    } else {
        bodies
    };
    let decoded = decode(
        body,
        &part.transfer_encoding,
        body_mode,
        path,
        budget,
        warnings,
    )?;
    part.body_len = decoded.len;
    if is_message {
        return Ok((part, Next::Nested(decoded.bytes)));
    }
    part.body = decoded.bytes;
    Ok((part, Next::Leaf))
}

fn part_from_headers(
    headers: Vec<Header>,
    mut unknown_charsets: Vec<String>,
    pending: &Pending,
    warnings: &mut Vec<MessageWarning>,
) -> Part {
    let value = |name: &str| {
        headers::find(&headers, name).map(|header| params::strip_comments(&header.raw_value))
    };
    let content_type = value("Content-Type")
        .and_then(|text| ContentType::parse(&text, &mut unknown_charsets))
        .unwrap_or_else(|| {
            if pending.in_digest {
                ContentType::new("message", "rfc822")
            } else {
                ContentType::new("text", "plain")
            }
        });
    let (disposition, disposition_name) = value("Content-Disposition")
        .map(|text| params::disposition(&text, &mut unknown_charsets))
        .map_or((None, None), |(kind, name)| (Some(kind), name));
    let filename = disposition_name.or_else(|| content_type.param("name").map(str::to_owned));
    let content_id = value("Content-ID").map(|id| {
        let id = id.trim();
        id.strip_prefix('<')
            .and_then(|id| id.strip_suffix('>'))
            .unwrap_or(id)
            .to_owned()
    });
    let transfer_encoding = TransferEncoding::parse(value("Content-Transfer-Encoding").as_deref());
    let charset = content_type.param("charset").map(str::to_owned);
    if let Some(label) = charset.as_deref().filter(|label| !charset::is_known(label)) {
        unknown_charsets.push(label.to_owned());
    }
    warnings.extend(
        unknown_charsets
            .into_iter()
            .map(|label| MessageWarning::UnknownCharset {
                path: pending.path.clone(),
                charset: label,
            }),
    );
    Part {
        path: pending.path.clone(),
        headers,
        content_type,
        charset,
        disposition,
        filename,
        content_id,
        transfer_encoding,
        body: Vec::new(),
        body_len: 0,
        nested_message: None,
    }
}

fn too_deep(path: &str, limits: &MessageLimits) -> MessageError {
    MessageError::TooDeep {
        path: path.to_owned(),
        limit: limits.max_depth,
    }
}

fn decode(
    body: &[u8],
    encoding: &TransferEncoding,
    body_mode: AttachmentBodies,
    path: &str,
    budget: &mut Budget<'_>,
    warnings: &mut Vec<MessageWarning>,
) -> Result<Decoded, MessageError> {
    let limits = budget.limits;
    let remaining = limits.max_decoded_bytes.saturating_sub(budget.decoded);
    let cap = limits.max_part_bytes.min(remaining);
    let decoded = transfer::decode(encoding, body, cap, body_mode).map_err(|_| {
        if remaining < limits.max_part_bytes {
            MessageError::TotalTooLarge {
                limit: limits.max_decoded_bytes,
            }
        } else {
            MessageError::PartTooLarge {
                path: path.to_owned(),
                limit: limits.max_part_bytes,
            }
        }
    })?;
    budget.decoded += decoded.len;
    if decoded.malformed {
        let path = path.to_owned();
        warnings.push(match encoding {
            TransferEncoding::Base64 => MessageWarning::MalformedBase64 { path },
            _ => MessageWarning::MalformedQuotedPrintable { path },
        });
    }
    Ok(decoded)
}
