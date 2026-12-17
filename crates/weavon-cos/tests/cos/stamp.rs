use weavon_core::CancelToken;
use weavon_core::byte_source::SliceSource;
use weavon_cos::{
    CosDoc, CosError, CosLimits, Dict, EmbeddedFont, ImageStamp, Indirect, Layer, Object,
    PageRange, Placement, Stamp, StampContent, StampFont, StampImage, StandardFont, TextStamp,
    stamp_pages,
};

use crate::common::{Pdf, contains, no_repair, three_pages, zlib};
use crate::poppler::{pdfinfo_pages, pdftotext, words};

fn text_stamp(text: &str, size: f64) -> Stamp {
    Stamp::new(StampContent::Text(TextStamp::new(
        text,
        StandardFont::Helvetica,
        size,
    )))
}

fn all() -> PageRange {
    "1-".parse().unwrap()
}

fn stamped(base: &[u8], pages: &PageRange, stamp: &Stamp) -> Vec<u8> {
    let source = SliceSource(base);
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let mut out = Vec::new();
    stamp_pages(&doc, pages, stamp, &mut out).unwrap();
    assert_eq!(
        &out[..base.len()],
        base,
        "an incremental update keeps each source byte"
    );
    let reopened = SliceSource(out.as_slice());
    let edited = CosDoc::open(&reopened, no_repair()).unwrap();
    assert_eq!(edited.revisions().len(), doc.revisions().len() + 1);
    out
}

fn stamp_error(base: &[u8], stamp: &Stamp) -> CosError {
    let source = SliceSource(base);
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let mut out = Vec::new();
    let error = stamp_pages(&doc, &all(), stamp, &mut out).unwrap_err();
    assert!(out.is_empty(), "{} bytes before the error", out.len());
    error
}

fn page_streams(bytes: &[u8]) -> Vec<Vec<Vec<u8>>> {
    let source = SliceSource(bytes);
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let pages = doc.pages().unwrap();
    pages
        .iter()
        .map(|page| {
            let refs: Vec<_> = match page.dict.get(b"Contents").unwrap() {
                Object::Array(items) => items
                    .iter()
                    .map(|item| item.as_reference().unwrap())
                    .collect(),
                Object::Ref(r) => vec![*r],
                other => panic!("{other:?}"),
            };
            refs.into_iter()
                .map(|r| {
                    let found = doc.get_object(r).unwrap();
                    doc.decode_stream(found.as_stream().unwrap()).unwrap()
                })
                .collect()
        })
        .collect()
}

fn resources(bytes: &[u8], page: usize) -> Dict {
    let source = SliceSource(bytes);
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let pages = doc.pages().unwrap();
    match pages[page].get(b"Resources").unwrap() {
        Object::Dict(dict) => dict.clone(),
        other => panic!("{other:?}"),
    }
}

fn balanced(streams: &[Vec<u8>]) -> bool {
    let mut depth = 0i64;
    for token in streams
        .join(&b'\n')
        .split(|byte| byte.is_ascii_whitespace())
    {
        match token {
            b"q" => depth += 1,
            b"Q" => depth -= 1,
            _ => continue,
        }
        if depth < 0 {
            return false;
        }
    }
    depth == 0
}

fn one_page(page: &str, contents: &[(u32, &[u8])]) -> Vec<u8> {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [3 0 R] /Count 1>>")
        .object(3, page)
        .object(9, "<</Type /Font /Subtype /Type1 /BaseFont /Courier>>");
    for (num, data) in contents {
        pdf.stream(*num, "", data);
    }
    pdf.xref_table("/Root 1 0 R");
    pdf.bytes
}

