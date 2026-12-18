//! TeX math conversion for the Weavon writers.
//!
//! A writer that cannot keep TeX math calls this crate. [`to_mathml`] gives
//! the MathML element that the HTML writer writes. [`to_inlines`] gives the
//! inline list that a writer with no math support writes. When the
//! conversion fails, the writer writes the TeX source and reports
//! the warning `LogMessage::CouldNotConvertTexMath(tex, detail)` of
//! `weavon-core` with [`MathError::detail`].
//!
//! The rules come from the output of <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->. See `tools/probe.py` and
//! `tests/oracle.tsv`.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::disallowed_methods))]

mod class;
mod eqn;
mod eqn_symbols;
mod macros;
mod omml;
mod parse;
mod render;
mod starmath;
mod starmath_symbols;
mod svg;
mod symbols;
mod tree;
mod typst;
mod typst_symbols;

pub use svg::{
    DisplayList, EstimatedMetrics, GlyphMetrics, MathFont, MathItem, MathMetrics, MathPathSeg,
};
use weavon_ast::slicing::SliceExt as _;

/// Public TeX math box-layout display list and pluggable glyph metrics API.
pub mod layout {
    pub use crate::layout_tex;
    pub use crate::svg::{
        DisplayList, EstimatedMetrics, GlyphMetrics, MathFont, MathItem, MathMetrics, MathPathSeg,
    };
}

use weavon_ast::{Inline, MathType, Text};

use parse::Target;

#[inline(never)]
pub(crate) fn text_new(s: &str) -> Text {
    Text::new(s)
}

/// The reason why a formula has no conversion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MathError {
    /// The formula is not valid TeX math.
    Parse {
        /// The character offset of the problem in the formula.
        column: usize,
        /// The description of the problem.
        message: String,
    },
    /// The renderer cannot represent the formula.
    Unsupported,
}

impl MathError {
    /// The detail of the warning for the formula `tex`: the text of
    /// `LogMessage::CouldNotConvertTexMath(tex, detail)` in `weavon-core`.
    /// It is empty when the formula parses. The caller writes the TeX source
    /// in place of the conversion. The logger adds the indent to this plain text.
    ///
    /// ```
    /// use weavon_ast::MathType;
    /// let err = weavon_math::to_inlines(MathType::InlineMath, r"\frac{a}{b}", 128).unwrap_err();
    /// assert_eq!(err.detail(r"\frac{a}{b}"), "");
    /// // The oracle adds the list of what it expects at the place.
    /// let err = weavon_math::to_mathml(MathType::InlineMath, "x^", 128).unwrap_err();
    /// assert!(err.detail("x^").starts_with("x^\n  ^\nunexpected eof\nexpecting \"%\""));
    /// ```
    pub fn detail(&self, tex: &str) -> String {
        match self {
            MathError::Unsupported => String::new(),
            MathError::Parse { column, message } => {
                let (line, place) = parsec_place(&macros::expand(tex), *column);
                // The oracle shows 40 characters of the line, with at most
                // 19 columns before the place of the problem.
                let start = place.saturating_sub(19);
                let text = tex.split('\n').nth(line).unwrap_or_default();
                let shown: String = text.chars().skip(start).take(40).collect();
                let caret = " ".repeat(place - start);
                // Remove the parser indent from continuation lines.
                let message = message.replace("\n  ", "\n");
                format!("{shown}\n{caret}^\n{message}")
            }
        }
    }
}

/// The line (from 0) and the column (from 0) that the oracle reports for the
/// character offset `offset` of `text`, the formula after macro expansion.
/// The oracle parses the formula with no white space and no comments at its
/// start, and a tab moves the column to the next multiple of 8. It shows the
/// line with this number of the original formula.
fn parsec_place(text: &[char], offset: usize) -> (usize, usize) {
    let mut lead = 0;
    while let Some(&c) = text.get(lead) {
        match c {
            ' ' | '\t' | '\n' | '\r' => lead += 1,
            '%' => {
                while text.get(lead).is_some_and(|c| *c != '\n') {
                    lead += 1;
                }
                lead += 1;
            }
            _ => break,
        }
    }
    let (mut line, mut place) = (0, 0);
    for &c in text.iter().skip(lead).take(offset.saturating_sub(lead)) {
        match c {
            '\n' => (line, place) = (line + 1, 0),
            '\t' => place += 8 - place % 8,
            _ => place += 1,
        }
    }
    (line, place)
}

fn parse(tex: &str, max_depth: usize, target: Target) -> Result<Vec<tree::Exp>, MathError> {
    parse::parse(tex, max_depth, target).map_err(|f| {
        let (column, message) = f.into_parts();
        MathError::Parse { column, message }
    })
}

/// Converts a formula to the MathML element that the HTML writer of Pandoc
/// writes: `<math>` with `<semantics>` and the TeX source as annotation.
/// `max_depth` is the nesting limit, normally `context.limits.max_nesting_depth`.
///
/// ```
/// use weavon_ast::MathType;
/// let mathml = weavon_math::to_mathml(MathType::InlineMath, "x^2", 128).unwrap();
/// assert_eq!(
///     mathml,
///     "<math display=\"inline\" xmlns=\"http://www.w3.org/1998/Math/MathML\"><semantics>\
///      <msup><mi>x</mi><mn>2</mn></msup>\
///      <annotation encoding=\"application/x-tex\">x^2</annotation></semantics></math>"
/// );
/// ```
pub fn to_mathml(kind: MathType, tex: &str, max_depth: usize) -> Result<String, MathError> {
    to_mathml_flavor(kind, tex, max_depth, MathMlFlavor::Html)
}

/// Appends the HTML MathML element for `tex` directly into `out`, reusing its
/// allocation across formulas.
pub fn to_mathml_into(
    kind: MathType,
    tex: &str,
    max_depth: usize,
    out: &mut String,
) -> Result<(), MathError> {
    to_mathml_flavor_into(kind, tex, max_depth, MathMlFlavor::Html, out)
}

/// Selects the MathML markup for a document format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum MathMlFlavor {
    /// HTML MathML with a TeX annotation.
    Html,
    /// OpenDocument MathML with a StarMath annotation.
    Odt,
    /// DocBook MathML with prefixed elements and attributes.
    DocBook,
    /// JATS MathML with prefixed elements and a namespace declaration.
    Jats,
}

/// Converts TeX to the selected MathML dialect within the nesting limit.
pub fn to_mathml_flavor(
    kind: MathType,
    tex: &str,
    max_depth: usize,
    flavor: MathMlFlavor,
) -> Result<String, MathError> {
    let mut out = String::new();
    to_mathml_flavor_into(kind, tex, max_depth, flavor, &mut out)?;
    Ok(out)
}

/// Appends the selected MathML dialect for `tex` directly into `out`.
pub fn to_mathml_flavor_into(
    kind: MathType,
    tex: &str,
    max_depth: usize,
    flavor: MathMlFlavor,
    out: &mut String,
) -> Result<(), MathError> {
    if flavor == MathMlFlavor::Html
        && try_simple_html_mathml(kind == MathType::DisplayMath, tex, out)
    {
        return Ok(());
    }
    let items = parse_within(tex, max_depth)?;
    render::mathml_into(&items, kind == MathType::DisplayMath, tex, flavor, out);
    Ok(())
}

