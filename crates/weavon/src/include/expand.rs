//! Expands the include directives of a document, one file at a time.

use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Attr, Block, Meta};
use weavon_core::{
    CompatMode, Context, Error, FormatId, ReaderOptions, Source, Sources, default_extensions,
};

use crate::WeavonResult as Result;
use crate::formats;
use crate::util::{child_block_lists_mut, is_absolute_path, join_path, parent_dir};

use super::data::{self, DataFormat, JsonOutcome};
use super::{
    Directive, IncludeOptions, MAX_INCLUDE_BYTES, decode_file, fail, format_for_path, is_within,
    select_text, shift_headings,
};

pub(super) struct State<'a> {
    options: &'a IncludeOptions,
    reader_options: ReaderOptions,
    /// The working folder of the host, for relative paths.
    working_dir: Option<String>,
    /// The absolute root folder.
    root: String,
    /// The root folder with its links resolved, when the host has real files.
    pub(super) canonical_root: Option<String>,
    max_total_bytes: usize,
    /// The number of expansions so far.
    expansions: usize,
    /// The size of the included text so far, in bytes.
    total_bytes: usize,
    /// The largest stack length so far.
    deepest: usize,
    /// The path of each expansion, in order, with repeats.
    visits: Vec<String>,
    /// The expanded content of each file selection.
    cache: Vec<(CacheKey, Expanded)>,
    /// The chain of open files, the root first.
    stack: Vec<String>,
    pub(super) included: Vec<String>,
}

/// A file and the directive attributes that select and parse its text.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CacheKey {
    id: String,
    path: String,
    lines: Option<String>,
    start: Option<String>,
    end: Option<String>,
    code: Option<String>,
    dedent: bool,
    format: Option<String>,
    header: Option<String>,
    limit: Option<String>,
    columns: Option<String>,
    caption: Option<String>,
    sheet: Option<String>,
    range: Option<String>,
    pointer: Option<String>,
}

/// The content of one expansion, with its nested expansions, and the cost
/// of the expansion.
#[derive(Debug, Clone)]
struct Expanded {
    blocks: Vec<Block>,
    meta: Meta,
    /// The number of expansions, the first one included.
    expansions: usize,
    /// The size of the included text, in bytes.
    bytes: usize,
    /// The paths of the expansions, the first one included.
    visits: Vec<String>,
    /// The nesting depth, 1 for a file without includes.
    depth: usize,
}

impl<'a> State<'a> {
    pub(super) fn new(
        options: &'a IncludeOptions,
        reader_options: ReaderOptions,
        working_dir: Option<String>,
        root: String,
        canonical_root: Option<String>,
        max_total_bytes: usize,
    ) -> Self {
        State {
            options,
            reader_options,
            working_dir,
            root,
            canonical_root,
            max_total_bytes,
            expansions: 0,
            total_bytes: 0,
            deepest: 0,
            visits: Vec::new(),
            cache: Vec::new(),
            stack: options
                .source_file
                .iter()
                .map(|file| join_path("", file))
                .collect(),
            included: Vec::new(),
        }
    }
}

