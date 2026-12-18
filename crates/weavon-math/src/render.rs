//! The two outputs: MathML text and the inline list.

use std::fmt::Write as _;
use std::sync::OnceLock;
use weavon_ast::slicing::SliceExt as _;

use weavon_ast::{Attr, Inline};

use crate::MathMlFlavor;
use crate::symbols::{is_accent_symbol, is_unprintable, symbols};
use crate::tree::{Aligns, Alphabet, Class, Exp, Row, Wrap};

/// Large operators that take their scripts above and below in display math.
const LIMIT_OPS: &[&str] = &[
    "\u{2210}", "\u{220f}", "\u{2211}", "\u{22c0}", "\u{22c1}", "\u{22c2}", "\u{22c3}", "\u{2a06}",
];

/// The class that a neighbour sees.
pub(crate) fn class_of(exp: &Exp) -> Class {
    match exp {
        Exp::Sym(Class::Ident | Class::IdentUpright | Class::Text, _) => Class::Ord,
        Exp::Sym(Class::Func | Class::FuncLimits, _) => Class::Func,
        Exp::Sym(class, _) => *class,
        _ => Class::Ord,
    }
}

/// Advances one step of the TeX binary-operator / punctuation class rule
/// without allocating a `Vec<Class>`.
#[inline]
fn step_class(items: &[Exp], i: usize, prev: Option<Class>, prev_raw_punct: bool) -> (Class, bool) {
    let raw = class_of(items.at(i));
    let mut class = raw;
    if class == Class::Bin {
        let next = items.get(i + 1).map(class_of);
        let no_left = prev_raw_punct
            || matches!(
                prev,
                None | Some(Class::Bin | Class::Rel | Class::Open | Class::Punct | Class::Op)
            );
        let no_right = matches!(next, Some(Class::Rel | Class::Close | Class::Punct));
        if no_left || no_right {
            class = Class::Ord;
        }
    }
    // A punctuation mark with no left operand takes no space after it.
    if class == Class::Punct
        && matches!(
            prev,
            Some(Class::Open | Class::Op | Class::Rel | Class::Punct)
        )
    {
        class = Class::Ord;
    }
    (class, raw == Class::Punct)
}

/// The classes of the items of a list after the TeX rule for binary operators:
/// a binary operator with no left operand, or before a relation, a closing
/// delimiter or a punctuation mark, is an ordinary symbol.
pub(crate) fn classes(items: &[Exp]) -> Vec<Class> {
    let mut out: Vec<Class> = Vec::with_capacity(items.len());
    let mut prev = None;
    let mut prev_raw_punct = false;
    for i in 0..items.len() {
        let (class, raw_punct) = step_class(items, i, prev, prev_raw_punct);
        prev = Some(class);
        prev_raw_punct = raw_punct;
        out.push(class);
    }
    out
}

fn escape_char(c: char, out: &mut String) {
    match c {
        '&' => out.push_str("&amp;"),
        '<' => out.push_str("&lt;"),
        '>' => out.push_str("&gt;"),
        '\'' => out.push_str("&#39;"),
        '"' => out.push_str("&quot;"),
        c if c != '\n' && not_printable(c) => {
            let _ = write!(out, "&#{};", u32::from(c));
        }
        c => out.push(c),
    }
}

