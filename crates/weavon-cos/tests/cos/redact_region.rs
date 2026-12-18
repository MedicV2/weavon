use weavon_core::byte_source::SliceSource;
use weavon_cos::{
    CosDoc, CosError, CosLimits, LeakPlace, Limit, Rect, RedactOptions, RedactTarget, redact_pdf,
    verify_redaction,
};

use crate::common::{Pdf, contains, no_repair};
use crate::poppler::pdftotext;
use crate::redact::{SECRET, lowercase_count, one_page, redacted, report, secret_target};

const HELVETICA: &str =
    "<</Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding>>";

fn region(x0: f64, y0: f64, x1: f64, y1: f64) -> RedactTarget {
    RedactTarget::Region {
        page: 1,
        rect: Rect::new(x0, y0, x1, y1).unwrap(),
    }
}

fn page_with(resources: &str, content: &[u8], extra: &[(u32, &str, Option<&[u8]>)]) -> Vec<u8> {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(
            2,
            "<</Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792]>>",
        )
        .object(
            3,
            &format!("<</Type /Page /Parent 2 0 R /Contents 4 0 R /Resources {resources}>>"),
        )
        .stream(4, "", content)
        .object(9, HELVETICA);
    for (num, body, data) in extra {
        match data {
            Some(data) => pdf.stream(*num, body, data),
            None => pdf.object(*num, body),
        };
    }
    pdf.xref_table("/Root 1 0 R");
    pdf.bytes
}

fn page_content(bytes: &[u8]) -> String {
    let source = SliceSource(bytes);
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let page = &doc.pages().unwrap()[0];
    let mut content = Vec::new();
    let refs = match page.dict.get(b"Contents").unwrap() {
        weavon_cos::Object::Array(items) => items
            .iter()
            .filter_map(|item| item.as_reference())
            .collect(),
        other => vec![other.as_reference().unwrap()],
    };
    for r in refs {
        let found = doc.get_object(r).unwrap();
        content.extend(doc.decode_stream(found.as_stream().unwrap()).unwrap());
    }
    String::from_utf8_lossy(&content).into_owned()
}

#[test]
fn a_region_leaves_no_byte_of_a_removed_image_or_of_the_form_that_it_redacts() {
    const PIXELS: &[u8] = b"PIXELS OF THE REMOVED IMAGE 0123456789";
    let image = format!(
        "/Type /XObject /Subtype /Image /Width {} /Height 1 /ColorSpace /DeviceGray \
         /BitsPerComponent 8",
        PIXELS.len()
    );
    let base = page_with(
        "<</Font <</F1 9 0 R>> /XObject <</Im1 11 0 R /Fm1 10 0 R>>>>",
        b"q 50 0 0 50 300 400 cm /Im1 Do Q\nq 1 0 0 1 72 500 cm /Fm1 Do Q\n",
        &[
            (
                10,
                "/Type /XObject /Subtype /Form /BBox [0 0 300 60] \
                 /Resources <</Font <</F1 9 0 R>>>>",
                Some(
                    b"BT /F1 10 Tf 0 0 Td (Form secret words) Tj ET\n\
                       BT /F1 10 Tf 0 40 Td (Kept words) Tj ET",
                ),
            ),
            (11, &image, Some(PIXELS)),
        ],
    );
    let (out, stats) = redacted(
        &base,
        &[region(60.0, 380.0, 400.0, 515.0)],
        &RedactOptions::default(),
    );
    assert_eq!(stats.images, 1, "{stats:?}");
    assert_eq!(stats.glyphs, "Form secret words".len() as u64, "{stats:?}");
    assert!(!contains(&out, PIXELS), "the image data stays in the file");
    assert!(
        !contains(&out, b"Form secret words"),
        "the form before the redaction stays in the file"
    );
    let found = report(&out, &["Form secret words"]);
    assert!(found.clean, "{found:?}");
    if let Some(text) = pdftotext(&out) {
        assert!(
            text.contains("Kept words") && !text.contains("secret"),
            "{text:?}"
        );
    }
}

