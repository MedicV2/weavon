#![cfg(feature = "format-markdown")]

use weavon_ast::{Block, MetaValue};
use weavon_core::{CompatMode, PureHost, default_extensions};

use super::*;
use crate::util::stringify_blocks;

mod encoding;

fn context(files: &[(&str, &str)]) -> Context {
    let mut host = PureHost::sandboxed();
    for (path, text) in files {
        host.files.insert((*path).into(), text.as_bytes().to_vec());
    }
    Context::new(Box::new(host)).with_compat(CompatMode::Native)
}

fn read(text: &str, context: &mut Context) -> Pandoc {
    let mut options = ReaderOptions::default();
    options.extensions = default_extensions("markdown");
    weavon_markdown::read_markdown(text, "main.md", &options, context).unwrap()
}

fn options(source: &str) -> IncludeOptions {
    IncludeOptions {
        source_file: Some(source.to_owned()),
        ..IncludeOptions::default()
    }
}

fn expand(text: &str, files: &[(&str, &str)]) -> (Pandoc, Vec<String>) {
    let mut context = context(files);
    let mut doc = read(text, &mut context);
    let included = expand_includes(&mut doc, &options("main.md"), &mut context).unwrap();
    (doc, included)
}

#[test]
fn a_fenced_div_includes_a_file() {
    let (doc, included) = expand(
        "Before\n\n::: {.include file=\"part.md\"}\n:::\n\nAfter\n",
        &[("part.md", "# Part\n\nPart text.\n")],
    );
    assert_eq!(included, ["part.md"]);
    assert_eq!(doc.blocks.len(), 4);
    assert!(matches!(&doc.blocks[1], Block::Header(b) if b.0 == 1));
    assert_eq!(
        stringify_blocks(&doc.blocks),
        "Before Part Part text. After"
    );
}

#[test]
fn paragraph_directives_include_files_relative_to_the_including_file() {
    let (doc, included) = expand(
        "!include docs/a.md\n\n{{< include docs/b.md >}}\n",
        &[
            ("docs/a.md", "A text.\n\n!include sub/c.md\n"),
            ("docs/sub/c.md", "C text.\n"),
            ("docs/b.md", "B text.\n"),
        ],
    );
    assert_eq!(included, ["docs/a.md", "docs/sub/c.md", "docs/b.md"]);
    assert_eq!(stringify_blocks(&doc.blocks), "A text. C text. B text.");
}

#[test]
fn line_ranges_select_lines() {
    let file = "one\ntwo\nthree\nfour\nfive\n";
    let cases = [
        ("2-3", "two\nthree"),
        ("4-", "four\nfive"),
        ("-2", "one\ntwo"),
        ("5", "five"),
    ];
    for (range, expected) in cases {
        let (doc, _) = expand(
            &format!("!include f.txt lines={range} code=text\n"),
            &[("f.txt", file)],
        );
        assert_eq!(
            doc.blocks,
            [Block::code_block(
                Attr::new("", vec!["text".into()], vec![]),
                expected.into()
            )],
            "{range}"
        );
    }
}

#[test]
fn snippet_markers_code_and_dedent() {
    let source = "fn other() {}\nmod m {\n    // [start:main]\n    fn main() {\n        run();\n    }\n    // [end:main]\n}\n";
    let (doc, _) = expand(
        "::: {.include file=\"src/lib.rs\" start=\"[start:main]\" end=\"[end:main]\" code=\"rust\" dedent=\"true\"}\n:::\n",
        &[("src/lib.rs", source)],
    );
    assert_eq!(
        doc.blocks,
        [Block::code_block(
            Attr::new("", vec!["rust".into()], vec![]),
            "fn main() {\n    run();\n}".into()
        )]
    );
}

#[test]
fn headings_shift_and_clamp() {
    let (doc, _) = expand(
        "!include ch.md shift-headings=1\n",
        &[("ch.md", "# One\n\n## Two\n\n###### Six\n")],
    );
    let levels: Vec<i64> = doc
        .blocks
        .iter()
        .filter_map(|block| match block {
            Block::Header(b) => {
                let (level, _, _) = &**b;
                Some(*level)
            }
            _ => None,
        })
        .collect();
    assert_eq!(levels, [2, 3, 6]);
}

