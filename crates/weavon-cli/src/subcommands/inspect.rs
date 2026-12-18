//! `weavon inspect`: the format, the extensions and the tree of a document
//! (ADR 34 item 5).

use std::fmt::Write as _;

use weavon::ast::json::JsonWriter;
use weavon::ast::walk::{Visitor, query};
use weavon::ast::{Block, Inline, Pandoc};
use weavon::locator::{BlockNo, Locator, Part};
use weavon::{CompatMode, FormatId, NativeHost, Result, SniffConfidence, shared::stringify};

use super::args::{Arg, Args};
use super::document::{LoadOptions, Loaded, load, native_context, write_output};
use weavon::shared::block_kind_name as block_kind;

const KNOWN: &str = "from extensions meta ast json help password-env";

/// The counts of the elements of a document.
#[derive(Debug, Default)]
struct Counts {
    blocks: usize,
    inlines: usize,
    headings: usize,
    tables: usize,
    code_blocks: usize,
    images: usize,
    links: usize,
}

impl Visitor for Counts {
    fn block(&mut self, block: &Block) {
        self.blocks += 1;
        match block {
            Block::Header(..) => self.headings += 1,
            Block::Table(..) => self.tables += 1,
            Block::CodeBlock(..) => self.code_blocks += 1,
            _ => {}
        }
    }

    fn inline(&mut self, inline: &Inline) {
        self.inlines += 1;
        match inline {
            Inline::Image(..) => self.images += 1,
            Inline::Link(..) => self.links += 1,
            _ => {}
        }
    }
}

/// The sections that the output shows.
struct Sections {
    summary: bool,
    extensions: bool,
    meta: bool,
    ast: bool,
}

#[inline(never)]
pub(super) fn run(arguments: &[String]) -> Result<i32> {
    let mut args = Args::new("inspect", KNOWN, arguments);
    let mut load_options = LoadOptions::default();
    let (mut extensions, mut meta, mut ast, mut json) = (false, false, false, false);
    let mut input = None;
    while let Some(arg) = args.next_arg() {
        match arg {
            Arg::Option(name, value) => {
                let target = weavon::ast::match_name! { name.as_str(),
                    "-f" | "--from" => {
                        load_options.from = Some(args.value(&name, value)?);
                        continue;
                    },
                    "--password-env" => {
                        load_options.password = weavon::Password::new(crate::native::password_env(
                            &args.value(&name, value)?,
                        )?);
                        continue;
                    },
                    "--extensions" => &mut extensions,
                    "--meta" => &mut meta,
                    "--ast" => &mut ast,
                    "--json" => &mut json,
                    _ => return Err(args.unknown(&name)),
                };
                args.flag(&name, value)?;
                *target = true;
            }
            Arg::Positional(path) if input.is_none() => input = Some(path),
            Arg::Positional(path) => return Err(args.extra(&path)),
        }
    }
    let mut context = native_context();
    let requested = input
        .as_deref()
        .filter(|s| s.contains('#') && !std::path::Path::new(s).is_file());
    let locator = requested
        .map(|s| {
            s.parse::<Locator>()
                .map_err(|_| weavon::Error::address(s, None))
        })
        .transpose()?;
    let source = locator.as_ref().map(Locator::path).or(input.as_deref());
    load_options.quiet = json;
    let mut loaded = load(source, &load_options, &mut context)?;
    let path = source.unwrap_or("-");
    let addressable = !matches!(
        FormatId::from_name(&loaded.format),
        Some(FormatId::Pdf | FormatId::Pptx | FormatId::Xlsx)
    );
    let mut first = 1;
    if let Some(locator) = &locator {
        let count = loaded.doc.blocks.len();
        match locator.part() {
            Part::DocBlock { block } if addressable && block.get() as usize <= count => {
                first = block.get() as usize;
                loaded.doc.blocks = vec![loaded.doc.blocks.swap_remove(first - 1)];
            }
            _ => {
                let nearest = addressable.then(|| block_address(path, count)).flatten();
                return Err(weavon::Error::address(
                    &locator.to_string(),
                    nearest.as_deref(),
                ));
            }
        }
    }
    let start = input
        .as_deref()
        .filter(|path| *path != "-")
        .and_then(|path| std::path::Path::new(path).parent())
        .map(|parent| parent.to_string_lossy().into_owned())
        .filter(|parent| !parent.is_empty())
        .unwrap_or_else(|| ".".to_owned());
    let config = crate::native::config::discover(&start, &mut NativeHost);
    let sections = Sections {
        summary: !(extensions || meta),
        extensions: extensions || !meta,
        meta: meta || !extensions,
        ast,
    };
    let text = if json {
        report_json(
            &loaded,
            config.as_deref(),
            &sections,
            addressable.then_some(path),
            first,
        )
    } else {
        report_text(&loaded, config.as_deref(), &sections)
    };
    write_output(None, text.as_bytes())?;
    Ok(0)
}

