use std::io;

use weavon_core::byte_source::{ByteSource, SliceSource};

use super::{crlf, parse, parse_bytes};
use crate::message::{
    AttachmentBodies, Disposition, Message, MessageError, MessageLimits, MessageWarning, Part,
    TransferEncoding,
};

fn encoded(encoding: &str, body: &str) -> Message {
    parse(&format!(
        "Content-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: {encoding}\r\n\r\n{body}"
    ))
}

fn paths(parts: &[Part]) -> Vec<&str> {
    parts.iter().map(|part| part.path.as_str()).collect()
}

fn malformed_base64() -> Vec<MessageWarning> {
    vec![MessageWarning::MalformedBase64 { path: "1".into() }]
}

fn base64_lines(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for group in bytes.chunks(3) {
        let word = group.iter().enumerate().fold(0u32, |word, (index, &byte)| {
            word | u32::from(byte) << (16 - 8 * index)
        });
        for index in 0..4 {
            text.push(if index <= group.len() {
                char::from(ALPHABET[(word >> (18 - 6 * index) & 63) as usize])
            } else {
                '='
            });
        }
    }
    let lines: Vec<&str> = text
        .as_bytes()
        .chunks(76)
        .map(|line| std::str::from_utf8(line).unwrap())
        .collect();
    lines.join("\r\n")
}

#[test]
fn quoted_printable_joins_soft_breaks_and_decodes_utf8_octets() {
    let message = encoded(
        "quoted-printable",
        "Gr=C3=BC=C3=9Fe aus K=C3=B6ln, eine lange Zeile die umbricht=\r\n und weiter geht.\r\nEnde =E6=97=\r\n=A5=E2=82=AC",
    );
    assert_eq!(
        message.text_body().unwrap().text(),
        "Grüße aus Köln, eine lange Zeile die umbricht und weiter geht.\r\nEnde 日€"
    );
    assert_eq!(
        message.root().transfer_encoding,
        TransferEncoding::QuotedPrintable
    );
    assert!(message.warnings().is_empty());
}

#[test]
fn quoted_printable_drops_white_space_at_line_ends_but_not_before_a_soft_break() {
    let message = encoded("quoted-printable", "a  \r\nb\t=\r\nc \t\nd");
    assert_eq!(message.root().body, b"a\r\nb\tc\nd");
}

#[test]
fn a_bad_quoted_printable_escape_stays_as_text_with_a_warning() {
    let message = encoded("Quoted-Printable", "50=% off =ZZ caf=c3=a9 =4");
    assert_eq!(message.root().text(), "50=% off =ZZ café =4");
    assert_eq!(
        message.warnings(),
        [MessageWarning::MalformedQuotedPrintable { path: "1".into() }]
    );
}

#[test]
fn base64_in_folded_lines_decodes_every_byte() {
    let bytes: Vec<u8> = (0..=255).cycle().take(768).collect();
    let lines = base64_lines(&bytes);
    assert!(lines.contains("\r\n"));
    let message = encoded("base64", &lines);
    assert_eq!(message.root().body, bytes);
    assert!(message.warnings().is_empty());
}

#[test]
fn base64_decodes_each_padding_form() {
    for (text, bytes) in [
        ("Zg==", "f"),
        ("Zm8=", "fo"),
        ("Zm9v", "foo"),
        ("Zg", "f"),
        ("Zg==Zm9v", "ffoo"),
        ("SGVsbG8sIHdvcmxkIQ==", "Hello, world!"),
        ("", ""),
    ] {
        let message = encoded("BASE64", text);
        assert_eq!(message.root().body, bytes.as_bytes(), "{text}");
        assert!(message.warnings().is_empty(), "{text}");
    }
}

#[test]
fn base64_with_one_lone_character_gives_a_warning() {
    for text in ["Z", "Zm9vY", "Z=Zm9v"] {
        let message = encoded("base64", text);
        assert_eq!(message.warnings(), malformed_base64(), "{text}");
    }
    assert_eq!(encoded("base64", "Z=Zm9v").root().body, b"foo");
}

