//! Unit tests of the loss model, the target analysis, the Office scan and
//! the three forms of the report.

#![cfg(feature = "format-markdown")]

use weavon_ast::{Attr, Block, Cell, Format, Inline, Pandoc, Row, Table, TableBody, TableHead};
use weavon_core::{
    ByteSpan, CompatMode, Context, Diagnostic, DiagnosticFormat, FileId, LogMessage, PureHost,
    ReaderOptions, SourceMap, SourcePos, TrackChanges, default_extensions,
};

use super::office::rules::{count_elements, docx, odt, pptx};
use super::*;

fn native(files: &[&str]) -> Context {
    let mut host = PureHost::sandboxed();
    for path in files {
        host.files.insert((*path).into(), b"x".to_vec());
    }
    Context::new(Box::new(host)).with_compat(CompatMode::Native)
}

/// Reads Markdown with node spans, as `--loss-report` does.
fn read(text: &str, context: &mut Context) -> Pandoc {
    context.set_track_source_spans(true);
    context.source_map_mut().add_file("doc.md", text);
    let mut options = ReaderOptions::default();
    options.extensions = default_extensions("markdown");
    weavon_markdown::read_markdown(text, "doc.md", &options, context).unwrap()
}

fn audit(text: &str, target: &str) -> Vec<LossEvent> {
    let mut context = native(&["here.png"]);
    let doc = read(text, &mut context);
    let options = AuditOptions {
        target: target.to_owned(),
        citations_processed: false,
        media_dirs: vec![".".to_owned()],
    };
    analyze_document(&doc, &options, &mut context)
}

fn codes(events: &[LossEvent]) -> Vec<&str> {
    events.iter().map(|event| event.code.as_str()).collect()
}

/// Returns `(start_line, start_col, end_line, end_col, exact)`.
fn range(event: &LossEvent) -> (u32, u32, u32, u32, bool) {
    let location = event.location.as_ref().expect("a location");
    (
        location.start_line,
        location.start_col,
        location.end_line,
        location.end_col,
        location.exact,
    )
}

fn event(severity: LossSeverity) -> LossEvent {
    LossEvent::new(
        "x",
        severity,
        LossCategory::Other,
        LossOrigin::Target,
        "a loss",
    )
}

#[test]
fn a_raw_latex_block_is_dropped_by_html_with_its_exact_range() {
    let text = "Intro.\n\n```{=latex}\n\\newpage\n```\n\nEnd.\n";
    let events = audit(text, "html");
    assert_eq!(codes(&events), ["raw-block-dropped"]);
    let event = &events[0];
    assert_eq!(event.severity, LossSeverity::Dropped);
    assert_eq!(event.category, LossCategory::RawContent);
    assert_eq!(event.subject.as_deref(), Some("latex"));
    assert_eq!(
        event.node_path.as_ref().map(ToString::to_string).as_deref(),
        Some("/1")
    );
    assert_eq!(event.node_kind, Some(NodeKind::RawBlock));
    assert_eq!(range(event), (3, 1, 5, 4, true));
    // LaTeX keeps raw LaTeX, and JSON keeps everything.
    assert!(audit(text, "latex").is_empty());
    assert!(audit(text, "pdf").is_empty());
    assert!(audit(text, "json").is_empty());
}

#[test]
fn a_math_fallback_is_a_math_loss_and_a_math_alphabet_fallback_is_not() {
    let category =
        |code| fold_diagnostic(&Diagnostic::warning(code, "x"), &SourceMap::default()).category;
    assert_eq!(category("W_PDF_MATH_FALLBACK"), LossCategory::Math);
    assert_ne!(category("W_PDF_MATH_ALPHABET_FALLBACK"), LossCategory::Math);
}

#[test]
fn a_diagnostic_about_a_math_node_gives_the_node_and_its_full_tex() {
    let short = r"\xlongequal{abc}";
    let long = format!(r"\xlongequal{{{}}}", "c".repeat(230));
    let math = |tex: &str| Inline::Math(weavon_ast::MathType::InlineMath, tex.into());
    let doc = Pandoc {
        meta: Default::default(),
        blocks: vec![Block::Para(vec![math(short), Inline::Space, math(&long)])],
    };
    let mut context = native(&[]);
    for index in [0, 2] {
        context.emit_node_diagnostic(
            Diagnostic::warning("W_PDF_MATH_FALLBACK", "x"),
            NodePath::from_indices([0, index]),
        );
    }
    context.emit_diagnostic(Diagnostic::warning("W_PDF_GLYPH_MISSING", "x"));
    let facts = |events: Vec<LossEvent>| -> Vec<_> {
        events
            .into_iter()
            .map(|event| {
                let path = event.node_path.map(|path| path.indices().to_vec());
                (
                    event.category,
                    event.subject,
                    path,
                    event.node_kind,
                    event.location,
                )
            })
            .collect()
    };
    assert_eq!(
        facts(fold_context_messages(&context, Some(&doc))),
        [
            (
                LossCategory::Math,
                Some(short.to_owned()),
                Some(vec![0, 0]),
                Some(NodeKind::Math),
                None
            ),
            (
                LossCategory::Math,
                Some(long.clone()),
                Some(vec![0, 2]),
                Some(NodeKind::Math),
                None
            ),
            (LossCategory::Font, None, None, None, None),
        ]
    );
    // Without the document, the event has the path and nothing that the
    // path would give.
    assert_eq!(
        facts(fold_context_messages(&context, None))[1],
        (LossCategory::Math, None, Some(vec![0, 2]), None, None)
    );
}