#[test]
fn a_region_leaves_no_byte_of_the_image_form_or_shading_that_a_page_inherits() {
    const PIXELS: &[u8] = b"PIXELS OF THE INHERITED IMAGE 0123456789";
    const FIRST: &[u8] = b"q 50 0 0 50 300 400 cm /Im1 Do Q\nq 1 0 0 1 72 500 cm /Fm1 Do Q\n\
        q 300 300 100 100 re W n /Sh0 sh Q\nBT /F1 12 Tf 72 700 Td (Kept) Tj ET";
    let tree = |second: bool| {
        let kids = if second { "3 0 R 5 0 R" } else { "3 0 R" };
        let mut pdf = Pdf::new();
        pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
            .object(
                2,
                &format!(
                    "<</Type /Pages /Kids [{kids}] /Count {} /MediaBox [0 0 612 792] \
                     /Resources <</Font <</F1 9 0 R>> /XObject <</Im1 11 0 R /Fm1 10 0 R>> \
                     /Shading <</Sh0 12 0 R>>>>>>",
                    1 + usize::from(second)
                ),
            )
            .object(3, "<</Type /Page /Parent 2 0 R /Contents 4 0 R>>")
            .stream(4, "", FIRST)
            .object(5, "<</Type /Page /Parent 2 0 R /Contents 6 0 R>>")
            .stream(6, "", b"BT /F1 12 Tf 72 700 Td (Second page words) Tj ET")
            .object(9, HELVETICA)
            .stream(
                10,
                "/Type /XObject /Subtype /Form /BBox [0 0 300 60] /Resources <</Font <</F1 9 0 R>>>>",
                b"BT /F1 10 Tf 0 0 Td (Form secret words) Tj ET\n\
                  BT /F1 10 Tf 0 40 Td (Kept words) Tj ET",
            )
            .stream(
                11,
                &format!(
                    "/Type /XObject /Subtype /Image /Width {} /Height 1 \
                     /ColorSpace /DeviceGray /BitsPerComponent 8",
                    PIXELS.len()
                ),
                PIXELS,
            )
            .object(
                12,
                "<</ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 111 0] \
                 /Function <</FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1>>>>",
            );
        pdf.xref_table("/Root 1 0 R");
        pdf.bytes
    };
    let target = [region(60.0, 290.0, 420.0, 515.0)];
    let (out, stats) = redacted(&tree(false), &target, &RedactOptions::default());
    assert_eq!((stats.images, stats.shadings), (1, 1), "{stats:?}");
    assert!(!contains(&out, PIXELS), "the inherited image stays");
    assert!(
        !contains(&out, b"Form secret words"),
        "the inherited form stays"
    );
    assert!(!contains(&out, b"0 0 111 0"), "the inherited shading stays");
    let found = report(&out, &["Form secret words"]);
    assert!(found.clean, "{found:?}");
    if let Some(text) = pdftotext(&out) {
        assert!(
            text.contains("Kept words") && text.contains("Kept"),
            "{text:?}"
        );
    }

    let (out, _) = redacted(&tree(true), &target, &RedactOptions::default());
    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let pages = doc.pages().unwrap();
    let names = |page: usize, category: &[u8]| -> Vec<String> {
        let resources = doc.resolve(pages[page].get(b"Resources").unwrap()).unwrap();
        let named = resources
            .as_object()
            .unwrap()
            .as_dict()
            .unwrap()
            .get(category);
        let named = named.map(|value| doc.resolve(value).unwrap());
        let mut names: Vec<String> = named
            .iter()
            .flat_map(|value| value.as_object().unwrap().as_dict().unwrap().iter())
            .map(|(name, _)| String::from_utf8_lossy(name.as_bytes()).into_owned())
            .collect();
        names.sort();
        names
    };
    assert_eq!(names(1, b"XObject"), ["Fm1", "Im1"]);
    assert_eq!(names(1, b"Shading"), ["Sh0"]);
    assert_eq!(names(1, b"Font"), ["F1"]);
    assert!(!names(0, b"XObject").contains(&"Im1".to_owned()));
    assert!(names(0, b"Shading").is_empty());
    if let Some(text) = pdftotext(&out) {
        assert!(text.contains("Second page words"), "{text:?}");
    }
}

