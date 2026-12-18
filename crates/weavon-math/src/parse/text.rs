use weavon_ast::Text;

use super::arguments::Gap;
use super::commands::{
    MEDIUM, NEGATIVE, NORMAL, TEXT_EDGE, THICK, THIN, lookup_alphabet, symbol, symbol_text_command,
};
use super::failure::{Before, Expect, Parsed, Slot};
use super::text_commands::{
    Skipped, TextCommand, accented, longest_word_prefix, starts_command_name, text_command,
};
use super::{LIMIT_FUNCS, Parser, Stop, char_text, is_tex_space, quoted, single};
use crate::render::{variant_char, variant_chars};
use crate::tree::{Alphabet, Class, Exp};

impl Parser {
    /// `\operatorname` after its star. Content that is text gives a function
    /// name. Other content is upright math, in which a script at the top
    /// level has an empty base.
    pub(super) fn operator_name(&mut self, star: bool) -> Parsed<Exp> {
        let class = if star { Class::FuncLimits } else { Class::Func };
        let before = self.skip_gap(Gap::WhiteSpace)?;
        match self.peek() {
            Some('{') => self.pos += 1,
            None => {
                let expect = if star {
                    Expect::Argument {
                        before,
                        slot: Slot::Math,
                    }
                } else {
                    Expect::OperatorNameArgument {
                        spaced: before == Before::Space,
                    }
                };
                return self.fail_expect("unexpected eof", expect);
            }
            Some(_) => return self.unbraced_operator(class),
        }
        let items = self.list(Stop::OperatorName)?;
        if let Some(name) = name_text(&items) {
            return Ok(Exp::Sym(function_class(class, &name), name));
        }
        let styled = Exp::Styled(&NORMAL, items);
        Ok(if star {
            Exp::Limits(Box::new(styled))
        } else {
            styled
        })
    }

    /// The content of `\mathop{...}` as a function name of the class `class`.
    pub(super) fn operator(&mut self, class: Class) -> Parsed<Exp> {
        self.skip_plain_space();
        if self.peek() != Some('{') {
            return self.unbraced_operator(class);
        }
        let (start, depth) = (self.pos, self.depth);
        self.pos += 1;
        let mut name = Text::default();
        if self.operator_text(&mut name)? {
            return Ok(Exp::Sym(function_class(class, &name), name));
        }
        (self.pos, self.depth) = (start, depth);
        self.fail("this operator has no conversion")
    }

    /// The argument of `\mathop` or `\operatorname` without braces.
    fn unbraced_operator(&mut self, class: Class) -> Parsed<Exp> {
        match self.peek() {
            Some(c) if c.is_ascii_alphanumeric() => {
                self.pos += 1;
                Ok(Exp::Sym(class, char_text(c)))
            }
            Some('\\') => {
                let start = self.pos;
                self.pos += 1;
                let name = self.control_name()?;
                self.pos = start;
                if symbol_text_command(&name) {
                    self.refuse_text_argument(start)
                } else {
                    self.unexpected()
                }
            }
            _ => self.unexpected(),
        }
    }

    /// Reads a group as the text of an operator name, up to the closing
    /// brace. `false`: the content is not text, and the cursor has no
    /// meaning.
    fn operator_text(&mut self, out: &mut Text) -> Parsed<bool> {
        self.enter()?;
        loop {
            let Some(c) = self.peek() else {
                return self.fail("unexpected eof");
            };
            self.pos += 1;
            match c {
                '}' => break,
                '{' => {}
                c if is_tex_space(c) => continue,
                '\\' => {
                    let name = self.control_name()?;
                    let alphabet = lookup_alphabet(&name).map(|alphabet| alphabet.other);
                    match (name.as_str(), alphabet, symbol(&name)) {
                        (",", _, _) => out.push('\u{2006}'),
                        (" ", _, _) => out.push('\u{a0}'),
                        ("text" | "textrm" | "mbox", _, _) | (_, Some(_), _) => {
                            // The crate has oracle results only for letters
                            // and digits in a nested group.
                            if self.peek() != Some('{') {
                                return Ok(false);
                            }
                            self.pos += 1;
                            let pairs = alphabet.map_or(&[][..], variant_chars);
                            loop {
                                match self.peek() {
                                    Some('}') => break,
                                    Some(c) if c.is_ascii_alphanumeric() => {
                                        out.push(variant_char(pairs, c));
                                    }
                                    _ => return Ok(false),
                                }
                                self.pos += 1;
                            }
                            self.pos += 1;
                        }
                        (_, _, Some((_, text))) => out.push_str(text),
                        (name, _, None) => match text_command(name) {
                            Some(command) => out.push_str(&self.math_text_command(name, command)?),
                            None => return Ok(false),
                        },
                    }
                    continue;
                }
                '^' | '_' | '&' | '$' | '#' | '%' | '~' | '"' | '\0'..='\u{1f}' | '\u{7f}' => {
                    return Ok(false);
                }
                c => {
                    out.push(c);
                    continue;
                }
            }
            if !self.operator_text(out)? {
                return Ok(false);
            }
        }
        self.depth -= 1;
        Ok(true)
    }

