//! Tests of the release WebAssembly module in the plugin host of Weavon,
//! `weavon_wasm_filter`, with the restricted limits of a sandboxed run.

#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "a failed step stops the test"
)]

mod fixtures;

use std::io;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use weavon_ast::json::parse_value;
use weavon_core::byte_source::{ByteSource, SliceSource};
use weavon_core::pack::{
    PackBuilder, PackIndex, PackKind, PackLimits, PackName, PluginDescriptor, RootKeyRing,
    SigningKey, verify_pack,
};
use weavon_core::{CancelToken, Context, PureHost};
use weavon_wasm_filter::{PluginError, PluginLimits, run_plugin_to_writer_with_context};

use fixtures::*;
use iwork::MAX_INPUT_BYTES;

const TARGET: &str = "wasm32-unknown-unknown";
const UNKNOWN: i32 = 1;
const MALFORMED: i32 = 2;
const LIMIT: i32 = 3;

struct Module {
    file_name: String,
    bytes: Vec<u8>,
}

fn module() -> &'static Module {
    static MODULE: OnceLock<Module> = OnceLock::new();
    MODULE.get_or_init(|| {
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
                TARGET,
                "-p",
                "weavon-plugin-iwork",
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
        Module {
            file_name: path
                .file_name()
                .and_then(|name| name.to_str())
                .expect("the module has a file name")
                .to_owned(),
            bytes: std::fs::read(&path).expect("the release module exists"),
        }
    })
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

fn context() -> Context {
    Context::new(Box::new(PureHost::sandboxed()))
}

struct Sparse(Layout);

impl ByteSource for Sparse {
    fn len(&self) -> u64 {
        self.0.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        Ok(self.0.read_at(offset, buf))
    }
}

fn run_source(
    source: &dyn ByteSource,
    limits: &PluginLimits,
    context: &Context,
) -> (Result<u64, PluginError>, Vec<u8>) {
    let mut output = Vec::new();
    let result =
        run_plugin_to_writer_with_context(&module().bytes, source, &mut output, limits, context);
    (result.map(|stats| stats.fuel_used), output)
}

fn run(input: &[u8], context: &Context) -> (Result<u64, PluginError>, Vec<u8>) {
    run_source(&SliceSource(input), &PluginLimits::restricted(), context)
}

fn convert_source(source: &dyn ByteSource) -> String {
    let limits = PluginLimits::restricted();
    let (result, output) = run_source(source, &limits, &context());
    let fuel = result.expect("the plugin succeeds");
    assert!(fuel < limits.max_fuel);
    canonical_outline(&output)
}

fn convert(input: &[u8]) -> String {
    convert_source(&SliceSource(input))
}

fn returned_with(source: &dyn ByteSource, limits: &PluginLimits) -> i32 {
    match run_source(source, limits, &context()) {
        (Err(PluginError::PluginReturned(status)), _) => status,
        (other, _) => panic!("the plugin gives a status, not {other:?}"),
    }
}

fn returned(input: &[u8]) -> i32 {
    returned_with(&SliceSource(input), &PluginLimits::restricted())
}

#[test]
fn pages_document_with_a_table() {
    assert_eq!(convert(&pages()), PAGES_OUTLINE);
}

#[test]
fn keynote_slides_with_notes() {
    assert_eq!(convert(&keynote()), KEYNOTE_OUTLINE);
}

#[test]
fn numbers_sheets_with_tables() {
    assert_eq!(convert(&numbers()), NUMBERS_OUTLINE);
}

#[test]
fn preview_only_package_gives_a_notice() {
    assert_eq!(convert(&preview_only()), preview_outline("preview.jpg"));
    let image: &[u8] = b"\xFF\xD8";
    let beside_a_readme = zip(&[
        ("README.txt", b"Read me"),
        ("Report.pages/QuickLook/Preview.jpg", image),
    ]);
    assert_eq!(
        convert(&beside_a_readme),
        preview_outline("QuickLook/Preview.jpg")
    );
}

#[test]
fn hostile_inputs_end_with_a_status() {
    let document = |data: Vec<u8>| returned(&pages_with_document(&data));
    assert_eq!(
        document(chunks(&[raw_stream(u64::from(u32::MAX), &[])])),
        LIMIT
    );
    assert_eq!(document(chunks(&[raw_stream(8, &[0x0E, 5, 0])])), MALFORMED);
    assert_eq!(document(chunks(&[vec![0x80]])), MALFORMED);
    assert_eq!(document(chunks(&[snappy(&[0x80])])), MALFORMED);
    let bomb = vec![0; 9 << 20];
    assert_eq!(returned(&zip(&[("Index/Document.iwa", &bomb)])), LIMIT);
    assert_eq!(returned(b"not a zip archive"), UNKNOWN);
}

