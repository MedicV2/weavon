use weavon_core::byte_source::SliceSource;
use weavon_cos::{
    CosDoc, CosError, CosLimits, Dict, Limit, Object, extract_pages, merge_documents, reorder_pages,
};

use crate::common::{Pdf, contains, no_repair};
use crate::poppler;

fn tagged(lang: &str, role: &str, class: &str) -> Pdf {
    let mut pdf = Pdf::new();
    pdf.object(1, &format!("<</Type /Catalog /Pages 2 0 R /Lang ({lang}) /MarkInfo <</Marked true>> /StructTreeRoot 8 0 R>>"))
        .object(2, "<</Type /Pages /Count 2 /Kids [3 0 R 4 0 R] /MediaBox [0 0 200 200] /Resources <</Font <</F 7 0 R>>>>>>")
        .object(3, "<</Type /Page /Parent 2 0 R /StructParents 8 /Contents 5 0 R /Annots [12 0 R]>>")
        .object(4, "<</Type /Page /Parent 2 0 R /StructParents 3 /Contents 6 0 R>>")
        .stream(5, "", b"/P <</MCID 0>> BDC BT /F 12 Tf 20 100 Td (First) Tj ET EMC")
        .stream(6, "", b"/P <</MCID 1>> BDC BT /F 12 Tf 20 100 Td (Second) Tj ET EMC")
        .object(7, "<</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>")
        .object(8, &root(&format!("/Para /{role}"), class))
        .object(9, "<</Type /StructElem /S /Document /P 8 0 R /K [10 0 R 11 0 R]>>")
        .object(10, "<</Type /StructElem /P 9 0 R /S /Link /Pg 3 0 R /ID (a) /K [0 <</Type /OBJR /Obj 12 0 R>>]>>")
        .object(11, "<</Type /StructElem /P 9 0 R /S /Para /C [/Style 1] /A <</O /Table /Headers [(a)]>> /ID (b) /K <</Type /MCR /Pg 4 0 R /MCID 1>>>>")
        .object(12, "<</Type /Annot /Subtype /Link /P 3 0 R /Rect [20 100 60 112] /StructParent 9 /Contents (First link)>>")
        .object(13, "<</Kids [14 0 R]>>")
        .object(14, "<</Limits [3 9] /Nums [3 [null 11 0 R] 8 [10 0 R] 9 10 0 R]>>");
    pdf
}

fn root(roles: &str, class: &str) -> String {
    format!(
        "<</Type /StructTreeRoot /K 9 0 R /ParentTree 13 0 R /ParentTreeNextKey 10 /IDTree <</Names [(a) 10 0 R (b) 11 0 R]>> /RoleMap <<{roles}>> /ClassMap <</Style <</O /Layout /TextAlign /{class}>>>>>>"
    )
}

fn merge(pdfs: [Pdf; 2]) -> Vec<u8> {
    let sources = pdfs.map(|mut pdf| {
        pdf.xref_table("/Root 1 0 R");
        SliceSource(pdf.bytes)
    });
    let docs = sources
        .each_ref()
        .map(|source| CosDoc::open(source, no_repair()).unwrap());
    let mut out = Vec::new();
    merge_documents(&docs.each_ref(), &no_repair(), &mut out).unwrap();
    out
}

fn catalog(doc: &CosDoc<'_>) -> Dict {
    dict(doc, &Object::Ref(doc.root().unwrap()))
}

fn struct_root(doc: &CosDoc<'_>) -> Dict {
    dict(doc, catalog(doc).get(b"StructTreeRoot").unwrap())
}

fn parts(doc: &CosDoc<'_>) -> Vec<Dict> {
    let document = dict(doc, &children(&struct_root(doc))[0]);
    children(&document)
        .iter()
        .map(|part| dict(doc, part))
        .collect()
}

fn dict(doc: &CosDoc<'_>, value: &Object) -> Dict {
    doc.resolve(value).unwrap().dict().unwrap().clone()
}

