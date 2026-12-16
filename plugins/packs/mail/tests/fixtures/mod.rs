//! Input builders and an output outline, shared by the unit tests of the
//! crate and the tests of the WebAssembly module. Each builder writes its
//! format from the public specification, so each test makes its own input.

#![allow(dead_code, reason = "each test crate uses a part of the builders")]
#![allow(clippy::expect_used, reason = "a failed step stops the test")]

use weavon_ast::json::{from_json, write_json};
use weavon_ast::{Block, Inline, MetaValue};
use weavon_plugin_sdk::Failure;

pub(crate) const SUBJECT: &str = "Quarterly report – Q3";
pub(crate) const SENDER_NAME: &str = "Alice Example";
pub(crate) const SENDER: &str = "alice@example.com";
pub(crate) const RECIPIENT_NAME: &str = "Bob Example";
pub(crate) const RECIPIENT: &str = "bob@example.org";
pub(crate) const BODY: &str = "Hello Bob,\r\n\r\nThe report is attached.\r\n";
pub(crate) const ATTACHMENT_NAME: &str = "report.csv";
pub(crate) const ATTACHMENT: &[u8] = b"quarter,total\nQ3,1200\n";

pub(crate) const MSG_OUTLINE: &str = "\
meta author: Alice Example <alice@example.com>
meta date: 2024-03-05T14:30:00Z
meta title: Quarterly report – Q3
From: Alice Example <alice@example.com>
To: Bob Example <bob@example.org>
Date: 2024-03-05T14:30:00Z
para: Hello Bob,
para: The report is attached.
h1: Attachments
row: Name | Type | Size (bytes)
row: report.csv | text/csv | 22";

pub(crate) const TNEF_OUTLINE: &str = "\
meta author: Alice Example <alice@example.com>
meta date: 2024-03-05T14:30:00
meta title: Quarterly report Q3
From: Alice Example <alice@example.com>
To: Bob Example <bob@example.org>
Date: 2024-03-05T14:30:00
para: Hello Bob,
para: The report is attached.
h1: Attachments
row: Name | Type | Size (bytes)
row: report.csv |  | 22";

pub(crate) const EML_OUTLINE: &str = "\
meta author: Alice Example <alice@example.com>
meta date: 2024-03-05T14:30:00+00:00
meta message-id: <q3@example.com>
meta title: Quarterly report – Q3
From: Alice Example <alice@example.com>
To: Bob Example <bob@example.org>
Date: 2024-03-05T14:30:00+00:00
para: Hello Bob,
para: The report is attached – see the total.
h1: Attachments
row: Name | Type | Size (bytes)
row: report.csv | text/csv | 22";

pub(crate) enum Node {
    Stream(String, Vec<u8>),
    Storage(String, Vec<Node>),
}

pub(crate) fn stream(name: impl Into<String>, data: impl Into<Vec<u8>>) -> Node {
    Node::Stream(name.into(), data.into())
}

pub(crate) fn storage(name: impl Into<String>, children: Vec<Node>) -> Node {
    Node::Storage(name.into(), children)
}

const FREE: u32 = 0xFFFF_FFFF;
const END: u32 = 0xFFFF_FFFE;
const FAT_SECTOR: u32 = 0xFFFF_FFFD;
const SECTOR: usize = 512;
const MINI_SECTOR: usize = 64;
const MINI_CUTOFF: usize = 4096;

struct DirEntry {
    name: String,
    kind: u8,
    left: u32,
    right: u32,
    child: u32,
    start: u32,
    size: u64,
}

enum Place {
    None,
    Mini(usize),
    Regular(usize),
}

#[derive(Default)]
struct Layout {
    entries: Vec<DirEntry>,
    places: Vec<Place>,
    mini: Vec<u8>,
    mini_fat: Vec<u32>,
    regular: Vec<Vec<u8>>,
}

/// Compares sibling names as MS-CFB section 2.6.4 orders them, by the length
/// first and then by the uppercase names.
fn cfb_order(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16()
        .count()
        .cmp(&b.encode_utf16().count())
        .then_with(|| a.to_uppercase().cmp(&b.to_uppercase()))
}

