use weavon_ast::Text;

use super::arguments::{Gap, SYMBOL_TOKENS};
use super::failure::{Before, Expect, Follow, Parsed, Slot};
use super::groups::paired_bars;
use super::text::padded_text;
use super::text_commands::text_command;
use super::{
    LIMIT_FUNCS, Parser, Stop, Target, char_class, char_text, classed, compound_operator, flatten,
    is_tex_space, primes, quoted, single,
};
use crate::symbols::negation;
use crate::tree::{Aligns, Alphabet, Class, Exp, Mark, Space, Wrap};

const fn space(width: &'static str, text: &'static str) -> Space {
    Space {
        width: Text::const_new(width),
        text: Some(Text::const_new(text)),
    }
}

pub(super) const THIN: Space = space("0.167em", "\u{2006}");
pub(super) const MEDIUM: Space = space("0.222em", "\u{a0}");
pub(super) const THICK: Space = space("0.278em", "\u{2005}");
pub(super) const NEGATIVE: Space = space("-0.167em", "\u{200a}");
/// The space that the oracle puts next to text with a space at its edge.
pub(super) const TEXT_EDGE: Space = space("0.333em", "");

/// The slash of `\not` over a group. The inline list cannot show it.
const SLASH: Mark = Mark {
    mathml: "\u{338}",
    inline: None,
    under: false,
};

fn lookup_space(name: &str) -> Option<Space> {
    Some(weavon_ast::match_name! { name,
        "\n" | " " | ":" | ">" => MEDIUM,
        "!" | "negthinspace" => NEGATIVE,
        "," | "thinspace" => THIN,
        ";" | "thickspace" => THICK,
        "negmedspace" => space("-0.222em", "\u{200a}"),
        "negthickspace" => space("-0.278em", "\u{200a}"),
        "enspace" => space("0.5em", "\u{2000}"),
        "qquad" => space("2.0em", "\u{200a}\u{2001}\u{2001}"),
        "quad" => space("1.0em", "\u{200a}\u{2001}"),
        _ => return None,
    })
}

/// Packed accent table: `name|mathml|inline|u` (empty inline = None, `1` = under).
const ACCENTS_PACKED: &str = "\
acute|\u{301}|\u{301}|0\n\
bar|\u{203e}|\u{304}|0\n\
breve|\u{306}|\u{306}|0\n\
check|\u{30c}|\u{30c}|0\n\
Dot|\u{307}|\u{307}|0\n\
Vec|\u{2192}|\u{20d7}|0\n\
ddddot|\u{20dc}||0\n\
dddot|\u{20db}||0\n\
ddot|\u{308}||0\n\
dot|\u{307}|\u{307}|0\n\
grave|\u{300}|\u{300}|0\n\
hat|\u{302}|\u{302}|0\n\
mathring|\u{30a}|\u{30a}|0\n\
overbrace|\u{23de}||0\n\
overleftarrow|\u{20d6}|\u{20d6}|0\n\
overleftrightarrow|\u{20e1}||0\n\
overbracket|\u{23b4}||0\n\
overline|\u{af}||0\n\
overparen|\u{23dc}||0\n\
overrightarrow|\u{2192}|\u{20d7}|0\n\
tilde|\u{303}|\u{303}|0\n\
underbrace|\u{23df}||1\n\
underbracket|\u{23b5}||1\n\
underleftarrow|\u{20ee}||0\n\
underline|_||1\n\
underparen|\u{23dd}||1\n\
underrightarrow|\u{20ef}||0\n\
utilde|\u{330}||0\n\
vec|\u{2192}|\u{20d7}|0\n\
widehat|\u{302}|\u{302}|0\n\
widetilde|\u{303}|\u{303}|0";

fn lookup_accent(name: &str) -> Option<Mark> {
    for line in ACCENTS_PACKED.lines() {
        let (k, rest) = line.split_once('|')?;
        if k == name {
            let (mathml, rest) = rest.split_once('|')?;
            let (inline, under) = rest.split_once('|')?;
            return Some(Mark {
                mathml,
                inline: (!inline.is_empty()).then_some(inline),
                under: under == "1",
            });
        }
    }
    None
}

const fn alphabet(
    ident: &'static str,
    other: &'static str,
    wrap: Wrap,
    inline_chars: bool,
) -> Alphabet {
    Alphabet {
        ident,
        other,
        wrap,
        inline_chars,
        upright_bold: false,
    }
}

