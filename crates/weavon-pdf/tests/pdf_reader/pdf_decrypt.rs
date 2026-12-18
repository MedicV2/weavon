use super::*;
use weavon_core::{Error, Password};
use weavon_pdf::{
    STREAM_SKIPPED_DIAGNOSTIC_CODE, copy_pdf_page, extract_pdf_audit_surface, extract_pdf_pages,
};

struct Locked {
    name: &'static str,
    user: &'static str,
    owner: &'static str,
    text: &'static str,
    title: &'static str,
}

const LOCKED: [Locked; 8] = [
    Locked {
        name: "rc4-40.pdf",
        user: "user40",
        owner: "owner40",
        text: "Weavon reads the RC4 40 bit text.\n",
        title: "RC4 40",
    },
    Locked {
        name: "rc4-128.pdf",
        user: "user128",
        owner: "owner128",
        text: "Weavon reads the RC4 128 bit text.\n",
        title: "RC4 128",
    },
    Locked {
        name: "rc4-128-pdfdoc-password.pdf",
        user: "€uro-pässwort",
        owner: "owner-euro",
        text: "A PDFDocEncoding password opens this file.\n",
        title: "PDFDoc password",
    },
    Locked {
        name: "rc4-r2-length-128.pdf",
        user: "user-r2",
        owner: "owner-r2",
        text: "Revision 2 keeps a 40 bit key.\n",
        title: "RC4 R2",
    },
    Locked {
        name: "aes-128-length-40.pdf",
        user: "aes-v4",
        owner: "owner-v4",
        text: "Version 4 keeps a 128 bit key.\n",
        title: "AES V4",
    },
    Locked {
        name: "aes-128.pdf",
        user: "aes128",
        owner: "owner-aes128",
        text: "Weavon reads the AES-128 text in an object stream.\n\
               The identity crypt filter keeps this text clear.\n\
               The named crypt filter runs before Flate.\n",
        title: "AES 128",
    },
    Locked {
        name: "aes-256-r5.pdf",
        user: "r5-user",
        owner: "r5-owner",
        text: "Weavon reads the AES-256 revision 5 text.\n",
        title: "AES 256 R5",
    },
    Locked {
        name: "aes-256-r6.pdf",
        user: "r6-user",
        owner: "r6-owner",
        text: "Weavon reads the AES-256 revision 6 text.\n",
        title: "AES 256 R6",
    },
];