#[test]
fn metadata_merges_recursively_and_the_parent_wins() {
    let (doc, _) = expand(
        "---\ntitle: Main\n---\n\n!include a.md\n",
        &[
            ("a.md", "---\ntitle: A\nauthor: Ann\n---\n\n!include b.md\n"),
            ("b.md", "---\nauthor: Bob\ndate: 2026\n---\n\nB.\n"),
        ],
    );
    let text = |key: &str| match doc.meta.get(key) {
        Some(MetaValue::MetaInlines(inlines)) => crate::util::stringify(inlines),
        other => panic!("{key}: {other:?}"),
    };
    assert_eq!(text("title"), "Main");
    assert_eq!(text("author"), "Ann");
    assert_eq!(text("date"), "2026");
}

#[test]
fn a_cycle_is_an_error_with_the_chain() {
    let mut context = context(&[("a.md", "!include b.md\n"), ("b.md", "!include a.md\n")]);
    let mut doc = read("!include b.md\n", &mut context);
    let error = expand_includes(&mut doc, &options("a.md"), &mut context).unwrap_err();
    assert_eq!(
        error,
        Error::App("include cycle: a.md -> b.md -> a.md".into())
    );
    let diagnostic = &context.diagnostics()[0];
    assert_eq!(diagnostic.code, "E_INCLUDE_CYCLE");
    assert_eq!(diagnostic.severity, weavon_core::Severity::Error);
    assert!(diagnostic.message.contains("a.md -> b.md -> a.md"));
}

#[test]
fn a_self_include_without_a_root_name_stops_at_the_cycle() {
    let mut context = context(&[("loop.md", "!include loop.md\n")]);
    let mut doc = read("!include loop.md\n", &mut context);
    let error = expand_includes(&mut doc, &IncludeOptions::default(), &mut context).unwrap_err();
    assert_eq!(
        error,
        Error::App("include cycle: loop.md -> loop.md".into())
    );
}

#[test]
fn the_depth_limit_stops_deep_includes() {
    let files: Vec<(String, String)> = (0..5)
        .map(|n| (format!("f{n}.md"), format!("!include f{}.md\n", n + 1)))
        .collect();
    let refs: Vec<(&str, &str)> = files
        .iter()
        .map(|(path, text)| (path.as_str(), text.as_str()))
        .collect();
    let mut context = context(&refs);
    let mut doc = read("!include f0.md\n", &mut context);
    let options = IncludeOptions {
        max_depth: 3,
        ..options("main.md")
    };
    assert!(expand_includes(&mut doc, &options, &mut context).is_err());
    assert_eq!(context.diagnostics()[0].code, "E_INCLUDE_DEPTH");
}

#[test]
fn a_missing_file_and_a_bad_range_are_errors() {
    let mut context = context(&[("a.md", "a\n")]);
    let mut doc = read("!include missing.md\n", &mut context);
    assert!(expand_includes(&mut doc, &options("main.md"), &mut context).is_err());
    assert_eq!(context.diagnostics()[0].code, "E_INCLUDE_READ");

    let mut context = self::context(&[("a.md", "a\n")]);
    let mut doc = read("!include a.md lines=3-1\n", &mut context);
    assert!(expand_includes(&mut doc, &options("main.md"), &mut context).is_err());
    assert_eq!(context.diagnostics()[0].code, "E_INCLUDE_DIRECTIVE");
}

#[cfg(feature = "format-html")]
#[test]
fn nested_containers_and_other_formats_are_expanded() {
    let (doc, _) = expand(
        "> !include q.html\n",
        &[("q.html", "<p>From <em>HTML</em></p>\n")],
    );
    let Block::BlockQuote(children) = &doc.blocks[0] else {
        panic!("{:?}", doc.blocks);
    };
    assert_eq!(stringify_blocks(children), "From HTML");
}

#[test]
fn ordinary_paragraphs_are_not_directives() {
    assert!(Directive::from_inlines(&[Inline::Str("!include".into())]).is_none());
    let (doc, included) = expand("Text about !include here.\n", &[]);
    assert!(included.is_empty());
    assert_eq!(stringify_blocks(&doc.blocks), "Text about !include here.");
}

fn expand_error(text: &str, files: &[(&str, &str)], options: &IncludeOptions) -> String {
    let mut context = context(files);
    let mut doc = read(text, &mut context);
    assert!(expand_includes(&mut doc, options, &mut context).is_err());
    context.diagnostics()[0].code.to_string()
}