pub(super) const NORMAL: Alphabet = alphabet("normal", "normal", Wrap::Plain, false);
const BOLD: Alphabet = alphabet("bold-italic", "bold", Wrap::Strong, false);
const UPRIGHT_BOLD: Alphabet = Alphabet {
    upright_bold: true,
    ..BOLD
};
const DOUBLE_STRUCK: Alphabet = alphabet("double-struck", "double-struck", Wrap::Plain, true);
const SCRIPT: Alphabet = alphabet("script", "script", Wrap::Plain, true);

static ALPHABET_POOL: [Alphabet; 13] = [
    NORMAL,                                                                // 0
    BOLD,                                                                  // 1
    UPRIGHT_BOLD,                                                          // 2
    DOUBLE_STRUCK,                                                         // 3
    SCRIPT,                                                                // 4
    alphabet("bold-script", "bold-script", Wrap::Strong, true),            // 5
    alphabet("bold-fraktur", "bold-fraktur", Wrap::Strong, true),          // 6
    alphabet("bold-italic", "bold-italic", Wrap::StrongEmph, false),       // 7
    alphabet("fraktur", "fraktur", Wrap::Plain, true),                     // 8
    alphabet("italic", "italic", Wrap::Emph, false),                       // 9
    alphabet("sans-serif", "sans-serif", Wrap::Plain, false),              // 10
    alphabet("sans-serif-italic", "sans-serif-italic", Wrap::Emph, false), // 11
    alphabet("monospace", "monospace", Wrap::Code, false),                 // 12
];

const ALPHABETS_PACKED: &str = "bm=1 boldsymbol=1 mathbb=3 mathbf=2 mathbfcal=5 mathbffrak=6 mathbfit=7 mathcal=4 mathds=3 mathfrak=8 mathit=9 mathrm=0 mathscr=4 mathsf=10 mathsfit=11 mathtt=12 mathup=0 pmb=1";

pub(super) fn lookup_alphabet(name: &str) -> Option<&'static Alphabet> {
    for entry in ALPHABETS_PACKED.split(' ') {
        if let Some((k, idx)) = entry.split_once('=')
            && k == name
        {
            return idx.parse::<usize>().ok().and_then(|i| ALPHABET_POOL.get(i));
        }
    }
    None
}

fn lookup_text_style(name: &str) -> Option<&'static Alphabet> {
    let idx = weavon_ast::match_name! { name,
        "textbf" => 1,
        "textit" => 9,
        "textsf" => 10,
        "texttt" => 12,
        _ => return None,
    };
    ALPHABET_POOL.get(idx)
}

/// The size commands: the name without `l` or `r` at its end, and the size.
pub(super) fn lookup_size(name: &str) -> Option<&'static str> {
    Some(weavon_ast::match_name! { name,
        "Big" => "180%",
        "Bigg" => "300%",
        "big" => "120%",
        "bigg" => "240%",
        _ => return None,
    })
}

/// The class and the text of the delimiter command `name`, when the sorted
/// list `accepted` holds it.
pub(super) fn delimiter_command(
    name: &str,
    is_accepted: fn(&str) -> bool,
) -> Option<(Class, &'static str)> {
    weavon_ast::match_name! { name,
        "{" => Some((Class::Open, "{")),
        "}" => Some((Class::Close, "}")),
        "|" => Some((Class::Close, "\u{2225}")),
        _ => is_accepted(name).then(|| symbol(name)).flatten(),
    }
}

pub(super) fn symbol(name: &str) -> Option<(Class, &'static str)> {
    let (class, text) = crate::symbols::symbol(name)?;
    let class = match class {
        Class::Func if LIMIT_FUNCS.contains(&name) => Class::FuncLimits,
        other => other,
    };
    Some((class, text))
}

pub(super) fn symbol_text_command(name: &str) -> bool {
    match symbol(name) {
        Some((class, _)) if class != Class::Text => false,
        _ => text_command(name).is_some(),
    }
}

#[inline(never)]
pub(super) fn sym(class: Class, text: &str) -> Exp {
    Exp::Sym(class, crate::text_new(text))
}

/// The handler of one command or of a family of commands.
type Handler = fn(&mut Parser, &str) -> Parsed<Option<Exp>>;

