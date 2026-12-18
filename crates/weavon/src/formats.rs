//! The registry of readers and writers.
//!
//! The coordinator adds one line here for each format that a workstream
//! completes. A format crate exports a constructor and does not change this file.

use std::sync::Arc;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::text_from;

use weavon_ast::Pandoc;
#[cfg(feature = "format-markdown")]
use weavon_ast::Text;
#[cfg(feature = "format-markdown")]
use weavon_core::TemplateWriter;
use weavon_core::{
    CompatMode, Context, Error, Extension, FormatId, FormatSpec, Output, Reader, ReaderOptions,
    Result, SniffedFormat, Sources, TextReader, Writer, WriterOptions, default_extensions,
};
#[cfg(feature = "format-markdown")]
use weavon_markdown_writer::SsgDialect;

use crate::json_format;

type ReaderLookup = fn(&str) -> Option<Reader>;
type WriterLookup = fn(&str) -> Option<Writer>;

/// The reader lookup of each format crate. Add one line for a new crate.
const READERS: &[ReaderLookup] = &[
    json_format::reader,
    #[cfg(feature = "format-markdown")]
    weavon_markdown::reader,
    #[cfg(feature = "format-markup")]
    weavon_native::reader,
    #[cfg(feature = "citeproc")]
    weavon_citeproc::csljson::reader,
    #[cfg(feature = "format-html")]
    weavon_html_reader::reader,
    #[cfg(feature = "format-markdown")]
    weavon_commonmark::reader,
    #[cfg(feature = "format-latex")]
    weavon_latex_reader::reader,
    #[cfg(feature = "format-office")]
    weavon_docx::reader,
    #[cfg(feature = "format-office")]
    weavon_odt::reader,
    #[cfg(feature = "format-academic")]
    weavon_rst::reader,
    #[cfg(feature = "format-academic")]
    weavon_org::reader,
    #[cfg(feature = "format-office")]
    weavon_rtf::reader,
    #[cfg(feature = "format-wiki")]
    weavon_wiki::reader,
    #[cfg(feature = "format-xml")]
    weavon_xmlformats::reader,
    #[cfg(feature = "format-epub")]
    weavon_epub::reader,
    #[cfg(feature = "format-academic")]
    weavon_bibtex::reader,
    #[cfg(feature = "format-academic")]
    weavon_typst::reader,
    #[cfg(feature = "format-markup")]
    weavon_roff::reader,
    #[cfg(feature = "format-office")]
    weavon_tabular::reader,
    #[cfg(feature = "format-markup")]
    weavon_pod::reader,
    #[cfg(feature = "format-markup")]
    weavon_asciidoc::reader,
    #[cfg(feature = "format-xml")]
    weavon_ipynb::reader,
    #[cfg(feature = "format-markup")]
    weavon_djot::reader,
    #[cfg(feature = "format-markup")]
    weavon_light::reader,
    #[cfg(feature = "format-markup")]
    weavon_tail_writers::reader,
    #[cfg(feature = "format-office")]
    weavon_office::reader,
];

/// The writer lookup of each format crate. Add one line for a new crate.
const WRITERS: &[WriterLookup] = &[
    json_format::writer,
    #[cfg(feature = "format-latex")]
    weavon_latex::writer,
    #[cfg(feature = "format-markdown")]
    weavon_markdown_writer::writer,
    #[cfg(feature = "format-html")]
    weavon_html::writer,
    #[cfg(feature = "format-markup")]
    weavon_native::writer,
    #[cfg(feature = "citeproc")]
    weavon_citeproc::csljson::writer,
    #[cfg(feature = "format-office")]
    weavon_odt::writer,
    #[cfg(feature = "format-academic")]
    weavon_rst::writer,
    #[cfg(feature = "format-academic")]
    weavon_org::writer,
    #[cfg(feature = "format-office")]
    weavon_rtf::writer,
    #[cfg(feature = "format-wiki")]
    weavon_wiki::writer,
    #[cfg(feature = "format-xml")]
    weavon_xmlformats::writer,
    #[cfg(feature = "format-epub")]
    weavon_epub::writer,
    #[cfg(feature = "format-academic")]
    weavon_bibtex::writer,
    #[cfg(feature = "format-academic")]
    weavon_typst::writer,
    #[cfg(feature = "format-markup")]
    weavon_roff::writer,
    #[cfg(feature = "format-office")]
    weavon_docx::writer,
    #[cfg(feature = "format-office")]
    weavon_tabular::writer,
    #[cfg(feature = "format-markup")]
    weavon_pod::writer,
    #[cfg(feature = "format-markup")]
    weavon_asciidoc::writer,
    #[cfg(feature = "format-xml")]
    weavon_ipynb::writer,
    #[cfg(feature = "format-markup")]
    weavon_djot::writer,
    #[cfg(feature = "format-markup")]
    weavon_light::writer,
    #[cfg(feature = "format-markup")]
    weavon_tail_writers::writer,
    #[cfg(feature = "format-office")]
    weavon_office::writer,
];

