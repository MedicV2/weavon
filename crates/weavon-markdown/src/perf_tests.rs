//! Checks that the reading time grows about linearly with the number of
//! repeated delimiters for each delimiter kind.

use std::time::{Duration, Instant};

use weavon_core::{Context, ReaderOptions, default_extensions};

const PATTERNS: &[(&str, &str)] = &[
    ("single quotes", "'a "),
    ("double quotes", "\"a "),
    ("fenced div openers", "::: a\n"),
    ("div tags", "<div>"),
    ("div tag lines", "<div>\n"),
    ("dollars", "$a "),
    ("angle brackets", "<"),
    ("tags with attributes", "<a "),
    ("span tags", "<span>"),
    ("comments", "<!--"),
    ("block quote markers", "> "),
    ("list markers", "- "),
    ("brackets", "["),
    ("link openers", "[a]("),
    ("angle link destinations", "[a](<"),
    ("angle image destinations", "![a](<"),
    ("images", "!["),
    ("wiki brackets", "[["),
    ("backticks", "`"),
    ("code with attributes", "`a`{"),
    ("environments", "\\begin{a}"),
    ("citations", "[@a; "),
    ("at signs", "@"),
    ("inline notes", "^["),
    ("emphasis and brackets", "*[a"),
    ("tildes", "~a "),
    ("carets", "^a "),
    ("paragraphs", "x\n\n"),
    ("headings", "# a\n\n"),
    ("unclosed backtick fences", "```a\n"),
    ("unclosed tilde fences", "~~~a\n"),
    ("task items", "- [ ] - a\n"),
    ("definitions with list markers", "Term\n: x\n  - y\n"),
    (
        "indented block tags after paragraphs",
        "a\n    <p>x</p>\n\n",
    ),
    ("headings with reference links", "# A [t][ref] b [^h]\n\n"),
    ("block tags after text", "x <p>y</p> "),
    ("block tags after text lines", "x <p>y</p>\n"),
    ("div tags after text", "x <div>y "),
    ("block tags after backticks", "` x <p>"),
    ("block tags after backtick runs", "`` x ` <p>"),
    ("processing instructions", "a <?x "),
    ("undefined notes", "[^x] "),
    ("math environments", "\\begin{equation}\n"),
    ("block tags in link text", "[x <p>y</p>](u) "),
    ("block tags in nested brackets", "[x [b <p>y "),
    ("spans with spaces", "[ a ]{.c} <span> b </span>"),
    ("open comments before blank lines", "x <!--a\n\n"),
    (
        "open processing instructions before blank lines",
        "x <?p a\n\n",
    ),
    ("comments over blank lines", "x <!--a\n\nb--> y\n\n"),
    ("list markers after definitions", "q\n:   a\n- b\n\n"),
    ("fences after definitions", "q\n:   a\n```\n"),
    ("undefined reference labels", "[a][b](u) "),
    ("undefined spaced reference labels", "[a] [b] "),
    ("headings with citations", "@d\n\n# @t\n\n"),
    ("loose items before sublists", "- a\n\n  - s\n"),
    ("citations before note brackets", "@b [^x] "),
    ("div tags with code closers", "<div>`</div>` "),
    ("div tags with math closers", "<div>$</div>$ "),
    ("div tags with escaped closers", "<div>\\</div> "),
    ("div lines with fences", "<div>\n```\n"),
    ("span tags with code closers", "<span>`</span>` "),
    ("span tags with math closers", "<span>$</span>$ "),
];

/// Returns the work count of one read with the program depth limit.
fn read_steps(text: &str) -> u64 {
    read_steps_limited(text, 16384)
}

/// Returns the work count of one read with the depth limit `limit`.
fn read_steps_limited(text: &str, limit: usize) -> u64 {
    read_steps_in("markdown", text, limit)
}

/// Returns the work count of one read of `format` with the depth limit `limit`.
fn read_steps_in(format: &str, text: &str, limit: usize) -> u64 {
    let mut options = ReaderOptions::default();
    let mut parts = format.split('+');
    options.extensions = default_extensions(parts.next().unwrap_or("markdown"));
    for name in parts {
        if let Some(extension) = weavon_core::Extension::from_name(name) {
            options.extensions.enable(extension);
        }
    }
    let mut context = Context::pure();
    context.limits.max_nesting_depth = limit;
    crate::STEPS.with(|s| s.set(0));
    let _ = crate::read_markdown(text, "", &options, &mut context);
    crate::STEPS.with(|s| s.get())
}

/// A repeated text and an end text for each form.
const FORMS: &[(&str, &str, &str)] = &[
    ("single quotes, closer at the end", "'a ", "'b'"),
    ("double quotes, closer at the end", "\"a ", "\"b\""),
    ("superscripts, closer at the end", "^a ", "^b^"),
    ("subscripts, closer at the end", "~a ", "~b~"),
    ("strikeouts, closer at the end", "~~a ", "~~b~~"),
    ("emphasis, closer at the end", "*a ", "b*"),
    ("strong, closer at the end", "**a ", "b**"),
    ("attributes, closer at the end", "[a]{.c ", "}"),
    ("code attributes, closer at the end", "`a`{x=\"y\" ", "}"),
    ("attribute quotes, closer at the end", "[a]{x=\"", "}"),
    ("native spans, closer at the end", "<span>", "</span>"),
    ("link destinations, closer at the end", "[x](a(", "x)"),
    ("link titles, closer at the end", "[x](u \"", "x\")"),
    ("math, closer at the end", "$a ", "$b$"),
    ("inline notes, closer at the end", "^[a ", "]"),
    ("tag attributes, closer at the end", "<a title=\"", "\">"),
    ("single quotes, closer after each", "'a' ", ""),
    ("double quotes, closer after each", "\"a\" ", ""),
    ("emphasis, closer after each", "*a* ", ""),
    ("links, closer after each", "[a](u) ", ""),
    ("native spans, closer after each", "<span>a</span>", ""),
    ("code attributes, closer after each", "`a`{.c} ", ""),
    ("superscripts, closer after each", "^a^ ", ""),
    ("bracketed spans, closer after each", "[a]{.c} ", ""),
    ("math, closer after each", "$a$ ", ""),
    ("quotes alternating", "'a \"b ", ""),
    ("three quotes alternating", "'a \"b ^c ", ""),
    ("scripts alternating", "^a ~b ", ""),
    ("brackets and scripts alternating", "[a ^b ", ""),
    ("strikeout and subscript alternating", "~~a ^b ", ""),
    ("bare characters with URIs", "!", ""),
    ("two emphasis kinds alternating", "*a _b ", ""),
    ("emphasis and strong alternating", "*a **b ", ""),
    ("two strong kinds alternating", "**a __b ", ""),
    ("three emphasis kinds alternating", "*a _b **c ", ""),
    ("strikeout and superscript alternating", "~~a ^b ", ""),
    (
        "emphasis, subscript and superscript alternating",
        "*a ~b ^c ",
        "",
    ),
];

