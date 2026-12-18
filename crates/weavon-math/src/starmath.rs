//! Converts the shared TeX expression tree to StarMath.

use weavon_ast::slicing::EditExt as _;

mod kind;

use std::fmt::Write as _;
use weavon_ast::slicing::SliceExt as _;

use self::kind::{Kind, kind, unnamed_operator};
use crate::render::{
    Unsupported, column_alignment, has_limits, prime_count, variant_char, variant_chars,
};
use crate::starmath_symbols::{delimiter, greek, named};
use crate::tree::{Alphabet, Class, Exp, Wrap};

pub(crate) fn render(items: &[Exp], display: bool) -> Result<String, Unsupported> {
    list(items, display).map(|out| out.trim_end_matches(' ').to_owned())
}

fn list(items: &[Exp], display: bool) -> Result<String, Unsupported> {
    list_with_kind(items, display).map(|(out, _)| out)
}

/// Writes a list and returns the kind of its last item, if it has one.
fn list_with_kind(items: &[Exp], display: bool) -> Result<(String, Option<Kind>), Unsupported> {
    let fences = paired_fences(items);
    let mut out = String::new();
    let mut previous: Option<Kind> = None;
    let mut forced = false;
    for (index, item) in items.iter().enumerate() {
        let (value, mut kind) = match fences.copy_at(index) {
            Some(fence) if fence.left => (fence_text(item, fence, display)?, Kind::LeftFence),
            Some(fence) => (fence_text(item, fence, display)?, Kind::RightFence),
            None => (expression(item, display)?, kind(item, display)),
        };
        // A `+` or a `-` at the end of the list gets an empty operand `{}`
        // with no space before it.
        let sign = matches!(kind, Kind::Plus | Kind::Minus);
        // A `-` after an operand is a binary operator, with its spaces.
        let binary = matches!(kind, Kind::Plus | Kind::Minus | Kind::Bar)
            && previous.is_some_and(Kind::ends_operand);
        if binary && kind == Kind::Minus {
            kind = Kind::BinaryOperator;
        }
        // `and` and `or` with no left operand are symbols.
        if kind == Kind::BinaryOperator
            && matches!(item, Exp::Sym(_, text) if matches!(text.as_str(), "∧" | "∨"))
            && !previous.is_some_and(Kind::ends_operand)
        {
            kind = Kind::Symbol;
        }
        if value.is_empty() {
            if matches!(item, Exp::Space(space) if !matches!(space.width.as_str(), "-0.167em" | "0.333em"))
                && !out.is_empty()
            {
                forced = true;
            }
            continue;
        }
        if let Some(left) = previous
            && (forced || left.space_before(kind))
        {
            out.push(' ');
        }
        let last = index + 1 == items.len();
        if kind.infix() && out.is_empty() {
            out.push_str("{} ");
        }
        out.push_str(&value);
        if last && sign {
            out.push_str("{}");
        } else if last && (kind.infix() || binary) {
            out.push_str(" {}");
        }
        previous = Some(kind);
        forced = false;
    }
    Ok((out, previous))
}

/// Writes the list of a group. Pandoc keeps the space after a last
/// item that has a space after it, for example `{a ! }`.
fn group_list(items: &[Exp], display: bool) -> Result<String, Unsupported> {
    let (mut out, last) = list_with_kind(items, display)?;
    if last.is_some_and(Kind::spaced) && !out.ends_with("{}") {
        out.push(' ');
    }
    Ok(out)
}

/// One side of a pair of fences in a list.
#[derive(Clone, Copy)]
struct Fence<'a> {
    left: bool,
    /// The delimiter of the pair, for example `|`.
    text: &'a str,
    /// True when the closing fence has scripts: Pandoc puts the pair in braces.
    scripted: bool,
}

