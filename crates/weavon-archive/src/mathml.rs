//! Converts presentation MathML to TeX.

use weavon_ast::slicing::SliceExt as _;
use weavon_core::Limits;

use crate::xml::{self, XmlElement, XmlLimits, XmlOptions};

/// Parses a MathML element and converts it to TeX within the XML limits.
pub fn mathml_str_to_tex(src: &str, limits: &XmlLimits, html_entities: bool) -> Option<String> {
    let options = XmlOptions {
        html_entities,
        ..XmlOptions::default()
    };
    let doc = xml::parse(src, limits, options).ok()?;
    mathml_to_tex(&doc.root, limits.max_depth)
}

/// Converts a MathML element into a TeX string.
/// Returns `None` if the element has no convertible MathML content (e.g. StarMath-only `<semantics>`).
pub fn mathml_to_tex(el: &XmlElement, max_depth: usize) -> Option<String> {
    let mut ctx = MmlCtx {
        max_depth,
        unsupported: false,
    };
    let tokens = ctx.parse_children(el, 0);
    if ctx.unsupported || tokens.is_empty() {
        return None;
    }
    let out = strip_outer_braces(render_tokens(&tokens));
    if out.is_empty() { None } else { Some(out) }
}

#[derive(Debug, Clone)]
enum Tok {
    /// Identifier / variable (`x`, `\alpha`).
    Ident(String),
    /// Number (`2`, `12.5`).
    Num(String),
    /// Binary operator (`+`, `-`, `\cdot`, `\times`).
    Bin(String),
    /// Relation operator (`=`, `<`, `\leq`).
    Rel(String),
    /// Punctuation (`,`, `;`, `:`).
    Punct(String),
    /// Large operator (`\sum`, `\int`).
    Op(String),
    /// Opening delimiter (`(`, `[`, `\{`).
    Open(String),
    /// Closing delimiter (`)`, `]`, `\}`).
    Close(String),
    /// Function (`\sin`, `\cos`, `\lim`).
    Func(String),
    /// Explicit MathML spacing.
    Space(String),
    /// Pre-formatted TeX expression (`\frac{a}{b}`, `c^{2}`, `{...}`).
    Raw(String),
}

impl Tok {
    fn text(&self) -> &str {
        match self {
            Self::Ident(s)
            | Self::Num(s)
            | Self::Bin(s)
            | Self::Rel(s)
            | Self::Punct(s)
            | Self::Op(s)
            | Self::Open(s)
            | Self::Close(s)
            | Self::Func(s)
            | Self::Space(s)
            | Self::Raw(s) => s,
        }
    }
}

struct MmlCtx {
    max_depth: usize,
    unsupported: bool,
}

impl MmlCtx {
    fn parse_node(&mut self, el: &XmlElement, depth: usize, out: &mut Vec<Tok>) {
        if depth > self.max_depth {
            return;
        }
        weavon_ast::match_name! { el.name.local.as_str(),
            "semantics" => self.parse_semantics(el, depth, out),
            "annotation" | "annotation-xml" | "none" | "maligngroup" | "malignmark" => {},
            "mrow" | "mstyle" | "mpadded" | "math" => self.parse_row(el, depth, out),
            "mi" => self.parse_mi(el, out),
            "mn" => self.parse_mn(el, out),
            "mo" => self.parse_mo(el, out),
            "mtext" => self.parse_mtext(el, out),
            "ms" => self.parse_ms(el, out),
            "mspace" => self.parse_mspace(el, out),
            "msup" => self.parse_msup(el, depth, out),
            "msub" => self.parse_msub(el, depth, out),
            "msubsup" => self.parse_msubsup(el, depth, out),
            "mfrac" => self.parse_mfrac(el, depth, out),
            "msqrt" => self.parse_msqrt(el, depth, out),
            "mroot" => self.parse_mroot(el, depth, out),
            "mover" => self.parse_mover(el, depth, out),
            "munder" => self.parse_munder(el, depth, out),
            "munderover" => self.parse_munderover(el, depth, out),
            "mfenced" => self.parse_mfenced(el, depth, out),
            "mtable" => self.parse_mtable(el, depth, out),
            "mphantom" => self.parse_mphantom(el, depth, out),
            "menclose" => self.parse_menclose(el, depth, out),
            "mlongdiv" | "mstack" => self.unsupported = true,
            _ => self.parse_unknown(el, depth, out),
        }
    }

    fn parse_semantics(&mut self, el: &XmlElement, depth: usize, out: &mut Vec<Tok>) {
        // Only convert the first presentation child; ignore `<annotation>` / `<annotation-xml>`.
        if let Some(first) = el.elements().next()
            && !matches!(first.name.local.as_str(), "annotation" | "annotation-xml")
        {
            self.parse_node(first, depth + 1, out);
        }
    }

    fn parse_row(&mut self, el: &XmlElement, depth: usize, out: &mut Vec<Tok>) {
        if el.name.local == "mrow"
            && let Some(table) = self.fenced_matrix(el, depth + 1)
        {
            out.push(Tok::Raw(table));
            return;
        }
        let inner = self.parse_children(el, depth + 1);
        if matches!(el.name.local.as_str(), "mrow" | "mstyle") && inner.len() > 1 {
            out.push(Tok::Raw(format!("{{{}}}", render_tokens(&inner))));
        } else {
            out.extend(inner);
        }
    }

    fn parse_mn(&self, el: &XmlElement, out: &mut Vec<Tok>) {
        let t = el.all_text();
        let trimmed = t.trim();
        if !trimmed.is_empty() {
            out.push(Tok::Num(trimmed.to_owned()));
        }
    }

    fn parse_mtext(&self, el: &XmlElement, out: &mut Vec<Tok>) {
        let text = el.all_text();
        let text = text.trim_matches(|ch: char| ch.is_ascii_whitespace());
        if text == "\u{a0}" {
            out.push(Tok::Space("\\ ".to_owned()));
        } else if !text.is_empty() {
            let command = match el.attr_local("mathvariant") {
                Some("bold" | "bold-italic") => "textbf",
                Some("italic") => "textit",
                _ => "text",
            };
            out.push(Tok::Raw(format!(
                "\\{command}{{{}}}",
                escape_tex_text(text)
            )));
        }
    }