fn read_time(text: &str) -> Duration {
    let mut options = ReaderOptions::default();
    options.extensions = default_extensions("markdown");
    let mut best = Duration::MAX;
    for _ in 0..5 {
        let mut context = Context::pure();
        context.limits.max_nesting_depth = 16384;
        let start = Instant::now();
        let _ = crate::read_markdown(text, "", &options, &mut context);
        best = best.min(start.elapsed());
    }
    best
}

/// Returns `None` when the larger input (4 times as large) needs at most 6
/// times the work. Linear growth gives a factor of about 4 and quadratic
/// growth a factor of about 16. The work count does not depend on the load
/// of the machine.
fn compare(small_text: &str, large_text: &str) -> Option<String> {
    let small = read_steps(small_text);
    let large = read_steps(large_text);
    (large > small.saturating_mul(6)).then(|| format!("{small} steps then {large} steps"))
}

/// Inputs that previously scaled superlinearly, giving a name, the format, and
/// an input generator for a number of repetitions.
type Round3Form = (&'static str, &'static str, fn(usize) -> String);

const ROUND_3_FORMS: &[Round3Form] = &[
    ("bare URI parentheses", "markdown+autolink_bare_uris", |n| {
        format!("https://x/{}", ")".repeat(n))
    }),
    (
        "unclosed backslash math",
        "markdown+tex_math_single_backslash",
        |n| format!("p {}x", "\\(".repeat(n)),
    ),
    ("simple table columns", "markdown", |n| {
        format!(
            "{}\n{}\n{}\n\n",
            "a ".repeat(n),
            "- ".repeat(n),
            "b ".repeat(n)
        )
    }),
    ("environment end names", "markdown", |n| {
        format!("p \\begin{{x}}{}}}", "\\end{".repeat(n))
    }),
    ("TeX command arguments without closers", "markdown", |n| {
        format!("p {}}}", "\\end{".repeat(n))
    }),
    ("reference groups without closers", "markdown", |n| {
        format!("[x]: u {}\n\n[x]\n", "(x ".repeat(n))
    }),
    (
        "reference attribute groups without closers",
        "markdown",
        |n| format!("[x]: u {}\n\n[x]\n", "{x ".repeat(n)),
    ),
    ("comments on one line", "markdown", |n| "<!--x-->".repeat(n)),
    ("processing instructions on one line", "markdown", |n| {
        "<?x>".repeat(n)
    }),
    ("closing tags on one line", "markdown", |n| "</p>".repeat(n)),
    ("unclosed comments in html divs", "markdown", |n| {
        "<div>\n<!--\n".repeat(n)
    }),
    ("comments before text on many lines", "markdown", |n| {
        "<!--x-->x\n\n".repeat(n)
    }),
    ("nested brackets with no link", "markdown", |n| {
        format!("{}x{}", "[".repeat(n), "]".repeat(n))
    }),
    ("nested brackets with a reference", "markdown", |n| {
        format!("{}x{}\n\n[x]: u\n", "[".repeat(n), "]".repeat(n))
    }),
    (
        "closed html divs before paragraphs on one line",
        "markdown",
        |n| "<div></div><p></p>".repeat(n),
    ),
    ("html divs with comments on one line", "markdown", |n| {
        "<div><!-- c --> ".repeat(n)
    }),
    ("headings with open code spans", "markdown", |n| {
        format!("# `a\n{}", "# ``b\n".repeat(n))
    }),
    (
        "paragraphs with open code spans before fences",
        "markdown",
        |n| format!("`a\n{}", "``b\n```\n".repeat(n)),
    ),
    ("ragged grid tables", "markdown", |n| {
        format!(
            "{}+\n{}+{}+\n",
            "+-".repeat(n),
            "+\n".repeat(n),
            "-".repeat(2 * n - 1)
        )
    }),
    (
        "grid tables with one wide cell under many columns",
        "markdown",
        |n| {
            format!(
                "{}+\n|{}|\n{}+\n",
                "+-".repeat(n),
                " ".repeat(2 * n - 1),
                "+-".repeat(n)
            )
        },
    ),
    ("fenced divs in metadata", "markdown", |n| {
        format!(
            "---\nkey: \"{}x\\n{}\"\n---\n",
            "::: d\\n".repeat(n),
            ":::\\n".repeat(n)
        )
    }),
];

