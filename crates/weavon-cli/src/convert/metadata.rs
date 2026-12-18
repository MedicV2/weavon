use std::collections::{BTreeMap, VecDeque};
use std::path::{Component, Path};
use weavon::ast::SortCold as _;
use weavon::ast::slicing::EditExt as _;
use weavon::shared::{IntoText, text_from};

use weavon::ast::{Inline, Meta, MetaValue, Pandoc};
use weavon::{
    Context, Error, Extension, FormatId, LogMessage, ReaderOptions, Result, Sources, Text,
    Verbosity, formats,
};
use weavon_yaml::{Entrance, Kind, Limits, Node, ResolveOptions, Value};

use super::resources::{data_file, data_path, find_resource, resource_candidates};
use crate::node::NodeExt;
use crate::settings::Settings;

/// Converts a YAML metadata node: a string is Markdown text. With
/// `preserve_yaml_types`, a plain number keeps its source text, so
/// `version: 3.10` stays `3.10`.
fn yaml_to_meta(node: &Node, options: &ReaderOptions, context: &mut Context) -> Result<MetaValue> {
    Ok(match node.resolve() {
        Value::Sequence(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(yaml_to_meta(item, options, context)?);
            }
            MetaValue::MetaList(out)
        }
        Value::Mapping(entries) => {
            let mut map = BTreeMap::new();
            for (key, value) in entries {
                map.insert(
                    key.as_str().unwrap_or_default().into_text(),
                    yaml_to_meta(value, options, context)?,
                );
            }
            MetaValue::MetaMap(map)
        }
        Value::Bool(b) => MetaValue::MetaBool(b),
        Value::Null => MetaValue::MetaString(Default::default()),
        _ => {
            let preserve = ResolveOptions {
                preserve_scalar_lexemes: true,
            };
            let text = match node.value_with(preserve) {
                Ok(Value::String(text)) if options.preserve_yaml_types => text.to_owned(),
                _ => node.text_form().unwrap_or_default(),
            };
            markdown_meta(&text, options, context)?
        }
    })
}

/// The reader options of the strings of a metadata file: the options of the
/// input, with the extensions of `markdown` unless the input format is
/// `markdown` or `commonmark`.
pub(super) fn metadata_options(reader_options: &ReaderOptions, from: &str) -> ReaderOptions {
    let mut options = reader_options.clone();
    if !matches!(
        FormatId::from_name(from),
        Some(FormatId::Markdown | FormatId::Commonmark)
    ) {
        options.extensions = weavon::default_extensions("markdown");
    }
    options.extensions.enable(Extension::YamlMetadataBlock);
    options
}

/// A YAML double-quoted scalar with the characters of `text`.
fn yaml_quoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}' | '\u{feff}') => {
                out.push_str(&format!("\\u{:04x}", u32::from(c)));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Parses a metadata string as Markdown. The Markdown reader reads it as the
/// value of a metadata block, so that the string gets the rules of a YAML
/// metadata block: blocks for a final line break, else inlines.
///
/// Without a Markdown reader the text becomes words and spaces.
fn markdown_meta(text: &str, options: &ReaderOptions, context: &mut Context) -> Result<MetaValue> {
    if let Some(reader) = formats::text_reader("markdown") {
        let source = weavon_data::concat3("---\nx: ", &(yaml_quoted(text)), "\n---\n");
        let mut doc = reader.read(&Sources::from_text(&source), options, context)?;
        return Ok(doc
            .meta
            .0
            .remove("x")
            .unwrap_or(MetaValue::MetaInlines(Vec::new())));
    }
    let mut inlines = Vec::new();
    for (index, line) in text.trim().split('\n').enumerate() {
        if index > 0 {
            inlines.push(Inline::SoftBreak);
        }
        for (position, word) in line.split_whitespace().enumerate() {
            if position > 0 {
                inlines.push(Inline::Space);
            }
            inlines.push(Inline::Str(word.into_text()));
        }
    }
    Ok(MetaValue::MetaInlines(inlines))
}

/// The file `abbreviations` of the user data folder.
pub(super) fn data_abbreviations(data_dir: &str) -> String {
    data_path(data_dir, "abbreviations")
}

