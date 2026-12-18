use std::io::Read;
use weavon::shared::IntoText;

use weavon::ast::walk::{VisitorMut, walk_mut};
use weavon::ast::{Attr, Block, Inline, Pandoc};
use weavon::{
    Context, DecodeTextError, Error, Extension, FormatId, FormatSpec, LogMessage, Reader,
    ReaderOptions, Result, Source, Sources, Text, formats,
};

use super::format_from_extension;
use crate::lua::ScriptKind;
use crate::settings::Settings;
use weavon::shared::percent_decode;

pub(super) fn extension_of(path: &str) -> String {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    name.rsplit_once('.')
        .map_or(String::new(), |(_, ext)| weavon::ast::join_text!(".", ext))
}

/// Picks the input format from the first input file name with a known
/// extension, or the default with a warning that names each extension.
/// Standard input alone (`-` or no file) takes the default without a warning.
pub(super) fn guess_format(inputs: &[String], default: &str, context: &mut Context) -> String {
    if inputs.is_empty() || inputs == ["-"] {
        return default.to_owned();
    }
    let native = context.compat_mode().is_native();
    let by_extension = inputs.iter().find_map(|path| {
        if native {
            weavon::formats::native_extension_format(path)
        } else {
            format_from_extension(path)
        }
    });
    if let Some(format) = by_extension {
        return format.to_owned();
    }
    if native
        && inputs
            .iter()
            .all(|path| path != "-" && !std::path::Path::new(path).exists())
    {
        return default.to_owned();
    }
    context.report(LogMessage::CouldNotDeduceFormat(
        inputs
            .iter()
            .map(|path| extension_of(path).into_text())
            .collect(),
        default.into_text(),
    ));
    default.to_owned()
}

/// Picks the output format from the output file name. Pandoc prints the
/// warning for an unknown extension but does not put it in the log.
pub(super) fn guess_output_format(path: Option<&str>, context: &mut Context) -> String {
    let Some(path) = path.filter(|p| *p != "-") else {
        return "html".to_owned();
    };
    if let Some(format) = format_from_extension(path) {
        return format.to_owned();
    }
    let message =
        LogMessage::CouldNotDeduceFormat(vec![extension_of(path).into_text()], "html".into_text());
    if !context.shows_messages() {
        // The machine-readable diagnostics take the message from the log.
        context.report(message);
    } else if message.level() <= context.state.verbosity {
        let _ = crate::stderr::text(&message.render());
    }
    "html".to_owned()
}

/// Parses a format specification and checks its name syntax.
pub(super) fn format_spec(spec: &str) -> Result<FormatSpec> {
    let unexpected = match spec.chars().next() {
        None => Some("end of input".to_owned()),
        Some(c @ ('+' | '-')) => Some(weavon::ast::join_text!("'", c, "'")),
        Some(_) => None,
    };
    if let Some(unexpected) = unexpected {
        return Err(Error::Format(
            weavon::ast::join_text!(
                "Error parsing format '",
                spec,
                "': (line 1, column 1):\nunexpected ",
                unexpected
            )
            .into_text(),
        ));
    }
    Ok(FormatSpec::parse(spec))
}

/// Parses a format specification in a mode. A native format name has a
/// `-` (`llm-markdown`), so native mode reads such a name before the
/// extension changes.
pub(crate) fn format_spec_with_mode(spec: &str, mode: weavon::CompatMode) -> Result<FormatSpec> {
    if mode.is_native()
        && let Some(native) = native_format_spec(spec)
    {
        return Ok(native);
    }
    format_spec(spec)
}

/// Returns the specification of a native format name with its extension
/// changes, for example `docusaurus-mdx+x_mdx_safe`.
pub(crate) fn native_format_spec(spec: &str) -> Option<FormatSpec> {
    formats::native_format_spec(spec)
}

/// Changes each tab to spaces up to the next tab stop.
///
/// Returns `None` when the result would be longer than `max_len` bytes. Pandoc
/// runs out of memory for such a tab stop.
pub fn expand_tabs(text: &str, tab_stop: usize, max_len: usize) -> Option<String> {
    if tab_stop == 0 || !text.contains('\t') {
        return Some(text.to_owned());
    }
    expand_tab_stops(text, tab_stop, max_len)
}