/// Returns the reader for a format name without extension changes, for example `markdown`.
pub fn reader(name: &str) -> Option<Reader> {
    READERS.iter().find_map(|lookup| lookup(name))
}

/// Returns the text reader for a format name, or `None` for a binary format or an unknown format.
pub fn text_reader(name: &str) -> Option<Arc<dyn TextReader>> {
    match reader(name)? {
        Reader::Text(reader) => Some(reader),
        Reader::Binary(_) => None,
    }
}

/// Returns the writer for a format name without extension changes, for example `html`.
pub fn writer(name: &str) -> Option<Writer> {
    WRITERS.iter().find_map(|lookup| lookup(name))
}

/// The readers that only native mode knows (ADR 34 items 6 and 8).
const NATIVE_READERS: &[&str] = &[
    "obsidian",
    #[cfg(all(feature = "format-markdown", feature = "format-html"))]
    "notion",
    #[cfg(feature = "format-html")]
    "confluence",
    #[cfg(feature = "reader-pdf")]
    "pdf",
];

/// The writers that only native mode knows (ADR 34 items 6 and 8).
const NATIVE_WRITERS: &[&str] = &[
    "llm-markdown",
    "docusaurus-mdx",
    "mkdocs-md",
    "hugo-md",
    "starlight-md",
    "myst-md",
];

/// Returns the names of the readers that only native mode knows.
pub fn native_reader_names() -> &'static [&'static str] {
    NATIVE_READERS
}

/// Returns the names of the writers that only native mode knows.
pub fn native_writer_names() -> &'static [&'static str] {
    NATIVE_WRITERS
}

/// Returns the specification of a native format name with its extension
/// changes, for example `docusaurus-mdx+x_mdx_safe`. A native name has a
/// `-` (`llm-markdown`), so the name is read before the extension changes.
/// Other names give `None`.
pub fn native_format_spec(spec: &str) -> Option<FormatSpec> {
    let lower = spec.to_lowercase();
    let name = NATIVE_READERS
        .iter()
        .chain(NATIVE_WRITERS)
        .filter(|name| {
            lower
                .strip_prefix(**name)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(['+', '-']))
        })
        .max_by_key(|name| name.len())?;
    let changes =
        FormatSpec::parse(&weavon_ast::join_text!("markdown", &lower[name.len()..])).changes;
    Some(FormatSpec {
        name: text_from(name),
        changes,
    })
}

/// Parses a format specification in a conversion mode: native mode knows
/// the names of [`native_format_spec`] first, and each mode uses
/// [`FormatSpec::parse`] for the other names.
pub fn format_spec_with_mode(spec: &str, mode: CompatMode) -> FormatSpec {
    if mode.is_native()
        && let Some(native) = native_format_spec(spec)
    {
        return native;
    }
    FormatSpec::parse(spec)
}

/// Returns `true` when a format name is a custom Lua reader or writer
/// script, for example `custom.lua`.
pub fn is_lua_script(name: &str) -> bool {
    name.ends_with(".lua")
}

/// Returns `true` for a reader or writer name that only native mode knows.
pub fn is_native_only_format(name: &str) -> bool {
    NATIVE_READERS.contains(&name) || NATIVE_WRITERS.contains(&name)
}