#[test]
fn a_region_removes_a_tagged_annotation_from_the_structure_tree() {
    let mut pdf = Pdf::new();
    pdf.object(
        1,
        "<</Type /Catalog /Pages 2 0 R /StructTreeRoot 30 0 R /MarkInfo <</Marked true>>>>",
    )
    .object(
        2,
        "<</Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792]>>",
    )
    .object(
        3,
        "<</Type /Page /Parent 2 0 R /Contents 4 0 R /Annots [20 0 R] \
         /Resources <</Font <</F1 9 0 R>>>>>>",
    )
    .stream(4, "", b"BT /F1 12 Tf 72 100 Td (Body text) Tj ET")
    .object(9, HELVETICA)
    .object(
        20,
        "<</Type /Annot /Subtype /Text /Rect [400 700 420 720] /P 3 0 R \
         /Contents (Secret note text) /StructParent 1>>",
    )
    .object(
        30,
        "<</Type /StructTreeRoot /K [31 0 R] /ParentTree 32 0 R /ParentTreeNextKey 2>>",
    )
    .object(
        31,
        "<</Type /StructElem /S /Annot /P 30 0 R /Pg 3 0 R /Alt (Secret note alt) \
         /K [<</Type /OBJR /Obj 20 0 R /Pg 3 0 R>>]>>",
    )
    .object(32, "<</Nums [1 31 0 R]>>");
    pdf.xref_table("/Root 1 0 R");
    let (out, stats) = redacted(
        &pdf.bytes,
        &[region(390.0, 690.0, 430.0, 730.0)],
        &RedactOptions::default(),
    );
    assert_eq!(stats.annotations, 1, "{stats:?}");
    assert_eq!(lowercase_count(&out, "secret note"), 0);
    let found = report(&out, &["Secret note"]);
    assert!(found.clean, "{found:?}");
    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let catalog = doc.get_object(doc.root().unwrap()).unwrap();
    assert!(catalog.dict().unwrap().get(b"StructTreeRoot").is_some());
    if let Some(text) = pdftotext(&out) {
        assert!(text.contains("Body text"), "{text:?}");
    }
}

#[test]
fn a_region_removes_the_replacement_text_of_named_marked_content_and_of_its_structure() {
    let mut pdf = Pdf::new();
    pdf.object(
        1,
        "<</Type /Catalog /Pages 2 0 R /StructTreeRoot 30 0 R /MarkInfo <</Marked true>>>>",
    )
    .object(
        2,
        "<</Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792]>>",
    )
    .object(
        3,
        "<</Type /Page /Parent 2 0 R /Contents 4 0 R /StructParents 0 \
         /Resources <</Font <</F1 9 0 R>> /Properties <</MC0 <</ActualText (John Smith)>>>>>>>>",
    )
    .stream(
        4,
        "",
        b"/Span /MC0 BDC BT /F1 12 Tf 72 700 Td (J. S.) Tj ET EMC\n\
          /Figure <</MCID 0>> BDC BT /F1 12 Tf 72 680 Td (Dr. S.) Tj ET EMC\n\
          BT /F1 12 Tf 72 600 Td (Kept) Tj ET",
    )
    .object(9, HELVETICA)
    .object(
        30,
        "<</Type /StructTreeRoot /K [33 0 R] /ParentTree 32 0 R /ParentTreeNextKey 1>>",
    )
    .object(
        33,
        "<</Type /StructElem /S /Sect /P 30 0 R /K [31 0 R] /Alt (Section on John Smith)>>",
    )
    .object(
        31,
        "<</Type /StructElem /S /Figure /P 33 0 R /Pg 3 0 R /K 0 \
         /Alt (Photo of John Smith) /ActualText (John Smith)>>",
    )
    .object(32, "<</Nums [0 [31 0 R]]>>");
    pdf.xref_table("/Root 1 0 R");
    let before = report(&pdf.bytes, &[SECRET]);
    assert!(!before.clean);
    let (out, stats) = redacted(
        &pdf.bytes,
        &[region(60.0, 670.0, 200.0, 715.0)],
        &RedactOptions::default(),
    );
    assert_eq!(stats.glyphs, "J. S.Dr. S.".len() as u64, "{stats:?}");
    let found = report(&out, &[SECRET]);
    assert!(found.clean, "{found:?}");
    assert_eq!(lowercase_count(&out, "john smith"), 0);
    if let Some(text) = pdftotext(&out) {
        assert!(text.contains("Kept"), "{text:?}");
    }
}