/// Expands the tabs as [`expand_tabs`] does. Text without a tab needs no copy.
fn expand_tabs_owned(text: String, tab_stop: usize, max_len: usize) -> Option<String> {
    if tab_stop == 0 || !text.contains('\t') {
        return Some(text);
    }
    expand_tab_stops(&text, tab_stop, max_len)
}

fn expand_tab_stops(text: &str, tab_stop: usize, max_len: usize) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut column = 0;
    for c in text.chars() {
        match c {
            '\t' => {
                let spaces = tab_stop - column % tab_stop;
                if out
                    .len()
                    .checked_add(spaces)
                    .is_none_or(|len| len > max_len)
                {
                    return None;
                }
                out.extend(std::iter::repeat_n(' ', spaces));
                column += spaces;
            }
            '\n' => {
                out.push(c);
                column = 0;
            }
            _ => {
                out.push(c);
                column += 1;
            }
        }
    }
    Some(out)
}

/// Decodes the bytes of a text input. Compat mode reads UTF-8, else rejects
/// binary data with [`Error::InputNotText`] or falls back to Latin-1. Native
/// mode detects the encoding with [`weavon::decode_text`].
pub fn decode(name: &str, bytes: &[u8], context: &mut Context) -> Result<String> {
    decode_owned(name, bytes.to_vec(), context)
}

/// Decodes a text input as [`decode`] does. Valid UTF-8 needs no copy.
pub(crate) fn decode_owned(name: &str, bytes: Vec<u8>, context: &mut Context) -> Result<String> {
    let source = if name.is_empty() { "input" } else { name };
    let mut text = if context.compat_mode().is_native() {
        let decoded = weavon::decode_text(bytes).map_err(|error| match error {
            DecodeTextError::Binary => weavon::input_not_text_error(name),
            error => Error::Parse(weavon::ast::join_text!(source, ": ", error).into_text()),
        })?;
        if let Some(warning) = decoded.warning(source) {
            context.emit_diagnostic(warning);
            let shows = context.shows_messages();
            context.set_show_messages(false);
            context.report(LogMessage::NotUtf8Encoded(source.into_text()));
            context.set_show_messages(shows);
        }
        decoded.text
    } else {
        match String::from_utf8(bytes) {
            Ok(mut text) => {
                if text.starts_with('\u{feff}') {
                    text.drain(..'\u{feff}'.len_utf8());
                }
                text
            }
            Err(error) => {
                if weavon::is_binary_input(error.as_bytes()) {
                    return Err(weavon::input_not_text_error(name));
                }
                context.report(LogMessage::NotUtf8Encoded(source.into_text()));
                error.as_bytes().iter().map(|&b| char::from(b)).collect()
            }
        }
    };
    if text.contains('\r') {
        text.retain(|c| c != '\r');
    }
    Ok(text)
}

/// Reads up to `max_bytes` from `reader`, reading at most `max_bytes + 1` bytes
/// before rejecting oversized inputs without buffering the entire stream.
pub(crate) fn read_reader_limited(
    reader: impl std::io::Read,
    max_bytes: u64,
    label: &str,
) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| crate::io_err_fmt(format_args!("{label}: {error}")))?;
    if bytes.len() as u64 > max_bytes {
        return Err(crate::io_err_fmt(format_args!(
            "{label}: the input is larger than {max_bytes} bytes"
        )));
    }
    Ok(bytes)
}

/// Reads standard input up to `max_bytes` bytes.
pub(crate) fn read_stdin_limited(max_bytes: u64) -> Result<Vec<u8>> {
    read_reader_limited(std::io::stdin(), max_bytes, "<stdin>")
}

/// One raw input read from a local file, standard input, or an HTTP(S) URL.
#[derive(Debug)]
pub(super) struct RawInput {
    pub(super) name: String,
    pub(super) bytes: Vec<u8>,
    pub(super) content_type: Option<String>,
}