/// Copies clean slices verbatim and escapes XML markup and unprintable
/// characters without per-character binary search on printable ASCII.
fn push_escaped(text: &str, out: &mut String) {
    let bytes = text.as_bytes();
    let mut start = 0;
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        if b < 0x80 {
            let esc = match b {
                b'&' => "&amp;",
                b'<' => "&lt;",
                b'>' => "&gt;",
                b'\'' => "&#39;",
                b'"' => "&quot;",
                0x00..=0x09 | 0x0B..=0x1F | 0x7F => {
                    out.push_str(text.get(start..i).unwrap_or(""));
                    let _ = write!(out, "&#{b};");
                    i += 1;
                    start = i;
                    continue;
                }
                _ => {
                    i += 1;
                    continue;
                }
            };
            out.push_str(text.get(start..i).unwrap_or(""));
            out.push_str(esc);
            i += 1;
            start = i;
        } else {
            let ch = text.get(i..).and_then(|s| s.chars().next()).unwrap_or('\0');
            let ch_len = ch.len_utf8();
            if not_printable(ch) {
                out.push_str(text.get(start..i).unwrap_or(""));
                let _ = write!(out, "&#{};", u32::from(ch));
                i += ch_len;
                start = i;
            } else {
                i += ch_len;
            }
        }
    }
    out.push_str(text.get(start..).unwrap_or(""));
}

/// Reports whether the oracle writes `c` as a character reference: a control
/// character, or a character of the table `UNPRINTABLE`.
fn not_printable(c: char) -> bool {
    let code = u32::from(c);
    if code < 0x80 {
        return code < 0x20 || code == 0x7F;
    }
    if code < 0xAD {
        return code <= 0x9F;
    }
    c.is_control() || is_unprintable(code)
}

/// The character pairs of a `mathvariant` value.
pub(crate) fn variant_chars(variant: &str) -> &'static [(char, char)] {
    crate::symbols::variant_chars(variant)
}

/// The form of `c` in an alphabet.
pub(crate) fn variant_char(pairs: &[(char, char)], c: char) -> char {
    pairs
        .binary_search_by(|(plain, _)| plain.cmp(&c))
        .ok()
        .and_then(|i| pairs.get(i))
        .map_or(c, |(_, styled)| *styled)
}

/// Writes the full `<math>` element into `out`.
pub(crate) fn mathml_into(
    items: &[Exp],
    display: bool,
    tex: &str,
    flavor: MathMlFlavor,
    out: &mut String,
) {
    out.reserve(160 + tex.len().saturating_mul(6));
    let prefix = if matches!(flavor, MathMlFlavor::Html | MathMlFlavor::Odt) {
        ""
    } else {
        "mml:"
    };
    let mut writer = MathMl {
        out,
        prefix,
        attr_prefix: if flavor == MathMlFlavor::DocBook {
            prefix
        } else {
            ""
        },
        display,
        style: None,
    };
    const NS: &str = "http://www.w3.org/1998/Math/MathML";
    let display_attr = ("display", if display { "block" } else { "inline" });
    match flavor {
        MathMlFlavor::Html | MathMlFlavor::Odt => {
            writer.open_with_attrs("math", &[display_attr, ("xmlns", NS)]);
            writer.open("semantics");
        }
        MathMlFlavor::DocBook => writer.open("math"),
        MathMlFlavor::Jats => writer.open_with_attrs("math", &[display_attr, ("xmlns:mml", NS)]),
    }
    writer.list(items);
    if matches!(flavor, MathMlFlavor::Html | MathMlFlavor::Odt) {
        if flavor == MathMlFlavor::Odt
            && let Ok(star) = crate::starmath::render(items, display)
        {
            writer.token(
                "annotation",
                &[("encoding", "StarMath 5.0")],
                None,
                // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> starts each line of the TeX with the comment mark.
                &format!("{star}\n%% TeX: {}", tex.replace('\n', "\n%% ")),
            );
        } else {
            writer.token(
                "annotation",
                &[("encoding", "application/x-tex")],
                None,
                tex,
            );
        }
        writer.close("semantics");
    }
    writer.close("math");
}

struct MathMl<'a> {
    out: &'a mut String,
    prefix: &'static str,
    attr_prefix: &'static str,
    display: bool,
    /// The math alphabet around the item.
    style: Option<&'static Alphabet>,
}