    /// `\text{...}` and its relatives: text with math in `$...$` or `\(...\)`.
    /// Without a brace, the argument of the command `name` is one character
    /// or one text command.
    pub(super) fn text_command(
        &mut self,
        name: &str,
        style: Option<&'static Alphabet>,
    ) -> Parsed<Exp> {
        self.skip_space()?;
        match self.peek() {
            Some('{') => self.pos += 1,
            Some('\\') => {
                self.pos += 1;
                return self.unbraced_text_command(style);
            }
            Some(c) if c != '}' => {
                self.pos += 1;
                return Ok(Exp::Text(style, char_text(c)));
            }
            _ => {
                return self.fail_expect(
                    &weavon_ast::join_text!("unexpected control sequence \\", name),
                    Expect::TextArgument,
                );
            }
        }
        let mut pieces = Vec::new();
        self.text_pieces(style, &mut pieces)?;
        if pieces.is_empty() {
            pieces.push(Exp::Text(style, Text::default()));
        }
        Ok(single(pieces))
    }

    fn text_pieces(
        &mut self,
        style: Option<&'static Alphabet>,
        pieces: &mut Vec<Exp>,
    ) -> Parsed<()> {
        self.enter()?;
        let mut text = Text::default();
        let flush = |text: &mut Text, pieces: &mut Vec<Exp>| {
            if !text.is_empty() {
                pieces.push(padded_text(style, std::mem::take(text)));
            }
        };
        loop {
            let Some(c) = self.peek() else {
                let expect = if text.is_empty() {
                    Expect::TextStart
                } else {
                    Expect::Text
                };
                return self.fail_expect("unexpected eof", expect);
            };
            self.pos += 1;
            match c {
                '}' => break,
                '{' => {
                    flush(&mut text, pieces);
                    self.text_pieces(style, pieces)?;
                }
                '$' => {
                    flush(&mut text, pieces);
                    // Math in text cannot start with white space or a comment.
                    if let Some(c) = self.peek().filter(|c| *c == '%' || is_tex_space(*c)) {
                        return self.fail_expect(
                            &weavon_ast::join_text!("unexpected ", quoted(c)),
                            Expect::Dollar,
                        );
                    }
                    // Nor with a command that the oracle reads as white space.
                    if ["label", "tag", "nonumber", "allowbreak"]
                        .iter()
                        .any(|name| self.at_word(name))
                    {
                        self.pos += 1;
                        let name = self.control_name()?;
                        return self.unknown(&name);
                    }
                    pieces.push(single(self.list(Stop::Dollar)?));
                }
                '\\' => {
                    let Some(next) = self.peek() else {
                        return self.fail_expect("unexpected eof", Expect::EofAfterTextBackslash);
                    };
                    let width = match next {
                        '(' => {
                            self.pos += 1;
                            flush(&mut text, pieces);
                            pieces.push(single(self.list(Stop::MathClose)?));
                            continue;
                        }
                        ',' => THIN,
                        '!' => NEGATIVE,
                        ':' | '>' => MEDIUM,
                        ';' => THICK,
                        _ => {
                            self.text_mode_command(&mut text)?;
                            continue;
                        }
                    };
                    self.pos += 1;
                    flush(&mut text, pieces);
                    pieces.push(Exp::Space(width));
                    if self.peek().is_none() {
                        return self.fail_expect("unexpected eof", Expect::EofAfterSpaceCommand);
                    }
                }
                '~' => text.push('\u{a0}'),
                '`' if self.peek() == Some('`') => {
                    self.pos += 1;
                    text.push('\u{201c}');
                }
                '`' => text.push('\u{2018}'),
                '\'' if self.peek() == Some('\'') => {
                    self.pos += 1;
                    text.push('\u{201d}');
                }
                '\'' => text.push('\u{2019}'),
                '-' if self.peek() == Some('-') => {
                    self.pos += 1;
                    if self.peek() == Some('-') {
                        self.pos += 1;
                        text.push('\u{2014}');
                    } else {
                        text.push('\u{2013}');
                    }
                }
                // A run of white space that starts with a space or a tab is
                // one space; a line feed alone stays.
                ' ' | '\t' => {
                    text.push(' ');
                    while matches!(self.peek(), Some(' ' | '\t' | '\n')) {
                        self.pos += 1;
                    }
                }
                c => text.push(c),
            }
        }
        flush(&mut text, pieces);
        self.depth -= 1;
        Ok(())
    }

    fn unbraced_text_command(&mut self, style: Option<&'static Alphabet>) -> Parsed<Exp> {
        let width = match self.peek() {
            Some(',') => THIN,
            Some('!') => NEGATIVE,
            Some(':' | '>') => MEDIUM,
            Some(';') => THICK,
            _ => {
                let start = self.pos;
                let name = self.control_name()?;
                let Some(command) = text_command(&name) else {
                    self.pos = start;
                    return self.unexpected_escape();
                };
                let text = self.math_text_command(&name, command)?;
                return Ok(padded_text(style, text));
            }
        };
        self.pos += 1;
        Ok(Exp::Space(width))
    }

