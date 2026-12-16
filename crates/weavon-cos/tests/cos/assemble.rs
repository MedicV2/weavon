use weavon_core::CancelToken;
use weavon_core::byte_source::SliceSource;
use weavon_cos::{
    CosDoc, CosError, CosLimits, Dict, Indirect, Limit, ObjRef, Object, PageRange, PageRangeError,
    PdfString, XrefEntry, XrefKind, extract_pages, merge_documents, parse_object, repair_document,
};

use crate::common::{Pdf, all_contents, contains, no_repair, three_pages, zlib};

fn two_linked_pages() -> Vec<u8> {
    let mut pdf = Pdf::new();
    pdf.object(
        1,
        "<</Type /Catalog /Pages 2 0 R /Outlines 20 0 R /Names <</Dests 30 0 R>>>>",
    )
    .object(
        2,
        "<</Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 200 200]>>",
    )
    .object(
        3,
        "<</Type /Page /Parent 2 0 R /Contents 5 0 R /Resources <</Font <</F1 6 0 R>>>>>>",
    )
    .object(
        4,
        "<</Type /Page /Parent 2 0 R /Contents 7 0 R /Annots [8 0 R 9 0 R]>>",
    )
    .stream(5, "", b"(b one) Tj")
    .object(6, "<</Type /Font /Subtype /Type1 /BaseFont /Courier>>")
    .stream(7, "/Filter /FlateDecode", &zlib(b"(b two) Tj"))
    .object(
        8,
        "<</Type /Annot /Subtype /Link /Rect [0 0 10 10] /P 4 0 R /Dest (second)>>",
    )
    .object(
        9,
        "<</Type /Annot /Subtype /Link /Rect [0 0 10 10] /Dest [3 0 R /Fit]>>",
    )
    .object(
        20,
        "<</Type /Outlines /First 21 0 R /Last 22 0 R /Count 2>>",
    )
    .object(
        21,
        "<</Title (B first) /Parent 20 0 R /Next 22 0 R /Dest [3 0 R /Fit]>>",
    )
    .object(
        22,
        "<</Title (B second) /Parent 20 0 R /Prev 21 0 R /First 23 0 R /Last 23 0 R \
         /Count 1 /A <</S /GoTo /D (second)>>>>",
    )
    .object(
        23,
        "<</Title (B child) /Parent 22 0 R /Dest [3 0 R /XYZ 0 0 0]>>",
    )
    .object(30, "<</Kids [31 0 R]>>")
    .object(
        31,
        "<</Limits [(first) (second)] /Names [(first) [3 0 R /Fit] (second) 32 0 R]>>",
    )
    .object(32, "<</D [4 0 R /Fit]>>")
    .object(40, "<</Title (Doc B)>>");
    pdf.xref_table("/Root 1 0 R /Info 40 0 R");
    pdf.bytes
}

fn one_page() -> Vec<u8> {
    let mut pdf = Pdf::new();
    pdf.object(
        1,
        "<</Type /Catalog /Pages 2 0 R /Outlines 5 0 R /Dests 7 0 R>>",
    )
    .object(
        2,
        "<</Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 300 300]>>",
    )
    .object(3, "<</Type /Page /Parent 2 0 R /Contents 4 0 R>>")
    .stream(4, "", b"(c one) Tj")
    .object(5, "<</Type /Outlines /First 6 0 R /Last 6 0 R /Count 1>>")
    .object(6, "<</Title (C chapter) /Parent 5 0 R /Dest /chap>>")
    .object(7, "<</chap [3 0 R /Fit]>>");
    pdf.xref_table("/Root 1 0 R");
    pdf.bytes
}

fn object(text: &str) -> Object {
    parse_object(text.as_bytes(), &CosLimits::default()).unwrap()
}

fn range(text: &str) -> PageRange {
    text.parse().unwrap()
}

fn extracted(bytes: &[u8], pages: &str) -> Vec<u8> {
    let source = SliceSource(bytes);
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let mut out = Vec::new();
    extract_pages(&doc, &range(pages), &mut out).unwrap();
    out
}

fn merged(files: &[&[u8]]) -> Vec<u8> {
    let sources: Vec<SliceSource<&[u8]>> = files.iter().map(|bytes| SliceSource(*bytes)).collect();
    let docs: Vec<CosDoc<'_>> = sources
        .iter()
        .map(|source| CosDoc::open(source, no_repair()).unwrap())
        .collect();
    let docs: Vec<&CosDoc<'_>> = docs.iter().collect();
    let mut out = Vec::new();
    merge_documents(&docs, &CosLimits::default(), &mut out).unwrap();
    out
}

fn checked_contents(bytes: &[u8]) -> Vec<Vec<u8>> {
    let source = SliceSource(bytes);
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    assert_eq!(doc.revisions().len(), 1);
    assert!(matches!(doc.revisions()[0].xref, XrefKind::Table { .. }));
    let size = doc.trailer().get_int(b"Size").unwrap() as u32;
    for num in 1..size {
        assert!(
            matches!(
                doc.xref_entry(num),
                Some(XrefEntry::InUse { generation: 0, .. })
            ),
            "object {num}"
        );
    }
    assert_eq!(doc.xref_entry(size), None);
    for num in 1..size {
        if let Indirect::Stream(stream) = doc.get_object(ObjRef::new(num, 0)).unwrap() {
            assert_eq!(
                stream.dict.get(b"Length"),
                Some(&Object::Int(stream.data_len as i64))
            );
        }
    }
    all_contents(&doc)
}

fn raw_contents(bytes: &[u8], index: usize) -> Vec<u8> {
    let source = SliceSource(bytes);
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let page = &doc.pages().unwrap()[index];
    let stream = doc
        .get_object(page.dict.get_ref(b"Contents").unwrap())
        .unwrap();
    let stream = stream.as_stream().unwrap();
    let start = stream.data_offset as usize;
    bytes[start..start + stream.data_len as usize].to_vec()
}

