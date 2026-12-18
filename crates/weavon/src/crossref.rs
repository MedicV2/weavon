//! Cross-references, the native extension `x_crossref` (ADR 34 item 9).
//!
//! Pass 1 numbers the labeled targets in document order: figures (`fig:`),
//! tables (`tbl:`), display equations (`eq:`), code listings (`lst:`) and
//! sections (`sec:`). Pass 2 replaces each citation of a target, for example
//! `@fig:plot`, with a link to the target. A bibliographic citation such as
//! `@smith2020` stays unchanged, so the citation processor can run after
//! this step.
//!
//! The reference text depends on the citation form:
//!
//! | Source          | Result      |
//! |-----------------|-------------|
//! | `@fig:plot`     | `fig. 1`    |
//! | `@Fig:plot`     | `Figure 1`  |
//! | `[-@fig:plot]`  | `1`         |
//!
//! Document metadata can change the words: `figureTitle`, `tableTitle`,
//! `lstTitle`, `eqTitle`, `secTitle`, `figPrefix`, `tblPrefix`, `eqPrefix`,
//! `lstPrefix`, `secPrefix` and `eqnIndexTemplate` (default `($$i$$)`).

use std::collections::BTreeMap;
use weavon_ast::slicing::EditExt as _;
use weavon_core::shared::IntoText;

use weavon_ast::{
    Attr, Block, Caption, Citation, CitationMode, Inline, MathType, Meta, MetaValue, Pandoc, Target,
};
use weavon_core::{Context, Diagnostic, ProgressEvent, Result, Stage};

use crate::util::{child_block_lists_mut, crossref_target, meta_text, stringify};

/// Returns `true` when the document metadata has `chapters: true`, which
/// turns on [`CrossrefOptions::chapters`].
pub fn chapters_from_meta(meta: &Meta) -> bool {
    meta.0
        .get("chapters")
        .and_then(meta_text)
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("true"))
}

/// The settings of [`resolve_crossrefs`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CrossrefOptions {
    /// Numbers figures, tables, equations and listings per chapter, for
    /// example `2.3`. A chapter is a level 1 heading.
    pub chapters: bool,
    /// A section reference shows the section number. Without it, a section
    /// reference shows the heading text.
    pub number_sections: bool,
}

/// The counts of [`resolve_crossrefs`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CrossrefStats {
    /// The numbered figures.
    pub figures: usize,
    /// The numbered tables.
    pub tables: usize,
    /// The numbered equations.
    pub equations: usize,
    /// The numbered listings.
    pub listings: usize,
    /// The labeled sections.
    pub sections: usize,
    /// The references that became links.
    pub resolved: usize,
    /// The references with no target.
    pub unresolved: usize,
}

/// The kind of a cross-reference target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrossrefKind {
    /// A labeled figure (`fig:`).
    Figure,
    /// A labeled table (`tbl:`).
    Table,
    /// A labeled display equation (`eq:`).
    Equation,
    /// A labeled code listing (`lst:`).
    Listing,
    /// A labeled section heading (`sec:`).
    Section,
}

impl CrossrefKind {
    /// Parses a lowercase cross-reference prefix (`fig`, `tbl`, `eq`, `lst`, `sec`).
    pub fn from_prefix(prefix: &str) -> Option<CrossrefKind> {
        Some(weavon_ast::match_name! { prefix,
            "fig" => CrossrefKind::Figure,
            "tbl" => CrossrefKind::Table,
            "eq" => CrossrefKind::Equation,
            "lst" => CrossrefKind::Listing,
            "sec" => CrossrefKind::Section,
            _ => return None,
        })
    }

