//! Loads built-in CSL data and files from the data directory.

use std::sync::OnceLock;

use weavon_core::{Context, Error};

use crate::lang::Lang;
use crate::locale::{
    FoundLocale, effective_language, get_locale, locale_code, merge_locales, parse_locale,
    primary_dialect,
};
use crate::style;
use crate::types::{Locale, Style};

/// The folder of the locale files, relative to the data directory.
pub const LOCALES_FOLDER: &str = "csl/locales";

/// The file name of the default style in the data directory.
pub const DEFAULT_STYLE_FILE: &str = "default.csl";

/// The path of the locale file of a code such as `en-US`.
pub fn locale_path(data_dir: &str, code: &str) -> String {
    weavon_data::concat_slices(&[data_dir, "/", LOCALES_FOLDER, "/locales-", code, ".xml"])
}

/// Reads at most `max_bytes` bytes of a file through the host. The read
/// stops after the limit, so a large file does not fill the memory.
pub(crate) fn read_limited(
    context: &mut Context,
    path: &str,
    max_bytes: u64,
) -> std::io::Result<Vec<u8>> {
    let max_bytes = usize::try_from(max_bytes).unwrap_or(usize::MAX);
    context.host().read_file_limited(path, max_bytes)
}

/// The error of a file larger than the limit `max_resource_size`.
pub(crate) fn too_large(path: &str, limit: u64) -> Error {
    Error::App(weavon_core::shared::text_owned(weavon_data::concat4(
        path,
        ": the file is larger than ",
        &weavon_data::u64_str(limit),
        " bytes (a Weavon limit)",
    )))
}

/// Reads a file through the context, with the limit `max_resource_size`.
fn read_text(context: &mut Context, path: &str) -> Result<String, Error> {
    let limit = context.limits.max_resource_size;
    match read_limited(context, path, limit) {
        Ok(bytes) => decode(context, path, bytes),
        Err(error) if error.kind() == std::io::ErrorKind::FileTooLarge => {
            Err(too_large(path, limit))
        }
        Err(error) => Err(Error::Io(weavon_core::shared::text_owned(
            weavon_ast::join_text!(path, ": ", error),
        ))),
    }
}

/// Decodes the bytes of a file as Pandoc does: strict UTF-8, no byte order
/// mark, and no carriage return.
fn decode(context: &Context, path: &str, bytes: Vec<u8>) -> Result<String, Error> {
    let limit = context.limits.max_resource_size;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > limit {
        return Err(too_large(path, limit));
    }
    let text = String::from_utf8(bytes).map_err(|error| {
        let valid = error.utf8_error().valid_up_to();
        let bytes = error.as_bytes();
        // The oracle names the first byte that cannot continue a sequence:
        // the lead byte itself when it is no lead byte or when the input ends.
        let offset = match (bytes.get(valid), error.utf8_error().error_len()) {
            (Some(0xC2..=0xF4), Some(length)) => valid + length,
            _ => valid,
        };
        Error::Utf8Decoding {
            source: weavon_core::shared::text_owned(weavon_data::concat3("'", path, "'")),
            offset: u64::try_from(offset).unwrap_or(u64::MAX),
            byte: bytes.get(offset).copied().unwrap_or(0),
        }
    })?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    Ok(text.replace('\r', ""))
}

/// Reads a file of a style. A relative path that does not read gives
/// `ResourceNotFound` (the oracle searches the resource path); an absolute
/// path gives the I/O error with the text of the Haskell runtime.
fn read_style_file(context: &mut Context, path: &str) -> Result<String, Error> {
    let limit = context.limits.max_resource_size;
    match read_limited(context, path, limit) {
        Ok(bytes) => decode(context, path, bytes),
        Err(error) if error.kind() == std::io::ErrorKind::FileTooLarge => {
            Err(too_large(path, limit))
        }
        Err(_) if !path.starts_with('/') && !std::path::Path::new(path).is_absolute() => Err(
            Error::ResourceNotFound(weavon_core::shared::text_from(path)),
        ),
        Err(error) => Err(weavon_core::error::io_error(path, "withBinaryFile", &error)),
    }
}

