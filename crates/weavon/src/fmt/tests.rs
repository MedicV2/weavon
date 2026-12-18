use weavon_core::CompatMode;

use super::*;

fn native() -> Context {
    Context::pure().with_compat(CompatMode::Native)
}

const MESSY: &str = "---\ntitle:   \"Messy  doc\"\nversion: 3.10\n---\nIntro text with *emphasis* and __strong__ words.\n\nSetext Heading\n==============\n\n* one\n* two\n    + nested item\n\n~~~python\nprint('hi')\n~~~\n\n    indented code\n\nA table:\n\n| a   |b|\n|:--|--:|\n|1|  2 |\n\nMath $x^2$ and a note.[^n]\n\n[^n]: The note.\n\n- [ ] task\n- [x] done\n\n~~gone~~\n\nSub Heading\n-----------\n\nEnd.\n";

#[test]
fn messy_markdown_becomes_canonical() {
    let result = format_markdown(MESSY, &FmtOptions::default(), &mut native()).unwrap();
    assert!(result.changed);
    let out = &result.formatted;
    assert!(
        out.starts_with("---\ntitle:   \"Messy  doc\"\nversion: 3.10\n---\n\n"),
        "{out}"
    );
    assert!(out.contains("# Setext Heading\n"), "{out}");
    assert!(out.contains("## Sub Heading\n"), "{out}");
    assert!(out.contains("**strong**"), "{out}");
    assert!(!out.contains("~~~"), "{out}");
    assert!(
        out.contains("``` python\n") || out.contains("```python\n"),
        "{out}"
    );
    assert!(out.contains("[^1]: The note."), "{out}");
    assert!(out.contains("~~gone~~"), "{out}");
    assert!(out.contains("$x^2$"), "{out}");
    assert!(!out.contains("* one"), "{out}");
    assert!(out.contains("| a   |   b |\n|:----|----:|\n"), "{out}");
    assert!(out.contains("\n## Sub Heading\n\nEnd.\n"), "{out}");
    assert!(out.ends_with("[^1]: The note.\n"), "{out}");
}

#[test]
fn a_second_run_changes_nothing() {
    for wrap in [
        WrapOption::WrapPreserve,
        WrapOption::WrapAuto,
        WrapOption::WrapNone,
    ] {
        let options = FmtOptions {
            wrap,
            ..FmtOptions::default()
        };
        let first = format_markdown(MESSY, &options, &mut native()).unwrap();
        let second = format_markdown(&first.formatted, &options, &mut native()).unwrap();
        assert!(!second.changed, "{wrap:?}\n{}", first.formatted);
        assert_eq!(second.formatted, first.formatted);
    }
}

#[test]
fn wrapping_rewraps_long_paragraphs_and_the_guard_passes() {
    let source = format!("{}\n", ["word"; 40].join(" "));
    let options = FmtOptions {
        columns: 30,
        wrap: WrapOption::WrapAuto,
        verify_ast: true,
    };
    let result = format_markdown(&source, &options, &mut native()).unwrap();
    assert!(result.formatted.lines().all(|line| line.len() <= 30));
    assert!(result.formatted.lines().count() > 5);
}

#[test]
fn callouts_and_alerts_survive() {
    let source = "> [!tip] A hint\n> Body text.\n";
    let result = format_markdown(source, &FmtOptions::default(), &mut native()).unwrap();
    let again = format_markdown(&result.formatted, &FmtOptions::default(), &mut native()).unwrap();
    assert!(!again.changed, "{}", result.formatted);
    assert!(result.formatted.contains("Body text."));
}

#[test]
fn formatted_text_is_unchanged() {
    let source = "# Title\n\nText.\n";
    let result = format_markdown(source, &FmtOptions::default(), &mut native()).unwrap();
    assert!(!result.changed, "{}", result.formatted);
    assert_eq!(result.formatted, source);
}

