//! Typst math output.

use crate::{
    render::{Unsupported, accent_char, prime_count},
    tree::{Aligns, Class, Exp, Row},
};

pub(crate) fn render(items: &[Exp], _display: bool) -> Result<String, Unsupported> {
    Ok(list(items))
}

fn list(items: &[Exp]) -> String {
    let mut output = String::new();
    let mut previous = None;
    let mut previous_is_tight = false;
    for item in items {
        if matches!(item, Exp::Space(space) if space.width == "0.333em") {
            continue;
        }
        let override_base = match (item, previous) {
            (Exp::Scripts { base, .. }, Some(previous)) if base.is_empty_base() => {
                Some(if ends_in_prime(previous) { "\"\"" } else { "" })
            }
            _ => None,
        };
        let value = match (item, override_base) {
            (Exp::Scripts { base, sub, sup, .. }, Some(base_text)) => {
                scripts(base, sub.as_deref(), sup.as_deref(), Some(base_text))
            }
            _ => expression(item),
        };
        // An empty item, as `{}` gives, keeps its space after `\(` too.
        if previous.is_some()
            && override_base != Some("")
            && !starts_tight(&value)
            && (!previous_is_tight || value.is_empty())
        {
            output.push(' ');
        }
        output.push_str(&value);
        previous_is_tight = ends_tight(&value)
            && !(matches!(item, Exp::Fenced { .. }) && value.ends_with([')', ']']));
        previous = Some(item);
    }
    output
}

fn starts_tight(value: &str) -> bool {
    value.starts_with('\'') || value.strip_prefix('\\').is_some_and(escaped_tight)
}

fn ends_tight(value: &str) -> bool {
    let mut chars = value.chars().rev();
    matches!(chars.next(), Some(c) if "()[]|,;/$#_^\\".contains(c)) && chars.next() == Some('\\')
}

fn escaped_tight(value: &str) -> bool {
    value.starts_with(|c| "()[]|,;/$#_^\\".contains(c))
}

fn ends_in_prime(item: &Exp) -> bool {
    match item {
        Exp::Scripts {
            sup: Some(prime),
            sub: None,
            ..
        } => ends_in_prime(prime),
        Exp::Sym(_, text) => prime_count(text) > 0,
        _ => false,
    }
}

fn expression(exp: &Exp) -> String {
    match exp {
        Exp::Num(text) => text.to_string(),
        Exp::Sym(Class::Text, text) => weavon_ast::join_text!("upright(", quote(text), ")"),
        Exp::Sym(Class::Func | Class::FuncLimits, name) if !builtin_function(name) => quote(name),
        Exp::Sym(_, text) => symbol(text),
        Exp::Group(items) | Exp::PaddedText(items) => list(items),
        Exp::Scripts { base, sub, sup, .. } => scripts(base, sub.as_deref(), sup.as_deref(), None),
        Exp::Frac {
            num,
            den,
            line: true,
        } => {
            let short = !compound(num) && !compound(den);
            let (num, den) = (expression(num), expression(den));
            if short {
                weavon_ast::join_text!(num, " / ", den)
            } else {
                weavon_ast::join_text!("frac(", num, ", ", den, ")")
            }
        }
        Exp::Frac {
            num,
            den,
            line: false,
        } => weavon_ast::join_text!(
            "mat(delim: #none, ",
            expression(num),
            "; ",
            expression(den),
            ")"
        ),
        Exp::Sqrt(body) => weavon_ast::join_text!("sqrt(", expression(body), ")"),
        Exp::Root(body, index) => {
            weavon_ast::join_text!("root(", expression(index), ", ", expression(body), ")")
        }
        Exp::Fenced { open, body, close } => fenced(open.as_deref(), body, close.as_deref()),
        Exp::Middle(text) => {
            let delimiter = if matches!(text.as_str(), "|" | "∣") {
                "bar.v".into()
            } else {
                symbol(text)
            };
            weavon_ast::join_text!("mid(", delimiter, ")")
        }
        Exp::Accent { body, mark } => accent(body, mark.mathml),
        Exp::Stack { base, under, over } => scripts(base, under.as_deref(), over.as_deref(), None),
        Exp::Space(space) => weavon_ast::match_name! { space.width.as_str(),
            "0.167em" => "thin".into(),
            "0.222em" => "med".into(),
            "0.278em" => "thick".into(),
            "0.333em" => String::new(),
            "0.5em" => "#h(0.500em)".into(),
            "1.0em" => "quad".into(),
            "2.0em" => "#h(2em)".into(),
            width => weavon_ast::join_text!("#h(", width, ")"),
        },
        Exp::Text(style, text) => {
            let text = quote(text);
            style.map_or_else(
                || weavon_ast::join_text!("upright(", text, ")"),
                |style| styled(style.other, &text),
            )
        }
        Exp::Styled(style, items) => {
            let body = list(items);
            if style.upright_bold {
                weavon_ast::join_text!("upright(bold(", body, "))")
            } else {
                styled(style.other, &body)
            }
        }
        Exp::Limits(body) | Exp::Display(_, body) => expression(body),
        Exp::Sized(size, body) => format!("#scale(x: {size}, y: {size})[${}$]", expression(body)),
        Exp::Enclose(notation, body) => {
            let body = expression(body);
            let (open, close) = weavon_ast::match_name! { *notation,
                "box" => ("#box(stroke: black, inset: 3pt, [$ ", " $])"),
                "updiagonalstrike" => ("cancel(", ")"),
                "downdiagonalstrike" => ("cancel(", ", inverted: #true)"),
                _ => ("cancel(", ", cross: #true)"),
            };
            format!("{open}{body}{close}")
        }
        Exp::Phantom(body) => weavon_ast::join_text!("#hide[$", expression(body), "$]"),
        Exp::Table { rows, .. } => table_rows(rows, " & ", "\\\n"),
    }
}