/// The path of a `file:` URL as the oracle reads it (oracle matrix in
/// `tests/loader.rs`): characters that a URI does not allow are escaped
/// (a space gives `%20`), the authority, the query and the fragment go, and
/// percent escapes stay as they are. `None` for a text that is not a
/// `file:` URL or not a valid URI (a `%` without two hex digits).
fn file_url_path(url: &str) -> Option<String> {
    // A URI scheme compares without case.
    let rest = url
        .get(..5)
        .filter(|scheme| scheme.eq_ignore_ascii_case("file:"))
        .and_then(|_| url.get(5..))?;
    let mut escaped = String::with_capacity(rest.len());
    for c in rest.chars() {
        if c.is_ascii_alphanumeric() || ":/?#[]@!$&'()*+,;=-._~%".contains(c) {
            escaped.push(c);
        } else {
            for byte in c.encode_utf8(&mut [0; 4]).bytes() {
                escaped.push('%');
                weavon_data::push_hex(&mut escaped, u64::from(byte), 2, true);
            }
        }
    }
    let bytes = escaped.as_bytes();
    let valid_escapes = bytes.iter().enumerate().all(|(i, b)| {
        *b != b'%'
            || (bytes.get(i + 1).is_some_and(u8::is_ascii_hexdigit)
                && bytes.get(i + 2).is_some_and(u8::is_ascii_hexdigit))
    });
    if !valid_escapes {
        return None;
    }
    // The query and the fragment are stripped before searching for the path.
    let end = escaped.find(['?', '#']).unwrap_or(escaped.len());
    let reference = escaped.get(..end).unwrap_or(&escaped);
    let path = match reference.strip_prefix("//") {
        Some(after) => after
            .get(after.find('/').unwrap_or(after.len())..)
            .unwrap_or(""),
        None => reference,
    };
    Some(path.to_owned())
}

