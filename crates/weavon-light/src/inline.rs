use weavon_ast::slicing::EditExt as _;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Attr, Inline, QuoteType};
use weavon_core::ReaderOptions;

use crate::Format;
pub(crate) use weavon_core::shared::words_to_inlines as words;

mod atom;
mod delimiters;
mod haddock;
mod muse;
mod t2t;
mod textile;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    Strong,
    Emph,
    Underline,
    Strike,
    Sup,
    Sub,
    Cite,
    Span,
    Single,
    Double,
    SmallCaps,
    Verbatim,
    StrongEmph,
}

impl Mark {
    fn wrap(self, attr: Attr, xs: Vec<Inline>) -> Inline {
        let xs = if !attr.is_empty() && !matches!(self, Self::Span | Self::Verbatim) {
            vec![Inline::span(attr.clone(), xs)]
        } else {
            xs
        };
        match self {
            Self::Strong => Inline::Strong(xs),
            Self::Emph => Inline::Emph(xs),
            Self::Underline => Inline::Underline(xs),
            Self::Strike => Inline::Strikeout(xs),
            Self::Sup => Inline::Superscript(xs),
            Self::Sub => Inline::Subscript(xs),
            Self::Cite => Inline::cite(Vec::new(), xs),
            Self::Span => Inline::span(attr, xs),
            Self::Single => Inline::Quoted(QuoteType::SingleQuote, xs),
            Self::Double => Inline::Quoted(QuoteType::DoubleQuote, xs),
            Self::SmallCaps => Inline::SmallCaps(xs),
            Self::Verbatim => Inline::span(attr, xs),
            Self::StrongEmph => Inline::Strong(vec![Inline::Emph(xs)]),
        }
    }
}

const KIND_COUNT: usize = 32;

enum Token<'a> {
    Text(&'a str),
    Marker(&'a str),
    Node(Inline),
    Open {
        mark: Mark,
        attr: Box<Attr>,
        end: usize,
    },
    Close,
}

struct Opener {
    kind: usize,
    index: usize,
    previous: Option<usize>,
    at: usize,
    start: usize,
    attr: Attr,
}

#[derive(Clone, Copy)]
struct Cursor<'t> {
    text: &'t str,
    pos: usize,
    prefix: &'t str,
    rest: &'t str,
    ch: char,
    after_char: &'t str,
    prev: Option<char>,
    depth: usize,
    top_level: bool,
    textile: bool,
    haddock: bool,
    muse: bool,
    t2t: bool,
}

type Atom = Option<(usize, Inline)>;

#[derive(Default)]
struct Matches {
    positions: [(Vec<usize>, usize); 18],
    equals: (Vec<usize>, usize),
    underscores: (Vec<usize>, usize),
    math_closers: [(Vec<usize>, usize); 2],
    raw_closers: [(Vec<usize>, usize); 3],
    muse_literal_closers: (Vec<usize>, usize),
    /// The offsets of the close tags of [`MUSE_RAW_TAGS`].
    muse_raw_closers: [(Vec<usize>, usize); 3],
}

fn pos_slot(ch: char) -> Option<usize> {
    const CHARS: &[u8; 18] = b"<({[\n)}]>!@;'`\"#=\x7e";
    if ch.is_ascii() {
        let b = ch as u8;
        CHARS.iter().position(|&c| c == b)
    } else {
        None
    }
}

fn raw_closer_slot(ch: char) -> Option<usize> {
    match ch {
        '`' => Some(0),
        '\'' => Some(1),
        '"' => Some(2),
        _ => None,
    }
}

