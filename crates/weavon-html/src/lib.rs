//! Writers for HTML documents and HTML slide decks.
//!
//! The writer gives the same bytes as `pandoc -t html` in <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> for
//! fragment output (no template). The program adds the final newline.
//!
//! The oracle matrices `src/*.jsonl` (from the scripts in `tools/`) are not
//! part of the package. A unit test reads them from the source tree.
//!
//! ```
//! use weavon_ast::{Block, Inline, Pandoc};
//! use weavon_core::{Context, Output, WriterOptions};
//!
//! let writer = weavon_html::writer("html").unwrap();
//! let doc = Pandoc {
//!     meta: Default::default(),
//!     blocks: vec![Block::Para(vec![Inline::Str("Hi".into())])],
//! };
//! let output = writer.write(&doc, &WriterOptions::default(), &mut Context::pure()).unwrap();
//! assert_eq!(output, Output::Text("<p>Hi</p>".into()));
//! ```

#![cfg_attr(not(test), deny(clippy::disallowed_methods))]

mod attributes;
#[cfg(test)]
mod digests;
mod highlight;
mod html;
#[cfg(test)]
mod math_svg_tests;
#[cfg(test)]
mod parity_tests;
pub mod shared;
mod slides;
mod standalone;
mod table;

use std::sync::Arc;

use weavon_core::FormatId;
use weavon_core::Writer;

/// The thread stack of the recursion tests at the default limits. An
/// optimized build needs at most a quarter of the stack of an unoptimized
/// build, and the x64 frames of an unoptimized Windows MSVC build are larger
/// again.
#[cfg(test)]
const SMALL_STACK: usize = if !cfg!(debug_assertions) {
    2 << 20
} else if cfg!(windows) {
    8 << 20
} else {
    4 << 20
};

/// The HTML version of the output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Version {
    Html4,
    Html5,
    Epub2,
    Epub3,
}

/// The EPUB version that determines the chapter markup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EpubVersion {
    /// XHTML 1.1 with EPUB 2 footnotes.
    Epub2,
    /// XHTML with EPUB 3 semantic attributes.
    Epub3,
}

/// The rendered chapter and the properties for its package entry.
#[derive(Debug, Default)]
pub struct EpubChapter {
    /// The XHTML fragment for the chapter body.
    pub body: weavon_core::Text,
    /// The CSS for highlighted code in this chapter.
    pub highlighting_css: Option<weavon_core::Text>,
    /// The body contains MathML.
    pub has_math: bool,
    /// The body contains inline SVG.
    pub has_svg: bool,
    /// The body contains a script.
    pub has_script: bool,
}

/// Returns the prefixed EPUB identifier. Adds `id_` before an identifier
/// that starts with a character other than a letter.
pub fn epub_identifier(prefix: &str, id: &str) -> String {
    prefixed_id(prefix, id, true)
}

fn prefixed_id(prefix: &str, id: &str, requires_letter: bool) -> String {
    if requires_letter && id.chars().next().is_some_and(|c| !c.is_alphabetic()) {
        weavon_ast::join_text!(prefix, "id_", id)
    } else {
        weavon_ast::join_text!(prefix, id)
    }
}

/// Renders one EPUB chapter with its own footnotes and highlighting.
pub fn write_epub_chapter(
    blocks: &[weavon_ast::Block],
    options: &weavon_core::WriterOptions,
    context: &mut weavon_core::Context,
    version: EpubVersion,
) -> weavon_core::Result<EpubChapter> {
    let version = match version {
        EpubVersion::Epub2 => Version::Epub2,
        EpubVersion::Epub3 => Version::Epub3,
    };
    html::write_epub_chapter(blocks, options, context, version)
}

/// Returns the writer for an HTML document or slide deck.
pub fn writer(format: &str) -> Option<Writer> {
    use slides::SlideFormat;
    let (version, slides) = match FormatId::from_name(format) {
        Some(FormatId::Html | FormatId::Html5) => (Version::Html5, None),
        Some(FormatId::Html4) => (Version::Html4, None),
        _ => {
            let slides = SlideFormat::from_name(format)?;
            (slides.version(), Some(slides))
        }
    };
    Some(Writer::Text(Arc::new(weavon_core::TemplateWriter(
        move |doc: &weavon_ast::Pandoc,
              options: &weavon_core::WriterOptions,
              context: &mut weavon_core::Context| {
            html::write_with_slides(doc, options, context, version, slides)
        },
    ))))
}

