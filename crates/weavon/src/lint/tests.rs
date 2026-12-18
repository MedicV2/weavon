#![cfg(feature = "format-markdown")]

use weavon_ast::{Cell, Row, Table, TableBody};
use weavon_core::{CompatMode, PureHost, ReaderOptions, default_extensions, render_sarif};

use super::*;

fn read(text: &str, context: &mut Context) -> Pandoc {
    let mut options = ReaderOptions::default();
    options.extensions = default_extensions("markdown");
    weavon_markdown::read_markdown(text, "doc.md", &options, context).unwrap()
}

fn native(files: &[&str]) -> Context {
    let mut host = PureHost::sandboxed();
    for path in files {
        host.files.insert((*path).into(), b"x".to_vec());
    }
    Context::new(Box::new(host)).with_compat(CompatMode::Native)
}

fn lint(text: &str, options: &LintOptions) -> (Vec<Diagnostic>, Context) {
    let mut context = native(&["docs/exists.png", "docs/page.md"]);
    let doc = read(text, &mut context);
    let diagnostics = lint_document(&doc, Some(text), options, &mut context);
    (diagnostics, context)
}

fn codes(diagnostics: &[Diagnostic]) -> Vec<&str> {
    diagnostics.iter().map(|d| d.code.as_str()).collect()
}

/// Returns the source text under the primary span of a diagnostic.
fn spanned<'a>(diagnostic: &Diagnostic, text: &'a str) -> &'a str {
    let span = diagnostic.primary.expect("a span");
    &text[span.start as usize..span.end as usize]
}

#[test]
fn a_clean_document_has_no_diagnostics() {
    let text = "---\nversion: \"3.10\"\n---\n\n# Title\n\n## Part {#part}\n\n![A chart](c.png)\n\nSee [the part](#part).\n\n| a |\n|---|\n| 1 |\n";
    let (diagnostics, _) = lint(text, &LintOptions::default());
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
}

#[test]
fn w001_skipped_heading_level() {
    let text = "# One\n\n### Three\n\n## Two\n\n#### Four\n";
    let (diagnostics, _) = lint(text, &LintOptions::default());
    assert_eq!(codes(&diagnostics), ["W001", "W001"]);
    assert!(diagnostics[0].message.contains("H1 to H3"));
    assert_eq!(spanned(&diagnostics[0], text), "Three");
    assert!(diagnostics[0].help.is_some());
}

#[test]
fn w002_image_without_alt_text() {
    let text = "![](empty.png)\n\n![Good](good.png)\n";
    let (diagnostics, _) = lint(text, &LintOptions::default());
    assert_eq!(codes(&diagnostics), ["W002"]);
    assert_eq!(spanned(&diagnostics[0], text), "empty.png");
}

#[test]
fn w003_link_without_text() {
    let text = "A [](https://example.com) link and [![logo](l.png)](https://x.org).\n";
    let (diagnostics, _) = lint(text, &LintOptions::default());
    assert_eq!(codes(&diagnostics), ["W003"]);
}

#[test]
fn w004_duplicate_identifier() {
    let text = "# Same {#dup}\n\n::: {#dup}\nText\n:::\n\n[x]{#once}\n";
    let (diagnostics, _) = lint(text, &LintOptions::default());
    assert_eq!(codes(&diagnostics), ["W004"]);
    assert!(diagnostics[0].message.contains("\"dup\""));
}

#[test]
fn w005_broken_fragment_link() {
    let text = "# Intro\n\n[x]{#anchor .block-ref}\n\n[ok](#intro) [ok2](#anchor) [bad](#intor) [bad2](#nope)\n";
    let (diagnostics, _) = lint(text, &LintOptions::default());
    assert_eq!(codes(&diagnostics), ["W005", "W005"]);
    assert_eq!(diagnostics[0].suggestion.as_deref(), Some("#intro"));
    assert_eq!(spanned(&diagnostics[0], text), "#intor");
    assert_eq!(spanned(&diagnostics[1], text), "#nope");
}

