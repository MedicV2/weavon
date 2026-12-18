//! Weavon: a document converter that is compatible with <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.
//!
//! ```
//! # #[cfg(all(feature = "format-markdown", feature = "format-html"))]
//! # fn main() -> weavon::Result<()> {
//! let html = weavon::convert("# Hello", "markdown", "html")?;
//! assert_eq!(html, "<h1 id=\"hello\">Hello</h1>");
//! # Ok(())
//! # }
//! # #[cfg(not(all(feature = "format-markdown", feature = "format-html")))]
//! # fn main() {}
//! ```
//!
//! The native engines of ADR 34 run only in [`CompatMode::Native`]:
//! [`pipeline`] (one conversion path), [`include`](mod@include) (`x_include`),
//! [`crossref`] (`x_crossref`), [`diagrams`] (`x_diagrams`),
//! [`charts`] (`x_charts`),
//! [`citations_lock`] (`--resolve-citations`), [`rag`] (clean Markdown,
//! chunks and `llms.txt`), [`lint`], `fmt` and `config` (`weavon.yaml`).
//! [`cache`] shares parsed files across the workers of a batch build.
//!
//! # Cargo features
//!
//! The default feature `all-formats` turns on each format family. An
//! embedder can select fewer families, for example
//! `default-features = false, features = ["format-markdown", "format-html"]`.
//! With no feature, only the `json` reader and writer exist.
//!
//! | Feature | Formats and modules |
//! | --- | --- |
//! | `format-markdown` | Markdown, CommonMark, the native Markdown dialects, `fmt` and `config` |
//! | `format-html` | HTML reader and writer, `--main-content` |
//! | `format-latex` | LaTeX reader and writer |
//! | `format-office` | DOCX, ODT, PPTX, XLSX, RTF, CSV and TSV |
//! | `format-epub` | EPUB (turns on `format-html`) |
//! | `format-xml` | DocBook, JATS and the other XML formats, `ipynb` |
//! | `format-academic` | BibTeX, BibLaTeX, RIS, Typst, Org and reStructuredText |
//! | `format-wiki` | The wiki formats |
//! | `format-markup` | `native`, roff, POD, AsciiDoc, Djot and the other markup formats |
//! | `citeproc` | The CSL citation processor and the bibliography readers |
//! | `reader-pdf` | The native-only `pdf` reader for born-digital PDF, `read_pdf` and the `PdfPageFallback` hook (opt-in, not in `all-formats`) |

#![forbid(unsafe_code)]

pub mod audit;

pub(crate) use weavon_core::error::BoxError;

pub(crate) type WeavonResult<T> = std::result::Result<T, BoxError>;

/// Compact 8-byte boxed string error for internal diagram/chart parsers.
#[derive(Debug)]
#[allow(
    clippy::box_collection,
    reason = "the box keeps the error at 8 bytes, so each `Result` stays small"
)]
pub(crate) struct StrErr(pub(crate) Box<String>);

pub(crate) type StrResult<T> = std::result::Result<T, StrErr>;

impl From<&str> for StrErr {
    #[cold]
    #[inline(never)]
    fn from(s: &str) -> Self {
        Self(Box::new(s.to_owned()))
    }
}

impl From<String> for StrErr {
    #[cold]
    #[inline(never)]
    fn from(s: String) -> Self {
        Self(Box::new(s))
    }
}