impl Parser {
    pub(super) fn atom(&mut self) -> Parsed<Exp> {
        let Some(c) = self.peek() else {
            return self.fail("unexpected eof");
        };
        if c.is_ascii_digit() || (c == '.' && self.peek_at(1).is_some_and(|d| d.is_ascii_digit())) {
            return Ok(self.number());
        }
        if c == '\'' {
            let start = self.pos;
            while self.pos - start < 4 && self.peek() == Some('\'') {
                self.pos += 1;
            }
            return Ok(Exp::Sym(Class::Ord, primes(self.pos - start)));
        }
        self.pos += 1;
        let exp = match c {
            '{' => single(self.list(Stop::Brace)?),
            '\\' => return self.command(),
            '~' => Exp::Space(MEDIUM),
            '+' => sym(Class::Bin, "+"),
            '-' => sym(Class::Bin, "\u{2212}"),
            '*' => sym(Class::Bin, "*"),
            ':' if self.peek() == Some('=') => {
                self.pos += 1;
                sym(Class::Rel, ":=")
            }
            '=' | '<' | '>' | ':' => Exp::Sym(Class::Rel, char_text(c)),
            ',' | ';' => Exp::Sym(Class::Punct, char_text(c)),
            '(' | '[' | '|' => Exp::Sym(Class::Open, char_text(c)),
            ')' | ']' => Exp::Sym(Class::Close, char_text(c)),
            '.' | '/' | '!' | '?' | '@' => Exp::Sym(Class::Ord, char_text(c)),
            '`' => Exp::Text(None, Text::const_new("\u{2018}")),
            c if !c.is_ascii() => Exp::Sym(char_class(c), char_text(c)),
            c if c.is_ascii_alphabetic() => Exp::Sym(Class::Ident, char_text(c)),
            _ => {
                self.pos -= 1;
                return self.unexpected();
            }
        };
        Ok(exp)
    }

    /// The expression of the command `name`. `None`: the oracle does not
    /// know the command.
    ///
    /// Each command has its own handler function. The frame of this function
    /// stays small, and a deep formula has one frame of it for each nested
    /// command.
    pub(super) fn known_command(&mut self, name: &str) -> Parsed<Option<Exp>> {
        let handler: Handler = if lookup_space(name).is_some() {
            Parser::space_command
        } else if lookup_accent(name).is_some() {
            Parser::accent_command
        } else if lookup_alphabet(name).is_some() {
            Parser::alphabet_command
        } else if self.size(name).is_some() {
            Parser::sized_command
        } else {
            weavon_ast::match_name! { name,
                "{" | "}" | "|" | "$" | "%" | "#" | "&" | "_" | "^" => Parser::escaped_command,
                "ensuremath" => Parser::ensuremath_command,
                "frac" | "dfrac" | "tfrac" | "binom" => Parser::fraction_command,
                "genfrac" => Parser::genfrac_command,
                "sqrt" | "surd" => Parser::root_command,
                "left" => Parser::left_command,
                "text" | "mbox" | "textrm" | "textbf" | "textit" | "textsf" | "texttt" => {
                    Parser::text_style_command
                },
                "operatorname" => Parser::operatorname_command,
                "mathop" => Parser::mathop_command,
                "lVert" => Parser::bars_command,
                "end" => Parser::end_command,
                "mathbin" | "mathrel" | "mathord" | "mathpunct" | "mathopen" | "mathclose" => {
                    Parser::class_name_command
                },
                "displaystyle" | "textstyle" | "scriptstyle" | "scriptscriptstyle" => {
                    Parser::style_command_argument
                },
                "color" => Parser::color_command,
                "boxed" | "cancel" | "bcancel" | "xcancel" | "phantom" => Parser::enclose_command,
                "stackrel" | "overset" | "underset" => Parser::stack_command,
                "underbar" => Parser::underbar_command,
                "hspace" => Parser::hspace_command,
                "hyperref" => Parser::hyperref_command,
                "num" => Parser::num_command,
                "xrightarrow" | "xleftarrow" => Parser::arrow_command,
                "substack" => Parser::substack_command,
                "bmod" | "mod" | "pmod" | "pod" => Parser::modulo_command,
                "not" => Parser::not_command,
                "begin" => Parser::begin_command,
                _ => Parser::symbol_command,
            }
        };
        handler(self, name)
    }

    fn space_command(&mut self, name: &str) -> Parsed<Option<Exp>> {
        Ok(lookup_space(name).map(Exp::Space))
    }

