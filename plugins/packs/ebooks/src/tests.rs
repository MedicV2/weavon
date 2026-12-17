#[path = "../tests/fixtures/mod.rs"]
mod fixtures;

use weavon_plugin_sdk::{Failure, run_on_bytes};

use crate::{MAX_DEPTH, MAX_INDEX_ENTRIES, MAX_TABLE_RECORDS, MAX_TEXT_BYTES, MAX_XML_BYTES};
use fixtures::*;

fn convert(input: &[u8]) -> String {
    let run = run_on_bytes(crate::run, input);
    assert_eq!(run.status, 0, "the plugin fails");
    canonical_outline(&run.output)
}

fn status(input: &[u8]) -> i32 {
    run_on_bytes(crate::run, input).status
}

const UNKNOWN: i32 = Failure::UnknownFormat.status();
const MALFORMED: i32 = Failure::Malformed.status();
const LIMIT: i32 = Failure::Limit.status();
const ENCRYPTED: i32 = Failure::Encrypted.status();

#[test]
fn comic_gives_metadata_and_pages_in_natural_order() {
    assert_eq!(convert(&comic()), COMIC_OUTLINE);
}

#[test]
fn comic_info_in_utf16_gives_the_same_metadata() {
    let declared = COMIC_INFO.replace("utf-8", "utf-16");
    for little_endian in [true, false] {
        let files = comic_files(&utf16(&declared, little_endian));
        assert_eq!(convert(&zip_owned(&files)), COMIC_OUTLINE);
    }
}

#[test]
fn comic_without_comic_info_counts_its_pages() {
    let files: Vec<(String, Vec<u8>)> = comic_files(b"")
        .into_iter()
        .filter(|(name, _)| !name.ends_with("ComicInfo.xml"))
        .collect();
    assert_eq!(
        convert(&zip_owned(&files)),
        "\
meta page-count: 3
figure#page-1 (Page 1)> plain: ![Page 1](comic/page1.jpg)
figure#page-2 (Page 2)> plain: ![Page 2](comic/page2.jpg)
figure#page-3 (Page 3)> plain: ![Page 3](comic/page10.jpg)"
    );
}

#[test]
fn archive_without_pages_or_comic_info_is_no_comic() {
    assert_eq!(status(&zip(&[("readme.txt", b"text")])), UNKNOWN);
}

#[test]
fn screenplay_gives_title_page_scenes_and_dialogue() {
    assert_eq!(convert(FDX.as_bytes()), FDX_OUTLINE);
}

#[test]
fn screenplay_in_utf16_gives_the_same_document() {
    let declared = FDX.replace("UTF-8", "UTF-16");
    for little_endian in [true, false] {
        assert_eq!(convert(&utf16(&declared, little_endian)), FDX_OUTLINE);
    }
}

#[test]
fn unknown_input_is_refused() {
    assert_eq!(status(b"plain text"), UNKNOWN);
    assert_eq!(status(b""), UNKNOWN);
    assert_eq!(status(b"<?xml version=\"1.0\"?><FinalDraftX/>"), UNKNOWN);
}

#[test]
fn xps_gives_core_properties_and_page_text_in_reading_order() {
    assert_eq!(convert(&xps(false)), XPS_OUTLINE);
}

#[test]
fn openxps_gives_the_same_document() {
    assert_eq!(convert(&xps(true)), XPS_OUTLINE);
}

#[test]
fn xps_part_in_utf16_and_in_pieces_gives_the_same_document() {
    let mut files = xps_files(false);
    for (name, data) in &mut files {
        if name.ends_with("1.fpage") {
            let text = String::from_utf8(data.clone()).expect("the page is UTF-8");
            *data = utf16(&text, true);
        }
    }
    let (name, page) = files
        .iter()
        .find(|(name, _)| name.ends_with("2.fpage"))
        .cloned()
        .expect("the package has page 2");
    files.retain(|(other, _)| *other != name);
    let (first, second) = page.split_at(40);
    files.push((format!("{name}/[0].piece"), first.to_vec()));
    files.push((format!("{name}/[1].last.piece"), second.to_vec()));
    assert_eq!(convert(&zip_owned(&files)), XPS_OUTLINE);
}