#[test]
fn files_outside_the_root_are_rejected() {
    let files = [
        ("/tmp/secret.txt", "SECRET\n"),
        ("/etc/hosts", "127.0.0.1 localhost\n"),
        ("/w/secret.txt", "SECRET\n"),
        ("/w/docs/part.md", "Part.\n"),
    ];
    let root = options("/w/docs/main.md");
    for text in [
        "!include /etc/hosts\n",
        "!include /tmp/secret.txt code=\n",
        "!include ../secret.txt\n",
        "::: {.include file=\"sub/../../secret.txt\"}\n:::\n",
    ] {
        assert_eq!(
            expand_error(text, &files, &root),
            "E_INCLUDE_OUTSIDE_ROOT",
            "{text}"
        );
    }
    // A relative root document: the root is its folder.
    assert_eq!(
        expand_error(
            "!include ../secret.txt\n",
            &[("secret.txt", "x\n")],
            &options("docs/main.md")
        ),
        "E_INCLUDE_OUTSIDE_ROOT"
    );
    // A wider root or the opt-out permits the file.
    for options in [
        IncludeOptions {
            root: Some("/w".to_owned()),
            ..options("/w/docs/main.md")
        },
        IncludeOptions {
            allow_outside_root: true,
            ..options("/w/docs/main.md")
        },
    ] {
        let mut context = context(&files);
        let mut doc = read("!include ../secret.txt\n\n!include part.md\n", &mut context);
        let included = expand_includes(&mut doc, &options, &mut context).unwrap();
        assert_eq!(included, ["/w/secret.txt", "/w/docs/part.md"]);
    }
}

#[test]
fn an_include_bomb_stops_at_the_budget() {
    // Ten files, each includes the next one four times: 4^9 expansions
    // without a budget.
    let files: Vec<(String, String)> = (0..10)
        .map(|n| {
            let text = if n == 9 {
                "Leaf text.\n".to_owned()
            } else {
                format!("!include f{}.md\n\n", n + 1).repeat(4)
            };
            (format!("f{n}.md"), text)
        })
        .collect();
    let refs: Vec<(&str, &str)> = files
        .iter()
        .map(|(path, text)| (path.as_str(), text.as_str()))
        .collect();
    let started = std::time::Instant::now();
    assert_eq!(
        expand_error("!include f0.md\n", &refs, &options("main.md")),
        "E_INCLUDE_BUDGET"
    );
    if std::env::var_os("WEAVON_TIMING").is_some() {
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }
    let bytes = IncludeOptions {
        max_total_bytes: Some(100),
        ..options("main.md")
    };
    assert_eq!(
        expand_error("!include f0.md\n", &refs, &bytes),
        "E_INCLUDE_BUDGET"
    );
}

#[test]
fn repeated_includes_use_the_cache_and_count_each_expansion() {
    let mut context = context(&[("a.md", "A text.\n\n!include b.md\n"), ("b.md", "Bee.\n")]);
    let mut doc = read(
        "!include a.md\n\n!include a.md\n\n::: {.include file=\"a.md\" shift-headings=\"1\"}\n:::\n",
        &mut context,
    );
    let included = expand_includes(&mut doc, &options("main.md"), &mut context).unwrap();
    assert_eq!(included, ["a.md", "b.md"]);
    assert_eq!(
        stringify_blocks(&doc.blocks),
        "A text. Bee. A text. Bee. A text. Bee."
    );
    let options = IncludeOptions {
        max_expansions: 5,
        ..options("main.md")
    };
    let mut doc = read(
        "!include a.md\n\n!include a.md\n\n!include a.md\n",
        &mut context,
    );
    assert!(expand_includes(&mut doc, &options, &mut context).is_err());
}

fn table_cells(table: &weavon_ast::Table) -> (Vec<Vec<String>>, Vec<Vec<String>>) {
    let row_texts = |row: &weavon_ast::Row| -> Vec<String> {
        row.cells
            .iter()
            .map(|c| stringify_blocks(&c.content))
            .collect()
    };
    let head = table.head.rows.iter().map(row_texts).collect();
    let body = table
        .bodies
        .iter()
        .flat_map(|b| b.body.iter())
        .map(row_texts)
        .collect();
    (head, body)
}

fn context_bytes(files: &[(&str, &[u8])]) -> Context {
    let mut host = PureHost::sandboxed();
    for (path, bytes) in files {
        host.files.insert((*path).into(), (*bytes).to_vec());
    }
    Context::new(Box::new(host)).with_compat(CompatMode::Native)
}