fn children(node: &Dict) -> &[Object] {
    match node.get(b"K").unwrap() {
        Object::Array(kids) => kids,
        child => std::slice::from_ref(child),
    }
}

fn check_tags(bytes: &[u8], order: &[&str]) {
    let source = SliceSource(bytes);
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let pages = doc.pages().unwrap();
    let catalog = dict(&doc, &Object::Ref(doc.root().unwrap()));
    assert!(
        catalog.get(b"StructTreeRoot").is_some(),
        "missing structure tree"
    );
    let root_ref = catalog.get(b"StructTreeRoot").unwrap();
    let root = dict(&doc, root_ref);
    assert_eq!(
        dict(&doc, catalog.get(b"MarkInfo").unwrap()).get(b"Marked"),
        Some(&Object::Bool(true))
    );
    let merged = order.len() > 2;
    assert_eq!(
        catalog
            .get(b"Lang")
            .map(|lang| lang.as_string().unwrap().bytes.as_slice()),
        (!merged).then_some(b"en".as_slice())
    );
    let roles = dict(&doc, root.get(b"RoleMap").unwrap());
    let classes = dict(&doc, root.get(b"ClassMap").unwrap());
    let parents = dict(&doc, root.get(b"ParentTree").unwrap());
    let nums = parents.get(b"Nums").unwrap().as_array().unwrap();
    let parent = |key| {
        &nums
            .as_chunks::<2>()
            .0
            .iter()
            .find(|pair| pair[0] == Object::Int(key))
            .unwrap()[1]
    };
    let ids = dict(&doc, root.get(b"IDTree").unwrap());
    let names = ids.get(b"Names").unwrap().as_array().unwrap();
    assert_eq!(names.len(), 2 * order.len());
    assert!(
        names
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| &pair[0].as_string().unwrap().bytes)
            .is_sorted()
    );
    assert_eq!(
        nums.len(),
        2 * (order.len() + order.iter().filter(|&&s| s == "First").count())
    );
    assert_eq!(
        root.get_int(b"ParentTreeNextKey"),
        Some((nums.len() / 2) as i64)
    );
    if let Some(tags) = poppler::run("pdfinfo", &["-struct", "-"], bytes) {
        assert_eq!(tags.lines().filter(|line| *line == "Document").count(), 1);
    }
    assert_eq!(children(&root).len(), 1);
    let document_ref = &children(&root)[0];
    let document = dict(&doc, document_ref);
    assert!(document.has_name(b"S", b"Document"));
    assert_eq!(document.get(b"P"), Some(root_ref));
    let (sections, parent_ref) = if merged {
        (children(&document), document_ref)
    } else {
        (children(&root), root_ref)
    };
    let mut reading = Vec::new();
    for (index, section) in sections.iter().enumerate() {
        let node = dict(&doc, section);
        assert_eq!(node.get(b"P"), Some(parent_ref));
        if merged {
            assert!(node.has_name(b"S", b"Part"));
            assert_eq!(
                node.get(b"Lang").unwrap().as_string().unwrap().bytes,
                [b"en".as_slice(), b"fr"][index]
            );
        }
        for elem in children(&node) {
            let tag = dict(&doc, elem);
            assert_eq!(tag.get(b"P"), Some(section));
            assert!(
                names
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .any(|pair| Some(&pair[0]) == tag.get(b"ID") && &pair[1] == elem)
            );
            let (page, mcid, text) = if tag.has_name(b"S", b"Link") {
                let objr = dict(&doc, &children(&tag)[1]);
                let annot = dict(&doc, objr.get(b"Obj").unwrap());
                assert_eq!(parent(annot.get_int(b"StructParent").unwrap()), elem);
                assert_eq!(annot.get(b"P"), tag.get(b"Pg"));
                let r = tag.get_ref(b"Pg").unwrap();
                let page = pages.iter().find(|p| p.r == r).unwrap();
                assert_eq!(
                    page.get(b"Annots").unwrap().as_array().unwrap().first(),
                    objr.get(b"Obj")
                );
                (r, 0, "First")
            } else {
                let attrs = dict(&doc, tag.get(b"A").unwrap());
                if order == ["Second"] {
                    assert!(attrs.get(b"Headers").is_none());
                } else {
                    let first = dict(&doc, &children(&node)[0]);
                    assert_eq!(
                        attrs.get(b"Headers").unwrap().as_array().unwrap().first(),
                        first.get(b"ID")
                    );
                }
                let role = tag.get_name(b"S").unwrap();
                assert!(roles.has_name(role.as_bytes(), [b"TD".as_slice(), b"TH"][index]));
                let class = tag.get(b"C").unwrap().as_array().unwrap()[0]
                    .as_name()
                    .unwrap();
                assert!(
                    dict(&doc, classes.get(class.as_bytes()).unwrap())
                        .has_name(b"TextAlign", [b"Start".as_slice(), b"End"][index])
                );
                let mcr = dict(&doc, &children(&tag)[0]);
                (mcr.get_ref(b"Pg").unwrap(), 1, "Second")
            };
            let at = pages.iter().position(|p| p.r == page).unwrap();
            assert_eq!(order[at], text);
            let key = pages[at].dict.get_int(b"StructParents").unwrap();
            let owners = parent(key).as_array().unwrap();
            assert_eq!(&owners[mcid], elem);
            if mcid == 1 {
                assert_eq!(owners[0], Object::Null);
            }
            reading.push(text);
        }
    }
    let expected = if order.len() == 1 {
        order.to_vec()
    } else {
        ["First", "Second"].repeat(order.len() / 2)
    };
    assert_eq!(reading, expected);
    if let Some(info) = poppler::run("pdfinfo", &["-"], bytes) {
        assert!(info.lines().any(|line| {
            line.strip_prefix("Tagged:")
                .is_some_and(|v| v.trim() == "yes")
        }));
    }
    if let Some(text) = poppler::pdftotext(bytes) {
        assert_eq!(text.split_whitespace().collect::<Vec<_>>(), order);
    }
}