#[test]
fn w005_suggestion_replaces_only_the_destination() {
    let text =
        "# Intro\n\n[Read](#intrp) [#intrp](<#intrp> \"t #intrp\") [Read][r]\n\n[r]: #intrp\n";
    for diagnostics in [
        lint(text, &LintOptions::default()).0,
        lint_tracked(text, &LintOptions::default()),
    ] {
        assert_eq!(codes(&diagnostics), ["W005", "W005", "W005"]);
        let first = &diagnostics[0];
        assert_eq!(first.suggestion.as_deref(), Some("#intro"));
        let span = first.primary.expect("a span");
        assert_eq!(
            (span.start as usize, spanned(first, text)),
            (text.find("#intrp").unwrap_or(0), "#intrp")
        );
        assert_eq!(spanned(&diagnostics[1], text), "#intrp");
        assert_eq!(diagnostics[1].suggestion.as_deref(), Some("#intro"));
    }
    let diagnostics = lint_tracked(text, &LintOptions::default());
    let second = diagnostics[1].primary.map(|s| s.start as usize);
    assert_eq!(second, text.find("<#intrp>").map(|at| at + 1));
    // The span of a reference link has no destination, so no suggestion
    // can replace its text. The help names the identifier.
    let diagnostics = lint_tracked(text, &LintOptions::default());
    let reference = &diagnostics[2];
    assert_eq!(spanned(reference, text), "[Read][r]");
    assert_eq!(reference.suggestion, None);
    assert!(
        reference
            .help
            .as_deref()
            .is_some_and(|h| h.contains("#intro"))
    );
}

#[test]
fn w006_missing_local_file() {
    let text = "![a](exists.png) ![b](missing.png) [c](page.md#top) [d](gone.md) [e](https://x.org/y) [f](mailto:a@b.c) ![g](data:image/png;base64,AA) ![h](/img/logo.png) [i](/docs/intro)\n";
    let options = LintOptions {
        base_dir: Some("docs".into()),
        check_local_files: true,
        ..LintOptions::default()
    };
    let (diagnostics, _) = lint(text, &options);
    assert_eq!(codes(&diagnostics), ["W006", "W006"]);
    assert!(diagnostics[0].message.contains("gone.md"));
    assert!(diagnostics[1].message.contains("missing.png"));
    let (diagnostics, _) = lint(text, &LintOptions::default());
    assert!(diagnostics.is_empty());
}

#[test]
fn w007_table_without_header() {
    let cell = Cell {
        content: vec![Block::Plain(vec![Inline::Str("1".into())])],
        ..Cell::default()
    };
    let table = Table {
        col_specs: vec![weavon_ast::ColSpec::default()],
        bodies: vec![TableBody {
            body: vec![Row {
                attr: Attr::default(),
                cells: vec![cell],
            }],
            ..TableBody::default()
        }],
        ..Table::default()
    };
    let doc = Pandoc {
        meta: weavon_ast::Meta::default(),
        blocks: vec![Block::Table(Box::new(table))],
    };
    let mut context = native(&[]);
    let diagnostics = lint_document(&doc, None, &LintOptions::default(), &mut context);
    assert_eq!(codes(&diagnostics), ["W007"]);
    assert!(diagnostics[0].primary.is_none());
}

#[test]
fn w008_unresolved_cross_reference() {
    let text = "![A](a.png){#fig:a}\n\nSee @fig:a, @Fig:a, @fig:missing and @smith2020.\n";
    let (diagnostics, _) = lint(text, &LintOptions::default());
    assert_eq!(codes(&diagnostics), ["W008"]);
    assert_eq!(spanned(&diagnostics[0], text), "@fig:missing");
}

