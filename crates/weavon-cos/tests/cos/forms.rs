use weavon_core::CancelToken;
use weavon_core::byte_source::SliceSource;
use weavon_cos::{
    CosDoc, CosError, CosLimits, FieldKind, FieldValue, FillOptions, FillValue, FormField, ObjRef,
    Object, Rect, fill_form, list_form_fields,
};

use crate::common::{Pdf, contains, no_repair};
use crate::poppler::{pdfinfo_pages, pdftotext};

const CATALOG: &str = "<</Type /Catalog /Pages 2 0 R /AcroForm 20 0 R /StructTreeRoot 30 0 R \
    /MarkInfo <</Marked true>> /Metadata 31 0 R /OCProperties <</OCGs [32 0 R] /D <</ON [32 0 R]>>>>>>";

fn form_pdf(changes: &[(&str, &str)]) -> Vec<u8> {
    let mut objects: Vec<(u32, String, Option<&[u8]>)> = vec![
        (1, CATALOG.to_owned(), None),
        (2, "<</Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792]>>".to_owned(), None),
        (
            3,
            "<</Type /Page /Parent 2 0 R /Contents 4 0 R /Resources <</Font <</F1 21 0 R>>>> \
             /Annots [10 0 R 11 0 R 12 0 R 13 0 R 14 0 R 15 0 R 18 0 R 19 0 R]>>"
                .to_owned(),
            None,
        ),
        (4, String::new(), Some(b"BT /F1 12 Tf 72 750 Td (Form page) Tj ET")),
        (
            10,
            "<</Type /Annot /Subtype /Widget /FT /Tx /T (name) /V (old) /Rect [72 700 272 720] \
             /DA (/Helv 12 Tf 0 0 1 rg) /F 4 /P 3 0 R /AP <</N 45 0 R>>>>"
                .to_owned(),
            None,
        ),
        (16, "<</T (address) /Kids [11 0 R]>>".to_owned(), None),
        (
            11,
            "<</Type /Annot /Subtype /Widget /FT /Tx /T (city) /Parent 16 0 R /Ff 4096 \
             /Rect [72 600 272 680] /F 4>>"
                .to_owned(),
            None,
        ),
        (
            12,
            "<</Type /Annot /Subtype /Widget /FT /Btn /T (agree) /V /Off /AS /Off \
             /Rect [72 560 92 580] /AP <</N <</Yes 40 0 R /Off 41 0 R>>>>>>"
                .to_owned(),
            None,
        ),
        (17, "<</FT /Btn /T (color) /Ff 49152 /Kids [13 0 R 14 0 R]>>".to_owned(), None),
        (
            13,
            "<</Type /Annot /Subtype /Widget /Parent 17 0 R /AS /Off /Rect [72 520 92 540] \
             /AP <</N <</Red 42 0 R /Off 41 0 R>>>>>>"
                .to_owned(),
            None,
        ),
        (
            14,
            "<</Type /Annot /Subtype /Widget /Parent 17 0 R /AS /Off /Rect [100 520 120 540] \
             /AP <</N <</Blue 43 0 R /Off 41 0 R>>>>>>"
                .to_owned(),
            None,
        ),
        (
            15,
            "<</Type /Annot /Subtype /Widget /FT /Ch /T (size) /Ff 131072 \
             /Opt [(S) (M) [(L) (Large)]] /Rect [72 480 172 500]>>"
                .to_owned(),
            None,
        ),
        (
            18,
            "<</Type /Annot /Subtype /Widget /FT /Sig /T (sig) /V 50 0 R \
             /Rect [300 100 500 150] /AP <</N 44 0 R>>>>"
                .to_owned(),
            None,
        ),
        (
            19,
            "<</Type /Annot /Subtype /Widget /FT /Ch /T (langs) /Ff 2097152 \
             /Opt [(en) (fr) (de)] /Rect [72 400 172 460]>>"
                .to_owned(),
            None,
        ),
        (20, FORM.to_owned(), None),
        (
            21,
            "<</Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding>>"
                .to_owned(),
            None,
        ),
        (30, "<</Type /StructTreeRoot>>".to_owned(), None),
        (31, "/Type /Metadata /Subtype /XML".to_owned(), Some(b"<x:xmpmeta xmlns:x='adobe:ns:meta/'/>")),
        (32, "<</Type /OCG /Name (Layer)>>".to_owned(), None),
        (40, BOX.to_owned(), Some(b"0 g 4 4 12 12 re f")),
        (41, BOX.to_owned(), Some(b"")),
        (42, BOX.to_owned(), Some(b"1 0 0 rg 4 4 12 12 re f")),
        (43, BOX.to_owned(), Some(b"0 0 1 rg 4 4 12 12 re f")),
        (
            44,
            "/Type /XObject /Subtype /Form /BBox [0 0 200 50] /Resources <</Font <</F1 21 0 R>>>>"
                .to_owned(),
            Some(b"BT /F1 10 Tf 4 20 Td (Signed by Ada) Tj ET"),
        ),
        (
            45,
            "/Type /XObject /Subtype /Form /BBox [0 0 200 20] /Resources <</Font <</Helv 21 0 R>>>>"
                .to_owned(),
            Some(b"/Tx BMC BT /Helv 12 Tf 2 5 Td (old) Tj ET EMC"),
        ),
        (50, "<</Type /Sig /Filter /Adobe.PPKLite /Contents <00>>>".to_owned(), None),
    ];
    for (from, to) in changes {
        let hit = objects
            .iter_mut()
            .find(|(_, body, _)| body.contains(from))
            .unwrap();
        hit.1 = hit.1.replacen(from, to, 1);
    }
    let mut pdf = Pdf::new();
    for (num, body, data) in &objects {
        match data {
            Some(data) => pdf.stream(*num, body, data),
            None => pdf.object(*num, body),
        };
    }
    pdf.xref_table("/Root 1 0 R");
    pdf.bytes
}

