//! Helpers of the tests of a plugin. These are a short text outline of the
//! Pandoc JSON output, and a run of the release WebAssembly module in the plugin host
//! of Weavon, `weavon_wasm_filter`, with `PluginLimits::restricted()`.

#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "a test helper stops the test at a failed step"
)]

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use weavon_ast::json::{from_json, parse_value, write_json};
use weavon_ast::{Attr, Block, Inline, MetaValue};
use weavon_core::byte_source::SliceSource;
use weavon_core::pack::{
    PackBuilder, PackIndex, PackKind, PackLimits, PackName, PluginDescriptor, RootKeyRing,
    SigningKey, verify_pack,
};
use weavon_core::{Context, PureHost};
use weavon_wasm_filter::{PluginError, PluginLimits, run_plugin_to_writer_with_context};

fn attr_text(attr: &Attr) -> String {
    let mut text = String::new();
    for class in &attr.classes {
        text.push('.');
        text.push_str(class);
    }
    if !attr.id.is_empty() {
        text.push('#');
        text.push_str(&attr.id);
    }
    for (key, value) in &attr.attributes {
        text.push_str(&format!("[{key}={value}]"));
    }
    text
}

/// A short text of `inlines`. It has `[b:x]` for strong text, `[i:x]` for
/// emphasis, `[text](url)` for a link, and `<br>` for a line break.
pub fn inline_text(inlines: &[Inline]) -> String {
    inlines
        .iter()
        .map(|inline| match inline {
            Inline::Str(text) => text.to_string(),
            Inline::Space => " ".to_owned(),
            Inline::SoftBreak => "\\n".to_owned(),
            Inline::LineBreak => "<br>".to_owned(),
            Inline::Strong(inner) => format!("[b:{}]", inline_text(inner)),
            Inline::Emph(inner) => format!("[i:{}]", inline_text(inner)),
            Inline::Underline(inner) => format!("[u:{}]", inline_text(inner)),
            Inline::Strikeout(inner) => format!("[s:{}]", inline_text(inner)),
            Inline::Superscript(inner) => format!("[sup:{}]", inline_text(inner)),
            Inline::Subscript(inner) => format!("[sub:{}]", inline_text(inner)),
            Inline::Code(code) => format!("`{}`", code.1),
            Inline::Link(link) => format!("[{}]({})", inline_text(&link.1), link.2.url),
            Inline::Image(image) => format!("![{}]({})", inline_text(&image.1), image.2.url),
            Inline::Span(span) => format!("[span{}:{}]", attr_text(&span.0), inline_text(&span.1)),
            Inline::Note(blocks) => {
                let mut lines = Vec::new();
                block_lines(blocks, "", &mut lines);
                format!("[note:{}]", lines.join(" | "))
            }
            other => format!("{other:?}"),
        })
        .collect()
}

fn cells_text(cells: &[weavon_ast::Cell]) -> String {
    let cells: Vec<String> = cells
        .iter()
        .map(|cell| {
            let mut lines = Vec::new();
            block_lines(&cell.content, "", &mut lines);
            lines.join(" ").replace("plain: ", "")
        })
        .collect();
    cells.join(" | ")
}