#[test]
fn raw_html_is_dropped_by_latex_and_plain_but_kept_by_gfm() {
    let text = "A <b>bold</b> word.\n";
    let latex = audit(text, "latex");
    assert_eq!(codes(&latex), ["raw-inline-dropped", "raw-inline-dropped"]);
    assert_eq!(range(&latex[0]), (1, 3, 1, 6, true));
    assert_eq!(range(&latex[1]), (1, 10, 1, 14, true));
    assert_eq!(audit(text, "plain").len(), 2);
    assert_eq!(audit(text, "typst").len(), 2);
    assert!(audit(text, "gfm").is_empty());
    assert!(audit(text, "html5").is_empty());
}

#[test]
fn spans_and_divs_lose_their_attributes_in_plain() {
    let text = "A [word]{#w .key lang=en} here.\n\n::: box\nInside.\n:::\n";
    let events = audit(text, "plain");
    assert_eq!(
        codes(&events),
        ["attributes-flattened", "attributes-flattened"]
    );
    assert_eq!(events[0].severity, LossSeverity::Flattened);
    assert_eq!(events[0].subject.as_deref(), Some("#w .key lang="));
    assert_eq!(range(&events[0]), (1, 3, 1, 26, true));
    assert_eq!(range(&events[1]), (3, 1, 5, 4, true));
    assert!(audit(text, "html").is_empty());
}

#[test]
fn docx_keeps_only_the_custom_style_attribute() {
    let kept = "A [word]{custom-style=\"Emphatic\"} here.\n";
    assert!(audit(kept, "docx").is_empty());
    let lost = "A [word]{.key custom-style=\"Emphatic\"} here.\n";
    let events = audit(lost, "docx");
    assert_eq!(codes(&events), ["attributes-flattened"]);
    assert_eq!(events[0].subject.as_deref(), Some(".key"));
}

#[test]
fn math_notes_citations_images_and_styles_in_plain() {
    let text = "Math $x^2$, ~~old~~, H~2~O, [@doe], a note.[^n]\n\n[^n]: Note.\n";
    let events = audit(text, "plain");
    assert_eq!(
        codes(&events),
        [
            "math-degraded",
            "formatting-flattened",
            "formatting-flattened",
            "citation-flattened",
            "note-flattened",
        ]
    );
    assert_eq!(range(&events[0]), (1, 6, 1, 11, true));
    assert_eq!(events[0].severity, LossSeverity::Degraded);
    assert_eq!(events[1].subject.as_deref(), Some("strikeout"));
    assert_eq!(events[2].subject.as_deref(), Some("subscript"));
    assert_eq!(events[3].subject.as_deref(), Some("@doe"));
    // Markdown keeps each of them.
    assert!(audit(text, "markdown").is_empty());
}

#[test]
fn a_processed_citation_is_not_a_loss() {
    let mut context = native(&[]);
    let doc = read("See [@doe].\n", &mut context);
    let options = AuditOptions {
        target: "html".to_owned(),
        citations_processed: true,
        media_dirs: Vec::new(),
    };
    assert!(analyze_document(&doc, &options, &mut context).is_empty());
}

#[test]
fn a_missing_image_is_reported_once_with_the_range_of_its_figure() {
    let text = "Text.\n\n![A chart](gone.png)\n\n![Here](here.png)\n";
    let events = audit(text, "html");
    assert_eq!(codes(&events), ["media-missing"]);
    assert_eq!(events[0].subject.as_deref(), Some("gone.png"));
    assert_eq!(events[0].origin, LossOrigin::Reader);
    // The implicit figure wraps the image, so the range is the figure.
    let (line, col, _, _, exact) = range(&events[0]);
    assert_eq!((line, col, exact), (3, 1, false));
    // Plain also drops each image.
    let plain = audit(text, "plain");
    assert!(codes(&plain).contains(&"image-dropped"));
    assert!(codes(&plain).contains(&"figure-flattened"));
}

#[test]
fn an_image_in_the_media_bag_is_not_missing() {
    let mut context = native(&[]);
    let doc = read("![A chart](media/image1.png)\n", &mut context);
    let options = AuditOptions {
        target: "html".to_owned(),
        citations_processed: false,
        media_dirs: vec![".".to_owned()],
    };
    let missing = analyze_document(&doc, &options, &mut context);
    assert_eq!(codes(&missing), ["media-missing"]);
    context.media.insert(
        "media/image1.png",
        weavon_core::MediaItem {
            mime_type: "image/png".into(),
            contents: b"x".to_vec(),
        },
    );
    assert!(analyze_document(&doc, &options, &mut context).is_empty());
}

