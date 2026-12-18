use weavon::ast::{Block, Inline, Meta, MetaValue, Pandoc};
use weavon::{Context, Error, LogMessage, Result, Verbosity};

use super::input::{
    extension_of, format_spec, guess_format, input_files, keeps_tabs, utf8_error_offset,
};
use super::metadata::{apply_metadata, group_by_key};
use super::{
    Captures, clean_template, convert, decode, expand_tabs, is_binary_format, is_html_format,
    log_text, remove_east_asian_line_breaks, run, shift_headings, supports_embed_resources,
    write_log,
};
use crate::settings::{Eol, Filter, Settings};

use weavon::PureHost;

#[test]
fn cli_reports_each_deprecated_writer_name_once() {
    for alias in ["asciidoctor", "markdown_github"] {
        let (result, ctx) = convert_files(&[("in.md", "x")], &["in.md"], |s| {
            s.from = Some("markdown".into());
            s.to = Some(alias.into());
        });
        assert_eq!(result.unwrap(), "x\n");
        assert_eq!(
            ctx.log()
                .iter()
                .filter(|m| matches!(m, LogMessage::Deprecated(name, _) if name == alias))
                .count(),
            1
        );
    }
}

#[test]
fn the_native_line_ending_follows_the_platform() {
    let (result, _) = convert_files(&[("in.md", "# a\n\nb\n")], &["in.md"], |s| {
        s.from = Some("markdown".into());
        s.to = Some("html".into());
        s.eol = Eol::Native;
    });
    let expected = if cfg!(windows) {
        "<h1 id=\"a\">a</h1>\r\n<p>b</p>\r\n"
    } else {
        "<h1 id=\"a\">a</h1>\n<p>b</p>\n"
    };
    assert_eq!(result.unwrap(), expected);
    assert!(Eol::Crlf.is_crlf());
    assert!(!Eol::Lf.is_crlf());
    assert_eq!(Eol::Native.is_crlf(), cfg!(windows));
    assert_eq!(Settings::default().eol, Eol::Native);
}

#[test]
fn toc_gives_headings_automatic_identifiers() {
    for (from, toc, id) in [
        ("markdown-auto_identifiers", true, "top"),
        ("markdown_strict", true, "top"),
        ("markdown_phpextra", true, "top"),
        (
            "markdown-auto_identifiers+gfm_auto_identifiers",
            true,
            "top",
        ),
        ("markdown-auto_identifiers", false, ""),
        ("commonmark", true, ""),
        ("gfm-gfm_auto_identifiers", true, ""),
        ("gfm", true, "top"),
    ] {
        let (result, _) = convert_files(&[("in.md", "# Top\n")], &["in.md"], |s| {
            s.from = Some(from.into());
            s.to = Some("native".into());
            s.toc = toc;
        });
        assert_eq!(
            result.unwrap(),
            format!("[ Header 1 ( \"{id}\" , [] , [] ) [ Str \"Top\" ] ]\n"),
            "-f {from}, toc {toc}"
        );
    }
}

#[test]
fn direct_ms_recognizes_an_empty_pdf_engine_variable() {
    let (result, _) = convert_files(&[("in.md", "[x](u)")], &["in.md"], |s| {
        s.from = Some("markdown".into());
        s.to = Some("ms".into());
        s.variables.push((
            "pdf-engine".into(),
            crate::settings::VarValue::Text(String::new()),
        ));
    });
    assert!(result.unwrap().contains(".pdfhref W"));
}

#[test]
fn direct_ms_uses_the_selected_pdf_engine() {
    let (result, _) = convert_files(&[("in.md", "[x](u)")], &["in.md"], |s| {
        s.to = Some("ms".into());
        s.from = Some("markdown".into());
        s.pdf_engine = Some("pdfroff".into());
    });
    assert!(result.unwrap().contains(".pdfhref W"));
}

#[test]
fn embeds_html_before_setting_the_line_endings() {
    for standalone in [false, true] {
        for format in [
            "html", "html4", "html5", "revealjs", "s5", "slidy", "slideous", "dzslides",
        ] {
            let (result, _) = convert_files(&[("in.md", "<BR/>\n")], &["in.md"], |s| {
                s.from = Some("markdown-smart".into());
                s.to = Some(format.into());
                s.standalone = standalone;
                s.embed_resources = true;
                s.eol = Eol::Crlf;
            });
            let text = result.unwrap();
            assert!(text.contains("<BR />"), "{format}: {text}");
            assert!(!text.replace("\r\n", "").contains('\n'), "{format}");
            if !standalone {
                assert!(text.ends_with("\r\n"), "{format}: {text}");
            }
        }
    }
    assert!(!supports_embed_resources("chunkedhtml"));
}

#[test]
fn leading_section_supplies_the_title() {
    let input = "# Outer\n\n:::: {.section}\n\n# Inner\n\n::: {.section}\n# Nested\n:::\n\n::::\n";
    let (result, _) = convert_files(&[("in.md", input)], &["in.md"], |s| {
        s.from = Some("markdown".into());
        s.shift_heading_level_by = -1;
    });
    let doc = weavon::ast::json::from_json(&result.unwrap()).unwrap();
    assert_eq!(
        doc.meta
            .get("title")
            .map(weavon::shared::stringify_meta)
            .as_deref(),
        Some("Inner")
    );
    let [Block::Div(b)] = &doc.blocks[..] else {
        panic!("Expected a section");
    };
    let (_, blocks) = &**b;
    let [Block::Div(bx)] = &blocks[..] else {
        panic!("Expected a nested section");
    };
    let (_, nested) = &**bx;
    assert!(matches!(&nested[..], [Block::Para(_)]));
}

#[test]
fn file_scope_rewrites_ids_and_targets_for_multiple_inputs() {
    let files = [
        (
            "docs/First.md",
            "# Start\n\n::: {#example}\n[x]{#span} `code`{#code} [here](#start){#link} [next](docs/Next%20file.md#end) [file](docs/Next%20file.md) [other](Else.md#end) ![]( #start){#image}\n:::\n",
        ),
        ("docs/Next file.md", "# End\n\n~~~ {#sample}\ncode\n~~~\n"),
    ];
    let (result, _) = convert_files(&files, &["docs/First.md", "docs/Next file.md"], |s| {
        s.from = Some("markdown".into());
        s.file_scope = true;
    });
    let json = result.unwrap();
    for value in [
        "docs__first.md__start",
        "docs__first.md__example",
        "docs__first.md__span",
        "docs__first.md__code",
        "docs__first.md__link",
        "docs__first.md__image",
        "#docs__first.md__start",
        "#docs__next-file.md__end",
        "#docs__next-file.md",
        "Else.md#end",
        "docs__next-file.md__sample",
    ] {
        assert!(json.contains(&format!("\"{value}\"")), "{value}: {json}");
    }

    let (result, _) = convert_files(&files, &["docs/First.md"], |s| {
        s.from = Some("markdown".into());
        s.file_scope = true;
    });
    assert!(!result.unwrap().contains("docs__"));
}