/// Reads a file that `tools/encrypted_fixtures.py write` writes.
fn fixture(name: &str) -> Vec<u8> {
    let path = format!(
        "{}/tests/fixtures/encrypted/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read(&path).unwrap_or_else(|error| panic!("{path}: {error}"))
}

fn with_password(password: Option<&str>) -> ReaderOptions {
    let mut options = ReaderOptions::default();
    options.password = password.map(Password::new).unwrap_or_default();
    options
}

fn open(name: &str, password: Option<&str>) -> weavon_core::Result<(Pandoc, Context)> {
    let mut context = Context::pure();
    let doc = read_pdf(&fixture(name), &with_password(password), &mut context)?;
    Ok((doc, context))
}

fn assert_reads(name: &str, password: Option<&str>, text: &str, title: &str) {
    let (doc, _) = open(name, password).unwrap_or_else(|error| panic!("{name}: {error}"));
    assert_eq!(block_text(&doc.blocks), text, "{name}");
    assert_eq!(
        doc.meta.0.get("title"),
        Some(&MetaValue::MetaInlines(words(title))),
        "{name}"
    );
}

fn parse_error(name: &str, password: Option<&str>) -> String {
    match open(name, password) {
        Err(error @ Error::Parse(_)) => error.to_string(),
        other => panic!("{name}: expected a parse error, got {other:?}"),
    }
}

#[test]
fn pdf_decrypt_opens_a_file_with_only_an_owner_password() {
    assert_reads(
        "owner-only-rc4-128.pdf",
        None,
        "Weavon opens the owner only file.\n",
        "Owner only",
    );
}

#[test]
fn pdf_decrypt_opens_an_aes_256_file_with_only_an_owner_password() {
    assert_reads(
        "aes-256-r6-objects.pdf",
        None,
        "Weavon reads the AES-256 text in an object stream.\n\
         The identity crypt filter keeps this text clear.\n\
         The named crypt filter runs before Flate.\n",
        "AES 256 objects",
    );
}

#[test]
fn pdf_decrypt_takes_a_revision_6_password_after_saslprep() {
    let name = "aes-256-r6-saslprep.pdf";
    let text = "A SASLprep password opens this file.\n";
    let owner = "\u{f6}".repeat(70);
    for password in [
        "\u{fb01}\u{a0}U\u{308}ni\u{308}code",
        "fi \u{dc}n\u{ef}code",
        "\u{fb01}\u{3000}\u{dc}\u{ad}n\u{ef}code",
        &owner,
        &owner[..126],
    ] {
        assert_reads(name, Some(password), text, "AES 256 SASLprep");
    }
    let message = parse_error(name, Some(&owner[..124]));
    assert!(message.contains("does not open"), "{message}");
}

#[test]
fn pdf_decrypt_refuses_perms_that_do_not_match_the_dictionary() {
    let bytes = fixture("aes-256-r6-bad-perms.pdf");
    let mut permissions = fixture("aes-256-r6.pdf");
    let at = permissions
        .windows(6)
        .position(|window| window == b"/P -4 ")
        .expect("the /P entry");
    permissions[at + 4] = b'8';
    for (pdf, password) in [
        (bytes.clone(), "perms-user"),
        (bytes, "perms-owner"),
        (permissions, "r6-user"),
    ] {
        let mut context = Context::pure();
        let message = match read_pdf(&pdf, &with_password(Some(password)), &mut context) {
            Err(error @ Error::Parse(_)) => error.to_string(),
            other => panic!("{password}: expected a parse error, got {other:?}"),
        };
        assert_eq!(
            message, "PDF: the encryption dictionary of the file is not valid",
            "{password}"
        );
    }
}

#[test]
fn pdf_decrypt_opens_each_file_with_the_user_or_the_owner_password() {
    for file in LOCKED {
        assert_reads(file.name, Some(file.user), file.text, file.title);
        assert_reads(file.name, Some(file.owner), file.text, file.title);
    }
}

#[test]
fn pdf_decrypt_asks_for_a_missing_password() {
    for file in LOCKED {
        for password in [None, Some("")] {
            let message = parse_error(file.name, password);
            assert!(
                message.contains("needs a password"),
                "{}: {message}",
                file.name
            );
        }
    }
}

#[test]
fn pdf_decrypt_refuses_a_wrong_password_and_does_not_show_it() {
    let secret = "wrong-secret-42";
    for file in LOCKED {
        let message = parse_error(file.name, Some(secret));
        assert!(
            message.contains("does not open"),
            "{}: {message}",
            file.name
        );
        assert!(!message.contains(secret), "{}: {message}", file.name);
    }
    let options = format!("{:?}", with_password(Some(secret)));
    assert!(options.contains("Password([REDACTED])"), "{options}");
    assert!(!options.contains(secret), "{options}");
}

#[test]
fn pdf_decrypt_skips_a_stream_with_aes_data_that_is_not_valid() {
    let (doc, context) = open("aes-128-bad-padding.pdf", None).expect("open the file");
    assert_eq!(block_text(&doc.blocks), "The valid stream survives.\n");
    assert!(has_code(&context, STREAM_SKIPPED_DIAGNOSTIC_CODE));
    assert_eq!(doc.meta.0.get("title"), None);
}

/// Returns the text of `bytes` from `start` to the next `end`.
fn between(bytes: &[u8], start: &str, end: &str) -> String {
    let text = String::from_utf8_lossy(bytes);
    let from = text.find(start).expect("the start text");
    let to = from + text[from..].find(end).expect("the end text");
    text[from..to].to_owned()
}

/// Returns a one-page file with the encryption of aes-128-bad-padding.pdf,
/// which has only an owner password. `objects` start at object 4, and the
/// encryption dictionary follows them. It has no `/Length`, so version 4
/// gives the key length.
fn owner_only_aes(page: &str, objects: &[Vec<u8>]) -> Vec<u8> {
    let bytes = fixture("aes-128-bad-padding.pdf");
    let encrypt = between(&bytes, "<< /Filter /Standard", "\nendobj").replace(" /Length 128", "");
    let id = between(&bytes, "/ID [", "] >>");
    let mut all = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R {page} >>").into_bytes(),
    ];
    all.extend_from_slice(objects);
    all.push(encrypt.into_bytes());
    let trailer = format!("/Root 1 0 R /Encrypt {} 0 R {id}]", all.len());
    classic_pdf(&all, &trailer)
}