#[test]
fn extraction_keeps_logical_order_and_only_selected_content() {
    let mut pdf = tagged("en", "TD", "Start");
    pdf.xref_table("/Root 1 0 R");
    let source = SliceSource(pdf.bytes);
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    for (range, order) in [
        ("2", &["Second"][..]),
        ("1", &["First"]),
        ("2,1", &["Second", "First"]),
    ] {
        let mut out = Vec::new();
        extract_pages(&doc, &range.parse().unwrap(), &mut out).unwrap();
        check_tags(&out, order);
        if range == "2" {
            assert!(!contains(&out, b"First"));
            assert!(!contains(&out, b"OBJR"));
        }
    }
}

#[test]
fn merge_separates_parent_keys_roles_classes_languages_and_ids() {
    let mut a = tagged("en", "TD", "Start");
    let mut b = tagged("fr", "TH", "End");
    a.xref_table("/Root 1 0 R");
    b.xref_table("/Root 1 0 R");
    let a = SliceSource(a.bytes);
    let b = SliceSource(b.bytes);
    let docs = [
        &CosDoc::open(&a, no_repair()).unwrap(),
        &CosDoc::open(&b, no_repair()).unwrap(),
    ];
    let mut out = Vec::new();
    merge_documents(&docs, &no_repair(), &mut out).unwrap();
    check_tags(&out, &["First", "Second", "First", "Second"]);
}

fn invalid(kids: &str, limits: CosLimits) -> CosError {
    let mut pdf = tagged("en", "TD", "Start");
    pdf.object(
        9,
        &format!("<</Type /StructElem /S /Document /P 8 0 R /K {kids}>>"),
    )
    .object(30, "11 0 R");
    pdf.xref_table("/Root 1 0 R");
    let source = SliceSource(pdf.bytes);
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let mut out = Vec::new();
    let error = merge_documents(&[&doc], &limits, &mut out).unwrap_err();
    assert!(out.is_empty());
    error
}