/// The text of one side of a pair of fences. Pandoc writes the pair
/// as `left X BODY right Y`, with both spaces also for an empty body.
fn fence_text(item: &Exp, fence: Fence<'_>, display: bool) -> Result<String, Unsupported> {
    if fence.left {
        let brace = if fence.scripted { "{" } else { "" };
        return Ok(format!("{brace}left {} ", delimiter(fence.text, true)));
    }
    let mut out = weavon_ast::join_text!(" right ", delimiter(fence.text, false));
    if let Exp::Scripts { sub, sup, .. } = item {
        out.push('}');
        script_suffix(&mut out, sub.as_deref(), sup.as_deref(), display)?;
    }
    Ok(out)
}

/// The fence symbol of an item: the symbol itself, or the base of scripts on
/// a closing fence.
fn fence_symbol(item: &Exp) -> Option<(&str, bool)> {
    match item {
        Exp::Sym(_, symbol) => Some((symbol.as_str(), false)),
        Exp::Scripts { base, .. } => match &**base {
            Exp::Sym(_, symbol) if weavon_ast::is_name!(symbol.as_str(), "|" | "∣" | "‖" | "∥") => {
                Some((symbol.as_str(), true))
            }
            _ => None,
        },
        _ => None,
    }
}

/// Finds the pairs of fences in a list: braces, and bars and double bars,
/// which Pandoc pairs in their order.
fn paired_fences(items: &[Exp]) -> Vec<Option<Fence<'_>>> {
    let mut matches = vec![None; items.len()];
    let mut braces = Vec::new();
    let mut bar = None;
    let mut double_bar = None;
    for (index, item) in items.iter().enumerate() {
        let Some((symbol, scripted)) = fence_symbol(item) else {
            continue;
        };
        let opening = match symbol {
            "{" if !scripted => {
                braces.push(index);
                continue;
            }
            "}" if !scripted => braces.pop().map(|start| (start, "{")),
            "|" | "∣" => match bar.take() {
                Some(start) => Some((start, "|")),
                None if !scripted => {
                    bar = Some(index);
                    continue;
                }
                None => None,
            },
            "‖" | "∥" => match double_bar.take() {
                Some(start) => Some((start, "∥")),
                None if !scripted => {
                    double_bar = Some(index);
                    continue;
                }
                None => None,
            },
            _ => None,
        };
        if let Some((start, left)) = opening {
            let right = if left == "{" { symbol } else { left };
            *matches.at_mut(start) = Some(Fence {
                left: true,
                text: left,
                scripted,
            });
            *matches.at_mut(index) = Some(Fence {
                left: false,
                text: right,
                scripted,
            });
        }
    }
    matches
}

/// Writes one item. The large cases are separate functions, so that the
/// stack frame of this function stays small: a deep formula has one frame
/// of it for each nesting level.
fn expression(item: &Exp, display: bool) -> Result<String, Unsupported> {
    match item {
        Exp::Num(value) => Ok(value.to_string()),
        Exp::Sym(Class::Func | Class::FuncLimits, text) => Ok(function(text)),
        Exp::Sym(Class::Text, text) => Ok(quote(text)),
        Exp::Sym(_, text) => Ok(symbol(text)),
        Exp::Group(items) => group(items, display),
        Exp::PaddedText(items) => padded_text(items, display),
        Exp::Scripts {
            base,
            sub,
            sup,
            limits,
        } => scripts(base, sub.as_deref(), sup.as_deref(), *limits, display),
        Exp::Frac { num, den, line } => fraction(num, den, *line, display),
        Exp::Sqrt(body) => root(body, None, display),
        Exp::Root(body, index) => root(body, Some(index), display),
        Exp::Fenced { open, body, close } => {
            fenced(open.as_deref(), body, close.as_deref(), display)
        }
        Exp::Middle(text) => Ok(weavon_ast::join_text!("mline ", delimiter(text, true))),
        Exp::Accent { body, mark } => accented(body, mark.mathml, display),
        Exp::Stack { base, under, over } => stack(base, under.as_deref(), over.as_deref(), display),
        Exp::Space(space) => Ok(match space.width.as_str() {
            "1.0em" => "~",
            "2.0em" => "~~",
            _ => "",
        }
        .into()),
        Exp::Text(style, text) => Ok(text_item(*style, text)),
        Exp::Styled(style, items) => styled(style, items, display),
        Exp::Limits(body) | Exp::Sized(_, body) => expression(body, display),
        Exp::Display(on, body) => expression(body, *on),
        Exp::Enclose(notation, body) => enclosed(notation, body, display),
        Exp::Phantom(body) => Ok(weavon_ast::join_text!("phantom ", argument(body, display)?)),
        Exp::Table {
            aligns,
            rows,
            cells_in_mrow,
        } => table(aligns, rows, *cells_in_mrow, display),
    }
}