fn check_all() -> Vec<String> {
    let mut slow = Vec::new();
    for (name, format, make) in ROUND_3_FORMS {
        let small = read_steps_in(format, &make(250), 16384);
        let large = read_steps_in(format, &make(1000), 16384);
        if large > small.saturating_mul(6) {
            slow.push(format!("{name}: {small} steps then {large} steps"));
        }
    }
    for (name, pattern) in PATTERNS {
        let small = format!("{}x\n", pattern.repeat(1000));
        let large = format!("{}x\n", pattern.repeat(4000));
        if let Some(times) = compare(&small, &large) {
            slow.push(format!("{name}: {times}"));
        }
    }
    // Nested containers over many lines: the depth stays the same, and the
    // number of lines grows.
    let quotes = |lines: usize| "> ".repeat(50) + &"x\n".repeat(lines);
    if let Some(times) = compare(&quotes(200), &quotes(800)) {
        slow.push(format!("nested block quotes: {times}"));
    }
    let lists = |lines: usize| {
        let mut text = String::new();
        for depth in 0..30 {
            text.push_str(&" ".repeat(depth * 2));
            text.push_str("- a\n");
        }
        text.push_str(&format!("{}b\n", " ".repeat(60)).repeat(lines));
        text
    };
    if let Some(times) = compare(&lists(200), &lists(800)) {
        slow.push(format!("nested lists: {times}"));
    }
    // Lazy lines of one list item, each a fence opener with no closer.
    let fences = |lines: usize| format!("- x\n{}", "```a\n".repeat(lines));
    if let Some(times) = compare(&fences(1000), &fences(4000)) {
        slow.push(format!("unclosed fences as lazy lines: {times}"));
    }
    // Lists nested by indentation: each line is one level deeper. Twice the
    // lines give four times the bytes, so linear growth gives a factor of 4.
    for (name, marker, step) in [
        ("bullet lists nested by indentation", "- a\n", 2),
        ("ordered lists nested by indentation", "1. a\n", 3),
        ("bullet lists nested by four spaces", "- a\n", 4),
    ] {
        let stairs = |lines: usize| -> String {
            (0..lines)
                .map(|depth| " ".repeat(step * depth) + marker)
                .collect()
        };
        if let Some(times) = compare(&stairs(100), &stairs(200)) {
            slow.push(format!("{name}: {times}"));
        }
    }
    // Each construct with one closer at the very end, with a closer after
    // each opener, and two constructs that alternate.
    for (name, repeated, end) in FORMS {
        let small = format!("{}{end}\n", repeated.repeat(1000));
        let large = format!("{}{end}\n", repeated.repeat(4000));
        if let Some(times) = compare(&small, &large) {
            slow.push(format!("{name}: {times}"));
        }
    }
    let nested = |n: usize, open: &str, inner: &str, close: &str| {
        format!("{}{inner}{}", open.repeat(n), close.repeat(n))
    };
    for (name, open, inner, close) in [
        ("nested links", "[a ", "x", "](u)"),
        ("nested images", "![a ", "x", "](u)"),
        ("nested bracketed spans", "[a ", "x", "]{.c}"),
        ("nested native spans", "<span>a ", "x", "</span>"),
        ("nested inline notes", "^[a ", "x", "]"),
        ("nested fenced divs with closers", "::: d\n", "x\n", ":::\n"),
        (
            "nested HTML divs with closers",
            "<div>\n",
            "a\n",
            "</div>\n",
        ),
        (
            "nested raw elements with indented lines",
            " <section>\n",
            " a\n",
            " </section>\n",
        ),
        (
            "nested raw elements with indented lines and no closer",
            " <section>\n",
            " a\n",
            "",
        ),
    ] {
        if let Some(times) = compare(
            &nested(1000, open, inner, close),
            &nested(4000, open, inner, close),
        ) {
            slow.push(format!("{name}: {times}"));
        }
    }
    let envs = |n: usize| -> String {
        let mut text = String::from("p ");
        for i in 0..n {
            text.push_str(&format!("\\begin{{env{i}}}"));
        }
        text
    };
    if let Some(times) = compare(&envs(1000), &envs(4000)) {
        slow.push(format!("different environment names: {times}"));
    }
    let defs: String = (0..1000).map(|i| format!("[r{i}]: u{i}\n")).collect();
    let more: String = (0..4000).map(|i| format!("[r{i}]: u{i}\n")).collect();
    if let Some(times) = compare(&defs, &more) {
        slow.push(format!("reference definitions: {times}"));
    }
    slow
}

#[test]
fn time_grows_about_linearly() {
    let worker = std::thread::Builder::new()
        .stack_size(1 << 30)
        .spawn(check_all);
    // A failure to start the worker or a panic in it fails the test.
    let joined = worker.map(|handle| handle.join());
    assert!(matches!(&joined, Ok(Ok(_))), "the time test worker failed");
    if let Ok(Ok(slow)) = joined {
        assert!(slow.is_empty(), "{slow:?}");
    }
}

/// Open HTML containers, each with a literal token that no later text
/// closes. No blank line stops a search for the end of a token, and each
/// container holds the rest of the input.
const UNCLOSED_IN_CONTAINERS: &[(&str, &str)] = &[
    ("markdown", "<div>\n`a\n"),
    ("markdown", "<div>\n``a\n"),
    ("markdown", "<section>\nq ```a\n"),
    ("markdown", "<div>\n$a\n"),
    ("markdown", "<div>\n$$a\n"),
    ("markdown+tex_math_single_backslash", "<div>\n\\(a\n"),
    ("markdown+tex_math_double_backslash", "<div>\n\\\\[a\n"),
    ("markdown", "<div>\n<!--a\n"),
    ("markdown", "<div>\n<b title=\"a\n"),
    ("markdown", "<div>\n[a](b \"c\n"),
    ("markdown", "<div>\n[a]{title=\"b\n"),
    ("markdown", "<section>\n\\(a\n"),
    ("markdown-native_divs", "<div>\n`a\n"),
    ("markdown-markdown_in_html_blocks", "<div>\n`a\n"),
];