#[test]
fn invalid_structure_stops_before_output() {
    assert!(matches!(
        invalid("[9 0 R]", no_repair()),
        CosError::Cycle(_)
    ));
    assert!(matches!(
        invalid("[30 0 R 11 0 R]", no_repair()),
        CosError::Cycle(_)
    ));
    let keys = (0..60).map(|i| format!("/X{i} {i}")).collect::<Vec<_>>();
    let tight = CosLimits {
        max_entries: 40,
        ..no_repair()
    };
    assert!(matches!(
        invalid(&format!("[10 0 R <</S /P {}>>]", keys.join(" ")), tight),
        CosError::Limit(Limit::Entries)
    ));
    assert!(matches!(
        invalid("<</Type /MCR /MCID 0 /Pg 99 0 R>>", no_repair()),
        CosError::Malformed { .. }
    ));
    assert!(matches!(
        invalid("0", no_repair()),
        CosError::Malformed { .. }
    ));
    assert!(matches!(
        invalid("<</Type /MCR /MCID 2147483647 /Pg 3 0 R>>", no_repair()),
        CosError::Limit(Limit::Entries)
    ));
    let expired = CosLimits {
        deadline: Some(std::time::Instant::now()),
        ..no_repair()
    };
    assert!(matches!(invalid("[10 0 R]", expired), CosError::Timeout));
    let shallow = CosLimits {
        max_depth: 2,
        ..no_repair()
    };
    assert!(matches!(
        invalid("[10 0 R]", shallow),
        CosError::Limit(Limit::Depth)
    ));
}

#[test]
fn a_deep_structure_and_a_cancelled_read_stop_before_output() {
    let mut pdf = tagged("en", "TD", "Start");
    pdf.object(9, "<</S /Document /K 20 0 R>>");
    for i in 20..320 {
        pdf.object(i, &format!("<</S /Div /K {} 0 R>>", i + 1));
    }
    pdf.object(320, "<</S /P /Pg 3 0 R /K 0>>");
    pdf.xref_table("/Root 1 0 R");
    let source = SliceSource(pdf.bytes);
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let mut out = Vec::new();
    assert!(matches!(
        extract_pages(&doc, &"1".parse().unwrap(), &mut out),
        Err(CosError::Limit(Limit::Depth))
    ));
    assert!(out.is_empty());

    let token = weavon_core::CancelToken::new();
    let mut pdf = tagged("en", "TD", "Start");
    pdf.bytes.resize(8192, b' ');
    let offset = pdf.len();
    pdf.object(9, "<</S /Document /K [10 0 R 11 0 R]>>");
    pdf.bytes.resize(16384, b' ');
    pdf.xref_table("/Root 1 0 R");
    let source = crate::common::Tripwire::new(SliceSource(pdf.bytes), token.clone(), offset, 1);
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let limits = CosLimits {
        cancel: Some(token),
        ..no_repair()
    };
    assert!(matches!(
        merge_documents(&[&doc], &limits, &mut out),
        Err(CosError::Cancelled)
    ));
    assert!(out.is_empty());
}

#[test]
fn reorder_moves_whole_parts_and_keeps_their_parent_keys() {
    let source = SliceSource(merge([
        tagged("en", "TD", "Start"),
        tagged("fr", "TH", "End"),
    ]));
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let original = parts(&doc);
    for (order, first) in [("4,3,2,1", 1), ("2,4,1,3", 0)] {
        let mut out = Vec::new();
        reorder_pages(&doc, &order.parse().unwrap(), &mut out).unwrap();
        let source = SliceSource(out);
        let result = CosDoc::open(&source, no_repair()).unwrap();
        assert_eq!(struct_root(&result), struct_root(&doc));
        let reordered = parts(&result);
        assert_eq!(reordered.len(), 2);
        for (part, index) in reordered.iter().zip([first, 1 - first]) {
            let mut kids = children(&original[index]).to_vec();
            kids.reverse();
            assert_eq!(children(part), kids);
        }
    }
}