/// Zero-allocation fast path for simple HTML MathML formulas containing only
/// ASCII letters, integer digits, spaces, and `=`.
fn try_simple_html_mathml(display: bool, tex: &str, out: &mut String) -> bool {
    let bytes = tex.as_bytes();
    let mut tokens = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_alphabetic() || b == b'=' {
            tokens += 1;
            i += 1;
        } else if b.is_ascii_digit() {
            tokens += 1;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
        } else if b == b' ' {
            i += 1;
        } else {
            return false;
        }
    }
    out.reserve(170 + tex.len().saturating_mul(6));
    out.push_str(if display {
        "<math display=\"block\" xmlns=\"http://www.w3.org/1998/Math/MathML\"><semantics>"
    } else {
        "<math display=\"inline\" xmlns=\"http://www.w3.org/1998/Math/MathML\"><semantics>"
    });
    let wrap_mrow = tokens != 1;
    if wrap_mrow {
        out.push_str("<mrow>");
    }
    let mut j = 0;
    while j < bytes.len() {
        let b = bytes[j];
        if b.is_ascii_alphabetic() {
            out.push_str("<mi>");
            out.push(char::from(b));
            out.push_str("</mi>");
            j += 1;
        } else if b == b'=' {
            out.push_str("<mo>=</mo>");
            j += 1;
        } else if b.is_ascii_digit() {
            let start = j;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            out.push_str("<mn>");
            out.push_str(tex.at(start..j));
            out.push_str("</mn>");
        } else {
            j += 1;
        }
    }
    if wrap_mrow {
        out.push_str("</mrow>");
    }
    out.push_str("<annotation encoding=\"application/x-tex\">");
    out.push_str(tex);
    out.push_str("</annotation></semantics></math>");
    true
}

/// Converts a formula to the inline list that Pandoc writes for a format with
/// no math support. The kind does not change the list. `max_depth` is the
/// nesting limit.
///
/// ```
/// use weavon_ast::{Inline, MathType};
/// let inlines = weavon_math::to_inlines(MathType::InlineMath, "x^2", 128).unwrap();
/// assert_eq!(
///     inlines,
///     vec![
///         Inline::Emph(vec![Inline::Str("x".into())]),
///         Inline::Superscript(vec![Inline::Str("2".into())]),
///     ]
/// );
/// ```
pub fn to_inlines(_kind: MathType, tex: &str, max_depth: usize) -> Result<Vec<Inline>, MathError> {
    render_within(tex, max_depth, |items| {
        render::inlines(items).map_err(|render::Unsupported| MathError::Unsupported)
    })
}

// The shared parser and the renderers use the call stack of the caller.
// They stop at 512 levels: 256 nested groups, as each group counts two
// levels. <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> converts 200 nested groups. `math_torture` checks that
// the deepest formula of each form within this limit fits in a 2 MiB thread
// stack in a debug build, for each renderer.
const WRITER_DEPTH_LIMIT: usize = 512;

/// The native SVG renderer uses more stack for each level.
const SVG_DEPTH_LIMIT: usize = 256;

/// Parses `tex` within the smaller of `max_depth` and
/// [`WRITER_DEPTH_LIMIT`]. A deeper formula gives the depth error.
fn parse_within(tex: &str, max_depth: usize) -> Result<Vec<tree::Exp>, MathError> {
    parse(tex, max_depth.min(WRITER_DEPTH_LIMIT), Target::Writers)
}

/// Parses `tex` within the writer limit and renders the tree.
fn render_within<T>(
    tex: &str,
    max_depth: usize,
    render: impl FnOnce(&[tree::Exp]) -> Result<T, MathError>,
) -> Result<T, MathError> {
    render(&parse_within(tex, max_depth)?)
}

/// Converts TeX to a Typst math body without dollar signs.
/// Nesting deeper than `max_depth` is a failure.
pub fn to_typst(kind: MathType, tex: &str, max_depth: usize) -> Result<String, MathError> {
    let display = kind == MathType::DisplayMath;
    render_within(tex, max_depth, move |items| {
        typst::render(items, display).map_err(|render::Unsupported| MathError::Unsupported)
    })
}

/// Converts TeX to an Office Math Markup Language `<m:oMath>` element.
/// The caller adds `<m:oMathPara>` for display math.
/// Nesting deeper than `max_depth` is a failure.
pub fn to_omml(kind: MathType, tex: &str, max_depth: usize) -> Result<String, MathError> {
    let display = kind == MathType::DisplayMath;
    render_within(tex, max_depth, move |items| {
        omml::render(items, display).map_err(|render::Unsupported| MathError::Unsupported)
    })
}

/// Converts TeX to an eqn body without delimiters.
/// Nesting deeper than `max_depth` is a failure.
pub fn to_eqn(kind: MathType, tex: &str, max_depth: usize) -> Result<String, MathError> {
    let display = kind == MathType::DisplayMath;
    render_within(tex, max_depth, move |items| {
        eqn::render(items, display).map_err(|render::Unsupported| MathError::Unsupported)
    })
}

/// Converts TeX to a StarMath body. Nesting deeper than `max_depth` is a
/// failure.
pub fn to_starmath(kind: MathType, tex: &str, max_depth: usize) -> Result<String, MathError> {
    let display = kind == MathType::DisplayMath;
    render_within(tex, max_depth, move |items| {
        starmath::render(items, display).map_err(|render::Unsupported| MathError::Unsupported)
    })
}

/// Converts TeX math to a self-contained inline `<svg>` element for
/// convert-time HTML math rendering without client-side MathJax or JavaScript
/// (ADR 31).
///
/// The parser uses the smaller of `max_depth` and `256`. The parse and its
/// diagnostics are the same as for the other renderers. The element
/// inherits the text colour (`currentColor`), carries the TeX source as its
/// accessible name, and aligns its baseline with the surrounding text. A
/// formula with more than 16,384 drawing primitives, or with SVG text larger
/// than 512 KiB, gives [`MathError::Unsupported`].
///
/// ```
/// use weavon_ast::MathType;
/// let svg = weavon_math::to_svg(MathType::InlineMath, r"\frac{a}{b}", 128).unwrap();
/// assert!(svg.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\" class=\"math inline\""));
/// assert!(svg.contains("<title>\\frac{a}{b}</title>"));
/// assert!(svg.ends_with("</svg>"));
/// ```
pub fn to_svg(kind: MathType, tex: &str, max_depth: usize) -> Result<String, MathError> {
    let limit = max_depth.min(SVG_DEPTH_LIMIT);
    let items = parse(tex, limit, Target::Layout)?;
    // A tree that the parser accepts is never deeper than its limit, so the
    // layout limit only guards the stack.
    svg::render(&items, kind == MathType::DisplayMath, tex, limit)
        .map_err(|render::Unsupported| MathError::Unsupported)
}

/// Parses TeX math and lays it out into a flat positioned [`DisplayList`] in
/// em units with the formula baseline at `y = 0` and Y growing downward.
///
/// The parser uses the smaller of `max_depth` and `256`. Callers can supply
/// [`EstimatedMetrics`] for standalone heuristic layout or a custom
/// [`MathMetrics`] backed by real TrueType/OpenType glyph measurements.
///
/// ```
/// let list = weavon_math::layout_tex(
///     r"\frac{a}{b}",
///     true,
///     128,
///     &weavon_math::EstimatedMetrics,
/// ).unwrap();
/// assert!(list.width > 0.0 && list.ascent > 0.0 && list.descent > 0.0);
/// assert!(list.items.iter().any(|item| matches!(item, weavon_math::MathItem::Rule { .. })));
/// ```
pub fn layout_tex(
    tex: &str,
    display: bool,
    max_depth: usize,
    metrics: &dyn MathMetrics,
) -> Result<DisplayList, MathError> {
    let limit = max_depth.min(SVG_DEPTH_LIMIT);
    let items = parse(tex, limit, Target::Layout)?;
    svg::layout_items(&items, display, limit, metrics)
        .map_err(|render::Unsupported| MathError::Unsupported)
}

