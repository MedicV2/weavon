//! Tests for oracle output that holds a script of Pandoc. The repository
//! stores only the SHA-256 and the length of such output (`src/digests.json`,
//! from `tools/digests.py`), never its text.

use weavon_core::shared::sha256_hex;
use weavon_core::{Context, HtmlMathMethod, ObfuscationMethod, WriterOptions};
use weavon_templates::{Template, Val};

use crate::Version;
use crate::html::write;

/// Short pieces of the two scripts. `concat!` keeps them out of this file.
const MARKERS: [&str; 2] = [concat!("document", ".write("), concat!("katex", ".render(")];

/// The one permitted place of a marker: the `KATEX_SCRIPT_BODY` literal (ADR 37, decision D7).
const PERMITTED: (&str, &str) = ("standalone.rs", concat!("katex", ".render("));

fn options(case: &serde_json::Value) -> WriterOptions {
    let opts = &case["opts"];
    let mut options = WriterOptions::default();
    if opts["email"].as_str() == Some("javascript") {
        options.email_obfuscation = ObfuscationMethod::JavascriptObfuscation;
    }
    if let Some(url) = opts["katex"].as_str() {
        options.html_math_method = HtmlMathMethod::KaTex(url.into());
    }
    for (key, value) in opts["variables"].as_object().into_iter().flatten() {
        options
            .variables
            .insert(key.clone(), Val::text(value.as_str().unwrap_or_default()));
    }
    if let Some(source) = case["template"].as_str() {
        let mut load = |_: &str| -> Result<String, &str> { Err("no partial") };
        options.template = Some(Template::compile("probe", source, 64, &mut load).unwrap());
    }
    options
}

#[test]
fn the_writer_output_has_the_oracle_digests() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/digests.json");
    let data: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let cases = data["cases"].as_array().unwrap();
    assert!(cases.len() >= 6, "only {} cases", cases.len());
    let mut failures = Vec::new();
    for case in cases {
        let doc = weavon_ast::json::from_json(case["doc"].as_str().unwrap()).unwrap();
        let version = match case["format"].as_str().unwrap() {
            "html4" => Version::Html4,
            _ => Version::Html5,
        };
        let output = write(&doc, &options(case), &mut Context::pure(), version).unwrap();
        let equal = sha256_hex(output.as_bytes()) == case["sha256"].as_str().unwrap()
            && output.len() as u64 == case["length"].as_u64().unwrap();
        // A known divergence must still differ: when it is equal, remove the mark.
        if equal == case["known"].is_string() {
            failures.push(case["id"].as_str().unwrap().to_owned());
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// No stored file of the crate and of the suite `html-writer` holds a piece
/// of the e-mail script or of the KaTeX loader script.
#[test]
fn no_stored_file_holds_a_script_of_pandoc() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let dirs = [
        root.to_path_buf(),
        root.join("../../conformance/cases/html-writer"),
        root.join("../../conformance/expected/html-writer"),
    ];
    let mut files = Vec::new();
    let mut pending: Vec<std::path::PathBuf> = dirs.to_vec();
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if name.starts_with("._") || name.starts_with('.') || name == "target" {
                continue;
            }
            if path.is_dir() {
                pending.push(path);
            } else {
                files.push((name, path));
            }
        }
    }
    assert!(files.len() >= 40, "only {} files", files.len());
    let mut found = Vec::new();
    for (name, path) in &files {
        let text = String::from_utf8_lossy(&std::fs::read(path).unwrap()).into_owned();
        for marker in MARKERS {
            let count = text.matches(marker).count();
            let permitted = usize::from((name.as_str(), marker) == PERMITTED);
            if count != permitted {
                found.push(format!("{} {marker} {count}", path.display()));
            }
        }
    }
    assert!(found.is_empty(), "{found:#?}");
}

#[test]
fn katex_indented_template_keeps_inner_script_lines_flush() {
    let doc = weavon_ast::json::from_json(
        r#"{"pandoc-api-version":[1,23,1,2],"meta":{},"blocks":[{"t":"Para","c":[{"t":"Math","c":[{"t":"InlineMath"},"x"]}]}]}"#,
    )
    .unwrap();
    let mut load = |_: &str| -> Result<String, &str> { Err("no partial") };
    let mut opts = WriterOptions::default();
    opts.html_math_method =
        HtmlMathMethod::KaTex("https://cdn.jsdelivr.net/npm/katex@0.16.21/dist/".into());
    opts.template = Some(Template::compile("probe", "  $math$\n", 64, &mut load).unwrap());
    let output = write(&doc, &opts, &mut Context::pure(), Version::Html5).unwrap();
    assert_eq!(output.len(), 682);
    assert_eq!(
        sha256_hex(output.as_bytes()),
        "7d12fd04809324636087bc82041c34fb4efb7452733814e3e38a5e6b7d975e03",
    );
}

#[test]
fn a_javascript_email_gives_no_duplicate_warning() {
    let doc = weavon_ast::json::from_json(
        r#"{"pandoc-api-version":[1,23,1,2],"meta":{},"blocks":[{"t":"Para","c":[{"t":"Link","c":[["",[],[["k","1"],["k","2"]]],[{"t":"Str","c":"m"}],["mailto:m@x.org",""]]}]}]}"#,
    )
    .unwrap();
    let mut options = WriterOptions::default();
    options.email_obfuscation = ObfuscationMethod::JavascriptObfuscation;
    let mut context = Context::pure();
    write(&doc, &options, &mut context, Version::Html5).unwrap();
    let log: Vec<_> = context
        .log()
        .iter()
        .map(|message| message.render())
        .collect();
    assert_eq!(log, Vec::<weavon_ast::Text>::new());
}

#[test]
fn sha256_gives_the_standard_test_vectors() {
    assert_eq!(
        sha256_hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
        "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
    );
}
