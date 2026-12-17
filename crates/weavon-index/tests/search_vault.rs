//! The offline search vault: exact term lookup across 1,000 documents,
//! escaping of hostile text, and files that load nothing from a network.
//! `tools/check_vault.mjs` runs the same queries through `vault.js`.

#![allow(clippy::unwrap_used, reason = "a failed step stops the test")]

mod common;

use std::collections::BTreeSet;

use weavon_ast::json::{JsonKind, JsonTape, JsonValue, parse_value};
use weavon_core::CancelToken;
use weavon_index::{IndexConfig, IndexError, Interrupt, Vault, VaultOptions, fold};

fn file<'a>(vault: &'a Vault, path: &str) -> &'a str {
    let file = vault.files.iter().find(|file| file.path == path).unwrap();
    std::str::from_utf8(&file.bytes).unwrap()
}

fn json_of<'a>(script: &'a str, prefix: &str, suffix: &str) -> JsonTape<'a> {
    let body = script
        .strip_prefix(prefix)
        .unwrap()
        .strip_suffix(suffix)
        .unwrap();
    parse_value(body, 64).unwrap()
}

fn number(value: JsonValue<'_>) -> usize {
    let text = match value.kind() {
        JsonKind::Number(text) => Some(text),
        _ => None,
    };
    text.unwrap().parse().unwrap()
}

fn fnv1a(term: &str) -> u32 {
    term.bytes().fold(0x811C_9DC5, |hash: u32, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    })
}

fn vault_of(texts: &[(&str, &str)], options: &VaultOptions) -> Vault {
    let index = common::build_index(&IndexConfig::default(), texts);
    Vault::build(&index, options, &Interrupt::none()).unwrap()
}

#[test]
fn each_term_finds_the_documents_that_hold_it() {
    let texts = common::vault_corpus();
    assert_eq!(texts.len(), 1000);
    let pairs: Vec<(&str, &str)> = texts
        .iter()
        .map(|(p, t)| (p.as_str(), t.as_str()))
        .collect();
    let options = VaultOptions {
        terms_per_shard: 512,
        ..VaultOptions::default()
    };
    let vault = vault_of(&pairs, &options);
    let meta = json_of(
        file(&vault, "data/meta.js"),
        "window.WEAVON_VAULT_META = ",
        ";\n",
    );
    let shards = number(meta.root().lookup("shards").unwrap()) as u32;
    assert!(shards > 1);
    let docs: Vec<String> = meta
        .root()
        .lookup("docs")
        .unwrap()
        .items()
        .map(|doc| doc.lookup("path").unwrap().as_str().unwrap().to_owned())
        .collect();
    let queries = common::vault_queries(&texts, 100, 0x0005_EA4C);
    let mut right = 0;
    for (query, want) in &queries {
        let term = fold(query);
        let shard = fnv1a(&term) % shards;
        let path = format!("data/s/{shard:04}.js");
        let script = file(&vault, &path);
        let tape = json_of(script, &format!("WEAVON_VAULT_SHARD({shard}, "), ");\n");
        let mut found: Vec<String> = tape
            .root()
            .lookup(&term)
            .map(|postings| {
                postings
                    .items()
                    .map(|posting| docs[number(posting.items().next().unwrap())].clone())
                    .collect()
            })
            .unwrap_or_default();
        found.sort();
        assert!(!want.is_empty(), "{query}");
        if &found == want {
            right += 1;
        } else {
            eprintln!("{query:?}: found {} want {}", found.len(), want.len());
        }
    }
    println!(
        "vault lookup: {right}/{} queries give the expected documents",
        queries.len()
    );
    assert_eq!(right, queries.len());
}

const HOSTILE: &[(&str, &str)] = &[
    (
        "x/script.txt",
        "<script>alert(1)</script>\n\nA \"quoted\" body with </script><script>alert(2)</script> and 'single' marks.\n",
    ),
    (
        "x/attribute.txt",
        "Attribute test\n\n\"><img src=x onerror=alert(3)> & <a href=\"https://evil.example/\">link</a>\n\n# <b onclick=alert(4)>Heading</b>\n\nLine\u{2028}separator and javascript:alert(5) and \u{2029} too.\n",
    ),
];

