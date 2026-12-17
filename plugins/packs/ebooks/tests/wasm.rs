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

use ebooks::MAX_INPUT_BYTES;
use weavon_ast::json::parse_value;
use weavon_core::byte_source::{ByteSource, SliceSource};
use weavon_core::pack::{
    PackBuilder, PackIndex, PackKind, PackLimits, PackName, PluginDescriptor, RootKeyRing,
    SigningKey, verify_pack,
};
use weavon_core::{CancelToken, Context, PureHost};
use weavon_wasm_filter::{PluginError, PluginLimits, run_plugin_to_writer_with_context};

use fixtures::*;

const TARGET: &str = "wasm32-unknown-unknown";
const UNKNOWN: i32 = 1;
const MALFORMED: i32 = 2;
const LIMIT: i32 = 3;
const ENCRYPTED: i32 = 6;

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
                "weavon-plugin-ebooks",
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

fn convert_source(source: &dyn ByteSource) -> (String, u64) {
    let limits = PluginLimits::restricted();
    let (result, output) = run_source(source, &limits, &context());
    let fuel = result.expect("the plugin succeeds");
    assert!(fuel < limits.max_fuel);
    (canonical_outline(&output), fuel)
}

fn convert(input: &[u8]) -> String {
    convert_source(&SliceSource(input)).0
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
fn kindle_books_give_their_metadata_and_text() {
    for packing in [Packing::None, Packing::PalmDoc, Packing::Huffman] {
        assert_eq!(convert(&mobi_book(packing)), mobi_outline());
        assert_eq!(convert(&kf8_book(packing)), KF8_OUTLINE);
    }
    assert_eq!(convert(&combined_book()), KF8_OUTLINE);
    assert_eq!(convert(&palmdoc()), PALMDOC_OUTLINE);
}

#[test]
fn comic_screenplay_and_xps_give_their_documents() {
    assert_eq!(convert(&comic()), COMIC_OUTLINE);
    assert_eq!(convert(FDX.as_bytes()), FDX_OUTLINE);
    assert_eq!(convert(&xps(false)), XPS_OUTLINE);
    assert_eq!(convert(&xps(true)), XPS_OUTLINE);
}

#[test]
fn hostile_inputs_end_with_a_status() {
    let drm = mobi_book_with(b"<p>x</p>", Packing::PalmDoc, |header| {
        header.encryption = 1
    });
    assert_eq!(returned(&drm), ENCRYPTED);
    let back_reference = mobi_of_record(Packing::PalmDoc, &[b'a', 0x80, 0x10], 3);
    assert_eq!(returned(&back_reference), MALFORMED);
    let phrase_loop = mobi_of_record(Packing::Huffman, &Huff::pack(b"<p>"), 3);
    assert_eq!(returned(&phrase_loop), MALFORMED);
    let bomb = vec![b' '; 2 << 20];
    assert_eq!(
        returned(&zip(&[("ComicInfo.xml", &bomb), ("1.jpg", b"page")])),
        LIMIT
    );
    assert_eq!(returned(b"not a book"), UNKNOWN);
}

#[test]
fn comic_size_does_not_change_the_memory_of_the_plugin() {
    let restricted = PluginLimits::restricted();
    let files = comic_files(COMIC_INFO.as_bytes());
    for len in [restricted.max_memory_bytes as u64, MAX_INPUT_BYTES] {
        let comic = Sparse(stored_zip_of_len(&files, len));
        assert_eq!(comic.len(), len);
        assert_eq!(convert_source(&comic).0, COMIC_OUTLINE);
    }
    let larger = Sparse(stored_zip_of_len(&files, MAX_INPUT_BYTES + 1));
    assert_eq!(returned_with(&larger, &restricted), LIMIT);
}

#[test]
fn cancelled_run_stops_before_output() {
    let mut context = context();
    let token = CancelToken::new();
    token.cancel();
    context.set_cancel_token(Some(token));
    let (result, output) = run_source(
        &SliceSource(&kf8_book(Packing::Huffman)),
        &PluginLimits::restricted(),
        &context,
    );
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
    let formats: Vec<&str> = ebooks::Format::ALL
        .iter()
        .map(|format| format.name())
        .collect();
    assert_eq!(names, formats);
    for extension in [
        "mobi", "prc", "azw", "azw3", "kf8", "cbz", "xps", "oxps", "fdx",
    ] {
        assert_eq!(
            descriptor.module_for_extension(extension),
            Some("ebooks.wasm")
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
        PackName::new("ebooks").expect("the pack name is valid"),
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

#[test]
fn book_of_fifteen_thousand_words_fits_the_restricted_fuel() {
    let paragraphs = 15_000 / NOVEL_PARAGRAPH_WORDS;
    let (outline, fuel) = convert_source(&SliceSource(&novel(paragraphs)));
    assert_eq!(
        outline
            .lines()
            .filter(|line| line.starts_with("para: "))
            .count(),
        paragraphs
    );
    assert!(fuel < PluginLimits::restricted().max_fuel, "{fuel}");
}

#[test]
fn large_or_aliased_huffman_dictionaries_are_limits() {
    let phrases: u16 = 4096;
    let aliased = Huff::cdic(
        phrases.into(),
        12,
        &vec![2 * phrases; phrases.into()],
        &Huff::plain_phrase(0x7FFF),
    );
    assert_eq!(returned(&huffman_book(&[aliased])), LIMIT);
    let records = 100;
    let pair = [Huff::plain_phrase(0x7FFF), Huff::plain_phrase(0x7FFF)].concat();
    let wide = Huff::cdic(2 * records, 1, &[4, 4 + 2 + 0x7FFF], &pair);
    assert_eq!(
        returned(&huffman_book(&vec![wide; records as usize])),
        LIMIT
    );
    assert_eq!(returned(&expanding_huffman_book()), LIMIT);
}

#[test]
fn nested_phrases_count_toward_the_dictionary_cap() {
    assert_eq!(returned(&nested_huffman_book(100)), LIMIT);
}

#[test]
fn xps_story_reference_to_a_named_canvas_orders_its_glyphs() {
    for open in [false, true] {
        assert_eq!(
            convert(&zip_owned(&xps_canvas_story_files(open))),
            XPS_STORY_OUTLINE
        );
    }
}

#[test]
fn comic_with_a_package_relationships_file_that_is_not_xml_is_a_comic() {
    let mut files = comic_files(COMIC_INFO.as_bytes());
    files.push((
        "_rels/.rels".to_owned(),
        b"\xFF\xD8\xFF\xE0 thumbnail".to_vec(),
    ));
    assert_eq!(convert(&zip_owned(&files)), COMIC_OUTLINE);
}

#[test]
fn unicode_path_field_that_is_not_utf8_gives_the_raw_name() {
    let page: &[u8] = b"\xFF\xD8 page";
    let cp437 = b"\x82.jpg";
    let corrupt = RawEntry::stored(cp437, page).unicode_path(name_crc(cp437), b"\xC9t\xE9.jpg");
    let outline = convert(&raw_zip(&[corrupt]));
    assert!(outline.contains("](\u{E9}.jpg)"), "{outline}");
}

#[test]
fn index_numbers_past_32_bits_are_malformed() {
    let position = kf8_book_with(|skeletons, _| skeletons[0].numbers[1] |= 1 << 32);
    assert_eq!(returned(&position), MALFORMED);
    let length = kf8_book_with(|_, fragments| fragments[0].numbers[4] |= 1 << 32);
    assert_eq!(returned(&length), MALFORMED);
}

#[test]
fn repeated_styles_wrap_the_text_once() {
    let style = ["Bold"; 10_000].join("+");
    let screenplay = format!(
        "<FinalDraft><Content><Paragraph><Text Style=\"{style}\">loud</Text></Paragraph></Content><TitlePage><Content><Paragraph><Text Style=\"{style}\">Title</Text></Paragraph></Content></TitlePage></FinalDraft>"
    );
    assert_eq!(
        convert(screenplay.as_bytes()),
        "\
meta title: Title
div.title-page> para: [b:Title]
para: [b:loud]"
    );
}