/// Returns the reader for a format name in a conversion mode.
///
/// Compat mode gives the result of [`reader`]. Native mode also knows the
/// names of [`native_reader_names`]. A native name comes first, so that a
/// format crate cannot hide it.
pub fn reader_with_mode(name: &str, mode: CompatMode) -> Option<Reader> {
    if mode.is_native()
        && let Some(reader) = native_reader(name)
    {
        return Some(reader);
    }
    reader(name)
}

/// Returns the text reader for a format name in a conversion mode, or
/// `None` for a binary format or a format that the mode does not know.
pub fn text_reader_with_mode(name: &str, mode: CompatMode) -> Option<Arc<dyn TextReader>> {
    match reader_with_mode(name, mode)? {
        Reader::Text(reader) => Some(reader),
        Reader::Binary(_) => None,
    }
}

/// Returns the writer for a format name in a conversion mode.
///
/// Compat mode gives the result of [`writer`]. Native mode also knows the
/// names of [`native_writer_names`].
pub fn writer_with_mode(name: &str, mode: CompatMode) -> Option<Writer> {
    if mode.is_native()
        && let Some(writer) = native_writer(name)
    {
        return Some(writer);
    }
    writer(name)
}

/// Writes a document with the native-mode writer of `name`, its default
/// extensions, `extra` and the native features.
///
/// # Errors
///
/// Gives [`Error::UnknownWriter`] for a name with no writer, or the error of the writer.
pub fn write_native(
    doc: &Pandoc,
    name: &str,
    extra: Option<Extension>,
    context: &mut Context,
) -> Result<Output> {
    let writer = writer_with_mode(name, CompatMode::Native)
        .ok_or_else(|| Error::UnknownWriter(name.into()))?;
    let mut options = WriterOptions::default();
    options.extensions = default_extensions(name);
    options.native_features = true;
    if let Some(extension) = extra {
        options.extensions.enable(extension);
    }
    writer.write(doc, &options, context)
}

/// Reads HTML and keeps only the main article (`--main-content`).
///
/// The function forwards to the HTML reader of the `format-html` feature.
///
/// # Errors
///
/// Without the `format-html` feature, the function gives
/// [`weavon_core::Error::UnknownReader`].
pub fn read_html_main_content(
    sources: &Sources,
    options: &ReaderOptions,
    context: &mut Context,
) -> Result<Pandoc> {
    #[cfg(feature = "format-html")]
    return weavon_html_reader::read_html_main_content(sources, options, context);
    #[cfg(not(feature = "format-html"))]
    {
        let _ = (sources, options, context);
        Err(weavon_core::Error::UnknownReader("html".into()))
    }
}

#[cfg(not(feature = "format-markdown"))]
fn native_writer(_name: &str) -> Option<Writer> {
    None
}

fn native_reader(name: &str) -> Option<Reader> {
    match FormatId::from_name(name) {
        #[cfg(feature = "format-markdown")]
        Some(FormatId::Obsidian) => Some(Reader::Text(Arc::new(
            |sources: &Sources, options: &ReaderOptions, context: &mut Context| {
                let source_name = sources
                    .0
                    .first()
                    .map(|source| source.name.clone())
                    .unwrap_or_default();
                weavon_markdown::read_obsidian(&sources.concat(), &source_name, options, context)
            },
        ))),
        #[cfg(all(feature = "format-markdown", feature = "format-html"))]
        Some(FormatId::Notion) => Some(Reader::Binary(Arc::new(NotionReader))),
        #[cfg(feature = "format-html")]
        Some(FormatId::Confluence) => Some(Reader::Binary(Arc::new(ConfluenceReader))),
        #[cfg(feature = "reader-pdf")]
        Some(FormatId::Pdf) => Some(Reader::Binary(Arc::new(PdfReader))),
        _ => None,
    }
}

/// The native `notion` reader.
#[cfg(all(feature = "format-markdown", feature = "format-html"))]
struct NotionReader;