#[test]
fn a_leading_rule_is_not_front_matter() {
    let source = "---\n\nText.\n";
    let result = format_markdown(source, &FmtOptions::default(), &mut native()).unwrap();
    assert!(!result.formatted.starts_with("---\n\nText.\n---"));
    assert!(result.formatted.contains("Text."));
}

#[test]
fn the_guard_compares_normalized_trees() {
    let doc = |inlines: Vec<Inline>| Pandoc {
        meta: Meta::default(),
        blocks: vec![weavon_ast::Block::Para(inlines)],
    };
    let soft = doc(vec![
        Inline::Str("a".into()),
        Inline::SoftBreak,
        Inline::Str("b".into()),
    ]);
    let space = doc(vec![
        Inline::Str("a".into()),
        Inline::Space,
        Inline::Str("b".into()),
    ]);
    assert_eq!(
        normalized(soft.clone(), true),
        normalized(space.clone(), true)
    );
    assert_ne!(normalized(soft, false), normalized(space, false));
}

#[test]
fn yaml_block_detection() {
    assert_eq!(yaml_blocks("---\na: 1\n---\nx\n"), [(0, 13)]);
    assert_eq!(yaml_blocks("---\na: 1\n...\n"), [(0, 13)]);
    assert!(yaml_blocks("---\n\nx\n").is_empty());
    assert!(yaml_blocks("---\na: 1\n").is_empty());
    assert!(yaml_blocks("x\n---\n").is_empty());
    assert_eq!(yaml_blocks("x\n\n---\na: 1\n---\n"), [(3, 16)]);
    // Not a mapping, and a block in fenced code.
    assert!(yaml_blocks("---\njust text\n---\n").is_empty());
    assert!(yaml_blocks("```\n\n---\na: 1\n---\n```\n").is_empty());
}

#[test]
fn a_title_block_stays_at_the_start() {
    let source = "% My Title\n% Jane Doe\n% 2024-01-02\n\nSome   *text*.\n";
    let result = format_markdown(source, &FmtOptions::default(), &mut native()).unwrap();
    assert_eq!(
        result.formatted,
        "% My Title\n% Jane Doe\n% 2024-01-02\n\nSome *text*.\n"
    );
    let source = "% My Title\n\n* a\n* b\n";
    let result = format_markdown(source, &FmtOptions::default(), &mut native()).unwrap();
    assert_eq!(result.formatted, "% My Title\n\n- a\n- b\n");
}

#[test]
fn a_yaml_block_after_the_start_stays_in_place() {
    let source = "First   para.\n\n---\ntitle: Late\nversion: 3.10\n...\n\n* item\n";
    let result = format_markdown(source, &FmtOptions::default(), &mut native()).unwrap();
    assert_eq!(
        result.formatted,
        "First para.\n\n---\ntitle: Late\nversion: 3.10\n...\n\n- item\n"
    );
    let again = format_markdown(&result.formatted, &FmtOptions::default(), &mut native()).unwrap();
    assert!(!again.changed);
}

#[test]
fn windows_line_ends_become_unix_line_ends() {
    let source = "---\r\ntitle: T\r\n---\r\n\r\n* a\r\n* b\r\n";
    let result = format_markdown(source, &FmtOptions::default(), &mut native()).unwrap();
    assert!(result.changed);
    assert_eq!(result.formatted, "---\ntitle: T\n---\n\n- a\n- b\n");
    assert!(!result.formatted.contains('\r'));
}