#[test]
fn templates_lose_the_byte_order_mark_and_carriage_returns() {
    assert_eq!(clean_template(b"\xef\xbb\xbfa\r\nb\r".to_vec()), b"a\nb");
    assert_eq!(clean_template(b"a\xef\xbb\xbf".to_vec()), b"a\xef\xbb\xbf");
}

#[test]
fn tabs_expand_to_the_next_stop() {
    let expand = |text, stop| expand_tabs(text, stop, 1 << 20).unwrap_or_default();
    assert_eq!(expand("a\tb\n\tc", 4), "a   b\n    c");
    assert_eq!(expand("abcd\te", 4), "abcd    e");
    assert_eq!(expand("a\tb", 0), "a\tb");
    assert_eq!(expand_tabs("a\tb", usize::MAX, 1 << 20), None);
    assert_eq!(expand_tabs("\t", 8, 8).as_deref(), Some("        "));
    assert_eq!(expand_tabs("\t", 9, 8), None);
}

#[test]
fn extension_of_gives_the_last_extension_of_the_file_name() {
    assert_eq!(extension_of("dir.x/out"), "");
    assert_eq!(extension_of("out.md.gz"), ".gz");
}

#[test]
fn format_specifications_must_start_with_a_letter() {
    assert_eq!(
        format_spec("").unwrap_err().to_string(),
        "Error parsing format '': (line 1, column 1):\nunexpected end of input"
    );
    assert_eq!(format_spec("-t").unwrap_err().exit_code(), 20);
    assert_eq!(format_spec("+x").unwrap_err().exit_code(), 20);
    // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> reads each other first character as part of a format name.
    assert_eq!(format_spec("#x").map(|s| s.name).ok(), Some("#x".into()));
    assert_eq!(
        format_spec("\u{fffd}").map(|s| s.name).ok(),
        Some("\u{fffd}".into())
    );
    assert_eq!(
        format_spec("JSON").map(|s| s.name).ok(),
        Some("json".into())
    );
}

#[test]
fn decoding_falls_back_to_latin1() {
    let mut context = Context::pure();
    assert_eq!(
        decode("f", b"\xef\xbb\xbfa\r\nb", &mut context).unwrap(),
        "a\nb"
    );
    assert!(context.log().is_empty());
    assert_eq!(decode("", b"a\xe9", &mut context).unwrap(), "a\u{e9}");
    assert_eq!(context.log(), [LogMessage::NotUtf8Encoded("input".into())]);
}

