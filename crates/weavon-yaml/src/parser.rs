//! The syntax layer: YAML text to a tree of raw nodes with unresolved aliases.
//!
//! The parser reads block mappings and sequences, plain, quoted and block
//! scalars, flow collections, comments, anchors, aliases, tags and document
//! markers. It gives the error texts of <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.

mod block;
mod flow;
mod properties;
mod scalar;

use std::collections::HashMap;

pub(crate) use properties::full_tag_size;
use properties::{Handles, directives, first_content};

use crate::error::{LineIndex, YamlError};
use crate::{Limits, Style};

/// A node before alias expansion. `pos` is a byte position in the text.
pub(crate) struct Raw {
    pub(crate) pos: usize,
    pub(crate) tag: Option<String>,
    /// The anchor numbers of the node in the document.
    pub(crate) anchors: Vec<usize>,
    pub(crate) kind: RawKind,
}

pub(crate) enum RawKind {
    Scalar {
        text: String,
        style: Style,
    },
    Sequence(Vec<Raw>),
    Mapping(Vec<(Raw, Raw)>),
    /// An alias and the anchor number that its name refers to at its place.
    Alias {
        name: String,
        target: Option<usize>,
    },
}

/// One document of the stream.
pub(crate) struct RawDocument {
    pub(crate) root: Raw,
    pub(crate) anchor_name_lengths: Vec<usize>,
}

type Result<T> = std::result::Result<T, YamlError>;