fn block_lines(blocks: &[Block], prefix: &str, lines: &mut Vec<String>) {
    for block in blocks {
        match block {
            Block::Para(inlines) => lines.push(format!("{prefix}para: {}", inline_text(inlines))),
            Block::Plain(inlines) => lines.push(format!("{prefix}plain: {}", inline_text(inlines))),
            Block::Header(header) => lines.push(format!(
                "{prefix}h{}{}: {}",
                header.0,
                attr_text(&header.1),
                inline_text(&header.2)
            )),
            Block::Div(div) => block_lines(
                &div.1,
                &format!("{prefix}div{}> ", attr_text(&div.0)),
                lines,
            ),
            Block::BlockQuote(inner) => block_lines(inner, &format!("{prefix}> "), lines),
            Block::BulletList(items) => {
                for item in items {
                    block_lines(item, &format!("{prefix}- "), lines);
                }
            }
            Block::OrderedList(list) => {
                for (number, item) in (list.0.start..).zip(&list.1) {
                    block_lines(item, &format!("{prefix}{number}. "), lines);
                }
            }
            Block::DefinitionList(entries) => {
                for (term, definitions) in entries {
                    lines.push(format!("{prefix}term: {}", inline_text(term)));
                    for definition in definitions {
                        block_lines(definition, &format!("{prefix}: "), lines);
                    }
                }
            }
            Block::Table(table) => {
                let rows = table.head.rows.iter().map(|row| ("th", row));
                let body = table.bodies.iter().flat_map(|body| &body.body);
                for (kind, row) in rows.chain(body.map(|row| ("td", row))) {
                    let line = format!("{prefix}{kind}: {}", cells_text(&row.cells));
                    lines.push(line.trim_end().to_owned());
                }
            }
            Block::CodeBlock(code) => {
                lines.push(format!("{prefix}code: {}", code.1.replace('\n', "\\n")));
            }
            Block::HorizontalRule => lines.push(format!("{prefix}hr")),
            other => lines.push(format!("{prefix}{other:?}")),
        }
    }
}

fn meta_text(value: &MetaValue) -> String {
    match value {
        MetaValue::MetaInlines(inlines) => inline_text(inlines),
        MetaValue::MetaString(text) => text.to_string(),
        MetaValue::MetaList(items) => {
            let items: Vec<String> = items.iter().map(meta_text).collect();
            format!("[{}]", items.join("; "))
        }
        other => format!("{other:?}"),
    }
}

/// The outline of a Pandoc JSON document, with one line for each metadata
/// field, and one line for each block, list item, or table row. The
/// output must be the canonical JSON of its document.
pub fn canonical_outline(output: &[u8]) -> String {
    let text = std::str::from_utf8(output).expect("the output is UTF-8");
    let doc = from_json(text).expect("the output is Pandoc JSON");
    let mut canonical = Vec::new();
    write_json(&doc, &mut canonical).expect("the document writes");
    assert_eq!(
        String::from_utf8_lossy(&canonical),
        text,
        "the output is the canonical JSON of its document"
    );
    let mut lines: Vec<String> = doc
        .meta
        .0
        .iter()
        .map(|(key, value)| format!("meta {key}: {}", meta_text(value)))
        .collect();
    block_lines(&doc.blocks, "", &mut lines);
    lines.join("\n")
}

/// The release WebAssembly module of a plugin.
pub struct Module {
    /// The file name of the module.
    pub file_name: String,
    /// The bytes of the module.
    pub bytes: Vec<u8>,
}

fn wasm_artifact(messages: &[u8]) -> PathBuf {
    let messages = std::str::from_utf8(messages).expect("Cargo prints UTF-8");
    let mut modules = messages
        .lines()
        .filter_map(|line| parse_value(line, 64).ok())
        .filter_map(|tape| {
            let root = tape.root();
            if root.lookup("reason")?.as_str()? != "compiler-artifact" {
                return None;
            }
            root.lookup("filenames")?
                .items()
                .filter_map(|file| file.as_str())
                .find(|file| file.ends_with(".wasm"))
                .map(PathBuf::from)
        });
    let module = modules.next().expect("Cargo builds a .wasm file");
    assert_eq!(modules.next(), None, "Cargo builds one .wasm file");
    module
}

/// Builds the release module of the package `package` for
/// `wasm32-unknown-unknown` once for each test program, in the target
/// folder of the test program.
pub fn module(package: &str) -> &'static Module {
    static MODULE: OnceLock<(String, Module)> = OnceLock::new();
    let (built, module) = MODULE.get_or_init(|| {
        let exe = std::env::current_exe().expect("the test knows its path");
        let target_dir: PathBuf = exe
            .ancestors()
            .nth(3)
            .expect("target/PROFILE/deps/TEST")
            .into();
        let manifest = concat!(env!("CARGO_MANIFEST_DIR"), "/../Cargo.toml");
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let build = Command::new(cargo)
            .args([
                "build",
                "--release",
                "--target",
                "wasm32-unknown-unknown",
                "-p",
                package,
                "--message-format=json-render-diagnostics",
            ])
            .arg("--manifest-path")
            .arg(manifest)
            .arg("--target-dir")
            .arg(&target_dir)
            .stderr(Stdio::inherit())
            .output()
            .expect("cargo starts");
        assert!(build.status.success(), "the release module builds");
        let path = wasm_artifact(&build.stdout);
        let module = Module {
            file_name: path
                .file_name()
                .and_then(|name| name.to_str())
                .expect("the module has a file name")
                .to_owned(),
            bytes: std::fs::read(&path).expect("the release module exists"),
        };
        (package.to_owned(), module)
    });
    assert_eq!(built, package, "one test program tests one package");
    module
}