    fn accent_command(&mut self, name: &str) -> Parsed<Option<Exp>> {
        let Some(mark) = lookup_accent(name) else {
            return Ok(None);
        };
        let body = Box::new(self.argument()?);
        Ok(Some(Exp::Accent { body, mark }))
    }

    fn alphabet_command(&mut self, name: &str) -> Parsed<Option<Exp>> {
        let Some(alphabet) = lookup_alphabet(name) else {
            return Ok(None);
        };
        let arg = self.argument()?;
        Ok(Some(Exp::Styled(alphabet, flatten(arg))))
    }

    fn sized_command(&mut self, name: &str) -> Parsed<Option<Exp>> {
        match self.size(name) {
            Some(percent) => Ok(Some(self.sized(name, percent)?)),
            None => Ok(None),
        }
    }

    fn escaped_command(&mut self, name: &str) -> Parsed<Option<Exp>> {
        Ok(Some(weavon_ast::match_name! { name,
            "{" => sym(Class::Open, "{"),
            "}" => sym(Class::Close, "}"),
            "|" => sym(Class::Close, "\u{2225}"),
            _ => sym(Class::Ord, name),
        }))
    }

    fn ensuremath_command(&mut self, name: &str) -> Parsed<Option<Exp>> {
        self.brace_after(name)?;
        Ok(Some(self.expression()?))
    }

    /// Skips to the brace after the command `name`, and fails when no brace
    /// comes.
    fn brace_after(&mut self, name: &str) -> Parsed<()> {
        self.skip_space()?;
        if self.peek() == Some('{') {
            return Ok(());
        }
        self.fail_expect(
            &weavon_ast::join_text!("unexpected control sequence \\", name),
            Expect::Follow {
                letter: false,
                next: Follow::Brace,
            },
        )
    }

    fn fraction_command(&mut self, name: &str) -> Parsed<Option<Exp>> {
        Ok(Some(weavon_ast::match_name! { name,
            "dfrac" => Exp::Display(true, Box::new(self.fraction(true)?)),
            "tfrac" => Exp::Display(false, Box::new(self.fraction(true)?)),
            "binom" => Exp::Fenced {
                open: Some(crate::text_new("(")),
                body: vec![self.fraction(false)?],
                close: Some(crate::text_new(")")),
            },
            _ => self.fraction(true)?,
        }))
    }

    fn genfrac_command(&mut self, _name: &str) -> Parsed<Option<Exp>> {
        Ok(Some(self.genfrac()?))
    }

    /// `\sqrt` and `\surd`. Only `\sqrt` stands alone as a symbol.
    fn root_command(&mut self, name: &str) -> Parsed<Option<Exp>> {
        let sqrt = name == "sqrt";
        if !sqrt {
            self.first_argument(Slot::OptionOrMath)?;
        }
        self.skip_space()?;
        Ok(Some(if self.peek() == Some('[') {
            self.pos += 1;
            let index = self.list(Stop::Bracket)?;
            let body = self.argument()?;
            Exp::Root(Box::new(body), Box::new(single(index)))
        } else if matches!(self.peek(), None | Some('}')) {
            sym(Class::Op, "\u{221a}")
        } else {
            Exp::Sqrt(Box::new(self.argument_with(sqrt)?))
        }))
    }

    fn left_command(&mut self, _name: &str) -> Parsed<Option<Exp>> {
        match self.fenced()? {
            Some(exp) => Ok(Some(exp)),
            None => self.fail_expect("unexpected control sequence \\left", Expect::Delimiter),
        }
    }

    fn text_style_command(&mut self, name: &str) -> Parsed<Option<Exp>> {
        let style = weavon_ast::match_name! { name,
            "text" | "mbox" | "textrm" => None,
            _ => lookup_text_style(name),
        };
        Ok(Some(self.text_command(name, style)?))
    }

    fn operatorname_command(&mut self, _name: &str) -> Parsed<Option<Exp>> {
        let star = self.peek() == Some('*');
        if star {
            self.pos += 1;
        }
        Ok(Some(self.operator_name(star)?))
    }

    fn mathop_command(&mut self, _name: &str) -> Parsed<Option<Exp>> {
        let (start, depth) = (self.pos, self.depth);
        let arg = self.argument_with(true);
        if let Some(exp) = arg.as_ref().ok().and_then(|arg| classed(Class::Op, arg)) {
            return Ok(Some(exp));
        }
        let end = self.pos;
        (self.pos, self.depth) = (start, depth);
        match (self.operator(Class::Func), arg) {
            (Ok(exp), _) => Ok(Some(exp)),
            (Err(_), Ok(arg)) => {
                (self.pos, self.depth) = (end, depth);
                Ok(Some(match self.target {
                    Target::Writers => compound_operator(&arg),
                    Target::Layout => Exp::Limits(Box::new(arg)),
                }))
            }
            // The oracle reports the parse error of the argument, not the missing conversion.
            (Err(_), Err(failure)) => Err(failure),
        }
    }