impl MathMl<'_> {
    fn open(&mut self, name: &str) {
        self.open_with_attrs(name, &[]);
    }

    fn open_with_attrs(&mut self, name: &str, attrs: &[(&str, &str)]) {
        self.start(name, attrs);
        self.out.push('>');
    }

    fn start(&mut self, name: &str, attrs: &[(&str, &str)]) {
        self.out.push('<');
        self.out.push_str(self.prefix);
        self.out.push_str(name);
        for (key, value) in attrs {
            self.attribute(key, value);
        }
    }

    fn attribute(&mut self, key: &str, value: &str) {
        self.out.push(' ');
        self.out.push_str(self.attr_prefix);
        self.out.push_str(key);
        self.out.push_str("=\"");
        self.out.push_str(value);
        self.out.push('"');
    }

    fn close(&mut self, name: &str) {
        self.out.push_str("</");
        self.out.push_str(self.prefix);
        self.out.push_str(name);
        self.out.push('>');
    }

    /// Writes a token element. The text takes the characters of `variant`.
    fn token(&mut self, name: &str, attrs: &[(&str, &str)], variant: Option<&str>, text: &str) {
        self.start(name, attrs);
        if let Some(variant) = variant {
            self.attribute("mathvariant", variant);
        }
        self.out.push('>');
        let pairs = variant.map_or(&[][..], variant_chars);
        if pairs.is_empty() {
            push_escaped(text, self.out);
        } else {
            for c in text.chars() {
                escape_char(variant_char(pairs, c), self.out);
            }
        }
        self.close(name);
    }

    fn ident_variant(&self) -> Option<&'static str> {
        self.style.map(|style| style.ident)
    }

    fn other_variant(&self) -> Option<&'static str> {
        self.style.map(|style| style.other)
    }

    fn list(&mut self, items: &[Exp]) {
        if let [exp] = items {
            let class = match class_of(exp) {
                Class::Bin => Class::Ord,
                class => class,
            };
            self.exp(exp, class, true);
            return;
        }
        self.open("mrow");
        self.items(items, false);
        self.close("mrow");
    }

    fn items(&mut self, items: &[Exp], all_last: bool) {
        let last = items.len().saturating_sub(1);
        let mut prev = None;
        let mut prev_raw_punct = false;
        for (i, exp) in items.iter().enumerate() {
            let (class, raw_punct) = step_class(items, i, prev, prev_raw_punct);
            prev = Some(class);
            prev_raw_punct = raw_punct;
            self.exp(exp, class, all_last || i == last);
        }
    }

    fn exp(&mut self, exp: &Exp, class: Class, last: bool) {
        match exp {
            Exp::Num(n) => self.token("mn", &[], self.other_variant(), n),
            Exp::Sym(Class::Func | Class::FuncLimits, name) if !last => self.func(name),
            Exp::Sym(sym, text) => self.sym(*sym, class, text),
            Exp::Group(items) | Exp::PaddedText(items) => self.list(items),
            Exp::Scripts {
                base,
                sub,
                sup,
                limits,
            } => self.scripts(base, sub.as_deref(), sup.as_deref(), *limits),
            Exp::Frac { num, den, line } => {
                let attrs: &[_] = if *line {
                    &[]
                } else {
                    &[("linethickness", "0")]
                };
                self.open_with_attrs("mfrac", attrs);
                self.arg(num);
                self.arg(den);
                self.close("mfrac");
            }
            Exp::Sqrt(body) => self.wrapped("msqrt", &[], body),
            Exp::Root(body, index) => {
                self.open("mroot");
                self.arg(body);
                self.arg(index);
                self.close("mroot");
            }
            Exp::Fenced { open, body, close } => {
                self.open("mrow");
                if let Some(open) = open {
                    self.delimiter("prefix", open);
                }
                // The oracle adds no function application inside delimiters.
                self.items(body, true);
                if let Some(close) = close {
                    self.delimiter("postfix", close);
                }
                self.close("mrow");
            }
            Exp::Middle(text) => self.delimiter("infix", text),
            Exp::Accent { body, mark } => {
                let tag = if mark.under { "munder" } else { "mover" };
                self.open(tag);
                self.arg(body);
                self.token("mo", &[("accent", "true")], None, mark.mathml);
                self.close(tag);
            }
            Exp::Stack { base, under, over } => {
                let tag = match (under.is_some(), over.is_some()) {
                    (true, true) => "munderover",
                    (true, false) => "munder",
                    (false, _) => "mover",
                };
                self.open(tag);
                self.arg(base);
                for script in [under, over].into_iter().flatten() {
                    self.limit(script);
                }
                self.close(tag);
            }
            Exp::Space(space) => {
                self.open_with_attrs("mspace", &[("width", space.width.as_str())]);
                self.close("mspace");
            }
            Exp::Text(style, text) => self.text(*style, text),
            Exp::Styled(alphabet, items) => {
                let outer = self.style.replace(alphabet);
                self.list(items);
                self.style = outer;
            }
            Exp::Limits(base) => self.exp(base, class, last),
            Exp::Sized(percent, delimiter) => self.sized(percent, delimiter),
            Exp::Display(on, body) => {
                let displaystyle = if *on { "true" } else { "false" };
                self.wrapped("mstyle", &[("displaystyle", displaystyle)], body);
            }
            Exp::Enclose(notation, body) => {
                self.open_with_attrs("menclose", &[("notation", notation)]);
                self.arg(body);
                self.close("menclose");
            }
            Exp::Phantom(body) => self.wrapped("mphantom", &[], body),
            Exp::Table {
                aligns,
                rows,
                cells_in_mrow,
            } => self.table(aligns, rows, *cells_in_mrow),
        }
    }

    fn wrapped(&mut self, name: &str, attrs: &[(&str, &str)], body: &Exp) {
        self.open_with_attrs(name, attrs);
        self.arg(body);
        self.close(name);
    }

    /// An argument of a construct. One binary operator stays an operator.
    fn arg(&mut self, exp: &Exp) {
        match exp {
            Exp::Sym(Class::Bin, text) => self.token("mo", &[], self.other_variant(), text),
            other => self.list(std::slice::from_ref(other)),
        }
    }

    /// An expression above or below a base. A symbol that is not a letter
    /// is an operator with no alphabet, and the table tells if it is an
    /// accent.
    fn limit(&mut self, exp: &Exp) {
        match exp {
            Exp::Sym(class, text)
                if !matches!(
                    class,
                    Class::Ident
                        | Class::IdentUpright
                        | Class::Func
                        | Class::FuncLimits
                        | Class::Text
                ) =>
            {
                let accent = if is_accent_symbol(text.as_str()) {
                    "true"
                } else {
                    "false"
                };
                self.token("mo", &[("accent", accent)], None, text);
            }
            other => self.arg(other),
        }
    }

    fn delimiter(&mut self, form: &str, text: &str) {
        let attrs = [("stretchy", "true"), ("form", form)];
        self.token("mo", &attrs, self.other_variant(), text);
    }

    fn func(&mut self, name: &str) {
        self.open("mrow");
        self.func_name(name);
        self.start("mo", &[]);
        if let Some(variant) = self.other_variant() {
            self.attribute("mathvariant", variant);
        }
        self.out.push_str(">&#8289;");
        self.close("mo");
        self.close("mrow");
    }

    fn func_name(&mut self, name: &str) {
        let variant = self.ident_variant().unwrap_or("normal");
        self.token("mi", &[], Some(variant), name);
    }

    fn text(&mut self, style: Option<&'static Alphabet>, text: &str) {
        let variant = style
            .or(self.style)
            .map_or("normal", |alphabet| alphabet.other);
        self.token("mtext", &[], Some(variant), text);
    }

    fn sym(&mut self, sym: Class, class: Class, text: &str) {
        let ident = self.ident_variant();
        let other = self.other_variant();
        match (sym, class) {
            (Class::Bin, Class::Ord) | (Class::Ident | Class::Ord, _) => {
                self.token("mi", &[], ident, text);
            }
            (Class::IdentUpright, _) => self.token("mi", &[], other.or(Some("normal")), text),
            (Class::Func | Class::FuncLimits, _) => self.func_name(text),
            (Class::Text, _) => self.text(None, text),
            (Class::Open, _) => self.token(
                "mo",
                &[("stretchy", "false"), ("form", "prefix")],
                other,
                text,
            ),
            (Class::Close, _) => {
                self.token(
                    "mo",
                    &[("stretchy", "false"), ("form", "postfix")],
                    other,
                    text,
                );
            }
            (Class::Bin | Class::Rel | Class::Punct | Class::Op, _) => {
                self.token("mo", &[], other, text);
            }
        }
    }

    /// A delimiter with a fixed size. With no `form`, the oracle writes
    /// `mathvariant` before `stretchy`.
    fn sized(&mut self, percent: &str, delimiter: &Exp) {
        let Exp::Sym(class, text) = delimiter else {
            return self.arg(delimiter);
        };
        let (name, variant) = if *class == Class::Ord {
            ("mi", self.ident_variant())
        } else {
            ("mo", self.other_variant())
        };
        let mut attrs = [("", ""); 5];
        attrs[0] = ("minsize", percent);
        attrs[1] = ("maxsize", percent);
        let mut len = 2;
        let form = match class {
            Class::Open => Some("prefix"),
            Class::Close => Some("postfix"),
            _ => None,
        };
        let token_variant = if form.is_none() {
            if let Some(v) = variant {
                attrs[len] = ("mathvariant", v);
                len += 1;
            }
            None
        } else {
            variant
        };
        attrs[len] = ("stretchy", "true");
        len += 1;
        if let Some(form) = form {
            attrs[len] = ("form", form);
            len += 1;
        }
        self.token(name, &attrs[..len], token_variant, text);
    }

    fn scripts(&mut self, base: &Exp, sub: Option<&Exp>, sup: Option<&Exp>, limits: Option<bool>) {
        let braces = matches!(base, Exp::Accent { mark, .. } if matches!(mark.mathml, "\u{23de}" | "\u{23df}"));
        let limits = limits.unwrap_or(braces || (self.display && has_limits(base)));
        let name = match (limits, sub.is_some(), sup.is_some()) {
            (true, true, true) => "munderover",
            (true, true, false) => "munder",
            (true, false, _) => "mover",
            (false, true, true) => "msubsup",
            (false, true, false) => "msub",
            (false, false, _) => "msup",
        };
        self.open(name);
        match base {
            Exp::Sym(Class::Func | Class::FuncLimits, text) if !limits => self.func(text),
            other => self.arg(other),
        }
        for (script, last) in [(sub, sup.is_none()), (sup, true)] {
            match script {
                None => {}
                Some(script) if limits => self.limit(script),
                Some(Exp::Sym(Class::Func | Class::FuncLimits, name)) if !last => self.func(name),
                Some(script) => self.arg(script),
            }
        }
        self.close(name);
    }

    fn table(&mut self, aligns: &Aligns, rows: &[Row], cells_in_mrow: bool) {
        let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
        let pairs_padded = columns % 2 == 0;
        let first_row = rows.first().map_or(0, Vec::len);
        self.open("mtable");
        for row in rows {
            self.open("mtr");
            for (i, cell) in row.iter().enumerate() {
                let (align, padded) = match aligns {
                    Aligns::All(align) => (*align, false),
                    Aligns::FirstRow(align) if i < first_row => (*align, false),
                    Aligns::FirstRow(_) => ("center", false),
                    Aligns::Pairs if i % 2 == 0 => ("right", pairs_padded),
                    Aligns::Pairs => ("left", pairs_padded),
                    Aligns::Cycle(turns) => {
                        let align = turns.get(i % turns.len().max(1)).copied();
                        (align.unwrap_or("center"), false)
                    }
                    Aligns::Columns(columns) => {
                        columns.get(i).copied().unwrap_or(("center", false))
                    }
                };
                self.start("mtd", &[("columnalign", align)]);
                self.out.push(' ');
                self.out.push_str(self.attr_prefix);
                self.out.push_str("style=\"text-align: ");
                self.out.push_str(align);
                if padded {
                    self.out.push_str("; padding-");
                    self.out.push_str(align);
                    self.out.push_str(": 0");
                }
                self.out.push_str("\">");
                if cells_in_mrow {
                    self.list(cell);
                } else {
                    self.items(cell, false);
                }
                self.close("mtd");
            }
            self.close("mtr");
        }
        self.close("mtable");
    }
}

