//! The readers for the `commonmark`, `gfm` and `commonmark_x` formats.
//!
//! The parser follows the CommonMark specification 0.31.2 and the syntax
//! extensions of the Haskell libraries `commonmark` and
//! `commonmark-extensions`, which Pandoc uses for these formats.

#![cfg_attr(not(test), deny(clippy::disallowed_methods))]

use weavon_core::shared::text_from;
mod attrs;
mod blocks;
mod builder;
#[cfg(test)]
mod case_tests;
mod convert;
mod inlines;
mod scan;
#[cfg(test)]
mod span_tests;

use weavon_commonmark_cold::{marks, meta, rebase, sourcepos, spans, steps};

use std::borrow::Cow;
use std::sync::Arc;

use weavon_ast::{Meta, Pandoc};
use weavon_core::{Context, Extension, FormatId, Limits, Reader, ReaderOptions, Result, Sources};

pub(crate) use weavon_core::shared::FastHashMap;

/// Returns the bytes that end a run of plain text in the inline parse. With
/// `autolink`, the start of a word ends a run too.
fn special_bytes(config: &Config) -> [bool; 256] {
    let mut special = [false; 256];
    for b in 0..=255u8 {
        special[usize::from(b)] = match b {
            b'\n' | b'`' | b'[' | b']' | b'\\' | b'!' | b'<' | b'&' | b'*' | b'_' | b' ' => true,
            b'{' => config.attributes,
            b'~' => config.strikeout || config.subscript,
            b'^' => config.superscript,
            b'\'' | b'"' | b'.' | b'-' => config.smart,
            b'$' => config.math_dollars || config.math_gfm,
            b':' => config.emoji,
            _ => false,
        };
    }
    special
}

/// The format names that this crate reads.
const FORMATS: &[&str] = &["commonmark", "gfm", "commonmark_x"];

/// Returns the reader for `commonmark`, `gfm` or `commonmark_x`.
pub fn reader(format: &str) -> Option<Reader> {
    FORMATS
        .contains(&format)
        .then(|| Reader::Text(Arc::new(read)))
}

/// The settings of one parse, taken from the extensions of the reader options.
#[derive(Debug, Clone)]
pub(crate) struct Config {
    pub(crate) smart: bool,
    pub(crate) sourcepos: bool,
    /// The block parser records source points: for `sourcepos`, or for the
    /// source spans of [`Context::track_source_spans`].
    pub(crate) positions: bool,
    pub(crate) line_offset: usize,
    pub(crate) strikeout: bool,
    pub(crate) subscript: bool,
    pub(crate) superscript: bool,
    pub(crate) footnotes: bool,
    pub(crate) pipe_tables: bool,
    pub(crate) task_lists: bool,
    pub(crate) autolink: bool,
    pub(crate) emoji: bool,
    pub(crate) math_dollars: bool,
    pub(crate) math_gfm: bool,
    pub(crate) attributes: bool,
    pub(crate) spans: bool,
    pub(crate) fenced_divs: bool,
    pub(crate) raw_attribute: bool,
    pub(crate) auto_identifiers: bool,
    pub(crate) ascii_identifiers: bool,
    pub(crate) hard_line_breaks: bool,
    pub(crate) wiki_after: bool,
    pub(crate) wiki_before: bool,
    pub(crate) alerts: bool,
    pub(crate) implicit_figures: bool,
    pub(crate) definition_lists: bool,
    pub(crate) fancy_lists: bool,
    pub(crate) implicit_refs: bool,
    /// The reader option `strip_comments`: HTML comments leave raw HTML of the body.
    pub(crate) strip_comments: bool,
    /// For `rebase_relative_paths`: the first line of each source and its directory.
    pub(crate) sources: Vec<(usize, String)>,
    pub(crate) max_depth: usize,
    /// The largest number of cells that the reader adds to the short rows of one table
    /// (`Limits::max_table_cells`). A row after that ends the table (`pipeTableBlockSpec`
    /// in `Commonmark/Extensions/PipeTable.hs`).
    pub(crate) max_added_cells: usize,
    /// The bytes that end a run of plain text in the inline parse, from the
    /// extensions above (see `special_bytes`).
    pub(crate) special: [bool; 256],
    /// Compact byte-class lookup table for the plain-text inline fast path:
    /// `0` = plain word byte, `1` = `' '`, `2` = `'\n'`, `3` = `'.'`,
    /// `4` = `'-'`, `5` = `'\t'`, `6` = special / `'\r'` (fall back to parser).
    pub(crate) plain_fast: [u8; 256],
    /// Bytes that can start a block construct under the active extensions.
    pub(crate) block_special: [bool; 256],
}