#[test]
fn base64_skips_characters_outside_the_alphabet_with_a_warning() {
    let message = encoded("base64", "SGVs*bG8s\tIHdv-cmxk IQ==");
    assert_eq!(message.root().body, b"Hello, world!");
    assert_eq!(message.warnings(), malformed_base64());
}

#[test]
fn binary_and_8bit_bodies_keep_every_byte() {
    for encoding in ["binary", "8bit", "7bit"] {
        let mut input = format!("Content-Transfer-Encoding: {encoding}\n\n").into_bytes();
        input.extend_from_slice(b"\0\xFF\r\x80\n\r\n");
        let message = parse_bytes(&input);
        assert_eq!(message.root().body, b"\0\xFF\r\x80\n\r\n");
    }
}

#[test]
fn an_unknown_transfer_encoding_keeps_the_body() {
    let message = encoded("X-UUEncode", "begin 644 a\n");
    assert_eq!(
        message.root().transfer_encoding,
        TransferEncoding::Other("x-uuencode".into())
    );
    assert_eq!(message.root().body, b"begin 644 a\n");
}

const ALTERNATIVE: &str = "From: a@example.org\nContent-Type: multipart/alternative; boundary=\"=_alt\"\n\n--=_alt\nContent-Type: text/plain; charset=utf-8\n\nPlain\n--=_alt\nContent-Type: text/html; charset=utf-8\n\n<b>Rich</b>\n--=_alt--\n";

#[test]
fn multipart_alternative_gives_the_text_body_and_the_html_body() {
    let message = parse(&crlf(ALTERNATIVE));
    assert_eq!(paths(message.parts()), ["1", "1.1", "1.2"]);
    assert!(message.root().body.is_empty());
    assert_eq!(message.text_body().unwrap().text(), "Plain");
    assert_eq!(message.html_body().unwrap().text(), "<b>Rich</b>");
    assert_eq!(message.attachments().count(), 0);
    assert!(message.warnings().is_empty());
}

#[test]
fn multipart_with_lf_line_breaks_splits_the_same_way() {
    let lf = parse(ALTERNATIVE);
    let crlf = parse(&crlf(ALTERNATIVE));
    assert_eq!(paths(lf.parts()), paths(crlf.parts()));
    for (lf, crlf) in lf.parts().iter().zip(crlf.parts()) {
        assert_eq!(lf.body, crlf.body);
        assert_eq!(lf.headers, crlf.headers);
    }
}

#[test]
fn multipart_mixed_gives_a_base64_attachment() {
    let message = parse(&crlf(
        "Content-Type: multipart/mixed; boundary=mix\n\n--mix\n\nSee the file.\n--mix\nContent-Type: application/pdf; name=\"old.pdf\"\nContent-Disposition: attachment; filename=\"report.pdf\"\nContent-Transfer-Encoding: base64\n\nJVBERi0x\nLjQK\n--mix--\n",
    ));
    let attachments: Vec<&Part> = message.attachments().collect();
    assert_eq!(attachments.len(), 1);
    let pdf = attachments[0];
    assert_eq!(pdf.path, "1.2");
    assert!(pdf.content_type.is("application", "pdf"));
    assert_eq!(pdf.filename.as_deref(), Some("report.pdf"));
    assert_eq!(pdf.disposition, Some(Disposition::Attachment));
    assert_eq!(pdf.transfer_encoding, TransferEncoding::Base64);
    assert_eq!(pdf.body, b"%PDF-1.4\n");
    assert_eq!(message.text_body().unwrap().text(), "See the file.");
}