/// Regression: these valid inputs failed with `E_FMT_AST_MISMATCH`, because
/// the Markdown writer of <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> does not read back to the same tree.
#[test]
fn common_inputs_that_the_pandoc_writer_cannot_round_trip() {
    for (source, expected) in [
        ("He said “welcome”.\n", "He said “welcome”.\n"),
        (
            "He said “welcome” and \"hi\" and don't ‘x’.\n",
            "He said “welcome” and \"hi\" and don't ‘x’.\n",
        ),
        (
            "3. Uno\n4. Dos\n\nA) One\nB) Two\n",
            "3.  Uno\n4.  Dos\n\nA)  One\nB)  Two\n",
        ),
        (
            "```{=html}\n<b>HTML</b>\n```\n",
            "```{=html}\n<b>HTML</b>\n```\n",
        ),
        (
            "```{=latex}\n\\emph{Raw TeX}\n```\n",
            "```{=latex}\n\\emph{Raw TeX}\n```\n",
        ),
        (
            "Term 1\n:   Def 1a\n:   Def 1b\n\n    Continued.\n",
            "Term 1\n: Def 1a\n: Def 1b\n\n  Continued.\n",
        ),
    ] {
        let first = format_markdown(source, &FmtOptions::default(), &mut native())
            .unwrap_or_else(|error| panic!("{source:?}: {error}"));
        assert_eq!(first.formatted, expected, "{source:?}");
        let second =
            format_markdown(&first.formatted, &FmtOptions::default(), &mut native()).unwrap();
        assert!(!second.changed, "{source:?}: {}", second.formatted);
    }
}

#[test]
fn raw_blocks_that_round_trip_stay_unfenced() {
    let source = "<div>\n\ntext\n\n</div>\n\n\\begin{center}\nx\n\\end{center}\n";
    let result = format_markdown(source, &FmtOptions::default(), &mut native()).unwrap();
    assert!(!result.formatted.contains("```"), "{}", result.formatted);
}

#[test]
fn preserves_gfm_alerts_fenced_code_html_citations_examples_and_criticmarkup() {
    let alert = "> [!NOTE]\n> Important note.\n\n> [!WARNING]\n> Watch out.\n";
    let res = format_markdown(alert, &FmtOptions::default(), &mut native()).unwrap();
    assert!(
        res.formatted.contains("> [!NOTE]\n> Important note."),
        "{}",
        res.formatted
    );
    assert!(
        res.formatted.contains("> [!WARNING]\n> Watch out."),
        "{}",
        res.formatted
    );
    assert!(
        !res.formatted.contains("::: {.callout"),
        "{}",
        res.formatted
    );

    let fenced = "```\nplain code\n```\n";
    let res = format_markdown(fenced, &FmtOptions::default(), &mut native()).unwrap();
    assert_eq!(res.formatted, fenced);

    let mut failures = Vec::new();
    for (name, sample) in [
        (
            "html-p-div-span-details",
            "<p align=\"center\">Hello</p>\n\n<div class=\"box\">\n\n<span>hi</span>\n\n</div>\n\n<details>\n<summary>More</summary>\n\nBody.\n\n</details>\n",
        ),
        (
            "citation-locator",
            "See [@a, p. 3] and [@b, ch. 2; @c, pp. 4-5].\n",
        ),
        (
            "example-list",
            "(@) First example.\n(@) Second example.\n\nBack to prose.\n\n(@) Third example.\n",
        ),
        (
            "criticmarkup",
            "Change {~~old~>new~~} and note {>>comment<<}.\n",
        ),
        ("readme", include_str!("../../../../README.md")),
    ] {
        match format_markdown(sample, &FmtOptions::default(), &mut native()) {
            Ok(first) => {
                match format_markdown(&first.formatted, &FmtOptions::default(), &mut native()) {
                    Ok(second) => {
                        if second.changed {
                            failures.push(format!("{name}: not idempotent"));
                        }
                    }
                    Err(e) => failures.push(format!("{name} second pass: {e}")),
                }
            }
            Err(e) => failures.push(format!("{name}: {e}")),
        }
    }
    assert!(failures.is_empty(), "failures:\n{}", failures.join("\n"));

    let mismatch = describe_ast_mismatch(
        &Pandoc {
            meta: Meta::default(),
            blocks: vec![Block::Para(vec![Inline::Str("a".into())])],
        },
        &Pandoc {
            meta: Meta::default(),
            blocks: vec![Block::HorizontalRule],
        },
        "a\n",
        &reader_options("a\n"),
        &native(),
    );
    assert!(mismatch.contains("block 1"), "{mismatch}");
    assert!(mismatch.contains("line 1"), "{mismatch}");
    assert!(mismatch.contains("Para vs HorizontalRule"), "{mismatch}");
}