#[test]
fn pdf_decrypt_keeps_the_contents_of_a_signature_clear() {
    let objects = [
        b"<< /Type /Sig /Contents <3082000102> >>".to_vec(),
        b"<< /ByteRange [0 10 20 30] /Contents <3082000102> >>".to_vec(),
        b"<< /Type /Annot /Contents <3082000102> >>".to_vec(),
    ];
    let page = "/Resources << /A 4 0 R /B 5 0 R /C 6 0 R >>";
    let copy =
        copy_pdf_page(&owner_only_aes(page, &objects), 1, &Context::pure()).expect("copy the page");
    let text = String::from_utf8_lossy(&copy);
    assert_eq!(text.matches("/Contents <3082000102>").count(), 2, "{text}");
}

#[test]
fn pdf_decrypt_reads_strings_in_a_stream_dictionary() {
    let source = fixture("owner-only-rc4-128.pdf");
    let object_6_title = between(&source, "/Title <", ">");
    let encrypt = between(&source, "<< /Filter /Standard", "\nendobj");
    let id = between(&source, "/ID [", "] >>");
    let pdf = classic_pdf(
        &[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
            b"<< /Type /Page /Parent 2 0 R /Contents 6 0 R >>".to_vec(),
            encrypt.into_bytes(),
            b"null".to_vec(),
            stream(&format!("/Names [<< {object_6_title}> >>]"), b""),
        ],
        &format!("/Root 1 0 R /Encrypt 4 0 R {id}]"),
    );
    let copy = copy_pdf_page(&pdf, 1, &Context::pure()).expect("copy the page");
    let text = String::from_utf8_lossy(&copy);
    let title = b"Owner only"
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<String>();
    assert!(text.contains(&format!("/Title <{title}>")), "{text}");
}

#[test]
fn pdf_decrypt_refuses_stream_data_over_the_limit_before_it_decrypts_it() {
    let pdf = owner_only_aes(
        "/Contents 4 0 R",
        &[stream("", &vec![0u8; (16 << 20) + 32])],
    );
    let error = read_error(&pdf);
    assert!(error.contains("decodes to more than"), "{error}");
}

#[test]
fn pdf_decrypt_audit_reports_a_jpeg_that_does_not_decrypt() {
    let audit = |filter: &str| {
        let image = stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
                 /BitsPerComponent 8 {filter}"
            ),
            &[0u8; 17],
        );
        let name = b"/DCTDecode".to_vec();
        let pdf = owner_only_aes("/Resources << /XObject << /Im1 4 0 R >> >>", &[image, name]);
        extract_pdf_audit_surface(&pdf).expect("audit the file")
    };
    let clear = audit("/Filter [/Crypt /DCTDecode] /DecodeParms [<< /Name /Identity >> null]");
    assert_eq!(clear.embedded_jpegs.len(), 1);
    assert_eq!(clear.embedded_jpegs[0].1, [0u8; 17]);
    assert_eq!(clear.incomplete_reasons, Vec::<String>::new());
    for filter in ["/Filter /DCTDecode", "/Filter [5 0 R]"] {
        let bad = audit(filter);
        assert!(bad.embedded_jpegs.is_empty(), "{filter}");
        let reasons = bad.incomplete_reasons.join("\n");
        assert!(reasons.contains("Im1"), "{filter}: {reasons:?}");
    }
}

