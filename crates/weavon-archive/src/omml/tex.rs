//! Writes the TeX of an [`Exp`] list.
//!
//! The writer builds a list of [`Tok`] and then renders it. The renderer
//! puts a space after a control sequence when a letter or a digit follows,
//! writes one space for adjacent spaces, and drops a space at each end of a
//! group.

use std::borrow::Cow;
use weavon_ast::slicing::SliceExt as _;

use crate::omml_tex::{CharTex, Spacing, char_tex};

use super::Exp;

#[derive(Debug)]
enum Tok {
    Lit(Cow<'static, str>),
    /// A control sequence, for example `\alpha` or `\{`.
    Cs(Cow<'static, str>),
    Space,
    Group(Vec<Tok>),
}

pub(super) fn write(items: &[Exp]) -> String {
    let mut out = String::new();
    render(&list(items), &mut out);
    out
}

fn list(items: &[Exp]) -> Vec<Tok> {
    let mut out = Vec::new();
    for item in items {
        push(item, &mut out);
    }
    out
}

fn group(items: &[Exp]) -> Tok {
    Tok::Group(list(items))
}

/// One item as it is, no item as `{}`, and more items in braces.
fn arg(items: &[Exp], out: &mut Vec<Tok>) {
    match items {
        [item] => push(item, out),
        _ => out.push(group(items)),
    }
}

/// A token for TeX that the table gives: a control sequence or text.
fn token(tex: &'static str) -> Tok {
    if is_control_sequence(tex) {
        Tok::Cs(Cow::Borrowed(tex))
    } else {
        Tok::Lit(Cow::Borrowed(tex))
    }
}

fn is_control_sequence(tex: &str) -> bool {
    let Some(name) = tex.strip_prefix('\\') else {
        return tex.is_empty();
    };
    let mut chars = name.chars();
    match (chars.next(), chars.next()) {
        (Some(ch), None) => !ch.is_ascii_alphabetic() && ch != ' ',
        _ => {
            name.chars().all(|ch| ch.is_ascii_alphabetic())
                || name
                    .strip_prefix("mspace{")
                    .and_then(|rest| rest.strip_suffix("mu}"))
                    .is_some_and(|width| width.bytes().all(|b| b.is_ascii_digit()))
        }
    }
}

fn lit(text: &'static str) -> Tok {
    Tok::Lit(Cow::Borrowed(text))
}

fn cs(text: &'static str) -> Tok {
    Tok::Cs(Cow::Borrowed(text))
}

fn push_char(ch: char, out: &mut Vec<Tok>) {
    let Some(entry) = char_tex(ch) else {
        out.push(Tok::Lit(Cow::Owned(ch.to_string())));
        return;
    };
    let run = run_token(&entry);
    match entry.spacing {
        Spacing::None => out.push(run),
        Spacing::Spaced => out.extend([Tok::Space, run, Tok::Space]),
        Spacing::Grouped => out.push(Tok::Group(vec![run])),
    }
}

fn run_token(entry: &CharTex) -> Tok {
    if entry.control {
        cs(entry.run)
    } else {
        lit(entry.run)
    }
}

/// The tokens of the characters of an attribute, for example a delimiter.
fn attribute(text: &str, out: &mut Vec<Tok>) {
    for ch in text.chars() {
        match char_tex(ch) {
            Some(entry) => out.push(token(entry.attribute)),
            None => out.push(Tok::Lit(Cow::Owned(ch.to_string()))),
        }
    }
}

fn push(item: &Exp, out: &mut Vec<Tok>) {
    match item {
        Exp::Char(ch) => push_char(*ch, out),
        Exp::Number(digits) => out.push(Tok::Lit(Cow::Owned(digits.clone()))),
        Exp::Operator(name) => out.push(Tok::Cs(Cow::Owned(weavon_ast::join_text!("\\", name)))),
        Exp::Text(text) => {
            out.push(cs("\\text"));
            out.push(Tok::Group(text_tokens(text)));
        }
        Exp::Styled(style, items) => {
            out.push(cs(style.command()));
            out.push(group(items));
        }
        Exp::Frac { num, den, bar } => {
            out.push(cs(if *bar { "\\frac" } else { "\\binom" }));
            out.push(group(num));
            out.push(group(den));
        }
        Exp::Root { degree, body } => {
            out.push(cs("\\sqrt"));
            if !degree.is_empty() {
                out.push(lit("["));
                arg(degree, out);
                out.push(lit("]"));
            }
            out.push(group(body));
        }
        Exp::Scripts { base, sub, sup } => {
            script_base(base, out);
            if let Some(sub) = sub {
                out.push(lit("_"));
                out.push(group(sub));
            }
            match sup.as_deref() {
                Some([Exp::Char('′')]) if sub.is_none() => out.push(lit("'")),
                Some(sup) => {
                    out.push(lit("^"));
                    out.push(group(sup));
                }
                None => {}
            }
        }
        Exp::PreScripts { sub, sup } => {
            out.push(lit("_"));
            out.push(group(sub));
            out.push(lit("^"));
            out.push(group(sup));
        }
        Exp::Arg(items) => arg(items, out),
        Exp::Group(items) => out.push(group(items)),
        Exp::Nary { chr, sub, sup } => {
            attribute(chr, out);
            out.push(lit("_"));
            out.push(group(sub));
            out.push(lit("^"));
            out.push(group(sup));
        }
        Exp::Delim {
            open,
            close,
            sep,
            parts,
        } => delimiter(open, close, sep, parts, out),
        Exp::Over { mark, body } => over(mark, body, out),
        Exp::Under { mark, body } => {
            out.push(cs("\\overset"));
            out.push(group(body));
            let mut mark_tokens = Vec::new();
            attribute(mark, &mut mark_tokens);
            out.push(Tok::Group(mark_tokens));
        }
        Exp::Bar { top, body } => {
            out.push(cs(if *top { "\\overline" } else { "\\underline" }));
            out.push(group(body));
        }
        Exp::Limit { base, limit, upper } => match base.as_slice() {
            [only] if is_operator(only) => {
                push(only, out);
                out.push(lit(if *upper { "^" } else { "_" }));
                out.push(group(limit));
            }
            _ => {
                out.push(cs(if *upper { "\\overset" } else { "\\underset" }));
                out.push(group(limit));
                out.push(group(base));
            }
        },
        Exp::Command(command, body) => {
            out.push(cs(command));
            out.push(group(body));
        }
        Exp::Matrix(rows) => environment("matrix", rows, out),
        Exp::EqArray(rows) => eq_array(rows, out),
    }
}

fn is_operator(item: &Exp) -> bool {
    match item {
        Exp::Operator(_) => true,
        Exp::Char(ch) => char_tex(*ch).is_some_and(|entry| entry.operator),
        _ => false,
    }
}

/// The base of a script: one item as it is, unless it has scripts or a
/// mark above or below itself.
fn script_base(base: &[Exp], out: &mut Vec<Tok>) {
    match base {
        [Exp::Char(ch)] => match char_tex(*ch) {
            Some(entry) if entry.spacing == Spacing::Spaced => out.push(run_token(&entry)),
            _ => push_char(*ch, out),
        },
        [
            item @ (Exp::Number(_)
            | Exp::Operator(_)
            | Exp::Text(_)
            | Exp::Styled(..)
            | Exp::Frac { .. }
            | Exp::Arg(_)
            | Exp::Delim { .. }
            | Exp::Command(..)
            | Exp::Matrix(_)
            | Exp::EqArray(_)),
        ] => push(item, out),
        _ => out.push(group(base)),
    }
}

fn text_tokens(text: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    let mut plain = String::new();
    for ch in text.chars() {
        let escaped = match ch {
            '\\' => Some(cs("\\textbackslash")),
            '~' => Some(cs("\\textasciitilde")),
            '^' => Some(cs("\\textasciicircum")),
            '{' | '}' | '#' | '$' | '%' | '&' | '_' => {
                plain.push('\\');
                plain.push(ch);
                None
            }
            _ => {
                plain.push(ch);
                None
            }
        };
        if let Some(token) = escaped {
            if !plain.is_empty() {
                out.push(Tok::Lit(Cow::Owned(std::mem::take(&mut plain))));
            }
            out.push(token);
        }
    }
    if !plain.is_empty() {
        out.push(Tok::Lit(Cow::Owned(plain)));
    }
    out
}

/// The TeX of a character that `\left`, `\middle` and `\right` take.
fn fence(text: &str) -> Option<&'static str> {
    Some(weavon_ast::match_name! { text,
        "(" => "(",
        ")" => ")",
        "[" => "\\lbrack",
        "]" => "\\rbrack",
        "{" => "\\{",
        "}" => "\\}",
        "|" => "|",
        "‖" => "\\|",
        "⟨" | "\u{2329}" | "\u{3008}" => "\\langle",
        "⟩" | "\u{232A}" | "\u{3009}" => "\\rangle",
        "⌊" => "\\lfloor",
        "⌋" => "\\rfloor",
        "⌈" => "\\lceil",
        "⌉" => "\\rceil",
        "⌜" => " ⌜",
        "⌝" => " ⌝",
        "." => ".",
        _ => return None,
    })
}

/// An item that a delimiter without `\left` and `\right` can hold.
fn is_small(item: &Exp) -> bool {
    match item {
        Exp::Char(ch) => !char_tex(*ch).is_some_and(|entry| entry.big),
        Exp::Number(_) => true,
        _ => false,
    }
}

fn delimiter(open: &str, close: &str, sep: &str, parts: &[Vec<Exp>], out: &mut Vec<Tok>) {
    // An empty character is a space.
    let space = |text: &str| if text.is_empty() { " " } else { text }.to_owned();
    let (open, close, sep) = (space(open), space(close), space(sep));
    let pair = (open.as_str(), close.as_str());
    if let [part] = parts
        && let [only] = part.as_slice()
        && special(only, pair, out)
    {
        return;
    }
    let small = parts.len() <= 1
        && weavon_ast::is_name!(open.as_str(), "(" | "[" | "|")
        && weavon_ast::is_name!(close.as_str(), ")" | "]" | "|")
        && parts.iter().flatten().all(is_small);
    if small {
        out.push(if open == "[" {
            cs("\\lbrack")
        } else {
            Tok::Lit(Cow::Owned(open))
        });
        for item in parts.iter().flatten() {
            push(item, out);
        }
        out.push(if close == "]" {
            cs("\\rbrack")
        } else {
            Tok::Lit(Cow::Owned(close))
        });
    } else {
        left_right(&open, &close, &sep, parts, out);
    }
}

/// Writes the forms of a matrix and of a fraction with no bar that a
/// delimiter changes. Returns `false` for each other item.
fn special(item: &Exp, pair: (&str, &str), out: &mut Vec<Tok>) -> bool {
    match (item, pair) {
        (Exp::Matrix(rows), ("(", ")")) => environment("pmatrix", rows, out),
        (Exp::Matrix(rows), ("[", "]")) => environment("bmatrix", rows, out),
        (Exp::Matrix(rows), ("{", "}")) => environment("Bmatrix", rows, out),
        (
            Exp::Frac {
                num,
                den,
                bar: false,
            },
            _,
        ) => {
            match pair {
                ("(", ")") => out.push(cs("\\binom")),
                ("[", "]") => out.push(lit("\\genfrac{[}{]}{0pt}{}")),
                ("{", "}") => out.push(lit("\\genfrac{\\{}{\\}}{0pt}{}")),
                ("⟨", "⟩") => out.push(lit("\\genfrac{\\langle}{\\rangle}{0pt}{}")),
                (open, close) => {
                    let matrix = Exp::Matrix(vec![vec![num.clone()], vec![den.clone()]]);
                    left_right(open, close, "|", &[vec![matrix]], out);
                    return true;
                }
            }
            out.push(group(num));
            out.push(group(den));
        }
        _ => return false,
    }
    true
}

fn left_right(open: &str, close: &str, sep: &str, parts: &[Vec<Exp>], out: &mut Vec<Tok>) {
    match fence(open) {
        Some(tex) => out.push(Tok::Lit(Cow::Owned(weavon_ast::join_text!("\\left", tex)))),
        None => {
            out.push(lit("\\left."));
            out.push(Tok::Space);
            attribute(open, out);
        }
    }
    if fence(open).is_some() {
        out.push(Tok::Space);
    }
    for (index, part) in parts.iter().enumerate() {
        if index > 0 {
            match fence(sep) {
                Some(tex) => {
                    out.push(Tok::Space);
                    out.push(Tok::Lit(Cow::Owned(weavon_ast::join_text!(
                        "\\middle", tex
                    ))));
                    out.push(Tok::Space);
                }
                None => attribute(sep, out),
            }
        }
        for item in part {
            push(item, out);
        }
    }
    out.push(Tok::Space);
    match fence(close) {
        Some(tex) => out.push(Tok::Lit(Cow::Owned(weavon_ast::join_text!("\\right", tex)))),
        None => {
            out.push(lit("\\right."));
            attribute(close, out);
        }
    }
}

/// The accent command for a character above one item and above more items.
fn accent(mark: &str) -> Option<(&'static str, &'static str)> {
    Some(weavon_ast::match_name! { mark,
        "^" => ("\\hat", "\\hat"),
        "ˆ" | "\u{302}" => ("\\hat", "\\widehat"),
        "˜" | "\u{303}" => ("\\tilde", "\\widetilde"),
        "`" | "\u{300}" => ("\\grave", "\\grave"),
        "´" | "\u{301}" => ("\\acute", "\\acute"),
        "¯" | "\u{305}" => ("\\overline", "\\overline"),
        "‾" | "\u{304}" => ("\\bar", "\\bar"),
        "°" | "\u{30A}" => ("\\mathring", "\\mathring"),
        "ˇ" | "\u{30C}" => ("\\check", "\\check"),
        "˘" | "\u{306}" => ("\\breve", "\\breve"),
        "\u{307}" => ("\\dot", "\\dot"),
        "\u{308}" => ("\\ddot", "\\ddot"),
        "\u{20DB}" => ("\\dddot", "\\dddot"),
        "\u{20DC}" => ("\\ddddot", "\\ddddot"),
        "\u{20D6}" => ("\\overleftarrow", "\\overleftarrow"),
        "\u{20D7}" => ("\\vec", "\\overrightarrow"),
        "⎴" => ("\\overbracket", "\\overbracket"),
        "⏞" => ("\\overbrace", "\\overbrace"),
        _ => return None,
    })
}

/// A body that takes the narrow form of an accent: one character.
fn is_narrow(body: &[Exp]) -> bool {
    match body {
        [Exp::Char(ch)] => !is_space(*ch),
        [Exp::Number(digits)] => digits.len() == 1,
        [Exp::Styled(_, inner)] => is_narrow(inner),
        _ => false,
    }
}

fn is_space(ch: char) -> bool {
    ch == '\u{200B}'
        || (ch.is_whitespace() && char_tex(ch).is_some_and(|entry| entry.run.starts_with('\\')))
}

fn over(mark: &str, body: &[Exp], out: &mut Vec<Tok>) {
    if mark == "\u{33F}" {
        out.push(cs("\\overline"));
        out.push(Tok::Group(vec![cs("\\overline"), group(body)]));
        return;
    }
    if let Some((narrow, wide)) = accent(mark) {
        out.push(cs(if is_narrow(body) { narrow } else { wide }));
        out.push(group(body));
        return;
    }
    out.push(cs("\\overset"));
    let mut mark_tokens = Vec::new();
    attribute(mark, &mut mark_tokens);
    out.push(Tok::Group(mark_tokens));
    out.push(group(body));
}

fn environment(name: &str, rows: &[Vec<Vec<Exp>>], out: &mut Vec<Tok>) {
    let rows: Vec<Vec<&[Exp]>> = rows
        .iter()
        .map(|row| row.iter().map(Vec::as_slice).collect())
        .collect();
    block(
        &format!("\\begin{{{name}}}"),
        &rows,
        &format!("\\end{{{name}}}"),
        out,
    );
}

/// Writes an environment. The cells are not groups: a space at the end of a
/// cell stays, and ` & ` separates two cells.
fn block(begin: &str, rows: &[Vec<&[Exp]>], end: &str, out: &mut Vec<Tok>) {
    out.push(Tok::Lit(Cow::Owned(weavon_ast::join_text!(begin, "\n"))));
    for (index, row) in rows.iter().enumerate() {
        if index > 0 {
            out.push(lit(" \\\\\n"));
        }
        for (column, cell) in row.iter().enumerate() {
            if column > 0 {
                out.extend([Tok::Space, lit("&"), Tok::Space]);
            }
            for item in *cell {
                push(item, out);
            }
        }
    }
    if !rows.is_empty() {
        out.push(lit("\n"));
    }
    out.push(Tok::Lit(Cow::Owned(end.to_owned())));
}

fn eq_array(rows: &[Vec<Exp>], out: &mut Vec<Tok>) {
    let rows: Vec<Vec<&[Exp]>> = rows
        .iter()
        .map(|row| row.split(|item| *item == Exp::Char('&')).collect())
        .collect();
    let columns = rows.iter().map(Vec::len).max();
    let (begin, end) = match columns {
        None => ("\\begin{matrix}".to_owned(), "\\end{matrix}"),
        Some(1) => ("\\begin{array}{r}".to_owned(), "\\end{array}"),
        Some(count) if count % 2 == 0 => ("\\begin{aligned}".to_owned(), "\\end{aligned}"),
        Some(count) => {
            let spec: String = (0..count)
                .map(|column| if column % 2 == 0 { 'r' } else { 'l' })
                .collect();
            (format!("\\begin{{array}}{{{spec}}}"), "\\end{array}")
        }
    };
    block(&begin, &rows, end, out);
}

/// Renders the tokens of a group without its braces. A group that holds
/// only one group renders as that group.
fn render(tokens: &[Tok], out: &mut String) {
    let start = tokens
        .iter()
        .position(|token| !matches!(token, Tok::Space))
        .unwrap_or(tokens.len());
    let end = tokens
        .iter()
        .rposition(|token| !matches!(token, Tok::Space))
        .map_or(start, |index| index + 1);
    let tokens = tokens.at(start..end);
    if let [Tok::Group(inner)] = tokens {
        return render(inner, out);
    }
    // The first character that the tokens from each index render.
    let mut first = vec![None; tokens.len() + 1];
    for index in (0..tokens.len()).rev() {
        let next = first.copy_at(index + 1);
        *first.at_mut(index) = match &tokens[index] {
            Tok::Space => next.map(|ch| if matches!(ch, '_' | '^') { ch } else { ' ' }),
            Tok::Lit(text) => text.chars().next().or(next),
            Tok::Cs(text) => text
                .chars()
                .next()
                .or(if next.is_some_and(char::is_alphanumeric) {
                    Some(' ')
                } else {
                    next
                }),
            Tok::Group(_) => Some('{'),
        };
    }
    for (index, token) in tokens.iter().enumerate() {
        let next = first.copy_at(index + 1);
        match token {
            Tok::Space => {
                if next.is_some_and(|ch| !matches!(ch, ' ' | '_' | '^')) {
                    out.push(' ');
                }
            }
            Tok::Lit(text) => out.push_str(text),
            Tok::Cs(text) => {
                out.push_str(text);
                if next.is_some_and(char::is_alphanumeric) {
                    out.push(' ');
                }
            }
            Tok::Group(inner) => {
                out.push('{');
                render(inner, out);
                out.push('}');
            }
        }
    }
}