impl Config {
    /// Returns the directory to put before relative paths in the block that starts at `line`.
    pub(crate) fn source_dir(&self, line: usize) -> Option<&str> {
        // The starts never decrease, so a binary search finds the last source that starts
        // at or before `line`.
        let after = self.sources.partition_point(|(start, _)| {
            crate::steps::add(1);
            *start <= line
        });
        let (_, dir) = self.sources.get(after.checked_sub(1)?)?;
        (!dir.is_empty() && dir != ".").then_some(dir.as_str())
    }

    /// Returns the text of a raw element of `format`. With `strip_comments`, Pandoc
    /// removes each closed comment from the text of each raw `html` element, in one pass.
    pub(crate) fn raw_text(&self, format: &str, text: &str) -> weavon_ast::Text {
        if !self.strip_comments || format != FormatId::Html {
            return text_from(text);
        }
        let mut out = weavon_ast::Text::default();
        let mut rest = text;
        while let Some((before, after)) = rest.split_once("<!--")
            && let Some((_, tail)) = after.split_once("-->")
        {
            out.push_str(before);
            rest = tail;
        }
        out.push_str(rest);
        out
    }

    fn new(options: &ReaderOptions, limits: &Limits) -> Self {
        let on = |e| options.extensions.contains(e);
        let mut config = Config {
            smart: on(Extension::Smart),
            sourcepos: on(Extension::Sourcepos),
            positions: on(Extension::Sourcepos),
            line_offset: 0,
            strikeout: on(Extension::Strikeout),
            subscript: on(Extension::Subscript),
            superscript: on(Extension::Superscript),
            footnotes: on(Extension::Footnotes),
            pipe_tables: on(Extension::PipeTables),
            task_lists: on(Extension::TaskLists),
            autolink: on(Extension::AutolinkBareUris),
            emoji: on(Extension::Emoji),
            math_dollars: on(Extension::TexMathDollars),
            math_gfm: on(Extension::TexMathGfm),
            attributes: on(Extension::Attributes),
            spans: on(Extension::BracketedSpans),
            fenced_divs: on(Extension::FencedDivs),
            raw_attribute: on(Extension::RawAttribute),
            auto_identifiers: on(Extension::GfmAutoIdentifiers),
            ascii_identifiers: on(Extension::AsciiIdentifiers),
            hard_line_breaks: on(Extension::HardLineBreaks),
            wiki_after: on(Extension::WikilinksTitleAfterPipe),
            wiki_before: on(Extension::WikilinksTitleBeforePipe),
            alerts: on(Extension::Alerts),
            implicit_figures: on(Extension::ImplicitFigures),
            definition_lists: on(Extension::DefinitionLists),
            fancy_lists: on(Extension::FancyLists),
            implicit_refs: on(Extension::ImplicitHeaderReferences),
            strip_comments: options.strip_comments,
            sources: Vec::new(),
            max_depth: limits.max_nesting_depth.max(4),
            max_added_cells: limits.max_table_cells,
            special: [false; 256],
            plain_fast: [0; 256],
            block_special: [false; 256],
        };
        config.special = special_bytes(&config);
        config.plain_fast = plain_fast_table(&config.special, config.autolink);
        config.block_special = block_special_table(&config);
        config
    }
}

