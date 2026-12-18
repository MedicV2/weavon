//! `weavon lint`: document checks (ADR 34 item 9).

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use weavon::ast::SortCold as _;
use weavon::ast::slicing::SliceExt as _;
use weavon::shared::IntoText;

use weavon::ast::{Meta, MetaValue};
use weavon::lint::{
    LintOptions, RuleLevel, collect_document_ids, is_known_rule, lint_document,
    parse_error_line_col,
};
use weavon::{
    ByteSpan, CompatMode, Context, Diagnostic, DiagnosticFormat, FileId, Host as _, Result,
    Severity, SourceMap,
};

use super::args::{Arg, Args};
use super::check::{FailOn, Report};
use super::document::{LoadOptions, Loaded, is_stdin, load_bytes, native_context, read_bytes};
use crate::native::config::Loaded as Project;

const KNOWN: &str =
    "from diagnostics disable no-check-files fail-on bibliography config no-config help";

/// Maximum sibling book chapters scanned for cross-chapter target resolution.
const MAX_BOOK_CHAPTERS: usize = 4096;

/// Maximum cumulative bytes read from sibling book chapters during lint.
const MAX_SIBLING_CHAPTER_BYTES: usize = 32 << 20;

const MAX_BIBLIOGRAPHY_BYTES: u64 = 32 << 20;

pub(super) struct Lint {
    from: Option<String>,
    disabled: BTreeSet<String>,
    check_files: bool,
    config_path: Option<String>,
    no_config: bool,
    bibliographies: Vec<String>,
    inputs: Vec<String>,
}

impl Lint {
    pub(super) fn of_check(from: Option<String>, input: String, sandbox: bool) -> Lint {
        Lint {
            from,
            disabled: if sandbox {
                BTreeSet::from(["W009".to_owned()])
            } else {
                BTreeSet::new()
            },
            check_files: !sandbox,
            config_path: None,
            no_config: sandbox,
            bibliographies: Vec::new(),
            inputs: vec![input],
        }
    }

    fn parse(arguments: &[String]) -> Result<(DiagnosticFormat, FailOn, Lint)> {
        let mut args = Args::new("lint", KNOWN, arguments);
        let mut from = None;
        let mut format = DiagnosticFormat::Human;
        let mut disabled = BTreeSet::new();
        let mut check_files = true;
        let mut fail_on = FailOn::WARNING;
        let mut config_path = None;
        let mut no_config = false;
        let mut bibliographies = Vec::new();
        let mut inputs = Vec::new();
        while let Some(arg) = args.next_arg() {
            match arg {
                Arg::Option(name, value) => weavon::ast::match_name! { name.as_str(),
                    "-f" | "--from" => from = Some(args.value(&name, value)?),
                    "--config" => config_path = Some(args.value(&name, value)?),
                    "--bibliography" => bibliographies.push(args.value(&name, value)?),
                    "--no-config" => {
                        args.flag(&name, value)?;
                        no_config = true;
                    },
                    "--diagnostics" => {
                        let value = args.value(&name, value)?;
                        format = DiagnosticFormat::parse(&value).ok_or_else(|| {
                            crate::opt_err_fmt(format_args!(
                                "weavon lint: unknown --diagnostics value '{value}'. The values are human, json and sarif."
                            ))
                        })?;
                    },
                    "--disable" => {
                        let rules = args.value(&name, value)?;
                        for rule in rules
                            .split(',')
                            .map(str::trim)
                            .filter(|rule| !rule.is_empty())
                        {
                            let code = rule.to_ascii_uppercase();
                            if !is_known_rule(&code) {
                                return Err(crate::opt_err_fmt(format_args!(
                                    "weavon lint: unknown rule '{rule}' in --disable. Known rules are W001..W010."
                                )));
                            }
                            disabled.insert(code);
                        }
                    },
                    "--no-check-files" => {
                        args.flag(&name, value)?;
                        check_files = false;
                    },
                    "--fail-on" => fail_on = FailOn::parse("lint", &args.value(&name, value)?)?,
                    _ => return Err(args.unknown(&name)),
                },
                Arg::Positional(path) => inputs.push(path),
            }
        }
        if inputs.is_empty() {
            inputs.push("-".to_owned());
        }
        let lint = Lint {
            from,
            disabled,
            check_files,
            config_path,
            no_config,
            bibliographies,
            inputs,
        };
        Ok((format, fail_on, lint))
    }
}