impl Matches {
    fn new(input: &str, format: Format) -> Self {
        let mut matches = Self::default();
        let mut chars = input.char_indices();
        let mut previous = None;
        while let Some((offset, ch)) = chars.next() {
            let tail = chars.as_str();
            if ch == '=' && tail.starts_with('=') {
                matches.equals.0.push(offset);
            }
            if ch == '_' && tail.starts_with('_') {
                matches.underscores.0.push(offset);
            }
            if let Some(slot) = pos_slot(ch) {
                matches.positions[slot].0.push(offset);
            }
            if format == Format::Muse && ch == '<' && tail.starts_with("/literal>") {
                matches.muse_literal_closers.0.push(offset);
            }
            if format == Format::Muse && ch == '<' {
                for (index, (_, close)) in MUSE_RAW_TAGS.iter().enumerate() {
                    if close.get(1..).is_some_and(|close| tail.starts_with(close)) {
                        matches.muse_raw_closers[index].0.push(offset);
                    }
                }
            }
            if format == Format::Haddock && ch == '\\' {
                match input.as_bytes().get(offset + 1) {
                    Some(b')') => matches.math_closers[0].0.push(offset),
                    Some(b']') => matches.math_closers[1].0.push(offset),
                    _ => {}
                }
            }
            if format == Format::T2t
                && let Some(slot) = raw_closer_slot(ch)
                && previous != Some(ch)
            {
                let length = 1 + tail.bytes().take_while(|&byte| byte == ch as u8).count();
                if length > 2 || length == 2 && previous.is_some_and(|c| !markup_space(c)) {
                    matches.raw_closers[slot].0.push(offset + length - 2);
                }
            }
            previous = Some(ch);
        }
        matches
    }

    fn next(&mut self, ch: char, start: usize) -> Option<usize> {
        let (positions, cursor) = self.positions.at_mut(pos_slot(ch)?);
        advance(positions, cursor, start)
    }

    fn next_underscores(&mut self, start: usize) -> Option<usize> {
        advance(&self.underscores.0, &mut self.underscores.1, start)
    }

    fn next_equals(&mut self, start: usize) -> Option<usize> {
        advance(&self.equals.0, &mut self.equals.1, start)
    }

    fn raw_close(&mut self, ch: char, start: usize) -> Option<usize> {
        let (positions, cursor) = &mut self.raw_closers[raw_closer_slot(ch)?];
        advance(positions, cursor, start)
    }
}

fn advance(positions: &[usize], cursor: &mut usize, start: usize) -> Option<usize> {
    while positions.get(*cursor).is_some_and(|&offset| offset < start) {
        *cursor += 1;
    }
    positions.get(*cursor).copied()
}

#[derive(Default)]
pub(crate) struct StrMap<'a>(Vec<(&'a str, &'a str)>);

impl<'a> StrMap<'a> {
    pub(crate) fn insert(&mut self, key: &'a str, value: &'a str) {
        if let Some((_, existing)) = self.0.iter_mut().find(|(k, _)| *k == key) {
            *existing = value;
        } else {
            self.0.push((key, value));
        }
    }

    pub(crate) fn get(&self, key: &str) -> Option<&&'a str> {
        self.0.iter().find(|(k, _)| *k == key).map(|(_, v)| v)
    }

    pub(crate) fn get_key_value(&self, key: &str) -> Option<(&&'a str, &&'a str)> {
        self.0.iter().find(|(k, _)| *k == key).map(|(k, v)| (k, v))
    }

    pub(crate) fn contains_key(&self, key: &str) -> bool {
        self.0.iter().any(|(k, _)| *k == key)
    }
}

pub(crate) struct Parser<'a> {
    pub(crate) format: Format,
    pub(crate) options: &'a ReaderOptions,
    pub(crate) limit: usize,
    pub(crate) notes: StrMap<'a>,
    pub(crate) links: StrMap<'a>,
    pub(crate) active: Vec<&'a str>,
    pub(crate) budget: usize,
    pub(crate) decode_entities: bool,
    pub(crate) t2t_macros: Option<&'a T2tMacros>,
    /// The depth of the Muse text whose line starts are the first column of
    /// a source line. Only there can a line start with an anchor.
    pub(crate) anchor_depth: Option<usize>,
    /// The byte ranges of closed inline markup at the top level of the text
    /// that [`Parser::closed_ranges`] reads.
    pub(crate) closed: Option<Vec<(usize, usize)>>,
    /// The Muse elements that [`muse_scan`] reports, at the top level of the
    /// text that it reads.
    pub(crate) scan: Option<MuseScan>,
}

