use std::borrow::Cow;
use std::ops::Range;

use weavon_core::shared::xml_scan::{self, Attribute, Attributes, Kind, Scanner};

use super::{
    Dialect, Namespace, PieceKind, Run, RunPiece, RunText, RunTextError, TEXT_WRAPPING, Tags,
    TextElement, Vocabulary, XmlSpaceSlot,
};
use crate::xml::first_invalid_xml_char;
use crate::zip::crc32_bytes;

/// Reads the logical text of the runs in `scope`, a byte range of `part`.
///
/// The scope must hold well-formed XML content, so each element that starts
/// in the scope also ends in it. An element is a run, a paragraph, or text
/// when its namespace is the Transitional or the Strict OOXML namespace of
/// the dialect. The scanner inherits namespace declarations from the elements
/// that enclose `scope`. If a prefix has no active binding, `w:` means
/// WordprocessingML and `a:` means DrawingML.
/// The logical text joins the text of the runs in
/// document order. A tab is `\t`, and a line break is `\n`. A `\n` also
/// separates the text of two paragraphs. References are decoded, and a CR
/// or CRLF line end in the character data is `\n`. Text outside runs, the
/// text of skipped elements, and the text of `mc:Fallback` elements is not
/// part of the logical text.
pub fn extract_run_text(
    part: &[u8],
    scope: Range<usize>,
    dialect: Dialect,
) -> Result<RunText, RunTextError> {
    read_runs(part, scope, dialect, None)
}

/// Reads only the bytes in `scope`. The caller supplies the namespace
/// declarations of the enclosing elements in `bindings`.
/// Give the prefix and URI pairs in order from the root to the parent.
/// The empty prefix denotes the default namespace.
pub fn extract_run_text_with_namespaces(
    part: &[u8],
    scope: Range<usize>,
    dialect: Dialect,
    bindings: &[(&str, &str)],
) -> Result<RunText, RunTextError> {
    read_runs(part, scope, dialect, Some(bindings))
}

fn read_runs(
    part: &[u8],
    scope: Range<usize>,
    dialect: Dialect,
    bindings: Option<&[(&str, &str)]>,
) -> Result<RunText, RunTextError> {
    let bytes = part.get(scope.clone()).ok_or(RunTextError::Scope {
        scope: scope.clone(),
        len: part.len(),
    })?;
    let source = std::str::from_utf8(bytes)
        .map_err(|error| syntax(scope.start + error.valid_up_to(), "the bytes are not UTF-8"))?;
    let base = scope.start;
    if let Some((at, _)) = first_invalid_xml_char(source) {
        return Err(syntax(base + at, "the character is not allowed in XML 1.0"));
    }
    let mut scan = Scan::new(dialect.vocabulary());
    if let Some(bindings) = bindings {
        scan.bindings.extend(
            bindings
                .iter()
                .map(|&(prefix, uri)| (prefix, Cow::Borrowed(uri))),
        );
    } else {
        scan.inherit(part.get(..base).unwrap_or_default())?;
    }
    let mut scanner = Scanner::new(bytes);
    loop {
        let start = scanner.position();
        let token = scanner
            .read()
            .map_err(|error| syntax(base + start, error.message()))?;
        let body = source.get(token.body).unwrap_or_default();
        let (start, end) = (base + start, base + scanner.position());
        match token.kind {
            Kind::Eof => break,
            Kind::Start => scan.open(body, start, end)?,
            Kind::Empty => {
                scan.open(body, start, end)?;
                scan.close(end..end);
            }
            Kind::End => scan.end_tag(xml_scan::end_name(body), start..end)?,
            Kind::Text => scan.characters(body, start)?,
            Kind::CData => scan.append(body),
            Kind::Reference => scan.reference(body, start)?,
            Kind::Comment | Kind::Pi | Kind::Declaration | Kind::Doctype => {}
        }
    }
    if let Some(open) = scan.stack.last() {
        return Err(syntax(open.start, "the element does not end in the scope"));
    }
    let Scan {
        text,
        mut pieces,
        runs,
        ..
    } = scan;
    for piece in &mut pieces {
        if let Some(run) = piece.kind.run().and_then(|run| runs.get(run)) {
            piece.run_bytes = run.bytes.clone();
        }
    }
    Ok(RunText {
        dialect,
        text,
        pieces,
        runs,
        scope,
        checksum: crc32_bytes(bytes),
    })
}

fn syntax(offset: usize, detail: &'static str) -> RunTextError {
    RunTextError::Syntax { offset, detail }
}

