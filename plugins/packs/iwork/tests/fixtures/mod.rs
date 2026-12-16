//! The builders write the Protocol Buffers wire format, raw Snappy streams,
//! the chunks of an `.iwa` file, and ZIP archives from their public
//! specifications.

#![allow(dead_code, reason = "each test crate uses a part of the builders")]
#![allow(clippy::expect_used, reason = "a failed step stops the test")]

use std::collections::HashMap;

use weavon_archive::zip::ArchiveWriter;
use weavon_ast::json::{from_json, write_json};
use weavon_ast::{Block, Inline, MetaValue};

pub(crate) const TN_DOCUMENT: u32 = 1;
pub(crate) const TN_SHEET: u32 = 2;
pub(crate) const KN_DOCUMENT: u32 = 1;
pub(crate) const KN_SHOW: u32 = 2;
pub(crate) const KN_SLIDE_NODE: u32 = 4;
pub(crate) const KN_SLIDE: u32 = 5;
pub(crate) const KN_PLACEHOLDER: u32 = 7;
pub(crate) const KN_NOTE: u32 = 15;
pub(crate) const STORAGE: u32 = 2001;
pub(crate) const PARAGRAPH_STYLE: u32 = 2022;
pub(crate) const DRAWABLE_ATTACHMENT: u32 = 2003;
pub(crate) const TABLE_INFO: u32 = 6000;
pub(crate) const TABLE_MODEL: u32 = 6001;
pub(crate) const TILE: u32 = 6002;
pub(crate) const DATA_LIST: u32 = 6005;
pub(crate) const RICH_TEXT_PAYLOAD: u32 = 6218;
pub(crate) const TP_DOCUMENT: u32 = 10_000;

pub(crate) const PREVIEW_NOTICE: &str =
    "The package has a preview image and no text that the iwork plugin can read.";

pub(crate) const PAGES_OUTLINE: &str = "\
h1: Quarterly report
para: Sales grew in the third quarter.\\nCosts stayed flat.
row: Region | Total
row: North | 1200
h2: Outlook
para: Totals are in thousands.";

pub(crate) const KEYNOTE_OUTLINE: &str = "\
h1#slide-1: Welcome
para: First point
para: Second point
div.notes> para: Greet the room.
h1#slide-2: Slide 2
para: Closing remarks";

pub(crate) const NUMBERS_OUTLINE: &str = "\
h1: Data
caption: Sales
row: Region | Units | Date | Done
row: North | 1200 | 2024-03-04 | TRUE
row: South | 12.5 |  | FALSE
h1: Summary
caption: Totals
row: Grand total | 125";