    fn parse_ms(&self, el: &XmlElement, out: &mut Vec<Tok>) {
        let t = el.all_text();
        out.push(Tok::Raw(format!("\\text{{\"{}\"}}", escape_tex_text(&t))));
    }

    fn parse_mspace(&self, el: &XmlElement, out: &mut Vec<Tok>) {
        out.push(Tok::Space(math_space(
            el.attr_local("width").unwrap_or_default(),
        )));
    }

    fn parse_msup(&mut self, el: &XmlElement, depth: usize, out: &mut Vec<Tok>) {
        let elems: Vec<&XmlElement> = el.elements().collect();
        if elems.len() >= 2 {
            let base = self.parse_single_as_toks(elems.copy_at(0), depth + 1);
            let sup = self.render_argument(elems.copy_at(1), depth + 1);
            let base_str = wrap_script_base(&base, elems.copy_at(0));
            let suffix = if sup == "'" {
                sup
            } else {
                format!("^{{{sup}}}")
            };
            out.push(Tok::Raw(weavon_ast::join_text!(base_str, suffix)));
        }
    }

    fn parse_msub(&mut self, el: &XmlElement, depth: usize, out: &mut Vec<Tok>) {
        let elems: Vec<&XmlElement> = el.elements().collect();
        if elems.len() >= 2 {
            let base = self.parse_single_as_toks(elems.copy_at(0), depth + 1);
            let sub = self.render_argument(elems.copy_at(1), depth + 1);
            let base_str = wrap_script_base(&base, elems.copy_at(0));
            out.push(Tok::Raw(format!("{base_str}_{{{sub}}}")));
        }
    }

    fn parse_msubsup(&mut self, el: &XmlElement, depth: usize, out: &mut Vec<Tok>) {
        let elems: Vec<&XmlElement> = el.elements().collect();
        if elems.len() >= 3 {
            let base = self.parse_single_as_toks(elems.copy_at(0), depth + 1);
            let sub = self.render_argument(elems.copy_at(1), depth + 1);
            let sup = self.render_argument(elems.copy_at(2), depth + 1);
            let base_str = wrap_script_base(&base, elems.copy_at(0));
            out.push(Tok::Raw(format!("{base_str}_{{{sub}}}^{{{sup}}}")));
        }
    }

    fn parse_mfrac(&mut self, el: &XmlElement, depth: usize, out: &mut Vec<Tok>) {
        let elems: Vec<&XmlElement> = el.elements().collect();
        if elems.len() >= 2 {
            let num = self.render_argument(elems.copy_at(0), depth + 1);
            let den = self.render_argument(elems.copy_at(1), depth + 1);
            out.push(Tok::Raw(format!("\\frac{{{num}}}{{{den}}}")));
        }
    }

    fn parse_msqrt(&mut self, el: &XmlElement, depth: usize, out: &mut Vec<Tok>) {
        let body = strip_outer_braces(render_tokens(&self.parse_children(el, depth + 1)));
        out.push(Tok::Raw(format!("\\sqrt{{{body}}}")));
    }

    fn parse_mroot(&mut self, el: &XmlElement, depth: usize, out: &mut Vec<Tok>) {
        let elems: Vec<&XmlElement> = el.elements().collect();
        if elems.len() >= 2 {
            let body = self.render_argument(elems.copy_at(0), depth + 1);
            let deg = self.render_argument(elems.copy_at(1), depth + 1);
            out.push(Tok::Raw(format!("\\sqrt[{deg}]{{{body}}}")));
        }
    }

    fn parse_mover(&mut self, el: &XmlElement, depth: usize, out: &mut Vec<Tok>) {
        let elems: Vec<&XmlElement> = el.elements().collect();
        if elems.len() >= 2 {
            let base_toks = self.parse_single_as_toks(elems.copy_at(0), depth + 1);
            let over_text = elems.at(1).all_text();
            if let Some(cmd) = over_accent_cmd(over_text.trim()) {
                let base = strip_outer_braces(render_tokens(&base_toks));
                out.push(Tok::Raw(format!("{cmd}{{{base}}}")));
            } else {
                let over = self.render_argument(elems.copy_at(1), depth + 1);
                let tex = if matches!(base_toks.as_slice(), [Tok::Op(_) | Tok::Func(_)]) {
                    format!("{}\\limits^{{{over}}}", render_tokens(&base_toks))
                } else {
                    let base = strip_outer_braces(render_tokens(&base_toks));
                    format!("\\overset{{{over}}}{{{base}}}")
                };
                out.push(Tok::Raw(tex));
            }
        }
    }

    fn parse_munder(&mut self, el: &XmlElement, depth: usize, out: &mut Vec<Tok>) {
        let elems: Vec<&XmlElement> = el.elements().collect();
        if elems.len() >= 2 {
            let base_toks = self.parse_single_as_toks(elems.copy_at(0), depth + 1);
            let base = strip_outer_braces(render_tokens(&base_toks));
            let under_text = elems.at(1).all_text();
            if elems.at(1).name.local == "mo" && matches!(under_text.trim(), "⏟" | "_") {
                let command = if under_text.trim() == "_" {
                    "underline"
                } else {
                    "underbrace"
                };
                out.push(Tok::Raw(format!("\\{command}{{{base}}}")));
            } else {
                let under = self.render_argument(elems.copy_at(1), depth + 1);
                let tex = if matches!(base_toks.as_slice(), [Tok::Op(_) | Tok::Func(_)]) {
                    format!("{base}\\limits_{{{under}}}")
                } else {
                    format!("\\underset{{{under}}}{{{base}}}")
                };
                out.push(Tok::Raw(tex));
            }
        }
    }