/// Reads each document of the text.
pub(crate) fn parse(text: &str, lines: &LineIndex<'_>, limits: Limits) -> Result<Vec<RawDocument>> {
    let mut documents = Vec::new();
    let mut pos = 0;
    let mut explicit = false;
    loop {
        let mut handles = Handles::new();
        if !explicit && first_content(text, pos).starts_with('%') {
            (pos, handles) = directives(text, pos, lines)?;
            explicit = true;
        }
        let mut end = pos;
        let mut next = None;
        let mut first_line = true;
        while end < text.len() {
            let rest = text.get(end..).unwrap_or("");
            let line_len = rest.find('\n').unwrap_or(rest.len());
            crate::steps::add(line_len + 1);
            let marker = marker(rest);
            if marker.is_some() && !(first_line && explicit) {
                next = marker.map(|m| (end, m));
                break;
            }
            first_line = false;
            end = end
                .saturating_add(line_len)
                .saturating_add(1)
                .min(text.len());
        }
        let mut parser = Parser::new(text.get(..end).unwrap_or(""), lines, pos, limits, explicit);
        parser.handles = handles;
        let root = parser.document(explicit)?;
        if let Some(root) = root {
            documents.push(RawDocument {
                root,
                anchor_name_lengths: std::mem::take(&mut parser.anchor_name_lengths),
            });
        }
        match next {
            None => return Ok(documents),
            Some((at, Marker::Start)) => {
                pos = at.saturating_add(3);
                explicit = true;
            }
            Some((at, Marker::End)) => {
                let rest = text.get(at..).unwrap_or("");
                let line_len = rest.find('\n').unwrap_or(rest.len());
                crate::steps::add(line_len + 1);
                let mut after = Parser::new(
                    text.get(..at.saturating_add(line_len)).unwrap_or(""),
                    lines,
                    at.saturating_add(3),
                    limits,
                    false,
                );
                if let Err(at) = after.finish_line() {
                    return Err(
                        after.error(at, "unexpected content after the document end marker (...)")
                    );
                }
                pos = at
                    .saturating_add(line_len)
                    .saturating_add(1)
                    .min(text.len());
                explicit = false;
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Marker {
    Start,
    End,
}

fn marker(line: &str) -> Option<Marker> {
    let kind = if line.starts_with("---") {
        Marker::Start
    } else if line.starts_with("...") {
        Marker::End
    } else {
        return None;
    };
    match line.as_bytes().get(3) {
        None | Some(b' ' | b'\t' | b'\n') => Some(kind),
        _ => None,
    }
}

struct Scalar {
    text: String,
    style: Style,
    pos: usize,
}

/// A parsed node before its properties apply.
enum Parsed {
    Scalar(Scalar),
    Node(RawKind, usize),
    /// A complete node from a later line.
    Below(Raw),
}

#[derive(Default)]
struct Props {
    anchor: Option<(String, usize)>,
    tag: Option<String>,
}

impl Props {
    /// Adds the properties of a later line. Returns `false` when both have
    /// an anchor or both have a tag.
    fn add(&mut self, more: Props) -> bool {
        if (self.anchor.is_some() && more.anchor.is_some())
            || (self.tag.is_some() && more.tag.is_some())
        {
            return false;
        }
        self.anchor = self.anchor.take().or(more.anchor);
        self.tag = self.tag.take().or(more.tag);
        true
    }

    fn is_empty(&self) -> bool {
        self.anchor.is_none() && self.tag.is_none()
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Stop {
    Eol,
    Comment,
    Colon(usize),
    Flow,
}

/// A part of the path of a node, for error messages.
pub(crate) enum Segment {
    Key(String),
    Index(usize),
}

/// Writes a message with the path of its node in front, as Pandoc does:
/// `a.b[0]: message`.
pub(crate) fn with_path(path: &[Segment], message: &str) -> String {
    let mut out = String::new();
    for part in path {
        match part {
            Segment::Key(key) => {
                if !out.is_empty() {
                    out.push('.');
                }
                out.push_str(key);
            }
            Segment::Index(i) => out.push_str(&format!("[{i}]")),
        }
    }
    if out.is_empty() {
        message.to_string()
    } else {
        format!("{out}: {message}")
    }
}

/// Writes a key in double quotes, with the escapes that Pandoc uses.
pub(crate) fn quote_key(key: &str) -> String {
    let mut out = String::from("\"");
    for c in key.chars() {
        if c == '"' || c == '\\' {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

/// Writes a character in single quotes, with the escapes that Pandoc uses.
fn shown(c: char) -> String {
    match c {
        '\'' => "'\\''".to_string(),
        '\\' => "'\\\\'".to_string(),
        '\t' => "'\\t'".to_string(),
        c => format!("'{c}'"),
    }
}

#[derive(Clone, Copy)]
enum FlowKind {
    Sequence,
    Mapping,
}

#[derive(Default)]
struct FlowState {
    indent: usize,
    kinds: Vec<FlowKind>,
    violation: Option<YamlError>,
}

struct Parser<'a, 'b> {
    text: &'a str,
    lines: &'b LineIndex<'a>,
    pos: usize,
    max_depth: usize,
    anchors: HashMap<String, usize>,
    anchor_name_lengths: Vec<usize>,
    path: Vec<Segment>,
    /// The properties in front of a node, for its first key when the node is
    /// a block mapping.
    key_props: Option<Props>,
    flow: FlowState,
    /// `true` in a document that starts with `---`.
    explicit: bool,
    handles: Handles,
}

fn empty_scalar(pos: usize) -> Parsed {
    Parsed::Scalar(Scalar {
        text: String::new(),
        style: Style::Plain,
        pos,
    })
}

impl<'a, 'b> Parser<'a, 'b> {
    fn new(
        text: &'a str,
        lines: &'b LineIndex<'a>,
        pos: usize,
        limits: Limits,
        explicit: bool,
    ) -> Self {
        Parser {
            text,
            lines,
            pos,
            max_depth: limits.max_depth,
            anchors: HashMap::new(),
            anchor_name_lengths: Vec::new(),
            path: Vec::new(),
            key_props: None,
            flow: FlowState::default(),
            explicit,
            handles: Handles::new(),
        }
    }

    fn rest(&self) -> &'a str {
        self.text.get(self.pos..).unwrap_or("")
    }

    fn slice(&self, start: usize, end: usize) -> &'a str {
        self.text.get(start..end).unwrap_or("")
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn peek_second(&self) -> Option<char> {
        self.rest().chars().nth(1)
    }

    fn bump(&mut self) -> Option<char> {
        crate::steps::add(1);
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    fn eof(&self) -> bool {
        self.pos >= self.text.len()
    }

    fn at_comment_or_eol(&self) -> bool {
        matches!(self.peek(), None | Some('\n' | '#'))
    }

    fn at_dash_item(&self) -> bool {
        self.peek() == Some('-') && matches!(self.peek_second(), None | Some(' ' | '\t' | '\n'))
    }

    fn skip_spaces(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t')) {
            crate::steps::add(1);
            self.pos += 1;
        }
    }

    fn skip_to_eol(&mut self) {
        let len = self.rest().find('\n').unwrap_or(self.rest().len());
        crate::steps::add(len);
        self.pos += len;
    }

    fn skip_blank_lines(&mut self) {
        loop {
            let start = self.pos;
            self.skip_spaces();
            if self.peek() == Some('#') {
                self.skip_to_eol();
            }
            match self.peek() {
                Some('\n') => self.pos += 1,
                None => return,
                Some(_) => {
                    self.pos = start;
                    return;
                }
            }
        }
    }

    fn after_space(&self) -> bool {
        self.text
            .get(..self.pos)
            .and_then(|before| before.chars().next_back())
            .is_none_or(|c| matches!(c, ' ' | '\t' | '\n'))
    }

    /// Returns the number of spaces at the position. The position must be at
    /// the start of a line with content. A tab in the indentation is an error.
    fn indent_here(&self) -> Result<usize> {
        let n = self.rest().bytes().take_while(|b| *b == b' ').count();
        if self.rest().as_bytes().get(n) == Some(&b'\t') {
            return Err(self.error(self.pos + n, "tabs cannot be used for indentation"));
        }
        Ok(n)
    }

    fn column(&self, pos: usize) -> usize {
        self.lines.mark(pos).column.saturating_sub(1)
    }

    fn error(&self, pos: usize, message: impl Into<String>) -> YamlError {
        self.lines.error(pos, message)
    }

    fn path_error(&self, pos: usize, message: &str) -> YamlError {
        self.error(pos, with_path(&self.path, message))
    }

    fn check_depth(&self, depth: usize) -> Result<()> {
        if depth > self.max_depth {
            Err(self.error(self.pos, "the YAML metadata is nested too deeply"))
        } else {
            Ok(())
        }
    }

    /// Returns the position of other text when there is some.
    fn finish_line(&mut self) -> std::result::Result<(), usize> {
        self.skip_spaces();
        if self.peek() == Some('#') && self.after_space() {
            self.skip_to_eol();
        }
        match self.peek() {
            None => Ok(()),
            Some('\n') => {
                self.pos += 1;
                Ok(())
            }
            Some(_) => Err(self.pos),
        }
    }

    fn unexpected_here(&self) -> YamlError {
        match self.peek() {
            Some(c) => self.error(self.pos, format!("unexpected {}", shown(c))),
            None => self.error(self.pos, "unexpected end of input"),
        }
    }

    /// Reads one document. `explicit` is `true` after a `---` marker, with
    /// the position after the marker. Returns `None` for a bare document
    /// with no content.
    fn document(&mut self, explicit: bool) -> Result<Option<Raw>> {
        if explicit {
            self.skip_spaces();
            if !self.at_comment_or_eol() {
                let value = self.block_node(-1, Context::Marker, 0)?;
                return self.end_of_document(value).map(Some);
            }
        }
        let after_marker = self.pos;
        if explicit {
            let _ = self.finish_line();
        }
        self.skip_blank_lines();
        if self.eof() {
            return Ok(explicit.then(|| scalar_raw(empty_scalar_at(after_marker))));
        }
        let n = self.indent_here()?;
        self.pos += n;
        let value = self.block_node(-1, Context::Block, 0)?;
        self.end_of_document(value).map(Some)
    }

    fn end_of_document(&mut self, value: Raw) -> Result<Raw> {
        self.skip_blank_lines();
        if self.eof() {
            Ok(value)
        } else {
            let n = self.indent_here()?;
            self.pos += n;
            if n == 0 && self.at_dash_item() {
                Err(self.error(self.pos, "unexpected list item among mapping entries"))
            } else if n == 0 {
                Err(self.unexpected_here())
            } else {
                Err(self.error(self.pos, "unexpected indentation"))
            }
        }
    }
}

/// Where a block node starts.
#[derive(Clone, Copy, PartialEq)]
enum Context {
    /// At the start of its own line.
    Block,
    /// At the start of its own line, as the value of a mapping key. After
    /// properties alone on that line, a list can start at the indentation
    /// of the key.
    BelowKey,
    /// On the line of its mapping key.
    AfterKey,
    /// On the line of a `---` marker.
    Marker,
}

impl Context {
    fn own_line(self) -> bool {
        matches!(self, Context::Block | Context::BelowKey)
    }
}

impl Raw {
    fn text(&self) -> Option<&str> {
        match &self.kind {
            RawKind::Scalar { text, .. } => Some(text),
            _ => None,
        }
    }
}

fn empty_scalar_at(pos: usize) -> Scalar {
    Scalar {
        text: String::new(),
        style: Style::Plain,
        pos,
    }
}

fn scalar_raw(s: Scalar) -> Raw {
    Raw {
        pos: s.pos,
        tag: None,
        anchors: Vec::new(),
        kind: RawKind::Scalar {
            text: s.text,
            style: s.style,
        },
    }
}
