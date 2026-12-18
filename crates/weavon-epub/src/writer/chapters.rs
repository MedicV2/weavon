use crate::CrateResult as Result;
use weavon_ast::slicing::EditExt as _;
use weavon_ast::walk::{query_blocks, walk_blocks_mut};
use weavon_ast::{Attr, Block, Inline, Text};
use weavon_core::WriterOptions;
use weavon_core::shared::{
    auto_identifier, chunks::rewrite_chunk_links, sections::make_sections, stringify,
};

use weavon_html::epub_identifier;

use crate::tree;

pub(super) struct Chapter {
    pub blocks: Vec<Block>,
    pub matter: &'static str,
}

pub(super) struct Heading {
    pub level: i64,
    pub label: String,
    pub inlines: Vec<Inline>,
    pub number: Option<String>,
    pub href: String,
}

pub(super) fn name(index: usize) -> String {
    let mut out = String::from("ch");
    weavon_data::push_u64_padded(&mut out, (index + 1) as u64, 3);
    out.push_str(".xhtml");
    out
}

/// Splits the blocks into chapters at the headings of the split level.
/// When the blocks do not start with such a heading, compat mode inserts a
/// heading with the title, as <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> does. Native mode starts the first
/// chapter with the blocks as they are and lists it with the title.
pub(super) fn split(
    blocks: Vec<Block>,
    title: &[Inline],
    options: &WriterOptions,
    max_depth: usize,
    native: bool,
) -> Result<(Vec<Chapter>, Vec<Heading>)> {
    let sections = make_sections(blocks, options.number_sections, None, max_depth)?;
    tree::inspect(&sections, None, max_depth)?;
    let mut blocks = Vec::new();
    flatten(sections, &mut blocks);
    let mut used: Vec<Text> = Vec::new();
    let mut suffixes: Vec<(Text, usize)> = Vec::new();
    query_blocks(&blocks, |block| {
        if let Block::Header(b) = block
            && !b.1.id.is_empty()
            && !used.contains(&b.1.id)
        {
            used.push(b.1.id.clone());
        }
    });
    walk_blocks_mut(&mut blocks, |block| {
        if let Block::Header(b) = block
            && b.1.id.is_empty()
        {
            let (_, attr, text) = &mut **b;
            attr.id = unique_id(text, &mut used, &mut suffixes, options);
        }
    });
    let split_level = options.split_level.clamp(1, 6);
    let starts_chapter = |block: &Block| matches!(block, Block::Header(b) if b.0 <= split_level);
    let mut chapters = Vec::new();
    let mut headings = Vec::new();
    if !blocks.first().is_some_and(starts_chapter) {
        if native {
            chapters.push(Chapter {
                blocks: Vec::new(),
                matter: "bodymatter",
            });
            if options.toc_depth >= 1 {
                headings.push(Heading {
                    level: 1,
                    label: stringify(title).into_string(),
                    inlines: title.to_vec(),
                    number: None,
                    href: weavon_data::concat2("text/", &name(0)),
                });
            }
        } else {
            let attr = Attr::new(
                unique_id(title, &mut used, &mut suffixes, options),
                vec![weavon_core::shared::text_from("unnumbered")],
                Vec::new(),
            );
            blocks.insert_at(0, Block::header(1, attr, title.to_vec()));
        }
    }
    for block in blocks {
        if starts_chapter(&block) {
            let Block::Header(b) = &block else {
                continue;
            };
            let (_, attr, _) = &**b;
            chapters.push(Chapter {
                blocks: Vec::new(),
                matter: matter(attr),
            });
        }
        let index = chapters.len().saturating_sub(1);
        if let Block::Header(b) = &block
            && b.0 <= options.toc_depth
            && !b.1.has_class("unlisted")
        {
            let (level, attr, text) = &**b;
            headings.push(Heading {
                level: *level,
                label: stringify(text).into_string(),
                inlines: text.clone(),
                number: options
                    .number_sections
                    .then(|| attr.get("number").map(str::to_owned))
                    .flatten(),
                href: weavon_data::concat4(
                    "text/",
                    &name(index),
                    "#",
                    &(epub_identifier(&options.identifier_prefix, &attr.id)),
                ),
            });
        }
        if let Some(chapter) = chapters.last_mut() {
            chapter.blocks.push(block);
        }
    }
    let paths: Vec<_> = (0..chapters.len()).map(name).collect();
    rewrite_chunk_links(
        paths
            .iter()
            .zip(&mut chapters)
            .map(|(path, chapter)| (path.as_str(), &mut chapter.blocks)),
        |id| weavon_core::shared::text_owned(epub_identifier(&options.identifier_prefix, id)),
    );
    Ok((chapters, headings))
}

fn flatten(sections: Vec<Block>, output: &mut Vec<Block>) {
    for section in sections {
        match section {
            Block::Div(b)
                if matches!(b.1.first(), Some(Block::Header(..)))
                    && b.0.classes.first().is_some_and(|class| class == "section") =>
            {
                let (attr, items) = *b;
                let mut items = items.into_iter();
                if let Some(Block::Header(b)) = items.next() {
                    let (level, mut heading, text) = *b;
                    if heading.id.is_empty() {
                        heading.id = attr.id;
                    }
                    for class in attr.classes.into_iter().skip(1) {
                        if !heading.classes.contains(&class) {
                            heading.classes.push(class);
                        }
                    }
                    for (key, value) in attr.attributes {
                        if heading.get(&key).is_none() {
                            heading.attributes.push((key, value));
                        }
                    }
                    output.push(Block::header(level, heading, text));
                    flatten(items.collect(), output);
                }
            }
            other => output.push(other),
        }
    }
}

fn unique_id(
    text: &[Inline],
    used: &mut Vec<Text>,
    suffixes: &mut Vec<(Text, usize)>,
    options: &WriterOptions,
) -> Text {
    let base = auto_identifier(text, options.extensions);
    let base = if base.is_empty() {
        weavon_core::shared::text_from("section")
    } else {
        base
    };
    if !used.contains(&base) {
        used.push(base.clone());
        return base;
    }
    let idx = if let Some(idx) = suffixes.iter().position(|(k, _)| *k == base) {
        idx
    } else {
        suffixes.push((base.clone(), 0));
        suffixes.len() - 1
    };
    loop {
        suffixes[idx].1 += 1;
        let id = weavon_core::shared::text_owned(weavon_data::concat3(
            &base,
            "-",
            &weavon_data::usize_str(suffixes[idx].1),
        ));
        if !used.contains(&id) {
            used.push(id.clone());
            return id;
        }
    }
}

fn matter(attr: &Attr) -> &'static str {
    let mut types = attr.get("epub:type").unwrap_or_default().split_whitespace();
    for kind in &mut types {
        weavon_ast::match_name! { kind,
            "prologue" | "foreword" | "preface" | "dedication" | "acknowledgments"
            | "titlepage" | "toc" | "introduction" | "halftitlepage" | "copyright-page" => {
                return "frontmatter";
            },
            "appendix" | "afterword" | "bibliography" | "colophon" | "epilogue" | "glossary"
            | "index" => return "backmatter",
            _ => {}
        }
    }
    "bodymatter"
}