pub(super) fn findings(lint: Lint) -> Result<(Vec<Diagnostic>, SourceMap)> {
    let Lint {
        from,
        mut disabled,
        check_files,
        config_path,
        no_config,
        bibliographies,
        inputs,
    } = lint;
    let project = if no_config {
        None
    } else {
        let native = crate::native::NativeSettings {
            config: config_path,
            ..Default::default()
        };
        crate::native::config::load(&native, false, &inputs, None, &mut weavon::NativeHost)?
    };
    let rules = project
        .as_ref()
        .map_or(&[][..], |project| &project.config.lint_rules);
    for (code, level) in rules {
        if *level == RuleLevel::Off {
            disabled.insert(code.clone());
        }
    }
    let mut findings = Vec::new();
    let shared_keys = if disabled.contains("W009") {
        Keys::NoBibliography
    } else {
        read_shared_keys(bibliographies, project.as_ref(), &mut findings)
    };
    let mut prepared = Vec::with_capacity(inputs.len());
    for input in &inputs {
        let mut context = native_context();
        // Suppress raw reader warnings (such as Duplicate identifier) on stderr
        // because lint emits structured diagnostics in human/json/sarif form.
        context.set_show_messages(false);
        // The readers record the source span of each node, so that each
        // finding has the exact range of its node.
        context.set_track_source_spans(true);
        let load_options = LoadOptions {
            from: from.clone(),
            ..LoadOptions::default()
        };
        let bytes = read_bytes(Some(input), &mut context)?;
        let file_name = if is_stdin(Some(input)) {
            ""
        } else {
            input.as_str()
        };
        match load_bytes(&bytes, file_name, &load_options, &mut context) {
            Ok(loaded) => {
                let ids = collect_document_ids(&loaded.doc);
                prepared.push(PreparedInput::Loaded {
                    input: input.clone(),
                    loaded: Box::new(loaded),
                    context: Box::new(context),
                    ids,
                });
            }
            Err(err @ weavon::Error::Parse(_)) => {
                let text = String::from_utf8_lossy(&bytes).into_owned();
                prepared.push(PreparedInput::ParseError {
                    input: input.clone(),
                    text,
                    message: err.to_string(),
                });
            }
            Err(err) => return Err(err),
        }
    }

    let book = collect_book_chapter_targets(project.as_ref(), from.as_deref(), &inputs);

    let mut sources = SourceMap::new();
    for idx in 0..prepared.len() {
        let mut known_targets = match prepared.at(idx) {
            PreparedInput::Loaded { input, .. } if book.has_chapter(input) => book.targets.clone(),
            _ => BTreeSet::new(),
        };
        for (other_idx, item) in prepared.iter().enumerate() {
            if other_idx != idx
                && let PreparedInput::Loaded { ids, .. } = item
            {
                known_targets.extend(ids.iter().cloned());
            }
        }
        match &mut prepared[idx] {
            PreparedInput::Loaded {
                input,
                loaded,
                context,
                ..
            } => {
                let input = input.as_str();
                let file = loaded.text.as_ref().map(|text| {
                    let name = if input == "-" { "<stdin>" } else { input };
                    sources.add_file(name, text.as_str())
                });
                let base_dir = (input != "-").then(|| crate::native::config::parent_folder(input));
                let own_keys = bibliography_meta(&loaded.doc.meta)
                    .filter(|_| !disabled.contains("W009"))
                    .map_or(Keys::NoBibliography, |meta| {
                        let span = file.map(|file| ByteSpan::new(file, 0, 0));
                        let reach = base_dir.as_deref().map_or(Reach::Nothing, |dir| {
                            Reach::Folder(project_root(project.as_ref(), dir))
                        });
                        let base_dir = base_dir.as_deref().unwrap_or(".");
                        read_keys(meta, base_dir, reach, span, &mut findings)
                    });
                let options = LintOptions {
                    base_dir,
                    check_local_files: check_files,
                    known_citations: shared_keys.clone().join(own_keys).known(),
                    known_targets,
                    disabled_rules: disabled.clone(),
                };
                let diagnostics =
                    lint_document(&loaded.doc, loaded.text.as_deref(), &options, context);
                findings.extend(diagnostics.into_iter().map(|mut diagnostic| {
                    move_spans(&mut diagnostic, file);
                    if rules.iter().any(|(code, level)| {
                        *level == RuleLevel::Error && *code == diagnostic.code.as_str()
                    }) {
                        diagnostic.severity = Severity::Error;
                    }
                    diagnostic
                }));
            }
            PreparedInput::ParseError {
                input,
                text,
                message,
            } => {
                let name = if input == "-" { "<stdin>" } else { input };
                let file = sources.add_file(name, text.as_str());
                let mut diagnostic = Diagnostic::error("E_PARSE", message.clone());
                if let Some(span) = span_from_error_message(message, text, file) {
                    diagnostic = diagnostic.with_span(span);
                }
                findings.push(diagnostic);
            }
        }
    }
    findings.extend(book.note);
    // Sort findings deterministically by (file, start byte / line+col, end byte, code).
    findings.sort_cold_by(|a, b| {
        let loc_a = a
            .primary
            .map(|span| (span.file.0, span.start, span.end))
            .unwrap_or((u32::MAX, u32::MAX, u32::MAX));
        let loc_b = b
            .primary
            .map(|span| (span.file.0, span.start, span.end))
            .unwrap_or((u32::MAX, u32::MAX, u32::MAX));
        loc_a
            .cmp(&loc_b)
            .then_with(|| a.code.as_str().cmp(b.code.as_str()))
    });
    Ok((findings, sources))
}