pub(crate) fn varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push((value as u8) | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

#[derive(Debug, Default, Clone)]
pub(crate) struct Proto(pub(crate) Vec<u8>);

impl Proto {
    fn key(mut self, field: u64, wire: u64) -> Self {
        varint(&mut self.0, field << 3 | wire);
        self
    }

    pub(crate) fn uint(self, field: u64, value: u64) -> Self {
        let mut proto = self.key(field, 0);
        varint(&mut proto.0, value);
        proto
    }

    pub(crate) fn bytes(self, field: u64, data: &[u8]) -> Self {
        let mut proto = self.key(field, 2);
        varint(&mut proto.0, data.len() as u64);
        proto.0.extend_from_slice(data);
        proto
    }

    pub(crate) fn string(self, field: u64, text: &str) -> Self {
        self.bytes(field, text.as_bytes())
    }

    pub(crate) fn message(self, field: u64, message: Proto) -> Self {
        self.bytes(field, &message.0)
    }

    pub(crate) fn reference(self, field: u64, id: u64) -> Self {
        self.message(field, Proto::default().uint(1, id))
    }

    pub(crate) fn packed(self, field: u64, values: &[u64]) -> Self {
        let mut packed = Vec::new();
        for value in values {
            varint(&mut packed, *value);
        }
        self.bytes(field, &packed)
    }
}

pub(crate) struct Object {
    pub(crate) id: u64,
    pub(crate) kind: u32,
    pub(crate) payload: Proto,
    pub(crate) refs: Vec<u64>,
}

pub(crate) fn object(id: u64, kind: u32, payload: Proto, refs: &[u64]) -> Object {
    Object {
        id,
        kind,
        payload,
        refs: refs.to_vec(),
    }
}

pub(crate) fn records(objects: &[Object]) -> Vec<u8> {
    let mut out = Vec::new();
    for object in objects {
        let mut info = Proto::default()
            .uint(1, u64::from(object.kind))
            .uint(3, object.payload.0.len() as u64);
        if !object.refs.is_empty() {
            info = info.packed(5, &object.refs);
        }
        let archive = Proto::default().uint(1, object.id).message(2, info);
        varint(&mut out, archive.0.len() as u64);
        out.extend_from_slice(&archive.0);
        out.extend_from_slice(&object.payload.0);
    }
    out
}

fn literal(out: &mut Vec<u8>, bytes: &[u8]) {
    if bytes.is_empty() {
        return;
    }
    let minus_one = bytes.len() - 1;
    if minus_one < 60 {
        out.push((minus_one as u8) << 2);
    } else {
        let width = (usize::BITS - minus_one.leading_zeros()).div_ceil(8) as usize;
        out.push(((59 + width) as u8) << 2);
        out.extend_from_slice(&minus_one.to_le_bytes()[..width]);
    }
    out.extend_from_slice(bytes);
}

fn copy(out: &mut Vec<u8>, offset: usize, len: usize) {
    if (4..=11).contains(&len) && offset < 2048 {
        out.push(((offset >> 8) as u8) << 5 | ((len - 4) as u8) << 2 | 1);
        out.push(offset as u8);
    } else {
        out.push(((len - 1) as u8) << 2 | 2);
        out.extend_from_slice(&(offset as u16).to_le_bytes());
    }
}

/// Compresses `data` as one raw Snappy stream. A run that repeats 4 bytes
/// from the last 64 KiB becomes a copy of at most 64 bytes.
pub(crate) fn snappy(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    varint(&mut out, data.len() as u64);
    let mut last: HashMap<&[u8], usize> = HashMap::new();
    let (mut pos, mut start) = (0, 0);
    while pos + 4 <= data.len() {
        let key = &data[pos..pos + 4];
        match last.insert(key, pos) {
            Some(earlier) if pos - earlier < 1 << 16 => {
                let mut len = 4;
                while len < 64 && pos + len < data.len() && data[earlier + len] == data[pos + len] {
                    len += 1;
                }
                literal(&mut out, &data[start..pos]);
                copy(&mut out, pos - earlier, len);
                pos += len;
                start = pos;
            }
            _ => pos += 1,
        }
    }
    literal(&mut out, &data[start..]);
    out
}

pub(crate) fn chunks(streams: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    for stream in streams {
        out.push(0);
        out.extend_from_slice(&(stream.len() as u32).to_le_bytes()[..3]);
        out.extend_from_slice(stream);
    }
    out
}

pub(crate) fn iwa_in_chunks(objects: &[Object], chunk: usize) -> Vec<u8> {
    let streams: Vec<Vec<u8>> = records(objects).chunks(chunk).map(snappy).collect();
    chunks(&streams)
}

pub(crate) fn iwa(objects: &[Object]) -> Vec<u8> {
    iwa_in_chunks(objects, 64 << 10)
}

pub(crate) fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = ArchiveWriter::new();
    for (name, data) in files {
        writer.write_deflated(name, data).expect("the entry writes");
    }
    writer.finish().expect("the archive writes")
}

pub(crate) fn storage(
    kind: u64,
    text: &str,
    styles: &[(u64, u64)],
    attachments: &[(u64, u64)],
) -> Proto {
    let table = |entries: &[(u64, u64)]| {
        entries.iter().fold(Proto::default(), |table, (index, id)| {
            table.message(1, Proto::default().uint(1, *index).reference(2, *id))
        })
    };
    let mut proto = Proto::default().uint(1, kind).string(3, text);
    if !styles.is_empty() {
        proto = proto.message(5, table(styles));
    }
    if !attachments.is_empty() {
        proto = proto.message(9, table(attachments));
    }
    proto
}

pub(crate) fn text_storage(id: u64, text: &str) -> Object {
    object(id, STORAGE, storage(3, text, &[], &[]), &[])
}