/// Renders blocks as an HTML5 fragment without a final newline, as the
/// writer `html` does for a document of these blocks. A writer of a
/// different format calls it for content that its syntax cannot show, for
/// example a table in Markdown.
pub fn render_blocks(
    blocks: &[weavon_ast::Block],
    options: &weavon_core::WriterOptions,
    context: &mut weavon_core::Context,
) -> weavon_core::Result<weavon_core::Text> {
    html::write_blocks(blocks, options, context, Version::Html5)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standalone_context_sets_citation_css_for_a_bibliography() {
        use weavon_ast::{Attr, Block, Pandoc};
        use weavon_core::{Context, WriterOptions};

        let template = weavon_templates::Template::compile(
            "html",
            "$if(csl-css)$citation CSS$else$body only$endif$",
            64,
            &mut |_| Err("no partials"),
        )
        .unwrap();
        let mut options = WriterOptions::default();
        options.template = Some(template);
        for (classes, expected) in [
            (vec!["csl-bib-body".into()], "citation CSS"),
            (vec!["other".into()], "body only"),
        ] {
            let doc = Pandoc {
                blocks: vec![Block::BlockQuote(vec![Block::div(
                    Attr::new("", classes, vec![]),
                    vec![],
                )])],
                ..Default::default()
            };
            for version in [Version::Html5, Version::Html4] {
                assert_eq!(
                    html::write(&doc, &options, &mut Context::pure(), version).unwrap(),
                    expected
                );
            }
        }
    }

    #[test]
    fn render_blocks_gives_the_fragment_of_the_html_writer() {
        use weavon_ast::{Block, Inline};
        let blocks = [Block::div(
            weavon_ast::Attr::new("d", Vec::new(), Vec::new()),
            vec![Block::Para(vec![Inline::Str("a<b".into())])],
        )];
        let mut context = weavon_core::Context::pure();
        let options = weavon_core::WriterOptions::default();
        let html = render_blocks(&blocks, &options, &mut context).unwrap();
        // `pandoc -f json -t html` gives these bytes and a final newline.
        assert_eq!(html, "<div id=\"d\">\n<p>a&lt;b</p>\n</div>");
    }

    #[test]
    fn empty_plain_in_list_and_definition_list_respects_max_nesting_depth() {
        use weavon_ast::{Block, Inline};
        use weavon_core::{Context, WriterOptions};

        let mut context = Context::pure();
        context.limits.max_nesting_depth = 2;
        let options = WriterOptions::default();

        let bullet = [Block::BulletList(vec![vec![Block::Plain(vec![])]])];
        let bullet_html = render_blocks(&bullet, &options, &mut context)
            .expect("empty Plain in BulletList should be skipped before depth check");
        assert_eq!(bullet_html, "<ul>\n<li></li>\n</ul>");

        let def_list = [Block::DefinitionList(vec![(
            vec![],
            vec![vec![Block::Plain(vec![])]],
        )])];
        let def_html = render_blocks(&def_list, &options, &mut context)
            .expect("empty Plain in DefinitionList should be skipped before depth check");
        assert_eq!(def_html, "<dl>\n<dt></dt>\n<dd>\n\n</dd>\n</dl>");

        // A non-empty Plain at the same depth still trips max_nesting_depth = 2.
        let non_empty = [Block::BulletList(vec![vec![Block::Plain(vec![
            Inline::Str("x".into()),
        ])]])];
        assert!(render_blocks(&non_empty, &options, &mut context).is_err());
    }

    #[test]
    fn renders_epub_footnotes_and_marks_chapter_resources() {
        use weavon_ast::{Attr, Block, Format, Inline, MathType, Target};
        use weavon_core::{Context, WriterOptions};
        let blocks = [
            Block::header(
                1,
                Attr::new("one", Vec::new(), Vec::new()),
                vec![Inline::Str("One".into())],
            ),
            Block::Para(vec![
                Inline::Note(vec![Block::Para(vec![Inline::Str("Note".into())])]),
                Inline::Math(MathType::InlineMath, "x^2".into()),
                Inline::image(
                    Attr::default(),
                    Vec::new(),
                    Target::new("https://example.test/image.png", ""),
                ),
            ]),
            Block::raw_block(Format::new("html"), "<svg></svg><script></script>".into()),
        ];
        for version in [EpubVersion::Epub2, EpubVersion::Epub3] {
            let result = write_epub_chapter(
                &blocks,
                &WriterOptions::default(),
                &mut Context::pure(),
                version,
            )
            .unwrap();
            assert!(result.has_math && result.has_svg && result.has_script);
            assert!(result.body.contains("href=\"#fn1\""));
            assert!(!result.body.contains("<sup>1</sup>"));
            match version {
                EpubVersion::Epub2 => {
                    assert!(
                        result
                            .body
                            .contains("<div id=\"one\" class=\"section level1\">")
                    );
                    assert!(result.body.contains("class=\"footnote-back\">1</a>. Note"));
                }
                EpubVersion::Epub3 => {
                    assert!(
                        result
                            .body
                            .contains("<section id=\"one\" class=\"level1\">")
                    );
                    assert!(result.body.contains("epub:type=\"noteref\""));
                    assert!(result.body.contains("<aside epub:type=\"footnote\""));
                }
            }
        }
    }

    /// Runs each recorded `#write:` unit of the conformance suite through the
    /// writer: the oracle tree of the `#read` unit is the input, and the oracle
    /// output without its final newline is the expected text.
    #[test]
    fn conformance_write_units_match_the_oracle() {
        // Run as the program does: a large stack and its nesting limit.
        std::thread::Builder::new()
            .stack_size(1 << 30)
            .spawn(check_write_units)
            .unwrap()
            .join()
            .unwrap();
    }

    fn check_write_units() {
        let dir = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../conformance/expected/html-writer"
        );
        let mut checked = 0;
        let mut failures = Vec::new();
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if name.starts_with("._") || !name.ends_with(".json") {
                continue;
            }
            let suite = name.trim_end_matches(".json");
            let text = std::fs::read_to_string(&path).unwrap();
            let json: serde_json::Value = serde_json::from_str(&text).unwrap();
            let units = json["units"].as_object().unwrap();
            for (id, unit) in units {
                let Some((case, format)) = id.split_once("#write:") else {
                    continue;
                };
                if case.starts_with("opt-") {
                    continue;
                }
                let tree = units[&format!("{case}#read")]["stdout"].as_str().unwrap();
                let doc = weavon_ast::json::from_json_with_limit(tree, 1 << 20).unwrap();
                let spec = weavon_core::FormatSpec::parse(format);
                let mut options = weavon_core::WriterOptions::default();
                options.extensions = spec.extensions().unwrap();
                let Some(Writer::Text(w)) = writer(&spec.name) else {
                    panic!("no writer for {format}");
                };
                let mut context = weavon_core::Context::pure();
                context.limits.max_nesting_depth = 16_384;
                let output = w.write(&doc, &options, &mut context).unwrap();
                let expected = unit["stdout"].as_str().unwrap();
                let expected = expected.strip_suffix('\n').unwrap_or(expected);
                checked += 1;
                if output != expected {
                    failures.push(format!("{suite}/{case}#{format}"));
                }
            }
        }
        assert!(checked > 800, "only {checked} units");
        assert!(
            failures.is_empty(),
            "{} failures: {failures:?}",
            failures.len()
        );
    }

    #[test]
    fn recognizes_html_documents_and_rejects_other_formats() {
        assert!(writer("html").is_some());
        assert!(writer("html5").is_some());
        assert!(writer("html4").is_some());
        assert!(writer("xhtml").is_none());
        assert!(writer("markdown").is_none());
    }

    #[test]
    fn figure_caption_alt_and_table_width_style_match_pandoc_314() {
        use weavon_ast::{
            Alignment, Attr, Block, Caption, ColSpec, ColWidth, Inline, Table, TableBody,
            TableFoot, TableHead, Target,
        };
        use weavon_core::{Context, WriterOptions};

        let opts = WriterOptions::default();
        // Explicit `alt` attribute on image overrides alt inlines for aria-hidden check.
        let fig = |cap_inlines: Vec<Inline>| {
            Block::figure(
                Attr::default(),
                Caption {
                    short: None,
                    long: vec![Block::Plain(cap_inlines)],
                },
                vec![Block::Plain(vec![Inline::image(
                    Attr::new("", vec![], vec![("alt".into(), "altx".into())]),
                    vec![Inline::SoftBreak],
                    Target::new("f.png", ""),
                )])],
            )
        };
        assert_eq!(
            render_blocks(&[fig(vec![Inline::SoftBreak])], &opts, &mut Context::pure()).unwrap(),
            "<figure>\n<img src=\"f.png\" alt=\"altx\" />\n<figcaption> </figcaption>\n</figure>"
        );
        assert_eq!(
            render_blocks(
                &[fig(vec![Inline::Str("altx".into())])],
                &opts,
                &mut Context::pure(),
            )
            .unwrap(),
            "<figure>\n<img src=\"f.png\" alt=\"altx\" />\n<figcaption aria-hidden=\"true\">altx</figcaption>\n</figure>"
        );

        // Computed table width style appears before user key-value attributes and does not override style.
        let mk_table = |attr: Attr| {
            Block::Table(Box::new(Table {
                attr,
                caption: Caption::default(),
                col_specs: vec![
                    ColSpec {
                        align: Alignment::AlignDefault,
                        width: ColWidth::ColWidthDefault,
                    },
                    ColSpec {
                        align: Alignment::AlignDefault,
                        width: ColWidth::ColWidth(0.15),
                    },
                ],
                head: TableHead::default(),
                bodies: vec![TableBody::default()],
                foot: TableFoot::default(),
            }))
        };
        let t1 = render_blocks(
            &[mk_table(Attr::new(
                "tid",
                vec!["c1".into()],
                vec![("data-emoji".into(), "smile".into())],
            ))],
            &opts,
            &mut Context::pure(),
        )
        .unwrap();
        assert!(
            t1.starts_with(
                "<table id=\"tid\" class=\"c1\" style=\"width:15%;\" data-emoji=\"smile\">\n"
            ),
            "{t1}"
        );
        let t2 = render_blocks(
            &[mk_table(Attr::new(
                "tid",
                vec!["c1".into()],
                vec![
                    ("style".into(), "color:red".into()),
                    ("k".into(), "v".into()),
                ],
            ))],
            &opts,
            &mut Context::pure(),
        )
        .unwrap();
        assert!(
            t2.starts_with("<table id=\"tid\" class=\"c1\" style=\"color:red\" data-k=\"v\">\n"),
            "{t2}"
        );
        assert!(shared::is_html5_attribute("width"));
        assert!(!shared::is_html5_attribute("align"));
    }
}
