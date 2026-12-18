//! Cleans a document for a language model and resolves its relative link and image targets.

use weavon_ast::callout::Callout;
use weavon_ast::{Attr, Block, Inline, Pandoc, Table, Target};
use weavon_core::shared::IntoText;

use crate::util::{child_block_lists_mut, has_scheme, normalize_url_path, stringify};

use super::one_line;

/// The span classes of tracked changes, which the cleaner keeps.
const TRACKED_CHANGE_CLASSES: &[&str] = &[
    "insertion",
    "deletion",
    "paragraph-insertion",
    "paragraph-deletion",
    "comment-start",
    "comment-end",
];

/// Removes markup that a language model does not need.
///
/// The function removes raw blocks and raw inlines, unwraps each div that is
/// not a canonical callout and each span that is not a tracked change,
/// clears the attributes of headings, code, links, images, figures and
/// tables (a code block keeps its language class), replaces a link around an
/// image to the same URL with the image, and resolves relative link and
/// image targets against `base_url`.
pub fn clean_ast_for_llm(doc: &mut Pandoc, base_url: Option<&str>) {
    let mut blocks = std::mem::take(&mut doc.blocks);
    clean_blocks(&mut blocks, base_url);
    doc.blocks = blocks;
}

/// Resolves the relative link and image targets of a document against
/// `base_url`, and changes nothing else.
pub fn resolve_relative_urls(doc: &mut Pandoc, base_url: &str) {
    weavon_ast::walk::walk_inlines_mut(doc, |inline| {
        if let Inline::Link(b) | Inline::Image(b) = inline {
            b.2.url = resolve_url(base_url, &b.2.url).into_text();
        }
    });
}

fn clean_blocks(blocks: &mut Vec<Block>, base_url: Option<&str>) {
    let mut out = Vec::with_capacity(blocks.len());
    for mut block in std::mem::take(blocks) {
        for list in child_block_lists_mut(&mut block) {
            clean_blocks(list, base_url);
        }
        match block {
            Block::RawBlock(_) => {}
            Block::Div(b) => {
                let (attr, children) = *b;
                match Callout::try_from_block(Block::div(attr, children)) {
                    Ok(mut callout) => {
                        callout.id.clear();
                        callout.extra_classes.clear();
                        callout.extra_attrs.clear();
                        out.push(callout.into_block());
                    }
                    Err(Block::Div(b)) => {
                        let (_, children) = *b;
                        out.extend(children);
                    }
                    Err(other) => out.push(other),
                }
            }
            mut other => {
                clean_block(&mut other, base_url);
                dedup_figure_caption(&mut other);
                if !is_empty_block(&other) {
                    out.push(other);
                }
            }
        }
    }
    *blocks = out;
}

fn is_empty_block(block: &Block) -> bool {
    match block {
        Block::Plain(inlines) | Block::Para(inlines) => inlines
            .iter()
            .all(|inline| matches!(inline, Inline::Space | Inline::SoftBreak)),
        _ => false,
    }
}

fn is_plain_caption_blocks(blocks: &[Block]) -> bool {
    blocks.iter().all(|block| match block {
        Block::Plain(inlines) | Block::Para(inlines) => inlines.iter().all(|inline| {
            matches!(
                inline,
                Inline::Str(_) | Inline::Space | Inline::SoftBreak | Inline::LineBreak
            )
        }),
        _ => false,
    })
}

/// Unwraps a single-image `Figure` whose caption is plain text (no links or
/// rich inline markup) and either empty or duplicates the image's alt text so
/// `llm-markdown` does not emit the alt text twice.
pub(super) fn dedup_figure_caption(block: &mut Block) {
    let Block::Figure(fig) = block else {
        return;
    };
    let single_image = match fig.2.as_slice() {
        [Block::Plain(inlines) | Block::Para(inlines)] => match inlines.as_slice() {
            [Inline::Image(img)] => Some(img),
            _ => None,
        },
        _ => None,
    };
    let Some(img) = single_image else {
        return;
    };
    if !is_plain_caption_blocks(&fig.1.long) {
        return;
    }
    let alt_text = one_line(&stringify(&img.1));
    let caption_text = one_line(&weavon_core::shared::stringify_blocks(&fig.1.long));
    if caption_text.is_empty() || caption_text == alt_text {
        let image = Inline::Image(img.clone());
        *block = Block::Para(vec![image]);
    }
}

fn clean_block(block: &mut Block, base_url: Option<&str>) {
    match block {
        Block::Plain(inlines) | Block::Para(inlines) => clean_inlines(inlines, base_url),
        Block::Header(b) => {
            let (_, attr, inlines) = &mut **b;
            *attr = Attr::default();
            clean_inlines(inlines, base_url);
        }
        Block::LineBlock(lines) => {
            for line in lines {
                clean_inlines(line, base_url);
            }
        }
        Block::CodeBlock(b) => {
            let (attr, _) = &mut **b;
            let language = attr
                .classes
                .iter()
                .find(|class| class.as_str() != "sourceCode" && !class.is_empty())
                .cloned();
            *attr = Attr::new("", language.into_iter().collect(), vec![]);
        }
        Block::DefinitionList(items) => {
            for (term, _) in items {
                clean_inlines(term, base_url);
            }
        }
        Block::Figure(b) => {
            let (attr, caption, _) = &mut **b;
            *attr = Attr::default();
            if let Some(short) = &mut caption.short {
                clean_inlines(short, base_url);
            }
        }
        Block::Table(table) => clean_table(table, base_url),
        Block::BlockQuote(_)
        | Block::OrderedList(_)
        | Block::BulletList(_)
        | Block::RawBlock(_)
        | Block::HorizontalRule
        | Block::Div(_) => {}
    }
}

