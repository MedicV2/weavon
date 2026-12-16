use weavon_cos::{
    CosError, CosLimits, Dict, Limit, Name, ObjRef, Object, PdfString, StringForm, parse_object,
    write_object,
};

fn parse(text: &[u8]) -> Object {
    parse_object(text, &CosLimits::default()).unwrap()
}

fn parse_with(text: &[u8], limits: &CosLimits) -> Result<Object, CosError> {
    parse_object(text, limits)
}

fn written(object: &Object) -> Vec<u8> {
    let mut out = Vec::new();
    write_object(object, &mut out);
    out
}

fn string_bytes(object: &Object) -> &[u8] {
    &object.as_string().unwrap().bytes
}

#[test]
fn a_literal_string_keeps_balanced_parentheses_and_decodes_escapes() {
    assert_eq!(string_bytes(&parse(br"(a(b)c\)\(\\)")), br"a(b)c)(\");
    assert_eq!(
        string_bytes(&parse(br"(\053\53\0053\377\400)")),
        b"++\x053\xff\x00"
    );
    assert_eq!(string_bytes(&parse(br"(\n\r\t\b\f\q)")), b"\n\r\t\x08\x0cq");
    assert_eq!(
        string_bytes(&parse(b"(ab\\\r\ncd\\\nef\\\rgh)")),
        b"abcdefgh"
    );
    assert_eq!(string_bytes(&parse(b"(a\r\nb\rc\nd)")), b"a\nb\nc\nd");
    assert_eq!(parse(b"(x)").as_string().unwrap().form, StringForm::Literal);
}

#[test]
fn a_hex_string_skips_white_space_and_pads_an_odd_digit() {
    let string = parse(b"<48 65\n6c6C 6f7>");
    assert_eq!(string, Object::String(PdfString::hex(b"Hellop".to_vec())));
    assert_eq!(parse(b"<>"), Object::String(PdfString::hex(Vec::new())));
}

#[test]
fn a_name_decodes_hex_escapes_and_keeps_a_lone_number_sign() {
    let names = parse(b"[/A#20B /#41 /a#zz / /x#2F]");
    let expected: Vec<Object> = ["A B", "A", "a#zz", "", "x/"]
        .iter()
        .map(|text| Object::Name(Name::from(*text)))
        .collect();
    assert_eq!(names, Object::Array(expected));
}

#[test]
fn comments_and_each_form_of_end_of_line_separate_tokens() {
    let items = parse(b"[1%comment\r2\n3\r\n%x\n4\x0c5\t6\x007]");
    assert_eq!(items, Object::Array((1..=7).map(Object::Int).collect()));
}

#[test]
fn numbers_read_as_integers_or_reals() {
    let numbers = parse(b"[+17 -98 0 34.5 -3.62 +123.6 4. -.002 0.0 99999999999999999999]");
    let expected = vec![
        Object::Int(17),
        Object::Int(-98),
        Object::Int(0),
        Object::Real(34.5),
        Object::Real(-3.62),
        Object::Real(123.6),
        Object::Real(4.0),
        Object::Real(-0.002),
        Object::Real(0.0),
        Object::Real(1e20),
    ];
    assert_eq!(numbers, Object::Array(expected));
}

#[test]
fn two_integers_and_r_are_a_reference_and_other_integers_stay() {
    let items = parse(b"[1 0 R 2 3 4 0 R 5 70000 0 R]");
    let expected = vec![
        Object::Ref(ObjRef::new(1, 0)),
        Object::Int(2),
        Object::Int(3),
        Object::Ref(ObjRef::new(4, 0)),
        Object::Int(5),
        Object::Ref(ObjRef::new(70000, 0)),
    ];
    assert_eq!(items, Object::Array(expected));
}

#[test]
fn a_repeated_dictionary_key_keeps_its_place_and_takes_the_last_value() {
    let dict = parse(b"<</A 1 /B 2 /A 3 /C null>>");
    let dict = dict.as_dict().unwrap();
    let keys: Vec<&[u8]> = dict.iter().map(|(key, _)| key.as_bytes()).collect();
    assert_eq!(keys, [&b"A"[..], b"B", b"C"]);
    assert_eq!(dict.get_int(b"A"), Some(3));
    assert_eq!(dict.get(b"C"), None);
}

#[test]
fn a_large_dictionary_with_a_repeated_key_keeps_one_entry() {
    let text: String = (0..40)
        .map(|index| format!("/K{} {index} ", index % 30))
        .collect();
    let dict = parse(format!("<<{text}>>").as_bytes());
    let dict = dict.as_dict().unwrap();
    assert_eq!(dict.len(), 30);
    assert_eq!(dict.get_int(b"K5"), Some(35));
    assert_eq!(
        dict.iter().next().map(|(key, _)| key.as_bytes()),
        Some(&b"K0"[..])
    );
}

#[test]
fn malformed_input_is_a_malformed_error() {
    let inputs: [&[u8]; 12] = [
        b"[1 2", b"<</A>>", b"<</A 1", b"(abc", b"<4G>", b")", b"{", b"1 2", b"--5", b"1.2.3",
        b"<<1 2>>", b"",
    ];
    for input in inputs {
        let error = parse_with(input, &CosLimits::default()).unwrap_err();
        assert!(
            matches!(error, CosError::Malformed { .. }),
            "{input:?} gave {error:?}"
        );
    }
}

#[test]
fn a_deep_nesting_bomb_stops_at_the_depth_limit() {
    let arrays = "[".repeat(100_000);
    assert!(matches!(
        parse_with(arrays.as_bytes(), &CosLimits::default()),
        Err(CosError::Limit(Limit::Depth))
    ));
    let dicts = "<</A ".repeat(100_000);
    assert!(matches!(
        parse_with(dicts.as_bytes(), &CosLimits::default()),
        Err(CosError::Limit(Limit::Depth))
    ));
    let limits = CosLimits {
        max_depth: 2,
        ..CosLimits::default()
    };
    assert!(parse_with(b"[[1]]", &limits).is_ok());
    assert!(matches!(
        parse_with(b"[[[1]]]", &limits),
        Err(CosError::Limit(Limit::Depth))
    ));
}

#[test]
fn the_limits_stop_large_containers_strings_and_names() {
    let limits = CosLimits {
        max_entries: 3,
        max_string_len: 4,
        max_name_len: 2,
        ..CosLimits::default()
    };
    assert!(parse_with(b"[1 [2] ]", &limits).is_ok());
    assert!(matches!(
        parse_with(b"[1 [2 3]]", &limits),
        Err(CosError::Limit(Limit::Entries))
    ));
    assert!(parse_with(b"(abcd)", &limits).is_ok());
    assert!(matches!(
        parse_with(b"(abcde)", &limits),
        Err(CosError::Limit(Limit::StringLen))
    ));
    assert!(matches!(
        parse_with(b"<0102030405>", &limits),
        Err(CosError::Limit(Limit::StringLen))
    ));
    assert!(matches!(
        parse_with(b"/abc", &limits),
        Err(CosError::Limit(Limit::NameLen))
    ));
}

#[test]
fn write_object_writes_one_canonical_form() {
    let mut dict = Dict::new();
    dict.insert("Type", Object::Name(Name::from("Page")));
    dict.insert(
        "Kids",
        Object::Array(vec![
            Object::Ref(ObjRef::new(4, 0)),
            Object::Null,
            Object::Bool(true),
        ]),
    );
    dict.insert(
        "T",
        Object::String(PdfString::literal(b"a(b)\\\n\x01\xe9".to_vec())),
    );
    dict.insert("H", Object::String(PdfString::hex(vec![0xab, 0x01])));
    dict.insert("N", Object::Name(Name::from("A B#/")));
    dict.insert(
        "R",
        Object::Array(vec![
            Object::Real(2.0),
            Object::Real(-0.5),
            Object::Real(f64::NAN),
        ]),
    );
    assert_eq!(
        written(&Object::Dict(dict)),
        b"<</Type /Page /Kids [4 0 R null true] /T (a\\(b\\)\\\\\\n\\001\xe9) /H <AB01> /N /A#20B#23#2F /R [2.0 -0.5 0.0]>>"
    );
}

#[test]
fn a_written_object_reads_back_equal() {
    let every_byte: Vec<u8> = (0..=255).collect();
    let mut inner = Dict::new();
    inner.insert(
        Name::new(every_byte.clone()),
        Object::String(PdfString::literal(every_byte.clone())),
    );
    inner.insert("Hex", Object::String(PdfString::hex(every_byte)));
    let object = Object::Array(vec![
        Object::Null,
        Object::Bool(false),
        Object::Int(i64::MIN),
        Object::Int(i64::MAX),
        Object::Real(0.1),
        Object::Real(-1e-7),
        Object::Real(123_456_789.125),
        Object::Real(1e300),
        Object::Real(f64::MAX),
        Object::Real(-f64::MAX),
        Object::Real(f64::MIN_POSITIVE),
        Object::Real(-5e-324),
        Object::Ref(ObjRef::new(u32::MAX, u16::MAX)),
        Object::Dict(inner),
        Object::Array(vec![Object::Array(Vec::new()), Object::Dict(Dict::new())]),
    ]);
    let bytes = written(&object);
    let read = parse(&bytes);
    assert_eq!(read, object);
    assert_eq!(written(&read), bytes);
}
