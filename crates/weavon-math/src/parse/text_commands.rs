use weavon_ast::Text;

use super::failure::Parsed;
use super::{Parser, char_text, is_tex_space, quoted};

#[derive(Clone, Copy)]
pub(super) enum TextCommand {
    Symbol(&'static str),
    Accent(&'static [(char, &'static str)]),
    Char,
}

use TextCommand::{Accent, Char, Symbol};

/// The commands, in the order of the expecting list of the oracle.
const TEXT_COMMANDS: &[(&str, TextCommand)] = &[
    (" ", Symbol(" ")),
    ("\"", Accent(DIAERESIS)),
    ("#", Symbol("#")),
    ("$", Symbol("$")),
    ("%", Symbol("%")),
    ("&", Symbol("&")),
    ("'", Accent(ACUTE)),
    (".", Accent(DOT)),
    ("=", Accent(MACRON)),
    ("AA", Symbol("Å")),
    ("AE", Symbol("Æ")),
    ("L", Symbol("Ł")),
    ("O", Symbol("Ø")),
    ("OE", Symbol("Œ")),
    ("^", Accent(CIRCUMFLEX)),
    ("_", Symbol("_")),
    ("`", Accent(GRAVE)),
    ("aa", Symbol("å")),
    ("ae", Symbol("æ")),
    ("c", Accent(CEDILLA)),
    ("char", Char),
    ("l", Symbol("ł")),
    ("ldots", Symbol("…")),
    ("o", Symbol("ø")),
    ("oe", Symbol("œ")),
    ("quad", Symbol("\u{2000}")),
    ("ss", Symbol("ß")),
    ("textasciicircum", Symbol("^")),
    ("textasciitilde", Symbol("~")),
    ("textbackslash", Symbol("\\")),
    ("u", Accent(BREVE)),
    ("v", Accent(CARON)),
    ("{", Symbol("{")),
    ("}", Symbol("}")),
    ("~", Accent(TILDE)),
];