#[test]
fn xps_without_its_page_is_malformed() {
    let files: Vec<(String, Vec<u8>)> = xps_files(false)
        .into_iter()
        .filter(|(name, _)| !name.ends_with("2.fpage"))
        .collect();
    assert_eq!(status(&zip_owned(&files)), MALFORMED);
}

#[test]
fn mobi_book_gives_exth_metadata_and_its_html() {
    for packing in [Packing::None, Packing::PalmDoc, Packing::Huffman] {
        assert_eq!(convert(&mobi_book(packing)), mobi_outline());
    }
}

#[test]
fn kf8_book_rebuilds_its_files_from_skeletons_and_fragments() {
    for packing in [Packing::None, Packing::PalmDoc, Packing::Huffman] {
        assert_eq!(convert(&kf8_book(packing)), KF8_OUTLINE);
    }
}

#[test]
fn combined_book_gives_its_kf8_part() {
    assert_eq!(convert(&combined_book()), KF8_OUTLINE);
}

#[test]
fn text_past_the_text_length_is_not_read() {
    let html = mobi_html();
    let padded = format!("{html}<p>Past the end.</p>");
    let book = mobi_book_with(padded.as_bytes(), Packing::PalmDoc, |header| {
        header.text_length = html.len() as u32;
    });
    assert_eq!(convert(&book), mobi_outline());
}

#[test]
fn kf8_boundary_of_no_record_gives_the_mobi_text() {
    let book = mobi_book_with(mobi_html().as_bytes(), Packing::PalmDoc, |header| {
        header.exth.push((121, NONE.to_be_bytes().to_vec()));
    });
    assert_eq!(convert(&book), mobi_outline());
}

#[test]
fn palmdoc_text_gives_paragraphs_in_windows_1252() {
    assert_eq!(convert(&palmdoc()), PALMDOC_OUTLINE);
}

fn positions(bytes: &[u8], part: &[u8]) -> Vec<usize> {
    bytes
        .windows(part.len())
        .enumerate()
        .filter(|(_, window)| *window == part)
        .map(|(at, _)| at)
        .collect()
}

fn find(bytes: &[u8], part: &[u8]) -> usize {
    match positions(bytes, part)[..] {
        [at] => at,
        ref found => panic!("the bytes have the part {} times, not once", found.len()),
    }
}

fn replaced(mut bytes: Vec<u8>, part: &[u8], with: &[u8]) -> Vec<u8> {
    let at = find(&bytes, part);
    bytes.splice(at..at + part.len(), with.iter().copied());
    bytes
}

fn kindle_status(change: impl FnOnce(&mut Header)) -> i32 {
    status(&mobi_book_with(
        mobi_html().as_bytes(),
        Packing::PalmDoc,
        change,
    ))
}

#[test]
fn book_with_drm_is_encrypted() {
    assert_eq!(kindle_status(|header| header.encryption = 2), ENCRYPTED);
}

#[test]
fn broken_mobi_headers_are_malformed() {
    assert_eq!(kindle_status(|header| header.encoding = 1200), MALFORMED);
    assert_eq!(kindle_status(|header| header.text_length += 1), MALFORMED);
    assert_eq!(kindle_status(|header| header.record_count += 40), MALFORMED);
    assert_eq!(kindle_status(|header| header.first_non_book = 2), MALFORMED);
    assert_eq!(
        kindle_status(|header| header.exth.push((121, 1u32.to_be_bytes().to_vec()))),
        MALFORMED
    );
    assert_eq!(
        kindle_status(|header| header.exth.push((121, vec![1]))),
        MALFORMED
    );
    let book = replaced(
        mobi_book(Packing::PalmDoc),
        b"MOBI\0\0\0\xE8",
        b"MOBX\0\0\0\xE8",
    );
    assert_eq!(status(&book), MALFORMED);
    let mut book = mobi_book_with(mobi_html().as_bytes(), Packing::PalmDoc, |header| {
        header.exth.clear();
    });
    let offset = |at: usize| u32::from_be_bytes(book[at..at + 4].try_into().expect("4 bytes"));
    let (start, end) = (offset(78), offset(86));
    let header_len = end - start - 16 + 1;
    let at = start as usize + 20;
    book[at..at + 4].copy_from_slice(&header_len.to_be_bytes());
    assert_eq!(status(&book), MALFORMED);
}