#[test]
fn skipped_attachment_bodies_keep_their_names_types_lengths_and_warnings() {
    let text = crlf(
        "Content-Type: multipart/mixed; boundary=mix\n\n--mix\nContent-Transfer-Encoding: quoted-printable\n\nSee the =\nfiles.\n\
         --mix\nContent-Type: application/pdf\nContent-Disposition: attachment; filename=\"report.pdf\"\nContent-Transfer-Encoding: base64\n\nJVBERi0x\nLjQK!\n\
         --mix\nContent-Type: text/csv; name=\"a.csv\"\nContent-Transfer-Encoding: quoted-printable\n\nq,t=\n\nQ3,12=3D\n\
         --mix\nContent-Type: image/png\nContent-Disposition: inline; filename=\"logo.png\"\nContent-Transfer-Encoding: base64\n\niVBORw==\n\
         --mix\nContent-Type: message/rfc822\nContent-Disposition: attachment\n\nSubject: Inner\n\nhello\n\
         --mix--\n",
    );
    let limits = MessageLimits::default();
    let kept = Message::parse(text.as_bytes(), limits).unwrap();
    let skipped = Message::parse_with(text.as_bytes(), limits, AttachmentBodies::Skip).unwrap();
    let from_source = Message::parse_source_with(
        &SliceSource(text.as_bytes()),
        limits,
        AttachmentBodies::Skip,
    )
    .unwrap();
    assert_eq!(from_source, skipped);
    assert_eq!(skipped.warnings(), kept.warnings());
    assert_eq!(
        skipped.warnings(),
        [MessageWarning::MalformedBase64 { path: "1.2".into() }]
    );
    let lengths: Vec<(&str, usize, usize)> = skipped
        .parts()
        .iter()
        .map(|part| (part.path.as_str(), part.body.len(), part.body_len))
        .collect();
    assert_eq!(
        lengths,
        [
            ("1", 0, 0),
            ("1.1", 14, 14),
            ("1.2", 0, 9),
            ("1.3", 0, 11),
            ("1.4", 4, 4),
            ("1.5", 23, 23),
        ]
    );
    for (skipped, kept) in skipped.parts().iter().zip(kept.parts()) {
        assert_eq!(skipped.body_len, kept.body.len(), "{}", kept.path);
        let mut without_body = kept.clone();
        without_body.body = skipped.body.clone();
        assert_eq!(*skipped, without_body);
    }
    assert_eq!(kept.parts()[2].body, b"%PDF-1.4\n");
    assert_eq!(skipped.text_body().unwrap().text(), "See the files.");
    let inner = skipped.parts()[5].nested_message.as_deref().unwrap();
    assert_eq!(inner.subject(), Some("Inner"));
}

#[test]
fn a_skipped_base64_attachment_has_the_length_and_warnings_of_the_decoded_one() {
    let mut bodies = vec![String::new()];
    let mut last = bodies.clone();
    for _ in 0..7 {
        last = last
            .iter()
            .flat_map(|body| ['A', '=', ' ', '!'].map(|c| format!("{body}{c}")))
            .collect();
        bodies.extend_from_slice(&last);
    }
    for body in bodies {
        let text = format!(
            "Content-Disposition: attachment\r\nContent-Transfer-Encoding: base64\r\n\r\n{body}"
        );
        let parse = |bodies| {
            Message::parse_with(text.as_bytes(), MessageLimits::default(), bodies).unwrap()
        };
        let (kept, skipped) = (parse(AttachmentBodies::Keep), parse(AttachmentBodies::Skip));
        assert_eq!(skipped.root().body_len, kept.root().body.len(), "{body:?}");
        assert_eq!(skipped.warnings(), kept.warnings(), "{body:?}");
    }
}

#[test]
fn a_long_skipped_base64_attachment_has_the_length_and_warnings_of_the_decoded_one() {
    let line =
        b"QUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVphYmNkZWZnaGlqa2xtbm9wcXJzdHV2d3h5ejAxMjM0NTY3ODkrLw";
    let mut bodies = Vec::new();
    for at in 0..line.len() {
        for byte in 0..=u8::MAX {
            let mut body = line.to_vec();
            body[at] = byte;
            bodies.push(body);
        }
    }
    let groups: [&[u8]; 5] = [b"QUJDREVG", b"QQ==", b"QUI=", b"=", b"\r\n"];
    let mut last = vec![Vec::new()];
    for _ in 0..5 {
        last = last
            .iter()
            .flat_map(|body| groups.map(|group| [body.as_slice(), group].concat()))
            .collect();
        bodies.extend_from_slice(&last);
    }
    for body in bodies {
        let text = [
            b"Content-Disposition: attachment\r\nContent-Transfer-Encoding: base64\r\n\r\n"
                .as_slice(),
            &body,
        ]
        .concat();
        let parse = |bodies| Message::parse_with(&text, MessageLimits::default(), bodies).unwrap();
        let (kept, skipped) = (parse(AttachmentBodies::Keep), parse(AttachmentBodies::Skip));
        let body = String::from_utf8_lossy(&body);
        assert_eq!(skipped.root().body_len, kept.root().body.len(), "{body:?}");
        assert_eq!(skipped.warnings(), kept.warnings(), "{body:?}");
    }
}