const DIAERESIS: &[(char, &str)] = &[
    ('A', "Ä"),
    ('E', "Ë"),
    ('I', "Ï"),
    ('O', "Ö"),
    ('U', "Ü"),
    ('a', "ä"),
    ('e', "ë"),
    ('i', "ï"),
    ('o', "ö"),
    ('u', "ü"),
    ('y', "ÿ"),
];
const ACUTE: &[(char, &str)] = &[
    ('A', "Á"),
    ('C', "Ć"),
    ('E', "É"),
    ('I', "Í"),
    ('L', "Ĺ"),
    ('N', "Ń"),
    ('O', "Ó"),
    ('R', "Ŕ"),
    ('S', "Ś"),
    ('U', "Ú"),
    ('Y', "Ý"),
    ('Z', "Ź"),
    ('a', "á"),
    ('c', "ć"),
    ('e', "é"),
    ('i', "í"),
    ('l', "ĺ"),
    ('n', "ń"),
    ('o', "ó"),
    ('r', "ŕ"),
    ('s', "ś"),
    ('u', "ú"),
    ('y', "ý"),
    ('z', "ź"),
];
const DOT: &[(char, &str)] = &[
    ('C', "Ċ"),
    ('E', "Ė"),
    ('G', "Ġ"),
    ('I', "İ"),
    ('Z', "Ż"),
    ('c', "ċ"),
    ('e', "ė"),
    ('g', "ġ"),
    ('z', "ż"),
];
const MACRON: &[(char, &str)] = &[
    ('A', "Ā"),
    ('E', "Ē"),
    ('I', "Ī"),
    ('O', "Ō"),
    ('U', "Ū"),
    ('a', "ā"),
    ('e', "ē"),
    ('i', "ī"),
    ('o', "ō"),
    ('u', "ū"),
];
const CIRCUMFLEX: &[(char, &str)] = &[
    ('A', "Â"),
    ('C', "Ĉ"),
    ('E', "Ê"),
    ('G', "Ĝ"),
    ('H', "Ĥ"),
    ('I', "Î"),
    ('J', "Ĵ"),
    ('O', "Ô"),
    ('S', "Ŝ"),
    ('U', "Û"),
    ('W', "Ŵ"),
    ('Y', "Ŷ"),
    ('a', "â"),
    ('c', "ĉ"),
    ('e', "ê"),
    ('g', "ĝ"),
    ('h', "ĥ"),
    ('i', "î"),
    ('j', "ĵ"),
    ('o', "ô"),
    ('s', "ŝ"),
    ('u', "û"),
    ('w', "ŵ"),
    ('y', "ŷ"),
];
const GRAVE: &[(char, &str)] = &[
    ('A', "À"),
    ('E', "È"),
    ('I', "Ì"),
    ('O', "Ò"),
    ('U', "Ù"),
    ('a', "à"),
    ('e', "è"),
    ('i', "ì"),
    ('o', "ò"),
    ('u', "ù"),
];
/// The oracle writes `o` and `O` with the combining cedilla.
const CEDILLA: &[(char, &str)] = &[
    ('C', "Ç"),
    ('E', "Ȩ"),
    ('H', "Ḩ"),
    ('O', "O\u{327}"),
    ('S', "Ş"),
    ('T', "Ţ"),
    ('c', "ç"),
    ('e', "ȩ"),
    ('h', "ḩ"),
    ('o', "o\u{327}"),
    ('s', "ş"),
    ('t', "ţ"),
];
const BREVE: &[(char, &str)] = &[
    ('A', "Ă"),
    ('E', "Ĕ"),
    ('G', "Ğ"),
    ('I', "Ĭ"),
    ('O', "Ŏ"),
    ('U', "Ŭ"),
    ('a', "ă"),
    ('e', "ĕ"),
    ('g', "ğ"),
    ('i', "ĭ"),
    ('o', "ŏ"),
    ('u', "ŭ"),
];
const CARON: &[(char, &str)] = &[
    ('A', "Ǎ"),
    ('C', "Č"),
    ('D', "Ď"),
    ('E', "Ě"),
    ('G', "Ǧ"),
    ('H', "Ȟ"),
    ('I', "Ǐ"),
    ('K', "Ǩ"),
    ('L', "Ľ"),
    ('N', "Ň"),
    ('O', "Ǒ"),
    ('R', "Ř"),
    ('S', "Š"),
    ('T', "Ť"),
    ('U', "Ǔ"),
    ('Z', "Ž"),
    ('a', "ǎ"),
    ('c', "č"),
    ('d', "ď"),
    ('e', "ě"),
    ('g', "ǧ"),
    ('h', "ȟ"),
    ('i', "ǐ"),
    ('j', "ǰ"),
    ('k', "ǩ"),
    ('l', "ľ"),
    ('n', "ň"),
    ('o', "ǒ"),
    ('r', "ř"),
    ('s', "š"),
    ('t', "ť"),
    ('u', "ǔ"),
    ('z', "ž"),
];
const TILDE: &[(char, &str)] = &[
    ('A', "Ã"),
    ('I', "Ĩ"),
    ('N', "Ñ"),
    ('O', "Õ"),
    ('U', "Ũ"),
    ('a', "ã"),
    ('i', "ĩ"),
    ('n', "ñ"),
    ('o', "õ"),
    ('u', "ũ"),
];

pub(super) fn text_command(name: &str) -> Option<TextCommand> {
    TEXT_COMMANDS
        .iter()
        .find(|(known, _)| *known == name)
        .map(|(_, command)| *command)
}

pub(super) fn longest_word_prefix(word: &str) -> Option<&'static str> {
    TEXT_COMMANDS
        .iter()
        .map(|(name, _)| *name)
        .filter(|name| {
            name.starts_with(|c: char| c.is_ascii_alphabetic()) && word.starts_with(name)
        })
        .max_by_key(|name| name.len())
}