fn compound(exp: &Exp) -> bool {
    match exp {
        Exp::Group(items) => match items.as_slice() {
            [item] => compound(item),
            _ => true,
        },
        Exp::Limits(body) | Exp::Display(_, body) => compound(body),
        Exp::Table { .. } => true,
        _ => false,
    }
}

fn scripts(
    base: &Exp,
    mut sub: Option<&Exp>,
    mut sup: Option<&Exp>,
    base_text: Option<&str>,
) -> String {
    if let Exp::Accent { body, mark } = base {
        let script = match mark.mathml {
            "⏞" if sub.is_none() => sup.take().map(|exp| ("overbrace", exp)),
            "⏟" if sup.is_none() => sub.take().map(|exp| ("underbrace", exp)),
            _ => None,
        };
        if let Some((name, label)) = script {
            return format!("{name}({}, {})", expression(body), expression(label));
        }
    }
    let mut output = base_text.map_or_else(|| expression(base), str::to_owned);
    if base_text.is_none() && output.is_empty() {
        output.push_str("zws");
    }
    if let Some(Exp::Sym(_, text)) = sup {
        let count = prime_count(text);
        if count > 0 {
            output.push_str(&"'".repeat(count));
            sup = None;
        }
    }
    for (operator, script) in [('_', sub), ('^', sup)] {
        if let Some(script) = script {
            let value = expression(script);
            output.push(operator);
            if matches!(script, Exp::Num(..))
                || matches!(script, Exp::Sym(..) if value.chars().all(|c| c.is_alphanumeric() || c == '.') && value != ".")
            {
                output.push_str(&value);
            } else {
                output.push('(');
                output.push_str(&value);
                output.push(')');
            }
        }
    }
    output
}

fn accent(body: &Exp, mark: &str) -> String {
    let name = weavon_ast::match_name! { mark,
        "\u{0300}" => "grave",
        "\u{0301}" => "acute",
        "\u{0302}" => "hat",
        "\u{0303}" => "tilde",
        "\u{0306}" => "breve",
        "\u{0307}" => "dot",
        "\u{0308}" => "dot.double",
        "\u{030a}" => "circle",
        "\u{030c}" => "caron",
        "‾" => "macron",
        "→" => "arrow",
        "¯" => "overline",
        "_" => "underline",
        "⏞" => "overbrace",
        "⏟" => "underbrace",
        "⎴" => "overbracket",
        "⎵" | "⏜" | "⏝" => {
            let suffix = match mark {
                "⎵" => "_bracket.b",
                "⏜" => "^paren.t",
                _ => "_paren.b",
            };
            return format!("{}{suffix}", expression(body));
        },
        _ => "",
    };
    let value = expression(body);
    if name.is_empty()
        || (compound(body)
            && !weavon_ast::is_name!(
                name,
                "overline" | "underline" | "overbrace" | "underbrace" | "overbracket"
            ))
    {
        format!("accent({value}, {})", accent_char(mark))
    } else {
        weavon_ast::join_text!(name, "(", value, ")")
    }
}