#[test]
fn a_delimiter_after_a_body_of_any_length_and_bytes_ends_the_part() {
    for len in 0..=17 {
        for byte in [0x00, b'\t', b'\n', 0x0B, b'\r', b'-', 0x80, 0x8A, u8::MAX] {
            let body = vec![byte; len];
            let text = [
                b"Content-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\n\r\n".as_slice(),
                &body,
                b"\r\n--b\r\n\r\nend\r\n--b--\r\n",
            ]
            .concat();
            let message = parse_bytes(&text);
            assert_eq!(message.parts()[1].body, body, "{len} x {byte:#04x}");
            assert_eq!(message.parts()[2].body, b"end", "{len} x {byte:#04x}");
        }
    }
}

#[test]
fn a_skipped_attachment_counts_toward_the_limits() {
    let text = crlf(
        "Content-Type: multipart/mixed; boundary=mix\n\n--mix\n\nhi\n\
         --mix\nContent-Disposition: attachment; filename=\"a.bin\"\nContent-Transfer-Encoding: base64\n\nAAAAAAAA\n\
         --mix--\n",
    );
    let limits = MessageLimits {
        max_part_bytes: 5,
        ..MessageLimits::default()
    };
    for bodies in [AttachmentBodies::Keep, AttachmentBodies::Skip] {
        assert_eq!(
            Message::parse_with(text.as_bytes(), limits, bodies),
            Err(MessageError::PartTooLarge {
                path: "1.2".into(),
                limit: 5
            })
        );
    }
}

#[test]
fn multipart_related_parts_keep_their_content_id() {
    let message = parse(&crlf(
        "Content-Type: multipart/related; boundary=rel; type=\"text/html\"\n\n--rel\nContent-Type: text/html\n\n<img src=\"cid:logo@example.org\">\n--rel\nContent-Type: image/png\nContent-ID: <logo@example.org>\nContent-Disposition: inline\n\nPNG\n--rel--\n",
    ));
    let image = &message.parts()[2];
    assert_eq!(image.content_id.as_deref(), Some("logo@example.org"));
    assert!(!image.is_attachment());
    assert_eq!(message.content_type().param("type"), Some("text/html"));
}

#[test]
fn nested_multiparts_have_dotted_paths_in_depth_first_order() {
    let message = parse(&crlf(
        "Content-Type: multipart/mixed; boundary=outer\n\n--outer\nContent-Type: multipart/alternative; boundary=inner\n\n--inner\n\nplain\n--inner\nContent-Type: text/html\n\nhtml\n--inner--\n--outer\nContent-Type: image/gif\nContent-Disposition: attachment; filename=a.gif\n\nGIF\n--outer--\n",
    ));
    assert_eq!(
        paths(message.parts()),
        ["1", "1.1", "1.1.1", "1.1.2", "1.2"]
    );
    assert_eq!(message.parts()[2].body, b"plain");
    assert_eq!(message.parts()[3].body, b"html");
    assert_eq!(message.parts()[4].body, b"GIF");
}

#[test]
fn the_preamble_and_the_epilogue_are_not_parts() {
    let message = parse(&crlf(
        "Content-Type: multipart/mixed; boundary=b\n\nThis is a MIME message.\n--b\n\nA\n--b--\ntrailing text\n--b\n\nnot a part\n",
    ));
    assert_eq!(paths(message.parts()), ["1", "1.1"]);
    assert_eq!(message.parts()[1].body, b"A");
}

#[test]
fn a_missing_close_delimiter_keeps_the_last_part_with_a_warning() {
    let message = parse(&crlf(
        "Content-Type: multipart/mixed; boundary=b\n\n--b\n\nA\n--b\n\nB tail\n",
    ));
    assert_eq!(message.parts()[2].body, b"B tail\r\n");
    assert_eq!(
        message.warnings(),
        [MessageWarning::MissingCloseDelimiter { path: "1".into() }]
    );
}

