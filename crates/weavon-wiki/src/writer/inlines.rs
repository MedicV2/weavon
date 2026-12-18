use crate::CrateResult as Result;
use weavon_ast::slicing::EditExt as _;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::walk::query_inlines;
use weavon_ast::{Attr, Block, Inline, MathType, QuoteType, Target};
use weavon_core::shared::stringify;
use weavon_core::{Extension, FormatId, LogMessage, WrapOption};

use super::{Writer, html_attr};
use crate::Wiki;
use crate::inline::url_start;
use weavon_core::shared::{Quotes, escape_html};

impl Writer<'_> {
    pub(super) fn inlines(&mut self, items: &[Inline], depth: usize) -> Result<String> {
        self.inlines_with_edges(items, depth, self.media_trim_start, self.media_trim_end)
    }

    pub(super) fn inlines_with_edges(
        &mut self,
        items: &[Inline],
        depth: usize,
        trim_start: bool,
        trim_end: bool,
    ) -> Result<String> {
        self.depth(depth)?;
        let mut out = String::new();
        for (index, item) in items.iter().enumerate() {
            let adjacent = self.wiki == Wiki::Jira
                && (out.ends_with(|ch: char| {
                    ch.is_alphanumeric() || matches!(ch, '\u{2004}' | '\u{2005}')
                }) || matches!(items.get(index + 1), Some(Inline::Str(s)) if s.starts_with(char::is_alphanumeric)));
            if self.wiki == Wiki::Media
                && out.ends_with('[')
                && matches!(item, Inline::Link(..) | Inline::Image(..))
            {
                out.push_str("<nowiki/>");
            }
            let edges = JiraEdges {
                isolated: out.ends_with(' ')
                    && matches!(
                        items.get(index + 1),
                        Some(Inline::Space | Inline::SoftBreak)
                    ),
                last_char_before: match index.checked_sub(1).and_then(|before| items.get(before)) {
                    Some(Inline::Str(text)) => text.chars().next_back(),
                    _ => None,
                },
                first_char_after: match items.get(index + 1) {
                    Some(Inline::Str(text)) => text.chars().next(),
                    _ => None,
                },
            };
            if self.wiki == Wiki::Media && matches!(item, Inline::Space | Inline::SoftBreak) {
                let trailing_only_dropped =
                    trim_end
                        && items.get(index + 1..).unwrap_or_default().iter().all(
                            |next| match next {
                                Inline::Space | Inline::SoftBreak => true,
                                Inline::RawInline(b) => {
                                    b.0.0 != FormatId::Mediawiki && b.0.0 != FormatId::Html
                                }
                                _ => false,
                            },
                        );
                if trailing_only_dropped {
                    continue;
                }
                if !(matches!(item, Inline::SoftBreak)
                    && self.options.wrap_text == WrapOption::WrapPreserve
                    && !self.in_list)
                    && ((trim_start && out.is_empty()) || out.ends_with([' ', '\n']))
                {
                    continue;
                }
            }
            out.push_str(&self.inline(item, adjacent, edges, depth)?);
        }
        Ok(out)
    }

    fn nested_inlines(&mut self, items: &[Inline], depth: usize) -> Result<String> {
        self.inlines_with_edges(items, depth, false, false)
    }

    fn inline(
        &mut self,
        item: &Inline,
        adjacent: bool,
        edges: JiraEdges,
        depth: usize,
    ) -> Result<String> {
        Ok(match item {
            Inline::Str(text) => match self.wiki {
                Wiki::Media if text.contains("://") => weavon_data::concat3(
                    "<nowiki>",
                    &(escape_html(text, Quotes::Double)),
                    "</nowiki>",
                ),
                Wiki::Media => escape_html(text, Quotes::Double),
                Wiki::Doku => escape_doku(text),
                Wiki::Jira => escape_jira(text, edges),
                Wiki::Creole => text.to_string(),
            },
            Inline::Space => " ".into(),
            Inline::SoftBreak
                if self.options.wrap_text == WrapOption::WrapPreserve && !self.in_list =>
            {
                "\n".into()
            }
            Inline::SoftBreak => " ".into(),
            Inline::LineBreak => self.line_break().into(),
            Inline::Emph(items) => self.mark(items, ["''", "//", "_"], adjacent, depth)?,
            Inline::Strong(items) => self.mark(items, ["'''", "**", "*"], adjacent, depth)?,
            Inline::Underline(items) => self.mark(items, ["<u>", "__", "+"], adjacent, depth)?,
            Inline::Strikeout(items) => self.mark(items, ["<s>", "<del>", "-"], adjacent, depth)?,
            Inline::Superscript(items) => {
                self.mark(items, ["<sup>", "<sup>", "^"], adjacent, depth)?
            }
            Inline::Subscript(items) => {
                self.mark(items, ["<sub>", "<sub>", "~"], adjacent, depth)?
            }
            Inline::SmallCaps(items) if self.wiki == Wiki::Jira => {
                self.mark(items, ["", "", "*"], adjacent, depth)?
            }
            Inline::SmallCaps(items) => self.nested_inlines(items, depth + 1)?,
            Inline::Cite(b) => {
                let (_, items) = &**b;
                self.nested_inlines(items, depth + 1)?
            }
            Inline::Quoted(kind, items) => {
                let body = self.nested_inlines(items, depth + 1)?;
                match kind {
                    QuoteType::DoubleQuote if self.wiki == Wiki::Jira => {
                        weavon_data::concat3("\"", &body, "\"")
                    }
                    QuoteType::SingleQuote if self.wiki == Wiki::Jira => {
                        weavon_data::concat3("'", &body, "'")
                    }
                    QuoteType::DoubleQuote => weavon_data::concat3("“", &body, "”"),
                    QuoteType::SingleQuote => weavon_data::concat3("‘", &body, "’"),
                }
            }
            Inline::Code(b) => {
                let (_, text) = &**b;
                match self.wiki {
                    Wiki::Media => weavon_data::concat3(
                        "<code>",
                        &(escape_html(text, Quotes::Double)),
                        "</code>",
                    ),
                    Wiki::Doku => weavon_data::concat3("''%%", text, "%%''"),
                    Wiki::Jira => {
                        weavon_data::concat3("{{", &(escape_jira(text, JiraEdges::default())), "}}")
                    }
                    Wiki::Creole => text.to_string(),
                }
            }
            Inline::Math(kind, text) => match self.wiki {
                Wiki::Media => weavon_data::concat5(
                    "<math display=\"",
                    if *kind == MathType::DisplayMath {
                        "block"
                    } else {
                        "inline"
                    },
                    "\">",
                    text,
                    "</math>",
                ),
                Wiki::Doku => {
                    let delim = if *kind == MathType::DisplayMath {
                        "$$"
                    } else {
                        "$"
                    };
                    weavon_data::concat3(delim, text, delim)
                }
                Wiki::Jira => self.jira_math(*kind, text, depth)?,
                Wiki::Creole => text.to_string(),
            },
            Inline::RawInline(b)
                if b.0.0 == self.wiki.name()
                    || self.wiki == Wiki::Media && b.0.0 == FormatId::Html =>
            {
                b.1.to_string()
            }
            Inline::RawInline(b)
                if self.wiki == Wiki::Doku
                    && b.0.0 == FormatId::Html
                    && self.options.extensions.contains(Extension::RawHtml) =>
            {
                let (_, text) = &**b;
                weavon_data::concat3("<html>", text, "</html>")
            }
            Inline::RawInline(_) => String::new(),
            Inline::Link(b) => {
                let (attr, items, target) = &**b;
                self.link(attr, items, target, depth + 1)?
            }
            Inline::Image(b) => {
                let (attr, items, target) = &**b;
                self.image(attr, items, target, !self.in_figure, depth + 1)?
            }
            Inline::Note(blocks) => match self.wiki {
                Wiki::Media => {
                    self.media_notes = true;
                    weavon_data::concat3(
                        "<ref>",
                        self.blocks(blocks, depth + 1)?.trim_end_matches('\n'),
                        "</ref>",
                    )
                }
                Wiki::Doku => {
                    let state = self.take_doku_state();
                    let mut content = if self.in_list {
                        self.depth(depth + 1)?;
                        let mut content = String::new();
                        for block in blocks {
                            let text = self.block(block, depth + 1)?;
                            content.push_str(text.trim_end_matches('\n'));
                            content.push('\n');
                        }
                        content
                    } else {
                        self.blocks(blocks, depth + 1)?
                    };
                    content.truncate_at(content.trim_end_matches('\n').len());
                    let newlines = self.doku_note_newlines(blocks);
                    content.extend(std::iter::repeat_n('\n', newlines));
                    (self.doku_quote_depth, self.doku_list_depth) = state;
                    weavon_data::concat3("((", &content, "))")
                }
                Wiki::Jira => {
                    let index = self.notes.len();
                    self.notes.push(String::new());
                    let content = self.blocks(blocks, depth + 1)?;
                    *self.notes.at_mut(index) = content;
                    weavon_data::wrap_u64("[", (index + 1) as u64, "]")
                }
                Wiki::Creole => String::new(),
            },
            Inline::Span(b) => {
                let (attr, items) = &**b;
                let body = self.nested_inlines(items, depth + 1)?;
                match self.wiki {
                    Wiki::Media => {
                        let mut attr = attr.clone();
                        for (key, _) in &mut attr.attributes {
                            if key == "key" {
                                *key = weavon_core::shared::text_from("data-key");
                            }
                        }
                        weavon_data::concat5("<span", &(html_attr(&attr)), ">", &body, "</span>")
                    }
                    Wiki::Jira => {
                        if !attr.id.is_empty() {
                            weavon_data::concat4("{anchor:", &attr.id, "}", &body)
                        } else if let Some(color) = attr.get("color") {
                            weavon_data::concat5("{color:", color, "}", &body, "{color}")
                        } else {
                            body
                        }
                    }
                    _ => body,
                }
            }
        })
    }

    /// Returns the number of newlines before the `))` of a DokuWiki note, as
    /// in <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->. Pandoc joins the blocks of the note with a newline
    /// and keeps the newline at the end of the last block: a paragraph ends
    /// with a newline outside a list, a table or a code block also in a
    /// list. A block that gives no text adds its newlines to those before it.
    fn doku_note_newlines(&self, blocks: &[Block]) -> usize {
        let keeps = |block: &Block| match block {
            Block::RawBlock(b) => {
                b.0 == FormatId::Dokuwiki
                    || b.0 == FormatId::Html && self.options.extensions.contains(Extension::RawHtml)
            }
            Block::Div(b) => !b.1.is_empty(),
            _ => true,
        };
        let mut newlines = 0;
        for (index, block) in blocks.iter().enumerate().rev() {
            newlines += match (block, self.in_list) {
                (Block::Plain(_) | Block::RawBlock(..), _) => 0,
                (Block::Figure(..), false) => 2,
                (_, false) => 1,
                (
                    Block::Table(_)
                    | Block::CodeBlock(..)
                    | Block::HorizontalRule
                    | Block::Header(..),
                    true,
                ) => 1,
                (_, true) => 0,
            };
            if keeps(block) {
                break;
            }
            if index > 0 {
                newlines += 1;
            }
        }
        newlines
    }

    pub(super) fn line_break(&self) -> &'static str {
        match self.wiki {
            Wiki::Media => "<br />\n",
            Wiki::Doku => "\\\\\n",
            _ => "\n",
        }
    }

    fn mark(
        &mut self,
        items: &[Inline],
        marks: [&str; 3],
        adjacent: bool,
        depth: usize,
    ) -> Result<String> {
        let body = self.nested_inlines(items, depth + 1)?;
        let mark = match self.wiki {
            Wiki::Media => marks[0],
            Wiki::Doku => marks[1],
            _ => marks[2],
        };
        Ok(if let Some(tag) = mark.strip_prefix('<') {
            weavon_data::concat4(mark, &body, "</", tag)
        } else if adjacent {
            weavon_data::concat_slices(&["{", mark, "}", &body, "{", mark, "}"])
        } else {
            weavon_data::concat3(mark, &body, mark)
        })
    }

    fn link(
        &mut self,
        attr: &Attr,
        items: &[Inline],
        target: &Target,
        depth: usize,
    ) -> Result<String> {
        let nested = self.in_link;
        self.in_link = true;
        let body = self.nested_inlines(items, depth)?;
        self.in_link = nested;
        let url = if matches!(self.wiki, Wiki::Media | Wiki::Doku) {
            target.url.strip_prefix('/').unwrap_or(&target.url)
        } else {
            &target.url
        };
        let label_target = if self.wiki == Wiki::Doku {
            &target.url
        } else {
            url
        };
        let matching = matches!(items, [Inline::Str(text)] if text == label_target);
        Ok(match self.wiki {
            Wiki::Media if nested => weavon_data::concat3("<span>", &body, "</span>"),
            Wiki::Media if url_start(url) => {
                if matching {
                    url.to_owned()
                } else if body.is_empty() {
                    weavon_data::concat3("[", url, "]")
                } else {
                    weavon_data::concat5("[", url, " ", &body, "]")
                }
            }
            Wiki::Media
                if matching
                    || attr.has_class("wikilink")
                        && !body.is_empty()
                        && body.replace(' ', "_") == url =>
            {
                weavon_data::concat3("[[", url, "]]")
            }
            Wiki::Media => weavon_data::concat5("[[", url, "|", &body, "]]"),
            Wiki::Doku => {
                if url.starts_with("mailto:")
                    && let [Inline::Str(text)] = items
                {
                    weavon_data::concat3("<", text, ">")
                } else if matching {
                    target.url.to_string()
                } else {
                    weavon_data::concat5("[[", url, "|", &body, "]]")
                }
            }
            Wiki::Jira if attr.has_class("attachment") => weavon_data::concat3("[^", url, "]"),
            Wiki::Jira
                if matching
                    || body.is_empty() && !holds_raw(items, self.wiki.name())
                    || url.strip_prefix("mailto:") == Some(body.as_str()) =>
            {
                weavon_data::concat3("[", url, "]")
            }
            Wiki::Jira => weavon_data::concat5("[", &body, "|", url, "]"),
            Wiki::Creole => body,
        })
    }

    fn jira_math(&mut self, kind: MathType, tex: &str, depth: usize) -> Result<String> {
        let display = kind == MathType::DisplayMath;
        let remaining = self.depth_limit.saturating_sub(depth);
        let body = match weavon_math::to_inlines(kind, tex, remaining) {
            Ok(inlines) => self.inlines(&inlines, depth)?,
            Err(error) => {
                self.messages.push(LogMessage::CouldNotConvertTexMath(
                    weavon_core::shared::text_from(tex),
                    error.detail(tex).into(),
                ));
                let delim = if display { "$$" } else { "$" };
                let escaped = escape_jira_math(tex);
                weavon_data::concat3(delim, &escaped, delim)
            }
        };
        Ok(if display {
            weavon_data::concat3("\n", &body, "\n")
        } else {
            body
        })
    }

    pub(super) fn image(
        &mut self,
        attr: &Attr,
        alt: &[Inline],
        target: &Target,
        thumb: bool,
        depth: usize,
    ) -> Result<String> {
        let body = self.nested_inlines(alt, depth)?;
        let url = &target.url;
        let pixels = |key| {
            attr.get(key)
                .and_then(|value| image_pixels(value, self.options.dpi))
        };
        let width = pixels("width");
        let height = pixels("height");
        let size = match height {
            Some(height) => weavon_data::concat3(
                width
                    .as_deref()
                    .unwrap_or(if self.wiki == Wiki::Doku { "0" } else { "" }),
                "x",
                &height,
            ),
            None => width.unwrap_or_default(),
        };
        Ok(match self.wiki {
            Wiki::Media if url_start(url) || url.starts_with("data:") => {
                weavon_data::concat3("<nowiki></nowiki>", url, "<nowiki></nowiki>")
            }
            Wiki::Media => {
                let mut out = weavon_data::concat2("[[File:", url);
                let thumb_title = thumb.then(|| target.title.strip_prefix("fig:")).flatten();
                if thumb_title.is_some() {
                    out.push_str("|thumb|none");
                }
                if !size.is_empty() {
                    weavon_data::push3(&mut out, "|", &size, "px");
                }
                if let Some(title) = thumb_title {
                    let alt = if title.is_empty() { &body } else { title };
                    let bytes = out
                        .len()
                        .saturating_add(alt.len())
                        .saturating_add(body.len())
                        .saturating_add(5 * usize::from(!alt.is_empty()))
                        .saturating_add(usize::from(!body.is_empty()))
                        .saturating_add(2);
                    self.output_size(bytes)?;
                    if !alt.is_empty() {
                        weavon_data::push2(&mut out, "|alt=", alt);
                    }
                    if !body.is_empty() {
                        weavon_data::push2(&mut out, "|", &body);
                    }
                } else {
                    let label = if alt.is_empty() {
                        target.title.as_str()
                    } else {
                        body.as_str()
                    };
                    if !label.is_empty() {
                        weavon_data::push2(&mut out, "|", label);
                    }
                }
                out.push_str("]]");
                out
            }
            Wiki::Doku => {
                let query = if size.is_empty() {
                    String::new()
                } else {
                    weavon_data::concat2("?", &size)
                };
                let label = if target.title.is_empty() {
                    body.as_str()
                } else {
                    target.title.as_str()
                };
                let label = if label.is_empty() {
                    String::new()
                } else {
                    weavon_data::concat2("|", label)
                };
                weavon_data::concat5("{{", url, &query, &label, "}}")
            }
            Wiki::Jira if attr.has_class("thumbnail") => {
                weavon_data::concat3("!", url, "|thumbnail!")
            }
            Wiki::Jira => {
                let mut args = Vec::new();
                if !target.title.is_empty() {
                    args.push(weavon_data::concat2("title=", &(target.title)));
                }
                if !alt.is_empty() {
                    args.push(weavon_data::concat2("alt=", &(stringify(alt))));
                }
                args.extend(
                    attr.attributes
                        .iter()
                        .map(|(key, value)| weavon_data::concat3(key, "=", value)),
                );
                if args.is_empty() {
                    weavon_data::concat3("!", url, "!")
                } else {
                    weavon_data::concat5("!", url, "|", &(args.join(", ")), "!")
                }
            }
            Wiki::Creole => body,
        })
    }
}