#[test]
fn each_pdf_engine_has_the_profile_of_its_writer() {
    let text = "```{=html}\n<hr>\n```\n\n```{=latex}\n\\newpage\n```\n\n[@doe]\n";
    let subjects = |target: &str| -> Vec<String> {
        audit(text, target)
            .iter()
            .map(|event| {
                format!(
                    "{}:{}",
                    event.code,
                    event.subject.clone().unwrap_or_default()
                )
            })
            .collect()
    };
    // `pdf` alone is the LaTeX writer.
    assert_eq!(subjects("pdf"), ["raw-block-dropped:html"]);
    assert_eq!(subjects("latex"), ["raw-block-dropped:html"]);
    assert_eq!(
        subjects("html"),
        ["raw-block-dropped:latex", "citation-flattened:@doe"]
    );
    assert_eq!(
        subjects("embedded"),
        ["raw-block-dropped:html", "citation-flattened:@doe"]
    );
}

#[test]
fn the_embedded_engine_keeps_the_metadata_settings_that_it_reads() {
    let text = "---\npdf-css: a.css\nmainfont: Noto Serif\npdf-notes: endnotes\nnotes: endnote\n\
                endnotes: true\ncustom_key: x\n---\n\nText\n";
    let dropped = |target: &str| -> Vec<String> {
        audit(text, target)
            .iter()
            .filter(|event| event.code == "metadata-dropped")
            .map(|event| event.subject.clone().unwrap_or_default())
            .collect()
    };
    assert_eq!(dropped("embedded"), ["custom_key"]);
    assert_eq!(
        dropped("context"),
        [
            "custom_key",
            "endnotes",
            "mainfont",
            "notes",
            "pdf-css",
            "pdf-notes"
        ]
    );
}

#[test]
fn sarif_file_uris_keep_a_backslash_of_a_unix_file_name() {
    let uri = super::render::file_uri("dir/a\\b c.md");
    if cfg!(windows) {
        assert_eq!(uri, "dir/a/b%20c.md");
    } else {
        assert_eq!(uri, "dir/a%5Cb%20c.md");
    }
}

#[test]
fn a_complex_table_degrades_in_gfm_but_not_in_html() {
    let cell = |span: i64, blocks: Vec<Block>| Cell {
        attr: Attr::default(),
        align: weavon_ast::Alignment::AlignDefault,
        row_span: 1,
        col_span: span,
        content: blocks,
    };
    let plain = |text: &str| Block::Plain(vec![Inline::Str(text.into())]);
    let table = Table {
        head: TableHead {
            attr: Attr::default(),
            rows: vec![
                Row {
                    attr: Attr::default(),
                    cells: vec![cell(2, vec![plain("a")])],
                },
                Row {
                    attr: Attr::default(),
                    cells: vec![cell(1, vec![plain("b")]), cell(1, vec![plain("c")])],
                },
            ],
        },
        bodies: vec![TableBody {
            body: vec![Row {
                attr: Attr::default(),
                cells: vec![
                    cell(1, vec![plain("1"), plain("2")]),
                    cell(1, vec![plain("3")]),
                ],
            }],
            ..TableBody::default()
        }],
        ..Table::default()
    };
    let doc = Pandoc {
        blocks: vec![Block::Table(Box::new(table))],
        ..Pandoc::default()
    };
    let mut context = native(&[]);
    let options = |target: &str| AuditOptions {
        target: target.to_owned(),
        ..AuditOptions::default()
    };
    let events = analyze_document(&doc, &options("gfm"), &mut context);
    assert_eq!(codes(&events), ["table-degraded"]);
    assert!(events[0].message.contains("1 merged cell(s)"));
    assert!(events[0].message.contains("2 head rows"));
    assert!(events[0].message.contains("1 cell(s) with block content"));
    // A document with no reader spans gives no location.
    assert_eq!(events[0].location, None);
    assert!(analyze_document(&doc, &options("html"), &mut context).is_empty());
}

#[test]
fn a_raw_node_without_a_span_is_found_by_a_text_search() {
    let text = "Before.\n\n\\clearpage\n";
    let mut context = native(&[]);
    context.source_map_mut().add_file("in.html", text);
    let doc = Pandoc {
        blocks: vec![Block::RawBlock(Box::new((
            Format::new("latex"),
            "\\clearpage".into(),
        )))],
        ..Pandoc::default()
    };
    let options = AuditOptions {
        target: "html".to_owned(),
        ..AuditOptions::default()
    };
    let events = analyze_document(&doc, &options, &mut context);
    assert_eq!(range(&events[0]), (3, 1, 3, 11, false));
}