impl State<'_> {
    /// Expands the directives of a list of blocks, and the directives in
    /// each nested list.
    pub(super) fn expand_list(
        &mut self,
        blocks: &mut Vec<Block>,
        dir: &str,
        meta: &mut Meta,
        context: &mut Context,
    ) -> Result<()> {
        let mut index = 0;
        while index < blocks.len() {
            if let Some(directive) = Directive::from_block(blocks.at(index)) {
                let replacement = self.include(&directive, dir, meta, context)?;
                let count = replacement.len();
                blocks.splice(index..=index, replacement);
                index += count;
                continue;
            }
            for list in child_block_lists_mut(blocks.at_mut(index)) {
                self.expand_list(list, dir, meta, context)?;
            }
            index += 1;
        }
        Ok(())
    }

    /// Reads, selects and parses one included file, or takes it from the
    /// cache.
    fn include(
        &mut self,
        directive: &Directive,
        dir: &str,
        meta: &mut Meta,
        context: &mut Context,
    ) -> Result<Vec<Block>> {
        context.check_deadline()?;
        if directive.file.is_empty() {
            return Err(fail(
                context,
                "E_INCLUDE_DIRECTIVE",
                "an include directive has no file".to_owned(),
                "add a file path, for example `!include chapter.md`",
            ));
        }
        let path = join_path(dir, &directive.file);
        if !self.options.allow_outside_root {
            self.check_root(&directive.file, &path, context)?;
        }
        if self.stack.contains(&path) {
            let mut chain = self.stack.clone();
            chain.push(path);
            let chain = chain.join(" -> ");
            return Err(fail(
                context,
                "E_INCLUDE_CYCLE",
                weavon_ast::join_text!("include cycle: ", chain),
                "remove one include directive of the chain",
            ));
        }
        self.check_depth(1, &path, context)?;
        let key = CacheKey {
            id: directive.id.clone(),
            path: path.clone(),
            lines: directive.lines.clone(),
            start: directive.start.clone(),
            end: directive.end.clone(),
            code: directive.code.clone(),
            dedent: directive.dedent,
            format: directive.format.clone(),
            header: directive.header.clone(),
            limit: directive.limit.clone(),
            columns: directive.columns.clone(),
            caption: directive.caption.clone(),
            sheet: directive.sheet.clone(),
            range: directive.range.clone(),
            pointer: directive.pointer.clone(),
        };
        let expanded = match self.cache.iter().find(|(k, _)| k == &key) {
            Some((_, hit)) => {
                let hit = hit.clone();
                self.check_depth(hit.depth, &path, context)?;
                self.spend(hit.expansions, hit.bytes, &path, context)?;
                self.deepest = self.deepest.max(self.stack.len() + hit.depth);
                for visit in &hit.visits {
                    if !self.included.contains(visit) {
                        self.included.push(visit.clone());
                    }
                }
                self.visits.extend(hit.visits.iter().cloned());
                hit
            }
            None => {
                let expanded = self.expand_file(directive, path.clone(), context)?;
                self.cache.push((key, expanded.clone()));
                expanded
            }
        };
        let mut blocks = expanded.blocks;
        if let Some(shift) = &directive.shift_headings {
            let shift: i64 = shift.trim().parse().map_err(|_| {
                fail(
                    context,
                    "E_INCLUDE_DIRECTIVE",
                    weavon_ast::join_text!(path, ": `shift-headings` is not a number: ", shift),
                    "use a whole number, for example `shift-headings=1`",
                )
            })?;
            shift_headings(&mut blocks, shift);
        }
        for (key, value) in expanded.meta.0 {
            meta.0.entry(key).or_insert(value);
        }
        Ok(blocks)
    }

    /// Reads, selects and parses one file, and expands its own directives.
    fn expand_file(
        &mut self,
        directive: &Directive,
        path: String,
        context: &mut Context,
    ) -> Result<Expanded> {
        let (expansions, bytes, visits) = (self.expansions, self.total_bytes, self.visits.len());
        let stack_len = self.stack.len();
        self.spend(1, 0, &path, context)?;
        self.visits.push(path.clone());
        let limit = usize::try_from(context.limits.max_input_size.min(MAX_INCLUDE_BYTES))
            .unwrap_or(usize::MAX);
        let bytes_read = match context.host().read_file_limited(&path, limit) {
            Ok(bytes) => bytes,
            Err(error) => {
                return Err(fail(
                    context,
                    "E_INCLUDE_READ",
                    weavon_ast::join_text!("cannot read the included file ", path, ": ", error),
                    "check the path; a relative path starts at the folder of the including file",
                ));
            }
        };
        let data_format = if directive.code.is_none() {
            DataFormat::detect(&path, directive.format.as_deref())
        } else {
            None
        };
        let (blocks, meta) = if let Some(data_fmt) = data_format {
            if !self.included.contains(&path) {
                self.included.push(path.clone());
            }
            self.deepest = self.deepest.max(stack_len + 1);
            let spec = directive.table_spec();
            let has_text_select = directive.lines.is_some()
                || directive.start.is_some()
                || directive.end.is_some()
                || directive.dedent;
            if data_fmt.is_binary() {
                self.spend(0, bytes_read.len(), &path, context)?;
                let blocks = data::parse_xlsx(&bytes_read, &spec, &path, context)?;
                (blocks, Meta::default())
            } else if data_fmt == DataFormat::Json {
                let text = decode_file(bytes_read, &path, context)?;
                let has_json_table_attrs = directive.format.is_some() || spec.has_table_attrs();
                if !has_json_table_attrs {
                    let selected = if has_text_select {
                        std::borrow::Cow::Owned(select_text(&text, directive).map_err(
                            |message| {
                                fail(
                                    context,
                                    "E_INCLUDE_DIRECTIVE",
                                    weavon_ast::join_text!(path, ": ", message),
                                    "check the `lines`, `start` and `end` attributes",
                                )
                            },
                        )?)
                    } else {
                        std::borrow::Cow::Borrowed(text.as_str())
                    };
                    self.spend(0, selected.len(), &path, context)?;
                    // A JSON table without `pointer` must be a top-level array `[...]`.
                    // Objects (including deeply nested Pandoc AST JSON) and text-selected
                    // non-arrays go straight to the regular Pandoc JSON reader so the
                    // table depth/value cap never rejects valid Pandoc AST JSON.
                    if selected.trim_start().starts_with('[') {
                        match data::parse_json(selected.as_bytes(), &spec, &path, context)? {
                            JsonOutcome::Blocks(blocks) => (blocks, Meta::default()),
                            JsonOutcome::PandocAst => self.parse_text_document(
                                selected.into_owned(),
                                "json",
                                &path,
                                context,
                            )?,
                        }
                    } else {
                        self.parse_text_document(selected.into_owned(), "json", &path, context)?
                    }
                } else {
                    self.spend(0, text.len(), &path, context)?;
                    match data::parse_json(text.as_bytes(), &spec, &path, context)? {
                        JsonOutcome::Blocks(blocks) => (blocks, Meta::default()),
                        JsonOutcome::PandocAst => {
                            self.parse_text_document(text, "json", &path, context)?
                        }
                    }
                }
            } else {
                let decoded = data::decode_delimited(bytes_read, &path, context)?;
                let selected = if has_text_select {
                    std::borrow::Cow::Owned(select_text(&decoded, directive).map_err(
                        |message| {
                            fail(
                                context,
                                "E_INCLUDE_DIRECTIVE",
                                weavon_ast::join_text!(path, ": ", message),
                                "check the `lines`, `start` and `end` attributes",
                            )
                        },
                    )?)
                } else {
                    std::borrow::Cow::Borrowed(decoded.as_str())
                };
                self.spend(0, selected.len(), &path, context)?;
                let blocks = data::parse_delimited(&selected, data_fmt, &spec, &path, context)?;
                (blocks, Meta::default())
            }
        } else {
            let text = decode_file(bytes_read, &path, context)?;
            let selected = select_text(&text, directive).map_err(|message| {
                fail(
                    context,
                    "E_INCLUDE_DIRECTIVE",
                    weavon_ast::join_text!(path, ": ", message),
                    "check the `lines`, `start` and `end` attributes",
                )
            })?;
            self.spend(0, selected.len(), &path, context)?;
            if !self.included.contains(&path) {
                self.included.push(path.clone());
            }
            self.deepest = self.deepest.max(stack_len + 1);
            if let Some(language) = &directive.code {
                let classes = if language.is_empty() {
                    Vec::new()
                } else {
                    vec![weavon_core::shared::text_from(language)]
                };
                let code = selected.trim_end_matches('\n');
                (
                    vec![Block::code_block(
                        Attr::new("", classes, vec![]),
                        weavon_core::shared::text_from(code),
                    )],
                    Meta::default(),
                )
            } else {
                let format = directive
                    .format
                    .clone()
                    .unwrap_or_else(|| format_for_path(&path).to_owned());
                self.parse_text_document(selected, &format, &path, context)?
            }
        };
        Ok(Expanded {
            blocks,
            meta,
            expansions: self.expansions - expansions,
            bytes: self.total_bytes - bytes,
            visits: self.visits.get(visits..).unwrap_or_default().to_vec(),
            depth: self.deepest.saturating_sub(stack_len).max(1),
        })
    }

    fn parse_text_document(
        &mut self,
        selected: String,
        format: &str,
        path: &str,
        context: &mut Context,
    ) -> Result<(Vec<Block>, Meta)> {
        let reader = formats::text_reader_with_mode(format, CompatMode::Native)
            .ok_or_else(|| Error::UnknownReader(weavon_core::shared::text_from(format)))?;
        let mut options = self.reader_options.clone();
        if format != FormatId::Markdown {
            options.extensions = default_extensions(format);
        }
        let sources = Sources(vec![Source {
            name: weavon_core::shared::text_from(path),
            text: weavon_core::shared::text_owned(selected),
        }]);
        // The span table holds the spans of the parent file. An included
        // file has other offsets, so its read records no spans.
        let track = context.track_source_spans();
        context.set_track_source_spans(false);
        let included = reader.read(&sources, &options, context);
        context.set_track_source_spans(track);
        let mut included = included?;
        self.stack.push(path.to_owned());
        let mut blocks = std::mem::take(&mut included.blocks);
        let result = self.expand_list(&mut blocks, &parent_dir(path), &mut included.meta, context);
        self.stack.pop();
        result?;
        Ok((blocks, included.meta))
    }

    /// Checks that a file is in the root folder. A host with real files
    /// also compares the paths with their links resolved.
    fn check_root(&self, file: &str, path: &str, context: &mut Context) -> Result<()> {
        let mut inside = false;
        if !is_absolute_path(file) {
            let absolute = match &self.working_dir {
                Some(cwd) if !is_absolute_path(path) => join_path(cwd, path),
                _ => join_path("", path),
            };
            let lexical_inside = is_within(&absolute, &self.root);
            inside = if let Some(root) = &self.canonical_root {
                match context.host().canonical_path(&absolute) {
                    Ok(real) => is_within(&real, root),
                    // A missing file gives the read error later when lexically inside
                    // (or when its parent resolves inside `root`, e.g. under Windows 8.3
                    // short-path aliases where `self.root` and `cwd` spell the same folder
                    // differently).
                    Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => false,
                    Err(_) => {
                        lexical_inside
                            || (!path.split(['/', '\\']).any(|part| part == "..")
                                && context
                                    .host()
                                    .canonical_path(&parent_dir(&absolute))
                                    .is_ok_and(|real_parent| is_within(&real_parent, root)))
                    }
                }
            } else {
                lexical_inside
            };
        }
        if inside {
            return Ok(());
        }
        Err(fail(
            context,
            "E_INCLUDE_OUTSIDE_ROOT",
            format!(
                "the included file {file} is outside the include root {}",
                self.root
            ),
            "use a relative path inside the root folder, or give --include-root DIR or --allow-include-outside",
        ))
    }

    /// Checks that `depth` more levels below the current file stay within
    /// `max_depth`.
    fn check_depth(&self, depth: usize, path: &str, context: &mut Context) -> Result<()> {
        let root = usize::from(self.options.source_file.is_some());
        if (self.stack.len() + depth - 1).saturating_sub(root) >= self.options.max_depth {
            return Err(fail(
                context,
                "E_INCLUDE_DEPTH",
                format!(
                    "the include depth limit of {} is reached at {path}",
                    self.options.max_depth
                ),
                "use fewer nested includes, or set a higher depth limit",
            ));
        }
        Ok(())
    }

    /// Adds expansions and bytes to the budget, and fails when the budget
    /// is used up.
    fn spend(
        &mut self,
        expansions: usize,
        bytes: usize,
        path: &str,
        context: &mut Context,
    ) -> Result<()> {
        self.expansions = self.expansions.saturating_add(expansions);
        self.total_bytes = self.total_bytes.saturating_add(bytes);
        if self.expansions > self.options.max_expansions {
            return Err(fail(
                context,
                "E_INCLUDE_BUDGET",
                format!(
                    "the include budget of {} expansions is used up at {path}",
                    self.options.max_expansions
                ),
                "include each file fewer times",
            ));
        }
        if self.total_bytes > self.max_total_bytes {
            return Err(fail(
                context,
                "E_INCLUDE_BUDGET",
                format!(
                    "the include budget of {} bytes is used up at {path}",
                    self.max_total_bytes
                ),
                "include less text",
            ));
        }
        Ok(())
    }
}