#[test]
fn a_split_keeps_one_page_and_only_the_objects_that_it_reaches() {
    let base = three_pages();
    let out = extracted(&base, "2");
    assert_eq!(checked_contents(&out), [b"(page two) Tj"]);
    for absent in [&b"page one"[..], b"page three", b"Helvetica"] {
        assert!(
            !contains(&out, absent),
            "{}",
            String::from_utf8_lossy(absent)
        );
    }
    assert_eq!(raw_contents(&out, 0), raw_contents(&base, 1));

    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let pages = doc.pages().unwrap();
    let dict = &pages[0].dict;
    assert_eq!(pages[0].materialized(), *dict);
    assert_eq!(dict.get(b"Rotate"), Some(&Object::Int(180)));
    assert_eq!(dict.get(b"MediaBox"), Some(&object("[0 0 612 792]")));
    let resources = doc.resolve(dict.get(b"Resources").unwrap()).unwrap();
    assert_eq!(
        resources.as_object(),
        Some(&object("<</ProcSet [/PDF /Text]>>"))
    );
    let root = doc.get_object(doc.root().unwrap()).unwrap();
    let pages_root = root.dict().unwrap().get_ref(b"Pages").unwrap();
    assert_eq!(dict.get_ref(b"Parent"), Some(pages_root));
    let tree = doc.get_object(pages_root).unwrap();
    assert_eq!(tree.dict().unwrap().get_int(b"Count"), Some(1));
    let info = doc.get_object(doc.info().unwrap()).unwrap();
    assert_eq!(info.as_object(), Some(&object("<</Title (Three pages)>>")));
}

#[test]
fn a_new_order_moves_each_page_with_its_attributes() {
    let out = extracted(&three_pages(), "3,1");
    assert_eq!(
        checked_contents(&out),
        [&b"(page three) Tj"[..], b"(page one) Tj"]
    );
    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let pages = doc.pages().unwrap();
    assert_eq!(pages[0].get(b"MediaBox"), Some(&object("[0 0 100 100]")));
    assert_eq!(pages[0].get(b"Rotate"), Some(&Object::Int(180)));
    let Object::Dict(resources) = pages[0].get(b"Resources").unwrap() else {
        panic!("the resources are not a direct dictionary");
    };
    let fonts = resources.get(b"Font").unwrap().as_dict().unwrap();
    let font = doc.get_object(fonts.get_ref(b"F1").unwrap()).unwrap();
    assert!(font.dict().unwrap().has_name(b"BaseFont", b"Helvetica"));
    assert_eq!(pages[1].get(b"MediaBox"), Some(&object("[0 0 612 792]")));
    assert_eq!(pages[1].get(b"Rotate"), Some(&Object::Int(90)));
    assert!(!contains(&out, b"page two"));
}

fn link_targets(bytes: &[u8]) -> Vec<(Option<Object>, Option<Object>)> {
    let source = SliceSource(bytes);
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let page = &doc.pages().unwrap()[0];
    let annots = page.dict.get(b"Annots").unwrap().as_array().unwrap();
    annots
        .iter()
        .map(|annot| {
            let annot = doc.resolve(annot).unwrap().dict().unwrap().clone();
            let action = annot
                .get(b"A")
                .map(|action| doc.resolve(action).unwrap().as_object().unwrap().clone());
            (annot.get(b"Dest").cloned(), action)
        })
        .collect()
}

fn first_page(bytes: &[u8]) -> ObjRef {
    let source = SliceSource(bytes);
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    doc.pages().unwrap()[0].r
}

#[test]
fn a_link_to_a_page_that_is_not_selected_loses_its_destination() {
    let out = extracted(&two_linked_pages(), "2");
    assert_eq!(checked_contents(&out), [b"(b two) Tj"]);
    assert!(!contains(&out, b"b one"));
    assert!(!contains(&out, b"Courier"));
    assert_eq!(
        link_targets(&out),
        [(Some(fit(first_page(&out))), None), (None, None)]
    );
}

fn linked_pages() -> Vec<u8> {
    let link = "/Type /Annot /Subtype /Link /Rect [0 0 1 1]";
    let mut pdf = Pdf::new();
    pdf.object(
        1,
        "<</Type /Catalog /Pages 2 0 R /Dests 20 0 R /Names <</Dests 21 0 R>>>>",
    )
    .object(2, "<</Type /Pages /Kids [3 0 R 4 0 R] /Count 2>>")
    .object(3, "<</Type /Page /Parent 2 0 R>>")
    .object(
        4,
        "<</Type /Page /Parent 2 0 R /Annots [10 0 R 11 0 R 12 0 R 13 0 R 14 0 R]>>",
    )
    .object(10, &format!("<<{link} /Dest [3 0 R /Fit]>>"))
    .object(11, &format!("<<{link} /A <</S /GoTo /D [3 0 R /Fit]>>>>"))
    .object(12, &format!("<<{link} /A 16 0 R>>"))
    .object(13, &format!("<<{link} /Dest 17 0 R>>"))
    .object(14, &format!("<<{link} /A <</S /GoTo /D 18 0 R>>>>"))
    .object(16, "<</S /GoTo /D /one>>")
    .object(17, "(two)")
    .object(18, "/three")
    .object(20, "<</one [3 0 R /Fit] /three [4 0 R /FitH 5]>>")
    .object(21, "<</Names [(two) [4 0 R /XYZ 0 10 null]]>>");
    pdf.xref_table("/Root 1 0 R");
    pdf.bytes
}

#[test]
fn a_link_or_a_go_to_action_to_a_page_that_is_not_selected_is_removed() {
    let out = extracted(&linked_pages(), "2");
    let page = Object::Ref(first_page(&out));
    let dest = |rest: &str| {
        let Object::Array(rest) = object(&format!("[{rest}]")) else {
            panic!("{rest}");
        };
        Object::Array([vec![page.clone()], rest].concat())
    };
    let mut go_to = Dict::new();
    go_to.insert("S", Object::Name("GoTo".into()));
    go_to.insert("D", dest("/FitH 5"));
    assert_eq!(
        link_targets(&out),
        [
            (None, None),
            (None, None),
            (None, None),
            (Some(dest("/XYZ 0 10 null")), None),
            (None, Some(Object::Dict(go_to))),
        ]
    );
}

