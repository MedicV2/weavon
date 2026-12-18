use weavon_archive::zip::ArchiveWriter;

use super::*;

const TIME: i64 = 1_767_323_046;

fn zip(entries: &[(&str, &[u8], i64)]) -> Vec<u8> {
    let mut writer = ArchiveWriter::new();
    for (name, data, time) in entries {
        writer
            .write_deflated_with_time(name, data, Some(*time))
            .unwrap();
    }
    writer.finish().unwrap()
}

fn copies(source: &[u8], written: &[u8], changed: &[&str]) -> Result<usize, DocxEditError> {
    copies_and_added(source, written, changed, &[])
}

fn copies_and_added(
    source: &[u8],
    written: &[u8],
    changed: &[&str],
    added: &[&str],
) -> Result<usize, DocxEditError> {
    let limits = ArchiveLimits::default();
    let written = Archive::open(written, limits).unwrap();
    let added: Vec<String> = added.iter().map(|name| (*name).to_owned()).collect();
    check_copies(
        source,
        &written,
        &changed.iter().copied().collect(),
        &added,
        limits,
    )
}

#[test]
fn an_added_entry_after_the_source_entries_passes() {
    let source = zip(&[("a.xml", b"<a/>", TIME)]);
    let written = zip(&[("a.xml", b"<a/>", TIME), ("n.xml", b"<n/>", TIME)]);
    assert_eq!(copies_and_added(&source, &written, &[], &["n.xml"]), Ok(1));
    assert_eq!(
        copies_and_added(&source, &written, &[], &["m.xml"]),
        Err(DocxEditError::verify(
            Some("m.xml"),
            "an added part is not after the source entries"
        ))
    );
    assert!(copies(&source, &written, &[]).is_err());
}

#[test]
fn a_kept_entry_after_a_longer_changed_entry_passes() {
    let source = zip(&[("a.xml", b"<a/>", TIME), ("b.xml", b"<b/>", TIME)]);
    let written = zip(&[
        ("a.xml", b"<a>a longer part</a>", TIME),
        ("b.xml", b"<b/>", TIME),
    ]);
    assert_eq!(copies(&source, &written, &["a.xml"]), Ok(1));
}

#[test]
fn a_kept_entry_with_another_time_is_refused() {
    let source = zip(&[("a.xml", b"<a/>", TIME), ("b.xml", b"<b/>", TIME)]);
    let written = zip(&[("a.xml", b"<a/>", TIME), ("b.xml", b"<b/>", TIME + 60)]);
    assert_eq!(
        copies(&source, &written, &[]),
        Err(DocxEditError::verify(
            Some("b.xml"),
            "the written entry is not a byte copy of the source entry"
        ))
    );
}

#[test]
fn a_written_package_with_another_entry_order_is_refused() {
    let source = zip(&[("a.xml", b"<a/>", TIME), ("b.xml", b"<b/>", TIME)]);
    let written = zip(&[("b.xml", b"<b/>", TIME), ("a.xml", b"<a/>", TIME)]);
    assert!(matches!(
        copies(&source, &written, &[]),
        Err(DocxEditError::Verify { part: Some(part), .. }) if part == "a.xml"
    ));
}

struct File<'a> {
    name: &'a [u8],
    utf8: bool,
    data: &'a [u8],
}

fn stored_zip_without_crc(files: &[File<'_>]) -> Vec<u8> {
    let u16_of = |len: usize| u16::try_from(len).unwrap().to_le_bytes();
    let u32_of = |len: usize| u32::try_from(len).unwrap().to_le_bytes();
    let mut out = Vec::new();
    let mut central = Vec::new();
    for file in files {
        let flags: u16 = if file.utf8 { 0x0800 } else { 0 };
        let offset = out.len();
        let fields = [
            20u16.to_le_bytes().as_slice(),
            &flags.to_le_bytes(),
            &0u16.to_le_bytes(),
            &0u16.to_le_bytes(),
            &0x21u16.to_le_bytes(),
            &0u32.to_le_bytes(),
            &u32_of(file.data.len()),
            &u32_of(file.data.len()),
            &u16_of(file.name.len()),
            &0u16.to_le_bytes(),
        ]
        .concat();
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&fields);
        out.extend_from_slice(file.name);
        out.extend_from_slice(file.data);
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&fields);
        central.extend_from_slice(&[0; 10]);
        central.extend_from_slice(&u32_of(offset));
        central.extend_from_slice(file.name);
    }
    let central_at = out.len();
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&u16_of(files.len()));
    out.extend_from_slice(&u16_of(files.len()));
    out.extend_from_slice(&u32_of(central.len()));
    out.extend_from_slice(&u32_of(central_at));
    out.extend_from_slice(&[0; 2]);
    out
}

#[test]
fn an_entry_with_a_name_that_is_not_utf8_is_checked_when_a_part_with_its_lossy_name_changed() {
    let changed = "a\u{FFFD}.xml";
    let raw: &[u8] = b"a\xff.xml";
    let file = |name, utf8, data| File { name, utf8, data };
    let source = stored_zip_without_crc(&[
        file(changed.as_bytes(), true, b"<a/>"),
        file(raw, false, b"<b/>"),
    ]);
    let written = stored_zip_without_crc(&[
        file(changed.as_bytes(), true, b"<a>new</a>"),
        file(raw, false, b"<c/>"),
    ]);
    assert!(
        matches!(
            copies(&source, &written, &[changed]),
            Err(DocxEditError::Verify { part: Some(_), .. })
        ),
        "{:?}",
        copies(&source, &written, &[changed])
    );
}

fn document(texts: &[&str]) -> Vec<u8> {
    let paragraphs: String = texts
        .iter()
        .map(|text| format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>"))
        .collect();
    format!(
        r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{paragraphs}</w:body></w:document>"#
    )
    .into_bytes()
}

#[test]
fn each_paragraph_must_have_the_text_of_its_origin() {
    const PART: &str = "word/document.xml";
    let before = document(&["One", "Two"]);
    let source = zip(&[(PART, &before, TIME)]);
    let (_, base) = index_part("deal.docx", PART, PartKind::Document, &before).unwrap();
    let revision = Revision::new(
        "deal.docx",
        Sha256Digest::of(&source),
        weavon_core::revision::AnalysisId::new("docx-edit-1"),
    );
    let publish_with = |after: &[&str], texts: [&str; 2]| {
        let origins = texts
            .iter()
            .enumerate()
            .map(|(at, text)| Origin {
                source_paragraph: Some(at),
                text_sha256: Sha256Digest::of(text.as_bytes()),
            })
            .collect();
        let edit = PartEdit {
            path: PART.to_owned(),
            kind: PartKind::Document,
            source_bytes: Some(&before),
            base: &base,
            bytes: document(after),
            origins,
        };
        publish(&source, &revision, vec![edit], ArchiveLimits::default())
    };
    let output = publish_with(&["Uno", "Two"], ["Uno", "Two"]).unwrap();
    assert_eq!(output.receipt.changes.len(), 1);
    let block = |block: u32| {
        DocxEditError::verify(
            Some(PART),
            format!("block {block} does not have the text of the edit"),
        )
    };
    assert_eq!(
        publish_with(&["Uno", "Dos"], ["Uno", "Two"]).unwrap_err(),
        block(2)
    );
    assert_eq!(
        publish_with(&["", "Two"], ["Uno", "Two"]).unwrap_err(),
        block(1)
    );
}
