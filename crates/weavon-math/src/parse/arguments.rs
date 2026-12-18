use super::commands::sym;
use super::failure::{Before, Expect, Parsed, Slot};
use super::{Parser, Stop, char_text, is_tex_space, single};
use crate::tree::{Class, Exp};
use weavon_ast::slicing::SliceExt as _;

/// What the oracle skips before an argument that follows another token of
/// the same command.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Gap {
    /// Nothing, after a delimiter of `\genfrac` without braces.
    Nothing,
    /// White space, after a letter, a digit or another character.
    WhiteSpace,
    /// White space, comments and the commands that the oracle reads as
    /// white space, after a group, a control sequence or a symbol such as
    /// `+`.
    Skip,
}

/// The characters of the symbol tokens after which the oracle skips comments
/// before an argument.
pub(super) const SYMBOL_TOKENS: &str = "!'*+,-./:;<=>?@~";

impl Parser {
    /// One argument of a command: a group, one digit, one character or one
    /// control sequence that takes no argument.
    pub(super) fn argument(&mut self) -> Parsed<Exp> {
        self.argument_with(false)
    }

    pub(super) fn argument_with(&mut self, text_command: bool) -> Parsed<Exp> {
        self.first_argument(Slot::Math)?;
        let start = self.pos;
        // The oracle reads a line break as an argument and fails after it.
        if let Some(len) = self.row_end_len() {
            self.pos += len;
            self.skip_space()?;
            return self.fail_at_cursor(Expect::Space);
        }
        let exp = self.expression()?;
        if self.chars.get(start) == Some(&'\\') {
            if !text_command && matches!(exp, Exp::Sym(Class::Text, _) | Exp::PaddedText(_)) {
                return self.refuse_text_argument(start);
            }
            let mut end = start + 1;
            while self.chars.get(end).is_some_and(|c| c.is_alphabetic()) {
                end += 1;
            }
            if end > start + 1 && self.pos != end {
                let name: String = self
                    .chars
                    .get(start + 1..end)
                    .unwrap_or_default()
                    .iter()
                    .collect();
                self.pos = end;
                return self.unknown(&name);
            }
        }
        Ok(exp)
    }

    /// Skips to the first argument of a command, and fails when the argument
    /// is missing. When only white space and comments come after the name of
    /// the command, the oracle names the command.
    pub(super) fn first_argument(&mut self, slot: Slot) -> Parsed<()> {
        let after_name = self.pos;
        self.skip_space()?;
        if !matches!(self.peek(), None | Some('}')) {
            return Ok(());
        }
        let expect = Expect::Argument {
            before: Before::Skip,
            slot,
        };
        match self.token_before(after_name) {
            Some((name, true)) if name.first().is_some_and(|c| c.is_alphabetic()) => {
                let name: String = name.iter().collect();
                self.fail_expect(
                    &weavon_ast::join_text!("unexpected control sequence \\", name),
                    expect,
                )
            }
            _ => self.fail_at_cursor(expect),
        }
    }

    pub(super) fn refuse_text_argument<T>(&mut self, start: usize) -> Parsed<T> {
        self.pos = start + 1;
        self.control_name()?;
        self.skip_plain_space();
        self.fail_at_cursor(Expect::Space)
    }

    /// An argument after another argument of the same command.
    pub(super) fn next_argument(&mut self) -> Parsed<Exp> {
        let before = self.skip_gap(self.gap())?;
        match self.peek() {
            None | Some('}') => self.fail_at_cursor(Expect::Argument {
                before,
                slot: Slot::Math,
            }),
            Some(_) => self.argument(),
        }
    }

    /// The gap after the token before the cursor.
    pub(super) fn gap(&self) -> Gap {
        let Some((token, escaped)) = self.token_before(self.pos) else {
            return Gap::Skip;
        };
        match token {
            _ if escaped => Gap::Skip,
            ['}'] => Gap::Skip,
            [c] if SYMBOL_TOKENS.contains(*c) => Gap::Skip,
            _ => Gap::WhiteSpace,
        }
    }

    /// The token that ends before `pos`, without the white space that the
    /// parser read after it: the letters of a control word or one other
    /// character, and whether a backslash comes before them.
    fn token_before(&self, pos: usize) -> Option<(&[char], bool)> {
        let mut end = pos;
        while end > 0 && is_tex_space(self.chars.copy_at(end - 1)) && !self.escaped(end - 1) {
            end -= 1;
        }
        let letters = self
            .chars
            .at(..end)
            .iter()
            .rev()
            .take_while(|c| c.is_alphabetic())
            .count();
        let start = end.checked_sub(letters.max(1))?;
        Some((self.chars.at(start..end), self.escaped(start)))
    }

    /// Reports whether an odd number of backslashes come before `index`, so
    /// that the character at `index` is part of a control sequence.
    fn escaped(&self, index: usize) -> bool {
        let backslashes = self
            .chars
            .at(..index)
            .iter()
            .rev()
            .take_while(|&&c| c == '\\')
            .count();
        backslashes % 2 == 1
    }

    /// Skips what the oracle skips in a gap, and returns what a failure
    /// after it names first.
    pub(super) fn skip_gap(&mut self, gap: Gap) -> Parsed<Before> {
        Ok(match gap {
            Gap::Nothing => Before::Nothing,
            Gap::Skip => {
                self.skip_space()?;
                Before::Skip
            }
            Gap::WhiteSpace => {
                self.skip_plain_space();
                let spaced = self.pos > 0
                    && is_tex_space(self.chars.copy_at(self.pos - 1))
                    && !self.escaped(self.pos - 1);
                if spaced {
                    Before::Space
                } else {
                    Before::WhiteSpace
                }
            }
        })
    }

    /// A group, one digit or one atom with its own arguments.
    pub(super) fn expression(&mut self) -> Parsed<Exp> {
        self.skip_space()?;
        match self.peek() {
            None => self.fail("unexpected eof"),
            Some('{') => {
                self.pos += 1;
                Ok(single(self.list(Stop::Brace)?))
            }
            Some('^' | '_' | '}' | '&') => self.unexpected(),
            Some(c) if c.is_ascii_digit() => {
                self.pos += 1;
                Ok(Exp::Num(char_text(c)))
            }
            // One argument is one character: `.5` is a point and a digit.
            Some('.') => {
                self.pos += 1;
                Ok(sym(Class::Ord, "."))
            }
            Some(_) => self.atom(),
        }
    }
}