    fn parse_munderover(&mut self, el: &XmlElement, depth: usize, out: &mut Vec<Tok>) {
        let elems: Vec<&XmlElement> = el.elements().collect();
        if elems.len() >= 3 {
            let base_toks = self.parse_single_as_toks(elems.copy_at(0), depth + 1);
            let base = strip_outer_braces(render_tokens(&base_toks));
            let under = self.render_argument(elems.copy_at(1), depth + 1);
            let over = self.render_argument(elems.copy_at(2), depth + 1);
            if matches!(base_toks.as_slice(), [Tok::Op(_) | Tok::Func(_)]) {
                out.push(Tok::Raw(format!("{base}\\limits_{{{under}}}^{{{over}}}")));
            } else {
                out.push(Tok::Raw(format!(
                    "\\underset{{{under}}}{{\\overset{{{over}}}{{{base}}}}}"
                )));
            }
        }
    }

    fn parse_mfenced(&mut self, el: &XmlElement, depth: usize, out: &mut Vec<Tok>) {
        let open = el.attr_local("open").unwrap_or("(");
        let close = el.attr_local("close").unwrap_or(")");
        let separators = el.attr_local("separators").unwrap_or(",");
        let mut separators = separators.chars().filter(|ch| !ch.is_whitespace());
        let mut separator = separators.next();
        let mut parts = Vec::new();
        for (index, child) in el.elements().enumerate() {
            if index != 0
                && let Some(ch) = separator
            {
                parts.push(Tok::Punct(ch.to_string()));
                separator = separators.next().or(separator);
            }
            self.parse_node(child, depth + 1, &mut parts);
        }
        let left = tex_delim(open);
        let right = tex_delim(close);
        let tex = format_fence(left, right, &parts, parts.len() > 1);
        out.push(Tok::Raw(tex));
    }

    fn parse_mtable(&mut self, el: &XmlElement, depth: usize, out: &mut Vec<Tok>) {
        out.push(Tok::Raw(self.render_table(el, depth, "matrix")));
    }

    fn parse_mphantom(&mut self, el: &XmlElement, depth: usize, out: &mut Vec<Tok>) {
        let body = strip_outer_braces(render_tokens(&self.parse_children(el, depth + 1)));
        out.push(Tok::Raw(format!("\\phantom{{{body}}}")));
    }

    fn parse_menclose(&mut self, el: &XmlElement, depth: usize, out: &mut Vec<Tok>) {
        let body = strip_outer_braces(render_tokens(&self.parse_children(el, depth + 1)));
        let notation = el.attr_local("notation").unwrap_or("");
        if notation.contains("box") {
            out.push(Tok::Raw(format!("\\boxed{{{body}}}")));
        } else {
            out.push(Tok::Raw(body));
        }
    }

    fn parse_unknown(&mut self, el: &XmlElement, depth: usize, out: &mut Vec<Tok>) {
        out.extend(self.parse_children(el, depth + 1));
    }

    fn fenced_matrix(&mut self, el: &XmlElement, depth: usize) -> Option<String> {
        let mut elements = el.elements();
        let open = elements.next()?;
        if open.name.local != "mo" || open.attr_local("stretchy") != Some("true") {
            return None;
        }
        let table = elements.next()?;
        if table.name.local != "mtable" {
            return None;
        }
        let close = elements.next().map(XmlElement::all_text);
        if elements.next().is_some() {
            return None;
        }
        let environment = match (open.all_text().as_str(), close.as_deref()) {
            ("(", Some(")")) => "pmatrix",
            ("[", Some("]")) => "bmatrix",
            ("{", Some("}")) => "Bmatrix",
            ("{", None) => "cases",
            ("∣" | "|", Some("∣" | "|")) => "vmatrix",
            ("∥", Some("∥")) => "Vmatrix",
            _ => return None,
        };
        Some(self.render_table(table, depth, environment))
    }

    fn render_table(&mut self, table: &XmlElement, depth: usize, environment: &str) -> String {
        let rows: Vec<Vec<String>> = table
            .elements()
            .filter(|row| row.name.local == "mtr")
            .map(|row| {
                row.elements()
                    .filter(|cell| cell.name.local == "mtd")
                    .map(|cell| {
                        let tokens = self.parse_children(cell, depth + 1);
                        let tex = render_tokens(&tokens);
                        if tokens.len() > 1 && !tex.is_empty() {
                            format!("{{{tex}}}")
                        } else {
                            tex
                        }
                    })
                    .collect()
            })
            .collect();
        let columns = rows.iter().map(Vec::len).max().unwrap_or_default();
        // Limit the number of cells that padding can add to a sparse table.
        let pad = rows.len().saturating_mul(columns) <= Limits::default().max_table_cells;
        let mut tex = format!("\\begin{{{environment}}}\n");
        for (row_index, row) in rows.iter().enumerate() {
            if row_index != 0 {
                tex.push_str(" \\\\\n");
            }
            let width = if pad { columns } else { row.len() };
            for column in 0..width {
                let cell = row.get(column).map_or("", String::as_str);
                if column != 0 {
                    tex.push_str(" &");
                    if !cell.is_empty() || (column + 1 == width && row_index + 1 == rows.len()) {
                        tex.push(' ');
                    }
                }
                tex.push_str(cell);
            }
        }
        if !rows.is_empty() {
            tex.push('\n');
        }
        tex.push_str(&format!("\\end{{{environment}}}"));
        tex
    }

    fn render_argument(&mut self, el: &XmlElement, depth: usize) -> String {
        strip_outer_braces(render_tokens(&self.parse_single_as_toks(el, depth)))
    }

    fn parse_children(&mut self, parent: &XmlElement, depth: usize) -> Vec<Tok> {
        if depth > self.max_depth {
            return Vec::new();
        }
        let mut out = Vec::new();
        for child in parent.elements() {
            self.parse_node(child, depth + 1, &mut out);
        }
        resolve_row_fence(&mut out);
        out
    }