#[test]
fn a_region_removes_a_stroke_that_a_non_uniform_scale_widens() {
    let base = page_with(
        "<</Font <</F1 9 0 R>>>>",
        b"q 10 0 0 0.1 0 0 cm 2 w 30 1000 m 30 5000 l S Q\n\
          BT /F1 12 Tf 72 700 Td (Kept) Tj ET",
        &[],
    );
    let (out, stats) = redacted(
        &base,
        &[region(305.0, 200.0, 320.0, 300.0)],
        &RedactOptions::default(),
    );
    assert_eq!(stats.paths, 1, "{stats:?}");
    let content = page_content(&out);
    assert!(!content.contains("30 5000 l"), "{content}");
    assert!(content.contains("(Kept) Tj"), "{content}");
}

#[test]
fn a_region_removes_the_square_cap_or_the_miter_join_of_a_stroke_that_it_overlaps() {
    let cases: [(&[u8], [f64; 4], bool); 4] = [
        (
            b"1 0 0 4 0 0 cm 10 w 2 J 10 10 m 20 20 l S",
            [19.0, 104.0, 21.0, 105.0],
            true,
        ),
        (
            b"1 0 0 4 0 0 cm 10 w 1 J 10 10 m 20 20 l S",
            [19.0, 104.0, 21.0, 105.0],
            false,
        ),
        (
            b"10 w 100 100 m 112 200 l 124 100 l S",
            [111.0, 230.0, 113.0, 235.0],
            true,
        ),
        (
            b"10 w 1 j 100 100 m 112 200 l 124 100 l S",
            [111.0, 230.0, 113.0, 235.0],
            false,
        ),
    ];
    for (stroke, [x0, y0, x1, y1], removed) in cases {
        let mut content = b"q ".to_vec();
        content.extend_from_slice(stroke);
        content.extend_from_slice(b" Q\nBT /F1 12 Tf 72 700 Td (Kept) Tj ET");
        let base = page_with("<</Font <</F1 9 0 R>>>>", &content, &[]);
        let (out, stats) = redacted(&base, &[region(x0, y0, x1, y1)], &RedactOptions::default());
        let content = page_content(&out);
        let stroke = String::from_utf8_lossy(stroke);
        assert_eq!(stats.paths, u64::from(removed), "{stroke}: {stats:?}");
        let drawn = content.split_whitespace().any(|token| token == "l");
        assert_eq!(drawn, !removed, "{stroke}: {content}");
        assert!(content.contains("(Kept) Tj"), "{content}");
    }
}

