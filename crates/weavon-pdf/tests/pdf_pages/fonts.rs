use weavon_pages::{GlyphRun, Page, PageItem, WritingDirection};

use super::{assert_box, assert_point, only_page, pdf, stream};

const DESCRIPTOR: &str = "<< /Type /FontDescriptor /FontName /TestCid /Flags 4 \
                          /FontBBox [0 -200 1000 800] /ItalicAngle 0 /Ascent 800 \
                          /Descent -200 /CapHeight 700 /StemV 80 >>";

fn cid_page(fonts: &[(&str, &str)], objects_from_5: &[Vec<u8>], content: &[u8]) -> Page {
    let first_font = 5 + objects_from_5.len();
    let names: Vec<String> = (0..fonts.len())
        .map(|index| format!("/F{} {} 0 R", index + 1, first_font + 2 * index))
        .collect();
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792] >>".to_vec(),
        format!(
            "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /Font << {} >> >> >>",
            names.join(" ")
        )
        .into_bytes(),
        stream("", content),
    ];
    objects.extend_from_slice(objects_from_5);
    for (index, (encoding, descendant)) in fonts.iter().enumerate() {
        let id = first_font + 2 * index;
        objects.push(
            format!(
                "<< /Type /Font /Subtype /Type0 /BaseFont /TestCid /Encoding {encoding} \
                 /DescendantFonts [{} 0 R] >>",
                id + 1
            )
            .into_bytes(),
        );
        objects.push(
            format!(
                "<< /Type /Font /BaseFont /TestCid /CIDSystemInfo << /Registry (Adobe) \
                 /Ordering (Identity) /Supplement 0 >> /FontDescriptor {DESCRIPTOR} {descendant} >>"
            )
            .into_bytes(),
        );
    }
    only_page(&pdf(&objects))
}

fn runs(page: &Page) -> Vec<&GlyphRun> {
    page.items
        .iter()
        .filter_map(|item| match item {
            PageItem::GlyphRun(run) => Some(run),
            _ => None,
        })
        .collect()
}

#[test]
fn a_cid_to_gid_map_gives_the_glyph_ids_of_a_truetype_cid_font() {
    let map = stream("", &[0, 0, 0, 37, 0, 5]);
    let page = cid_page(
        &[
            ("/Identity-H", "/Subtype /CIDFontType2 /CIDToGIDMap 5 0 R"),
            (
                "/Identity-H",
                "/Subtype /CIDFontType2 /CIDToGIDMap /Identity",
            ),
            ("/Identity-H", "/Subtype /CIDFontType0"),
        ],
        &[map],
        b"BT /F1 10 Tf 100 600 Td <000100020009> Tj ET\n\
          BT /F2 10 Tf 100 500 Td <00010002> Tj ET\n\
          BT /F3 10 Tf 100 400 Td <00010002> Tj ET",
    );
    let ids: Vec<Vec<u32>> = runs(&page)
        .iter()
        .map(|run| run.glyphs.iter().map(|glyph| glyph.glyph_id).collect())
        .collect();
    assert_eq!(ids, [vec![37, 5, 0], vec![1, 2], vec![1, 2]]);
}

#[test]
fn a_vertical_font_moves_each_glyph_down_its_column() {
    // CID 1 takes the default `/DW2 [880 -1000]` and a vertical origin at
    // half of its width. CID 2 has the `/W2` advance -500 and the vertical
    // origin (250, 900).
    let page = cid_page(
        &[(
            "/Identity-V",
            "/Subtype /CIDFontType2 /W2 [2 [-500 250 900]]",
        )],
        &[],
        b"BT /F1 10 Tf 100 600 Td <000100020001> Tj [500 <0001>] TJ ET",
    );
    let runs = runs(&page);
    let directions: Vec<WritingDirection> = runs.iter().map(|run| run.direction).collect();
    assert_eq!(directions, [WritingDirection::VerticalRl; 2]);
    let glyphs: Vec<_> = runs.iter().flat_map(|run| &run.glyphs).collect();
    let origins = [
        (100.0, 192.0),
        (100.0, 202.0),
        (100.0, 207.0),
        (100.0, 222.0),
    ];
    assert_eq!(glyphs.len(), origins.len());
    for (glyph, origin) in glyphs.iter().zip(origins) {
        assert_point(glyph.origin, origin, "vertical origin");
    }
    let advances: Vec<f32> = glyphs.iter().map(|glyph| glyph.advance).collect();
    assert_eq!(advances, [10.0, 5.0, 10.0, 10.0]);
    assert_box(
        glyphs[0].bbox,
        [95.0, 192.8, 105.0, 202.8],
        "default metrics",
    );
    assert_box(glyphs[1].bbox, [97.5, 203.0, 107.5, 213.0], "W2 metrics");
}

#[test]
fn an_embedded_cmap_with_writing_mode_1_is_vertical() {
    let codespace = b"1 begincodespacerange <0000> <FFFF> endcodespacerange";
    let in_data = [b"/WMode 1 def\n".as_slice(), codespace].concat();
    let page = cid_page(
        &[
            ("5 0 R", "/Subtype /CIDFontType2"),
            ("6 0 R", "/Subtype /CIDFontType2"),
            ("7 0 R", "/Subtype /CIDFontType2"),
        ],
        &[
            stream("", &in_data),
            stream("/WMode 1", codespace),
            stream("", codespace),
        ],
        b"BT /F1 10 Tf 100 600 Td <0001> Tj ET\n\
          BT /F2 10 Tf 200 600 Td <0001> Tj ET\n\
          BT /F3 10 Tf 300 600 Td <0001> Tj ET",
    );
    let directions: Vec<WritingDirection> = runs(&page).iter().map(|run| run.direction).collect();
    assert_eq!(
        directions,
        [
            WritingDirection::VerticalRl,
            WritingDirection::VerticalRl,
            WritingDirection::HorizontalLtr
        ]
    );
}

#[test]
fn a_predefined_vertical_cmap_is_vertical() {
    let page = cid_page(
        &[
            ("/V", "/Subtype /CIDFontType0"),
            ("/UniJIS-UCS2-V", "/Subtype /CIDFontType0"),
            ("/H", "/Subtype /CIDFontType0"),
        ],
        &[],
        b"BT /F1 10 Tf 100 600 Td <2121> Tj ET\n\
          BT /F2 10 Tf 200 600 Td <0041> Tj ET\n\
          BT /F3 10 Tf 300 600 Td <2121> Tj ET",
    );
    let directions: Vec<WritingDirection> = runs(&page).iter().map(|run| run.direction).collect();
    assert_eq!(
        directions,
        [
            WritingDirection::VerticalRl,
            WritingDirection::VerticalRl,
            WritingDirection::HorizontalLtr
        ]
    );
}
