use serde_json::{Value, json};

use super::test_support::{KEY_ID, data_pack, index_json, name, signer, verified_index};
use super::{PackBuilder, PackError, PackKind, PackLimits, PluginDescriptor, verify_pack};
use crate::byte_source::SliceSource;

fn format(name: &str, extensions: &[&str], module: &str) -> Value {
    json!({"name": name, "extensions": extensions, "module": module})
}

fn descriptor(formats: Vec<Value>) -> Value {
    json!({"abi": "weavon-plugin-1", "output": "pandoc-json", "formats": formats})
}

fn mail() -> Value {
    descriptor(vec![
        format("pst", &["pst", "ost"], "mail.wasm"),
        format("mbox", &["mbox"], "mail.wasm"),
        format("msg", &["msg"], "outlook/msg.wasm"),
    ])
}

fn parse(value: &Value) -> Result<PluginDescriptor, PackError> {
    PluginDescriptor::parse(value.to_string().as_bytes())
}

#[track_caller]
fn assert_invalid(bytes: &[u8]) {
    let result = PluginDescriptor::parse(bytes);
    assert!(
        matches!(result, Err(PackError::InvalidDescriptor(_))),
        "{}: {result:?}",
        String::from_utf8_lossy(bytes)
    );
}

#[track_caller]
fn assert_invalid_json(value: &Value) {
    assert_invalid(value.to_string().as_bytes());
}

fn with_format(index: usize, key: &str, value: Value) -> Value {
    let mut changed = mail();
    changed["formats"][index][key] = value;
    changed
}

#[test]
fn mail_iwork_and_ebooks_descriptors_give_the_module_of_each_format_and_extension() {
    let iwork = descriptor(vec![
        format("pages", &["pages"], "iwork.wasm"),
        format("numbers", &["numbers"], "iwork.wasm"),
        format("keynote", &["key"], "iwork.wasm"),
    ]);
    let ebooks = descriptor(vec![
        format("mobi", &["mobi", "prc", "azw"], "kindle/mobi.wasm"),
        format("azw3", &["azw3", "kfx"], "kindle/mobi.wasm"),
        format("fb2", &["fb2"], "fb2.wasm"),
        format("x_comic-book", &["cbz", "7z", "a_b-c"], "comic.wasm"),
        format("only-by-name", &[], "fb2.wasm"),
    ]);
    let cases = [
        (mail(), "pst", "OST", "mail.wasm", "outlook/msg.wasm"),
        (iwork, "keynote", "Pages", "iwork.wasm", "iwork.wasm"),
        (ebooks, "azw3", "prc", "kindle/mobi.wasm", "fb2.wasm"),
    ];
    for (value, format_name, extension, module, last_module) in cases {
        let parsed = parse(&value).unwrap();
        let names: Vec<&str> = parsed.formats().iter().map(|f| f.name()).collect();
        let expected: Vec<&str> = value["formats"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, expected);
        assert_eq!(parsed.module_for_format(format_name), Some(module));
        assert_eq!(parsed.module_for_extension(extension), Some(module));
        assert_eq!(
            parsed.formats().last().map(|f| f.module()),
            Some(last_module)
        );
        assert_eq!(parsed.module_for_format("docx"), None);
        assert_eq!(parsed.module_for_format(&format_name.to_uppercase()), None);
        assert_eq!(parsed.module_for_extension("docx"), None);
        assert_eq!(parsed.module_for_extension(""), None);
    }
    let parsed = parse(&mail()).unwrap();
    assert_eq!(parsed.formats()[0].extensions(), ["pst", "ost"]);
    assert_eq!(parsed.module_for_extension("msg"), Some("outlook/msg.wasm"));
}

#[test]
fn a_repeated_format_name_or_extension_fails() {
    assert_invalid_json(&with_format(1, "name", json!("pst")));
    assert_invalid_json(&with_format(1, "extensions", json!(["ost"])));
    assert_invalid_json(&with_format(1, "extensions", json!(["mbox", "mbox"])));
}

#[test]
fn an_unsupported_abi_or_output_fails() {
    for (key, value) in [
        ("abi", "weavon-plugin-2"),
        ("abi", "weavon-filter-1"),
        ("abi", "Weavon-Plugin-1"),
        ("output", "html"),
        ("output", "pandoc-json "),
        ("output", "native"),
    ] {
        let mut changed = mail();
        changed[key] = json!(value);
        assert_invalid_json(&changed);
    }
}