#[test]
fn a_region_removes_a_shading_that_its_clip_puts_in_the_region() {
    let base = page_with(
        "<</Font <</F1 9 0 R>> /Shading <</Sh0 12 0 R /Sh1 13 0 R>>>>",
        b"q 300 300 100 100 re W n /Sh0 sh Q\n\
          q 10 10 50 50 re W n /Sh1 sh Q\n\
          BT /F1 12 Tf 72 700 Td (Kept) Tj ET",
        &[
            (
                12,
                "<</ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 111 0] \
                 /Function <</FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1>>>>",
                None,
            ),
            (
                13,
                "<</ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 222 0] \
                 /Function <</FunctionType 2 /Domain [0 1] /C0 [0 1 0] /C1 [0 0 1] /N 1>>>>",
                None,
            ),
        ],
    );
    let (out, stats) = redacted(
        &base,
        &[region(290.0, 290.0, 420.0, 420.0)],
        &RedactOptions::default(),
    );
    assert_eq!(stats.shadings, 1, "{stats:?}");
    let content = page_content(&out);
    assert!(!content.contains("/Sh0 sh"), "{content}");
    assert!(content.contains("/Sh1 sh"), "{content}");
    assert!(!contains(&out, b"0 0 111 0"), "the removed shading stays");
    assert!(contains(&out, b"0 0 222 0"));

    let hidden = page_with(
        "<</Font <</F1 9 0 R>> /Shading <</Sh1 13 0 R>>>>",
        b"q 0 0 10 10 re W n 500 500 10 10 re W n /Sh1 sh Q\n\
          BT /F1 12 Tf 72 700 Td (Kept) Tj ET",
        &[(
            13,
            "<</ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 222 0] \
             /Function <</FunctionType 2 /Domain [0 1] /C0 [0 1 0] /C1 [0 0 1] /N 1>>>>",
            None,
        )],
    );
    let (out, stats) = redacted(
        &hidden,
        &[region(5.0, 5.0, 600.0, 600.0)],
        &RedactOptions::default(),
    );
    assert_eq!(
        stats.shadings, 0,
        "an empty clip shows no shading: {stats:?}"
    );
    assert!(page_content(&out).contains("/Sh1 sh"));
}

fn area(page: usize, x0: f64, y0: f64, x1: f64, y1: f64) -> RedactTarget {
    RedactTarget::Region {
        page,
        rect: Rect::new(x0, y0, x1, y1).unwrap(),
    }
}

fn areas_found(bytes: &[u8], targets: &[RedactTarget]) -> Vec<(usize, LeakPlace)> {
    verify_redaction(&SliceSource(bytes), targets, no_repair())
        .unwrap()
        .leaks
        .iter()
        .map(|leak| (leak.target, leak.place))
        .collect()
}

#[test]
fn only_text_targets_check_strings_outside_page_content() {
    let source = SliceSource(page_with(
        "<<>>",
        b"",
        &[(5, "<</Subject (Hidden)>>", None)],
    ));
    let rect = region(0.0, 0.0, 10.0, 10.0);
    let term = crate::redact::text_target("Hidden");
    let area = verify_redaction(&source, std::slice::from_ref(&rect), no_repair()).unwrap();
    assert!(area.clean);
    for targets in [vec![term.clone()], vec![term, rect]] {
        let report = verify_redaction(&source, &targets, no_repair()).unwrap();
        assert!(!report.clean);
        assert!(
            report
                .leaks
                .iter()
                .any(|leak| matches!(leak.place, LeakPlace::Object(r) if r.num == 5))
        );
    }
}

#[test]
fn a_region_check_finds_a_clipped_glyph_an_edge_an_image_and_an_annotation() {
    let content = b"q 0 0 1 1 re W n BT /F1 12 Tf 300 300 Td (Clipped) Tj ET Q \
        BT /F1 12 Tf 72 700 Td (Hello) Tj ET q 50 0 0 50 400 100 cm /Im1 Do Q";
    let bytes = page_with(
        "<</Font <</F1 9 0 R>> /XObject <</Im1 10 0 R>>>> /Annots [11 0 R]",
        content,
        &[
            (
                10,
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 \
                 /ColorSpace /DeviceGray /BitsPerComponent 8",
                Some(b"\x00"),
            ),
            (
                11,
                "<</Type /Annot /Subtype /Square /Rect [505 505 520 520]>>",
                None,
            ),
        ],
    );
    let targets = [
        area(1, 290.0, 290.0, 400.0, 320.0),
        area(1, 72.0, 697.0, 80.0, 698.0),
        area(1, 420.0, 120.0, 430.0, 130.0),
        area(1, 500.0, 500.0, 510.0, 510.0),
        area(1, 0.0, 0.0, 50.0, 50.0),
    ];
    let page = LeakPlace::Area { page: 1 };
    assert_eq!(
        areas_found(&bytes, &targets),
        [(0, page), (1, page), (2, page), (3, page)]
    );
    let (out, _) = redacted(&bytes, &targets, &RedactOptions::default());
    assert_eq!(areas_found(&out, &targets), []);
    let mut options = RedactOptions::default();
    options.label = Some("X".to_owned());
    let (labelled, _) = redacted(&bytes, &targets[..1], &options);
    assert_eq!(areas_found(&labelled, &targets[..1]), [(0, page)]);
    let error = verify_redaction(
        &SliceSource(bytes.as_slice()),
        &[area(2, 0.0, 0.0, 9.0, 9.0)],
        no_repair(),
    )
    .unwrap_err();
    assert!(matches!(error, CosError::Invalid(_)), "{error:?}");
}