#[test]
fn caps_of_the_text_and_the_tables_are_limits() {
    let text_length = u32::try_from(MAX_TEXT_BYTES + 1).expect("the cap is below 4 GiB");
    assert_eq!(
        kindle_status(|header| header.text_length = text_length),
        LIMIT
    );
    let huff = |header: &mut Header| header.huff.1 = MAX_TABLE_RECORDS + 1;
    assert_eq!(
        status(&mobi_book_with(b"<p>x</p>", Packing::Huffman, huff)),
        LIMIT
    );
    let records = (MAX_TABLE_RECORDS + 1).to_be_bytes();
    let book = kf8_book(Packing::None);
    let mut first_index = find(
        &book,
        b"INDX\0\0\0\xC0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x01\0\0\0\0\0\0\0\0\0\0\0\x02",
    );
    first_index += 24;
    let mut book = book;
    book[first_index..first_index + 4].copy_from_slice(&records);
    assert_eq!(status(&book), LIMIT);
    let entries = u32::try_from(MAX_INDEX_ENTRIES + 1).expect("the cap is below 4 GiB");
    let mut book = kf8_book(Packing::None);
    for at in positions(&book, b"INDX\0\0\0\xC0") {
        if book[at + 20..at + 24] != [0; 4] {
            book[at + 24..at + 28].copy_from_slice(&entries.to_be_bytes());
        }
    }
    assert_eq!(status(&book), LIMIT);
}

#[test]
fn damaged_palmdb_files_are_malformed() {
    let book = mobi_book(Packing::PalmDoc);
    assert_eq!(status(&book[..book.len() - 100]), MALFORMED);
    let mut swapped = book.clone();
    let (first, second) = (78 + 8, 78 + 16);
    let entry: Vec<u8> = swapped[first..first + 4].to_vec();
    swapped.copy_within(second..second + 4, first);
    swapped[second..second + 4].copy_from_slice(&entry);
    assert_eq!(status(&swapped), MALFORMED);
    let mut past_end = book;
    past_end[78..82].copy_from_slice(&u32::MAX.to_be_bytes());
    assert_eq!(status(&past_end), MALFORMED);
}

#[test]
fn broken_compressed_records_are_malformed() {
    let back_reference = [b'a', 0x80, 0x10];
    assert_eq!(
        status(&mobi_of_record(Packing::PalmDoc, &back_reference, 3)),
        MALFORMED
    );
    let truncated_literal = [0x05, b'a'];
    assert_eq!(
        status(&mobi_of_record(Packing::PalmDoc, &truncated_literal, 1)),
        MALFORMED
    );
    let loop_phrase = Huff::pack(b"<p>x");
    assert_eq!(
        status(&mobi_of_record(Packing::Huffman, &loop_phrase, 4)),
        MALFORMED
    );
    let mut palmdoc_huff = palmdoc();
    let record0: [u8; 4] = palmdoc_huff[78..82]
        .try_into()
        .expect("the table has record 0");
    let record0 = u32::from_be_bytes(record0) as usize;
    palmdoc_huff[record0..record0 + 2].copy_from_slice(&17480u16.to_be_bytes());
    assert_eq!(status(&palmdoc_huff), MALFORMED);
}