/// The Muse elements of one text that can run past the end of a line.
#[derive(Debug, Default)]
pub(crate) struct MuseScan {
    /// Each `<verbatim>`, `<code>` or `<math>` tag that has no close tag in
    /// the text: its byte offset and its index in [`MUSE_RAW_TAGS`].
    pub(crate) raw: Vec<(usize, usize)>,
    /// The first `<class>` tag that has no close tag in the text.
    pub(crate) class: Option<usize>,
    /// The start of each closed `<class>`, `<verbatim>`, `<code>` or
    /// `<math>` element and the end of its close tag.
    pub(crate) pairs: Vec<(usize, usize)>,
}

/// The Muse tags whose text is not markup, with their close tags. Each runs
/// to its close tag across blank lines and blocks.
pub(crate) const MUSE_RAW_TAGS: [(&str, &str); 3] = [
    ("<verbatim>", "</verbatim>"),
    ("<code>", "</code>"),
    ("<math>", "</math>"),
];

/// Returns the Muse elements of `text` that can run past the end of a line.
pub(crate) fn muse_scan(text: &str, options: &ReaderOptions) -> MuseScan {
    let mut parser = Parser::muse(options, text.len());
    parser.scan = Some(MuseScan::default());
    let parsed = parser.parse_unresolved(text, 0, true);
    match (parsed, parser.scan) {
        (Ok(_), Some(scan)) => scan,
        _ => MuseScan::default(),
    }
}

/// Returns the byte ranges of `line` that closed Muse inline markup covers,
/// such as `<verbatim>a | b</verbatim>` or `[[a | b]]`.
pub(crate) fn muse_closed_ranges(line: &str) -> Vec<(usize, usize)> {
    Parser::muse(&ReaderOptions::default(), line.len()).closed_ranges(line, 0)
}

impl<'a> Parser<'a> {
    /// Returns a Muse parser with the default limits for a text of `size`
    /// bytes.
    fn muse(options: &'a ReaderOptions, size: usize) -> Self {
        let limits = weavon_core::Limits::default();
        Self {
            format: Format::Muse,
            options,
            limit: limits.max_nesting_depth,
            notes: Default::default(),
            links: Default::default(),
            active: Default::default(),
            budget: crate::expansion_budget(size, limits.max_input_size),
            decode_entities: true,
            t2t_macros: None,
            anchor_depth: None,
            closed: None,
            scan: None,
        }
    }
}

/// Values for the txt2tags macros.
pub(crate) struct T2tMacros {
    pub(crate) input: String,
    pub(crate) output: String,
    pub(crate) date: String,
    pub(crate) mtime: String,
}

/// Returns the spelling and length of a txt2tags macro.
pub(crate) fn t2t_macro(text: &str) -> Option<(&str, usize)> {
    let body = text.strip_prefix("%%")?;
    for name in ["infile", "outfile", "date", "mtime"] {
        if let Some((spelling, tail)) = body.split_at_checked(name.len())
            && spelling.eq_ignore_ascii_case(name)
        {
            let rest = if let Some(format) = tail.strip_prefix('(') {
                let end = format.find(['(', ')', '\n'])?;
                if end == 0 {
                    return None;
                }
                format.get(end..)?.strip_prefix(')')?
            } else {
                tail
            };
            let path = matches!(name, "infile" | "outfile");
            if rest.is_empty()
                || rest.starts_with(markup_space)
                || rest.starts_with("%%")
                || path
                    && !rest.starts_with(|ch: char| ch.is_alphanumeric() || matches!(ch, '_' | '('))
            {
                return Some((spelling, text.len() - rest.len()));
            }
        }
    }
    None
}

fn push(xs: &mut Vec<Inline>, x: Inline) {
    if let Inline::Str(text) = x {
        if let Some(Inline::Str(previous)) = xs.last_mut() {
            previous.push_str(&text);
        } else {
            xs.push(Inline::Str(text));
        }
    } else {
        if matches!(x, Inline::LineBreak) && matches!(xs.last(), Some(Inline::Space)) {
            xs.pop();
        }
        if !matches!(x, Inline::Space) || !matches!(xs.last(), Some(Inline::LineBreak)) {
            xs.push(x);
        }
    }
}

