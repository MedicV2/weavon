//! The page title of standalone output (I-HTML-35). When the template names
//! `pagetitle` and the page has no usable title, `pandoc.write` of
//! <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> sets `pagetitle` to the base name of the first
//! `sourcefile`, else to `Untitled`, and logs `NoTitleElement`. Each expected
//! value is the result of `pandoc lua` with the same document, template and
//! variables.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a failed step stops the test with a panic"
)]

use weavon_core::{Context, LogMessage, Output, WriterOptions};
use weavon_templates::{Template, Val};

const PROBE: &str = "[$pagetitle$]";

type Variables = Vec<(&'static str, Val)>;

fn write(
    format: &str,
    template: Option<&str>,
    meta: &str,
    variables: &[(&str, Val)],
) -> (String, Vec<LogMessage>) {
    write_blocks(
        format,
        template,
        meta,
        variables,
        r#"[{"t":"Para","c":[{"t":"Str","c":"hi"}]}]"#,
    )
}

fn write_blocks(
    format: &str,
    template: Option<&str>,
    meta: &str,
    variables: &[(&str, Val)],
    blocks: &str,
) -> (String, Vec<LogMessage>) {
    let json = format!(r#"{{"pandoc-api-version":[1,23,1,2],"meta":{meta},"blocks":{blocks}}}"#);
    let doc = weavon_ast::json::from_json(&json).unwrap();
    let mut options = WriterOptions::default();
    options.template = template.map(|source| {
        Template::compile("probe", source, 64, &mut |_: &str| Err("no partials")).unwrap()
    });
    for (name, value) in variables {
        options.variables.insert(*name, value.clone());
    }
    let mut context = Context::pure();
    let writer = weavon_html::writer(format).unwrap();
    let Output::Text(text) = writer.write(&doc, &options, &mut context).unwrap() else {
        panic!("the HTML writer gives text");
    };
    (text.to_string(), context.log().to_vec())
}

fn fallbacks(log: &[LogMessage]) -> Vec<String> {
    log.iter()
        .filter_map(|message| match message {
            LogMessage::NoTitleElement(fallback) => Some(fallback.to_string()),
            _ => None,
        })
        .collect()
}

fn inlines(json: &str) -> String {
    format!(r#"{{"t":"MetaInlines","c":[{json}]}}"#)
}

#[test]
fn each_html_format_falls_back_to_untitled() {
    for format in [
        "html", "html4", "html5", "revealjs", "slidy", "s5", "dzslides", "slideous",
    ] {
        let (output, log) = write(format, Some(PROBE), "{}", &[]);
        assert_eq!(output, "[Untitled]", "{format}");
        assert_eq!(fallbacks(&log), ["Untitled"], "{format}");
    }
}

#[test]
fn a_fragment_has_no_page_title() {
    let (output, log) = write("html", None, "{}", &[]);
    assert_eq!(output, "<p>hi</p>");
    assert!(fallbacks(&log).is_empty());
}

#[test]
fn only_a_usable_title_keeps_the_fallback_away() {
    let space = r#"{"t":"Space"}"#;
    let title = format!(r#"{{"title":{}}}"#, inlines(r#"{"t":"Str","c":"T"}"#));
    let para = |text: &str| format!(r#"{{"t":"Para","c":[{{"t":"Str","c":"{text}"}}]}}"#);
    let cases: Vec<(&str, String, Variables, &str)> = vec![
        (
            "a space variable",
            "{}".into(),
            vec![("pagetitle", Val::text(" "))],
            "[ ]",
        ),
        (
            "an empty variable",
            title.clone(),
            vec![("pagetitle", Val::text(""))],
            "[Untitled]",
        ),
        (
            "a list variable",
            "{}".into(),
            vec![("pagetitle", Val::List(vec![Val::text("a"), Val::text("b")]))],
            "[Untitled]",
        ),
        (
            "a space field",
            format!(
                r#"{{"pagetitle":{},"title":{}}}"#,
                inlines(space),
                inlines(r#"{"t":"Str","c":"T"}"#)
            ),
            Vec::new(),
            "[Untitled]",
        ),
        (
            "a space string field",
            r#"{"pagetitle":{"t":"MetaString","c":" "}}"#.into(),
            Vec::new(),
            "[Untitled]",
        ),
        (
            "a line break field",
            format!(r#"{{"pagetitle":{}}}"#, inlines(r#"{"t":"LineBreak"}"#)),
            Vec::new(),
            "[<br />]",
        ),
        (
            "a Boolean field",
            r#"{"pagetitle":{"t":"MetaBool","c":true}}"#.into(),
            Vec::new(),
            "[Untitled]",
        ),
        (
            "a line break title",
            format!(r#"{{"title":{}}}"#, inlines(r#"{"t":"LineBreak"}"#)),
            Vec::new(),
            "[ ]",
        ),
        (
            "a soft break title",
            format!(r#"{{"title":{}}}"#, inlines(r#"{"t":"SoftBreak"}"#)),
            Vec::new(),
            "[ ]",
        ),
        (
            "a space title",
            format!(r#"{{"title":{}}}"#, inlines(space)),
            Vec::new(),
            "[ ]",
        ),
        (
            "an empty text title",
            format!(r#"{{"title":{}}}"#, inlines(r#"{"t":"Str","c":""}"#)),
            Vec::new(),
            "[Untitled]",
        ),
        (
            "a Boolean title",
            r#"{"title":{"t":"MetaBool","c":true}}"#.into(),
            Vec::new(),
            "[Untitled]",
        ),
        (
            "a title of one paragraph",
            format!(r#"{{"title":{{"t":"MetaBlocks","c":[{}]}}}}"#, para("B")),
            Vec::new(),
            "[B]",
        ),
        (
            "a title of two paragraphs",
            format!(
                r#"{{"title":{{"t":"MetaBlocks","c":[{},{}]}}}}"#,
                para("B"),
                para("C")
            ),
            Vec::new(),
            "[Untitled]",
        ),
        (
            "a list title",
            format!(
                r#"{{"title":{{"t":"MetaList","c":[{}]}}}}"#,
                inlines(r#"{"t":"Str","c":"L"}"#)
            ),
            Vec::new(),
            "[Untitled]",
        ),
        (
            "a note title",
            format!(
                r#"{{"title":{}}}"#,
                inlines(&format!(r#"{{"t":"Note","c":[{}]}}"#, para("n")))
            ),
            Vec::new(),
            "[Untitled]",
        ),
        (
            "a field of a paragraph with a space",
            r#"{"pagetitle":{"t":"MetaBlocks","c":[{"t":"Para","c":[{"t":"Space"}]}]}}"#.into(),
            Vec::new(),
            "[<p> </p>]",
        ),
        (
            "a raw LaTeX field",
            format!(
                r#"{{"pagetitle":{}}}"#,
                inlines(r#"{"t":"RawInline","c":["latex","x"]}"#)
            ),
            Vec::new(),
            "[Untitled]",
        ),
        (
            "a raw LaTeX block field",
            r#"{"pagetitle":{"t":"MetaBlocks","c":[{"t":"RawBlock","c":["latex","x"]}]}}"#.into(),
            Vec::new(),
            "[Untitled]",
        ),
        (
            "a raw HTML space field",
            format!(
                r#"{{"pagetitle":{}}}"#,
                inlines(r#"{"t":"RawInline","c":["html"," "]}"#)
            ),
            Vec::new(),
            "[ ]",
        ),
        (
            "a no-break space string field",
            r#"{"pagetitle":{"t":"MetaString","c":"\u00a0"}}"#.into(),
            Vec::new(),
            "[\u{a0}]",
        ),
        (
            "an empty variable over a text field",
            format!(r#"{{"pagetitle":{}}}"#, inlines(r#"{"t":"Str","c":"M"}"#)),
            vec![("pagetitle", Val::text(""))],
            "[Untitled]",
        ),
        (
            "a text variable over a space field",
            format!(r#"{{"pagetitle":{}}}"#, inlines(space)),
            vec![("pagetitle", Val::text("V"))],
            "[V]",
        ),
        (
            "a list variable over a text field",
            format!(r#"{{"pagetitle":{}}}"#, inlines(r#"{"t":"Str","c":"M"}"#)),
            vec![("pagetitle", Val::List(vec![Val::text("a"), Val::text("b")]))],
            "[Untitled]",
        ),
        (
            "a text title",
            format!(r#"{{"title":{}}}"#, inlines(r#"{"t":"Str","c":"a&<b"}"#)),
            Vec::new(),
            "[a&amp;&lt;b]",
        ),
    ];
    for (name, meta, variables, expected) in cases {
        let (output, log) = write("html", Some(PROBE), &meta, &variables);
        assert_eq!(output, expected, "{name}");
        let logged = if expected == "[Untitled]" {
            vec!["Untitled".to_owned()]
        } else {
            Vec::new()
        };
        assert_eq!(fallbacks(&log), logged, "{name}");
    }
}

#[test]
fn the_fallback_is_the_base_name_of_the_first_source_file() {
    let list = |items: &[&str]| Val::List(items.iter().map(|item| Val::text(*item)).collect());
    let cases = [
        (Val::text("dir/bar.md"), "bar"),
        (list(&["a/one.md", "two.md"]), "one"),
        (list(&[]), "Untitled"),
        (Val::text("x.tar.gz"), "x.tar"),
        (Val::text(".md"), ""),
        (Val::text("dir/"), ""),
        (Val::text(""), ""),
        (Val::text("d/a&<b\".md"), "a&<b\""),
        (Val::Bool(true), "Untitled"),
        (Val::Map(weavon_templates::Context::new()), "Untitled"),
        (list(&["", "b.md"]), ""),
        (Val::List(vec![list(&["n/a.md"])]), "Untitled"),
    ];
    for (source, fallback) in cases {
        let (output, log) = write("html", Some(PROBE), "{}", &[("sourcefile", source.clone())]);
        assert_eq!(output, format!("[{fallback}]"), "{source:?}");
        assert_eq!(fallbacks(&log), [fallback], "{source:?}");
    }
    let (output, _) = write(
        "html",
        Some(PROBE),
        "{}",
        &[
            ("pagetitle", Val::text("")),
            ("sourcefile", Val::text("s.md")),
        ],
    );
    assert_eq!(output, "[s]");
    let (output, _) = write(
        "html",
        Some(PROBE),
        "{}",
        &[("outputfile", Val::text("out.html"))],
    );
    assert_eq!(output, "[Untitled]");
}

#[test]
fn only_a_template_that_names_the_page_title_gets_the_fallback() {
    let cases = [
        ("x", "x", false),
        ("[$title$]", "[]", false),
        ("$if(true)$[$pagetitle$]$endif$", "", true),
        ("$for(x)$$pagetitle$$endfor$", "", true),
        ("$pagetitle.x$", "", false),
        ("$pagetitle/uppercase$", "UNTITLED", true),
        ("${pagetitle}", "Untitled", true),
        ("$ pagetitle $", "Untitled", true),
        ("${ pagetitle }", "Untitled", true),
        ("$-- $pagetitle$\nx", "x", false),
        ("$$pagetitle$$", "$pagetitle$", false),
        ("$for(pagetitle)$a$endfor$", "a", true),
        ("$if(x)$$elseif(pagetitle)$y$endif$", "y", true),
    ];
    for (template, expected, logged) in cases {
        let (output, log) = write("html", Some(template), "{}", &[]);
        assert_eq!(output, expected, "{template:?}");
        let fallbacks = fallbacks(&log);
        assert_eq!(fallbacks.len(), usize::from(logged), "{template:?}");
    }
}

#[test]
fn the_message_comes_after_the_messages_of_the_body() {
    let (_, log) = write_blocks(
        "html",
        Some("[$pagetitle$][$body$]"),
        "{}",
        &[],
        r#"[{"t":"RawBlock","c":["latex","\\x"]}]"#,
    );
    let kinds: Vec<&str> = log
        .iter()
        .map(|message| match message {
            LogMessage::BlockNotRendered(_) => "BlockNotRendered",
            LogMessage::NoTitleElement(_) => "NoTitleElement",
            _ => "other",
        })
        .collect();
    assert_eq!(kinds, ["BlockNotRendered", "NoTitleElement"]);
}

#[test]
fn only_native_html_uses_the_heading_as_the_page_title() {
    use weavon_core::CompatMode;

    let doc = weavon_ast::json::from_json(
        r#"{"pandoc-api-version":[1,23,1,2],"meta":{},"blocks":[{"t":"Header","c":[1,["hi",[],[]],[{"t":"Str","c":"Hi"}]]}]}"#,
    )
    .unwrap();
    let mut options = WriterOptions::default();
    options.template = Some(
        Template::compile("probe", "<title>$pagetitle$</title>", 64, &mut |_: &str| {
            Err("no partials")
        })
        .unwrap(),
    );
    let writer = weavon_html::writer("html").unwrap();
    for (mode, expected) in [
        (CompatMode::Native, "<title>Hi</title>"),
        (CompatMode::Pandoc3_14, "<title>Untitled</title>"),
    ] {
        options.native_features = mode.is_native();
        let mut context = Context::pure().with_compat(mode);
        let Output::Text(text) = writer.write(&doc, &options, &mut context).unwrap() else {
            panic!("the HTML writer gives text");
        };
        assert_eq!(text.as_str(), expected);
    }
}