#[inline(never)]
pub(super) fn run(arguments: &[String]) -> Result<i32> {
    let (format, fail_on, lint) = Lint::parse(arguments)?;
    Report {
        diagnostics: Some(findings(lint)?),
        loss: None,
    }
    .write(format, fail_on)
}

#[derive(Clone)]
enum Keys {
    NoBibliography,
    Unreadable,
    Known(BTreeSet<String>),
}

impl Keys {
    fn join(self, other: Keys) -> Keys {
        match (self, other) {
            (Keys::Unreadable, _) | (_, Keys::Unreadable) => Keys::Unreadable,
            (Keys::NoBibliography, keys) | (keys, Keys::NoBibliography) => keys,
            (Keys::Known(mut first), Keys::Known(second)) => {
                first.extend(second);
                Keys::Known(first)
            }
        }
    }

    fn known(self) -> Option<BTreeSet<String>> {
        match self {
            Keys::Known(keys) => Some(keys),
            Keys::NoBibliography | Keys::Unreadable => None,
        }
    }
}

fn read_shared_keys(
    mut files: Vec<String>,
    project: Option<&Project>,
    findings: &mut Vec<Diagnostic>,
) -> Keys {
    if let Some(project) = project.filter(|project| !project.config.base.bibliography.is_empty()) {
        if project.trust.is_trusted() {
            files.extend(project.config.base.bibliography.iter().cloned());
        } else {
            crate::native::config::warn(&weavon::ast::join_text!(
                project.name(),
                ": 'bibliography' needs trust and was skipped. Run 'weavon trust' to trust the file."
            ));
        }
    }
    if files.is_empty() {
        return Keys::NoBibliography;
    }
    let mut meta = Meta::default();
    meta.insert(
        "bibliography",
        MetaValue::MetaList(
            files
                .into_iter()
                .map(|file| MetaValue::MetaString(file.into_text()))
                .collect(),
        ),
    );
    read_keys(meta, ".", Reach::Any, None, findings)
}