fn group(items: &[Exp], display: bool) -> Result<String, Unsupported> {
    // A group that starts with a space, as `\pmod` and `\bmod` give, keeps a
    // space after its brace.
    if let [Exp::Space(space), tail @ ..] = items
        && !weavon_ast::is_name!(space.width.as_str(), "1.0em" | "2.0em" | "-0.167em")
    {
        Ok(format!("{{ {}}}", group_list(tail, display)?))
    } else {
        Ok(braced(group_list(items, display)?))
    }
}

fn padded_text(items: &[Exp], display: bool) -> Result<String, Unsupported> {
    let text: Vec<_> = items
        .iter()
        .filter(|item| !matches!(item, Exp::Space(_)))
        .cloned()
        .collect();
    list(&text, display)
}

fn fraction(num: &Exp, den: &Exp, line: bool, display: bool) -> Result<String, Unsupported> {
    if line {
        let num = expression(num, display)?;
        let den = expression(den, display)?;
        let size = if display { "" } else { "size*0.7 " };
        Ok(format!("{size}{{{num} over {den}}}"))
    } else {
        // Pandoc writes the parts of a binomial in StarMath.
        Ok(format!(
            "binom{{{}}}{{{}}}",
            unbraced(num, display)?,
            unbraced(den, display)?
        ))
    }
}

fn root(body: &Exp, index: Option<&Exp>, display: bool) -> Result<String, Unsupported> {
    let body = operand(body, display)?;
    match index {
        Some(index) => Ok(format!("nroot {} {body}", operand(index, display)?)),
        None => Ok(weavon_ast::join_text!("sqrt ", body)),
    }
}

fn fenced(
    open: Option<&str>,
    body: &[Exp],
    close: Option<&str>,
    display: bool,
) -> Result<String, Unsupported> {
    Ok(format!(
        "left {} {} right {}",
        delimiter(open.unwrap_or_default(), true),
        list(body, display)?,
        delimiter(close.unwrap_or_default(), false),
    ))
}

fn accented(body: &Exp, mark: &str, display: bool) -> Result<String, Unsupported> {
    if let Some(command) = tex_accent(mark) {
        return Ok(format!("\\{command}{{{}}}", tex_operand(body, display)?));
    }
    let name = accent(mark).ok_or(Unsupported)?;
    let body_text = argument(body, display)?;
    if matches!(name, "underbrace" | "overbrace") {
        Ok(weavon_ast::join_text!(body_text, " ", name))
    } else {
        Ok(weavon_ast::join_text!(name, " ", body_text))
    }
}

fn stack(
    base: &Exp,
    under: Option<&Exp>,
    over: Option<&Exp>,
    display: bool,
) -> Result<String, Unsupported> {
    let Some(over) = over else {
        return scripts(base, under, None, Some(false), display);
    };
    let over = tex_fragment(over)?;
    let base = tex_fragment(base)?;
    let above = format!("\\overset{{{over}}}{{{base}}}");
    match under {
        Some(under) => Ok(format!("\\underset{{{}}}{{{above}}}", tex_fragment(under)?)),
        None => Ok(above),
    }
}