    fn parse_single_as_toks(&mut self, el: &XmlElement, depth: usize) -> Vec<Tok> {
        // When an element is `<mrow>`, unwrap its children directly for script/frac arguments.
        if el.name.local == "mrow" {
            self.parse_children(el, depth)
        } else {
            let mut out = Vec::new();
            self.parse_node(el, depth, &mut out);
            out
        }
    }

    fn parse_mi(&self, el: &XmlElement, out: &mut Vec<Tok>) {
        let raw = el.all_text();
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return;
        }
        let variant = el.attr_local("mathvariant");
        if is_known_func(trimmed) {
            let function = weavon_ast::join_text!("\\", trimmed);
            out.push(Tok::Func(if variant == Some("normal") {
                format!("{{{function}}}")
            } else {
                function
            }));
            return;
        }
        if let Some(cmd) = mathvariant_cmd(variant) {
            let plain: String = trimmed.chars().map(plain_math_letter).collect();
            out.push(Tok::Ident(format!("{cmd}{{{}}}", map_ident_str(&plain))));
            return;
        }
        if let Some(styled) = styled_unicode_ident(trimmed) {
            out.push(Tok::Ident(styled));
            return;
        }
        let mapped = map_ident_str(trimmed);
        if trimmed.chars().count() > 1 && !mapped.starts_with('\\') {
            out.push(Tok::Ident(format!("{{{mapped}}}")));
        } else {
            out.push(Tok::Ident(mapped));
        }
    }

    fn parse_mo(&self, el: &XmlElement, out: &mut Vec<Tok>) {
        let raw = el.all_text();
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return;
        }
        let mut parts = crate::cold_tables::get(crate::cold_tables::MATHML_MO).split('\0');
        while let (Some(k), Some(v)) = (parts.next(), parts.next()) {
            if k == trimmed {
                let (tag, tex) = (v.as_bytes().copy_at(0), v.at(1..).to_owned());
                out.push(match tag {
                    1 => Tok::Bin(tex),
                    2 => Tok::Rel(tex),
                    3 => Tok::Ident(tex),
                    4 => Tok::Op(tex),
                    5 => Tok::Punct(tex),
                    _ => Tok::Raw(tex),
                });
                return;
            }
        }
        weavon_ast::match_name! { trimmed,
            "+" | "-" | "\u{2212}" => {
                let s = if trimmed == "\u{2212}" { "-" } else { trimmed };
                out.push(Tok::Bin(s.to_owned()));
            },
            "(" | "[" | "{" | "⟨" | "〈" | ")" | "]" | "}" | "⟩" | "〉" => {
                let tex = tex_delim(trimmed).to_owned();
                if el.attr_local("stretchy") == Some("false") {
                    out.push(Tok::Raw(tex));
                } else if weavon_ast::is_name!(trimmed, "(" | "[" | "{" | "⟨" | "〈") {
                    out.push(Tok::Open(tex));
                } else {
                    out.push(Tok::Close(tex));
                }
            },
            "⌊" | "⌋" | "⌈" | "⌉" => out.push(Tok::Ident(tex_delim(trimmed).to_owned())),
            "\u{2061}" | "\u{2062}" | "\u{2063}" | "\u{2064}" => {
                // Invisible FunctionApplication / InvisibleTimes / InvisibleSeparator / InvisiblePlus.
            },
            other => {
                if is_known_func(other) {
                    out.push(Tok::Func(weavon_ast::join_text!("\\", other)));
                } else if other.chars().count() > 1 && other.chars().any(char::is_alphabetic) {
                    let name = escape_tex_text(other).replace(' ', "\\ ");
                    out.push(Tok::Func(format!("\\operatorname{{{name}}}")));
                } else {
                    out.push(Tok::Ident(map_ident_str(other)));
                }
            }
        }
    }
}

fn resolve_row_fence(tokens: &mut Vec<Tok>) {
    let [Tok::Open(left), rest @ ..] = tokens.as_slice() else {
        return;
    };
    let mut depth = 1usize;
    for (index, token) in rest.iter().enumerate() {
        match token {
            Tok::Open(_) => depth += 1,
            Tok::Close(right) => {
                depth -= 1;
                if depth == 0 {
                    if index + 1 == rest.len() {
                        let tex = format_fence(left, right, rest.at(..index), false);
                        *tokens = vec![Tok::Raw(tex)];
                    }
                    return;
                }
            }
            _ => {}
        }
    }
    let tex = format_fence(left, ".", rest, false);
    *tokens = vec![Tok::Raw(tex)];
}

fn format_fence(left: &str, right: &str, body: &[Tok], group: bool) -> String {
    let stretch = group
        || matches!(left, "." | "\\{")
        || matches!(right, "." | "\\}")
        || body.iter().any(|token| matches!(token, Tok::Raw(_)));
    let tex = render_tokens(body);
    if stretch {
        if group {
            format!("\\left{left} {{{tex}}} \\right{right}")
        } else {
            format!("\\left{left} {tex} \\right{right}")
        }
    } else if command_needs_space(left, &tex) {
        format!("{left} {tex}{right}")
    } else {
        format!("{left}{tex}{right}")
    }
}

fn math_space(width: &str) -> String {
    let (name, sign) = width
        .strip_prefix("negative")
        .map_or((width, 1.0), |name| (name, -1.0));
    let mu = weavon_ast::match_name! { name,
        "veryverythinmathspace" => sign,
        "verythinmathspace" => sign * 2.0,
        "thinmathspace" => sign * 3.0,
        "mediummathspace" => sign * 4.0,
        "thickmathspace" => sign * 5.0,
        "verythickmathspace" => sign * 6.0,
        "veryverythickmathspace" => sign * 7.0,
        _ => numeric_math_space(width),
    };
    match mu {
        -3.5..=-2.5 => "\\!".to_owned(),
        2.5..=3.5 if mu > 2.5 => "\\,".to_owned(),
        3.5..=4.5 if mu > 3.5 => "\\ ".to_owned(),
        4.5..=5.5 if mu > 4.5 => "\\;".to_owned(),
        18.0 => "\\quad".to_owned(),
        36.0 => "\\qquad".to_owned(),
        _ if !mu.is_finite() || mu.abs() < 0.5 => String::new(),
        _ => format!("\\mspace{{{mu:.0}mu}}"),
    }
}