fn table_rows(rows: &[Row], cell_sep: &str, row_sep: &str) -> String {
    rows.iter()
        .map(|row| {
            row.iter()
                .map(|cell| list(cell))
                .collect::<Vec<_>>()
                .join(cell_sep)
        })
        .collect::<Vec<_>>()
        .join(row_sep)
}

fn fenced(open: Option<&str>, body: &[Exp], close: Option<&str>) -> String {
    let pair = (open.unwrap_or_default(), close.unwrap_or_default());
    let matrix_delim = match pair {
        ("(", ")") => Some("("),
        ("[", "]") => Some("["),
        ("{", "}") => Some("{"),
        ("|", "|") => Some("|"),
        ("∣", "∣") | ("∥", "∥") | ("‖", "‖") => Some("||"),
        _ => None,
    };
    if let [Exp::Table { rows, aligns, .. }] = body {
        if pair == ("{", "")
            && matches!(aligns, Aligns::FirstRow(_))
            && rows.first().is_some_and(|row| row.len() > 1)
        {
            return format!("cases(delim: \"{{\", {})", table_rows(rows, " & ", ", "));
        }
        if let Some(delim) = matrix_delim {
            return format!("mat(delim: \"{delim}\", {})", table_rows(rows, ", ", "; "));
        }
    }
    if let [
        Exp::Frac {
            num,
            den,
            line: false,
        },
    ] = body
        && pair == ("(", ")")
    {
        return weavon_ast::join_text!("binom(", expression(num), ", ", expression(den), ")");
    }
    let value = list(body);
    let (open, close): (std::borrow::Cow<'_, str>, std::borrow::Cow<'_, str>) = match pair {
        ("(", ")")
        | ("[", "]")
        | ("{", "}")
        | ("⟨", "⟩")
        | ("⌊", "⌋")
        | ("⌈", "⌉")
        | ("∥", "∥") => (pair.0.into(), pair.1.into()),
        ("|", "|") | ("∣", "∣") => ("lr(|".into(), "|)".into()),
        ("‖", "‖") => ("lr(bar.v.double ".into(), " bar.v.double)".into()),
        ("(", "]") | ("[", ")") => (
            weavon_ast::join_text!("lr(", pair.0).into(),
            weavon_ast::join_text!(pair.1, ")").into(),
        ),
        (open, close) => (
            unpaired_delimiter(open).into(),
            unpaired_delimiter(close).into(),
        ),
    };
    format!("{open}{value}{close}")
}

fn unpaired_delimiter(text: &str) -> String {
    weavon_ast::match_name! { text,
        "(" | ")" | "[" | "]" | "|" => format!("\\{text}"),
        _ => text.into(),
    }
}

fn styled(style: &str, body: &str) -> String {
    let (open, close) = weavon_ast::match_name! { style,
        "normal" => ("upright(", ")"),
        "bold" => ("bold(", ")"),
        "italic" => ("italic(", ")"),
        "bold-italic" => ("bold(italic(", "))"),
        "double-struck" => ("bb(", ")"),
        "script" => ("cal(", ")"),
        "bold-script" => ("bold(cal(", "))"),
        "fraktur" => ("frak(", ")"),
        "bold-fraktur" => ("bold(frak(", "))"),
        "sans-serif" => ("sans(", ")"),
        "sans-serif-italic" => ("italic(sans(", "))"),
        "monospace" => ("mono(", ")"),
        _ => return body.into(),
    };
    format!("{open}{body}{close}")
}

fn quote(text: &str) -> String {
    weavon_ast::join_text!(
        "\"",
        text.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n")
            .replace('\r', "\\r")
            .replace('\t', "\\t"),
        "\""
    )
}

fn symbol(text: &str) -> String {
    let primes = prime_count(text);
    if primes > 0 {
        return "'".repeat(primes);
    }
    weavon_ast::match_name! { text,
        // `\setminus` is a backslash: <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> escapes it with no spaces.
        "(" | ")" | "[" | "]" | "|" | "," | ";" | "/" | "$" | "#" | "_" | "^" | "\\" => {
            format!("\\{text}")
        },
        _ => crate::typst_symbols::name(text).unwrap_or(text).into(),
    }
}

fn builtin_function(name: &str) -> bool {
    name == "mod"
        || crate::symbols::symbols().any(|(_, class, text, _)| class == Class::Func && text == name)
}
