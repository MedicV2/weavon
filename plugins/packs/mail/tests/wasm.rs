//! Tests of the release WebAssembly module in the plugin host of Weavon,
//! `weavon_wasm_filter`, with the restricted limits of a sandboxed run.
//!
//! The first test builds the module with the Cargo of the test run, into
//! the target folder of the test run.

#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "a failed step stops the test"
)]

mod fixtures;

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use weavon_ast::json::parse_value;
use weavon_core::byte_source::SliceSource;
use weavon_core::pack::{
    PackBuilder, PackIndex, PackKind, PackLimits, PackName, PluginDescriptor, RootKeyRing,
    SigningKey, verify_pack,
};
use weavon_core::{CancelToken, Context, PureHost};
use weavon_wasm_filter::{PluginError, PluginLimits, run_plugin_to_writer_with_context};

use fixtures::*;

const TARGET: &str = "wasm32-unknown-unknown";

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
                "weavon-plugin-mail",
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

fn run(input: &[u8], context: &Context) -> (Result<u64, PluginError>, Vec<u8>) {
    let mut output = Vec::new();
    let result = run_plugin_to_writer_with_context(
        &module().bytes,
        &SliceSource(input),
        &mut output,
        &PluginLimits::restricted(),
        context,
    );
    (result.map(|stats| stats.fuel_used), output)
}

fn convert(input: &[u8]) -> String {
    let (result, output) = run(input, &context());
    let fuel = result.expect("the plugin succeeds");
    assert!(fuel < PluginLimits::restricted().max_fuel);
    canonical_outline(&output)
}

fn returned(input: &[u8]) -> i32 {
    match run(input, &context()) {
        (Err(PluginError::PluginReturned(status)), _) => status,
        (other, _) => panic!("the plugin gives a status, not {other:?}"),
    }
}

#[test]
fn msg_with_utf16_properties_and_an_attachment() {
    assert_eq!(convert(&msg()), MSG_OUTLINE);
}

#[test]
fn tnef_with_checksums_dates_and_an_attachment() {
    assert_eq!(convert(&tnef()), TNEF_OUTLINE);
}

#[test]
fn multipart_message_with_quoted_printable_and_base64() {
    assert_eq!(convert(&eml()), EML_OUTLINE);
}

#[test]
fn large_base64_attachments_give_their_rows_inside_the_fuel() {
    assert_eq!(
        convert(&eml_with_attachments(&ONE_MIB_OF_ATTACHMENTS)),
        ONE_MIB_OF_ATTACHMENTS_OUTLINE
    );
}

#[test]
fn hostile_inputs_end_with_a_status() {
    const MALFORMED: i32 = 2;
    const LIMIT: i32 = 3;
    let file = msg();
    assert_eq!(returned(&file[..file.len() / 2]), MALFORMED);

    let mut bad_checksum = tnef();
    let subject = bad_checksum
        .windows(7)
        .position(|window| window == b"Quarter")
        .expect("the subject is in the file");
    bad_checksum[subject] = b'q';
    assert_eq!(returned(&bad_checksum), MALFORMED);

    let mut overflow = tnef();
    overflow.extend(tnef_record(1, 0x0001_8004, b"x"));
    let len = overflow.len();
    overflow[len - 7..len - 3].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(returned(&overflow), MALFORMED);

    let mut many = tnef();
    for _ in 0..=1_024 {
        many.extend(tnef_record(2, 0x0006_9002, &[0; 14]));
    }
    assert_eq!(returned(&many), LIMIT);

    assert_eq!(returned(&msg_with(1_025)), LIMIT);
}

#[test]
fn html_body_with_unclosed_tags_stays_inside_the_fuel() {
    let tags = "<a".repeat(20_000);
    for body in [tags.clone(), format!("{tags} title=\">")] {
        let message = format!("Subject: Tags\nContent-Type: text/html\n\n{body}");
        let (result, _) = run(message.as_bytes(), &context());
        assert!(result.is_ok(), "{result:?}");
    }
}

#[test]
fn cancelled_run_stops_before_output() {
    let mut context = context();
    let token = CancelToken::new();
    token.cancel();
    context.set_cancel_token(Some(token));
    let (result, output) = run(&msg(), &context);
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
fn regressions_give_their_outcome_in_the_module() {
    let failed: Vec<&str> = regressions()
        .iter()
        .filter(|case| {
            let outcome = match run(&case.input, &context()) {
                (Ok(_), output) => Outcome::Outline(canonical_outline(&output)),
                (Err(PluginError::PluginReturned(status)), _) => Outcome::Status(status),
                (Err(other), _) => {
                    panic!("{}: the plugin gives a status, not {other:?}", case.name)
                }
            };
            outcome != case.expected
        })
        .map(|case| case.name)
        .collect();
    assert_eq!(failed, Vec::<&str>::new());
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
    assert_eq!(names, ["msg", "tnef", "eml", "mbox", "maildir"]);
    for extension in ["msg", "tnef", "eml", "mbox", "mbx"] {
        assert_eq!(
            descriptor.module_for_extension(extension),
            Some("mail.wasm")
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
        PackName::new("mail").expect("the pack name is valid"),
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