pub(crate) fn has_limits(base: &Exp) -> bool {
    match base {
        Exp::Sym(Class::Op, text) => LIMIT_OPS.contains(&text.as_str()),
        Exp::Sym(Class::FuncLimits, _) | Exp::Limits(_) => true,
        _ => false,
    }
}

/// The inline list cannot show this construct.
pub(crate) struct Unsupported;

/// Writes the inline list.
pub(crate) fn inlines(items: &[Exp]) -> Result<Vec<Inline>, Unsupported> {
    let mut out = Vec::new();
    list(items, None, &mut out)?;
    Ok(drop_empty(out))
}

fn str_(text: impl Into<weavon_ast::Text>) -> Inline {
    Inline::Str(text.into())
}

/// Appends one item of text in the alphabet `style`.
/// Each space of the text is a `Space` (text of a class command).
fn leaf(text: &str, style: Option<&Alphabet>, out: &mut Vec<Inline>) {
    let pairs = style
        .filter(|style| style.inline_chars)
        .map_or(&[][..], |style| variant_chars(style.other));
    let mut inner = Vec::new();
    // A space after a `Space` adds none, as in text.
    let plain = style.is_none_or(|style| style.wrap == Wrap::Plain);
    let mut after_space = plain && ends_with_space(out);
    for (i, word) in text.split(' ').enumerate() {
        if i > 0 && !after_space {
            inner.push(Inline::Space);
            after_space = true;
        }
        if !word.is_empty() {
            after_space = false;
            inner.push(str_(
                word.chars()
                    .map(|c| variant_char(pairs, c))
                    .collect::<String>(),
            ));
        }
    }
    match style {
        None => out.append(&mut inner),
        Some(style) => wrap(style.wrap, inner, out),
    }
}

