//! Reading one document for a subcommand, in native mode.
//!
//! The input format is `-f`, else the file extension, else the result of
//! content sniffing. The native steps of the conversion run after the
//! reader: `x_include`, `x_crossref`, and the clean tree of `--clean`.

use weavon::ast::Pandoc;
use weavon::crossref::{CrossrefOptions, chapters_from_meta, resolve_crossrefs};
use weavon::include::{IncludeOptions, expand_includes};
use weavon::rag::{clean_ast_for_llm, resolve_relative_urls};
use weavon::shared::IntoText;
use weavon::{
    CompatMode, Context, Error, Extension, Extensions, FormatId, FormatSpec, Reader, ReaderOptions,
    Result, SniffedFormat, Source, SourceMap, Sources, formats,
};

use crate::convert::decode;

/// How to read a document.
#[derive(Debug, Clone, Default)]
pub(super) struct LoadOptions {
    /// The input format with extension changes, for example `markdown+x_include`.
    pub(super) from: Option<String>,
    /// HTML input keeps only the main article.
    pub(super) main_content: bool,
    /// Cleans the tree for a language model.
    pub(super) clean: bool,
    /// The base URL of relative links and images.
    pub(super) base_url: Option<String>,
    pub(super) password: weavon::Password,
    pub(super) quiet: bool,
}

/// A document and the facts of its read.
pub(super) struct Loaded {
    /// The document after the native steps.
    pub(super) doc: Pandoc,
    /// The input format.
    pub(super) format: String,
    /// The sniffer result, when the format came from the content.
    pub(super) sniffed: Option<SniffedFormat>,
    /// The reader extensions.
    pub(super) extensions: Extensions,
    /// The text of a text input.
    pub(super) text: Option<String>,
}

/// Returns a context in native mode with the nesting limit of the program.
pub(super) fn native_context() -> Context {
    let offline = crate::native::offline_from_env();
    let host = weavon::GuardedNativeHost::for_mode(CompatMode::Native, offline, &[]);
    let mut context = Context::new(Box::new(host));
    context.set_compat_mode(CompatMode::Native);
    context.limits.max_nesting_depth = crate::CLI_MAX_NESTING_DEPTH;
    context
}

/// Returns `true` for standard input: no path or `-`.
pub(super) fn is_stdin(path: Option<&str>) -> bool {
    path.is_none_or(|path| path == "-")
}

/// Reads the bytes of a file, or of standard input, up to the input size
/// limit of the context.
pub(super) fn read_bytes(path: Option<&str>, context: &mut Context) -> Result<Vec<u8>> {
    let limit = usize::try_from(context.limits.max_input_size).unwrap_or(usize::MAX);
    match path.filter(|_| !is_stdin(path)) {
        Some(path) => context
            .host()
            .read_file_limited(path, limit)
            .map_err(|error| crate::native::hints::native_io_error(path, &error)),
        None => crate::convert::read_stdin_limited(context.limits.max_input_size),
    }
}

/// Reads a document from a file or from standard input.
pub(super) fn load(
    path: Option<&str>,
    options: &LoadOptions,
    context: &mut Context,
) -> Result<Loaded> {
    let bytes = read_bytes(path, context)?;
    let name = path.filter(|_| !is_stdin(path)).unwrap_or_default();
    let loaded = load_bytes(&bytes, name, options, context)?;
    if !options.quiet {
        note_diagnostics(context);
    }
    Ok(loaded)
}