fn text_pages() -> Vec<u8> {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(
            2,
            "<</Type /Pages /Kids [3 0 R 4 0 R 5 0 R] /Count 3 /MediaBox [0 0 612 792] \
             /Resources 9 0 R>>",
        )
        .object(
            3,
            "<</Type /Page /Parent 2 0 R /Contents 6 0 R /Rotate 90>>",
        )
        .object(4, "<</Type /Page /Parent 2 0 R /Contents [7 0 R 8 0 R]>>")
        .object(
            5,
            "<</Type /Page /Parent 2 0 R /Contents 10 0 R /MediaBox [0 0 300 300]>>",
        )
        .stream(6, "", b"BT /F0 12 Tf 72 700 Td (page one) Tj ET")
        .stream(7, "", b"q BT /F0 12 Tf 72 700 Td (page two) Tj ET")
        .stream(8, "", b"1 0 0 rg")
        .stream(
            10,
            "/Filter /FlateDecode",
            &zlib(b"BT /F0 12 Tf 20 20 Td (page three) Tj ET"),
        )
        .object(9, "<</Font <</F0 11 0 R>>>>")
        .object(11, "<</Type /Font /Subtype /Type1 /BaseFont /Times-Roman>>");
    pdf.xref_table("/Root 1 0 R");
    pdf.bytes
}

#[test]
fn a_text_stamp_goes_over_each_page_between_balanced_q_and_q() {
    let base = text_pages();
    let out = stamped(&base, &all(), &text_stamp("DRAFT", 24.0));
    let counts: Vec<usize> = page_streams(&out).iter().map(Vec::len).collect();
    assert_eq!(counts, [3, 4, 3], "the original streams and two new ones");
    for (number, streams) in page_streams(&out).iter().enumerate() {
        assert!(balanced(streams), "page {number}");
        let last = String::from_utf8_lossy(streams.last().unwrap());
        assert!(
            last.contains("/F1 24 Tf") && last.contains("(DRAFT) Tj"),
            "{last}"
        );
    }
    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let shared = doc.get_object(weavon_cos::ObjRef::new(9, 0)).unwrap();
    let fonts = shared
        .dict()
        .unwrap()
        .get(b"Font")
        .unwrap()
        .as_dict()
        .unwrap();
    assert_eq!(fonts.len(), 1, "the shared resources do not change");
    assert_eq!(pdfinfo_pages(&out).unwrap_or(3), 3);
    if let Some(text) = pdftotext(&out) {
        assert_eq!(text.matches("DRAFT").count(), 3, "{text:?}");
        for original in ["page one", "page two", "page three"] {
            assert!(text.contains(original), "{text:?}");
        }
    }
}

const PROGRAM: &[u8] = b"a TrueType program that the stamp does not read";

fn embedded() -> EmbeddedFont {
    let mut font = EmbeddedFont::new("Arimo Regular", PROGRAM.to_vec());
    for (index, c) in "Łódź 7".chars().enumerate() {
        font.glyphs.insert(c, (index as u16 + 1, 500.0));
    }
    font.ascent = 905.0;
    font.descent = -212.0;
    font.cap_height = 716.0;
    font.bbox = [-60.0, -212.0, 1000.0, 905.0];
    font
}

fn embedded_stamp(text: &str, font: EmbeddedFont) -> Stamp {
    let font = StampFont::Embedded(font);
    Stamp::new(StampContent::Text(TextStamp::new(text, font, 30.0)))
}