/// The second place of a metadata file: the `metadata` folder of the user data folder.
pub(super) fn data_metadata_file(path: &str, data_dir: &str) -> String {
    data_file(data_dir, "metadata", path)
}

/// Reads a metadata file from the working directory or the user data directory.
pub(super) fn read_metadata_file(
    path: &str,
    data_dir: &str,
    options: &ReaderOptions,
    context: &mut Context,
) -> Result<Meta> {
    let bytes = context
        .host()
        .read_file(path)
        .or_else(|error| {
            if stays_in_metadata_directory(path) {
                let extra: Vec<String> = context
                    .state
                    .data_dirs
                    .iter()
                    .map(|d| d.as_str().to_owned())
                    .collect();
                let mut last = error;
                for dir in std::iter::once(data_dir).chain(extra.iter().map(String::as_str)) {
                    match context.host().read_file(&data_metadata_file(path, dir)) {
                        Ok(bytes) => return Ok(bytes),
                        Err(err) => last = err,
                    }
                }
                Err(last)
            } else {
                Err(error)
            }
        })
        .map_err(|_| Error::CouldNotFindMetadataFile(path.into_text()))?;
    let entrance = Entrance::MetadataFile { name: path };
    let text = crate::node::decode_text(&bytes)
        .map_err(|error| Error::Parse(error.report(entrance).into_text()))?;
    let limits = Limits {
        max_depth: context.limits.max_nesting_depth,
        ..Limits::default()
    };
    let root = weavon_yaml::parse(&text, limits)
        .map_err(|error| Error::Parse(error.report(entrance).into_text()))?;
    let mut meta = Meta::default();
    match &root.kind {
        Kind::Mapping(entries) => {
            for (key, value) in entries {
                let value = yaml_to_meta(value, options, context)?;
                meta.insert(key.as_str().unwrap_or_default().to_owned(), value);
            }
        }
        _ if root.is_null() => {}
        _ => {
            let mark = root.mark;
            return Err(crate::parse_err_fmt(format_args!(
                "Error at \"{path}\" (line {}, column {}):\nexpected YAML object",
                mark.line, mark.column
            )));
        }
    }
    Ok(meta)
}

/// Checks that the relative path stays inside the metadata folder.
pub(super) fn stays_in_metadata_directory(path: &str) -> bool {
    let mut depth = 0;
    for component in Path::new(path).components() {
        match component {
            Component::Normal(_) => depth += 1,
            Component::ParentDir if depth > 0 => depth -= 1,
            Component::CurDir => {}
            _ => return false,
        }
    }
    true
}

/// Reads the metadata files. A later file replaces a key of an earlier file.
#[cold]
#[inline(never)]
pub(super) fn read_metadata_files(
    settings: &Settings,
    data_dir: &str,
    options: &ReaderOptions,
    context: &mut Context,
) -> Result<Meta> {
    let mut from_files = Meta::default();
    for path in &settings.metadata_files {
        let meta = read_metadata_file(path, data_dir, options, context)?;
        for (key, value) in meta.0 {
            from_files.0.insert(key, value);
        }
    }
    Ok(from_files)
}

/// Adds the metadata of the metadata files and the `-M` values to the
/// document metadata.
pub(super) fn apply_metadata(doc: &mut Pandoc, from_files: Meta, settings: &Settings) {
    for (key, value) in from_files.0 {
        doc.meta.0.entry(key).or_insert(value);
    }
    for (key, mut values) in group_by_key(
        settings
            .metadata
            .iter()
            .map(|(k, v)| (k.as_str(), v.clone())),
    ) {
        let value = if values.len() == 1 {
            values.remove_at(0)
        } else {
            MetaValue::MetaList(values)
        };
        doc.meta.insert(key, value);
    }
}

/// Groups the values of each key in the order of the input, with a sorted map,
/// so that many keys do not take quadratic time.
pub(super) fn group_by_key<K: Ord, V>(
    entries: impl Iterator<Item = (K, V)>,
) -> BTreeMap<K, Vec<V>> {
    let mut grouped: BTreeMap<K, Vec<V>> = BTreeMap::new();
    for (key, value) in entries {
        grouped.entry(key).or_default().push(value);
    }
    grouped
}

