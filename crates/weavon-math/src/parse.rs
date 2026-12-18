//! The TeX math parser.

mod arguments;
mod columns;
mod commands;
mod failure;
mod groups;
mod hspace;
mod num;
mod operators;
mod text;
mod text_commands;

use weavon_ast::Text;

use self::commands::sym;
use self::failure::{Braces, Expect, Follow, Lead, ParseFailure, Parsed, expecting};
use self::groups::word_at;
use self::operators::{classed, compound_operator};
use crate::macros;
use crate::tree::{Class, Exp};

/// The renderers that read a tree. Pandoc drops some items that TeX
/// typesets, so the two trees differ there.
#[derive(Clone, Copy)]
pub(crate) enum Target {
    /// The writers that match Pandoc: MathML, OMML, Typst, eqn, StarMath and
    /// the inline list.
    Writers,
    /// The SVG renderer and the formula layout of the embedded PDF engine.
    Layout,
}

/// Where a list of expressions ends.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stop {
    End,
    Brace,
    Bracket,
    /// The `\right` that closes `\left`. `later`: the `\left` is an item of
    /// a table cell after `&`, and the oracle reads the body like that cell.
    Right {
        later: bool,
    },
    /// The end of a table cell: `&`, `\\` or `\end`. `later`: the cell
    /// comes after `&`. `opening`: the cell is the first cell of an
    /// environment without a column description, before any `\hline`.
    Cell {
        later: bool,
        opening: bool,
    },
    /// The end of the body of `equation`: `&`, `\\` or `\end`.
    Equation,
    /// The `$` that ends math in text.
    Dollar,
    /// The `\)` that ends math in text.
    MathClose,
    /// The `\rVert` that closes `\lVert`.
    Bars,
    /// The `}` that closes the argument of `\operatorname`.
    OperatorName,
}

/// An infix fraction command, for example `\\over`.
struct Infix {
    name: &'static str,
    /// The delimiters around the fraction.
    fence: Option<(&'static str, &'static str)>,
    /// The fraction has a line.
    line: bool,
}

const fn infix(
    name: &'static str,
    fence: Option<(&'static str, &'static str)>,
    line: bool,
) -> Infix {
    Infix { name, fence, line }
}

static INFIX: &[Infix] = &[
    infix("over", None, true),
    infix("atop", None, false),
    infix("choose", Some(("(", ")")), false),
    infix("brace", Some(("{", "}")), false),
    infix("brack", Some(("[", "]")), false),
];

/// The style commands. In a list they change nothing in the output.
const STYLES: &[&str] = &[
    "displaystyle",
    "scriptscriptstyle",
    "scriptstyle",
    "textstyle",
];

/// Function names that take their scripts above and below in display math.
const LIMIT_FUNCS: &[&str] = &[
    "Pr", "det", "gcd", "inf", "lim", "liminf", "limsup", "max", "min", "sup",
];

/// The nesting levels that one command counts. The function that reads a
/// command uses much more stack than the function that reads a group. With
/// this number, the deepest nesting at the default limit of 128 levels fits
/// in a stack of 1 MB in a debug build.
const COMMAND_LEVELS: usize = 4;

/// The failure of a formula that nests deeper than the limit.
const TOO_DEEP: &str = "maximum nesting depth exceeded";

