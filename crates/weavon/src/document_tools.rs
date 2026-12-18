//! Block addresses of a document, and the JSON results of the document
//! tools `inspect`, `extract` and `check`.
//!
//! An address is `SOURCE#bN`, where `N` counts the top-level blocks from 1
//! (`docs/adr/0002-locators.md`). PDF, PPTX and XLSX documents have no block
//! addresses. The MCP server (where `extract` is the tool `read`), the C ABI
//! and the WebAssembly module use this module, so each interface gives the
//! same addresses, text and revision.

use std::ops::Range;
use std::path::Path;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::IntoText;

use weavon_ast::json::JsonWriter;
use weavon_ast::source::{NodePath, SourceSpan};
use weavon_ast::walk::query_inlines;
use weavon_ast::{Block, Inline, Pandoc, SortCold as _, drop_deep};
use weavon_core::locator::{BlockNo, Locator, LocatorError, Part};
use weavon_core::revision::{AnalysisId, Revision, Sha256Digest};
use weavon_core::shared::block_kind_name;
use weavon_core::{
    CompatMode, Context, Diagnostic, Error, FormatId, Output, SourceMap, SourceRange, WriterOptions,
};

use crate::WEAVON_VERSION;
use crate::formats;
use crate::pipeline::read_bytes;
pub use crate::rag::upper_token_estimate;
use crate::rag::upper_token_estimate_with_check;
use crate::shield::{EnvelopeMeta, ShieldFinding, UntrustedEnvelope};

/// The source name of an input that has no name.
pub const UNNAMED_SOURCE: &str = "-";

/// The token limit of [`AddressedDocument::extract`] when the caller gives none.
pub const DEFAULT_TOKENS: usize = 4000;

/// Why [`AddressedDocument::extract`] failed.
#[derive(Debug)]
pub enum ExtractError {
    /// The address is not valid, names another source or names no block of
    /// the document. The text is the message for the caller.
    Address(String),
    /// Weavon could not write the text.
    Write(Error),
}

impl From<Error> for ExtractError {
    fn from(error: Error) -> Self {
        ExtractError::Write(error)
    }
}

/// A document in native mode with the source range of each top-level block.
pub struct AddressedDocument {
    revision: Revision,
    format: String,
    doc: Pandoc,
    text: Option<String>,
    ranges: Vec<Option<Range<usize>>>,
    sorted_starts: Vec<(usize, usize)>,
    addressable: bool,
}

impl Drop for AddressedDocument {
    fn drop(&mut self) {
        drop_deep(std::mem::take(&mut self.doc));
    }
}

impl AddressedDocument {
    /// Reads a document in native mode and records the source range of each
    /// top-level block. `source` is the source name of the addresses and the
    /// revision, or `None` for [`UNNAMED_SOURCE`]. With no `from`, the source
    /// name and the bytes give the format.
    ///
    /// # Errors
    ///
    /// The errors of [`read_bytes`].
    pub fn read(
        bytes: &[u8],
        source: Option<&str>,
        from: Option<&str>,
        main_content: bool,
        clean: bool,
        cx: &mut Context,
    ) -> Result<Self, Error> {
        let format = match from {
            Some(from) => from.to_owned(),
            None => formats::native_input_format(source.unwrap_or_default(), bytes)?.to_owned(),
        };
        let family = formats::format_spec_with_mode(&format, CompatMode::Native).name;
        let addressable = !matches!(
            FormatId::from_name(&family),
            Some(FormatId::Pdf | FormatId::Pptx | FormatId::Xlsx)
        );
        cx.span_table_mut().clear();
        cx.set_track_source_spans(true);
        let read = read_bytes(
            bytes,
            source.unwrap_or_default(),
            Some(&format),
            main_content,
            clean,
            cx,
        )?;
        let count = read.document.blocks.len();
        let mut ranges = Vec::with_capacity(count);
        let mut sorted_starts = Vec::with_capacity(count);
        for index in 0..count {
            let path = u32::try_from(index).map(|index| NodePath::from_indices([index]));
            let range = path
                .ok()
                .and_then(|path| Some(cx.span_table().get(&path)?.range()));
            if let Some(range) = &range {
                sorted_starts.push((range.start, index));
            }
            ranges.push(range);
        }
        sorted_starts.sort_cold();
        Ok(AddressedDocument {
            revision: revision(source.unwrap_or(UNNAMED_SOURCE), bytes),
            format,
            doc: read.document,
            text: read.text,
            ranges,
            sorted_starts,
            addressable,
        })
    }