/// Haskell `unEscapeString`: each `%` with two hex digits gives its byte.
fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&byte) = bytes.get(i) {
        let hex = |at: usize| bytes.get(at).and_then(|b| char::from(*b).to_digit(16));
        match (byte, hex(i + 1), hex(i + 2)) {
            (b'%', Some(high), Some(low)) => {
                out.push(u8::try_from(high * 16 + low).unwrap_or(b'%'));
                i += 3;
            }
            _ => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Parses a style. A dependent style gets its independent parent through
/// the context: a URL with `fetch_url`, other links as a file. A context
/// with no file or network access gives an error.
///
/// This is the function for `pandoc.utils.citeproc` and `--citeproc`.
///
/// The parser recurses once for each level of the XML tree, up to
/// `context.limits.max_nesting_depth`. A debug build uses about 5 KB of
/// stack for each level, so the program limit of 16,384 levels needs the
/// conversion thread of the program (1 GB of stack), not a 2 MB thread.
pub fn parse_style(context: &mut Context, text: &str) -> Result<Style, Error> {
    let max_depth = context.limits.max_nesting_depth;
    let parsed = style::parse_style(text, max_depth, &mut |href: &str| {
        read_parent(context, href)
    })?;
    parsed.map_err(Error::from)
}

fn read_parent(context: &mut Context, href: &str) -> Result<String, Error> {
    // The oracle first looks for the file name of the link, appending `.csl`
    // when it has no extension.
    let name = unescape(href.rsplit('/').next().unwrap_or(href));
    if !name.is_empty() {
        let name = if name.contains('.') {
            name
        } else {
            weavon_data::concat2(&name, ".csl")
        };
        if context.host().file_exists(&name) {
            return read_style_file(context, &name);
        }
    }
    if href.starts_with("http://") || href.starts_with("https://") {
        return read_style_url(context, href);
    }
    match file_url_path(href) {
        Some(path) => read_style_file(context, &path),
        // A plain path loses its percent escapes, including in the error text.
        None => read_style_file(context, &unescape(href)),
    }
}

fn read_style_url(context: &mut Context, url: &str) -> Result<String, Error> {
    let headers = context.state.request_headers.clone();
    let (bytes, _) = context.host().fetch_url(url, &headers)?;
    decode(context, url, bytes)
}

/// The file name that Pandoc reads for a style value: the value with
/// `.csl` when the value has no dot, else the value as it is.
pub fn style_file_name(value: &str) -> String {
    if value.contains('.') {
        value.to_owned()
    } else {
        weavon_data::concat2(value, ".csl")
    }
}

/// Reads and parses a style from a path or URL.
pub fn read_style(context: &mut Context, path: &str) -> Result<Style, Error> {
    if path.starts_with("http://") || path.starts_with("https://") {
        let text = read_style_url(context, path)?;
        return parse_style(context, &text);
    }
    let path = style_file_name(&file_url_path(path).unwrap_or_else(|| path.to_owned()));
    let text = read_style_file(context, &path)?;
    parse_style(context, &text)
}

/// Reads `DATADIR/default.csl` across data directories or the built-in style if absent.
pub fn read_default_style(context: &mut Context) -> Result<Style, Error> {
    let dirs: Vec<String> = context
        .state
        .all_data_dirs()
        .map(ToOwned::to_owned)
        .collect();
    for dir in dirs {
        let path = weavon_data::concat3(&dir, "/", DEFAULT_STYLE_FILE);
        if context.host().file_exists(&path) {
            return read_style(context, &path);
        }
    }
    parse_style(context, weavon_data::csl::default_style())
}

/// Returns the parsed built-in locale for an exact tag.
pub(crate) fn builtin_locale(code: &str) -> Option<&'static Locale> {
    static LOCALES: OnceLock<Vec<OnceLock<Option<Locale>>>> = OnceLock::new();
    let tags = weavon_data::csl::locale_tags();
    let index = tags.binary_search(&code).ok()?;
    LOCALES
        .get_or_init(|| tags.iter().map(|_| OnceLock::new()).collect())
        .get(index)?
        .get_or_init(|| parse_locale(&weavon_data::csl::locale_xml(code)?, 16).ok())
        .as_ref()
}

fn read_locale_file(context: &mut Context, code: &str) -> Result<FoundLocale, Error> {
    let dirs: Vec<String> = context
        .state
        .all_data_dirs()
        .map(ToOwned::to_owned)
        .collect();
    for data_dir in dirs {
        let path = locale_path(&data_dir, code);
        if context.host().file_exists(&path) {
            let text = read_text(context, &path)?;
            return Ok(Some(parse_locale(&text, context.limits.max_nesting_depth)));
        }
    }
    Ok(None)
}

/// Reads the locale for an exact tag. A data-directory file overrides
/// the built-in terms. Returns `None` if neither source has the tag.
pub fn read_locale(context: &mut Context, code: &str) -> Result<FoundLocale, Error> {
    let builtin = builtin_locale(code);
    Ok(match read_locale_file(context, code)? {
        Some(file) => Some(file.map(|locale| merge_builtin(locale, builtin))),
        None => builtin.cloned().map(Ok),
    })
}

fn merge_builtin(locale: Locale, builtin: Option<&Locale>) -> Locale {
    match builtin {
        Some(builtin) => locale.merge(builtin),
        None => locale,
    }
}

/// Returns the style locale. Style terms take precedence over data-directory
/// terms, which take precedence over built-in terms.
pub fn style_locale(
    context: &mut Context,
    style: &Style,
    requested: Option<&Lang>,
) -> Result<Locale, Error> {
    let language = effective_language(requested, style);
    let code = locale_code(&language);
    let primary = primary_dialect(&language)
        .as_ref()
        .map(locale_code)
        .filter(|tag| *tag != code);
    let file = get_locale(&language, &mut |code| read_locale_file(context, code))?;
    let exact = builtin_locale(&code);
    let dialect = primary.as_deref().and_then(builtin_locale);
    let base = if matches!(file, Some(Err(_)))
        || (file.is_none() && exact.is_none() && dialect.is_none())
    {
        // A missing or malformed locale falls back to en-US.
        read_locale(context, "en-US")?
            .and_then(Result::ok)
            .or_else(|| builtin_locale("en-US").cloned())
            .unwrap_or_default()
    } else {
        let base = match (file, exact) {
            (Some(Ok(file)), exact) => merge_builtin(file, exact),
            (_, exact) => exact.cloned().unwrap_or_default(),
        };
        let base = merge_builtin(base, dialect);
        if code == "en-US" || primary.as_deref() == Some("en-US") {
            base
        } else {
            merge_builtin(base, builtin_locale("en-US"))
        }
    };
    Ok(merge_locales(style, &language, &base))
}

pub(crate) mod bibliography {
    use weavon_ast::{Inline, MetaValue, Pandoc};
    use weavon_core::shared::stringify_meta;
    use weavon_core::{Context, Error, LogMessage, Result};

    use super::style_file_name;
    use crate::abbreviations::Abbreviations;
    use crate::error::CoreResult;
    use crate::filter::{BibFormat, Hooks};
    use crate::markup::Markup;
    use crate::output;
    use crate::reference::{Reference, Val};
    use crate::types::Locale;

    /// Reads bibliography files and inline reference metadata without a citation style.
    pub fn collect_references(
        context: &mut Context,
        doc: &Pandoc,
        hooks: &mut Hooks<'_>,
    ) -> Result<Vec<Reference<Vec<Markup>>>> {
        load_references(context, doc, hooks, None).map_err(Error::from)
    }

    pub(crate) fn load_references(
        context: &mut Context,
        doc: &Pandoc,
        hooks: &mut Hooks<'_>,
        mut ris_ids: Option<&mut Vec<String>>,
    ) -> CoreResult<Vec<Reference<Vec<Markup>>>> {
        let max_depth = context.limits.max_nesting_depth;
        let mut references = Vec::new();
        let mut budget = context.limits.max_resource_size;
        for file in bibliography_files(doc) {
            let entries = read_bibliography(context, &file, hooks, &mut budget)?;
            if matches!(format_of(&file), Some(Format::Bib(BibFormat::Ris)))
                && let Some(ids) = ris_ids.as_deref_mut()
            {
                ids.extend(entries.iter().map(|entry| entry.id.clone()));
            }
            references.extend(entries);
        }
        if let Some(MetaValue::MetaList(items)) = doc.meta.get("references") {
            for item in items {
                if let MetaValue::MetaMap(map) = item
                    && let Some(reference) = crate::csljson::meta_to_reference(map, max_depth)?
                {
                    references.push(reference);
                }
            }
        }
        Ok(references)
    }

    /// The file of the style: the file name of the value in the resource
    /// path, else in `DATADIR/csl`.
    pub(crate) fn find_style(
        context: &mut Context,
        name: &str,
        find: &mut dyn FnMut(&mut Context, &str) -> Option<String>,
    ) -> CoreResult<String> {
        if name.starts_with("http://")
            || name.starts_with("https://")
            || name.starts_with('/')
            || std::path::Path::new(name).is_absolute()
        {
            return Ok(name.to_owned());
        }
        let name = style_file_name(name);
        if let Some(found) = find(context, &name) {
            return Ok(found);
        }
        let dirs: Vec<String> = context
            .state
            .all_data_dirs()
            .map(ToOwned::to_owned)
            .collect();
        for dir in dirs {
            let path = weavon_data::concat3(&dir, "/csl/", &name);
            if context.host().file_exists(&path) {
                return Ok(path);
            }
        }
        Err(Error::ResourceNotFound(weavon_core::shared::text_owned(name)).into())
    }

    pub(crate) fn bibliography_files(doc: &Pandoc) -> Vec<String> {
        match doc.meta.get("bibliography") {
            None => Vec::new(),
            Some(MetaValue::MetaList(items)) => items
                .iter()
                .map(|v| stringify_meta(v).into_string())
                .collect(),
            Some(value) => vec![(stringify_meta(value)).into_string()],
        }
    }

    /// Reads a file of the resource path, or an absolute file, of at most
    /// `budget` bytes, and takes its size from the budget. A missing absolute
    /// file gives the I/O error of the oracle.
    fn read_resource(
        context: &mut Context,
        path: &str,
        hooks: &mut Hooks,
        budget: &mut u64,
    ) -> CoreResult<String> {
        let absolute = path.starts_with('/');
        let found = if absolute {
            path.to_owned()
        } else {
            (hooks.find_resource)(context, path)
                .ok_or_else(|| Error::ResourceNotFound(weavon_core::shared::text_from(path)))?
        };
        let bytes = match crate::loader::read_limited(context, &found, *budget) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::FileTooLarge => {
                let limit = context.limits.max_resource_size;
                return Err(if *budget < limit {
                    Error::App(weavon_core::shared::text_owned(weavon_data::concat4(
                        path,
                        ": the bibliography files are larger than ",
                        &weavon_data::u64_str(limit),
                        " bytes in all (a Weavon limit)",
                    )))
                } else {
                    crate::loader::too_large(path, limit)
                }
                .into());
            }
            Err(error) if absolute => {
                return Err(weavon_core::error::io_error(path, "withBinaryFile", &error).into());
            }
            Err(_) => {
                return Err(Error::ResourceNotFound(weavon_core::shared::text_from(path)).into());
            }
        };
        *budget = budget.saturating_sub(u64::try_from(bytes.len()).unwrap_or(u64::MAX));
        context.report(LogMessage::LoadedResource(
            weavon_core::shared::text_from(path),
            weavon_core::shared::text_from(&found),
        ));
        String::from_utf8(bytes).map_err(|error| {
            let at = error.utf8_error().valid_up_to();
            Error::Utf8Decoding {
                source: weavon_core::shared::text_owned(weavon_data::concat3("'", path, "'")),
                offset: u64::try_from(at).unwrap_or(u64::MAX),
                byte: error.as_bytes().get(at).copied().unwrap_or(0),
            }
            .into()
        })
    }

    fn read_bibliography(
        context: &mut Context,
        file: &str,
        hooks: &mut Hooks,
        budget: &mut u64,
    ) -> CoreResult<Vec<Reference<Vec<Markup>>>> {
        let max_depth = context.limits.max_nesting_depth;
        let text = read_resource(context, file, hooks, budget)?;
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let mut out = Vec::new();
        match format_of(file) {
            Some(Format::Json) => {
                let references = crate::csljson::read_bibliography(text, max_depth).map_err(
                    |error| match error {
                        Error::Parse(message) => Error::Bibliography {
                            file: weavon_core::shared::text_owned(weavon_data::concat3(
                                "'", file, "'",
                            )),
                            message,
                        },
                        other => other,
                    },
                )?;
                return Ok(references);
            }
            format => {
                let items = match format {
                    Some(Format::Yaml) => (hooks.yaml_references)(context, text, file)?,
                    Some(Format::Bib(kind)) => {
                        let read = hooks
                            .bib_references
                            .as_mut()
                            .ok_or_else(|| unsupported_bibliography(file))?;
                        read(context, text, file, kind)?
                    }
                    _ => return Err(unknown_format(file).into()),
                };
                for item in items {
                    if let MetaValue::MetaMap(map) = item
                        && let Some(reference) = crate::csljson::meta_to_reference(&map, max_depth)?
                    {
                        out.push(reference);
                    }
                }
            }
        }
        Ok(out)
    }

    /// Returns the error for a bibliography format that has no reader.
    pub fn unsupported_bibliography(file: &str) -> Error {
        Error::App(weavon_core::shared::text_owned(weavon_data::concat3(
            "Weavon does not support the bibliography format of ",
            file,
            " yet (BibTeX, BibLaTeX and RIS).",
        )))
    }

    /// The bibliography formats by file extension.
    pub(crate) enum Format {
        Json,
        Yaml,
        /// BibTeX, BibLaTeX and RIS (row I-CITE-18).
        Bib(BibFormat),
    }

    pub(crate) fn format_of(file: &str) -> Option<Format> {
        let extension = file
            .rsplit('/')
            .next()
            .and_then(|name| name.rsplit_once('.'))
            .map(|(_, extension)| extension.to_ascii_lowercase())
            .unwrap_or_default();
        weavon_ast::match_name! { extension.as_str(),
            "json" => Some(Format::Json),
            "yaml" | "yml" => Some(Format::Yaml),
            "bib" | "biblatex" => Some(Format::Bib(BibFormat::BibLaTeX)),
            "bibtex" => Some(Format::Bib(BibFormat::BibTeX)),
            "ris" => Some(Format::Bib(BibFormat::Ris)),
            _ => None,
        }
    }

    pub(crate) fn unknown_format(file: &str) -> Error {
        Error::App(weavon_core::shared::text_owned(weavon_data::concat2(
            "Could not determine bibliography format for ",
            file,
        )))
    }

    pub(crate) fn read_abbreviations(
        context: &mut Context,
        file: &str,
        hooks: &mut Hooks,
    ) -> CoreResult<Abbreviations> {
        let mut budget = context.limits.max_resource_size;
        let text = read_resource(context, file, hooks, &mut budget)?;
        let error = |message: String| {
            crate::error::BoxCoreErr::from(Error::Citeproc(weavon_core::shared::text_owned(
                weavon_data::concat4(
                    "CiteprocParseError: Could not parse abbreviations file ",
                    file,
                    "\n",
                    &message,
                ),
            )))
        };
        let tape = weavon_ast::json::parse_value(&text, context.limits.max_nesting_depth)
            .map_err(|e| error(e.to_string()))?;
        let json = crate::json::Json::from_value(tape.root());
        Abbreviations::from_json(&json).map_err(|e| error(e.to_string()))
    }

    /// A reference with the markup of its values as inlines.
    pub(crate) fn to_inlines(
        reference: Reference<Vec<Markup>>,
        locale: &Locale,
        depth: usize,
    ) -> CoreResult<Reference<Vec<Inline>>> {
        let mut variables = std::collections::BTreeMap::new();
        for (key, value) in reference.variables {
            let value = match value {
                Val::Fancy(markup) => Val::Fancy(
                    output::markup_to_inlines(locale, &markup, depth).map_err(|_| {
                        Error::App(weavon_core::shared::text_from(
                            "the references are nested too deeply",
                        ))
                    })?,
                ),
                Val::Text(t) => Val::Text(t),
                Val::Num(n) => Val::Num(n),
                Val::Names(n) => Val::Names(n),
                Val::Date(d) => Val::Date(d),
            };
            variables.insert(key, value);
        }
        Ok(Reference {
            id: reference.id,
            kind: reference.kind,
            variables,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use weavon_core::PureHost;

    const NS: &str = "xmlns=\"http://purl.org/net/xbiblio/csl\"";

    fn context(files: &[(&str, &str)]) -> Context {
        let mut host = PureHost::default();
        for (path, text) in files {
            host.files
                .insert(weavon_ast::Text::new(path), text.as_bytes().to_vec());
        }
        let mut context = Context::new(Box::new(host));
        context.state.user_data_dir = Some("dd".into());
        context
    }

    fn locale_file(tag: &str) -> String {
        format!("<locale xml:lang=\"{tag}\"><terms><term name=\"t\">{tag}</term></terms></locale>")
    }

    fn plain_style() -> String {
        format!("<style {NS}><citation><layout><text value=\"x\"/></layout></citation></style>")
    }

    #[test]
    fn locale_paths_follow_the_data_layout() {
        assert_eq!(
            locale_path("dd", "en-US"),
            "dd/csl/locales/locales-en-US.xml"
        );
    }

    #[test]
    fn style_locale_reads_the_exact_file_then_the_dialect_then_en_us() {
        let en = locale_file("en-US");
        let de = locale_file("de-DE");
        let mut ctx = context(&[
            ("dd/csl/locales/locales-en-US.xml", &en),
            ("dd/csl/locales/locales-de-DE.xml", &de),
        ]);
        let style = parse_style(&mut ctx, &plain_style()).unwrap();
        let text = |locale: Locale| locale.term_list("t").unwrap()[0].1.clone();
        let tag = |t: &str| crate::lang::parse_lang(t).unwrap();
        assert_eq!(
            text(style_locale(&mut ctx, &style, Some(&tag("de-1996"))).unwrap()),
            "de-DE"
        );
        assert_eq!(
            text(style_locale(&mut ctx, &style, Some(&tag("xx-YY"))).unwrap()),
            "en-US"
        );
        assert_eq!(text(style_locale(&mut ctx, &style, None).unwrap()), "en-US");
    }

    #[test]
    fn a_broken_locale_file_falls_back_to_en_us() {
        let en = locale_file("en-US");
        let mut ctx = context(&[
            ("dd/csl/locales/locales-en-US.xml", &en),
            ("dd/csl/locales/locales-fr-FR.xml", "<oops"),
        ]);
        let style = parse_style(&mut ctx, &plain_style()).unwrap();
        let fr = crate::lang::parse_lang("fr").unwrap();
        assert_eq!(
            style_locale(&mut ctx, &style, Some(&fr))
                .unwrap()
                .term_list("t")
                .unwrap()[0]
                .1,
            "en-US"
        );
        assert!(matches!(read_locale(&mut ctx, "fr-FR"), Ok(Some(Err(_)))));
    }

    #[test]
    fn embedded_locales_load_without_a_data_directory() {
        let mut ctx = Context::pure();
        for &tag in weavon_data::csl::locale_tags() {
            let locale = read_locale(&mut ctx, tag).unwrap().unwrap().unwrap();
            assert!(locale.term_list("page").is_some(), "{tag}");
        }
        assert_eq!(read_locale(&mut ctx, "xx").unwrap(), None);
        let style = parse_style(&mut ctx, &plain_style()).unwrap();
        let sv = crate::lang::parse_lang("sv").unwrap();
        let locale = style_locale(&mut ctx, &style, Some(&sv)).unwrap();
        assert!(
            locale
                .term_list("page")
                .unwrap()
                .iter()
                .any(|(_, text)| text == "s.")
        );
        assert_eq!(locale.term_list("et-al").unwrap()[0].1, "et al.");
    }

    #[test]
    fn a_partial_locale_overrides_only_its_own_terms() {
        let file = r#"<locale xml:lang="de-DE"><terms>
            <term name="page">file page</term>
            <term name="and">file and</term>
        </terms></locale>"#;
        let mut ctx = context(&[("dd/csl/locales/locales-de-DE.xml", file)]);
        let locale = read_locale(&mut ctx, "de-DE").unwrap().unwrap().unwrap();
        assert_eq!(locale.term_list("page").unwrap()[0].1, "file page");
        assert_eq!(locale.term_list("and").unwrap()[0].1, "file and");
        assert_eq!(
            locale.term_list("month-01"),
            builtin_locale("de-DE").unwrap().term_list("month-01")
        );

        let style = parse_style(
            &mut ctx,
            &format!(
                r#"<style {NS}><locale xml:lang="de"><terms>
                <term name="page">style page</term></terms></locale>
                <citation><layout><text value="x"/></layout></citation></style>"#
            ),
        )
        .unwrap();
        let de_at = crate::lang::parse_lang("de-AT").unwrap();
        let locale = style_locale(&mut ctx, &style, Some(&de_at)).unwrap();
        assert_eq!(locale.term_list("page").unwrap()[0].1, "style page");
        assert_eq!(locale.term_list("page").unwrap()[1].1, "file page");
        assert_eq!(locale.term_list("and").unwrap()[0].1, "file and");
        assert!(locale.term_list("month-01").is_some());
    }

    #[test]
    fn styles_load_from_files_and_the_data_directory() {
        let style = plain_style();
        let mut ctx = context(&[("s.csl", &style), ("dd/default.csl", &style)]);
        assert!(read_style(&mut ctx, "s.csl").is_ok());
        assert_eq!(
            read_default_style(&mut ctx).unwrap(),
            read_style(&mut ctx, "s.csl").unwrap()
        );
        let missing = read_style(&mut ctx, "nope.csl").unwrap_err();
        assert_eq!(
            missing.to_string(),
            "File 'nope.csl' not found in resource path"
        );
        let mut no_dir = Context::pure();
        let built_in = parse_style(&mut no_dir, weavon_data::csl::default_style()).unwrap();
        assert_eq!(read_default_style(&mut no_dir).unwrap(), built_in);
        assert_eq!(read_default_style(&mut context(&[])).unwrap(), built_in);
    }

    #[test]
    fn the_size_limit_applies_to_each_file() {
        let style = plain_style();
        let mut ctx = context(&[
            ("s.csl", &style),
            ("dd/csl/locales/locales-en-US.xml", &locale_file("en-US")),
        ]);
        ctx.limits.max_resource_size = 10;
        let error = read_style(&mut ctx, "s.csl").unwrap_err();
        assert_eq!(
            error.to_string(),
            "s.csl: the file is larger than 10 bytes (a Weavon limit)"
        );
        assert!(read_locale(&mut ctx, "en-US").is_err());
    }

    #[test]
    fn a_dependent_style_reads_its_parent_through_the_context() {
        let child = format!(
            "<style {NS}><info><link rel=\"independent-parent\" href=\"parent.csl\"/></info></style>"
        );
        let mut ctx = context(&[("parent.csl", &plain_style())]);
        assert!(parse_style(&mut ctx, &child).is_ok());
        let mut pure = Context::pure();
        let error = parse_style(&mut pure, &child).unwrap_err();
        assert_eq!(
            error.to_string(),
            "File 'parent.csl' not found in resource path"
        );
        let url = format!(
            "<style {NS}><info><link rel=\"independent-parent\" href=\"https://example.org/p.csl\"/></info></style>"
        );
        let error = parse_style(&mut pure, &url).unwrap_err();
        assert_eq!(
            error.exit_code(),
            weavon_core::Error::Http {
                url: weavon_ast::Text::default(),
                message: weavon_ast::Text::default()
            }
            .exit_code()
        );
    }
}