fn bibliography_meta(meta: &Meta) -> Option<Meta> {
    let mut out = Meta::default();
    let files: Vec<MetaValue> = match meta.get("bibliography") {
        Some(MetaValue::MetaList(items)) => items.as_slice(),
        value => value.map_or(&[][..], std::slice::from_ref),
    }
    .iter()
    .filter(|file| has_text(file))
    .cloned()
    .collect();
    if !files.is_empty() {
        out.insert("bibliography", MetaValue::MetaList(files));
    }
    if let Some(references @ MetaValue::MetaList(items)) = meta.get("references")
        && items.iter().any(|item| {
            matches!(item, MetaValue::MetaMap(fields)
                if fields.iter().any(|(key, id)| key.eq_ignore_ascii_case("id") && has_text(id)))
        })
    {
        out.insert("references", references.clone());
    }
    (!out.is_empty()).then_some(out)
}

fn has_text(value: &MetaValue) -> bool {
    matches!(
        value,
        MetaValue::MetaString(_) | MetaValue::MetaInlines(_) | MetaValue::MetaBlocks(_)
    ) && !weavon::shared::stringify_meta(value).trim().is_empty()
}

fn project_root(project: Option<&Project>, dir: &str) -> PathBuf {
    let real = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let dir = real(Path::new(dir));
    let home = ["HOME", "USERPROFILE"]
        .into_iter()
        .find_map(|name| {
            weavon::NativeHost
                .environment_variable(name)
                .filter(|home| !home.is_empty())
        })
        .map(|home| real(Path::new(&home)));
    let temp = real(&std::env::temp_dir());
    let holds_other_projects = |folder: &Path| {
        folder.parent().is_none() || Some(folder) == home.as_deref() || folder == temp.as_path()
    };
    project
        .filter(|project| project.trust.is_trusted())
        .and_then(|project| project.config.base.config_path.as_deref())
        .map(|config| real(Path::new(&crate::native::config::parent_folder(config))))
        .filter(|folder| dir.starts_with(folder) && !holds_other_projects(folder))
        .or_else(|| {
            dir.ancestors()
                .take_while(|folder| !holds_other_projects(folder))
                .find(|folder| folder.join(".git").exists())
                .map(Path::to_path_buf)
        })
        .unwrap_or(dir)
}

enum Reach {
    Any,
    Folder(PathBuf),
    Nothing,
}

struct BibliographyHost {
    reach: Reach,
}

impl BibliographyHost {
    fn confine(&self, path: &str) -> std::io::Result<PathBuf> {
        let network_path = matches!(path.as_bytes(), [b'/' | b'\\', b'/' | b'\\', ..]);
        match &self.reach {
            Reach::Any => std::fs::canonicalize(path),
            Reach::Folder(root) if !network_path => std::fs::canonicalize(path).and_then(|real| {
                if real.starts_with(root) {
                    Ok(real)
                } else {
                    Err(outside())
                }
            }),
            _ => Err(outside()),
        }
    }
}

#[cold]
#[inline(never)]
fn outside() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::PermissionDenied,
        "outside the project folder",
    )
}

impl weavon::Host for BibliographyHost {
    fn read_file_limited(&mut self, path: &str, max_bytes: usize) -> std::io::Result<Vec<u8>> {
        weavon::read_regular_nofollow_file(&self.confine(path)?, Some(max_bytes))
    }

    fn file_exists(&mut self, path: &str) -> bool {
        self.confine(path).is_ok_and(|path| path.is_file())
    }
}