const REMOVE_SIGNATURE: (&str, &str) = ("/V 50 0 R ", "");

const BOX: &str = "/Type /XObject /Subtype /Form /BBox [0 0 20 20]";

const FORM: &str = "<</Fields [10 0 R 16 0 R 12 0 R 17 0 R 15 0 R 18 0 R 19 0 R] \
    /DA (/Helv 0 Tf 0 g) /DR <</Font <</Helv 21 0 R>>>> /SigFlags 3>>";

fn fields(bytes: &[u8]) -> Vec<FormField> {
    let source = SliceSource(bytes);
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    list_form_fields(&doc).unwrap()
}

fn field<'a>(fields: &'a [FormField], name: &str) -> &'a FormField {
    fields.iter().find(|field| field.name == name).unwrap()
}

fn values(field: &FormField) -> Vec<&str> {
    field.options.iter().map(|o| o.value.as_str()).collect()
}

fn fill(base: &[u8], values: &[(&str, FillValue)], options: &FillOptions) -> Vec<u8> {
    let source = SliceSource(base);
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let mut out = Vec::new();
    fill_form(&doc, values, options, &mut out).unwrap();
    assert_eq!(
        &out[..base.len()],
        base,
        "an incremental update keeps each source byte"
    );
    out
}

fn fill_error(base: &[u8], values: &[(&str, FillValue)]) -> CosError {
    let source = SliceSource(base);
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let mut out = Vec::new();
    let error = fill_form(&doc, values, &FillOptions::default(), &mut out).unwrap_err();
    assert!(out.is_empty(), "{} bytes before the error", out.len());
    error
}

fn text(value: &str) -> FillValue {
    FillValue::Text(value.to_owned())
}

fn select(value: &str) -> FillValue {
    FillValue::Select(value.to_owned())
}

fn dict_of(doc: &CosDoc<'_>, r: ObjRef) -> weavon_cos::Dict {
    doc.get_object(r).unwrap().dict().unwrap().clone()
}

fn normal_appearance(bytes: &[u8], widget: u32) -> (weavon_cos::Dict, Vec<u8>) {
    let source = SliceSource(bytes);
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let dict = dict_of(&doc, ObjRef::new(widget, 0));
    let normal = dict
        .get(b"AP")
        .unwrap()
        .as_dict()
        .unwrap()
        .get_ref(b"N")
        .unwrap();
    let found = doc.get_object(normal).unwrap();
    let stream = found.as_stream().unwrap();
    (stream.dict.clone(), doc.decode_stream(stream).unwrap())
}

fn standard_values() -> Vec<(&'static str, FillValue)> {
    vec![
        ("name", text("Ada Lovelace")),
        ("address.city", text("London on the Thames\nUnited Kingdom")),
        ("agree", FillValue::Checked(true)),
        ("color", select("Blue")),
        ("size", select("Large")),
        (
            "langs",
            FillValue::SelectMany(vec!["en".to_owned(), "de".to_owned()]),
        ),
    ]
}