fn image_pixels(value: &str, dpi: i64) -> Option<String> {
    let end = value
        .find(|ch: char| !ch.is_ascii_digit() && ch != '.')
        .unwrap_or(value.len());
    let (number, unit) = value.split_at(end);
    let (integer, fraction) = number.split_once('.').unwrap_or((number, "0"));
    if integer.is_empty()
        || fraction.is_empty()
        || !fraction.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let factor = weavon_ast::match_name! { unit.trim_start(),
        "" | "px" => {
            let integer = integer.trim_start_matches('0');
            return Some(if integer.is_empty() { "0" } else { integer }.into());
        },
        "in" | "inch" => 1.0,
        "cm" => 2.54,
        "mm" => 25.4,
        "pt" => 72.0,
        "pc" => 6.0,
        "em" => 96.0 / 16.5,
        _ => return None,
    };
    let pixels = weavon_data::parse_f64(number)? / factor * dpi as f64;
    pixels.is_finite().then(|| format!("{}", pixels.floor()))
}

pub(super) fn jira_args(attr: &Attr) -> String {
    if attr.attributes.is_empty() {
        return String::new();
    }
    let args: Vec<_> = attr
        .attributes
        .iter()
        .map(|(key, value)| weavon_data::concat3(key, "=", value))
        .collect();
    weavon_data::concat2(":", &(args.join("|")))
}