    /// Returns the canonical lowercase prefix for this target kind.
    #[must_use]
    pub fn as_prefix(self) -> &'static str {
        match self {
            CrossrefKind::Figure => "fig",
            CrossrefKind::Table => "tbl",
            CrossrefKind::Equation => "eq",
            CrossrefKind::Listing => "lst",
            CrossrefKind::Section => "sec",
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

type Kind = CrossrefKind;

/// The words of the references and captions.
struct Words {
    titles: [String; 5],
    prefixes: [String; 5],
    eq_template: String,
}

impl Words {
    fn from_meta(meta: &Meta) -> Words {
        let get = |key: &str, default: &str| {
            meta.get(key)
                .and_then(meta_text)
                .unwrap_or_else(|| default.to_owned())
        };
        Words {
            titles: [
                get("figureTitle", "Figure"),
                get("tableTitle", "Table"),
                get("eqTitle", "Equation"),
                get("lstTitle", "Listing"),
                get("secTitle", "Section"),
            ],
            prefixes: [
                get("figPrefix", "fig."),
                get("tblPrefix", "tbl."),
                get("eqPrefix", "eq."),
                get("lstPrefix", "lst."),
                get("secPrefix", "sec."),
            ],
            eq_template: meta
                .get("eqnIndexTemplate")
                .and_then(template_text)
                .unwrap_or_else(|| "($$i$$)".to_owned()),
        }
    }
}

/// Returns the text of a template value. The Markdown reader reads `$$i$$`
/// as display math, so display math gives its `$$` delimiters back.
fn template_text(value: &MetaValue) -> Option<String> {
    let MetaValue::MetaInlines(inlines) = value else {
        return meta_text(value);
    };
    let mut out = String::new();
    for inline in inlines {
        match inline {
            Inline::Math(MathType::DisplayMath, tex) => {
                out.push_str("$$");
                out.push_str(tex);
                out.push_str("$$");
            }
            other => out.push_str(&stringify(std::slice::from_ref(other))),
        }
    }
    Some(out)
}

/// A numbered cross-reference target recorded in a [`CrossrefIndex`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrossrefEntry {
    /// The kind of target (`fig`, `tbl`, `eq`, `lst`, or `sec`).
    pub kind: CrossrefKind,
    /// The formatted target number (for example `"1"` or `"2.3"`).
    pub number: String,
    /// The heading text of a section target.
    pub title: String,
}

/// Serializable index of all numbered cross-reference targets in a document or
/// multi-chapter book.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CrossrefIndex {
    /// Numbered targets keyed by normalized identifier (e.g. `"fig:plot"`).
    pub labels: BTreeMap<String, CrossrefEntry>,
    /// Number of figures in the index.
    pub figures: usize,
    /// Number of tables in the index.
    pub tables: usize,
    /// Number of equations in the index.
    pub equations: usize,
    /// Number of listings in the index.
    pub listings: usize,
    /// Number of labeled sections in the index.
    pub sections: usize,
}

type Label = CrossrefEntry;

/// Computes a deterministic content-addressed cache key for the
/// cross-reference index of `doc` under `options` and an optional extra
/// dependency digest (for example project configuration hash).
#[must_use]
pub fn crossref_cache_key(
    doc: &Pandoc,
    options: &CrossrefOptions,
    extra_dep_hash: Option<&str>,
) -> String {
    let words = Words::from_meta(&doc.meta);
    let mut builder = crate::cache::CacheKeyBuilder::new("crossref")
        .field_bool("chapters", options.chapters)
        .field_bool("number_sections", options.number_sections)
        .field_str("eq_template", &words.eq_template);
    for (idx, title) in words.titles.iter().enumerate() {
        builder = builder.field_str(&weavon_ast::join_text!("title_", idx), title);
    }
    for (idx, prefix) in words.prefixes.iter().enumerate() {
        builder = builder.field_str(&weavon_ast::join_text!("prefix_", idx), prefix);
    }
    if let Some(extra) = extra_dep_hash {
        builder = builder.field_str("extra_deps", extra);
    }
    let doc_json = weavon_ast::json::to_json(doc);
    builder.field("doc_json", doc_json.as_bytes()).finish()
}

/// Numbers the labeled targets of `doc` and turns each cross-reference
/// citation into a link.
///
/// # Errors
///
/// The function fails only when the cancel token or the deadline of
/// `context` stops it. Each reference with no target adds the warning
/// `W_CROSSREF_UNRESOLVED` to `context` and stays a citation.
pub fn resolve_crossrefs(
    doc: &mut Pandoc,
    options: &CrossrefOptions,
    context: &mut Context,
) -> Result<CrossrefStats> {
    resolve_crossrefs_with_cache(doc, options, None, None, &[], context)
}