fn read_keys(
    meta: Meta,
    base_dir: &str,
    reach: Reach,
    span: Option<ByteSpan>,
    findings: &mut Vec<Diagnostic>,
) -> Keys {
    let help = match &reach {
        Reach::Any => None,
        Reach::Folder(root) => Some(weavon::ast::join_text!("the front matter can name only a regular file in the project folder ", root.display())),
        Reach::Nothing => Some(
            "standard input has no folder, so its front matter can name no file. Use --bibliography."
                .to_owned(),
        ),
    };
    let mut context = Context::new(Box::new(BibliographyHost { reach }));
    context.set_compat_mode(CompatMode::Native);
    context.set_show_messages(false);
    context.limits.max_nesting_depth = crate::CLI_MAX_NESTING_DEPTH;
    context.limits.max_resource_size = MAX_BIBLIOGRAPHY_BYTES;
    match crate::convert::citation_keys(meta, base_dir, &mut context) {
        Ok(keys) => Keys::Known(keys),
        Err(error) => {
            let mut diagnostic = Diagnostic::error(
                "E_BIBLIOGRAPHY",
                weavon::ast::join_text!(
                    "the bibliography cannot be read, so W009 did not run: ",
                    error
                ),
            );
            if let Some(span) = span {
                diagnostic = diagnostic.with_span(span);
            }
            if let Some(help) = help {
                diagnostic = diagnostic.with_help(help);
            }
            findings.push(diagnostic);
            Keys::Unreadable
        }
    }
}

/// Moves the spans of a diagnostic from the file of its own run to the
/// file of the combined map. A binary input has no file, so its spans go.
fn move_spans(diagnostic: &mut Diagnostic, file: Option<FileId>) {
    let place = |span: ByteSpan| file.map(|file| ByteSpan::new(file, span.start, span.end));
    diagnostic.primary = diagnostic.primary.and_then(place);
    diagnostic
        .secondary
        .retain_mut(|labeled| match place(labeled.span) {
            Some(span) => {
                labeled.span = span;
                true
            }
            None => false,
        });
}

fn span_from_error_message(message: &str, text: &str, file: FileId) -> Option<ByteSpan> {
    let (line, col) = parse_error_line_col(message)?;
    let target_line = line.saturating_sub(1) as usize;
    let target_col = col.saturating_sub(1) as usize;
    let mut offset = 0usize;
    for (idx, raw_line) in text.split_inclusive('\n').enumerate() {
        if idx == target_line {
            let line_body = raw_line.trim_end_matches(['\r', '\n']);
            let col_byte = line_body
                .char_indices()
                .nth(target_col)
                .map_or(line_body.len(), |(b, _)| b);
            let start = offset + col_byte;
            let end = line_body
                .at(col_byte..)
                .chars()
                .next()
                .map_or(start, |c| start + c.len_utf8());
            return Some(ByteSpan::new(
                file,
                u32::try_from(start).ok()?,
                u32::try_from(end).ok()?,
            ));
        }
        offset += raw_line.len();
    }
    let eof = u32::try_from(offset).ok()?;
    Some(ByteSpan::new(file, eof, eof))
}

enum PreparedInput {
    Loaded {
        input: String,
        loaded: Box<Loaded>,
        context: Box<Context>,
        ids: BTreeSet<String>,
    },
    ParseError {
        input: String,
        text: String,
        message: String,
    },
}

/// The link targets of the sibling chapters of a book, which only the
/// inputs that the book lists as chapters can use.
#[derive(Default)]
struct BookTargets {
    /// The real paths of the inputs that the book lists as chapters.
    chapters: HashSet<PathBuf>,
    targets: BTreeSet<String>,
    note: Option<Diagnostic>,
}

impl BookTargets {
    fn has_chapter(&self, input: &str) -> bool {
        std::fs::canonicalize(input).is_ok_and(|path| self.chapters.contains(&path))
    }
}

/// Strips extensions that read external files or rewrite cross-references so
/// sibling chapter target discovery stays bounded and side-effect free.
fn safe_sibling_format(spec: &str) -> String {
    let stripped = weavon::config::strip_charts(&weavon::config::strip_include(spec));
    let start = stripped.find(['+', '-']).unwrap_or(stripped.len());
    let mut out = stripped.at(..start).to_owned();
    let mut rest = stripped.at(start..);
    while let Some(sign) = rest.chars().next() {
        let tail = rest.at(1..);
        let end = tail.find(['+', '-']).unwrap_or(tail.len());
        let (name, next) = tail.split_at(end);
        rest = next;
        if !(sign == '+' && name.eq_ignore_ascii_case("x_crossref")) {
            out.push(sign);
            out.push_str(name);
        }
    }
    out
}