fn numeric_math_space(width: &str) -> f64 {
    let unit_start = width
        .find(|ch: char| !matches!(ch, '-' | '.' | '0'..='9'))
        .unwrap_or(width.len());
    let (number, unit) = width.split_at(unit_start);
    if !number
        .trim_start_matches('-')
        .starts_with(|ch: char| ch.is_ascii_digit())
    {
        return 0.0;
    }
    let mu_per_unit = weavon_ast::match_name! { unit,
        "mu" => 1.0,
        "em" => 18.0,
        "ex" => 7.2,
        "pt" => 1.8,
        "pc" => 21.6,
        "in" => 129.6,
        "cm" => 129.6 / 2.54,
        "mm" => 129.6 / 25.4,
        _ => return 0.0,
    };
    number.parse::<f64>().unwrap_or_default() * mu_per_unit
}

fn wrap_script_base(tokens: &[Tok], element: &XmlElement) -> String {
    let rendered = render_tokens(tokens);
    if tokens.len() == 1
        && !weavon_ast::is_name!(element.name.local.as_str(), "msup" | "msub" | "msubsup")
    {
        rendered
    } else {
        format!("{{{}}}", strip_outer_braces(rendered))
    }
}

fn render_tokens(tokens: &[Tok]) -> String {
    let mut out = String::new();
    for (i, tok) in tokens.iter().enumerate() {
        let prev = if i > 0 { tokens.get(i - 1) } else { None };
        let text = tok.text();
        if let Some(p) = prev {
            let need_space = match (p, tok) {
                (Tok::Bin(_) | Tok::Rel(_), _) => true,
                (_, Tok::Bin(_) | Tok::Rel(_)) => true,
                (Tok::Space(_), _) => !out.is_empty() && text.starts_with(char::is_alphanumeric),
                (_, _) if weavon_ast::is_name!(p.text(), "\\{" | "\\_" | "\\parallel") => true,
                (_, _) if text == "\\parallel" => true,
                _ => command_needs_space(p.text(), text),
            };
            if need_space && !out.ends_with(' ') {
                out.push(' ');
            }
        }
        out.push_str(text);
    }
    out
}

fn strip_outer_braces(mut s: String) -> String {
    while s.starts_with('{') && s.ends_with('}') && s.len() >= 2 {
        let mut depth = 0i32;
        let mut wraps_all = true;
        let mut chars = s.char_indices();
        while let Some((idx, ch)) = chars.next() {
            match ch {
                '\\' => {
                    chars.next();
                }
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 && idx + ch.len_utf8() < s.len() {
                        wraps_all = false;
                        break;
                    }
                }
                _ => {}
            }
        }
        if wraps_all && depth == 0 {
            s = s.at(1..s.len() - 1).to_owned();
        } else {
            break;
        }
    }
    s
}

fn command_needs_space(previous: &str, next: &str) -> bool {
    next.starts_with(char::is_alphanumeric)
        && previous.rsplit_once('\\').is_some_and(|(_, suffix)| {
            !suffix.is_empty() && suffix.chars().all(|ch| ch.is_ascii_alphabetic())
        })
}

fn mathvariant_cmd(variant: Option<&str>) -> Option<&'static str> {
    weavon_ast::match_name! { variant?,
        "bold" => Some("\\mathbf"),
        "bold-italic" => Some("\\mathbf"),
        "italic" => Some("\\mathit"),
        "double-struck" => Some("\\mathbb"),
        "fraktur" => Some("\\mathfrak"),
        "script" => Some("\\mathcal"),
        "sans-serif" => Some("\\mathsf"),
        "monospace" => Some("\\mathtt"),
        "normal" => None,
        _ => None,
    }
}

fn over_accent_cmd(s: &str) -> Option<&'static str> {
    weavon_ast::match_name! { s,
        "^" | "\u{0302}" | "\u{02C6}" => Some("\\hat"),
        "~" | "\u{0303}" | "\u{02DC}" => Some("\\tilde"),
        "\u{0304}" | "\u{203E}" => Some("\\bar"),
        "\u{00AF}" => Some("\\overline"),
        "\u{0307}" | "\u{02D9}" => Some("\\dot"),
        "\u{0308}" | "\u{00A8}" => Some("\\ddot"),
        "\u{030C}" | "\u{02C7}" => Some("\\check"),
        "\u{0301}" | "\u{00B4}" => Some("\\acute"),
        "\u{0300}" | "`" => Some("\\grave"),
        "\u{0306}" | "\u{02D8}" => Some("\\breve"),
        "\u{20D7}" => Some("\\vec"),
        "⏞" => Some("\\overbrace"),
        _ => None,
    }
}

/// Returns the TeX name of a fence character, for example `\langle` for `⟨`.
/// An empty fence gives `.`, and any other character gives itself.
pub fn tex_delim(d: &str) -> &str {
    weavon_ast::match_name! { d,
        "" => ".",
        "[" => "\\lbrack",
        "]" => "\\rbrack",
        "{" => "\\{",
        "}" => "\\}",
        "|" => "|",
        "‖" | "∥" => "\\|",
        "⟨" | "〈" => "\\langle",
        "⟩" | "〉" => "\\rangle",
        "⌊" => "\\lfloor",
        "⌋" => "\\rfloor",
        "⌈" => "\\lceil",
        "⌉" => "\\rceil",
        other => other,
    }
}