#[test]
fn reorder_keeps_a_shared_tag_and_moves_its_content_references() {
    let mut pdf = tagged("en", "TD", "Start");
    pdf.object(9, "<</S /Document /K 10 0 R>>")
        .object(10, "<</S /P /Pg 3 0 R /K 15 0 R>>")
        .object(
            14,
            "<</Limits [3 9] /Nums [3 [null 10 0 R] 8 [10 0 R] 9 10 0 R]>>",
        )
        .object(
            15,
            "[0 <</Type /OBJR /Obj 12 0 R>> <</Type /MCR /Pg 4 0 R /MCID 1>>]",
        );
    pdf.xref_table("/Root 1 0 R");
    let source = SliceSource(pdf.bytes);
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let mut out = Vec::new();
    reorder_pages(&doc, &"2,1".parse().unwrap(), &mut out).unwrap();
    let source = SliceSource(out);
    let result = CosDoc::open(&source, no_repair()).unwrap();
    let document = dict(&result, &children(&struct_root(&result))[0]);
    let tag = dict(&result, &children(&document)[0]);
    let content = result.resolve(tag.get(b"K").unwrap()).unwrap();
    let kids = content.as_object().unwrap().as_array().unwrap();
    assert_eq!(kids.len(), 3);
    assert_eq!(kids[1], Object::Int(0));
    assert_eq!(
        dict(&result, &kids[0]).get_ref(b"Pg"),
        Some(result.pages().unwrap()[0].r)
    );
    assert!(dict(&result, &kids[2]).has_name(b"Type", b"OBJR"));
}

#[test]
fn a_shared_element_keeps_the_content_of_the_selected_page() {
    let mut pdf = tagged("en", "TD", "Start");
    pdf.object(9, "<</S /Document /K 10 0 R>>").object(
        10,
        "<</S /P /Pg 3 0 R /K [0 <</Type /MCR /Pg 4 0 R /MCID 1>>]>>",
    );
    pdf.xref_table("/Root 1 0 R");
    let source = SliceSource(pdf.bytes);
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let mut out = Vec::new();
    extract_pages(&doc, &"2".parse().unwrap(), &mut out).unwrap();
    let source = SliceSource(out);
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let catalog = dict(&doc, &Object::Ref(doc.root().unwrap()));
    let root = dict(&doc, catalog.get(b"StructTreeRoot").unwrap());
    let section = dict(&doc, &children(&root)[0]);
    let tag = dict(&doc, &children(&section)[0]);
    assert!(tag.get(b"Pg").is_none());
    assert_eq!(children(&tag).len(), 1);
    let remaining = dict(&doc, &children(&tag)[0]);
    assert_eq!(remaining.get_ref(b"Pg"), Some(doc.pages().unwrap()[0].r));
}