#[cfg(test)]
thread_local! {
    /// The number of characters that the parser read on this thread: the
    /// step count of the time tests.
    pub(crate) static PEEKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Parses a TeX math formula for `target`. Nesting deeper than `max_depth`
/// is a failure.
pub(crate) fn parse(tex: &str, max_depth: usize, target: Target) -> Parsed<Vec<Exp>> {
    let mut parser = Parser {
        chars: macros::expand(tex),
        pos: 0,
        depth: 0,
        max_depth,
        paired_bars: None,
        target,
    };
    parser.list(Stop::End)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScriptSide {
    Sub,
    Sup,
}

impl ScriptSide {
    fn apply(self, base: Exp, arg: Exp, other: Option<Exp>, limits: Option<bool>) -> Exp {
        let (sub, sup) = match self {
            Self::Sub => (Some(arg), other),
            Self::Sup => (other, Some(arg)),
        };
        Exp::Scripts {
            base: Box::new(base),
            sub: sub.map(Box::new),
            sup: sup.map(Box::new),
            limits,
        }
    }
}

#[derive(Clone, Copy)]
enum ScriptMarker {
    Argument(ScriptSide),
    Prime,
}

impl ScriptMarker {
    fn side(self) -> ScriptSide {
        match self {
            Self::Argument(side) => side,
            Self::Prime => ScriptSide::Sup,
        }
    }
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
    depth: usize,
    max_depth: usize,
    /// The place of each `\lVert` that has its `\rVert`, in rising order.
    /// The parser finds the places when it reads the first `\lVert`.
    paired_bars: Option<Vec<usize>>,
    target: Target,
}

/// Reports whether the oracle reads `c` as white space: the line and
/// paragraph separators and U+0085 are not white space there.
pub(crate) fn is_tex_space(c: char) -> bool {
    c.is_whitespace() && !matches!(c, '\u{85}' | '\u{2028}' | '\u{2029}')
}

/// The names of the control characters in the messages of the oracle.
const ESCAPES: [&str; 32] = [
    "NUL", "SOH", "STX", "ETX", "EOT", "ENQ", "ACK", "a", "b", "t", "n", "v", "f", "r", "SO", "SI",
    "DLE", "DC1", "DC2", "DC3", "DC4", "NAK", "SYN", "ETB", "CAN", "EM", "SUB", "ESC", "FS", "GS",
    "RS", "US",
];

/// The name of a control character in a message of the oracle.
fn escape(c: char) -> Option<&'static str> {
    match c {
        '\u{7f}' => Some("DEL"),
        c => ESCAPES.get(c as usize).copied(),
    }
}

/// Reports whether `c` cannot stand in a list or as a script.
fn is_stray(c: char) -> bool {
    matches!(c, '}' | '&' | '$' | '#' | '"') || (escape(c).is_some() && !is_tex_space(c))
}

/// A character as the oracle shows it in a message.
fn quoted(c: char) -> String {
    match (c, escape(c)) {
        ('\\', _) => "\"\\\\\"".to_string(),
        ('"', _) => "\"\\\"\"".to_string(),
        (_, Some(name)) => weavon_ast::join_text!("\"\\", name, "\""),
        (c, None) => weavon_ast::join_text!("\"", c, "\""),
    }
}

/// A character as the oracle shows it in a message at the top level.
fn char_literal(c: char) -> String {
    match escape(c) {
        Some(name) => weavon_ast::join_text!("'\\", name, "'"),
        None => weavon_ast::join_text!("'", c, "'"),
    }
}

pub(super) fn char_text(c: char) -> Text {
    let mut buf = [0u8; 4];
    Text::new(c.encode_utf8(&mut buf))
}

fn primes(count: usize) -> Text {
    let mut text = Text::default();
    for _ in 0..count / 4 {
        text.push('\u{2057}');
    }
    text.push_str(match count % 4 {
        1 => "\u{2032}",
        2 => "\u{2033}",
        3 => "\u{2034}",
        _ => "",
    });
    text
}

impl Parser {
    fn fail<T>(&self, message: impl Into<String>) -> Parsed<T> {
        Err(ParseFailure::new(self.pos, message.into()))
    }

    #[cold]
    #[inline(never)]
    fn fail_expect<T>(&self, found: &str, expect: Expect) -> Parsed<T> {
        Err(ParseFailure::new(
            self.pos,
            format!("{found}\n  {}", expecting(expect)),
        ))
    }

    /// The failure that names the character at the cursor.
    #[cold]
    #[inline(never)]
    fn fail_at_cursor<T>(&self, expect: Expect) -> Parsed<T> {
        self.fail_expect(&self.found(), expect)
    }

    /// The `unexpected` line for the character at the cursor.
    fn found(&self) -> String {
        match self.peek() {
            None => "unexpected eof".to_string(),
            Some(c) => weavon_ast::join_text!("unexpected ", quoted(c)),
        }
    }

    fn unexpected<T>(&self) -> Parsed<T> {
        match self.peek() {
            None => self.fail("unexpected eof"),
            Some(c) => self.fail(weavon_ast::join_text!("unexpected '", c, "'")),
        }
    }

    fn text(&self, start: usize) -> Text {
        self.chars
            .get(start..self.pos)
            .map(|cs| cs.iter().copied().collect())
            .unwrap_or_default()
    }

    fn peek(&self) -> Option<char> {
        #[cfg(test)]
        PEEKS.with(|peeks| peeks.set(peeks.get() + 1));
        self.chars.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<char> {
        #[cfg(test)]
        PEEKS.with(|peeks| peeks.set(peeks.get() + 1));
        self.chars.get(self.pos + offset).copied()
    }

    /// Skips white space, comments and the commands that the oracle reads as
    /// white space. A `\tag` or `\label` without its argument fails.
    fn skip_space(&mut self) -> Parsed<()> {
        // Each `\tag` (`true`) and `\label` that waits for its argument, with
        // the place after its name. The oracle skips more before the argument.
        let mut waiting = Vec::new();
        loop {
            match self.peek() {
                Some(c) if is_tex_space(c) => self.pos += 1,
                Some('%') => {
                    while self.peek().is_some_and(|c| c != '\n') {
                        self.pos += 1;
                    }
                }
                Some('\\') if self.at_word("nonumber") => self.pos += 9,
                Some('\\') if self.at_word("allowbreak") => self.pos += 11,
                Some('\\') if self.at_word("tag") => {
                    self.pos += 4;
                    waiting.push((true, self.pos));
                }
                Some('\\') if self.at_word("label") => {
                    self.pos += 6;
                    waiting.push((false, self.pos));
                }
                _ => match waiting.pop() {
                    Some((tag, after_name)) => self.label_argument(tag, after_name)?,
                    None => return Ok(()),
                },
            }
        }
    }

    /// The argument of `\tag` (`tag`) or `\label` in braces. `\tag` can have
    /// a star before it.
    fn label_argument(&mut self, tag: bool, after_name: usize) -> Parsed<()> {
        let star = tag && self.peek() == Some('*');
        if star {
            self.pos += 1;
        }
        if self.peek() != Some('{') {
            if star {
                return self.fail_at_cursor(Expect::Bare(r#""{""#));
            }
            let next = if tag {
                Follow::StarOrBrace
            } else {
                Follow::Brace
            };
            let letter = self.pos == after_name;
            return self.fail_at_cursor(Expect::Follow { letter, next });
        }
        while let Some(c) = self.peek() {
            self.pos += 1;
            if c == '}' {
                return Ok(());
            }
        }
        self.fail_at_cursor(Expect::Bare(r#"white space or "}""#))
    }

    fn enter(&mut self) -> Parsed<()> {
        if self.depth >= self.max_depth {
            return self.fail(TOO_DEEP);
        }
        self.depth += 1;
        Ok(())
    }

    /// Reports whether the input at the cursor is `\NAME` and no more letters.
    fn at_word(&self, name: &str) -> bool {
        word_at(&self.chars, self.pos, name)
    }

    /// The length of the style command at the cursor, with its backslash.
    fn style_command(&self) -> Option<usize> {
        STYLES
            .iter()
            .find(|name| self.at_word(name))
            .map(|name| name.len() + 1)
    }

    /// Reads a style command at the cursor in a list. The oracle writes no
    /// element for it, and the rest of the list is read as if it were not
    /// there. A second style command, or the end of the list, directly after
    /// it is a failure. `false`: no style command is at the cursor.
    fn style_switch(&mut self, stop: Stop) -> Parsed<bool> {
        let Some(len) = self.style_command() else {
            return Ok(false);
        };
        self.pos += len;
        let after_name = self.pos;
        self.skip_space()?;
        if let Some(len) = self.style_command() {
            let name = self
                .chars
                .get(self.pos + 1..self.pos + len)
                .unwrap_or_default();
            let name: String = name.iter().collect();
            self.pos += len;
            return self.unknown(&name);
        }
        if self.at_list_end(stop) {
            let expect = if self.pos == after_name {
                Expect::Style
            } else {
                Expect::SpacedStyle
            };
            return match self.peek() {
                None => self.fail_expect("unexpected eof", expect),
                // The oracle reads the command that ends the list as the
                // item after the style command.
                Some('\\') => {
                    let start = self.pos;
                    self.pos += 1;
                    self.command()?;
                    self.pos = start;
                    self.unexpected()
                }
                Some(c) => {
                    self.fail_expect(&weavon_ast::join_text!("unexpected ", quoted(c)), expect)
                }
            };
        }
        Ok(true)
    }

    /// Length of a row-ending separator at the cursor: `\\` (2) or `\cr` (3).
    pub(super) fn row_end_len(&self) -> Option<usize> {
        if self.peek() == Some('\\') && self.peek_at(1) == Some('\\') {
            Some(2)
        } else if self.at_word("cr") {
            Some(3)
        } else {
            None
        }
    }

    /// Reports whether the list that ends at `stop` ends at the cursor, or
    /// an infix fraction command comes.
    fn at_list_end(&self, stop: Stop) -> bool {
        let row_end = self.row_end_len().is_some();
        match self.peek() {
            None | Some('}' | '&') => true,
            Some(']') => stop == Stop::Bracket,
            Some('$') => stop == Stop::Dollar,
            Some('\\') => {
                self.infix().is_some()
                    || (matches!(stop, Stop::Cell { .. } | Stop::Equation)
                        && (row_end || self.at_word("end")))
                    || (matches!(stop, Stop::Right { .. })
                        && (self.at_word("right") || self.at_word("middle")))
                    || (stop == Stop::MathClose && self.peek_at(1) == Some(')'))
                    || (stop == Stop::Bars && self.at_word("rVert"))
            }
            Some(_) => false,
        }
    }

    /// The infix fraction command at the cursor.
    fn infix(&self) -> Option<&'static Infix> {
        INFIX.iter().find(|infix| self.at_word(infix.name))
    }

    fn list(&mut self, mut stop: Stop) -> Parsed<Vec<Exp>> {
        self.enter()?;
        let mut items = Vec::new();
        let mut over = None;
        loop {
            let start = items.is_empty() && over.is_none();
            let before = self.pos;
            // The oracle skips only white space at the start of a bracket.
            if stop == Stop::Bracket && start {
                self.skip_plain_space();
                if self.peek() == Some('%') {
                    return self.fail_expect("unexpected \"%\"", self.bracketed(start, before));
                }
            } else {
                self.skip_space()?;
            }
            match self.peek() {
                None if matches!(stop, Stop::End | Stop::Right { .. }) => break,
                None => return self.list_eof(stop, start, before),
                Some('}') if matches!(stop, Stop::Brace | Stop::OperatorName) => {
                    self.pos += 1;
                    break;
                }
                Some(']') if stop == Stop::Bracket => {
                    self.pos += 1;
                    break;
                }
                Some('$') if stop == Stop::Dollar => {
                    self.pos += 1;
                    break;
                }
                Some('&') if matches!(stop, Stop::Cell { .. } | Stop::Equation) => break,
                // The oracle closes a `\left` with no `\right` at the end of
                // the list around it.
                Some('}' | '&') if matches!(stop, Stop::Right { .. }) => break,
                Some(c) if is_stray(c) => return self.list_stray(stop, start, before, c),
                Some('\\') => {
                    if matches!(stop, Stop::Cell { .. } | Stop::Equation)
                        && (self.row_end_len().is_some() || self.at_word("end"))
                    {
                        break;
                    }
                    if matches!(stop, Stop::Right { .. })
                        && (self.at_word("right")
                            || self.row_end_len().is_some()
                            || self.at_word("end"))
                    {
                        break;
                    }
                    if stop == Stop::Bars && self.at_word("rVert") {
                        self.pos += 6;
                        break;
                    }
                    if stop == Stop::MathClose && self.peek_at(1) == Some(')') {
                        self.pos += 2;
                        break;
                    }
                    if let Stop::Cell { later, .. } = stop
                        && self.at_word("hline")
                    {
                        self.pos += 6;
                        stop = Stop::Cell {
                            later,
                            opening: false,
                        };
                    } else if let Stop::Right { later } = stop
                        && self.at_word("middle")
                    {
                        items.push(self.middle(later)?);
                    } else if stop == Stop::OperatorName
                        && (self.style_command().is_some() || self.at_word("operatorname"))
                    {
                        return self.command_in_operator_name();
                    } else if self.style_switch(stop)? {
                        continue;
                    } else if let Some(infix) = self.infix() {
                        if over.is_some() {
                            // The oracle does not know a second infix command.
                            self.pos += 1;
                            let name = self.control_name()?;
                            return self.unknown(&name);
                        }
                        self.pos += infix.name.len() + 1;
                        over = Some((std::mem::take(&mut items), infix));
                    } else {
                        items.push(self.item(stop)?);
                    }
                }
                Some(_) => items.push(self.item(stop)?),
            }
        }
        self.depth -= 1;
        Ok(finish_list(items, over))
    }

    /// The error at the end of the input inside a list.
    /// The expectation in a list in braces that ends at `stop`. `before`:
    /// the place before the white space that the list skipped last.
    fn braced(&self, stop: Stop, start: bool, before: usize) -> Expect {
        let skipped = self.chars.get(before..self.pos).unwrap_or_default();
        let spaced = skipped.first().is_some_and(|&c| is_tex_space(c));
        let lead = if !start {
            Lead::After
        } else if stop == Stop::OperatorName || skipped.iter().all(|&c| is_tex_space(c)) {
            if spaced {
                Lead::SpacedStart
            } else {
                Lead::Start
            }
        } else {
            Lead::Skipped
        };
        let braces = if stop == Stop::OperatorName {
            Braces::OperatorName
        } else {
            Braces::Group
        };
        Expect::Braced { lead, braces }
    }

    /// The expectation in a list in brackets.
    fn bracketed(&self, start: bool, before: usize) -> Expect {
        let lead = match (start, self.pos > before) {
            (false, _) => Lead::After,
            (true, true) => Lead::SpacedStart,
            (true, false) => Lead::Start,
        };
        Expect::Bracket { lead }
    }

    /// The error at the end of the input in a list that ends at `stop`.
    /// `before`: the place before the white space that the list skipped
    /// last.
    fn list_eof<T>(&self, stop: Stop, start: bool, before: usize) -> Parsed<T> {
        let expect = match stop {
            Stop::Brace | Stop::OperatorName => self.braced(stop, start, before),
            Stop::Bracket => self.bracketed(start, before),
            Stop::Cell {
                later: false,
                opening,
            } if start => Expect::RowStart(self.row_start(opening, before)),
            Stop::Cell { later: false, .. } => Expect::Cell,
            Stop::Cell { later: true, .. } => Expect::LaterCell,
            Stop::Equation if start => Expect::EquationStart,
            Stop::Equation => Expect::EquationAfter,
            _ => return self.fail("unexpected eof"),
        };
        self.fail_expect("unexpected eof", expect)
    }

    /// The error of a character `c` that cannot stand in a list.
    fn list_stray<T>(&self, stop: Stop, start: bool, before: usize, c: char) -> Parsed<T> {
        match stop {
            Stop::End if start => self.fail_expect(
                &weavon_ast::join_text!("unexpected ", char_literal(c)),
                Expect::EndStart,
            ),
            Stop::End => self.fail_expect(
                &weavon_ast::join_text!("unexpected ", char_literal(c)),
                Expect::EndAfter,
            ),
            Stop::Dollar => self.fail_expect(
                &weavon_ast::join_text!("unexpected ", quoted(c)),
                Expect::Dollar,
            ),
            Stop::Brace | Stop::OperatorName => self.fail_expect(
                &weavon_ast::join_text!("unexpected ", quoted(c)),
                self.braced(stop, start, before),
            ),
            Stop::Cell {
                later: false,
                opening,
            } if start => self.fail_expect(
                &weavon_ast::join_text!("unexpected ", quoted(c)),
                Expect::RowStart(self.row_start(opening, before)),
            ),
            Stop::Cell { later: true, .. } | Stop::Right { later: true } => self.fail_expect(
                &weavon_ast::join_text!("unexpected ", quoted(c)),
                Expect::LaterCell,
            ),
            _ => self.unexpected(),
        }
    }

    /// A command that the oracle does not read at the top level of the
    /// argument of `\operatorname`: a style command or `\operatorname`.
    fn command_in_operator_name<T>(&mut self) -> Parsed<T> {
        self.pos += 1;
        let name = self.control_name()?;
        if name != "operatorname" {
            return self.unknown(&name);
        }
        self.skip_space()?;
        self.fail_at_cursor(Expect::Space)
    }

    /// One item of a list. At the top level of the argument of
    /// `\operatorname`, a script has an empty base and a prime is an item.
    fn item(&mut self, stop: Stop) -> Parsed<Exp> {
        match stop {
            Stop::OperatorName if !matches!(self.peek(), Some('^' | '_')) => self.atom(),
            Stop::OperatorName => {
                self.enter()?;
                let result = self.scripts_on(sym(Class::Ord, ""));
                self.depth -= 1;
                result
            }
            Stop::Cell { later: true, .. } | Stop::Right { later: true } => self.later_cell_item(),
            _ => self.scripted(),
        }
    }

    fn scripted(&mut self) -> Parsed<Exp> {
        self.enter()?;
        let base = if matches!(self.peek(), Some('^' | '_')) {
            self.scripts_on(sym(Class::Ord, ""))?
        } else {
            self.atom()?
        };
        let result = self.scripts_on(base);
        self.depth -= 1;
        result
    }

    /// One item of a table cell after `&`. The oracle reports a failed
    /// command at its start and a failed script at its marker, and expects
    /// the end of the cell there. A failure in `\operatorname` or
    /// `\hyperref` stays at its place.
    fn later_cell_item(&mut self) -> Parsed<Exp> {
        let start = self.pos;
        self.enter()?;
        let base = if matches!(self.peek(), Some('^' | '_')) {
            sym(Class::Ord, "")
        } else if self.at_word("left") {
            self.pos += "\\left".len();
            if self.depth + COMMAND_LEVELS > self.max_depth {
                return self.fail(TOO_DEEP);
            }
            self.depth += COMMAND_LEVELS;
            let fence = self.later_cell_fence(start);
            self.depth -= COMMAND_LEVELS;
            fence?
        } else {
            let moves = self.peek() == Some('\\')
                && !self.at_word("operatorname")
                && !self.at_word("hyperref");
            match self.atom() {
                Err(failure) if moves => return self.cell_end_at(start, failure),
                base => base?,
            }
        };
        let result = self.scripts_with(base, Self::cell_script);
        self.depth -= 1;
        result
    }

    /// A script in a table cell after `&`.
    fn cell_script(&mut self, marker: ScriptMarker) -> Parsed<Exp> {
        let start = self.pos;
        self.read_script(marker)
            .or_else(|failure| self.cell_end_at(start, failure))
    }

    /// The failure of an item at `start` in a table cell after `&`. A failure
    /// of the nesting limit stays as it is.
    fn cell_end_at<T>(&mut self, start: usize, failure: ParseFailure) -> Parsed<T> {
        if failure.message() == TOO_DEEP {
            return Err(failure);
        }
        self.pos = start;
        self.fail_at_cursor(Expect::LaterCell)
    }

    fn scripts_on(&mut self, base: Exp) -> Parsed<Exp> {
        self.scripts_with(base, Self::read_script)
    }

    /// The scripts after `base`, each read with `read`.
    fn scripts_with(
        &mut self,
        base: Exp,
        read: fn(&mut Self, ScriptMarker) -> Parsed<Exp>,
    ) -> Parsed<Exp> {
        let mut limits = None;
        self.skip_space()?;
        if self.peek() == Some('\\') && (self.at_word("limits") || self.at_word("nolimits")) {
            let on = self.at_word("limits");
            self.pos += if on { 7 } else { 9 };
            limits = Some(on);
            self.skip_space()?;
        }
        let Some(marker) = self.script_marker() else {
            return Ok(base);
        };
        let arg = read(self, marker)?;
        self.skip_space()?;
        let other = self
            .script_marker()
            .filter(|other| other.side() != marker.side())
            .map(|other| read(self, other))
            .transpose()?;
        Ok(marker.side().apply(base, arg, other, limits))
    }

    fn script_marker(&self) -> Option<ScriptMarker> {
        match self.peek()? {
            '^' => Some(ScriptMarker::Argument(ScriptSide::Sup)),
            '_' => Some(ScriptMarker::Argument(ScriptSide::Sub)),
            '\'' => Some(ScriptMarker::Prime),
            _ => None,
        }
    }

    fn read_script(&mut self, marker: ScriptMarker) -> Parsed<Exp> {
        match marker {
            ScriptMarker::Argument(_) => {
                self.pos += 1;
                self.script_argument()
            }
            ScriptMarker::Prime => Ok(self.prime_marks()),
        }
    }

    /// The prime marks at the cursor, as the superscript that they make.
    fn prime_marks(&mut self) -> Exp {
        let start = self.pos;
        while self.peek() == Some('\'') {
            self.pos += 1;
        }
        Exp::Sym(Class::Op, primes(self.pos - start))
    }

    /// A script takes one argument. Braces keep a sequence of tokens together.
    /// A style command is not an argument: the oracle reports it after the
    /// white space that follows it.
    fn script_argument(&mut self) -> Parsed<Exp> {
        self.skip_space()?;
        if let Some(len) = self.style_command() {
            let name: String = self
                .chars
                .get(self.pos + 1..self.pos + len)
                .unwrap_or_default()
                .iter()
                .collect();
            self.pos += len;
            self.skip_space()?;
            return self.fail_expect(
                &weavon_ast::join_text!("unexpected control sequence \\", name),
                Expect::Space,
            );
        }
        match self.peek() {
            None => self.fail_expect("unexpected eof", Expect::Script),
            Some(c) if is_stray(c) => self.fail_expect(
                &weavon_ast::join_text!("unexpected ", quoted(c)),
                Expect::Script,
            ),
            Some('^' | '_') => {
                self.enter()?;
                let result = self.scripts_on(sym(Class::Ord, ""));
                self.depth -= 1;
                result
            }
            _ => self.expression(),
        }
    }

    /// The text of a group in braces, without parsing.
    fn raw_group(&mut self) -> Parsed<Text> {
        self.skip_plain_space();
        if self.peek() != Some('{') {
            return self.unexpected();
        }
        self.pos += 1;
        let mut level = 0usize;
        let start = self.pos;
        loop {
            match self.peek() {
                None => return self.fail("unexpected eof"),
                Some('}') if level == 0 => {
                    let text = self.text(start);
                    self.pos += 1;
                    return Ok(text);
                }
                Some(c) => {
                    if c == '{' {
                        level += 1;
                    } else if c == '}' {
                        level -= 1;
                    } else if c == '\\' {
                        self.pos += 1;
                    }
                    self.pos += 1;
                }
            }
        }
    }

    fn skip_plain_space(&mut self) {
        while self.peek().is_some_and(is_tex_space) {
            self.pos += 1;
        }
    }

    fn number(&mut self) -> Exp {
        let start = self.pos;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.pos += 1;
        }
        if self.peek() == Some('.') && self.peek_at(1).is_some_and(|c| c.is_ascii_digit()) {
            self.pos += 1;
            while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        Exp::Num(self.text(start))
    }

    /// The name of the control sequence after its backslash.
    fn control_name(&mut self) -> Parsed<Text> {
        let start = self.pos;
        match self.peek() {
            None => self.fail("unexpected eof"),
            // The oracle reads a letter of any script as part of a control word.
            Some(c) if c.is_alphabetic() => {
                while self.peek().is_some_and(char::is_alphabetic) {
                    self.pos += 1;
                }
                Ok(self.text(start))
            }
            Some(c) => {
                self.pos += 1;
                Ok(char_text(c))
            }
        }
    }

    /// The failure for a control sequence that the oracle does not know. The
    /// oracle reports it after the white space that follows the name.
    fn unknown<T>(&mut self, name: &str) -> Parsed<T> {
        self.skip_space()?;
        self.fail_expect(
            &weavon_ast::join_text!("unexpected control sequence \\", name),
            Expect::Space,
        )
    }

    /// A command after its backslash.
    fn command(&mut self) -> Parsed<Exp> {
        let name = self.control_name()?;
        let after_name = self.pos;
        if self.depth + COMMAND_LEVELS > self.max_depth {
            return self.fail(TOO_DEEP);
        }
        self.depth += COMMAND_LEVELS;
        let result = self.known_command(&name);
        self.depth -= COMMAND_LEVELS;
        match result {
            Ok(Some(exp)) => Ok(exp),
            Ok(None) => {
                self.pos = after_name;
                self.unknown(&name)
            }
            Err(failure) => Err(failure),
        }
    }
}

/// The items of a list, with the fraction of an infix command such as
/// `\over` when the list has one.
fn finish_list(mut items: Vec<Exp>, over: Option<(Vec<Exp>, &'static Infix)>) -> Vec<Exp> {
    let Some((num, infix)) = over else {
        // A list of one group is the list of the group.
        return match items.pop() {
            Some(Exp::Group(inner)) if items.is_empty() => inner,
            Some(other) => {
                items.push(other);
                items
            }
            None => items,
        };
    };
    let frac = Exp::Frac {
        num: Box::new(single(num)),
        den: Box::new(single(items)),
        line: infix.line,
    };
    vec![match infix.fence {
        None => frac,
        Some((open, close)) => Exp::Fenced {
            open: Some(Text::const_new(open)),
            body: vec![frac],
            close: Some(Text::const_new(close)),
        },
    }]
}

/// The class of a character that is not ASCII. A character that the
/// oracle results do not name is an identifier when it is a letter, and
/// otherwise an ordinary symbol.
fn char_class(c: char) -> Class {
    match crate::symbols::char_class(c) {
        Some(class) => class,
        None if c.is_alphabetic() => Class::Ident,
        None => Class::Ord,
    }
}

/// The expression for a list: the item itself when the list has one item.
pub(crate) fn single(mut items: Vec<Exp>) -> Exp {
    if items.len() == 1
        && let Some(exp) = items.pop()
    {
        return exp;
    }
    Exp::Group(items)
}

fn flatten(exp: Exp) -> Vec<Exp> {
    match exp {
        Exp::Group(items) => items,
        other => vec![other],
    }
}