fn paragraph_style(name: Option<&str>, parent: Option<u64>) -> Proto {
    let mut style = Proto::default();
    if let Some(name) = name {
        style = style.string(1, name);
    }
    if let Some(parent) = parent {
        style = style.reference(3, parent);
    }
    Proto::default().message(1, style)
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum CellValue {
    Text(u32),
    Decimal(u128, i32),
    Double(f64),
    Date(f64),
    Bool(bool),
    RichText(u32),
}

fn cell_record(value: CellValue) -> Vec<u8> {
    let (kind, flags, data): (u8, u32, Vec<u8>) = match value {
        CellValue::Text(key) => (3, 0x8, key.to_le_bytes().to_vec()),
        CellValue::Decimal(coefficient, exponent) => {
            let biased = u128::try_from(exponent + 6176).expect("the exponent is in range");
            (2, 0x1, (biased << 113 | coefficient).to_le_bytes().to_vec())
        }
        CellValue::Double(value) => (2, 0x2, value.to_le_bytes().to_vec()),
        CellValue::Date(seconds) => (5, 0x4, seconds.to_le_bytes().to_vec()),
        CellValue::Bool(value) => (6, 0x2, f64::from(u8::from(value)).to_le_bytes().to_vec()),
        CellValue::RichText(key) => (9, 0x10, key.to_le_bytes().to_vec()),
    };
    let mut record = vec![5, kind, 0, 0];
    record.extend_from_slice(&flags.to_le_bytes());
    record.extend(data);
    record
}

pub(crate) fn tile_row(index: u64, cells: &[Option<CellValue>], wide: bool) -> Proto {
    let mut records = Vec::new();
    let mut offsets = Vec::new();
    for cell in cells {
        let offset = match cell {
            Some(value) => {
                let offset = if wide {
                    records.len() / 4
                } else {
                    records.len()
                };
                records.extend(cell_record(*value));
                offset as u16
            }
            None => 0xFFFF,
        };
        offsets.extend_from_slice(&offset.to_le_bytes());
    }
    let mut row = Proto::default()
        .uint(1, index)
        .uint(2, cells.iter().flatten().count() as u64)
        .bytes(6, &records)
        .bytes(7, &offsets);
    if wide {
        row = row.uint(8, 1);
    }
    row
}

pub(crate) fn tile(rows: Vec<Proto>) -> Proto {
    rows.into_iter()
        .fold(Proto::default(), |tile, row| tile.message(5, row))
}

pub(crate) fn data_list(list_type: u64, entries: &[(u64, &str)]) -> Proto {
    entries.iter().fold(
        Proto::default()
            .uint(1, list_type)
            .uint(2, entries.len() as u64 + 1),
        |list, (key, text)| {
            list.message(3, Proto::default().uint(1, *key).uint(2, 1).string(3, text))
        },
    )
}

pub(crate) fn table_model(
    name: &str,
    size: (u64, u64),
    tile: u64,
    strings: u64,
    rich_text: Option<u64>,
) -> Proto {
    let tiles = Proto::default().message(1, Proto::default().uint(1, 0).reference(2, tile));
    let mut data_store = Proto::default().message(3, tiles).reference(4, strings);
    if let Some(rich_text) = rich_text {
        data_store = data_store.reference(17, rich_text);
    }
    Proto::default()
        .string(1, "table-id")
        .message(4, data_store)
        .uint(6, size.0)
        .uint(7, size.1)
        .string(8, name)
}

pub(crate) fn pages_files() -> Vec<(&'static str, Vec<u8>)> {
    let text = "Quarterly report\u{2029}Sales grew in the third quarter.\u{2028}Costs stayed flat.\u{2029}\u{FFFC}\u{2029}Outlook\u{2029}Totals are in thousands.";
    let utf16 = |prefix: &str| prefix.encode_utf16().count() as u64;
    let second = utf16("Quarterly report\u{2029}");
    let attachment = utf16(
        "Quarterly report\u{2029}Sales grew in the third quarter.\u{2028}Costs stayed flat.\u{2029}",
    );
    let outlook = attachment + 2;
    let last = outlook + utf16("Outlook\u{2029}");
    let body = storage(
        0,
        text,
        &[
            (0, 20),
            (second, 21),
            (attachment, 21),
            (outlook, 24),
            (last, 21),
        ],
        &[(attachment, 30)],
    );
    let document = iwa_in_chunks(
        &[
            object(1, TP_DOCUMENT, Proto::default().reference(1, 10), &[10]),
            object(10, STORAGE, body, &[20, 21, 24, 30]),
            object(
                30,
                DRAWABLE_ATTACHMENT,
                Proto::default().reference(1, 31),
                &[31],
            ),
            object(31, TABLE_INFO, Proto::default().reference(2, 40), &[40]),
            object(
                40,
                TABLE_MODEL,
                table_model("Table 1", (2, 2), 50, 60, None),
                &[50, 60],
            ),
            object(41, STORAGE, storage(1, "Page header", &[], &[]), &[]),
        ],
        64,
    );
    let stylesheet = iwa(&[
        object(
            20,
            PARAGRAPH_STYLE,
            paragraph_style(Some("Heading"), None),
            &[],
        ),
        object(
            21,
            PARAGRAPH_STYLE,
            paragraph_style(Some("Body"), None),
            &[],
        ),
        object(
            23,
            PARAGRAPH_STYLE,
            paragraph_style(Some("Heading 2"), None),
            &[],
        ),
        object(24, PARAGRAPH_STYLE, paragraph_style(None, Some(23)), &[23]),
    ]);
    let strings = iwa(&[object(
        60,
        DATA_LIST,
        data_list(1, &[(1, "Region"), (2, "Total"), (3, "North")]),
        &[],
    )]);
    let tiles = iwa(&[object(
        50,
        TILE,
        tile(vec![
            tile_row(
                0,
                &[Some(CellValue::Text(1)), Some(CellValue::Text(2))],
                false,
            ),
            tile_row(
                1,
                &[Some(CellValue::Text(3)), Some(CellValue::Decimal(1200, 0))],
                false,
            ),
        ]),
        &[],
    )]);
    vec![
        ("Index/Document.iwa", document),
        ("Index/DocumentStylesheet.iwa", stylesheet),
        ("Index/Tables/DataList-60.iwa", strings),
        ("Index/Tables/Tile-50.iwa", tiles),
        ("Metadata/DocumentIdentifier", b"0000".to_vec()),
        ("preview.jpg", b"\xFF\xD8\xFF\xD9".to_vec()),
    ]
}

pub(crate) fn package(files: &[(&str, Vec<u8>)], folder: &str) -> Vec<u8> {
    let named: Vec<(String, &[u8])> = files
        .iter()
        .map(|(name, data)| (format!("{folder}{name}"), data.as_slice()))
        .collect();
    let named: Vec<(&str, &[u8])> = named
        .iter()
        .map(|(name, data)| (name.as_str(), *data))
        .collect();
    zip(&named)
}

pub(crate) fn pages() -> Vec<u8> {
    package(&pages_files(), "")
}

fn placeholder(id: u64, storage: u64) -> Object {
    object(
        id,
        KN_PLACEHOLDER,
        Proto::default().message(1, Proto::default().reference(5, storage)),
        &[storage],
    )
}

pub(crate) fn keynote_files(nodes: [u64; 2]) -> Vec<(&'static str, Vec<u8>)> {
    let document = iwa(&[
        object(1, KN_DOCUMENT, Proto::default().reference(1, 2), &[2]),
        object(2, KN_SHOW, Proto::default(), &[3, 4]),
        object(
            3,
            KN_SLIDE_NODE,
            Proto::default().reference(3, nodes[0]),
            &[nodes[0]],
        ),
        object(
            4,
            KN_SLIDE_NODE,
            Proto::default().reference(3, nodes[1]),
            &[nodes[1]],
        ),
    ]);
    let first = iwa(&[
        object(
            100,
            KN_SLIDE,
            Proto::default()
                .reference(5, 101)
                .reference(6, 103)
                .reference(27, 105),
            &[900, 101, 103, 105],
        ),
        placeholder(101, 102),
        text_storage(102, "Welcome"),
        placeholder(103, 104),
        text_storage(104, "First point\u{2029}Second point"),
        object(105, KN_NOTE, Proto::default().reference(1, 106), &[106]),
        text_storage(106, "Greet the room."),
    ]);
    let second = iwa(&[
        object(
            200,
            KN_SLIDE,
            Proto::default().reference(6, 203),
            &[900, 203],
        ),
        placeholder(203, 204),
        text_storage(204, "Closing remarks"),
    ]);
    let master = iwa(&[
        object(900, KN_SLIDE, Proto::default().reference(5, 901), &[901]),
        placeholder(901, 902),
        text_storage(902, "Master title"),
    ]);
    vec![
        ("Index/Document.iwa", document),
        ("Index/MasterSlide-900.iwa", master),
        ("Index/Slide-1.iwa", first),
        ("Index/Slide-2.iwa", second),
    ]
}

pub(crate) fn keynote() -> Vec<u8> {
    package(&keynote_files([100, 200]), "")
}

pub(crate) fn numbers_files() -> Vec<(&'static str, Vec<u8>)> {
    let document = iwa(&[
        object(
            1,
            TN_DOCUMENT,
            Proto::default().reference(1, 3).reference(1, 2),
            &[3, 2],
        ),
        object(
            2,
            TN_SHEET,
            Proto::default().string(1, "Summary").reference(2, 20),
            &[20],
        ),
        object(
            3,
            TN_SHEET,
            Proto::default().string(1, "Data").reference(2, 30),
            &[30],
        ),
        object(20, TABLE_INFO, Proto::default().reference(2, 21), &[2, 21]),
        object(
            21,
            TABLE_MODEL,
            table_model("Totals", (22, 7), 51, 40, Some(41)),
            &[51, 40, 41],
        ),
        object(30, TABLE_INFO, Proto::default().reference(2, 31), &[3, 31]),
        object(
            31,
            TABLE_MODEL,
            table_model("Sales", (22, 7), 50, 40, None),
            &[50, 40],
        ),
        object(
            70,
            RICH_TEXT_PAYLOAD,
            Proto::default().reference(1, 71),
            &[71],
        ),
        object(71, STORAGE, storage(5, "Grand total", &[], &[]), &[]),
    ]);
    let rich = Proto::default()
        .uint(1, 8)
        .uint(2, 2)
        .message(3, Proto::default().uint(1, 1).uint(2, 1).reference(9, 70));
    let lists = iwa(&[
        object(
            40,
            DATA_LIST,
            data_list(
                1,
                &[
                    (1, "Region"),
                    (2, "Units"),
                    (3, "Date"),
                    (4, "Done"),
                    (5, "North"),
                    (6, "South"),
                ],
            ),
            &[],
        ),
        object(41, DATA_LIST, rich, &[70]),
    ]);
    let date = 731_203_200.0;
    let sales = tile(vec![
        tile_row(
            0,
            &[1, 2, 3, 4].map(|key| Some(CellValue::Text(key))),
            false,
        ),
        tile_row(
            1,
            &[
                Some(CellValue::Text(5)),
                Some(CellValue::Decimal(1200, 0)),
                Some(CellValue::Date(date)),
                Some(CellValue::Bool(true)),
            ],
            true,
        ),
        tile_row(
            2,
            &[
                Some(CellValue::Text(6)),
                Some(CellValue::Double(12.5)),
                None,
                Some(CellValue::Bool(false)),
            ],
            false,
        ),
    ]);
    let totals = tile(vec![tile_row(
        0,
        &[
            Some(CellValue::RichText(1)),
            Some(CellValue::Decimal(1250, -1)),
        ],
        false,
    )]);
    let tiles = iwa(&[object(50, TILE, sales, &[]), object(51, TILE, totals, &[])]);
    vec![
        ("Index/CalculationEngine.iwa", iwa(&[])),
        ("Index/Document.iwa", document),
        ("Index/Tables/DataList-40.iwa", lists),
        ("Index/Tables/Tile-50.iwa", tiles),
    ]
}

pub(crate) fn numbers() -> Vec<u8> {
    package(&numbers_files(), "")
}

pub(crate) fn preview_only() -> Vec<u8> {
    zip(&[
        (
            "Index/Document.iwa",
            &iwa(&[object(1, TP_DOCUMENT, Proto::default(), &[])]),
        ),
        ("preview.jpg", b"\xFF\xD8\xFF\xD9"),
    ])
}

pub(crate) const LEGACY_PAGES_XML: &str = r#"<?xml version="1.0"?>
<sl:document xmlns:sl="http://developer.apple.com/namespaces/sl" xmlns:sf="http://developer.apple.com/namespaces/sf">
  <sf:text-storage><sf:text-body>
    <sf:p>Minutes of the <sf:span>meeting</sf:span></sf:p>
    <sf:p/>
    <sf:p>Next steps</sf:p>
  </sf:text-body></sf:text-storage>
</sl:document>"#;

pub(crate) const LEGACY_PAGES_OUTLINE: &str = "para: Minutes of the meeting\npara: Next steps";

pub(crate) fn legacy_package(xml: &[u8]) -> Vec<u8> {
    zip(&[("index.xml", xml), ("QuickLook/Thumbnail.jpg", b"\xFF\xD8")])
}

pub(crate) fn legacy_pages() -> Vec<u8> {
    legacy_package(LEGACY_PAGES_XML.as_bytes())
}

pub(crate) fn utf16(text: &str, little_endian: bool) -> Vec<u8> {
    let mut out = if little_endian {
        vec![0xFF, 0xFE]
    } else {
        vec![0xFE, 0xFF]
    };
    for unit in text.encode_utf16() {
        out.extend(if little_endian {
            unit.to_le_bytes()
        } else {
            unit.to_be_bytes()
        });
    }
    out
}

pub(crate) fn numbers_with_row(cells: &[CellValue], strings: &[(u64, &str)]) -> Vec<u8> {
    let row: Vec<Option<CellValue>> = cells.iter().copied().map(Some).collect();
    let document = iwa(&[
        object(1, TN_DOCUMENT, Proto::default().reference(1, 2), &[2]),
        object(
            2,
            TN_SHEET,
            Proto::default().string(1, "Sheet").reference(2, 20),
            &[20],
        ),
        object(20, TABLE_INFO, Proto::default().reference(2, 21), &[2, 21]),
        object(
            21,
            TABLE_MODEL,
            table_model("Table", (1, cells.len() as u64), 50, 40, None),
            &[50, 40],
        ),
        object(40, DATA_LIST, data_list(1, strings), &[]),
        object(50, TILE, tile(vec![tile_row(0, &row, false)]), &[]),
    ]);
    zip(&[("Index/Document.iwa", &document)])
}

pub(crate) fn pages_with_split_table() -> Vec<u8> {
    let tiles =
        |tile: u64| Proto::default().message(1, Proto::default().uint(1, 0).reference(2, tile));
    let model = Proto::default()
        .message(4, Proto::default().message(3, tiles(50)))
        .uint(6, 2)
        .uint(7, 1)
        .message(4, Proto::default().reference(4, 40).message(3, tiles(51)));
    let document = iwa(&[
        object(21, TABLE_MODEL, model, &[50, 51, 40]),
        object(
            40,
            DATA_LIST,
            data_list(1, &[(1, "Merged"), (2, "Cells")]),
            &[],
        ),
        object(
            50,
            TILE,
            tile(vec![tile_row(0, &[Some(CellValue::Text(1))], false)]),
            &[],
        ),
        object(
            51,
            TILE,
            tile(vec![tile_row(1, &[Some(CellValue::Text(2))], false)]),
            &[],
        ),
    ]);
    pages_with_document(&document)
}

pub(crate) fn keynote_with_slides(slides: &[Option<&str>], preview: bool) -> Vec<u8> {
    let mut document = vec![object(1, KN_DOCUMENT, Proto::default(), &[])];
    let mut files = Vec::new();
    for (number, body) in slides.iter().enumerate() {
        let slide = 100 * (number as u64 + 1);
        document.push(object(
            slide + 1,
            KN_SLIDE_NODE,
            Proto::default().reference(3, slide),
            &[slide],
        ));
        let mut objects = vec![object(slide, KN_SLIDE, Proto::default(), &[])];
        if let Some(body) = body {
            objects.push(text_storage(slide + 2, body));
        }
        files.push((format!("Index/Slide-{}.iwa", number + 1), iwa(&objects)));
    }
    files.push(("Index/Document.iwa".to_owned(), iwa(&document)));
    if preview {
        files.push(("preview.jpg".to_owned(), b"\xFF\xD8\xFF\xD9".to_vec()));
    }
    let named: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(name, data)| (name.as_str(), data.as_slice()))
        .collect();
    zip(&named)
}

