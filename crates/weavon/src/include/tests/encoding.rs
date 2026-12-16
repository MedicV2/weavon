#[cfg(feature = "format-office")]
use weavon_core::Severity;

use super::*;

fn utf16(mark: &[u8], text: &str, unit: fn(u16) -> [u8; 2]) -> Vec<u8> {
    let mut bytes = mark.to_vec();
    for code_unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit(code_unit));
    }
    bytes
}

fn utf32(mark: &[u8], text: &str, unit: fn(u32) -> [u8; 4]) -> Vec<u8> {
    let mut bytes = mark.to_vec();
    for c in text.chars() {
        bytes.extend_from_slice(&unit(u32::from(c)));
    }
    bytes
}

fn encodings(text: &str) -> [(&'static str, Vec<u8>); 6] {
    let mut utf8 = b"\xEF\xBB\xBF".to_vec();
    utf8.extend_from_slice(text.as_bytes());
    [
        ("UTF-8", utf8),
        ("UTF-16LE", utf16(b"\xFF\xFE", text, u16::to_le_bytes)),
        ("UTF-16BE", utf16(b"\xFE\xFF", text, u16::to_be_bytes)),
        (
            "UTF-32LE",
            utf32(b"\xFF\xFE\x00\x00", text, u32::to_le_bytes),
        ),
        (
            "UTF-32BE",
            utf32(b"\x00\x00\xFE\xFF", text, u32::to_be_bytes),
        ),
        (
            "UTF-16LE without a mark",
            utf16(b"", text, u16::to_le_bytes),
        ),
    ]
}

fn expand_bytes(directive: &str, name: &str, bytes: &[u8]) -> (Pandoc, Context) {
    let mut context = context_bytes(&[(name, bytes)]);
    let mut doc = read(directive, &mut context);
    expand_includes(&mut doc, &options("main.md"), &mut context).unwrap();
    (doc, context)
}

fn table(doc: &Pandoc) -> (Vec<Vec<String>>, Vec<Vec<String>>) {
    let Some(Block::Table(table)) = doc.blocks.first() else {
        panic!("expected a table, got {:?}", doc.blocks);
    };
    table_cells(table)
}

const WINDOWS_1252_TEXT: &str =
    "\u{201C}Caf\u{e9}\u{201D} \u{20AC} \u{2026} \u{2018}x\u{2019} \u{2013} \u{2014} \u{2122}";
const WINDOWS_1252_BYTES: &[u8] = b"\x93Caf\xE9\x94 \x80 \x85 \x91x\x92 \x96 \x97 \x99";

#[cfg(feature = "format-office")]
#[test]
fn csv_and_tsv_includes_decode_each_encoding() {
    for (name, separator) in [("data.csv", ","), ("data.tsv", "\t")] {
        let text = format!("Name{separator}Note\nZo\u{eb}{separator}\u{1f600}\u{20000}\n");
        for (encoding, bytes) in encodings(&text) {
            let (doc, context) = expand_bytes(&format!("!include {name}\n"), name, &bytes);
            let (head, body) = table(&doc);
            assert_eq!(head, [["Name", "Note"]], "{name} {encoding}");
            assert_eq!(
                body,
                [["Zo\u{eb}", "\u{1f600}\u{20000}"]],
                "{name} {encoding}"
            );
            assert!(context.diagnostics().is_empty(), "{name} {encoding}");
        }

        let mut bytes = format!("Name{separator}Note\nA{separator}").into_bytes();
        bytes.extend_from_slice(WINDOWS_1252_BYTES);
        bytes.push(b'\n');
        let (doc, context) = expand_bytes(&format!("!include {name}\n"), name, &bytes);
        assert_eq!(table(&doc).1, [["A", WINDOWS_1252_TEXT]], "{name}");
        let [warning] = context.diagnostics() else {
            panic!("{name}: {:?}", context.diagnostics());
        };
        assert_eq!(warning.code, "W_NOT_UTF8_ENCODED");
        assert_eq!(warning.severity, Severity::Warning);
        assert_eq!(
            warning.message,
            format!("{name} is not valid UTF-8, so Weavon read it as Windows-1252.")
        );
    }
}

#[test]
fn json_includes_decode_each_encoding() {
    for (encoding, bytes) in encodings("[[\"A\",\"B\"],[\"\u{e9}\",\"\u{1f600}\"]]") {
        let (doc, _) = expand_bytes("!include data.json\n", "data.json", &bytes);
        assert_eq!(
            table(&doc),
            (
                vec![vec!["A".to_owned(), "B".to_owned()]],
                vec![vec!["\u{e9}".to_owned(), "\u{1f600}".to_owned()]]
            ),
            "{encoding}"
        );
    }
}

#[test]
fn text_and_code_includes_decode_each_encoding() {
    for (encoding, bytes) in encodings("# Zo\u{eb}\n\n\u{1f600} \u{20000}\n") {
        let (doc, context) = expand_bytes("!include part.md\n", "part.md", &bytes);
        assert_eq!(
            stringify_blocks(&doc.blocks),
            "Zo\u{eb} \u{1f600} \u{20000}",
            "{encoding}"
        );
        assert!(context.diagnostics().is_empty(), "{encoding}");
    }
    for (encoding, bytes) in encodings("let s = \"\u{20000}\";\n") {
        let (doc, _) = expand_bytes("!include s.rs code=rust\n", "s.rs", &bytes);
        assert_eq!(
            doc.blocks,
            [Block::code_block(
                Attr::new("", vec!["rust".into()], vec![]),
                "let s = \"\u{20000}\";".into()
            )],
            "{encoding}"
        );
    }
    let (doc, context) = expand_bytes(
        "!include notes.txt code=text\n",
        "notes.txt",
        WINDOWS_1252_BYTES,
    );
    assert_eq!(
        doc.blocks,
        [Block::code_block(
            Attr::new("", vec!["text".into()], vec![]),
            WINDOWS_1252_TEXT.into()
        )]
    );
    assert_eq!(context.diagnostics()[0].code, "W_NOT_UTF8_ENCODED");
}

#[test]
fn malformed_text_after_a_byte_order_mark_stops_the_include() {
    let cases: [(&str, &[u8], &str); 4] = [
        (
            "odd.md",
            b"\xFF\xFEh\x00i",
            "the UTF-16LE text ends inside a character at byte offset 4",
        ),
        (
            "lone.csv",
            b"\xFE\xFF\x00a\xD8\x00\x00b",
            "the UTF-16BE text has the unpaired surrogate D800 at byte offset 4",
        ),
        (
            "high.md",
            b"\x00\x00\xFE\xFF\x00\x11\x00\x00",
            "the UTF-32BE text has the invalid code point 110000 at byte offset 4",
        ),
        (
            "bad.md",
            b"\xEF\xBB\xBFcaf\xE9 x",
            "the UTF-8 text has the invalid byte E9 at byte offset 6",
        ),
    ];
    for (name, bytes, problem) in cases {
        let mut context = context_bytes(&[(name, bytes)]);
        let mut doc = read(&format!("!include {name}\n"), &mut context);
        let message = format!("{name}: {problem}");
        assert_eq!(
            expand_includes(&mut doc, &options("main.md"), &mut context),
            Err(Error::App(message.clone().into())),
            "{name}"
        );
        let [diagnostic] = context.diagnostics() else {
            panic!("{name}: {:?}", context.diagnostics());
        };
        assert_eq!(diagnostic.code, "E_INCLUDE_READ");
        assert_eq!(diagnostic.message, message);
    }
}

#[test]
fn binary_data_stays_an_input_that_is_not_text() {
    let mut context = context_bytes(&[("b.md", b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n")]);
    let mut doc = read("!include b.md\n", &mut context);
    assert_eq!(
        expand_includes(&mut doc, &options("main.md"), &mut context),
        Err(Error::InputNotText("file 'b.md'".into()))
    );
}

#[cfg(feature = "format-office")]
#[test]
fn csv_includes_of_image_and_archive_files_are_binary_without_a_warning() {
    for (name, bytes) in [
        ("png.csv", b"\x89PNG\r\n\x1a\n\xC8\xD3".as_slice()),
        ("gzip.csv", b"\x1F\x8B\x08\x08\xC8\xD3"),
    ] {
        let mut context = context_bytes(&[(name, bytes)]);
        let mut doc = read(&format!("!include {name}\n"), &mut context);
        assert_eq!(
            expand_includes(&mut doc, &options("main.md"), &mut context),
            Err(Error::InputNotText(format!("file '{name}'").into())),
            "{name}"
        );
        assert!(
            context.diagnostics().is_empty(),
            "{name}: {:?}",
            context.diagnostics()
        );
    }
}
