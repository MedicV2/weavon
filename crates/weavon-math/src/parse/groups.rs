use weavon_ast::SortCold as _;
use weavon_ast::Text;

use super::commands::{delimiter_command, lookup_size, sym};
use super::failure::{Braces, Expect, Follow, Lead, Parsed, RowStart};
use super::{Parser, Stop, char_text, is_tex_space, quoted, single};
use crate::symbols::{is_delimiter, is_sized_delimiter};
use crate::tree::{Aligns, Exp, Row};

struct Environment {
    open: Option<&'static str>,
    close: Option<&'static str>,
    aligns: Aligns,
}

fn environment(name: &str) -> Option<Environment> {
    let (open, close, aligns) = weavon_ast::match_name! { name,
        "matrix" | "smallmatrix" | "gather" | "gathered" | "multline" => {
            (None, None, Aligns::All("center"))
        },
        "pmatrix" => (Some("("), Some(")"), Aligns::All("center")),
        "bmatrix" => (Some("["), Some("]"), Aligns::All("center")),
        "Bmatrix" => (Some("{"), Some("}"), Aligns::All("center")),
        "vmatrix" => (Some("\u{2223}"), Some("\u{2223}"), Aligns::All("center")),
        "Vmatrix" => (Some("\u{2225}"), Some("\u{2225}"), Aligns::All("center")),
        "cases" => (Some("{"), None, Aligns::FirstRow("left")),
        "aligned" | "align" | "split" | "alignat" | "alignedat" => (None, None, Aligns::Pairs),
        "eqnarray" => (None, None, Aligns::Cycle(&["right", "center", "left"])),
        "flalign" => (None, None, Aligns::Cycle(&["left", "right"])),
        _ => return None,
    };
    Some(Environment {
        open,
        close,
        aligns,
    })
}

/// The environments that the oracle knows.
const ENVIRONMENTS: [&str; 22] = [
    "Bmatrix",
    "Vmatrix",
    "align",
    "alignat",
    "aligned",
    "alignedat",
    "array",
    "bmatrix",
    "cases",
    "eqnarray",
    "equation",
    "flalign",
    "flaligned",
    "gather",
    "gathered",
    "matrix",
    "multline",
    "multlined",
    "pmatrix",
    "smallmatrix",
    "split",
    "vmatrix",
];

pub(super) enum Delimiter {
    Missing,
    Invisible,
    Visible(Text),
}

impl Delimiter {
    fn into_visible(self) -> Option<Text> {
        match self {
            Self::Missing | Self::Invisible => None,
            Self::Visible(text) => Some(text),
        }
    }
}

/// Reports whether `chars` holds `\NAME` at `at`, and no more letters.
pub(super) fn word_at(chars: &[char], at: usize, name: &str) -> bool {
    let mut i = at + 1;
    for c in name.chars() {
        if chars.get(i) != Some(&c) {
            return false;
        }
        i += 1;
    }
    !chars.get(i).is_some_and(|c| c.is_alphabetic())
}

/// The place of each `\lVert` that has its `\rVert` in the same group.
pub(super) fn paired_bars(chars: &[char]) -> Vec<usize> {
    let mut open: Vec<(usize, usize)> = Vec::new();
    let mut paired = Vec::new();
    let mut level = 0usize;
    let mut i = 0;
    while let Some(&c) = chars.get(i) {
        match c {
            '{' => level += 1,
            '}' => {
                level = level.saturating_sub(1);
                while open.last().is_some_and(|(_, at)| *at > level) {
                    open.pop();
                }
            }
            '%' => {
                while chars.get(i).is_some_and(|c| *c != '\n') {
                    i += 1;
                }
            }
            '\\' if word_at(chars, i, "lVert") => open.push((i, level)),
            '\\' if word_at(chars, i, "rVert") => {
                if open.last().is_some_and(|(_, at)| *at == level)
                    && let Some((place, _)) = open.pop()
                {
                    paired.push(place);
                }
            }
            '\\' => i += 1,
            _ => {}
        }
        i += 1;
    }
    paired.sort_cold();
    paired
}