#[test]
fn the_parent_tree_indexes_marked_content_in_a_form_stream() {
    let mut pdf = tagged("en", "TD", "Start");
    pdf.object(4, "<</Type /Page /Parent 2 0 R /Contents 6 0 R /Resources <</XObject <</F 15 0 R>>>>>>")
        .stream(6, "", b"/F Do")
        .object(11, "<</Type /StructElem /P 9 0 R /S /P /ID (b) /K <</Type /MCR /Pg 4 0 R /Stm 15 0 R /MCID 1>>>>")
        .stream(15, "/Type /XObject /Subtype /Form /BBox [0 0 200 200] /StructParents 3", b"/P <</MCID 1>> BDC 1 1 10 10 re f EMC");
    pdf.xref_table("/Root 1 0 R");
    let source = SliceSource(pdf.bytes);
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let mut out = Vec::new();
    extract_pages(&doc, &"2".parse().unwrap(), &mut out).unwrap();
    let source = SliceSource(out);
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let page = &doc.pages().unwrap()[0];
    assert!(page.get(b"StructParents").is_none());
    let resources = dict(&doc, page.get(b"Resources").unwrap());
    let forms = dict(&doc, resources.get(b"XObject").unwrap());
    let stream = forms.get(b"F").unwrap();
    let catalog = dict(&doc, &Object::Ref(doc.root().unwrap()));
    let root = dict(&doc, catalog.get(b"StructTreeRoot").unwrap());
    let parents = dict(&doc, root.get(b"ParentTree").unwrap());
    let nums = parents.get(b"Nums").unwrap().as_array().unwrap();
    assert_eq!(nums.len(), 2);
    assert_eq!(dict(&doc, stream).get(b"StructParents"), Some(&nums[0]));
    let owners = nums[1].as_array().unwrap();
    assert_eq!(owners[0], Object::Null);
    let owner = dict(&doc, &owners[1]);
    let mcr = dict(&doc, &children(&owner)[0]);
    assert_eq!(mcr.get(b"Stm"), Some(stream));
    assert_eq!(mcr.get_ref(b"Pg"), Some(page.r));
}

#[test]
fn a_later_role_map_keeps_the_roles_of_an_earlier_source() {
    let mut a = tagged("en", "TD", "Start");
    a.object(8, &root("/Para /Link", "Start"));
    let mut b = tagged("fr", "TH", "End");
    b.object(8, &root("/Para /Link /Link /Span", "End"));
    let out = merge([a, b]);
    let source = SliceSource(out);
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let roles = dict(&doc, struct_root(&doc).get(b"RoleMap").unwrap());
    assert!(roles.get(b"Link").is_none());
    let tags = |part: &Dict| {
        children(part)
            .iter()
            .map(|tag| dict(&doc, tag).get_name(b"S").unwrap().clone())
            .collect::<Vec<_>>()
    };
    let parts = parts(&doc);
    let first = tags(&parts[0]);
    let second = tags(&parts[1]);
    assert_eq!(first[0].as_bytes(), b"Link");
    assert!(roles.has_name(first[1].as_bytes(), b"Link"));
    assert!(roles.has_name(second[0].as_bytes(), b"Span"));
    assert_eq!(roles.get_name(second[1].as_bytes()), Some(&second[0]));
}

#[test]
fn the_namespaces_list_the_namespace_of_each_kept_element() {
    let mut pdf = tagged("en", "TD", "Start");
    pdf.object(8, &root("/Para /TD", "Start").replace("/K 9 0 R", "/K 9 0 R /Namespaces [20 0 R 21 0 R 22 0 R]"))
        .object(9, "<</Type /StructElem /S /Document /P 8 0 R /NS 20 0 R /K [10 0 R 11 0 R]>>")
        .object(10, "<</Type /StructElem /P 9 0 R /S /Link /NS 20 0 R /Pg 3 0 R /ID (a) /K [0 <</Type /OBJR /Obj 12 0 R>>]>>")
        .object(11, "<</Type /StructElem /P 9 0 R /S /Para /NS 21 0 R /C [/Style 1] /A <</O /Table /Headers [(a)]>> /ID (b) /K <</Type /MCR /Pg 4 0 R /MCID 1>>>>")
        .object(20, "<</Type /Namespace /NS (http://iso.org/pdf2/ssn)>>")
        .object(21, "<</Type /Namespace /NS (http://iso.org/pdf/ssn)>>")
        .object(22, "<</Type /Namespace /NS (https://example.org/unused)>>");
    pdf.xref_table("/Root 1 0 R");
    let source = SliceSource(pdf.bytes);
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    for (range, kept) in [
        ("1", &["http://iso.org/pdf2/ssn"][..]),
        (
            "1,2",
            &["http://iso.org/pdf2/ssn", "http://iso.org/pdf/ssn"],
        ),
    ] {
        let mut out = Vec::new();
        extract_pages(&doc, &range.parse().unwrap(), &mut out).unwrap();
        let source = SliceSource(out);
        let doc = CosDoc::open(&source, no_repair()).unwrap();
        let root = struct_root(&doc);
        let namespaces = root.get(b"Namespaces");
        assert!(namespaces.is_some(), "missing /Namespaces");
        let namespaces = namespaces.unwrap().as_array().unwrap();
        let uris = namespaces
            .iter()
            .map(|ns| {
                dict(&doc, ns)
                    .get(b"NS")
                    .unwrap()
                    .as_string()
                    .unwrap()
                    .to_text()
            })
            .collect::<Vec<_>>();
        assert_eq!(uris, kept);
        let document = dict(&doc, &children(&root)[0]);
        assert!(namespaces.contains(document.get(b"NS").unwrap()));
        for tag in children(&document) {
            assert!(namespaces.contains(dict(&doc, tag).get(b"NS").unwrap()));
        }
    }
}