#[test]
fn a_clean_document_is_lossless() {
    let events = audit(
        "# Title\n\nSome *text* and a [link](https://x.test).\n",
        "html",
    );
    let report = LossReport::new("markdown", "html", events);
    let summary = report.summary();
    assert_eq!(summary.events, 0);
    assert_eq!(summary.fidelity_score, 100);
    assert_eq!(summary.status, "lossless");
    assert!(!FailOn::Any.fails(&report));
}

#[test]
fn the_summary_counts_each_severity_and_category() {
    let report = LossReport::new(
        "markdown",
        "plain",
        vec![
            event(LossSeverity::Dropped),
            event(LossSeverity::Degraded),
            event(LossSeverity::Flattened),
            event(LossSeverity::Flattened),
        ],
    );
    let summary = report.summary();
    assert_eq!(
        (summary.dropped, summary.degraded, summary.flattened),
        (1, 1, 2)
    );
    assert_eq!(summary.categories.get(&LossCategory::Other), Some(&4));
    assert_eq!(summary.fidelity_score, 100 - 10 - 4 - 2);
    assert_eq!(summary.status, "dropped");
    let many = LossReport::new("a", "b", vec![event(LossSeverity::Dropped); 20]);
    assert_eq!(many.summary().fidelity_score, 0);
}

#[test]
fn fail_on_thresholds() {
    let report = |severity| LossReport::new("a", "b", vec![event(severity)]);
    let flattened = report(LossSeverity::Flattened);
    let degraded = report(LossSeverity::Degraded);
    let dropped = report(LossSeverity::Dropped);
    let fails = |fail_on: &str, report: &LossReport| FailOn::parse(fail_on).unwrap().fails(report);
    assert!(!fails("dropped", &degraded));
    assert!(fails("dropped", &dropped));
    assert!(!fails("degraded", &flattened));
    assert!(fails("degraded", &degraded));
    assert!(fails("degraded", &dropped));
    assert!(fails("any", &flattened));
    assert!(!fails("never", &dropped));
    assert_eq!(FailOn::parse("warning"), None);
}

#[test]
fn messages_and_diagnostics_fold_into_events() {
    let mut sources = SourceMap::new();
    let file = sources.add_file("doc.md", "one\ntwo glyph\n");
    let log = [
        LogMessage::CouldNotFetchResource("gone.png".into(), "missing".into()),
        LogMessage::SkippedContent("\\foo".into(), SourcePos::new("doc.tex", 3, 7)),
        LogMessage::CouldNotConvertTexMath("\\x".into(), "bad".into()),
        LogMessage::BlockNotRendered("raw".into()),
        LogMessage::Fetching("https://x.test".into()),
    ];
    let diagnostics = [
        Diagnostic::warning("W_PDF_GLYPH_MISSING", "no glyph")
            .with_span(ByteSpan::new(file, 8, 13)),
        Diagnostic::warning("W_PDF_RAW_LATEX", "raw LaTeX"),
        Diagnostic::info("I_NOTE", "a fact"),
    ];
    let events = fold_conversion_messages(&log, &diagnostics, &sources);
    assert_eq!(
        codes(&events),
        [
            "resource-not-fetched",
            "skipped-content",
            "tex-math-not-converted",
            "W_PDF_GLYPH_MISSING",
            "W_PDF_RAW_LATEX",
        ]
    );
    assert_eq!(range(&events[1]), (3, 7, 3, 7, false));
    assert_eq!(events[3].category, LossCategory::Font);
    assert_eq!(events[3].severity, LossSeverity::Degraded);
    assert_eq!(range(&events[3]), (2, 5, 2, 10, true));
    assert_eq!(events[4].category, LossCategory::RawContent);
    assert_eq!(events[4].severity, LossSeverity::Dropped);
}

#[test]
fn a_writer_event_of_a_missing_image_goes_when_the_reader_reports_it() {
    let reader = LossEvent::new(
        "media-missing",
        LossSeverity::Dropped,
        LossCategory::Media,
        LossOrigin::Reader,
        "missing",
    )
    .with_subject("gone.png");
    let writer = |url: &str| {
        LossEvent::new(
            "resource-not-fetched",
            LossSeverity::Dropped,
            LossCategory::Media,
            LossOrigin::Writer,
            "not fetched",
        )
        .with_subject(url)
    };
    let report = LossReport::new(
        "a",
        "b",
        vec![reader, writer("gone.png"), writer("other.png")],
    );
    assert_eq!(
        codes(&report.events),
        ["media-missing", "resource-not-fetched"]
    );
    assert_eq!(report.events[1].subject.as_deref(), Some("other.png"));
}