#[test]
fn an_embedded_font_stamp_is_an_artifact_in_a_type0_font() {
    let base = text_pages();
    let out = stamped(&base, &all(), &embedded_stamp("Łódź 7", embedded()));
    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let get = |value: &Object| match doc.resolve(value).unwrap() {
        Indirect::Object(Object::Dict(dict)) => (dict, Vec::new()),
        Indirect::Stream(stream) => (stream.dict.clone(), doc.decode_stream(&stream).unwrap()),
        other => panic!("{other:?}"),
    };
    let name = |value: &str| Some(Object::Name(value.into()));
    for (number, streams) in page_streams(&out).iter().enumerate() {
        let last = streams.last().unwrap();
        assert!(contains(last, b"Q\n/Artifact BMC\nq\n"), "{last:?}");
        assert!(last.ends_with(b"Q\nEMC\n"), "{last:?}");
        assert!(
            contains(last, b"<000100020003000400050006> Tj"),
            "two bytes for each glyph ID: {last:?}"
        );
        let (fonts, _) = get(resources(&out, number).get(b"Font").unwrap());
        let (font, _) = get(fonts.get(b"F1").unwrap());
        assert_eq!(font.get(b"Subtype").cloned(), name("Type0"));
        assert_eq!(font.get(b"Encoding").cloned(), name("Identity-H"));
        let base_font = font.get(b"BaseFont").unwrap().as_name().unwrap().as_bytes();
        assert!(base_font[..6].iter().all(u8::is_ascii_uppercase));
        assert_eq!(&base_font[6..], b"+ArimoRegular");
        let (_, cmap) = get(font.get(b"ToUnicode").unwrap());
        assert!(contains(&cmap, b"<0001> <0141>\n"), "{cmap:?}");
        assert!(contains(&cmap, b"<0004> <017A>\n"), "{cmap:?}");
        let descendants = font.get(b"DescendantFonts").unwrap().as_array().unwrap();
        let (cid_font, _) = get(&descendants[0]);
        assert_eq!(cid_font.get(b"Subtype").cloned(), name("CIDFontType2"));
        assert_eq!(cid_font.get(b"CIDToGIDMap").cloned(), name("Identity"));
        let (descriptor, _) = get(cid_font.get(b"FontDescriptor").unwrap());
        assert_eq!(descriptor.get(b"FontName"), font.get(b"BaseFont"));
        let (program, data) = get(descriptor.get(b"FontFile2").unwrap());
        assert_eq!(program.get_int(b"Length1"), Some(PROGRAM.len() as i64));
        assert_eq!(data, PROGRAM);
    }
    let plain = stamped(&base, &all(), &text_stamp("DRAFT", 24.0));
    let last = page_streams(&plain)[0].last().unwrap().clone();
    assert!(contains(&last, b"/Artifact BMC\nq\n"), "{last:?}");
    assert!(matches!(
        stamp_error(&base, &embedded_stamp("Łódź 8", embedded())),
        CosError::Invalid(_)
    ));
    let mut empty = embedded();
    empty.program.clear();
    let mut endless = embedded();
    endless.ascent = f64::INFINITY;
    for font in [empty, endless] {
        assert!(matches!(
            stamp_error(&base, &embedded_stamp("7", font)),
            CosError::Invalid(_)
        ));
    }
}

#[test]
fn a_stamp_takes_resource_names_that_the_page_does_not_use() {
    let base = one_page(
        "<</Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
         /Resources <</Font <</F0 9 0 R>> /ExtGState <</GS0 <</ca 1>>>>>>>>",
        &[(4, b"BT /F0 10 Tf 10 10 Td (base) Tj ET")],
    );
    let mut stamp = text_stamp("Mark", 12.0);
    stamp.opacity = 0.25;
    let out = stamped(&base, &all(), &stamp);
    let resources = resources(&out, 0);
    let fonts = resources.get(b"Font").unwrap().as_dict().unwrap();
    assert_eq!(
        fonts.get(b"F0"),
        Some(&Object::Ref(weavon_cos::ObjRef::new(9, 0)))
    );
    assert!(fonts.get(b"F1").is_some());
    let states = resources.get(b"ExtGState").unwrap().as_dict().unwrap();
    assert_eq!(
        states.get(b"GS0").unwrap().as_dict().unwrap().get(b"ca"),
        Some(&Object::Int(1))
    );
    let added = states.get(b"GS1").unwrap().as_dict().unwrap();
    assert_eq!(added.get(b"ca"), Some(&Object::Real(0.25)));
    assert_eq!(added.get(b"CA"), Some(&Object::Real(0.25)));
    let streams = &page_streams(&out)[0];
    let last = String::from_utf8_lossy(streams.last().unwrap());
    assert!(
        last.contains("/GS1 gs") && last.contains("/F1 12 Tf"),
        "{last}"
    );
    if let Some(text) = pdftotext(&out) {
        assert!(text.contains("base") && text.contains("Mark"), "{text:?}");
    }
}