/// Runs `module` on `input` with `PluginLimits::restricted()`, and gives
/// the fuel that the run used, or its error, and the output.
pub fn run(module: &Module, input: &[u8]) -> (Result<u64, PluginError>, Vec<u8>) {
    let context = Context::new(Box::new(PureHost::sandboxed()));
    let mut output = Vec::new();
    let result = run_plugin_to_writer_with_context(
        &module.bytes,
        &SliceSource(input),
        &mut output,
        &PluginLimits::restricted(),
        &context,
    );
    (result.map(|stats| stats.fuel_used), output)
}

/// The outline of the output of `module` for `input`. The run must succeed.
pub fn convert(module: &Module, input: &[u8]) -> String {
    let (result, output) = run(module, input);
    result.expect("the plugin succeeds");
    canonical_outline(&output)
}

/// The status that `module` returns for `input`. The run must end with a
/// status, not with an error of the host.
pub fn returned(module: &Module, input: &[u8]) -> i32 {
    match run(module, input) {
        (Err(PluginError::PluginReturned(status)), _) => status,
        (other, _) => panic!("the plugin gives a status, not {other:?}"),
    }
}

/// Puts `descriptor` and `module` in a signed pack named `name`, verifies
/// the pack, and checks that the descriptor names the module of each
/// format and the format names `formats` in their order.
pub fn check_pack(name: &str, descriptor: &[u8], module: &Module, formats: &[&str]) {
    const KEY_ID: &str = "plugin-test";
    const LICENCE: &str = "MIT OR Apache-2.0";
    let parsed = PluginDescriptor::parse(descriptor).expect("plugin.json parses");
    let names: Vec<&str> = parsed
        .formats()
        .iter()
        .map(|format| format.name())
        .collect();
    assert_eq!(names, formats);
    let signer = SigningKey::from_seed([7; 32]);
    let root = SigningKey::from_seed([1; 32]);
    let index = format!(
        r#"{{"sequence":1,"keys":[{{"key_id":"{KEY_ID}","public_key":"{}","valid_from":"2026-12-01"}}],"revoked_keys":[],"revoked_packs":[],"packs":[]}}"#,
        signer.public_key()
    );
    let signature = PackIndex::sign(index.as_bytes(), &root);
    let index = PackIndex::verify_update(
        &RootKeyRing::new(vec![root.public_key()]),
        None,
        index.as_bytes(),
        &signature.to_bytes(),
        &PackLimits::default(),
    )
    .expect("the index verifies");
    let mut pack = Vec::new();
    PackBuilder::new(
        PackName::new(name).expect("the pack name is valid"),
        "0.1.0",
        PackKind::Wasm,
        KEY_ID,
    )
    .file(
        PluginDescriptor::PATH,
        LICENCE,
        "",
        &SliceSource(descriptor),
    )
    .file(
        module.file_name.as_str(),
        LICENCE,
        "",
        &SliceSource(&module.bytes),
    )
    .write_to(&signer, &mut pack)
    .expect("the pack builds");
    let source = SliceSource(pack.as_slice());
    let verified =
        verify_pack(&source, &index, None, &PackLimits::default()).expect("the pack verifies");
    let read = verified
        .read_file(&source, PluginDescriptor::PATH, PluginDescriptor::MAX_BYTES)
        .expect("the pack has plugin.json");
    PluginDescriptor::parse(&read)
        .expect("plugin.json parses")
        .validate_against(verified.manifest())
        .expect("the pack has the module of each format");
}