#[test]
fn an_unsafe_module_path_or_a_module_that_is_not_wasm_fails() {
    for unsafe_path in [
        "../mail.wasm",
        "a/../mail.wasm",
        "./mail.wasm",
        "/mail.wasm",
        "a\\mail.wasm",
        "C:mail.wasm",
        "a//mail.wasm",
        "",
        "con.wasm",
        "mail\0.wasm",
    ] {
        let result = parse(&with_format(0, "module", json!(unsafe_path)));
        assert!(
            matches!(&result, Err(PackError::InvalidPath(path)) if path == unsafe_path),
            "{unsafe_path:?}: {result:?}"
        );
    }
    for not_wasm in [
        "mail.so",
        "mail.wasm.txt",
        "mail.WASM",
        "mail",
        ".wasm",
        "dir/.wasm",
        "mail.wasm/x",
    ] {
        assert_invalid_json(&with_format(0, "module", json!(not_wasm)));
    }
}

#[test]
fn a_name_or_an_extension_outside_its_rule_fails() {
    let longest_name = "n".repeat(32);
    let longest_extension = "e".repeat(16);
    let good = with_format(0, "name", json!(longest_name));
    assert!(parse(&good).is_ok());
    let good = with_format(0, "extensions", json!([longest_extension]));
    assert!(parse(&good).is_ok());
    for bad in [
        json!(""),
        json!("Pst"),
        json!("1pst"),
        json!("_pst"),
        json!("p st"),
        json!("pst."),
        json!("p\u{e9}st"),
        json!("n".repeat(33)),
        json!(7),
    ] {
        assert_invalid_json(&with_format(0, "name", bad));
    }
    for bad in [
        json!([".pst"]),
        json!(["PST"]),
        json!([""]),
        json!(["tar.gz"]),
        json!(["-pst"]),
        json!(["e".repeat(17)]),
        json!([42]),
        json!("pst"),
    ] {
        assert_invalid_json(&with_format(0, "extensions", bad));
    }
}