#[cfg(all(feature = "format-markdown", feature = "format-html"))]
impl weavon_core::BinaryReader for NotionReader {
    fn read(&self, bytes: &[u8], options: &ReaderOptions, context: &mut Context) -> Result<Pandoc> {
        crate::importers::notion::read_notion(bytes, options, context)
    }
}

/// The native `confluence` reader.
#[cfg(feature = "format-html")]
struct ConfluenceReader;

#[cfg(feature = "format-html")]
impl weavon_core::BinaryReader for ConfluenceReader {
    fn read(&self, bytes: &[u8], options: &ReaderOptions, context: &mut Context) -> Result<Pandoc> {
        crate::importers::confluence::read_confluence(bytes, options, context)
    }
}

/// The native `pdf` reader (ADR 34 item 6).
#[cfg(feature = "reader-pdf")]
struct PdfReader;

#[cfg(feature = "reader-pdf")]
impl weavon_core::BinaryReader for PdfReader {
    fn read(&self, bytes: &[u8], options: &ReaderOptions, context: &mut Context) -> Result<Pandoc> {
        weavon_pdf::read_pdf(bytes, options, context)
    }
}

#[cfg(feature = "format-markdown")]
fn native_writer(name: &str) -> Option<Writer> {
    if name == FormatId::LlmMarkdown {
        return Some(Writer::Text(Arc::new(TemplateWriter::from_fn(
            weavon_markdown_writer::write_llm_markdown,
        ))));
    }
    if !NATIVE_WRITERS.contains(&name) {
        return None;
    }
    let dialect = SsgDialect::parse(name)?;
    Some(Writer::Text(Arc::new(TemplateWriter(
        move |doc: &Pandoc, options: &WriterOptions, context: &mut Context| -> Result<Text> {
            weavon_markdown_writer::write_ssg_markdown(doc, dialect, options, context)
        },
    ))))
}

/// Returns `true` when `input` starts with `http://` or `https://` in any
/// case, has more text after the scheme, and has no white space or ASCII
/// control character. A file name such as `http://host/a b.md` is a local
/// file.
pub fn is_http_url(input: &str) -> bool {
    if input.contains(|c: char| c.is_ascii_control() || c.is_whitespace()) {
        return false;
    }
    ["http://", "https://"].iter().any(|scheme| {
        input
            .get(..scheme.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(scheme))
            && input.len() > scheme.len()
    })
}

/// The file extensions that <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> maps to a format, checked with the
/// oracle. A digit extension from `.1` to `.9` is `man`.
const EXTENSION_FORMATS: [(&str, &str); 63] = [
    ("adoc", "asciidoc"),
    ("asciidoc", "asciidoc"),
    ("bib", "biblatex"),
    ("context", "context"),
    ("csv", "csv"),
    ("ctx", "context"),
    ("db", "docbook"),
    ("dj", "djot"),
    ("djvu", "djvu"),
    ("doc", "doc"),
    ("docx", "docx"),
    ("dokuwiki", "dokuwiki"),
    ("epub", "epub"),
    ("fb2", "fb2"),
    ("fodt", "fodt"),
    ("htm", "html"),
    ("html", "html"),
    ("icml", "icml"),
    ("ipynb", "ipynb"),
    ("json", "json"),
    ("latex", "latex"),
    ("lhs", "markdown+lhs"),
    ("ltx", "latex"),
    ("markdown", "markdown"),
    ("markua", "markua"),
    ("md", "markdown"),
    ("mdown", "markdown"),
    ("mdwn", "markdown"),
    ("mkd", "markdown"),
    ("mkdn", "markdown"),
    ("ms", "ms"),
    ("muse", "muse"),
    ("native", "native"),
    ("odf", "odf"),
    ("odp", "odp"),
    ("ods", "ods"),
    ("odt", "odt"),
    ("opml", "opml"),
    ("org", "org"),
    ("pdf", "pdf"),
    ("pod", "pod"),
    ("pptx", "pptx"),
    ("ris", "ris"),
    ("roff", "ms"),
    ("rst", "rst"),
    ("rtf", "rtf"),
    ("s5", "s5"),
    ("t2t", "t2t"),
    ("tei", "tei"),
    ("tex", "latex"),
    ("texi", "texinfo"),
    ("texinfo", "texinfo"),
    ("text", "markdown"),
    ("textile", "textile"),
    ("tsv", "tsv"),
    ("txt", "markdown"),
    ("typ", "typst"),
    ("wiki", "mediawiki"),
    ("xhtml", "html"),
    ("xls", "xls"),
    ("xlsx", "xlsx"),
    ("xml", "xml"),
    ("zip", "zip"),
];