#[test]
fn a_stamp_balances_content_with_an_open_q_or_a_stray_q_in_several_streams() {
    for parts in [
        [&b"q q 1 0 0 rg"[..], b"0 0 10 10 re f"],
        [&b"Q Q 0 g"[..], b"q 1 g"],
    ] {
        let base = one_page(
            "<</Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents [4 0 R 5 0 R]>>",
            &[(4, parts[0]), (5, parts[1])],
        );
        let out = stamped(&base, &all(), &text_stamp("Top", 10.0));
        let streams = &page_streams(&out)[0];
        assert_eq!(streams.len(), 4);
        assert_eq!(&streams[1..3], &[parts[0].to_vec(), parts[1].to_vec()]);
        assert!(
            balanced(streams),
            "{:?}",
            streams
                .iter()
                .map(|s| String::from_utf8_lossy(s))
                .collect::<Vec<_>>()
        );
    }
}

#[test]
fn a_background_stamp_goes_before_the_page_content() {
    let mut stamp = text_stamp("Under", 10.0);
    stamp.layer = Layer::Background;
    let out = stamped(&three_pages(), &"2".parse().unwrap(), &stamp);
    let streams = &page_streams(&out)[1];
    assert!(contains(&streams[0], b"(Under) Tj"));
    assert!(!contains(streams.last().unwrap(), b"(Under) Tj"));
    assert!(balanced(streams));
    assert_eq!(page_streams(&out)[0].len(), 1, "page 1 does not change");
}

#[test]
fn a_header_and_a_footer_follow_the_page_as_a_viewer_shows_it() {
    for rotate in [0, 90, 180, 270] {
        let base = one_page(
            &format!(
                "<</Type /Page /Parent 2 0 R /MediaBox [0 0 600 400] /Rotate {rotate} /Contents 4 0 R>>"
            ),
            &[(4, b"")],
        );
        let mut header = text_stamp("TOP", 20.0);
        header.placement = Placement::Header;
        let mut footer = text_stamp("BOTTOM", 20.0);
        footer.placement = Placement::Footer;
        let out = stamped(&stamped(&base, &all(), &header), &all(), &footer);
        let Some(words) = words(&out) else {
            return;
        };
        let top = words.iter().find(|word| word.text == "TOP").unwrap();
        let bottom = words.iter().find(|word| word.text == "BOTTOM").unwrap();
        let (width, height) = if rotate % 180 == 0 {
            (600.0, 400.0)
        } else {
            (400.0, 600.0)
        };
        assert!(
            top.y_min > 30.0 && top.y_max < 66.0,
            "rotate {rotate}: {top:?}"
        );
        assert!(
            bottom.y_max < height - 30.0 && bottom.y_min > height - 66.0,
            "rotate {rotate}: {bottom:?}"
        );
        for word in [top, bottom] {
            let middle = (word.x_min + word.x_max) / 2.0;
            assert!(
                (middle - width / 2.0).abs() < 2.0,
                "rotate {rotate}: {word:?}"
            );
        }
    }
}

#[test]
fn a_placed_stamp_starts_at_its_point_and_a_diagonal_stamp_follows_the_diagonal() {
    let base = one_page(
        "<</Type /Page /Parent 2 0 R /MediaBox [0 0 600 400] /Contents 4 0 R>>",
        &[(4, b"")],
    );
    let mut placed = text_stamp("Here", 10.0);
    placed.placement = Placement::At { x: 100.0, y: 50.0 };
    let out = stamped(&base, &all(), &placed);
    if let Some(words) = words(&out) {
        let word = words.iter().find(|word| word.text == "Here").unwrap();
        assert!((word.x_min - 100.0).abs() < 1.0, "{word:?}");
        assert!((word.y_max - 350.0).abs() < 4.0, "{word:?}");
    }
    let mut diagonal = text_stamp("CONFIDENTIAL", 40.0);
    diagonal.placement = Placement::Diagonal;
    let out = stamped(&base, &all(), &diagonal);
    let last = page_streams(&out)[0].last().unwrap().clone();
    let text = String::from_utf8_lossy(&last);
    assert!(text.contains("0.8321 0.5547 -0.5547 0.8321 "), "{text}");
}