/// Sets the metadata fields of `--bibliography`, `--csl` and `--citation-abbreviations`.
pub(super) fn add_citation_metadata(doc: &mut Pandoc, settings: &Settings) {
    if !settings.bibliography.is_empty() {
        let files = settings
            .bibliography
            .iter()
            .map(|file| MetaValue::MetaString(file.as_str().into_text()))
            .collect();
        doc.meta.insert("bibliography", MetaValue::MetaList(files));
    }
    if let Some(csl) = &settings.csl {
        doc.meta
            .insert("csl", MetaValue::MetaString(csl.as_str().into_text()));
    }
    // The key of a defaults file replaces the options. As for a repeated
    // `-M`, one option is a string and more options are a list.
    // The key of a defaults file replaces the options and `-M`. Each
    // option is a `-M citation-abbreviations=FILE` in the order of the
    // command line (`cli::apply`).
    if let Some(file) = &settings.citation_abbreviations {
        doc.meta.insert(
            "citation-abbreviations",
            MetaValue::MetaString(file.as_str().into_text()),
        );
    }
}

pub(super) fn metadata_language(value: &MetaValue) -> Option<Text> {
    match value {
        MetaValue::MetaString(_) | MetaValue::MetaInlines(_) | MetaValue::MetaBlocks(_) => {
            Some(weavon::shared::stringify_meta(value))
        }
        MetaValue::MetaBool(value) => Some(value.to_string().into_text()),
        _ => None,
    }
}

pub(super) fn reader_language(settings: &Settings) -> Option<Text> {
    let mut values = settings.metadata.iter().filter(|(key, _)| key == "lang");
    let (_, value) = values.next()?;
    if values.next().is_some() {
        return None;
    }
    metadata_language(value)
}

pub(super) fn document_language(doc: &Pandoc) -> Option<Text> {
    doc.meta.get("lang").and_then(metadata_language)
}

/// The conversion phase that a translation table is for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Phase {
    Reader,
    Writer,
}

/// Sets the translation table for the next phase.
///
/// The lookup tries the full tag, then the language and script when the tag
/// also has a region, then the language alone. All the candidates in the user
/// data folder come before the embedded tables.
///
/// As in Pandoc, the files load at the first label lookup
/// ([`Context::set_lazy_translations`]), so a conversion that uses no label
/// reads and parses no translation table.
pub(super) fn load_translations(
    lang: Option<&str>,
    phase: Phase,
    data_dir: &str,
    context: &mut Context,
) {
    use weavon_citeproc::lang::parse_lang;

    let text = lang.filter(|lang| !lang.is_empty()).unwrap_or("en");
    if phase == Phase::Reader && text != "en" {
        // An invalid reader language gives a warning before the reader runs.
        let Ok(lang) = parse_lang(text) else {
            context.report(LogMessage::InvalidLang(text.into_text()));
            context.set_translations(Some(BTreeMap::new()));
            return;
        };
        let data_dir = data_dir.to_owned();
        context.set_lazy_translations(Box::new(move |context| {
            load_translation_table(&lang, &data_dir, context);
        }));
        return;
    }
    let text = text_from(text);
    let data_dir = data_dir.to_owned();
    context.set_lazy_translations(Box::new(move |context| match parse_lang(&text) {
        Ok(lang) => load_translation_table(&lang, &data_dir, context),
        Err(_) => context.set_translations(Some(BTreeMap::new())),
    }));
}