#[cfg(feature = "format-office")]
#[test]
fn csv_and_tsv_includes_build_tables_with_options() {
    let csv = "Name,Role,Score\nAlice,Eng,98\nBob,Design,91\nCara,Ops,87\n";
    let (doc, included) = expand(
        "::: {#tbl:scores .include file=\"scores.csv\" columns=\"Score,Name\" limit=\"2\" caption=\"Top Scores\"}\n:::\n",
        &[("scores.csv", csv)],
    );
    assert_eq!(included, ["scores.csv"]);
    let Block::Table(table) = &doc.blocks[0] else {
        panic!("expected table, got {:?}", doc.blocks);
    };
    assert_eq!(table.attr.id.as_str(), "tbl:scores");
    assert_eq!(stringify_blocks(&table.caption.long), "Top Scores");
    let (head, body) = table_cells(table);
    assert_eq!(head, vec![vec!["Score", "Name"]]);
    assert_eq!(body, vec![vec!["98", "Alice"], vec!["91", "Bob"]]);

    // header=false and 1-based column indices via !include
    let (doc, _) = expand(
        "!include raw.csv header=false columns=3,1 limit=2\n",
        &[("raw.csv", "a,b,c\nd,e,f\ng,h,i\n")],
    );
    let Block::Table(table) = &doc.blocks[0] else {
        panic!("expected table");
    };
    let (head, body) = table_cells(table);
    assert!(head.is_empty());
    assert_eq!(body, vec![vec!["c", "a"], vec!["f", "d"]]);

    // TSV via {{< include >}} and explicit format=tsv
    let tsv = "Metric\tValue\nLatency\t12ms\nThroughput\t4200\n";
    let (doc, _) = expand(
        "{{< include stats.tsv caption=\"Perf Metrics\" >}}\n",
        &[("stats.tsv", tsv)],
    );
    let Block::Table(table) = &doc.blocks[0] else {
        panic!("expected table");
    };
    assert_eq!(stringify_blocks(&table.caption.long), "Perf Metrics");
    let (head, body) = table_cells(table);
    assert_eq!(head, vec![vec!["Metric", "Value"]]);
    assert_eq!(
        body,
        vec![vec!["Latency", "12ms"], vec!["Throughput", "4200"]]
    );
}

#[test]
fn json_includes_support_rfc6901_pointer_objects_and_arrays() {
    let json = r#"{
        "meta": {"source": "bench"},
        "a/b": {
            "m~n": [
                {"name": "alpha", "ms": 10, "ok": true},
                {"name": "beta", "note": null, "ms": 22},
                {"name": "gamma", "ms": 35}
            ]
        },
        "matrix": [
            ["ColA", "ColB", "ColC"],
            [1, 2, 3],
            [4, 5, 6]
        ]
    }"#;
    // RFC 6901 ~1 -> / and ~0 -> ~, union of keys in first-seen order, limit & columns
    let (doc, _) = expand(
        "::: {.include file=\"data.json\" pointer=\"/a~1b/m~0n\" limit=\"2\" columns=\"name,ok,note\" caption=\"JSON Objects\"}\n:::\n",
        &[("data.json", json)],
    );
    let Block::Table(table) = &doc.blocks[0] else {
        panic!("expected table, got {:?}", doc.blocks);
    };
    assert_eq!(stringify_blocks(&table.caption.long), "JSON Objects");
    let (head, body) = table_cells(table);
    assert_eq!(head, vec![vec!["name", "ok", "note"]]);
    assert_eq!(body, vec![vec!["alpha", "true", ""], vec!["beta", "", ""]]);

    // Array of arrays with header=true and header=false
    let (doc, _) = expand(
        "!include data.json pointer=/matrix limit=1\n",
        &[("data.json", json)],
    );
    let Block::Table(table) = &doc.blocks[0] else {
        panic!("expected table");
    };
    let (head, body) = table_cells(table);
    assert_eq!(head, vec![vec!["ColA", "ColB", "ColC"]]);
    assert_eq!(body, vec![vec!["1", "2", "3"]]);

    let (doc, _) = expand(
        "!include data.json pointer=/matrix header=false limit=2\n",
        &[("data.json", json)],
    );
    let Block::Table(table) = &doc.blocks[0] else {
        panic!("expected table");
    };
    let (head, body) = table_cells(table);
    assert!(head.is_empty());
    assert_eq!(
        body,
        vec![vec!["ColA", "ColB", "ColC"], vec!["1", "2", "3"]]
    );

    // Verify ~01 unescapes to ~1 (not /) per RFC 6901
    let esc_json = r#"{"a~1b": [[{"k": "v"}]]}"#;
    let (doc, _) = expand(
        "!include esc.json pointer=/a~01b/0\n",
        &[("esc.json", esc_json)],
    );
    let Block::Table(table) = &doc.blocks[0] else {
        panic!("expected table");
    };
    let (head, body) = table_cells(table);
    assert_eq!(head, vec![vec!["k"]]);
    assert_eq!(body, vec![vec!["v"]]);
}