/// Default cap on a single HTTP(S) input body fetched from the command line
/// (64 MiB) so an endless or oversized response cannot exhaust memory.
pub(super) const MAX_HTTP_INPUT_BYTES: u64 = 64 << 20;

/// Extracts the `charset` parameter value from an HTTP `Content-Type` header.
///
/// Compatibility mode keeps surrounding quotes verbatim (matching <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->,
/// which rejects `charset="utf-8"` with exit 94 `Unsupported charset '"UTF-8"'`).
/// Native mode strips surrounding double quotes.
fn parse_charset(content_type: &str, strip_quotes: bool) -> Option<&str> {
    for param in content_type.split(';').skip(1) {
        let Some((key, value)) = param.split_once('=') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("charset") {
            let value = value.trim();
            let value = if strip_quotes {
                value
                    .strip_prefix('"')
                    .and_then(|rest| rest.strip_suffix('"'))
                    .unwrap_or(value)
                    .trim()
            } else {
                value
            };
            if !value.is_empty() {
                return Some(value);
            }
        }
    }
    None
}

/// Decodes a text input, honoring an explicit HTTP `Content-Type` `charset`
/// parameter (`UTF-8` strict, `ISO-8859-1` Latin-1, any other -> exit 94)
/// when present, and otherwise delegating to [`decode_owned`].
pub(crate) fn decode_input(
    name: &str,
    bytes: Vec<u8>,
    content_type: Option<&str>,
    context: &mut Context,
) -> Result<String> {
    let strip_quotes = context.compat_mode().is_native();
    let Some(charset) = content_type.and_then(|ct| parse_charset(ct, strip_quotes)) else {
        return decode_owned(name, bytes, context);
    };
    let mut text = if charset.eq_ignore_ascii_case("utf-8") {
        check_utf8(name, &bytes)?;
        let mut text = String::from_utf8(bytes).map_err(|error| {
            let utf8_err = error.utf8_error();
            utf8_decoding_error(name, error.as_bytes(), utf8_err)
        })?;
        if text.starts_with('\u{feff}') {
            text.drain(..'\u{feff}'.len_utf8());
        }
        text
    } else if charset.eq_ignore_ascii_case("iso-8859-1") {
        bytes.into_iter().map(char::from).collect()
    } else {
        return Err(Error::UnsupportedCharset(
            weavon::ast::join_text!("'", charset.to_ascii_uppercase(), "'").into_text(),
        ));
    };
    if text.contains('\r') {
        text.retain(|c| c != '\r');
    }
    Ok(text)
}

/// Fetches an HTTP or HTTPS input URL through `context.host().fetch`,
/// applying `context.state.request_headers`, size limits, redirects, and
/// deadline/timeout bounds.
pub(super) fn fetch_input_url(
    url: &str,
    context: &mut Context,
) -> Result<(Vec<u8>, Option<String>)> {
    if url.contains(|c: char| c.is_ascii_control() || c.is_whitespace()) {
        return Err(Error::Http {
            url: url.into_text(),
            message: "URL contains whitespace or control characters".into_text(),
        });
    }
    context.report(LogMessage::Fetching(url.into_text()));
    let wire_url = url.split('#').next().unwrap_or(url);
    let mut headers = context.state.request_headers.clone();
    if !headers
        .iter()
        .any(|(name, _)| name.trim().eq_ignore_ascii_case("user-agent"))
        && !context.compat_mode().is_native()
    {
        headers.push((
            "User-Agent".into_text(),
            weavon::ast::join_text!("pandoc/", weavon::PANDOC_VERSION).into_text(),
        ));
    }
    let max_bytes = context.limits.max_input_size.min(MAX_HTTP_INPUT_BYTES);
    let mut request = weavon::FetchRequest::new(wire_url, &headers);
    request.max_bytes = max_bytes;
    request.timeout = None;
    let idle_timeout = if context.compat_mode().is_native() {
        weavon::FetchRequest::NATIVE_IDLE_TIMEOUT
    } else {
        weavon::FetchRequest::DEFAULT_IDLE_TIMEOUT
    };
    if let Some(deadline) = context.deadline() {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            return Err(Error::Timeout);
        }
        request.timeout = Some(remaining);
    }
    let response = context
        .host()
        .fetch_with_idle(&request, Some(idle_timeout))
        .map_err(|err| match err {
            Error::Http { message, .. } => Error::Http {
                url: url.into_text(),
                message,
            },
            other => other,
        })?;
    if !response.is_success() {
        return Err(Error::Http {
            url: url.into_text(),
            message: weavon::ast::join_text!("HTTP status ", response.status).into_text(),
        });
    }
    Ok((response.body, response.content_type.map(Text::into_string)))
}

