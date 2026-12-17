//! The module gives the results of the Rust program for each file of
//! `crates/weavon-c/tests/parity/`.

#![allow(
    clippy::unwrap_used,
    reason = "a failed step stops the test with a panic"
)]

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use weavon_wasm::api::{self, WasmOutput};

const FIXTURES: [(&str, &str); 4] = [
    ("notes.md", "markdown"),
    ("page.html", "html"),
    ("table.csv", "csv"),
    ("report.docx", "docx"),
];

fn parity_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../weavon-c/tests/parity")
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for group in bytes.chunks(3) {
        let n = group
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..=group.len() {
            out.push(char::from(ALPHABET[(n >> (18 - 6 * i) & 63) as usize]));
        }
    }
    while !out.len().is_multiple_of(4) {
        out.push('=');
    }
    out
}

fn ok(output: &WasmOutput) -> String {
    let text = String::from_utf8(output.data.clone()).unwrap();
    assert!(output.is_ok(), "{text}");
    text
}

fn call(operation: fn(&[u8]) -> WasmOutput, request: &Value) -> Value {
    serde_json::from_str(&ok(&operation(request.to_string().as_bytes()))).unwrap()
}

#[test]
fn the_module_gives_the_results_of_the_rust_program() {
    let version = format!("weavon-{}/", weavon::WEAVON_VERSION);
    let mut compared = 0;
    for (fixture, format) in FIXTURES {
        if weavon::formats::reader_with_mode(format, weavon::CompatMode::Native).is_none() {
            continue;
        }
        let path = parity_dir()
            .join("expected")
            .join(format!("{fixture}.json"));
        let expected = std::fs::read_to_string(path)
            .unwrap()
            .replace("weavon-VERSION/", &version);
        let expected: Value = serde_json::from_str(&expected).unwrap();
        let input = base64(&std::fs::read(parity_dir().join(fixture)).unwrap());
        let document = json!({ "input_base64": input, "source": fixture });
        let mut addressed = document.clone();
        addressed["address"] = expected["address"].clone();
        let mut chunked = document.clone();
        chunked["max_tokens"] = expected["chunk_options"]["max_tokens"].clone();
        chunked["overlap_tokens"] = expected["chunk_options"]["overlap_tokens"].clone();
        let chunks: Vec<Value> = ok(&api::chunk(chunked.to_string().as_bytes()))
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let actual = [
            ("inspect", call(api::inspect, &document)),
            ("extract", call(api::extract, &document)),
            ("extract_address", call(api::extract, &addressed)),
            ("check", call(api::check, &document)),
            ("chunks", Value::from(chunks)),
        ];
        for (member, value) in actual {
            assert_eq!(
                value, expected[member],
                "{fixture} {member} differs; after an intended change, run crates/weavon-c/tools/record_parity.py"
            );
        }
        compared += 1;
    }
    assert!(compared >= 2, "no fixture ran");
}