#[test]
fn data_includes_enforce_root_jail_and_cell_limits() {
    assert_eq!(
        expand_error(
            "!include ../outside.csv\n",
            &[("outside.csv", "a,b\n1,2\n")],
            &options("docs/main.md"),
        ),
        "E_INCLUDE_OUTSIDE_ROOT"
    );
    assert_eq!(
        expand_error(
            "!include /etc/secret.json\n",
            &[("/etc/secret.json", "[{\"a\":1}]")],
            &options("/w/docs/main.md"),
        ),
        "E_INCLUDE_OUTSIDE_ROOT"
    );

    // Cell limit on JSON
    let mut ctx = context(&[("big.json", "[[1,2,3],[4,5,6],[7,8,9]]")]);
    ctx.limits.max_table_cells = 6;
    let mut doc = read("!include big.json\n", &mut ctx);
    assert!(expand_includes(&mut doc, &options("main.md"), &mut ctx).is_err());
    assert_eq!(ctx.diagnostics()[0].code, "E_INCLUDE_BUDGET");

    // Cell limit on CSV
    #[cfg(feature = "format-office")]
    {
        let mut ctx = context(&[("big.csv", "a,b,c\n1,2,3\n4,5,6\n")]);
        ctx.limits.max_table_cells = 6;
        let mut doc = read("!include big.csv\n", &mut ctx);
        assert!(expand_includes(&mut doc, &options("main.md"), &mut ctx).is_err());
        assert_eq!(ctx.diagnostics()[0].code, "E_INCLUDE_BUDGET");
    }
}

#[cfg(feature = "format-office")]
fn stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &byte in data {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
        !crc
    }
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let offset = out.len() as u32;
        let crc = crc32(data);
        let len = data.len() as u32;
        let name_bytes = name.as_bytes();
        let name_len = name_bytes.len() as u16;
        // Local file header
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // stored
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);
        // Central directory header
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&name_len.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
    }
    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    let count = entries.len() as u16;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