#[test]
fn a_line_that_starts_with_the_boundary_and_continues_is_not_a_delimiter() {
    let message = parse(&crlf(
        "Content-Type: multipart/mixed; boundary=foo\n\n--foo\n\na\n--foobar\n--foo--x\n--foo--\n",
    ));
    assert_eq!(message.parts().len(), 2);
    assert_eq!(message.parts()[1].body, b"a\r\n--foobar\r\n--foo--x");
}

#[test]
fn delimiter_lines_can_end_with_white_space() {
    let message = parse(&crlf(
        "Content-Type: multipart/mixed; boundary=b\n\n--b \t\n\nA\n--b-- \n",
    ));
    assert_eq!(message.parts()[1].body, b"A");
    assert!(message.warnings().is_empty());
}

#[test]
fn empty_parts_have_no_headers_and_no_body() {
    let message = parse(&crlf(
        "Content-Type: multipart/mixed; boundary=b\n\n--b\n--b\n\n--b\n\nC\n--b--\n",
    ));
    assert_eq!(paths(message.parts()), ["1", "1.1", "1.2", "1.3"]);
    for part in &message.parts()[1..3] {
        assert!(part.headers.is_empty());
        assert!(part.body.is_empty());
        assert!(part.content_type.is("text", "plain"));
    }
    assert_eq!(message.parts()[3].body, b"C");
}

#[test]
fn a_multipart_without_a_usable_boundary_is_one_part_with_a_warning() {
    for content_type in [
        "multipart/mixed",
        "multipart/mixed; boundary=\"\"",
        "multipart/mixed; boundary=zz",
    ] {
        let message = parse(&format!(
            "Content-Type: {content_type}\n\n--b\n\nA\n--b--\n"
        ));
        assert_eq!(message.parts().len(), 1, "{content_type}");
        assert_eq!(message.root().body, b"--b\n\nA\n--b--\n");
        assert_eq!(
            message.warnings(),
            [MessageWarning::MissingBoundary { path: "1".into() }]
        );
    }
}

#[test]
fn digest_parts_without_a_type_are_messages() {
    let message = parse(&crlf(
        "Content-Type: multipart/digest; boundary=d\n\n--d\n\nSubject: First\n\none\n--d\nContent-Type: text/plain\n\nnot a message\n--d--\n",
    ));
    let first = &message.parts()[1];
    assert!(first.content_type.is("message", "rfc822"));
    assert_eq!(first.body, b"Subject: First\r\n\r\none");
    let nested = first.nested_message.as_deref().unwrap();
    assert_eq!(nested.subject(), Some("First"));
    assert_eq!(nested.root().path, "1.1.1");
    assert_eq!(nested.text_body().unwrap().text(), "one");
    assert!(message.parts()[2].nested_message.is_none());
    assert_eq!(message.text_body().unwrap().path, "1.2");
}

#[test]
fn a_forwarded_message_parses_with_paths_under_its_part() {
    let message = parse(&crlf(
        "Subject: Fwd\nContent-Type: multipart/mixed; boundary=outer\n\n--outer\nContent-Type: text/plain\n\nSee below.\n--outer\nContent-Type: message/rfc822\n\nSubject: Inner\nContent-Type: multipart/alternative; boundary=inner\n\n--inner\nContent-Type: text/plain\n\ninner text\n--inner\nContent-Type: text/html\n\n<p>inner</p>\n--inner--\n--outer--\n",
    ));
    assert_eq!(paths(message.parts()), ["1", "1.1", "1.2"]);
    assert_eq!(message.subject(), Some("Fwd"));
    assert_eq!(message.text_body().unwrap().text(), "See below.");
    let inner = message.parts()[2].nested_message.as_deref().unwrap();
    assert_eq!(paths(inner.parts()), ["1.2.1", "1.2.1.1", "1.2.1.2"]);
    assert_eq!(inner.subject(), Some("Inner"));
    assert_eq!(inner.text_body().unwrap().text(), "inner text");
    assert_eq!(inner.html_body().unwrap().text(), "<p>inner</p>");
}

