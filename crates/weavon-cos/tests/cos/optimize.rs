use weavon_core::CancelToken;
use weavon_core::byte_source::SliceSource;
use weavon_cos::{
    CosDoc, CosError, CosLimits, Dict, IncrementalWriter, Indirect, Limit, ObjRef, Object,
    OptimizeOptions, OptimizeStats, PdfString, XrefKind, list_form_fields, optimize_pdf,
};

use crate::common::{Counting, Pdf, contains, no_repair};
use crate::poppler::{pdfinfo_pages, pdftotext};

const TEXT: &[u8] = b"BT /F1 12 Tf 72 700 Td (Hello optimize) Tj ET\n";

fn bloated() -> Vec<u8> {
    let content = TEXT.repeat(40);
    let mut pdf = Pdf::new();
    pdf.object(
        1,
        "<</Type /Catalog /Pages 2 0 R /Metadata 20 0 R /PieceInfo <</App <</Private 1>>>>>>",
    )
    .object(
        2,
        "<</Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 612 792]>>",
    )
    .object(
        3,
        "<</Type /Page /Parent 2 0 R /Contents 5 0 R /Annots [12 0 R] \
             /Resources <</Font <</F1 7 0 R /F9 9 0 R>> /XObject <</Im1 10 0 R /Jp 13 0 R>>>>>>",
    )
    .object(
        4,
        "<</Type /Page /Parent 2 0 R /Contents 6 0 R /Annots [14 0 R] \
             /Resources <</Font <</F1 8 0 R>> /XObject <</Im1 11 0 R>>>>>>",
    )
    .stream(
        5,
        "",
        &[content.as_slice(), b"q 10 0 0 10 0 0 cm /Im1 Do Q /Jp Do"].concat(),
    )
    .stream(
        6,
        "",
        &[content.as_slice(), b"q 10 0 0 10 0 0 cm /Im1 Do Q"].concat(),
    )
    .object(7, "<</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>")
    .object(8, "<</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>")
    .object(9, "<</Type /Font /Subtype /Type1 /BaseFont /Courier>>")
    .stream(10, IMAGE, &[7u8; 300])
    .stream(11, IMAGE, &[7u8; 300])
    .object(12, "<</Type /Annot /Subtype /Square /Rect [10 10 20 20]>>")
    .object(14, "<</Type /Annot /Subtype /Square /Rect [10 10 20 20]>>")
    .stream(
        13,
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /Filter /DCTDecode",
        JPEG,
    )
    .stream(20, "/Type /Metadata /Subtype /XML", &XMP.repeat(20))
    .object(21, "(orphan object)")
    .object(22, "<</Title (Bloated) /Producer (test)>>");
    pdf.xref_table("/Root 1 0 R /Info 22 0 R /ID [<0102030405> <0102030405>]");
    let base = pdf.bytes;
    let source = SliceSource(base.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let mut writer = IncrementalWriter::new(&doc).unwrap();
    writer.set_object(
        ObjRef::new(22, 0),
        object("<</Title (Bloated v2) /Producer (test)>>"),
    );
    let mut out = Vec::new();
    writer.write_to(&mut out).unwrap();
    out
}

const IMAGE: &str = "/Type /XObject /Subtype /Image /Width 10 /Height 10 /ColorSpace /DeviceRGB \
    /BitsPerComponent 8";
const JPEG: &[u8] = b"\xFF\xD8\xFF\xDB fake jpeg bytes that stay \xFF\xD9";
const XMP: &[u8] = b"<rdf:Description xmlns:dc='http://purl.org/dc/elements/1.1/'/>\n";

fn object(text: &str) -> Object {
    weavon_cos::parse_object(text.as_bytes(), &CosLimits::default()).unwrap()
}

fn optimized(base: &[u8], options: &OptimizeOptions) -> (Vec<u8>, OptimizeStats) {
    let source = SliceSource(base);
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let mut out = Vec::new();
    let stats = optimize_pdf(&doc, options, &mut out).unwrap();
    assert_eq!(stats.bytes_after, out.len() as u64);
    assert_eq!(stats.bytes_before, base.len() as u64);
    (out, stats)
}

fn objects(doc: &CosDoc<'_>) -> Vec<(u32, Indirect)> {
    (1..doc.size())
        .filter_map(|num| {
            doc.get_object(ObjRef::new(num, 0))
                .ok()
                .map(|found| (num, found))
        })
        .filter(|(_, found)| found.as_object() != Some(&Object::Null))
        .collect()
}

fn page_dicts(doc: &CosDoc<'_>) -> Vec<(ObjRef, Dict)> {
    doc.pages()
        .unwrap()
        .into_iter()
        .map(|page| (page.r, page.dict))
        .collect()
}

fn resolve_dict(doc: &CosDoc<'_>, value: &Object) -> Dict {
    doc.resolve(value).unwrap().dict().unwrap().clone()
}

#[test]
fn an_optimized_file_keeps_one_copy_of_equal_objects_and_drops_what_nothing_reaches() {
    let base = bloated();
    let (out, stats) = optimized(&base, &OptimizeOptions::default());
    assert!(stats.bytes_after < stats.bytes_before, "{stats:?}");
    assert!(stats.objects_after < stats.objects_before, "{stats:?}");
    assert!(
        stats.deduped_objects >= 2,
        "the second font and the second image: {stats:?}"
    );
    assert!(stats.compressed_streams >= 1, "{stats:?}");

    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    assert_eq!(doc.revisions().len(), 1);
    assert!(matches!(doc.revisions()[0].xref, XrefKind::Stream { .. }));
    assert!(doc.version().minor >= 5);
    let all = objects(&doc);
    let orphan = Object::String(PdfString::literal(b"orphan object".to_vec()));
    assert!(
        all.iter()
            .all(|(_, found)| found.as_object() != Some(&orphan))
    );
    let info = resolve_dict(&doc, doc.trailer().get(b"Info").unwrap());
    assert_eq!(
        info.get(b"Title"),
        Some(&Object::String(PdfString::literal(b"Bloated v2".to_vec())))
    );

    let pages = page_dicts(&doc);
    assert_eq!(pages.len(), 2);
    assert_ne!(pages[0].0, pages[1].0, "two pages stay two objects");
    let font = |page: usize| {
        let resources = resolve_dict(&doc, pages[page].1.get(b"Resources").unwrap());
        resolve_dict(&doc, resources.get(b"Font").unwrap())
            .get(b"F1")
            .cloned()
    };
    assert_eq!(font(0), font(1), "the equal fonts are one object");
    let annot = |page: usize| pages[page].1.get(b"Annots").unwrap().as_array().unwrap()[0].clone();
    assert_ne!(annot(0), annot(1), "two annotations stay two objects");

    let streams: Vec<_> = all
        .iter()
        .filter_map(|(_, found)| found.as_stream())
        .collect();
    let jpeg = streams
        .iter()
        .find(|stream| stream.dict.get(b"Filter") == Some(&Object::Name("DCTDecode".into())))
        .unwrap();
    assert_eq!(doc.decode_stream(jpeg).unwrap_or_default().len(), 0);
    let at = usize::try_from(jpeg.data_offset).unwrap();
    assert_eq!(
        &out[at..at + JPEG.len()],
        JPEG,
        "the JPEG data does not change"
    );
    let metadata = streams
        .iter()
        .find(|stream| stream.dict.get(b"Type") == Some(&Object::Name("Metadata".into())))
        .unwrap();
    assert!(
        metadata.dict.get(b"Filter").is_none(),
        "XMP metadata stays without a filter"
    );

    assert_eq!(pdfinfo_pages(&out).unwrap_or(2), 2);
    if let (Some(before), Some(after)) =
        (pdftotext(&strip_jpeg(&base)), pdftotext(&strip_jpeg(&out)))
    {
        assert_eq!(before, after);
        assert!(after.contains("Hello optimize"));
    }
}

/// Replaces the fake JPEG data with bytes of the same length that Poppler
/// does not try to decode, so its text check has no image error.
fn strip_jpeg(bytes: &[u8]) -> Vec<u8> {
    let mut out = bytes.to_vec();
    let at = out
        .windows(JPEG.len())
        .position(|window| window == JPEG)
        .unwrap();
    out[at..at + JPEG.len()].fill(b' ');
    let filter = b"/Filter /DCTDecode";
    let at = out
        .windows(filter.len())
        .position(|window| window == filter)
        .unwrap();
    out[at..at + filter.len()].fill(b' ');
    out
}

#[test]
fn strip_metadata_removes_the_info_dictionary_the_xmp_and_the_piece_info() {
    let mut options = OptimizeOptions::default();
    options.strip_metadata = true;
    let (out, _) = optimized(&bloated(), &options);
    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    assert!(doc.trailer().get(b"Info").is_none());
    let catalog = doc
        .get_object(doc.root().unwrap())
        .unwrap()
        .dict()
        .unwrap()
        .clone();
    assert!(catalog.get(b"Metadata").is_none() && catalog.get(b"PieceInfo").is_none());
    assert!(!contains(&out, b"Bloated"));
    let all = objects(&doc);
    assert!(all.iter().all(|(_, found)| {
        found
            .dict()
            .is_none_or(|dict| !dict.has_name(b"Type", b"Metadata"))
    }));
}

#[test]
fn remove_unused_resources_keeps_each_name_that_a_content_stream_uses() {
    let mut options = OptimizeOptions::default();
    options.remove_unused_resources = true;
    let (out, _) = optimized(&bloated(), &options);
    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let pages = page_dicts(&doc);
    let resources = resolve_dict(&doc, pages[0].1.get(b"Resources").unwrap());
    let fonts = resolve_dict(&doc, resources.get(b"Font").unwrap());
    assert!(fonts.get(b"F1").is_some() && fonts.get(b"F9").is_none());
    let images = resolve_dict(&doc, resources.get(b"XObject").unwrap());
    assert!(images.get(b"Im1").is_some() && images.get(b"Jp").is_some());
    assert!(!objects(&doc).iter().any(|(_, found)| {
        found
            .dict()
            .is_some_and(|dict| dict.has_name(b"BaseFont", b"Courier"))
    }));
}

#[test]
fn shared_resources_that_a_form_also_names_stay_whole() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(
            2,
            "<</Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200]>>",
        )
        .object(
            3,
            "<</Type /Page /Parent 2 0 R /Contents 4 0 R /Resources 6 0 R>>",
        )
        .stream(4, "", b"/Fm Do")
        .stream(
            5,
            "/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources 6 0 R",
            b"BT /F1 9 Tf (x) Tj ET",
        )
        .object(6, "<</Font <</F1 7 0 R>> /XObject <</Fm 5 0 R>>>>")
        .object(7, "<</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>");
    pdf.xref_table("/Root 1 0 R");
    let mut options = OptimizeOptions::default();
    options.remove_unused_resources = true;
    let (out, _) = optimized(&pdf.bytes, &options);
    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let pages = page_dicts(&doc);
    let resources = resolve_dict(&doc, pages[0].1.get(b"Resources").unwrap());
    let fonts = resolve_dict(&doc, resources.get(b"Font").unwrap());
    assert!(fonts.get(b"F1").is_some(), "the form uses /F1");
}