#[test]
fn a_go_to_action_whose_type_is_a_reference_follows_the_selected_pages() {
    let link = "/Type /Annot /Subtype /Link /Rect [0 0 1 1]";
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R /Dests 21 0 R>>")
        .object(2, "<</Type /Pages /Kids [3 0 R 4 0 R] /Count 2>>")
        .object(3, "<</Type /Page /Parent 2 0 R>>")
        .object(4, "<</Type /Page /Parent 2 0 R /Annots [10 0 R 11 0 R]>>")
        .object(10, &format!("<<{link} /A <</S 20 0 R /D [3 0 R /Fit]>>>>"))
        .object(11, &format!("<<{link} /A 12 0 R>>"))
        .object(12, "<</S 20 0 R /D /here>>")
        .object(20, "/GoTo")
        .object(21, "<</here [4 0 R /Fit]>>");
    pdf.xref_table("/Root 1 0 R");
    let out = extracted(&pdf.bytes, "2");
    let targets = link_targets(&out);
    assert_eq!(targets[0], (None, None));
    let Some(Object::Dict(action)) = &targets[1].1 else {
        panic!("{targets:?}");
    };
    assert_eq!(action.get(b"D"), Some(&fit(first_page(&out))));
}

#[test]
fn a_named_destination_that_names_itself_is_removed() {
    let link = "/Type /Annot /Subtype /Link /Rect [0 0 1 1]";
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R /Dests 7 0 R>>")
        .object(2, "<</Type /Pages /Kids [3 0 R] /Count 1>>")
        .object(3, "<</Type /Page /Parent 2 0 R /Annots [4 0 R 5 0 R]>>")
        .object(4, &format!("<<{link} /Dest /loop>>"))
        .object(5, &format!("<<{link} /A <</S /GoTo /D /list>>>>"))
        .object(
            7,
            "<</loop <</D <</Dest /loop>>>> /list [<</S /GoTo /D /list>>]>>",
        );
    pdf.xref_table("/Root 1 0 R");
    let out = extracted(&pdf.bytes, "1");
    assert_eq!(link_targets(&out), [(None, None), (None, None)]);
}

#[test]
fn the_same_input_gives_the_same_bytes() {
    let base = three_pages();
    assert_eq!(extracted(&base, "3,1"), extracted(&base, "3,1"));
    let b = two_linked_pages();
    let c = one_page();
    assert_eq!(merged(&[&base, &b, &c]), merged(&[&base, &b, &c]));
}

#[test]
fn a_merge_keeps_each_page_of_files_with_the_same_object_numbers() {
    let a = three_pages();
    let b = two_linked_pages();
    let out = merged(&[&a, &b]);
    assert_eq!(
        checked_contents(&out),
        [
            &b"(page one) Tj"[..],
            b"(page two) Tj",
            b"(page three) Tj",
            b"(b one) Tj",
            b"(b two) Tj"
        ]
    );
    assert_eq!(raw_contents(&out, 1), raw_contents(&a, 1));
    assert_eq!(raw_contents(&out, 4), raw_contents(&b, 1));

    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let pages = doc.pages().unwrap();
    assert_eq!(pages[3].get(b"MediaBox"), Some(&object("[0 0 200 200]")));
    assert_eq!(pages[3].get(b"Rotate"), None);
    let info = doc.get_object(doc.info().unwrap()).unwrap();
    assert_eq!(info.as_object(), Some(&object("<</Title (Three pages)>>")));
}

#[test]
fn a_merge_of_three_files_has_each_page_once_per_file() {
    let a = three_pages();
    let b = two_linked_pages();
    let out = merged(&[&a, &b, &a]);
    let contents = checked_contents(&out);
    assert_eq!(contents.len(), 8);
    assert_eq!(contents[..3], contents[5..]);
    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let pages = doc.pages().unwrap();
    let resources = |index: usize| pages[index].dict.get_ref(b"Resources").unwrap();
    assert_ne!(pages[0].r, pages[5].r);
    assert_ne!(resources(0), resources(5));
}

fn outline_items(doc: &CosDoc<'_>, first: ObjRef) -> Vec<(ObjRef, Dict)> {
    let mut items = Vec::new();
    let mut next = Some(first);
    while let Some(r) = next {
        let dict = doc.get_object(r).unwrap().dict().unwrap().clone();
        next = dict.get_ref(b"Next");
        items.push((r, dict));
    }
    items
}

fn title(dict: &Dict) -> &[u8] {
    &dict.get(b"Title").unwrap().as_string().unwrap().bytes
}

fn fit(page: ObjRef) -> Object {
    Object::Array(vec![Object::Ref(page), Object::Name("Fit".into())])
}

#[test]
fn a_merge_joins_the_top_level_outline_items_and_their_destinations() {
    let out = merged(&[&three_pages(), &two_linked_pages(), &one_page()]);
    assert_eq!(checked_contents(&out).len(), 6);
    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let pages: Vec<ObjRef> = doc.pages().unwrap().iter().map(|page| page.r).collect();
    let catalog = doc.get_object(doc.root().unwrap()).unwrap();
    let root_ref = catalog.dict().unwrap().get_ref(b"Outlines").unwrap();
    let root = doc.get_object(root_ref).unwrap().dict().unwrap().clone();
    assert_eq!(root.get_int(b"Count"), Some(4));

    let items = outline_items(&doc, root.get_ref(b"First").unwrap());
    let titles: Vec<&[u8]> = items.iter().map(|(_, dict)| title(dict)).collect();
    assert_eq!(titles, [&b"B first"[..], b"B second", b"C chapter"]);
    assert_eq!(root.get_ref(b"Last"), Some(items[2].0));
    for (at, (_, dict)) in items.iter().enumerate() {
        assert_eq!(dict.get_ref(b"Parent"), Some(root_ref));
        let prev = at.checked_sub(1).map(|prev| items[prev].0);
        assert_eq!(dict.get_ref(b"Prev"), prev);
    }
    assert_eq!(items[0].1.get(b"Dest"), Some(&fit(pages[3])));
    let action = items[1].1.get(b"A").unwrap().as_dict().unwrap();
    assert_eq!(action.get(b"D"), Some(&fit(pages[4])));
    assert_eq!(items[2].1.get(b"Dest"), Some(&fit(pages[5])));

    let child_ref = items[1].1.get_ref(b"First").unwrap();
    let child = doc.get_object(child_ref).unwrap().dict().unwrap().clone();
    assert_eq!(title(&child), b"B child");
    assert_eq!(child.get_ref(b"Parent"), Some(items[1].0));
    assert_eq!(
        child.get(b"Dest").unwrap().as_array().unwrap()[0],
        Object::Ref(pages[3])
    );

    let page = &doc.pages().unwrap()[4];
    let annot = page.dict.get(b"Annots").unwrap().as_array().unwrap()[0].clone();
    let annot = doc.resolve(&annot).unwrap().dict().unwrap().clone();
    assert_eq!(annot.get(b"Dest"), Some(&fit(pages[4])));
    assert_eq!(annot.get_ref(b"P"), Some(pages[4]));
}