pub(super) fn escape_doku(text: &str) -> String {
    let url = text.contains("://");
    let mut out = String::new();
    let mut at = 0;
    while at < text.len() {
        let tail = weavon_core::shared::str_from(text, at);
        if ["**", "//", "__", "''", "[[", "{{", "%%", "(("]
            .iter()
            .any(|mark| tail.starts_with(mark))
            && !url
        {
            weavon_data::push3(&mut out, "%%", weavon_core::shared::str_to(tail, 2), "%%");
            at += 2;
        } else if let Some(ch) = tail.chars().next() {
            out.push(ch);
            at += ch.len_utf8();
        }
    }
    out
}

fn escape_jira_math(tex: &str) -> String {
    let mut out = String::new();
    for (index, ch) in tex.char_indices() {
        let rest = weavon_core::shared::str_from(tex, index);
        let previous = weavon_core::shared::str_to(tex, index).chars().next_back();
        let follows_escape =
            previous.is_some_and(|c| c.is_whitespace() || matches!(c, '{' | '}' | '('));
        if ch == '\\' && (follows_escape || previous == Some('\\') || rest.starts_with("\\\\")) {
            out.push_str("&bsol;");
            continue;
        }
        let mark = matches!(ch, '_' | '+' | '-' | '^' | '*' | '~' | '!' | '&' | '|');
        let emoticon = [
            "()", "(x)", "(X)", "(/)", "(y)", "(n)", "(i)", "(a)", "(-)", "(+)", "(!)", "(?)",
            ":P", ":D", ":)", ":(", ";)",
        ]
        .iter()
        .any(|face| rest.starts_with(face));
        let next = weavon_core::shared::str_from(rest, ch.len_utf8())
            .chars()
            .next();
        if matches!(ch, '{' | '}' | '[')
            || ch == ']' && !previous.is_some_and(char::is_whitespace)
            || mark
                && (follows_escape && !next.is_some_and(char::is_whitespace)
                    || previous.is_some_and(|c| "_+-^*~!&|".contains(c))
                    || next.is_some_and(|c| "_+-^*~!&|{}".contains(c)))
            || emoticon
        {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

#[derive(Clone, Copy, Default)]
struct JiraEdges {
    isolated: bool,
    last_char_before: Option<char>,
    first_char_after: Option<char>,
}

/// Pandoc reads an ASCII space as the end of a word, but other white space
/// as a character of the word.
fn jira_plain_neighbor(ch: char) -> bool {
    ch != ' ' && !"_+-^*~!&|[]{}\\(?;:".contains(ch)
}

fn escape_jira(text: &str, edges: JiraEdges) -> String {
    const FACES: [&str; 10] = [
        ":P", ":D", ":)", ":(", ";)", "(/)", "(x)", "(y)", "(n)", "(i)",
    ];
    let mut out = String::new();
    let mut previous = edges.last_char_before;
    let mut chars = text.char_indices().peekable();
    while let Some((at, ch)) = chars.next() {
        if matches!(ch, ':' | ';' | '(')
            && let Some(face) = FACES.iter().find(|face| {
                weavon_core::shared::str_from(text, at)
                    .strip_prefix(**face)
                    .is_some_and(|rest| !rest.starts_with(char::is_alphanumeric))
            })
        {
            out.push('\\');
            out.push_str(face);
            for _ in 1..face.len() {
                previous = chars.next().map(|(_, ch)| ch);
            }
            continue;
        }
        let next = chars.peek().map(|&(_, ch)| ch).or(edges.first_char_after);
        let plain = (edges.isolated && text.len() == 1)
            || previous == Some(' ') && next == Some(' ')
            || previous.is_some_and(jira_plain_neighbor) && next.is_some_and(jira_plain_neighbor);
        if ch == '\\' && !plain {
            out.push_str("&bsol;");
        } else {
            let mark = "_+-^*~!&|[](".contains(ch);
            if matches!(ch, '{' | '}') || mark && !plain {
                out.push('\\');
            }
            out.push(ch);
        }
        previous = Some(ch);
    }
    out
}

fn holds_raw(items: &[Inline], format: &str) -> bool {
    let mut found = false;
    for item in items {
        query_inlines(item, |inline| {
            found |= matches!(inline, Inline::RawInline(raw) if raw.0.0 == format);
        });
    }
    found
}