/// Numbers the labeled targets of `doc` and resolves cross-reference citations,
/// optionally reading and storing the [`CrossrefIndex`] in a content-addressed
/// [`crate::cache::PersistentCache`]. Sandbox mode never reads or writes the
/// persistent cache.
///
/// # Errors
///
/// As for [`resolve_crossrefs`].
pub fn resolve_crossrefs_with_cache(
    doc: &mut Pandoc,
    options: &CrossrefOptions,
    persistent: Option<&crate::cache::PersistentCache>,
    extra_dep_hash: Option<&str>,
    deps: &[crate::cache::DepDigest],
    context: &mut Context,
) -> Result<CrossrefStats> {
    context.report_progress(&ProgressEvent::new(Stage::Crossref));
    context.check_deadline()?;
    let cache_key = persistent.map(|_| crossref_cache_key(doc, options, extra_dep_hash));
    let cached_index = match (persistent, cache_key.as_deref()) {
        (Some(pc), Some(key)) => pc.get_crossref(key),
        _ => None,
    };
    let words = Words::from_meta(&doc.meta);
    let (labels, mut stats) = if let Some(index) = cached_index {
        let mut applier = Numbering {
            options: *options,
            words: &words,
            labels: BTreeMap::new(),
            cached: Some(&index.labels),
            counters: [0; 5],
            sections: Vec::new(),
            chapter: 0,
            stats: CrossrefStats {
                figures: index.figures,
                tables: index.tables,
                equations: index.equations,
                listings: index.listings,
                sections: index.sections,
                resolved: 0,
                unresolved: 0,
            },
            has_duplicate_label: false,
        };
        applier.blocks(&mut doc.blocks);
        context.check_deadline()?;
        let stats = applier.stats;
        (index.labels, stats)
    } else {
        let mut numbering = Numbering {
            options: *options,
            words: &words,
            labels: BTreeMap::new(),
            cached: None,
            counters: [0; 5],
            sections: Vec::new(),
            chapter: 0,
            stats: CrossrefStats::default(),
            has_duplicate_label: false,
        };
        numbering.blocks(&mut doc.blocks);
        context.check_deadline()?;
        let stats = numbering.stats;
        let labels = numbering.labels;
        let has_duplicate_label = numbering.has_duplicate_label;
        let labels = if !has_duplicate_label
            && let (Some(pc), Some(key)) = (persistent, cache_key.as_deref())
        {
            let index = CrossrefIndex {
                labels,
                figures: stats.figures,
                tables: stats.tables,
                equations: stats.equations,
                listings: stats.listings,
                sections: stats.sections,
            };
            let _ = pc.put_crossref(key, &index, deps);
            index.labels
        } else {
            labels
        };
        (labels, stats)
    };
    let mut resolver = Resolver {
        options: *options,
        words: &words,
        labels: &labels,
        stats: &mut stats,
        unresolved: Vec::new(),
    };
    resolver.blocks(&mut doc.blocks);
    for id in resolver.unresolved {
        context.emit_diagnostic(
            Diagnostic::warning(
                "W_CROSSREF_UNRESOLVED",
                weavon_ast::join_text!("the cross-reference @", id, " has no target"),
            )
            .with_help(format!(
                "add the label {{#{id}}} to a figure, table, equation, listing or heading"
            )),
        );
    }
    Ok(stats)
}

struct Numbering<'a> {
    options: CrossrefOptions,
    words: &'a Words,
    labels: BTreeMap<String, Label>,
    cached: Option<&'a BTreeMap<String, Label>>,
    /// The counters of figures, tables, equations and listings, by
    /// [`Kind::index`]. Sections use `sections`.
    counters: [usize; 5],
    /// The section counters, one for each heading level.
    sections: Vec<usize>,
    chapter: usize,
    stats: CrossrefStats,
    /// Set when two labeled items share the same identifier; disables
    /// persistent crossref caching so warm builds keep per-occurrence numbers.
    has_duplicate_label: bool,
}