#[test]
fn w008_finds_cross_references_in_plain_text() {
    let text = "![A](a.png){#fig:a}\n\nSee @fig:a, (@tbl:gone), @fig:missing. Mail user@example.com, a@fig:x, `@fig:code`, \\@fig:escaped or @smith2020.\n";
    let mut options = ReaderOptions::default();
    options.extensions = default_extensions("markdown");
    options
        .extensions
        .disable(weavon_core::Extension::Citations);
    for track in [false, true] {
        let mut context = native(&[]);
        context.set_track_source_spans(track);
        let doc = weavon_markdown::read_markdown(text, "doc.md", &options, &mut context).unwrap();
        let diagnostics = lint_document(&doc, Some(text), &LintOptions::default(), &mut context);
        assert_eq!(codes(&diagnostics), ["W008", "W008"], "{diagnostics:#?}");
        let found: Vec<&str> = diagnostics.iter().map(|d| spanned(d, text)).collect();
        assert_eq!(found, ["@tbl:gone", "@fig:missing"]);
    }
}

fn lint_as(text: &str, from: &str) -> Vec<Diagnostic> {
    lint_from(text, from, true)
}

fn lint_from(text: &str, from: &str, track: bool) -> Vec<Diagnostic> {
    let mut context = native(&[]);
    context.set_track_source_spans(track);
    let read = crate::pipeline::read_bytes(
        text.as_bytes(),
        "doc.md",
        Some(from),
        false,
        false,
        &mut context,
    )
    .unwrap();
    lint_document(
        &read.document,
        read.text.as_deref(),
        &LintOptions::default(),
        &mut context,
    )
}

fn w008_keys<'a>(diagnostics: &[Diagnostic], text: &'a str) -> Vec<&'a str> {
    diagnostics
        .iter()
        .filter(|d| d.code == "W008")
        .map(|d| spanned(d, text))
        .collect()
}

#[test]
fn w008_skips_a_key_in_code_and_a_key_after_a_backslash() {
    let text = "Syntax: `@fig:missing`.\n\nEscaped: \\@fig:missing.\n";
    for from in ["markdown", "gfm", "commonmark"] {
        assert_eq!(codes(&lint_as(text, from)), [""; 0], "{from}");
    }
}

#[test]
fn w008_points_at_the_key_without_a_backslash() {
    let text = "Write \\@fig:missing to escape it.\n\nSee @fig:missing below.\n";
    for from in ["gfm", "commonmark"] {
        let diagnostics = lint_as(text, from);
        assert_eq!(w008_keys(&diagnostics, text), ["@fig:missing"], "{from}");
        let span = diagnostics[0].primary.unwrap();
        assert_eq!(span.start as usize, text.rfind('@').unwrap(), "{from}");
    }
}

#[test]
fn w008_points_at_the_whole_key() {
    let text = "![Plot](a.png){#fig:a10}\n\nSee @fig:a10 and @fig:a1.\n";
    for from in ["gfm+attributes", "markdown-citations"] {
        let diagnostics = lint_as(text, from);
        assert_eq!(w008_keys(&diagnostics, text), ["@fig:a1"], "{from}");
        let span = diagnostics[0].primary.unwrap();
        assert_eq!(span.start as usize, text.rfind('@').unwrap(), "{from}");
    }
}

#[test]
fn w008_finds_each_key_of_a_large_text_at_its_own_place() {
    let count = 20_000;
    let mut text = "\\@fig:x ".repeat(count);
    for n in (0..count).rev() {
        text.push_str(&format!("@fig:{n} "));
    }
    text.push('\n');
    let diagnostics = lint_as(&text, "gfm");
    assert_eq!(diagnostics.len(), count);
    for diagnostic in &diagnostics {
        let key = spanned(diagnostic, &text);
        assert_eq!(
            diagnostic.message,
            format!("the cross-reference {key} has no target")
        );
        let end = diagnostic.primary.unwrap().end as usize;
        assert_eq!(&text[end..=end], " ", "{key}");
    }
}

#[test]
fn w008_needs_a_word_boundary_before_the_key() {
    let text = "Visit https://user-@fig:8080/path, test-@fig:x.com and o'@sec:x.com. See \
                “@fig:q1”, ‘@fig:q2’, （@fig:q3）, 【@fig:q4】, 「@fig:q5」, 『@fig:q6』, \
                «@fig:q7», -@fig:q8, (-@fig:q9) and '@fig:q10'.\n";
    let keys: Vec<String> = (1..=10).map(|n| format!("@fig:q{n}")).collect();
    for from in ["gfm", "commonmark"] {
        assert_eq!(w008_keys(&lint_as(text, from), text), keys, "{from}");
    }
}