/// Returns the format of a file name from its extension, as Pandoc guesses
/// it.
///
/// For an `http://` or `https://` URL, the extension of the URL path counts,
/// with no `?query` and no `#fragment`. A root URL (`http://host` or
/// `http://host/`) is `html`.
pub fn format_from_extension(path: &str) -> Option<&'static str> {
    let path = if is_http_url(path) {
        let path = path.split(['#', '?']).next().unwrap_or(path);
        let after_scheme = path.split_once("://").map_or("", |(_, rest)| rest);
        match after_scheme.find('/').map(|slash| after_scheme.at(slash..)) {
            None | Some("/") => return Some("html"),
            Some(url_path) => url_path,
        }
    } else {
        path
    };
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let extension = name.rsplit_once('.')?.1.to_ascii_lowercase();
    if matches!(extension.as_bytes(), [b'1'..=b'9']) {
        return Some("man");
    }
    EXTENSION_FORMATS
        .iter()
        .find(|(known, _)| *known == extension)
        .map(|&(_, format)| format)
}

/// Returns the format of the file extension of `name` when native mode has
/// a reader for it.
pub fn native_extension_format(name: &str) -> Option<&'static str> {
    format_from_extension(name).filter(|format| {
        let spec = format_spec_with_mode(format, CompatMode::Native);
        reader_with_mode(&spec.name, CompatMode::Native).is_some()
    })
}

/// Returns the reader of an input in native mode when no format is given.
///
/// The file extension decides when native mode has a reader for its format.
/// Else [`native_content_format`] decides. An empty `name` is standard input.
///
/// # Errors
///
/// The refusal of a compound file.
pub fn native_input_format(name: &str, bytes: &[u8]) -> Result<&'static str> {
    match native_extension_format(name) {
        Some(format) => Ok(format),
        None => native_content_format(name, bytes).map(|found| found.format),
    }
}

/// Returns the format of the content of the input `name`. A compound file
/// that no reader takes, for example a `.doc` or `.ppt` file, gets
/// [`weavon_core::cfb::refusal`].
///
/// # Errors
///
/// The refusal of a compound file.
pub fn native_content_format(name: &str, bytes: &[u8]) -> Result<SniffedFormat> {
    if let Some(file) = weavon_core::cfb::sniff(bytes) {
        return Err(weavon_core::cfb::refusal(file, name));
    }
    Ok(weavon_core::sniff_format(bytes))
}

#[cfg(test)]
mod extension_tests {
    use super::{format_from_extension, is_http_url};

    #[test]
    fn extensions_select_formats_as_pandoc_does() {
        for (file, format) in [
            ("a.JSON", Some("json")),
            ("d.d/a.md", Some("markdown")),
            ("a.1", Some("man")),
            ("a.9", Some("man")),
            ("a.0", None),
            ("a.12", None),
            ("a.adoc", Some("asciidoc")),
            ("a.bib", Some("biblatex")),
            ("a.ctx", Some("context")),
            ("a.XHTML", Some("html")),
            ("a.roff", Some("ms")),
            ("a.texi", Some("texinfo")),
            ("a.lhs", Some("markdown+lhs")),
            ("a.DOC", Some("doc")),
            ("a.xls", Some("xls")),
            ("a.djvu", Some("djvu")),
            ("a.zip", Some("zip")),
            ("a.ppt", None),
            ("a.mdtxt", None),
            ("noextension", None),
            ("https://example.com", Some("html")),
            ("https://example.com/", Some("html")),
            ("https://example.com/a.md?x=1.rst#y.tex", Some("markdown")),
        ] {
            assert_eq!(format_from_extension(file), format, "{file}");
        }
    }