/// Appends `inner` in the element of `kind`.
fn wrap(kind: Wrap, mut inner: Vec<Inline>, out: &mut Vec<Inline>) {
    out.push(match kind {
        Wrap::Plain => {
            out.append(&mut inner);
            return;
        }
        Wrap::Emph => Inline::Emph(inner),
        Wrap::Strong => Inline::Strong(inner),
        Wrap::StrongEmph => Inline::Strong(vec![Inline::Emph(inner)]),
        Wrap::Code => {
            let mut text = weavon_ast::Text::default();
            for item in &inner {
                match item {
                    Inline::Str(s) => text.push_str(s),
                    _ => text.push(' '),
                }
            }
            Inline::code(Attr::default(), text)
        }
    });
}

/// Appends an identifier: `Emph` when no alphabet is set.
fn ident(text: &str, style: Option<&Alphabet>, out: &mut Vec<Inline>) {
    match style {
        None => out.push(Inline::Emph(vec![str_(text)])),
        Some(_) => leaf(text, style, out),
    }
}

fn list(items: &[Exp], style: Option<&Alphabet>, out: &mut Vec<Inline>) -> Result<(), Unsupported> {
    let classes = classes(items);
    let last = items.len().saturating_sub(1);
    for (i, (exp, class)) in items.iter().zip(&classes).enumerate() {
        match (exp, class) {
            (Exp::Sym(Class::Bin | Class::Rel, text), Class::Bin | Class::Rel) => {
                let space = if *class == Class::Bin {
                    "\u{2005}"
                } else {
                    "\u{2004}"
                };
                // A space command or a punctuation mark after the operator
                // replaces its spaces.
                if matches!(items.get(i + 1), Some(Exp::Space(_)))
                    || items.get(i + 1).map(class_of) == Some(Class::Punct)
                {
                    leaf(inline_text(text), style, out);
                    continue;
                }
                if i != last {
                    out.push(str_(space));
                }
                leaf(inline_text(text), style, out);
                if i != last {
                    out.push(str_(space));
                }
            }
            (Exp::Sym(Class::Punct, text), class) => {
                leaf(text, style, out);
                let next = items.get(i + 1);
                let spaced = matches!(next, Some(Exp::Space(_)));
                if *class == Class::Punct
                    && next.is_some()
                    && next.map(class_of) != Some(Class::Punct)
                    && !spaced
                {
                    out.push(str_("\u{2006}"));
                }
            }
            _ => exp_inlines(exp, style, out)?,
        }
    }
    Ok(())
}