enum Role {
    Run(usize),
    Properties(usize),
    Text {
        run: usize,
        xml_space: Option<XmlSpaceSlot>,
        text_start: Option<usize>,
    },
    Symbol {
        ch: char,
        owner: SymbolOwner,
    },
    Paragraph,
    Skipped,
    Other,
}

enum SymbolOwner {
    Run(usize),
    Paragraph(Tags),
}

struct Open<'s> {
    name: &'s str,
    start: usize,
    start_tag_end: usize,
    bindings: usize,
    role: Role,
}

struct Scan<'s> {
    vocabulary: &'static Vocabulary,
    text: String,
    pieces: Vec<RunPiece>,
    runs: Vec<Run>,
    stack: Vec<Open<'s>>,
    bindings: Vec<(&'s str, Cow<'s, str>)>,
    skip_depth: usize,
    segment: usize,
    last_piece_segment: Option<usize>,
}

impl<'s> Scan<'s> {
    fn new(vocabulary: &'static Vocabulary) -> Self {
        Self {
            vocabulary,
            text: String::new(),
            pieces: Vec::new(),
            runs: Vec::new(),
            stack: Vec::new(),
            bindings: Vec::new(),
            skip_depth: 0,
            segment: 0,
            last_piece_segment: None,
        }
    }

    fn start_piece(&mut self) -> usize {
        if self.last_piece_segment != Some(self.segment) {
            if self.last_piece_segment.is_some() {
                self.text.push('\n');
            }
            self.last_piece_segment = Some(self.segment);
        }
        self.text.len()
    }

    fn in_text(&self) -> bool {
        matches!(
            self.stack.last(),
            Some(Open {
                role: Role::Text { .. },
                ..
            })
        )
    }

    fn open(&mut self, body: &'s str, start: usize, end: usize) -> Result<(), RunTextError> {
        let parent = self.stack.last().map(|open| &open.role);
        if matches!(parent, Some(Role::Text { .. })) {
            return Err(syntax(start, "an element starts in a text element"));
        }
        let in_symbol = matches!(parent, Some(Role::Symbol { .. }));
        let parent_run = match parent {
            Some(Role::Run(run)) => Some(*run),
            _ => None,
        };
        let parent_paragraph = matches!(parent, Some(Role::Paragraph));
        let (qname, _) = xml_scan::split_name(body);
        let outer = self.bindings.len();
        let attributes = self.bind_namespaces(body, qname, start)?;
        let words = self.vocabulary;
        let (namespace, local) = self.resolve(qname);
        let own = namespace == words.namespace;
        let is = |name: &str| own && local == name;
        let run_symbol = symbol(words.run_symbols, local).filter(|_| {
            own && (!words.text_wrapping_breaks.contains(&local)
                || self
                    .dialect_attribute(&attributes, "type")
                    .is_none_or(|value| value == TEXT_WRAPPING))
        });
        if in_symbol && !is(words.properties) {
            return Err(syntax(
                start,
                "an element other than run properties starts in a tab or a break",
            ));
        }
        if self.skip_depth == 0
            && let Some(run) = parent_run.and_then(|run| self.runs.get_mut(run))
            && !(is(words.properties) || is(words.text) || run_symbol.is_some())
        {
            run.removable = false;
        }
        let role = if in_symbol || words.skipped.contains(&(namespace, local)) {
            self.skip_depth += 1;
            Role::Skipped
        } else if self.skip_depth > 0 {
            Role::Other
        } else if is(words.paragraph) {
            self.segment += 1;
            Role::Paragraph
        } else if is(words.run) {
            let visible = if words.symbols_in_run {
                self.bindings.len()
            } else {
                outer
            };
            self.runs.push(Run {
                bytes: start..start,
                start_tag: start..end,
                end_tag: end..end,
                properties: None,
                tags: self.tags(visible),
                removable: true,
            });
            Role::Run(self.runs.len() - 1)
        } else if let Some(run) = parent_run {
            if is(words.text) {
                Role::Text {
                    run,
                    xml_space: self.xml_space_slot(body, qname, start, &attributes),
                    text_start: None,
                }
            } else if let Some(ch) = run_symbol {
                Role::Symbol {
                    ch,
                    owner: SymbolOwner::Run(run),
                }
            } else if is(words.properties) {
                Role::Properties(run)
            } else {
                Role::Other
            }
        } else if let Some(ch) =
            symbol(words.paragraph_symbols, local).filter(|_| own && parent_paragraph)
        {
            Role::Symbol {
                ch,
                owner: SymbolOwner::Paragraph(self.tags(outer)),
            }
        } else {
            Role::Other
        };
        self.stack.push(Open {
            name: qname,
            start,
            start_tag_end: end,
            bindings: outer,
            role,
        });
        Ok(())
    }