#[test]
fn a_merge_with_no_page_is_refused() {
    let mut out = Vec::new();
    let error = merge_documents(&[], &CosLimits::default(), &mut out).unwrap_err();
    assert!(matches!(error, CosError::Pages(PageRangeError::Empty)));
    assert!(out.is_empty());
}

#[test]
fn a_loop_of_top_level_outline_items_is_a_cycle() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R /Outlines 5 0 R>>")
        .object(2, "<</Type /Pages /Kids [3 0 R] /Count 1>>")
        .object(3, "<</Type /Page /Parent 2 0 R>>")
        .object(5, "<</First 6 0 R>>")
        .object(6, "<</Title (a) /Next 7 0 R>>")
        .object(7, "<</Title (b) /Next 6 0 R>>");
    pdf.xref_table("/Root 1 0 R");
    let source = SliceSource(pdf.bytes.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let mut out = Vec::new();
    let error = merge_documents(&[&doc], &CosLimits::default(), &mut out).unwrap_err();
    assert!(matches!(error, CosError::Cycle(r) if r == ObjRef::new(6, 0)));
}

#[test]
fn a_cycle_of_object_references_is_copied_once() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [3 0 R] /Count 1>>")
        .object(3, "<</Type /Page /Parent 2 0 R /Resources 5 0 R>>")
        .object(5, "<</ProcSet [/PDF] /Next 6 0 R>>")
        .object(
            6,
            "<</Back 5 0 R /Me 6 0 R /Page 3 0 R /Up 2 0 R /Root 1 0 R>>",
        );
    pdf.xref_table("/Root 1 0 R");
    let out = extracted(&pdf.bytes, "1");
    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let page = &doc.pages().unwrap()[0];
    let first = page.dict.get_ref(b"Resources").unwrap();
    let resources = doc.get_object(first).unwrap().dict().unwrap().clone();
    let second = resources.get_ref(b"Next").unwrap();
    let other = doc.get_object(second).unwrap().dict().unwrap().clone();
    assert_eq!(other.get_ref(b"Back"), Some(first));
    assert_eq!(other.get_ref(b"Me"), Some(second));
    assert_eq!(other.get_ref(b"Page"), Some(page.r));
    let up = other.iter().find(|(key, _)| key.as_bytes() == b"Up");
    assert_eq!(up.map(|(_, value)| value), Some(&Object::Null));
    assert_eq!(other.get_ref(b"Root"), doc.root());
    assert_eq!(doc.trailer().get_int(b"Size"), Some(6));
}

#[test]
fn a_cyclic_page_tree_stops_each_new_file() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>")
        .object(2, "<</Type /Pages /Kids [3 0 R] /Count 1>>")
        .object(3, "<</Type /Pages /Kids [2 0 R] /Count 1>>");
    pdf.xref_table("/Root 1 0 R");
    let source = SliceSource(pdf.bytes.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let mut out = Vec::new();
    let error = extract_pages(&doc, &PageRange::all(), &mut out).unwrap_err();
    assert!(matches!(error, CosError::Cycle(_)), "{error:?}");
    let error = merge_documents(&[&doc], &CosLimits::default(), &mut out).unwrap_err();
    assert!(matches!(error, CosError::Cycle(_)), "{error:?}");
    assert!(out.is_empty());
}

fn merge_error(files: &[&[u8]], limits: &CosLimits) -> CosError {
    let sources: Vec<SliceSource<&[u8]>> = files.iter().map(|bytes| SliceSource(*bytes)).collect();
    let docs: Vec<CosDoc<'_>> = sources
        .iter()
        .map(|source| CosDoc::open(source, no_repair()).unwrap())
        .collect();
    let docs: Vec<&CosDoc<'_>> = docs.iter().collect();
    let mut out = Vec::new();
    let error = merge_documents(&docs, limits, &mut out).unwrap_err();
    assert!(out.is_empty(), "{} bytes before the error", out.len());
    error
}

#[test]
fn the_merge_limits_count_the_objects_and_the_bytes_of_all_files() {
    let a = three_pages();
    let b = two_linked_pages();
    let single = merged(&[&a]);
    let both = merged(&[&a, &b]);
    let objects = |bytes: &[u8]| {
        let source = SliceSource(bytes);
        let doc = CosDoc::open(&source, no_repair()).unwrap();
        doc.trailer().get_int(b"Size").unwrap() as u32
    };
    let limits = CosLimits {
        max_objects: objects(&single),
        max_output_len: single.len() as u64,
        ..CosLimits::default()
    };
    assert_eq!(merged_with(&[&a], &limits), single);
    let error = merge_error(
        &[&a, &b],
        &CosLimits {
            max_output_len: both.len() as u64,
            ..limits.clone()
        },
    );
    assert!(
        matches!(error, CosError::Limit(Limit::Objects)),
        "{error:?}"
    );
    let error = merge_error(
        &[&a, &b],
        &CosLimits {
            max_objects: objects(&both),
            ..limits
        },
    );
    assert!(
        matches!(error, CosError::Limit(Limit::OutputLen)),
        "{error:?}"
    );
}

