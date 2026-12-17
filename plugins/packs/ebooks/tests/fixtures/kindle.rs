use std::collections::HashMap;

pub(crate) const NONE: u32 = u32::MAX;
const PALMDB_HEADER: usize = 78;

pub(crate) fn palmdb(name: &str, kind: &[u8; 8], records: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![0; PALMDB_HEADER];
    out[..name.len()].copy_from_slice(name.as_bytes());
    out[60..68].copy_from_slice(kind);
    let count = u16::try_from(records.len()).expect("the book has few records");
    out[76..78].copy_from_slice(&count.to_be_bytes());
    let mut offset = PALMDB_HEADER + 8 * records.len() + 2;
    for (index, record) in records.iter().enumerate() {
        out.extend_from_slice(&(offset as u32).to_be_bytes());
        out.extend_from_slice(&(index as u32).to_be_bytes());
        offset += record.len();
    }
    out.extend_from_slice(&[0, 0]);
    for record in records {
        out.extend_from_slice(record);
    }
    out
}

fn put_u16(record: &mut [u8], at: usize, value: u16) {
    record[at..at + 2].copy_from_slice(&value.to_be_bytes());
}

fn put_u32(record: &mut [u8], at: usize, value: u32) {
    record[at..at + 4].copy_from_slice(&value.to_be_bytes());
}

#[derive(Clone)]
pub(crate) struct Header {
    pub(crate) compression: u16,
    pub(crate) text_length: u32,
    pub(crate) record_count: u16,
    pub(crate) encryption: u16,
    pub(crate) encoding: u32,
    pub(crate) version: u32,
    pub(crate) full_name: String,
    pub(crate) exth: Vec<(u32, Vec<u8>)>,
    pub(crate) extra_flags: u16,
    pub(crate) huff: (u32, u32),
    pub(crate) first_non_book: u32,
    pub(crate) fdst: u32,
    pub(crate) fragments: u32,
    pub(crate) skeletons: u32,
}

impl Header {
    pub(crate) fn new(version: u32) -> Header {
        Header {
            compression: 1,
            text_length: 0,
            record_count: 0,
            encryption: 0,
            encoding: 65001,
            version,
            full_name: String::new(),
            exth: Vec::new(),
            extra_flags: 0,
            huff: (NONE, 0),
            first_non_book: NONE,
            fdst: NONE,
            fragments: NONE,
            skeletons: NONE,
        }
    }

    pub(crate) fn record(&self) -> Vec<u8> {
        let header_len: usize = if self.version >= 8 { 264 } else { 232 };
        let mut record = vec![0; 16 + header_len];
        put_u16(&mut record, 0, self.compression);
        put_u32(&mut record, 4, self.text_length);
        put_u16(&mut record, 8, self.record_count);
        put_u16(&mut record, 10, 4096);
        put_u16(&mut record, 12, self.encryption);
        record[16..20].copy_from_slice(b"MOBI");
        put_u32(&mut record, 20, header_len as u32);
        put_u32(&mut record, 24, 2);
        put_u32(&mut record, 28, self.encoding);
        put_u32(&mut record, 36, self.version);
        record[40..80].fill(0xFF);
        put_u32(&mut record, 80, self.first_non_book);
        put_u32(&mut record, 108, NONE);
        put_u32(&mut record, 112, self.huff.0);
        put_u32(&mut record, 116, self.huff.1);
        put_u32(
            &mut record,
            128,
            if self.exth.is_empty() { 0 } else { 0x40 },
        );
        put_u32(&mut record, 240, u32::from(self.extra_flags));
        if self.version >= 8 {
            put_u32(&mut record, 192, self.fdst);
            put_u32(&mut record, 248, self.fragments);
            put_u32(&mut record, 252, self.skeletons);
        }
        if !self.exth.is_empty() {
            let mut exth = Vec::new();
            for (kind, data) in &self.exth {
                exth.extend_from_slice(&kind.to_be_bytes());
                exth.extend_from_slice(&(data.len() as u32 + 8).to_be_bytes());
                exth.extend_from_slice(data);
            }
            let len = 12 + exth.len();
            record.extend_from_slice(b"EXTH");
            record.extend_from_slice(&(len as u32).to_be_bytes());
            record.extend_from_slice(&(self.exth.len() as u32).to_be_bytes());
            record.extend_from_slice(&exth);
            record.resize(record.len().next_multiple_of(4), 0);
        }
        let name_at = record.len();
        put_u32(&mut record, 84, name_at as u32);
        put_u32(&mut record, 88, self.full_name.len() as u32);
        record.extend_from_slice(self.full_name.as_bytes());
        record.resize(record.len() + 2, 0);
        record.resize(record.len().next_multiple_of(4), 0);
        record
    }
}