#[test]
fn a_second_run_finds_nothing_more_to_merge() {
    let (once, _) = optimized(&bloated(), &OptimizeOptions::default());
    let (twice, stats) = optimized(&once, &OptimizeOptions::default());
    assert_eq!(stats.deduped_objects, 0, "{stats:?}");
    assert_eq!(stats.compressed_streams, 0, "{stats:?}");
    assert!(
        twice.len() <= once.len() + 64,
        "{} then {}",
        once.len(),
        twice.len()
    );
}

#[test]
fn an_optimize_past_a_limit_writes_nothing() {
    let base = bloated();
    let (full, _) = optimized(&base, &OptimizeOptions::default());
    let limits = CosLimits {
        max_output_len: full.len() as u64 - 1,
        ..no_repair()
    };
    let source = SliceSource(base.as_slice());
    let doc = CosDoc::open(&source, limits).unwrap();
    let mut out = Vec::new();
    let error = optimize_pdf(&doc, &OptimizeOptions::default(), &mut out).unwrap_err();
    assert!(
        matches!(error, CosError::Limit(Limit::OutputLen)),
        "{error:?}"
    );
    assert!(out.is_empty(), "{} bytes before the error", out.len());

    let token = CancelToken::new();
    let limits = CosLimits {
        cancel: Some(token.clone()),
        ..no_repair()
    };
    let source = SliceSource(base.as_slice());
    let doc = CosDoc::open(&source, limits).unwrap();
    token.cancel();
    let mut out = Vec::new();
    let error = optimize_pdf(&doc, &OptimizeOptions::default(), &mut out).unwrap_err();
    assert!(matches!(error, CosError::Cancelled), "{error:?}");
    assert!(out.is_empty());
}

