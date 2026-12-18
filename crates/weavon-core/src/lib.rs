//! Shared contracts for Weavon readers and writers.
//!
//! A reader turns input into a [`weavon_ast::Pandoc`] document. A writer turns
//! a document into output. Both get their options from this crate and do all
//! input, output and logging through a [`Context`].
//!
//! The coordinator of the project owns this crate. A reader or a writer must
//! not change the types here. See `docs/ARCHITECTURE.md`.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::disallowed_methods))]

mod bwt;
pub mod byte_source;
pub mod cfb;
pub mod compat;
mod context;
pub mod control;
pub mod diagnostics;
mod encoding;
pub mod error;
mod extensions;
#[rustfmt::skip]
mod extensions_data;
mod format;
mod format_id;
mod json;
pub mod locator;
mod logging;
pub mod memory;
pub mod office_shadow;
pub mod options;
pub mod pack;
pub mod revision;
pub mod search_path;
pub mod shared;
pub mod sniff;
pub mod spans;
pub mod spine;

pub use bwt::decompress_bwt;
pub use compat::CompatMode;
pub use context::{
    Accounts, AddressPolicy, CapabilityPolicy, CommonState, ConfiguredNativeHost, Context,
    ConversionLimits, DependencyLog, EntryAccess, FetchRequest, FetchResponse, GuardedNativeHost,
    Host, LOCAL_SERVER_INPUT, LentHost, Limits, LocalResource, MediaBag, MediaItem, NativeHost,
    NetworkGuard, NetworkPolicy, PathKind, PathTimes, PolicyHost, Principal, ProcessOutput,
    ProcessRequest, PureHost, ReadDigest, RecordingHost, ScopedNativeHost, StandardStream,
    StartGuard, StartRefusal, TemplateBody, Term, Timestamp, TranslationLoader, UnixAccounts,
    UnixEntry, UnixGroup, WindowsAccount, WindowsAccounts, WindowsEntry, WindowsGrant, XmlMemory,
    canonicalize_real_path, check_address, effective_address_policy, find_on_absolute_path,
    follow_redirects, invalid_scheme_message, is_safe_media_segment, local_resource,
    open_regular_nofollow, read_real_file_limited, read_regular_nofollow_file, resolve_redirect,
    resolve_resource_url, set_stream_writer, write_real_media_file,
};
pub use control::{CancelToken, ProgressEvent, ProgressSink, Stage};
pub use diagnostics::{
    Diagnostic, DiagnosticEntry, DiagnosticFix, DiagnosticFormat, FixKind, LabeledSpan, Paint,
    Severity, TerminalText, did_you_mean, render_diagnostics_envelope, render_human, render_json,
    render_sarif, render_terminal, terminal_bytes, terminal_text,
};
pub use encoding::{DecodeTextError, DecodedText, TextEncoding, decode_text};
pub use error::{DEADLINE_MESSAGE, Error, Result, Uncaught};
pub use extensions::{
    Extension, Extensions, FormatSpec, NATIVE_EXTENSIONS, default_extensions, format_extensions,
    supported_extensions, supported_extensions_for_mode,
};
pub use extensions_data::{ALL_EXTENSIONS, FORMAT_EXTENSIONS, FormatExtensions};
pub use format::{
    BinaryReader, BinaryWriter, Output, Reader, Source, Sources, TemplateWriter, TextReader,
    TextWriter, TextWriterFn, Writer,
};
pub use format_id::{FormatId, ParseFormatIdError};
pub use logging::{LogMessage, SourcePos, Verbosity};
pub use office_shadow::{
    BlockHash, OfficeFamily, OfficeShadow, SlideShadow, SourcePackage, hash_block,
};
pub use options::{
    CaptionPosition, CiteMethod, HighlightMethod, HtmlMathMethod, IpynbOutput, LoadedFile,
    ObfuscationMethod, Password, ReaderOptions, ReferenceLocation, TopLevelDivision, TrackChanges,
    WrapOption, WriterOptions,
};
pub use sniff::{
    SniffConfidence, SniffedFormat, input_not_text_error, is_binary_input, sniff_format,
};
pub use spans::{
    ByteSpan, FileId, IncludeOrigin, LineCol, LineIndex, NodeKind, NodePath, SourceMap,
    SourceRange, SourceSpan, SpanRecorder, SpanTable,
};
pub use weavon_ast::Text;
/// Template parser, compiler and renderer.
pub use weavon_templates as templates;

/// The Pandoc version that Weavon is compatible with.
pub const PANDOC_VERSION: &str = "3.14";

/// Compiles the built-in default template for `writer` using embedded template
/// data, returning `Ok(None)` when the format has no default template.
pub fn compile_default_template(
    writer: &str,
    max_depth: usize,
) -> Result<Option<weavon_templates::Template>> {
    let Some(source) = weavon_data::default_template(writer) else {
        return Ok(None);
    };
    let mut load = |path: &str| -> Result<String> {
        let name = path.rsplit('/').next().unwrap_or(path);
        weavon_data::data_file(&weavon_ast::join_text!("templates/", name))
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
            .map(str::to_owned)
            .ok_or_else(|| Error::CouldNotFindDataFile(path.into()))
    };
    let name = weavon_ast::join_text!("templates/default.", writer);
    weavon_templates::Template::compile(&name, source, max_depth, &mut load)
        .map(Some)
        .map_err(|error| match error {
            weavon_templates::CompileError::Partial(error) => error,
            other => Error::Template(format!("{other}").into()),
        })
}