fn w008_starts(text: &str, from: &str) -> [Vec<Option<usize>>; 2] {
    [false, true].map(|track| {
        lint_from(text, from, track)
            .iter()
            .filter(|d| d.code == "W008")
            .map(|d| d.primary.map(|span| span.start as usize))
            .collect()
    })
}

#[test]
fn w008_skips_a_key_outside_prose() {
    let all = ["markdown", "gfm", "commonmark_x"];
    let places = [
        ("| a |\n|---|\n| `x @fig:missing` |\n", &all[..]),
        ("```\n@fig:missing\n```\n", &all[..]),
        ("~~~\nSee @fig:missing\n~~~\n", &all[..]),
        ("```\nx\n    ```\nSee @fig:missing\n```\n", &all[..]),
        ("$$\n@fig:missing\n$$\n", &["markdown", "commonmark_x"][..]),
        (
            "Math $x @fig:missing$ here.\n",
            &["markdown", "commonmark_x"][..],
        ),
        ("An ![@fig:missing](a.png) image.\n", &all[..]),
        ("[link](<@fig:missing>)\n", &all[..]),
        ("[link](https://example.com \"@fig:missing\")\n", &all[..]),
        ("<!-- @fig:missing -->\n", &all[..]),
        (
            "---\nnote: \"See @fig:missing\"\n---\n",
            &["markdown", "commonmark_x"][..],
        ),
    ];
    for (place, formats) in places {
        let escaped = format!("{place}\nEscaped \\@fig:missing.\n");
        let text = format!("{place}\nSee @fig:missing.\n");
        let key = text.rfind('@');
        for from in formats {
            assert_eq!(
                w008_starts(&escaped, from),
                [vec![], vec![]],
                "{from}: {escaped}"
            );
            assert_eq!(
                w008_starts(&text, from),
                [vec![key], vec![key]],
                "{from}: {text}"
            );
        }
    }
}

#[test]
fn w008_counts_the_backslashes_before_a_key() {
    let unescaped = "See \\\\@fig:missing.\n";
    let escaped = "See \\\\\\@fig:missing.\n";
    let key = unescaped.rfind('@');
    for from in ["markdown", "gfm", "commonmark"] {
        assert_eq!(
            w008_starts(unescaped, from),
            [vec![key], vec![key]],
            "{from}"
        );
        assert_eq!(w008_starts(escaped, from), [vec![], vec![]], "{from}");
    }
}

#[test]
fn w008_needs_prose_before_the_key() {
    let after_code = "Write `code`@fig:missing here.\n";
    let emphasis = "See *@fig:missing* and _@fig:missing_ here.\n";
    let key = emphasis.find('@');
    for from in ["gfm", "commonmark"] {
        assert_eq!(w008_starts(after_code, from), [vec![], vec![]], "{from}");
        assert_eq!(
            w008_starts(emphasis, from),
            [vec![key], vec![key]],
            "{from}"
        );
    }
}

#[test]
fn w008_finds_a_key_after_delimiters_that_do_not_close() {
    let mut text = String::new();
    for n in 1..=400 {
        text.push_str("a ");
        text.push_str(&"`".repeat(n));
        text.push_str(" it costs $5, see ![a and [b](c\n");
    }
    text.push_str("$$ x\n\nSee @fig:missing.\n\n<!-- open\n\n```\nfence\n");
    let key = text.find("@fig");
    for from in ["markdown", "gfm"] {
        assert_eq!(w008_starts(&text, from), [vec![key], vec![key]], "{from}");
    }
}