    fn inherit(&mut self, part: &'s [u8]) -> Result<(), RunTextError> {
        let mut stack = Vec::new();
        let mut scanner = Scanner::new(part);
        loop {
            let at = scanner.position();
            let token = scanner
                .read()
                .map_err(|error| syntax(at, error.message()))?;
            match token.kind {
                Kind::Start => {
                    stack.push(self.bindings.len());
                    let body = std::str::from_utf8(part.get(token.body).unwrap_or_default())
                        .map_err(|_| syntax(at, "the bytes are not UTF-8"))?;
                    if body.contains("xmlns") {
                        self.bind_namespaces(body, xml_scan::split_name(body).0, at)?;
                    }
                }
                Kind::End => self.bindings.truncate(stack.pop().unwrap_or_default()),
                Kind::Eof => break,
                _ => {}
            }
        }
        Ok(())
    }

    fn bind_namespaces(
        &mut self,
        body: &'s str,
        name: &str,
        start: usize,
    ) -> Result<Vec<Attribute<'s>>, RunTextError> {
        let body_start = start + 1;
        let mut attributes = Attributes::new(body, name.len());
        let mut others = Vec::new();
        while let Some(attribute) = attributes
            .read()
            .map_err(|error| syntax(body_start + error.at, "the attribute is not valid"))?
        {
            let prefix = match attribute.name.split_once(':') {
                None if attribute.name == "xmlns" => "",
                Some(("xmlns", prefix)) => prefix,
                _ => {
                    others.push(attribute);
                    continue;
                }
            };
            let uri = decode(attribute.value)
                .ok_or_else(|| syntax(body_start + attribute.at, "the attribute is not valid"))?;
            self.bindings.push((prefix, uri));
        }
        Ok(others)
    }

    fn resolve<'n>(&self, qname: &'n str) -> (Namespace, &'n str) {
        let (prefix, local) = qname.split_once(':').unwrap_or(("", qname));
        let namespace = match self
            .bindings
            .iter()
            .rev()
            .find(|(bound, _)| *bound == prefix)
        {
            Some((_, uri)) => Namespace::of_uri(uri),
            None => Namespace::of_unbound(prefix),
        };
        (namespace, local)
    }

    fn dialect_attribute<'a>(&self, attributes: &[Attribute<'a>], local: &str) -> Option<&'a str> {
        attributes
            .iter()
            .find(|attribute| {
                attribute.name.contains(':')
                    && self.resolve(attribute.name) == (self.vocabulary.namespace, local)
            })
            .map(|attribute| attribute.value)
    }

    fn tags(&self, visible: usize) -> Tags {
        let words = self.vocabulary;
        let visible = self.bindings.get(..visible).unwrap_or_default();
        let bound = visible
            .iter()
            .enumerate()
            .rev()
            .find(|(at, (prefix, uri))| {
                Namespace::of_uri(uri) == words.namespace
                    && !visible
                        .get(at + 1..)
                        .unwrap_or_default()
                        .iter()
                        .any(|(later, _)| later == prefix)
            });
        if let Some((_, (prefix, _))) = bound {
            return Tags {
                prefix: (*prefix).into(),
                declared_uri: None,
            };
        }
        if !visible.iter().any(|(prefix, _)| *prefix == words.prefix)
            && !self
                .bindings
                .iter()
                .any(|(_, uri)| Namespace::of_uri(uri) == words.namespace)
        {
            return Tags {
                prefix: words.prefix.into(),
                declared_uri: None,
            };
        }
        let uri = self
            .bindings
            .iter()
            .rev()
            .map(|(_, uri)| uri.as_ref())
            .find(|uri| Namespace::of_uri(uri) == words.namespace)
            .unwrap_or(words.uri);
        Tags {
            prefix: words.prefix.into(),
            declared_uri: Some(uri.into()),
        }
    }

    fn xml_space_slot(
        &self,
        body: &str,
        name: &str,
        start: usize,
        attributes: &[Attribute<'_>],
    ) -> Option<XmlSpaceSlot> {
        if !self.vocabulary.preserve_space {
            return None;
        }
        let body_start = start + 1;
        let Some(attribute) = attributes
            .iter()
            .find(|attribute| attribute.name == "xml:space")
        else {
            return Some(XmlSpaceSlot::InsertAttributeAt(body_start + name.len()));
        };
        if attribute.value == "preserve" {
            return None;
        }
        let after_name = attribute.at + attribute.name.len();
        let quote = body
            .get(after_name..)
            .and_then(|rest| rest.find(['"', '\'']))
            .unwrap_or_default();
        let value = body_start + after_name + quote + 1;
        Some(XmlSpaceSlot::ReplaceValue(
            value..value + attribute.value.len(),
        ))
    }

    fn end_tag(&mut self, name: &str, tag: Range<usize>) -> Result<(), RunTextError> {
        match self.stack.last() {
            Some(open) if open.name == name => {
                self.close(tag);
                Ok(())
            }
            Some(_) => Err(syntax(
                tag.start,
                "the end tag does not match the start tag",
            )),
            None => Err(syntax(
                tag.start,
                "the end tag has no start tag in the scope",
            )),
        }
    }

    fn close(&mut self, end_tag: Range<usize>) {
        let Some(open) = self.stack.pop() else {
            return;
        };
        self.bindings.truncate(open.bindings);
        let element = open.start..end_tag.end;
        let segment = self.segment;
        match open.role {
            Role::Run(run) => {
                if let Some(run) = self.runs.get_mut(run) {
                    run.bytes = element;
                    run.end_tag = end_tag;
                }
            }
            Role::Properties(run) => {
                if let Some(run) = self.runs.get_mut(run) {
                    run.properties = Some(element);
                }
            }
            Role::Paragraph => self.segment += 1,
            Role::Skipped => self.skip_depth = self.skip_depth.saturating_sub(1),
            Role::Text {
                run,
                xml_space,
                text_start: Some(text_start),
            } => self.pieces.push(RunPiece {
                text: text_start..self.text.len(),
                xml_bytes: open.start_tag_end..end_tag.start,
                run_bytes: element,
                kind: PieceKind::Text(TextElement {
                    run,
                    start_tag: open.start..open.start_tag_end,
                    end_tag,
                    xml_space,
                }),
                segment,
            }),
            Role::Symbol { ch, owner } => {
                let text_start = self.start_piece();
                self.text.push(ch);
                self.pieces.push(RunPiece {
                    text: text_start..self.text.len(),
                    xml_bytes: element.clone(),
                    run_bytes: element,
                    kind: match owner {
                        SymbolOwner::Run(run) => PieceKind::RunSymbol { run },
                        SymbolOwner::Paragraph(tags) => PieceKind::ParagraphSymbol { tags },
                    },
                    segment,
                });
            }
            Role::Text {
                text_start: None, ..
            }
            | Role::Other => {}
        }
    }

    fn characters(&mut self, body: &str, start: usize) -> Result<(), RunTextError> {
        if !self.in_text() {
            return Ok(());
        }
        if let Some(at) = body.find('&') {
            return Err(syntax(start + at, "the & does not start a reference"));
        }
        self.append(&xml_scan::normalize_text(body));
        Ok(())
    }

    fn append(&mut self, text: &str) {
        let Some(Open {
            role: Role::Text { text_start, .. },
            ..
        }) = self.stack.last()
        else {
            return;
        };
        if text.is_empty() {
            return;
        }
        if text_start.is_none() {
            let at = self.start_piece();
            if let Some(Open {
                role: Role::Text { text_start, .. },
                ..
            }) = self.stack.last_mut()
            {
                *text_start = Some(at);
            }
        }
        self.text.push_str(text);
    }

    fn reference(&mut self, name: &str, start: usize) -> Result<(), RunTextError> {
        if !self.in_text() {
            return Ok(());
        }
        match xml_scan::predefined_or_char_reference(name) {
            Some(Ok(ch)) => {
                self.append(ch.encode_utf8(&mut [0; 4]));
                Ok(())
            }
            _ => Err(syntax(
                start,
                "the reference is not a predefined entity or a character reference",
            )),
        }
    }
}

fn decode(value: &str) -> Option<Cow<'_, str>> {
    let Some((first, rest)) = value.split_once('&') else {
        return Some(Cow::Borrowed(value));
    };
    let mut out = first.to_owned();
    for chunk in rest.split('&') {
        let (name, text) = chunk.split_once(';')?;
        out.push(xml_scan::predefined_or_char_reference(name)?.ok()?);
        out.push_str(text);
    }
    Some(Cow::Owned(out))
}

fn symbol(symbols: &[(&str, char)], name: &str) -> Option<char> {
    symbols
        .iter()
        .find(|(symbol, _)| *symbol == name)
        .map(|&(_, ch)| ch)
}