fn extension_names(loaded: &Loaded) -> Vec<&'static str> {
    loaded
        .extensions
        .iter()
        .map(weavon::Extension::name)
        .collect()
}

fn meta_keys(doc: &Pandoc) -> Vec<String> {
    doc.meta.0.keys().map(ToString::to_string).collect()
}

fn counts(doc: &Pandoc) -> Counts {
    let mut counts = Counts::default();
    query(doc, &mut counts);
    counts
}

fn sniffed_text(loaded: &Loaded) -> String {
    match &loaded.sniffed {
        None => loaded.format.clone(),
        Some(sniffed) => format!(
            "{} (sniffed, {} confidence: {})",
            loaded.format,
            confidence(sniffed.confidence),
            sniffed.reason
        ),
    }
}

fn confidence(level: SniffConfidence) -> &'static str {
    match level {
        SniffConfidence::High => "high",
        SniffConfidence::Medium => "medium",
        SniffConfidence::Fallback => "fallback",
    }
}

fn report_text(loaded: &Loaded, config: Option<&str>, sections: &Sections) -> String {
    let mut out = String::new();
    if sections.summary {
        let _ = writeln!(out, "format: {}", sniffed_text(loaded));
        let _ = writeln!(out, "mode: {}", CompatMode::Native.as_str());
        let _ = writeln!(out, "config: {}", config.unwrap_or("none"));
    }
    if sections.extensions {
        let _ = writeln!(out, "extensions: {}", extension_names(loaded).join(" "));
    }
    if sections.meta {
        let _ = writeln!(out, "metadata: {}", meta_keys(&loaded.doc).join(", "));
    }
    if sections.summary {
        let counts = counts(&loaded.doc);
        let _ = writeln!(
            out,
            "counts: blocks {}, inlines {}, headings {}, tables {}, code blocks {}, images {}, links {}",
            counts.blocks,
            counts.inlines,
            counts.headings,
            counts.tables,
            counts.code_blocks,
            counts.images,
            counts.links
        );
        out.push_str("outline:\n");
        for (level, title) in headings(&loaded.doc) {
            let indent = "  ".repeat(usize::try_from(level).unwrap_or(1).max(1));
            let marks = "#".repeat(usize::try_from(level).unwrap_or(1).max(1));
            let _ = writeln!(out, "{indent}{marks} {title}");
        }
    }
    if sections.ast {
        out.push_str("ast:\n");
        let blocks: Vec<&Block> = loaded.doc.blocks.iter().collect();
        block_tree(&blocks, 1, &mut out);
    }
    weavon::terminal_text(&out).into_owned()
}

fn block_address(path: &str, number: usize) -> Option<String> {
    let block = BlockNo::new(u32::try_from(number).ok()?)?;
    Some(
        Locator::new(path, Part::DocBlock { block })
            .ok()?
            .to_string(),
    )
}