#[test]
fn a_merge_is_marked_only_when_each_source_is_marked() {
    for (info, marked) in [
        ("<</Marked true>>", true),
        ("<</Marked 30 0 R>>", true),
        ("<</Marked false>>", false),
        ("<</Suspects false>>", false),
    ] {
        let a = tagged("en", "TD", "Start");
        let mut b = tagged("en", "TH", "End");
        b.object(
            1,
            &format!(
                "<</Type /Catalog /Pages 2 0 R /Lang (en) /MarkInfo {info} /StructTreeRoot 8 0 R>>"
            ),
        )
        .object(30, "true");
        let source = SliceSource(merge([a, b]));
        let doc = CosDoc::open(&source, no_repair()).unwrap();
        let info = dict(&doc, catalog(&doc).get(b"MarkInfo").unwrap());
        assert_eq!(info.get(b"Marked"), Some(&Object::Bool(marked)), "{info:?}");
    }
}

#[test]
fn a_merge_keeps_the_language_of_each_source() {
    let mut a = tagged("en", "TD", "Start");
    a.object(
        1,
        "<</Type /Catalog /Pages 2 0 R /MarkInfo <</Marked true>> /StructTreeRoot 8 0 R>>",
    );
    let source = SliceSource(merge([a, tagged("fr", "TH", "End")]));
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    assert!(catalog(&doc).get(b"Lang").is_none());
    let parts = parts(&doc);
    assert!(parts[0].get(b"Lang").is_none());
    assert_eq!(
        parts[1].get(b"Lang").unwrap().as_string().unwrap().bytes,
        b"fr"
    );
    let source = SliceSource(merge([
        tagged("en", "TD", "Start"),
        tagged("en", "TH", "End"),
    ]));
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    assert_eq!(
        catalog(&doc)
            .get(b"Lang")
            .unwrap()
            .as_string()
            .unwrap()
            .bytes,
        b"en"
    );
}

#[test]
fn a_role_map_entry_of_one_source_does_not_change_the_roles_of_another_source() {
    let mapped = || {
        let mut pdf = tagged("en", "TD", "Start");
        pdf.object(8, &root("/Para /TD /Link /Span", "Start"));
        pdf
    };
    let plain = || tagged("fr", "TH", "End");
    for (pdfs, at) in [([mapped(), plain()], 0), ([plain(), mapped()], 1)] {
        let source = SliceSource(merge(pdfs));
        let doc = CosDoc::open(&source, no_repair()).unwrap();
        let roles = dict(&doc, struct_root(&doc).get(b"RoleMap").unwrap());
        let role = |tag: &Object| {
            let mut role = dict(&doc, tag).get_name(b"S").unwrap().clone();
            for _ in 0..=roles.len() {
                match roles.get_name(role.as_bytes()) {
                    Some(next) => role = next.clone(),
                    None => break,
                }
            }
            String::from_utf8(role.as_bytes().to_vec()).unwrap()
        };
        let parts = parts(&doc);
        let resolved = |part: &Dict| children(part).iter().map(role).collect::<Vec<_>>();
        assert_eq!(resolved(&parts[at]), ["Span", "TD"]);
        assert_eq!(resolved(&parts[1 - at]), ["Link", "TH"]);
    }
}