    #[test]
    fn detects_http_and_https_urls() {
        assert!(is_http_url("http://example.com"));
        assert!(is_http_url("HTTPS://EXAMPLE.COM/a"));
        assert!(!is_http_url("http://"));
        assert!(!is_http_url("https://"));
        assert!(!is_http_url("http://host/a b.md"));
        assert!(!is_http_url("file:///etc/passwd"));
        assert!(!is_http_url("-"));
    }
}

#[cfg(all(test, feature = "all-formats"))]
mod tests {
    use super::*;

    #[test]
    fn json_is_registered_and_unknown_names_are_not() {
        assert!(matches!(reader("json"), Some(Reader::Text(_))));
        assert!(matches!(writer("json"), Some(Writer::Text(_))));
        assert!(text_reader("json").is_some());
        assert!(reader("nosuch").is_none());
        assert!(text_reader("nosuch").is_none());
        assert!(writer("nosuch").is_none());
    }

    #[test]
    fn native_formats_need_native_mode() {
        for name in native_reader_names() {
            assert!(is_native_only_format(name));
            assert!(reader(name).is_none(), "{name}");
            assert!(reader_with_mode(name, CompatMode::Native).is_some());
            assert!(reader_with_mode(name, CompatMode::Pandoc3_14).is_none());
        }
        for name in native_writer_names() {
            assert!(is_native_only_format(name));
            assert!(writer(name).is_none(), "{name}");
            assert!(
                writer_with_mode(name, CompatMode::Native).is_some(),
                "{name}"
            );
            assert!(writer_with_mode(name, CompatMode::Pandoc3_14).is_none());
        }
        assert!(!is_native_only_format("markdown"));
        for mode in [CompatMode::Native, CompatMode::Pandoc3_14] {
            assert!(text_reader_with_mode("markdown", mode).is_some());
            assert!(writer_with_mode("html", mode).is_some());
            assert!(text_reader_with_mode("docx", mode).is_none());
            assert!(matches!(
                reader_with_mode("docx", mode),
                Some(Reader::Binary(_))
            ));
        }
    }

    #[test]
    fn native_readers_and_writers_convert() {
        let mut context = Context::pure().with_compat(CompatMode::Native);
        let obsidian = text_reader_with_mode("obsidian", CompatMode::Native).unwrap();
        let doc = obsidian
            .read(
                &Sources::from_text("> [!tip] Title\n> Body\n"),
                &ReaderOptions::default(),
                &mut context,
            )
            .unwrap();
        assert!(weavon_ast::callout::Callout::from_block(&doc.blocks[0]).is_some());
        for name in native_writer_names() {
            let writer = writer_with_mode(name, CompatMode::Native).unwrap();
            let out = writer
                .write(&doc, &WriterOptions::default(), &mut context)
                .unwrap()
                .into_bytes();
            let text = String::from_utf8(out).unwrap();
            assert!(text.contains("Body"), "{name}: {text}");
        }
        let llm = writer_with_mode("llm-markdown", CompatMode::Native).unwrap();
        let out = llm
            .write(&doc, &WriterOptions::default(), &mut context)
            .unwrap();
        assert!(
            String::from_utf8(out.into_bytes())
                .unwrap()
                .contains("> [!TIP]")
        );
    }

    #[cfg(feature = "reader-pdf")]
    #[test]
    fn the_pdf_reader_is_native_only_and_binary() {
        assert!(native_reader_names().contains(&"pdf"));
        assert!(is_native_only_format("pdf"));
        assert!(reader_with_mode("pdf", CompatMode::Pandoc3_14).is_none());
        let Some(Reader::Binary(pdf)) = reader_with_mode("pdf", CompatMode::Native) else {
            panic!("pdf is not a binary reader in native mode");
        };
        assert_eq!(format_spec_with_mode("pdf", CompatMode::Native).name, "pdf");
        let mut context = Context::pure().with_compat(CompatMode::Native);
        let error = pdf
            .read(b"not a pdf", &ReaderOptions::default(), &mut context)
            .unwrap_err();
        assert!(matches!(error, weavon_core::Error::Parse(_)), "{error:?}");
    }
}