#[test]
fn a_new_file_at_the_object_limit_opens_under_the_same_limits() {
    let a = three_pages();
    let source = SliceSource(merged(&[&a]));
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let entries = doc.trailer().get_int(b"Size").unwrap() as u32;
    for max_objects in [entries - 1, entries] {
        let limits = CosLimits {
            max_objects,
            ..no_repair()
        };
        let sources = [SliceSource(a.as_slice())];
        let docs = [CosDoc::open(&sources[0], CosLimits::default()).unwrap()];
        let mut out = Vec::new();
        match merge_documents(&[&docs[0]], &limits, &mut out) {
            Ok(()) => {
                let written = SliceSource(out.as_slice());
                let reopened = CosDoc::open(&written, limits.clone());
                assert!(reopened.is_ok(), "{max_objects}: {reopened:?}");
            }
            Err(error) => {
                assert!(
                    matches!(error, CosError::Limit(Limit::Objects)),
                    "{error:?}"
                );
                assert_eq!(max_objects, entries - 1);
            }
        }
    }
}

fn merged_with(files: &[&[u8]], limits: &CosLimits) -> Vec<u8> {
    let sources: Vec<SliceSource<&[u8]>> = files.iter().map(|bytes| SliceSource(*bytes)).collect();
    let docs: Vec<CosDoc<'_>> = sources
        .iter()
        .map(|source| CosDoc::open(source, no_repair()).unwrap())
        .collect();
    let docs: Vec<&CosDoc<'_>> = docs.iter().collect();
    let mut out = Vec::new();
    merge_documents(&docs, limits, &mut out).unwrap();
    out
}

#[test]
fn an_extract_above_the_output_limit_writes_no_byte() {
    let base = three_pages();
    let full = extracted(&base, "1-");
    let source = SliceSource(base.as_slice());
    let limits = |max_output_len| CosLimits {
        max_output_len,
        ..no_repair()
    };
    let doc = CosDoc::open(&source, limits(full.len() as u64)).unwrap();
    let mut out = Vec::new();
    extract_pages(&doc, &PageRange::all(), &mut out).unwrap();
    assert_eq!(out, full);
    let doc = CosDoc::open(&source, limits(full.len() as u64 - 1)).unwrap();
    let mut out = Vec::new();
    let error = extract_pages(&doc, &PageRange::all(), &mut out).unwrap_err();
    assert!(
        matches!(error, CosError::Limit(Limit::OutputLen)),
        "{error:?}"
    );
    assert!(out.is_empty());
}

#[test]
fn a_cancelled_token_stops_each_new_file_before_any_output() {
    let base = three_pages();
    let source = SliceSource(base.as_slice());
    let token = CancelToken::new();
    let cancelled = CosLimits {
        cancel: Some(token.clone()),
        ..no_repair()
    };
    let doc = CosDoc::open(&source, cancelled.clone()).unwrap();
    let free = CosDoc::open(&source, no_repair()).unwrap();
    token.cancel();
    let mut out = Vec::new();
    let results = [
        extract_pages(&doc, &PageRange::all(), &mut out),
        repair_document(&doc, &mut out),
        merge_documents(&[&free], &cancelled, &mut out),
    ];
    for result in results {
        assert!(matches!(result, Err(CosError::Cancelled)), "{result:?}");
    }
    assert!(out.is_empty());
}

fn replace_last(bytes: &mut Vec<u8>, from: &[u8], to: &[u8]) {
    let at = bytes
        .windows(from.len())
        .rposition(|window| window == from)
        .unwrap();
    bytes.splice(at..at + from.len(), to.iter().copied());
}

#[test]
fn a_repair_writes_a_file_that_opens_with_no_repair_scan() {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R /Extra 13 0 R>>")
        .object(
            2,
            "<</Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 50 50]>>",
        )
        .object(3, "<</Type /Page /Parent 2 0 R /Contents 4 0 R>>")
        .stream_with_length(4, "", "3", b"(repaired) Tj")
        .object(5, "(orphan)")
        .object(13, "<</A ]")
        .object(14, "<</Title (Damaged)>>");
    let xref = pdf.xref_table("/Root 1 0 R /Info 14 0 R /ID [<0102> <0304>]");
    let mut bytes = pdf.bytes;
    replace_last(
        &mut bytes,
        format!("startxref\n{xref}").as_bytes(),
        b"startxref\n7",
    );
    let source = SliceSource(bytes.as_slice());
    assert!(CosDoc::open(&source, no_repair()).is_err());
    let doc = CosDoc::open(&source, CosLimits::default()).unwrap();
    assert_eq!(doc.revisions()[0].xref, XrefKind::Repaired);
    let mut out = Vec::new();
    repair_document(&doc, &mut out).unwrap();

    assert_eq!(checked_contents(&out), [b"(repaired) Tj"]);
    assert!(!contains(&out, b"orphan"));
    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let catalog = doc.get_object(doc.root().unwrap()).unwrap();
    let extra = catalog.dict().unwrap().get_ref(b"Extra").unwrap();
    assert_eq!(
        doc.get_object(extra).unwrap(),
        Indirect::Object(Object::Null)
    );
    let info = doc.get_object(doc.info().unwrap()).unwrap();
    assert_eq!(info.as_object(), Some(&object("<</Title (Damaged)>>")));
    let (first, second) = doc.id().unwrap();
    assert_eq!(first, &PdfString::hex(vec![1, 2]));
    assert_eq!(second.bytes.len(), 16);
}

#[test]
fn a_repair_of_a_file_with_no_xref_and_no_trailer_finds_its_catalog() {
    let mut bytes = three_pages();
    let xref = bytes
        .windows(5)
        .position(|window| window == b"xref\n")
        .unwrap();
    bytes.truncate(xref);
    let source = SliceSource(bytes.as_slice());
    let doc = CosDoc::open(&source, CosLimits::default()).unwrap();
    let mut out = Vec::new();
    repair_document(&doc, &mut out).unwrap();
    assert_eq!(
        checked_contents(&out),
        [&b"(page one) Tj"[..], b"(page two) Tj", b"(page three) Tj"]
    );
    assert_eq!(raw_contents(&out, 1), raw_contents(&three_pages(), 1));
}