impl std::fmt::Display for StrErr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl StrErr {
    #[cold]
    #[inline(never)]
    pub(crate) fn at_line(self, line: usize) -> Self {
        Self::at_line_str(line, &self.0)
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn at_line_str(line: usize, msg: &str) -> Self {
        Self(Box::new(weavon_ast::join_text!("line ", line, ": ", msg)))
    }
}

impl From<StrErr> for String {
    #[cold]
    #[inline(never)]
    fn from(e: StrErr) -> Self {
        *e.0
    }
}
pub mod cache;
pub mod charts;
pub mod citations_lock;
#[cfg(feature = "format-markdown")]
pub mod config;
pub mod crossref;
pub mod diagrams;
pub mod document_tools;
#[cfg(feature = "format-markdown")]
pub mod fmt;
pub mod formats;
#[cfg(feature = "format-html")]
pub mod importers;
pub mod include;
pub mod json_format;
pub mod lint;
pub mod log_json;
pub mod pipeline;
pub mod rag;
pub mod redact;
pub mod shield;
mod util;

pub use weavon_ast as ast;
#[cfg(feature = "citeproc")]
/// Reads BibTeX, BibLaTeX or RIS bibliography references for the citation filter.
pub use weavon_bibtex::references as bibliography_references;
/// CSL citation filter and processor.
#[cfg(feature = "citeproc")]
pub use weavon_citeproc as citeproc;
pub use weavon_core::*;
/// The born-digital PDF reader (ADR 34 item 6). Give a [`PdfPageFallback`]
/// to [`read_pdf_with_fallback`] to extract pages that have no text, for
/// example with OCR. [`copy_pdf_page`] gives one page as a PDF file of its
/// own, for an OCR program.
#[cfg(feature = "reader-pdf")]
pub use weavon_pdf::{
    PAGE_TRUNCATED_DIAGNOSTIC_CODE, PdfPageFallback, PdfPageInfo, SCANNED_PAGE_DIAGNOSTIC_CODE,
    STREAM_SKIPPED_DIAGNOSTIC_CODE, STRUCTURE_TREE_DIAGNOSTIC_CODE, copy_pdf_page, read_pdf,
    read_pdf_with_fallback,
};

/// The version of Weavon.
pub const WEAVON_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Converts text from one format to another in native mode using a pure
/// in-memory [`Context`].
///
/// Pass `from` as an input format name with optional extensions (for example
/// `"markdown"` or `"gfm"`) and `to` as a text output format (for example
/// `"html"` or `"latex"`). For binary outputs such as `"docx"` or `"epub"`,
/// call [`convert_bytes`].
///
/// # Limits and untrusted input
///
/// This convenience function uses [`Limits::default`] (4 GiB input, output,
/// and archive limits, nesting depth 128, and no Lua filter step limit). When
/// converting untrusted input, configure [`ConversionLimits::restricted`] on a
/// [`Context`] and call [`pipeline::convert_bytes`] instead:
///
/// ```
/// # #[cfg(all(feature = "format-markdown", feature = "format-html"))]
/// # fn main() -> weavon::Result<()> {
/// use weavon::{CompatMode, Context, ConversionLimits, Output, pipeline};
///
/// let mut context = Context::pure();
/// context.set_conversion_limits(ConversionLimits::restricted());
/// let mut options = pipeline::PipelineOptions::new(CompatMode::Native, "html");
/// options.from = Some("markdown".to_owned());
/// let result = pipeline::convert_bytes(b"# Untrusted", None, &options, &mut context)?;
/// assert_eq!(result.output, Output::Text("<h1 id=\"untrusted\">Untrusted</h1>".into()));
/// # Ok(())
/// # }
/// # #[cfg(not(all(feature = "format-markdown", feature = "format-html")))]
/// # fn main() {}
/// ```
///
/// # Errors
///
/// Returns an error if either format is unknown, parsing or writing fails, or
/// the target format produces binary output.
pub fn convert(input: &str, from: &str, to: &str) -> Result<String> {
    let mut options = pipeline::PipelineOptions::new(CompatMode::Native, to);
    options.from = Some(from.to_owned());
    let mut context = Context::pure();
    let result = pipeline::convert_bytes(input.as_bytes(), None, &options, &mut context)?;
    match result.output {
        Output::Text(text) => Ok(text.into_string()),
        Output::Binary(_) => Err(Error::Option(
            weavon_ast::join_text!(
                "format '",
                to,
                "' produces binary output; use weavon::convert_bytes instead"
            )
            .into(),
        )),
    }
}

/// Converts input bytes from one format to another in native mode using a pure
/// in-memory [`Context`].
///
/// Supports both text and binary formats (such as `"docx"`, `"odt"`, `"epub"`,
/// `"pptx"`, and `"xlsx"`).
///
/// # Limits and untrusted input
///
/// This convenience function uses [`Limits::default`] (4 GiB input, output,
/// and archive limits, nesting depth 128, and no Lua filter step limit). When
/// converting untrusted input bytes, call
/// `context.set_conversion_limits(ConversionLimits::restricted())` and call
/// [`pipeline::convert_bytes`]:
///
/// ```
/// # #[cfg(all(feature = "format-markdown", feature = "format-html"))]
/// # fn main() -> weavon::Result<()> {
/// use weavon::{CompatMode, Context, ConversionLimits, pipeline};
///
/// let mut context = Context::pure();
/// context.set_conversion_limits(ConversionLimits::restricted());
/// let mut options = pipeline::PipelineOptions::new(CompatMode::Native, "html");
/// options.from = Some("markdown".to_owned());
/// let result = pipeline::convert_bytes(b"Hello", None, &options, &mut context)?;
/// assert_eq!(result.output.into_bytes(), b"<p>Hello</p>");
/// # Ok(())
/// # }
/// # #[cfg(not(all(feature = "format-markdown", feature = "format-html")))]
/// # fn main() {}
/// ```
///
/// # Errors
///
/// Returns an error if either format is unknown or parsing or writing fails.
pub fn convert_bytes(input: &[u8], from: &str, to: &str) -> Result<Vec<u8>> {
    let mut options = pipeline::PipelineOptions::new(CompatMode::Native, to);
    options.from = Some(from.to_owned());
    let mut context = Context::pure();
    let result = pipeline::convert_bytes(input, None, &options, &mut context)?;
    Ok(result.output.into_bytes())
}

#[cfg(all(doctest, feature = "format-markdown", feature = "format-html"))]
#[doc = include_str!("../README.md")]
mod readme_doctest {}

#[cfg(all(
    test,
    any(
        feature = "format-html",
        all(feature = "format-markdown", feature = "format-office")
    )
))]
mod convert_tests {
    use super::*;