#[test]
fn the_list_has_each_terminal_field_with_its_type_value_options_page_and_rect() {
    let fields = fields(&form_pdf(&[]));
    let names: Vec<&str> = fields.iter().map(|field| field.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "name",
            "address.city",
            "agree",
            "color",
            "size",
            "sig",
            "langs"
        ]
    );
    let name = field(&fields, "name");
    assert_eq!(name.kind, FieldKind::Text);
    assert_eq!(name.value, Some(FieldValue::Text("old".to_owned())));
    assert_eq!(name.widgets.len(), 1);
    assert_eq!(name.widgets[0].page, Some(1));
    assert_eq!(name.widgets[0].rect, Rect::new(72.0, 700.0, 272.0, 720.0));
    assert_eq!(field(&fields, "address.city").value, None);
    let agree = field(&fields, "agree");
    assert_eq!(agree.kind, FieldKind::Checkbox);
    assert_eq!(agree.value, Some(FieldValue::State("Off".to_owned())));
    assert_eq!(values(agree), ["Yes"]);
    let color = field(&fields, "color");
    assert_eq!(color.kind, FieldKind::Radio);
    assert_eq!(values(color), ["Red", "Blue"]);
    assert_eq!(color.widgets.len(), 2);
    assert_eq!(field(&fields, "size").kind, FieldKind::Choice);
    let size = field(&fields, "size");
    assert_eq!(values(size), ["S", "M", "L"]);
    let labels: Vec<_> = size.options.iter().map(|o| o.label.as_deref()).collect();
    assert_eq!(labels, [None, None, Some("Large")]);
    assert!(agree.options.iter().all(|o| o.label.is_none()));
    assert_eq!(field(&fields, "sig").kind, FieldKind::Signature);
    assert_eq!(field(&fields, "sig").value, Some(FieldValue::Signed));
}

#[test]
fn the_list_reads_the_read_only_and_required_flags_and_their_inheritance() {
    let plain = fields(&form_pdf(&[]));
    assert!(
        plain
            .iter()
            .all(|field| !field.read_only && !field.required)
    );
    let flagged = fields(&form_pdf(&[
        ("/T (name)", "/T (name) /Ff 1"),
        ("/Ff 131072", "/Ff 131074"),
        ("<</T (address)", "<</T (address) /Ff 1"),
        ("/Parent 16 0 R /Ff 4096", "/Parent 16 0 R"),
    ]));
    let flags = |name| {
        let field = field(&flagged, name);
        (field.read_only, field.required)
    };
    assert_eq!(flags("name"), (true, false));
    assert_eq!(flags("size"), (false, true));
    assert_eq!(flags("address.city"), (true, false));
    assert_eq!(flags("agree"), (false, false));
}

#[test]
fn a_file_with_no_form_has_no_field_and_refuses_a_value() {
    let mut pdf = Pdf::with_catalog();
    pdf.xref_table("/Root 1 0 R");
    assert!(fields(&pdf.bytes).is_empty());
    let error = fill_error(&pdf.bytes, &[("name", text("x"))]);
    assert!(
        matches!(error, CosError::Field { ref name, .. } if name == "name"),
        "{error:?}"
    );
}

#[test]
fn a_fill_sets_the_value_of_each_field_type() {
    let out = fill(&form_pdf(&[]), &standard_values(), &FillOptions::default());
    let fields = fields(&out);
    assert_eq!(
        field(&fields, "name").value,
        Some(FieldValue::Text("Ada Lovelace".to_owned()))
    );
    assert_eq!(
        field(&fields, "address.city").value,
        Some(FieldValue::Text(
            "London on the Thames\nUnited Kingdom".to_owned()
        ))
    );
    assert_eq!(
        field(&fields, "agree").value,
        Some(FieldValue::State("Yes".to_owned()))
    );
    assert_eq!(
        field(&fields, "color").value,
        Some(FieldValue::State("Blue".to_owned()))
    );
    assert_eq!(
        field(&fields, "size").value,
        Some(FieldValue::Text("L".to_owned()))
    );
    assert_eq!(
        field(&fields, "langs").value,
        Some(FieldValue::Choices(vec!["en".to_owned(), "de".to_owned()]))
    );

    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let state = |num| dict_of(&doc, ObjRef::new(num, 0)).get(b"AS").cloned();
    assert_eq!(state(12), Some(Object::Name("Yes".into())));
    assert_eq!(state(13), Some(Object::Name("Off".into())));
    assert_eq!(state(14), Some(Object::Name("Blue".into())));
    let indices = dict_of(&doc, ObjRef::new(19, 0)).get(b"I").cloned();
    assert_eq!(
        indices,
        Some(Object::Array(vec![Object::Int(0), Object::Int(2)]))
    );
}