    /// The input format, for example `markdown`.
    pub fn format(&self) -> &str {
        &self.format
    }

    /// The document tree.
    pub fn document(&self) -> &Pandoc {
        &self.doc
    }

    /// The decoded text of a text input, or `None` for a binary input.
    pub fn text(&self) -> Option<&str> {
        self.text.as_deref()
    }

    /// The source, the SHA-256 of the input bytes and the analysis id.
    pub fn revision(&self) -> &Revision {
        &self.revision
    }

    /// Returns the address of the top-level block at `index`, or `None` for a
    /// document with no addresses.
    pub fn address(&self, index: usize) -> Option<String> {
        let block = BlockNo::new(u32::try_from(index + 1).ok()?)?;
        let source = self.revision.source_id.as_str();
        let locator = Locator::new(source, Part::DocBlock { block }).ok()?;
        self.addressable.then(|| locator.to_string())
    }

    /// Returns the index of the top-level block whose source range holds
    /// the byte `offset` of the decoded text.
    pub fn block_at(&self, offset: usize) -> Option<usize> {
        let after = self
            .sorted_starts
            .partition_point(|&(start, _)| start <= offset);
        let (_, index) = *self.sorted_starts.get(after.checked_sub(1)?)?;
        let range = self.ranges.get(index)?.as_ref()?;
        range.contains(&offset).then_some(index)
    }

    /// Finds a block in this revision.
    ///
    /// # Errors
    ///
    /// The address is invalid, names another file or names no block in this document.
    pub fn resolve_block(&self, address: &str) -> Result<usize, ExtractError> {
        let locator = locate(address)?;
        if address.contains('#') && Path::new(locator.path()) != Path::new(&self.revision.source_id)
        {
            return Err(ExtractError::Address(weavon_ast::join_text!(
                "the address `",
                address,
                "` names another file"
            )));
        }
        self.block_index(locator.part())
    }

    /// Returns the byte range of the block in the decoded source text, if known.
    pub fn block_range(&self, index: usize) -> Option<Range<usize>> {
        self.ranges.get(index)?.clone()
    }

    fn block_index(&self, part: &Part) -> Result<usize, ExtractError> {
        let count = self.doc.blocks.len();
        let block = match part {
            _ if !self.addressable => {
                return Err(ExtractError::Address(weavon_ast::join_text!(
                    "a ",
                    self.format,
                    " document has no block addresses; read it with no `address`"
                )));
            }
            Part::DocBlock { block } => block.get(),
            _ => {
                return Err(ExtractError::Address(
                    "`address` names a block, for example `b2`".to_owned(),
                ));
            }
        };
        match usize::try_from(block - 1) {
            Ok(index) if index < count => Ok(index),
            _ if count == 0 => Err(ExtractError::Address(
                "the document has no blocks".to_owned(),
            )),
            _ => Err(ExtractError::Address(weavon_ast::join_text!(
                "the document has no block b",
                block,
                "; its blocks are b1 to b",
                count
            ))),
        }
    }