/// Discovers sibling book chapters declared in `weavon.yaml` (or `--config`)
/// and collects their element identifiers for cross-chapter reference checks.
/// The targets apply only to an input that the book lists as a chapter.
///
/// Strictly confines reads to regular files inside the project root and bounds
/// both chapter count and cumulative bytes read. Each sibling chapter that a
/// bound, a trust check, a read error or a parse error skips counts in one
/// `I_BOOK_SCAN` diagnostic.
fn collect_book_chapter_targets(
    project: Option<&Project>,
    from: Option<&str>,
    inputs: &[String],
) -> BookTargets {
    let file_inputs: Vec<&String> = inputs
        .iter()
        .filter(|path| !is_stdin(Some(path.as_str())))
        .collect();
    let Some(config) = project.map(|project| &project.config.base) else {
        return BookTargets::default();
    };
    if config.chapters.is_empty() || file_inputs.is_empty() {
        return BookTargets::default();
    }
    let mut host = weavon::NativeHost;
    let project_dir = config
        .config_path
        .as_deref()
        .map(crate::native::config::parent_folder)
        .unwrap_or_else(|| ".".to_owned());
    let Ok(canonical_project_root) = std::fs::canonicalize(&project_dir) else {
        return BookTargets::default();
    };

    let inputs: HashSet<PathBuf> = file_inputs
        .iter()
        .filter_map(|path| std::fs::canonicalize(path).ok())
        .collect();

    let sibling_load = LoadOptions {
        from: from.map(safe_sibling_format),
        ..LoadOptions::default()
    };
    let (targets, unscanned, chapters) = scan_chapters(
        &config.chapters,
        inputs,
        &canonical_project_root,
        |chapter| std::fs::canonicalize(chapter).ok(),
        |path, chapter, remaining_bytes| {
            let mut context = sibling_context();
            let per_file_limit = usize::try_from(context.limits.max_input_size)
                .unwrap_or(*remaining_bytes)
                .min(*remaining_bytes);
            let bytes = host
                .read_regular_file(&path.to_string_lossy(), Some(per_file_limit))
                .ok()?;
            *remaining_bytes = remaining_bytes.saturating_sub(bytes.len());
            let loaded = load_bytes(&bytes, chapter, &sibling_load, &mut context).ok()?;
            Some(collect_document_ids(&loaded.doc))
        },
    );
    let note = unscanned.first().filter(|_| !chapters.is_empty()).map(|first| {
        Diagnostic::info(
            "I_BOOK_SCAN",
            match unscanned.len() {
                1 => "1 book chapter was not scanned for link targets, so a W005 or W008 finding about a target in it can be wrong".to_owned(),
                count => weavon::ast::join_text!(count, " book chapters were not scanned for link targets, so a W005 or W008 finding about a target in them can be wrong"),
            },
        )
        .with_help(format!(
            "the first one is {}. The scan reads regular files in the project folder, at most {} chapters and {} MiB",
            first,
            MAX_BOOK_CHAPTERS,
            MAX_SIBLING_CHAPTER_BYTES >> 20
        ))
    });
    BookTargets {
        chapters,
        targets,
        note,
    }
}

/// Returns the context that parses a sibling chapter of a book. Its host
/// reads no file and no network resource, so an include, an input or an
/// image of a chapter from an untrusted `weavon.yaml` stays unread.
fn sibling_context() -> Context {
    let mut context = Context::new(Box::new(weavon::PureHost::sandboxed()));
    context.set_compat_mode(CompatMode::Native);
    context.limits.max_nesting_depth = crate::CLI_MAX_NESTING_DEPTH;
    context.set_show_messages(false);
    context
}