#[test]
fn unknown_or_missing_keys_bad_json_and_oversized_bytes_fail() {
    let good = mail().to_string();
    assert!(PluginDescriptor::parse(good.as_bytes()).is_ok());

    let mut unknown = mail();
    unknown["entry"] = json!("run");
    assert_invalid_json(&unknown);
    assert_invalid_json(&with_format(0, "mime", json!("application/vnd.ms-outlook")));
    for key in ["abi", "output", "formats"] {
        let mut missing = mail();
        missing.as_object_mut().unwrap().remove(key);
        assert_invalid_json(&missing);
    }
    for key in ["name", "extensions", "module"] {
        let mut missing = mail();
        missing["formats"][0].as_object_mut().unwrap().remove(key);
        assert_invalid_json(&missing);
    }
    assert_invalid_json(&descriptor(vec![]));
    assert_invalid_json(&descriptor(vec![json!("pst")]));
    let mut not_array = mail();
    not_array["formats"] = json!({"name": "pst"});
    assert_invalid_json(&not_array);

    let repeated = good.replacen("{", r#"{"abi":"weavon-plugin-1","#, 1);
    assert_invalid(repeated.as_bytes());
    assert_invalid(format!("{good} x").as_bytes());
    assert_invalid(format!("{good}{good}").as_bytes());
    assert_invalid(&good.as_bytes()[..good.len() - 1]);
    assert_invalid(b"[]");
    assert_invalid(b"");
    let mut not_utf8 = good.clone().into_bytes();
    let at = not_utf8.iter().position(|&byte| byte == b'p').unwrap();
    not_utf8[at] = 0xff;
    assert_invalid(&not_utf8);

    let mut largest = good.into_bytes();
    largest.resize(PluginDescriptor::MAX_BYTES, b' ');
    assert!(PluginDescriptor::parse(&largest).is_ok());
    largest.push(b' ');
    let result = PluginDescriptor::parse(&largest);
    assert!(
        matches!(
            result,
            Err(PackError::FileTooLarge { ref path, size, limit })
                if path == PluginDescriptor::PATH
                    && size == PluginDescriptor::MAX_BYTES as u64 + 1
                    && limit == PluginDescriptor::MAX_BYTES as u64
        ),
        "{result:?}"
    );
}

#[test]
fn the_counts_of_formats_and_extensions_have_limits() {
    let formats = |count: usize| {
        (0..count)
            .map(|i| format(&format!("f{i}"), &[], "a.wasm"))
            .collect()
    };
    assert!(parse(&descriptor(formats(PluginDescriptor::MAX_FORMATS))).is_ok());
    assert_invalid_json(&descriptor(formats(PluginDescriptor::MAX_FORMATS + 1)));

    let extensions =
        |count: usize| -> Vec<String> { (0..count).map(|i| format!("e{i}")).collect() };
    let most = extensions(PluginDescriptor::MAX_EXTENSIONS);
    assert!(parse(&with_format(0, "extensions", json!(most))).is_ok());
    let too_many = extensions(PluginDescriptor::MAX_EXTENSIONS + 1);
    assert_invalid_json(&with_format(0, "extensions", json!(too_many)));
}

#[test]
fn a_descriptor_error_has_the_format_code() {
    let error = parse(&descriptor(vec![])).unwrap_err();
    let entry = error.to_diagnostic_entry();
    assert_eq!(entry.diagnostic().code, "E_PACK_FORMAT");
    assert_eq!(entry.diagnostic().message, error.to_string());
}

struct WasmPack {
    bytes: Vec<u8>,
    index: super::PackIndex,
}

fn wasm_pack(files: &[(&str, &[u8])]) -> WasmPack {
    let sources: Vec<SliceSource<&[u8]>> =
        files.iter().map(|(_, bytes)| SliceSource(*bytes)).collect();
    let mut builder = PackBuilder::new(name("mail"), "1.0.0", PackKind::Wasm, KEY_ID);
    for ((path, _), source) in files.iter().zip(&sources) {
        builder = builder.file(*path, "MIT OR Apache-2.0", "Copyright the authors", source);
    }
    let mut bytes = Vec::new();
    builder.write_to(&signer(), &mut bytes).unwrap();
    let mut index = index_json(2, &[("mail", &bytes)]);
    index["packs"][0]["kind"] = json!("wasm");
    let index = verified_index(&index);
    WasmPack { bytes, index }
}

#[test]
fn a_signed_wasm_pack_gives_a_descriptor_whose_modules_it_holds() {
    let descriptor_bytes = mail().to_string().into_bytes();
    let module = b"\0asm\x01\0\0\0";
    let pack = wasm_pack(&[
        (PluginDescriptor::PATH, &descriptor_bytes),
        ("mail.wasm", module),
        ("outlook/msg.wasm", module),
    ]);
    let source = SliceSource(pack.bytes.as_slice());
    let verified = verify_pack(
        &source,
        &pack.index,
        pack.index.pack(&name("mail")),
        &PackLimits::default(),
    )
    .unwrap();
    let bytes = verified
        .read_file(&source, PluginDescriptor::PATH, PluginDescriptor::MAX_BYTES)
        .unwrap();
    let descriptor = PluginDescriptor::parse(&bytes).unwrap();
    descriptor.validate_against(verified.manifest()).unwrap();
    let path = descriptor.module_for_extension("pst").unwrap();
    assert_eq!(verified.read_file(&source, path, 1 << 20).unwrap(), module);

    let missing = wasm_pack(&[
        (PluginDescriptor::PATH, &descriptor_bytes),
        ("mail.wasm", module),
    ]);
    let source = SliceSource(missing.bytes.as_slice());
    let verified = verify_pack(&source, &missing.index, None, &PackLimits::default()).unwrap();
    let result = descriptor.validate_against(verified.manifest());
    assert!(
        matches!(&result, Err(PackError::NoSuchFile(path)) if path == "outlook/msg.wasm"),
        "{result:?}"
    );

    let data = data_pack(
        "mail",
        &[
            (PluginDescriptor::PATH, &descriptor_bytes),
            ("mail.wasm", module),
            ("outlook/msg.wasm", module),
        ],
    );
    let index = verified_index(&index_json(3, &[("mail", &data)]));
    let source = SliceSource(data.as_slice());
    let verified = verify_pack(&source, &index, None, &PackLimits::default()).unwrap();
    assert_eq!(verified.manifest().kind, PackKind::Data);
    let result = descriptor.validate_against(verified.manifest());
    assert!(
        matches!(result, Err(PackError::InvalidDescriptor(_))),
        "{result:?}"
    );
}