impl Layout {
    fn add(&mut self, children: &[Node]) -> u32 {
        let mut sorted: Vec<&Node> = children.iter().collect();
        sorted.sort_by(|a, b| cfb_order(node_name(a), node_name(b)));
        let mut ids = Vec::new();
        for node in sorted {
            let id = self.entries.len() as u32;
            ids.push(id);
            match node {
                Node::Stream(name, data) => {
                    let place = if data.is_empty() {
                        Place::None
                    } else if data.len() < MINI_CUTOFF {
                        let first = self.mini.len() / MINI_SECTOR;
                        let count = data.len().div_ceil(MINI_SECTOR);
                        for index in 1..=count {
                            let next = if index == count {
                                END
                            } else {
                                (first + index) as u32
                            };
                            self.mini_fat.push(next);
                        }
                        self.mini.extend_from_slice(data);
                        self.mini
                            .resize(self.mini.len().next_multiple_of(MINI_SECTOR), 0);
                        Place::Mini(first)
                    } else {
                        self.regular.push(data.clone());
                        Place::Regular(self.regular.len() - 1)
                    };
                    self.entries.push(dir_entry(name, 2, data.len() as u64));
                    self.places.push(place);
                }
                Node::Storage(name, grandchildren) => {
                    self.entries.push(dir_entry(name, 1, 0));
                    self.places.push(Place::None);
                    let child = self.add(grandchildren);
                    self.entries[id as usize].child = child;
                }
            }
        }
        self.balance(&ids)
    }

    fn balance(&mut self, ids: &[u32]) -> u32 {
        if ids.is_empty() {
            return FREE;
        }
        let middle = ids.len() / 2;
        let left = self.balance(&ids[..middle]);
        let right = self.balance(&ids[middle + 1..]);
        let entry = &mut self.entries[ids[middle] as usize];
        entry.left = left;
        entry.right = right;
        ids[middle]
    }
}

fn node_name(node: &Node) -> &str {
    match node {
        Node::Stream(name, _) | Node::Storage(name, _) => name,
    }
}

fn dir_entry(name: &str, kind: u8, size: u64) -> DirEntry {
    DirEntry {
        name: name.to_owned(),
        kind,
        left: FREE,
        right: FREE,
        child: FREE,
        start: END,
        size,
    }
}

fn words(values: &[u32], sectors: usize) -> Vec<u8> {
    let mut bytes: Vec<u8> = values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect();
    bytes.resize(sectors * SECTOR, 0xFF);
    bytes
}

