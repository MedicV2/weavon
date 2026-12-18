use std::borrow::Cow;
use std::ops::Range;

use weavon_archive::xml::{first_invalid_xml_char, is_valid_xml_char};
use weavon_core::shared::xml_scan::{self, Attributes, Kind, Scanner};

pub(super) const WORD_URI: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
pub(super) const STRICT_WORD_URI: &str = "http://purl.oclc.org/ooxml/wordprocessingml/main";
const COMPATIBILITY_URI: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
const WORD_2010_URI: &str = "http://schemas.microsoft.com/office/word/2010/wordml";

/// The largest `w:id` that an edit writes. Office reads the `ST_DecimalNumber`
/// of a `w:id` as an `xsd:int`, a signed 32-bit number (MS-OE376).
pub(super) const MAX_ANNOTATION_ID: u32 = 0x7FFF_FFFF;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Namespace {
    Word,
    Compatibility,
    Word2010,
    Other,
}

impl Namespace {
    fn of_uri(uri: &str) -> Self {
        match uri {
            WORD_URI | STRICT_WORD_URI => Namespace::Word,
            COMPATIBILITY_URI => Namespace::Compatibility,
            WORD_2010_URI => Namespace::Word2010,
            _ => Namespace::Other,
        }
    }

    fn of_unbound(prefix: &str) -> Self {
        match prefix {
            "w" => Namespace::Word,
            "mc" => Namespace::Compatibility,
            "w14" => Namespace::Word2010,
            _ => Namespace::Other,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NodeKind {
    Paragraph,
    Table,
    Row,
    Cell,
}

impl NodeKind {
    fn of_local(local: &str) -> Option<Self> {
        match local {
            "p" => Some(NodeKind::Paragraph),
            "tbl" => Some(NodeKind::Table),
            "tr" => Some(NodeKind::Row),
            "tc" => Some(NodeKind::Cell),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Node {
    pub(super) kind: NodeKind,
    pub(super) range: Range<usize>,
    pub(super) content: Range<usize>,
    pub(super) name: Range<usize>,
    pub(super) enclosing_node: Option<usize>,
    pub(super) parent_element_start: Option<usize>,
    pub(super) para_id: Option<u32>,
    pub(super) para_id_value: Option<Range<usize>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct PartTree {
    pub(super) nodes: Vec<Node>,
    pub(super) annotation_ids: Vec<u32>,
    pub(super) strict: bool,
    scopes: Vec<Scope>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Scope {
    start: usize,
    end: usize,
    parent: Option<usize>,
    declarations: Vec<(String, String)>,
}

pub(super) struct WordPrefix {
    pub(super) prefix: String,
    pub(super) declaration: String,
}

impl PartTree {
    pub(super) fn word_prefix(&self, at: usize, preferred: &str) -> WordPrefix {
        let bindings = self.bindings(at);
        let resolve = |prefix: &str| {
            bindings
                .iter()
                .rev()
                .find(|(p, _)| *p == prefix)
                .map(|pair| pair.1)
        };
        let preferred = preferred.trim_end_matches(':');
        let uri = match resolve(preferred) {
            Some(uri @ (WORD_URI | STRICT_WORD_URI)) => uri,
            _ if self.strict => STRICT_WORD_URI,
            _ => WORD_URI,
        };
        let bound = std::iter::once(preferred)
            .chain(
                bindings
                    .iter()
                    .rev()
                    .filter(|pair| pair.1 == uri)
                    .map(|pair| pair.0),
            )
            .find(|p| !p.is_empty() && resolve(p) == Some(uri));
        match bound {
            Some(prefix) => WordPrefix {
                prefix: format!("{prefix}:"),
                declaration: String::new(),
            },
            None => {
                let mut prefix = "w".to_owned();
                let mut number = 0;
                while resolve(&prefix).is_some() {
                    number += 1;
                    prefix = format!("w{number}");
                }
                WordPrefix {
                    declaration: format!(r#" xmlns:{prefix}="{uri}""#),
                    prefix: format!("{prefix}:"),
                }
            }
        }
    }

    pub(super) fn bindings(&self, at: usize) -> Vec<(&str, &str)> {
        let mut next = self
            .scopes
            .partition_point(|scope| scope.start < at)
            .checked_sub(1);
        let mut result = Vec::new();
        while let Some(scope) = next.and_then(|idx| self.scopes.get(idx)) {
            if at < scope.end {
                result.extend(
                    scope
                        .declarations
                        .iter()
                        .rev()
                        .map(|(p, uri)| (p.as_str(), uri.as_str())),
                );
            }
            next = scope.parent;
        }
        result.reverse();
        result
    }

    pub(super) fn paragraphs(&self) -> impl Iterator<Item = &Node> {
        self.nodes
            .iter()
            .filter(|node| node.kind == NodeKind::Paragraph)
    }

    pub(super) fn ancestor(&self, index: usize, kind: NodeKind) -> Option<usize> {
        let mut at = self.nodes.get(index)?.enclosing_node;
        while let Some(parent) = at {
            let node = self.nodes.get(parent)?;
            if node.kind == kind {
                return Some(parent);
            }
            at = node.enclosing_node;
        }
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ScanError {
    pub(super) offset: usize,
    pub(super) detail: &'static str,
}

struct Open<'s> {
    name: &'s str,
    start: usize,
    start_tag_end: usize,
    bindings: usize,
    scope: Option<usize>,
    node: Option<usize>,
    skipped: bool,
}

pub(super) fn scan_part(part: &[u8]) -> Result<PartTree, ScanError> {
    let source = std::str::from_utf8(part).map_err(|error| ScanError {
        offset: error.valid_up_to(),
        detail: "the bytes are not UTF-8",
    })?;
    if let Some((at, _)) = first_invalid_xml_char(source) {
        return Err(fault(at, "the character is not allowed in XML 1.0"));
    }
    let mut tree = PartTree::default();
    let mut stack: Vec<Open<'_>> = Vec::new();
    let mut bindings: Vec<(&str, Cow<'_, str>)> = Vec::new();
    let mut skip_depth = 0usize;
    let mut root_seen = false;
    let mut scanner = Scanner::new(part);
    loop {
        let start = scanner.position();
        let token = scanner.read().map_err(|error| ScanError {
            offset: start,
            detail: error.message(),
        })?;
        let end = scanner.position();
        let body_start = token.body.start;
        let body = source.get(token.body).unwrap_or_default();
        let outside = stack.is_empty();
        match token.kind {
            Kind::Eof => break,
            Kind::Start | Kind::Empty => {
                if outside && root_seen {
                    return Err(fault(start, "the part has a second root element"));
                }
                root_seen = true;
                let (qname, _) = xml_scan::split_name(body);
                let outer = bindings.len();
                let attributes = bind(body, body_start, qname, &mut bindings)?;
                let mut scope = stack.last().and_then(|open| open.scope);
                if bindings.len() > outer {
                    tree.scopes.push(Scope {
                        start,
                        end,
                        parent: scope,
                        declarations: bindings
                            .get(outer..)
                            .unwrap_or_default()
                            .iter()
                            .map(|(p, uri)| ((*p).to_owned(), uri.to_string()))
                            .collect(),
                    });
                    scope = Some(tree.scopes.len() - 1);
                }
                tree.strict |= bindings
                    .get(outer..)
                    .unwrap_or_default()
                    .iter()
                    .any(|(_, uri)| uri == STRICT_WORD_URI);
                tree.annotation_ids.extend(
                    attributes
                        .iter()
                        .filter(|attribute| {
                            attribute.name.contains(':')
                                && resolve(&bindings, attribute.name) == (Namespace::Word, "id")
                        })
                        .filter_map(|attribute| attribute.value.parse::<u32>().ok())
                        .filter(|&id| id <= MAX_ANNOTATION_ID),
                );
                let (namespace, local) = resolve(&bindings, qname);
                let skipped = matches!(
                    (namespace, local),
                    (Namespace::Word, "del" | "moveFrom") | (Namespace::Compatibility, "Fallback")
                );
                let kind = (skip_depth == 0 && !skipped && namespace == Namespace::Word)
                    .then(|| NodeKind::of_local(local))
                    .flatten();
                let node = kind.map(|kind| {
                    let para_id = (kind == NodeKind::Paragraph)
                        .then(|| {
                            attributes.iter().find(|attribute| {
                                attribute.name.contains(':')
                                    && resolve(&bindings, attribute.name)
                                        == (Namespace::Word2010, "paraId")
                            })
                        })
                        .flatten();
                    tree.nodes.push(Node {
                        kind,
                        range: start..end,
                        content: end..end,
                        name: start + 1..start + 1 + qname.len(),
                        enclosing_node: stack.iter().rev().find_map(|open| open.node),
                        parent_element_start: stack.last().map(|open| open.start),
                        para_id: para_id.and_then(|attribute| para_id_number(&attribute.value)),
                        para_id_value: para_id.map(|attribute| attribute.range.clone()),
                    });
                    tree.nodes.len() - 1
                });
                skip_depth += usize::from(skipped);
                let open = Open {
                    name: qname,
                    start,
                    start_tag_end: end,
                    bindings: outer,
                    scope,
                    node,
                    skipped,
                };
                if token.kind == Kind::Start {
                    stack.push(open);
                } else {
                    close(&mut tree, &mut bindings, &mut skip_depth, open, end..end);
                }
            }
            Kind::End => {
                let name = xml_scan::end_name(body);
                let open = match stack.pop() {
                    Some(open) if open.name == name => open,
                    Some(_) => {
                        return Err(fault(start, "the end tag does not match the start tag"));
                    }
                    None => return Err(fault(start, "the end tag has no start tag")),
                };
                close(&mut tree, &mut bindings, &mut skip_depth, open, start..end);
            }
            Kind::Text => check_text(body, start, outside)?,
            Kind::Reference if outside || reference(body).is_none() => {
                return Err(fault(start, "the reference is not valid here"));
            }
            Kind::CData if outside => {
                return Err(fault(
                    start,
                    "the part has character data outside the root element",
                ));
            }
            Kind::Reference
            | Kind::CData
            | Kind::Comment
            | Kind::Pi
            | Kind::Declaration
            | Kind::Doctype => {}
        }
    }
    match stack.last() {
        Some(open) => Err(fault(open.start, "the element does not end in the part")),
        None if !root_seen => Err(fault(0, "the part has no root element")),
        None => Ok(tree),
    }
}

fn check_text(text: &str, start: usize, outside: bool) -> Result<(), ScanError> {
    if let Some(at) = text.find('&') {
        return Err(fault(start + at, "the & does not start a reference"));
    }
    if let Some(at) = text.find("]]>") {
        return Err(fault(
            start + at,
            "the text has ]]> outside a CDATA section",
        ));
    }
    if outside && !text.bytes().all(xml_scan::is_space) {
        return Err(fault(start, "the part has text outside the root element"));
    }
    Ok(())
}

fn close(
    tree: &mut PartTree,
    bindings: &mut Vec<(&str, Cow<'_, str>)>,
    skip_depth: &mut usize,
    open: Open<'_>,
    end_tag: Range<usize>,
) {
    if bindings.len() > open.bindings
        && let Some(scope) = open.scope.and_then(|idx| tree.scopes.get_mut(idx))
    {
        scope.end = end_tag.end;
    }
    bindings.truncate(open.bindings);
    *skip_depth = skip_depth.saturating_sub(usize::from(open.skipped));
    if let Some(node) = open.node.and_then(|node| tree.nodes.get_mut(node)) {
        node.range = open.start..end_tag.end;
        node.content = open.start_tag_end..end_tag.start;
    }
}

fn fault(offset: usize, detail: &'static str) -> ScanError {
    ScanError { offset, detail }
}

struct Attr<'s> {
    name: &'s str,
    value: Cow<'s, str>,
    range: Range<usize>,
}

fn bind<'s>(
    body: &'s str,
    body_start: usize,
    name: &str,
    bindings: &mut Vec<(&'s str, Cow<'s, str>)>,
) -> Result<Vec<Attr<'s>>, ScanError> {
    let mut attributes = Attributes::new(body, name.len());
    let mut others = Vec::new();
    while let Some(attribute) = attributes
        .read()
        .map_err(|error| fault(body_start + error.at, "the attribute is not valid"))?
    {
        let after_name = attribute.at + attribute.name.len();
        let quote = body
            .get(after_name..)
            .and_then(|rest| rest.find(['"', '\'']))
            .unwrap_or_default();
        let value_start = body_start + after_name + quote + 1;
        let value = decode(attribute.value)
            .ok_or_else(|| fault(value_start, "the attribute value is not valid"))?;
        match attribute.name.split_once(':') {
            None if attribute.name == "xmlns" => bindings.push(("", value)),
            Some(("xmlns", prefix)) => bindings.push((prefix, value)),
            _ => others.push(Attr {
                name: attribute.name,
                value,
                range: value_start..value_start + attribute.value.len(),
            }),
        }
    }
    Ok(others)
}

fn decode(value: &str) -> Option<Cow<'_, str>> {
    if value.contains('<') {
        return None;
    }
    let Some((first, mut rest)) = value.split_once('&') else {
        return Some(Cow::Borrowed(value));
    };
    let mut out = first.to_owned();
    loop {
        let (name, after) = rest.split_once(';')?;
        out.push(reference(name)?);
        match after.split_once('&') {
            Some((text, next)) => {
                out.push_str(text);
                rest = next;
            }
            None => {
                out.push_str(after);
                return Some(Cow::Owned(out));
            }
        }
    }
}

/// Returns the character of a predefined entity or a character reference
/// (XML 1.0 sections 4.1 and 4.6).
fn reference(name: &str) -> Option<char> {
    let ch = match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "apos" => '\'',
        "quot" => '"',
        _ => {
            let number = name.strip_prefix('#')?;
            let (digits, radix) = match number.strip_prefix('x') {
                Some(hex) => (hex, 16),
                None => (number, 10),
            };
            if digits.is_empty() || !digits.chars().all(|ch| ch.is_digit(radix)) {
                return None;
            }
            u32::from_str_radix(digits, radix)
                .ok()
                .and_then(char::from_u32)
                .filter(|&ch| is_valid_xml_char(ch))?
        }
    };
    Some(ch)
}

fn resolve<'n>(bindings: &[(&str, Cow<'_, str>)], qname: &'n str) -> (Namespace, &'n str) {
    let (prefix, local) = qname.split_once(':').unwrap_or(("", qname));
    let namespace = match bindings.iter().rev().find(|(bound, _)| *bound == prefix) {
        Some((_, uri)) => Namespace::of_uri(uri),
        None => Namespace::of_unbound(prefix),
    };
    (namespace, local)
}

fn para_id_number(value: &str) -> Option<u32> {
    if value.len() != 8 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(value, 16).ok()
}

#[cfg(test)]
mod tests;