/// Builds the lookup table of first non-space bytes that can start a block
/// construct under `config`.
fn block_special_table(config: &Config) -> [bool; 256] {
    let mut t = [false; 256];
    for &b in b">#`~<=-*_+0123456789" {
        t[usize::from(b)] = true;
    }
    if config.attributes {
        t[usize::from(b'{')] = true;
    }
    if config.fenced_divs || config.definition_lists || config.pipe_tables {
        t[usize::from(b':')] = true;
    }
    if config.footnotes {
        t[usize::from(b'[')] = true;
    }
    if config.pipe_tables {
        t[usize::from(b'|')] = true;
    }
    if config.fancy_lists {
        for b in b'a'..=b'z' {
            t[usize::from(b)] = true;
        }
        for b in b'A'..=b'Z' {
            t[usize::from(b)] = true;
        }
        t[usize::from(b'(')] = true;
        for b in 0x80..=0xFFu8 {
            t[usize::from(b)] = true;
        }
    }
    t
}

/// Scans `bytes` once in 8-byte SWAR chunks, reporting `(has_non_ascii, has_tab, has_cr, has_nul)`.
fn scan_input_flags(bytes: &[u8]) -> (bool, bool, bool, bool) {
    const LO: u64 = 0x0101_0101_0101_0101;
    const HI: u64 = 0x8080_8080_8080_8080;
    const TAB: u64 = 0x0909_0909_0909_0909;
    const CR: u64 = 0x0D0D_0D0D_0D0D_0D0D;
    let mut non_ascii = 0u64;
    let mut tab = 0u64;
    let mut cr = 0u64;
    let mut nul = 0u64;
    let (chunks, rem) = bytes.as_chunks::<8>();
    for chunk in chunks {
        let w = u64::from_ne_bytes(*chunk);
        non_ascii |= w & HI;
        let xt = w ^ TAB;
        tab |= xt.wrapping_sub(LO) & !xt & HI;
        let xc = w ^ CR;
        cr |= xc.wrapping_sub(LO) & !xc & HI;
        nul |= w.wrapping_sub(LO) & !w & HI;
    }
    let mut has_non_ascii = non_ascii != 0;
    let mut has_tab = tab != 0;
    let mut has_cr = cr != 0;
    let mut has_nul = nul != 0;
    for &b in rem {
        has_non_ascii |= b >= 0x80;
        has_tab |= b == b'\t';
        has_cr |= b == b'\r';
        has_nul |= b == 0;
    }
    (has_non_ascii, has_tab, has_cr, has_nul)
}

/// Builds the byte-class table used by the plain-text inline fast path.
fn plain_fast_table(special: &[bool; 256], autolink: bool) -> [u8; 256] {
    let mut table = [0u8; 256];
    let mut i = 0usize;
    while i < 256 {
        if special[i] {
            table[i] = match i as u8 {
                b' ' => 1,
                b'\n' => 2,
                b'.' => 3,
                b'-' => 4,
                _ => 6,
            };
        }
        i += 1;
    }
    if autolink {
        // Bare autolinks always require a `.` followed by a non-space character
        // (for `valid_domain`). Marking `.` as class 3 lets dot-free and
        // sentence-final-period text stay on the plain fast path.
        table[b'.' as usize] = 3;
    }
    table[b'\t' as usize] = 5;
    table[b'\r' as usize] = 6;
    table
}