#[test]
fn preserves_explicit_grid_table_widths_and_table_soft_breaks_under_wrap_preserve() {
    let grid = "\
+-------+---------------+
| A     | B             |
+=======+===============+
| 1     | 2             |
+-------+---------------+
";
    let res = format_markdown(grid, &FmtOptions::default(), &mut native()).unwrap();
    assert!(
        res.formatted.contains("+=======+===============+"),
        "explicit grid table column widths must not be discarded into a pipe table:\n{}",
        res.formatted
    );
    let second = format_markdown(&res.formatted, &FmtOptions::default(), &mut native()).unwrap();
    assert!(!second.changed, "{}", second.formatted);

    // `normalized(..., false)` must not ignore soft-break differences inside tables.
    let opts = reader_options(grid);
    let soft_grid = "\
+----------+----------+
| A        | B        |
+==========+==========+
| line one | x        |
| line two |          |
+----------+----------+
";
    let flat_grid = "\
+----------+----------+
| A        | B        |
+==========+==========+
| line one | x        |
+----------+----------+
";
    let soft_doc = weavon_markdown::read_markdown(soft_grid, "", &opts, &mut native()).unwrap();
    let mut space_doc = soft_doc.clone();
    walk_inlines_mut(&mut space_doc, |inline| {
        if *inline == Inline::SoftBreak {
            *inline = Inline::Space;
        }
    });
    assert_ne!(
        normalized(soft_doc.clone(), false),
        normalized(space_doc.clone(), false),
        "wrap=preserve must detect table cell soft-break changes"
    );
    assert_eq!(normalized(soft_doc, true), normalized(space_doc, true));

    let res_soft = format_markdown(soft_grid, &FmtOptions::default(), &mut native()).unwrap();
    assert!(
        res_soft.formatted.contains("line one") && res_soft.formatted.contains("line two"),
        "{}",
        res_soft.formatted
    );
    let _ = format_markdown(flat_grid, &FmtOptions::default(), &mut native()).unwrap();
}

#[test]
fn format_markdown_propagates_cancel_token_and_deadline() {
    let token = weavon_core::CancelToken::new();
    token.cancel();
    let mut ctx = native();
    ctx.set_cancel_token(Some(token));
    let err =
        format_markdown("# Title\n\nSome text.\n", &FmtOptions::default(), &mut ctx).unwrap_err();
    assert_eq!(err, Error::Cancelled);

    let mut expired = native();
    let now = std::time::Instant::now();
    expired.set_deadline(Some(
        now.checked_sub(std::time::Duration::from_secs(1))
            .unwrap_or(now),
    ));
    let err = format_markdown(
        "# Title\n\nSome text.\n",
        &FmtOptions::default(),
        &mut expired,
    )
    .unwrap_err();
    assert_eq!(err, Error::Timeout);
}