impl Parser {
    pub(super) fn size(&self, name: &str) -> Option<&'static str> {
        let base = name
            .strip_suffix(['l', 'r'])
            .filter(|base| lookup_size(base).is_some())
            .unwrap_or(name);
        lookup_size(base)
    }

    /// The delimiter after `\big` and the other size commands.
    pub(super) fn sized(&mut self, name: &str, percent: &'static str) -> Parsed<Exp> {
        self.skip_space()?;
        let delimiter = match self.peek() {
            Some('(' | ')' | '[' | ']' | '|' | '/' | '.' | '+' | '<' | '>') => self.atom()?,
            Some('\\') => {
                self.pos += 1;
                let command = self.control_name()?;
                match delimiter_command(&command, is_sized_delimiter) {
                    Some((class, text)) => sym(class, text),
                    None => return self.not_a_delimiter(),
                }
            }
            _ => {
                let found = weavon_ast::join_text!("unexpected control sequence \\", name);
                return self.fail_expect(&found, Expect::SizedDelimiter);
            }
        };
        Ok(Exp::Sized(percent, Box::new(delimiter)))
    }

    /// The failure after a control sequence that is not a delimiter. The
    /// oracle reports the character after it.
    fn not_a_delimiter<T>(&mut self) -> Parsed<T> {
        self.skip_plain_space();
        self.fail_at_cursor(Expect::Space)
    }

    pub(super) fn delimiter(&mut self, strict: bool) -> Parsed<Delimiter> {
        self.skip_space()?;
        let start = self.pos;
        let Some(c) = self.peek() else {
            return Ok(Delimiter::Missing);
        };
        self.pos += 1;
        let text = match c {
            '.' => return Ok(Delimiter::Invisible),
            '(' | ')' | '[' | ']' | '|' => char_text(c),
            '<' => Text::const_new("\u{27e8}"),
            '>' => Text::const_new("\u{27e9}"),
            '\\' => {
                let name = self.control_name()?;
                match delimiter_command(&name, is_delimiter) {
                    Some((_, text)) => Text::new(text),
                    None if strict => return self.not_a_delimiter(),
                    None => {
                        self.pos = start;
                        return Ok(Delimiter::Missing);
                    }
                }
            }
            _ => {
                self.pos = start;
                return Ok(Delimiter::Missing);
            }
        };
        Ok(Delimiter::Visible(text))
    }

    pub(super) fn fenced(&mut self) -> Parsed<Option<Exp>> {
        let open = self.delimiter(true)?;
        if matches!(open, Delimiter::Missing) {
            return Ok(None);
        }
        self.fence_body(open, false).map(Some)
    }

    /// `\left` in a table cell after `&`, after its name. The oracle reports
    /// a failed opening delimiter at `start`, the start of `\left`.
    pub(super) fn later_cell_fence(&mut self, start: usize) -> Parsed<Exp> {
        let open = match self.delimiter(true) {
            Ok(Delimiter::Missing) => {
                self.pos = start;
                return self.fail_at_cursor(Expect::LaterCell);
            }
            Ok(open) => open,
            Err(failure) => return self.cell_end_at(start, failure),
        };
        self.fence_body(open, true)
    }

    /// The body and the closing delimiter of `\left` after `open`.
    fn fence_body(&mut self, open: Delimiter, later: bool) -> Parsed<Exp> {
        let body = self.list(Stop::Right { later })?;
        let close = if self.at_word("right") {
            self.pos += "\\right".len();
            let close = self.delimiter(true)?;
            if matches!(close, Delimiter::Missing) {
                return self.fail_at_cursor(Expect::Delimiter);
            }
            close.into_visible()
        } else {
            None
        };
        Ok(Exp::Fenced {
            open: open.into_visible(),
            body,
            close,
        })
    }

    /// A `\middle` delimiter, after the backslash. `later`: the `\left` is in
    /// a table cell after `&`, and the oracle reports a failure at `\middle`.
    pub(super) fn middle(&mut self, later: bool) -> Parsed<Exp> {
        let start = self.pos;
        self.pos += "\\middle".len();
        let after = self.pos;
        let delimiter = match self.delimiter(false) {
            Ok(Delimiter::Missing) => {
                self.pos = after;
                self.unknown("middle")
            }
            Ok(Delimiter::Invisible) => Ok(Text::default()),
            Ok(Delimiter::Visible(text)) => Ok(text),
            Err(failure) => Err(failure),
        };
        match delimiter {
            Ok(text) => Ok(Exp::Middle(text)),
            Err(failure) if later => self.cell_end_at(start, failure),
            Err(failure) => Err(failure),
        }
    }

    /// `\begin{name} ... \end{name}` after `\begin`.
    pub(super) fn begin(&mut self) -> Parsed<Option<Exp>> {
        self.skip_space()?;
        if self.peek() != Some('{') {
            return self.fail_expect(
                "unexpected control sequence \\begin",
                Expect::Follow {
                    letter: false,
                    next: Follow::Brace,
                },
            );
        }
        self.pos += 1;
        let spaced = self.skip_white_space();
        let name_start = self.pos;
        // The oracle reads the longest name that it knows.
        let Some(&base) = ENVIRONMENTS
            .iter()
            .filter(|name| self.at_text(name))
            .max_by_key(|name| name.len())
        else {
            return self.fail_at_cursor(Expect::Environment { spaced });
        };
        self.pos += base.len();
        self.environment_name_end()?;
        if base == "equation" {
            return self.equation().map(Some);
        }
        let (environment, array) = match (base, environment(base)) {
            ("array", _) => (
                Environment {
                    open: None,
                    close: None,
                    aligns: self.array_columns()?,
                },
                true,
            ),
            (_, Some(environment)) => (environment, false),
            (_, None) => {
                self.pos = name_start;
                return self.fail("this environment has no conversion");
            }
        };
        if !array && matches!(base, "alignat" | "alignedat") {
            self.expect_brace()?;
            self.raw_group()?;
        }
        let spaced_size = array || base == "eqnarray";
        let opening = !array && !matches!(base, "alignat" | "alignedat");
        let rows = self.rows(
            Stop::Cell {
                later: false,
                opening,
            },
            spaced_size,
        )?;
        self.end(base)?;
        let table = Exp::Table {
            aligns: environment.aligns,
            rows,
            cells_in_mrow: false,
        };
        if environment.open.is_none() && environment.close.is_none() {
            return Ok(Some(table));
        }
        Ok(Some(Exp::Fenced {
            open: environment.open.map(Text::const_new),
            body: vec![table],
            close: environment.close.map(Text::const_new),
        }))
    }

    /// The body of `equation` and its `\end`.
    fn equation(&mut self) -> Parsed<Exp> {
        let start = self.pos;
        let items = self.list(Stop::Equation)?;
        // The body is empty when it holds only what the oracle skips. An
        // empty group is an item, but the list drops it.
        let end = self.pos;
        self.pos = start;
        self.skip_space()?;
        let empty = self.pos == end;
        self.pos = end;
        if self.peek() == Some('&') {
            let expect = if empty {
                Expect::EquationStart
            } else {
                Expect::EquationAfter
            };
            return self.fail_expect("unexpected \"&\"", expect);
        }
        if let Some(len) = self.row_end_len() {
            self.pos += len;
            return self.equation_break(len == 2);
        }
        if empty {
            if !self.at_word("end") {
                return self.unexpected();
            }
            self.pos += "\\end".len();
            return self.equation_break(false);
        }
        self.end("equation")?;
        Ok(single(items))
    }

    /// The failure of the oracle after a row end in `equation`, or after the
    /// `\end` of an empty `equation`. It reads the white space after it, and
    /// the size in brackets after `\\` (`option`).
    fn equation_break<T>(&mut self, option: bool) -> Parsed<T> {
        let after = self.pos;
        self.skip_space()?;
        let mut next = if option {
            Follow::Option
        } else {
            Follow::Nothing
        };
        if option && self.peek() == Some('[') {
            self.pos += 1;
            self.list(Stop::Bracket)?;
            self.skip_space()?;
            next = Follow::Nothing;
        }
        let letter = !option && self.pos == after;
        self.fail_expect("unexpected '\\n'", Expect::Follow { letter, next })
    }

    /// The end of the name of an environment: an optional `*`, white space
    /// and the closing brace.
    fn environment_name_end(&mut self) -> Parsed<()> {
        let star = self.peek() == Some('*');
        if star {
            self.pos += 1;
        }
        let spaced = self.skip_white_space();
        if self.peek() == Some('}') {
            self.pos += 1;
            return Ok(());
        }
        let expect = if spaced {
            r#"space or "}""#
        } else if star {
            r#"white space or "}""#
        } else {
            r#""*", white space or "}""#
        };
        self.fail_at_cursor(Expect::Bare(expect))
    }

    /// Skips white space and reports whether there was some.
    pub(super) fn skip_white_space(&mut self) -> bool {
        let start = self.pos;
        self.skip_plain_space();
        self.pos > start
    }

    /// Reports whether the text at the cursor starts with `text`.
    fn at_text(&self, text: &str) -> bool {
        text.chars()
            .enumerate()
            .all(|(i, c)| self.chars.get(self.pos + i) == Some(&c))
    }

    pub(super) fn expect_brace(&mut self) -> Parsed<()> {
        self.skip_space()?;
        if self.peek() == Some('{') {
            return Ok(());
        }
        self.fail_at_cursor(Expect::Columns)
    }

    /// The rows of a table up to `\end` (for `Stop::Cell`) or to the closing
    /// brace. The size `[...]` of a row end can come after comments, and
    /// after white space when `spaced_size` is set (`array`, `eqnarray`).
    pub(super) fn rows(&mut self, stop: Stop, spaced_size: bool) -> Parsed<Vec<Row>> {
        let mut rows = Vec::new();
        let mut row = Vec::new();
        loop {
            let cell = if let Stop::Cell { opening, .. } = stop {
                self.list(Stop::Cell {
                    later: !row.is_empty(),
                    opening: opening && rows.is_empty() && row.is_empty(),
                })?
            } else {
                self.substack_line(rows.is_empty())?
            };
            row.push(cell);
            match self.peek() {
                Some('&') if matches!(stop, Stop::Cell { .. }) => self.pos += 1,
                Some('\\') if self.row_end_len().is_some() => {
                    self.pos += self.row_end_len().unwrap_or(2);
                    let after = self.pos;
                    loop {
                        match self.peek() {
                            Some('%') => {
                                while self.peek().is_some_and(|c| c != '\n') {
                                    self.pos += 1;
                                }
                                self.pos += 1;
                            }
                            Some(c) if spaced_size && is_tex_space(c) => self.pos += 1,
                            _ => break,
                        }
                    }
                    if self.peek() != Some('[') {
                        self.pos = after;
                    } else {
                        while self.peek().is_some_and(|c| c != ']') {
                            self.pos += 1;
                        }
                        self.pos += 1;
                    }
                    rows.push(std::mem::take(&mut row));
                }
                Some('}') if stop == Stop::Brace => {
                    self.pos += 1;
                    break;
                }
                _ => break,
            }
        }
        rows.push(row);
        Ok(rows)
    }

    /// What comes before the first cell of a row, as the oracle names it at
    /// the start of the cell. `before`: the place before what the cell
    /// skipped last.
    pub(super) fn row_start(&self, opening: bool, before: usize) -> RowStart {
        let done = self.chars.get(..before).unwrap_or_default();
        let skipped = self.chars.get(before..self.pos).unwrap_or_default();
        let word = |name: &str| {
            let name: Vec<char> = name.chars().collect();
            done.ends_with(&name)
        };
        if opening {
            RowStart::Opening
        } else if skipped.is_empty() && (word("\\hline") || word("\\cr")) {
            RowStart::Word
        } else if word("\\\\") && only_comments(skipped) {
            RowStart::RowEnd
        } else {
            RowStart::Skip
        }
    }

    /// One line of `\substack`: the items up to `\\` or the closing brace.
    /// `first`: the line is the first line.
    fn substack_line(&mut self, first: bool) -> Parsed<Vec<Exp>> {
        self.enter()?;
        let mut items = Vec::new();
        loop {
            let starts_with_space = self.peek().is_some_and(is_tex_space);
            self.skip_space()?;
            let found = match self.peek() {
                Some('}') => break,
                Some('\\') if self.row_end_len().is_some() => break,
                Some('\\')
                    if self.style_switch(Stop::Cell {
                        later: false,
                        opening: false,
                    })? =>
                {
                    continue;
                }
                None => "unexpected eof".to_string(),
                Some(c @ ('&' | '$' | '#' | '"')) => {
                    weavon_ast::join_text!("unexpected ", quoted(c))
                }
                Some(_) => {
                    items.push(self.scripted()?);
                    continue;
                }
            };
            let lead = match (items.is_empty(), first, starts_with_space) {
                (false, _, _) => Lead::After,
                (true, false, _) => Lead::AfterRow,
                (true, true, true) => Lead::SpacedStart,
                (true, true, false) => Lead::Start,
            };
            return self.fail_expect(
                &found,
                Expect::Braced {
                    lead,
                    braces: Braces::Substack,
                },
            );
        }
        self.depth -= 1;
        Ok(items)
    }

    /// `\end{name}` at the cursor, for the environment `name` without its
    /// star. The oracle does not compare the stars.
    pub(super) fn end(&mut self, name: &str) -> Parsed<()> {
        if !self.at_word("end") {
            return self.unexpected();
        }
        self.pos += "\\end".len();
        let after_name = self.pos;
        self.skip_space()?;
        if self.peek() != Some('{') {
            return self.fail_at_cursor(Expect::Follow {
                letter: self.pos == after_name,
                next: Follow::Brace,
            });
        }
        self.pos += 1;
        let spaced = self.skip_white_space();
        let start = self.pos;
        let same = name
            .chars()
            .zip(self.chars.get(start..).unwrap_or_default())
            .take_while(|(a, b)| a == *b)
            .count();
        if same == 0 {
            let space = if spaced { "space" } else { "white space" };
            let found = self.found();
            return self.fail(format!("{found}\n  expecting {space} or \"{name}\""));
        }
        if same < name.len() {
            // The oracle names the first other character, at the start of
            // the name.
            self.pos = start + same;
            let found = self.found();
            self.pos = start;
            return self.fail(weavon_ast::join_text!(
                found,
                "\n  expecting \"",
                name,
                "\""
            ));
        }
        self.pos += name.len();
        self.environment_name_end()
    }
}

/// Reports whether `text` holds only comments, each with its line end.
fn only_comments(text: &[char]) -> bool {
    let mut comment = false;
    text.iter().all(|&c| {
        let inside = comment || c == '%';
        comment = inside && c != '\n';
        inside
    })
}