/// Returns the forms of `forms` whose steps at `large` repetitions exceed
/// twice the steps at `small` repetitions times the size ratio.
fn faster_than_linear(forms: &[(&str, &str)], small: usize, large: usize) -> Vec<String> {
    let mut slow = Vec::new();
    for (format, pattern) in forms {
        let a = read_steps_in(format, &pattern.repeat(small), 16384);
        let b = read_steps_in(format, &pattern.repeat(large), 16384);
        if b > a * (large / small) as u64 * 2 {
            slow.push(format!("{format} {pattern:?}: {a} then {b} steps"));
        }
    }
    slow
}

#[test]
fn html_closers_with_unclosed_tokens_grow_linearly() {
    let worker = std::thread::Builder::new().stack_size(1 << 30).spawn(|| {
        let slow = faster_than_linear(UNCLOSED_IN_CONTAINERS, 1000, 4000);
        assert!(slow.is_empty(), "faster than linear: {slow:?}");
    });
    assert!(
        matches!(worker.map(|handle| handle.join()), Ok(Ok(()))),
        "the HTML closer step test failed"
    );
}

#[test]
fn an_unclosed_code_span_in_20000_containers_is_linear() {
    let worker = std::thread::Builder::new().stack_size(1 << 30).spawn(|| {
        let slow = faster_than_linear(&[("markdown", "<div>\n`a\n")], 100, 20_000);
        assert!(slow.is_empty(), "faster than linear: {slow:?}");
    });
    assert!(
        matches!(worker.map(|handle| handle.join()), Ok(Ok(()))),
        "the 20,000 container step test failed"
    );
}

#[test]
fn nested_containers_with_unclosed_fences_grow_linearly() {
    const FORMS: &[(&str, &str)] = &[
        ("markdown", "<section>\n```a\n"),
        ("markdown", "<div>\n~~~\n"),
        ("markdown", "<div>\n````\n"),
        ("markdown", "x\n<div>\n```\n"),
        ("markdown-markdown_in_html_blocks", "<section>\n```a\n"),
    ];
    let worker = std::thread::Builder::new().stack_size(1 << 30).spawn(|| {
        let slow = faster_than_linear(FORMS, 100, 2000);
        assert!(slow.is_empty(), "faster than linear: {slow:?}");
    });
    assert!(
        matches!(worker.map(|handle| handle.join()), Ok(Ok(()))),
        "the unclosed fence step test failed"
    );
}

/// Raw TeX, literate Haskell, MultiMarkdown attributes and the attribute
/// `markdown`: forms that read ahead for a closer.
#[test]
fn raw_tex_and_extension_forms_grow_linearly() {
    const FORMS: &[(&str, &str)] = &[
        ("markdown", "x \\foo{"),
        ("markdown", "x \\begin{x} "),
        ("markdown", "p \\section{a} "),
        ("markdown", "\\a b\n"),
        ("markdown", "\\emph{x}\n"),
        ("markdown", "\\begin{x}a\\end{x}\n\n"),
        ("markdown", "\\begin{align}\nq\n\n"),
        ("markdown", "p \\begin{x}\n\n"),
        ("markdown", "\\begin{x}\n\n"),
        ("markdown", "\\def\\x{y}\n\n$\\x$\n\n"),
        ("markdown+literate_haskell", "\\begin{code}\n"),
        ("markdown+literate_haskell", "> a\n"),
        ("markdown+mmd_link_attributes", "[r]: /u w=\"\n"),
        ("markdown+markdown_attribute", "<div markdown=\"1\">\n"),
        ("markdown+autolink_bare_uris", "(a"),
    ];
    let worker = std::thread::Builder::new().stack_size(1 << 30).spawn(|| {
        let slow = faster_than_linear(FORMS, 250, 1000);
        assert!(slow.is_empty(), "faster than linear: {slow:?}");
    });
    assert!(
        matches!(worker.map(|handle| handle.join()), Ok(Ok(()))),
        "the raw TeX step test failed"
    );
}

/// I-MD-76: 4,000 nested HTML containers that each hold an unclosed fence
/// line, with and without the closing tags at the end.
#[test]
fn four_thousand_containers_with_unclosed_fences_grow_linearly() {
    let worker = std::thread::Builder::new().stack_size(1 << 30).spawn(|| {
        let steps = |levels: usize, closer: &str| {
            let text = "<section>\n```a\n".repeat(levels) + &closer.repeat(levels);
            read_steps(&text)
        };
        for closer in ["", "</section>\n"] {
            let (small, large) = (steps(1000, closer), steps(4000, closer));
            eprintln!(
                "I-MD-76 closer {closer:?}: {small} steps for 1,000 levels, {large} for 4,000"
            );
            assert!(
                large <= small * 4 * 2,
                "closer {closer:?}: {small} steps for 1,000 levels, {large} for 4,000"
            );
        }
    });
    assert!(
        matches!(worker.map(|handle| handle.join()), Ok(Ok(()))),
        "the 4,000 container fence step test failed"
    );
}

#[test]
fn headings_with_distinct_unmatched_code_grow_linearly() {
    let worker = std::thread::Builder::new().stack_size(1 << 30).spawn(|| {
        let make = |n| -> String {
            (1..=n).map(|i| format!("# {}a\n", "`".repeat(i))).collect()
        };
        let small = make(100);
        let large = make(400);
        let small_steps = read_steps(&small);
        let large_steps = read_steps(&large);
        let size_ratio = large.len().div_ceil(small.len()) as u64;
        assert!(large_steps <= small_steps * size_ratio * 2,
            "distinct heading code: {small_steps} steps for {} bytes, then {large_steps} for {} bytes",
            small.len(), large.len());
    });
    assert!(
        matches!(worker.map(|handle| handle.join()), Ok(Ok(()))),
        "the distinct heading step test failed"
    );
}