#[cfg(feature = "format-office")]
#[test]
fn xlsx_includes_support_sheet_and_a1_range() {
    const RELS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
    const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const S: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";

    let root_rels = format!(
        r#"<Relationships xmlns="{RELS}"><Relationship Id="rId1" Type="{R}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#
    );
    let workbook = format!(
        r#"<workbook xmlns="{S}" xmlns:r="{R}"><sheets><sheet name="Summary" r:id="rId1"/><sheet name="Metrics" r:id="rId2"/></sheets></workbook>"#
    );
    let wb_rels = format!(
        r#"<Relationships xmlns="{RELS}"><Relationship Id="rId1" Type="{R}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="{R}/worksheet" Target="worksheets/sheet2.xml"/></Relationships>"#
    );
    let sheet1 = format!(
        r#"<worksheet xmlns="{S}"><sheetData><row><c r="A1" t="inlineStr"><is><t>K</t></is></c><c r="B1" t="inlineStr"><is><t>V</t></is></c></row><row><c r="A2" t="inlineStr"><is><t>Total</t></is></c><c r="B2"><v>42</v></c></row></sheetData></worksheet>"#
    );
    let sheet2 = format!(
        r#"<worksheet xmlns="{S}"><sheetData>
        <row><c r="A1" t="inlineStr"><is><t>Item</t></is></c><c r="B1" t="inlineStr"><is><t>Q1</t></is></c><c r="C1" t="inlineStr"><is><t>Q2</t></is></c><c r="D1" t="inlineStr"><is><t>Q3</t></is></c></row>
        <row><c r="A2" t="inlineStr"><is><t>Alpha</t></is></c><c r="B2"><v>10</v></c><c r="C2"><v>20</v></c><c r="D2"><v>30</v></c></row>
        <row><c r="A3" t="inlineStr"><is><t>Beta</t></is></c><c r="B3"><v>40</v></c><c r="C3"><v>50</v></c><c r="D3"><v>60</v></c></row>
        <row><c r="A4" t="inlineStr"><is><t>Gamma</t></is></c><c r="B4"><v>70</v></c><c r="C4"><v>80</v></c><c r="D4"><v>90</v></c></row>
        </sheetData></worksheet>"#
    );
    let xlsx_bytes = stored_zip(&[
        ("_rels/.rels", root_rels.as_bytes()),
        ("xl/workbook.xml", workbook.as_bytes()),
        ("xl/_rels/workbook.xml.rels", wb_rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet1.as_bytes()),
        ("xl/worksheets/sheet2.xml", sheet2.as_bytes()),
    ]);

    let mut ctx = context_bytes(&[("book.xlsx", &xlsx_bytes)]);
    let mut doc = read(
        "::: {.include file=\"book.xlsx\" sheet=\"Metrics\" range=\"A1:C3\" caption=\"Q1-Q2 Metrics\"}\n:::\n",
        &mut ctx,
    );
    let included = expand_includes(&mut doc, &options("main.md"), &mut ctx).unwrap();
    assert_eq!(included, ["book.xlsx"]);
    let Block::Table(table) = &doc.blocks[0] else {
        panic!("expected table");
    };
    assert_eq!(stringify_blocks(&table.caption.long), "Q1-Q2 Metrics");
    let (head, body) = table_cells(table);
    assert_eq!(head, vec![vec!["Item", "Q1", "Q2"]]);
    assert_eq!(
        body,
        vec![vec!["Alpha", "10.0", "20.0"], vec!["Beta", "40.0", "50.0"]]
    );

    // 1-based sheet index and header=false on sub-range B2:C3
    let mut ctx = context_bytes(&[("book.xlsx", &xlsx_bytes)]);
    let mut doc = read(
        "!include book.xlsx sheet=2 range=B2:C3 header=false\n",
        &mut ctx,
    );
    expand_includes(&mut doc, &options("main.md"), &mut ctx).unwrap();
    let Block::Table(table) = &doc.blocks[0] else {
        panic!("expected table");
    };
    let (head, body) = table_cells(table);
    assert!(head.is_empty());
    assert_eq!(body, vec![vec!["10.0", "20.0"], vec!["40.0", "50.0"]]);

    // M-5C-1: worksheet with populated cells only at C4:C5 must preserve worksheet coordinates.
    let offset_sheet = format!(
        r#"<worksheet xmlns="{S}"><sheetData>
        <row r="4"><c r="C4" t="inlineStr"><is><t>ColC</t></is></c></row>
        <row r="5"><c r="C5" t="inlineStr"><is><t>Found</t></is></c></row>
        </sheetData></worksheet>"#
    );
    let offset_wb = format!(
        r#"<workbook xmlns="{S}" xmlns:r="{R}"><sheets><sheet name="Offset" r:id="rId1"/></sheets></workbook>"#
    );
    let offset_rels = format!(
        r#"<Relationships xmlns="{RELS}"><Relationship Id="rId1" Type="{R}/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#
    );
    let offset_xlsx = stored_zip(&[
        ("_rels/.rels", root_rels.as_bytes()),
        ("xl/workbook.xml", offset_wb.as_bytes()),
        ("xl/_rels/workbook.xml.rels", offset_rels.as_bytes()),
        ("xl/worksheets/sheet1.xml", offset_sheet.as_bytes()),
    ]);

    let mut ctx = context_bytes(&[("offset.xlsx", &offset_xlsx)]);
    let mut doc = read("!include offset.xlsx range=C4:C5\n", &mut ctx);
    expand_includes(&mut doc, &options("main.md"), &mut ctx).unwrap();
    let Block::Table(table) = &doc.blocks[0] else {
        panic!("expected table for C4:C5, got {:?}", doc.blocks);
    };
    let (head, body) = table_cells(table);
    assert_eq!(head, vec![vec!["ColC"]]);
    assert_eq!(body, vec![vec!["Found"]]);

    let mut ctx = context_bytes(&[("offset.xlsx", &offset_xlsx)]);
    let mut doc = read("!include offset.xlsx range=A1:A2\n", &mut ctx);
    expand_includes(&mut doc, &options("main.md"), &mut ctx).unwrap();
    assert!(
        doc.blocks.is_empty(),
        "A1:A2 must be empty when sheet only populates C4:C5, got {:?}",
        doc.blocks
    );
}