/// Reads a document from bytes. `name` is the file name, or empty for
/// standard input.
pub(super) fn load_bytes(
    bytes: &[u8],
    name: &str,
    options: &LoadOptions,
    context: &mut Context,
) -> Result<Loaded> {
    let mode = CompatMode::Native;
    let mut sniffed = None;
    let spec = match &options.from {
        Some(spec) => spec.clone(),
        None => match formats::native_extension_format(name) {
            Some(format) => format.to_owned(),
            None => {
                let found = formats::native_content_format(name, bytes)?;
                sniffed = Some(found);
                found.format.to_owned()
            }
        },
    };
    let spec =
        crate::convert::native_format_spec(&spec).unwrap_or_else(|| FormatSpec::parse(&spec));
    let extensions = spec.extensions_with_mode(mode)?;
    let format = spec.name.clone();
    let reader = formats::reader_with_mode(&format, mode)
        .ok_or_else(|| Error::UnknownReader(format.clone()))?;
    let mut reader_options = ReaderOptions::default();
    reader_options.extensions = extensions;
    reader_options.native_features = true;
    reader_options.password = options.password.clone();
    let mut text = None;
    let mut doc = match reader {
        Reader::Binary(reader) => reader.read(bytes, &reader_options, context)?,
        Reader::Text(reader) => {
            let content = decode(name, bytes, context)?;
            let sources = Sources(vec![Source {
                name: name.into_text(),
                text: content.as_str().into_text(),
            }]);
            text = Some(content);
            if context.source_map().is_empty() {
                *context.source_map_mut() = SourceMap::from_sources(&sources);
            }
            if options.main_content && format == FormatId::Html {
                formats::read_html_main_content(&sources, &reader_options, context)?
            } else {
                reader.read(&sources, &reader_options, context)?
            }
        }
    };
    let read_blocks = (!context.span_table().is_empty()).then(|| doc.blocks.clone());
    if reader_options.extensions.contains(Extension::XInclude) {
        let include = IncludeOptions {
            source_file: (!name.is_empty()).then(|| name.to_owned()),
            reader_options: reader_options.clone(),
            ..IncludeOptions::default()
        };
        expand_includes(&mut doc, &include, context)?;
    }
    if reader_options.extensions.contains(Extension::XCrossref) {
        let crossref = CrossrefOptions {
            chapters: chapters_from_meta(&doc.meta),
            ..CrossrefOptions::default()
        };
        resolve_crossrefs(&mut doc, &crossref, context)?;
    }
    if options.clean {
        clean_ast_for_llm(&mut doc, options.base_url.as_deref());
    } else if let Some(base) = &options.base_url {
        resolve_relative_urls(&mut doc, base);
    }
    if let Some(read_blocks) = read_blocks {
        context.span_table_mut().follow(&read_blocks, &doc.blocks);
    }
    Ok(Loaded {
        doc,
        format: format.into_string(),
        sniffed,
        extensions: reader_options.extensions,
        text,
    })
}

/// Returns the kind of each top-level block.
/// Writes the output to a file, or to standard output for no path or `-`.
pub(super) fn write_output(path: Option<&str>, bytes: &[u8]) -> Result<()> {
    match path.filter(|path| *path != "-") {
        Some(path) => {
            if let Some(parent) = std::path::Path::new(path).parent()
                && !parent.as_os_str().is_empty()
            {
                std::fs::create_dir_all(parent).map_err(|error| {
                    weavon::error::io_error(&parent.to_string_lossy(), "createDirectory", &error)
                })?;
            }
            std::fs::write(path, bytes)
                .map_err(|error| weavon::error::io_error(path, "withFile", &error))
        }
        None => crate::write_stdout(bytes),
    }
}

/// Writes a line to standard error. A failed write does not stop the
/// subcommand.
pub(super) fn note(text: &str) {
    let _ = crate::stderr::text(&weavon::ast::join_text!(text, "\n"));
}

pub(super) fn note_diagnostics(context: &Context) {
    if !context.diagnostics().is_empty() {
        note(
            weavon::render_human(context.diagnostics(), context.source_map(), false)
                .as_str()
                .trim_end(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_native_context_refuses_private_and_metadata_addresses() {
        if crate::native::offline_from_env() {
            return;
        }
        let mut context = native_context();
        for url in [
            "http://169.254.169.254/latest/meta-data/",
            "http://127.0.0.1:9/",
        ] {
            let request = weavon::FetchRequest::new(url, &[]);
            let error = context.host().fetch(&request).unwrap_err();
            assert!(
                error.to_string().contains("not a public address"),
                "{error}"
            );
        }
    }
}