/// Prints the work count of each form of the rule 21c table at 12,500 and
/// 50,000 repetitions with the depth limit of the program.
#[test]
#[ignore = "prints work counts, 33 s in a debug build"]
fn print_rule_21c_steps() {
    let worker = std::thread::Builder::new().stack_size(1 << 30).spawn(|| {
        for form in ["__a ~~b ", "~~a _b ", "_a \"b ", "\"a __b ", "*a _b "] {
            for n in [4000, 8000, 12_500, 16_000, 32_000, 50_000, 64_000] {
                let text = format!("{}\n", form.repeat(n));
                let start = Instant::now();
                let steps = read_steps(&text);
                println!(
                    "{form:?} {n} {steps} steps, {} per unit, {:?}",
                    steps / n as u64,
                    start.elapsed()
                );
            }
        }
    });
    assert!(matches!(worker.map(|handle| handle.join()), Ok(Ok(()))));
}

/// The openers of rule 21a, each followed by a word.
const OPENERS: &[&str] = &[
    "*a ", "_a ", "**a ", "__a ", "~~a ", "^a ", "~a ", "==a ", "\"a ", "'a ", "[a ", "![a ",
    "<span>a ",
];

/// The text after the repeated pair: no closer, and one closer of each kind.
/// With the closers, each opener has a possible closer at the end. The
/// tests with a small depth limit use only the first end: past the limit,
/// each failed level reads the literal rest again for its closer, so the
/// work for each pair is larger there by a constant factor (I-MD-35).
const PAIR_ENDS: &[&str] = &[
    "x\n",
    "x~~ y** z__ w* v_ \"u\" 't' s^ r~ q== ]p](u) </span>\n",
];

fn pair_ratios(limit: usize, ends: &[&str]) -> Vec<(String, String, u64, u64)> {
    let read = |pair: &str, end: &str, n: usize| {
        read_steps_limited(&format!("{}{end}", pair.repeat(n)), limit)
    };
    let mut out = Vec::new();
    for a in OPENERS {
        for b in OPENERS {
            if a == b {
                continue;
            }
            for end in ends {
                let small = read(&format!("{a}{b}"), end, 150);
                let large = read(&format!("{a}{b}"), end, 600);
                out.push(((*a).to_string(), format!("{b}{end}"), small, large));
            }
        }
    }
    out
}

#[test]
fn pairs_of_openers_grow_linearly() {
    check_pairs(16384, PAIR_ENDS);
}

/// 150 pairs nest less deep than 300 levels, and 600 pairs nest deeper. The
/// part past the limit must not need more work for each pair than the part
/// before it.
#[test]
fn pairs_of_openers_grow_linearly_across_the_limit() {
    check_pairs(300, &PAIR_ENDS[..1]);
}

/// 600 pairs nest deeper than the default limit of 128 levels.
#[test]
fn pairs_of_openers_grow_linearly_past_the_default_limit() {
    check_pairs(128, &PAIR_ENDS[..1]);
}