impl Numbering<'_> {
    fn next_for(&mut self, kind: Kind, id: &str) -> String {
        if let Some(cached) = self.cached
            && let Some(entry) = cached.get(id)
        {
            return entry.number.clone();
        }
        let counter = &mut self.counters[kind.index()];
        *counter += 1;
        match kind {
            Kind::Figure => self.stats.figures += 1,
            Kind::Table => self.stats.tables += 1,
            Kind::Equation => self.stats.equations += 1,
            Kind::Listing => self.stats.listings += 1,
            Kind::Section => {}
        }
        if self.options.chapters && self.chapter > 0 {
            weavon_ast::join_text!(self.chapter, ".", counter)
        } else {
            counter.to_string()
        }
    }

    fn add(&mut self, id: &str, kind: Kind, number: String, title: String) {
        if self.cached.is_some() {
            return;
        }
        if self.labels.contains_key(id) {
            self.has_duplicate_label = true;
            return;
        }
        self.labels.insert(
            id.to_owned(),
            Label {
                kind,
                number,
                title,
            },
        );
    }

    fn blocks(&mut self, blocks: &mut Vec<Block>) {
        let mut index = 0;
        while let Some(block) = blocks.get_mut(index) {
            let inserted = self.block(block);
            if let Some(caption) = inserted {
                blocks.insert_at(index, caption);
                index += 1;
            }
            index += 1;
        }
    }

    /// Numbers one block. Returns a caption paragraph to put before it.
    fn block(&mut self, block: &mut Block) -> Option<Block> {
        match block {
            Block::Header(b) => {
                let (level, attr, inlines) = &**b;
                self.header(*level, attr, inlines);
                return None;
            }
            Block::Figure(b) => {
                let (attr, caption, body) = &mut **b;
                let id = figure_id(attr, body);
                if let Some(id) = id {
                    let number = self.next_for(Kind::Figure, &id);
                    let title = self.words.titles[Kind::Figure.index()].clone();
                    prepend_caption(caption, &weavon_ast::join_text!(title, " ", number, ":"));
                    self.add(&id, Kind::Figure, number, String::new());
                }
            }
            Block::Para(inlines) => {
                if let [Inline::Image(b)] = inlines.as_mut_slice()
                    && b.0.id.starts_with("fig:")
                {
                    let (attr, alt, _) = &mut **b;
                    let id = attr.id.clone();
                    let number = self.next_for(Kind::Figure, &id);
                    let title = self.words.titles[Kind::Figure.index()].clone();
                    prepend_inlines(alt, &weavon_ast::join_text!(title, " ", number, ":"));
                    self.add(&id, Kind::Figure, number, String::new());
                } else {
                    self.equations(inlines);
                }
            }
            Block::Plain(inlines) => self.equations(inlines),
            Block::Table(table) => {
                take_caption_label(&mut table.caption, "tbl:", &mut table.attr);
                if table.attr.id.starts_with("tbl:") {
                    let id = table.attr.id.clone();
                    let number = self.next_for(Kind::Table, &id);
                    let title = self.words.titles[Kind::Table.index()].clone();
                    prepend_caption(
                        &mut table.caption,
                        &weavon_ast::join_text!(title, " ", number, ":"),
                    );
                    self.add(&id, Kind::Table, number, String::new());
                }
            }
            Block::Div(b) if b.0.id.starts_with("tbl:") => {
                let (attr, children) = &mut **b;
                if let Some(Block::Table(table)) = children
                    .iter_mut()
                    .find(|child| matches!(child, Block::Table(_)))
                {
                    let id = attr.id.clone();
                    let number = self.next_for(Kind::Table, &id);
                    let title = self.words.titles[Kind::Table.index()].clone();
                    prepend_caption(
                        &mut table.caption,
                        &weavon_ast::join_text!(title, " ", number, ":"),
                    );
                    self.add(&id, Kind::Table, number, String::new());
                    return None;
                }
            }
            Block::Div(b) if b.0.id.starts_with("eq:") => {
                let (attr, children) = &mut **b;
                let id = attr.id.clone();
                if let Some(number) = self.label_first_math(children, &id) {
                    self.add(&id, Kind::Equation, number, String::new());
                }
                return None;
            }
            Block::CodeBlock(b) if b.0.id.starts_with("lst:") => {
                let (attr, _) = &**b;
                let id = attr.id.clone();
                let number = self.next_for(Kind::Listing, &id);
                let caption = attr.get("caption").map(weavon_ast::Text::new);
                self.add(&id, Kind::Listing, number.clone(), String::new());
                if let Some(caption) = caption {
                    let title = &self.words.titles[Kind::Listing.index()];
                    let mut inlines =
                        vec![Inline::Str(format!("{title}\u{a0}{number}:").into_text())];
                    inlines.push(Inline::Space);
                    inlines.push(Inline::Str(caption));
                    return Some(Block::Para(inlines));
                }
                return None;
            }
            _ => {}
        }
        for list in child_block_lists_mut(block) {
            self.blocks(list);
        }
        None
    }

    fn header(&mut self, level: i64, attr: &Attr, inlines: &[Inline]) {
        if self.cached.is_some() {
            return;
        }
        let unnumbered = attr.has_class("unnumbered") || attr.has_class("-");
        let depth = usize::try_from(level.clamp(1, 6)).unwrap_or(1);
        if !unnumbered {
            if self.sections.len() < depth {
                self.sections.resize(depth, 0);
            }
            self.sections.truncate(depth);
            if let Some(last) = self.sections.last_mut() {
                *last += 1;
            }
            if depth == 1 {
                self.chapter += 1;
                if self.options.chapters {
                    self.counters = [0; 5];
                }
            }
        }
        if attr.id.starts_with("sec:") {
            self.stats.sections += 1;
            let number = if unnumbered {
                String::new()
            } else {
                self.sections
                    .iter()
                    .map(usize::to_string)
                    .collect::<Vec<_>>()
                    .join(".")
            };
            self.add(&attr.id, Kind::Section, number, stringify(inlines));
        }
    }

    /// Labels each display equation that a `{#eq:...}` text follows or a
    /// span with an `eq:` identifier holds.
    fn equations(&mut self, inlines: &mut Vec<Inline>) {
        let mut index = 0;
        while let Some(inline) = inlines.get_mut(index) {
            match inline {
                Inline::Span(b) if b.0.id.starts_with("eq:") => {
                    let (attr, children) = &mut **b;
                    let id = attr.id.clone();
                    if let Some(number) = self.label_math(children, &id) {
                        self.add(&id, Kind::Equation, number, String::new());
                    }
                }
                Inline::Math(MathType::DisplayMath, _) => {
                    if let Some((id, end)) = equation_label(inlines, index + 1) {
                        inlines.drain(index + 1..end);
                        let math = inlines.remove_at(index);
                        let mut children = vec![math];
                        let number = self.label_math(&mut children, &id);
                        inlines.insert_at(
                            index,
                            Inline::span(Attr::new(id.clone(), vec![], vec![]), children),
                        );
                        if let Some(number) = number {
                            self.add(&id, Kind::Equation, number, String::new());
                        }
                    }
                }
                _ => {}
            }
            index += 1;
        }
    }

    /// Numbers the first display equation in `inlines` and adds its tag.
    fn label_math(&mut self, inlines: &mut [Inline], id: &str) -> Option<String> {
        let math = inlines.iter_mut().find_map(|inline| match inline {
            Inline::Math(MathType::DisplayMath, tex) => Some(tex),
            _ => None,
        })?;
        let number = self.next_for(Kind::Equation, id);
        let tag = self.words.eq_template.replace("$$i$$", &number);
        math.push_str("\\qquad");
        math.push_str(&tag);
        Some(number)
    }

    fn label_first_math(&mut self, blocks: &mut [Block], id: &str) -> Option<String> {
        for block in blocks {
            if let Block::Para(inlines) | Block::Plain(inlines) = block
                && let Some(number) = self.label_math(inlines, id)
            {
                return Some(number);
            }
        }
        None
    }
}