fn read(sources: &Sources, options: &ReaderOptions, context: &mut Context) -> Result<Pandoc> {
    let mut config = Config::new(options, &context.limits);
    config.positions |= context.track_source_spans();
    if options.extensions.contains(Extension::RebaseRelativePaths) {
        // `Sources::concat` ends each source with a line ending and puts one more between sources.
        let mut line = 1;
        for (index, source) in sources.0.iter().enumerate() {
            if index > 0 {
                line += 1;
            }
            config.sources.push((line, directory(&source.name)));
            let text = &source.text;
            line +=
                text.matches('\n').count() + usize::from(!text.is_empty() && !text.ends_with('\n'));
        }
    }
    // The `commonmark` tokenizer normalizes the input to Unicode NFC.
    let mut joined = sources.as_cow();
    // The span map keeps the input before the changes below, so that the
    // spans are offsets of the input text.
    let spans = context.span_recorder().map(|recorder| spans::Spans {
        map: spans::SpanMap::new(joined.to_string(), options.tab_stop),
        recorder: std::cell::RefCell::new(recorder),
    });
    let (has_non_ascii, has_tab, has_cr, mut has_nul) = scan_input_flags(joined.as_bytes());
    if config.sourcepos && has_cr {
        joined = joined.replace("\r\n", "\n").replace('\r', "\n").into();
    }
    // ASCII text is in NFC already; the single pre-scan checks ASCII, tabs, CR, and NUL at once.
    let normal = if !has_non_ascii {
        Cow::Borrowed(joined.as_ref())
    } else {
        has_nul = true; // NFC could theoretically keep NUL; let block parser check if non-ASCII
        weavon_core::shared::nfc(&joined)
    };
    let text = if has_tab && options.tab_stop > 0 {
        expand_tabs(&normal, options.tab_stop)
    } else {
        Cow::Borrowed(normal.as_ref())
    };
    let mut meta = Meta::default();
    let mut body: &str = &text;
    if options.extensions.contains(Extension::YamlMetadataBlock)
        && let Some(block) = meta::split_metadata(&text, config.max_depth)
    {
        // Pandoc does not rebase the targets in a metadata value.
        let value_config = Config {
            sources: Vec::new(),
            strip_comments: false,
            sourcepos: false,
            positions: false,
            ..config.clone()
        };
        // The `commonmark` tokenizer normalizes each decoded metadata string to NFC too.
        let read_value = |value: &str, open_last_line: bool| {
            let value = weavon_core::shared::nfc(value);
            let mut tree = blocks::parse_with(&value, &value_config, open_last_line);
            convert::convert(&mut tree, &value_config, None)
        };
        let rest = block.rest;
        let name = sources.0.first().map_or("", |source| source.name.as_str());
        meta = meta::parse_metadata(block, name, &read_value, config.max_depth)?;
        let skipped = text.len() - rest.len();
        let lines = text.get(..skipped).unwrap_or("").matches('\n').count();
        for (start, _) in &mut config.sources {
            *start = start.saturating_sub(lines).max(1);
        }
        config.line_offset = lines;
        body = rest;
    }
    // Pandoc parses the input with one more line ending, which an open block at the end keeps.
    let mut tree = blocks::parse_with_flags(body, &config, false, true, has_nul);
    let doc = Pandoc {
        meta,
        blocks: convert::convert(&mut tree, &config, spans.as_ref()),
    };
    drop(tree);
    drop(text);
    drop(normal);
    drop(joined);
    context.store_spans(spans.map(|s| s.recorder.into_inner()), &doc.blocks);
    Ok(doc)
}