/// Sets the translation table of `lang` now: the first file of the user
/// data folder or the first embedded table of the candidate tags.
fn load_translation_table(
    lang: &weavon_citeproc::lang::Lang,
    data_dir: &str,
    context: &mut Context,
) {
    use weavon_citeproc::lang::render_lang;

    let full = render_lang(lang);
    let base = lang.language.as_str();
    let script = lang
        .script
        .as_ref()
        .filter(|_| lang.region.is_some())
        .map(|script| weavon_data::concat3(&*base, "-", script));
    let likely_script = if context.compat_mode().is_native()
        && base.eq_ignore_ascii_case("zh")
        && lang.script.is_none()
    {
        match lang.region.as_deref() {
            Some(region)
                if region.eq_ignore_ascii_case("TW")
                    || region.eq_ignore_ascii_case("HK")
                    || region.eq_ignore_ascii_case("MO") =>
            {
                Some("zh-Hant")
            }
            _ => Some("zh-Hans"),
        }
    } else {
        None
    };
    let mut tags = vec![full.as_str()];
    for tag in [script.as_deref(), likely_script, Some(base)]
        .into_iter()
        .flatten()
    {
        if !tags.contains(&tag) {
            tags.push(tag);
        }
    }
    let extra: Vec<String> = context
        .state
        .data_dirs
        .iter()
        .map(|d| d.as_str().to_owned())
        .collect();
    let mut table = None;
    let mut dirs = Vec::with_capacity(1 + extra.len());
    dirs.push(data_dir);
    for dir in &extra {
        dirs.push(dir.as_str());
    }
    'dirs: for dir in dirs {
        let directory = data_path(dir, "translations");
        let mut names = None;
        for tag in &tags {
            let name = weavon_data::concat2(tag, ".yaml");
            let found =
                read_translation_file(&data_path(&directory, &name), context).or_else(|| {
                    let files = names.get_or_insert_with(|| {
                        let mut files = context
                            .host()
                            .list_directory(&directory)
                            .unwrap_or_default();
                        files.sort_cold();
                        files
                    });
                    let file = files.iter().find(|file| {
                        file.as_str() != name.as_str() && file.eq_ignore_ascii_case(&name)
                    })?;
                    read_translation_file(&data_path(&directory, file), context)
                });
            if found.is_some() {
                table = found;
                break 'dirs;
            }
        }
    }
    let table = table.or_else(|| {
        let pairs = tags
            .iter()
            .find_map(|tag| weavon_data::terms::term_table(tag))?;
        let mut map = BTreeMap::new();
        for &(key, value) in pairs {
            map.insert(key.into_text(), value.into_text());
        }
        Some(map)
    });
    match table {
        Some(table) => context.set_translations(Some(table)),
        None => context.set_translation_missing(
            full.into_text(),
            weavon_data::concat3("translations/", base, ".yaml").into_text(),
        ),
    }
}

fn read_translation_file(path: &str, context: &mut Context) -> Option<BTreeMap<Text, Text>> {
    if !context.host().file_exists(path) {
        return None;
    }
    let max_bytes = usize::try_from(context.limits.max_resource_size).unwrap_or(usize::MAX);
    let bytes = context.host().read_file_limited(path, max_bytes).ok()?;
    let text = crate::node::decode_text(&bytes).ok()?;
    let root = weavon_yaml::parse(&text, Limits::default()).ok()?;
    let Kind::Mapping(entries) = root.kind else {
        return None;
    };
    let mut map = BTreeMap::new();
    for (key, value) in entries {
        if let (Ok(Value::String(key)), Ok(Value::String(value))) = (key.value(), value.value()) {
            map.insert(key.into_text(), value.into_text());
        }
    }
    Some(map)
}

/// Runs the citation filter of `weavon-citeproc` with the resource path
/// and the Markdown reader of this program. Pandoc reads the style, the
/// locales, the bibliographies and the abbreviations also with `--sandbox`,
/// so the filter uses the host of the program for its duration.
#[cold]
#[inline(never)]
pub(super) fn run_citeproc(
    doc: &mut Pandoc,
    settings: &Settings,
    reader_options: &ReaderOptions,
    from: &str,
    context: &mut Context,
) -> Result<()> {
    let options = metadata_options(reader_options, from);
    let (abbrev_guard, abbrev_name) = CitationAbbrevGuard::new(doc);
    with_citation_hooks(
        &settings.resource_path,
        &options,
        settings.sandbox,
        settings.native.depfile.as_ref(),
        abbrev_name.as_deref(),
        context,
        |context, hooks| {
            if context.state.verbosity != Verbosity::Info {
                return weavon_citeproc::filter::process_citations(
                    context,
                    abbrev_guard.doc,
                    hooks,
                );
            }

            context.report(LogMessage::RunningFilter("citeproc".into_text()));
            let started = context.host().current_time();
            report_citeproc_style(abbrev_guard.doc, settings, context);
            weavon_citeproc::filter::process_citations(context, abbrev_guard.doc, hooks)?;
            let elapsed = context.host().current_time();
            let nanoseconds = (i128::from(elapsed.unix_seconds) - i128::from(started.unix_seconds))
                * 1_000_000_000
                + i128::from(elapsed.nanoseconds)
                - i128::from(started.nanoseconds);
            let milliseconds = u64::try_from(nanoseconds.max(0) / 1_000_000).unwrap_or(u64::MAX);
            context.report(LogMessage::FilterCompleted(
                "citeproc".into_text(),
                milliseconds,
            ));
            Ok(())
        },
    )
}

