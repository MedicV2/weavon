//! `--toc` turns on `auto_identifiers` as the oracle `pandoc` command does.
//! Each expected output is the output of the oracle, from `<body>` on for a
//! standalone HTML document.

#![allow(
    clippy::unwrap_used,
    reason = "a failed program start or pipe operation stops the test"
)]

mod child_stdin;

use std::process::{Command, Stdio};

const WEAVON: &str = env!("CARGO_BIN_EXE_weavon");

fn convert(args: &[&str], input: &str) -> String {
    let dir = std::env::temp_dir();
    let mut child = Command::new(WEAVON)
        .args(["--compat=pandoc", "--eol=lf"])
        .args(args)
        .current_dir(&dir)
        .env("HOME", &dir)
        .env("SOURCE_DATE_EPOCH", "1700000000")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child_stdin::write(child.stdin.take().unwrap(), input.as_bytes());
    let out = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        (out.status.code(), stderr.as_ref()),
        (Some(0), ""),
        "{args:?}"
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    match stdout.find("<body>") {
        Some(body) => stdout[body..].to_owned(),
        None => stdout,
    }
}

#[test]
fn toc_gives_headings_the_identifiers_of_pandoc() {
    let cases: &[(&[&str], &str, &str)] = &[
        (
            &["-f", "markdown-auto_identifiers", "-t", "native", "--toc"],
            "# Top\n\n# Top\n\n## Sub {.unlisted}\n\n### Deep {.unnumbered}\n\n# Mine {#custom}\n\nSee [Top] and [Sub].\n",
            r##"[ Header 1 ( "top" , [] , [] ) [ Str "Top" ]
, Header 1 ( "top-1" , [] , [] ) [ Str "Top" ]
, Header 2 ( "sub" , [ "unlisted" ] , [] ) [ Str "Sub" ]
, Header 3 ( "deep" , [ "unnumbered" ] , [] ) [ Str "Deep" ]
, Header 1 ( "custom" , [] , [] ) [ Str "Mine" ]
, Para
    [ Str "See"
    , Space
    , Link ( "" , [] , [] ) [ Str "Top" ] ( "#top" , "" )
    , Space
    , Str "and"
    , Space
    , Link ( "" , [] , [] ) [ Str "Sub" ] ( "#sub" , "" )
    , Str "."
    ]
]
"##,
        ),
        (
            &["-f", "markdown-auto_identifiers", "-t", "native"],
            "# Top\n\n# Top\n\n## Sub {.unlisted}\n\n### Deep {.unnumbered}\n\n# Mine {#custom}\n\nSee [Top] and [Sub].\n",
            r##"[ Header 1 ( "" , [] , [] ) [ Str "Top" ]
, Header 1 ( "" , [] , [] ) [ Str "Top" ]
, Header 2 ( "" , [ "unlisted" ] , [] ) [ Str "Sub" ]
, Header 3 ( "" , [ "unnumbered" ] , [] ) [ Str "Deep" ]
, Header 1 ( "custom" , [] , [] ) [ Str "Mine" ]
, Para
    [ Str "See"
    , Space
    , Link ( "" , [] , [] ) [ Str "Top" ] ( "#" , "" )
    , Space
    , Str "and"
    , Space
    , Link ( "" , [] , [] ) [ Str "Sub" ] ( "#" , "" )
    , Str "."
    ]
]
"##,
        ),
        (
            &[
                "-f",
                "markdown-auto_identifiers",
                "-t",
                "native",
                "--toc=false",
            ],
            "# Top\n",
            r#"[ Header 1 ( "" , [] , [] ) [ Str "Top" ] ]
"#,
        ),
        (
            &[
                "-f",
                "markdown-auto_identifiers+gfm_auto_identifiers",
                "-t",
                "native",
                "--toc",
            ],
            "# 1. Hi_There.x é\n",
            r#"[ Header
    1
    ( "1-hi_therex-\233" , [] , [] )
    [ Str "1." , Space , Str "Hi_There.x" , Space , Str "\233" ]
]
"#,
        ),
        (
            &[
                "-f",
                "markdown-auto_identifiers+ascii_identifiers",
                "-t",
                "native",
                "--table-of-contents",
            ],
            "# 1. Hi_There.x é\n",
            r#"[ Header
    1
    ( "hi_there.x-e" , [] , [] )
    [ Str "1." , Space , Str "Hi_There.x" , Space , Str "\233" ]
]
"#,
        ),
        (
            &["-f", "markdown_strict", "-t", "native", "--toc"],
            "# Top\n\n# Top\n",
            r#"[ Header 1 ( "top" , [] , [] ) [ Str "Top" ]
, Header 1 ( "top-1" , [] , [] ) [ Str "Top" ]
]
"#,
        ),
        (
            &["-f", "markdown_strict", "-t", "vimdoc", "--toc"],
            "# Top\n\n## Sub\n",
            r#"========================================================================
Top                                                                  *top*

------------------------------------------------------------------------
Sub                                                                  *sub*
"#,
        ),
        (
            &[
                "-f",
                "markdown_strict",
                "-t",
                "html",
                "-s",
                "--toc",
                "--metadata",
                "title=T",
            ],
            "# Top\n\n## Sub\n",
            r##"<body>
<header id="title-block-header">
<h1 class="title">T</h1>
</header>
<nav id="TOC" role="doc-toc">
<ul>
<li><a href="#top" id="toc-top">Top</a>
<ul>
<li><a href="#sub" id="toc-sub">Sub</a></li>
</ul></li>
</ul>
</nav>
<h1 id="top">Top</h1>
<h2 id="sub">Sub</h2>
</body>
</html>
"##,
        ),
        (
            &[
                "-f",
                "markdown_phpextra",
                "-t",
                "html",
                "--toc",
                "--toc-depth=1",
                "--id-prefix=foo-",
            ],
            "# Top\n\n## Sub {.unlisted}\n\n# Mine {#custom}\n",
            r#"<h1 id="foo-top">Top</h1>
<h2 class="unlisted" id="foo-sub">Sub</h2>
<h1 id="foo-custom">Mine</h1>
"#,
        ),
        (
            &["-f", "rst-auto_identifiers", "-t", "native", "--toc"],
            "Top Thing\n=========\n",
            r#"[ Header
    1
    ( "top-thing" , [] , [] )
    [ Str "Top" , Space , Str "Thing" ]
]
"#,
        ),
        (
            &["-f", "typst", "-t", "native", "--toc"],
            "= Top Thing\n",
            r#"[ Header
    1
    ( "top-thing" , [] , [] )
    [ Str "Top" , Space , Str "Thing" ]
]
"#,
        ),
        (
            &["-f", "commonmark", "-t", "native", "--toc"],
            "# Top\n",
            r#"[ Header 1 ( "" , [] , [] ) [ Str "Top" ] ]
"#,
        ),
        (
            &["-f", "gfm-gfm_auto_identifiers", "-t", "native", "--toc"],
            "# Top\n",
            r#"[ Header 1 ( "" , [] , [] ) [ Str "Top" ] ]
"#,
        ),
        (
            &["-f", "native", "-t", "native", "--toc"],
            "[Header 1 (\"\",[],[]) [Str \"Top\"]]\n",
            r#"[ Header 1 ( "" , [] , [] ) [ Str "Top" ] ]
"#,
        ),
    ];
    for (args, input, expected) in cases {
        assert_eq!(convert(args, input), *expected, "{args:?}");
    }
}