#[test]
fn a_base64_message_part_decodes_before_it_parses() {
    let message = parse(&crlf(
        "Content-Type: message/rfc822\nContent-Transfer-Encoding: base64\n\nU3ViamVjdDogSW5uZXINCg0KaGVsbG8gaW5uZXINCg==\n",
    ));
    assert_eq!(
        message.root().body,
        b"Subject: Inner\r\n\r\nhello inner\r\n"
    );
    let inner = message.root().nested_message.as_deref().unwrap();
    assert_eq!(inner.subject(), Some("Inner"));
    assert_eq!(inner.root().body, b"hello inner\r\n");
}

#[test]
fn latin1_and_windows_1252_bodies_decode_to_text() {
    let mut input = b"Content-Type: multipart/mixed; boundary=b\n\n--b\nContent-Type: text/plain; charset=ISO-8859-1\n\nGr\xFC\xDFe \x80\n--b\nContent-Type: text/plain; charset=\"windows-1252\"\n\n\x80 \x93hi\x94 \x81".to_vec();
    input.extend_from_slice(b"\n--b--\n");
    let message = parse_bytes(&input);
    assert_eq!(message.parts()[1].text(), "Grüße \u{80}");
    assert_eq!(message.parts()[2].text(), "€ \u{201C}hi\u{201D} \u{FFFD}");
    assert_eq!(message.parts()[2].charset.as_deref(), Some("windows-1252"));
}

#[test]
fn an_unknown_body_character_set_decodes_as_utf8_with_a_warning() {
    let message = parse("Content-Type: text/plain; charset=x-klingon\n\ncafé \u{FFFD}");
    assert_eq!(message.root().text(), "café \u{FFFD}");
    assert_eq!(
        message.warnings(),
        [MessageWarning::UnknownCharset {
            path: "1".into(),
            charset: "x-klingon".into()
        }]
    );
}

#[test]
fn parse_source_reads_the_whole_source() {
    let text = crlf(ALTERNATIVE);
    let source = SliceSource(text.as_bytes());
    let message = Message::parse_source(&source, MessageLimits::default()).unwrap();
    assert_eq!(message, parse(&text));
}

struct Failing;

impl ByteSource for Failing {
    fn len(&self) -> u64 {
        10
    }

    fn read_at(&self, _offset: u64, _buf: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::other("disk gone"))
    }
}

#[test]
fn a_failing_source_gives_an_io_error() {
    let error = Message::parse_source(&Failing, MessageLimits::default()).unwrap_err();
    assert!(matches!(&error, MessageError::Io { detail } if detail.contains("disk gone")));
    assert_eq!(error.code(), "E_IO");
}

#[test]
fn a_quoted_printable_equals_sign_at_the_end_of_the_body_stays_with_a_warning() {
    let message = encoded("quoted-printable", "50%=");
    assert_eq!(message.root().body, b"50%=");
    assert_eq!(
        message.warnings(),
        [MessageWarning::MalformedQuotedPrintable { path: "1".into() }]
    );
}

#[test]
fn quoted_printable_keeps_form_feeds_and_carriage_returns_at_line_ends() {
    for text in ["a\x0c\r\nb", "a\r\r\nb"] {
        let message = encoded("quoted-printable", text);
        assert_eq!(message.root().body, text.as_bytes(), "{text:?}");
    }
}

#[test]
fn base64_with_stray_or_truncated_padding_gives_a_warning() {
    for (text, bytes) in [
        ("Zg=", "f"),
        ("Zm9v=", "foo"),
        ("====", ""),
        ("Zg====", "f"),
    ] {
        let message = encoded("base64", text);
        assert_eq!(message.root().body, bytes.as_bytes(), "{text}");
        assert_eq!(message.warnings(), malformed_base64(), "{text}");
    }
    let message = encoded("base64", "Zg=\r\n=");
    assert_eq!(message.root().body, b"f");
    assert!(message.warnings().is_empty());
}

#[test]
fn a_close_delimiter_that_ends_the_input_with_a_carriage_return_closes_the_multipart() {
    let message = parse("Content-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\n\r\nA\r\n--b--\r");
    assert_eq!(message.parts().len(), 2);
    assert_eq!(message.parts()[1].body, b"A");
    assert!(message.warnings().is_empty());
}