#[test]
fn a_text_target_that_is_an_operator_keeps_the_pages_that_do_not_show_it() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(
            2,
            "<</Type /Pages /Kids [3 0 R 5 0 R] /Count 2 /MediaBox [0 0 612 792] \
             /Resources <</Font <</F1 9 0 R>>>>>>",
        )
        .object(3, "<</Type /Page /Parent 2 0 R /Contents 4 0 R>>")
        .stream(
            4,
            "",
            b"BT /F1 12 Tf 72 700 Td (BT) Tj ET\nBT /F1 12 Tf 72 680 Td (Page one) Tj ET",
        )
        .object(5, "<</Type /Page /Parent 2 0 R /Contents 6 0 R>>")
        .stream(6, "", b"BT /F1 12 Tf 72 700 Td (Hello) Tj ET")
        .object(9, HELVETICA);
    pdf.xref_table("/Root 1 0 R");
    let target = RedactTarget::Text {
        text: "BT".to_owned(),
        ignore_case: false,
    };
    let (out, stats) = redacted(&pdf.bytes, &[target], &RedactOptions::default());
    assert_eq!(stats.glyphs, 2, "{stats:?}");
    if let Some(text) = pdftotext(&out) {
        assert!(
            text.contains("Hello") && text.contains("Page one") && !text.contains("BT"),
            "{text:?}"
        );
    }

    let commented = one_page(b"% John Smith\nBT /F1 12 Tf 72 700 Td (Third page) Tj ET");
    let (out, _) = redacted(&commented, &[secret_target()], &RedactOptions::default());
    assert_eq!(lowercase_count(&out, "john smith"), 0);
    assert!(report(&out, &[SECRET]).clean);
    if let Some(text) = pdftotext(&out) {
        assert!(text.contains("Third page"), "{text:?}");
    }
}

#[test]
fn content_streams_that_pass_the_decoded_limit_together_are_refused() {
    let part = b"BT /F1 12 Tf 72 700 Td (abcdefgh) Tj ET";
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(
            2,
            "<</Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792]>>",
        )
        .object(
            3,
            "<</Type /Page /Parent 2 0 R /Contents [4 0 R 5 0 R 6 0 R] \
             /Resources <</Font <</F1 9 0 R>>>>>>",
        )
        .stream(4, "", part)
        .stream(5, "", part)
        .stream(6, "", part)
        .object(9, HELVETICA);
    pdf.xref_table("/Root 1 0 R");
    let limits = CosLimits {
        max_decoded_len: 2 * part.len() as u64,
        ..no_repair()
    };
    let source = SliceSource(pdf.bytes.as_slice());
    let doc = CosDoc::open(&source, limits.clone()).unwrap();
    let mut out = Vec::new();
    let error = redact_pdf(
        &doc,
        &[secret_target()],
        &RedactOptions::default(),
        &mut out,
    )
    .unwrap_err();
    assert!(
        matches!(error, CosError::Limit(Limit::DecodedLen)),
        "{error:?}"
    );
    assert!(out.is_empty());
    let error = verify_redaction(&source, &[secret_target()], limits).unwrap_err();
    assert!(
        matches!(error, CosError::Limit(Limit::DecodedLen)),
        "{error:?}"
    );
}
