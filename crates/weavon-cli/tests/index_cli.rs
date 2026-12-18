//! The jobs of the corpus index through the program: `weavon index`,
//! `weavon grep`, `weavon read`, `weavon build --to vault`,
//! `weavon inspect --citations` and `weavon extract --schema`.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "a failed step stops the test with a panic"
)]

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

const WEAVON: &str = env!("CARGO_BIN_EXE_weavon");
static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Work(PathBuf);

impl Work {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "weavon-index-cli-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        Work(root)
    }

    fn put(&self, name: &str, bytes: impl AsRef<[u8]>) {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(WEAVON)
            .current_dir(&self.0)
            .env_remove("WEAVON_OFFLINE")
            .args(args)
            .output()
            .unwrap()
    }

    fn fails(&self, args: &[&str], code: i32) -> String {
        let output = self.run(args);
        assert_eq!(output.status.code(), Some(code), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        String::from_utf8(output.stderr).unwrap()
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn compat_mode_reads_each_command_word_as_an_input_file() {
    let work = Work::new();
    for word in ["index", "grep", "read"] {
        work.put(word, format!("The {word} file."));
        let output = work.run(&["--compat=pandoc-3.14", "--eol=lf", word]);
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            format!("<p>The {word} file.</p>\n")
        );
        assert_eq!(output.status.code(), Some(0));
    }
}

#[cfg(not(feature = "index"))]
#[test]
fn without_the_feature_each_job_names_the_feature() {
    let work = Work::new();
    work.put("docs/a.md", "Text.");
    for args in [
        &["index", "docs"][..],
        &["grep", "text", "docs"],
        &["read", "docs/a.md"],
        &["build", "docs", "--to", "vault"],
        &["inspect", "docs", "--citations"],
        &["extract", "docs/a.md", "--schema", "s.json"],
    ] {
        let error = work.fails(args, 6);
        assert!(
            error.contains("needs the `index` feature"),
            "{args:?}: {error}"
        );
    }
    let help = work.run(&["--help"]);
    assert!(
        !String::from_utf8(help.stdout)
            .unwrap()
            .contains("  Search:\n")
    );
}

#[cfg(feature = "index")]
mod with_index {
    use std::collections::{BTreeMap, BTreeSet};
    use std::fs;
    use std::path::Path;

    use serde_json::Value;

    use super::Work;

    const CITATIONS: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../weavon-index/tests/fixtures/citations"
    );

    impl Work {
        fn ok(&self, args: &[&str]) -> String {
            let output = self.run(args);
            assert!(
                output.status.success(),
                "{args:?} failed ({:?}):\n{}",
                output.status.code(),
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8(output.stdout).unwrap()
        }

        fn json(&self, args: &[&str]) -> Value {
            serde_json::from_str(&self.ok(args)).unwrap()
        }

        fn files(&self, folder: &str) -> BTreeMap<String, Vec<u8>> {
            let root = self.0.join(folder);
            let mut files = BTreeMap::new();
            let mut folders = vec![root.clone()];
            while let Some(dir) = folders.pop() {
                for entry in fs::read_dir(dir).unwrap() {
                    let path = entry.unwrap().path();
                    if path.is_dir() {
                        folders.push(path);
                    } else {
                        let name = path.strip_prefix(&root).unwrap();
                        let name = name.to_string_lossy().replace('\\', "/");
                        files.insert(name, fs::read(&path).unwrap());
                    }
                }
            }
            files
        }
    }

    fn docs(work: &Work) {
        work.put(
            "docs/terms.md",
            "# Payment terms\n\nPay the invoice in 30 days.\n\nLate fees apply after 45 days.\n",
        );
        work.put(
            "docs/sub/notes.txt",
            "Meeting notes\n\nThe invoice number is INV-1.\n",
        );
        work.put(
            "docs/q#1 50%.md",
            "Quarter one\n\nThe invoice of the quarter.\n",
        );
        work.put("docs/.private/secret.md", "The invoice secret.\n");
        work.put("docs/image.png", [0x89, b'P', b'N', b'G']);
        #[cfg(unix)]
        {
            let link = |to: &str, from: &str| {
                std::os::unix::fs::symlink(work.0.join(to), work.0.join(from)).unwrap();
            };
            link("docs/terms.md", "docs/link.md");
            link("docs/sub", "docs/linked");
        }
    }

    fn counts(summary: &Value) -> [u64; 5] {
        ["documents", "added", "changed", "removed", "unchanged"]
            .map(|key| summary[key].as_u64().unwrap())
    }

    #[test]
    fn an_update_reads_only_the_changed_files() {
        let work = Work::new();
        docs(&work);
        let first = work.json(&["index", "docs", "--json"]);
        assert_eq!(first["schema"], "weavon.index");
        assert_eq!(first["schema_version"], "1.0");
        assert_eq!(first["index"], "docs/.weavon/index");
        assert_eq!(counts(&first), [3, 3, 0, 0, 0]);
        assert_eq!(first["failed"], Value::Array(Vec::new()));
        assert_eq!(
            counts(&work.json(&["index", "docs", "--json"])),
            [3, 0, 0, 0, 3]
        );
        work.put(
            "docs/sub/notes.txt",
            "Meeting notes\n\nThe invoice number is INV-22.\n",
        );
        assert_eq!(
            counts(&work.json(&["index", "docs", "--json"])),
            [3, 0, 1, 0, 2]
        );
        fs::remove_file(work.0.join("docs/terms.md")).unwrap();
        assert_eq!(
            work.ok(&["index", "docs"]),
            "The index of docs has 2 documents. 0 added, 0 changed, 1 removed, 2 unchanged.\n"
        );
        assert_eq!(
            counts(&work.json(&["index", "docs", "--rebuild", "--json"])),
            [2, 2, 0, 0, 0]
        );
    }

    #[test]
    fn a_broken_index_is_built_again() {
        let work = Work::new();
        docs(&work);
        work.ok(&["index", "docs"]);
        work.put("docs/.weavon/index/index.wvidx", "not an index");
        let output = work.run(&["index", "docs", "--json"]);
        assert!(output.status.success());
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(
            stderr.contains("is not valid, so weavon index builds it again"),
            "{stderr}"
        );
        let summary: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(counts(&summary), [3, 3, 0, 0, 0]);
    }

    #[test]
    fn grep_gives_the_address_of_the_best_block_of_each_document() {
        let work = Work::new();
        docs(&work);
        let fresh = work.ok(&["grep", "invoice", "docs"]);
        let lines: BTreeSet<&str> = fresh.lines().collect();
        assert_eq!(
            lines,
            BTreeSet::from([
                "docs/q%231 50%25.md#b2\tThe invoice of the quarter.",
                "docs/sub/notes.txt#b2\tThe invoice number is INV-1.",
                "docs/terms.md#b2\tPay the invoice in 30 days.",
            ])
        );
        let error = work.fails(&["grep", "invoice", "docs", "--index"], 6);
        assert!(error.contains("docs has no index. Run weavon index docs first."));
        work.ok(&["index", "docs"]);
        assert_eq!(work.ok(&["grep", "invoice", "docs", "--index"]), fresh);
        assert_eq!(
            work.ok(&["grep", "-i", "INVOICE", "docs", "--index"]),
            fresh
        );
        for line in fresh.lines() {
            let (address, text) = line.split_once('\t').unwrap();
            assert_eq!(work.ok(&["read", address]), format!("{text}\n"));
        }
        assert_eq!(
            work.ok(&["grep", "invoice", "docs", "--limit", "1"])
                .lines()
                .count(),
            1
        );
        work.fails(&["grep", "secret", "docs"], 1);
    }

    #[test]
    fn grep_finds_words_in_one_kind_of_block() {
        let work = Work::new();
        docs(&work);
        work.ok(&["index", "docs"]);
        assert_eq!(
            work.ok(&["grep", "payment", "docs", "--index", "--kind", "heading"]),
            "docs/terms.md#b1\tPayment terms\n"
        );
        work.fails(&["grep", "payment", "docs", "--index", "--kind", "body"], 1);
        let title = work.json(&["grep", "meeting", "docs", "--kind", "title", "--json"]);
        let hit = &title["hits"][0];
        assert_eq!(hit["address"], "docs/sub/notes.txt");
        assert_eq!(hit["kind"], "title");
        assert!(hit.get("part").is_none(), "{hit}");
        let error = work.fails(&["grep", "x", "docs", "--kind", "table"], 6);
        assert!(error.contains("--kind takes title, heading or body, not 'table'."));
    }

    #[test]
    fn grep_json_has_the_schema_and_each_field_of_a_hit() {
        let work = Work::new();
        docs(&work);
        let found = work.json(&["grep", "late fees", "docs", "--json"]);
        assert_eq!(found["schema"], "weavon.grep");
        assert_eq!(found["schema_version"], "1.0");
        assert_eq!(found["query"], "late fees");
        let hits = found["hits"].as_array().unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0]["address"], "docs/terms.md#b3");
        assert_eq!(hits[0]["path"], "docs/terms.md");
        assert_eq!(hits[0]["part"], "b3");
        assert_eq!(hits[0]["kind"], "body");
        assert_eq!(hits[0]["phrase"], true);
        assert!(hits[0]["score"].as_f64().unwrap() > 0.0);
        assert_eq!(hits[0]["text"], "Late fees apply after 45 days.");
        let none = work.run(&["grep", "nothing here", "docs", "--json"]);
        assert_eq!(none.status.code(), Some(1));
        let none: Value = serde_json::from_slice(&none.stdout).unwrap();
        assert_eq!(none["hits"], Value::Array(Vec::new()));
    }

    fn report() -> String {
        let mut text = String::from("# Report\n\n");
        for n in 1..=30 {
            text.push_str(&format!(
                "Paragraph {n} has a first sentence. It has a second sentence with more words.\n\n"
            ));
        }
        text
    }

    #[test]
    fn a_read_in_a_token_limit_is_the_same_each_time_and_tells_how_to_read_the_rest() {
        let work = Work::new();
        work.put("report.md", report());
        let args = ["read", "report.md", "--max-tokens", "60", "--json"];
        let first = work.ok(&args);
        assert_eq!(work.ok(&args), first);
        let read: Value = serde_json::from_str(&first).unwrap();
        assert_eq!(read["schema"], "weavon.read");
        assert_eq!(read["schema_version"], "1.0");
        assert_eq!(read["max_tokens"], 60);
        assert_eq!(read["complete"], false);
        assert!(read["tokens"].as_u64().unwrap() <= 60);
        let text = read["text"].as_str().unwrap();
        assert!(
            text.starts_with("## Report\n\nParagraph 1 has a first sentence. [rest omitted"),
            "{text}"
        );
        let omitted = read["omitted"].as_array().unwrap();
        assert!(!omitted.is_empty());
        for omission in omitted {
            let address = omission["address"].as_str().unwrap();
            assert!(text.contains(&format!("-> read {address}]")), "{address}");
            assert!(address.starts_with("report.md#b"), "{address}");
            assert!(!work.ok(&["read", address]).trim().is_empty());
        }
        let plain = work.ok(&["read", "report.md", "--max-tokens", "60"]);
        assert_eq!(plain, format!("{text}\n"));
        let whole = work.json(&["read", "report.md", "--json"]);
        assert_eq!(whole["complete"], true);
        assert!(whole.get("max_tokens").is_none());
        assert!(whole["text"].as_str().unwrap().contains("Paragraph 30 has"));
    }

    #[test]
    fn a_read_in_a_token_limit_keeps_the_first_and_last_rows_of_a_table() {
        let work = Work::new();
        let rows: String = (1..=40)
            .map(|row| format!("| Item {row} | {row}.00 |\n"))
            .collect();
        work.put(
            "prices.md",
            format!("# Prices\n\n| Item | Price |\n|---|---|\n{rows}"),
        );
        assert_eq!(
            work.ok(&["read", "prices.md", "--max-tokens", "40"]),
            "## Prices\n\nItem\tPrice\nItem 1\t1.00\n[38 rows omitted -> read prices.md#b2]\nItem 40\t40.00\n"
        );
    }

    #[test]
    fn a_read_of_a_part_gives_that_block_only() {
        let work = Work::new();
        work.put("report.md", report());
        assert_eq!(
            work.ok(&["read", "report.md#b2"]),
            "Paragraph 1 has a first sentence. It has a second sentence with more words.\n"
        );
        let error = work.fails(&["read", "report.md#b99"], 6);
        assert!(error.contains("report.md has no part b99 with text. Its parts are b1 to b31."));
        let output = work.run(&["read", "report.md", "--max-tokens", "2"]);
        assert!(output.stdout.is_empty());
        let note = String::from_utf8(output.stderr).unwrap();
        assert!(
            note.contains("2 tokens hold no part of report.md"),
            "{note}"
        );
    }

    fn json_in(script: &[u8]) -> Value {
        let text = std::str::from_utf8(script).unwrap();
        let start = text.find('{').unwrap();
        let end = text.rfind('}').unwrap();
        serde_json::from_str(&text[start..=end]).unwrap()
    }

    fn broken_links(vault: &BTreeMap<String, Vec<u8>>) -> Vec<String> {
        let ids = |page: &str| -> BTreeSet<String> {
            let text = String::from_utf8_lossy(&vault[page]);
            text.split("id=\"")
                .skip(1)
                .filter_map(|rest| rest.split_once('"').map(|(id, _)| id.to_owned()))
                .collect()
        };
        let mut broken = Vec::new();
        for (name, bytes) in vault.iter().filter(|(name, _)| name.ends_with(".html")) {
            let text = String::from_utf8_lossy(bytes);
            let base = name.rsplit_once('/').map_or("", |(dir, _)| dir);
            for attribute in ["href=\"", "src=\""] {
                for rest in text.split(attribute).skip(1) {
                    let link = rest.split_once('"').unwrap().0;
                    let target = link.split('#').next().unwrap();
                    let mut parts: Vec<&str> = Vec::new();
                    for part in base.split('/').chain(target.split('/')) {
                        match part {
                            ".." => {
                                parts.pop();
                            }
                            "" | "." => {}
                            part => parts.push(part),
                        }
                    }
                    if !vault.contains_key(&parts.join("/")) {
                        broken.push(format!("{name}: {link}"));
                    }
                }
            }
        }
        let meta = json_in(&vault["data/meta.js"]);
        let documents = meta["docs"].as_array().unwrap();
        for shard in 0..meta["shards"].as_u64().unwrap() {
            let name = format!("data/s/{shard:04}.js");
            let Some(bytes) = vault.get(&name) else {
                broken.push(name);
                continue;
            };
            for postings in json_in(bytes).as_object().unwrap().values() {
                for posting in postings.as_array().unwrap() {
                    let document = &documents[posting[0].as_u64().unwrap() as usize];
                    let page = document["page"].as_str().unwrap();
                    if !vault.contains_key(page) {
                        broken.push(page.to_owned());
                        continue;
                    }
                    let anchors = ids(page);
                    for block in posting[2].as_array().unwrap() {
                        if !anchors.contains(&format!("k{block}")) {
                            broken.push(format!("{page}#k{block}"));
                        }
                    }
                }
            }
        }
        broken
    }

    #[test]
    fn a_vault_is_the_same_for_the_same_folder_and_has_no_broken_link() {
        let work = Work::new();
        docs(&work);
        let output = work.run(&["build", "docs", "--to", "vault", "--output-dir", "v1"]);
        assert!(output.status.success());
        assert_eq!(
            String::from_utf8(output.stderr).unwrap(),
            "Wrote the vault of 3 documents to v1. Open v1/index.html in a browser.\n"
        );
        work.ok(&[
            "build",
            "docs",
            "--to=vault",
            "--output-dir",
            "v2",
            "--title",
            "Search",
        ]);
        let first = work.files("v1");
        assert_eq!(first, work.files("v2"));
        assert_eq!(
            first.keys().map(String::as_str).collect::<Vec<_>>(),
            [
                "data/meta.js",
                "data/s/0000.js",
                "docs/00001.html",
                "docs/00002.html",
                "docs/00003.html",
                "index.html",
                "vault.js",
            ]
        );
        assert_eq!(broken_links(&first), Vec::<String>::new());
        fs::remove_file(work.0.join("docs/terms.md")).unwrap();
        work.ok(&["build", "docs", "-t", "vault", "--output-dir", "v1"]);
        work.ok(&["build", "docs", "-tvault", "--output-dir", "v3"]);
        let second = work.files("v1");
        assert_eq!(second, work.files("v3"));
        assert!(!second.contains_key("docs/00003.html"));
        assert_eq!(broken_links(&second), Vec::<String>::new());
        let error = work.fails(&["build", "docs", "-t", "vault", "-t", "html"], 6);
        assert!(error.contains("--to vault writes only a vault, not 'html' too."));
        let error = work.fails(
            &["build", "docs", "--to", "vault", "--output-dir", "docs"],
            6,
        );
        assert!(
            error.contains("docs holds files that are not a vault."),
            "{error}"
        );
    }

    fn copy_folder(from: &Path, to: &Path) {
        fs::create_dir_all(to).unwrap();
        for entry in fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
        }
    }

    #[test]
    fn the_citation_graph_of_the_papers_has_each_edge_of_the_edge_list() {
        let work = Work::new();
        for folder in ["contracts", "papers"] {
            copy_folder(
                &Path::new(CITATIONS).join(folder),
                &work.0.join("corpus").join(folder),
            );
        }
        let want: BTreeSet<(String, String, String)> =
            fs::read_to_string(Path::new(CITATIONS).join("edges.tsv"))
                .unwrap()
                .lines()
                .skip(1)
                .map(|line| {
                    let mut cells = line.split('\t').map(str::to_owned);
                    (
                        cells.next().unwrap(),
                        cells.next().unwrap(),
                        cells.next().unwrap(),
                    )
                })
                .collect();
        let json = work.ok(&["inspect", "corpus", "--citations"]);
        assert_eq!(
            work.ok(&["inspect", "corpus", "--citations", "-t", "json"]),
            json
        );
        let graph: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(graph["schema"], "weavon.citations");
        assert_eq!(graph["schema_version"], "1.0");
        assert_eq!(graph["documents"].as_array().unwrap().len(), 52);
        let citations = graph["citations"].as_array().unwrap();
        let found: BTreeSet<(String, String, String)> = citations
            .iter()
            .map(|edge| {
                let text = |key: &str| edge[key].as_str().unwrap().to_owned();
                (text("from"), text("to"), text("by"))
            })
            .collect();
        assert_eq!(found, want);
        assert_eq!(citations.len(), want.len());
        for edge in citations {
            let place = &edge["place"];
            let address = place["locator"].as_str().unwrap();
            let block = work.ok(&["read", &format!("corpus/{address}")]);
            assert!(
                block.contains(place["text"].as_str().unwrap()),
                "{address}: {block}"
            );
        }
        let dot = work.ok(&["inspect", "corpus", "--citations", "--to", "dot"]);
        assert!(dot.starts_with("digraph citations {\n") && dot.ends_with("}\n"));
        for (from, to, by) in &want {
            assert!(dot.contains(&format!("  \"{from}\" -> \"{to}\" [label=\"{by}\"];\n")));
        }
        let references = graph["cross_references"].as_array().unwrap().len();
        assert_eq!(dot.matches(" -> ").count(), want.len() + references);
        assert_eq!(dot.matches('{').count(), dot.matches('}').count());
        for line in dot.lines().skip(1) {
            let line = line.trim();
            assert!(
                line == "}" || line.ends_with(';') || line.ends_with('{'),
                "{line}"
            );
        }
        work.ok(&[
            "inspect",
            "corpus",
            "--citations",
            "-t",
            "dot",
            "-o",
            "graph.dot",
        ]);
        assert_eq!(fs::read_to_string(work.0.join("graph.dot")).unwrap(), dot);
        let error = work.fails(&["inspect", "corpus", "--citations", "-t", "svg"], 6);
        assert!(error.contains("--citations writes json or dot, not 'svg'."));
    }

    #[test]
    fn a_schema_gives_each_number_with_its_evidence_and_invents_no_field() {
        let work = Work::new();
        work.put(
            "invoice.md",
            "Invoice INV-2041\n\nInvoice number: INV-2041\n\nTotal: 1,234.50 EUR\n\nDue in 30 days.\n",
        );
        work.put(
            "invoice.json",
            r#"{"type":"object","properties":{"invoice_number":{"type":"string"},"total":{"type":"number"},"tax":{"type":"number"}},"required":["total","tax"]}"#,
        );
        let args = ["extract", "invoice.md", "--schema", "invoice.json"];
        let first = work.ok(&args);
        assert_eq!(
            work.ok(&["extract", "--schema=invoice.json", "invoice.md"]),
            first
        );
        assert_eq!(
            first,
            concat!(
                r#"{"schema":"weavon.fields","schema_version":"1.0","#,
                r#""data":{"invoice_number":"INV-2041","total":1234.5},"#,
                r#""evidence":[{"pointer":"/invoice_number","value":"INV-2041","locator":"invoice.md#b2","span":[16,24],"text":"INV-2041"},"#,
                r#"{"pointer":"/total","value":1234.5,"locator":"invoice.md#b3","span":[7,19],"text":"1,234.50 EUR"}],"#,
                r#""missing_required":["/tax"],"conflicts":[]}"#,
                "\n"
            )
        );
        work.ok(&[
            "extract",
            "invoice.md",
            "--schema",
            "invoice.json",
            "-o",
            "out.json",
        ]);
        assert_eq!(fs::read_to_string(work.0.join("out.json")).unwrap(), first);
        work.put("bad.json", r#"{"type":"#);
        let error = work.fails(&["extract", "invoice.md", "--schema", "bad.json"], 6);
        assert!(
            error.contains("bad.json is not a schema that weavon reads."),
            "{error}"
        );
    }

    #[test]
    fn the_help_lists_the_search_commands_and_each_job_has_its_help() {
        let work = Work::new();
        let help = work.ok(&["--help"]);
        assert!(help.contains("  Search:\n    index "), "{help}");
        for (args, first) in [
            (&["index", "--help"][..], "Usage: weavon index [DIR]"),
            (&["grep", "-h"], "Usage: weavon grep QUERY [DIR]"),
            (&["read", "--help"], "Usage: weavon read INPUT[#PART]"),
            (
                &["build", "d", "--to", "vault", "--help"],
                "Usage: weavon build DIR --to vault",
            ),
            (
                &["inspect", "--citations", "-h"],
                "Usage: weavon inspect DIR --citations",
            ),
            (
                &["extract", "--schema", "s", "--help"],
                "Usage: weavon extract INPUT --schema",
            ),
        ] {
            assert!(work.ok(args).starts_with(first), "{args:?}");
        }
        assert!(
            work.ok(&["build", "--help"])
                .starts_with("Usage: weavon build [INPUTS...]")
        );
    }
}