/// Regression: one dropped raw HTML block gave a tree event and a writer
/// event, so the audit counted two drops.
#[test]
fn a_writer_raw_event_pairs_with_one_tree_event() {
    let raw = |code: &str, origin, subject: Option<&str>| {
        let event = LossEvent::new(
            code,
            LossSeverity::Dropped,
            LossCategory::RawContent,
            origin,
            "raw",
        );
        match subject {
            Some(subject) => event.with_subject(subject),
            None => event,
        }
    };
    let report = LossReport::new(
        "markdown",
        "pdf",
        vec![
            raw("raw-block-dropped", LossOrigin::Target, Some("html")),
            raw("W_PDF_RAW_TEX_IGNORED", LossOrigin::Writer, None),
            raw("W_PDF_RAW_HTML_IGNORED", LossOrigin::Writer, None),
        ],
    );
    assert_eq!(
        codes(&report.events),
        ["raw-block-dropped", "W_PDF_RAW_TEX_IGNORED"]
    );
    assert_eq!(report.summary().dropped, 2);
}

#[test]
fn a_degraded_tree_event_pairs_only_with_a_writer_event_of_its_format() {
    let raw = |code: &str, severity, origin, subject: &str| {
        LossEvent::new(code, severity, LossCategory::RawContent, origin, "raw")
            .with_subject(subject)
    };
    let report = LossReport::new(
        "markdown",
        "pdf",
        vec![
            raw(
                "raw-block-degraded",
                LossSeverity::Degraded,
                LossOrigin::Target,
                "html",
            ),
            raw(
                "raw-block-dropped",
                LossSeverity::Dropped,
                LossOrigin::Target,
                "rtf",
            ),
            raw(
                "W_PDF_RAW_HTML_IGNORED",
                LossSeverity::Dropped,
                LossOrigin::Writer,
                "",
            ),
        ],
    );
    assert_eq!(
        codes(&report.events),
        ["raw-block-degraded", "raw-block-dropped"]
    );
    let report = LossReport::new(
        "markdown",
        "pdf",
        vec![
            raw(
                "raw-block-dropped",
                LossSeverity::Dropped,
                LossOrigin::Target,
                "html",
            ),
            raw(
                "W_PDF_RAW_TEX_IGNORED",
                LossSeverity::Dropped,
                LossOrigin::Writer,
                "",
            ),
        ],
    );
    assert_eq!(
        report.events.len(),
        2,
        "html never pairs with a TeX warning"
    );
}

/// Returns `code:subject` of each event of `text` for the `embedded` target.
#[cfg(feature = "reader-pdf")]
fn embedded_events(text: &str, context: &mut Context) -> Vec<String> {
    let doc = read(text, context);
    let options = AuditOptions {
        target: "embedded".to_owned(),
        citations_processed: false,
        media_dirs: vec![".".to_owned()],
    };
    analyze_document(&doc, &options, context)
        .iter()
        .map(|event| {
            format!(
                "{}:{}",
                event.code,
                event.subject.clone().unwrap_or_default()
            )
        })
        .collect()
}

#[cfg(feature = "reader-pdf")]
#[test]
fn the_embedded_engine_hides_no_loss_of_common_raw_html() {
    let supported = "<div class=\"wrap\">\n<figure id=\"a\"><img src=\"here.png\" alt=\"one\" \
                     width=\"24\"><figcaption>Cap **strong**</figcaption></figure>\n</div>\n\n\
                     Go <a href=\"#a\">here *now*</a> <img src=\"here.png\" alt=\"two\">\n\n\
                     <table><thead><tr><th>H</th></tr></thead><tbody><tr><td>x **y**</td></tr>\
                     </tbody></table>\n";
    assert!(embedded_events(supported, &mut native(&["here.png"])).is_empty());

    let mut compat = native(&["here.png"]);
    compat.set_compat_mode(CompatMode::Pandoc3_14);
    let raw = embedded_events(supported, &mut compat);
    assert_eq!(raw.len(), 22, "{raw:?}");
    assert!(raw.iter().all(|event| event.starts_with("raw-")), "{raw:?}");

    let mixed = "```{=html}\n<div><abbr>x</abbr> <img src=\"gone.png\" alt=\"g\"> \
                 <a href=\"javascript:run()\">y</a></div>\n```\n\n\
                 ```{=html}\n<section>z</section>\n```\n";
    assert_eq!(
        embedded_events(mixed, &mut native(&[])),
        [
            "media-missing:gone.png",
            "link-destination-dropped:javascript:run()",
            "raw-block-degraded:html",
            "raw-block-dropped:html",
        ]
    );
}

#[test]
fn element_counts_need_a_tag_boundary() {
    let xml = "<w:ins w:id=\"1\"/><w:instrText>x</w:instrText><w:ins>";
    assert_eq!(count_elements(xml, &ok).unwrap().get("w:ins"), 2);
}

/// A deadline check that always passes.
fn ok() -> weavon_core::Result<()> {
    Ok(())
}