pub(super) fn starts_command_name(word: &str) -> bool {
    TEXT_COMMANDS
        .iter()
        .any(|(name, _)| name.len() > word.len() && name.starts_with(word))
}

pub(super) fn push_text_command_tokens(out: &mut String) {
    for (index, (name, _)) in TEXT_COMMANDS.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        out.push_str("\"\\\\");
        out.push_str(&name.replace('"', "\\\""));
        out.push('"');
    }
}

pub(super) fn accented(pairs: &'static [(char, &'static str)], base: char) -> Option<&'static str> {
    pairs
        .iter()
        .find(|(plain, _)| *plain == base)
        .map(|(_, accented)| *accented)
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Skipped {
    Nothing,
    Space,
    EmptyGroup,
}

impl Parser {
    pub(super) fn skip_text_command_end(&mut self) -> Skipped {
        let start = self.pos;
        self.skip_plain_space();
        if self.skip_empty_group() {
            Skipped::EmptyGroup
        } else if self.pos == start {
            Skipped::Nothing
        } else {
            Skipped::Space
        }
    }

    /// When the brace does not close right after one character, the oracle
    /// takes the `{` itself as the base.
    pub(super) fn accent_base(&mut self) -> Option<char> {
        if self.peek() == Some('{') {
            let open = self.pos;
            self.pos += 1;
            self.skip_plain_space();
            if let Some(c) = self.peek() {
                self.pos += 1;
                self.skip_plain_space();
                if self.peek() == Some('}') {
                    self.pos += 1;
                    return Some(c);
                }
            }
            self.pos = open;
        }
        let c = self.peek()?;
        self.pos += 1;
        Some(c)
    }

    pub(super) fn char_argument(&mut self) -> Parsed<char> {
        let start = self.pos;
        self.skip_plain_space();
        let after_space = self.pos > start;
        let after_group = self.peek() == Some('{');
        if after_group {
            self.pos += 1;
            self.skip_plain_space();
            if self.peek() != Some('}') {
                return self.unexpected_here(r#"white space or "}""#);
            }
            self.pos += 1;
        }
        if self.peek() != Some('`') {
            let expect = match (after_group, after_space) {
                (true, _) => r#""`""#,
                (false, true) => r#"space, "{" or "`""#,
                (false, false) => r#"letter, white space, "{" or "`""#,
            };
            return self.unexpected_here(expect);
        }
        self.pos += 1;
        match self.peek() {
            Some(c) => {
                self.pos += 1;
                Ok(c)
            }
            None => self.fail("unexpected eof"),
        }
    }

    pub(super) fn math_text_command(&mut self, name: &str, command: TextCommand) -> Parsed<Text> {
        Ok(match command {
            TextCommand::Symbol(value) => {
                if name.starts_with(char::is_alphabetic) {
                    self.skip_text_command_end();
                }
                Text::new(value)
            }
            TextCommand::Char => char_text(self.char_argument()?),
            TextCommand::Accent(pairs) => {
                self.skip_text_command_end();
                match self.accent_base() {
                    Some(base) => accented(pairs, base).map_or_else(|| char_text(base), Text::new),
                    None => Text::new(name),
                }
            }
        })
    }

    fn skip_empty_group(&mut self) -> bool {
        if self.peek() != Some('{') {
            return false;
        }
        let mut end = self.pos + 1;
        while self.chars.get(end).is_some_and(|c| is_tex_space(*c)) {
            end += 1;
        }
        if self.chars.get(end) != Some(&'}') {
            return false;
        }
        self.pos = end + 1;
        true
    }

    fn unexpected_here<T>(&self, expect: &str) -> Parsed<T> {
        let found = self.peek().map_or_else(|| "eof".to_string(), quoted);
        self.fail(weavon_ast::join_text!(
            "unexpected ",
            found,
            "\n  expecting ",
            expect
        ))
    }
}