    #[cfg(all(feature = "format-markdown", feature = "format-html"))]
    #[test]
    fn convert_convenience_turns_markdown_into_html() {
        let html = convert("# Hello", "markdown", "html").unwrap();
        assert_eq!(html, "<h1 id=\"hello\">Hello</h1>");
        let bytes = convert_bytes(b"# Hello", "markdown", "html").unwrap();
        assert_eq!(bytes, html.as_bytes());
    }

    #[cfg(all(feature = "format-markdown", feature = "format-office"))]
    #[test]
    fn convert_rejects_binary_output_and_convert_bytes_returns_docx() {
        let err = convert("# Hello", "markdown", "docx").unwrap_err();
        assert!(err.to_string().contains("weavon::convert_bytes"), "{err}");
        let docx = convert_bytes(b"# Hello", "markdown", "docx").unwrap();
        assert!(docx.starts_with(b"PK\x03\x04"));
    }

    #[cfg(feature = "format-html")]
    #[test]
    fn convert_bytes_handles_1000_random_and_truncated_inputs_per_binary_format() {
        let binary_formats: &[&str] = &[
            #[cfg(feature = "format-office")]
            "docx",
            #[cfg(feature = "format-office")]
            "odt",
            #[cfg(feature = "format-epub")]
            "epub",
            #[cfg(feature = "format-office")]
            "pptx",
            #[cfg(feature = "format-office")]
            "xlsx",
            #[cfg(all(feature = "format-markdown", feature = "format-html"))]
            "notion",
            #[cfg(feature = "format-html")]
            "confluence",
            #[cfg(feature = "reader-pdf")]
            "pdf",
        ];

        // Deterministic xorshift64 PRNG so test runs are reproducible.
        struct Rng(u64);
        impl Rng {
            fn next(&mut self) -> u64 {
                let mut x = self.0;
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                self.0 = x;
                x
            }
            fn fill(&mut self, buf: &mut [u8]) {
                for chunk in buf.chunks_mut(8) {
                    let bytes = self.next().to_le_bytes();
                    chunk.copy_from_slice(&bytes[..chunk.len()]);
                }
            }
        }

        // Build small valid archive seeds when writers are available so truncated
        // and bit-flipped real containers are exercised alongside random bytes.
        let mut seeds: Vec<(&str, Vec<u8>)> = Vec::new();
        for &seed_fmt in &["docx", "odt", "epub", "pptx"] {
            if let Ok(bytes) = convert_bytes(b"# Seed\n\nBody paragraph.\n", "markdown", seed_fmt) {
                seeds.push((seed_fmt, bytes));
            }
        }
        let fallback_zip: Vec<u8> = seeds
            .first()
            .map(|(_, b)| b.clone())
            .unwrap_or_else(|| b"PK\x03\x04\x14\x00\x00\x00\x00\x00".to_vec());

        let mut rng = Rng(0x5745_4156_4f4e_0314);
        for &fmt in binary_formats {
            assert!(
                matches!(
                    formats::reader_with_mode(fmt, CompatMode::Native),
                    Some(Reader::Binary(_))
                ),
                "{fmt} must be registered as a binary reader"
            );
            let seed = seeds
                .iter()
                .find(|(name, _)| *name == fmt)
                .map(|(_, b)| b.as_slice())
                .unwrap_or(fallback_zip.as_slice());

            let mut errors = 0usize;
            for case in 0..1_000usize {
                let payload: Vec<u8> = match case {
                    // Empty and tiny edge cases
                    0 => Vec::new(),
                    1 => vec![0],
                    2 => b"PK\x03\x04".to_vec(),
                    3 => b"PK\x05\x06\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00".to_vec(),
                    4 => b"%PDF-1.7\n%%EOF\n".to_vec(),
                    // Truncated prefixes of a real archive seed (cases 5..305)
                    5..305 => {
                        let cut = if seed.is_empty() {
                            0
                        } else {
                            ((case - 5) * seed.len()) / 300
                        };
                        seed[..cut].to_vec()
                    }
                    // Mutated / bit-flipped prefixes of a real archive seed (cases 305..505)
                    305..505 => {
                        let mut mutated = seed.to_vec();
                        if !mutated.is_empty() {
                            let flips = 1 + (rng.next() as usize % 8);
                            for _ in 0..flips {
                                let idx = rng.next() as usize % mutated.len();
                                mutated[idx] ^= (rng.next() as u8) | 1;
                            }
                            if case % 2 == 0 {
                                let cut = (rng.next() as usize) % mutated.len();
                                mutated.truncate(cut);
                            }
                        }
                        mutated
                    }
                    // Pure pseudo-random byte strings of length 0..512 (cases 505..1000)
                    _ => {
                        let len = (rng.next() as usize) % 512;
                        let mut buf = vec![0u8; len];
                        rng.fill(&mut buf);
                        // Sometimes prepend ZIP or PDF magic so parsers advance past magic checks.
                        if case % 5 == 0 && buf.len() >= 4 {
                            buf[..4].copy_from_slice(b"PK\x03\x04");
                        } else if case % 5 == 1 && buf.len() >= 5 {
                            buf[..5].copy_from_slice(b"%PDF-");
                        }
                        buf
                    }
                };
                if convert_bytes(&payload, fmt, "html").is_err() {
                    errors += 1;
                }
            }
            let min_errors = if matches!(fmt, "notion" | "confluence") {
                // Notion and Confluence readers accept both ZIP exports and plain HTML/Markdown.
                500
            } else {
                900
            };
            assert!(
                errors >= min_errors,
                "expected most random/truncated inputs for {fmt} to return Err, got {errors}/1000"
            );
        }
    }
}