fn clean_table(table: &mut Table, base_url: Option<&str>) {
    table.attr = Attr::default();
    table.head.attr = Attr::default();
    table.foot.attr = Attr::default();
    if let Some(short) = &mut table.caption.short {
        clean_inlines(short, base_url);
    }
    let rows = table
        .head
        .rows
        .iter_mut()
        .chain(table.bodies.iter_mut().flat_map(|body| {
            body.attr = Attr::default();
            body.head.iter_mut().chain(body.body.iter_mut())
        }))
        .chain(table.foot.rows.iter_mut());
    for row in rows {
        row.attr = Attr::default();
        for cell in &mut row.cells {
            cell.attr = Attr::default();
        }
    }
}

fn clean_inlines(inlines: &mut Vec<Inline>, base_url: Option<&str>) {
    let mut out = Vec::with_capacity(inlines.len());
    for mut inline in std::mem::take(inlines) {
        match &mut inline {
            Inline::Emph(children)
            | Inline::Underline(children)
            | Inline::Strong(children)
            | Inline::Strikeout(children)
            | Inline::Superscript(children)
            | Inline::Subscript(children)
            | Inline::SmallCaps(children)
            | Inline::Quoted(_, children) => clean_inlines(children, base_url),
            Inline::Cite(b) => {
                let (_, children) = &mut **b;
                clean_inlines(children, base_url)
            }
            Inline::Span(b) => {
                let (_, children) = &mut **b;
                clean_inlines(children, base_url);
            }
            Inline::Link(b) | Inline::Image(b) => {
                let (_, children, _) = &mut **b;
                clean_inlines(children, base_url);
            }
            Inline::Note(blocks) => clean_blocks(blocks, base_url),
            _ => {}
        }
        match inline {
            Inline::RawInline(_) => {}
            Inline::Span(b) => {
                let (attr, children) = *b;
                if attr
                    .classes
                    .iter()
                    .any(|class| TRACKED_CHANGE_CLASSES.contains(&class.as_str()))
                {
                    out.push(Inline::span(attr, children));
                } else {
                    out.extend(children);
                }
            }
            Inline::Code(b) => {
                let (_, text) = *b;
                out.push(Inline::code(Attr::default(), text));
            }
            Inline::Image(b) => {
                let (_, alt, target) = *b;
                out.push(Inline::image(
                    Attr::default(),
                    alt,
                    resolve_target(target, base_url),
                ));
            }
            Inline::Link(b) => {
                let (_, children, target) = *b;
                let target = resolve_target(target, base_url);
                match children.as_slice() {
                    [Inline::Image(img)] if img.2.url == target.url => {
                        out.extend(children);
                    }
                    _ => out.push(Inline::link(Attr::default(), children, target)),
                }
            }
            other => out.push(other),
        }
    }
    *inlines = out;
}

fn resolve_target(mut target: Target, base_url: Option<&str>) -> Target {
    if let Some(base) = base_url {
        target.url = resolve_url(base, &target.url).into_text();
    }
    target
}

/// Resolves a URL reference against a base URL.
///
/// An empty reference, a fragment (`#x`) and a reference with a scheme
/// (`https:`, `mailto:`, `data:`) stay unchanged. `//host/x` takes the
/// scheme of the base, `/x` takes its origin, and `x` or `../x` take its
/// folder.
pub fn resolve_url(base: &str, reference: &str) -> String {
    if reference.is_empty() || reference.starts_with('#') || has_scheme(reference) {
        return reference.to_owned();
    }
    let base = base.split(['#', '?']).next().unwrap_or(base);
    // A drive prefix is a path here, even though RFC 3986 accepts a one-letter scheme.
    let drive_path =
        matches!(reference.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic());
    if !drive_path
        && reference.trim() == reference
        && let Some(url) = weavon_core::resolve_redirect(base, reference)
    {
        return url;
    }
    let (scheme, rest) = match base.find("://") {
        Some(at) => base.split_at_checked(at + 3).unwrap_or(("", base)),
        None => ("", base),
    };
    let (authority, path) = if scheme.is_empty() {
        ("", rest)
    } else {
        match rest.find('/') {
            Some(at) => rest.split_at_checked(at).unwrap_or((rest, "")),
            None => (rest, ""),
        }
    };
    if let Some(net) = reference.strip_prefix("//") {
        let scheme_name = scheme.trim_end_matches("//");
        return format!("{scheme_name}//{net}");
    }
    let (ref_path, suffix) = match reference.find(['?', '#']) {
        Some(at) => reference.split_at_checked(at).unwrap_or((reference, "")),
        None => (reference, ""),
    };
    let joined = if ref_path.is_empty() {
        path.to_owned()
    } else if ref_path.starts_with('/') {
        ref_path.to_owned()
    } else {
        let dir = match path.rfind('/') {
            Some(at) => path.get(..=at).unwrap_or(""),
            None if scheme.is_empty() && !path.is_empty() => "",
            None => "/",
        };
        weavon_ast::join_text!(dir, ref_path)
    };
    let mut normalized = if joined.is_empty() {
        String::new()
    } else {
        let mut normalized = normalize_url_path(&joined);
        if (ref_path.ends_with('/') || ref_path.ends_with("/.") || ref_path.ends_with("/.."))
            && !normalized.ends_with('/')
        {
            normalized.push('/');
        }
        normalized
    };
    if !scheme.is_empty() && !normalized.starts_with('/') {
        normalized.insert(0, '/');
    }
    format!("{scheme}{authority}{normalized}{suffix}")
}