#[test]
fn package_size_does_not_change_the_memory_of_the_plugin() {
    let restricted = PluginLimits::restricted();
    for len in [restricted.max_memory_bytes as u64, MAX_INPUT_BYTES] {
        let package = Sparse(pages_of_len(len));
        assert_eq!(package.len(), len);
        assert_eq!(convert_source(&package), PAGES_OUTLINE);
    }
    let larger = Sparse(pages_of_len(MAX_INPUT_BYTES + 1));
    assert_eq!(returned_with(&larger, &restricted), LIMIT);
}

#[test]
fn oversized_iwork_09_index_is_refused_before_it_is_read() {
    let xml = vec![b' '; 5 << 20];
    let package = stored_zip(&[("index.xml", &xml)], 0, false).to_vec();
    let mut limits = PluginLimits::restricted();
    limits.max_fuel = 1_000_000;
    assert_eq!(returned_with(&SliceSource(&package), &limits), LIMIT);
}

#[test]
fn table_model_in_two_parts_merges_the_parts() {
    assert_eq!(
        convert(&pages_with_split_table()),
        "row: Merged\nrow: Cells"
    );
}

#[test]
fn iwork_09_index_in_utf16_gives_its_paragraphs() {
    let declared =
        LEGACY_PAGES_XML.replace(r#"version="1.0""#, r#"version="1.0" encoding="UTF-16""#);
    for little_endian in [true, false] {
        assert_eq!(
            convert(&legacy_package(&utf16(&declared, little_endian))),
            LEGACY_PAGES_OUTLINE
        );
    }
}

#[test]
fn cancelled_run_stops_before_output() {
    let mut context = context();
    let token = CancelToken::new();
    token.cancel();
    context.set_cancel_token(Some(token));
    let (result, output) = run(&pages(), &context);
    assert!(
        matches!(
            result,
            Err(PluginError::Interrupted(weavon_core::Error::Cancelled))
        ),
        "{result:?}"
    );
    assert!(output.is_empty());
}

#[test]
fn descriptor_names_each_format() {
    let descriptor =
        PluginDescriptor::parse(include_bytes!("../plugin.json")).expect("plugin.json parses");
    let names: Vec<&str> = descriptor
        .formats()
        .iter()
        .map(|format| format.name())
        .collect();
    assert_eq!(names, ["pages", "key", "numbers"]);
    for extension in ["pages", "key", "numbers"] {
        assert_eq!(
            descriptor.module_for_extension(extension),
            Some("iwork.wasm")
        );
    }
}

fn index_trusting(key_id: &str, signer: &SigningKey) -> PackIndex {
    let root = SigningKey::from_seed([1; 32]);
    let index = format!(
        r#"{{"sequence":1,"keys":[{{"key_id":"{key_id}","public_key":"{}","valid_from":"2026-12-01"}}],"revoked_keys":[],"revoked_packs":[],"packs":[]}}"#,
        signer.public_key()
    );
    let signature = PackIndex::sign(index.as_bytes(), &root);
    PackIndex::verify_update(
        &RootKeyRing::new(vec![root.public_key()]),
        None,
        index.as_bytes(),
        &signature.to_bytes(),
        &PackLimits::default(),
    )
    .expect("the index verifies")
}

#[test]
fn descriptor_names_the_module_file_that_cargo_builds() {
    const KEY_ID: &str = "plugin-test";
    const LICENCE: &str = "MIT OR Apache-2.0";
    let module = module();
    let descriptor = SliceSource(include_bytes!("../plugin.json").as_slice());
    let wasm = SliceSource(module.bytes.as_slice());
    let signer = SigningKey::from_seed([7; 32]);
    let mut pack = Vec::new();
    PackBuilder::new(
        PackName::new("iwork").expect("the pack name is valid"),
        "0.1.0",
        PackKind::Wasm,
        KEY_ID,
    )
    .file(PluginDescriptor::PATH, LICENCE, "", &descriptor)
    .file(module.file_name.as_str(), LICENCE, "", &wasm)
    .write_to(&signer, &mut pack)
    .expect("the pack builds");
    let source = SliceSource(pack.as_slice());
    let verified = verify_pack(
        &source,
        &index_trusting(KEY_ID, &signer),
        None,
        &PackLimits::default(),
    )
    .expect("the pack verifies");
    let descriptor = verified
        .read_file(&source, PluginDescriptor::PATH, PluginDescriptor::MAX_BYTES)
        .expect("the pack has plugin.json");
    let descriptor = PluginDescriptor::parse(&descriptor).expect("plugin.json parses");
    descriptor
        .validate_against(verified.manifest())
        .expect("the pack has the module of each format");
}