/// Reads the input files (local files, standard input, or HTTP(S) URLs).
/// An empty list or `-` is standard input. `stdin_bytes` holds standard input
/// when the caller read it before.
pub(super) fn read_inputs(
    inputs: &[String],
    mut stdin_bytes: Option<Vec<u8>>,
    context: &mut Context,
) -> Result<Vec<RawInput>> {
    let mut stdin_used = false;
    let mut out = Vec::new();
    let max_bytes = context.limits.max_input_size;
    let max_file_bytes = usize::try_from(max_bytes).unwrap_or(usize::MAX);
    let names: Vec<String> = if inputs.is_empty() {
        vec!["-".to_owned()]
    } else {
        inputs.to_vec()
    };
    for path in names {
        if path == "-" {
            if stdin_used {
                return Err(crate::io_err(
                    "<stdin>: hGetBuf: illegal operation (handle is closed)",
                ));
            }
            stdin_used = true;
            let bytes = match stdin_bytes.take() {
                Some(bytes) => bytes,
                None => read_stdin_limited(max_bytes)?,
            };
            out.push(RawInput {
                name: String::new(),
                bytes,
                content_type: None,
            });
        } else if super::is_http_url(&path) {
            let (bytes, content_type) = fetch_input_url(&path, context)?;
            out.push(RawInput {
                name: path,
                bytes,
                content_type,
            });
        } else {
            let mode = context.compat_mode();
            let bytes = context
                .host()
                .read_file_limited(&path, max_file_bytes)
                .map_err(|error| {
                    crate::native::hints::io_error_for_mode(mode, &path, "withBinaryFile", &error)
                })?;
            out.push(RawInput {
                name: path,
                bytes,
                content_type: None,
            });
        }
    }
    Ok(out)
}

/// The readers that get the tabs of the input unchanged.
pub(super) fn keeps_tabs(reader: &str) -> bool {
    matches!(
        FormatId::from_name(reader),
        Some(FormatId::T2t | FormatId::Man | FormatId::Tsv | FormatId::Mdoc)
    )
}

/// Builds the reader options from the settings.
pub(super) fn reader_options(
    settings: &Settings,
    extensions: weavon::Extensions,
    standalone: bool,
) -> ReaderOptions {
    let mut options = ReaderOptions::default();
    options.extensions = extensions;
    // With `--toc`, the `pandoc` command turns on `auto_identifiers`. `pandoc-server` does not.
    if settings.toc {
        options.extensions.enable(Extension::AutoIdentifiers);
    }
    options.native_features = settings.native.mode.is_native();
    options.preserve_yaml_types = options.native_features && settings.native.preserve_yaml_types;
    if let Some(given) = &settings.native.password {
        options.password = given.password.clone();
    }
    options.standalone = standalone;
    options.columns = settings.columns;
    options.tab_stop = settings.tab_stop;
    options.indented_code_classes = settings
        .indented_code_classes
        .iter()
        .map(|s| s.as_str().into_text())
        .collect();
    options.default_image_extension = settings.default_image_extension.as_str().into_text();
    options.track_changes = settings.track_changes;
    options.strip_comments = settings.strip_comments;
    options.typst_inputs = settings
        .typst_inputs
        .iter()
        .map(|(k, v)| (k.as_str().into_text(), v.as_str().into_text()))
        .collect();
    options.ipynb_output = settings.ipynb_output;
    options
}

