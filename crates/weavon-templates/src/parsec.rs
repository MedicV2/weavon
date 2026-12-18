//! Parse errors with the semantics and the text of Parsec 3.1, which
//! `doctemplates` uses. Pandoc prints these texts for a template error.

use std::fmt;
use weavon_ast::SortCold as _;

const COORD_MASK: u32 = 0x00FF_FFFF;

/// A source position packed into 8 bytes (`Copy`):
/// `bits 48..64`: index into the parser's template name table,
/// `bits 24..48`: 1-based line number (saturating at 16,777,215),
/// `bits 0..24`: 1-based column number (saturating at 16,777,215).
/// Equality compares the name index too, as Parsec's `SourcePos` does.
/// The error merge compares only the line and the column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Pos(u64);

impl Pos {
    pub(crate) fn pack(name_idx: u16, line: u32, column: u32) -> Pos {
        let line = line.min(COORD_MASK) as u64;
        let column = column.min(COORD_MASK) as u64;
        Pos(((name_idx as u64) << 48) | (line << 24) | column)
    }

    pub(crate) fn initial(name_idx: u16) -> Pos {
        Pos::pack(name_idx, 1, 1)
    }

    pub(crate) fn name_idx(self) -> usize {
        (self.0 >> 48) as usize
    }

    pub(crate) fn line(self) -> u32 {
        ((self.0 >> 24) as u32) & COORD_MASK
    }

    pub(crate) fn column(self) -> u32 {
        (self.0 as u32) & COORD_MASK
    }

    pub(crate) fn retreat_column(&mut self) {
        let col = self.column().saturating_sub(1);
        *self = Pos::pack(self.name_idx() as u16, self.line(), col);
    }

    /// Parsec `updatePosChar`.
    #[inline(never)]
    pub(crate) fn advance(&mut self, c: char) {
        let name_idx = self.name_idx() as u16;
        let mut line = self.line();
        let mut col = self.column();
        match c {
            '\n' => {
                line = line.saturating_add(1).min(COORD_MASK);
                col = 1;
            }
            '\t' => {
                col = col
                    .saturating_add(8 - ((col.saturating_sub(1)) % 8))
                    .min(COORD_MASK);
            }
            _ => col = col.saturating_add(1).min(COORD_MASK),
        }
        *self = Pos::pack(name_idx, line, col);
    }

    fn fmt_with(&self, names: &[String], f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = names.get(self.name_idx()).map_or("", String::as_str);
        if !name.is_empty() {
            write!(f, "\"{name}\" ")?;
        }
        write!(f, "(line {}, column {})", self.line(), self.column())
    }
}

/// A Parsec error message. The kinds sort in the order of the variants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Msg {
    SysUnExpect(String),
    UnExpect(String),
    Expect(String),
    Message(String),
}

impl Msg {
    fn rank(&self) -> u8 {
        match self {
            Msg::SysUnExpect(_) => 0,
            Msg::UnExpect(_) => 1,
            Msg::Expect(_) => 2,
            Msg::Message(_) => 3,
        }
    }

    fn text(&self) -> &str {
        match self {
            Msg::SysUnExpect(s) | Msg::UnExpect(s) | Msg::Expect(s) | Msg::Message(s) => s,
        }
    }
}

/// A Parsec `ParseError`. The messages are on the heap, and an error with
/// no messages (the most frequent kind) allocates nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PErr {
    pub(crate) pos: Pos,
    #[expect(
        clippy::box_collection,
        reason = "one pointer keeps each parser reply small on the stack"
    )]
    msgs: Option<Box<Vec<Msg>>>,
}

impl PErr {
    pub(crate) fn unknown(pos: Pos) -> PErr {
        PErr { pos, msgs: None }
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn new(pos: Pos, msg: Msg) -> PErr {
        PErr {
            pos,
            msgs: Some(Box::new(vec![msg])),
        }
    }

    pub(crate) fn msgs(&self) -> &[Msg] {
        self.msgs.as_deref().map_or(&[], Vec::as_slice)
    }

    #[cfg(test)]
    pub(crate) fn push(&mut self, msg: Msg) {
        self.msgs.get_or_insert_with(Box::default).push(msg);
    }

    pub(crate) fn is_unknown(&self) -> bool {
        self.msgs().is_empty()
    }

    /// Parsec `setErrorMessage (Expect label)`: all expect messages are
    /// replaced by the label.
    #[cold]
    #[inline(never)]
    pub(crate) fn set_expect(mut self, label: &str) -> PErr {
        let msgs = self.msgs.get_or_insert_with(Box::default);
        msgs.retain(|m| m.rank() != 2);
        msgs.insert(0, Msg::Expect(label.to_owned()));
        self
    }

    /// Parsec 3.1.17 `mergeError`. Positions compare by line and column
    /// only (`compareErrorPos`); for equal positions the first error keeps
    /// its position and its name.
    #[inline(never)]
    pub(crate) fn merge(self, other: PErr) -> PErr {
        if other.is_unknown() && !self.is_unknown() {
            return self;
        }
        if self.is_unknown() && !other.is_unknown() {
            return other;
        }
        let first = self.pos.0 & 0xFFFF_FFFF_FFFF;
        let second = other.pos.0 & 0xFFFF_FFFF_FFFF;
        match first.cmp(&second) {
            std::cmp::Ordering::Equal => {
                let mut msgs = self.msgs;
                if let Some(more) = other.msgs {
                    msgs.get_or_insert_with(Box::default).extend(*more);
                }
                PErr {
                    pos: self.pos,
                    msgs,
                }
            }
            std::cmp::Ordering::Greater => self,
            std::cmp::Ordering::Less => other,
        }
    }

    /// The error merge of Parsec's bind, when the second parser consumed
    /// no input.
    #[inline(never)]
    pub(crate) fn merge_bind(self, other: PErr) -> PErr {
        if self.is_unknown() {
            other
        } else {
            self.merge(other)
        }
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn format(&self, names: &[String]) -> String {
        struct Show<'a>(&'a PErr, &'a [String]);
        impl fmt::Display for Show<'_> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt_with(self.1, f)
            }
        }
        Show(self, names).to_string()
    }

