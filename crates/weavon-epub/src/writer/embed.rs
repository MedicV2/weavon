//! Moves each local resource of the book into the package before the HTML
//! step, so that the HTML writer sees the package paths.
//!
//! <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> does this in two passes over the whole book, metadata first.
//! The first pass rewrites each image, each webtex formula and each raw HTML
//! inline. The second pass rewrites each raw HTML block. The media files take
//! their numbers in that order.

use weavon_ast::walk::{walk_blocks_mut, walk_inlines_mut};
use weavon_ast::{Attr, Block, Format, Inline, MathType, Pandoc, Target, Text};
use weavon_core::shared::IntoText;
use weavon_core::{Context, FormatId, HtmlMathMethod};
use weavon_html::EpubVersion;
use weavon_html::shared::url_encode;
use weavon_tagsoup::{PANDOC, TokenKind, render, tokenize};

use super::resources::Resources;
use crate::CrateResult as Result;

pub(super) fn embed_media(
    doc: &mut Pandoc,
    math: &HtmlMathMethod,
    version: EpubVersion,
    resources: &mut Resources,
    context: &mut Context,
) -> Result<()> {
    let mut status = Ok(());
    walk_inlines_mut(doc, |inline| {
        if status.is_ok() {
            status = embed_inline(inline, math, version, resources, context);
        }
    });
    walk_blocks_mut(doc, |block| {
        if status.is_ok()
            && let Block::RawBlock(raw) = block
            && is_html(&raw.0, version)
        {
            status = raw_html(&raw.1, resources, context).map(|text| raw.1 = text);
        }
    });
    status
}

fn embed_inline(
    inline: &mut Inline,
    math: &HtmlMathMethod,
    version: EpubVersion,
    resources: &mut Resources,
    context: &mut Context,
) -> Result<()> {
    match inline {
        Inline::Image(image) => {
            image.2.url = resources.embed(&image.2.url, context)?.into_text();
            // Pandoc leaves the poster of a video as it is. A native book
            // moves the poster file into the package too.
            if context.compat_mode().is_native() {
                for (key, value) in &mut image.0.attributes {
                    if key == "poster" && !value.is_empty() {
                        *value = resources.embed(value, context)?.into_text();
                    }
                }
            }
        }
        Inline::RawInline(raw) if is_html(&raw.0, version) => {
            raw.1 = raw_html(&raw.1, resources, context)?;
        }
        Inline::Math(kind, tex) => {
            let HtmlMathMethod::WebTex(service) = math else {
                return Ok(());
            };
            let url = resources.embed(&format!("{service}{}", url_encode(tex)), context)?;
            let class = match kind {
                MathType::InlineMath => "inline",
                MathType::DisplayMath => "display",
            };
            let image = Inline::image(
                Attr::default(),
                vec![Inline::Str(tex.clone())],
                Target::new(url, ""),
            );
            *inline = Inline::span(
                Attr::new("", vec!["math".into_text(), class.into_text()], Vec::new()),
                vec![image],
            );
        }
        _ => {}
    }
    Ok(())
}

/// Tests a raw format name with exact case, as <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> does for raw HTML
/// in an EPUB.
fn is_html(format: &Format, version: EpubVersion) -> bool {
    let own = match version {
        EpubVersion::Epub2 => "epub2",
        EpubVersion::Epub3 => "epub3",
    };
    matches!(
        FormatId::from_name(format.as_str()),
        Some(FormatId::Html | FormatId::Html4 | FormatId::Html5 | FormatId::Epub)
    ) || format.as_str() == own
}

/// Rewrites the media attributes of raw HTML and writes the tags again with
/// double quotes. The first value of an attribute wins. An empty value goes
/// away. A native book also moves the file of an `embed` tag into the
/// package and matches tag and attribute names without regard to case.
fn raw_html(text: &str, resources: &mut Resources, context: &mut Context) -> Result<Text> {
    let native = context.compat_mode().is_native();
    let mut tokens: Vec<TokenKind> = tokenize(text).into_iter().map(|token| token.kind).collect();
    for token in &mut tokens {
        let TokenKind::Open(name, attributes) = token else {
            continue;
        };
        for key in media_attributes(name, native) {
            let same = |name: &str| name == *key || (native && name.eq_ignore_ascii_case(key));
            let Some(source) = attributes
                .iter()
                .find(|(name, _)| same(name))
                .map(|(_, v)| v.clone())
            else {
                continue;
            };
            attributes.retain(|(name, _)| !same(name));
            if !source.is_empty() {
                let url = resources.embed(&source, context)?;
                attributes.push(((*key).into_text(), url.into_text()));
            }
        }
    }
    let mut out = String::with_capacity(text.len());
    render(&tokens, &PANDOC, &mut out);
    Ok(out.into_text())
}

fn media_attributes(name: &str, native: bool) -> &'static [&'static str] {
    let lower = native.then(|| name.to_ascii_lowercase());
    match lower.as_deref().unwrap_or(name) {
        "img" | "audio" | "source" => &["src"],
        "embed" if native => &["src"],
        "video" => &["src", "poster"],
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn raw_html_scales_linearly_with_unterminated_comments() {
        let mut context = Context::pure();
        let mut resources = Resources::new(1_000_000, weavon_core::CompatMode::Native);
        let mut run = |count| {
            let input = "<!-- > ".repeat(count);
            let start = Instant::now();
            raw_html(&input, &mut resources, &mut context).unwrap();
            start.elapsed()
        };
        let small = run(16_384);
        let large = run(262_144);
        if std::env::var_os("WEAVON_TIMING").is_some() {
            assert!(
                large < small * 32 + Duration::from_millis(150),
                "{small:?} for the small input, {large:?} for the large input"
            );
        }
    }
}