/// Reads the link targets of the sibling chapters of a book. `resolve`
/// gives the real path of a chapter, and `scan` reads the targets of a
/// chapter in the project folder `root` within the remaining bytes. Each
/// entry of `chapters` takes one of the `MAX_BOOK_CHAPTERS` places, except
/// the first entry for each file of `inputs`. A chapter that resolves to an
/// input file or to an earlier chapter is not scanned and not returned.
/// After the last place or the last byte, the scan resolves no other entry
/// and counts each of them as not read. Returns the targets, the chapters
/// that the scan did not read, and the inputs that are chapters.
fn scan_chapters<'c>(
    chapters: &'c [String],
    mut inputs: HashSet<PathBuf>,
    root: &Path,
    mut resolve: impl FnMut(&str) -> Option<PathBuf>,
    mut scan: impl FnMut(&Path, &str, &mut usize) -> Option<BTreeSet<String>>,
) -> (BTreeSet<String>, Vec<&'c str>, HashSet<PathBuf>) {
    let mut seen = HashSet::new();
    let mut members = HashSet::new();
    let mut targets = BTreeSet::new();
    let mut remaining_chapters = MAX_BOOK_CHAPTERS;
    let mut remaining_bytes = MAX_SIBLING_CHAPTER_BYTES;
    let mut unscanned = Vec::new();
    for (index, chapter) in chapters.iter().enumerate() {
        if remaining_chapters == 0 || remaining_bytes == 0 {
            unscanned.extend(chapters.at(index..).iter().map(String::as_str));
            break;
        }
        let canonical = resolve(chapter);
        if let Some(path) = &canonical
            && inputs.remove(path)
        {
            seen.insert(path.clone());
            members.insert(path.clone());
            continue;
        }
        remaining_chapters -= 1;
        if canonical
            .as_ref()
            .is_some_and(|path| !seen.insert(path.clone()))
        {
            continue;
        }
        let ids = canonical
            .filter(|path| path.starts_with(root))
            .and_then(|path| scan(&path, chapter, &mut remaining_bytes));
        match ids {
            Some(ids) => targets.extend(ids),
            None => unscanned.push(chapter.as_str()),
        }
    }
    (targets, unscanned, members)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_help_names_each_option() {
        let usage = super::super::Subcommand::Lint.usage();
        for name in KNOWN.split_whitespace() {
            assert!(
                usage.contains(&format!("--{name}")),
                "weavon lint --help does not name --{name}"
            );
        }
    }

    #[test]
    fn a_front_matter_names_no_network_path() {
        let host = BibliographyHost {
            reach: Reach::Folder(PathBuf::from("/project")),
        };
        for path in [r"\\attacker\share\refs.bib", "//attacker/share/refs.bib"] {
            let error = host.confine(path).expect_err(path);
            assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied, "{path}");
        }
    }

    #[test]
    fn the_folder_of_a_file_at_a_root_is_the_root() {
        use crate::native::config::parent_folder;
        assert_eq!(parent_folder("C:/doc.md"), "C:/");
        assert_eq!(parent_folder("/doc.md"), "/");
        assert_eq!(parent_folder("docs/doc.md"), "docs");
        assert_eq!(parent_folder("doc.md"), ".");
        #[cfg(windows)]
        assert_eq!(parent_folder("C:\\doc.md"), "C:\\");
    }

    #[test]
    fn the_chapter_scan_resolves_no_chapter_after_its_budget() {
        let chapters: Vec<String> = (0..3 * MAX_BOOK_CHAPTERS)
            .map(|n| format!("ch{n}.md"))
            .collect();
        let mut resolved = 0;
        let (targets, unscanned, _) = scan_chapters(
            &chapters,
            HashSet::new(),
            Path::new("/book"),
            |chapter| {
                resolved += 1;
                Some(Path::new("/elsewhere").join(chapter))
            },
            |_, _, _| None,
        );
        assert!(targets.is_empty());
        assert_eq!(unscanned.len(), chapters.len());
        assert_eq!(resolved, MAX_BOOK_CHAPTERS);
    }
}