#[test]
fn broken_kf8_indexes_are_malformed() {
    let insert = KF8_SKELETONS[0]
        .find("</body>")
        .expect("the skeleton has a body");
    let label = format!("{insert:010}");
    let book = replaced(kf8_book(Packing::None), label.as_bytes(), b"9999999999");
    assert_eq!(status(&book), MALFORMED);
    let book = replaced(kf8_book(Packing::None), label.as_bytes(), b"00000000x0");
    assert_eq!(status(&book), MALFORMED);
    let mut book = kf8_book(Packing::None);
    let fdst = find(&book, b"FDST");
    book[fdst + 16..fdst + 20].copy_from_slice(&u32::MAX.to_be_bytes());
    assert_eq!(status(&book), MALFORMED);
    let mut book = kf8_book(Packing::None);
    for at in positions(&book, b"TAGX") {
        book[at + 3] = b'Y';
    }
    assert_eq!(status(&book), MALFORMED);
}

fn as_fdx(
    input: &weavon_plugin_sdk::Input,
    output: &mut weavon_plugin_sdk::Output,
) -> Result<(), Failure> {
    crate::convert(input, output, Some(crate::Format::Fdx))
}

fn as_mobi(
    input: &weavon_plugin_sdk::Input,
    output: &mut weavon_plugin_sdk::Output,
) -> Result<(), Failure> {
    crate::convert(input, output, Some(crate::Format::Mobi))
}

fn as_cbz(
    input: &weavon_plugin_sdk::Input,
    output: &mut weavon_plugin_sdk::Output,
) -> Result<(), Failure> {
    crate::convert(input, output, Some(crate::Format::Cbz))
}

fn as_azw3(
    input: &weavon_plugin_sdk::Input,
    output: &mut weavon_plugin_sdk::Output,
) -> Result<(), Failure> {
    crate::convert(input, output, Some(crate::Format::Azw3))
}

#[test]
fn format_hint_reads_the_input_as_that_format() {
    let hinted = |entry, input: &[u8]| run_on_bytes(entry, input);
    let kf8 = hinted(
        as_azw3 as weavon_plugin_sdk::Entry,
        &kf8_book(Packing::PalmDoc),
    );
    assert_eq!(kf8.status, 0);
    assert_eq!(canonical_outline(&kf8.output), KF8_OUTLINE);
    assert_eq!(hinted(as_fdx, &kf8_book(Packing::PalmDoc)).status, UNKNOWN);
    assert_eq!(hinted(as_mobi, &comic()).status, UNKNOWN);
    assert_eq!(hinted(as_cbz, &xps(false)).status, UNKNOWN);
}

#[test]
fn format_names_are_the_names_of_the_descriptor() {
    for format in crate::Format::ALL {
        assert_eq!(crate::Format::from_name(format.name()), Some(format));
        assert!(
            include_str!("../plugin.json").contains(&format!("\"name\": \"{}\"", format.name()))
        );
    }
    assert_eq!(crate::Format::from_name("epub"), None);
}

fn stored(files: &[(&str, &[u8])]) -> Vec<u8> {
    stored_zip(files, 0, false).to_vec()
}

fn encrypted(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut archive = stored(files);
    for (signature, flags) in [(&b"PK\x03\x04"[..], 6), (b"PK\x01\x02", 8)] {
        for at in positions(&archive, signature) {
            archive[at + flags] |= 1;
        }
    }
    archive
}

#[test]
fn hostile_archives_end_with_a_status() {
    let page: &[u8] = b"\xFF\xD8 page";
    let info = COMIC_INFO.as_bytes();
    let bomb = vec![b' '; 2 << 20];
    assert_eq!(
        status(&zip(&[("ComicInfo.xml", &bomb), ("1.jpg", page)])),
        LIMIT
    );
    let huge = vec![b' '; (MAX_XML_BYTES + 1) as usize];
    assert_eq!(
        status(&stored(&[("ComicInfo.xml", &huge), ("1.jpg", page)])),
        LIMIT
    );
    let damaged = replaced(
        stored(&[("ComicInfo.xml", info), ("1.jpg", page)]),
        b"The Long Night",
        b"The Long Nigh!",
    );
    assert_eq!(status(&damaged), MALFORMED);
    assert_eq!(
        status(&stored(&[("1.jpg", page), ("1.jpg", page)])),
        MALFORMED
    );
    assert_eq!(status(&encrypted(&[("1.jpg", page)])), ENCRYPTED);
    let package = xps_files(false);
    let parts: Vec<(&str, &[u8])> = package
        .iter()
        .map(|(name, data)| (name.as_str(), data.as_slice()))
        .collect();
    assert_eq!(status(&encrypted(&parts)), ENCRYPTED);
}