    fn bars_command(&mut self, name: &str) -> Parsed<Option<Exp>> {
        let place = self.pos - 6;
        let paired = self
            .paired_bars
            .get_or_insert_with(|| paired_bars(&self.chars))
            .binary_search(&place)
            .is_ok();
        if !paired {
            return Ok(symbol(name).map(|(class, text)| sym(class, text)));
        }
        let body = self.list(Stop::Bars)?;
        Ok(Some(Exp::Fenced {
            open: Some(crate::text_new("\u{2016}")),
            body,
            close: Some(crate::text_new("\u{2016}")),
        }))
    }

    /// An `\end` outside an environment.
    fn end_command(&mut self, _name: &str) -> Parsed<Option<Exp>> {
        self.skip_space()?;
        let found = match self.peek() {
            Some(c) => weavon_ast::join_text!("unexpected ", quoted(c)),
            None => "unexpected eof".to_string(),
        };
        self.fail_expect(&found, Expect::Space)
    }

    fn class_name_command(&mut self, name: &str) -> Parsed<Option<Exp>> {
        Ok(Some(self.class_command(name)?))
    }

    fn style_command_argument(&mut self, _name: &str) -> Parsed<Option<Exp>> {
        Ok(Some(self.expression()?))
    }

    fn color_command(&mut self, name: &str) -> Parsed<Option<Exp>> {
        self.brace_after(name)?;
        self.argument()?;
        Ok(Some(self.next_argument()?))
    }

    fn enclose_command(&mut self, name: &str) -> Parsed<Option<Exp>> {
        let body = Box::new(self.argument()?);
        Ok(Some(weavon_ast::match_name! { name,
            "phantom" => Exp::Phantom(body),
            "boxed" => Exp::Enclose("box", body),
            "cancel" => Exp::Enclose("updiagonalstrike", body),
            "bcancel" => Exp::Enclose("downdiagonalstrike", body),
            _ => Exp::Enclose("updiagonalstrike downdiagonalstrike", body),
        }))
    }

    fn stack_command(&mut self, name: &str) -> Parsed<Option<Exp>> {
        let script = Some(Box::new(self.argument()?));
        let base = Box::new(self.next_argument()?);
        let (under, over) = if name == "underset" {
            (script, None)
        } else {
            (None, script)
        };
        Ok(Some(Exp::Stack { base, under, over }))
    }

    /// `\underbar`: a line below the argument that is not an accent.
    fn underbar_command(&mut self, _name: &str) -> Parsed<Option<Exp>> {
        let base = Box::new(self.argument()?);
        Ok(Some(Exp::Stack {
            base,
            under: Some(Box::new(sym(Class::Op, "\u{331}"))),
            over: None,
        }))
    }

    /// `\hyperref[LABEL]{BODY}`: the oracle reads the label as math, drops
    /// it and keeps the body.
    fn hyperref_command(&mut self, _name: &str) -> Parsed<Option<Exp>> {
        let after_name = self.pos;
        self.skip_space()?;
        let mut next = Follow::OptionOrBrace;
        if self.peek() == Some('[') {
            self.pos += 1;
            self.list(Stop::Bracket)?;
            self.skip_space()?;
            next = Follow::Brace;
        }
        if self.peek() != Some('{') {
            let letter = self.pos == after_name;
            return self.fail_at_cursor(Expect::Follow { letter, next });
        }
        Ok(Some(self.expression()?))
    }

    fn arrow_command(&mut self, name: &str) -> Parsed<Option<Exp>> {
        let arrow = if name == "xrightarrow" {
            "\u{2192}"
        } else {
            "\u{2190}"
        };
        self.first_argument(Slot::OptionOrMath)?;
        let mut under = None;
        if self.peek() == Some('[') {
            self.pos += 1;
            under = Some(Box::new(single(self.list(Stop::Bracket)?)));
        }
        let over = Some(Box::new(self.argument()?));
        Ok(Some(Exp::Stack {
            base: Box::new(sym(Class::Op, arrow)),
            under,
            over,
        }))
    }