    fn block_text(&self, index: usize, cx: &mut Context) -> Result<String, Error> {
        let range = self.block_range(index);
        if let Some(text) = self
            .text
            .as_deref()
            .zip(range)
            .and_then(|(text, range)| text.get(range))
        {
            return Ok(text.to_owned());
        }
        let block = Pandoc {
            blocks: vec![self.doc.blocks[index].clone()],
            ..Pandoc::default()
        };
        let text = markdown(&block, cx);
        drop_deep(block);
        text
    }

    /// Returns the format, the metadata keys, the outline and the address of
    /// each top-level block, as a JSON object.
    pub fn inspect(&self) -> String {
        self.inspect_with_sources(&SourceMap::new(), None)
    }

    /// Lists all blocks or the selected zero-based block. Includes source locations when available.
    pub fn inspect_with_sources(&self, sources: &SourceMap, block: Option<usize>) -> String {
        let indices = block.map_or(0..self.doc.blocks.len(), |i| {
            i..i.saturating_add(1).min(self.doc.blocks.len())
        });
        let place = |w: &mut JsonWriter, index: usize| {
            address_field(w, self.address(index).as_deref());
            if let Some(span) = self.block_range(index).and_then(SourceSpan::from_range)
                && let Some(span) = sources.map_reader_span(span)
                && let Some(range) = sources.lookup_range(span)
            {
                location_field(w, &range);
            }
        };
        let doc = &self.doc;
        let mut w = JsonWriter::new();
        w.object(|w| {
            w.field_str("format", &self.format)
                .field_usize("blocks", doc.blocks.len());
            w.field("metadata", |w| {
                w.array(|w| {
                    for key in doc.meta.0.keys() {
                        w.item_str(key);
                    }
                });
            });
            w.field("outline", |w| {
                w.array(|w| {
                    for index in indices.clone() {
                        let block = &doc.blocks[index];
                        if let Block::Header(b) = block {
                            w.item(|w| {
                                w.object(|w| {
                                    w.field_i64("level", b.0)
                                        .field_str("id", &b.1.id)
                                        .field_str("text", &plain(&b.2));
                                    place(w, index);
                                });
                            });
                        }
                    }
                });
            });
            w.field_raw("revision", &revision_json(&self.revision));
            w.field("parts", |w| {
                w.array(|w| {
                    for index in indices.clone() {
                        let block = &doc.blocks[index];
                        w.item(|w| {
                            w.object(|w| {
                                w.field_str("kind", block_kind_name(block));
                                place(w, index);
                            });
                        });
                    }
                });
            });
        });
        w.into_string()
    }

    /// Returns the text of the document, or of the block at `address`, with
    /// at most `tokens` tokens, as a JSON object. The text of a text format
    /// is the source text. With `envelope`, the text is in an
    /// untrusted-content envelope.
    ///
    /// # Errors
    ///
    /// [`ExtractError::Address`] for an address that names another source
    /// or no block, and [`ExtractError::Write`] when the Markdown writer
    /// fails.
    pub fn extract(
        &self,
        address: Option<&str>,
        tokens: usize,
        envelope: bool,
        cx: &mut Context,
    ) -> Result<String, ExtractError> {
        let source = self.revision.source_id.as_str();
        let (text, address) = match address {
            Some(address) => {
                let index = self.resolve_block(address)?;
                (self.block_text(index, cx)?, self.address(index))
            }
            None => match &self.text {
                Some(text) => (text.clone(), Some(source.to_owned())),
                None => (markdown(&self.doc, cx)?, Some(source.to_owned())),
            },
        };
        let Capped {
            text,
            truncated,
            estimate,
        } = cap_tokens(&text, tokens, &mut || cx.check_deadline())?;
        let text = if envelope {
            let mut meta = EnvelopeMeta::unscanned(&[]);
            meta.source_sha256 = self.revision.digest;
            if source != UNNAMED_SOURCE {
                meta = meta.with_source(source);
            }
            UntrustedEnvelope::wrap_text(text, meta)
        } else {
            text.to_owned()
        };
        let mut w = JsonWriter::new();
        w.object(|w| {
            w.field_str("text", &text)
                .field_raw("revision", &revision_json(&self.revision))
                .field_usize("tokens", estimate)
                .field_bool("truncated", truncated);
            address_field(w, address.as_deref());
        });
        Ok(w.into_string())
    }