fn text_item(style: Option<&Alphabet>, text: &str) -> String {
    match style.map(|style| (style.wrap, style.other)) {
        Some((Wrap::Strong, _)) => weavon_ast::join_text!("bold ", braced(quote(text))),
        Some((Wrap::Emph, _)) if text.chars().count() > 1 => format!("ital {{{text}}}"),
        Some((Wrap::Emph, _)) => weavon_ast::join_text!("ital ", text),
        Some((_, "sans-serif")) => weavon_ast::join_text!("font sans ", quote(text)),
        Some((_, "monospace")) => weavon_ast::join_text!("font fixed ", quote(text)),
        _ => quote(text),
    }
}

/// The TeX command of an enclosure that Pandoc writes in TeX.
fn enclose_command(notation: &str) -> Option<&'static str> {
    weavon_ast::match_name! { notation,
        "box" => Some("boxed"),
        "updiagonalstrike" => Some("cancel"),
        "downdiagonalstrike" => Some("bcancel"),
        "updiagonalstrike downdiagonalstrike" => Some("xcancel"),
        _ => None,
    }
}

fn enclosed(notation: &str, body: &Exp, display: bool) -> Result<String, Unsupported> {
    let command = enclose_command(notation).ok_or(Unsupported)?;
    Ok(format!("\\{command}{{{}}}", tex_operand(body, display)?))
}

fn table(
    aligns: &crate::tree::Aligns,
    rows: &[crate::tree::Row],
    cells_in_mrow: bool,
    display: bool,
) -> Result<String, Unsupported> {
    let mut rendered = Vec::with_capacity(rows.len());
    for row in rows {
        let mut cells = Vec::with_capacity(row.len());
        for (column, cell) in row.iter().enumerate() {
            let align = match column_alignment(aligns, column, rows) {
                "left" => "alignl ",
                "right" => "alignr ",
                _ => "",
            };
            // An empty cell is `{}`. A cell of `\substack` with more than
            // one item is a group.
            let body = match list(cell, display)? {
                body if body.is_empty() => "{}".to_owned(),
                body if cells_in_mrow && cell.len() > 1 => braced(body),
                body => body,
            };
            cells.push(weavon_ast::join_text!(align, body));
        }
        rendered.push(cells.join(" # "));
    }
    Ok(format!("matrix {{ {} }}", rendered.join(" ## ")))
}

/// The accents that Pandoc writes in TeX: StarMath has `acute` and
/// `grave`, but Pandoc does not use them.
fn tex_accent(mark: &str) -> Option<&'static str> {
    weavon_ast::match_name! { mark,
        "\u{0301}" | "´" => Some("acute"),
        "\u{0300}" | "`" => Some("grave"),
        "\u{030a}" | "˚" => Some("mathring"),
        _ => None,
    }
}

fn styled_quote(items: &[Exp]) -> Option<String> {
    if items.len() < 2 {
        return None;
    }
    let mut named_item = false;
    let mut quoted = String::new();
    let mut separate = String::new();
    for item in items {
        match item {
            Exp::Num(text) => {
                quoted.push_str(text);
                separate.push_str(text);
            }
            Exp::Sym(class, text) => {
                named_item |= named(text).is_some();
                quoted.push_str(text);
                separate.push_str(&if *class == Class::Text {
                    quote(text)
                } else {
                    symbol(text)
                });
            }
            _ => return None,
        }
    }
    Some(if named_item { separate } else { quote(&quoted) })
}