pub(crate) fn palmdoc_compress(text: &[u8]) -> Vec<u8> {
    let is_plain = |byte: u8| byte == 0 || (0x09..0x80).contains(&byte);
    let mut last: HashMap<&[u8], usize> = HashMap::new();
    let mut out = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let copy = text.get(at..at + 3).and_then(|key| {
            let start = *last.get(key)?;
            let distance = at - start;
            let len = (0..10)
                .take_while(|&len| {
                    text.get(at + len)
                        .is_some_and(|byte| *byte == text[start + len])
                })
                .count();
            (distance < 2048 && len >= 3).then_some((distance, len))
        });
        let used = if let Some((distance, len)) = copy {
            let pair = 0x8000 | ((distance as u16) << 3) | (len as u16 - 3);
            out.extend_from_slice(&pair.to_be_bytes());
            len
        } else if text[at] == b' '
            && text
                .get(at + 1)
                .is_some_and(|next| (0x40..0x80).contains(next))
        {
            out.push(text[at + 1] ^ 0x80);
            2
        } else if is_plain(text[at]) {
            out.push(text[at]);
            1
        } else {
            let run = text[at..]
                .iter()
                .take(8)
                .take_while(|byte| !is_plain(**byte))
                .count();
            out.push(run as u8);
            out.extend_from_slice(&text[at..at + run]);
            run
        };
        for start in at..at + used {
            if let Some(key) = text.get(start..start + 3) {
                last.insert(key, start);
            }
        }
        at += used;
    }
    out
}

pub(crate) struct Huff;

const PACKED_PHRASE: &[u8] = b"<p>";
const PLAIN_PHRASE: &[u8] = b"the ";

struct Bits {
    bytes: Vec<u8>,
    len: usize,
}

impl Bits {
    fn push(&mut self, value: u32, count: usize) {
        for bit in (0..count).rev() {
            if self.len.is_multiple_of(8) {
                self.bytes.push(0);
            }
            if value >> bit & 1 == 1 {
                let last = self.bytes.len() - 1;
                self.bytes[last] |= 0x80 >> (self.len % 8);
            }
            self.len += 1;
        }
    }
}

impl Huff {
    pub(crate) fn records(self_referencing: bool) -> Vec<Vec<u8>> {
        let mut huff = Vec::new();
        huff.extend_from_slice(b"HUFF\0\0\0\x18");
        huff.extend_from_slice(&24u32.to_be_bytes());
        huff.extend_from_slice(&(24u32 + 1024).to_be_bytes());
        huff.extend_from_slice(&[0; 8]);
        for byte in 0..=255u32 {
            let value: u32 = if byte == 255 {
                8
            } else {
                (256 << 8) | 0x80 | 8
            };
            huff.extend_from_slice(&value.to_be_bytes());
        }
        for length in 1..=32u32 {
            let (low, high): (u32, u32) = match length {
                8 => (0x100, 0),
                9 => (0x1FE, 0x1FF),
                _ => (0, 0),
            };
            huff.extend_from_slice(&low.to_be_bytes());
            huff.extend_from_slice(&high.to_be_bytes());
        }
        let packed = if self_referencing {
            let mut bits = Bits {
                bytes: Vec::new(),
                len: 0,
            };
            bits.push(0x1FF, 9);
            bits.bytes
        } else {
            Huff::pack_bytes(PACKED_PHRASE)
        };
        let mut phrases: Vec<(bool, Vec<u8>)> =
            vec![(false, packed), (true, PLAIN_PHRASE.to_vec())];
        phrases.extend((0..=254u8).map(|byte| (true, vec![byte])));
        let total = phrases.len() as u32;
        let cdic = |phrases: &[(bool, Vec<u8>)]| {
            let mut table = Vec::new();
            let mut data = Vec::new();
            for (plain, bytes) in phrases {
                table.extend_from_slice(&((2 * phrases.len() + data.len()) as u16).to_be_bytes());
                let flag = if *plain { 0x8000 } else { 0 };
                data.extend_from_slice(&(bytes.len() as u16 | flag).to_be_bytes());
                data.extend_from_slice(bytes);
            }
            let mut record = b"CDIC\0\0\0\x10".to_vec();
            record.extend_from_slice(&total.to_be_bytes());
            record.extend_from_slice(&8u32.to_be_bytes());
            record.extend_from_slice(&table);
            record.extend_from_slice(&data);
            record
        };
        vec![huff, cdic(&phrases[..256]), cdic(&phrases[256..])]
    }