/// Returns the error of Pandoc for a file NAME whose bytes are not UTF-8.
pub(crate) fn check_utf8(name: &str, bytes: &[u8]) -> Result<()> {
    let Err(error) = std::str::from_utf8(bytes) else {
        return Ok(());
    };
    Err(utf8_decoding_error(name, bytes, error))
}

pub(super) fn utf8_decoding_error(name: &str, bytes: &[u8], error: std::str::Utf8Error) -> Error {
    let offset = utf8_error_offset(bytes, error.valid_up_to());
    Error::Utf8Decoding {
        source: weavon::ast::join_text!("'", name, "'").into_text(),
        offset: offset as u64,
        byte: bytes.get(offset).copied().unwrap_or(0),
    }
}

/// Returns the offset that Pandoc names in a UTF-8 error: the first byte that
/// does not continue the sequence of the lead byte at `valid`, or the lead
/// byte itself when it cannot start a sequence or the input ends.
pub(super) fn utf8_error_offset(bytes: &[u8], valid: usize) -> usize {
    let Some(&lead) = bytes.get(valid) else {
        return valid;
    };
    // The length of the sequence and the range of its second byte (Unicode table 3-7).
    let (length, second) = match lead {
        0xC2..=0xDF => (2, 0x80..=0xBF),
        0xE0 => (3, 0xA0..=0xBF),
        0xED => (3, 0x80..=0x9F),
        0xE1..=0xEF => (3, 0x80..=0xBF),
        0xF0 => (4, 0x90..=0xBF),
        0xF4 => (4, 0x80..=0x8F),
        0xF1..=0xF3 => (4, 0x80..=0xBF),
        _ => return valid,
    };
    for offset in valid + 1..valid + length {
        let permitted = if offset == valid + 1 {
            second.clone()
        } else {
            0x80..=0xBF
        };
        match bytes.get(offset) {
            Some(byte) if permitted.contains(byte) => {}
            Some(_) => return offset,
            None => return valid,
        }
    }
    valid
}

fn file_scope_prefix(path: &str) -> Text {
    let name = Inline::Str(path.replace('/', "__").into_text());
    weavon::shared::auto_identifier(&[name], weavon::Extensions::default())
}

struct FileScope<'a> {
    prefix: &'a str,
    paths: &'a [(Text, Text)],
}

impl FileScope<'_> {
    fn prefix_id(&self, attr: &mut Attr) {
        if !self.prefix.is_empty() && !attr.id.is_empty() {
            attr.id = weavon::ast::join_text!(self.prefix, "__", attr.id).into_text();
        }
    }

    fn rewrite_target(&self, url: &mut Text) {
        let (path, id) = url.split_once('#').unwrap_or((url, ""));
        let decoded;
        let prefix = if path.is_empty() {
            self.prefix
        } else {
            decoded = percent_decode(path);
            if let Some((_, prefix)) = self.paths.iter().rfind(|(k, _)| k.as_str() == decoded) {
                prefix
            } else {
                return;
            }
        };
        let id = percent_decode(id);
        *url = match (prefix.is_empty(), id.is_empty()) {
            (true, _) => weavon::ast::join_text!("#", id).into_text(),
            (_, true) => weavon::ast::join_text!("#", prefix).into_text(),
            _ => weavon::ast::join_text!("#", prefix, "__", id).into_text(),
        };
    }
}

impl VisitorMut for FileScope<'_> {
    fn block(&mut self, block: &mut Block) {
        match block {
            Block::Header(b) => {
                let (_, attr, _) = &mut **b;
                self.prefix_id(attr);
            }
            Block::Div(b) => {
                let (attr, _) = &mut **b;
                self.prefix_id(attr);
            }
            Block::CodeBlock(b) => {
                let (attr, _) = &mut **b;
                self.prefix_id(attr);
            }
            Block::Table(table) => self.prefix_id(&mut table.attr),
            _ => {}
        }
    }

    fn inline(&mut self, inline: &mut Inline) {
        match inline {
            Inline::Span(b) => {
                let (attr, _) = &mut **b;
                self.prefix_id(attr)
            }
            Inline::Code(b) => {
                let (attr, _) = &mut **b;
                self.prefix_id(attr)
            }
            Inline::Link(b) | Inline::Image(b) => {
                let (attr, _, target) = &mut **b;
                self.prefix_id(attr);
                self.rewrite_target(&mut target.url);
            }
            _ => {}
        }
    }
}