#[test]
fn a_class_map_entry_of_one_source_does_not_style_an_element_of_another_source() {
    let unmapped = || {
        let mut pdf = tagged("en", "TD", "Start");
        let roles = root("/Para /TD", "Start").replace("<</Style", "<</Other");
        pdf.object(8, &roles);
        pdf
    };
    let mapped = || tagged("fr", "TH", "End");
    for (pdfs, at) in [([unmapped(), mapped()], 0), ([mapped(), unmapped()], 1)] {
        let source = SliceSource(merge(pdfs));
        let doc = CosDoc::open(&source, no_repair()).unwrap();
        let classes = dict(&doc, struct_root(&doc).get(b"ClassMap").unwrap());
        let align = |part: &Dict| {
            let tag = dict(&doc, &children(part)[1]);
            let class = tag.get(b"C").unwrap().as_array().unwrap()[0]
                .as_name()
                .unwrap()
                .clone();
            classes.get(class.as_bytes()).map(|style| {
                let align = dict(&doc, style).get_name(b"TextAlign").unwrap().clone();
                String::from_utf8(align.as_bytes().to_vec()).unwrap()
            })
        };
        let parts = parts(&doc);
        assert_eq!(align(&parts[at]), None);
        assert_eq!(align(&parts[1 - at]).as_deref(), Some("End"));
    }
}

#[test]
fn the_namespaces_list_each_namespace_that_a_role_map_reaches() {
    let mut pdf = tagged("en", "TD", "Start");
    pdf.object(8, &root("/Para /TD", "Start").replace("/K 9 0 R", "/K 9 0 R /Namespaces [20 0 R 21 0 R 22 0 R 23 0 R]"))
        .object(9, "<</Type /StructElem /S /Document /P 8 0 R /NS 21 0 R /K [10 0 R 11 0 R]>>")
        .object(10, "<</Type /StructElem /P 9 0 R /S /Link /NS 21 0 R /Pg 3 0 R /ID (a) /K [0 <</Type /OBJR /Obj 12 0 R>>]>>")
        .object(11, "<</Type /StructElem /P 9 0 R /S /Para /NS 21 0 R /C [/Style 1] /A <</O /Table /Headers [(a)]>> /ID (b) /K <</Type /MCR /Pg 4 0 R /MCID 1>>>>")
        .object(20, "<</Type /Namespace /NS (http://iso.org/pdf2/ssn)>>")
        .object(21, "<</Type /Namespace /NS (https://example.org/a) /RoleMapNS 26 0 R>>")
        .object(22, "<</Type /Namespace /NS (https://example.org/b) /RoleMapNS <</Note [/P 20 0 R] /Back [/Para 21 0 R]>>>>")
        .object(23, "<</Type /Namespace /NS (https://example.org/unused)>>")
        .object(25, "7")
        .object(26, "<</Para [/Note 22 0 R] /Bad [/X 25 0 R] /Std /P>>");
    let source = SliceSource(merge([pdf, tagged("fr", "TH", "End")]));
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let namespaces = struct_root(&doc);
    let namespaces = namespaces.get(b"Namespaces").unwrap().as_array().unwrap();
    let mut uris = namespaces
        .iter()
        .map(|ns| {
            dict(&doc, ns)
                .get(b"NS")
                .unwrap()
                .as_string()
                .unwrap()
                .to_text()
        })
        .collect::<Vec<_>>();
    uris.sort();
    assert_eq!(
        uris,
        [
            "http://iso.org/pdf2/ssn",
            "https://example.org/a",
            "https://example.org/b"
        ]
    );
}