pub(crate) struct Layout {
    pub(crate) head: Vec<u8>,
    pub(crate) zeros: u64,
    pub(crate) tail: Vec<u8>,
}

impl Layout {
    pub(crate) fn len(&self) -> u64 {
        self.head.len() as u64 + self.zeros + self.tail.len() as u64
    }

    pub(crate) fn read_at(&self, offset: u64, buf: &mut [u8]) -> usize {
        let zeros_start = self.head.len() as u64;
        let tail_start = zeros_start + self.zeros;
        let mut done = 0;
        while done < buf.len() {
            let at = offset + done as u64;
            let rest = &mut buf[done..];
            let count = if at < zeros_start {
                let from = &self.head[at as usize..];
                let count = from.len().min(rest.len());
                rest[..count].copy_from_slice(&from[..count]);
                count
            } else if at < tail_start {
                let count = (tail_start - at).min(rest.len() as u64) as usize;
                rest[..count].fill(0);
                count
            } else {
                let from = self
                    .tail
                    .get((at - tail_start) as usize..)
                    .unwrap_or_default();
                let count = from.len().min(rest.len());
                rest[..count].copy_from_slice(&from[..count]);
                count
            };
            if count == 0 {
                break;
            }
            done += count;
        }
        done
    }

    pub(crate) fn to_vec(&self) -> Vec<u8> {
        let mut bytes = vec![0; self.len() as usize];
        assert_eq!(self.read_at(0, &mut bytes), bytes.len());
        bytes
    }
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = flate2::Crc::new();
    crc.update(data);
    crc.sum()
}