pub(crate) fn cfb(children: Vec<Node>) -> Vec<u8> {
    let mut layout = Layout::default();
    layout.entries.push(dir_entry("Root Entry", 5, 0));
    layout.places.push(Place::None);
    let root_child = layout.add(&children);
    layout.entries[0].child = root_child;

    let sectors_for = |len: usize| len.div_ceil(SECTOR);
    let directory_count = sectors_for(layout.entries.len() * 128);
    let mini_fat_count = sectors_for(layout.mini_fat.len() * 4);
    let mini_count = sectors_for(layout.mini.len());
    let regular_counts: Vec<usize> = layout
        .regular
        .iter()
        .map(|data| sectors_for(data.len()))
        .collect();
    let data_count =
        directory_count + mini_fat_count + mini_count + regular_counts.iter().sum::<usize>();
    let mut fat_count = 1;
    while fat_count * (SECTOR / 4) < data_count + fat_count {
        fat_count += 1;
    }
    assert!(fat_count <= 109, "the fixture writer has no DIFAT");

    let mut next = 0u32;
    let mut run = |count: usize| {
        let chain: Vec<u32> = (next..next + count as u32).collect();
        next += count as u32;
        chain
    };
    let fat_sectors = run(fat_count);
    let directory = run(directory_count);
    let mini_fat = run(mini_fat_count);
    let mini = run(mini_count);
    let regular: Vec<Vec<u32>> = regular_counts.iter().map(|&count| run(count)).collect();

    let mut fat = vec![FREE; fat_count * SECTOR / 4];
    for &sector in &fat_sectors {
        fat[sector as usize] = FAT_SECTOR;
    }
    for chain in [&directory, &mini_fat, &mini].into_iter().chain(&regular) {
        for pair in chain.windows(2) {
            fat[pair[0] as usize] = pair[1];
        }
        if let Some(&last) = chain.last() {
            fat[last as usize] = END;
        }
    }
    if let Some(&first) = mini.first() {
        layout.entries[0].start = first;
        layout.entries[0].size = layout.mini.len() as u64;
    }
    for (entry, place) in layout.entries.iter_mut().zip(&layout.places) {
        match place {
            Place::Mini(first) => entry.start = *first as u32,
            Place::Regular(index) => entry.start = regular[*index][0],
            Place::None => {}
        }
    }

    let mut bytes = header(&fat_sectors, &directory, &mini_fat);
    bytes.extend(words(&fat, fat_count));
    let mut dir_bytes: Vec<u8> = layout.entries.iter().flat_map(entry_bytes).collect();
    while dir_bytes.len() < directory_count * SECTOR {
        dir_bytes.extend_from_slice(&entry_bytes(&dir_entry("", 0, 0)));
    }
    bytes.extend(dir_bytes);
    bytes.extend(words(&layout.mini_fat, mini_fat_count));
    let mut mini_bytes = layout.mini.clone();
    mini_bytes.resize(mini_count * SECTOR, 0);
    bytes.extend(mini_bytes);
    for data in &layout.regular {
        let mut data = data.clone();
        data.resize(sectors_for(data.len()) * SECTOR, 0);
        bytes.extend(data);
    }
    bytes
}