#[test]
fn a_filled_text_field_gets_a_clipped_appearance_in_the_font_of_its_da() {
    let out = fill(&form_pdf(&[]), &standard_values(), &FillOptions::default());
    let (dict, data) = normal_appearance(&out, 10);
    assert_eq!(
        dict.get(b"BBox"),
        Some(&Object::Array(vec![
            Object::Int(0),
            Object::Int(0),
            Object::Int(200),
            Object::Int(20)
        ]))
    );
    let fonts = dict
        .get(b"Resources")
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"Font")
        .unwrap();
    assert_eq!(
        fonts.as_dict().unwrap().get_ref(b"Helv"),
        Some(ObjRef::new(21, 0))
    );
    for needed in [
        &b"/Tx BMC"[..],
        b"W\nn\n",
        b"/Helv 12 Tf",
        b"0 0 1 rg",
        b"(Ada Lovelace) Tj",
        b"EMC",
    ] {
        assert!(
            contains(&data, needed),
            "{}",
            String::from_utf8_lossy(&data)
        );
    }
    assert!(!contains(&data, b"old"));

    let (_, city) = normal_appearance(&out, 11);
    let lines = city.windows(3).filter(|window| window == b"Tj\n").count();
    assert!(
        lines >= 2,
        "the multiline field shows each line: {}",
        String::from_utf8_lossy(&city)
    );

    let (_, size) = normal_appearance(&out, 15);
    assert!(
        contains(&size, b"(Large) Tj"),
        "a combo box shows the text of the option"
    );
    let (_, langs) = normal_appearance(&out, 19);
    for option in [&b"(en) Tj"[..], b"(fr) Tj", b"(de) Tj"] {
        assert!(contains(&langs, option));
    }
}

#[test]
fn a_password_field_keeps_its_text_out_of_the_file() {
    let base = form_pdf(&[("/T (name)", "/T (name) /Ff 8192"), REMOVE_SIGNATURE]);
    let error = fill_error(&base, &[("name", text("s3cr3t"))]);
    assert!(
        matches!(&error, CosError::Field { name, .. } if name == "name"),
        "{error:?}"
    );
    let out = fill(&base, &[("name", text("s3cr3t"))], &FillOptions::flatten());
    assert!(!contains(&out, b"s3cr3t") && !contains(&out, b"733363723374"));
    if let Some(text) = pdftotext(&out) {
        assert!(text.contains("******"), "{text:?}");
    }
}

#[test]
fn a_comb_field_puts_each_character_in_its_own_cell() {
    let base = form_pdf(&[("/T (name)", "/T (name) /Ff 16777216 /MaxLen 4")]);
    let out = fill(&base, &[("name", text("ABCD"))], &FillOptions::default());
    let (_, data) = normal_appearance(&out, 10);
    let cells = [&b"(A) Tj"[..], b"(B) Tj", b"(C) Tj", b"(D) Tj"];
    assert!(
        cells.iter().all(|cell| contains(&data, cell)),
        "{}",
        String::from_utf8_lossy(&data)
    );
}

#[test]
fn a_fill_refuses_a_value_that_the_field_cannot_take() {
    let base = form_pdf(&[]);
    let cases: [(&str, FillValue, &str); 8] = [
        ("missing", text("x"), "missing"),
        ("agree", text("x"), "agree"),
        ("color", select("Green"), "color"),
        ("size", select("XL"), "size"),
        ("sig", text("x"), "sig"),
        ("name", FillValue::Checked(true), "name"),
        (
            "size",
            FillValue::SelectMany(vec!["S".to_owned(), "M".to_owned()]),
            "size",
        ),
        ("langs", select("es"), "langs"),
    ];
    for (name, value, expected) in cases {
        let error = fill_error(&base, &[(name, value)]);
        assert!(
            matches!(&error, CosError::Field { name, .. } if name == expected),
            "{error:?}"
        );
    }
    let error = fill_error(&base, &[("name", text("a")), ("name", text("b"))]);
    assert!(matches!(error, CosError::Field { .. }), "{error:?}");
    let limited = form_pdf(&[("/T (name)", "/T (name) /MaxLen 3")]);
    let error = fill_error(&limited, &[("name", text("four"))]);
    assert!(matches!(error, CosError::Field { .. }), "{error:?}");
}