/// Returns `true` if `s` is the name of a TeX operator such as `sin` or `log`.
pub fn is_known_func(s: &str) -> bool {
    weavon_ast::is_name!(
        s,
        "arccos"
            | "arcsin"
            | "arctan"
            | "arg"
            | "cos"
            | "cosh"
            | "cot"
            | "coth"
            | "csc"
            | "deg"
            | "det"
            | "dim"
            | "exp"
            | "gcd"
            | "hom"
            | "inf"
            | "ker"
            | "lg"
            | "lim"
            | "liminf"
            | "limsup"
            | "ln"
            | "log"
            | "max"
            | "min"
            | "Pr"
            | "sec"
            | "sin"
            | "sinh"
            | "sup"
            | "tan"
            | "tanh"
    )
}

fn map_ident_str(s: &str) -> String {
    if s.chars().count() == 1
        && let Some(ch) = s.chars().next()
        && let Some(sym) = unicode_to_tex_symbol(ch)
    {
        return sym.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if let Some(sym) = unicode_to_tex_symbol(ch) {
            out.push_str(sym);
        } else {
            out.push(ch);
        }
    }
    out
}

fn plain_math_letter(ch: char) -> char {
    // The mathematical alphabets assign consecutive code points to Latin letters.
    const UPPER: &str = "𝐀𝐴𝑨𝒜𝓐𝔄𝔸𝕬𝖠𝗔𝘈𝘼𝙰";
    const LOWER: &str = "𝐚𝑎𝒂𝒶𝓪𝔞𝕒𝖆𝖺𝗮𝘢𝙖𝚊";
    const DIGITS: &str = "𝟎𝟘𝟢𝟬𝟶";
    for (starts, base, length) in [(UPPER, 'A', 26), (LOWER, 'a', 26), (DIGITS, '0', 10)] {
        for start in starts.chars() {
            if let Some(offset) = u32::from(ch)
                .checked_sub(u32::from(start))
                .filter(|offset| *offset < length)
                && let Some(letter) = char::from_u32(u32::from(base) + offset)
            {
                return letter;
            }
        }
    }
    match ch {
        'ℬ' => 'B',
        'ℂ' | 'ℭ' => 'C',
        'ℰ' => 'E',
        'ℱ' => 'F',
        'ℋ' | 'ℌ' | 'ℍ' => 'H',
        'ℐ' | 'ℑ' => 'I',
        'ℒ' => 'L',
        'ℳ' => 'M',
        'ℕ' => 'N',
        'ℙ' => 'P',
        'ℚ' => 'Q',
        'ℛ' | 'ℜ' | 'ℝ' => 'R',
        'ℤ' | 'ℨ' => 'Z',
        'ℯ' => 'e',
        'ℊ' => 'g',
        'ℎ' => 'h',
        'ℴ' => 'o',
        _ => ch,
    }
}

fn styled_unicode_ident(s: &str) -> Option<String> {
    let mut chars = s.chars();
    let ch = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    // Some capital script letters have code points outside the main alphabet.
    const SCRIPT_CAPITALS: &str = "𝒜ℬ𝒞𝒟ℰℱ𝒢ℋℐ𝒥𝒦ℒℳ𝒩𝒪𝒫𝒬ℛ𝒮𝒯𝒰𝒱𝒲𝒳𝒴𝒵";
    if let Some(index) = SCRIPT_CAPITALS.chars().position(|letter| letter == ch) {
        let letter = char::from(u8::try_from(index).ok()? + b'A');
        return Some(format!("\\mathcal{{{letter}}}"));
    }
    let (style, letter) = match ch {
        '𝔞'..='𝔷' => (
            "mathfrak",
            char::from_u32(u32::from(ch) - u32::from('𝔞') + u32::from('a'))?,
        ),
        'ⅅ' => ("mathbb", 'D'),
        'ⅆ' => ("mathbb", 'd'),
        'ⅇ' => ("mathbb", 'e'),
        'ⅈ' => ("mathbb", 'i'),
        'ⅉ' => ("mathbb", 'j'),
        _ => return None,
    };
    Some(format!("{{\\{style}{{{letter}}}}}"))
}

fn escape_tex_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\textbackslash{}"),
            '\u{a0}' => out.push('~'),
            '{' | '}' | '#' | '$' | '%' | '&' | '_' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