fn exp_inlines(
    exp: &Exp,
    style: Option<&Alphabet>,
    out: &mut Vec<Inline>,
) -> Result<(), Unsupported> {
    match exp {
        Exp::Num(n) => leaf(n, style, out),
        Exp::Sym(Class::Ident | Class::IdentUpright, text) => ident(text, style, out),
        Exp::Sym(Class::Func | Class::FuncLimits, name) => {
            leaf(name, style, out);
            out.push(str_("\u{2006}"));
        }
        Exp::Sym(Class::Text, text) => out.push(str_(text.as_str())),
        Exp::Sym(_, text) => {
            if !text.is_empty() {
                leaf(inline_text(text), style, out);
            }
        }
        Exp::Group(items) | Exp::PaddedText(items) => list(items, style, out)?,
        Exp::Scripts {
            base,
            sub,
            sup,
            limits,
        } => {
            let both = sub.is_some() && sup.is_some();
            if *limits == Some(true) || (limits.is_none() && both && has_limits(base)) {
                return Err(Unsupported);
            }
            match base.as_ref() {
                Exp::Sym(Class::Func | Class::FuncLimits, name) => leaf(name, style, out),
                other => exp_inlines(other, style, out)?,
            }
            if let Some(sub) = sub {
                out.push(Inline::Subscript(script(sub, style)?));
            }
            if let Some(sup) = sup {
                out.push(Inline::Superscript(script(sup, style)?));
            }
        }
        Exp::Fenced { open, body, close } => {
            if let Some(open) = open {
                leaf(open, style, out);
            }
            list(body, style, out)?;
            if let Some(close) = close {
                leaf(close, style, out);
            }
        }
        Exp::Middle(text) => leaf(text, style, out),
        Exp::Accent { body, mark } => match (single_ident(body), mark.inline) {
            (Some(text), Some(m)) => ident(&weavon_ast::join_text!(text, m), style, out),
            _ => return Err(Unsupported),
        },
        Exp::Space(space) => match &space.text {
            Some(text) if !text.is_empty() => out.push(str_(text.clone())),
            Some(_) => {}
            None => return Err(Unsupported),
        },
        Exp::Text(own, text) => {
            if own.is_some_and(|alphabet| alphabet.wrap == Wrap::Code) {
                if !text.is_empty() {
                    out.push(Inline::code(Attr::default(), weavon_ast::Text::new(text)));
                }
                return Ok(());
            }
            if text.is_empty() {
                return Ok(());
            }
            match own.map(|alphabet| alphabet.wrap) {
                None | Some(Wrap::Plain) => out.push(str_(text.as_str())),
                Some(kind) => wrap(kind, vec![str_(text.as_str())], out),
            }
        }
        Exp::Styled(alphabet, items) => list(items, Some(alphabet), out)?,
        Exp::Limits(base) => exp_inlines(base, style, out)?,
        Exp::Sized(_, delimiter) => match delimiter.as_ref() {
            Exp::Sym(_, text) => leaf(text, style, out),
            _ => return Err(Unsupported),
        },
        Exp::Frac { .. }
        | Exp::Sqrt(_)
        | Exp::Root(..)
        | Exp::Stack { .. }
        | Exp::Display(..)
        | Exp::Enclose(..)
        | Exp::Phantom(_)
        | Exp::Table { .. } => return Err(Unsupported),
    }
    Ok(())
}