#[test]
fn a_fill_refuses_a_read_only_field_and_a_kid_that_inherits_the_flag() {
    let base = form_pdf(&[
        REMOVE_SIGNATURE,
        ("/T (name)", "/T (name) /Ff 1"),
        ("<</T (address)", "<</T (address) /Ff 1"),
        ("/Parent 16 0 R /Ff 4096", "/Parent 16 0 R"),
    ]);
    for values in [
        &[("name", text("x"))][..],
        &[("address.city", text("y"))],
        &[("agree", FillValue::Checked(true)), ("name", text("x"))],
    ] {
        let error = fill_error(&base, values);
        assert!(
            matches!(&error, CosError::Field { name, reason }
                if name == values[values.len() - 1].0 && reason.contains("read-only")),
            "{error:?}"
        );
    }
    let cleared = form_pdf(&[
        ("<</T (address)", "<</T (address) /Ff 1"),
        ("/Parent 16 0 R /Ff 4096", "/Parent 16 0 R /Ff 0"),
    ]);
    let out = fill(
        &cleared,
        &[("address.city", text("Paris"))],
        &FillOptions::default(),
    );
    assert_eq!(
        field(&fields(&out), "address.city").value,
        Some(FieldValue::Text("Paris".to_owned()))
    );
    let flat = fill(&base, &[], &FillOptions::flatten());
    assert!(fields(&flat).is_empty());
}

#[test]
fn a_check_box_with_no_appearance_gets_a_check_mark_for_yes() {
    let base = form_pdf(&[("/AP <</N <</Yes 40 0 R /Off 41 0 R>>>>", "")]);
    assert!(field(&fields(&base), "agree").options.is_empty());
    let out = fill(
        &base,
        &[("agree", FillValue::Checked(true))],
        &FillOptions::default(),
    );
    let filled = fields(&out);
    assert_eq!(
        field(&filled, "agree").value,
        Some(FieldValue::State("Yes".to_owned()))
    );
    assert_eq!(values(field(&filled, "agree")), ["Yes"]);
    let out = fill(
        &out,
        &[("agree", FillValue::Checked(false))],
        &FillOptions::default(),
    );
    assert_eq!(
        field(&fields(&out), "agree").value,
        Some(FieldValue::State("Off".to_owned()))
    );
}

#[test]
fn poppler_reads_the_filled_values_in_the_appearances() {
    let out = fill(&form_pdf(&[]), &standard_values(), &FillOptions::default());
    assert_eq!(pdfinfo_pages(&out).unwrap_or(1), 1);
    let Some(text) = pdftotext(&out) else {
        return;
    };
    for needed in ["Form page", "Ada Lovelace", "Large"] {
        assert!(text.contains(needed), "{needed} is not in {text:?}");
    }
    assert!(!text.contains("old"), "{text:?}");
}

#[test]
fn a_flatten_draws_each_appearance_on_the_page_and_removes_the_fields() {
    let out = fill(
        &form_pdf(&[REMOVE_SIGNATURE]),
        &standard_values(),
        &FillOptions::flatten(),
    );
    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let catalog = dict_of(&doc, doc.root().unwrap());
    for key in [
        &b"StructTreeRoot"[..],
        b"MarkInfo",
        b"Metadata",
        b"OCProperties",
    ] {
        assert!(
            catalog.get(key).is_some(),
            "{}",
            String::from_utf8_lossy(key)
        );
    }
    assert!(catalog.get(b"AcroForm").is_none());
    assert!(list_form_fields(&doc).unwrap().is_empty());
    assert!(doc.pages().unwrap()[0].dict.get(b"Annots").is_none());

    let Some(text) = pdftotext(&out) else {
        return;
    };
    for needed in [
        "Form page",
        "Ada Lovelace",
        "London on the",
        "Large",
        "Signed by Ada",
    ] {
        assert!(text.contains(needed), "{needed} is not in {text:?}");
    }
}

#[test]
fn a_flatten_of_signatures_removes_the_form() {
    let mut options = FillOptions::flatten();
    options.flatten_signatures = true;
    let out = fill(&form_pdf(&[]), &[], &options);
    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let catalog = dict_of(&doc, doc.root().unwrap());
    assert!(catalog.get(b"AcroForm").is_none());
    assert!(catalog.get(b"StructTreeRoot").is_some());
    assert!(list_form_fields(&doc).unwrap().is_empty());
    assert!(doc.pages().unwrap()[0].dict.get(b"Annots").is_none());
    if let Some(text) = pdftotext(&out) {
        assert!(
            text.contains("old") && text.contains("Signed by Ada"),
            "{text:?}"
        );
    }
}

