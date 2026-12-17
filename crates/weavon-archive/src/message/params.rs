use std::borrow::Cow;
use std::collections::BTreeMap;

use weavon_ast::SortCold as _;

use super::transfer::hex;
use super::{charset, encoded_word};

/// A media type with its parameters (RFC 2045 section 5).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ContentType {
    /// The top-level type in lowercase, for example `text`.
    pub media_type: String,
    /// The subtype in lowercase, for example `plain`.
    pub subtype: String,
    /// The parameters in their order. Each name is in lowercase. RFC 2231
    /// sections are joined and decoded. RFC 2047 encoded words are decoded
    /// only in `name` and `filename`, so a `boundary` keeps its characters.
    pub params: Vec<(String, String)>,
}

impl ContentType {
    pub(super) fn new(media_type: &str, subtype: &str) -> Self {
        ContentType {
            media_type: media_type.to_owned(),
            subtype: subtype.to_owned(),
            params: Vec::new(),
        }
    }

    /// Returns the value of the parameter `name`, which matches without
    /// case.
    pub fn param(&self, name: &str) -> Option<&str> {
        find(&self.params, name)
    }

    /// Returns `true` when the type is `media_type/subtype`, without case.
    pub fn is(&self, media_type: &str, subtype: &str) -> bool {
        self.media_type.eq_ignore_ascii_case(media_type)
            && self.subtype.eq_ignore_ascii_case(subtype)
    }

    pub(super) fn parse(value: &str, unknown_charsets: &mut Vec<String>) -> Option<Self> {
        let (essence, rest) = value.split_once(';').unwrap_or((value, ""));
        let (media_type, subtype) = essence.split_once('/')?;
        let (media_type, subtype) = (media_type.trim(), subtype.trim());
        if !is_token(media_type) || !is_token(subtype) {
            return None;
        }
        Some(ContentType {
            media_type: media_type.to_ascii_lowercase(),
            subtype: subtype.to_ascii_lowercase(),
            params: params(rest, unknown_charsets),
        })
    }
}

/// The `Content-Disposition` type of a part (RFC 2183).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Disposition {
    /// `inline`.
    Inline,
    /// `attachment`.
    Attachment,
    /// Another type, in lowercase.
    Other(String),
}

pub(super) fn disposition(
    value: &str,
    unknown_charsets: &mut Vec<String>,
) -> (Disposition, Option<String>) {
    let (kind, rest) = value.split_once(';').unwrap_or((value, ""));
    let kind = match kind.trim().to_ascii_lowercase().as_str() {
        "inline" => Disposition::Inline,
        "attachment" => Disposition::Attachment,
        other => Disposition::Other(other.to_owned()),
    };
    let params = params(rest, unknown_charsets);
    (kind, find(&params, "filename").map(str::to_owned))
}

fn find<'a>(params: &'a [(String, String)], name: &str) -> Option<&'a str> {
    params
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

fn is_token(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && !b"()<>@,;:\\\"/[]?=".contains(&byte))
}

struct Raw<'a> {
    name: &'a str,
    value: String,
}

/// Removes the comments of a structured field (RFC 2045 section 5.1, RFC 822
/// section 3.4.3). Comments nest, a backslash quotes the next character, and
/// each comment becomes a space. Quoted strings stay as they are.
pub(super) fn strip_comments(text: &str) -> Cow<'_, str> {
    if !text.contains('(') {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut depth = 0usize;
    let mut quoted = false;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' if quoted || depth > 0 => {
                let escaped = chars.next();
                if depth == 0 {
                    out.push(c);
                    out.extend(escaped);
                }
            }
            '"' if depth == 0 => {
                quoted = !quoted;
                out.push(c);
            }
            '(' if !quoted => {
                if depth == 0 {
                    out.push(' ');
                }
                depth += 1;
            }
            ')' if depth > 0 => depth -= 1,
            _ if depth > 0 => {}
            _ => out.push(c),
        }
    }
    Cow::Owned(out)
}

fn raw_params(text: &str) -> Vec<Raw<'_>> {
    let mut out = Vec::new();
    let mut rest = text;
    loop {
        rest = rest.trim_start_matches(|c: char| c == ';' || c.is_ascii_whitespace());
        if rest.is_empty() {
            return out;
        }
        let name_end = rest.find(['=', ';']).unwrap_or(rest.len());
        let name = rest[..name_end].trim();
        rest = &rest[name_end..];
        let Some(after_equals) = rest.strip_prefix('=') else {
            continue;
        };
        let after_equals = after_equals.trim_start();
        let (value, after) = match after_equals.strip_prefix('"') {
            Some(quoted) => unquote(quoted),
            None => {
                let end = after_equals
                    .find(|c: char| c == ';' || c.is_ascii_whitespace())
                    .unwrap_or(after_equals.len());
                (after_equals[..end].to_owned(), &after_equals[end..])
            }
        };
        rest = after.find(';').map_or("", |at| &after[at..]);
        if !name.is_empty() {
            out.push(Raw { name, value });
        }
    }
}