fn zeros_crc32(mut len: u64) -> u32 {
    let mut total = flate2::Crc::new();
    let mut block = flate2::Crc::new();
    block.update(&[0]);
    while len > 0 {
        if len & 1 == 1 {
            total.combine(&block);
        }
        let mut doubled = flate2::Crc::new();
        doubled.combine(&block);
        doubled.combine(&block);
        block = doubled;
        len >>= 1;
    }
    total.sum()
}

fn put16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put64(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&value.to_le_bytes());
}

/// Writes `files` and `Data/padding.bin` as stored entries (APPNOTE 6.3.10,
/// sections 4.3.7, 4.3.12, and 4.3.14 to 4.3.16).
pub(crate) fn stored_zip(files: &[(&str, &[u8])], zeros: u64, zip64: bool) -> Layout {
    const FLAGS: u16 = 1 << 11;
    const DATE: u16 = (1 << 5) | 1;
    let version = if zip64 { 45 } else { 10 };
    let mut head = Vec::new();
    let mut central = Vec::new();
    let mut entry = |head: &mut Vec<u8>, name: &str, crc: u32, size: u64| {
        let offset = head.len() as u64;
        let size32 = u32::try_from(size).expect("a stored entry is below 4 GiB");
        put32(head, 0x0403_4B50);
        for value in [version, FLAGS, 0, 0, DATE] {
            put16(head, value);
        }
        for value in [crc, size32, size32] {
            put32(head, value);
        }
        put16(head, name.len() as u16);
        put16(head, 0);
        head.extend_from_slice(name.as_bytes());

        put32(&mut central, 0x0201_4B50);
        for value in [0x031E, version, FLAGS, 0, 0, DATE] {
            put16(&mut central, value);
        }
        put32(&mut central, crc);
        if zip64 {
            put32(&mut central, u32::MAX);
            put32(&mut central, u32::MAX);
        } else {
            put32(&mut central, size32);
            put32(&mut central, size32);
        }
        put16(&mut central, name.len() as u16);
        put16(&mut central, if zip64 { 28 } else { 0 });
        for value in [0, 0, 0] {
            put16(&mut central, value);
        }
        put32(&mut central, 0);
        put32(
            &mut central,
            if zip64 {
                u32::MAX
            } else {
                u32::try_from(offset).expect("the offset is below 4 GiB")
            },
        );
        central.extend_from_slice(name.as_bytes());
        if zip64 {
            put16(&mut central, 1);
            put16(&mut central, 24);
            put64(&mut central, size);
            put64(&mut central, size);
            put64(&mut central, offset);
        }
    };
    for (name, data) in files {
        entry(&mut head, name, crc32(data), data.len() as u64);
        head.extend_from_slice(data);
    }
    entry(&mut head, "Data/padding.bin", zeros_crc32(zeros), zeros);
    let count = files.len() as u64 + 1;
    let directory_offset = head.len() as u64 + zeros;
    let directory_size = central.len() as u64;
    let mut tail = central;
    if zip64 {
        let record = directory_offset + directory_size;
        put32(&mut tail, 0x0606_4B50);
        put64(&mut tail, 44);
        put16(&mut tail, 0x031E);
        put16(&mut tail, 45);
        put32(&mut tail, 0);
        put32(&mut tail, 0);
        put64(&mut tail, count);
        put64(&mut tail, count);
        put64(&mut tail, directory_size);
        put64(&mut tail, directory_offset);
        put32(&mut tail, 0x0706_4B50);
        put32(&mut tail, 0);
        put64(&mut tail, record);
        put32(&mut tail, 1);
    }
    put32(&mut tail, 0x0605_4B50);
    put16(&mut tail, 0);
    put16(&mut tail, 0);
    let count16 = if zip64 { u16::MAX } else { count as u16 };
    put16(&mut tail, count16);
    put16(&mut tail, count16);
    if zip64 {
        put32(&mut tail, u32::MAX);
        put32(&mut tail, u32::MAX);
    } else {
        put32(&mut tail, directory_size as u32);
        put32(
            &mut tail,
            u32::try_from(directory_offset).expect("the directory is below 4 GiB"),
        );
    }
    put16(&mut tail, 0);
    Layout { head, zeros, tail }
}