#[cfg(feature = "format-office")]
#[test]
fn csv_streaming_bounds_large_inputs_utf16_and_ragged_rows() {
    // H-5C-1: huge CSV with limit=5 and 2 projected columns finishes quickly under tight cell budget.
    let mut huge = String::from("C1,C2,C3,C4,C5,C6,C7,C8,C9,C10\n");
    for i in 0..50_000usize {
        huge.push_str(&format!("r{i},v2,v3,v4,v5,v6,v7,v8,k{i},v10\n"));
    }
    let mut ctx = context(&[("huge.csv", &huge)]);
    ctx.limits.max_table_cells = 12; // 6 rows * 2 cols = 12 fits; full 500k cells would fail.
    let mut doc = read(
        "::: {.include file=\"huge.csv\" columns=\"C1,C9\" limit=\"5\"}\n:::\n",
        &mut ctx,
    );
    expand_includes(&mut doc, &options("main.md"), &mut ctx).unwrap();
    let Block::Table(table) = &doc.blocks[0] else {
        panic!("expected table");
    };
    let (head, body) = table_cells(table);
    assert_eq!(head, vec![vec!["C1", "C9"]]);
    assert_eq!(body.len(), 5);
    assert_eq!(body[0], vec!["r0", "k0"]);
    assert_eq!(body[4], vec!["r4", "k4"]);

    // L2: ragged CSV row wider than header widens header instead of silently dropping column 4.
    let (doc, _) = expand(
        "!include ragged.csv\n",
        &[("ragged.csv", "A,B,C\n1,2,3\n3,4,5,6\n")],
    );
    let Block::Table(table) = &doc.blocks[0] else {
        panic!("expected table");
    };
    let (head, body) = table_cells(table);
    assert_eq!(head, vec![vec!["A", "B", "C", ""]]);
    assert_eq!(
        body,
        vec![vec!["1", "2", "3", ""], vec!["3", "4", "5", "6"]]
    );

    // L1: UTF-16LE with BOM, UTF-16BE with BOM, and BOM-less UTF-16LE decode cleanly.
    let csv_text = "Name,Val\nAlpha,10\n";
    let mut le_bom = vec![0xFF, 0xFE];
    for u in csv_text.encode_utf16() {
        le_bom.extend_from_slice(&u.to_le_bytes());
    }
    let mut be_bom = vec![0xFE, 0xFF];
    for u in csv_text.encode_utf16() {
        be_bom.extend_from_slice(&u.to_be_bytes());
    }
    let le_nobom = &le_bom[2..];

    for (name, bytes) in [
        ("le.csv", le_bom.as_slice()),
        ("be.csv", be_bom.as_slice()),
        ("nobom.csv", le_nobom),
    ] {
        let mut ctx = context_bytes(&[(name, bytes)]);
        let mut doc = read(&format!("!include {name}\n"), &mut ctx);
        expand_includes(&mut doc, &options("main.md"), &mut ctx).unwrap();
        let Block::Table(table) = &doc.blocks[0] else {
            panic!("{name}: expected table");
        };
        let (head, body) = table_cells(table);
        assert_eq!(head, vec![vec!["Name", "Val"]], "{name}");
        assert_eq!(body, vec![vec!["Alpha", "10"]], "{name}");
    }

    // Invalid NUL-containing binary data yields a clear diagnostic instead of mojibake.
    let mut ctx = context_bytes(&[("bad.csv", b"A,B\n1\0\0\0,2\n")]);
    let mut doc = read("!include bad.csv\n", &mut ctx);
    assert!(expand_includes(&mut doc, &options("main.md"), &mut ctx).is_err());
    assert_eq!(ctx.diagnostics()[0].code, "E_INCLUDE_DIRECTIVE");
}