fn check_pairs(limit: usize, ends: &'static [&'static str]) {
    let worker = std::thread::Builder::new()
        .stack_size(1 << 30)
        .spawn(move || pair_ratios(limit, ends));
    let joined = worker.map(|handle| handle.join());
    assert!(matches!(&joined, Ok(Ok(_))), "the time test worker failed");
    let Ok(Ok(rows)) = joined else {
        return;
    };
    let mut wrong = Vec::new();
    for (a, b, small, large) in rows {
        // Linear growth gives 4 and quadratic growth gives 16.
        if large > small.saturating_mul(6) {
            wrong.push(format!("{a:?} {b:?}: {small} then {large} steps"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// Tables one after the other. Each table can read up to the end of its
/// container, but the reader must not copy the rest of the lines for each
/// table.
const CONSECUTIVE_TABLES: &[(&str, &str)] = &[
    (
        "markdown",
        ": Cap\n\n----------\nA   B\n----------\nx   y\n\n----------\n\n",
    ),
    (
        "markdown",
        ": Cap\n\n-----  -----\na      b\n-----  -----\n\n",
    ),
    ("markdown", "-----  -----\na      b\n-----  -----\n\n"),
    (
        "markdown",
        "----------\nA   B\n----------\nx   y\n\n----------\n\n",
    ),
    (
        "markdown",
        "Table: Cap\n\n+---+---+\n| a | b |\n+---+---+\n\n",
    ),
];

#[test]
fn consecutive_captioned_tables_grow_linearly() {
    let worker = std::thread::Builder::new().stack_size(1 << 30).spawn(|| {
        let slow = faster_than_linear(CONSECUTIVE_TABLES, 200, 2000);
        assert!(slow.is_empty(), "faster than linear: {slow:?}");
    });
    assert!(
        matches!(worker.map(|handle| handle.join()), Ok(Ok(()))),
        "the consecutive table step test failed"
    );
}

#[test]
fn pipe_table_unclosed_processing_instructions_grow_linearly() {
    let make = |n: usize| format!("| h |\n|---|\n| {} |\n", "<?a ".repeat(n));
    let small = read_steps(&make(200)).max(1);
    let large = read_steps(&make(800));
    // 4x input: linear is ~4x, quadratic would be ~16x.
    assert!(
        large <= small.saturating_mul(6),
        "pipe-table unclosed <? grew faster than linear: {small} then {large}"
    );

    // An expired deadline must also stop pipe-table scanning cleanly.
    // Subtracting a duration from now can panic where the clock started less
    // than that duration ago.
    let mut options = ReaderOptions::default();
    options.extensions = default_extensions("markdown");
    let mut context = Context::pure();
    let expired = Instant::now();
    context.set_deadline(Some(expired));
    let err = crate::read_markdown(&make(2000), "", &options, &mut context);
    assert!(err.is_err(), "expected expired deadline error");
}

#[test]
fn pipe_table_unclosed_math_and_html_grow_linearly() {
    for (name, unit, suffix) in [
        ("unclosed display math", "$$a ", ""),
        ("unclosed braced math", "${a ", ""),
        ("unclosed html comment", "<!-- a ", ""),
        ("unclosed quoted html attr", "<a title=\"x ", ""),
        ("unclosed html tags before gt", "<a x=1 ", ">"),
    ] {
        let make = |n: usize| format!("| h |\n|---|\n| {}{suffix} |\n", unit.repeat(n));
        let small = read_steps(&make(200)).max(1);
        let large = read_steps(&make(800));
        assert!(
            large <= small.saturating_mul(6),
            "pipe-table {name} grew faster than linear: {small} then {large}"
        );
    }

    // Balanced nested `${` ... `}` runs in a pipe-table row must also scale linearly.
    let make_balanced = |n: usize| {
        format!(
            "| h | h2 |\n|---|---|\n| {}{} | x |\n",
            "${".repeat(n),
            "}".repeat(n)
        )
    };
    let small = read_steps(&make_balanced(400)).max(1);
    let large = read_steps(&make_balanced(1600));
    assert!(
        large <= small.saturating_mul(6),
        "pipe-table nested braced math grew faster than linear: {small} then {large}"
    );
}

#[test]
fn short_paragraphs_after_high_cardinality_backticks_stay_constant_work() {
    let mut heavy = String::new();
    for len in 1..=300 {
        for _ in 0..len {
            heavy.push('`');
        }
        heavy.push_str("a ");
    }
    heavy.push_str("\n\n");

    let base = read_steps(&heavy);
    let with_200 = read_steps(&format!("{heavy}{}", "`x`\n\n".repeat(200)));
    let with_800 = read_steps(&format!("{heavy}{}", "`x`\n\n".repeat(800)));
    let delta_200 = with_200.saturating_sub(base);
    let delta_800 = with_800.saturating_sub(base);
    // Without capping retained run-length keys, each short paragraph would iterate
    // all 300 map entries (60,000+ steps for 200 paragraphs; 240,000+ for 800).
    assert!(
        delta_200 < 20_000,
        "short paragraphs paid per-key cost from earlier backticks: delta_200={delta_200}"
    );
    assert!(
        delta_800 <= delta_200.max(1).saturating_mul(6),
        "short paragraphs did not scale linearly: delta_200={delta_200}, delta_800={delta_800}"
    );
}

/// A format, a name, and the input for a number of repetitions.
type RawForm = (&'static str, &'static str, fn(usize) -> String);

/// Raw HTML elements whose closer search could read the rest of the input
/// again for each element, covering unclosed openers with one closer at the end
/// (where 1,000 openers previously took 4 times as long as 500), complete
/// elements on one line or on many lines, and unclosed openers of two
/// names, in a list or in a block quote.
#[test]
fn raw_html_element_searches_grow_linearly() {
    const MA: &str = "markdown+markdown_attribute";
    let forms: &[RawForm] = &[
        (MA, "unclosed openers with one closer", |n| {
            format!("<div>\n{}</section>\n</div>\n", "<section>\n".repeat(n))
        }),
        (MA, "complete elements on one line", |n| {
            format!("{}\n", "<section>x</section>".repeat(n))
        }),
        (MA, "complete elements on one line in a div", |n| {
            format!("<div>\n{}\n</div>\n", "<section>x</section>".repeat(n))
        }),
        (MA, "complete elements on many lines", |n| {
            "<section>x</section>\n".repeat(n)
        }),
        (MA, "verbatim elements on many lines", |n| {
            format!("<div>\n{}</div>\n", "<pre>x</pre>\n".repeat(n))
        }),
        (MA, "unclosed openers of two names", |n| {
            format!("<div>\n{}</div>\n", "<section>\n<article>\n".repeat(n))
        }),
        (MA, "unclosed openers in block quotes", |n| {
            format!("<div>\n{}</div>\n", "> <section>\n".repeat(n))
        }),
        ("markdown", "unclosed openers in list items", |n| {
            format!("<div>\n{}</div>\n", "- <section>\n".repeat(n))
        }),
        (
            "markdown",
            "unclosed markdown openers with one closer",
            |n| format!("<div>\n{}</section>\n</div>\n", "<section>\n".repeat(n)),
        ),
        (MA, "incomplete openers before blank lines", |n| {
            "<section\n\n".repeat(n)
        }),
        (
            "markdown",
            "incomplete markdown openers before blank lines",
            |n| "<section\n\n".repeat(n),
        ),
        ("markdown", "block tags in a bracket with no closer", |n| {
            format!("[\n{}", "<section>\n".repeat(n))
        }),
        (
            "markdown",
            "block tags after brackets with no closer",
            |n| "[\n<section>\n".repeat(n),
        ),
        (
            "markdown",
            "block tags after brackets with trailing code closer",
            |n| format!("{}`]`\n", "[\n<section>\n".repeat(n)),
        ),
        (
            "markdown",
            "nested brackets and multi-line code spans with block tags",
            |n| format!("{}]\n", "[\n`a\nb`\n<section>\n".repeat(n)),
        ),
        (
            "markdown",
            "alternating raw pre backticks before a valid bracket closer",
            |n| {
                format!(
                    "{}a [\n<section>\n]\n`\n",
                    "a [\n<pre>\n`\n</pre>\n".repeat(n)
                )
            },
        ),
    ];
    let worker = std::thread::Builder::new()
        .stack_size(1 << 30)
        .spawn(move || {
            let mut slow = Vec::new();
            for (format, name, make) in forms {
                let small = read_steps_in(format, &make(500), 16384);
                let large = read_steps_in(format, &make(2000), 16384);
                if large > small * 4 * 2 {
                    slow.push(format!("{name}: {small} steps then {large} steps"));
                }
            }
            assert!(slow.is_empty(), "faster than linear: {slow:?}");
            // Long bracket lines and repeated alternating token parities must
            // never drop a valid closer.
            let long_bracket = format!("a [{}\n<section>\n]\n", "x".repeat(5000));
            let mut opts = ReaderOptions::default();
            opts.extensions = default_extensions("markdown");
            let mut ctx_empty = Context::pure();
            let doc_empty = crate::read_markdown(&long_bracket, "", &opts, &mut ctx_empty).unwrap();
            let mut ctx_named = Context::pure();
            let doc_named = crate::read_markdown(
                &long_bracket,
                "/tmp/a-very-long-path.md",
                &opts,
                &mut ctx_named,
            )
            .unwrap();
            assert_eq!(doc_empty, doc_named);
            assert_eq!(
                doc_empty.blocks.len(),
                1,
                "long bracket span must stay one paragraph: {:?}",
                doc_empty.blocks
            );
            let alternating = format!(
                "{}a [\n<section>\n]\n`\n",
                "a [\n<pre>\n`\n</pre>\n".repeat(201)
            );
            let mut ctx_alt = Context::pure();
            let doc_alt = crate::read_markdown(&alternating, "", &opts, &mut ctx_alt).unwrap();
            assert!(
                matches!(doc_alt.blocks.last(), Some(weavon_ast::Block::Para(_))),
                "valid closer after alternating raw pre backticks must stay one Para: {:?}",
                doc_alt.blocks.last()
            );
        });
    assert!(
        matches!(worker.map(|handle| handle.join()), Ok(Ok(()))),
        "the raw HTML element step test failed"
    );
}

/// A form of raw TeX in a div: a name and the input for a number of lines.
type TexForm = (&'static str, fn(usize) -> String);

/// Unclosed TeX environments in a div, each with a different name, previously
/// made the closer scan read the rest of the lines once for each name (1,600,
/// 3,200 and 6,400 lines took 0.18 s, 0.64 s and 2.27 s). Environments of one
/// name, closers in TeX comments, and commands with
/// their arguments on the next line are checked too.
#[test]
fn tex_environments_in_a_div_grow_linearly() {
    const FORMS: &[TexForm] = &[
        ("different unclosed names", |n| {
            let lines: String = (0..n).map(|i| format!("\\begin{{env{i}}}\n")).collect();
            format!("<div>\n{lines}")
        }),
        ("different unclosed names on one line", |n| {
            let line: String = (0..n).map(|i| format!("\\begin{{env{i}}}")).collect();
            format!("<div>\n{line}\n</div>\n")
        }),
        ("different names with closers in comments", |n| {
            let lines: String = (0..n)
                .map(|i| format!("\\begin{{env{i}}}% \\end{{env{i}}}\n"))
                .collect();
            format!("<div>\n{lines}</div>\n")
        }),
        ("one unclosed name", |n| {
            format!("<div>\n{}", "\\begin{center}\n".repeat(n))
        }),
        ("nested environments of one name", |n| {
            format!(
                "<div>\n{}{}</div>\n",
                "\\begin{center}\n".repeat(n),
                "\\end{center}\n".repeat(n)
            )
        }),
        ("closed environments of one name", |n| {
            format!(
                "<div>\n{}</div>\n",
                "\\begin{center}x\\end{center}\n".repeat(n)
            )
        }),
        ("arguments on the next line", |n| {
            format!("<div>\n{}</div>\n", "\\section\n{a}\n".repeat(n))
        }),
    ];
    let worker = std::thread::Builder::new().stack_size(1 << 30).spawn(|| {
        let mut slow = Vec::new();
        for (name, make) in FORMS {
            let (small, large) = (read_steps(&make(1600)), read_steps(&make(6400)));
            eprintln!("{name}: {small} steps for 1,600 lines, {large} for 6,400");
            if large > small * 4 * 2 {
                slow.push(format!("{name}: {small} steps then {large} steps"));
            }
        }
        // The time of the review input grows as its work count does: a
        // quadratic search takes about 16 times as long for 4 times the lines.
        if std::env::var_os("WEAVON_TIMING").is_some() {
            let (small_time, large_time) = (
                read_time(&(FORMS[0].1)(1600)),
                read_time(&(FORMS[0].1)(6400)),
            );
            eprintln!(
                "different unclosed names: {small_time:?} for 1,600 lines, {large_time:?} for 6,400"
            );
            if large_time > small_time * 8 + Duration::from_millis(20) {
                slow.push(format!(
                    "different unclosed names: {small_time:?} then {large_time:?}"
                ));
            }
        }
        assert!(slow.is_empty(), "faster than linear: {slow:?}");
    });
    assert!(
        matches!(worker.map(|handle| handle.join()), Ok(Ok(()))),
        "the raw TeX environment step test failed"
    );
}

/// Unclosed TeX environments in a div, each with a different name and a blank
/// line after it, previously made the block parser read the rest of the lines
/// once for each name (400, 800 and 1,600 environments took 0.18 s, 0.71 s and
/// 2.87 s). Environments whose content
/// holds only whole environments, math environments with closers in TeX
/// comments, and commands with a comment before their arguments are checked
/// too.
#[test]
fn tex_environments_between_blank_lines_grow_linearly() {
    const FORMS: &[TexForm] = &[
        ("different unclosed names between blank lines", |n| {
            let lines: String = (0..n).map(|i| format!("\\begin{{env{i}}}\n\n")).collect();
            format!("<div>\n{lines}")
        }),
        ("unclosed quotes in centers", |n| {
            format!("<div>\n{}", "\\begin{center}\n\\begin{quote}\n\n".repeat(n))
        }),
        ("centers with closers of another name", |n| {
            format!("<div>\n{}", "\\begin{center}\n\\end{quote}\n\n".repeat(n))
        }),
        ("unclosed quotes in centers in a paragraph", |n| {
            "\\begin{center} \\begin{quote}\n".repeat(n)
        }),
        ("math environments with closers in comments", |n| {
            format!("<div>\n{}", "x \\begin{align}%\\end{align}\n".repeat(n))
        }),
        ("comments before arguments", |n| {
            format!("<div>\n{}</div>\n", "\\section%\n{a}\n".repeat(n))
        }),
    ];
    let worker = std::thread::Builder::new().stack_size(1 << 30).spawn(|| {
        let mut slow = Vec::new();
        for (name, make) in FORMS {
            let (small, large) = (read_steps(&make(400)), read_steps(&make(1600)));
            eprintln!("{name}: {small} steps for 400 forms, {large} for 1,600");
            if large > small * 4 * 2 {
                slow.push(format!("{name}: {small} steps then {large} steps"));
            }
        }
        // A quadratic search takes about 16 times as long for 4 times the
        // environments.
        if std::env::var_os("WEAVON_TIMING").is_some() {
            let (small_time, large_time) = (
                read_time(&(FORMS[0].1)(400)),
                read_time(&(FORMS[0].1)(1600)),
            );
            eprintln!("different unclosed names: {small_time:?} for 400 forms, {large_time:?} for 1,600");
            if large_time > small_time * 8 + Duration::from_millis(20) {
                slow.push(format!(
                    "different unclosed names between blank lines: {small_time:?} then {large_time:?}"
                ));
            }
        }
        assert!(slow.is_empty(), "faster than linear: {slow:?}");
    });
    assert!(
        matches!(worker.map(|handle| handle.join()), Ok(Ok(()))),
        "the raw TeX environment step test failed"
    );
}

/// Returns a grid table with `columns` columns, a header row and one body row.
fn wide_grid_table(columns: usize) -> String {
    let border = format!("+{}\n", "-+".repeat(columns));
    let rule = format!("+{}\n", "=+".repeat(columns));
    let row = format!("|{}\n", "a|".repeat(columns));
    format!("{border}{row}{rule}{row}{border}")
}

#[test]
fn wide_grid_tables_grow_linearly() {
    // Each corner of the last border line used to walk the rest of the
    // line: 20,000 columns took 10 seconds.
    let small = read_steps(&wide_grid_table(1250)).max(1);
    let large = read_steps(&wide_grid_table(5000));
    // 4x input: linear is ~4x, quadratic would be ~16x.
    assert!(
        large <= small.saturating_mul(6),
        "wide grid tables grew faster than linear: {small} then {large}"
    );
    let start = Instant::now();
    let _ = read_steps(&wide_grid_table(5000));
    if std::env::var_os("WEAVON_TIMING").is_some() {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "a 5,000-column grid table took {:?}",
            start.elapsed()
        );
    }
}

/// Returns the degenerate grid table of the review: a wide border, a wide
/// row, the same border and row again, and a final border of one cell. Each
/// corner of the middle border passes the next-line check.
fn degenerate_grid_table(columns: usize) -> String {
    let border = format!("+{}\n", "-+".repeat(columns));
    let row = format!("|{}\n", " |".repeat(columns));
    format!("{border}{row}{border}{row}+-+\n")
}

#[test]
fn degenerate_grid_borders_grow_linearly() {
    // Each corner of the middle border walked the rest of the border.
    let small = read_steps(&degenerate_grid_table(4000)).max(1);
    let large = read_steps(&degenerate_grid_table(16000));
    // 4x input: linear is ~4x, quadratic would be ~16x.
    assert!(
        large <= small.saturating_mul(6),
        "degenerate grid borders grew faster than linear: {small} then {large}"
    );
    let start = Instant::now();
    let _ = read_steps(&degenerate_grid_table(16000));
    if std::env::var_os("WEAVON_TIMING").is_some() {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "a 16,000-column degenerate grid table took {:?}",
            start.elapsed()
        );
    }
}

/// Returns a grid table with one wide row of `columns` cells above `rows`
/// rows of one narrow cell. Pandoc fills the rest of each narrow row with
/// empty cells.
fn wide_over_narrow_grid_table(columns: usize, rows: usize) -> String {
    let border = format!("+{}\n", "-+".repeat(columns));
    let row = format!("|{}\n", " |".repeat(columns));
    format!("{border}{row}{border}{}", "| |\n+-+\n".repeat(rows))
}

#[test]
fn grid_table_padding_respects_the_cell_limit() {
    let mut options = ReaderOptions::default();
    options.extensions = default_extensions("markdown");
    let mut context = Context::pure();
    context.limits.max_table_cells = 10_000;
    crate::STEPS.with(|s| s.set(0));
    let result = crate::read_markdown(
        &wide_over_narrow_grid_table(1000, 1000),
        "",
        &options,
        &mut context,
    );
    let steps = crate::STEPS.with(std::cell::Cell::get);
    match result {
        Err(weavon_core::Error::App(message)) => {
            assert!(message.contains("max_table_cells"), "{message}");
        }
        other => panic!("expected the cell limit error, got {other:?}"),
    }
    // The check comes before the reader makes the 1,000,000 empty cells.
    assert!(steps < 1_000_000, "{steps} steps");
    // A small table of the same form stays a table.
    let doc = crate::read_markdown(
        &wide_over_narrow_grid_table(3, 2),
        "",
        &options,
        &mut context,
    );
    let blocks = doc.map(|doc| doc.blocks).unwrap_or_default();
    assert!(
        matches!(blocks.as_slice(), [weavon_ast::Block::Table(_)]),
        "{blocks:?}"
    );
}

#[test]
fn a_cancelled_token_stops_the_markdown_read() {
    let mut options = ReaderOptions::default();
    options.extensions = default_extensions("markdown");
    let mut context = Context::pure();
    let token = weavon_core::CancelToken::new();
    token.cancel();
    context.set_cancel_token(Some(token));
    let result = crate::read_markdown(&wide_grid_table(5000), "", &options, &mut context);
    assert!(
        matches!(result, Err(weavon_core::Error::Cancelled)),
        "{result:?}"
    );
}