pub(crate) fn pages_of_len(len: u64) -> Layout {
    let files = pages_files();
    let named: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(name, data)| (*name, data.as_slice()))
        .collect();
    let empty = stored_zip(&named, 0, false).len();
    stored_zip(&named, len - empty, false)
}

pub(crate) fn raw_stream(declared: u64, elements: &[u8]) -> Vec<u8> {
    let mut stream = Vec::new();
    varint(&mut stream, declared);
    stream.extend_from_slice(elements);
    stream
}

pub(crate) fn pages_with_document(data: &[u8]) -> Vec<u8> {
    zip(&[("Index/Document.iwa", data), ("preview.jpg", b"\xFF\xD8")])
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
                let id = if header.1.id.is_empty() {
                    String::new()
                } else {
                    format!("#{}", header.1.id)
                };
                lines.push(format!(
                    "{prefix}h{}{id}: {}",
                    header.0,
                    inline_text(&header.2)
                ));
            }
            Block::Div(div) => {
                let classes: Vec<&str> = div.0.classes.iter().map(|class| class.as_str()).collect();
                block_lines(
                    &div.1,
                    &format!("{prefix}div.{}> ", classes.join(".")),
                    lines,
                );
            }
            Block::Table(table) => {
                let mut caption = Vec::new();
                block_lines(&table.caption.long, "", &mut caption);
                if !caption.is_empty() {
                    lines.push(format!(
                        "{prefix}caption: {}",
                        caption.join(" ").replace("plain: ", "")
                    ));
                }
                assert!(table.head.rows.is_empty(), "the table has no head");
                for row in table.bodies.iter().flat_map(|body| &body.body) {
                    assert_eq!(
                        row.cells.len(),
                        table.col_specs.len(),
                        "each row has each column"
                    );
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
            MetaValue::MetaString(text) => format!("meta {key}: {text}"),
            other => format!("meta {key}: {other:?}"),
        })
        .collect();
    block_lines(&doc.blocks, "", &mut lines);
    lines.join("\n")
}

pub(crate) fn preview_outline(name: &str) -> String {
    format!(
        "meta iwork-notice: {PREVIEW_NOTICE}\nmeta iwork-preview: {name}\ndiv.iwork-notice> para: {PREVIEW_NOTICE}"
    )
}
