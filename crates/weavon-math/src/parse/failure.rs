use super::text_commands::push_text_command_tokens;
use weavon_ast::slicing::SliceExt as _;

/// A parse failure: the character offset of the problem in the formula after
/// macro expansion, and its description. Boxed to 8 bytes so `Parsed<T>` stays
/// register-sized across the recursive parser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ParseFailure(Box<ParseFailureInner>);

#[derive(Clone, Debug, PartialEq, Eq)]
struct ParseFailureInner {
    column: usize,
    message: String,
}

impl ParseFailure {
    #[cold]
    #[inline(never)]
    pub(crate) fn new(column: usize, message: String) -> Self {
        Self(Box::new(ParseFailureInner { column, message }))
    }

    pub(crate) fn message(&self) -> &str {
        &self.0.message
    }

    pub(crate) fn into_parts(self) -> (usize, String) {
        let inner = *self.0;
        (inner.column, inner.message)
    }
}

pub(super) type Parsed<T> = Result<T, ParseFailure>;

/// Shared token-list fragments for Pandoc/texmath Parsec error messages.
const TOK_SKIP: &str = r#""%", "\\label", "\\tag", "\\nonumber", whitespace, "\\allowbreak""#;
/// The same tokens as the whole list.
const SKIP_ONLY: &str = r#""%", "\\label", "\\tag", "\\nonumber", whitespace or "\\allowbreak""#;
const TOK_OPS_BASE: &str = r#""!", "'", "''", "'''", "''''", "*", "+", ",", "-", ".", "/", ":", ":=", ";", "<", "=", ">", "?", "@", "~""#;
/// The names of the environments that the oracle knows.
const ENVIRONMENT_NAMES: &str = r#""Bmatrix", "Vmatrix", "align", "alignat", "aligned", "alignedat", "array", "bmatrix", "cases", "eqnarray", "equation", "flalign", "flaligned", "gather", "gathered", "matrix", "multline", "multlined", "pmatrix", "smallmatrix", "split", "vmatrix""#;
const TOK_HYPER: &str = r#""\\hyperref", "``", "''", "`", "~""#;

const TEXT_AFTER_WORD: &str =
    r#"letter, white space, "{", text, "}", "\\", "$", "$$", "\\(" or "\\[""#;

/// The place in a list in braces where the oracle stops.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Lead {
    /// At the start of the list.
    Start,
    /// At the start of the list, after white space.
    SpacedStart,
    /// At the start of the list, after a comment or a command that the
    /// oracle reads as white space.
    Skipped,
    /// After an item.
    After,
    /// At the start of a later row of `\substack`.
    AfterRow,
}

/// The kind of list in braces.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Braces {
    Group,
    /// A row of `\substack`.
    Substack,
    /// The top level of the argument of `\operatorname`. The oracle names
    /// neither the commands that it reads as white space nor
    /// `\operatorname`.
    OperatorName,
}

/// The units of `\hspace`.
const UNITS: &str = r#""em", "pt", "in" or "cm""#;

/// The place in the width of `\hspace` where the oracle stops.
#[derive(Clone, Copy)]
pub(super) enum WidthPart {
    /// Before the number. `spaced`: after white space.
    Start { spaced: bool },
    /// After the sign or a digit before the decimal point.
    Number,
    /// After the decimal point.
    Dot,
    /// After a digit after the decimal point.
    Fraction,
    /// After the first letter of a unit.
    Unit(&'static str),
    /// After the unit.
    Close,
}

/// The place in the argument of `\num` where the oracle stops.
#[derive(Clone, Copy)]
pub(super) enum NumberPart {
    Start,
    /// After white space at the start.
    SpacedStart,
    /// After an item.
    After,
    /// After white space at the end.
    Spaced,
}

/// The place in the column description of `array` where the oracle stops.
#[derive(Clone, Copy)]
pub(super) enum ColumnPart {
    /// At the start of a group.
    Start,
    /// At the start of a group, after white space.
    SpacedStart,
    /// After a column.
    After,
}

/// What comes before the first cell of a row of a table.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RowStart {
    /// The opening of an environment without a column description.
    Opening,
    /// A control word, such as `\cr` or `\hline`, directly before.
    Word,
    /// `\\`, and comments after it.
    RowEnd,
    /// Anything else, such as white space.
    Skip,
}