fn report_json(
    loaded: &Loaded,
    config: Option<&str>,
    sections: &Sections,
    path: Option<&str>,
    first: usize,
) -> String {
    let mut writer = JsonWriter::pretty(2);
    writer.object(|w| {
        if sections.ast {
            w.field("ast", |w| {
                w.array(|w| {
                    for block in &loaded.doc.blocks {
                        w.item(|w| write_block_json(block, w));
                    }
                });
            });
        }
        if sections.summary {
            if let Some(path) = path {
                w.field("addresses", |w| {
                    w.array(|w| {
                        for index in 0..loaded.doc.blocks.len() {
                            if let Some(address) = block_address(path, first + index) {
                                w.item_str(&address);
                            }
                        }
                    });
                });
            }
            w.field_opt_str("config", config);
            let counts = counts(&loaded.doc);
            w.field("counts", |w| {
                w.object(|w| {
                    w.field_usize("blocks", counts.blocks)
                        .field_usize("code_blocks", counts.code_blocks)
                        .field_usize("headings", counts.headings)
                        .field_usize("images", counts.images)
                        .field_usize("inlines", counts.inlines)
                        .field_usize("links", counts.links)
                        .field_usize("tables", counts.tables);
                });
            });
        }
        if sections.extensions {
            w.field("extensions", |w| {
                w.array(|w| {
                    for ext in extension_names(loaded) {
                        w.item_str(ext);
                    }
                });
            });
        }
        if sections.summary {
            w.field_str("format", &loaded.format);
        }
        if sections.meta {
            w.field("metadata", |w| {
                w.array(|w| {
                    for key in meta_keys(&loaded.doc) {
                        w.item_str(&key);
                    }
                });
            });
        }
        if sections.summary {
            w.field_str("mode", CompatMode::Native.as_str());
            w.field("outline", |w| {
                w.array(|w| {
                    for (level, title) in headings(&loaded.doc) {
                        w.item(|w| {
                            w.object(|w| {
                                w.field_i64("level", level).field_str("title", &title);
                            });
                        });
                    }
                });
            });
            w.field("sniffed", |w| match loaded.sniffed {
                None => {
                    w.null();
                }
                Some(sniffed) => {
                    w.object(|w| {
                        w.field_str("confidence", confidence(sniffed.confidence))
                            .field_str("reason", sniffed.reason);
                    });
                }
            });
        }
    });
    let mut text = writer.into_string();
    text.push('\n');
    text
}

/// Returns the level and the text of each heading in document order.
fn headings(doc: &Pandoc) -> Vec<(i64, String)> {
    struct Headings(Vec<(i64, String)>);
    impl Visitor for Headings {
        fn block(&mut self, block: &Block) {
            if let Block::Header(b) = block {
                let (level, _, inlines) = &**b;
                self.0.push((*level, stringify(inlines).into_string()));
            }
        }
    }
    let mut found = Headings(Vec::new());
    query(doc, &mut found);
    found.0
}

/// Returns the blocks inside a block.
fn children(block: &Block) -> Vec<&Block> {
    match block {
        Block::BlockQuote(blocks) => blocks.iter().collect(),
        Block::Div(b) => {
            let (_, blocks) = &**b;
            blocks.iter().collect()
        }
        Block::BulletList(items) => items.iter().flatten().collect(),
        Block::OrderedList(b) => {
            let (_, items) = &**b;
            items.iter().flatten().collect()
        }
        Block::DefinitionList(items) => items
            .iter()
            .flat_map(|(_, definitions)| definitions.iter().flatten())
            .collect(),
        Block::Figure(b) => {
            let (_, _, blocks) = &**b;
            blocks.iter().collect()
        }
        _ => Vec::new(),
    }
}

fn block_tree(blocks: &[&Block], depth: usize, out: &mut String) {
    for block in blocks {
        let _ = writeln!(out, "{}{}", "  ".repeat(depth), block_kind(block));
        block_tree(&children(block), depth + 1, out);
    }
}

fn write_block_json(block: &Block, writer: &mut JsonWriter) {
    let inner = children(block);
    writer.object(|w| {
        if !inner.is_empty() {
            w.field("children", |w| {
                w.array(|w| {
                    for child in &inner {
                        w.item(|w| write_block_json(child, w));
                    }
                });
            });
        }
        w.field_str("type", block_kind(block));
    });
}