    fn unexpected_escape<T>(&self) -> Parsed<T> {
        let shown = match self.peek() {
            Some('\\') => "\\\\".to_string(),
            Some(c) => c.to_string(),
            None => String::new(),
        };
        self.fail(weavon_ast::join_text!(
            "unexpected \"",
            shown,
            "\"\n  expecting \" \", \"!\", \",\", \":\", \";\" or \">\""
        ))
    }

    fn text_mode_command(&mut self, text: &mut Text) -> Parsed<()> {
        let start = self.pos;
        let name = self.control_name()?;
        let Some(command) = text_command(&name) else {
            if let Some(prefix) = longest_word_prefix(&name) {
                self.pos = start + prefix.chars().count();
                return self.fail("expecting text");
            }
            if self.peek().is_none() && starts_command_name(&name) {
                return self.fail_expect("unexpected eof", Expect::Bare("text"));
            }
            self.pos = start;
            return self.unexpected_escape();
        };
        if let TextCommand::Char = command {
            text.push(self.char_argument()?);
            return Ok(());
        }
        let skipped = self.skip_text_command_end();
        // The oracle names the white space and the brace after a command
        // only when the command starts a run of text.
        let at_end = match skipped {
            _ if !text.is_empty() => Expect::Text,
            Skipped::Nothing if name.starts_with(char::is_alphabetic) => Expect::EofAfterTextWord,
            Skipped::Nothing => Expect::EofAfterTextSymbol,
            Skipped::Space => Expect::EofAfterTextSpace,
            Skipped::EmptyGroup => Expect::EofAfterEmptyGroup,
        };
        match command {
            TextCommand::Symbol(value) => {
                text.push_str(value);
                if self.peek().is_none() && skipped != Skipped::EmptyGroup {
                    return self.fail_expect("unexpected eof", at_end);
                }
            }
            TextCommand::Accent(pairs) => {
                let Some(base) = self.accent_base() else {
                    return self.fail_expect("unexpected eof", at_end);
                };
                match accented(pairs, base) {
                    Some(value) => text.push_str(value),
                    None => text.push(base),
                }
            }
            TextCommand::Char => {}
        }
        Ok(())
    }
}

pub(super) fn padded_text(style: Option<&'static Alphabet>, text: Text) -> Exp {
    let (before, after) = (text.starts_with(' '), text.ends_with(' '));
    let piece = Exp::Text(style, text);
    if !before && !after {
        return piece;
    }
    let mut items = Vec::new();
    if before {
        items.push(Exp::Space(TEXT_EDGE));
    }
    items.push(piece);
    if after {
        items.push(Exp::Space(TEXT_EDGE));
    }
    Exp::PaddedText(items)
}

/// The class of the function name `name`: a function name that takes its
/// scripts above and below keeps them.
fn function_class(class: Class, name: &str) -> Class {
    if LIMIT_FUNCS.contains(&name) {
        Class::FuncLimits
    } else {
        class
    }
}

/// The argument of `\operatorname` as the text of a function name. `None`:
/// the argument is not text.
fn name_text(items: &[Exp]) -> Option<Text> {
    let mut text = Text::default();
    push_name_text(&mut text, items, &[])?;
    Some(text)
}

/// Appends the text of `items` in the alphabet of `pairs`.
fn push_name_text(out: &mut Text, items: &[Exp], pairs: &[(char, char)]) -> Option<()> {
    // A group of other than one item next to other items is not text.
    let odd_group = |item: &Exp| matches!(item, Exp::Group(inner) if inner.len() != 1);
    if items.len() > 1 && items.iter().any(odd_group) {
        return None;
    }
    for item in items {
        match item {
            Exp::Sym(_, text) | Exp::Num(text) => push_name_chars(out, text, pairs),
            Exp::Space(space) => out.push_str(space.text.as_deref().unwrap_or_default()),
            Exp::Text(style, text) => {
                let pairs = style.map_or(&[][..], |style| variant_chars(style.other));
                push_name_chars(out, text, pairs);
            }
            Exp::Styled(alphabet, inner) => {
                push_name_text(out, inner, variant_chars(alphabet.other))?;
            }
            Exp::Group(inner) | Exp::PaddedText(inner) => push_name_text(out, inner, pairs)?,
            _ => return None,
        }
    }
    Some(())
}

/// Appends `text` in the alphabet of `pairs`. A function name has the
/// ASCII minus sign and apostrophes in place of the minus sign and primes.
fn push_name_chars(out: &mut Text, text: &str, pairs: &[(char, char)]) {
    for c in text.chars() {
        match c {
            '\u{2212}' => out.push('-'),
            '\u{2032}' => out.push('\''),
            '\u{2033}' => out.push_str("''"),
            '\u{2034}' => out.push_str("'''"),
            '\u{2057}' => out.push_str("''''"),
            c => out.push(variant_char(pairs, c)),
        }
    }
}