#[test]
fn pdf_decrypt_copies_a_page_without_the_encryption() {
    let bytes = fixture("owner-only-rc4-128.pdf");
    let context = Context::pure();
    let pages = extract_pdf_pages(&bytes, &context).expect("open the file");
    assert_eq!(pages.page_count(), 1);
    let copy = copy_pdf_page(&bytes, 1, &context).expect("copy the page");
    assert!(!copy.windows(8).any(|window| window == b"/Encrypt"));
    let (doc, _) = read(&copy);
    assert_eq!(
        block_text(&doc.blocks),
        "Weavon opens the owner only file.\n"
    );
}

#[test]
fn pdf_decrypt_refuses_a_security_handler_that_is_not_standard() {
    let pdf = classic_pdf(
        &[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [] /Count 0 >>".to_vec(),
            b"<< /Filter /Adobe.PubSec /V 4 /R 4 >>".to_vec(),
        ],
        "/Root 1 0 R /Encrypt 3 0 R",
    );
    let message = read_error(&pdf);
    assert!(
        message.contains("which the reader does not support"),
        "{message}"
    );
}

#[test]
fn pdf_decrypt_refuses_an_encryption_dictionary_that_is_not_valid() {
    let o = "00".repeat(32);
    let zeros = |count: usize| "00".repeat(count);
    let aes_256 = |o: usize, u: usize, oe: usize, ue: usize, perms: usize| {
        format!(
            "/V 5 /R 6 /O <{}> /U <{}> /OE <{}> /UE <{}> /Perms <{}>",
            zeros(o),
            zeros(u),
            zeros(oe),
            zeros(ue),
            zeros(perms)
        )
    };
    for entries in [
        format!("/V 2 /R 4 /O <{o}> /U <{o}>"),
        format!("/V 4 /R 2 /O <{o}> /U <{o}>"),
        format!("/V 4 /R 3 /O <{o}> /U <{o}>"),
        format!("/V 1 /R 3 /O <{}> /U <{o}>", "00".repeat(31)),
        format!("/V 1 /R 3 /O <{o}> /U <{}>", "00".repeat(31)),
        format!("/V 5 /R 4 /O <{o}> /U <{o}>"),
        format!("/V 4 /R 6 /O <{o}> /U <{o}>"),
        format!("/V 4 /R 4 /O <{o}> /U <{o}> /CF << /StdCF << /CFM /AESV3 >> >> /StmF /StdCF"),
        aes_256(48, 48, 32, 32, 16) + " /CF << /StdCF << /CFM /AESV2 >> >> /StrF /StdCF",
        aes_256(48, 48, 32, 32, 16) + " /CF << /StdCF << /CFM /V2 >> >> /EFF /StdCF",
        aes_256(48, 48, 32, 32, 16).replace("/V 5", "/V 2"),
        aes_256(47, 48, 32, 32, 16),
        aes_256(48, 47, 32, 32, 16),
        aes_256(48, 48, 31, 32, 16),
        aes_256(48, 48, 32, 31, 16),
        aes_256(48, 48, 32, 32, 15),
    ] {
        let pdf = classic_pdf(
            &[
                b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
                b"<< /Type /Pages /Kids [] /Count 0 >>".to_vec(),
                format!("<< /Filter /Standard /P -4 {entries} >>").into_bytes(),
            ],
            "/Root 1 0 R /Encrypt 3 0 R /ID [<00> <00>]",
        );
        let mut context = Context::pure();
        let message = match read_pdf(&pdf, &with_password(Some("any")), &mut context) {
            Err(error @ Error::Parse(_)) => error.to_string(),
            other => panic!("{entries}: expected a parse error, got {other:?}"),
        };
        assert_eq!(
            message, "PDF: the encryption dictionary of the file is not valid",
            "{entries}"
        );
    }
}