    /// Returns each finding of `diagnostics` with its block address, as a
    /// JSON object. `sources` is the source map of the context that read the
    /// document.
    pub fn check(&self, diagnostics: &[Diagnostic], sources: &SourceMap) -> String {
        check_json(Some(self), &self.revision, diagnostics, sources, false)
    }
}

impl ShieldFinding {
    /// Returns a diagnostic at `severity` with the rule and excerpt for a threat.
    /// An incomplete scan always gives an error with the reason for the interruption.
    pub fn check_diagnostic(&self, severity: weavon_core::Severity) -> Diagnostic {
        let diagnostic = if self.is_incomplete() {
            Diagnostic::error(self.code, self.message.clone())
        } else {
            let message = format!(
                "{} The rule {} found {}.",
                self.message, self.rule_id, self.snippet
            );
            Diagnostic::new(self.code, severity, message)
        };
        diagnostic.with_help(self.fix.clone())
    }
}

/// Returns findings and the source revision as JSON. With `untrusted`, each
/// finding also carries the revision, help text and the untrusted marker.
pub fn check_json(
    document: Option<&AddressedDocument>,
    revision: &Revision,
    diagnostics: &[Diagnostic],
    sources: &SourceMap,
    untrusted: bool,
) -> String {
    let revision = revision_json(revision);
    let mut w = JsonWriter::new();
    w.object(|w| {
        w.field("findings", |w| {
            w.array(|w| {
                for diagnostic in diagnostics {
                    w.item(|w| {
                        write_finding(
                            w,
                            document,
                            diagnostic,
                            sources,
                            untrusted.then_some(revision.as_str()),
                        )
                    });
                }
            });
        });
        w.field_raw("revision", &revision);
    });
    w.into_string()
}

fn write_finding(
    w: &mut JsonWriter,
    document: Option<&AddressedDocument>,
    diagnostic: &Diagnostic,
    sources: &SourceMap,
    revision: Option<&str>,
) {
    w.object(|w| {
        let address = document.and_then(|doc| {
            let span = diagnostic.primary?;
            doc.address(doc.block_at(span.start as usize)?)
        });
        let location = diagnostic
            .primary
            .and_then(|span| sources.lookup_range(span));
        w.field_str("code", &diagnostic.code)
            .field_str("severity", diagnostic.severity.as_str())
            .field_str("message", &diagnostic.message);
        if let Some(revision) = revision {
            w.field_bool("untrusted", true)
                .field_raw("revision", revision)
                .field_str("help", diagnostic.help.as_deref().unwrap_or_default());
        }
        address_field(w, address.as_deref());
        if let Some(range) = &location {
            location_field(w, range);
        }
        if diagnostic.code != "W_SHIELD_INCOMPLETE"
            && (diagnostic.help.is_some() || diagnostic.suggestion.is_some())
        {
            let text = diagnostic.help.clone().unwrap_or_else(|| {
                weavon_ast::join_text!(
                    "Use `",
                    diagnostic.suggestion.as_deref().unwrap_or_default(),
                    "`."
                )
            });
            w.field("fix", |w| {
                w.object(|w| {
                    w.field_str("text", &text);
                    if let (Some(suggestion), Some(_)) = (&diagnostic.suggestion, &location) {
                        w.field_str("kind", "edit").field_str("replace", suggestion);
                    }
                });
            });
        }
    });
}

fn location_field(w: &mut JsonWriter, range: &SourceRange) {
    w.field("location", |w| {
        w.object(|w| {
            w.field_u64("start_line", u64::from(range.start.line))
                .field_u64("start_col", u64::from(range.start.col))
                .field_u64("end_line", u64::from(range.end.line))
                .field_u64("end_col", u64::from(range.end.col));
        });
    });
}