#[cfg(test)]
mod script_and_symbol_tests;

#[cfg(test)]
mod tests {
    use super::*;

    const DEFAULT_DEPTH: usize = 128;

    // The fingerprint of the `[(&str, Class, &str, &str)]` table before it was
    // packed: FNV-1a 64 over each field of each row, with 0xFF after each
    // field. A new `tools/probe.py table` run with new oracle results changes it.
    #[test]
    fn each_symbol_is_the_one_of_the_unpacked_table() {
        let mut value: u64 = 0xcbf2_9ce4_8422_2325;
        let mut previous = "";
        for (name, class, mathml, inline) in symbols::symbols() {
            assert!(previous < name, "{name}");
            previous = name;
            let label = format!("Class::{class:?}");
            for field in [name, label.as_str(), mathml, inline] {
                for byte in field.bytes().chain([0xFF]) {
                    value = (value ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
                }
            }
            assert_eq!(symbols::symbol(name), Some((class, mathml)));
            assert_eq!(symbols::symbol(&format!("{name}\0")), None);
        }
        assert_eq!(value, 0xce2b_77f7_a655_ff16);
        assert_eq!(symbols::symbols().count(), 596);
        assert_eq!(symbols::symbol(""), None);
    }

    /// Nested inputs: the text before the core, the core, the text after it.
    pub(crate) const NESTINGS: &[(&str, &str, &str)] = &[
        ("{", "x", "}"),
        ("\\frac{", "x", "}{y}"),
        ("\\sqrt{", "x", "}"),
        ("\\sqrt[", "x", "]{y}"),
        ("x^{", "x", "}"),
        ("x_{", "x", "}"),
        ("\\left(", "x", "\\right)"),
        ("\\hat{", "x", "}"),
        ("\\mathrm{", "x", "}"),
        ("\\mathbf{", "x", "}"),
        ("\\binom{", "x", "}{y}"),
        ("{x \\over ", "x", "}"),
        ("^", "x", ""),
        ("_", "x", ""),
        ("\\text{$", "x", "$}"),
        ("\\begin{matrix}", "x", "\\end{matrix}"),
        ("\\begin{cases}a&", "x", "\\end{cases}"),
        ("\\boxed{", "x", "}"),
        ("\\overset{a}{", "x", "}"),
        ("\\phantom{", "x", "}"),
        ("\\dfrac{", "x", "}{y}"),
        ("{\\displaystyle ", "x", "}"),
        ("\\substack{", "x", "}"),
    ];

    fn nested(open: &str, core: &str, close: &str, levels: usize) -> String {
        let mut s = open.repeat(levels);
        s.push_str(core);
        s.push_str(&close.repeat(levels));
        s
    }

    fn on_small_stack(f: impl FnOnce() + Send + 'static) {
        let handle = std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(f);
        assert!(
            handle.is_ok_and(|h| h.join().is_ok()),
            "the conversion overflowed the stack"
        );
    }

    #[test]
    fn mathml_flavors_match_pandoc_markup() -> Result<(), MathError> {
        use MathMlFlavor::{DocBook, Html, Jats};
        use MathType::{DisplayMath, InlineMath};

        let html = to_mathml_flavor(InlineMath, "x^2", DEFAULT_DEPTH, Html)?;
        assert_eq!(html, to_mathml(InlineMath, "x^2", DEFAULT_DEPTH)?);
        assert_eq!(
            html,
            concat!(
                r#"<math display="inline" xmlns="http://www.w3.org/1998/Math/MathML"><semantics>"#,
                r#"<msup><mi>x</mi><mn>2</mn></msup>"#,
                r#"<annotation encoding="application/x-tex">x^2</annotation></semantics></math>"#,
            )
        );
        assert_eq!(
            to_mathml_flavor(InlineMath, "x^2", DEFAULT_DEPTH, DocBook)?,
            "<mml:math><mml:msup><mml:mi>x</mml:mi><mml:mn>2</mml:mn></mml:msup></mml:math>"
        );
        assert_eq!(
            to_mathml_flavor(InlineMath, "x^2", DEFAULT_DEPTH, Jats)?,
            concat!(
                r#"<mml:math display="inline" xmlns:mml="http://www.w3.org/1998/Math/MathML">"#,
                "<mml:msup><mml:mi>x</mml:mi><mml:mn>2</mml:mn></mml:msup></mml:math>",
            )
        );
        let boxed = r"\boxed{x}";
        assert_eq!(
            to_mathml_flavor(DisplayMath, boxed, DEFAULT_DEPTH, DocBook)?,
            r#"<mml:math><mml:menclose mml:notation="box"><mml:mi>x</mml:mi></mml:menclose></mml:math>"#
        );
        assert_eq!(
            to_mathml_flavor(DisplayMath, boxed, DEFAULT_DEPTH, Jats)?,
            concat!(
                r#"<mml:math display="block" xmlns:mml="http://www.w3.org/1998/Math/MathML">"#,
                r#"<mml:menclose notation="box"><mml:mi>x</mml:mi></mml:menclose></mml:math>"#,
            )
        );
        Ok(())
    }

    #[test]
    fn deep_nesting_gives_the_depth_error() {
        on_small_stack(|| {
            for &(open, core, close) in NESTINGS {
                for levels in [10_000, 100_000] {
                    let tex = nested(open, core, close, levels);
                    for kind in [MathType::InlineMath, MathType::DisplayMath] {
                        let err = to_mathml(kind, &tex, DEFAULT_DEPTH);
                        assert!(
                            matches!(&err, Err(MathError::Parse { message, .. }) if message.contains("depth")),
                            "{open} at {levels} levels: {err:?}"
                        );
                        assert!(to_inlines(kind, &tex, DEFAULT_DEPTH).is_err());
                    }
                }
            }
        });
    }

    #[test]
    fn deep_braces_in_text_give_the_depth_error() {
        on_small_stack(|| {
            for levels in [10_000, 100_000] {
                let tex = format!("\\text{{{}}}", nested("{", "x", "}", levels));
                let err = to_mathml(MathType::InlineMath, &tex, DEFAULT_DEPTH);
                assert!(
                    matches!(&err, Err(MathError::Parse { message, .. }) if message.contains("depth")),
                    "{levels} levels: {err:?}"
                );
            }
            let tex = format!("\\text{{{}}}", nested("{", "x", "}", 100));
            assert!(to_mathml(MathType::InlineMath, &tex, DEFAULT_DEPTH).is_ok());
        });
    }

    /// A command as the argument of a command, with no braces, is an error
    /// of the oracle. The parser must find it with no deep recursion.
    #[test]
    fn a_chain_of_commands_gives_an_error() {
        on_small_stack(|| {
            for command in [
                "\\hat ",
                "\\sqrt ",
                "\\mathbf ",
                "\\frac ",
                "\\bmod ",
                "\\mathop ",
            ] {
                for levels in [2, 10_000, 100_000] {
                    let tex = nested(command, "x", " y", levels);
                    assert!(
                        to_mathml(MathType::InlineMath, &tex, DEFAULT_DEPTH).is_err(),
                        "{command} at {levels} levels"
                    );
                    assert!(to_inlines(MathType::InlineMath, &tex, DEFAULT_DEPTH).is_err());
                }
            }
        });
    }

    #[test]
    fn the_default_limit_is_safe() {
        on_small_stack(|| {
            for &(open, core, close) in NESTINGS {
                let mut converted = 0;
                for levels in 1..=DEFAULT_DEPTH {
                    let tex = nested(open, core, close, levels);
                    match to_mathml(MathType::DisplayMath, &tex, DEFAULT_DEPTH) {
                        Ok(_) => converted = levels,
                        Err(err) => {
                            let depth = matches!(&err, MathError::Parse { message, .. } if message.contains("depth"));
                            assert!(depth, "{open}: {err:?}");
                            break;
                        }
                    }
                    let _ = to_inlines(MathType::InlineMath, &tex, DEFAULT_DEPTH);
                }
                assert!(converted >= 16, "{open}: only {converted} levels convert");
            }
        });
    }

    /// The number of nested levels that the default limit permits, as row
    /// I-MATH-03 of `docs/ISSUES.md` gives it.
    #[test]
    fn the_default_limit_permits_21_commands_and_63_groups() {
        for (open, close, deepest) in [
            ("\\sqrt{", "}", 21),
            ("\\frac{", "}{y}", 21),
            ("{", "}", 63),
        ] {
            for (levels, ok) in [(deepest, true), (deepest + 1, false)] {
                let tex = nested(open, "x", close, levels);
                let result = to_mathml(MathType::InlineMath, &tex, DEFAULT_DEPTH);
                assert_eq!(result.is_ok(), ok, "{open} at {levels} levels");
            }
        }
    }

    /// Flat inputs: the text before the repeated piece, the piece, the text
    /// after it. The list holds each construct and each path that session 3
    /// changed.
    const FLAT: &[(&str, &str, &str)] = &[
        ("", "x+", ""),
        ("", "\\alpha ", ""),
        ("", "{x}", ""),
        ("", "x^2", ""),
        ("x", "^x", ""),
        ("x", "_x", ""),
        ("", "x'", ""),
        ("", "\\frac{a}{b}", ""),
        ("", "\\dfrac{a}{b}", ""),
        ("", "\\left(x\\middle|y\\right)", ""),
        ("", "\\text{a b}", ""),
        ("", "\\text{a $x$}", ""),
        ("", "\\textbf{a b}", ""),
        ("", "a,", ""),
        ("", "\\hat{x}", ""),
        ("", "\\sin ", ""),
        ("", "\\leq ", ""),
        ("", "\\leftrightarrow ", ""),
        ("", "12.5", ""),
        ("", "\\,", ""),
        ("", "\\operatorname{f}", ""),
        ("", "\\operatorname*{ab}_x", ""),
        ("", "\\mathop{ab}", ""),
        ("", "\\mathbf{x}", ""),
        ("", "\\mathbb{R}", ""),
        ("", "\\begin{pmatrix}a&b\\\\c&d\\end{pmatrix}", ""),
        ("\\begin{matrix}", "a&b\\\\", "\\end{matrix}"),
        ("\\begin{aligned}", "a&", "\\end{aligned}"),
        ("\\begin{array}{rl}", "a&b\\\\", "\\end{array}"),
        ("\\substack{", "a\\\\", "}"),
        ("", "\\big(", ""),
        ("", "\\overset{a}{=}", ""),
        ("", "\\not=", ""),
        ("", "\\color{red}{x}", ""),
        ("", "\\boxed{x}", ""),
        ("", "\\lVert x\\rVert ", ""),
        ("", "\\lVert ", ""),
        ("", "\\tag{1}", ""),
        ("", "% c\n", ""),
        ("", "\u{e9}", ""),
        ("", "\u{2264}", ""),
        ("\\newcommand{\\f}[1]{#1^2}", "\\f{x}", ""),
        ("\\newcommand{\\f}{\\g}\\newcommand{\\g}{x}", "\\f ", ""),
        ("", "\\newcommand{\\f}{x}", "\\f"),
        ("\\newcommand{\\f}[1]{#1}", "\\f{", ""),
        ("\\newcommand{\\f}[2][z]{#1#2}", "\\f[", ""),
        ("\\newcommand{\\f}[2]{#1#2}", "{\\f{a}", "}"),
        ("", "\\foo", ""),
        ("", "\\bmod x", ""),
        ("", "\\displaystyle x", ""),
        ("", "{\\displaystyle 12}", ""),
        ("", "\\text{a \t\n b}", ""),
        ("", "\\text{a\n\nb}", ""),
        ("", "\\lVert%x\n", ""),
        ("", "\\lVert x%\\rVert\n\\rVert ", ""),
        ("", "\\sum_{\\infty}", ""),
        ("", "\\overset{\\to}{x}", ""),
        ("", "\\mathbf{\\big(}", ""),
        ("", "a + \\,", ""),
        ("", "(, b)", ""),
        ("", "x_a_b^2", ""),
        ("\\substack{", "ab\\\\", "}"),
        ("", "\\color{red}.5", ""),
        ("", "\\sum_i + b", ""),
        ("", "\\hat{\\not x}", ""),
        ("\\newcommand{\\f}[1][x]{#1}", "\\f [y]", ""),
        ("\\newcommand{\\f}[1][x]{#1}", "\\f%c\n[y]", ""),
        ("\\newcommand{\\f}[1][x]{#1}", "\\f%c[y]", ""),
        ("\\newcommand{\\f}[1][x]{#1}", "\\f[{]}]", ""),
        ("\\newcommand{\\f}[1][x]{#1}", "\\f[{", ""),
        ("", "a,\\,", ""),
        ("", "(,;x", ""),
        ("", "=,", ""),
        ("", "x^a'_b", ""),
        ("", "x^a'", ""),
        ("", "\\operatorname{{aa}b}", ""),
        ("\\operatorname{", "{a}b", "}"),
        ("\\operatorname{", "{", "}"),
        ("", "\\text{a { b}}", ""),
        ("", "\\text{ }", ""),
        ("\\text{", "{ }", "}"),
        ("", "\\left(\\text{ }\\right)", ""),
        ("\\begin{matrix}", "a\\\\%c\n[2pt]", "\\end{matrix}"),
        ("\\begin{matrix}", "a\\\\ [", "\\end{matrix}"),
        ("\\begin{array}{c}", "a\\\\ [2pt]", "\\end{array}"),
        ("\\begin{cases}", "a\\\\b&c\\\\", "\\end{cases}"),
        ("", "\\left(\\displaystyle x\\right)", ""),
        ("", "\\not\\Pi", ""),
        ("", "\\text{$x$}", ""),
        ("", "\u{b}\u{85}\u{200b}", ""),
        ("\\newcommand\\f[1]{#1}", "\\f%", "\n"),
        ("\\newcommand\\f[1]{#1}", "\\f%", "\nx"),
        ("\\newcommand\\f{%{\n}", "{%}\n", "x"),
        ("", "\\text{\\% }", ""),
        ("\\text{", "\\{ ", "}"),
        ("", "a\\mathrel{\\text{ and }}", ""),
        ("", "\\mathbin{\\textbf{ a }}", ""),
        ("", "\\mathop{ab}_n", ""),
        ("", "\\mathop{\\text{ a }}^n", ""),
        ("", "\\operatorname*{{a}b}_n", ""),
        ("\\substack{", "a\\\\ [2pt]", "}"),
        ("", "\\text{$\\tag{1}x$}", ""),
        ("\\newcommand\\f[1][{]}]{#1}", "\\f", ""),
        ("", "\u{378}\u{e0100}", ""),
    ];

    /// The step count (characters that the parser and the macro reader
    /// read) of each flat input at two sizes: a linear cost gives the size
    /// factor 4, a quadratic cost gives 16.
    fn linear_steps(base: usize) {
        let steps = |tex: &str| {
            parse::PEEKS.with(|peeks| peeks.set(0));
            let _ = to_mathml(MathType::InlineMath, tex, DEFAULT_DEPTH);
            let _ = to_inlines(MathType::InlineMath, tex, DEFAULT_DEPTH);
            parse::PEEKS.with(std::cell::Cell::get)
        };
        for &(before, piece, after) in FLAT {
            let small = steps(&format!("{before}{}{after}", piece.repeat(base)));
            let large = steps(&format!("{before}{}{after}", piece.repeat(4 * base)));
            eprintln!(
                "{piece:?}: {small} steps for {base}, {large} for {}",
                4 * base
            );
            assert!(
                large <= 5 * small.max(1),
                "{piece:?}: {small} and {large} steps"
            );
        }
    }

    #[test]
    fn a_flat_formula_takes_a_linear_number_of_steps() {
        linear_steps(1_000);
    }

    /// The measure of rule 21c: 12,500 and 50,000 repetitions.
    #[test]
    #[ignore = "slow in a debug build"]
    fn a_flat_formula_takes_a_linear_number_of_steps_at_50000() {
        linear_steps(12_500);
    }

    /// The limits of the macro expansion are limits of the crate: the
    /// oracle has none. At a limit the crate reads the text with no
    /// expansion, as the oracle does for a macro that uses itself.
    #[test]
    fn a_macro_expansion_stops_at_its_limits() {
        let mut tex = String::new();
        for i in 0..25u8 {
            let (name, next) = (char::from(b'a' + i), char::from(b'b' + i));
            tex.push_str(&format!("\\newcommand{{\\{name}}}{{\\{next}\\{next}}}"));
        }
        tex.push_str("\\newcommand{\\z}{x}\\a");
        let start = std::time::Instant::now();
        let err = to_mathml(MathType::InlineMath, &tex, DEFAULT_DEPTH).unwrap_err();
        assert!(
            matches!(&err, MathError::Parse { column: 2, message } if message.starts_with("unexpected control sequence \\a")),
            "{err:?}"
        );
        if std::env::var_os("WEAVON_TIMING").is_some() {
            assert!(start.elapsed().as_secs() < 20);
        }
        let small = "\\newcommand{\\a}{\\b\\b}\\newcommand{\\b}{x}\\a";
        assert!(to_mathml(MathType::InlineMath, small, DEFAULT_DEPTH).is_ok());
    }

    fn diagnostic(tex: &str) -> String {
        to_mathml(MathType::InlineMath, tex, DEFAULT_DEPTH)
            .unwrap_err()
            .detail(tex)
    }

    #[test]
    fn a_style_command_is_not_a_script_argument() {
        assert_eq!(
            diagnostic(r"x^\displaystyle 2"),
            "x^\\displaystyle 2\n                ^\nunexpected control sequence \\displaystyle\n\
             expecting \"%\", \"\\\\label\", \"\\\\tag\", \"\\\\nonumber\", whitespace or \"\\\\allowbreak\""
        );
    }

    #[test]
    fn the_script_argument_error_lists_the_oracle_tokens() {
        let detail = diagnostic("x^");
        assert!(
            detail.contains(
                r#"whitespace, "\\allowbreak", "\\operatorname", "{", letter, digit, "!", "'","#
            ),
            "{detail}"
        );
        assert!(detail.ends_with(r#""\\{", "\\}", "\\~""#), "{detail}");
    }

    #[test]
    fn a_matrix_cell_can_end_with_cr() {
        let detail = diagnostic(r"\begin{matrix}a");
        assert!(
            detail.contains(r#"expecting "\\", "\\end", "\\\\", "\\cr", "{","#),
            "{detail}"
        );
        assert!(
            to_mathml(
                MathType::InlineMath,
                r"\begin{matrix}a\cr b\end{matrix}",
                DEFAULT_DEPTH
            )
            .is_ok()
        );
    }

    #[test]
    fn unclosed_group_with_space_has_the_oracle_diagnostic() {
        let tex = " \\sqrt{ ";
        let error = to_inlines(MathType::DisplayMath, tex, DEFAULT_DEPTH).unwrap_err();
        let detail = error.detail(tex);
        assert!(detail.starts_with(" \\sqrt{ \n       ^\nunexpected eof\nexpecting space, "));
        assert!(detail.ends_with(r#", white space or "}""#));

        let tex = r"\sqrt{";
        let error = to_inlines(MathType::DisplayMath, tex, DEFAULT_DEPTH).unwrap_err();
        assert!(error.detail(tex).contains("\nexpecting white space, "));
    }

    #[test]
    fn escaped_line_feed_is_a_control_space_in_an_array() {
        let array = |end| format!(r"\begin{{array}}{{c}}a{end}b\end{{array}}");
        let tex = array(concat!(r"\\\", "\n"));
        let mathml = to_mathml(MathType::DisplayMath, &tex, DEFAULT_DEPTH).unwrap();
        assert!(mathml.contains("<mspace width=\"0.222em\"></mspace><mi>b</mi>"));
        assert!(mathml.contains(&format!(">{tex}</annotation>")));

        let cr_tex = array("\\cr\n");
        let cr_mathml = to_mathml(MathType::DisplayMath, &cr_tex, DEFAULT_DEPTH).unwrap();
        assert!(cr_mathml.contains("<mtable>"));
        assert!(cr_mathml.contains("<mi>a</mi>"));
        assert!(cr_mathml.contains("<mi>b</mi>"));

        let tab_tex = array(concat!(r"\\\", "\t"));
        let error = to_mathml(MathType::DisplayMath, &tab_tex, DEFAULT_DEPTH).unwrap_err();
        assert!(
            error
                .detail(&tab_tex)
                .contains("unexpected control sequence \\\t")
        );
    }

    #[test]
    fn the_detail_shows_the_place_of_a_parse_error() {
        assert_eq!(MathError::Unsupported.detail("x"), "");
        let parse = MathError::Parse {
            column: 2,
            message: "unexpected eof".into(),
        };
        assert_eq!(parse.detail("x^"), "x^\n  ^\nunexpected eof");
        // The oracle shows 40 characters, with 19 before the problem.
        let long: String = ('a'..='z').chain('a'..='z').chain('a'..='z').collect();
        let far = MathError::Parse {
            column: 30,
            message: "m".into(),
        };
        let shown: String = long.chars().skip(11).take(40).collect();
        assert_eq!(
            far.detail(&long),
            format!("{shown}\n{}^\nm", " ".repeat(19))
        );
    }

    /// The oracle shows the line of the problem. It counts the columns
    /// after the white space at the start of the formula, with a tab to the
    /// next multiple of 8.
    #[test]
    fn the_detail_shows_the_line_and_the_column_of_the_oracle() {
        let at = |column: usize, tex: &str| {
            MathError::Parse {
                column,
                message: "m".into(),
            }
            .detail(tex)
        };
        assert_eq!(
            at(6, "\ta\t\tx^"),
            format!("\ta\t\tx^\n{}^\nm", " ".repeat(18))
        );
        assert_eq!(at(7, "{x\n\ta\t\t"), format!("\n{}^\nm", " ".repeat(19)));
        assert_eq!(at(3, "\nx^"), "\n  ^\nm");
        assert_eq!(at(10, "  \n  \\foo\nz"), "  \\foo\n^\nm");
        assert_eq!(
            at(12, "\ta\t\t\\frac{a}"),
            format!("frac{{a}}\n{}^\nm", " ".repeat(19))
        );
    }

    fn inline_html(inlines: &[Inline]) -> String {
        let mut out = String::new();
        for inline in inlines {
            match inline {
                Inline::Str(s) => out.push_str(s),
                Inline::Space => out.push(' '),
                Inline::Emph(xs) => {
                    out.push_str("<em>");
                    out.push_str(&inline_html(xs));
                    out.push_str("</em>");
                }
                Inline::Strong(xs) => {
                    out.push_str("<strong>");
                    out.push_str(&inline_html(xs));
                    out.push_str("</strong>");
                }
                Inline::Subscript(xs) => {
                    out.push_str("<sub>");
                    out.push_str(&inline_html(xs));
                    out.push_str("</sub>");
                }
                Inline::Superscript(xs) => {
                    out.push_str("<sup>");
                    out.push_str(&inline_html(xs));
                    out.push_str("</sup>");
                }
                other => out.push_str(&format!("<?{other:?}?>")),
            }
        }
        out
    }

    #[test]
    fn scripted_items_act_as_ordinary_neighbors() -> Result<(), MathError> {
        let cases = [
            (
                r"|g|^{2} + e",
                r#"<mrow><mo stretchy="false" form="prefix">|</mo><mi>g</mi><msup><mo stretchy="false" form="prefix">|</mo><mn>2</mn></msup><mo>+</mo><mi>e</mi></mrow>"#,
                "|<em>g</em>|<sup>2</sup>\u{2005}+\u{2005}<em>e</em>",
            ),
            (
                r"|a|^{p} - |b|",
                r#"<mrow><mo stretchy="false" form="prefix">|</mo><mi>a</mi><msup><mo stretchy="false" form="prefix">|</mo><mi>p</mi></msup><mo>−</mo><mo stretchy="false" form="prefix">|</mo><mi>b</mi><mo stretchy="false" form="prefix">|</mo></mrow>"#,
                "|<em>a</em>|<sup><em>p</em></sup>\u{2005}−\u{2005}|<em>b</em>|",
            ),
            (
                r"|g|^2 + e",
                r#"<mrow><mo stretchy="false" form="prefix">|</mo><mi>g</mi><msup><mo stretchy="false" form="prefix">|</mo><mn>2</mn></msup><mo>+</mo><mi>e</mi></mrow>"#,
                "|<em>g</em>|<sup>2</sup>\u{2005}+\u{2005}<em>e</em>",
            ),
            (
                r"|g|_{2} + e",
                r#"<mrow><mo stretchy="false" form="prefix">|</mo><mi>g</mi><msub><mo stretchy="false" form="prefix">|</mo><mn>2</mn></msub><mo>+</mo><mi>e</mi></mrow>"#,
                "|<em>g</em>|<sub>2</sub>\u{2005}+\u{2005}<em>e</em>",
            ),
            (
                r"|g| + e",
                r#"<mrow><mo stretchy="false" form="prefix">|</mo><mi>g</mi><mo stretchy="false" form="prefix">|</mo><mi>+</mi><mi>e</mi></mrow>"#,
                "|<em>g</em>|+<em>e</em>",
            ),
            (
                r"|g|_{1}^{2} + e",
                r#"<mrow><mo stretchy="false" form="prefix">|</mo><mi>g</mi><msubsup><mo stretchy="false" form="prefix">|</mo><mn>1</mn><mn>2</mn></msubsup><mo>+</mo><mi>e</mi></mrow>"#,
                "|<em>g</em>|<sub>1</sub><sup>2</sup>\u{2005}+\u{2005}<em>e</em>",
            ),
            (
                r"(^{2} + e",
                r#"<mrow><msup><mo stretchy="false" form="prefix">(</mo><mn>2</mn></msup><mo>+</mo><mi>e</mi></mrow>"#,
                "(<sup>2</sup>\u{2005}+\u{2005}<em>e</em>",
            ),
            (
                r"a =_{1} + b",
                r#"<mrow><mi>a</mi><msub><mo>=</mo><mn>1</mn></msub><mo>+</mo><mi>b</mi></mrow>"#,
                "<em>a</em>=<sub>1</sub>\u{2005}+\u{2005}<em>b</em>",
            ),
            (
                r"=^{2} + e",
                r#"<mrow><msup><mo>=</mo><mn>2</mn></msup><mo>+</mo><mi>e</mi></mrow>"#,
                "=<sup>2</sup>\u{2005}+\u{2005}<em>e</em>",
            ),
            (
                r"+^{2} + e",
                r#"<mrow><msup><mo>+</mo><mn>2</mn></msup><mo>+</mo><mi>e</mi></mrow>"#,
                "+<sup>2</sup>\u{2005}+\u{2005}<em>e</em>",
            ),
            (
                r"\sin^{2} x",
                r#"<mrow><msup><mrow><mi mathvariant="normal">sin</mi><mo>&#8289;</mo></mrow><mn>2</mn></msup><mi>x</mi></mrow>"#,
                "sin<sup>2</sup><em>x</em>",
            ),
            (
                r"\sum_{i} x_{i} + y",
                r#"<mrow><msub><mo>∑</mo><mi>i</mi></msub><msub><mi>x</mi><mi>i</mi></msub><mo>+</mo><mi>y</mi></mrow>"#,
                "∑<sub><em>i</em></sub><em>x</em><sub><em>i</em></sub>\u{2005}+\u{2005}<em>y</em>",
            ),
            (
                r"(^{2}, e",
                r#"<mrow><msup><mo stretchy="false" form="prefix">(</mo><mn>2</mn></msup><mo>,</mo><mi>e</mi></mrow>"#,
                "(<sup>2</sup>,\u{2006}<em>e</em>",
            ),
            (
                r"a + =^{2}",
                r#"<mrow><mi>a</mi><mo>+</mo><msup><mo>=</mo><mn>2</mn></msup></mrow>"#,
                "<em>a</em>\u{2005}+\u{2005}=<sup>2</sup>",
            ),
            (
                r"a + ,^{2}",
                r#"<mrow><mi>a</mi><mo>+</mo><msup><mo>,</mo><mn>2</mn></msup></mrow>"#,
                "<em>a</em>\u{2005}+\u{2005},<sup>2</sup>",
            ),
            (
                r",^{2} + e",
                r#"<mrow><msup><mo>,</mo><mn>2</mn></msup><mo>+</mo><mi>e</mi></mrow>"#,
                ",<sup>2</sup>\u{2005}+\u{2005}<em>e</em>",
            ),
        ];

        for (tex, expected_body, expected_inline) in cases {
            let expected_mathml = format!(
                r#"<math display="inline" xmlns="http://www.w3.org/1998/Math/MathML"><semantics>{expected_body}<annotation encoding="application/x-tex">{tex}</annotation></semantics></math>"#
            );
            assert_eq!(
                to_mathml(MathType::InlineMath, tex, DEFAULT_DEPTH)?,
                expected_mathml,
                "MathML mismatch for {tex}"
            );
            let inlines = to_inlines(MathType::InlineMath, tex, DEFAULT_DEPTH)?;
            assert_eq!(
                inline_html(&inlines),
                expected_inline,
                "inline mismatch for {tex}"
            );
        }
        Ok(())
    }

    #[test]
    fn mathds_matches_double_struck_across_renderers() -> Result<(), MathError> {
        let cases = [
            ("1", "mn", "\u{1d7d9}"),
            ("R", "mi", "\u{211d}"),
            ("h", "mi", "\u{1d559}"),
            ("k", "mi", "\u{1d55c}"),
            ("A", "mi", "\u{1d538}"),
            ("a", "mi", "\u{1d552}"),
        ];

        for (arg, tag, glyph) in cases {
            let ds = format!(r"\mathds{{{arg}}}");
            let bb = format!(r"\mathbb{{{arg}}}");

            let expected_mathml = format!(
                r#"<math display="inline" xmlns="http://www.w3.org/1998/Math/MathML"><semantics><{tag} mathvariant="double-struck">{glyph}</{tag}><annotation encoding="application/x-tex">{ds}</annotation></semantics></math>"#
            );
            assert_eq!(
                to_mathml(MathType::InlineMath, &ds, DEFAULT_DEPTH)?,
                expected_mathml
            );
            assert_eq!(
                to_inlines(MathType::InlineMath, &ds, DEFAULT_DEPTH)?,
                vec![Inline::Str(glyph.into())]
            );
            assert_eq!(
                to_typst(MathType::InlineMath, &ds, DEFAULT_DEPTH)?,
                format!("bb({arg})")
            );
            assert_eq!(
                to_omml(MathType::InlineMath, &ds, DEFAULT_DEPTH)?,
                format!(
                    r#"<m:oMath><m:r><m:rPr><m:scr m:val="double-struck" /><m:sty m:val="p" /></m:rPr><m:t>{arg}</m:t></m:r></m:oMath>"#
                )
            );
            assert_eq!(
                to_starmath(MathType::InlineMath, &ds, DEFAULT_DEPTH)?,
                format!("nitalic {glyph}")
            );
            assert_eq!(
                to_mathml_flavor(MathType::InlineMath, &ds, DEFAULT_DEPTH, MathMlFlavor::Odt)?,
                format!(
                    "<math display=\"inline\" xmlns=\"http://www.w3.org/1998/Math/MathML\"><semantics><{tag} mathvariant=\"double-struck\">{glyph}</{tag}><annotation encoding=\"StarMath 5.0\">nitalic {glyph}\n%% TeX: {ds}</annotation></semantics></math>"
                )
            );
            assert_eq!(
                to_eqn(MathType::InlineMath, &ds, DEFAULT_DEPTH)?,
                format!("{{{arg}}}")
            );

            assert_eq!(
                to_inlines(MathType::InlineMath, &ds, DEFAULT_DEPTH)?,
                to_inlines(MathType::InlineMath, &bb, DEFAULT_DEPTH)?
            );
            assert_eq!(
                to_typst(MathType::InlineMath, &ds, DEFAULT_DEPTH)?,
                to_typst(MathType::InlineMath, &bb, DEFAULT_DEPTH)?
            );
            assert_eq!(
                to_omml(MathType::InlineMath, &ds, DEFAULT_DEPTH)?,
                to_omml(MathType::InlineMath, &bb, DEFAULT_DEPTH)?
            );
            assert_eq!(
                to_starmath(MathType::InlineMath, &ds, DEFAULT_DEPTH)?,
                to_starmath(MathType::InlineMath, &bb, DEFAULT_DEPTH)?
            );
            assert_eq!(
                to_eqn(MathType::InlineMath, &ds, DEFAULT_DEPTH)?,
                to_eqn(MathType::InlineMath, &bb, DEFAULT_DEPTH)?
            );
        }

        // Also works inside \operatorname and without braces, and errors when bare.
        assert_eq!(
            to_mathml(
                MathType::InlineMath,
                r"\operatorname{\mathds{R}}",
                DEFAULT_DEPTH
            )?,
            r#"<math display="inline" xmlns="http://www.w3.org/1998/Math/MathML"><semantics><mi mathvariant="normal">ℝ</mi><annotation encoding="application/x-tex">\operatorname{\mathds{R}}</annotation></semantics></math>"#
        );
        assert_eq!(
            to_inlines(MathType::InlineMath, r"\mathds x", DEFAULT_DEPTH)?,
            to_inlines(MathType::InlineMath, r"\mathbb x", DEFAULT_DEPTH)?
        );
        let err = to_mathml(MathType::InlineMath, r"\mathds", DEFAULT_DEPTH).unwrap_err();
        assert!(
            err.detail(r"\mathds")
                .contains(r"unexpected control sequence \mathds"),
            "{err:?}"
        );
        Ok(())
    }

    #[test]
    fn less_and_greater_match_lt_and_gt_across_renderers() -> Result<(), MathError> {
        for (alias, canonical, glyph, mml_glyph) in [
            (r"\less", r"\lt", "<", "&lt;"),
            (r"\greater", r"\gt", ">", "&gt;"),
        ] {
            let expr = format!("a {alias} b");
            let canon = format!("a {canonical} b");
            assert_eq!(
                to_mathml(MathType::InlineMath, &expr, DEFAULT_DEPTH)?,
                format!(
                    r#"<math display="inline" xmlns="http://www.w3.org/1998/Math/MathML"><semantics><mrow><mi>a</mi><mo>{mml_glyph}</mo><mi>b</mi></mrow><annotation encoding="application/x-tex">{expr}</annotation></semantics></math>"#
                )
            );
            assert_eq!(
                to_inlines(MathType::InlineMath, &expr, DEFAULT_DEPTH)?,
                to_inlines(MathType::InlineMath, &canon, DEFAULT_DEPTH)?
            );
            assert_eq!(
                to_omml(MathType::InlineMath, &expr, DEFAULT_DEPTH)?,
                to_omml(MathType::InlineMath, &canon, DEFAULT_DEPTH)?
            );
            assert_eq!(
                to_typst(MathType::InlineMath, &expr, DEFAULT_DEPTH)?,
                to_typst(MathType::InlineMath, &canon, DEFAULT_DEPTH)?
            );
            assert_eq!(
                to_starmath(MathType::InlineMath, &expr, DEFAULT_DEPTH)?,
                to_starmath(MathType::InlineMath, &canon, DEFAULT_DEPTH)?
            );
            assert_eq!(
                to_eqn(MathType::InlineMath, &expr, DEFAULT_DEPTH)?,
                to_eqn(MathType::InlineMath, &canon, DEFAULT_DEPTH)?
            );
            assert_eq!(
                layout_tex(&expr, false, DEFAULT_DEPTH, &layout::EstimatedMetrics)?,
                layout_tex(&canon, false, DEFAULT_DEPTH, &layout::EstimatedMetrics)?
            );
            assert_eq!(
                to_mathml(MathType::InlineMath, alias, DEFAULT_DEPTH)?,
                format!(
                    r#"<math display="inline" xmlns="http://www.w3.org/1998/Math/MathML"><semantics><mo>{mml_glyph}</mo><annotation encoding="application/x-tex">{alias}</annotation></semantics></math>"#
                )
            );
            assert_eq!(
                to_inlines(MathType::InlineMath, alias, DEFAULT_DEPTH)?,
                vec![Inline::Str(glyph.into())]
            );
        }

        // Negations match `\not\lt` and `\not\gt`.
        assert_eq!(
            to_inlines(MathType::InlineMath, r"\not\less", DEFAULT_DEPTH)?,
            vec![Inline::Str("≮".into())]
        );
        assert_eq!(
            to_inlines(MathType::InlineMath, r"\not\greater", DEFAULT_DEPTH)?,
            vec![Inline::Str("≯".into())]
        );
        assert_eq!(
            to_mathml(MathType::InlineMath, r"\not\less", DEFAULT_DEPTH)?,
            r#"<math display="inline" xmlns="http://www.w3.org/1998/Math/MathML"><semantics><mo>≮</mo><annotation encoding="application/x-tex">\not\less</annotation></semantics></math>"#
        );
        assert_eq!(
            to_mathml(MathType::InlineMath, r"\not\greater", DEFAULT_DEPTH)?,
            r#"<math display="inline" xmlns="http://www.w3.org/1998/Math/MathML"><semantics><mo>≯</mo><annotation encoding="application/x-tex">\not\greater</annotation></semantics></math>"#
        );

        // Neither `\less`/`\greater` nor `\lt`/`\gt` is accepted as a delimiter.
        assert!(
            to_mathml(
                MathType::InlineMath,
                r"\left\less a \right\greater",
                DEFAULT_DEPTH
            )
            .is_err()
        );
        assert!(to_mathml(MathType::InlineMath, r"\big\less", DEFAULT_DEPTH).is_err());
        Ok(())
    }

    #[test]
    fn tag_star_matches_pandoc_across_renderers() -> Result<(), MathError> {
        // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> treats both `\tag{...}` and `\tag*{...}` as ignored whitespace
        // in MathML, OMML, and inline HTML output.
        for expr in [
            r"a = b \tag{1}",
            r"a = b \tag*{1}",
            r"a = b \tag *{1}",
            r"a = b \tag*{*}",
            r"a = b \tag*{foo}",
            r"\tag*{1} a = b",
        ] {
            let mml = to_mathml(MathType::DisplayMath, expr, DEFAULT_DEPTH)?;
            assert!(
                mml.contains("<mrow><mi>a</mi><mo>=</mo><mi>b</mi></mrow>"),
                "unexpected MathML for {expr}: {mml}"
            );
            assert_eq!(
                to_omml(MathType::DisplayMath, expr, DEFAULT_DEPTH)?,
                to_omml(MathType::DisplayMath, "a = b", DEFAULT_DEPTH)?,
                "OMML mismatch for {expr}"
            );
            assert_eq!(
                to_inlines(MathType::DisplayMath, expr, DEFAULT_DEPTH)?,
                to_inlines(MathType::DisplayMath, "a = b", DEFAULT_DEPTH)?,
                "inlines mismatch for {expr}"
            );
        }

        // Nested braces inside `\tag*`, `\tag`, and `\label` stop at the first `}`
        // and fail like <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> / texmath.
        for bad in [
            r"a = b \tag*{\text{foo}}",
            r"a = b \tag{\text{foo}}",
            r"a = b \label{\text{foo}}",
            r"a = b \tag*{a {b} c}",
        ] {
            assert!(
                to_mathml(MathType::DisplayMath, bad, DEFAULT_DEPTH).is_err(),
                "expected error for nested-brace tag: {bad}"
            );
        }

        // Empty body after `\tag*{...}` yields empty `<mrow></mrow>` and empty inlines.
        assert_eq!(
            to_mathml(MathType::InlineMath, r"\tag*{1}", DEFAULT_DEPTH)?,
            r#"<math display="inline" xmlns="http://www.w3.org/1998/Math/MathML"><semantics><mrow></mrow><annotation encoding="application/x-tex">\tag*{1}</annotation></semantics></math>"#
        );
        assert!(to_inlines(MathType::InlineMath, r"\tag*{1}", DEFAULT_DEPTH)?.is_empty());

        // Inside `\text{$...$}`, `\tag*{...}` is allowed after math content,
        // while leading `\tag*{...}` immediately after `$` fails like `\tag{...}`.
        assert_eq!(
            to_mathml(
                MathType::InlineMath,
                r"\text{$x \tag*{1} y$}",
                DEFAULT_DEPTH
            )?,
            r#"<math display="inline" xmlns="http://www.w3.org/1998/Math/MathML"><semantics><mrow><mi>x</mi><mi>y</mi></mrow><annotation encoding="application/x-tex">\text{$x \tag*{1} y$}</annotation></semantics></math>"#
        );
        assert!(to_mathml(MathType::InlineMath, r"\text{$\tag*{1} x$}", DEFAULT_DEPTH).is_err());

        // Whitespace between `*` and `{`, or missing `{`, is rejected like <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.
        assert!(to_mathml(MathType::DisplayMath, r"a = b \tag* {1}", DEFAULT_DEPTH).is_err());
        assert!(to_mathml(MathType::DisplayMath, r"a = b \tag*1", DEFAULT_DEPTH).is_err());
        Ok(())
    }

    #[test]
    fn each_atom_and_each_piece_of_text_is_one_str() -> Result<(), MathError> {
        let s = |text: &str| Inline::Str(text.into());
        let cases: [(&str, Vec<Inline>); 4] = [
            (r"1,2", vec![s("1"), s(","), s("\u{2006}"), s("2")]),
            (r"\text{a{b c}d}", vec![s("a"), s("b c"), s("d")]),
            (r"\text{ a\ \ b }", vec![s(" a  b ")]),
            (r"\text{\'{e}{b}c d}", vec![s("é"), s("b"), s("c d")]),
        ];
        for (tex, expected) in cases {
            assert_eq!(
                to_inlines(MathType::InlineMath, tex, DEFAULT_DEPTH)?,
                expected,
                "{tex}"
            );
        }
        Ok(())
    }

    #[test]
    fn eqn_groups_a_script_base_in_an_alphabet_twice_unless_it_is_one_atom() -> Result<(), MathError>
    {
        for (tex, eqn) in [
            (r"\mathsf{\ae}^2", r#"{{roman "æ"}} sup 2"#),
            (r"\mathsf{xy}^2", "{{x y}} sup 2"),
            (r"x^{\mathsf{\ae}}", r#"x sup {{roman "æ"}}"#),
            (r"\mathsf{x}^2", "{x} sup 2"),
            (r"\mathsf{1}^2", "{1} sup 2"),
        ] {
            assert_eq!(to_eqn(MathType::InlineMath, tex, DEFAULT_DEPTH)?, eqn);
        }
        Ok(())
    }

    #[test]
    fn typst_names_the_euro_and_cent_signs() -> Result<(), MathError> {
        for (tex, name) in [
            (r"\euro", "euro"),
            ("€", "euro"),
            (r"\cent", "cent"),
            ("¢", "cent"),
        ] {
            assert_eq!(to_typst(MathType::InlineMath, tex, DEFAULT_DEPTH)?, name);
        }
        Ok(())
    }

    #[test]
    fn omml_text_symbols_take_no_style_and_escape_the_apostrophe() -> Result<(), MathError> {
        let run = |text: &str| format!("<m:r><m:rPr><m:nor /></m:rPr><m:t>{text}</m:t></m:r>");
        for tex in [r"\mathbf{\ae}", r"\mathsf{\ae}", r"\boldsymbol{\ae}"] {
            assert!(
                to_omml(MathType::InlineMath, tex, DEFAULT_DEPTH)?.contains(&run("æ")),
                "{tex}"
            );
        }
        assert!(to_omml(MathType::InlineMath, r"\'{}", DEFAULT_DEPTH)?.contains(&run("&#39;")));
        Ok(())
    }
}