#[test]
fn decoding_rejects_binary_inputs_and_preserves_utf8_and_latin1_rules() {
    // Non-UTF-8 inputs starting with Pandoc's four binary magic headers fail with InputNotText.
    for (name, bytes) in [
        ("b.docx", b"PK\x03\x04\x14\x00\xff".as_slice()),
        ("b.pdf", b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n".as_slice()),
        ("b.doc", b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1".as_slice()),
        ("b.djvu", b"AT&TFORM\x00\x00\x00\x10DJVU\xff".as_slice()),
        ("b.djvm", b"AT&TFORM1234DJVM\xff".as_slice()),
    ] {
        let mut context = Context::pure();
        let err = decode(name, bytes, &mut context).unwrap_err();
        assert_eq!(err, Error::InputNotText(format!("file '{name}'").into()));
        assert_eq!(err.exit_code(), 95);
        assert!(context.log().is_empty());

        let mut stdin_ctx = Context::pure();
        let stdin_err = decode("", bytes, &mut stdin_ctx).unwrap_err();
        assert_eq!(stdin_err, Error::InputNotText("stdin".into()));
        assert_eq!(stdin_err.exit_code(), 95);
        assert!(stdin_ctx.log().is_empty());
    }

    // Valid UTF-8 is accepted even when it begins with a magic prefix.
    for bytes in [
        b"PK\x03\x04hello".as_slice(),
        b"%PDF-1.4\n".as_slice(),
        b"AT&TFORM1234DJVU".as_slice(),
        b"hello\x00world\n".as_slice(),
        b"h\x00i\x00\n\x00".as_slice(),
        b"\x00h\x00i\x00\n".as_slice(),
        b"".as_slice(),
    ] {
        let mut context = Context::pure();
        assert!(decode("ok.md", bytes, &mut context).is_ok());
        assert!(context.log().is_empty());
    }

    // UTF-8 BOM before invalid UTF-8 is not stripped and does not match binary magic.
    let mut context = Context::pure();
    let bom_latin1 = decode("bom.md", b"\xef\xbb\xbfcaf\xe9\n", &mut context).unwrap();
    assert_eq!(bom_latin1, "\u{ef}\u{bb}\u{bf}caf\u{e9}\n");
    assert_eq!(context.log(), [LogMessage::NotUtf8Encoded("bom.md".into())]);

    let mut bom_zip_ctx = Context::pure();
    assert!(decode("bom.zip", b"\xef\xbb\xbfPK\x03\x04\xff", &mut bom_zip_ctx).is_ok());
    assert_eq!(
        bom_zip_ctx.log(),
        [LogMessage::NotUtf8Encoded("bom.zip".into())]
    );

    // Non-UTF-8 PNG, gzip, and UTF-16 with BOM fall back to Latin-1 with a warning.
    for (name, bytes) in [
        (
            "img.png",
            b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\xff".as_slice(),
        ),
        (
            "arc.gz",
            b"\x1f\x8b\x08\x00\x00\x00\x00\x00\x00\x03\xff".as_slice(),
        ),
        ("u16le.md", b"\xff\xfeh\x00i\x00\n\x00".as_slice()),
        ("u16be.md", b"\xfe\xff\x00h\x00i\x00\n".as_slice()),
    ] {
        let mut ctx = Context::pure();
        assert!(decode(name, bytes, &mut ctx).is_ok(), "{name}");
        assert_eq!(ctx.log(), [LogMessage::NotUtf8Encoded(name.into())]);
    }
}

#[test]
fn many_leading_headings_take_linear_steps() {
    for size in [5_000, 20_000] {
        let mut doc = Pandoc {
            blocks: vec![Block::header(1, Default::default(), Vec::new()); size],
            ..Pandoc::default()
        };
        crate::steps::take();
        shift_headings(&mut doc, -1);
        assert!(doc.blocks.is_empty());
        assert!(crate::steps::take() <= size, "{size}");
    }
}

/// The wall-time form of `many_leading_headings_take_linear_steps`.
#[test]
fn many_leading_headings_finish_in_linear_time() {
    let run = |size: usize| {
        let mut doc = Pandoc {
            blocks: vec![Block::header(1, Default::default(), Vec::new()); size],
            ..Pandoc::default()
        };
        let start = std::time::Instant::now();
        shift_headings(&mut doc, -1);
        let time = start.elapsed();
        assert!(doc.blocks.is_empty());
        assert_eq!(
            doc.meta.get("title"),
            Some(&MetaValue::MetaInlines(Vec::new()))
        );
        time
    };
    assert_grows_linearly(run, 5_000);
}

/// Checks that four times the input takes less than ten times the time.
/// Each size runs five times and the fastest run counts, so that the
/// test does not fail on correct code when the machine is busy.
fn assert_grows_linearly(run: impl Fn(usize) -> std::time::Duration, small: usize) {
    let fastest = |size: usize| (0..5).map(|_| run(size)).min().unwrap_or_default();
    let small_time = fastest(small).max(std::time::Duration::from_micros(50));
    let large_time = fastest(small * 4);
    if std::env::var_os("WEAVON_TIMING").is_some() {
        assert!(
            large_time < small_time * 10,
            "{small}: {small_time:?}, {}: {large_time:?}",
            small * 4
        );
    }
}

#[test]
fn extreme_shifts_wrap_around_as_in_haskell() {
    // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> gives a paragraph for both limits of a 64-bit integer.
    for by in [i64::MAX, i64::MIN, i64::MIN + 1] {
        let mut doc = Pandoc {
            blocks: vec![Block::header(1, Default::default(), Vec::new())],
            ..Pandoc::default()
        };
        shift_headings(&mut doc, by);
        assert!(matches!(doc.blocks.as_slice(), [Block::Para(_)]), "{by}");
    }
    let mut doc = Pandoc {
        blocks: vec![Block::header(3, Default::default(), Vec::new())],
        ..Pandoc::default()
    };
    shift_headings(&mut doc, 2003764205206896639);
    assert!(matches!(
        doc.blocks.as_slice(),
        [Block::Header(b)] if b.0 == 2003764205206896642
    ));
}

#[test]
fn headings_shift_and_low_headings_become_paragraphs() {
    let mut doc = Pandoc {
        blocks: vec![
            Block::header(1, Default::default(), vec![Inline::Str("T".into())]),
            Block::header(2, Default::default(), vec![Inline::Str("S".into())]),
        ],
        ..Pandoc::default()
    };
    shift_headings(&mut doc, -1);
    assert_eq!(
        doc.meta.get("title"),
        Some(&MetaValue::MetaInlines(vec![Inline::Str("T".into())]))
    );
    assert!(matches!(doc.blocks.as_slice(), [Block::Header(b)] if b.0 == 1));
    let mut doc = Pandoc {
        blocks: vec![Block::header(1, Default::default(), Vec::new())],
        ..Pandoc::default()
    };
    shift_headings(&mut doc, -2);
    assert!(matches!(doc.blocks.as_slice(), [Block::Para(_)]));
    shift_headings(&mut doc, 0);
    assert!(doc.meta.is_empty());
}

pub(super) const EMPTY: &str = r#"{"pandoc-api-version":[1,23,1,2],"meta":{},"blocks":[]}"#;
const DOC: &str = r#"{"pandoc-api-version":[1,23,1,2],"meta":{"title":{"t":"MetaString","c":"D"}},"blocks":[{"t":"Header","c":[1,["a",[],[]],[{"t":"Str","c":"A"}]]},{"t":"Header","c":[2,["b",[],[]],[{"t":"Str","c":"B"}]]}]}"#;

pub(super) fn out_path(name: &str) -> String {
    let dir = std::env::temp_dir().join(format!("weavon-cli-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    dir.join(name).to_string_lossy().into_owned()
}

pub(super) fn convert_files(
    files: &[(&str, &str)],
    inputs: &[&str],
    change: impl FnOnce(&mut Settings),
) -> (Result<String>, Context) {
    let mut host = PureHost::default();
    for (name, text) in files {
        host.files.insert((*name).into(), text.as_bytes().to_vec());
    }
    let mut context = Context::new(Box::new(host));
    let mut settings = Settings {
        from: Some("json".to_owned()),
        to: Some("json".to_owned()),
        eol: Eol::Lf,
        ..Settings::default()
    };
    let name = format!(
        "out-{}.txt",
        files.len() * 31 + inputs.len() + context.log().len()
    );
    let output = out_path(&format!(
        "{}-{name}",
        std::thread::current()
            .name()
            .unwrap_or("t")
            .replace("::", "-")
    ));
    settings.output_file = Some(output.clone());
    change(&mut settings);
    let inputs: Vec<String> = inputs.iter().map(|s| (*s).to_owned()).collect();
    let result = convert(
        &settings,
        &inputs,
        "/u",
        &mut context,
        Captures::default(),
        None,
        false,
        false,
    )
    .map(|converted| String::from_utf8_lossy(&converted.into_bytes()).into_owned());
    (result, context)
}

#[test]
fn empty_bibliography_writes_zero_bytes() {
    for format in ["bibtex", "biblatex"] {
        let (result, _) = convert_files(&[("in.json", EMPTY)], &["in.json"], |settings| {
            settings.to = Some(format.to_owned());
        });
        assert_eq!(result.unwrap(), "");
    }
}

#[test]
fn converts_json_with_metadata_and_heading_shifts() {
    let (result, _) = convert_files(
        &[
            ("in.json", DOC),
            ("m.yaml", "x: [a, true]\ntitle: F\n"),
            ("/u/metadata/n.yaml", "y: z w\n"),
        ],
        &["in.json"],
        |s| {
            s.metadata_files = vec!["m.yaml".to_owned(), "n.yaml".to_owned()];
            s.metadata = vec![
                ("k".to_owned(), MetaValue::MetaBool(true)),
                ("k".to_owned(), MetaValue::MetaString("2".into())),
            ];
            s.bibliography = vec!["r.json".to_owned()];
            s.csl = Some("c.csl".to_owned());
            s.citation_abbreviations_options = vec!["a.json".to_owned()];
            s.shift_heading_level_by = 1;
            s.eol = Eol::Crlf;
        },
    );
    let text = result.unwrap();
    assert!(text.ends_with("}\r\n"));
    assert!(text.contains(
        r#""k":{"t":"MetaList","c":[{"t":"MetaBool","c":true},{"t":"MetaString","c":"2"}]}"#
    ));
    assert!(text.contains(r#""title":{"t":"MetaString","c":"D"}"#));
    assert!(text.contains(
        r#""y":{"t":"MetaInlines","c":[{"t":"Str","c":"z"},{"t":"Space"},{"t":"Str","c":"w"}]}"#
    ));
    assert!(text.contains(r#""csl":{"t":"MetaString","c":"c.csl"}"#));
    assert!(text.contains(r#""c":[2,["a""#));
}

#[test]
fn command_line_files_follow_the_defaults_input_files() {
    // Pandoc reads the file of the defaults file first, so a missing one fails the run.
    let settings = Settings {
        input_files: Some(vec!["missing.json".to_owned()]),
        ..Settings::default()
    };
    assert_eq!(
        input_files(&settings, vec!["a.json".to_owned()]),
        ["missing.json", "a.json"]
    );
    let ignore = Settings {
        ignore_args: true,
        ..settings
    };
    assert_eq!(
        input_files(&ignore, vec!["a.json".to_owned()]),
        ["missing.json"]
    );
}

#[test]
#[allow(
    clippy::mutable_key_type,
    reason = "the counter in the key does not change the order of the keys"
)]
fn many_metadata_values_take_linear_time() {
    // A key that counts its comparisons, so that the test counts steps
    // and does not depend on the load of the machine.
    #[derive(Debug)]
    struct Counted<'a>(usize, &'a std::cell::Cell<usize>);
    impl PartialEq for Counted<'_> {
        fn eq(&self, other: &Self) -> bool {
            self.1.set(self.1.get() + 1);
            self.0 == other.0
        }
    }
    impl Eq for Counted<'_> {}
    impl PartialOrd for Counted<'_> {
        fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
            Some(self.cmp(other))
        }
    }
    impl Ord for Counted<'_> {
        fn cmp(&self, other: &Self) -> std::cmp::Ordering {
            self.1.set(self.1.get() + 1);
            self.0.cmp(&other.0)
        }
    }
    let steps = |size: usize| {
        let counter = std::cell::Cell::new(0);
        let grouped = group_by_key((0..size).map(|i| (Counted(i % (size / 2), &counter), i)));
        assert_eq!(grouped.len(), size / 2);
        counter.get()
    };
    let (small, large) = (steps(10_000), steps(40_000));
    // n log n gives about 4.6 times the steps; a search of each group gives 16.
    assert!(large < small * 6, "{small} {large}");
    let mut doc = Pandoc::default();
    let settings = Settings {
        metadata: vec![
            ("a".to_owned(), MetaValue::MetaBool(true)),
            ("b".to_owned(), MetaValue::MetaBool(false)),
            ("a".to_owned(), MetaValue::MetaBool(false)),
        ],
        ..Settings::default()
    };
    apply_metadata(&mut doc, Meta::default(), &settings);
    assert_eq!(
        doc.meta.get("a"),
        Some(&MetaValue::MetaList(vec![
            MetaValue::MetaBool(true),
            MetaValue::MetaBool(false)
        ]))
    );
}

#[test]
fn standalone_json_has_no_final_newline_and_file_scope_reads_each_file() {
    let (result, _) = convert_files(
        &[("a.json", EMPTY), ("b.json", DOC)],
        &["a.json", "b.json"],
        |s| {
            s.standalone = true;
            s.file_scope = true;
        },
    );
    let text = result.unwrap();
    assert!(text.ends_with("]}"));
    assert!(text.contains(r#""Header""#));
}

#[test]
fn errors_before_the_reader_follow_pandoc() {
    let error = |change: fn(&mut Settings)| {
        convert_files(&[("in.json", EMPTY)], &["in.json"], change)
            .0
            .unwrap_err()
            .to_string()
    };
    assert_eq!(
        error(|s| s.from = Some("nosuch".to_owned())),
        "Unknown input format 'nosuch'"
    );
    assert_eq!(
        error(|s| s.to = Some("nosuch+smart".to_owned())),
        "Unknown output format 'nosuch'"
    );
    assert!(error(|s| s.from = Some("json+smart".to_owned())).starts_with("The extension 'smart'"));
    assert!(error(|s| s.to = Some(String::new())).starts_with("Error parsing format ''"));
    assert_eq!(
        error(|s| s.to = Some("pdf+smart".to_owned())),
        "Unknown output format 'pdf'"
    );
    assert_eq!(
        error(|s| s.template = Some("t".to_owned())),
        "Could not find data file 'templates/t.json'"
    );
    assert_eq!(
        error(|s| s.include_in_header = vec!["h".to_owned()]),
        "File 'h' not found in resource path"
    );
    assert!(
        error(|s| s.abbreviations = Some("ab".to_owned()))
            .starts_with("ab: withBinaryFile: does not exist")
    );
    assert!(error(|s| s.epub_metadata = Some("e".to_owned())).starts_with("e: withBinaryFile"));
    assert_eq!(
        error(|s| s.metadata_files = vec!["m".to_owned()]),
        "Could not find metadata file 'm'"
    );
    assert_eq!(
        error(|s| s.filters = vec![Filter::Lua("f.lua".to_owned())]),
        "Error running filter 'f.lua':\ncannot open f.lua: No such file or directory"
    );
    assert_eq!(
        error(|s| s.filters = vec![Filter::Json("nosuch-filter".to_owned())]),
        "Error running filter 'nosuch-filter':\nCould not find executable nosuch-filter"
    );
    assert_eq!(
        error(|s| {
            s.filters = vec![Filter::Citeproc];
            s.bibliography = vec!["r.json".to_owned()];
        }),
        "File 'r.json' not found in resource path"
    );
    assert_eq!(
        error(|s| {
            s.filters = vec![Filter::Citeproc];
            s.csl = Some("c.csl".to_owned());
        }),
        "File 'c.csl' not found in resource path"
    );
    assert!(
        convert_files(&[("in.json", EMPTY)], &["in.json"], |s| {
            s.filters = vec![Filter::Citeproc];
        })
        .0
        .is_ok()
    );
    assert!(
        convert_files(&[], &["nosuch.json"], |_| {})
            .0
            .unwrap_err()
            .to_string()
            .starts_with("nosuch.json: withBinaryFile: does not exist")
    );
}

#[test]
fn a_csl_value_gets_the_csl_extension_only_when_it_has_no_dot() {
    // Pandoc looks up one name in the resource path. It adds `.csl` to the
    // value only when the value has no dot.
    let style = weavon_data::csl::default_style();
    let files = [
        ("in.json", EMPTY),
        ("s", style),
        ("s2.csl", style),
        ("x.y/t.csl", style),
        ("sub/s2.csl", style),
    ];
    let cases = [
        ("none", "File 'none.csl' not found in resource path"),
        ("s", "File 's.csl' not found in resource path"),
        ("s2", "ok"),
        ("./s2", "File './s2' not found in resource path"),
        ("x.y/t", "File 'x.y/t' not found in resource path"),
        ("x.y/t.csl", "ok"),
        ("sub/none", "File 'sub/none.csl' not found in resource path"),
        ("sub/s2", "ok"),
        ("./sub/s2", "File './sub/s2' not found in resource path"),
    ];
    for (value, want) in cases {
        let result = convert_files(&files, &["in.json"], |s| {
            s.filters = vec![Filter::Citeproc];
            s.csl = Some(value.to_owned());
        })
        .0;
        let got = result.map_or_else(|error| error.to_string(), |_| "ok".to_owned());
        assert_eq!(got, want, "{value}");
    }
}

// <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->, template `$header-includes$|$include-before$|$include-after$`
// with each include file: `EF BB BF x` gives `x`, `a CR b` gives `ab`,
// `a CR LF b` gives `a LF b`, `x EF BB BF y` keeps the inner mark.
#[test]
fn found_files_reach_the_subsystem_errors() {
    let files = [
        ("in.json", EMPTY),
        ("r.xyz", ""),
        ("t.json", "$body$"),
        ("h", "x"),
        ("ab", "Mr.\n\nDr.\n"),
    ];
    let (result, _) = convert_files(&files, &["in.json"], |s| {
        s.filters = vec![Filter::Citeproc];
        s.bibliography = vec!["r.xyz".to_owned()];
    });
    assert_eq!(
        result.unwrap_err().to_string(),
        "Could not determine bibliography format for r.xyz"
    );
    let (result, _) = convert_files(&files, &["in.json"], |s| {
        s.template = Some("t.json".to_owned());
        s.include_after_body = vec!["h".to_owned()];
        s.abbreviations = Some("ab".to_owned());
        s.embed_resources = true;
        s.extract_media = Some("m".to_owned());
    });
    assert!(result.is_ok());
}

#[test]
fn a_failure_for_warnings_writes_no_output_but_the_log() {
    let input = out_path("latin1-input.json");
    let output = out_path("latin1-output.json");
    let log = out_path("latin1-log.json");
    let _ = std::fs::remove_file(&output);
    std::fs::write(&input, b"{\"pandoc-api-version\":[1,23,1,2],\"meta\":{\"a\":{\"t\":\"MetaString\",\"c\":\"\xe9\"}},\"blocks\":[]}").unwrap();
    let settings = Settings {
        from: Some("json".to_owned()),
        to: Some("json".to_owned()),
        output_file: Some(output.clone()),
        log_file: Some(log.clone()),
        fail_if_warnings: true,
        verbosity: Verbosity::Error,
        ..Settings::default()
    };
    assert_eq!(run(settings, vec![input]), Err(Error::FailOnWarning));
    assert!(!std::path::Path::new(&output).exists());
    assert!(
        std::fs::read_to_string(&log)
            .unwrap_or_default()
            .contains("NotUTF8Encoded")
    );
}

// `run` executes on a dedicated stack so deep documents do not overflow a small caller stack.
#[test]
fn run_is_safe_on_a_small_stack_for_deep_documents() {
    let check = || {
        for (depth, ok) in [(1_000, true), (10_000, true), (100_000, false)] {
            let input = out_path(&format!("deep-{depth}.json"));
            let output = out_path(&format!("deep-{depth}-out.json"));
            let open = r#"{"t":"BlockQuote","c":["#;
            let text = format!(
                r#"{{"pandoc-api-version":[1,23,1,2],"meta":{{}},"blocks":[{}{}{}]}}"#,
                open.repeat(depth),
                r#"{"t":"Para","c":[{"t":"Str","c":"x"}]}"#,
                "]}".repeat(depth)
            );
            std::fs::write(&input, &text).unwrap();
            let settings = Settings {
                from: Some("json".to_owned()),
                to: Some("json".to_owned()),
                output_file: Some(output.clone()),
                eol: Eol::Lf,
                ..Settings::default()
            };
            let result = run(settings, vec![input.clone()]);
            assert_eq!(result.is_ok(), ok, "{depth}: {result:?}");
            if ok {
                assert_eq!(std::fs::read_to_string(&output).unwrap(), text + "\n");
            }
            let _ = std::fs::remove_file(&input);
            let _ = std::fs::remove_file(&output);
        }
    };
    std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(check)
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn a_failed_conversion_writes_no_log() {
    let log = out_path("failed-log.json");
    std::fs::write(&log, "user file").unwrap();
    let settings = Settings {
        from: Some("json".to_owned()),
        to: Some("json".to_owned()),
        log_file: Some(log.clone()),
        ..Settings::default()
    };
    assert!(run(settings, vec![out_path("nosuch-input.json")]).is_err());
    assert_eq!(
        std::fs::read_to_string(&log).unwrap_or_default(),
        "user file"
    );
}

#[test]
fn a_directory_output_keeps_the_output_error_code() {
    use std::io::ErrorKind;

    let kind = if cfg!(windows) {
        ErrorKind::PermissionDenied
    } else {
        ErrorKind::IsADirectory
    };
    let error = super::write_error(".", "withFile", &kind.into());
    assert_eq!(error.record(&error.message(), None).code, "E_OUTPUT");
}

#[test]
fn a_log_to_a_directory_has_the_text_of_pandoc() {
    let folder = out_path("log-folder");
    std::fs::create_dir_all(&folder).unwrap();
    let error = write_log(&folder, &[]).unwrap_err();
    assert_eq!(
        error.to_string(),
        format!("{folder}: withBinaryFile: inappropriate type (Is a directory)")
    );
}

#[test]
fn the_log_has_the_form_of_pandoc() {
    assert_eq!(log_text(&[]), "[]");
    let text = log_text(&[
        LogMessage::NotUtf8Encoded("a.json".into()),
        LogMessage::CouldNotDeduceFormat(vec![".xyz".into()], "markdown".into()),
        LogMessage::LoadedResource("i".into(), "sub/i".into()),
    ]);
    assert_eq!(
        text,
        "[\n    {\n        \"type\": \"NotUTF8Encoded\",\n        \"verbosity\": \"WARNING\",\n        \"source\": \"a.json\",\n        \"pretty\": \"a.json is not UTF-8 encoded: falling back to latin1.\"\n    },\n    {\n        \"type\": \"CouldNotDeduceFormat\",\n        \"verbosity\": \"WARNING\",\n        \"extensions\": [\n            \".xyz\"\n        ],\n        \"format\": \"markdown\",\n        \"pretty\": \"Could not deduce format from file extension .xyz\\nDefaulting to markdown\"\n    },\n    {\n        \"type\": \"LoadedResource\",\n        \"verbosity\": \"INFO\",\n        \"for\": \"i\",\n        \"from\": \"sub/i\",\n        \"pretty\": \"Loaded i from sub/i\"\n    }\n]"
    );
}

#[test]
fn utf8_errors_name_the_byte_that_pandoc_names() {
    // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->: `ab\xe2\x82(` offset 4, `ab\xc3(` offset 3, `ab\xe2` offset 2, `a\x80b` offset 1.
    let offset = |bytes: &[u8]| {
        let valid = std::str::from_utf8(bytes)
            .err()
            .map_or(0, |e| e.valid_up_to());
        utf8_error_offset(bytes, valid)
    };
    assert_eq!(offset(b"ab\xe2\x82("), 4);
    assert_eq!(offset(b"ab\xc3("), 3);
    assert_eq!(offset(b"ab\xe2"), 2);
    assert_eq!(offset(b"a\x80b"), 1);
    assert_eq!(offset(b"\xe9t\xe9"), 1);
}

#[test]
fn latin1_input_gives_a_warning_and_a_log_file() {
    let mut context = Context::pure();
    let _ = decode("in.json", b"\xe9", &mut context).unwrap();
    let path = out_path("log.json");
    write_log(&path, context.log()).unwrap();
    let log = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(log.contains(r#""type": "NotUTF8Encoded""#));
    assert!(log.contains(r#""verbosity": "WARNING""#));
}

#[test]
fn soft_breaks_between_wide_characters_go() {
    let str = |text: &str| Inline::Str(text.into());
    let para = |inlines: Vec<Inline>| Pandoc {
        blocks: vec![Block::Para(inlines)],
        ..Pandoc::default()
    };
    let cases = [
        (vec![str("中"), Inline::SoftBreak, str("中")], 2),
        (
            vec![Inline::Emph(vec![str("中")]), Inline::SoftBreak, str("中")],
            2,
        ),
        (
            vec![
                str("中"),
                Inline::SoftBreak,
                Inline::code(Default::default(), "中".into()),
            ],
            2,
        ),
        (vec![str("中"), Inline::SoftBreak, str("a")], 3),
        (vec![str("ｱ"), Inline::SoftBreak, str("中")], 3),
        (vec![Inline::SoftBreak, str("中")], 2),
        (
            vec![
                str("中"),
                Inline::SoftBreak,
                str("中"),
                Inline::SoftBreak,
                str("中"),
            ],
            3,
        ),
    ];
    for (inlines, expected) in cases {
        let mut doc = para(inlines.clone());
        remove_east_asian_line_breaks(&mut doc);
        assert!(
            matches!(doc.blocks.first(), Some(Block::Para(result)) if result.len() == expected),
            "{inlines:?}"
        );
    }
}

#[test]
fn guessed_formats_warn_for_unknown_extensions() {
    let mut context = Context::pure();
    let names = |list: &[&str]| list.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
    assert_eq!(
        guess_format(&names(&["a.xyz", "-"]), "html", &mut context),
        "html"
    );
    assert_eq!(guess_format(&names(&["-"]), "html", &mut context), "html");
    assert_eq!(guess_format(&names(&[]), "html", &mut context), "html");
    assert_eq!(
        guess_format(&names(&["abbr", "b.native", "c.md"]), "html", &mut context),
        "native"
    );
    assert_eq!(
        context.log(),
        [LogMessage::CouldNotDeduceFormat(
            vec![".xyz".into(), "".into()],
            "html".into()
        )]
    );
    assert!(keeps_tabs("man") && !keeps_tabs("json"));
    assert!(is_html_format("html5") && !is_html_format("json"));
    assert!(is_binary_format("docx") && !is_binary_format("json"));
}

#[test]
fn log_text_serializes_typed_fields_for_pandoc_variants() {
    let pos = weavon::SourcePos::new("a.md", 3, 5);
    let text = log_text(&[
        LogMessage::NoLangSpecified,
        LogMessage::NoTitleElement("fallback-name".into()),
        LogMessage::RunningFilter("citeproc".into()),
        LogMessage::FilterCompleted("citeproc".into(), 12),
        LogMessage::Deprecated("markdown_github".into(), "Use gfm instead.".into()),
        LogMessage::DuplicateIdentifier("sec".into(), pos.clone()),
        LogMessage::NoteDefinedButNotUsed("n1".into(), pos),
        LogMessage::CouldNotFetchResource("img.png".into(), "404".into()),
    ]);
    let tape = weavon::ast::json::parse_value(&text, 16).unwrap();
    let arr: Vec<_> = tape.root().as_array().unwrap().collect();
    fn field_str<'a>(item: weavon::ast::json::JsonValue<'a>, key: &str) -> Option<&'a str> {
        item.lookup(key).and_then(|v| v.as_str())
    }
    fn field_i64(item: weavon::ast::json::JsonValue<'_>, key: &str) -> Option<i64> {
        item.lookup(key).and_then(|v| v.as_i64())
    }
    assert_eq!(field_str(arr[0], "type"), Some("NoLangSpecified"));
    assert_eq!(field_str(arr[0], "verbosity"), Some("INFO"));
    assert_eq!(field_str(arr[1], "type"), Some("NoTitleElement"));
    assert_eq!(field_str(arr[1], "fallback"), Some("fallback-name"));
    assert_eq!(field_str(arr[2], "type"), Some("RunningFilter"));
    assert_eq!(field_str(arr[2], "path"), Some("citeproc"));
    assert_eq!(field_str(arr[3], "type"), Some("FilterCompleted"));
    assert_eq!(field_str(arr[3], "path"), Some("citeproc"));
    assert_eq!(field_str(arr[3], "milliseconds"), Some("12"));
    assert_eq!(field_str(arr[4], "type"), Some("Deprecated"));
    assert_eq!(field_str(arr[4], "thing"), Some("markdown_github"));
    assert_eq!(field_str(arr[4], "message"), Some("Use gfm instead."));
    assert_eq!(field_str(arr[5], "contents"), Some("sec"));
    assert_eq!(field_str(arr[5], "source"), Some("a.md"));
    assert_eq!(field_i64(arr[5], "line"), Some(3));
    assert_eq!(field_i64(arr[5], "column"), Some(5));
    assert_eq!(field_str(arr[6], "key"), Some("n1"));
    assert_eq!(field_str(arr[7], "path"), Some("img.png"));
    assert_eq!(field_str(arr[7], "message"), Some("404"));
}

/// The keys of each record of a log, in order.
fn log_keys(text: &str) -> Vec<Vec<String>> {
    let tape = weavon::ast::json::parse_value(text, 64).unwrap();
    tape.root()
        .as_array()
        .unwrap()
        .map(|record| {
            record
                .as_object()
                .unwrap()
                .map(|(key, _)| key.to_owned())
                .collect()
        })
        .collect()
}

#[test]
fn not_rendered_contents_are_pandoc_json_with_sorted_keys() {
    let raw_block = Block::RawBlock(Box::new((
        weavon::ast::Format::new("latex"),
        "\\vspace{1em}".into(),
    )));
    let raw_inline = Inline::RawInline(Box::new((weavon::ast::Format::new("latex"), "\\x".into())));
    let text = log_text(&[
        LogMessage::BlockNotRendered(weavon_native::show_block(&raw_block, 64)),
        LogMessage::InlineNotRendered(weavon_native::show_inline(&raw_inline, 64)),
        LogMessage::CouldNotConvertTexMath("\\foo".into(), "bad".into()),
    ]);
    // The text of `--log` of <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> for the same messages.
    assert_eq!(
        text,
        r#"[
    {
        "type": "BlockNotRendered",
        "verbosity": "INFO",
        "contents": {
            "c": [
                "latex",
                "\\vspace{1em}"
            ],
            "t": "RawBlock"
        },
        "pretty": "Not rendering RawBlock (Format \"latex\") \"\\\\vspace{1em}\""
    },
    {
        "type": "InlineNotRendered",
        "verbosity": "INFO",
        "contents": {
            "c": [
                "latex",
                "\\x"
            ],
            "t": "RawInline"
        },
        "pretty": "Not rendering RawInline (Format \"latex\") \"\\\\x\""
    },
    {
        "type": "CouldNotConvertTeXMath",
        "verbosity": "WARNING",
        "contents": "\\foo",
        "message": "bad",
        "pretty": "Could not convert TeX math \\foo, rendering as TeX:\nbad"
    }
]"#
    );
}

#[test]
fn not_rendered_contents_write_numbers_as_aeson_does() {
    let table = weavon_native::read_block(
        "Table (\"\",[],[]) (Caption Nothing []) [(AlignDefault,ColWidth 1.0),(AlignLeft,ColWidth 5.0e-2)] \
         (TableHead (\"\",[],[]) []) [] (TableFoot (\"\",[],[]) [])",
        64,
    )
    .unwrap();
    let text = log_text(&[LogMessage::BlockNotRendered(weavon_native::show_block(
        &table, 64,
    ))]);
    let compact: String = text.split_whitespace().collect();
    assert!(
        compact.contains(r#"[{"t":"AlignDefault"},{"c":1,"t":"ColWidth"}]"#),
        "{text}"
    );
    assert!(
        compact.contains(r#"[{"t":"AlignLeft"},{"c":5.0e-2,"t":"ColWidth"}]"#),
        "{text}"
    );
}

#[test]
fn cut_not_rendered_contents_stay_text() {
    let text = log_text(&[
        LogMessage::BlockNotRendered("...".into()),
        LogMessage::InlineNotRendered("Emph [...]".into()),
    ]);
    let tape = weavon::ast::json::parse_value(&text, 16).unwrap();
    let records: Vec<_> = tape.root().as_array().unwrap().collect();
    let contents = |index: usize| records[index].lookup("contents").and_then(|v| v.as_str());
    assert_eq!(contents(0), Some("..."));
    assert_eq!(contents(1), Some("Emph [...]"));
}

#[test]
fn log_fields_have_the_names_and_the_key_order_of_pandoc() {
    let open = weavon::SourcePos::new("a.md", 3, 1);
    let close = weavon::SourcePos::new("a.md", 9, 2);
    let text = log_text(&[
        LogMessage::Deprecated("markdown_github".into(), "Use gfm instead.".into()),
        LogMessage::UnclosedDiv(open.clone(), close),
        LogMessage::MacroAlreadyDefined("\\foo".into(), open.clone()),
        LogMessage::CouldNotLoadIncludeFile("x.tex".into(), open),
        LogMessage::NoTranslation("Figure".into()),
        LogMessage::IgnoredElement("foo".into()),
        LogMessage::DuplicateAttribute("id".into(), "b".into()),
        LogMessage::EnvironmentVariableUndefined("HOME2".into()),
        LogMessage::MissingCharacter("x".into()),
        LogMessage::AtxHeadingInLhs(2, "H".into()),
    ]);
    // `encodeLogMessages` of <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> puts type, verbosity, contents,
    // message, path, source, line and column first, then the other keys in
    // code point order.
    let expected: [&[&str]; 10] = [
        &["type", "verbosity", "message", "pretty", "thing"],
        &["type", "verbosity", "closepos", "openpos", "pretty"],
        &[
            "type",
            "verbosity",
            "source",
            "line",
            "column",
            "name",
            "pretty",
        ],
        &[
            "type",
            "verbosity",
            "path",
            "source",
            "line",
            "column",
            "pretty",
        ],
        &["type", "verbosity", "pretty", "term"],
        &["type", "verbosity", "contents", "pretty"],
        &["type", "verbosity", "attribute", "pretty", "value"],
        &["type", "verbosity", "pretty", "variable"],
        &["type", "verbosity", "message", "pretty"],
        &["type", "verbosity", "contents", "level", "pretty"],
    ];
    assert_eq!(
        log_keys(&text),
        expected.map(|keys| keys.iter().map(|k| k.to_string()).collect::<Vec<_>>())
    );
    let tape = weavon::ast::json::parse_value(&text, 16).unwrap();
    let records: Vec<_> = tape.root().as_array().unwrap().collect();
    assert_eq!(
        records[9].lookup("type").and_then(|v| v.as_str()),
        Some("ATXHeadingInLHS")
    );
    let closepos = records[1].lookup("closepos").unwrap();
    let keys: Vec<_> = closepos.as_object().unwrap().map(|(key, _)| key).collect();
    assert_eq!(keys, ["source", "line", "column"]);
    assert_eq!(closepos.lookup("line").and_then(|v| v.as_i64()), Some(9));
    assert_eq!(closepos.lookup("column").and_then(|v| v.as_i64()), Some(2));
}

#[test]
fn streaming_json_matches_buffered_output_and_respects_warnings() {
    use super::{RunHooks, run_with};
    use std::path::Path;
    let dir = out_path("stream-json");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let input = format!("{dir}/in.md");
    std::fs::write(&input, "# Hello\n\nParagraph with *emphasis*.\n").unwrap();

    for (name, standalone, eol) in [
        ("frag-lf", false, Eol::Lf),
        ("frag-crlf", false, Eol::Crlf),
        ("standalone-lf", true, Eol::Lf),
    ] {
        let out_file = format!("{dir}/{name}.json");
        let log_file = format!("{dir}/{name}.log.json");
        let settings = Settings {
            from: Some("markdown".to_owned()),
            to: Some("json".to_owned()),
            standalone,
            eol,
            output_file: Some(out_file.clone()),
            log_file: Some(log_file.clone()),
            ..Settings::default()
        };
        let mut buffered = None;
        run_with(
            settings.clone(),
            vec![input.clone()],
            RunHooks {
                output: Some(&mut buffered),
                ..RunHooks::default()
            },
        )
        .unwrap();
        run_with(settings, vec![input.clone()], RunHooks::default()).unwrap();
        let streamed = std::fs::read(&out_file).unwrap();
        assert_eq!(streamed, buffered.unwrap(), "{name}");
        assert_eq!(std::fs::read_to_string(&log_file).unwrap(), "[]");
    }

    // --fail-if-warnings prevents creating the streamed output file.
    let bad_input = format!("{dir}/dup.md");
    std::fs::write(&bad_input, "# A {#x}\n\n# B {#x}\n").unwrap();
    let warn_out = format!("{dir}/warn.json");
    let warn_log = format!("{dir}/warn.log.json");
    let settings = Settings {
        from: Some("markdown".to_owned()),
        to: Some("json".to_owned()),
        output_file: Some(warn_out.clone()),
        log_file: Some(warn_log.clone()),
        fail_if_warnings: true,
        ..Settings::default()
    };
    let error = run_with(settings, vec![bad_input], RunHooks::default()).unwrap_err();
    assert_eq!(error.exit_code(), 3);
    assert!(!Path::new(&warn_out).exists());
    assert!(
        std::fs::read_to_string(&warn_log)
            .unwrap()
            .contains("DuplicateIdentifier")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn create_parent_dirs_normalizes_dot_slash_prefix() {
    use super::create_parent_dirs;
    let dir = out_path("parent-norm");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let blocker = format!("{dir}/f");
    std::fs::write(&blocker, b"file").unwrap();
    let nested = format!("{dir}/./f/x");
    let error = create_parent_dirs(&nested).unwrap_err().to_string();
    assert!(
        error.starts_with(&format!("{dir}/f: createDirectory: already exists")),
        "{error}"
    );
    let deep = format!("{dir}/./f/a/b");
    let deep_error = create_parent_dirs(&deep).unwrap_err().to_string();
    let expected = if cfg!(windows) {
        format!("{dir}/f: createDirectory:")
    } else {
        format!("{dir}/f/a: createDirectory:")
    };
    assert!(deep_error.starts_with(&expected), "{deep_error}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn latex_skipped_content_logs_preserved_for_verbose_and_log_and_byte_identical_default() {
    use super::{RunHooks, run_with};
    use std::sync::{Arc, Mutex};

    struct CapturingHost {
        inner: weavon::NativeHost,
        shown: Arc<Mutex<Vec<LogMessage>>>,
    }
    impl weavon::Host for CapturingHost {
        fn read_file(&mut self, path: &str) -> std::io::Result<Vec<u8>> {
            self.inner.read_file(path)
        }
        fn read_file_limited(&mut self, path: &str, max_bytes: usize) -> std::io::Result<Vec<u8>> {
            self.inner.read_file_limited(path, max_bytes)
        }
        fn read_regular_file(
            &mut self,
            path: &str,
            max_bytes: Option<usize>,
        ) -> std::io::Result<Vec<u8>> {
            self.inner.read_regular_file(path, max_bytes)
        }
        fn file_exists(&mut self, path: &str) -> bool {
            self.inner.file_exists(path)
        }
        fn show_log_message(&mut self, message: &LogMessage) {
            self.shown.lock().unwrap().push(message.clone());
        }
    }

    let dir = out_path("latex-skip-info");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let input = format!("{dir}/in.tex");
    let tex = concat!(
        "Hello \\myunknowncmd{} and \\myothercmd[opt]{arg} world.\n\n",
        "\\begin{itemize}\n",
        "\\item \\itemunknown First item\n",
        "\\end{itemize}\n",
    );
    std::fs::write(&input, tex).unwrap();

    // Default mode (record_info disabled): byte-identical output, no Info shown,
    // and --fail-if-warnings is not triggered by SkippedContent (Info).
    let default_shown = Arc::new(Mutex::new(Vec::new()));
    let mut default_out = None;
    let default_settings = Settings {
        from: Some("latex".to_owned()),
        to: Some("json".to_owned()),
        fail_if_warnings: true,
        ..Settings::default()
    };
    run_with(
        default_settings,
        vec![input.clone()],
        RunHooks {
            output: Some(&mut default_out),
            host: Some(Box::new(CapturingHost {
                inner: weavon::NativeHost,
                shown: Arc::clone(&default_shown),
            })),
            ..RunHooks::default()
        },
    )
    .unwrap();
    assert!(default_shown.lock().unwrap().is_empty());

    // --log mode (verbosity Warning, log_file Some): records every SkippedContent.
    let log_path = format!("{dir}/run.log.json");
    let mut log_out = None;
    let log_settings = Settings {
        from: Some("latex".to_owned()),
        to: Some("json".to_owned()),
        log_file: Some(log_path.clone()),
        ..Settings::default()
    };
    run_with(
        log_settings,
        vec![input.clone()],
        RunHooks {
            output: Some(&mut log_out),
            ..RunHooks::default()
        },
    )
    .unwrap();
    let log_json = std::fs::read_to_string(&log_path).unwrap();
    assert!(log_json.contains("\\myunknowncmd{}"), "{log_json}");
    assert!(log_json.contains("\\myothercmd[opt]{arg}"), "{log_json}");
    assert!(log_json.contains("\\itemunknown"), "{log_json}");

    // --verbose mode (verbosity Info): shows every SkippedContent identically.
    let verbose_shown = Arc::new(Mutex::new(Vec::new()));
    let mut verbose_out = None;
    let verbose_settings = Settings {
        from: Some("latex".to_owned()),
        to: Some("json".to_owned()),
        verbosity: Verbosity::Info,
        ..Settings::default()
    };
    run_with(
        verbose_settings,
        vec![input.clone()],
        RunHooks {
            output: Some(&mut verbose_out),
            host: Some(Box::new(CapturingHost {
                inner: weavon::NativeHost,
                shown: Arc::clone(&verbose_shown),
            })),
            ..RunHooks::default()
        },
    )
    .unwrap();
    let verbose_log_json = super::log_text(&verbose_shown.lock().unwrap());
    assert_eq!(verbose_log_json, log_json);

    let default_bytes = default_out.unwrap();
    assert_eq!(default_bytes, log_out.unwrap());
    assert_eq!(default_bytes, verbose_out.unwrap());

    let _ = std::fs::remove_dir_all(&dir);
}

const OUTPUT_PROBE: &str = "WEAVON_OUTPUT_WATCH_PROBE";

#[test]
fn json_output_probe() {
    let Some(path) = std::env::var_os(OUTPUT_PROBE) else {
        return;
    };
    let limit = crate::memory::live_bytes() as u64 + (4 << 20);
    crate::memory::start_watch(
        weavon::memory::MemoryLimit::from_bytes(limit),
        crate::memory::OnStop::Report(b"stopped by the watcher\n".to_vec().into()),
    )
    .unwrap();
    super::stream_json_output(&Pandoc::default(), path.to_str(), false, Eol::Lf).unwrap();
    let grown = vec![1_u8; 6 << 20];
    std::thread::sleep(std::time::Duration::from_millis(100));
    std::hint::black_box(&grown);
    std::process::exit(0);
}

#[test]
fn the_memory_watch_ends_before_the_json_output_starts() {
    let dir = std::env::temp_dir().join(format!("weavon-json-watch-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("out.json");
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "convert::tests::json_output_probe",
            "--nocapture",
        ])
        .env(OUTPUT_PROBE, &path)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    let json = std::fs::read_to_string(&path).unwrap();
    assert!(json.starts_with("{\"pandoc-api-version\":"), "{json}");
    std::fs::remove_dir_all(&dir).unwrap();
}