#[test]
fn the_tag_scan_skips_comments_cdata_and_fallbacks() {
    // A large comment full of start tags gives no count and no style.
    let noise = "<w:pStyle w:val=\"Fancy\"/><w:ins>".repeat(200_000);
    let document = format!(
        "<w:body><!-- {noise} --><![CDATA[<w:del/>]]><?pi <w:ins/> ?>\
         <w:p a=\"x>y\"><w:pPr><w:pStyle w:val='Plain'/></w:pPr></w:p></w:body>"
    );
    let counts = count_elements(&document, &ok).unwrap();
    assert_eq!(counts.get("w:ins"), 0);
    assert_eq!(counts.get("w:del"), 0);
    assert_eq!(counts.get("w:pStyle"), 1);
    assert_eq!(counts.get("w:p"), 1);
    let styles = "<w:styles><w:style w:customStyle=\"1\" w:styleId=\"Fancy\"/><w:style w:customStyle='1' w:styleId='Plain'/></w:styles>";
    let mut part = |name: &str| match name {
        "word/document.xml" => Some(document.clone()),
        "word/styles.xml" => Some(styles.to_owned()),
        _ => None,
    };
    let events = docx(&mut part, &ReaderOptions::default(), &ok).unwrap();
    assert_eq!(codes(&events), ["office-custom-style-flattened"]);
    assert_eq!(events[0].count, 1);
    assert!(events[0].message.contains("Plain"));
    assert!(!events[0].message.contains("Fancy"));

    // One text box: the DrawingML box with its content, and its VML
    // fallback with a second copy of the content.
    let boxed = "<w:body><mc:AlternateContent><mc:Choice><wps:wsp><wps:txbx><w:txbxContent><w:p/></w:txbxContent></wps:txbx></wps:wsp></mc:Choice>\
        <mc:Fallback><v:rect><v:textbox><w:txbxContent><w:p/></w:txbxContent></v:textbox></v:rect></mc:Fallback></mc:AlternateContent></w:body>";
    let mut part = |name: &str| (name == "word/document.xml").then(|| boxed.to_owned());
    let events = docx(&mut part, &ReaderOptions::default(), &ok).unwrap();
    assert_eq!(codes(&events), ["office-text-box-flattened"]);
    assert_eq!(events[0].count, 1);
}

#[test]
fn the_tag_scan_stops_at_the_deadline() {
    let xml = "<a/>".repeat(10_000);
    let late = || Err(weavon_core::Error::App("late".into()));
    assert!(count_elements(&xml, &late).is_err());
}

#[test]
fn docx_comments_changes_text_boxes_and_custom_styles() {
    let document = "<w:body><w:p><w:pPr><w:pStyle w:val=\"Fancy\"/></w:pPr><w:ins w:id=\"1\"><w:r/></w:ins><w:del w:id=\"2\"/></w:p>\
        <w:txbxContent><w:p/></w:txbxContent><dgm:relIds r:dm=\"x\"/></w:body>";
    let comments = "<w:comments><w:comment w:id=\"0\"/><w:comment w:id=\"1\"/></w:comments>";
    let styles = "<w:styles><w:style w:type=\"paragraph\" w:customStyle=\"1\" w:styleId=\"Fancy\"/><w:style w:styleId=\"Normal\"/></w:styles>";
    let mut part = |name: &str| match name {
        "word/document.xml" => Some(document.to_owned()),
        "word/comments.xml" => Some(comments.to_owned()),
        "word/styles.xml" => Some(styles.to_owned()),
        _ => None,
    };
    let mut options = ReaderOptions::default();
    options.track_changes = TrackChanges::AcceptChanges;
    let events = docx(&mut part, &options, &ok).unwrap();
    assert_eq!(
        codes(&events),
        [
            "office-text-box-flattened",
            "office-smartart-dropped",
            "office-tracked-change-dropped",
            "office-comment-dropped",
            "office-custom-style-flattened",
        ]
    );
    let counts: Vec<u32> = events.iter().map(|event| event.count).collect();
    assert_eq!(counts, [1, 1, 2, 2, 1]);
    assert!(events[2].message.contains("the new text"));
    assert!(events[4].message.contains("Fancy"));
    // With --track-changes=all the changes and comments stay.
    options.track_changes = TrackChanges::AllChanges;
    assert_eq!(docx(&mut part, &options, &ok).unwrap().len(), 3);
    options.track_changes = TrackChanges::RejectChanges;
    let rejected = docx(&mut part, &options, &ok).unwrap();
    assert!(rejected[2].message.contains("the old text"));
}

#[test]
fn odt_annotations_and_shapes() {
    let content =
        "<office:text><office:annotation/><draw:custom-shape/><text:changed-region/></office:text>";
    let mut part = |name: &str| (name == "content.xml").then(|| content.to_owned());
    let events = odt(&mut part, &ok).unwrap();
    assert_eq!(
        codes(&events),
        [
            "office-shape-dropped",
            "office-comment-dropped",
            "office-tracked-change-dropped",
        ]
    );
}