    fn substack_command(&mut self, name: &str) -> Parsed<Option<Exp>> {
        self.brace_after(name)?;
        self.pos += 1;
        let rows = self.rows(Stop::Brace, true)?;
        Ok(Some(Exp::Table {
            aligns: Aligns::All("center"),
            rows,
            cells_in_mrow: true,
        }))
    }

    fn modulo_command(&mut self, name: &str) -> Parsed<Option<Exp>> {
        Ok(Some(self.modulo(name)?))
    }

    fn not_command(&mut self, _name: &str) -> Parsed<Option<Exp>> {
        self.negation()
    }

    fn begin_command(&mut self, _name: &str) -> Parsed<Option<Exp>> {
        self.begin()
    }

    fn symbol_command(&mut self, name: &str) -> Parsed<Option<Exp>> {
        if let Some((class, text)) = symbol(name).filter(|(class, _)| *class != Class::Text) {
            return Ok(Some(sym(class, text)));
        }
        let Some(command) = text_command(name) else {
            return Ok(None);
        };
        let text = self.math_text_command(name, command)?;
        Ok(Some(if text.as_str() == " " {
            padded_text(None, text)
        } else {
            Exp::Sym(Class::Text, text)
        }))
    }

    fn fraction(&mut self, line: bool) -> Parsed<Exp> {
        let num = Box::new(self.argument()?);
        let den = Box::new(self.next_argument()?);
        Ok(Exp::Frac { num, den, line })
    }

    /// `\genfrac{open}{close}{thickness}{style}{num}{den}`. A thickness of
    /// `0pt` removes the line, and a style of `0` gives display style to a
    /// fraction with a line. The oracle ignores other values.
    fn genfrac(&mut self) -> Parsed<Exp> {
        self.first_argument(Slot::Delimiter)?;
        let (open, gap) = self.genfrac_delimiter(Gap::Skip)?;
        let (close, gap) = self.genfrac_delimiter(gap)?;
        let thickness = self.genfrac_option(gap)?;
        let gap = self.gap();
        let style = self.genfrac_option(gap)?;
        let num = Box::new(self.next_argument()?);
        let den = Box::new(self.next_argument()?);
        let line = thickness.as_deref() != Some("0pt");
        let mut frac = Exp::Frac { num, den, line };
        if line && style.as_deref() == Some("0") {
            frac = Exp::Display(true, Box::new(frac));
        }
        Ok(Exp::Fenced {
            open,
            body: vec![frac],
            close,
        })
    }

    /// A delimiter of `\genfrac`, with the gap after it. A delimiter is one
    /// character, after a backslash or not. In braces it can have white
    /// space around it, or be absent.
    fn genfrac_delimiter(&mut self, gap: Gap) -> Parsed<(Option<Text>, Gap)> {
        let before = self.skip_gap(gap)?;
        match self.peek() {
            None | Some('}') => self.fail_at_cursor(Expect::Argument {
                before,
                slot: Slot::Delimiter,
            }),
            Some('{') => {
                self.pos += 1;
                let spaced = self.skip_gap(Gap::WhiteSpace)? == Before::Space;
                let delimiter = match self.peek() {
                    Some('}') => None,
                    None => {
                        let expect = Expect::BracedDelimiter {
                            read: false,
                            spaced,
                        };
                        return self.fail_expect("unexpected eof", expect);
                    }
                    Some(_) => Some(self.delimiter_character()?),
                };
                let spaced = self.skip_gap(Gap::WhiteSpace)? == Before::Space;
                if self.peek() != Some('}') {
                    return self.fail_at_cursor(Expect::BracedDelimiter { read: true, spaced });
                }
                self.pos += 1;
                Ok((delimiter, Gap::Skip))
            }
            Some(_) => Ok((Some(self.delimiter_character()?), Gap::Nothing)),
        }
    }

    /// One character, after a backslash or not.
    fn delimiter_character(&mut self) -> Parsed<Text> {
        if self.peek() == Some('\\') {
            self.pos += 1;
        }
        let Some(c) = self.peek() else {
            return self.fail("unexpected eof");
        };
        self.pos += 1;
        Ok(char_text(c))
    }