/// What the oracle reads after a command and what it skips.
#[derive(Clone, Copy)]
pub(super) enum Follow {
    Brace,
    /// A star or a brace, after `\tag`.
    StarOrBrace,
    /// An option in brackets or a brace, after `\hyperref`.
    OptionOrBrace,
    /// An option in brackets, after `\\` in `equation`.
    Option,
    /// Nothing more.
    Nothing,
}

/// What the oracle can read before an argument, as a list of expected
/// tokens names it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Before {
    /// Nothing, after a delimiter of `\genfrac` without braces.
    Nothing,
    /// White space, of which the input has none before the argument.
    WhiteSpace,
    /// More white space, after some.
    Space,
    /// White space, comments and the commands that the oracle reads as
    /// white space.
    Skip,
}

/// The kind of argument.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Slot {
    /// A delimiter of `\genfrac`.
    Delimiter,
    /// The line thickness or the style of `\genfrac`.
    Option,
    /// Math, such as the numerator of `\frac`.
    Math,
    /// An option in brackets or math, after `\surd` and `\xleftarrow`.
    OptionOrMath,
    /// The argument of `\mathbin` and the other class commands.
    Class,
}

#[derive(Clone, Copy)]
pub(super) enum Expect {
    Space,
    Delimiter,
    /// The delimiter after `\big` and the other size commands.
    SizedDelimiter,
    Columns,
    Braced {
        lead: Lead,
        braces: Braces,
    },
    /// The argument of `\operatorname` without a star at the end of the
    /// input. `spaced`: after white space.
    OperatorNameArgument {
        spaced: bool,
    },
    /// A delimiter of `\genfrac` in braces. `read`: after the character.
    /// `spaced`: after white space.
    BracedDelimiter {
        read: bool,
        spaced: bool,
    },
    EndAfter,
    EndStart,
    Modulo,
    Cell,
    /// The start of the first cell of a row.
    RowStart(RowStart),
    LaterCell,
    EquationStart,
    EquationAfter,
    Dollar,
    /// A list in brackets, such as the index of `\sqrt`.
    Bracket {
        lead: Lead,
    },
    Argument {
        before: Before,
        slot: Slot,
    },
    Script,
    /// The argument of `\text` and its relatives, without a brace.
    TextArgument,
    Text,
    /// At the end of the input in a text group with no pending text.
    TextStart,
    EofAfterTextWord,
    EofAfterTextSymbol,
    EofAfterEmptyGroup,
    EofAfterTextSpace,
    EofAfterSpaceCommand,
    EofAfterTextBackslash,
    Bare(&'static str),
    /// The width of `\hspace`.
    Width(WidthPart),
    /// The argument of `\num`.
    Number(NumberPart),
    /// The brace after a command and what the oracle skips. `letter`:
    /// directly after the name.
    Follow {
        letter: bool,
        next: Follow,
    },
    Style,
    /// After a style command and white space.
    SpacedStyle,
    /// The name of an environment. `spaced`: after white space.
    Environment {
        spaced: bool,
    },
    /// The column description of `array`.
    Column(ColumnPart),
}

#[cold]
#[inline(never)]
pub(super) fn expecting(kind: Expect) -> String {
    let mut s = String::from("expecting ");
    match kind {
        Expect::Space => s.push_str(SKIP_ONLY),
        Expect::Delimiter => {
            s.push_str(TOK_SKIP);
            s.push_str(r#", "\\", ".", "<" or ">""#);
        }
        Expect::SizedDelimiter => {
            s.push_str(TOK_SKIP);
            s.push_str(r#", "\\" or "#);
            s.push_str(TOK_OPS_BASE);
        }
        Expect::Columns => {
            s.push_str(TOK_SKIP);
            s.push_str(r#", white space or "{""#);
        }
        Expect::Braced { lead, braces } => push_braced(&mut s, lead, braces),
        Expect::OperatorNameArgument { spaced } => {
            if !spaced {
                s.push_str("letter, ");
            }
            s.push_str(TOK_SKIP);
            s.push_str(r#", "*", "#);
            s.push_str(TOK_OPS_BASE);
            s.push_str(r#", "\\" or "{""#);
        }
        Expect::BracedDelimiter { read, spaced } => s.push_str(match (read, spaced) {
            (false, false) => r#"white space, "\\" or "}""#,
            (false, true) => r#"space, "\\", white space or "}""#,
            (true, false) => r#"white space or "}""#,
            (true, true) => r#"space or "}""#,
        }),
        Expect::EndAfter => {
            s.push_str(r#""\\", "{", "\\operatorname", "#);
            push_atom(&mut s);
            s.push_str(" or end of input");
        }
        Expect::EndStart => {
            push_brace_start(&mut s);
            s.push_str(" or end of input");
        }
        Expect::Modulo => {
            s.push_str(TOK_SKIP);
            s.push_str(r#", "\\", "{", "\\operatorname", letter, "#);
            push_ops(&mut s);
            s.push_str(", ");
            s.push_str(TOK_HYPER);
            s.push_str(" or ");
            push_text_command_tokens(&mut s);
        }
        Expect::Cell => {
            s.push_str(r#""\\", "\\end", "\\\\", "\\cr", "{", "\\operatorname", "#);
            push_atom(&mut s);
            s.push_str(r#", "&" or white space"#);
        }
        Expect::RowStart(start) => push_row_start(&mut s, start),
        Expect::LaterCell => s.push_str(r#""&", "\\\\", "\\cr", white space or "\\end""#),
        Expect::EquationStart => {
            s.push_str(TOK_SKIP);
            s.push_str(
                r#", white space, "\\end", "\\", "\\\\", "\\cr", "{", "\\operatorname", letter, "#,
            );
            push_ops(&mut s);
            s.push_str(", ");
            s.push_str(TOK_HYPER);
            s.push_str(" or ");
            push_text_command_tokens(&mut s);
        }
        Expect::EquationAfter => {
            s.push_str(r#""\\", "\\\\", "\\cr", "{", "\\operatorname", "#);
            push_atom(&mut s);
            s.push_str(r#", white space or "\\end""#);
        }
        Expect::Dollar => {
            s.push_str(r#""\\", "{", "\\operatorname", "#);
            push_atom(&mut s);
            s.push_str(r#" or "$""#);
        }
        Expect::Bracket { lead } => push_bracket(&mut s, lead),
        Expect::Argument { before, slot } => push_argument(&mut s, before, slot),
        Expect::Script => {
            s.push_str(TOK_SKIP);
            s.push_str(r#", "\\operatorname", "{", letter, digit, "#);
            s.push_str(TOK_OPS_BASE);
            s.push_str(r#", "_", "^", "'", "\\left", "\\lVert", "\\", "#);
            s.push_str(TOK_HYPER);
            s.push_str(" or ");
            push_text_command_tokens(&mut s);
        }
        Expect::TextArgument => {
            s.push_str(TOK_SKIP);
            s.push_str(r#", "{", "#);
            push_text_command_tokens(&mut s);
            s.push_str(r#" or "\\""#);
        }
        Expect::Text => s.push_str(r#"text, "}", "\\", "{", "$", "$$", "\\(" or "\\[""#),
        Expect::TextStart => s.push_str(r#""}", text, "\\", "{", "$", "$$", "\\(" or "\\[""#),
        Expect::EofAfterTextWord => s.push_str(TEXT_AFTER_WORD),
        Expect::EofAfterTextSymbol => s.push_str(TEXT_AFTER_WORD.at("letter, ".len()..)),
        Expect::EofAfterEmptyGroup => {
            s.push_str(TEXT_AFTER_WORD.at("letter, white space, ".len()..))
        }
        Expect::EofAfterTextSpace => {
            s.push_str("space, ");
            s.push_str(TEXT_AFTER_WORD.at("letter, white space, ".len()..));
        }
        Expect::EofAfterSpaceCommand => {
            s.push_str(r#""}", text, "\\", "{", "$", "$$", "\\(" or "\\[""#);
        }
        Expect::EofAfterTextBackslash => s.push_str(r#"text, " ", "!", ",", ":", ";" or ">""#),
        Expect::Bare(name) => s.push_str(name),
        Expect::Width(part) => push_width(&mut s, part),
        Expect::Number(part) => push_number(&mut s, part),
        Expect::Follow { letter, next } => {
            if letter {
                s.push_str("letter, ");
            }
            push_follow(&mut s, next);
        }
        Expect::Style => {
            s.push_str("letter, ");
            s.push_str(TOK_SKIP);
            s.push_str(r#", "{", "\\operatorname", "#);
            push_ops(&mut s);
            s.push_str(r#", "\\", "#);
            s.push_str(TOK_HYPER);
            s.push_str(" or ");
            push_text_command_tokens(&mut s);
        }
        Expect::SpacedStyle => {
            s.push_str(TOK_SKIP);
            s.push_str(r#", "{", "\\operatorname", letter, "#);
            push_ops(&mut s);
            s.push_str(r#", "\\", "#);
            s.push_str(TOK_HYPER);
            s.push_str(" or ");
            push_text_command_tokens(&mut s);
        }
        Expect::Environment { spaced } => {
            s.push_str(if spaced {
                "space or "
            } else {
                "white space or "
            });
            s.push_str(ENVIRONMENT_NAMES);
        }
        Expect::Column(part) => s.push_str(match part {
            ColumnPart::Start => r#"white space, letter, "|", "@", "!", ">", "<", "*" or "}""#,
            ColumnPart::SpacedStart => {
                r#"space, letter, "|", "@", "!", ">", "<", "*", white space or "}""#
            }
            ColumnPart::After => r#"letter, "|", "@", "!", ">", "<", "*", white space or "}""#,
        }),
    }
    s
}

fn push_ops(s: &mut String) {
    s.push_str(r#"digit, ".", "#);
    s.push_str(TOK_OPS_BASE);
    s.push_str(r#", "_", "^", "'", "\\left", "\\lVert""#);
}

fn push_atom(s: &mut String) {
    s.push_str("letter, ");
    push_ops(s);
    s.push_str(", ");
    s.push_str(TOK_HYPER);
    s.push_str(", ");
    push_text_command_tokens(s);
}

fn push_brace_start(s: &mut String) {
    s.push_str(TOK_SKIP);
    s.push_str(r#", "\\", "{", "\\operatorname", "#);
    push_atom(s);
}

fn push_braced(s: &mut String, lead: Lead, braces: Braces) {
    let named = braces != Braces::OperatorName;
    match lead {
        Lead::Start => s.push_str("white space, "),
        Lead::SpacedStart => s.push_str("space, "),
        Lead::Skipped | Lead::After => {}
        Lead::AfterRow => {
            s.push_str(TOK_SKIP);
            s.push_str(r#", "[", "#);
        }
    }
    if named && matches!(lead, Lead::Start | Lead::SpacedStart | Lead::Skipped) {
        s.push_str(TOK_SKIP);
        s.push_str(", ");
    }
    s.push_str(r#""\\", "{", "#);
    if named {
        s.push_str(r#""\\operatorname", "#);
    }
    push_atom(s);
    if braces == Braces::Substack {
        s.push_str(r#", "\\\\", "\\cr""#);
    }
    s.push_str(if lead == Lead::Start {
        r#" or "}""#
    } else {
        r#", white space or "}""#
    });
}

fn push_row_start(s: &mut String, start: RowStart) {
    match start {
        RowStart::Opening => {
            s.push_str(TOK_SKIP);
            s.push_str(", white space, ");
        }
        RowStart::Word => {
            s.push_str("letter, ");
            s.push_str(TOK_SKIP);
            s.push_str(", ");
        }
        RowStart::RowEnd => s.push_str(
            r#""%", "[", "\\label", "\\tag", "\\nonumber", whitespace, "\\allowbreak", "#,
        ),
        RowStart::Skip => {
            s.push_str(TOK_SKIP);
            s.push_str(", ");
        }
    }
    s.push_str(r#""\\hline", "\\", "\\end", "\\\\", "\\cr", "{", "\\operatorname", "#);
    if start != RowStart::Word {
        s.push_str("letter, ");
    }
    push_ops(s);
    s.push_str(", ");
    s.push_str(TOK_HYPER);
    s.push_str(", ");
    push_text_command_tokens(s);
    s.push_str(if start == RowStart::Opening {
        r#" or "&""#
    } else {
        r#", "&" or white space"#
    });
}

fn push_bracket(s: &mut String, lead: Lead) {
    s.push_str(match lead {
        Lead::Start => "white space, ",
        Lead::SpacedStart => "space, ",
        _ => "",
    });
    s.push_str(r#""\\", "]", "{", "\\operatorname", letter, "#);
    push_ops(s);
    s.push_str(", ");
    s.push_str(TOK_HYPER);
    s.push_str(if lead == Lead::Start { " or " } else { ", " });
    push_text_command_tokens(s);
    if lead != Lead::Start {
        s.push_str(" or white space");
    }
}

fn push_argument(s: &mut String, before: Before, slot: Slot) {
    match before {
        Before::Nothing => {}
        Before::WhiteSpace => s.push_str("white space, "),
        Before::Space => s.push_str("space, "),
        Before::Skip => {
            s.push_str(TOK_SKIP);
            s.push_str(", ");
        }
    }
    match slot {
        Slot::Delimiter => {
            s.push_str(r#""{", "\\" or "#);
            s.push_str(TOK_OPS_BASE);
        }
        Slot::Option => {
            s.push_str(r#""{", "#);
            s.push_str(TOK_OPS_BASE);
            s.push_str(r#" or "\\""#);
        }
        Slot::Math | Slot::OptionOrMath => {
            if slot == Slot::OptionOrMath {
                s.push_str(r#""[", "#);
            }
            s.push_str(TOK_OPS_BASE);
            s.push_str(r#", "\\" or "{""#);
        }
        Slot::Class => {
            s.push_str(r#""{", letter, digit, ".", "#);
            s.push_str(TOK_OPS_BASE);
            s.push_str(r#", "_", "^", "'", "\\left", "\\lVert", "\\", "#);
            s.push_str(TOK_HYPER);
            s.push_str(" or ");
            push_text_command_tokens(s);
        }
    }
}

fn push_width(s: &mut String, part: WidthPart) {
    match part {
        WidthPart::Start { spaced } => {
            s.push_str(if spaced { "space, " } else { "white space, " });
            s.push_str(r#""-", digit, ".", "#);
            s.push_str(UNITS);
        }
        WidthPart::Number => {
            s.push_str(r#"digit, ".", "#);
            s.push_str(UNITS);
        }
        WidthPart::Dot => s.push_str("digit"),
        WidthPart::Fraction => {
            s.push_str("digit, ");
            s.push_str(UNITS);
        }
        WidthPart::Unit(name) => {
            s.push('"');
            s.push_str(name);
            s.push('"');
        }
        WidthPart::Close => {
            s.push_str(TOK_SKIP);
            s.push_str(r#", white space or "}""#);
        }
    }
}

fn push_number(s: &mut String, part: NumberPart) {
    const ITEMS: &str = r#""+", "-", ",", "+-", "i", "e", "x", " ""#;
    match part {
        NumberPart::Start => {
            s.push_str("white space, ");
            s.push_str(ITEMS);
            s.push_str(r#" or "}""#);
        }
        NumberPart::SpacedStart => {
            s.push_str("space, ");
            s.push_str(ITEMS);
            s.push_str(r#", white space or "}""#);
        }
        NumberPart::After => {
            s.push_str(ITEMS);
            s.push_str(r#", white space or "}""#);
        }
        NumberPart::Spaced => s.push_str(r#"space or "}""#),
    }
}

fn push_follow(s: &mut String, next: Follow) {
    if matches!(next, Follow::Nothing) {
        s.push_str(SKIP_ONLY);
    } else {
        s.push_str(TOK_SKIP);
    }
    s.push_str(match next {
        Follow::Brace => r#" or "{""#,
        Follow::StarOrBrace => r#", "*" or "{""#,
        Follow::OptionOrBrace => r#", "[" or "{""#,
        Follow::Option => r#" or "[""#,
        Follow::Nothing => "",
    });
}