/// Returns the input files: the files of the defaults files first, then the
/// files of the command line, as Pandoc reads them.
pub(super) fn input_files(settings: &Settings, positional: Vec<String>) -> Vec<String> {
    let mut inputs = settings.input_files.clone().unwrap_or_default();
    if !settings.ignore_args {
        inputs.extend(positional);
    }
    inputs
}

pub(super) enum InputReader {
    Text(ReaderSource<dyn weavon::TextReader>),
    Binary(ReaderSource<dyn weavon::BinaryReader>),
}

pub(super) enum ReaderSource<R: ?Sized> {
    Builtin(std::sync::Arc<R>),
    Script(crate::lua::CustomScript, Vec<Text>),
}

impl ReaderSource<dyn weavon::TextReader> {
    fn read_text(
        &mut self,
        sources: &Sources,
        options: &ReaderOptions,
        context: &mut Context,
    ) -> Result<Pandoc> {
        match self {
            Self::Builtin(reader) => reader.read(sources, options, context),
            Self::Script(script, names) => script.read_text(sources, options, names, context),
        }
    }
}

impl InputReader {
    pub(super) fn is_builtin(&self) -> bool {
        matches!(
            self,
            InputReader::Text(ReaderSource::Builtin(_))
                | InputReader::Binary(ReaderSource::Builtin(_))
        )
    }

    pub(super) fn select(
        from_spec: &FormatSpec,
        settings: &Settings,
        data_dir: &str,
        context: &mut Context,
    ) -> Result<(Self, weavon::Extensions)> {
        Ok(if formats::is_lua_script(&from_spec.name) {
            let defaults = (ReaderOptions::default(), weavon::WriterOptions::default());
            let script_options = crate::lua::Options {
                reader: &defaults.0,
                writer: &defaults.1,
            };
            let script = crate::lua::load_custom(
                &from_spec.name,
                settings,
                data_dir,
                script_options,
                context,
            )?;
            let kind = script.reader_kind()?;
            let (names, known) = script.extensions(from_spec)?;
            let reader = match kind {
                ScriptKind::Text => InputReader::Text(ReaderSource::Script(script, names)),
                ScriptKind::Binary => InputReader::Binary(ReaderSource::Script(script, names)),
            };
            (reader, known)
        } else {
            let mode = settings.native.mode;
            let reader = formats::reader_with_mode(&from_spec.name, mode)
                .ok_or(Error::UnknownReader(from_spec.name.clone()))?;
            let reader = match reader {
                // `--main-content` keeps only the main article of HTML (ADR 34 item 6).
                Reader::Text(_)
                    if mode.is_native()
                        && settings.native.main_content
                        && from_spec.name == FormatId::Html =>
                {
                    let main: std::sync::Arc<dyn weavon::TextReader> = std::sync::Arc::new(
                        |sources: &Sources, options: &ReaderOptions, context: &mut Context| {
                            formats::read_html_main_content(sources, options, context)
                        },
                    );
                    InputReader::Text(ReaderSource::Builtin(main))
                }
                Reader::Text(reader) => InputReader::Text(ReaderSource::Builtin(reader)),
                Reader::Binary(reader) => InputReader::Binary(ReaderSource::Builtin(reader)),
            };
            (reader, from_spec.extensions_with_mode(mode)?)
        })
    }