fn unicode_to_tex_symbol(ch: char) -> Option<&'static str> {
    let mut buf = [0u8; 4];
    let key = ch.encode_utf8(&mut buf);
    let mut parts = crate::cold_tables::get(crate::cold_tables::MATHML_TEX).split('\0');
    while let (Some(k), Some(v)) = (parts.next(), parts.next()) {
        if k == key {
            return Some(v);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mathml_string_accepts_local_names_and_optional_html_entities() {
        let limits = XmlLimits::default();
        for source in [
            "<math><msup><mi>x</mi><mn>2</mn></msup></math>",
            r#"<mml:math xmlns:mml="http://www.w3.org/1998/Math/MathML"><mml:msup><mml:mi>x</mml:mi><mml:mn>2</mml:mn></mml:msup></mml:math>"#,
        ] {
            assert_eq!(
                mathml_str_to_tex(source, &limits, false).as_deref(),
                Some("x^{2}")
            );
            assert_eq!(
                mathml_str_to_tex(
                    source,
                    &XmlLimits {
                        max_depth: 2,
                        ..limits
                    },
                    false
                ),
                None
            );
        }
        let source = "<math><mi>&alpha;</mi></math>";
        assert_eq!(
            mathml_str_to_tex(source, &limits, true).as_deref(),
            Some(r"\alpha")
        );
        assert_eq!(mathml_str_to_tex(source, &limits, false), None);
        assert_eq!(mathml_str_to_tex("<math><mi></math>", &limits, false), None);
    }
}

#[cfg(test)]
mod features_tests {
    use super::*;

    fn assert_tex(source: &str, expected: &str) {
        let limits = XmlLimits::default();
        let math = format!("<math>{source}</math>");
        assert_eq!(
            mathml_str_to_tex(&math, &limits, true).as_deref(),
            Some(expected)
        );
    }

    #[test]
    fn integral_with_thin_space() {
        assert_tex(
            r#"<msubsup><mo>∫</mo><mrow><mo>−</mo><mi>∞</mi></mrow><mi>∞</mi></msubsup>
               <msup><mi>e</mi><mrow><mo>−</mo><msup><mi>x</mi><mn>2</mn></msup></mrow></msup>
               <mspace width="thinmathspace"/><mi>d</mi><mi>x</mi><mo>=</mo>
               <msqrt><mi>π</mi></msqrt>"#,
            r"\int_{- \infty}^{\infty}e^{- x^{2}}\, dx = \sqrt{\pi}",
        );
    }

    #[test]
    fn sum_with_limits() {
        assert_tex(
            "<munderover><mo>∑</mo><mrow><mi>n</mi><mo>=</mo><mn>1</mn></mrow><mi>∞</mi></munderover>
             <mfrac><mn>1</mn><msup><mi>n</mi><mn>2</mn></msup></mfrac><mo>=</mo>
             <mfrac><msup><mi>π</mi><mn>2</mn></msup><mn>6</mn></mfrac>",
            r"\sum\limits_{n = 1}^{\infty}\frac{1}{n^{2}} = \frac{\pi^{2}}{6}",
        );
    }

    #[test]
    fn quadratic_formula_with_leading_minus() {
        assert_tex(
            "<mi>x</mi><mo>=</mo><mfrac>
               <mrow><mo>−</mo><mi>b</mi><mo>±</mo>
                 <msqrt><msup><mi>b</mi><mn>2</mn></msup><mo>−</mo><mn>4</mn><mi>a</mi><mi>c</mi></msqrt>
               </mrow>
               <mrow><mn>2</mn><mi>a</mi></mrow>
             </mfrac>",
            r"x = \frac{- b \pm \sqrt{b^{2} - 4ac}}{2a}",
        );
    }

    fn assert_basic_rows(number_attr: &str, ident_attr: &str, operator_attr: &str) {
        let source = format!(
            "<mrow><mn{number_attr}>2</mn><mo{operator_attr}> &#x2061;</mo><mi{ident_attr}>x</mi></mrow>
             <mrow><mo{operator_attr}>+</mo><mi{ident_attr}>y</mi><mo{operator_attr}>-</mo><mi{ident_attr}>z</mi></mrow>"
        );
        assert_tex(&source, "{2x}{+ y - z}");
    }

    #[test]
    fn groups_sibling_rows() {
        assert_basic_rows("", "", "");
    }

    #[test]
    fn groups_rows_with_operator_classes() {
        assert_basic_rows("", "", r#" class="test""#);
    }

    #[test]
    fn groups_rows_with_identifier_classes() {
        assert_basic_rows("", r#" class="test""#, "");
    }

    #[test]
    fn groups_rows_with_number_classes() {
        assert_basic_rows(r#" class="test""#, "", "");
    }

    #[test]
    fn complex_number_with_labeled_braces() {
        assert_tex(
            r#"<mrow><mi>c</mi><mo>=</mo><mover><mover><mrow>
                 <munder><munder>
                   <mrow><mspace width="1.1em"/><mi>a</mi><mspace width="1.1em"/></mrow>
                   <mo>⏟</mo>
                 </munder><mtext>real</mtext></munder>
                 <mo>+</mo>
                 <munder><munder>
                   <mrow><mspace width="1em"/><mi>b</mi><mo>&#x2062;</mo><mi>ⅈ</mi><mspace width="1em"/></mrow>
                   <mo>⏟</mo>
                 </munder><mtext>imaginary</mtext></munder>
               </mrow><mo>⏞</mo></mover><mtext>complex number</mtext></mover></mrow>"#,
            concat!(
                r"c = \overset{\text{complex number}}{\overbrace{",
                r"\underset{\text{real}}{\underbrace{\mspace{20mu} a\mspace{20mu}}}",
                r" + \underset{\text{imaginary}}{\underbrace{\quad b{\mathbb{i}}\quad}}}}",
            ),
        );
    }

    #[test]
    fn matrix_with_spans_and_named_operators() {
        let arrow = "<mtd><mo>⟶</mo></mtd>";
        let up = "<mtd><mo>↑</mo></mtd>";
        let operator = |name, argument| {
            format!("<mtd><mo>{name}</mo><mfenced><mi>{argument}</mi></mfenced></mtd>")
        };
        let source = format!(
            r#"<mtable>
             <mtr><mtd columnspan="2"/>{cov_l}{arrow}{non_k}{arrow}{cof_k}{arrow}{cof_l}{arrow}
               <mtd><msup><mn>2</mn><msub><mi>ℵ</mi><mn>0</mn></msub></msup></mtd>
             </mtr>
             <mtr><mtd columnspan="2"/><mtd rowspan="3"><mo>↑</mo></mtd><mtd/>{up}<mtd/>{up}
               <mtd/><mtd rowspan="3"><mo>↑</mo></mtd><mtd columnspan="2"/>
             </mtr>
             <mtr><mtd columnspan="4"/><mtd><mi>𝔟</mi></mtd>{arrow}<mtd><mi>𝔡</mi></mtd><mtd columnspan="5"/></mtr>
             <mtr><mtd columnspan="4"/>{up}<mtd/>{up}<mtd columnspan="5"/></mtr>
             <mtr><mtd><msub><mi>ℵ</mi><mn>1</mn></msub></mtd>
               {arrow}{add_l}{arrow}{add_k}{arrow}{cov_k}{arrow}{non_l}<mtd columnspan="2"/>
             </mtr>
             </mtable>"#,
            cov_l = operator("cov", "ℒ"),
            non_k = operator("non", "𝒦"),
            cof_k = operator("cof", "𝒦"),
            cof_l = operator("cof", "ℒ"),
            add_l = operator("add", "ℒ"),
            add_k = operator("add", "𝒦"),
            cov_k = operator("cov", "𝒦"),
            non_l = operator("non", "ℒ"),
        );
        assert_tex(
            &source,
            concat!(
                "\\begin{matrix}\n",
                r" & {\operatorname{cov}(\mathcal{L})} & \longrightarrow & {\operatorname{non}(\mathcal{K})}",
                r" & \longrightarrow & {\operatorname{cof}(\mathcal{K})} & \longrightarrow & {\operatorname{cof}(\mathcal{L})}",
                " & \\longrightarrow & 2^{\\aleph_{0}} \\\\\n",
                " & \\uparrow & & \\uparrow & & \\uparrow & & \\uparrow & & \\\\\n",
                " & {\\mathfrak{b}} & \\longrightarrow & {\\mathfrak{d}} & & & & & & \\\\\n",
                " & \\uparrow & & \\uparrow & & & & & & \\\\\n",
                r"\aleph_{1} & \longrightarrow & {\operatorname{add}(\mathcal{L})} & \longrightarrow & {\operatorname{add}(\mathcal{K})}",
                " & \\longrightarrow & {\\operatorname{cov}(\\mathcal{K})} & \\longrightarrow & {\\operatorname{non}(\\mathcal{L})} & \n",
                r"\end{matrix}",
            ),
        );
    }

    #[test]
    fn arabic_piecewise_function() {
        assert_tex(
            r#"<mrow>
             <mrow><mi>د</mi><mo>&#x2061;</mo><mrow><mo>(</mo><mi>س</mi><mo>)</mo></mrow></mrow>
             <mo>=</mo><mrow><mo>{</mo><mtable>
               <mtr>
                 <mtd><mrow><munderover><mo movablelimits="false">∑</mo>
                   <mrow><mi>ٮ</mi><mo>=</mo><mn>1</mn></mrow><mi>ص</mi></munderover>
                   <mo>&#x2061;</mo><msup><mi>س</mi><mi>ٮ</mi></msup></mrow></mtd>
                 <mtd><mrow><mtext>إذاكان </mtext><mi>س</mi><mo>&gt;</mo><mn>0</mn></mrow></mtd>
               </mtr>
               <mtr>
                 <mtd><mrow><msubsup><mo>∫</mo><mn>1</mn><mi>ص</mi></msubsup>
                   <mo>&#x2061;</mo><mrow><msup><mi>س</mi><mi>ٮ</mi></msup>
                     <mo>&#x2062;</mo><mi>ء</mi><mo>&#x2061;</mo><mi>س</mi></mrow></mrow></mtd>
                 <mtd><mrow><mtext>إذاكان </mtext><mi>س</mi><mo>∈</mo><mi>م</mi></mrow></mtd>
               </mtr>
               <mtr>
                 <mtd><mrow><mi>طا</mi><mo>&#x2061;</mo><mi>π</mi></mrow></mtd>
                 <mtd><mrow><mtext>غيرذلك </mtext><mrow>
                   <mo>(</mo><mtext>مع</mtext><mi>π</mi><mo>≃</mo><mn>3,141</mn><mo>)</mo>
                 </mrow></mrow></mtd>
               </mtr>
             </mtable></mrow></mrow>"#,
            concat!(
                "{د(س)} = \\left\\{ \\begin{matrix}\n",
                "{\\sum\\limits_{ٮ = 1}^{ص}س^{ٮ}} & {\\text{إذاكان}س > 0} \\\\\n",
                "{\\int_{1}^{ص}{س^{ٮ}ءس}} & {\\text{إذاكان}س \\in م} \\\\\n",
                "{{طا}\\pi} & {\\text{غيرذلك}\\left( \\text{مع}\\pi \\simeq 3,141 \\right)}\n",
                r"\end{matrix} \right.",
            ),
        );
    }

    #[test]
    fn reads_styled_letters_and_function_arguments() {
        assert_tex(
            r#"<mi mathvariant="bold-italic">𝒙</mi><mi mathvariant="script">ℒ</mi>
               <mi mathvariant="double-struck">ℝ</mi><mtext mathvariant="italic">𝑥</mtext>"#,
            r"\mathbf{x}\mathcal{L}\mathbb{R}\textit{𝑥}",
        );
        assert_tex(
            r#"<msub><mi mathvariant="normal">lim</mi><mrow><mi>x</mi><mo>→</mo><mn>0</mn></mrow></msub><mi>f</mi>"#,
            r"{\lim}_{x\rightarrow 0}f",
        );
    }

    #[test]
    fn reads_matrix_fences_and_nested_scripts() {
        assert_tex(
            r#"<mrow><mo stretchy="true">[</mo><mtable><mtr><mtd><mi>a</mi></mtd></mtr>
               <mtr><mtd><mi>b</mi></mtd></mtr></mtable><mo stretchy="true">]</mo></mrow>"#,
            "\\begin{bmatrix}\na \\\\\nb\n\\end{bmatrix}",
        );
        assert_tex(
            "<msup><msup><mi>x</mi><mi>y</mi></msup><mi>z</mi></msup>",
            "{x^{y}}^{z}",
        );
        assert_tex("<msup><mi>x</mi><mo>′</mo></msup>", "x'");
        assert_tex("<msup><mi>x</mi><mo>″</mo></msup>", "x^{''}");
    }

    #[test]
    fn long_division_requests_reader_fallback() {
        let math = r#"<math><mlongdiv longdivstyle="lefttop">
            <mn>3</mn><mn>435.3</mn><mn>1306</mn>
            <msgroup position="2" shift="-1">
              <msgroup><mn>12</mn><msline length="2"/></msgroup>
              <msgroup><mn>10</mn><mn>9</mn><msline length="2"/></msgroup>
              <msgroup><mn>16</mn><mn>15</mn><msline length="2"/><mn>1.0</mn></msgroup>
              <msgroup position="-1"><mn>9</mn><msline length="3"/><mn>1</mn></msgroup>
            </msgroup></mlongdiv></math>"#;
        assert_eq!(mathml_str_to_tex(math, &XmlLimits::default(), true), None);
    }
}
