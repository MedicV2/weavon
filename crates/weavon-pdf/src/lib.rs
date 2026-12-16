//! PDF engine support for Weavon.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::disallowed_methods))]

pub mod compliance;
mod driver;
mod embedded;
mod media;
mod plan;
mod reader;
mod staging;

pub(crate) mod cold_tables {
    use std::ops::Range;
    use std::sync::OnceLock;

    include!(concat!(env!("OUT_DIR"), "/cold_tables.rs"));

    const BLOB: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cold_tables.zlib"));

    #[inline(never)]
    pub(crate) fn bytes(range: Range<usize>) -> &'static [u8] {
        static RAW: OnceLock<Vec<u8>> = OnceLock::new();
        let raw = RAW.get_or_init(|| weavon_data::inflate_zlib(BLOB).unwrap_or_default());
        raw.get(range).unwrap_or_default()
    }

    #[inline(never)]
    pub(crate) fn text(range: Range<usize>) -> &'static str {
        std::str::from_utf8(bytes(range)).unwrap_or_default()
    }
}

use std::collections::BTreeMap;
use std::io::{self, Write};

use weavon_ast::Pandoc;
use weavon_core::{Context, Error, Output, Reader, Result, Text, Writer, WriterOptions};

pub(crate) use weavon_core::error::BoxError;

pub(crate) type PdfResult<T> = std::result::Result<T, BoxError>;

#[cold]
#[inline(never)]
pub(crate) fn pdf_err(message: impl Into<Text>) -> BoxError {
    BoxError(Box::new(Error::Pdf(message.into())))
}

pub use compliance::{
    ComplianceCheck, ComplianceReport, ComplianceStandard, PdfAuditSurface, check_pdf_compliance,
    extract_pdf_audit_surface, pdf_page_count,
};
pub use embedded::{
    BatesSpec, DEFAULT_EMBEDDED_MAX_PAGES, EMBEDDED_FONT_FIELDS, EmbeddedPdfOptions,
    FRAGMENT_ENGINES, HtmlCoverage, MAX_ASSEMBLY_BYTES, MAX_EMBEDDED_MAX_PAGES,
    PDF_FALLBACK_DOCUMENT_CODE, PageSize, PdfFallbackMode, PdfPreset, PdfStandard,
    embedded_font_meta_text, embedded_font_pack_paths, embedded_font_path, visit_embedded_html,
    write_embedded_pdf, write_embedded_pdf_from_writer_options,
    write_embedded_pdf_from_writer_options_with_assembly,
};
pub use plan::{PDF_ENGINES, PdfPlan, resolve_pdf_plan, validate_pdf_engine};
pub use reader::{
    PAGE_TRUNCATED_DIAGNOSTIC_CODE, PdfPageFallback, PdfPageInfo, PdfPages,
    SCANNED_PAGE_DIAGNOSTIC_CODE, STREAM_SKIPPED_DIAGNOSTIC_CODE, STRUCTURE_TREE_DIAGNOSTIC_CODE,
    copy_pdf_page, extract_pdf_pages, read_pdf, read_pdf_with_fallback,
};
pub use staging::PdfHost;

/// The `--pdf-engine` value of the embedded engine in native mode. Pandoc
/// 3.14 does not know it, so compat mode rejects it.
pub const EMBEDDED_ENGINE: &str = "embedded";

use staging::Staging;

/// Arguments and diagnostics for one PDF conversion.
#[derive(Default)]
pub struct PdfOptions<'a> {
    /// Engine arguments in command-line order. Each entry is one argument.
    pub engine_arguments: &'a [Text],
    /// Plain text template variables for engine flags, such as `papersize`.
    pub variables: BTreeMap<Text, Text>,
    /// The destination for child standard error, including on success.
    pub stderr: Option<&'a mut dyn Write>,
}

/// Stages media, renders the intermediate document once, and produces PDF bytes.
///
/// Resolve the plan before selecting the writer and template. Pass the
/// standalone writer options and a callback such as
/// `|doc, options, ctx| writer.write(doc, options, ctx)`. The callback receives
/// a document with the staged image references. The PDF host loads images,
/// stages files, and runs child processes. It also resolves resources in
/// rendered HTML when the conversion context uses a sandboxed host.
/// The driver checks stream sizes when the host returns the captured output.
pub fn make_pdf(
    plan: &PdfPlan,
    doc: &Pandoc,
    writer_options: &WriterOptions,
    context: &mut Context,
    host: &mut dyn PdfHost,
    mut options: PdfOptions<'_>,
    render: impl FnOnce(&Pandoc, &WriterOptions, &mut Context) -> Result<Output>,
) -> Result<Vec<u8>> {
    if host.is_sandboxed() {
        return Err(Error::Pdf(
            "The sandbox does not permit PDF engine execution.".into(),
        ));
    }

    let mut staging = Staging::new(host, plan.engine, context.start_guard())?;
    let limits = context.limits;
    let prepared = media::prepare(
        doc,
        plan,
        context,
        &mut staging,
        writer_options.dpi,
        &mut options,
    )?;
    let output = render(&prepared, writer_options, context)?;
    let input = driver::intermediate_bytes(plan.engine, output, context, staging.host)?;
    check_size(input.len(), limits.max_input_size, "Intermediate document")?;
    driver::run(plan, doc, &input, &mut staging, &mut options, limits)
}

fn check_size(size: usize, limit: u64, label: &str) -> Result<()> {
    if size as u64 > limit {
        return Err(Error::Pdf(format!("{label} exceeds {limit} bytes.").into()));
    }
    Ok(())
}

fn file_error(path: &str, error: io::Error) -> Error {
    Error::Pdf(format!("{path}: {error}").into())
}

/// Returns a reader for the requested format, if available.
pub fn reader(_format: &str) -> Option<Reader> {
    None
}

/// O(1) `u32`-keyed map sharing one `HashMap<u32, usize>` monomorphization across `weavon-pdf`.
pub(crate) struct U32Map<V> {
    idx: std::collections::HashMap<u32, usize>,
    vals: Vec<(u32, V)>,
}

impl<V> Default for U32Map<V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<V> U32Map<V> {
    pub(crate) fn new() -> Self {
        Self {
            idx: std::collections::HashMap::new(),
            vals: Vec::new(),
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.vals.len()
    }

    pub(crate) fn clear(&mut self) {
        self.idx.clear();
        self.vals.clear();
    }

    pub(crate) fn contains_key(&self, key: &u32) -> bool {
        self.idx.contains_key(key)
    }

    pub(crate) fn get(&self, key: &u32) -> Option<&V> {
        self.idx.get(key).map(|&i| &self.vals[i].1)
    }

    pub(crate) fn insert(&mut self, key: u32, value: V) {
        if let Some(&i) = self.idx.get(&key) {
            self.vals[i].1 = value;
        } else {
            let i = self.vals.len();
            self.vals.push((key, value));
            self.idx.insert(key, i);
        }
    }

    pub(crate) fn insert_if_absent(&mut self, key: u32, value: V) {
        if !self.idx.contains_key(&key) {
            let i = self.vals.len();
            self.vals.push((key, value));
            self.idx.insert(key, i);
        }
    }

    pub(crate) fn keys(&self) -> impl Iterator<Item = u32> + '_ {
        self.vals.iter().map(|(k, _)| *k)
    }
}

/// Returns a writer for the requested format, if available.
pub fn writer(_format: &str) -> Option<Writer> {
    None
}