/// Temporarily appends `.json` to `citation-abbreviations` when its
/// stringified value contains no `.`, matching <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> (I-CLI-40), and
/// restores the original metadata entry on drop so the output AST keeps the
/// caller's exact value.
struct CitationAbbrevGuard<'a> {
    doc: &'a mut Pandoc,
    saved: Option<MetaValue>,
}

fn stringify_abbrev_meta(value: &MetaValue) -> String {
    match value {
        MetaValue::MetaList(items) => items
            .iter()
            .map(stringify_abbrev_meta)
            .collect::<Vec<_>>()
            .join(" "),
        other => weavon::shared::stringify_meta(other).into_string(),
    }
}

impl<'a> CitationAbbrevGuard<'a> {
    fn new(doc: &'a mut Pandoc) -> (Self, Option<String>) {
        let existing = doc.meta.get("citation-abbreviations").map(|value| {
            let is_list = matches!(value, MetaValue::MetaList(_));
            (stringify_abbrev_meta(value), is_list)
        });
        let (saved, normalized) = match existing {
            Some((text, is_list)) => {
                let normalized = if text.contains('.') {
                    text
                } else {
                    weavon_data::concat2(&text, ".json")
                };
                let needs_replace = is_list
                    || !matches!(
                        doc.meta.get("citation-abbreviations"),
                        Some(MetaValue::MetaString(s)) if s.as_str() == normalized
                    );
                let original = if needs_replace {
                    doc.meta.0.insert(
                        "citation-abbreviations".into_text(),
                        MetaValue::MetaString(normalized.as_str().into_text()),
                    )
                } else {
                    None
                };
                (original, Some(normalized))
            }
            None => (None, None),
        };
        (CitationAbbrevGuard { doc, saved }, normalized)
    }
}

impl Drop for CitationAbbrevGuard<'_> {
    fn drop(&mut self) {
        if let Some(original) = self.saved.take() {
            self.doc
                .meta
                .0
                .insert("citation-abbreviations".into_text(), original);
        }
    }
}

fn report_citeproc_style(doc: &Pandoc, settings: &Settings, context: &mut Context) {
    let Some(name) = doc
        .meta
        .get("csl")
        .or_else(|| doc.meta.get("citation-style"))
        .map(weavon::shared::stringify_meta)
    else {
        return;
    };
    if name.contains("://") || name.starts_with("file:") {
        return;
    }
    let name = Text::from(weavon_citeproc::style_file_name(&name));
    let found = find_resource(&name, settings, context).or_else(|| {
        let dirs: Vec<String> = context
            .state
            .all_data_dirs()
            .map(ToOwned::to_owned)
            .collect();
        dirs.into_iter().find_map(|dir| {
            let path = weavon::ast::join_text!(dir, "/csl/", name);
            context.host().file_exists(&path).then_some(path)
        })
    });
    if let Some(found) = found {
        let found = if name.strip_prefix("./") == Some(found.as_str()) {
            name.clone()
        } else {
            found.into_text()
        };
        context.report(LogMessage::LoadedResource(name, found));
    }
}