#[test]
fn remove_unused_resources_reads_the_content_streams_of_a_page_as_one() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(
            2,
            "<</Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200]>>",
        )
        .object(
            3,
            "<</Type /Page /Parent 2 0 R /Contents [4 0 R 5 0 R] \
             /Resources <</Font <</F1 7 0 R /F2 8 0 R>> \
             /ColorSpace <</DefaultRGB 9 0 R /CS0 10 0 R>>>>>>",
        )
        .stream(4, "", b"BT /F1 12")
        .stream(5, "", b"Tf 20 100 Td (Split) Tj ET 1 0 0 rg 0 0 10 10 re f")
        .object(7, "<</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>")
        .object(8, "<</Type /Font /Subtype /Type1 /BaseFont /Courier>>")
        .object(9, "[/CalRGB <</WhitePoint [0.9505 1 1.089]>>]")
        .object(10, "[/CalGray <</WhitePoint [0.9505 1 1.089]>>]");
    pdf.xref_table("/Root 1 0 R");
    let mut options = OptimizeOptions::default();
    options.remove_unused_resources = true;
    let (out, _) = optimized(&pdf.bytes, &options);
    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let pages = page_dicts(&doc);
    let resources = resolve_dict(&doc, pages[0].1.get(b"Resources").unwrap());
    let fonts = resolve_dict(&doc, resources.get(b"Font").unwrap());
    assert!(
        fonts.get(b"F1").is_some() && fonts.get(b"F2").is_none(),
        "{fonts:?}"
    );
    let spaces = resolve_dict(&doc, resources.get(b"ColorSpace").unwrap());
    assert!(
        spaces.get(b"DefaultRGB").is_some() && spaces.get(b"CS0").is_none(),
        "{spaces:?}"
    );
    if let Some(text) = pdftotext(&out) {
        assert!(text.contains("Split"), "{text:?}");
    }
}