#[test]
fn hostile_xml_ends_with_a_limit() {
    let deep = format!(
        "<ComicInfo>{}{}</ComicInfo>",
        "<a>".repeat(MAX_DEPTH + 1),
        "</a>".repeat(MAX_DEPTH + 1)
    );
    assert_eq!(status(&zip(&[("ComicInfo.xml", deep.as_bytes())])), LIMIT);
    let mut entities = String::from(
        "<?xml version=\"1.0\"?><!DOCTYPE FinalDraft [<!ENTITY a0 \"xxxxxxxxxxxxxxxx\">",
    );
    for level in 1..12 {
        let previous = format!("&a{};", level - 1);
        entities.push_str(&format!("<!ENTITY a{level} \"{}\">", previous.repeat(8)));
    }
    entities.push_str(
        "]><FinalDraft><Content><Paragraph><Text>&a11;</Text></Paragraph></Content></FinalDraft>",
    );
    assert_eq!(status(entities.as_bytes()), LIMIT);
    let declarations: String = (0..=crate::xml::LIMITS.max_entities)
        .map(|number| format!("<!ENTITY e{number} \"x\">"))
        .collect();
    let flood = format!("<!DOCTYPE ComicInfo [{declarations}]><ComicInfo/>");
    let page: &[u8] = b"\xFF\xD8 page";
    assert_eq!(
        status(&zip(&[
            ("ComicInfo.xml", flood.as_bytes()),
            ("1.jpg", page)
        ])),
        LIMIT
    );
    let large = format!(
        "<FinalDraft>{}</FinalDraft>",
        " ".repeat(MAX_XML_BYTES as usize)
    );
    assert_eq!(status(large.as_bytes()), LIMIT);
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
    assert_eq!(status(&huffman_book(&[aliased])), LIMIT);
    let records = 100;
    let pair = [Huff::plain_phrase(0x7FFF), Huff::plain_phrase(0x7FFF)].concat();
    let wide = Huff::cdic(2 * records, 1, &[4, 4 + 2 + 0x7FFF], &pair);
    assert_eq!(status(&huffman_book(&vec![wide; records as usize])), LIMIT);
    assert_eq!(status(&expanding_huffman_book()), LIMIT);
}

fn fdx_of(content: &str, title_page: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><FinalDraft DocumentType=\"Script\" Version=\"5\"><Content>{content}</Content><TitlePage><Content>{title_page}</Content></TitlePage></FinalDraft>"
    )
}

#[test]
fn repeated_styles_wrap_the_text_once() {
    let style = ["Bold"; 10_000].join("+");
    let paragraph = format!(
        "<Paragraph Type=\"Action\"><Text Style=\"{style}+Italic+AllCaps\">loud</Text></Paragraph>"
    );
    let title = format!("<Paragraph><Text Style=\"{style}\">Title</Text></Paragraph>");
    assert_eq!(
        convert(fdx_of(&paragraph, &title).as_bytes()),
        "\
meta title: Title
div.title-page> para: [b:Title]
para: [i:[b:LOUD]]"
    );
}

#[test]
fn screenplay_styles_give_superscript_and_subscript() {
    let paragraph = "<Paragraph Type=\"Action\"><Text>E = mc</Text><Text Style=\"Superscript\">2</Text><Text> and H</Text><Text Style=\"Subscript\">2</Text><Text>O</Text></Paragraph>";
    assert_eq!(
        convert(fdx_of(paragraph, "").as_bytes()),
        "para: E = mc[sup:2] and H[sub:2]O"
    );
}