#[cold]
#[inline(never)]
pub(crate) fn citation_keys(
    meta: Meta,
    base_dir: &str,
    context: &mut Context,
) -> Result<std::collections::BTreeSet<String>> {
    let doc = Pandoc {
        meta,
        blocks: Vec::new(),
    };
    let options = metadata_options(&ReaderOptions::default(), "");
    let resource_path = VecDeque::from([base_dir.to_owned()]);
    let references = with_citation_hooks(
        &resource_path,
        &options,
        false,
        None,
        None,
        context,
        |context, mut hooks| weavon_citeproc::filter::collect_references(context, &doc, &mut hooks),
    )?;
    let mut keys = std::collections::BTreeSet::new();
    for reference in references {
        keys.insert(reference.id);
    }
    Ok(keys)
}

#[cfg(feature = "lua")]
pub(crate) fn run_lua_citeproc(
    context: &mut Context,
    doc: &mut Pandoc,
    environment: &weavon_lua::FilterEnvironment,
) -> Result<()> {
    let options = metadata_options(&environment.reader_options, "");
    let resource_path = environment
        .resource_path
        .iter()
        .map(ToString::to_string)
        .collect();
    let bypass_sandbox = environment.sandbox && environment.mode == weavon_lua::Mode::Full;
    let (abbrev_guard, abbrev_name) = CitationAbbrevGuard::new(doc);
    with_citation_hooks(
        &resource_path,
        &options,
        bypass_sandbox,
        None,
        abbrev_name.as_deref(),
        context,
        |context, hooks| {
            weavon_citeproc::filter::process_citations(context, abbrev_guard.doc, hooks)
        },
    )
}

#[cfg(feature = "lua")]
pub(crate) fn with_lua_citation_hooks<T>(
    context: &mut Context,
    environment: &weavon_lua::FilterEnvironment,
    run: impl FnOnce(&mut Context, weavon_citeproc::filter::Hooks<'_>) -> Result<T>,
) -> Result<T> {
    let options = metadata_options(&environment.reader_options, "");
    let resource_path = environment
        .resource_path
        .iter()
        .map(ToString::to_string)
        .collect();
    let bypass_sandbox = environment.sandbox && environment.mode == weavon_lua::Mode::Full;
    with_citation_hooks(
        &resource_path,
        &options,
        bypass_sandbox,
        None,
        None,
        context,
        run,
    )
}

#[inline(never)]
fn find_citation_resource(
    context: &mut Context,
    name: &str,
    resource_path: &VecDeque<String>,
    abbrev_name: Option<&str>,
) -> Option<String> {
    if let Some(found) = resource_candidates(name, resource_path)
        .into_iter()
        .find(|candidate| context.host().file_exists(candidate))
    {
        return Some(found);
    }
    if abbrev_name != Some(name) {
        return None;
    }
    let dirs: Vec<String> = context
        .state
        .all_data_dirs()
        .map(ToOwned::to_owned)
        .collect();
    for dir in dirs {
        let path = weavon::ast::join_text!(dir, "/csl/", name);
        if context.host().file_exists(&path) {
            return Some(path);
        }
    }
    None
}

fn with_citation_hooks<T>(
    resource_path: &VecDeque<String>,
    options: &ReaderOptions,
    sandbox: bool,
    depfile: Option<&super::Depfile>,
    abbrev_name: Option<&str>,
    context: &mut Context,
    run: impl FnOnce(&mut Context, weavon_citeproc::filter::Hooks<'_>) -> Result<T>,
) -> Result<T> {
    let mut find = |context: &mut Context, name: &str| {
        find_citation_resource(context, name, resource_path, abbrev_name)
    };
    let mut yaml = |context: &mut Context, text: &str, path: &str| {
        yaml_references(text, path, options, context)
    };
    let saved = sandbox.then(|| context.replace_host(Box::new(weavon::NativeHost)));
    let guard = RestoreHost { context, saved };
    let mut bib = weavon_bibtex::references;
    let hooks = weavon_citeproc::filter::Hooks {
        find_resource: &mut find,
        yaml_references: &mut yaml,
        bib_references: Some(&mut bib),
    };
    match depfile.filter(|_| guard.saved.is_some()) {
        Some(depfile) => guard
            .context
            .with_host_layer(|lent| depfile.layer(lent), |context| run(context, hooks)),
        None => run(&mut *guard.context, hooks),
    }
}

/// Puts the saved host back into the context when it drops, also when the
/// citation run panics.
struct RestoreHost<'a> {
    context: &'a mut Context,
    saved: Option<Box<dyn weavon::Host>>,
}

impl Drop for RestoreHost<'_> {
    fn drop(&mut self) {
        if let Some(host) = self.saved.take() {
            self.context.replace_host(host);
        }
    }
}