fn styled(style: &Alphabet, items: &[Exp], display: bool) -> Result<String, Unsupported> {
    let body = list(items, display)?;
    if style.ident == "normal" && items.len() > 1 {
        if let Some(quoted) = styled_quote(items) {
            return Ok(quoted);
        }
        return Ok(format!("nitalic{{{body}}}"));
    }
    if style.inline_chars {
        let pairs = variant_chars(style.ident);
        let alphabet: Option<String> = items
            .iter()
            .map(|item| {
                let value = match item {
                    Exp::Sym(Class::Ident, value) | Exp::Num(value) => value,
                    _ => return None,
                };
                value
                    .chars()
                    .map(|plain| {
                        let styled = variant_char(pairs, plain);
                        (plain != styled).then_some(styled)
                    })
                    .collect::<Option<String>>()
            })
            .collect();
        if let Some(alphabet) = alphabet {
            let alphabet = if alphabet.chars().count() > 1 {
                braced(alphabet)
            } else {
                alphabet
            };
            return Ok(weavon_ast::join_text!("nitalic ", alphabet));
        }
        let prefix = match style.ident {
            "script" => "ital",
            "double-struck" => "bold nitalic",
            _ => "bold",
        };
        return Ok(format!("{prefix} {{{body}}}"));
    }
    let text = matches!(items, [Exp::Sym(Class::Text, _)]);
    if text && style.ident == "normal" {
        return Ok(body);
    }
    let greek = body.starts_with('%');
    let prefix = match style.ident {
        "italic" => "ital",
        "bold-italic" if !style.upright_bold && greek => "bold",
        "bold-italic" | "bold" => "bold nitalic",
        "sans-serif" => "font sans nitalic",
        "monospace" => "font fixed nitalic",
        _ => "nitalic",
    };
    let group = items.len() > 1 || greek || text || matches!(items, [Exp::Scripts { .. }]);
    let body = if group {
        braced(group_list(items, display)?)
    } else {
        body
    };
    Ok(weavon_ast::join_text!(prefix, " ", body))
}

fn scripts(
    base: &Exp,
    sub: Option<&Exp>,
    sup: Option<&Exp>,
    limits: Option<bool>,
    display: bool,
) -> Result<String, Unsupported> {
    if let Exp::Accent { body, mark } = base
        && matches!(mark.mathml, "⏞" | "⏟")
    {
        let base = expression(body, display)?;
        let (name, label) = if mark.under {
            ("underbrace", sub)
        } else {
            ("overbrace", sup)
        };
        if let Some(label) = label {
            return Ok(format!("{{{base} {name} {}}}", argument(label, display)?));
        }
    }
    if let Exp::Accent { mark, .. } = base
        && tex_accent(mark.mathml).is_some()
    {
        // Pandoc writes the scripts of a TeX accent in TeX too.
        let mut out = braced(expression(base, display)?);
        for (script, marker) in [(sub, '_'), (sup, '^')] {
            if let Some(script) = script {
                let _ = write!(out, "{marker}{{{}}}", tex_operand(script, display)?);
            }
        }
        return Ok(out);
    }
    let limits = limits.unwrap_or_else(|| display && has_limits(base)) && !unnamed_operator(base);
    let mut out = if matches!(base, Exp::Group(_)) {
        expression(base, display)?
    } else if matches!(
        base,
        Exp::Fenced { .. } | Exp::Styled(..) | Exp::Accent { .. }
    ) {
        braced(expression(base, display)?)
    } else {
        argument(base, display)?
    };
    if limits {
        let (name, centered) = match base {
            Exp::Sym(_, text) => weavon_ast::match_name! { text.as_str(),
                "∑" => ("sum", false),
                "∏" => ("prod", false),
                "⋃" => ("oper ∪", false),
                "⋂" => ("oper ∩", false),
                "∫" => ("int", false),
                "lim" => ("lim", false),
                "limsup" => ("limsup", false),
                "liminf" => ("liminf", false),
                _ => ("", true),
            },
            _ => ("", true),
        };
        if centered {
            if out.contains(' ') {
                out = braced(out);
            }
        } else {
            out = name.into();
        }
        for (script, place, center) in [(sub, "from", "csub"), (sup, "to", "csup")] {
            if let Some(script) = script {
                if centered {
                    let _ = write!(out, " {center} {}", braced(unbraced(script, display)?));
                } else {
                    let _ = write!(out, " {place} {}", unbraced(script, display)?);
                }
            }
        }
    } else {
        out.truncate_at(out.trim_end().len());
        script_suffix(&mut out, sub, sup, display)?;
    }
    Ok(out)
}

