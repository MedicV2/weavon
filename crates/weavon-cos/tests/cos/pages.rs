use weavon_core::CancelToken;
use weavon_core::byte_source::SliceSource;
use weavon_cos::{
    CosDoc, CosError, CosLimits, Limit, ObjRef, Object, PageRange, PageRangeError, parse_object,
};

use crate::common::{Pdf, all_contents, no_repair, three_pages};

fn object(text: &str) -> Object {
    parse_object(text.as_bytes(), &CosLimits::default()).unwrap()
}

#[test]
fn the_pages_come_in_order_with_their_inherited_attributes() {
    let bytes = three_pages();
    let source = SliceSource(bytes.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let pages = doc.pages().unwrap();

    let refs: Vec<ObjRef> = pages.iter().map(|page| page.r).collect();
    assert_eq!(refs, [3, 4, 5].map(|num| ObjRef::new(num, 0)));
    assert_eq!(
        all_contents(&doc),
        [&b"(page one) Tj"[..], b"(page two) Tj", b"(page three) Tj"]
    );
    let rotate: Vec<Option<&Object>> = pages.iter().map(|page| page.get(b"Rotate")).collect();
    assert_eq!(
        rotate,
        [
            Some(&Object::Int(90)),
            Some(&Object::Int(180)),
            Some(&Object::Int(180))
        ]
    );
    assert_eq!(pages[0].get(b"MediaBox"), Some(&object("[0 0 612 792]")));
    assert_eq!(pages[2].get(b"MediaBox"), Some(&object("[0 0 100 100]")));
    assert_eq!(
        pages[0].get(b"Resources"),
        Some(&Object::Ref(ObjRef::new(9, 0)))
    );
    assert_eq!(pages[2].inherited(b"Resources"), None);
}

#[test]
fn an_explicit_null_takes_the_value_of_the_ancestor() {
    let bytes = three_pages();
    let source = SliceSource(bytes.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let page = &doc.pages().unwrap()[1];

    assert_eq!(
        page.dict
            .iter()
            .find(|(key, _)| key.as_bytes() == b"Rotate")
            .map(|(_, value)| value),
        Some(&Object::Null)
    );
    assert_eq!(page.inherited(b"Rotate"), Some(&Object::Int(180)));
    let materialized = page.materialized();
    assert_eq!(materialized.get(b"Rotate"), Some(&Object::Int(180)));
    assert_eq!(
        materialized.get(b"MediaBox"),
        Some(&object("[0 0 612 792]"))
    );
    assert_eq!(materialized.get_ref(b"Parent"), Some(ObjRef::new(11, 0)));
}

fn tree(kids: &[(u32, &str)]) -> Vec<u8> {
    let mut pdf = Pdf::new();
    pdf.object(1, "<</Type /Catalog /Pages 2 0 R>>");
    for (num, body) in kids {
        pdf.object(*num, body);
    }
    pdf.xref_table("/Root 1 0 R");
    pdf.bytes
}

fn pages_of(bytes: &[u8], limits: CosLimits) -> Result<usize, CosError> {
    let source = SliceSource(bytes);
    let doc = CosDoc::open(&source, limits).unwrap();
    doc.pages().map(|pages| pages.len())
}

#[test]
fn a_page_tree_that_contains_itself_is_a_cycle() {
    let bytes = tree(&[
        (2, "<</Type /Pages /Kids [3 0 R] /Count 1>>"),
        (3, "<</Type /Pages /Kids [2 0 R] /Count 1>>"),
    ]);
    assert!(matches!(
        pages_of(&bytes, no_repair()),
        Err(CosError::Cycle(r)) if r == ObjRef::new(2, 0)
    ));
}

#[test]
fn a_page_that_occurs_two_times_is_malformed() {
    let bytes = tree(&[
        (2, "<</Type /Pages /Kids [3 0 R 3 0 R] /Count 2>>"),
        (3, "<</Type /Page /Parent 2 0 R>>"),
    ]);
    assert!(matches!(
        pages_of(&bytes, no_repair()),
        Err(CosError::Malformed { .. })
    ));
}

#[test]
fn a_kid_that_is_not_a_dictionary_is_malformed() {
    for kids in ["[3 0 R]", "[<</Type /Page>>]", "7"] {
        let bytes = tree(&[
            (2, &format!("<</Type /Pages /Kids {kids} /Count 1>>")),
            (3, "(text)"),
        ]);
        assert!(
            matches!(
                pages_of(&bytes, no_repair()),
                Err(CosError::Malformed { .. })
            ),
            "{kids}"
        );
    }
}

#[test]
fn a_deep_page_tree_stops_at_the_depth_limit() {
    let bytes = tree(&[
        (2, "<</Type /Pages /Kids [3 0 R] /Count 1>>"),
        (3, "<</Type /Pages /Kids [4 0 R] /Count 1>>"),
        (4, "<</Type /Page>>"),
    ]);
    let limits = |max_depth| CosLimits {
        max_depth,
        ..no_repair()
    };
    assert_eq!(pages_of(&bytes, limits(3)).unwrap(), 1);
    assert!(matches!(
        pages_of(&bytes, limits(2)),
        Err(CosError::Limit(Limit::Depth))
    ));
}

#[test]
fn a_node_with_no_type_and_kids_is_a_node() {
    let bytes = tree(&[
        (2, "<</Kids [3 0 R 4 0 R] /Count 2>>"),
        (3, "<</Type /Page /Contents 5 0 R>>"),
        (4, "<</Type /Page>>"),
    ]);
    assert_eq!(pages_of(&bytes, no_repair()).unwrap(), 2);
}

fn is_malformed(bytes: &[u8]) -> bool {
    matches!(
        pages_of(bytes, no_repair()),
        Err(CosError::Malformed { .. })
    )
}

#[test]
fn a_kid_that_is_not_a_page_or_a_node_is_malformed() {
    for kid in [
        "<</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>",
        "<</Contents 5 0 R>>",
    ] {
        let bytes = tree(&[(2, "<</Type /Pages /Kids [3 0 R] /Count 1>>"), (3, kid)]);
        assert!(is_malformed(&bytes), "{kid}");
    }
}

#[test]
fn a_node_with_no_kids_array_is_malformed() {
    let bytes = tree(&[(2, "<</Type /Pages /Count 0>>")]);
    assert!(is_malformed(&bytes));
}

#[test]
fn a_count_that_does_not_match_the_pages_of_its_node_is_malformed() {
    let pages = [
        (3, "<</Type /Page /Parent 5 0 R>>"),
        (4, "<</Type /Page /Parent 5 0 R>>"),
        (6, "2"),
    ];
    for (root, node, valid) in [
        ("/Count 2", "/Count 2", true),
        ("/Count 6 0 R", "/Count 6 0 R", true),
        ("/Count 3", "/Count 2", false),
        ("/Count 2", "/Count 1", false),
        ("", "/Count 2", false),
        ("/Count 2", "/Count (2)", false),
    ] {
        let mut kids = vec![
            (2, format!("<</Type /Pages /Kids [5 0 R] {root}>>")),
            (
                5,
                format!("<</Type /Pages /Parent 2 0 R /Kids [3 0 R 4 0 R] {node}>>"),
            ),
        ];
        kids.extend(pages.map(|(num, body)| (num, body.to_string())));
        let kids: Vec<(u32, &str)> = kids
            .iter()
            .map(|(num, body)| (*num, body.as_str()))
            .collect();
        let bytes = tree(&kids);
        if valid {
            assert_eq!(pages_of(&bytes, no_repair()).unwrap(), 2, "{root} {node}");
        } else {
            assert!(is_malformed(&bytes), "{root} {node}");
        }
    }
}

#[test]
fn an_indirect_null_takes_the_value_of_the_ancestor() {
    let bytes = tree(&[
        (
            2,
            "<</Type /Pages /Kids [11 0 R] /Count 1 /Rotate 90 /MediaBox [0 0 50 50] \
             /CropBox [0 0 40 40]>>",
        ),
        (
            11,
            "<</Type /Pages /Parent 2 0 R /Kids [3 0 R] /Count 1 /CropBox 7 0 R>>",
        ),
        (
            3,
            "<</Type /Page /Parent 11 0 R /Rotate 7 0 R /MediaBox 8 0 R /Resources 9 0 R>>",
        ),
        (7, "null"),
        (9, "<</ProcSet [/PDF]>>"),
    ]);
    let source = SliceSource(bytes.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let page = &doc.pages().unwrap()[0];
    assert_eq!(page.get(b"Rotate"), Some(&Object::Int(90)));
    assert_eq!(page.get(b"MediaBox"), Some(&object("[0 0 50 50]")));
    assert_eq!(page.get(b"CropBox"), Some(&object("[0 0 40 40]")));
    assert_eq!(page.get(b"Resources"), Some(&object("9 0 R")));
    let materialized = page.materialized();
    assert_eq!(materialized.get(b"Rotate"), Some(&Object::Int(90)));
    assert_eq!(materialized.get(b"MediaBox"), Some(&object("[0 0 50 50]")));
    assert_eq!(materialized.get(b"CropBox"), Some(&object("[0 0 40 40]")));
}

#[test]
fn an_indirect_null_with_no_ancestor_value_is_absent() {
    let bytes = tree(&[
        (2, "<</Type /Pages /Kids [3 0 R] /Count 1>>"),
        (3, "<</Type /Page /Parent 2 0 R /Rotate 7 0 R>>"),
        (7, "null"),
    ]);
    let source = SliceSource(bytes.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    assert_eq!(doc.pages().unwrap()[0].get(b"Rotate"), None);
}

#[test]
fn a_cancelled_token_stops_the_page_walk() {
    let bytes = three_pages();
    let source = SliceSource(bytes.as_slice());
    let token = CancelToken::new();
    let limits = CosLimits {
        cancel: Some(token.clone()),
        ..no_repair()
    };
    let doc = CosDoc::open(&source, limits).unwrap();
    token.cancel();
    assert!(matches!(doc.pages(), Err(CosError::Cancelled)));
}

fn parse(text: &str) -> Result<PageRange, PageRangeError> {
    text.parse()
}

#[test]
fn a_page_list_keeps_its_order() {
    let cases: [(&str, &[usize]); 6] = [
        ("1", &[0]),
        ("2-4", &[1, 2, 3]),
        ("5,1,3", &[4, 0, 2]),
        ("8-", &[7, 8, 9]),
        (" 3 - 4 , 1 ", &[2, 3, 0]),
        ("10-10", &[9]),
    ];
    for (text, expected) in cases {
        assert_eq!(
            parse(text).unwrap().resolve(10).unwrap(),
            expected,
            "{text}"
        );
    }
    assert_eq!(PageRange::all().resolve(3).unwrap(), [0, 1, 2]);
}

#[test]
fn a_page_list_with_bad_text_is_refused() {
    let cases = [
        ("", PageRangeError::Empty),
        (" ", PageRangeError::Empty),
        ("0", PageRangeError::Zero),
        ("2,0-3", PageRangeError::Zero),
        ("4-2", PageRangeError::Reversed { first: 4, last: 2 }),
        ("a", PageRangeError::Syntax(0)),
        ("1,,2", PageRangeError::Syntax(2)),
        ("1-2-3", PageRangeError::Syntax(2)),
        ("-3", PageRangeError::Syntax(0)),
        ("+3", PageRangeError::Syntax(0)),
        ("99999999999999999999999", PageRangeError::Syntax(0)),
    ];
    for (text, error) in cases {
        assert_eq!(parse(text), Err(error), "{text:?}");
    }
}

#[test]
fn a_page_list_that_does_not_fit_the_document_is_refused() {
    let out_of_range = |page| PageRangeError::OutOfRange { page, count: 3 };
    let cases = [
        ("4", out_of_range(4)),
        ("2-9", out_of_range(9)),
        ("5-", out_of_range(5)),
        ("1-3,2", PageRangeError::Duplicate(2)),
        ("2,2", PageRangeError::Duplicate(2)),
        ("3-,3", PageRangeError::Duplicate(3)),
    ];
    for (text, error) in cases {
        assert_eq!(parse(text).unwrap().resolve(3), Err(error), "{text}");
    }
    assert_eq!(parse("1").unwrap().resolve(0), Err(PageRangeError::Empty));
}

#[test]
fn a_page_list_resolves_against_the_largest_page_count() {
    assert_eq!(parse("1").unwrap().resolve(usize::MAX), Ok(vec![0]));
    assert_eq!(
        parse("3,1,3").unwrap().resolve(usize::MAX),
        Err(PageRangeError::Duplicate(3))
    );
}
