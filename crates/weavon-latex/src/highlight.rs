//! Syntax highlighting for LaTeX code.

use weavon_ast::Attr;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::LogMessage;
#[cfg(test)]
use weavon_core::WriterOptions;
use weavon_core::shared::IntoText as _;
use weavon_highlight::{FormatOptions, Registry, SliceSession, format_latex_block};
pub(super) use weavon_latex_core::highlight::highlight_escape;
use weavon_latex_core::highlight::stream_latex_highlight_ascii;

use crate::{LatexWriter, blocks::has_number_lines};

/// The outcome of attempting to highlight code into `LatexWriter::highlight_buf`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum HighlightOutcome {
    /// Highlighted LaTeX was written into `LatexWriter::highlight_buf`.
    Written,
    /// Highlighting was selected, but the tokenizer failed.
    Failed,
}

impl LatexWriter<'_> {
    /// Formats highlighted code into `self.highlight_buf`. Returns `None` when
    /// options and classes do not select highlighting. Reports tokenizer errors
    /// before falling back to plain LaTeX code.
    pub(super) fn highlight_into(
        &mut self,
        attr: &Attr,
        code: &str,
        inline: bool,
    ) -> Option<HighlightOutcome> {
        if self.options.listings {
            return None;
        }
        self.options.highlight_style.as_ref()?;
        let embedded_syntax = if self.registry.is_none() {
            match attr.classes.as_slice() {
                [] => None,
                [single] => {
                    if let Some((cached, syntax)) = &self.last_embedded_syntax
                        && cached == single
                    {
                        *syntax
                    } else {
                        let found = Registry::embedded().lookup_classes(&attr.classes);
                        self.last_embedded_syntax = Some((single.clone(), found));
                        found
                    }
                }
                _ => Registry::embedded().lookup_classes(&attr.classes),
            }
        } else {
            None
        };
        let custom_syntax = self
            .registry
            .as_ref()
            .and_then(|r| r.lookup_classes(&attr.classes));
        let has_syntax = embedded_syntax.is_some() || custom_syntax.is_some();
        let number_lines = has_number_lines(attr);
        if !has_syntax && !number_lines {
            return None;
        }
        const BLOCK_END: &str = "\n\\end{Highlighting}\n\\end{Shaded}";
        let mut output = std::mem::take(&mut self.highlight_buf);
        output.clear();
        let mut header_ascii = true;
        if inline {
            output.reserve(code.len().saturating_mul(2) + 16);
            output.push_str("\\VERB|");
        } else if !number_lines {
            output.reserve(code.len().saturating_mul(2) + 96);
            output.push_str("\\begin{Shaded}\n\\begin{Highlighting}[]\n");
        } else {
            let start_from = attr
                .get("startFrom")
                .map(|value| [("startFrom".to_owned(), value.to_owned())]);
            let mut opts = FormatOptions::from_attr(
                "",
                &[],
                start_from.as_ref().map_or(&[], |pair| pair.as_slice()),
                "",
            );
            opts.number_lines = true;
            let header = format_latex_block(&opts, &[]);
            let prefix = header.at(..header.len() - BLOCK_END.len());
            header_ascii = prefix
                .bytes()
                .all(|b| (0x20..=0x7e).contains(&b) || b == b'\n');
            output.reserve(header.len() + code.len().saturating_mul(2));
            output.push_str(prefix);
        }
        let result = if let Some(syntax) = embedded_syntax {
            let session = self
                .highlight_session
                .get_or_insert_with(|| SliceSession::new(Registry::embedded()));
            stream_latex_highlight_ascii(
                &mut output,
                inline,
                code,
                self.max_depth,
                Registry::embedded(),
                Some(syntax),
                Some(session),
            )
        } else if let (Some(registry), Some(syntax)) = (self.registry.as_ref(), custom_syntax) {
            stream_latex_highlight_ascii(
                &mut output,
                inline,
                code,
                self.max_depth,
                registry,
                Some(syntax),
                None,
            )
        } else {
            stream_latex_highlight_ascii(
                &mut output,
                inline,
                code,
                self.max_depth,
                Registry::embedded(),
                None,
                None,
            )
        };
        let body_ascii = match result {
            Ok(all_ascii) => all_ascii,
            Err(error) => {
                self.highlight_buf = output;
                self.highlight_ascii = false;
                self.warnings
                    .push(LogMessage::CouldNotHighlight(error.into_text()));
                return Some(HighlightOutcome::Failed);
            }
        };
        if inline {
            output.push('|');
        } else {
            output.push_str(BLOCK_END);
        }
        self.highlight_buf = output;
        self.highlight_ascii = header_ascii && body_ascii;
        Some(HighlightOutcome::Written)
    }

    /// Emits `self.highlight_buf` for a highlighted code block, using the
    /// ASCII multiline sink fast path when possible.
    pub(super) fn emit_highlighted_block(&mut self) {
        let formatted = &self.highlight_buf;
        if self.highlight_ascii {
            // `formatted` always ends with "\n\\end{Shaded}" (12 bytes).
            self.out.text_ascii_multiline(formatted, 12);
        } else {
            self.out.text(formatted);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaming_matches_owned_tokens() {
        let options = WriterOptions::default();
        let registry = Registry::embedded();
        let mut writer = LatexWriter::new(&options, 64, false).unwrap();
        for classes in [&["rust"][..], &["rust", "number-lines"], &["numberLines"]] {
            let attr = Attr::new(
                "",
                classes.iter().map(|class| (*class).into()).collect(),
                vec![("startFrom".into(), "(-2)".into())],
            );
            for code in ["", "\n\n", "\nlet x = \"<&|é'\";\r\n\n// End\n\n"] {
                let owned = registry
                    .highlight_classes(&attr.classes, code, 64)
                    .unwrap()
                    .unwrap();
                let opts = FormatOptions::from_attr(
                    "",
                    &classes
                        .iter()
                        .map(|class| (*class).to_owned())
                        .collect::<Vec<_>>(),
                    &[("startFrom".into(), "(-2)".into())],
                    &owned.language,
                );
                for inline in [true, false] {
                    let Some(HighlightOutcome::Written) =
                        writer.highlight_into(&attr, code, inline)
                    else {
                        panic!("Expected highlighted code");
                    };
                    let expected = if inline {
                        weavon_highlight::format_latex_inline(&opts, &owned.lines)
                    } else {
                        format_latex_block(&opts, &owned.lines)
                    };
                    assert_eq!(
                        writer.highlight_buf, expected,
                        "{classes:?} {inline} {code:?}"
                    );
                }
            }
        }
    }
}