/// Appends `_SUB` and `^SUP` to `out`. The prime marks `'` stay marks, but
/// `^\prime` is a superscript.
fn script_suffix(
    out: &mut String,
    sub: Option<&Exp>,
    sup: Option<&Exp>,
    display: bool,
) -> Result<(), Unsupported> {
    if let Some(sub) = sub {
        let _ = write!(out, "_{}", argument(sub, display)?);
    }
    if let Some(sup) = sup {
        if let Exp::Sym(Class::Op, text) = sup
            && prime_count(text) != 0
        {
            out.push_str(&"'".repeat(prime_count(text)));
        } else {
            let _ = write!(out, "^{}", argument(sup, display)?);
        }
    }
    Ok(())
}

fn quote(text: &str) -> String {
    weavon_ast::join_text!("\"", text.replace('"', "\\\""), "\"")
}

fn braced(body: String) -> String {
    format!("{{{body}}}")
}

fn unbraced(item: &Exp, display: bool) -> Result<String, Unsupported> {
    if let Exp::Group(items) = item {
        list(items, display)
    } else {
        expression(item, display)
    }
}

/// Writes the argument of a command, in braces when it has more than one
/// part. A group has its own braces.
fn argument(item: &Exp, display: bool) -> Result<String, Unsupported> {
    let body = expression(item, display)?;
    if matches!(item, Exp::Scripts { .. } | Exp::Table { .. }) {
        Ok(braced(body))
    } else {
        Ok(body)
    }
}

/// Writes an operand that is always in braces, as the body of a root. A
/// group and a display fraction have their own braces.
fn operand(item: &Exp, display: bool) -> Result<String, Unsupported> {
    let body = expression(item, display)?;
    let own_braces = match item {
        Exp::Group(_) => true,
        Exp::Frac { line, .. } => *line && display,
        _ => false,
    };
    if own_braces {
        Ok(body)
    } else {
        Ok(braced(body))
    }
}

fn function(text: &str) -> String {
    if weavon_ast::is_name!(
        text,
        "sin" | "cos" | "cot" | "sinh" | "cosh" | "exp" | "ln" | "log"
    ) {
        text.into()
    } else if text.chars().all(char::is_alphabetic) {
        weavon_ast::join_text!("func ", text)
    } else {
        weavon_ast::join_text!("func ", quote(text))
    }
}

fn symbol(text: &str) -> String {
    named(text)
        .map(str::to_owned)
        .or_else(|| greek(text))
        .unwrap_or_else(|| {
            match text {
                "−" => "-",
                "∗" => "*",
                "′" => "'",
                "∖" => "\\",
                other => other,
            }
            .into()
        })
}

fn accent(mark: &str) -> Option<&'static str> {
    Some(weavon_ast::match_name! { mark,
        "\u{0302}" => "hat",
        "\u{203e}" => "bar",
        "\u{2192}" => "vec",
        "\u{0303}" => "tilde",
        "\u{0307}" => "dot",
        "\u{0308}" => "ddot",
        "\u{0301}" => "acute",
        "\u{0300}" => "grave",
        "\u{030c}" => "check",
        "\u{0306}" => "breve",
        "\u{00af}" => "overline",
        "_" => "underline",
        "⏞" => "overbrace",
        "⏟" => "underbrace",
        _ => return None,
    })
}

/// The operand of a TeX accent or a TeX enclosure: TeX as Pandoc
/// writes it, or StarMath for an operand that [`tex_fragment`] cannot write.
fn tex_operand(item: &Exp, display: bool) -> Result<String, Unsupported> {
    tex_fragment(item).or_else(|Unsupported| unbraced(item, display))
}