/// Returns the `fig:` identifier of a figure: its own or that of its image.
fn figure_id(attr: &mut Attr, body: &mut [Block]) -> Option<String> {
    if attr.id.starts_with("fig:") {
        return Some(attr.id.to_string());
    }
    for block in body {
        if let Block::Plain(inlines) | Block::Para(inlines) = block {
            for inline in inlines {
                if let Inline::Image(b) = inline
                    && b.0.id.starts_with("fig:")
                {
                    let (image, _, _) = &mut **b;
                    attr.id = std::mem::take(&mut image.id);
                    return Some(attr.id.to_string());
                }
            }
        }
    }
    None
}

/// Reads the `{#eq:label}` text that starts at `start`, after optional
/// spaces. Returns the label and the index after the text.
fn equation_label(inlines: &[Inline], start: usize) -> Option<(String, usize)> {
    let mut index = start;
    while matches!(inlines.get(index), Some(Inline::Space | Inline::SoftBreak)) {
        index += 1;
    }
    let mut text = String::new();
    while let Some(Inline::Str(part)) = inlines.get(index) {
        text.push_str(part);
        index += 1;
        if text.ends_with('}') {
            break;
        }
    }
    let id = text.strip_prefix("{#")?.strip_suffix('}')?;
    (id.starts_with("eq:") && !id.contains(char::is_whitespace)).then(|| (id.to_owned(), index))
}