fn unquote(text: &str) -> (String, &str) {
    let mut value = String::new();
    let mut chars = text.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '"' => return (value, &text[at + 1..]),
            '\\' => {
                if let Some((_, escaped)) = chars.next() {
                    value.push(escaped);
                }
            }
            _ => value.push(c),
        }
    }
    (value, "")
}

struct Section<'a> {
    index: u32,
    extended: bool,
    value: &'a str,
}

struct Group<'a> {
    name: String,
    plain: Option<&'a str>,
    extended: Option<&'a str>,
    sections: Vec<Section<'a>>,
}

impl Group<'_> {
    fn into_param(mut self, unknown_charsets: &mut Vec<String>) -> Option<(String, String)> {
        let value = if let Some(value) = self.extended {
            let section = Section {
                index: 0,
                extended: true,
                value,
            };
            join_sections(&[section], unknown_charsets)
        } else if !self.sections.is_empty() {
            self.sections.sort_cold_by_key(|section| section.index);
            self.sections.dedup_by_key(|section| section.index);
            join_sections(&self.sections, unknown_charsets)
        } else if matches!(self.name.as_str(), "name" | "filename") {
            encoded_word::decode(self.plain?, unknown_charsets)
        } else {
            self.plain?.to_owned()
        };
        Some((self.name, value))
    }
}

enum Form {
    Plain,
    Extended,
    Section { index: u32, extended: bool },
}

/// Splits a parameter name into its base and its RFC 2231 form. A section
/// number is `0` or a number without a leading zero.
fn name_form(name: &str) -> Option<(&str, Form)> {
    let (base, form) = match name.split_once('*') {
        None => (name, Form::Plain),
        Some((base, "")) => (base, Form::Extended),
        Some((base, suffix)) => {
            let (number, extended) = match suffix.strip_suffix('*') {
                Some(number) => (number, true),
                None => (suffix, false),
            };
            let canonical = number == "0" || !number.starts_with('0');
            if number.is_empty() || !canonical || !number.bytes().all(|byte| byte.is_ascii_digit())
            {
                return None;
            }
            let index = number.parse().ok()?;
            (base, Form::Section { index, extended })
        }
    };
    (!base.is_empty()).then_some((base, form))
}

fn params(text: &str, unknown_charsets: &mut Vec<String>) -> Vec<(String, String)> {
    let raw = raw_params(text);
    let mut groups: Vec<Group<'_>> = Vec::new();
    let mut slots: BTreeMap<String, usize> = BTreeMap::new();
    for Raw { name, value } in &raw {
        let Some((base, form)) = name_form(name) else {
            continue;
        };
        let name = base.to_ascii_lowercase();
        let slot = *slots.entry(name.clone()).or_insert(groups.len());
        if slot == groups.len() {
            groups.push(Group {
                name,
                plain: None,
                extended: None,
                sections: Vec::new(),
            });
        }
        let group = &mut groups[slot];
        match form {
            Form::Plain => {
                group.plain.get_or_insert(value.as_str());
            }
            Form::Extended => {
                group.extended.get_or_insert(value.as_str());
            }
            Form::Section { index, extended } => group.sections.push(Section {
                index,
                extended,
                value,
            }),
        }
    }
    groups
        .into_iter()
        .filter_map(|group| group.into_param(unknown_charsets))
        .collect()
}

/// Section 0, when it is extended, names the character set as
/// `charset'language'` (RFC 2231 section 4.1).
fn join_sections(sections: &[Section<'_>], unknown_charsets: &mut Vec<String>) -> String {
    let mut bytes = Vec::new();
    let mut label = None;
    for section in sections {
        if !section.extended {
            bytes.extend_from_slice(section.value.as_bytes());
            continue;
        }
        let mut value = section.value;
        if section.index == 0 {
            let mut fields = value.splitn(3, '\'');
            if let (Some(charset), Some(_language), Some(rest)) =
                (fields.next(), fields.next(), fields.next())
            {
                label = Some(charset);
                value = rest;
            }
        }
        percent_decode(value, &mut bytes);
    }
    let label = label
        .filter(|label| !label.is_empty())
        .unwrap_or("us-ascii");
    if !charset::is_known(label) {
        unknown_charsets.push(label.to_owned());
    }
    charset::decode(label, &bytes)
}

fn percent_decode(text: &str, out: &mut Vec<u8>) {
    let bytes = text.as_bytes();
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        let escaped = (byte == b'%')
            .then(|| bytes.get(index + 1..index + 3))
            .flatten()
            .and_then(|pair| Some(hex(pair[0])? << 4 | hex(pair[1])?));
        match escaped {
            Some(value) => {
                out.push(value);
                index += 3;
            }
            None => {
                out.push(byte);
                index += 1;
            }
        }
    }
}