/// The `references` of a CSL YAML bibliography, with the strings read as
/// Markdown, as in a metadata file.
#[inline(never)]
pub(crate) fn yaml_references(
    text: &str,
    path: &str,
    options: &ReaderOptions,
    context: &mut Context,
) -> Result<Vec<MetaValue>> {
    let limits = Limits {
        max_depth: context.limits.max_nesting_depth,
        ..Limits::default()
    };
    let entrance = Entrance::MetadataFile { name: path };
    let root = weavon_yaml::parse(text, limits)
        .map_err(|error| Error::Parse(error.report(entrance).into_text()))?;
    if let Kind::Mapping(entries) = &root.kind {
        for (key, value) in entries {
            if key.as_str() == Some("references")
                && let MetaValue::MetaList(items) = yaml_to_meta(value, options, context)?
            {
                return Ok(items);
            }
        }
    }
    Ok(Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sandbox host must be restored after the citation run returns and
    /// also when it unwinds from a panic.
    #[test]
    fn the_citation_hooks_restore_the_host_after_a_panic() {
        let mut context = Context::new(Box::new(super::super::resources::SandboxHost::default()));
        let options = ReaderOptions::default();
        let path = VecDeque::new();
        let seen = with_citation_hooks(
            &path,
            &options,
            true,
            None,
            None,
            &mut context,
            |context, _| Ok(context.host().is_sandboxed()),
        );
        assert!(!seen.unwrap());
        assert!(context.host().is_sandboxed());
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            with_citation_hooks(
                &path,
                &options,
                true,
                None,
                None,
                &mut context,
                |_, _| -> Result<()> { panic!("citation run") },
            )
        }));
        assert!(result.is_err());
        assert!(context.host().is_sandboxed());
    }

    #[test]
    fn chinese_lang_tags_resolve_to_embedded_simplified_and_traditional_translations() {
        let cases = [
            ("zh", "图", "摘要"),
            ("zh-CN", "图", "摘要"),
            ("zh-SG", "图", "摘要"),
            ("zh-TW", "圖", "摘要"),
            ("zh-HK", "圖", "摘要"),
            ("zh-MO", "圖", "摘要"),
        ];
        for (tag, expected_figure, expected_abstract) in cases {
            let mut context = Context::pure().with_compat(weavon::CompatMode::Native);
            load_translations(Some(tag), Phase::Reader, "/nonexistent", &mut context);
            assert_eq!(
                context.term(weavon::Term::Figure).as_str(),
                expected_figure,
                "figure label for {tag}"
            );
            assert_eq!(
                context.term(weavon::Term::Abstract).as_str(),
                expected_abstract,
                "abstract label for {tag}"
            );
            assert!(
                context.log().is_empty(),
                "unexpected warnings for {tag}: {:?}",
                context.log()
            );
        }

        // Compat mode preserves <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> behavior: zh/zh-CN/zh-TW do not
        // fall back to zh-Hans/zh-Hant and emit the missing-translations log.
        for tag in ["zh", "zh-CN", "zh-TW"] {
            let mut compat = Context::pure().with_compat(weavon::CompatMode::Pandoc3_14);
            load_translations(Some(tag), Phase::Reader, "/nonexistent", &mut compat);
            assert_eq!(
                compat.term(weavon::Term::Figure).as_str(),
                "",
                "compat mode must not load zh-Hans/zh-Hant fallback for {tag}"
            );
            assert!(
                compat.log().iter().any(|msg| matches!(
                    msg,
                    LogMessage::CouldNotLoadTranslations(_, path)
                        if path.as_str() == "translations/zh.yaml"
                )),
                "compat mode must preserve Pandoc 3.14 translation warning for {tag}: {:?}",
                compat.log()
            );
        }
    }
}