#[test]
fn pptx_slide_charts_shapes_and_comments() {
    let slide =
        "<p:sld><p:graphicFrame><c:chart r:id=\"rId2\"/></p:graphicFrame><p:cxnSp/></p:sld>";
    let comments = "<p:cmLst><p:cm authorId=\"0\"/><p:cm authorId=\"1\"/></p:cmLst>";
    let names: Vec<String> = [
        "ppt/slides/slide1.xml",
        "ppt/slideLayouts/slideLayout1.xml",
        "ppt/comments/comment1.xml",
        "ppt/slides/slide2.xml",
    ]
    .map(str::to_owned)
    .into();
    let mut part = |name: &str| match name {
        "ppt/slides/slide1.xml" | "ppt/slideLayouts/slideLayout1.xml" => Some(slide.to_owned()),
        "ppt/comments/comment1.xml" => Some(comments.to_owned()),
        _ => None,
    };
    let events = pptx(&mut part, &names, &ok).unwrap();
    assert_eq!(
        codes(&events),
        [
            "office-chart-dropped",
            "office-shape-dropped",
            "office-comment-dropped",
        ]
    );
    let counts: Vec<u32> = events.iter().map(|event| event.count).collect();
    assert_eq!(counts, [1, 1, 2]);
}

#[test]
fn bytes_that_are_not_a_package_give_no_event() {
    let context = native(&[]);
    let events =
        scan_office_package(b"not a zip", "docx", &ReaderOptions::default(), &context).unwrap();
    assert!(events.is_empty());
}

fn sample_report() -> LossReport {
    let text = "A <b>x</b> and $y$.\n";
    LossReport::new("markdown", "plain", audit(text, "plain"))
}

#[test]
fn the_json_form_has_the_documented_keys() {
    let json: serde_json::Value =
        serde_json::from_str(&sample_report().render(DiagnosticFormat::Json, false, "1.0.0"))
            .unwrap();
    assert_eq!(json["version"], 1);
    assert_eq!(json["source_format"], "markdown");
    assert_eq!(json["target_format"], "plain");
    assert_eq!(json["summary"]["events"], 3);
    assert_eq!(json["summary"]["dropped"], 2);
    assert_eq!(json["summary"]["degraded"], 1);
    assert_eq!(json["summary"]["categories"]["raw-content"], 2);
    assert_eq!(json["summary"]["fidelity_score"], 76);
    assert_eq!(json["summary"]["status"], "dropped");
    let first = &json["events"][0];
    assert_eq!(first["code"], "raw-inline-dropped");
    assert_eq!(first["origin"], "target");
    assert_eq!(first["node_path"], "/0/2");
    assert_eq!(first["node_kind"], "RawInline");
    assert_eq!(first["location"]["file"], "doc.md");
    assert_eq!(first["location"]["start_col"], 3);
    assert_eq!(first["location"]["precision"], "exact");
    assert_eq!(first["count"], 1);
}

#[test]
fn the_json_and_sarif_forms_escape_each_control_character() {
    let message = "a\u{1b}b\u{7f}c\u{85}d\u{9f}";
    let mut report = sample_report();
    report.events[0].message = message.to_owned();
    for format in [DiagnosticFormat::Json, DiagnosticFormat::Sarif] {
        let text = report.render(format, false, "1.0.0");
        assert!(
            !text.chars().any(|c| c.is_control() && c != '\n'),
            "{format:?}"
        );
        for escape in ["\\u001b", "\\u007f", "\\u0085", "\\u009f"] {
            assert!(text.contains(escape), "{format:?} {escape}");
        }
        let json: serde_json::Value = serde_json::from_str(&text).unwrap();
        let found = match format {
            DiagnosticFormat::Json => &json["events"][0]["message"],
            _ => &json["runs"][0]["results"][0]["message"]["text"],
        };
        assert_eq!(found, message, "{format:?}");
    }
}

#[test]
fn the_sarif_form_is_sarif_2_1_0() {
    let json: serde_json::Value =
        serde_json::from_str(&sample_report().render(DiagnosticFormat::Sarif, false, "1.0.0"))
            .unwrap();
    assert_eq!(json["version"], "2.1.0");
    assert_eq!(json["$schema"], weavon_core::diagnostics::SARIF_SCHEMA);
    let run = &json["runs"][0];
    assert_eq!(run["tool"]["driver"]["name"], "weavon");
    assert_eq!(run["tool"]["driver"]["version"], "1.0.0");
    assert_eq!(run["properties"]["targetFormat"], "plain");
    let result = &run["results"][0];
    assert_eq!(result["ruleId"], "raw-inline-dropped");
    assert_eq!(result["level"], "error");
    assert_eq!(result["properties"]["lossSeverity"], "dropped");
    let region = &result["locations"][0]["physicalLocation"]["region"];
    assert_eq!(region["startLine"], 1);
    assert_eq!(region["startColumn"], 3);
    let math = &run["results"][2];
    assert_eq!(math["level"], "warning");
}