#[test]
fn w009_unknown_citation() {
    let text = "As @smith2020 and @smth2020 and @fig:a say.\n";
    let options = LintOptions {
        known_citations: Some(BTreeSet::from(["smith2020".to_owned()])),
        disabled_rules: BTreeSet::from(["W008".to_owned()]),
        ..LintOptions::default()
    };
    let (diagnostics, _) = lint(text, &options);
    assert_eq!(codes(&diagnostics), ["W009"]);
    assert_eq!(diagnostics[0].suggestion.as_deref(), Some("@smith2020"));
    let (diagnostics, _) = lint(text, &LintOptions::default());
    assert_eq!(codes(&diagnostics), ["W008"]);
    // In brackets, the suggestion replaces only the key.
    let text = "See [@smith2020; @smth2020, p. 3].\n";
    let diagnostics = lint_tracked(text, &options);
    assert_eq!(codes(&diagnostics), ["W009"]);
    assert_eq!(spanned(&diagnostics[0], text), "@smth2020");
    assert_eq!(diagnostics[0].suggestion.as_deref(), Some("@smith2020"));
}

#[test]
fn w010_yaml_float_hazards() {
    let text = "---\npython: 3.10\nversion: \"2.0\"\nrelease: 1.20 # comment\nratio: 0.5\nlist:\n  - 2.0\n  - 3.9\nname: v1.0.0\n---\n\nBody\n";
    let (diagnostics, _) = lint(text, &LintOptions::default());
    assert_eq!(codes(&diagnostics), ["W010", "W010", "W010"]);
    let values: Vec<&str> = diagnostics.iter().map(|d| spanned(d, text)).collect();
    assert_eq!(values, ["3.10", "1.20", "2.0"]);
    assert!(diagnostics[0].message.contains("3.1"));
    assert_eq!(diagnostics[0].suggestion.as_deref(), Some("\"3.10\""));
    let (diagnostics, _) = lint("---\n\nversion: 3.10\n", &LintOptions::default());
    assert!(diagnostics.is_empty());
}

#[test]
fn disabled_rules_are_skipped() {
    let text = "# One\n\n### Three\n\n![](x.png)\n";
    let options = LintOptions {
        disabled_rules: BTreeSet::from(["W001".to_owned(), "W002".to_owned()]),
        ..LintOptions::default()
    };
    let (diagnostics, _) = lint(text, &options);
    assert!(diagnostics.is_empty());
}

#[test]
fn sarif_output_names_each_rule_and_location() {
    let text = "# One\n\n### Three\n\n![](x.png)\n\n[bad](#nope)\n";
    let (diagnostics, context) = lint(text, &LintOptions::default());
    assert_eq!(codes(&diagnostics), ["W001", "W002", "W005"]);
    let sarif = render_sarif(&diagnostics, context.source_map(), crate::WEAVON_VERSION);
    assert!(
        sarif.contains("\"version\":\"2.1.0\"") || sarif.contains("\"version\": \"2.1.0\""),
        "{sarif}"
    );
    assert!(sarif.contains("sarif-2.1.0"), "{sarif}");
    for code in ["W001", "W002", "W005"] {
        assert!(sarif.contains(&format!("\"{code}\"")), "{code}");
    }
    assert!(sarif.contains("\"startLine\""), "{sarif}");
    assert!(weavon_ast::json::parse_value(&sarif, 64).is_ok());
}

/// Lints with the source spans of the reader.
fn lint_tracked(text: &str, options: &LintOptions) -> Vec<Diagnostic> {
    let mut context = native(&["docs/exists.png"]);
    context.set_track_source_spans(true);
    let doc = read(text, &mut context);
    lint_document(&doc, Some(text), options, &mut context)
}

#[test]
fn recorded_spans_give_the_exact_node_of_each_finding() {
    // The text of the bad heading and of the bad link is also earlier in
    // the document, so a text search finds the wrong place.
    let text = "# One\n\nThree [x](#nope) and ![](a.png).\n\n### Three\n\n[x](#nope)\n\n| a |\n|---|\n\n: cap\n\nb\n";
    let options = LintOptions::default();
    let diagnostics = lint_tracked(text, &options);
    let found: Vec<(&str, &str)> = diagnostics
        .iter()
        .map(|d| (d.code.as_str(), d.primary.map_or("", |_| spanned(d, text))))
        .collect();
    assert!(found.contains(&("W001", "### Three")), "{found:?}");
    assert!(found.contains(&("W002", "![](a.png)")), "{found:?}");
    let fragments: Vec<_> = diagnostics.iter().filter(|d| d.code == "W005").collect();
    assert_eq!(fragments.len(), 2, "{found:?}");
    assert_eq!(spanned(fragments[0], text), "#nope");
    // The second broken link has its own place, not the place of the first.
    assert_ne!(fragments[0].primary, fragments[1].primary);
    assert_eq!(
        fragments[1].primary.map(|s| s.start as usize),
        text.rfind("#nope")
    );
}