#[test]
fn an_image_stamp_adds_one_image_that_each_page_shares() {
    let pixels = vec![255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255];
    let image = StampImage::Rgb {
        width: 2,
        height: 2,
        pixels: pixels.clone(),
    };
    let mut stamp = Stamp::new(StampContent::Image(ImageStamp::new(image, 50.0, 25.0)));
    stamp.placement = Placement::At { x: 10.0, y: 20.0 };
    let out = stamped(&three_pages(), &all(), &stamp);
    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let mut images = Vec::new();
    for page in 0..3 {
        let resources = resources(&out, page);
        let xobjects = resources.get(b"XObject").unwrap().as_dict().unwrap();
        images.push(xobjects.get(b"Im0").unwrap().as_reference().unwrap());
        let last = page_streams(&out)[page].last().unwrap().clone();
        assert!(
            contains(&last, b"50 0 0 25 0 0 cm\n/Im0 Do"),
            "{}",
            String::from_utf8_lossy(&last)
        );
    }
    images.dedup();
    assert_eq!(images.len(), 1);
    let found = doc.get_object(images[0]).unwrap();
    let stream = found.as_stream().unwrap();
    assert_eq!(
        stream.dict.get(b"ColorSpace"),
        Some(&Object::Name("DeviceRGB".into()))
    );
    assert_eq!(stream.dict.get(b"Width"), Some(&Object::Int(2)));
    assert_eq!(doc.decode_stream(stream).unwrap(), pixels);
    assert_eq!(pdfinfo_pages(&out).unwrap_or(3), 3);
}

#[test]
fn a_jpeg_and_a_gray_image_keep_their_samples() {
    let mut jpeg = JPEG_HEAD.to_vec();
    jpeg.extend_from_slice(&[
        0xFF, 0xDA, 0x00, 0x08, 1, 1, 0x00, 0, 0x3F, 0, 0x12, 0x34, 0xFF, 0xD9,
    ]);
    let base = one_page(
        "<</Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R>>",
        &[(4, b"")],
    );
    let stamp = Stamp::new(StampContent::Image(ImageStamp::new(
        StampImage::Jpeg(jpeg.clone()),
        5.0,
        3.0,
    )));
    let out = stamped(&base, &all(), &stamp);
    let image = image_of(&out);
    assert_eq!(
        image.0.get(b"Filter"),
        Some(&Object::Name("DCTDecode".into()))
    );
    assert_eq!(image.0.get(b"Width"), Some(&Object::Int(5)));
    assert_eq!(image.0.get(b"Height"), Some(&Object::Int(3)));
    assert_eq!(
        image.0.get(b"ColorSpace"),
        Some(&Object::Name("DeviceGray".into()))
    );
    assert_eq!(image.1, jpeg);

    let gray = StampImage::Gray {
        width: 3,
        height: 1,
        pixels: vec![0, 128, 255],
    };
    let stamp = Stamp::new(StampContent::Image(ImageStamp::new(gray, 30.0, 10.0)));
    let image = image_of(&stamped(&base, &all(), &stamp));
    assert_eq!(
        image.0.get(b"ColorSpace"),
        Some(&Object::Name("DeviceGray".into()))
    );
}

/// The start of image marker and a frame header of 5 by 3 gray samples
/// (ITU-T T.81, B.2.2).
const JPEG_HEAD: &[u8] = &[
    0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x0B, 8, 0x00, 0x03, 0x00, 0x05, 1, 1, 0x11, 0,
];

fn image_of(bytes: &[u8]) -> (Dict, Vec<u8>) {
    let source = SliceSource(bytes);
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let resources = resources(bytes, 0);
    let r = resources
        .get(b"XObject")
        .unwrap()
        .as_dict()
        .unwrap()
        .get_ref(b"Im0")
        .unwrap();
    let found = doc.get_object(r).unwrap();
    let stream = found.as_stream().unwrap();
    let start = usize::try_from(stream.data_offset).unwrap();
    let raw = bytes[start..start + usize::try_from(stream.data_len).unwrap()].to_vec();
    (stream.dict.clone(), raw)
}