fn form_pages(font: &str, base_font: &str) -> Vec<u8> {
    let mut pdf = Pdf::new();
    pdf.object(
        1,
        &format!(
            "<</Type /Catalog /Pages 2 0 R /AcroForm <</Fields [10 0 R 15 0 R] \
             /DR <</Font <</{font} 16 0 R>>>> /DA (/{font} 0 Tf 0 g) /Q 1 \
             /NeedAppearances true /SigFlags 1>>>>"
        ),
    )
    .object(
        2,
        "<</Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 100 100]>>",
    )
    .object(3, "<</Type /Page /Parent 2 0 R /Annots [11 0 R]>>")
    .object(4, "<</Type /Page /Parent 2 0 R /Annots [12 0 R 15 0 R]>>")
    .object(10, "<</FT /Tx /T (name) /Kids [11 0 R 12 0 R]>>")
    .object(
        11,
        "<</Subtype /Widget /Rect [0 0 10 10] /Parent 10 0 R /AP <</N 13 0 R>>>>",
    )
    .object(
        12,
        "<</Subtype /Widget /Rect [0 0 10 10] /Parent 10 0 R /AP <</N 14 0 R>>>>",
    )
    .stream(13, "/Subtype /Form /BBox [0 0 10 10]", b"(widget one) Tj")
    .stream(14, "/Subtype /Form /BBox [0 0 10 10]", b"(widget two) Tj")
    .object(
        15,
        "<</FT /Btn /T (box) /Subtype /Widget /Rect [0 0 5 5] /AP <</N 17 0 R>>>>",
    )
    .object(
        16,
        &format!("<</Type /Font /Subtype /Type1 /BaseFont /{base_font}>>"),
    )
    .stream(17, "/Subtype /Form /BBox [0 0 5 5]", b"(box) Tj");
    pdf.xref_table("/Root 1 0 R");
    pdf.bytes
}

fn resolved_dict(doc: &CosDoc<'_>, value: &Object) -> Dict {
    doc.resolve(value).unwrap().dict().unwrap().clone()
}

fn acro_form(doc: &CosDoc<'_>) -> Dict {
    let catalog = doc.get_object(doc.root().unwrap()).unwrap();
    resolved_dict(doc, catalog.dict().unwrap().get(b"AcroForm").unwrap())
}

fn text(value: &str) -> Object {
    Object::String(PdfString::literal(value.as_bytes().to_vec()))
}

fn field_titles(doc: &CosDoc<'_>, form: &Dict) -> Vec<Vec<u8>> {
    let fields = form.get(b"Fields").unwrap().as_array().unwrap();
    fields
        .iter()
        .map(|field| {
            let field = resolved_dict(doc, field);
            field.get(b"T").unwrap().as_string().unwrap().bytes.clone()
        })
        .collect()
}

#[test]
fn a_widget_of_a_page_that_is_not_selected_leaves_its_field() {
    let out = extracted(&form_pages("Helv", "Helvetica"), "1");
    assert!(contains(&out, b"widget one"));
    assert!(!contains(&out, b"widget two"));
    assert!(!contains(&out, b"(box) Tj"));

    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let page = &doc.pages().unwrap()[0];
    let widget = page.dict.get(b"Annots").unwrap().as_array().unwrap()[0].clone();
    let field = doc.get_object(resolved_dict(&doc, &widget).get_ref(b"Parent").unwrap());
    let kids = field.unwrap().dict().unwrap().get(b"Kids").cloned();
    assert_eq!(kids, Some(Object::Array(vec![widget])));
}

#[test]
fn an_extract_keeps_the_form_of_the_fields_that_it_keeps() {
    let base = form_pages("Helv", "Helvetica");
    let out = extracted(&base, "1");
    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let form = acro_form(&doc);
    assert_eq!(field_titles(&doc, &form), [b"name".to_vec()]);
    assert_eq!(form.get(b"DA"), Some(&text("/Helv 0 Tf 0 g")));
    assert_eq!(form.get(b"Q"), Some(&Object::Int(1)));
    assert_eq!(form.get(b"NeedAppearances"), Some(&Object::Bool(true)));
    assert_eq!(form.get(b"SigFlags"), Some(&Object::Int(1)));
    let fonts = resolved_dict(&doc, form.get(b"DR").unwrap());
    let fonts = resolved_dict(&doc, fonts.get(b"Font").unwrap());
    let font = resolved_dict(&doc, fonts.get(b"Helv").unwrap());
    assert!(font.has_name(b"BaseFont", b"Helvetica"));

    let out = extracted(&base, "2");
    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let form = acro_form(&doc);
    assert_eq!(
        field_titles(&doc, &form),
        [b"name".to_vec(), b"box".to_vec()]
    );
}

#[test]
fn a_merge_keeps_the_form_fields_of_each_file() {
    let a = form_pages("Helv", "Helvetica");
    let b = form_pages("Cour", "Courier");
    let out = merged(&[&a, &three_pages(), &b]);
    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let form = acro_form(&doc);
    assert_eq!(
        field_titles(&doc, &form),
        [
            b"name".to_vec(),
            b"box".to_vec(),
            b"name".to_vec(),
            b"box".to_vec()
        ]
    );
    assert_eq!(form.get(b"DA"), Some(&text("/Helv 0 Tf 0 g")));
    let fields = form.get(b"Fields").unwrap().as_array().unwrap();
    let appearances: Vec<Option<Object>> = fields
        .iter()
        .map(|field| resolved_dict(&doc, field).get(b"DA").cloned())
        .collect();
    assert_eq!(
        appearances,
        [
            None,
            None,
            Some(text("/Cour 0 Tf 0 g")),
            Some(text("/Cour 0 Tf 0 g"))
        ]
    );
    let fonts = resolved_dict(&doc, form.get(b"DR").unwrap());
    let fonts = resolved_dict(&doc, fonts.get(b"Font").unwrap());
    for (name, base_font) in [(&b"Helv"[..], &b"Helvetica"[..]), (b"Cour", b"Courier")] {
        let font = resolved_dict(&doc, fonts.get(name).unwrap());
        assert!(font.has_name(b"BaseFont", base_font));
    }
}