#[test]
fn recorded_spans_give_lines_and_columns_after_multibyte_text() {
    let text = "# Ünïcødé\n\n### Çà\n";
    let mut context = native(&[]);
    context.set_track_source_spans(true);
    let doc = read(text, &mut context);
    let diagnostics = lint_document(&doc, Some(text), &LintOptions::default(), &mut context);
    assert_eq!(codes(&diagnostics), ["W001"]);
    assert_eq!(spanned(&diagnostics[0], text), "### Çà");
    let range = diagnostics[0]
        .primary
        .and_then(|span| context.source_map().lookup_range(span))
        .expect("a range");
    assert_eq!((range.start.line, range.start.col), (3, 1));
    assert_eq!((range.end.line, range.end.col), (3, 7));
}

#[cfg(feature = "format-html")]
#[test]
fn w002_help_is_format_aware_for_html_and_w003_flags_generic_link_text() {
    let html = "<p><img src=\"pic.png\"></p>\n";
    let mut ctx = native(&[]);
    ctx.set_track_source_spans(true);
    ctx.source_map_mut().add_file("page.html", html);
    let mut ro = ReaderOptions::default();
    ro.extensions = default_extensions("html");
    let doc = crate::formats::text_reader("html")
        .unwrap()
        .read(&weavon_core::Sources::from_text(html), &ro, &mut ctx)
        .unwrap();
    let diagnostics = lint_document(&doc, Some(html), &LintOptions::default(), &mut ctx);
    assert_eq!(codes(&diagnostics), ["W002"]);
    let help = diagnostics[0].help.as_deref().unwrap_or("");
    assert!(
        help.contains("alt="),
        "HTML W002 help should suggest alt attribute: {help}"
    );
    assert!(
        !help.contains("!["),
        "HTML W002 help should not suggest Markdown syntax: {help}"
    );

    let md = "See [click here](https://example.com), [here](https://example.com/2), [Read more.](https://example.com/3), [link](https://example.com/4), and [Weavon docs](https://weavon.org).\n";
    let (diagnostics, _) = lint(md, &LintOptions::default());
    assert_eq!(codes(&diagnostics), ["W003", "W003", "W003", "W003"]);
}

#[test]
fn lint_sarif_populates_rule_descriptions_and_known_rules_reject_unknown() {
    assert!(is_known_rule("W001"));
    assert!(is_known_rule("W010"));
    assert!(!is_known_rule("W999"));
    assert_eq!(
        parse_error_line_col(
            "Error reading bibliography file 'a.bib':\n(line 4, column 9):\nunexpected ')'"
        ),
        Some((4, 9))
    );
    assert_eq!(
        parse_error_line_col(
            "Error reading bibliography file 'line 9.bib':\n(line 4, column 9):\nunexpected ')'"
        ),
        Some((4, 9))
    );

    let text = "# One\n\n### Three\n\n![](x.png)\n";
    let (diagnostics, context) = lint(text, &LintOptions::default());
    let sarif = render_lint_sarif(&diagnostics, context.source_map(), crate::WEAVON_VERSION);
    let parsed: serde_json::Value = serde_json::from_str(&sarif).unwrap();
    let rules = parsed["runs"][0]["tool"]["driver"]["rules"]
        .as_array()
        .unwrap();
    assert_eq!(rules.len(), 2);
    for rule in rules {
        assert!(
            rule["shortDescription"]["text"]
                .as_str()
                .is_some_and(|s| !s.is_empty()),
            "{rule}"
        );
        assert!(
            rule["help"]["text"].as_str().is_some_and(|s| !s.is_empty()),
            "{rule}"
        );
    }
}

