//! The text that Pandoc writes for an image without alt text, an empty note,
//! and an empty code block.

mod support;

use support::{check, from_html, from_native_block as native};
use weavon_core::WrapOption;

#[test]
fn an_image_without_alt_text_uses_its_source_without_the_extension() {
    for (image, expected) in [
        (r#"[] ("x/y.png","")"#, "image:x/y.png[x/y]\n"),
        (r#"[Str ""] ("a.tar.gz","")"#, "image:a.tar.gz[a.tar]\n"),
        (r#"[] ("a]b.png","")"#, "image:a]b.png[a++]++b]\n"),
        (
            r#"[] ("http://e.com/x/y.png?q=1#f","")"#,
            "image:http://e.com/x/y.png?q=1#f[http://e.com/x/y]\n",
        ),
        (r#"[] (".png","")"#, "image:.png[]\n"),
    ] {
        check(
            &native(&format!(r#"Para [Image ("",[],[]) {image}]"#)),
            WrapOption::WrapNone,
            expected,
        );
    }
    check(
        &native(r#"Para [Image ("",[],[("width","20")]) [] ("x/.hidden","t")]"#),
        WrapOption::WrapNone,
        "image:x/.hidden[x/,title=\"t\",width=20]\n",
    );
    check(
        &native(
            r#"Figure ("",[],[]) (Caption Nothing []) [Plain [Image ("",[],[]) [] ("f/g.png","")]]"#,
        ),
        WrapOption::WrapNone,
        "image::f/g.png[f/g]\n",
    );
}

#[test]
fn an_empty_note_is_an_omitted_note() {
    check(
        &native(r#"Para [Str "a",Note []]"#),
        WrapOption::WrapNone,
        "a[multiblock footnote omitted]\n",
    );
}

#[test]
fn an_empty_code_block_has_no_line() {
    check(
        &from_html("<pre><code></code></pre>"),
        WrapOption::WrapNone,
        "....\n....\n",
    );
    check(
        &native(r#"CodeBlock ("",["haskell"],[]) """#),
        WrapOption::WrapNone,
        "[source,haskell]\n----\n----\n",
    );
    check(
        &native(r#"CodeBlock ("",[],[]) "\n""#),
        WrapOption::WrapNone,
        "....\n\n....\n",
    );
}