fn ends_with_space(out: &[Inline]) -> bool {
    out.last() == Some(&Inline::Space)
}

/// The content of a script. A function name alone has no space after it.
fn script(exp: &Exp, style: Option<&Alphabet>) -> Result<Vec<Inline>, Unsupported> {
    let mut inner = Vec::new();
    match exp {
        Exp::Sym(Class::Func | Class::FuncLimits, name) => leaf(name, style, &mut inner),
        other => list(std::slice::from_ref(other), style, &mut inner)?,
    }
    Ok(inner)
}

/// The text of a symbol in the inline list. A few arrows carry the variation
/// selector U+FE0E there.
fn inline_text(text: &str) -> &str {
    static FORMS: OnceLock<Vec<(&str, &str)>> = OnceLock::new();
    if text.is_ascii() {
        return text;
    }
    FORMS
        .get_or_init(|| {
            symbols()
                .filter(|(_, _, mathml, inline)| mathml != inline)
                .map(|(_, _, mathml, inline)| (mathml, inline))
                .collect()
        })
        .iter()
        .find(|(mathml, _)| *mathml == text)
        .map_or(text, |(_, inline)| inline)
}

/// The text of an identifier of one character, also in a group of one item.
fn single_ident(exp: &Exp) -> Option<&str> {
    match exp {
        Exp::Sym(Class::Ident | Class::IdentUpright, text) if text.chars().count() == 1 => {
            Some(text)
        }
        Exp::Group(items) if items.len() == 1 => items.first().and_then(single_ident),
        _ => None,
    }
}

