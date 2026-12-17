//! Host tests of the document tools of `weavon-wasm` and of the read
//! settings of `chunk`.

#![allow(
    clippy::unwrap_used,
    reason = "a failed step stops the test with a panic"
)]

use serde_json::{Value, json};
use weavon_wasm::api::{self, CODE_INVALID_ARG, WasmOutput};

const DOC: &str = "# Title\n\nSome text.\n\n- item\n";
const DOC_SHA256: &str = "390d5a7f4740a03dae9bfce653f603c14b3ba89f091d98feb9eba3d74c8be139";

fn request(value: &Value) -> Vec<u8> {
    value.to_string().into_bytes()
}

fn text(output: &WasmOutput) -> String {
    String::from_utf8(output.data.clone()).unwrap()
}

fn ok(output: &WasmOutput) -> String {
    assert!(output.is_ok(), "{}", text(output));
    text(output)
}

fn json_of(output: &WasmOutput) -> Value {
    serde_json::from_str(&ok(output)).unwrap()
}

fn error(output: &WasmOutput) -> String {
    assert_eq!(output.code, CODE_INVALID_ARG, "{}", text(output));
    let value: Value = serde_json::from_slice(&output.data).unwrap();
    value["error"].as_str().unwrap().to_owned()
}

fn revision(source: &str, sha256: &str) -> Value {
    json!({
        "source": source,
        "source_sha256": sha256,
        "analysis_id": format!("weavon-{}/blocks", weavon::WEAVON_VERSION),
    })
}

#[test]
fn inspect_gives_each_top_level_block_an_address() {
    let output = api::inspect(&request(&json!({
        "input": DOC, "from": "markdown", "source": "notes.md",
    })));
    let expected = format!(
        concat!(
            r#"{{"format":"markdown","blocks":3,"metadata":[],"#,
            r#""outline":[{{"level":1,"id":"title","text":"Title","address":"notes.md#b1"}}],"#,
            r#""revision":{{"source":"notes.md","source_sha256":"{}","analysis_id":"weavon-{}/blocks"}},"#,
            r#""parts":[{{"kind":"Header","address":"notes.md#b1"}},"#,
            r#"{{"kind":"Para","address":"notes.md#b2"}},"#,
            r#"{{"kind":"BulletList","address":"notes.md#b3"}}]}}"#
        ),
        DOC_SHA256,
        weavon::WEAVON_VERSION
    );
    assert_eq!(ok(&output), expected);
}

#[test]
fn inspect_reads_base64_input_and_names_an_unnamed_source_with_a_dash() {
    let output = api::inspect(&request(&json!({ "input_base64": "IyBUaXRsZQo=" })));
    let value = json_of(&output);
    assert_eq!(value["format"], "markdown");
    assert_eq!(value["revision"]["source"], "-");
    assert_eq!(value["parts"][0]["address"], "-#b1");
}

#[test]
fn extract_gives_the_whole_text_or_one_block() {
    let base = json!({ "input": DOC, "from": "markdown", "source": "notes.md" });
    let whole = json_of(&api::extract(&request(&base)));
    assert_eq!(whole["text"], DOC);
    assert_eq!(whole["address"], "notes.md");
    assert_eq!(whole["truncated"], false);
    assert_eq!(whole["revision"], revision("notes.md", DOC_SHA256));
    let mut one = base.clone();
    one["address"] = json!("notes.md#b2");
    let block = json_of(&api::extract(&request(&one)));
    assert_eq!(block["text"], "Some text.");
    assert_eq!(block["address"], "notes.md#b2");
    one["address"] = json!("other.md#b2");
    assert_eq!(
        error(&api::extract(&request(&one))),
        "the address `other.md#b2` names another file"
    );
}

#[test]
fn extract_caps_the_tokens_and_can_add_an_envelope() {
    let long = "word ".repeat(400);
    let capped = json_of(&api::extract(&request(&json!({
        "input": long, "from": "markdown", "tokens": 20,
    }))));
    assert_eq!(capped["truncated"], true);
    assert!(capped["tokens"].as_u64().unwrap() <= 20, "{capped}");
    let wrapped = json_of(&api::extract(&request(&json!({
        "input": DOC, "from": "markdown", "source": "notes.md", "address": "b2", "envelope": true,
    }))));
    let wrapped = wrapped["text"].as_str().unwrap();
    assert!(wrapped.starts_with("<<<"), "{wrapped}");
    assert!(
        wrapped.contains(&format!(" sha256=\"{DOC_SHA256}\"")),
        "{wrapped}"
    );
    assert!(wrapped.contains("\nSome text.\n"), "{wrapped}");
}

#[test]
fn check_gives_each_finding_its_block_address() {
    let value = json_of(&api::check(&request(&json!({
        "input": "# Intro\n\nSee [the start](#intor).\n", "from": "markdown", "source": "notes.md",
    }))));
    let findings = value["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 1, "{value}");
    assert_eq!(findings[0]["code"], "W005");
    assert_eq!(findings[0]["address"], "notes.md#b2");
    assert_eq!(findings[0]["fix"]["replace"], "#intro");
}

#[test]
fn the_document_tools_reject_fields_of_another_tool() {
    let message = error(&api::inspect(&request(
        &json!({ "input": DOC, "address": "b1" }),
    )));
    assert!(message.contains("unknown field `address`"), "{message}");
    let message = error(&api::check(&request(
        &json!({ "input": DOC, "input_base64": "YQ==" }),
    )));
    assert_eq!(message, "give input or input_base64, not both.");
}

#[test]
fn chunk_reads_base64_input_with_a_source_name() {
    let input = "# One\n\nAlpha beta.\n\n# Two\n\nGamma delta.\n";
    let from_text = ok(&api::chunk(&request(
        &json!({ "input": input, "max_tokens": 64 }),
    )));
    let from_base64 = ok(&api::chunk(&request(&json!({
        "input_base64": "IyBPbmUKCkFscGhhIGJldGEuCgojIFR3bwoKR2FtbWEgZGVsdGEuCg==",
        "source": "notes.md",
        "max_tokens": 64,
    }))));
    assert_eq!(from_base64, from_text);
}