/// Returns the revision of the input `bytes` of `source`.
pub fn revision(source: &str, bytes: &[u8]) -> Revision {
    Revision::new(
        source,
        Sha256Digest::of(bytes),
        AnalysisId::new(weavon_ast::join_text!("weavon-", WEAVON_VERSION, "/blocks")),
    )
}

/// Returns `{"source", "source_sha256", "analysis_id"}` of a revision.
pub fn revision_json(revision: &Revision) -> String {
    let mut w = JsonWriter::new();
    w.object(|w| {
        w.field_str("source", &revision.source_id)
            .field_str("source_sha256", &revision.digest.to_string())
            .field_str("analysis_id", &revision.analysis.segmentation_version);
    });
    w.into_string()
}

/// Parses a block address. An address with no `#` names a block of the
/// unnamed source, for example `b2`.
///
/// # Errors
///
/// [`ExtractError::Address`] for an address that is not valid.
pub fn locate(address: &str) -> Result<Locator, ExtractError> {
    let text = if address.contains('#') {
        address.to_owned()
    } else {
        weavon_ast::join_text!(UNNAMED_SOURCE, "#", address)
    };
    text.parse().map_err(|error: LocatorError| {
        ExtractError::Address(weavon_ast::join_text!(
            "the address `",
            address,
            "` is not valid. ",
            error
        ))
    })
}

fn address_field(w: &mut JsonWriter, address: Option<&str>) {
    if let Some(address) = address {
        w.field_str("address", address);
    }
}

fn markdown(doc: &Pandoc, cx: &mut Context) -> Result<String, Error> {
    let spec = formats::format_spec_with_mode("llm-markdown", CompatMode::Native);
    let writer = formats::writer_with_mode(&spec.name, CompatMode::Native)
        .ok_or_else(|| Error::UnknownWriter("llm-markdown".into_text()))?;
    let mut options = WriterOptions::default();
    options.extensions = spec.extensions_with_mode(CompatMode::Native)?;
    options.native_features = true;
    Ok(match writer.write(doc, &options, cx)? {
        Output::Text(text) => text.into_string(),
        Output::Binary(_) => String::new(),
    })
}

fn plain(inlines: &Vec<Inline>) -> String {
    let mut out = String::new();
    query_inlines(inlines, |inline| match inline {
        Inline::Str(text) => out.push_str(text),
        Inline::Code(b) => out.push_str(&b.1),
        Inline::Space | Inline::SoftBreak | Inline::LineBreak => out.push(' '),
        _ => {}
    });
    out
}

#[derive(Debug, PartialEq)]
struct Capped<'t> {
    text: &'t str,
    truncated: bool,
    estimate: usize,
}