fn header(fat: &[u32], directory: &[u32], mini_fat: &[u32]) -> Vec<u8> {
    let mut header = vec![0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
    header.extend_from_slice(&[0; 16]);
    for value in [0x003Eu16, 3, 0xFFFE, 9, 6] {
        header.extend_from_slice(&value.to_le_bytes());
    }
    header.extend_from_slice(&[0; 6]);
    let first = |chain: &[u32]| chain.first().copied().unwrap_or(END);
    for value in [
        0,
        fat.len() as u32,
        first(directory),
        0,
        MINI_CUTOFF as u32,
        first(mini_fat),
        mini_fat.len() as u32,
        END,
        0,
    ] {
        header.extend_from_slice(&value.to_le_bytes());
    }
    for slot in 0..109 {
        header.extend_from_slice(&fat.get(slot).copied().unwrap_or(FREE).to_le_bytes());
    }
    header
}

fn entry_bytes(entry: &DirEntry) -> [u8; 128] {
    let mut bytes = [0u8; 128];
    let name: Vec<u16> = entry.name.encode_utf16().collect();
    for (index, unit) in name.iter().enumerate() {
        bytes[index * 2..index * 2 + 2].copy_from_slice(&unit.to_le_bytes());
    }
    let name_len = if entry.kind == 0 {
        0
    } else {
        (name.len() as u16 + 1) * 2
    };
    bytes[0x40..0x42].copy_from_slice(&name_len.to_le_bytes());
    bytes[0x42] = entry.kind;
    bytes[0x43] = 1;
    bytes[0x44..0x48].copy_from_slice(&entry.left.to_le_bytes());
    bytes[0x48..0x4C].copy_from_slice(&entry.right.to_le_bytes());
    bytes[0x4C..0x50].copy_from_slice(&entry.child.to_le_bytes());
    let start = if entry.kind == 0 { 0 } else { entry.start };
    bytes[0x74..0x78].copy_from_slice(&start.to_le_bytes());
    bytes[0x78..0x80].copy_from_slice(&entry.size.to_le_bytes());
    bytes
}

pub(crate) fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

pub(crate) fn unicode(id: u16, text: &str) -> Node {
    stream(format!("__substg1.0_{id:04X}001F"), utf16(text))
}

pub(crate) fn properties(header: usize, fixed: &[(u32, u64)]) -> Node {
    let mut bytes = vec![0; header];
    for &(tag, value) in fixed {
        bytes.extend_from_slice(&tag.to_le_bytes());
        bytes.extend_from_slice(&6u32.to_le_bytes());
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    stream("__properties_version1.0", bytes)
}

pub(crate) const SENT_FILETIME: u64 = 133_541_226_000_000_000;

pub(crate) fn attachment_storage(index: u32, name: &str, data: &[u8]) -> Node {
    storage(
        format!("__attach_version1.0_#{index:08X}"),
        vec![
            properties(8, &[(0x3705_0003, 1)]),
            unicode(0x3707, name),
            unicode(0x370E, "text/csv"),
            stream("__substg1.0_37010102", data),
        ],
    )
}

pub(crate) fn msg_with(attachments: u32) -> Vec<u8> {
    let mut root = vec![
        properties(32, &[(0x0039_0040, SENT_FILETIME), (0x3FDE_0003, 65_001)]),
        unicode(0x0037, SUBJECT),
        unicode(0x0C1A, SENDER_NAME),
        unicode(0x5D01, SENDER),
        unicode(0x1000, BODY),
        unicode(0x0E04, RECIPIENT_NAME),
        storage(
            "__recip_version1.0_#00000000",
            vec![
                properties(8, &[(0x0C15_0003, 1)]),
                unicode(0x3001, RECIPIENT_NAME),
                unicode(0x39FE, RECIPIENT),
            ],
        ),
        storage(
            "__nameid_version1.0",
            vec![stream("__substg1.0_00020102", [0; 16])],
        ),
    ];
    for index in 0..attachments {
        root.push(attachment_storage(index, ATTACHMENT_NAME, ATTACHMENT));
    }
    cfb(root)
}

pub(crate) fn msg() -> Vec<u8> {
    msg_with(1)
}

pub(crate) fn tnef_record(level: u8, id: u32, data: &[u8]) -> Vec<u8> {
    let checksum = data
        .iter()
        .fold(0u16, |sum, &byte| sum.wrapping_add(u16::from(byte)));
    let mut record = vec![level];
    record.extend_from_slice(&id.to_le_bytes());
    record.extend_from_slice(&(data.len() as u32).to_le_bytes());
    record.extend_from_slice(data);
    record.extend_from_slice(&checksum.to_le_bytes());
    record
}

fn nul(text: &str) -> Vec<u8> {
    let mut bytes = text.as_bytes().to_vec();
    bytes.push(0);
    bytes
}

fn trp(name: &str, address: &str) -> Vec<u8> {
    let name = nul(name);
    let address = nul(&format!("SMTP:{address}"));
    let mut bytes = Vec::new();
    for value in [
        4u16,
        (name.len() + address.len()) as u16,
        name.len() as u16,
        address.len() as u16,
    ] {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes.extend(name);
    bytes.extend(address);
    bytes.extend_from_slice(&[0; 8]);
    bytes
}

fn tnef_properties(strings: &[(u16, &str)], longs: &[(u16, u32)]) -> Vec<u8> {
    let mut bytes = ((strings.len() + longs.len()) as u32)
        .to_le_bytes()
        .to_vec();
    for &(id, text) in strings {
        let mut value = utf16(text);
        value.extend_from_slice(&[0, 0]);
        bytes.extend_from_slice(&0x001Fu16.to_le_bytes());
        bytes.extend_from_slice(&id.to_le_bytes());
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&(value.len() as u32).to_le_bytes());
        bytes.extend(value);
        bytes.resize(bytes.len().next_multiple_of(4), 0);
    }
    for &(id, value) in longs {
        bytes.extend_from_slice(&0x0003u16.to_le_bytes());
        bytes.extend_from_slice(&id.to_le_bytes());
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes
}

pub(crate) fn tnef() -> Vec<u8> {
    let mut file = vec![0x78, 0x9F, 0x3E, 0x22, 0x01, 0x00];
    let mut dtr = Vec::new();
    for value in [2024u16, 3, 5, 14, 30, 0, 2] {
        dtr.extend_from_slice(&value.to_le_bytes());
    }
    let mut recip_table = 1u32.to_le_bytes().to_vec();
    recip_table.extend(tnef_properties(
        &[(0x3001, RECIPIENT_NAME), (0x39FE, RECIPIENT)],
        &[(0x0C15, 1)],
    ));
    for record in [
        tnef_record(1, 0x0008_9006, &0x0001_0000u32.to_le_bytes()),
        tnef_record(1, 0x0006_9007, &[0xE4, 0x04, 0, 0, 0, 0, 0, 0]),
        tnef_record(1, 0x0000_8000, &trp(SENDER_NAME, SENDER)),
        tnef_record(1, 0x0001_8004, &nul("Quarterly report Q3")),
        tnef_record(1, 0x0003_8005, &dtr),
        tnef_record(1, 0x0002_800C, BODY.as_bytes()),
        tnef_record(1, 0x0006_9004, &recip_table),
        tnef_record(
            2,
            0x0006_9002,
            &[1, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0, 0, 0],
        ),
        tnef_record(2, 0x0001_8010, &nul(ATTACHMENT_NAME)),
        tnef_record(2, 0x0006_800F, ATTACHMENT),
    ] {
        file.extend(record);
    }
    file
}

pub(crate) fn eml() -> Vec<u8> {
    format!(
        "From: {SENDER_NAME} <{SENDER}>\r\n\
         To: {RECIPIENT_NAME} <{RECIPIENT}>\r\n\
         Subject: =?UTF-8?Q?Quarterly_report_=E2=80=93_Q3?=\r\n\
         Date: Tue, 5 Mar 2024 14:30:00 +0000\r\n\
         Message-ID: <q3@example.com>\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=\"b1\"\r\n\
         \r\n\
         --b1\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\
         Content-Transfer-Encoding: quoted-printable\r\n\
         \r\n\
         Hello Bob,\r\n\
         \r\n\
         The report is attached =E2=80=93 see the total.\r\n\
         --b1\r\n\
         Content-Type: text/csv\r\n\
         Content-Disposition: attachment; filename=\"{ATTACHMENT_NAME}\"\r\n\
         Content-Transfer-Encoding: base64\r\n\
         \r\n\
         cXVhcnRlcix0b3RhbApRMywxMjAwCg==\r\n\
         --b1--\r\n"
    )
    .into_bytes()
}

/// The base64 text of `data` in lines of 76 characters, as RFC 2045
/// section 6.8 gives them.
fn base64_lines(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    const GROUPS_PER_LINE: usize = 76 / 4;
    let mut text = String::new();
    for (index, group) in data.chunks(3).enumerate() {
        if index > 0 && index % GROUPS_PER_LINE == 0 {
            text.push_str("\r\n");
        }
        let bits = group.iter().enumerate().fold(0u32, |bits, (at, &byte)| {
            bits | u32::from(byte) << (16 - 8 * at)
        });
        for sextet in 0..4 {
            text.push(if sextet <= group.len() {
                char::from(ALPHABET[(bits >> (18 - 6 * sextet) & 0x3F) as usize])
            } else {
                '='
            });
        }
    }
    text
}

pub(crate) const ONE_MIB_OF_ATTACHMENTS: [usize; 3] = [640 << 10, 256 << 10, 128 << 10];

pub(crate) const ONE_MIB_OF_ATTACHMENTS_OUTLINE: &str = "\
meta author: alice@example.com
meta title: Scans
From: alice@example.com
para: The scans are attached.
h1: Attachments
row: Name | Type | Size (bytes)
row: part-0.bin | application/octet-stream | 655360
row: part-1.bin | application/octet-stream | 262144
row: part-2.bin | application/octet-stream | 131072";

pub(crate) fn eml_with_attachments(sizes: &[usize]) -> Vec<u8> {
    let mut text = format!(
        "From: {SENDER}\r\n\
         Subject: Scans\r\n\
         Content-Type: multipart/mixed; boundary=\"b1\"\r\n\
         \r\n\
         --b1\r\n\
         Content-Type: text/plain\r\n\
         \r\n\
         The scans are attached.\r\n"
    );
    for (index, &size) in sizes.iter().enumerate() {
        let data: Vec<u8> = (0..size).map(|at| (at * 7 + at / 251) as u8).collect();
        text.push_str(&format!(
            "--b1\r\n\
             Content-Type: application/octet-stream\r\n\
             Content-Disposition: attachment; filename=\"part-{index}.bin\"\r\n\
             Content-Transfer-Encoding: base64\r\n\
             \r\n\
             {}\r\n",
            base64_lines(&data)
        ));
    }
    text.push_str("--b1--\r\n");
    text.into_bytes()
}

pub(crate) fn short_message(subject: &str, body: &str) -> String {
    format!("From: {SENDER}\nSubject: {subject}\n\n{body}\n")
}

pub(crate) fn mbox(messages: &[String]) -> Vec<u8> {
    let mut file = String::new();
    for message in messages {
        file.push_str("From alice@example.com Tue Mar  5 14:30:00 2024\n");
        for line in message.lines() {
            let marks = line.bytes().take_while(|&byte| byte == b'>').count();
            if line[marks..].starts_with("From ") {
                file.push('>');
            }
            file.push_str(line);
            file.push('\n');
        }
        file.push('\n');
    }
    file.into_bytes()
}

fn tar_entry(archive: &mut Vec<u8>, path: &str, typeflag: u8, size: usize, data: &[u8]) {
    let mut header = [0u8; 512];
    header[..path.len()].copy_from_slice(path.as_bytes());
    header[100..107].copy_from_slice(b"0000644");
    header[108..115].copy_from_slice(b"0000000");
    header[116..123].copy_from_slice(b"0000000");
    header[124..135].copy_from_slice(format!("{size:011o}").as_bytes());
    header[136..147].copy_from_slice(b"14571600000");
    header[156] = typeflag;
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");
    header[148..156].fill(b' ');
    let sum: u32 = header.iter().map(|&byte| u32::from(byte)).sum();
    header[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
    archive.extend_from_slice(&header);
    archive.extend_from_slice(data);
    archive.resize(archive.len().next_multiple_of(512), 0);
}

fn pax_size(archive: &mut Vec<u8>, size: usize) {
    let body = format!(" size={size}\n");
    let mut len = body.len();
    while len != body.len() + len.to_string().len() {
        len = body.len() + len.to_string().len();
    }
    let record = format!("{len}{body}");
    tar_entry(
        archive,
        "PaxHeaders/size",
        b'x',
        record.len(),
        record.as_bytes(),
    );
}

fn end_tar(archive: &mut Vec<u8>) {
    archive.resize(archive.len() + 1024, 0);
}

pub(crate) fn tar(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut archive = Vec::new();
    for &(path, data) in files {
        let typeflag = if path.ends_with('/') { b'5' } else { b'0' };
        tar_entry(&mut archive, path, typeflag, data.len(), data);
    }
    end_tar(&mut archive);
    archive
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Outline(String),
    Status(i32),
}

pub(crate) struct Regression {
    pub(crate) name: &'static str,
    pub(crate) input: Vec<u8>,
    pub(crate) expected: Outcome,
}

fn malformed(name: &'static str, input: Vec<u8>) -> Regression {
    Regression {
        name,
        input,
        expected: Outcome::Status(Failure::Malformed.status()),
    }
}

fn outline(name: &'static str, input: impl Into<Vec<u8>>, lines: &[&str]) -> Regression {
    Regression {
        name,
        input: input.into(),
        expected: Outcome::Outline(lines.join("\n")),
    }
}

pub(crate) fn single_part_attachment() -> Regression {
    outline(
        "single-part message that is an attachment",
        format!(
            "From: {SENDER_NAME} <{SENDER}>\r\n\
             Subject: Report\r\n\
             Content-Type: application/pdf\r\n\
             Content-Disposition: attachment; filename=\"report.pdf\"\r\n\
             Content-Transfer-Encoding: base64\r\n\
             \r\n\
             JVBERi0xLjcK\r\n"
        ),
        &[
            "meta author: Alice Example <alice@example.com>",
            "meta title: Report",
            "From: Alice Example <alice@example.com>",
            "h1: Attachments",
            "row: Name | Type | Size (bytes)",
            "row: report.pdf | application/pdf | 9",
        ],
    )
}

pub(crate) fn pax_size_in_the_same_block() -> Regression {
    let first = short_message("First", "Body one.");
    let second = short_message("Second", "Body two is longer than the first body.");
    let mut archive = Vec::new();
    pax_size(&mut archive, first.len());
    tar_entry(&mut archive, "Maildir/cur/1", b'0', 10, first.as_bytes());
    tar_entry(
        &mut archive,
        "Maildir/cur/2",
        b'0',
        second.len(),
        second.as_bytes(),
    );
    end_tar(&mut archive);
    outline(
        "pax size in the block of the header size",
        archive,
        &[
            "h1: First",
            "From: alice@example.com",
            "para: Body one.",
            "h1: Second",
            "From: alice@example.com",
            "para: Body two is longer than the first body.",
        ],
    )
}

pub(crate) fn pax_size_in_another_block() -> Regression {
    let first = short_message("First", "Body one.");
    let second = short_message("Second", "Body two.");
    let mut archive = Vec::new();
    pax_size(&mut archive, first.len());
    tar_entry(&mut archive, "Maildir/cur/1", b'0', 0, first.as_bytes());
    tar_entry(
        &mut archive,
        "Maildir/cur/2",
        b'0',
        second.len(),
        second.as_bytes(),
    );
    end_tar(&mut archive);
    outline(
        "pax size in a block after the header size",
        archive,
        &[
            "h1: First",
            "From: alice@example.com",
            "para: Body one.",
            "h1: Second",
            "From: alice@example.com",
            "para: Body two.",
        ],
    )
}

const WORDS_PER_PARAGRAPH: usize = 4_096;

pub(crate) fn long_line() -> Regression {
    let words: Vec<String> = (0..10_000).map(|n| format!("w{n}")).collect();
    let paragraphs: Vec<String> = words
        .chunks(WORDS_PER_PARAGRAPH)
        .map(|chunk| format!("para: {}", chunk.join(" ")))
        .collect();
    let mut lines = vec![
        "meta author: alice@example.com",
        "meta title: Long",
        "From: alice@example.com",
    ];
    lines.extend(paragraphs.iter().map(String::as_str));
    outline(
        "line with more words than a paragraph holds",
        short_message("Long", &words.join(" ")),
        &lines,
    )
}

pub(crate) fn quoted_attributes() -> Regression {
    outline(
        "HTML attribute values with >",
        "Subject: Quotes\nContent-Type: text/html\n\n\
         <p title=\"x > y\">Hello</p><p title='a > b'>World</p>",
        &["meta title: Quotes", "para: Hello", "para: World"],
    )
}

pub(crate) fn attachment_data_before_rend_data() -> Regression {
    let mut file = vec![0x78, 0x9F, 0x3E, 0x22, 0x01, 0x00];
    file.extend(tnef_record(1, 0x0001_8004, &nul("Report")));
    file.extend(tnef_record(2, 0x0006_800F, ATTACHMENT));
    malformed("TNEF attachment data with no attachment", file)
}

pub(crate) fn space_before_colon() -> Regression {
    outline(
        "white space before the colon of the first field",
        "From : Alice <alice@example.org>\r\nSubject: Hi\r\n\r\nBody\r\n",
        &[
            "meta author: Alice <alice@example.org>",
            "meta title: Hi",
            "From: Alice <alice@example.org>",
            "para: Body",
        ],
    )
}

pub(crate) fn tab_before_colon() -> Regression {
    outline(
        "tab before the colon of the first field",
        "Subject\t: Hi\r\nFrom: Alice <alice@example.org>\r\n\r\nBody\r\n",
        &[
            "meta author: Alice <alice@example.org>",
            "meta title: Hi",
            "From: Alice <alice@example.org>",
            "para: Body",
        ],
    )
}

pub(crate) fn partial_property_entry() -> Regression {
    let mut bytes = vec![0; 32];
    bytes.extend_from_slice(&0x0039_0040u32.to_le_bytes());
    bytes.extend_from_slice(&6u32.to_le_bytes());
    bytes.extend_from_slice(&SENT_FILETIME.to_le_bytes());
    bytes.extend_from_slice(&0x3FDE_0003u32.to_le_bytes());
    let file = cfb(vec![
        stream("__properties_version1.0", bytes),
        unicode(0x0037, SUBJECT),
    ]);
    malformed(".msg property stream that ends inside an entry", file)
}

pub(crate) fn attachment_data_checksum() -> Regression {
    let mut file = tnef();
    file.extend(tnef_record(2, 0x0006_9002, &[0; 14]));
    let mut data = tnef_record(2, 0x0006_800F, ATTACHMENT);
    let checksum = data.len() - 2;
    data[checksum] ^= 0xFF;
    file.extend(data);
    malformed("TNEF attachment data with a bad checksum", file)
}

pub(crate) fn regressions() -> [Regression; 10] {
    [
        single_part_attachment(),
        pax_size_in_the_same_block(),
        pax_size_in_another_block(),
        long_line(),
        quoted_attributes(),
        attachment_data_before_rend_data(),
        space_before_colon(),
        tab_before_colon(),
        partial_property_entry(),
        attachment_data_checksum(),
    ]
}

fn inline_text(inlines: &[Inline]) -> String {
    inlines
        .iter()
        .map(|inline| match inline {
            Inline::Str(text) => text.to_string(),
            Inline::Space => " ".to_owned(),
            Inline::SoftBreak | Inline::LineBreak => "\\n".to_owned(),
            other => format!("{other:?}"),
        })
        .collect()
}

fn block_lines(blocks: &[Block], prefix: &str, lines: &mut Vec<String>) {
    for block in blocks {
        match block {
            Block::Para(inlines) => lines.push(format!("{prefix}para: {}", inline_text(inlines))),
            Block::Plain(inlines) => lines.push(format!("{prefix}plain: {}", inline_text(inlines))),
            Block::Header(header) => {
                lines.push(format!("{prefix}h{}: {}", header.0, inline_text(&header.2)));
            }
            Block::BlockQuote(inner) => block_lines(inner, &format!("{prefix}> "), lines),
            Block::DefinitionList(items) => {
                for (term, definitions) in items {
                    let mut text = Vec::new();
                    for definition in definitions {
                        block_lines(definition, "", &mut text);
                    }
                    let text = text.join(" ").replace("plain: ", "");
                    lines.push(format!("{prefix}{}: {text}", inline_text(term)));
                }
            }
            Block::Table(table) => {
                let rows = table
                    .head
                    .rows
                    .iter()
                    .chain(table.bodies.iter().flat_map(|body| &body.body));
                for row in rows {
                    let cells: Vec<String> = row
                        .cells
                        .iter()
                        .map(|cell| {
                            let mut text = Vec::new();
                            block_lines(&cell.content, "", &mut text);
                            text.join(" ").replace("plain: ", "")
                        })
                        .collect();
                    lines.push(format!("{prefix}row: {}", cells.join(" | ")));
                }
            }
            other => lines.push(format!("{prefix}{other:?}")),
        }
    }
}

pub(crate) fn canonical_outline(output: &[u8]) -> String {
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
        .map(|(key, value)| match value {
            MetaValue::MetaInlines(inlines) => format!("meta {key}: {}", inline_text(inlines)),
            other => format!("meta {key}: {other:?}"),
        })
        .collect();
    block_lines(&doc.blocks, "", &mut lines);
    lines.join("\n")
}