#[test]
fn known_targets_resolve_cross_chapter_refs_and_fragments_while_flagging_missing() {
    let ch2 = "\
# Introduction {#sec:intro}

## Memory Ordering

| Metric | Score |
|:---|---:|
| Throughput | 98 |

: Metrics {#tbl:metrics}

$$E = mc^2$$ {#eq:energy}
";
    let mut ctx = native(&[]);
    let ch2_doc = read(ch2, &mut ctx);
    let sibling_ids = collect_document_ids(&ch2_doc);
    assert!(sibling_ids.contains("sec:intro"), "{sibling_ids:?}");
    assert!(sibling_ids.contains("memory-ordering"), "{sibling_ids:?}");
    assert!(sibling_ids.contains("tbl:metrics"), "{sibling_ids:?}");
    assert!(sibling_ids.contains("eq:energy"), "{sibling_ids:?}");

    let ch1 = "\
# Chapter One

See @sec:intro, @tbl:metrics, @eq:energy, [ordering](#memory-ordering), and @sec:nonexistent.
";
    // Without known_targets, all sibling refs fail.
    let (standalone, _) = lint(ch1, &LintOptions::default());
    assert_eq!(codes(&standalone), ["W005", "W008", "W008", "W008", "W008"]);

    // With sibling_ids as known_targets, only @sec:nonexistent is reported.
    let opts = LintOptions {
        known_targets: sibling_ids,
        ..LintOptions::default()
    };
    let (resolved, _) = lint(ch1, &opts);
    assert_eq!(codes(&resolved), ["W008"]);
    assert!(resolved[0].message.contains("@sec:nonexistent"));
}

#[test]
fn findings_on_one_long_line_get_the_columns_of_their_characters() {
    const IMAGES: u32 = 29_500;
    let (lead, image) = ("é ", "![](ü.png)");
    let part = format!("{lead}{image} ");
    let text = part.repeat(IMAGES as usize);
    let mut context = native(&[]);
    context.set_track_source_spans(true);
    let doc = read(&text, &mut context);
    let diagnostics = lint_document(&doc, Some(&text), &LintOptions::default(), &mut context);
    assert_eq!(diagnostics.len(), IMAGES as usize);
    let sources = context.source_map();
    let columns = |diagnostic: &Diagnostic| {
        let range = sources.lookup_range(diagnostic.primary.unwrap()).unwrap();
        (range.start, range.end)
    };
    let forward: Vec<_> = diagnostics.iter().map(columns).collect();
    let backward: Vec<_> = diagnostics.iter().rev().map(columns).collect();
    assert!(forward.iter().eq(backward.iter().rev()));
    let chars = |text: &str| u32::try_from(text.chars().count()).unwrap();
    let at = |col| weavon_core::LineCol { line: 1, col };
    for (index, columns) in (0..).zip(forward) {
        let col = chars(&part) * index + chars(lead) + 1;
        assert_eq!(columns, (at(col), at(col + chars(image))), "image {index}");
    }
}

#[test]
fn a_cancel_while_the_lint_runs_stops_try_lint_document() {
    let text = "![](a.png)\n\n".repeat(300);
    let cancel_at_lint = |context: &mut Context| {
        let token = weavon_core::CancelToken::new();
        context.set_cancel_token(Some(token.clone()));
        context.set_progress_sink(Some(std::sync::Arc::new(move |event: &ProgressEvent| {
            if event.stage == Stage::Lint {
                token.cancel();
            }
        })));
    };
    let mut context = native(&[]);
    let doc = read(&text, &mut context);
    cancel_at_lint(&mut context);
    let found = try_lint_document(&doc, Some(&text), &LintOptions::default(), &mut context);
    assert_eq!(found.unwrap_err(), weavon_core::Error::Cancelled);

    let mut context = native(&[]);
    let doc = read(&text, &mut context);
    cancel_at_lint(&mut context);
    let diagnostics = lint_document(&doc, Some(&text), &LintOptions::default(), &mut context);
    assert_eq!(diagnostics.len(), 300);
}