#[test]
fn hostile_text_stays_text() {
    let vault = vault_of(
        HOSTILE,
        &VaultOptions {
            title: "<Vault> & \"Co\"".to_owned(),
            ..VaultOptions::default()
        },
    );
    for file in &vault.files {
        let text = std::str::from_utf8(&file.bytes).unwrap();
        if file.path.ends_with(".html") {
            for needle in [
                "<script>alert",
                "<img",
                "<b ",
                "<a href=\"https",
                "onerror=alert(3)>",
            ] {
                assert!(!text.contains(needle), "{} holds {needle}", file.path);
            }
            assert!(text.contains("<meta http-equiv=\"Content-Security-Policy\""));
        } else if file.path.starts_with("data/") {
            for needle in ['<', '>', '&', '\u{2028}', '\u{2029}'] {
                assert!(!text.contains(needle), "{} holds {needle:?}", file.path);
            }
        }
    }
    let page = file(&vault, "docs/00001.html");
    assert!(
        page.contains("&lt;b onclick=alert(4)&gt;Heading&lt;/b&gt;"),
        "{page}"
    );
    assert!(page.contains("&quot;&gt;&lt;img src=x onerror=alert(3)&gt; &amp; &lt;a href=&quot;https://evil.example/&quot;&gt;"));
    let page = file(&vault, "docs/00002.html");
    assert!(page.contains("<title>&lt;script&gt;alert(1)&lt;/script&gt;</title>"));
    assert!(file(&vault, "index.html").contains("<h1>&lt;Vault&gt; &amp; &quot;Co&quot;</h1>"));
    let meta = json_of(
        file(&vault, "data/meta.js"),
        "window.WEAVON_VAULT_META = ",
        ";\n",
    );
    let title = meta
        .root()
        .lookup("docs")
        .unwrap()
        .items()
        .nth(1)
        .unwrap()
        .lookup("title")
        .unwrap();
    assert_eq!(title.as_str(), Some("<script>alert(1)</script>"));
}

#[test]
fn no_file_loads_from_a_network() {
    let vault = vault_of(HOSTILE, &VaultOptions::default());
    for file in &vault.files {
        let text = std::str::from_utf8(&file.bytes).unwrap();
        for attribute in ["src=\"", "href=\""] {
            for (at, _) in text.match_indices(attribute) {
                let value = &text[at + attribute.len()..];
                let value = &value[..value.find('"').unwrap()];
                let relative = !value.contains(':') && !value.starts_with("//");
                assert!(relative, "{} links {value}", file.path);
            }
        }
    }
    let script = file(&vault, "vault.js");
    for needle in [
        "innerHTML",
        "outerHTML",
        "insertAdjacentHTML",
        "document.write",
        "eval(",
        "new Function",
        "fetch(",
        "XMLHttpRequest",
        "http:",
        "https:",
    ] {
        assert!(!script.contains(needle), "vault.js holds {needle}");
    }
    let page = file(&vault, "index.html");
    assert_eq!(page.matches("<script").count(), 2);
    assert!(page.contains("<script src=\"data/meta.js\"></script>"));
    assert!(page.contains("<script src=\"vault.js\"></script>"));
}

#[test]
fn each_block_has_an_anchor_on_its_page() {
    let texts = common::vault_corpus();
    let (path, text) = texts
        .iter()
        .find(|(path, _)| path.starts_with("contracts/"))
        .unwrap();
    let vault = vault_of(&[(path, text)], &VaultOptions::default());
    let page = file(&vault, "docs/00001.html");
    let document = common::extract_text(text);
    assert!(page.contains("<section id=\"k0\"><h1>"));
    for (number, block) in (1..).zip(&document.blocks) {
        let tag = if block.kind == weavon_index::BlockKind::Heading {
            "h2"
        } else {
            "p"
        };
        let escaped = block
            .text
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\'', "&#39;");
        assert!(
            page.contains(&format!(
                "<section id=\"k{number}\"><{tag}>{escaped}</{tag}></section>"
            )),
            "block {number}"
        );
    }
}

#[test]
fn the_same_index_gives_the_same_files() {
    let texts = common::vault_corpus();
    let pairs: Vec<(&str, &str)> = texts
        .iter()
        .take(200)
        .map(|(p, t)| (p.as_str(), t.as_str()))
        .collect();
    let index = common::build_index(&IndexConfig::default(), &pairs);
    let first = Vault::build(&index, &VaultOptions::default(), &Interrupt::none()).unwrap();
    let again = Vault::build(&index, &VaultOptions::default(), &Interrupt::none()).unwrap();
    assert_eq!(first, again);
    let paths: BTreeSet<&str> = first.files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(paths.len(), first.files.len());
    assert_eq!(
        paths
            .iter()
            .filter(|path| path.starts_with("docs/"))
            .count(),
        200
    );
}

#[test]
fn a_cancelled_interrupt_stops_the_build() {
    let texts = common::vault_corpus();
    let pairs: Vec<(&str, &str)> = texts
        .iter()
        .take(20)
        .map(|(p, t)| (p.as_str(), t.as_str()))
        .collect();
    let index = common::build_index(&IndexConfig::default(), &pairs);
    let token = CancelToken::new();
    token.cancel();
    let result = Vault::build(
        &index,
        &VaultOptions::default(),
        &Interrupt::none().with_cancel(token),
    );
    assert!(matches!(result, Err(IndexError::Cancelled)));
}
