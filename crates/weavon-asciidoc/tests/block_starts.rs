//! The start of a paragraph that Asciidoctor could read as a block attribute
//! line, and a rule at the start of a container.

mod support;

use support::{check, from_html, from_native_block as native, write};
use weavon_core::WrapOption;

#[test]
fn a_paragraph_in_brackets_starts_with_empty() {
    for (doc, expected) in [
        (
            r#"Para [RawInline (Format "asciidoc") "[x]"]"#,
            "{empty}[x]\n",
        ),
        (
            r#"BulletList [[Para [RawInline (Format "asciidoc") "[x]"]]]"#,
            "* {empty}[x]\n",
        ),
        (r#"Plain [RawInline (Format "asciidoc") "[x]"]"#, "[x]\n"),
        (r#"Para [RawInline (Format "asciidoc") "[x]\n"]"#, "[x]\n"),
    ] {
        check(&native(doc), WrapOption::WrapNone, expected);
    }
    let doc = from_html("<p><u>un</u>-<img src='i/p.png'></p>");
    for format in support::DIALECTS {
        assert_eq!(
            write(&doc, format, WrapOption::WrapNone, false),
            "{empty}[.underline]#un#-image:i/p.png[i/p]\n",
            "{format}"
        );
    }
}

#[test]
fn a_rule_at_the_start_of_a_container_follows_a_blank_line() {
    for (doc, expected) in [
        ("BlockQuote [HorizontalRule]", "____\n\n'''''\n____\n"),
        (
            r#"DefinitionList [([Str "t"],[[HorizontalRule,Para [Str "a"]]])]"#,
            "t::\n\n  '''''\n  +\n  a\n",
        ),
        (r#"Div ("x",[],[]) [HorizontalRule]"#, "[[x]]\n\n'''''\n"),
        ("HorizontalRule", "'''''\n"),
        (
            r#"BulletList [[Plain [Str "a"],HorizontalRule]]"#,
            "* a\n+\n\n'''''\n",
        ),
    ] {
        check(&native(doc), WrapOption::WrapNone, expected);
    }
    check(
        &from_html("<blockquote><hr><p>a</p></blockquote>"),
        WrapOption::WrapNone,
        "____\n\n'''''\n\na\n____\n",
    );
}