    /// The thickness or the style of `\genfrac`. The oracle reads it as an
    /// argument and uses only the text in braces, without white space around
    /// it.
    fn genfrac_option(&mut self, gap: Gap) -> Parsed<Option<String>> {
        let before = self.skip_gap(gap)?;
        let start = self.pos;
        match self.peek() {
            // After a delimiter without braces, white space is not an
            // argument.
            Some(c) if c != '}' && !is_tex_space(c) => {
                self.argument()?;
                Ok((c == '{').then(|| {
                    let inner = self.chars.get(start + 1..self.pos - 1).unwrap_or_default();
                    let text: String = inner.iter().collect();
                    text.trim_matches(is_tex_space).to_string()
                }))
            }
            _ => self.fail_at_cursor(Expect::Argument {
                before,
                slot: Slot::Option,
            }),
        }
    }

    /// `\mathbin` and the other commands that set the class of their
    /// argument.
    fn class_command(&mut self, name: &str) -> Parsed<Exp> {
        let class = weavon_ast::match_name! { name,
            "mathbin" => Class::Bin,
            "mathrel" => Class::Rel,
            "mathpunct" => Class::Punct,
            "mathopen" => Class::Open,
            "mathclose" => Class::Close,
            _ => Class::Ord,
        };
        self.first_argument(Slot::Class)?;
        let arg = self.argument()?;
        Ok(classed(class, &arg).unwrap_or(arg))
    }

    /// `\bmod`, `\mod`, `\pmod` and `\pod` with their argument.
    fn modulo(&mut self, name: &str) -> Parsed<Exp> {
        self.skip_space()?;
        if matches!(self.peek(), None | Some('}')) {
            return self.fail_expect(
                &weavon_ast::join_text!("unexpected control sequence \\", name),
                Expect::Modulo,
            );
        }
        let arg = self.argument()?;
        let wide = space("0.444em", "\u{2000}");
        let mut items = vec![Exp::Space(if name == "mod" { wide } else { MEDIUM })];
        let parens = matches!(name, "pmod" | "pod");
        if parens {
            items.push(sym(Class::Open, "("));
        }
        if name != "pod" {
            items.push(sym(Class::Func, "mod"));
            items.push(Exp::Space(MEDIUM));
        }
        items.push(arg);
        if parens {
            items.push(sym(Class::Close, ")"));
        }
        Ok(Exp::Group(items))
    }

    /// `\not` with the symbol after it.
    fn negation(&mut self) -> Parsed<Option<Exp>> {
        fn append_slash(mut text: Text) -> Text {
            text.push('\u{338}');
            text
        }
        self.first_argument(Slot::Math)?;
        let start = self.pos;
        let first = self.peek();
        let arg = self.argument();
        let exp = match (first, arg) {
            (Some('{'), arg) => Exp::Accent {
                body: Box::new(arg?),
                mark: SLASH,
            },
            (_, Ok(Exp::Sym(Class::Rel, text))) => {
                let negated =
                    negation(text.as_str()).map_or_else(|| append_slash(text), crate::text_new);
                Exp::Sym(Class::Rel, negated)
            }
            (_, Ok(Exp::Sym(Class::Ident, text))) => Exp::Sym(Class::Ident, append_slash(text)),
            // An upright Greek letter is negated as a command, not as a
            // character.
            (Some('\\'), Ok(Exp::Sym(Class::IdentUpright, text))) => {
                Exp::Sym(Class::Ident, append_slash(text))
            }
            (_, Ok(Exp::Num(text))) => Exp::Num(append_slash(text)),
            (Some(c), Ok(Exp::Sym(..))) if c != '\\' && !SYMBOL_TOKENS.contains(c) => {
                Exp::Sym(Class::Ident, append_slash(char_text(c)))
            }
            // The oracle reads one token after `\not` and fails after it.
            _ => {
                self.pos = start + 1;
                if first == Some('\\') {
                    self.control_name()?;
                }
                self.skip_space()?;
                return self.fail_at_cursor(Expect::Space);
            }
        };
        Ok(Some(exp))
    }
}

#[cfg(test)]
mod tests {
    use super::ALPHABETS_PACKED;

    #[test]
    fn alphabets_table_is_strictly_sorted() {
        let names: Vec<&str> = ALPHABETS_PACKED
            .split(' ')
            .filter_map(|e| e.split_once('=').map(|(k, _)| k))
            .collect();
        for pair in names.windows(2) {
            assert!(
                pair[0] < pair[1],
                "ALPHABETS out of order: {:?} >= {:?}",
                pair[0],
                pair[1]
            );
        }
    }
}