/// Returns the directory part of a file path, as `takeDirectory` does: the
/// separators at its end go, except when the directory is only separators.
fn directory(path: &str) -> String {
    let Some((dir, _)) = path.rsplit_once('/') else {
        return ".".to_owned();
    };
    let trimmed = dir.trim_end_matches('/');
    if trimmed.is_empty() {
        path.get(..=dir.len()).unwrap_or("/").to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Replaces each tab with spaces to the next tab stop, as Pandoc does before it parses.
fn expand_tabs(text: &str, tab_stop: i64) -> Cow<'_, str> {
    if tab_stop <= 0 || !text.contains('\t') {
        return Cow::Borrowed(text);
    }
    let stop = usize::try_from(tab_stop.clamp(1, 256)).unwrap_or(256);
    let mut out = String::with_capacity(text.len());
    let mut column = 0;
    for c in text.chars() {
        match c {
            '\t' => {
                let spaces = stop - column % stop;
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
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use weavon_ast::{Block, Inline};
    use weavon_core::default_extensions;

    fn read_with(format: &str, text: &str) -> Vec<Block> {
        let mut options = ReaderOptions::default();
        options.extensions = default_extensions(format);
        let Some(Reader::Text(reader)) = reader(format) else {
            panic!("no reader")
        };
        reader
            .read(&Sources::from_text(text), &options, &mut Context::pure())
            .unwrap()
            .blocks
    }

    #[test]
    fn the_added_cells_of_a_pipe_table_come_from_the_limits_of_the_context() {
        let text = "| a | b | c |\n|---|---|---|\n| 1 |\n| 2 |\n| 3 |\n| 4 |\n";
        let read = |max_table_cells| {
            let mut context = Context::pure();
            context.limits.max_table_cells = max_table_cells;
            let mut options = ReaderOptions::default();
            options.extensions = default_extensions("gfm");
            let Some(Reader::Text(reader)) = reader("gfm") else {
                panic!("no reader")
            };
            let blocks = reader
                .read(&Sources::from_text(text), &options, &mut context)
                .unwrap()
                .blocks;
            blocks.len()
        };
        assert_eq!(read(200_000), 1);
        // Two short rows add 4 cells; the next row ends the table.
        assert_eq!(read(3), 2);
    }

    fn read_sources(format: &str, sources: Vec<(&str, &str)>) -> Pandoc {
        let spec = weavon_core::FormatSpec::parse(format);
        let mut options = ReaderOptions::default();
        options.extensions = spec.extensions().unwrap();
        let sources = Sources(
            sources
                .into_iter()
                .map(|(name, text)| weavon_core::Source {
                    name: name.into(),
                    text: text.into(),
                })
                .collect(),
        );
        read(&sources, &options, &mut Context::pure()).unwrap()
    }

    /// Regression check ensuring source lookup stays linear rather than
    /// scanning the full source list for every block.
    #[test]
    fn the_work_grows_linearly_with_the_number_of_sources() {
        let steps_for = |count: usize| {
            crate::steps::take();
            let doc = read_sources(
                "commonmark+rebase_relative_paths",
                vec![("sub/b.md", "[a](u)\n"); count],
            );
            assert_eq!(doc.blocks.len(), count);
            crate::steps::take()
        };
        let small = steps_for(2000);
        let large = steps_for(8000);
        assert!(
            large < 6 * small,
            "{small} steps for 2000, {large} for 8000"
        );
    }

    fn image_urls(format: &str, sources: Vec<(&str, &str)>) -> Vec<String> {
        let doc = read_sources(format, sources);
        let mut urls = Vec::new();
        weavon_ast::walk::query_inlines(&doc, |inline| {
            if let Inline::Image(b) = inline {
                let (_, _, target) = &**b;
                urls.push(target.url.to_string());
            }
        });
        urls
    }

    /// <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> gives `sub/j` (case `rebase/r5-lines-after-attr-group`). The lines of
    /// the attribute group count, so the image is on a line of the second file.
    #[test]
    fn lines_of_an_attribute_group_count_for_the_source_of_a_block() {
        let urls = image_urls(
            "commonmark_x+rebase_relative_paths",
            vec![("a.md", "{.a\n}\n# h\n"), ("sub/b.md", "![i](j)\n")],
        );
        assert_eq!(urls, ["sub/j"]);
    }

    #[test]
    fn each_source_rebases_its_own_paths() {
        let format = "commonmark+rebase_relative_paths";
        assert_eq!(
            image_urls(format, vec![("a.md", "x"), ("sub/b.md", "\n![b](q.png)\n")]),
            vec!["sub/q.png"]
        );
        assert_eq!(
            image_urls(
                format,
                vec![("x/a.md", "x\n\n![a](p.png)\n"), ("b.md", "![b](q.png)\n")]
            ),
            vec!["x/p.png", "q.png"]
        );
        assert_eq!(
            image_urls(
                "commonmark+rebase_relative_paths+yaml_metadata_block",
                vec![
                    ("a.md", "---\ntitle: t\n---\n\nx\n\n"),
                    ("sub/b.md", "![b](q.png)\n")
                ]
            ),
            vec!["sub/q.png"]
        );
        assert_eq!(
            image_urls(
                format,
                vec![
                    ("a.md", ""),
                    ("x/b.md", "![b](q.png)"),
                    ("c.md", "![c](r.png)\n")
                ]
            ),
            vec!["x/q.png", "r.png"]
        );
        assert_eq!(
            image_urls(
                format,
                vec![("x/a.md", "![a](p.png)\n"), ("b.md", "\n![b](q.png)\n")]
            ),
            vec!["x/p.png", "q.png"]
        );
        assert_eq!(directory("/a.md"), "/");
        // Oracle: `sub//a.md` and `sub///a.md` give the target `sub/x`, `./sub//a.md` gives
        // `./sub/x`, and `/t//rb//sub//b.md` keeps the inner `//`: `/t//rb//sub/x`.
        assert_eq!(directory("sub//a.md"), "sub");
        assert_eq!(directory("sub///a.md"), "sub");
        assert_eq!(directory("./sub//a.md"), "./sub");
        assert_eq!(directory("/t//rb//sub//b.md"), "/t//rb//sub");
    }

    #[test]
    fn tabs_expand_to_tab_stops() {
        assert_eq!(expand_tabs("\ta\tbc\td\n\tx", 4), "    a   bc  d\n    x");
        assert_eq!(expand_tabs("\ta", 0), "\ta");
        assert_eq!(expand_tabs("\ta", -1), "\ta");
        assert_eq!(
            expand_tabs("\ta", i64::MAX),
            format!("{}a", " ".repeat(256))
        );
    }

    #[test]
    fn formats_are_registered() {
        assert!(reader("commonmark").is_some());
        assert!(reader("gfm").is_some());
        assert!(reader("commonmark_x").is_some());
        assert!(reader("markdown").is_none());
    }

    #[test]
    fn paragraph_and_emphasis() {
        assert_eq!(
            read_with("commonmark", "*a* b\n"),
            vec![Block::Para(vec![
                Inline::Emph(vec![Inline::Str("a".into())]),
                Inline::Space,
                Inline::Str("b".into())
            ])]
        );
    }

    #[test]
    fn implicit_heading_ref_uses_first_pass_heading_id() {
        // I-SHARED-05: <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> assigns heading IDs before implicit heading
        // references exist, while explicit link definitions still resolve.
        let blocks = read_with("commonmark_x", "# X1\n\n# A [note x1][x1] b\n");
        let Block::Header(h) = &blocks[1] else {
            panic!("expected second heading, got {blocks:?}");
        };
        assert_eq!(h.1.id.as_str(), "a-note-x1x1-b");
        assert!(matches!(
            &h.2[2],
            Inline::Link(link) if link.2.url.as_str() == "#x1"
        ));

        let explicit = read_with(
            "commonmark_x",
            "# A [text][ref] b\n\n[ref]: https://example.com\n",
        );
        let Block::Header(h) = &explicit[0] else {
            panic!("expected heading, got {explicit:?}");
        };
        assert_eq!(h.1.id.as_str(), "a-text-b");
    }

    #[test]
    fn trailing_attribute_line_after_nested_list_makes_outer_list_loose() {
        // I-CM-18: attribute line after blank line following nested list ends
        // the nested list at that line, leaving a blank line inside the outer item.
        let blocks = read_with("commonmark_x", "- a\n  1. n\n\n  {.c}\n");
        let Block::BulletList(items) = &blocks[0] else {
            panic!("expected bullet list, got {blocks:?}");
        };
        assert!(
            matches!(items[0].first(), Some(Block::Para(_))),
            "expected loose outer Para, got {:?}",
            items[0]
        );
        assert!(matches!(
            items[0].get(1),
            Some(Block::OrderedList(ol)) if matches!(ol.1[0].first(), Some(Block::Plain(_)))
        ));

        let with_tail = read_with("commonmark_x", "- a\n  - n\n\n  {.c}\n\nz\n");
        let Block::BulletList(items) = &with_tail[0] else {
            panic!("expected bullet list, got {with_tail:?}");
        };
        assert!(matches!(items[0].first(), Some(Block::Para(_))));
        assert!(matches!(
            with_tail.get(1),
            Some(Block::Div(div)) if div.0.has_class("c")
        ));
    }

    #[test]
    fn blocks_node_size_is_compact() {
        assert!(
            std::mem::size_of::<blocks::Node>() <= 168,
            "blocks::Node grew to {} bytes",
            std::mem::size_of::<blocks::Node>()
        );
    }
}