#[test]
fn index_numbers_past_32_bits_are_malformed() {
    let position = kf8_book_with(|skeletons, _| skeletons[0].numbers[1] |= 1 << 32);
    assert_eq!(status(&position), MALFORMED);
    let length = kf8_book_with(|_, fragments| fragments[0].numbers[4] |= 1 << 32);
    assert_eq!(status(&length), MALFORMED);
}

fn in_pieces(files: &mut Vec<(String, Vec<u8>)>, name: &str) {
    let at = files
        .iter()
        .position(|(other, _)| other == name)
        .expect("the package has the part");
    let (_, data) = files.remove(at);
    let (first, second) = data.split_at(data.len() / 2);
    files.push((format!("{name}/[0].piece"), first.to_vec()));
    files.push((format!("{name}/[1].last.piece"), second.to_vec()));
}

#[test]
fn xps_relationships_in_pieces_give_the_same_document() {
    for open in [false, true] {
        let mut files = xps_files(open);
        in_pieces(&mut files, "_rels/.rels");
        assert_eq!(convert(&zip_owned(&files)), XPS_OUTLINE);
    }
}

#[test]
fn xps_story_fragments_give_the_reading_order() {
    for open in [false, true] {
        let files = xps_story_files(open, false);
        assert_eq!(convert(&zip_owned(&files)), XPS_COLUMNS_OUTLINE);
        let mut files = xps_story_files(open, true);
        assert_eq!(convert(&zip_owned(&files)), XPS_STORY_OUTLINE);
        in_pieces(&mut files, "Documents/1/Pages/_rels/1.fpage.rels");
        assert_eq!(convert(&zip_owned(&files)), XPS_STORY_OUTLINE);
    }
}

#[test]
fn xps_package_with_pages_of_any_name_is_found_from_its_relationships() {
    let files: Vec<(String, Vec<u8>)> = xps_files(false)
        .into_iter()
        .map(|(name, data)| match name.as_str() {
            "[Content_Types].xml" => (
                name,
                br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Override PartName="/Documents/1/Pages/1.xml" ContentType="application/vnd.ms-package.xps-fixedpage+xml"/><Override PartName="/Documents/1/Pages/2.xml" ContentType="application/vnd.ms-package.xps-fixedpage+xml"/><Override PartName="/Documents/1/Pages/3.xml" ContentType="application/vnd.ms-package.xps-fixedpage+xml"/></Types>"#.to_vec(),
            ),
            _ => (
                name.replace(".fpage", ".xml"),
                String::from_utf8(data)
                    .expect("the part is UTF-8")
                    .replace(".fpage", ".xml")
                    .into_bytes(),
            ),
        })
        .collect();
    assert!(files.iter().all(|(name, _)| !name.contains(".fpage")));
    assert_eq!(convert(&zip_owned(&files)), XPS_OUTLINE);
}

#[test]
fn filepos_with_spaces_around_the_equals_sign_has_its_anchor() {
    let original = MOBI_HTML
        .find("<h2>")
        .expect("the book has a second chapter");
    let spaced = MOBI_HTML.replace("filepos=0000000000", "filepos = \"0000000000\"");
    let target = spaced.find("<h2>").expect("the book has a second chapter");
    let html = spaced.replace("0000000000", &format!("{target:010}"));
    let book = mobi_book_with(html.as_bytes(), Packing::None, |_| {});
    assert_eq!(
        convert(&book),
        mobi_outline().replace(&format!("filepos{original}"), &format!("filepos{target}"))
    );
}

fn deflated_comic(info: RawEntry) -> Vec<u8> {
    raw_zip(&[info, RawEntry::stored(b"1.jpg", b"\xFF\xD8 page")])
}

#[test]
fn deflated_entry_with_bytes_after_its_end_is_malformed() {
    let info = COMIC_INFO.as_bytes();
    assert_eq!(
        status(&deflated_comic(RawEntry::deflated(b"ComicInfo.xml", info))),
        0
    );
    let mut padded = RawEntry::deflated(b"ComicInfo.xml", info);
    padded.data.extend_from_slice(b"junk");
    assert_eq!(status(&deflated_comic(padded)), MALFORMED);
}