#[test]
fn preserves_nested_grid_tables_inside_containers_across_column_widths() {
    let quoted = "\
> +-------+---------------+
> | A     | B             |
> +=======+===============+
> | 1     | 2             |
> +-------+---------------+
";
    let in_div = "\
::: note
+-------+---------------+
| A     | B             |
+=======+===============+
| 1     | 2             |
+-------+---------------+
:::
";
    let in_list = "\
- +-------+---------------+
  | A     | B             |
  +=======+===============+
  | 1     | 2             |
  +-------+---------------+
";
    let nested_quote = "\
> > +-------+---------------+
> > | A     | B             |
> > +=======+===============+
> > | 1     | 2             |
> > +-------+---------------+
";
    for columns in [40, 80, 120] {
        let options = FmtOptions {
            columns,
            wrap: WrapOption::WrapPreserve,
            verify_ast: true,
        };
        for (name, sample) in [
            ("blockquote", quoted),
            ("div", in_div),
            ("list", in_list),
            ("nested_quote", nested_quote),
        ] {
            let first = format_markdown(sample, &options, &mut native())
                .unwrap_or_else(|e| panic!("{name} (columns={columns}) failed: {e}"));
            assert!(
                first.formatted.contains("+=======+===============+"),
                "{name} (columns={columns}) lost explicit grid widths:\n{}",
                first.formatted
            );
            let second = format_markdown(&first.formatted, &options, &mut native())
                .unwrap_or_else(|e| panic!("{name} second pass (columns={columns}) failed: {e}"));
            assert!(
                !second.changed,
                "{name} (columns={columns}) not idempotent:\n{}",
                second.formatted
            );
        }
    }
}

#[test]
fn formats_grid_tables_containing_code_blocks_and_multi_block_cells_idempotently() {
    let cases = [
        (
            "fenced-c-code-blocks",
            "\
+------------------+------------------+
| Thread 1         | Thread 2         |
+==================+==================+
| ```c             | ```c             |
| int x = 1;       | int y = 2;       |
| ```              | ```              |
+------------------+------------------+
",
        ),
        (
            "indented-code-blocks",
            "\
+------------------+------------------+
|     int x = 1;   |     int y = 2;   |
|     return x;    |     return y;    |
+------------------+------------------+
",
        ),
        (
            "multi-block-para-and-code",
            "\
+--------------------------+--------------------------+
| Thread 1                 | Thread 2                 |
+==========================+==========================+
| Write values:            | Read values:             |
|                          |                          |
| ```c                     | ```c                     |
| atomic_store(&x, 1);     | r1 = atomic_load(&y);    |
| atomic_store(&y, 1);     | r2 = atomic_load(&x);    |
| ```                      | ```                      |
+--------------------------+--------------------------+
",
        ),
        (
            "wide-code-with-reference-link",
            "\
+----------------------------------------------+----------------------------------------------+
| ```c                                         | See [docs][ref].                             |
| int very_long_variable_name = compute(a, b); |                                              |
| ```                                          |                                              |
+----------------------------------------------+----------------------------------------------+

[ref]: https://example.com
",
        ),
        (
            "narrow-code-with-reference-link",
            "\
+-------------------+-------------------+
| Thread 1          | Thread 2          |
+===================+===================+
| ```c              | See [C11][c11].   |
| int x = 1;        |                   |
| ```               |                   |
+-------------------+-------------------+

[c11]: https://en.cppreference.com/w/c
",
        ),
        (
            "wide-code-with-footnote-in-cell",
            "\
+----------------------------------------------+----------------------------------------------+
| ```c                                         | Thread 2[^fn1]                               |
| int very_long_variable_name = compute(a, b); |                                              |
| ```                                          |                                              |
+----------------------------------------------+----------------------------------------------+

[^fn1]: Explained later.
",
        ),
        (
            "wide-code-with-footnote-in-caption",
            "\
+----------------------------------------------+----------------------------------------------+
| ```c                                         | ```c                                         |
| int very_long_variable_name = compute(a, b); | int another_long_variable = compute(c, d);   |
| ```                                          | ```                                          |
+----------------------------------------------+----------------------------------------------+

: Caption with note[^1]

[^1]: The note.
",
        ),
        (
            "wide-code-with-citation-locator",
            "\
+----------------------------------------------+----------------------------------------------+
| ```c                                         | As shown in [@smith2020, p. 3].              |
| int very_long_variable_name = compute(a, b); |                                              |
| ```                                          |                                              |
+----------------------------------------------+----------------------------------------------+
",
        ),
        (
            "wide-code-with-empty-span",
            "\
+----------------------------------------------+----------------------------------------------+
| ```c                                         | <span>hi</span>                              |
| int very_long_variable_name = compute(a, b); |                                              |
| ```                                          |                                              |
+----------------------------------------------+----------------------------------------------+
",
        ),
        (
            "grid-code-in-div-with-footnote",
            "\
::: {.columns}
+----------------------------------------------+----------------------------------------------+
| ```c                                         | Note[^1]                                     |
| int very_long_variable_name = compute(a, b); |                                              |
| ```                                          |                                              |
+----------------------------------------------+----------------------------------------------+
:::

[^1]: Footnote inside div.
",
        ),
        (
            "grid-code-with-multiline-softbreak-and-reflink",
            "\
+----------------------+----------------------+
| ```c                 | See [the memory      |
| int x = 1;           | model][mm] for more. |
| ```                  |                      |
+----------------------+----------------------+

[mm]: https://example.com
",
        ),
        (
            "grid-code-in-blockquote-with-reflink",
            "\
> +----------------------------------------------+----------------------------------------------+
> | ```c                                         | See [docs][ref].                             |
> | int very_long_variable_name = compute(a, b); |                                              |
> | ```                                          |                                              |
> +----------------------------------------------+----------------------------------------------+
>
> [ref]: https://example.com
",
        ),
    ];

    for wrap in [
        WrapOption::WrapPreserve,
        WrapOption::WrapAuto,
        WrapOption::WrapNone,
    ] {
        let options = FmtOptions {
            columns: 80,
            wrap,
            verify_ast: true,
        };
        for (name, sample) in cases {
            let first = format_markdown(sample, &options, &mut native())
                .unwrap_or_else(|e| panic!("{name} ({wrap:?}) failed: {e}"));
            let second = format_markdown(&first.formatted, &options, &mut native())
                .unwrap_or_else(|e| panic!("{name} ({wrap:?}) second pass failed: {e}"));
            assert!(
                !second.changed,
                "{name} ({wrap:?}) not idempotent:\n--- first ---\n{}\n--- second ---\n{}",
                first.formatted, second.formatted
            );
            assert_eq!(second.formatted, first.formatted, "{name} ({wrap:?})");
        }
    }
}