#[test]
fn a_new_file_takes_the_catalog_version_when_it_is_later() {
    for (declared, header) in [
        ("/Version /2.0", &b"%PDF-2.0\n"[..]),
        ("/Version /1.4", b"%PDF-1.7\n"),
        ("", b"%PDF-1.7\n"),
    ] {
        let mut pdf = Pdf::new();
        pdf.object(1, &format!("<</Type /Catalog /Pages 2 0 R {declared}>>"))
            .object(2, "<</Type /Pages /Kids [3 0 R] /Count 1>>")
            .object(3, "<</Type /Page /Parent 2 0 R>>");
        pdf.xref_table("/Root 1 0 R");
        assert!(pdf.bytes.starts_with(b"%PDF-1.7\n"));
        let out = extracted(&pdf.bytes, "1");
        assert!(out.starts_with(header), "{declared}");
        let merged = merged(&[&pdf.bytes, &three_pages()]);
        assert!(merged.starts_with(header), "{declared}");
    }
}

#[test]
fn the_merge_limits_stop_the_page_walk_of_each_file() {
    let a = three_pages();
    let token = CancelToken::new();
    token.cancel();
    let limits = CosLimits {
        cancel: Some(token),
        ..CosLimits::default()
    };
    assert!(matches!(merge_error(&[&a], &limits), CosError::Cancelled));
    let shallow = CosLimits {
        max_depth: 1,
        ..CosLimits::default()
    };
    assert!(matches!(
        merge_error(&[&a], &shallow),
        CosError::Limit(Limit::Depth)
    ));
}

fn layered_pages() -> Vec<u8> {
    let mut pdf = Pdf::new();
    pdf.object(
        1,
        "<</Type /Catalog /Pages 2 0 R /OCProperties <</OCGs [10 0 R 11 0 R 12 0 R] \
         /D <</OFF [11 0 R] /Order [10 0 R [(Group) 11 0 R 12 0 R]] \
         /RBGroups [[10 0 R 11 0 R]] /Locked [12 0 R]>> /Configs [13 0 R 14 0 R]>>>>",
    )
    .object(2, "<</Type /Pages /Kids [3 0 R 4 0 R] /Count 2>>")
    .object(
        3,
        "<</Type /Page /Parent 2 0 R /Contents 5 0 R \
         /Resources <</Properties <</oc1 10 0 R /oc2 11 0 R>>>>>>",
    )
    .object(
        4,
        "<</Type /Page /Parent 2 0 R /Contents 6 0 R \
         /Resources <</Properties <</oc3 12 0 R>>>>>>",
    )
    .stream(
        5,
        "",
        b"/OC /oc1 BDC (shown) Tj EMC /OC /oc2 BDC (hidden) Tj EMC",
    )
    .stream(6, "", b"/OC /oc3 BDC (third) Tj EMC")
    .object(10, "<</Type /OCG /Name (Shown)>>")
    .object(11, "<</Type /OCG /Name (Hidden)>>")
    .object(12, "<</Type /OCG /Name (Third)>>")
    .object(13, "<</Name (Third only) /BaseState /OFF /ON [12 0 R]>>")
    .object(14, "<</Name (All but hidden) /OFF [11 0 R]>>");
    pdf.xref_table("/Root 1 0 R");
    pdf.bytes
}

fn other_layered_page() -> Vec<u8> {
    let mut pdf = Pdf::new();
    pdf.object(
        1,
        "<</Type /Catalog /Pages 2 0 R /OCProperties <</OCGs [10 0 R 11 0 R] \
         /D <</BaseState /OFF /ON [10 0 R]>>>>>>",
    )
    .object(2, "<</Type /Pages /Kids [3 0 R] /Count 1>>")
    .object(
        3,
        "<</Type /Page /Parent 2 0 R /Resources <</Properties <</a 10 0 R /b 11 0 R>>>>>>",
    )
    .object(10, "<</Type /OCG /Name (B on)>>")
    .object(11, "<</Type /OCG /Name (B off)>>");
    pdf.xref_table("/Root 1 0 R");
    pdf.bytes
}

fn optional_content(doc: &CosDoc<'_>) -> Dict {
    let catalog = doc.get_object(doc.root().unwrap()).unwrap();
    resolved_dict(doc, catalog.dict().unwrap().get(b"OCProperties").unwrap())
}

fn layer_name(doc: &CosDoc<'_>, layer: &Object) -> Vec<u8> {
    let layer = resolved_dict(doc, layer);
    layer
        .get(b"Name")
        .unwrap()
        .as_string()
        .unwrap()
        .bytes
        .clone()
}

fn layer_states(doc: &CosDoc<'_>, config: &Dict) -> Vec<(Vec<u8>, Option<bool>)> {
    let list = |key: &[u8]| match config.get(key) {
        Some(list) => doc
            .resolve(list)
            .unwrap()
            .as_object()
            .unwrap()
            .as_array()
            .unwrap()
            .to_vec(),
        None => Vec::new(),
    };
    let base = match config.get_name(b"BaseState").map(|name| name.as_bytes()) {
        Some(b"OFF") => Some(false),
        Some(b"Unchanged") => None,
        _ => Some(true),
    };
    let (on, off) = (list(b"ON"), list(b"OFF"));
    let properties = optional_content(doc);
    let layers = properties.get(b"OCGs").unwrap().as_array().unwrap();
    layers
        .iter()
        .map(|layer| {
            let state = if off.contains(layer) {
                Some(false)
            } else if on.contains(layer) {
                Some(true)
            } else {
                base
            };
            (layer_name(doc, layer), state)
        })
        .collect()
}

fn default_states(bytes: &[u8]) -> Vec<(Vec<u8>, Option<bool>)> {
    let source = SliceSource(bytes);
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let config = resolved_dict(&doc, optional_content(&doc).get(b"D").unwrap());
    layer_states(&doc, &config)
}

fn states(expected: &[(&str, Option<bool>)]) -> Vec<(Vec<u8>, Option<bool>)> {
    expected
        .iter()
        .map(|(name, state)| (name.as_bytes().to_vec(), *state))
        .collect()
}