#[test]
fn zip64_end_record_with_a_bad_length_is_malformed() {
    let page: &[u8] = b"\xFF\xD8 page";
    let archive = stored_zip(&[("1.jpg", page)], 0, true).to_vec();
    assert_eq!(status(&archive), 0);
    let at = find(&archive, b"PK\x06\x06") + 4;
    for size in [43u64, 44 + 1, 44 + 1000, u64::MAX] {
        let mut archive = archive.clone();
        archive[at..at + 8].copy_from_slice(&size.to_le_bytes());
        assert_eq!(status(&archive), MALFORMED, "{size}");
    }
}

fn page_path(entry: RawEntry) -> String {
    let outline = convert(&raw_zip(&[entry]));
    let line = outline
        .lines()
        .find(|line| line.starts_with("figure#page-1"))
        .expect("the comic has a page");
    line.rsplit_once("](")
        .and_then(|(_, path)| path.strip_suffix(')'))
        .expect("the page has an image")
        .to_owned()
}

#[test]
fn entry_names_are_code_page_437_unless_marked_as_unicode() {
    let page: &[u8] = b"\xFF\xD8 page";
    let raw = b"\xC3\xA9.jpg";
    assert_eq!(
        page_path(RawEntry::stored(raw, page)),
        "\u{251C}\u{2310}.jpg"
    );
    let utf8 = RawEntry {
        flags: UTF8_NAME,
        ..RawEntry::stored(raw, page)
    };
    assert_eq!(page_path(utf8), "\u{E9}.jpg");
    let cp437 = b"\x82.jpg";
    let marked =
        RawEntry::stored(cp437, page).unicode_path(name_crc(cp437), "\u{C9}t\u{E9}.jpg".as_bytes());
    assert_eq!(page_path(marked), "\u{C9}t\u{E9}.jpg");
    let stale = RawEntry::stored(cp437, page)
        .unicode_path(name_crc(b"other.jpg"), "\u{C9}t\u{E9}.jpg".as_bytes());
    assert_eq!(page_path(stale), "\u{E9}.jpg");
}

#[test]
fn unicode_path_field_that_is_not_utf8_gives_the_raw_name() {
    let page: &[u8] = b"\xFF\xD8 page";
    let cp437 = b"\x82.jpg";
    let corrupt = RawEntry::stored(cp437, page).unicode_path(name_crc(cp437), b"\xC9t\xE9.jpg");
    assert_eq!(page_path(corrupt), "\u{E9}.jpg");
}

#[test]
fn nested_phrases_count_toward_the_dictionary_cap() {
    assert_eq!(status(&nested_huffman_book(100)), LIMIT);
}

#[test]
fn xps_story_reference_to_a_named_canvas_orders_its_glyphs() {
    for open in [false, true] {
        let files = xps_canvas_story_files(open);
        assert_eq!(convert(&zip_owned(&files)), XPS_STORY_OUTLINE);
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
fn screenplay_line_breaks_in_a_text_run_are_kept() {
    let paragraph = "<Paragraph Type=\"Action\"><Text xml:space=\"preserve\">First&#10;Second</Text><Text>&#13;&#10;Third</Text></Paragraph>";
    assert_eq!(
        convert(fdx_of(paragraph, "").as_bytes()),
        "para: First<br>Second<br>Third"
    );
}

#[test]
fn screenplay_after_a_long_prolog_is_found() {
    let comment = format!("<!--{}-->", "x".repeat(4096));
    let screenplay = FDX.replacen("?>", &format!("?>{comment}<?app note?>"), 1);
    assert_eq!(convert(screenplay.as_bytes()), FDX_OUTLINE);
    let hinted = run_on_bytes(as_fdx, screenplay.as_bytes());
    assert_eq!(hinted.status, 0);
    assert_eq!(canonical_outline(&hinted.output), FDX_OUTLINE);
}