    fn fmt_with(&self, names: &[String], f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.pos.fmt_with(names, f)?;
        f.write_str(":")?;
        let mut msgs = self.msgs().to_vec();
        msgs.sort_cold_by_key(Msg::rank);
        if msgs.is_empty() {
            return write!(f, "unknown parse error");
        }
        let of = |rank: u8| -> Vec<&str> {
            msgs.iter()
                .filter(|m| m.rank() == rank)
                .map(Msg::text)
                .collect()
        };
        let sys = of(0);
        let unexpect = of(1);
        let mut lines = Vec::new();
        match sys.first() {
            Some(first) if unexpect.is_empty() && first.is_empty() => {
                lines.push("unexpected end of input".to_owned());
            }
            Some(first) if unexpect.is_empty() => {
                lines.push(weavon_ast::join_text!("unexpected ", first))
            }
            _ => {}
        }
        lines.push(show_many("unexpected", &unexpect));
        lines.push(show_many("expecting", &of(2)));
        lines.push(show_many("", &of(3)));
        for line in clean(lines.iter().map(String::as_str)) {
            write!(f, "\n{line}")?;
        }
        Ok(())
    }
}

fn clean<'a>(items: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let mut out: Vec<&str> = Vec::new();
    for item in items {
        if !item.is_empty() && !out.contains(&item) {
            out.push(item);
        }
    }
    out
}

fn show_many(prefix: &str, msgs: &[&str]) -> String {
    let items = clean(msgs.iter().copied());
    let text = match items.as_slice() {
        [] => return String::new(),
        [one] => (*one).to_owned(),
        [init @ .., last] => format!("{} or {last}", init.join(", ")),
    };
    if prefix.is_empty() {
        text
    } else {
        weavon_ast::join_text!(prefix, " ", text)
    }
}

#[cfg(test)]
mod tests {
    use weavon_ast::json::{show_char, show_string};

    use super::*;

    #[test]
    fn haskell_show() {
        assert_eq!(show_string("a\"b\\"), "\"a\\\"b\\\\\"");
        assert_eq!(show_string("\u{e9}1"), "\"\\233\\&1\"");
        assert_eq!(
            show_string("\u{e}H\n\t\u{7f}\u{1}"),
            "\"\\SO\\&H\\n\\t\\DEL\\SOH\""
        );
        assert_eq!(show_char('\''), "'\\''");
        assert_eq!(show_char('"'), "'\"'");
        assert_eq!(show_char('\u{e9}'), "'\\233'");
    }

    #[test]
    fn tab_column() {
        let mut pos = Pos::initial(0);
        pos.advance('a');
        pos.advance('\t');
        assert_eq!(pos.column(), 9);
        pos.advance('\t');
        assert_eq!(pos.column(), 17);
    }

    fn at(column: u32) -> Pos {
        Pos::pack(0, 1, column)
    }

    #[test]
    fn merge_prefers_meaningful_errors() {
        let meaningful = PErr::new(at(2), Msg::Expect("x".to_owned()));
        let later_unknown = PErr::unknown(at(5));
        assert_eq!(meaningful.clone().merge(later_unknown.clone()), meaningful);
        assert_eq!(later_unknown.merge(meaningful.clone()), meaningful);
        let earlier = PErr::new(at(1), Msg::Expect("y".to_owned()));
        assert_eq!(earlier.merge(meaningful.clone()), meaningful);
    }

    #[test]
    fn unexpect_hides_system_unexpect() {
        let names = vec!["t".to_owned()];
        let mut err = PErr::new(at(3), Msg::SysUnExpect("\"a\"".to_owned()));
        err.push(Msg::UnExpect("'b'".to_owned()));
        assert_eq!(
            err.format(&names),
            "\"t\" (line 1, column 3):\nunexpected 'b'"
        );
        let sys = PErr::new(at(3), Msg::SysUnExpect("\"a\"".to_owned()));
        assert_eq!(
            sys.format(&names),
            "\"t\" (line 1, column 3):\nunexpected \"a\""
        );
    }

    #[test]
    fn unknown_error_text() {
        let names = vec!["x".to_owned()];
        let err = PErr::unknown(Pos::initial(0));
        assert_eq!(
            err.format(&names),
            "\"x\" (line 1, column 1):unknown parse error"
        );
    }
}