#[test]
fn the_text_form_has_one_line_per_event_and_a_summary() {
    let text = sample_report().render(DiagnosticFormat::Human, false, "1.0.0");
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines[0].starts_with("doc.md:1:3: dropped[raw-inline-dropped]: "));
    assert!(lines[2].starts_with("doc.md:1:16: degraded[math-degraded]: "));
    assert!(
        text.contains(
            "Loss report markdown -> plain: 3 event(s): 2 dropped, 1 degraded, 0 flattened"
        )
    );
    assert!(text.contains("Fidelity: 76/100 (dropped)"));
    assert!(!text.contains('\u{1b}'));
    let colored = sample_report().render(DiagnosticFormat::Human, true, "1.0.0");
    assert!(colored.contains('\u{1b}'));
}

#[test]
fn file_ids_beyond_the_first_file_keep_their_names() {
    // A diagnostic of a second input file keeps the name of that file.
    let mut sources = SourceMap::new();
    sources.add_file("a.md", "a\n");
    let second = sources.add_file("b.md", "bb\n");
    let diagnostic =
        Diagnostic::warning("W_PDF_IMAGE", "image").with_span(ByteSpan::new(second, 0, 2));
    let events = fold_conversion_messages(&[], &[diagnostic], &sources);
    assert_eq!(
        events[0].location.as_ref().map(|l| l.file.as_str()),
        Some("b.md")
    );
    assert_eq!(events[0].category, LossCategory::Media);
    assert_ne!(second, FileId(0));
}

#[test]
fn plain_reports_links_metadata_emphasis_code_deflist_and_table_captions() {
    let md = "\
---
title: Quarterly Review
custom_key: internal
---

See [site](https://example.com) with *emph*, **strong**, and `code`.

Release item
:   Verification summary note

| Quarter | Status |
|---------|--------|
| Q4 | Ready |

: Summary schedule
";
    let events = audit(md, "plain");
    let found = codes(&events);
    assert!(found.contains(&"metadata-dropped"), "{found:?}");
    assert!(found.contains(&"link-destination-dropped"), "{found:?}");
    assert!(found.contains(&"formatting-flattened"), "{found:?}");
    assert!(found.contains(&"definition-list-degraded"), "{found:?}");
    assert!(found.contains(&"table-degraded"), "{found:?}");
    let report = LossReport::new("markdown", "plain", events);
    assert_ne!(report.summary().status, "lossless");
    assert!(report.summary().fidelity_score < 100);

    let html_events = audit(md, "html");
    assert!(
        html_events
            .iter()
            .any(|e| e.code == "metadata-dropped" && e.subject.as_deref() == Some("custom_key")),
        "{html_events:?}"
    );
}

#[test]
fn display_math_in_plain_is_not_double_counted_and_missing_html_image_is_not_dropped() {
    let target_math = LossEvent::new(
        "math-degraded",
        LossSeverity::Degraded,
        LossCategory::Math,
        LossOrigin::Target,
        "math",
    )
    .with_subject("\\frac{1}{2}");
    let writer_math = LossEvent::new(
        "tex-math-not-converted",
        LossSeverity::Degraded,
        LossCategory::Math,
        LossOrigin::Writer,
        "math",
    )
    .with_subject("\\frac{1}{2}");
    let report = LossReport::new("markdown", "plain", vec![target_math, writer_math]);
    assert_eq!(codes(&report.events), ["math-degraded"]);

    let html_events = audit("![Alt](missing.png)\n", "html");
    assert_eq!(codes(&html_events), ["media-missing"]);
    assert_eq!(html_events[0].severity, LossSeverity::Degraded);
    let human = LossReport::new("markdown", "html", html_events).render(
        DiagnosticFormat::Human,
        false,
        "0.3.0",
    );
    assert!(
        !human.contains("~:"),
        "must not contain stray tilde: {human}"
    );
    assert!(
        human.contains("doc.md:1:1: degraded[media-missing]:"),
        "{human}"
    );
}

#[test]
fn mediawiki_keeps_table_captions_and_gfm_respects_definition_lists_extension() {
    let table_md = "\
| Quarter | Status |
|---------|--------|
| Q4 | Ready |

: Summary schedule
";
    let mw_events = audit(table_md, "mediawiki");
    assert!(
        !codes(&mw_events).contains(&"table-degraded"),
        "MediaWiki preserves table captions via |+: {mw_events:?}"
    );
    let gfm_table = audit(table_md, "gfm");
    assert!(
        codes(&gfm_table).contains(&"table-degraded"),
        "GFM drops table captions: {gfm_table:?}"
    );

    let deflist_md = "Term\n:   Definition\n";
    assert!(
        codes(&audit(deflist_md, "gfm")).contains(&"definition-list-degraded"),
        "plain gfm should flag definition lists"
    );
    assert!(
        !codes(&audit(deflist_md, "gfm+definition_lists")).contains(&"definition-list-degraded"),
        "gfm+definition_lists preserves definition lists"
    );
    assert!(
        codes(&audit(deflist_md, "markdown-definition_lists"))
            .contains(&"definition-list-degraded"),
        "markdown-definition_lists degrades definition lists"
    );
}