fn tex_fragment(item: &Exp) -> Result<String, Unsupported> {
    match item {
        Exp::Num(value) => Ok(value.to_string()),
        Exp::Sym(_, value) => match value.as_str() {
            "−" => Ok("-".into()),
            "#" | "$" | "%" | "&" | "_" | "{" | "}" => Ok(weavon_ast::join_text!("\\", value)),
            _ if value.is_ascii() => Ok(value.to_string()),
            _ => crate::symbols::symbols()
                .find(|&(_, _, mathml, _)| mathml == value.as_str())
                .map(|(name, ..)| weavon_ast::join_text!("\\", name))
                .ok_or(Unsupported),
        },
        Exp::Group(items) => items.iter().map(tex_fragment).collect(),
        Exp::Text(None, text) => Ok(format!("\\text{{{text}}}")),
        Exp::Frac { num, den, line } => {
            let command = if *line { "frac" } else { "binom" };
            Ok(format!(
                "\\{command}{{{}}}{{{}}}",
                tex_fragment(num)?,
                tex_fragment(den)?
            ))
        }
        Exp::Sqrt(body) => Ok(format!("\\sqrt{{{}}}", tex_fragment(body)?)),
        Exp::Root(body, index) => Ok(format!(
            "\\sqrt[{}]{{{}}}",
            tex_fragment(index)?,
            tex_fragment(body)?
        )),
        Exp::Accent { body, mark } => {
            let command = tex_accent(mark.mathml).ok_or(Unsupported)?;
            Ok(format!("\\{command}{{{}}}", tex_fragment(body)?))
        }
        Exp::Enclose(notation, body) => {
            let command = enclose_command(notation).ok_or(Unsupported)?;
            Ok(format!("\\{command}{{{}}}", tex_fragment(body)?))
        }
        Exp::Scripts { base, sub, sup, .. } => {
            let mut out = tex_fragment(base)?;
            for (argument, marker) in [(sub, '_'), (sup, '^')] {
                if let Some(argument) = argument {
                    let _ = write!(out, "{marker}{{{}}}", tex_fragment(argument)?);
                }
            }
            Ok(out)
        }
        _ => Err(Unsupported),
    }
}

#[cfg(test)]
mod tests {
    use crate::{MathType, to_starmath};

    fn starmath(tex: &str) -> String {
        to_starmath(MathType::InlineMath, tex, 1000).unwrap()
    }

    #[test]
    fn a_group_argument_gets_one_pair_of_braces() {
        assert_eq!(starmath(r"x^{2n}"), "x^{2n}");
        assert_eq!(starmath(r"\overline{AB}"), "overline {AB}");
        assert_eq!(starmath(r"\sqrt[m]{x+1}"), "nroot {m} {x + 1}");
    }

    #[test]
    fn a_display_fraction_in_a_root_keeps_its_own_braces() {
        let display = to_starmath(MathType::DisplayMath, r"\sqrt{\frac{a}{b}}", 1000);
        assert_eq!(display.unwrap(), "sqrt {a over b}");
        assert_eq!(
            starmath(r"\sqrt{\frac{a}{b}}"),
            "sqrt {size*0.7 {a over b}}"
        );
    }

    #[test]
    fn a_brace_annotation_is_one_group() {
        assert_eq!(starmath(r"\overbrace{x}^{a}"), "{x overbrace a}");
        assert_eq!(starmath(r"\underbrace{x+y}_{m}"), "{{x + y} underbrace m}");
    }

    #[test]
    fn a_trailing_sign_gets_an_empty_group() {
        assert_eq!(starmath("a +"), "a +{}");
        assert_eq!(starmath("x_1 -"), "x_1 -{}");
    }

    #[test]
    fn a_space_follows_an_upright_letter() {
        assert_eq!(starmath(r"\mathrm{d}x"), "nitalic d x");
    }
}