    pub(super) fn read(
        &mut self,
        format: &str,
        settings: &Settings,
        raw: Vec<RawInput>,
        options: &ReaderOptions,
        context: &mut Context,
    ) -> Result<Pandoc> {
        Ok(match self {
            InputReader::Text(reader) => {
                let tab_stop = if settings.preserve_tabs || keeps_tabs(format) {
                    0
                } else {
                    usize::try_from(settings.tab_stop).unwrap_or(0)
                };
                // CommonMark and GFM readers perform their own tab expansion
                // using `options.tab_stop`, treating 0 as preserving tabs.
                let mut reader_options_override;
                let reader_options = if settings.preserve_tabs
                    && matches!(
                        FormatId::from_name(format),
                        Some(FormatId::Commonmark | FormatId::Gfm | FormatId::CommonmarkX)
                    ) {
                    reader_options_override = options.clone();
                    reader_options_override.tab_stop = 0;
                    &reader_options_override
                } else {
                    options
                };
                let max_len =
                    usize::try_from(context.limits.max_resource_size).unwrap_or(usize::MAX);
                let script_reader = matches!(reader, ReaderSource::Script(..));
                let mut sources = Vec::new();
                for RawInput {
                    name,
                    bytes,
                    content_type,
                } in raw
                {
                    let mut text = decode_input(&name, bytes, content_type.as_deref(), context)?;
                    // A custom reader gets each text with a final line end and
                    // one more line end (oracle probes: `a` and `a\n` give
                    // `a\n\n`, an empty file gives `\n`).
                    if script_reader {
                        if !text.is_empty() && !text.ends_with('\n') {
                            text.push('\n');
                        }
                        text.push('\n');
                    }
                    let text = expand_tabs_owned(text, tab_stop, max_len).ok_or_else(|| {
                        crate::app_err_fmt(format_args!(
                                "The tab expansion of {} with --tab-stop={} is larger than {max_len} bytes.",
                                if name.is_empty() { "<stdin>" } else { name.as_str() },
                                settings.tab_stop
                            ))
                    })?;
                    sources.push(Source {
                        name: name.into_text(),
                        text: text.into_text(),
                    });
                }
                let sources = Sources(sources);
                if context.compat_mode().is_native() && context.source_map().is_empty() {
                    *context.source_map_mut() = weavon::SourceMap::from_sources(&sources);
                }
                let sources = sources.0;
                if settings.file_scope && sources.len() > 1 {
                    let paths: Vec<(Text, Text)> = sources
                        .iter()
                        .map(|source| (source.name.clone(), file_scope_prefix(&source.name)))
                        .collect();
                    let mut combined = Pandoc::default();
                    for (source, (_, prefix)) in sources.into_iter().zip(&paths) {
                        let mut part =
                            reader.read_text(&Sources(vec![source]), reader_options, context)?;
                        if !matches!(
                            FormatId::from_name(format),
                            Some(FormatId::Json | FormatId::Native)
                        ) {
                            walk_mut(
                                &mut part,
                                &mut FileScope {
                                    prefix,
                                    paths: &paths,
                                },
                            );
                        }
                        for (key, value) in part.meta.0 {
                            combined.meta.0.entry(key).or_insert(value);
                        }
                        combined.blocks.extend(part.blocks);
                    }
                    // Each read replaces the span table with the spans of one
                    // file, relative to that file. The spans do not fit the
                    // combined document, so none stay.
                    *context.span_table_mut() = weavon::SpanTable::default();
                    combined
                } else {
                    reader.read_text(&Sources(sources), reader_options, context)?
                }
            }
            InputReader::Binary(reader) => {
                // A binary reader reads each input on its own. The metadata of
                // a later input wins, also without `--file-scope` (oracle: a
                // `ByteStringReader` with `a.txt` and `b.txt`).
                let mut combined = Pandoc::default();
                for input in &raw {
                    let part = match reader {
                        ReaderSource::Builtin(reader) => {
                            reader.read(&input.bytes, options, context)
                        }
                        ReaderSource::Script(script, names) => {
                            script.read_binary(&input.bytes, options, names, context)
                        }
                    }?;
                    combined.meta.0.extend(part.meta.0);
                    combined.blocks.extend(part.blocks);
                }
                combined
            }
        })
    }
}