fn trim(xs: &mut Vec<Inline>, format: Format) {
    let boundary_space = |x: &Inline| {
        matches!(x, Inline::Space | Inline::SoftBreak)
            || matches!(x, Inline::LineBreak) && format != Format::Muse
    };
    while xs.last().is_some_and(boundary_space) {
        xs.pop();
    }
    let start = xs.iter().take_while(|x| boundary_space(x)).count();
    xs.drain(..start);
}

pub(crate) fn attributes(mut text: &str) -> (Attr, &str) {
    let mut attr = Attr::default();
    while let Some(ch) = text.chars().next() {
        let end = match ch {
            '(' => ')',
            '[' => ']',
            '{' => '}',
            '=' | '>' | '<' => {
                let (align, width) = if text.starts_with("<>") {
                    ("justify", 2)
                } else {
                    (
                        match ch {
                            '=' => "center",
                            '>' => "right",
                            _ => "left",
                        },
                        1,
                    )
                };
                attr.attributes.push((
                    weavon_core::shared::text_from("style"),
                    weavon_core::shared::text_owned(weavon_data::concat3(
                        "text-align:",
                        align,
                        ";",
                    )),
                ));
                text = weavon_core::shared::str_from(text, width);
                continue;
            }
            _ => break,
        };
        let Some((value, rest)) = weavon_core::shared::str_from(text, 1).split_once(end) else {
            break;
        };
        match ch {
            '(' => {
                for word in value.split_whitespace() {
                    if let Some(id) = word.strip_prefix('#') {
                        attr.id = weavon_core::shared::text_from(id);
                    } else {
                        attr.classes.push(weavon_core::shared::text_from(word));
                    }
                }
            }
            '[' => attr.attributes.push((
                weavon_core::shared::text_from("lang"),
                weavon_core::shared::text_from(value),
            )),
            '{' => attr.attributes.push((
                weavon_core::shared::text_from("style"),
                weavon_core::shared::text_owned(weavon_data::concat2(
                    value.trim_end_matches(';'),
                    ";",
                )),
            )),
            _ => {}
        }
        text = rest;
    }
    attr.classes.reverse();
    attr.attributes.reverse();
    let style_index = attr.attributes.iter().position(|(name, _)| name == "style");
    let mut style = weavon_ast::Text::default();
    attr.attributes.retain(|(name, value)| {
        if name == "style" {
            style.push_str(value);
            false
        } else {
            true
        }
    });
    if let Some(index) = style_index {
        attr.attributes
            .insert_at(index, (weavon_core::shared::text_from("style"), style));
    }
    (attr, text)
}

fn is_image(url: &str) -> bool {
    url.rsplit_once('.').is_some_and(|(_, suffix)| {
        ["png", "jpg", "jpeg", "gif", "svg", "bmp", "webp"]
            .iter()
            .any(|ext| suffix.eq_ignore_ascii_case(ext))
    })
}

pub(crate) fn markup_space(ch: char) -> bool {
    ch.is_whitespace() && ch != '\u{a0}'
}

fn inline_attributes<'a>(text: &'a str, start: usize, look: &mut Matches) -> (Attr, &'a str) {
    let mut end = start;
    while let Some(ch) = weavon_core::shared::str_from(text, end).chars().next() {
        let closer = match ch {
            '(' => ')',
            '[' => ']',
            '{' => '}',
            _ => break,
        };
        let Some(close) = look.next(closer, end + 1) else {
            break;
        };
        if look.next(ch, end + 1).is_some_and(|next| next < close)
            || look.next('\n', end + 1).is_some_and(|line| line < close)
        {
            break;
        }
        end = close + 1;
    }
    let (attr, remaining) = attributes(weavon_core::shared::str_range(text, start, end));
    (
        attr,
        weavon_core::shared::str_from(text, end - remaining.len()),
    )
}

/// Reads a Muse literal tag and returns its format and remaining text.
pub(crate) fn muse_literal_open(text: &str) -> Option<(&str, &str)> {
    let (attributes, rest) = text.strip_prefix("<literal")?.split_once('>')?;
    if attributes.is_empty() {
        return Some(("html", rest));
    }
    let style = attributes.strip_prefix(char::is_whitespace)?.trim_start();
    let style = style.strip_prefix("style=\"")?.strip_suffix('"')?;
    Some((style, rest))
}