#[test]
fn json_projection_checks_cell_budget_and_preserves_deep_pandoc_ast() {
    // JSON array-of-arrays with columns projection enforces budget before allocating.
    let mut ctx = context(&[(
        "wide.json",
        r#"[["A","B","C","D"],["1","2","3","4"],["5","6","7","8"],["9","10","11","12"]]"#,
    )]);
    ctx.limits.max_table_cells = 8; // 4 rows * 2 cols = 8 fits; 4*4=16 would fail without early projection.
    let mut doc = read("!include wide.json columns=A,D\n", &mut ctx);
    expand_includes(&mut doc, &options("main.md"), &mut ctx).unwrap();
    let Block::Table(table) = &doc.blocks[0] else {
        panic!("expected table");
    };
    let (head, body) = table_cells(table);
    assert_eq!(head, vec![vec!["A", "D"]]);
    assert_eq!(body, vec![vec!["1", "4"], vec!["5", "8"], vec!["9", "12"]]);

    ctx.limits.max_table_cells = 6; // 4 rows * 2 cols = 8 > 6 must fail with E_INCLUDE_BUDGET.
    let mut doc = read("!include wide.json columns=A,D\n", &mut ctx);
    assert!(expand_includes(&mut doc, &options("main.md"), &mut ctx).is_err());
    assert_eq!(ctx.diagnostics()[0].code, "E_INCLUDE_BUDGET");

    // L-5C-3: deeply nested valid Pandoc AST JSON (> 128 JSON nesting depth) with no table
    // attributes must bypass the table JSON depth limit and parse via the Pandoc JSON reader.
    let depth = 80usize; // Each BlockQuote adds 2 JSON levels (object + array) => >160 JSON levels!
    let mut deep_ast = String::from(r#"{"pandoc-api-version":[1,23,1],"meta":{},"blocks":["#);
    for _ in 0..depth {
        deep_ast.push_str(r#"{"t":"BlockQuote","c":["#);
    }
    deep_ast.push_str(r#"{"t":"Para","c":[{"t":"Str","c":"DeepLeaf"}]}"#);
    for _ in 0..depth {
        deep_ast.push_str("]}");
    }
    deep_ast.push_str("]}");

    let mut ctx = context(&[("deep.json", &deep_ast)]);
    ctx.limits.max_nesting_depth = 512;
    let mut doc = read("!include deep.json\n", &mut ctx);
    expand_includes(&mut doc, &options("main.md"), &mut ctx).unwrap();
    assert_eq!(stringify_blocks(&doc.blocks), "DeepLeaf");

    // L-5C-3: text selection (`lines=`) still works on `.json` Pandoc AST includes without table attrs.
    let wrapped = format!(
        "// header line\n{}\n// footer line\n",
        r#"{"pandoc-api-version":[1,23,1],"meta":{},"blocks":[{"t":"Para","c":[{"t":"Str","c":"Selected"}]}]}"#
    );
    let (doc, _) = expand(
        "!include wrapped.json lines=2-2\n",
        &[("wrapped.json", &wrapped)],
    );
    assert_eq!(stringify_blocks(&doc.blocks), "Selected");
}

#[test]
fn an_included_file_does_not_replace_the_spans_of_the_parent() {
    let mut context = context(&[("part.md", "Long included text.\n")]);
    context.set_track_source_spans(true);
    let mut doc = read(
        "Before\n\n::: {.include file=\"part.md\"}\n:::\n",
        &mut context,
    );
    let parent = context.span_table().clone();
    assert!(!parent.is_empty());
    let included = expand_includes(&mut doc, &options("main.md"), &mut context).unwrap();
    assert_eq!(included, ["part.md"]);
    assert_eq!(context.span_table(), &parent);
    assert!(context.track_source_spans());
}

#[cfg(feature = "format-academic")]
#[test]
fn the_reader_of_an_included_document_reads_no_real_file_outside_the_root() {
    let dir = std::env::temp_dir().join(format!("weavon-include-nested-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("root")).expect("the folder is made");
    std::fs::write(dir.join("secret.txt"), "SECRET-TEXT\n").expect("the file is written");
    std::fs::write(
        dir.join("root/part.rst"),
        "PART-TEXT\n\n.. include:: ../secret.txt\n",
    )
    .expect("the file is written");
    let root = dir.join("root").to_string_lossy().into_owned();
    let mut context =
        Context::new(Box::new(weavon_core::NativeHost)).with_compat(CompatMode::Native);
    let mut doc = read("::: {.include file=\"part.rst\"}\n:::\n", &mut context);
    let options = IncludeOptions {
        source_file: Some(format!("{root}/doc.md")),
        root: Some(root),
        ..IncludeOptions::default()
    };
    let _ = expand_includes(&mut doc, &options, &mut context);
    let text = stringify_blocks(&doc.blocks);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(text.contains("PART-TEXT"), "{text}");
    assert!(!text.contains("SECRET-TEXT"), "{text}");
}