#[test]
fn an_extract_keeps_a_layer_that_is_off_by_default_off() {
    let base = layered_pages();
    let out = extracted(&base, "1");
    assert_eq!(
        default_states(&out),
        states(&[("Shown", Some(true)), ("Hidden", Some(false))])
    );

    let out = extracted(&base, "1-");
    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let properties = optional_content(&doc);
    let config = resolved_dict(&doc, properties.get(b"D").unwrap());
    assert_eq!(
        layer_states(&doc, &config),
        states(&[
            ("Shown", Some(true)),
            ("Hidden", Some(false)),
            ("Third", Some(true))
        ])
    );
    let names = |key: &[u8]| -> Vec<Vec<u8>> {
        let items = config.get(key).unwrap().as_array().unwrap();
        items.iter().map(|item| layer_name(&doc, item)).collect()
    };
    assert_eq!(names(b"Locked"), [b"Third".to_vec()]);
    let order = config.get(b"Order").unwrap().as_array().unwrap();
    assert_eq!(layer_name(&doc, &order[0]), b"Shown");
    let group = order[1].as_array().unwrap();
    assert_eq!(group[0], text("Group"));
    assert_eq!(layer_name(&doc, &group[2]), b"Third");
    let radio = config.get(b"RBGroups").unwrap().as_array().unwrap();
    let radio: Vec<Vec<u8>> = radio[0]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| layer_name(&doc, item))
        .collect();
    assert_eq!(radio, [b"Shown".to_vec(), b"Hidden".to_vec()]);
    let configs = properties.get(b"Configs").unwrap().as_array().unwrap();
    let alternate = resolved_dict(&doc, &configs[0]);
    assert_eq!(alternate.get(b"Name"), Some(&text("Third only")));
    assert_eq!(
        layer_states(&doc, &alternate),
        states(&[
            ("Shown", Some(false)),
            ("Hidden", Some(false)),
            ("Third", Some(true))
        ])
    );
}

#[test]
fn an_alternate_configuration_with_no_base_state_turns_on_the_layers_that_it_does_not_list() {
    let out = extracted(&layered_pages(), "1-");
    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let properties = optional_content(&doc);
    let configs = properties.get(b"Configs").unwrap().as_array().unwrap();
    let alternate = resolved_dict(&doc, &configs[1]);
    assert_eq!(alternate.get(b"Name"), Some(&text("All but hidden")));
    assert_eq!(
        layer_states(&doc, &alternate),
        states(&[
            ("Shown", Some(true)),
            ("Hidden", Some(false)),
            ("Third", Some(true))
        ])
    );
}

#[test]
fn a_merge_keeps_each_layer_that_is_off_by_default_off() {
    let out = merged(&[&layered_pages(), &three_pages(), &other_layered_page()]);
    assert_eq!(
        default_states(&out),
        states(&[
            ("Shown", Some(true)),
            ("Hidden", Some(false)),
            ("Third", Some(true)),
            ("B on", Some(true)),
            ("B off", Some(false)),
        ])
    );
}

fn outlined_page(items: &[(u32, &str)]) -> Vec<u8> {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R /Outlines 5 0 R>>")
        .object(2, "<</Type /Pages /Kids [3 0 R] /Count 1>>")
        .object(3, "<</Type /Page /Parent 2 0 R>>");
    for (num, body) in items {
        pdf.object(*num, body);
    }
    pdf.xref_table("/Root 1 0 R");
    pdf.bytes
}

#[test]
fn a_loop_of_outline_items_below_the_top_level_is_a_cycle() {
    for child in [
        "<</Title (child) /Parent 6 0 R /Next 7 0 R>>",
        "<</Title (child) /Parent 6 0 R /First 6 0 R /Last 6 0 R /Count 1>>",
    ] {
        let bytes = outlined_page(&[
            (5, "<</First 6 0 R /Last 6 0 R /Count 2>>"),
            (
                6,
                "<</Title (top) /Parent 5 0 R /First 7 0 R /Last 7 0 R /Count 1>>",
            ),
            (7, child),
        ]);
        let error = merge_error(&[&bytes], &CosLimits::default());
        assert!(matches!(error, CosError::Cycle(_)), "{child}: {error:?}");
    }
}

#[test]
fn a_merge_counts_the_open_outline_items_of_each_level() {
    let bytes = outlined_page(&[
        (5, "<</First 6 0 R /Last 6 0 R /Count 1>>"),
        (6, "<</Title (top) /First 7 0 R /Last 8 0 R /Count 99>>"),
        (7, "<</Title (a) /Parent 6 0 R /Next 8 0 R>>"),
        (
            8,
            "<</Title (b) /Parent 6 0 R /Prev 7 0 R /First 9 0 R /Last 9 0 R /Count -5>>",
        ),
        (9, "<</Title (c) /Parent 8 0 R>>"),
    ]);
    let out = merged(&[&bytes]);
    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let catalog = doc.get_object(doc.root().unwrap()).unwrap();
    let root_ref = catalog.dict().unwrap().get_ref(b"Outlines").unwrap();
    let root = doc.get_object(root_ref).unwrap().dict().unwrap().clone();
    assert_eq!(root.get_int(b"Count"), Some(3));

    let top = outline_items(&doc, root.get_ref(b"First").unwrap());
    assert_eq!(top.len(), 1);
    let (top_ref, top) = &top[0];
    assert_eq!(top.get_int(b"Count"), Some(2));
    let children = outline_items(&doc, top.get_ref(b"First").unwrap());
    let titles: Vec<&[u8]> = children.iter().map(|(_, dict)| title(dict)).collect();
    assert_eq!(titles, [&b"a"[..], b"b"]);
    assert_eq!(top.get_ref(b"Last"), Some(children[1].0));
    for (at, (_, child)) in children.iter().enumerate() {
        assert_eq!(child.get_ref(b"Parent"), Some(*top_ref));
        assert_eq!(
            child.get_ref(b"Prev"),
            at.checked_sub(1).map(|prev| children[prev].0)
        );
    }
    let (b_ref, b) = &children[1];
    assert_eq!(b.get_int(b"Count"), Some(-1));
    let grandchildren = outline_items(&doc, b.get_ref(b"First").unwrap());
    assert_eq!(grandchildren.len(), 1);
    assert_eq!(grandchildren[0].1.get_ref(b"Parent"), Some(*b_ref));
    assert_eq!(b.get_ref(b"Last"), Some(grandchildren[0].0));
}