fn cap_tokens<'t, E>(
    text: &'t str,
    cap: usize,
    check: &mut dyn FnMut() -> Result<(), E>,
) -> Result<Capped<'t>, E> {
    if text.len().div_ceil(4) <= cap {
        let estimate = upper_token_estimate_with_check(text, check)?;
        if estimate <= cap {
            return Ok(Capped {
                text,
                truncated: false,
                estimate,
            });
        }
    }
    let start = |end: usize| {
        let end = (0..=end)
            .rev()
            .find(|&end| text.is_char_boundary(end))
            .unwrap_or_default();
        text.get(..end).unwrap_or_default()
    };
    let (mut fits, mut over) = (
        0,
        text.len().min(cap.saturating_mul(4).saturating_add(4)) + 1,
    );
    while over - fits > 1 {
        let middle = fits + (over - fits) / 2;
        if upper_token_estimate_with_check(start(middle), check)? <= cap {
            fits = middle;
        } else {
            over = middle;
        }
    }
    let start = start(fits);
    let cut = match start.rfind([' ', '\n']) {
        Some(end) if !start.at(..end).trim_end().is_empty() => start.at(..end),
        _ => start,
    };
    let text = cut.trim_end();
    Ok(Capped {
        text,
        truncated: true,
        estimate: upper_token_estimate_with_check(text, check)?,
    })
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;

    use super::*;

    fn capped(text: &str, cap: usize) -> Capped<'_> {
        let Ok(capped) = cap_tokens(text, cap, &mut || Ok::<_, Infallible>(()));
        capped
    }

    #[test]
    fn cap_tokens_keeps_a_start_of_the_text_within_the_cap() {
        let cut = |text| Capped {
            text,
            truncated: true,
            estimate: upper_token_estimate(text),
        };
        let texts = [
            String::new(),
            "one two three".to_owned(),
            "word ".repeat(1000),
            "line\r\n".repeat(300),
            "é".repeat(999),
            "東京".repeat(500),
            "a,".repeat(700),
            "🙂 x".repeat(300),
            format!(" {}", "x".repeat(50)),
        ];
        for text in &texts {
            for cap in [0, 1, 3, 10, 100, 5000, usize::MAX] {
                let Capped {
                    text: start,
                    truncated,
                    estimate,
                } = capped(text, cap);
                assert!(text.starts_with(start), "{cap}");
                assert_eq!(estimate, upper_token_estimate(start), "{cap}");
                assert_eq!(truncated, upper_token_estimate(text) > cap, "{cap}");
                if truncated {
                    assert!(upper_token_estimate(start) <= cap, "{cap}: {start}");
                    assert!(!start.ends_with(char::is_whitespace), "{cap}: {start}");
                } else {
                    assert_eq!(start, text);
                }
            }
        }
        assert_eq!(capped("one two three four", 3), cut("one two"));
        assert_eq!(capped("one\r\ntwo\r\nthree four", 3), cut("one\r\ntwo"));
        assert_eq!(capped("🙂a", 3), cut("🙂"));
        assert_eq!(capped("東aa", 2), cut("東"));
        let spaced = format!(" {}", "x".repeat(50));
        assert_eq!(capped(&spaced, 5), cut(&spaced[..20]));
        for (text, at_least) in [("東京都", 3), ("🙂🙂", 4), ("привет мир", 3)] {
            assert!(upper_token_estimate(text) >= at_least, "{text}");
        }
    }

    #[test]
    fn a_check_that_fails_in_a_long_text_stops_cap_tokens() {
        let text = "word ".repeat(200_000);
        let mut calls = 0;
        let mut check = || {
            calls += 1;
            if calls < 5 { Ok(()) } else { Err("stop") }
        };
        assert_eq!(cap_tokens(&text, usize::MAX, &mut check), Err("stop"));
    }

    #[test]
    fn a_cancel_stops_extract() {
        let mut cx = Context::pure();
        let document =
            AddressedDocument::read(b"Text.\n", None, None, false, false, &mut cx).unwrap();
        let token = weavon_core::CancelToken::new();
        token.cancel();
        cx.set_cancel_token(Some(token));
        let extracted = document.extract(None, usize::MAX, false, &mut cx);
        assert!(matches!(
            extracted,
            Err(ExtractError::Write(Error::Cancelled))
        ));
    }

    #[test]
    fn a_finding_with_no_location_has_no_edit_fix() {
        let mut cx = Context::pure();
        let document =
            AddressedDocument::read(b"Text.\n", None, None, false, false, &mut cx).unwrap();
        let diagnostic = Diagnostic::warning("W005", "no target").with_suggestion("#title");
        let checked: serde_json::Value =
            serde_json::from_str(&document.check(&[diagnostic], cx.source_map())).unwrap();
        assert_eq!(
            checked["findings"],
            serde_json::json!([{"code": "W005", "severity": "warning", "message": "no target", "fix": {"text": "Use `#title`."}}])
        );
    }
}
