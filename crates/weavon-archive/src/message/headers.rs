use super::{MessageError, MessageLimits, encoded_word, word_scan};

/// One header field (RFC 5322 section 2.2).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Header {
    /// The field name, as the message writes it.
    pub name: String,
    /// The field body after RFC 5322 unfolding, which removes each line
    /// break before white space. Leading and trailing white space is gone.
    /// Bytes that are not UTF-8 become U+FFFD.
    pub raw_value: String,
    /// The field body with each fold as one space and each RFC 2047 encoded
    /// word decoded. `Content-Type` and `Content-Disposition` keep their
    /// encoded words, because RFC 2047 section 5 does not allow them in
    /// parameters.
    pub decoded_value: String,
}

pub(super) struct Section {
    pub(super) headers: Vec<Header>,
    pub(super) body_start: usize,
    pub(super) malformed: bool,
    pub(super) unknown_charsets: Vec<String>,
}

pub(super) fn line_at(bytes: &[u8], start: usize) -> (&[u8], usize) {
    let rest = &bytes[start..];
    match word_scan::find(rest, b'\n') {
        Some(at) => {
            let line = &rest[..at];
            (line.strip_suffix(b"\r").unwrap_or(line), start + at + 1)
        }
        None => (rest.strip_suffix(b"\r").unwrap_or(rest), bytes.len()),
    }
}

fn is_wsp(byte: u8) -> bool {
    byte == b' ' || byte == b'\t'
}

pub(super) fn trim_wsp_end(bytes: &[u8]) -> &[u8] {
    let end = bytes
        .iter()
        .rposition(|&byte| !is_wsp(byte))
        .map_or(0, |at| at + 1);
    &bytes[..end]
}

/// White space before the colon is the obsolete syntax of RFC 5322
/// section 4.5.
fn field_colon(line: &[u8]) -> Option<usize> {
    let colon = line.iter().position(|&byte| byte == b':')?;
    let name = trim_wsp_end(&line[..colon]);
    let valid = !name.is_empty() && name.iter().all(|&byte| byte.is_ascii_graphic());
    valid.then_some(colon)
}

struct Field<'a> {
    colon: usize,
    first: &'a [u8],
    folds: Vec<&'a [u8]>,
}

pub(super) fn split(
    bytes: &[u8],
    limits: &MessageLimits,
    fields_left: usize,
    path: &str,
) -> Result<Section, MessageError> {
    let mut fields: Vec<Field<'_>> = Vec::new();
    let mut position = 0;
    let mut malformed = false;
    while position < bytes.len() {
        let (line, next) = line_at(bytes, position);
        if line.is_empty() {
            position = next;
            break;
        }
        let is_fold = line.first().copied().is_some_and(is_wsp) && !fields.is_empty();
        let colon = if is_fold { None } else { field_colon(line) };
        if !is_fold && colon.is_none() {
            malformed = true;
            break;
        }
        if next > limits.max_header_bytes {
            return Err(MessageError::HeaderTooLarge {
                path: path.to_owned(),
                limit: limits.max_header_bytes,
            });
        }
        if let Some(colon) = colon {
            if fields.len() == fields_left {
                return Err(MessageError::TooManyHeaders {
                    path: path.to_owned(),
                    limit: limits.max_headers,
                });
            }
            fields.push(Field {
                colon,
                first: line,
                folds: Vec::new(),
            });
        } else if let Some(field) = fields.last_mut() {
            field.folds.push(line);
        }
        position = next;
    }
    let mut unknown_charsets = Vec::new();
    let headers = fields
        .iter()
        .map(|field| header(field, &mut unknown_charsets))
        .collect();
    Ok(Section {
        headers,
        body_start: position,
        malformed,
        unknown_charsets,
    })
}

fn header(field: &Field<'_>, unknown_charsets: &mut Vec<String>) -> Header {
    let Field {
        colon,
        first,
        folds,
    } = field;
    let name = String::from_utf8_lossy(trim_wsp_end(&first[..*colon])).into_owned();
    let value = &first[colon + 1..];
    let mut raw = value.to_vec();
    let mut display = value.trim_ascii().to_vec();
    for fold in folds {
        raw.extend_from_slice(fold);
        let fold = fold.trim_ascii();
        if !fold.is_empty() {
            if !display.is_empty() {
                display.push(b' ');
            }
            display.extend_from_slice(fold);
        }
    }
    let raw_value = String::from_utf8_lossy(raw.trim_ascii()).into_owned();
    let display = String::from_utf8_lossy(&display);
    let has_parameters = ["Content-Type", "Content-Disposition"]
        .iter()
        .any(|field| field.eq_ignore_ascii_case(&name));
    let decoded_value = if has_parameters {
        display.into_owned()
    } else {
        encoded_word::decode(&display, unknown_charsets)
    };
    Header {
        name,
        raw_value,
        decoded_value,
    }
}

pub(super) fn find<'a>(headers: &'a [Header], name: &str) -> Option<&'a Header> {
    headers
        .iter()
        .find(|header| header.name.eq_ignore_ascii_case(name))
}