/// Pandoc keeps each atom and each piece of text as a separate `Str`, so
/// only the empty items go.
fn drop_empty(items: Vec<Inline>) -> Vec<Inline> {
    let mut out: Vec<Inline> = Vec::with_capacity(items.len());
    for item in items {
        let item = match item {
            Inline::Emph(xs) => Inline::Emph(drop_empty(xs)),
            Inline::Strong(xs) => Inline::Strong(drop_empty(xs)),
            Inline::Subscript(xs) => Inline::Subscript(drop_empty(xs)),
            Inline::Superscript(xs) => Inline::Superscript(drop_empty(xs)),
            Inline::Str(s) if s.is_empty() => continue,
            other => other,
        };
        out.push(item);
    }
    out
}

pub(crate) fn prime_count(text: &str) -> usize {
    text.chars()
        .map(|c| match c {
            '′' => Some(1),
            '″' => Some(2),
            '‴' => Some(3),
            '⁗' => Some(4),
            _ => None,
        })
        .sum::<Option<usize>>()
        .unwrap_or(0)
}

pub(crate) fn accent_char(mark: &str) -> &str {
    if mark == "→" { "\u{20d7}" } else { mark }
}

pub(crate) fn column_alignment(aligns: &Aligns, column: usize, rows: &[Row]) -> &'static str {
    match aligns {
        Aligns::All(align) => align,
        Aligns::FirstRow(align) if rows.first().is_some_and(|row| column < row.len()) => align,
        Aligns::FirstRow(_) => "center",
        Aligns::Pairs if column.is_multiple_of(2) => "right",
        Aligns::Pairs => "left",
        Aligns::Cycle(turns) => turns
            .get(column % turns.len().max(1))
            .copied()
            .unwrap_or("center"),
        Aligns::Columns(columns) => columns.get(column).map_or("center", |(align, _)| *align),
    }
}