#[test]
fn an_optimize_reads_a_large_stream_in_bounded_parts() {
    let large = vec![b'x'; 4 << 20];
    let mut pdf = Pdf::new();
    pdf.object(
        1,
        "<</Type /Catalog /Pages 2 0 R /PieceInfo <</A <</Private 4 0 R>>>>>>",
    )
    .object(2, "<</Type /Pages /Kids [] /Count 0>>")
    .stream(4, "/Filter /FlateDecode", &large);
    pdf.xref_table("/Root 1 0 R");
    let source = Counting::new(SliceSource(pdf.bytes.as_slice()));
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let mut out = Vec::new();
    optimize_pdf(&doc, &OptimizeOptions::default(), &mut out).unwrap();
    assert!(out.len() > large.len());
    assert!(
        source.widest_read() <= 1 << 20,
        "one read of {} bytes",
        source.widest_read()
    );
}

fn signed_pdf() -> Vec<u8> {
    let mut pdf = Pdf::new();
    pdf.object(
        1,
        "<</Type /Catalog /Pages 2 0 R /AcroForm <</Fields [10 0 R] /SigFlags 3>> \
         /Perms <</DocMDP 11 0 R>>>>",
    )
    .object(
        2,
        "<</Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 200 200]>>",
    )
    .object(
        3,
        "<</Type /Page /Parent 2 0 R /Contents 4 0 R /Annots [10 0 R]>>",
    )
    .stream(4, "", b"0 0 1 rg 10 10 20 20 re f")
    .object(
        10,
        "<</Type /Annot /Subtype /Widget /FT /Sig /T (sig) /V 11 0 R /P 3 0 R \
         /Rect [10 150 110 190]>>",
    )
    .object(
        11,
        "<</Type /Sig /Filter /Adobe.PPKLite /SubFilter /adbe.pkcs7.detached \
         /ByteRange [0 100 200 300] /Contents <0001020304>>>",
    );
    pdf.xref_table("/Root 1 0 R");
    pdf.bytes
}

#[test]
fn an_optimize_refuses_a_signed_file() {
    let base = signed_pdf();
    let source = SliceSource(base.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let mut out = Vec::new();
    let error = optimize_pdf(&doc, &OptimizeOptions::default(), &mut out).unwrap_err();
    assert!(matches!(error, CosError::Invalid(_)), "{error:?}");
    assert!(out.is_empty());
}

#[test]
fn an_optimize_that_strips_the_signatures_keeps_no_stale_signature() {
    let mut options = OptimizeOptions::default();
    options.strip_signatures = true;
    let (out, _) = optimized(&signed_pdf(), &options);
    assert!(!contains(&out, b"/ByteRange"));
    assert!(!contains(&out, b"/Perms"));
    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let fields = list_form_fields(&doc).unwrap();
    assert_eq!(fields.len(), 1);
    assert_eq!(fields[0].name, "sig");
    assert_eq!(fields[0].value, None);
}
