//! Clean Markdown for language models (ADR 34 item 6).
//!
//! The output is GitHub-Flavored Markdown with no line wrapping, no raw
//! HTML, no fenced or HTML divs and spans, and no attribute braces on
//! headings, links, images or code. Each canonical callout is a GitHub
//! alert (`> [!NOTE]`).

use weavon_ast::callout::{Callout, CalloutKind};
use weavon_ast::{Pandoc, Text};
use weavon_core::shared::text_from;
use weavon_core::{Context, Extension, Extensions, Result, WrapOption, WriterOptions};
use weavon_layout::{Doc, blankline, cr, literal, prefixed};

use crate::{Dialect, Variant, W};

/// Returns the extensions of [`write_llm_markdown`]: the `gfm` defaults
/// without `raw_html` and `tex_math_gfm`, and with `grid_tables` for a
/// table that a pipe table cannot show.
pub fn llm_markdown_extensions() -> Extensions {
    let mut extensions = weavon_core::default_extensions("gfm");
    extensions.disable(Extension::RawHtml);
    extensions.disable(Extension::TexMathGfm);
    extensions.enable(Extension::GridTables);
    extensions
}

/// Writes clean, token-efficient Markdown for a language model.
///
/// The writer replaces the extensions of `options` with
/// [`llm_markdown_extensions`] and writes paragraphs on one line
/// ([`WrapOption::WrapNone`]). The other options apply as given, for
/// example a template for standalone output.
pub fn write_llm_markdown(
    doc: &Pandoc,
    options: &WriterOptions,
    context: &mut Context,
) -> Result<Text> {
    let mut options = options.clone();
    options.extensions = llm_markdown_extensions();
    options.wrap_text = WrapOption::WrapNone;
    crate::write_dialect(doc, &options, context, Variant::Commonmark, Dialect::Llm)
}

/// Returns the GitHub alert marker for a callout kind. GitHub has five
/// alert kinds, so the other kinds use the nearest one.
fn alert_marker(kind: &CalloutKind) -> &'static str {
    match kind {
        CalloutKind::Tip | CalloutKind::Success => "TIP",
        CalloutKind::Important => "IMPORTANT",
        CalloutKind::Warning | CalloutKind::Bug => "WARNING",
        CalloutKind::Caution | CalloutKind::Danger | CalloutKind::Failure => "CAUTION",
        _ => "NOTE",
    }
}

impl W<'_> {
    /// Renders a callout as a GitHub alert. The title is a bold first
    /// paragraph. A callout without a title whose kind is not an alert kind
    /// gets its kind name as the title, so that the kind is not lost.
    pub(crate) fn alert(&self, callout: &Callout, body: Doc) -> Doc {
        let marker = alert_marker(&callout.kind);
        let title = match callout.title.as_deref() {
            Some(title) if !title.trim().is_empty() => Some(text_from(title)),
            _ if !marker.eq_ignore_ascii_case(callout.kind.as_str()) => {
                Some(weavon_core::shared::text_owned(callout.kind.title()))
            }
            _ => None,
        };
        let mut inner = literal(weavon_ast::join_text!("[!", marker, "]")) + cr();
        if let Some(title) = title {
            let title = self.escape_text(&title.replace('\n', " "));
            inner += literal(weavon_ast::join_text!("**", title, "**")) + blankline();
        }
        inner += body;
        literal("> ") + prefixed("> ", inner) + blankline()
    }
}