/// Moves a `{#tbl:label}` text at the end of a caption to `attr`.
fn take_caption_label(caption: &mut Caption, prefix: &str, attr: &mut Attr) {
    let Some(Block::Plain(inlines) | Block::Para(inlines)) = caption.long.last_mut() else {
        return;
    };
    let Some(Inline::Str(last)) = inlines.last() else {
        return;
    };
    let Some(id) = last
        .strip_prefix("{#")
        .and_then(|rest| rest.strip_suffix('}'))
        .filter(|id| id.starts_with(prefix))
    else {
        return;
    };
    if attr.id.is_empty() {
        attr.id = weavon_core::shared::text_from(id);
    }
    inlines.pop();
    while matches!(inlines.last(), Some(Inline::Space | Inline::SoftBreak)) {
        inlines.pop();
    }
}

/// Puts `label` and a space before the text of a caption.
fn prepend_caption(caption: &mut Caption, label: &str) {
    match caption.long.first_mut() {
        Some(Block::Plain(inlines) | Block::Para(inlines)) => prepend_inlines(inlines, label),
        _ => caption.long.insert_at(
            0,
            Block::Plain(vec![Inline::Str(weavon_core::shared::text_from(label))]),
        ),
    }
}

fn prepend_inlines(inlines: &mut Vec<Inline>, label: &str) {
    let label = label.replacen(' ', "\u{a0}", 1);
    if inlines.is_empty() {
        inlines.push(Inline::Str(weavon_core::shared::text_from(
            label.trim_end_matches(':'),
        )));
    } else {
        inlines.splice(
            0..0,
            [
                Inline::Str(weavon_core::shared::text_owned(label)),
                Inline::Space,
            ],
        );
    }
}

struct Resolver<'a> {
    options: CrossrefOptions,
    words: &'a Words,
    labels: &'a BTreeMap<String, Label>,
    stats: &'a mut CrossrefStats,
    unresolved: Vec<String>,
}