#[test]
fn pdf_decrypt_reads_empty_aes_data_and_skips_a_partial_block() {
    for (length, skipped) in [(0, false), (1, true), (15, true), (17, true)] {
        let pdf = owner_only_aes("/Contents 4 0 R", &[stream("", &vec![0u8; length])]);
        let mut context = Context::pure();
        let doc = read_pdf(&pdf, &ReaderOptions::default(), &mut context)
            .unwrap_or_else(|error| panic!("{length} bytes: {error}"));
        assert!(doc.blocks.is_empty(), "{length} bytes");
        let warned = has_code(&context, STREAM_SKIPPED_DIAGNOSTIC_CODE);
        assert_eq!(warned, skipped, "{length} bytes");
    }
}

#[test]
fn pdf_decrypt_refuses_a_revision_after_6() {
    let pdf = classic_pdf(
        &[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [] /Count 0 >>".to_vec(),
            b"<< /Filter /Standard /V 5 /R 7 /P -4 >>".to_vec(),
        ],
        "/Root 1 0 R /Encrypt 3 0 R /ID [<00> <00>]",
    );
    let message = read_error(&pdf);
    assert!(
        message.contains("the file uses /R 7, which the reader does not support"),
        "{message}"
    );
}

/// The text of crypt-filters.pdf. `tools/encrypted_fixtures.py check`
/// shows with Poppler that the key of each stream is the key of the crypt
/// filter that the stream names.
const CRYPT_FILTERS_TEXT: &str = "Weavon reads the default AES stream.\n\
    The identity crypt filter keeps this text clear.\n\
    An indirect identity filter keeps this text clear.\n\
    The AES crypt filter runs before Flate.\n\
    The RC4 crypt filter adds no salt to the key.\n\
    An indirect filter list names the RC4 crypt filter.\n\
    Indirect parameters name the AES crypt filter.\n\
    An indirect filter name selects the RC4 crypt filter.\n";

#[test]
fn pdf_decrypt_uses_the_crypt_filter_that_a_stream_names() {
    let (doc, context) = open("crypt-filters.pdf", None).expect("open the file");
    assert_eq!(block_text(&doc.blocks), CRYPT_FILTERS_TEXT);
    assert!(!has_code(&context, STREAM_SKIPPED_DIAGNOSTIC_CODE));
}

#[test]
fn pdf_decrypt_copies_a_page_without_the_crypt_filters() {
    let bytes = fixture("crypt-filters.pdf");
    let copy = copy_pdf_page(&bytes, 1, &Context::pure()).expect("copy the page");
    let text = String::from_utf8_lossy(&copy);
    assert!(!text.contains("/Crypt"), "{text}");
    let (doc, _) = read(&copy);
    assert_eq!(block_text(&doc.blocks), CRYPT_FILTERS_TEXT);
}

#[test]
fn pdf_decrypt_refuses_to_copy_a_stream_that_does_not_decrypt() {
    let bytes = fixture("aes-128-bad-padding.pdf");
    let copy = copy_pdf_page(&bytes, 1, &Context::pure());
    assert!(matches!(copy, Err(Error::Parse(_))), "{copy:?}");
    let context = Context::pure();
    let pages = extract_pdf_pages(&bytes, &context).unwrap();
    assert_eq!(
        pages.into_page_blocks().next().unwrap().unwrap_err(),
        copy.unwrap_err()
    );
}