#[test]
fn a_stamp_refuses_a_value_that_is_not_finite_or_out_of_range() {
    let base = three_pages();
    let mut cases = Vec::new();
    for opacity in [f64::NAN, -0.1, 1.5] {
        let mut stamp = text_stamp("x", 10.0);
        stamp.opacity = opacity;
        cases.push(stamp);
    }
    let mut stamp = text_stamp("x", 10.0);
    stamp.rotation = f64::INFINITY;
    cases.push(stamp);
    let mut stamp = text_stamp("x", 10.0);
    stamp.placement = Placement::At {
        x: f64::NAN,
        y: 0.0,
    };
    cases.push(stamp);
    for size in [0.0, -1.0, f64::NAN] {
        cases.push(text_stamp("x", size));
    }
    cases.push(text_stamp("", 10.0));
    cases.push(text_stamp("x\u{4E00}", 10.0));
    let mut colored = TextStamp::new("x", StandardFont::Courier, 10.0);
    colored.color = [0.0, 2.0, 0.0];
    cases.push(Stamp::new(StampContent::Text(colored)));
    let short = StampImage::Rgb {
        width: 2,
        height: 2,
        pixels: vec![0; 11],
    };
    cases.push(Stamp::new(StampContent::Image(ImageStamp::new(
        short, 1.0, 1.0,
    ))));
    for jpeg in [b"not a jpeg".to_vec(), JPEG_HEAD.to_vec()] {
        cases.push(Stamp::new(StampContent::Image(ImageStamp::new(
            StampImage::Jpeg(jpeg),
            1.0,
            1.0,
        ))));
    }
    let gray = StampImage::Gray {
        width: 1,
        height: 1,
        pixels: vec![0],
    };
    cases.push(Stamp::new(StampContent::Image(ImageStamp::new(
        gray,
        f64::NAN,
        1.0,
    ))));
    for stamp in &cases {
        let error = stamp_error(&base, stamp);
        assert!(
            matches!(error, CosError::Invalid(_)),
            "{stamp:?}: {error:?}"
        );
    }
}

#[test]
fn a_page_with_no_media_box_is_refused() {
    let base = one_page("<</Type /Page /Parent 2 0 R /Contents 4 0 R>>", &[(4, b"")]);
    let error = stamp_error(&base, &text_stamp("x", 10.0));
    assert!(
        matches!(error, CosError::Page { number: 1, .. }),
        "{error:?}"
    );
}

#[test]
fn a_header_stays_in_the_part_of_the_crop_box_that_the_media_box_holds() {
    let base = one_page(
        "<</Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /CropBox [0 0 200 400] \
         /Contents 4 0 R>>",
        &[(4, b"")],
    );
    let mut header = text_stamp("TOP", 20.0);
    header.placement = Placement::Header;
    let out = stamped(&base, &all(), &header);
    let streams = page_streams(&out);
    let stamp = String::from_utf8_lossy(streams[0].last().unwrap()).into_owned();
    let matrix: Vec<f64> = stamp
        .lines()
        .find_map(|line| line.strip_suffix(" cm"))
        .unwrap()
        .split(' ')
        .map(|value| value.parse().unwrap())
        .collect();
    assert!(
        matrix[5] > 100.0 && matrix[5] < 200.0 - 36.0,
        "the header is not in the page: {stamp}"
    );
    if let Some(words) = words(&out) {
        let top = words.iter().find(|word| word.text == "TOP").unwrap();
        assert!(top.y_min > 30.0 && top.y_max < 66.0, "{top:?}");
    }

    let apart = one_page(
        "<</Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /CropBox [300 300 400 400] \
         /Contents 4 0 R>>",
        &[(4, b"")],
    );
    let error = stamp_error(&apart, &header);
    assert!(
        matches!(error, CosError::Page { number: 1, .. }),
        "{error:?}"
    );
}

#[test]
fn a_cancel_stops_a_stamp_before_a_byte_is_written() {
    let base = three_pages();
    let token = CancelToken::new();
    let limits = CosLimits {
        cancel: Some(token.clone()),
        ..no_repair()
    };
    let source = SliceSource(base.as_slice());
    let doc = CosDoc::open(&source, limits).unwrap();
    token.cancel();
    let mut out = Vec::new();
    let error = stamp_pages(&doc, &all(), &text_stamp("x", 10.0), &mut out).unwrap_err();
    assert!(matches!(error, CosError::Cancelled), "{error:?}");
    assert!(out.is_empty());
}