#[test]
fn a_flatten_refuses_a_signed_or_certified_form_and_writes_nothing() {
    let certified = form_pdf(&[
        REMOVE_SIGNATURE,
        ("/Type /Catalog", "/Type /Catalog /Perms <</DocMDP 50 0 R>>"),
    ]);
    for base in [form_pdf(&[]), certified] {
        let source = SliceSource(base.as_slice());
        let doc = CosDoc::open(&source, no_repair()).unwrap();
        let mut out = Vec::new();
        let error = fill_form(
            &doc,
            &[("name", text("Ada"))],
            &FillOptions::flatten(),
            &mut out,
        )
        .unwrap_err();
        assert!(matches!(error, CosError::Invalid(_)), "{error:?}");
        assert!(out.is_empty(), "{} bytes before the error", out.len());
    }
}

#[test]
fn a_radio_group_keeps_one_button_on_and_never_turns_on_two() {
    let base = form_pdf(&[]);
    for value in [FillValue::Checked(false), select("Off")] {
        let error = fill_error(&base, &[("color", value)]);
        assert!(
            matches!(&error, CosError::Field { name, .. } if name == "color"),
            "{error:?}"
        );
    }
    let twins = form_pdf(&[("/Blue 43 0 R", "/Red 43 0 R")]);
    for value in [FillValue::Checked(true), select("Red")] {
        let error = fill_error(&twins, &[("color", value)]);
        assert!(
            matches!(&error, CosError::Field { name, .. } if name == "color"),
            "{error:?}"
        );
    }
    let unison = form_pdf(&[
        ("/Blue 43 0 R", "/Red 43 0 R"),
        ("/Ff 49152", "/Ff 33603584"),
    ]);
    let out = fill(
        &unison,
        &[("color", select("Red"))],
        &FillOptions::default(),
    );
    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    for widget in [13, 14] {
        let dict = dict_of(&doc, ObjRef::new(widget, 0));
        assert_eq!(dict.get(b"AS"), Some(&Object::Name("Red".into())));
    }
}

#[test]
fn a_flatten_maps_the_bbox_of_the_appearance_onto_the_widget_rect() {
    let out = fill(&form_pdf(&[REMOVE_SIGNATURE]), &[], &FillOptions::flatten());
    let source = SliceSource(out.as_slice());
    let doc = CosDoc::open(&source, no_repair()).unwrap();
    let page = &doc.pages().unwrap()[0];
    let streams = page.dict.get(b"Contents").unwrap().as_array().unwrap();
    let last = streams.last().unwrap().as_reference().unwrap();
    let found = doc.get_object(last).unwrap();
    let data = doc.decode_stream(found.as_stream().unwrap()).unwrap();
    let text = String::from_utf8_lossy(&data);
    assert!(text.contains("1 0 0 1 72 700 cm\n/Fm0 Do"), "{text}");
    assert!(text.contains("1 0 0 1 72 560 cm\n/Fm"), "{text}");
}

#[test]
fn a_flatten_regenerates_the_appearances_that_the_form_needs() {
    let base = form_pdf(&[
        ("/SigFlags 3", "/SigFlags 3 /NeedAppearances true"),
        ("/V (old) /Rect", "/V (Grace) /Rect"),
        REMOVE_SIGNATURE,
    ]);
    let out = fill(&base, &[], &FillOptions::flatten());
    let Some(text) = pdftotext(&out) else {
        return;
    };
    assert!(text.contains("Grace") && !text.contains("old"), "{text:?}");
}

#[test]
fn a_cancel_stops_a_fill_before_a_byte_is_written() {
    let base = form_pdf(&[]);
    let token = CancelToken::new();
    let limits = CosLimits {
        cancel: Some(token.clone()),
        ..no_repair()
    };
    let source = SliceSource(base.as_slice());
    let doc = CosDoc::open(&source, limits).unwrap();
    token.cancel();
    let mut out = Vec::new();
    let error = fill_form(&doc, &standard_values(), &FillOptions::default(), &mut out).unwrap_err();
    assert!(matches!(error, CosError::Cancelled), "{error:?}");
    assert!(out.is_empty());
}