#[test]
fn grid_table_preserves_explicit_widths_with_external_ref_link() {
    let sample = "\
+--------------------------+--------------------------+
| ```c                     | [docs][ref] [@smith]     |
| x();                     |                          |
| ```                      | Second.                  |
|                          |                          |
| After.                   | - One                    |
+--------------------------+--------------------------+

[ref]: https://example.com
";
    let mut read_opts = ReaderOptions::default();
    read_opts.extensions = default_extensions("markdown");
    let before = weavon_markdown::read_markdown(sample, "", &read_opts, &mut native()).unwrap();

    for wrap in [
        WrapOption::WrapPreserve,
        WrapOption::WrapAuto,
        WrapOption::WrapNone,
    ] {
        let options = FmtOptions {
            columns: 80,
            wrap,
            verify_ast: true,
        };
        let first = format_markdown(sample, &options, &mut native())
            .unwrap_or_else(|e| panic!("first pass ({wrap:?}) failed: {e}"));
        let after = weavon_markdown::read_markdown(&first.formatted, "", &read_opts, &mut native())
            .unwrap();
        assert_eq!(
            after.blocks, before.blocks,
            "explicit grid-table widths drifted ({wrap:?}):\n{}",
            first.formatted
        );
        let second = format_markdown(&first.formatted, &options, &mut native())
            .unwrap_or_else(|e| panic!("second pass ({wrap:?}) failed: {e}"));
        assert!(
            !second.changed,
            "not idempotent ({wrap:?}):\n{}",
            second.formatted
        );
    }
}