#[cfg(test)]
mod limit_tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn read_reader_limited_rejects_oversized_stream_without_buffering_all() {
        let data = vec![b'a'; 1024];
        let mut cursor = Cursor::new(data);
        let err = read_reader_limited(&mut cursor, 16, "<stdin>").unwrap_err();
        assert!(err.to_string().contains("16 bytes"), "{err}");
        // Must have stopped after reading at most limit + 1 bytes.
        assert!(cursor.position() <= 17, "read {} bytes", cursor.position());
    }

    #[test]
    fn read_inputs_enforces_max_input_size_before_buffering_files() {
        let mut host = weavon::PureHost::default();
        host.files.insert("big.md".into(), vec![b'x'; 64]);
        let mut ctx = Context::new(Box::new(host));
        ctx.limits.max_input_size = 16;
        let err = read_inputs(&["big.md".to_owned()], None, &mut ctx).unwrap_err();
        assert!(err.to_string().contains("16 bytes"), "{err}");
    }

    fn curl_is_available() -> bool {
        std::process::Command::new("curl")
            .arg("--version")
            .output()
            .is_ok_and(|output| output.status.success())
    }

    fn drain_http_request(stream: &mut std::net::TcpStream) {
        let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
        let mut buf = [0u8; 4096];
        let mut received = Vec::new();
        while !received.windows(4).any(|w| w == b"\r\n\r\n") {
            match stream.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    received.extend_from_slice(&buf[..n]);
                    if received.len() >= 16384 {
                        break;
                    }
                }
            }
        }
    }

    #[test]
    fn fetch_input_url_rejects_oversized_http_body() {
        if !curl_is_available() {
            return;
        }
        use std::io::Write;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                drain_http_request(&mut stream);
                let body = vec![b'a'; 4096];
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
            }
        });

        let mut ctx = Context::new(Box::new(weavon::ConfiguredNativeHost::new(
            weavon::NetworkPolicy::Enabled,
        )));
        ctx.limits.max_input_size = 64;
        let url = format!("http://127.0.0.1:{port}/big.md");
        let err = fetch_input_url(&url, &mut ctx).unwrap_err();
        assert_eq!(err.exit_code(), 61, "{err}");
        assert!(err.to_string().contains("exceeds 64 bytes"), "{err}");
        let _ = server.join();
    }

    #[test]
    fn fetch_input_url_stops_endless_stream_at_limit() {
        if !curl_is_available() {
            return;
        }
        use std::io::Write;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_server = Arc::clone(&stop);
        let server = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                drain_http_request(&mut stream);
                let _ = stream.set_write_timeout(Some(std::time::Duration::from_secs(2)));
                let head =
                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\n";
                if stream.write_all(head.as_bytes()).is_ok() {
                    let chunk = [b'x'; 1024];
                    for _ in 0..4096 {
                        if stop_server.load(Ordering::Relaxed) || stream.write_all(&chunk).is_err()
                        {
                            break;
                        }
                    }
                }
            }
        });

        let mut ctx = Context::new(Box::new(weavon::ConfiguredNativeHost::new(
            weavon::NetworkPolicy::Enabled,
        )));
        // Small memory limit so an endless stream stops immediately.
        ctx.limits.max_input_size = 4096;
        let url = format!("http://127.0.0.1:{port}/endless.txt");
        let err = fetch_input_url(&url, &mut ctx).unwrap_err();
        stop.store(true, Ordering::Relaxed);
        assert_eq!(err.exit_code(), 61, "{err}");
        assert!(err.to_string().contains("exceeds 4096 bytes"), "{err}");
        let _ = server.join();
    }

    #[test]
    fn public_address_policy_refuses_local_network_urls() {
        use weavon::{AddressPolicy, ConfiguredNativeHost, FetchRequest, Host, NetworkPolicy};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut host = ConfiguredNativeHost::new(NetworkPolicy::Enabled);

        for url in [
            format!("http://127.0.0.1:{port}/secret"),
            "http://10.0.0.1/secret".to_owned(),
            "http://169.254.169.254/latest/meta-data/".to_owned(),
            format!("http://[::1]:{port}/secret"),
        ] {
            let req = FetchRequest::new(&url, &[]).with_addresses(AddressPolicy::Public);
            let err = host.fetch(&req).unwrap_err();
            assert_eq!(err.exit_code(), 61, "{url}: {err}");
        }
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock,
            "local listener must receive zero connections"
        );
    }
}