    fn pack_bytes(text: &[u8]) -> Vec<u8> {
        let mut bits = Bits {
            bytes: Vec::new(),
            len: 0,
        };
        for byte in text {
            bits.push(254 - u32::from(*byte), 8);
        }
        bits.bytes
    }

    pub(crate) fn cdic(total: u32, bits: u32, offsets: &[u16], data: &[u8]) -> Vec<u8> {
        let mut record = b"CDIC\0\0\0\x10".to_vec();
        record.extend_from_slice(&total.to_be_bytes());
        record.extend_from_slice(&bits.to_be_bytes());
        for offset in offsets {
            record.extend_from_slice(&offset.to_be_bytes());
        }
        record.extend_from_slice(data);
        record
    }

    pub(crate) fn plain_phrase(len: u16) -> Vec<u8> {
        let mut phrase = (len | 0x8000).to_be_bytes().to_vec();
        phrase.resize(2 + usize::from(len), b'x');
        phrase
    }

    pub(crate) fn pack(text: &[u8]) -> Vec<u8> {
        let mut bits = Bits {
            bytes: Vec::new(),
            len: 0,
        };
        let mut at = 0;
        while at < text.len() {
            let rest = &text[at..];
            if rest.starts_with(PACKED_PHRASE) {
                bits.push(0x1FF, 9);
                at += PACKED_PHRASE.len();
            } else if rest.starts_with(PLAIN_PHRASE) {
                bits.push(0x1FE, 9);
                at += PLAIN_PHRASE.len();
            } else {
                bits.push(254 - u32::from(rest[0]), 8);
                at += 1;
            }
        }
        bits.bytes
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Packing {
    None,
    PalmDoc,
    Huffman,
}

impl Packing {
    fn code(self) -> u16 {
        match self {
            Packing::None => 1,
            Packing::PalmDoc => 2,
            Packing::Huffman => 17480,
        }
    }
}

pub(crate) const EXTRA_FLAGS: u16 = 0b11;

pub(crate) fn text_records(text: &[u8], size: usize, packing: Packing) -> Vec<Vec<u8>> {
    let mut records = Vec::new();
    for (index, chunk) in text.chunks(size).enumerate() {
        let mut record = match packing {
            Packing::None => chunk.to_vec(),
            Packing::PalmDoc => palmdoc_compress(chunk),
            Packing::Huffman => Huff::pack(chunk),
        };
        let next = text.get((index + 1) * size..).unwrap_or_default();
        let overlap: Vec<u8> = next
            .iter()
            .take(3)
            .take_while(|byte| **byte & 0xC0 == 0x80)
            .copied()
            .collect();
        record.extend_from_slice(&overlap);
        record.push(overlap.len() as u8);
        record.extend_from_slice(&[0xAB, 0xCD, 0x83]);
        records.push(record);
    }
    records
}

fn forward_number(value: u64) -> Vec<u8> {
    let mut bytes = vec![(value & 0x7F) as u8 | 0x80];
    let mut rest = value >> 7;
    while rest > 0 {
        bytes.insert(0, (rest & 0x7F) as u8);
        rest >>= 7;
    }
    bytes
}

pub(crate) struct IndexEntry {
    pub(crate) label: String,
    pub(crate) control: u8,
    pub(crate) numbers: Vec<u64>,
}

pub(crate) fn index_records(tags: &[(u8, u8, u8)], entries: &[IndexEntry]) -> Vec<Vec<u8>> {
    const HEADER_LEN: usize = 192;
    let mut tagx = b"TAGX".to_vec();
    tagx.extend_from_slice(&(12 + 4 * (tags.len() as u32 + 1)).to_be_bytes());
    tagx.extend_from_slice(&1u32.to_be_bytes());
    for &(tag, values, mask) in tags {
        tagx.extend_from_slice(&[tag, values, mask, 0]);
    }
    tagx.extend_from_slice(&[0, 0, 0, 1]);
    let mut first = vec![0; HEADER_LEN];
    first[..4].copy_from_slice(b"INDX");
    put_u32(&mut first, 4, HEADER_LEN as u32);
    put_u32(&mut first, 24, 1);
    put_u32(&mut first, 36, entries.len() as u32);
    first.extend_from_slice(&tagx);
    let mut second = vec![0; HEADER_LEN];
    second[..4].copy_from_slice(b"INDX");
    put_u32(&mut second, 4, HEADER_LEN as u32);
    let mut offsets = Vec::new();
    for entry in entries {
        offsets.push(second.len() as u16);
        second.push(entry.label.len() as u8);
        second.extend_from_slice(entry.label.as_bytes());
        second.push(entry.control);
        for number in &entry.numbers {
            second.extend_from_slice(&forward_number(*number));
        }
    }
    let idxt = second.len();
    put_u32(&mut second, 20, idxt as u32);
    put_u32(&mut second, 24, entries.len() as u32);
    second.extend_from_slice(b"IDXT");
    for offset in offsets {
        second.extend_from_slice(&offset.to_be_bytes());
    }
    vec![first, second]
}

pub(crate) fn fdst(first_flow: usize, text_len: usize) -> Vec<u8> {
    let mut record = b"FDST".to_vec();
    for value in [
        12,
        2,
        0,
        first_flow as u32,
        first_flow as u32,
        text_len as u32,
    ] {
        record.extend_from_slice(&value.to_be_bytes());
    }
    record
}

pub(crate) const MOBI_HTML: &str = "<html><head><title>Ignored</title></head><body>\n\
<p>Go to <a filepos=0000000000>the second chapter</a>.</p>\n\
<mbp:pagebreak/>\n\
<h1 id=\"one\">Chapter One</h1>\n\
<p>It was a <b>dark</b> and <i>stormy</i> night &mdash; in the caf&eacute; \u{201C}Nord\u{201D}.</p>\n\
<blockquote><p>A quote.</p></blockquote>\n\
<ul><li>First</li><li>Second <u>item</u></li></ul>\n\
<ol start=\"3\"><li>Three</li></ol>\n\
<mbp:pagebreak/>\n\
<h2>Chapter Two</h2>\n\
<p>Line one<br/>\nline two</p>\n\
<pre>let x = 1;\nlet y = 2;</pre>\n\
<hr/>\n\
<p><img recindex=\"00001\" alt=\"Map\"/></p>\n\
</body></html>";

pub(crate) fn mobi_html() -> String {
    let target = MOBI_HTML
        .find("<h2>")
        .expect("the book has a second chapter");
    MOBI_HTML.replace("filepos=0000000000", &format!("filepos={target:010}"))
}

pub(crate) fn mobi_outline() -> String {
    let target = MOBI_HTML
        .find("<h2>")
        .expect("the book has a second chapter");
    format!(
        "\
meta author: [Ann Writer; Bo Writer]
meta date: 2024-05-01
meta description: {{para: A [i:short] tale.}}
meta identifier: 9780000000002
meta lang: en
meta publisher: North Press
meta subject: [Fiction; Sea]
meta title: The Long Night
para: Go to [the second chapter](#filepos{target}).
h1#one: Chapter One
para: It was a [b:dark] and [i:stormy] night \u{2014} in the caf\u{E9} \u{201C}Nord\u{201D}.
> para: A quote.
- plain: First
- plain: Second [u:item]
3. plain: Three
h2: [span#filepos{target}:]Chapter Two
para: Line one<br>line two
code: let x = 1;\\nlet y = 2;
hr
para: ![Map](recindex:00001)"
    )
}

pub(crate) fn book_exth() -> Vec<(u32, Vec<u8>)> {
    let text = |kind: u32, text: &str| (kind, text.as_bytes().to_vec());
    vec![
        text(100, "Ann Writer"),
        text(100, "Bo Writer"),
        text(101, "North Press"),
        text(103, "<p>A <i>short</i> tale.</p>"),
        text(104, "9780000000002"),
        text(105, "Fiction"),
        text(105, "Sea"),
        text(106, "2024-05-01"),
        text(503, "The Long Night"),
        text(524, "en"),
    ]
}

pub(crate) fn mobi_book_with(
    html: &[u8],
    packing: Packing,
    change: impl FnOnce(&mut Header),
) -> Vec<u8> {
    let texts = text_records(html, 64, packing);
    let mut header = Header::new(6);
    header.full_name = "Long Night (full name)".to_owned();
    header.exth = book_exth();
    header.compression = packing.code();
    header.text_length = html.len() as u32;
    header.record_count = texts.len() as u16;
    header.extra_flags = EXTRA_FLAGS;
    header.first_non_book = texts.len() as u32 + 1;
    let mut records = vec![Vec::new()];
    records.extend(texts);
    if packing == Packing::Huffman {
        header.huff = (records.len() as u32, 3);
        records.extend(Huff::records(false));
    }
    change(&mut header);
    records[0] = header.record();
    palmdb("Long_Night", b"BOOKMOBI", &records)
}

pub(crate) fn mobi_book(packing: Packing) -> Vec<u8> {
    mobi_book_with(mobi_html().as_bytes(), packing, |_| {})
}

pub(crate) fn huffman_book(cdics: &[Vec<u8>]) -> Vec<u8> {
    let html = b"<p>x</p>";
    huffman_book_of(cdics, &[Huff::pack(html)], html.len())
}

pub(crate) fn expanding_huffman_book() -> Vec<u8> {
    let code = |index: u16| (256 - index) as u8;
    let total: u16 = 3 + 80;
    let short = 2 * total;
    let long = short + 2 + 1;
    let pair = long + 2 + 0x7FFF;
    let mut offsets = vec![short, short, long];
    offsets.resize(total.into(), pair);
    let data = [
        Huff::plain_phrase(1),
        Huff::plain_phrase(0x7FFF),
        vec![0, 2, code(2), code(2)],
    ]
    .concat();
    let cdic = Huff::cdic(total.into(), 9, &offsets, &data);
    let texts: Vec<Vec<u8>> = (3..total).map(|index| vec![code(index)]).collect();
    huffman_book_of(&[cdic], &texts, texts.len() * 2 * 0x7FFF)
}

pub(crate) fn nested_huffman_book(levels: u16) -> Vec<u8> {
    let code = |index: u16| (256 - index) as u8;
    let first: u16 = 3;
    let total = first + levels;
    let short = 2 * total;
    let long = short + 2 + 1;
    let mut offsets = vec![short, short, long];
    let mut data = [Huff::plain_phrase(1), Huff::plain_phrase(0x7FFF)].concat();
    for index in first..total {
        offsets.push(short + data.len() as u16);
        let mut codes = vec![code(2), code(2)];
        if index + 1 < total {
            codes.push(code(index + 1));
        }
        data.extend_from_slice(&(codes.len() as u16).to_be_bytes());
        data.extend_from_slice(&codes);
    }
    let cdic = Huff::cdic(total.into(), 9, &offsets, &data);
    huffman_book_of(&[cdic], &[vec![code(first)]], 2 * 0x7FFF)
}

fn huffman_book_of(cdics: &[Vec<u8>], texts: &[Vec<u8>], text_length: usize) -> Vec<u8> {
    let mut header = Header::new(6);
    header.compression = Packing::Huffman.code();
    header.text_length = text_length as u32;
    header.record_count = texts.len() as u16;
    header.first_non_book = texts.len() as u32 + 1;
    let mut records = vec![Vec::new()];
    records.extend_from_slice(texts);
    header.huff = (records.len() as u32, cdics.len() as u32 + 1);
    records.push(Huff::records(false).swap_remove(0));
    records.extend_from_slice(cdics);
    records[0] = header.record();
    palmdb("Hostile", b"BOOKMOBI", &records)
}

pub(crate) fn mobi_of_record(packing: Packing, record: &[u8], text_length: u32) -> Vec<u8> {
    let mut header = Header::new(6);
    header.compression = packing.code();
    header.text_length = text_length;
    header.record_count = 1;
    header.first_non_book = 2;
    let mut records = vec![Vec::new(), record.to_vec()];
    if packing == Packing::Huffman {
        header.huff = (2, 3);
        records.extend(Huff::records(true));
    }
    records[0] = header.record();
    palmdb("Broken", b"BOOKMOBI", &records)
}

pub(crate) const KF8_SKELETONS: [&str; 2] = [
    "<?xml version=\"1.0\"?><html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>T</title>\
<link href=\"kindle:flow:0001?mime=text/css\" rel=\"stylesheet\"/></head><body aid=\"0\"></body></html>",
    "<html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>T</title></head><body aid=\"1\"></body></html>",
];

pub(crate) const KF8_FRAGMENTS: [&[&str]; 2] = [
    &["<h1 id=\"c1\">Chapter One</h1><p class=\"first\">It was <em>dark</em>.</p>"],
    &[
        "<h2>Chapter Two</h2>",
        "<p>The <a href=\"kindle:pos:fid:0000:off:0000000000\">start</a> again.</p>\
<p><img src=\"kindle:embed:0001?mime=image/jpeg\" alt=\"Cover\"/></p>",
    ],
];

pub(crate) const KF8_STYLE: &str = "p { margin: 0 }";

pub(crate) const KF8_OUTLINE: &str = "\
meta author: [Ann Writer; Bo Writer]
meta date: 2024-05-01
meta description: {para: A [i:short] tale.}
meta identifier: 9780000000002
meta lang: en
meta publisher: North Press
meta subject: [Fiction; Sea]
meta title: The Long Night
h1#c1: Chapter One
para: It was [i:dark].
h2: Chapter Two
para: The [start](kindle:pos:fid:0000:off:0000000000) again.
para: ![Cover](kindle:embed:0001?mime=image/jpeg)";

const SKELETON_TAGS: [(u8, u8, u8); 2] = [(1, 1, 0x03), (6, 2, 0x0C)];
const FRAGMENT_TAGS: [(u8, u8, u8); 4] = [(2, 1, 0x01), (3, 1, 0x02), (4, 1, 0x04), (6, 2, 0x08)];

fn one_group_of_each(tags: &[(u8, u8, u8)]) -> u8 {
    tags.iter().fold(0, |control, &(_, _, mask)| {
        control | (mask & mask.wrapping_neg())
    })
}

pub(crate) fn kf8_records(packing: Packing) -> Vec<Vec<u8>> {
    kf8_records_with(packing, |_, _| {})
}

pub(crate) fn kf8_records_with(
    packing: Packing,
    change: impl FnOnce(&mut [IndexEntry], &mut [IndexEntry]),
) -> Vec<Vec<u8>> {
    let mut text = Vec::new();
    let mut skeletons = Vec::new();
    let mut fragments = Vec::new();
    for (number, (skeleton, pieces)) in KF8_SKELETONS.iter().zip(KF8_FRAGMENTS).enumerate() {
        let start = text.len();
        let mut insert = start + skeleton.find("</body>").expect("the skeleton has a body");
        text.extend_from_slice(skeleton.as_bytes());
        let mut numbers = vec![pieces.len() as u64, start as u64, skeleton.len() as u64];
        let mut control = one_group_of_each(&SKELETON_TAGS);
        if number > 0 {
            let (_, _, fragment_count_mask) = SKELETON_TAGS[0];
            control |= fragment_count_mask;
            numbers.insert(0, forward_number(pieces.len() as u64).len() as u64);
        }
        skeletons.push(IndexEntry {
            label: format!("SKEL{number:010}"),
            control,
            numbers,
        });
        for (sequence, piece) in pieces.iter().enumerate() {
            fragments.push(IndexEntry {
                label: format!("{insert:010}"),
                control: one_group_of_each(&FRAGMENT_TAGS),
                numbers: vec![
                    0,
                    number as u64,
                    sequence as u64,
                    text.len() as u64,
                    piece.len() as u64,
                ],
            });
            insert += piece.len();
            text.extend_from_slice(piece.as_bytes());
        }
    }
    change(&mut skeletons, &mut fragments);
    let flow = text.len();
    text.extend_from_slice(KF8_STYLE.as_bytes());
    let texts = text_records(&text, 64, packing);
    let mut header = Header::new(8);
    header.compression = packing.code();
    header.text_length = text.len() as u32;
    header.record_count = texts.len() as u16;
    header.extra_flags = EXTRA_FLAGS;
    header.full_name = "Long Night".to_owned();
    header.exth = book_exth();
    let mut records = vec![Vec::new()];
    records.extend(texts);
    header.first_non_book = records.len() as u32;
    header.skeletons = records.len() as u32;
    records.extend(index_records(&SKELETON_TAGS, &skeletons));
    header.fragments = records.len() as u32;
    records.extend(index_records(&FRAGMENT_TAGS, &fragments));
    header.fdst = records.len() as u32;
    records.push(fdst(flow, text.len()));
    if packing == Packing::Huffman {
        header.huff = (records.len() as u32, 3);
        records.extend(Huff::records(false));
    }
    records[0] = header.record();
    records
}

pub(crate) fn kf8_book(packing: Packing) -> Vec<u8> {
    palmdb("Long_Night", b"BOOKMOBI", &kf8_records(packing))
}

pub(crate) fn kf8_book_with(change: impl FnOnce(&mut [IndexEntry], &mut [IndexEntry])) -> Vec<u8> {
    palmdb(
        "Long_Night",
        b"BOOKMOBI",
        &kf8_records_with(Packing::None, change),
    )
}

pub(crate) fn combined_book() -> Vec<u8> {
    let html = b"<p>The old part.</p>";
    let mut records = vec![Vec::new()];
    records.extend(text_records(html, 64, Packing::PalmDoc));
    let mut header = Header::new(6);
    header.compression = Packing::PalmDoc.code();
    header.text_length = html.len() as u32;
    header.record_count = (records.len() - 1) as u16;
    header.extra_flags = EXTRA_FLAGS;
    header.first_non_book = records.len() as u32;
    records.push(b"BOUNDARY".to_vec());
    let boundary = records.len() as u32;
    header.exth = vec![(121, boundary.to_be_bytes().to_vec())];
    records[0] = header.record();
    records.extend(kf8_records(Packing::PalmDoc));
    palmdb("Long_Night", b"BOOKMOBI", &records)
}

pub(crate) const PALMDOC_TEXT: &[u8] =
    b"First line\r\nsecond line\n\nNew \x93paragraph\x94 here.\n";

pub(crate) const PALMDOC_OUTLINE: &str = "\
meta title: Old Text
para: First line\\nsecond line
para: New \u{201C}paragraph\u{201D} here.";

pub(crate) fn palmdoc() -> Vec<u8> {
    let mut header = vec![0; 16];
    put_u16(&mut header, 0, 2);
    put_u32(&mut header, 4, PALMDOC_TEXT.len() as u32);
    let chunks: Vec<Vec<u8>> = PALMDOC_TEXT.chunks(16).map(palmdoc_compress).collect();
    put_u16(&mut header, 8, chunks.len() as u16);
    put_u16(&mut header, 10, 4096);
    let mut records = vec![header];
    records.extend(chunks);
    palmdb("Old Text", b"TEXtREAd", &records)
}

const NOVEL_PARAGRAPH: &str = "<p class=\"calibre1\">It was a <i>dark</i> and stormy night; the rain fell \
in torrents &mdash; except at occasional intervals, when it was checked.</p>\n";

pub(crate) const NOVEL_PARAGRAPH_WORDS: usize = 20;

pub(crate) fn novel(paragraphs: usize) -> Vec<u8> {
    let html = NOVEL_PARAGRAPH.repeat(paragraphs);
    let texts: Vec<Vec<u8>> = html.as_bytes().chunks(4096).map(palmdoc_compress).collect();
    let mut header = Header::new(6);
    header.compression = Packing::PalmDoc.code();
    header.text_length = html.len() as u32;
    header.record_count = texts.len() as u16;
    header.first_non_book = texts.len() as u32 + 1;
    header.full_name = "Novel".to_owned();
    let mut records = vec![header.record()];
    records.extend(texts);
    palmdb("Novel", b"BOOKMOBI", &records)
}