impl Resolver<'_> {
    fn blocks(&mut self, blocks: &mut [Block]) {
        for block in blocks {
            self.block(block);
        }
    }

    fn block(&mut self, block: &mut Block) {
        match block {
            Block::Plain(inlines) | Block::Para(inlines) => {
                self.inlines(inlines);
            }
            Block::Header(b) => {
                let (_, _, inlines) = &mut **b;
                self.inlines(inlines);
            }
            Block::LineBlock(lines) => lines.iter_mut().for_each(|line| self.inlines(line)),
            Block::DefinitionList(items) => {
                for (term, _) in items.iter_mut() {
                    self.inlines(term);
                }
            }
            Block::Table(table) => {
                if let Some(short) = &mut table.caption.short {
                    self.inlines(short);
                }
            }
            Block::Figure(b) => {
                let (_, caption, _) = &mut **b;
                if let Some(short) = &mut caption.short {
                    self.inlines(short);
                }
            }
            _ => {}
        }
        for list in child_block_lists_mut(block) {
            self.blocks(list);
        }
    }

    fn inlines(&mut self, inlines: &mut Vec<Inline>) {
        let mut index = 0;
        while index < inlines.len() {
            if let Some(Inline::Cite(b)) = inlines.get(index)
                && b.0.iter().any(|c| crossref_target(&c.id).is_some())
            {
                let (citations, content) = &**b;
                let replacement = self.cite(citations, content);
                let count = replacement.len();
                inlines.splice(index..=index, replacement);
                index += count;
                continue;
            }
            if let Some(inline) = inlines.get_mut(index) {
                match inline {
                    Inline::Emph(children)
                    | Inline::Underline(children)
                    | Inline::Strong(children)
                    | Inline::Strikeout(children)
                    | Inline::Superscript(children)
                    | Inline::Subscript(children)
                    | Inline::SmallCaps(children)
                    | Inline::Quoted(_, children) => self.inlines(children),
                    Inline::Span(b) => {
                        let (_, children) = &mut **b;
                        self.inlines(children)
                    }
                    Inline::Image(b) => {
                        let (_, children, _) = &mut **b;
                        self.inlines(children)
                    }
                    // A reference is a link, and a link cannot hold a link.
                    Inline::Note(blocks) => self.blocks(blocks),
                    _ => {}
                }
            }
            index += 1;
        }
    }

    /// Replaces the cross-references of one citation group. An unresolved
    /// reference and a bibliographic citation stay in a citation with
    /// their prefix, suffix and locator text. A group with no resolved
    /// reference stays as it is.
    fn cite(&mut self, citations: &[Citation], content: &[Inline]) -> Vec<Inline> {
        let tf = weavon_core::shared::text_from;
        let mut out = Vec::new();
        let mut kept: Vec<Citation> = Vec::new();
        for citation in citations {
            match self.reference(citation) {
                Some(link) => {
                    if !out.is_empty() {
                        out.push(Inline::Str(tf(",")));
                        out.push(Inline::Space);
                    }
                    out.extend(link);
                }
                None => kept.push(citation.clone()),
            }
        }
        if out.is_empty() {
            return vec![Inline::cite(kept, content.to_vec())];
        }
        if !kept.is_empty() {
            let in_text = kept.iter().all(|c| c.mode == CitationMode::AuthorInText);
            let mut text = Vec::new();
            if !in_text {
                text.push(Inline::Str(tf("[")));
            }
            for (index, citation) in kept.iter().enumerate() {
                if index > 0 {
                    text.push(Inline::Str(tf(";")));
                    text.push(Inline::Space);
                }
                if !citation.prefix.is_empty() {
                    text.extend(citation.prefix.iter().cloned());
                    text.push(Inline::Space);
                }
                let mark = if citation.mode == CitationMode::SuppressAuthor {
                    "-@"
                } else {
                    "@"
                };
                text.push(Inline::Str(weavon_core::shared::text_owned(format!(
                    "{mark}{}",
                    citation.id
                ))));
                text.extend(citation.suffix.iter().cloned());
            }
            if !in_text {
                text.push(Inline::Str(tf("]")));
            }
            out.push(Inline::Space);
            out.push(Inline::cite(kept, text));
        }
        out
    }

    fn reference(&mut self, citation: &Citation) -> Option<Vec<Inline>> {
        let (prefix, target) = crossref_target(&citation.id)?;
        let kind = Kind::from_prefix(prefix)?;
        let Some(label) = self.labels.get(&target).filter(|label| label.kind == kind) else {
            self.stats.unresolved += 1;
            if !self.unresolved.contains(&target) {
                self.unresolved.push(target);
            }
            return None;
        };
        self.stats.resolved += 1;
        let capital = citation.id.starts_with(|c: char| c.is_uppercase());
        let text = if kind == Kind::Section
            && (!self.options.number_sections || label.number.is_empty())
        {
            label.title.clone()
        } else if citation.mode == CitationMode::SuppressAuthor {
            label.number.clone()
        } else {
            let word = if capital {
                &self.words.titles[kind.index()]
            } else {
                &self.words.prefixes[kind.index()]
            };
            format!("{word}\u{a0}{}", label.number)
        };
        let mut out = citation.prefix.clone();
        if !out.is_empty() {
            out.push(Inline::Space);
        }
        out.push(Inline::link(
            Attr::default(),
            vec![Inline::Str(text.into_text())],
            Target::new(weavon_ast::join_text!("#", target), ""),
        ));
        out.extend(citation.suffix.iter().cloned());
        Some(out)
    }
}

#[cfg(test)]
mod tests;
