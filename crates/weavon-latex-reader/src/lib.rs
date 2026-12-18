//! The `latex` reader: LaTeX text to the document tree, with the results of
//! <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.
//!
//! The module `tokens` splits the input into TeX tokens. The module `parse`
//! expands the macros of the input (`latex_macros`) and builds the tree with
//! rules that were found with Pandoc as a black box. Math stays TeX source
//! in a `Math` element, as in Pandoc.

#![cfg_attr(not(test), deny(clippy::disallowed_methods))]

use weavon_core::shared::{IntoText, text_from};
mod parse;
mod raw;
#[cfg(test)]
mod span_tests;
#[cfg(test)]
mod stress;

pub use weavon_latex_reader_core::FieldOptions;
use weavon_latex_reader_core::{inlines, tokens};

use std::sync::Arc;

use weavon_ast::{Inline, Pandoc};
use weavon_core::{
    Context, Diagnostic, Error, Extension, Extensions, FormatId, Limits, Reader, ReaderOptions,
    Result, Sources,
};

use crate::parse::{Cold, Stop, new_parser};

pub use crate::raw::{
    CommandClass, Macros, RawKind, RawTex, command_class, graphicspath_folders, raw_tex_block,
    raw_tex_inline,
};

/// Returns the reader when the format name is `latex`.
pub fn reader(format: &str) -> Option<Reader> {
    (format == FormatId::Latex).then(|| Reader::Text(Arc::new(read)))
}

fn read(sources: &Sources, options: &ReaderOptions, context: &mut Context) -> Result<Pandoc> {
    let input = sources.as_cow();
    let native = options.native_features || context.compat_mode().is_native();
    let mut parser = new_parser(&input, options.extensions, context).map_err(parse_error)?;
    parser.native_features = native;
    if let [source] = sources.0.as_slice() {
        parser.source_name.clone_from(&source.name);
    }
    let blocks = Cold(&mut parser).document().map_err(|stop| {
        if matches!(stop, Stop::Loop(_)) && parser.budget_spent.get() {
            report_macro_limit(parser.context);
        }
        parse_error(stop)
    })?;
    let spans = parser.spans.take();
    let meta = std::mem::take(&mut parser.meta);
    drop(parser);
    context.store_spans(spans, &blocks);
    Ok(Pandoc { meta, blocks })
}

/// Parses one BibTeX or BibLaTeX field value within the supplied limits.
/// The parser uses no external resources. A field whose macros use the
/// token budget gives [`Error::MacroLoop`]. The function has no context of
/// the caller, so it does not add the `E_LATEX_MACRO_LIMIT` diagnostic.
pub fn parse_field_inlines(
    text: &str,
    options: FieldOptions,
    limits: &Limits,
) -> Result<Vec<Inline>> {
    if text.len() as u64 > limits.max_input_size {
        return Err(Error::Parse(
            "the bibliography field exceeds the input size limit".into_text(),
        ));
    }
    let mut context = Context::pure();
    context.limits = *limits;
    let extensions = Extensions::from_list(&[Extension::Smart, Extension::RawTex]);
    new_parser(text, extensions, &mut context)
        .and_then(|mut parser| Cold(&mut parser).field_inlines(options))
        .map_err(parse_error)
}

/// Adds the diagnostic of a document whose macro expansions used their
/// token budget. Compat mode keeps only the macro loop error of Pandoc.
fn report_macro_limit(context: &mut Context) {
    if context.compat_mode().is_compat() {
        return;
    }
    let limit = context.limits.max_macro_expansions;
    context.emit_diagnostic(
        Diagnostic::error(
            "E_LATEX_MACRO_LIMIT",
            weavon_ast::join_text!(
                "The macro expansions exceed the limit of ",
                limit,
                " tokens."
            ),
        )
        .with_help(
            "The limit is `max_macro_expansions` plus 20 tokens for each token of the input.",
        ),
    );
}

fn parse_error(stop: Stop) -> Error {
    match stop {
        Stop::NestedDocument => Error::Parse(text_from("unexpected nested document")),
        Stop::TableLimit => Error::Parse(text_from("the table has too many cells")),
        Stop::TooDeep => Error::Parse(text_from("the document is nested too deeply")),
        Stop::InputLimit => Error::Parse(text_from("the input exceeds the size limit")),
        Stop::Loop(name) => Error::MacroLoop(name),
        Stop::Unexpected(message) => Error::Parse(message),
        Stop::Stuck(message) => Error::ShouldNeverHappen(message),
    }
}

#[cfg(test)]
mod tests {

    use weavon_ast::{Attr, Block, Inline, Target};
    use weavon_core::FormatSpec;

    use super::*;
    use crate::parse::{Cold, new_parser};

    #[test]
    fn bibliography_field_rejects_unclosed_math() {
        assert!(parse_field_inlines("$x", FieldOptions::default(), &Limits::default()).is_err());
    }

    #[test]
    fn bibliography_field_consumes_definitions_without_expanding_macros() {
        let text = r"\global\def\Z{z}\gdef\Y{\Z\Z}\edef\X{\Y\Y}\xdef\W{\X\X}\let\V=\W\newcommand{\U}{\V\V}\providecommand{\T}{\U\U}\newenvironment{foo}{\T}{end}\renewenvironment{foo}{\T}{end}\DeclareMathOperator{\S}{sin}\T \renewcommand{\emph}[1]{Z}\emph{e}";
        let raw = |text: &str| Inline::raw_inline(weavon_ast::Format::new("latex"), text.into());
        assert_eq!(
            parse_field_inlines(text, FieldOptions::default(), &Limits::default()).unwrap(),
            vec![
                raw("\\T "),
                raw(r"\renewcommand{\emph}[1]{Z}"),
                Inline::Emph(vec![Inline::Str("e".into())]),
            ]
        );
    }

    #[test]
    fn bibliography_field_keeps_case_protection_on_braced_words() {
        let source = r"{ABC} {lower} {The cat} {{École}} {\emph{hello}} \emph{world}";
        let options = FieldOptions {
            keep_brace_spans: true,
        };
        let actual = parse_field_inlines(source, options, &Limits::default()).unwrap();
        let text = |s: &str| Inline::Str(s.into());
        let span = |nocase: bool, children| {
            Inline::span(
                Attr::new(
                    "",
                    if nocase {
                        vec!["nocase".into()]
                    } else {
                        Vec::new()
                    },
                    Vec::new(),
                ),
                children,
            )
        };
        assert_eq!(
            actual,
            vec![
                span(false, vec![text("ABC")]),
                Inline::Space,
                span(true, vec![text("lower")]),
                Inline::Space,
                span(true, vec![text("The"), Inline::Space, text("cat")]),
                Inline::Space,
                span(false, vec![text("École")]),
                Inline::Space,
                span(false, vec![Inline::Emph(vec![text("hello")])]),
                Inline::Space,
                Inline::Emph(vec![text("world")]),
            ]
        );
        assert_eq!(
            parse_field_inlines("a{b}c", FieldOptions::default(), &Limits::default()).unwrap(),
            vec![text("abc")]
        );
    }

    #[test]
    fn bibliography_field_uses_no_external_input_and_checks_limits() {
        let options = FieldOptions {
            keep_brace_spans: true,
        };
        let limits = Limits::default();
        assert_eq!(
            parse_field_inlines(r"\input{missing}", options, &limits).unwrap(),
            vec![Inline::raw_inline(
                weavon_ast::Format::new("latex"),
                r"\input{missing}".into()
            )]
        );
        assert!(
            parse_field_inlines(r"\include{missing}", options, &limits)
                .unwrap()
                .is_empty()
        );
        let limits = Limits {
            max_nesting_depth: 2,
            ..Limits::default()
        };
        assert!(matches!(parse_field_inlines("{{{x}}}", options, &limits),
            Err(Error::Parse(message)) if message == "the document is nested too deeply"));
        let limits = Limits {
            max_input_size: 1,
            ..Limits::default()
        };
        assert!(parse_field_inlines("é", options, &limits).is_err());
    }

    fn options(format: &str) -> ReaderOptions {
        let mut options = ReaderOptions::default();
        options.extensions = FormatSpec::parse(format).extensions().expect("format");
        options
    }

    fn convert(input: &str, format: &str) -> Result<Pandoc> {
        let mut context = Context::pure();
        read(&Sources::from_text(input), &options(format), &mut context)
    }

    fn convert_native(input: &str, format: &str) -> Result<Pandoc> {
        let mut opts = options(format);
        opts.native_features = true;
        let mut context = Context::pure().with_compat(weavon_core::CompatMode::Native);
        read(&Sources::from_text(input), &opts, &mut context)
    }

    #[test]
    fn math_and_citation_groups_require_a_closer() {
        for input in ["$x\n", "\\[ x\n", "\\( x\n", "a $x$ $y\n"] {
            let error = convert(input, "latex").unwrap_err();
            assert!(
                error.to_string().contains("unexpected end of input"),
                "{input:?}: {error}"
            );
        }
        let error = convert("\\cite{a\n", "latex").unwrap_err();
        assert!(error.to_string().contains("unexpected ()"));
        let doc = convert("$$x\n", "latex").unwrap();
        assert_eq!(
            doc.blocks,
            vec![Block::Para(vec![
                Inline::Math(
                    weavon_ast::MathType::InlineMath,
                    weavon_ast::Text::default()
                ),
                Inline::Str("x".into()),
            ])]
        );
    }

    #[test]
    fn optional_linebreak_consumes_the_space_after_its_argument() {
        for input in ["a\\linebreak[2] b\n", "a\\linebreak*[2] {word}b\n"] {
            let doc = convert(input, "latex").unwrap();
            assert_eq!(
                doc.blocks,
                vec![Block::Para(vec![Inline::Str("ab".into())])]
            );
        }
    }

    #[test]
    fn a_measurement_range_keeps_both_units_and_their_powers() {
        let doc = convert(
            r"\SI{2}[\$]{\euro} \SIrange{1}{3}{\milli\metre\tothe{4}}",
            "latex",
        )
        .unwrap();
        let text = |value: &str| Inline::Str(value.into());
        let power = || Inline::Superscript(vec![text("4")]);
        assert_eq!(
            doc.blocks,
            vec![Block::Para(vec![
                text("$\u{a0}2\u{a0}€"),
                Inline::Space,
                text("1\u{a0}mm"),
                power(),
                text("–3\u{a0}mm"),
                power(),
            ])]
        );
    }

    #[test]
    fn hyphenation_commands_preserve_text_and_insert_break_points() {
        let doc = convert(
            r"a\hyp{}b\fshyp{}c\dothyp{}d \textnhtt{x---y} \nohyphens{\emph{z}}",
            "latex",
        )
        .unwrap();
        assert_eq!(
            doc.blocks,
            vec![Block::Para(vec![
                Inline::Str("a-b/\u{ad}c.\u{ad}d".into()),
                Inline::Space,
                Inline::code(Attr::default(), "x—y".into()),
                Inline::Space,
                Inline::Emph(vec![Inline::Str("z".into())]),
            ])]
        );
    }

    #[test]
    fn an_expanded_conditional_reports_an_error_at_the_macro_call() {
        let input = concat!(
            "\\def\\branch{\\fi\\global\\advance\\count by1}\n",
            "\\def\\test{\\ifdim\\wd0>0pt\\let\\choice\\branch\\fi}\n",
            "\\test\n",
        );
        let error = convert(input, "latex").unwrap_err();
        assert_eq!(
            error.to_string(),
            "Error at (line 3, column 1):\nunexpected \\advance\n\\test\n^"
        );
    }

    #[test]
    fn a_block_in_a_control_group_keeps_the_environment_definition_in_scope() {
        let input = concat!(
            "\\begin{document}\n",
            "\\begingroup\n",
            "\\renewenvironment{document}{}{}\n",
            "\\par\n",
            "\\endgroup\n",
            "\\end{document}\n",
        );
        let error = convert(input, "latex").unwrap_err();
        assert_eq!(error.exit_code(), 64);
        assert!(error.to_string().contains("expecting \\end{document}"));
    }

    /// Runs `test` on a thread with a 2 MB stack, as a library user has.
    fn on_small_stack(test: impl FnOnce() + Send + 'static) {
        std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(test)
            .expect("thread")
            .join()
            .expect("no stack overflow");
    }

    /// Each kind of nesting, as an opening and a closing text.
    const NESTINGS: &[(&str, &str)] = &[
        ("{", "}"),
        ("\\emph{", "}"),
        ("\\texttt{", "}"),
        ("\\footnote{", "}"),
        ("{\\bf ", "}"),
        ("``", "''"),
        ("\\begin{quote}", "\\end{quote}"),
        ("\\begin{itemize}\\item ", "\\end{itemize}"),
        ("\\begin{unknown}", "\\end{unknown}"),
        ("\\begin{figure}", "\\end{figure}"),
        ("\\begin{tabular}{l}", "\\end{tabular}"),
        ("\\section{", "}"),
        ("\\href{u}{", "}"),
        ("\\cite[", "]{k}"),
        ("\\mbox{", "}"),
        ("\\emph{{", "}}"),
        ("{\\begin{quote}", "\\end{quote}}"),
        ("{a\n\n", "}"),
        ("\\cites{k}[", "]{k}"),
        ("\\texttt{{", "}}"),
        ("\\iftrue ", "\\fi"),
        ("\\enquote{", "}"),
        ("\\documentclass{}", ""),
    ];

    fn nested(open: &str, close: &str, levels: usize) -> String {
        format!("{}x{}", open.repeat(levels), close.repeat(levels))
    }

    #[test]
    fn deep_nesting_gives_a_result_or_the_depth_error() {
        on_small_stack(|| {
            for &(open, close) in NESTINGS {
                for levels in [10_000, 100_000] {
                    let input = nested(open, close, levels);
                    match convert(&input, "latex") {
                        Ok(_) => {}
                        Err(Error::Parse(message)) => {
                            assert_eq!(message, "the document is nested too deeply", "{open}");
                        }
                        // A conditional branch is an expansion, as in Pandoc.
                        Err(Error::MacroLoop(name)) if open == "\\iftrue " => {
                            assert_eq!(name, "iftrue");
                        }
                        Err(other) => panic!("{open}: {other}"),
                    }
                }
            }
        });
    }

    /// One nesting of `NESTINGS` at one depth, for a memory measurement:
    /// `LTXR_NESTING` is the index, `LTXR_LEVELS` the depth.
    #[test]
    #[ignore = "memory measurement; run it by hand with LTXR_NESTING and LTXR_LEVELS set"]
    fn one_nesting_for_a_memory_measurement() {
        let index: usize = std::env::var("LTXR_NESTING")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let levels: usize = std::env::var("LTXR_LEVELS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1_000);
        on_small_stack(move || {
            let (open, close) = NESTINGS[index.min(NESTINGS.len() - 1)];
            let input = nested(open, close, levels);
            assert!(matches!(
                convert(&input, "latex"),
                Ok(_) | Err(Error::Parse(_))
            ));
        });
    }

    #[test]
    fn the_default_depth_limit_is_safe_for_each_nesting() {
        on_small_stack(|| {
            let limit = Context::pure().limits.max_nesting_depth;
            for &(open, close) in NESTINGS {
                let input = nested(open, close, limit);
                assert!(
                    matches!(
                        convert(&input, "latex"),
                        Ok(_) | Err(Error::Parse(_) | Error::MacroLoop(_))
                    ),
                    "{open}"
                );
            }
        });
    }

    #[test]
    fn round_two_constructs_use_the_default_stack_limit() {
        on_small_stack(|| {
            let limit = Context::pure().limits.max_nesting_depth;
            for format in ["latex", "latex+raw_tex-latex_macros-smart"] {
                for (open, close) in [
                    ("\\begingroup ", "\\endgroup "),
                    ("\\scshape ", ""),
                    ("\\MakeUppercase{", "}"),
                    ("\\begin{proof}", "\\end{proof}"),
                    ("\\begin{alltt}", "\\end{alltt}"),
                ] {
                    for levels in [limit, limit + 1] {
                        let result = convert(&nested(open, close, levels), format);
                        assert!(
                            result.is_ok()
                                || matches!(result, Err(Error::Parse(message))
                                    if message == "the document is nested too deeply"),
                            "{open} in {format} at depth {levels}",
                        );
                    }
                }
            }
        });
    }

    #[test]
    fn table_limit_applies_before_padding_rows() {
        let mut context = Context::pure();
        context.limits.max_table_cells = 3;
        let result = read(
            &Sources::from_text("\\begin{tabular}{ll}a\\\\ b\\\\\\end{tabular}"),
            &options("latex+raw_tex"),
            &mut context,
        );
        assert!(matches!(result, Err(Error::Parse(message))
            if message == "the table has too many cells"));
    }

    #[test]
    fn expanded_math_and_listing_arguments_keep_their_content() {
        let result = convert(
            r"\newcommand{\x}{q}\ensuremath{  \x+1  } \lstinline[language=C]{a  b}",
            "latex+raw_tex",
        )
        .expect("LaTeX document");
        assert_eq!(
            result.blocks,
            vec![Block::Para(vec![
                Inline::Math(weavon_ast::MathType::InlineMath, "q+1".into()),
                Inline::Space,
                Inline::code(
                    Attr::new("", vec!["objectivec".into()], vec![]),
                    "a  b".into()
                ),
            ])],
        );
    }

    /// Found by the fuzzer: the row loop did not move past a stray `}`
    /// and used memory without a bound.
    #[test]
    fn a_stray_brace_in_a_table_ends() {
        for input in [
            "\\begin{tabular}{l}a}b\\end{tabular}",
            "\\begin{tabular}{ll}a & }b\\\\ c\\end{tabular}",
            "\\begin{tabular}{lc}a & \\multicof}\\caption{c}\\end{figure}",
        ] {
            assert!(
                matches!(convert(input, "latex"), Ok(_) | Err(Error::Parse(_))),
                "{input}"
            );
        }
    }

    /// <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> stops with a parse error when a command that needs an
    /// argument group, or a definition that needs a name, has another token.
    #[test]
    fn a_missing_argument_group_is_the_parse_error_of_pandoc() {
        for (input, line, column, shown) in [
            ("a \\section| b", "a \\section| b", 11, "|"),
            ("a \\section\\foo b", "a \\section\\foo b", 11, "\\foo "),
            ("a \\section x", "a \\section x", 12, "x"),
            ("\\section[a]*|", "\\section[a]*|", 12, "*"),
            ("\\cite[p][q]| b", "\\cite[p][q]| b", 12, "|"),
            ("\\emph{\\section|}", "\\emph{\\section|}", 15, "|"),
            ("\\footnote{\\label|}", "\\footnote{\\label|}", 17, "|"),
            (
                "\\newcommand{\\x y}{z}\\x",
                "\\newcommand{\\x y}{z}\\x",
                16,
                "y",
            ),
            ("\\newcommand~{y}", "\\newcommand~{y}", 12, "~"),
            ("\\def-{x}", "\\def-{x}", 5, "-"),
            ("a \\input@path b", "a \\input@path b", 9, "@"),
        ] {
            let caret = " ".repeat(column - 1);
            let expected = format!(
                "Error at (line 1, column {column}):\nunexpected {shown}\n{line}\n{caret}^"
            );
            match convert(input, "latex") {
                Err(Error::Parse(message)) => assert_eq!(message, expected, "{input}"),
                other => panic!("{input}: {other:?}"),
            }
        }
    }

    #[test]
    fn an_argument_that_pandoc_accepts_is_no_error() {
        for input in [
            "a \\emph| b",
            "\\href{u}|",
            "\\section\n{x}",
            "\\newcommand{ \\x }{y}\\x",
            "\\newcommand*{\\x}{y}\\x",
            "\\def\\x#1|{y}",
            "\\begin{itemize}\\item \\label|\\end{itemize}",
            "\\begin{tabular}{l}\\ref|\\end{tabular}",
            "\\iffalse \\label| \\fi",
            "\\documentclass{article}\\label|\\begin{document}x\\end{document}",
        ] {
            assert!(
                matches!(convert(input, "latex"), Ok(_) | Err(Error::Parse(_))),
                "{input}"
            );
        }
    }

    #[test]
    fn a_parse_error_names_the_input_file() {
        let sources = Sources(vec![weavon_core::Source {
            name: "p.tex".into(),
            text: "\\label|".into(),
        }]);
        let mut context = Context::pure();
        let error = read(&sources, &options("latex"), &mut context).expect_err("error");
        assert_eq!(
            error,
            Error::Parse(
                "Error at \"p.tex\" (line 1, column 7):\nunexpected |\n\\label|\n      ^".into()
            )
        );
    }

    /// Found by the fuzzer: a parameter count of 7,846,271,350,796,597,476
    /// made the argument loop allocate without a bound. Pandoc reads a
    /// macro without all of its arguments as an unknown command.
    #[test]
    fn a_macro_without_its_arguments_is_an_unknown_command() {
        let para = |inlines: Vec<Inline>| vec![Block::Para(inlines)];
        let str = |text: &str| Inline::Str(text.into());
        let span = |text: &str| Inline::span(Attr::default(), vec![Inline::Str(text.into())]);
        let groups: String = "abcdefghijkl".chars().map(|c| format!("{{{c}}}")).collect();
        for (input, blocks) in [
            (
                format!("\\newcommand{{\\x}}[10]{{y}}\\x{groups}"),
                para(vec![str("y"), span("k"), span("l")]),
            ),
            (
                format!("\\newcommand{{\\x}}[12]{{y}}\\x{groups}"),
                para(vec![str("y")]),
            ),
            (
                "\\newcommand{\\x}[99999999999999999999]{#1}\\x{a}b".to_owned(),
                para(vec![str("b")]),
            ),
            (
                "\\newcommand{\\x}[1]{y}{\\x} b".to_owned(),
                para(vec![str("b")]),
            ),
            ("\\newcommand{\\x}[1]{y}\\x".to_owned(), vec![]),
            (
                "\\newcommand{\\x}[1]{y}\\x\n\nb".to_owned(),
                para(vec![str("y")]),
            ),
            (
                "\\newcommand{\\x}[10]{y}\\x {a} {b} c".to_owned(),
                para(vec![span("b"), Inline::Space, str("c")]),
            ),
        ] {
            assert_eq!(
                convert(&input, "latex").expect(&input).blocks,
                blocks,
                "{input}"
            );
        }
    }

    /// A declaration in a table cell ends at the end of the cell, as in
    /// <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->. Before, it read the rest of the document into the cell.
    #[test]
    fn a_declaration_ends_at_the_end_of_a_cell() {
        let tree = convert(
            "\\begin{tabular}{ll}\\itshape a & b\\\\ c & d\\end{tabular} after",
            "latex",
        )
        .expect("tree");
        let Block::Table(table) = &tree.blocks[0] else {
            panic!("{:?}", tree.blocks);
        };
        let rows = &table.bodies[0].body;
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows[0].cells[0].content,
            vec![Block::Plain(vec![Inline::Emph(vec![Inline::Str(
                "a".into()
            )])])]
        );
        assert_eq!(
            tree.blocks[1],
            Block::Para(vec![Inline::Str("after".into())])
        );
    }

    fn para(text: &str) -> Vec<Block> {
        vec![Block::Para(vec![Inline::Str(text.into())])]
    }

    /// Oracle results: a local definition ends with its TeX group (a brace
    /// group, a command argument, an environment); a global one stays.
    #[test]
    fn a_definition_in_a_group_ends_with_the_group() {
        let test = "\\iffoo a\\else b\\fi";
        for (input, expected) in [
            (format!("\\newif\\iffoo{{\\footrue}}{test}"), para("b")),
            (format!("\\newif\\iffoo\\emph{{\\footrue}}{test}"), {
                vec![Block::Para(vec![
                    Inline::Emph(vec![]),
                    Inline::Str("b".into()),
                ])]
            }),
            (
                format!("\\newif\\iffoo{{\\global\\footrue}}{test}"),
                para("a"),
            ),
            (
                format!("\\newif\\iffoo\\footrue{{\\foofalse}}{test}"),
                para("a"),
            ),
            ("{\\gdef\\x{a}}\\x".into(), para("a")),
            ("{\\def\\x{a}}\\x".into(), vec![]),
            ("\\def\\x{b}{\\def\\x{a}}\\x".into(), para("b")),
        ] {
            assert_eq!(
                convert(&input, "latex").expect("tree").blocks,
                expected,
                "{input}"
            );
        }
    }

    /// Oracle results (matrices `errors/eofarg-*` and `errors/argap-*`): a
    /// missing argument is the parse error of Pandoc, by the kind of the
    /// command.
    #[test]
    fn a_missing_argument_is_the_parse_error_of_pandoc() {
        for (input, message) in [
            (
                "a \\emph\n\n",
                "Error at (line 3, column 2):\nunexpected end of input\n\n ^",
            ),
            (
                "a \\section\n",
                "Error at (line 2, column 2):\nunexpected ()\n\n ^",
            ),
            (
                "a \\footnote\n\n\nx\n",
                "Error at (line 3, column 1):\nunexpected ()\n\n^",
            ),
            (
                "a \\label\n{a}\n",
                "Error at (line 1, column 9):\nunexpected \n\na \\label\n        ^",
            ),
            (
                "a \\url%c\n{a}\n",
                "Error at (line 1, column 7):\nunexpected %c\na \\url%c\n      ^",
            ),
        ] {
            let error = convert(input, "latex").expect_err(input);
            assert_eq!(error, Error::Parse(message.into()), "{input:?}");
        }
        let tree = convert("a \\emph\n\n{b}\n", "latex").expect("tree");
        assert_eq!(
            tree.blocks,
            vec![Block::Para(vec![
                Inline::Str("a".into()),
                Inline::Space,
                Inline::Emph(vec![Inline::Str("b".into())])
            ])]
        );
    }

    /// Oracle results (matrix `errors/optcomment-*`): a comment between an
    /// option and its argument is skipped with its line end; a second line
    /// end there is the parse error of Pandoc.
    #[test]
    fn a_comment_after_an_option_is_skipped() {
        let image = |path: &str| {
            vec![Block::Para(vec![Inline::image(
                Attr {
                    attributes: vec![("width".into(), "1cm".into())],
                    ..Attr::default()
                },
                vec![Inline::Str("image".into())],
                Target::new(path, ""),
            )])]
        };
        for input in [
            "\\includegraphics[width=1cm]%c\n  {a.png}\n",
            "\\includegraphics[width=1cm] %c\n{a.png}\n",
            "\\includegraphics[width=1cm]\n{a.png}\n",
        ] {
            let tree = convert(input, "latex").expect(input);
            assert_eq!(tree.blocks, image("a.png"), "{input:?}");
        }
        let error = convert("\\includegraphics[width=1cm]\n%c\n{a.png}\n", "latex")
            .expect_err("second line end");
        assert_eq!(
            error,
            Error::Parse("Error at (line 2, column 3):\nunexpected \n\n%c\n  ^".into())
        );
        let tree = convert("\\section%c\n[s]{t}\n", "latex").expect("section");
        assert!(
            matches!(&tree.blocks[..], [Block::Header(b)] if b.0 == 1 && b.2 == [Inline::Str("t".into())]),
            "{:?}",
            tree.blocks
        );
    }

    /// Oracle results (matrix `errors/secref-*`): `\ref` to the label of a
    /// numbered section gives its number, also before the section.
    #[test]
    fn a_reference_to_a_section_gives_its_number() {
        let tree = convert(
            "\\ref{c} \\ref{a}\n\n\\section{A}\\label{a}\\section*{U}\\label{u}\\section{B}\\subsection{C}\\label{c}\\ref{u}",
            "latex",
        )
        .expect("tree");
        let mut blocks = tree.blocks;
        let mut texts = Vec::new();
        weavon_ast::walk::walk_inlines_mut(&mut blocks, |inline| {
            if let Inline::Link(b) = inline {
                let (_, text, _) = &**b;
                texts.push(text.clone());
            }
        });
        let str = |text: &str| vec![Inline::Str(text.into())];
        assert_eq!(texts, [str("2.1"), str("1"), str("[u]")]);
    }

    /// Oracle results (matrix `errors/accentgroup-*` and corpus probes).
    #[test]
    fn an_accent_on_markup_and_the_copyright_sign() {
        for (input, inlines) in [
            (
                "\\'{\\emph{e}}",
                vec![Inline::Emph(vec![Inline::Str("e".into())])],
            ),
            ("\\'{\\relax e}", vec![Inline::Str("\u{e9}".into())]),
            ("\\'{e~}", vec![Inline::Str("\u{e9}\u{a0}".into())]),
            ("\\copyright~x", vec![Inline::Str("\u{a9}\u{a0}x".into())]),
            (
                "\\NeedsTeXFormat{LaTeX2e}[1995/12/01]",
                vec![Inline::Str("[1995/12/01]".into())],
            ),
        ] {
            let tree = convert(input, "latex").expect("tree");
            assert_eq!(tree.blocks, vec![Block::Para(inlines)], "{input:?}");
        }
    }

    /// Oracle results (matrix `errors/emptylist-*`): a list without items
    /// is a list only when nothing but what the list reads itself stands
    /// before its end; else it is a `Div` with the class of the list.
    #[test]
    fn a_list_without_items_is_a_list_only_with_a_bare_body() {
        for (input, list) in [
            ("\\begin{itemize}\\end{itemize}", true),
            ("\\begin{itemize}\n\\end{itemize}", false),
            ("\\begin{itemize}[a]\\end{itemize}", false),
            ("\\begin{description}\\end{description}", true),
            ("\\begin{description} \\end{description}", false),
            ("\\begin{enumerate}[a]\n\n\\end{enumerate}", true),
            (
                "\\begin{enumerate}\n\\setcounter{enumi}{3}\\end{enumerate}",
                true,
            ),
            (
                "\\begin{enumerate}\\setcounter{enumi}{3}\n\\end{enumerate}",
                false,
            ),
            (
                "\\begin{enumerate}\\setcounter{page}{3}\\end{enumerate}",
                false,
            ),
            ("\\begin{enumerate}{}\\end{enumerate}", false),
        ] {
            let tree = convert(input, "latex").expect("tree");
            assert_eq!(
                !matches!(tree.blocks.as_slice(), [Block::Div(..)]),
                list,
                "{input:?}: {:?}",
                tree.blocks
            );
        }
        let tree = convert(
            "\\begin{description}[a]\\item[b] x\\end{description}",
            "latex",
        )
        .expect("tree");
        assert_eq!(
            tree.blocks,
            vec![Block::div(
                Attr::new("", vec!["description".into()], vec![]),
                para("x")
            )]
        );
    }

    /// Oracle results: the first command of an `enumerate` sets its start.
    #[test]
    fn a_counter_at_the_start_of_a_list_sets_its_start_number() {
        for (counter, start) in [
            ("\\setcounter{enumi}{4}", Some(5)),
            ("\\setcounter {enumii} { -3 }", Some(-2)),
            (
                "\\setcounter{enumi}{99999999999999999999}",
                Some(7_766_279_631_452_241_920),
            ),
            ("\\setcounter{enumx}{4}", None),
            ("\\setcounter{enumi}{+4}", None),
            ("x\\setcounter{enumi}{4}", None),
        ] {
            let input = format!("\\begin{{enumerate}}{counter}\\item y\\end{{enumerate}}");
            let tree = convert(&input, "latex").expect("tree");
            let Block::OrderedList(bx) = &tree.blocks[0] else {
                panic!("{:?}", tree.blocks);
            };
            let (attributes, _) = &**bx;
            assert_eq!(attributes.start, start.unwrap_or(1), "{counter}");
        }
    }

    /// Oracle results: `\texttt` keeps dashes and quotation marks as text,
    /// and gives code inside containers.
    #[test]
    fn code_text_keeps_its_punctuation_and_reaches_into_containers() {
        let code = |text: &str| Inline::code(Attr::default(), text.into());
        let tree = convert("\\texttt{a--b ``q'' \\enquote{c}}", "latex").expect("tree");
        assert_eq!(
            tree.blocks,
            vec![Block::Para(vec![code("a--b ``q'' \u{201c}c\u{201d}")])]
        );
        let tree = convert("\\texttt{\\textsc{x}}", "latex").expect("tree");
        assert_eq!(
            tree.blocks,
            vec![Block::Para(vec![Inline::SmallCaps(vec![code("x")])])]
        );
    }

    /// Oracle results: spaces and one line end can come before an option.
    #[test]
    fn an_option_after_spaces_is_an_option() {
        for input in [
            "\\footnote [0]{x}",
            "\\footnote\n[0]{x}",
            "\\footnote  [0] [1]{x}",
            "\\footnote[0]\n[1][2]{x}",
        ] {
            let tree = convert(input, "latex").expect("tree");
            assert_eq!(
                tree.blocks,
                vec![Block::Para(vec![Inline::Note(para("x"))])],
                "{input:?}"
            );
        }
    }

    #[test]
    fn a_recursive_macro_stops_with_the_loop_error() {
        for input in [
            "\\newcommand{\\a}{\\a}\\a",
            "\\def\\b{x\\b}\\b",
            "\\def\\c{\\c\\c}\\c",
            "\\newenvironment{e}{\\begin{e}}{}\\begin{e}x\\end{e}",
        ] {
            let error = convert(input, "latex").expect_err(input);
            assert_eq!(error.exit_code(), 91, "{input}");
        }
    }

    #[test]
    fn macro_redefinition_positions_include_escaped_newlines_outside_title() {
        use weavon_core::{LogMessage, Source, SourcePos};

        let input = "\\NewDocumentCommand{\\foo}{}{x}\na\\\nb\n\n\
                     \\title{\\NewDocumentCommand{\\foo}{}{y}}\n\n\
                     c\\\nd\n\n\\NewDocumentCommand{\\foo}{}{z}\n";
        let sources = Sources(vec![Source {
            name: "t3.tex".into(),
            text: input.into(),
        }]);
        let mut context = Context::pure();
        read(&sources, &options("latex"), &mut context).expect("document");
        assert_eq!(
            context.log(),
            &[
                LogMessage::MacroAlreadyDefined("\\foo".into(), SourcePos::new("t3.tex", 5, 8)),
                LogMessage::MacroAlreadyDefined("\\foo".into(), SourcePos::new("t3.tex", 10, 1)),
            ]
        );
    }

    #[test]
    fn expl_syntax_document_commands_use_their_signatures() {
        let input = concat!(
            r"\ExplSyntaxOn",
            "\n",
            r"\NewDocumentCommand\greet_user:n{s O{#3} m}{\IfBooleanTF{#1}{Yes}{No}: #2/#3}",
            "\n",
            r"\greet_user:n*{first}",
            "\n\n",
            r"\greet_user:n[second]{third}",
            "\n",
            r"\ExplSyntaxOff",
        );
        let tree = convert(input, "latex").expect("document");
        let paragraph = |status: &str, body: &str| {
            Block::Para(vec![
                Inline::Str(status.into()),
                Inline::Space,
                Inline::Str(body.into()),
            ])
        };
        assert_eq!(
            tree.blocks,
            vec![
                paragraph("Yes:", "first/first"),
                paragraph("No:", "second/third")
            ]
        );
    }

    #[test]
    fn a_rule_splits_a_paragraph() {
        let input = r"\begin{center}A\rule[1pt]{1em}{2pt}B\end{center}";
        for format in ["latex", "latex+raw_tex"] {
            let tree = convert(input, format).expect("document");
            assert!(matches!(tree.blocks.as_slice(), [Block::Div(b)]
                if matches!(b.1.as_slice(), [first, Block::HorizontalRule, last]
                    if *first == para("A")[0] && *last == para("B")[0])));
        }
        for malformed in [r"A\rule{x}", r"A\rule{x}{unfinished"] {
            assert!(convert(malformed, "latex").is_err());
        }
    }

    #[test]
    fn obeylines_converts_breaks_inside_emphasis() {
        let tree = convert(
            "\\begin{obeylines}\n\\emph{u\nv}\n\\end{obeylines}",
            "latex",
        )
        .expect("document");
        assert_eq!(
            tree.blocks,
            vec![Block::Para(vec![Inline::Emph(vec![
                Inline::Str("u".into()),
                Inline::LineBreak,
                Inline::Str("v".into()),
            ])])]
        );
    }

    #[test]
    fn code_is_verbatim_with_literate_haskell() {
        let input = "\\begin{code}\nx  = y % #\n\\end{code}";
        for format in ["latex+literate_haskell", "latex+raw_tex+literate_haskell"] {
            let tree = convert(input, format).expect("document");
            assert!(matches!(tree.blocks.as_slice(), [Block::CodeBlock(b)]
                if b.0.classes == ["haskell", "literate"] && b.1 == "x  = y % #"));
        }
        let plain = convert(input, "latex").expect("document");
        assert!(matches!(plain.blocks.as_slice(), [Block::Div(_)]));
        let raw = convert(input, "latex+raw_tex").expect("document");
        assert!(matches!(raw.blocks.as_slice(), [Block::RawBlock(_)]));
    }

    #[test]
    fn document_verbatim_arguments_keep_special_characters() {
        let tree =
            convert(r"\NewDocumentCommand\show{v}{[#1]}\show|a_b% c|.", "latex").expect("document");
        assert_eq!(tree.blocks, para("[a_b% c]."));
    }

    #[test]
    fn a_recursive_document_command_preserves_the_macro_limit() {
        let input = r"\NewDocumentCommand\loop{m}{\loop{#1}}\loop{x}";
        assert!(matches!(convert(input, "latex"), Err(Error::MacroLoop(_))));
    }

    #[test]
    fn a_large_document_argument_counts_toward_the_expansion_limit() {
        let mut input = String::new();
        for level in 0..14 {
            let name = letter_name(level);
            let body = if level == 0 {
                "#1#1".to_owned()
            } else {
                format!(r"\{}{{#1#1}}", letter_name(level - 1))
            };
            input.push_str(&format!(r"\NewDocumentCommand\{name}{{m}}{{{body}}}"));
        }
        input.push_str(&format!(r"\{}{{{}}}", letter_name(13), "x".repeat(8192)));
        assert!(matches!(convert(&input, "latex"), Err(Error::MacroLoop(_))));
    }

    #[test]
    fn a_macro_that_doubles_stops_at_the_token_budget() {
        let mut input = String::from("\\def\\a{xx}");
        for level in 1..30 {
            let (inner, outer) = (letter_name(level - 1), letter_name(level));
            input.push_str(&format!("\\def\\{outer}{{\\{inner}\\{inner}}}"));
        }
        input.push_str(&format!("\\{}", letter_name(29)));
        assert!(matches!(convert(&input, "latex"), Err(Error::MacroLoop(_))));
    }

    /// A low `max_macro_expansions` stops a `\def` that doubles and a
    /// recursive `\newcommand` that the default limit reads. Native mode
    /// adds a diagnostic; compat mode keeps only the error of Pandoc.
    #[test]
    fn a_low_macro_expansion_limit_stops_recursive_definitions() {
        use weavon_core::CompatMode;
        let mut doubling = String::from("\\def\\aa{xx}");
        for level in 1..13 {
            let (inner, outer) = (letter_name(level - 1), letter_name(level));
            doubling.push_str(&format!("\\def\\{outer}{{\\{inner}\\{inner}}}"));
        }
        doubling.push_str(&format!("\\{}", letter_name(12)));
        let counting = format!(
            "\\newcommand{{\\x}}[1]{{#1#1#1#1}}{}",
            "\\x{\\x{\\x{\\x{\\x{y}}}}}"
        );
        let read_with = |input: &str, limit: Option<usize>, mode: CompatMode| {
            let mut context = Context::pure().with_compat(mode);
            if let Some(limit) = limit {
                context.limits.max_macro_expansions = limit;
            }
            let result = read(&Sources::from_text(input), &options("latex"), &mut context);
            let codes: Vec<String> = context
                .diagnostics()
                .iter()
                .map(|diagnostic| diagnostic.code.clone())
                .collect();
            (result, codes)
        };
        for input in [&doubling, &counting] {
            let (result, codes) = read_with(input, None, CompatMode::Native);
            assert!(result.is_ok(), "{result:?}");
            assert!(codes.is_empty());
            let (result, codes) = read_with(input, Some(0), CompatMode::Native);
            assert!(matches!(result, Err(Error::MacroLoop(_))), "{result:?}");
            assert_eq!(codes, ["E_LATEX_MACRO_LIMIT"]);
            let (result, codes) = read_with(input, Some(0), CompatMode::Pandoc3_14);
            assert!(matches!(result, Err(Error::MacroLoop(_))), "{result:?}");
            assert!(codes.is_empty());
        }
        // An endless macro stops at the depth limit, without the diagnostic.
        let (result, codes) = read_with("\\def\\z{\\z}\\z", None, CompatMode::Native);
        assert!(matches!(result, Err(Error::MacroLoop(_))), "{result:?}");
        assert!(codes.is_empty());
    }

    fn letter_name(level: usize) -> String {
        let letter = |n: usize| char::from(b'a' + u8::try_from(n % 26).unwrap_or(0));
        format!("{}{}", letter(level / 26), letter(level))
    }

    #[test]
    fn without_latex_macros_a_definition_is_not_expanded() {
        let tree = convert("\\newcommand{\\x}{y}\\x", "latex-latex_macros").expect("tree");
        assert!(!format!("{:?}", tree.blocks).contains("\"y\""));
    }

    /// The parser steps for each construct repeated: four times the input
    /// takes at most five times the steps.
    #[test]
    fn repeated_constructs_take_linear_steps() {
        for unit in LINEAR_UNITS {
            let steps = |n: usize| {
                let mut context = Context::pure();
                let input = wrap_unit(unit, n);
                let mut parser =
                    new_parser(&input, options("latex+raw_tex").extensions, &mut context)
                        .expect("parser");
                let _ = Cold(&mut parser).document();
                Cold(&mut parser).steps()
            };
            let (small, large) = (steps(1_000).max(1), steps(4_000));
            assert!(large <= small * 5, "{unit:?}: {small} steps, then {large}");
        }
    }

    const LINEAR_UNITS: &[&str] = &[
        "\\emph{x} ",
        "{a}",
        "\\item x\n",
        "a & b \\\\\n",
        "\\verb|x| ",
        "\\verb|x ",
        "$x$ ",
        "\\begin{quote}x\\end{quote}\n",
        "\\begin{zz",
        "\\section{x}\n",
        "\\label{x} ",
        "`` x ",
        "\\cite[p]{k} ",
        "\\newcommand{\\x}{y}\\x ",
        "\\foo{a}[b] ",
        "\\begin{verbatim}",
        "x\n\n",
        "{\\begin{quote}x\\end{quote}} y ",
        "{a\n\n",
        "{x ",
        "\\emph{{x}} ",
        "\\cites{a}[p]{b} ",
        "\\cites[",
        "\\cites{a}[",
        "\\mbox{x y} ",
        "\\iffalse ",
        "\\iftrue a\\fi ",
        "\\iffalse a\\else b\\fi ",
        "\\newif\\iffoo \\footrue\\iffoo y\\fi ",
        "\\enquote{x} ",
        "\\char65 ",
        "\\begin{itemize}\\item x}\\end{itemize}\n",
        "\\begin{tabular}{l}a & b\\end{tabular}\n",
        "\\begin{tabular}{l}a \\end{x} b\\\\\\end{tabular}\n",
        "\\begin{zz} & x \\\\\n",
        "\\documentclass{a}",
        "MISSING ARGUMENTS",
        "LETTER ARGUMENTS",
        "VERB DELIMITERS",
        "IF WITHOUT FI",
        "SCOPED FLAGS",
        "\\texttt{a--b} ",
        "\\footnote [x] [y]{z} ",
        "\\begin{enumerate}\\setcounter{enumi}{3}\\item x\\end{enumerate}\n",
        "\\begin{itemize}\n\\end{itemize}\n",
        "{{x}} ",
        "{\\def\\x{a}}\\x ",
        "\\'{\\emph{e}} ",
        "a\\newline b ",
        "\\section{x",
        "\\foo[unclosed ",
        "\\mintinline{c}|unclosed ",
        "\\MakeUppercase{\\MakeLowercase{Two words}} ",
        "\\begin{alltt}a b\\end{alltt}",
        "MISSING DELIMITER",
    ];

    fn wrap_unit(unit: &str, n: usize) -> String {
        match unit {
            "\\item x\n" => format!("\\begin{{itemize}}{}\\end{{itemize}}", unit.repeat(n)),
            "a & b \\\\\n" | "\\begin{zz} & x \\\\\n" => {
                format!("\\begin{{tabular}}{{ll}}{}\\end{{tabular}}", unit.repeat(n))
            }
            "MISSING ARGUMENTS" => format!("\\newcommand{{\\x}}[100000]{{a}}{}", "\\x ".repeat(n)),
            "MISSING DELIMITER" => format!("\\def\\x#1:::::!{{#1}}{}", "\\x :::::".repeat(n)),
            "LETTER ARGUMENTS" => format!("\\newcommand{{\\x}}[{n}]{{#1}}\\x {}", "a".repeat(n)),
            "VERB DELIMITERS" => (0..n)
                .filter_map(|i| char::from_u32(0xe000 + u32::try_from(i).unwrap_or(0)))
                .map(|delimiter| format!("\\verb{delimiter}x "))
                .collect(),
            "IF WITHOUT FI" => format!("\\def\\a{{{}}}\\a", "\\iftrue ".repeat(n)),
            "SCOPED FLAGS" => format!("\\newif\\iffoo{}", "{\\footrue}".repeat(n)),
            _ => unit.repeat(n),
        }
    }

    /// Nested whole groups in an argument: four times the depth takes at
    /// most five times the steps (the group ends are found once).
    #[test]
    fn nested_whole_groups_take_linear_steps() {
        std::thread::Builder::new()
            .stack_size(512 * 1024 * 1024)
            .spawn(|| {
                let steps = |n: usize| {
                    let mut context = Context::pure();
                    context.limits.max_nesting_depth = 100_000;
                    let input = format!("\\emph{{{}x{}}}", "{".repeat(n), "}".repeat(n));
                    let mut parser = new_parser(&input, options("latex").extensions, &mut context)
                        .expect("parser");
                    let _ = Cold(&mut parser).document();
                    Cold(&mut parser).steps()
                };
                let (small, large) = (steps(500).max(1), steps(2_000));
                assert!(large <= small * 5, "{small} steps, then {large}");
            })
            .expect("thread")
            .join()
            .expect("no stack overflow");
    }

    /// A paragraph of links whose macro opens a group that an inner macro
    /// closes: each link gives its text, and four times the links takes at
    /// most five times the steps.
    #[test]
    fn links_with_macro_closed_groups_take_linear_steps() {
        const MACROS: &str = "\\providecommand\\href[0]{\\begingroup \\hrefa}\\providecommand\\hrefa[1]{\\hrefb}\\providecommand\\hrefb[1]{\\endgroup#1}\n";
        for native in [false, true] {
            let steps = |n: usize| {
                let links: Vec<String> = (0..n)
                    .map(|i| format!("a \\href{{u{i}}}{{t{i}}} b"))
                    .collect();
                let input = format!("{MACROS}{}\n", links.join(" "));
                let mut context = Context::pure();
                let mut parser =
                    new_parser(&input, options("latex").extensions, &mut context).expect("parser");
                parser.native_features = native;
                let blocks = Cold(&mut parser).document().expect("document");
                let mut text = Vec::new();
                for i in 0..n {
                    if i > 0 {
                        text.push(Inline::Space);
                    }
                    text.extend([
                        Inline::Str("a".into()),
                        Inline::Space,
                        Inline::Str(format!("t{i}").into()),
                        Inline::Space,
                        Inline::Str("b".into()),
                    ]);
                }
                assert_eq!(blocks, vec![Block::Para(text)], "native={native} n={n}");
                Cold(&mut parser).steps()
            };
            let (small, large) = (steps(1_000).max(1), steps(4_000));
            assert!(
                large <= small * 5,
                "native={native}: {small} steps, then {large}"
            );
        }
    }

    /// Rule 15: each cache and index gives the result of its plain scan,
    /// on documents made of the constructs that use them.
    #[test]
    fn each_cache_gives_the_result_of_the_plain_scan() {
        const PARTS: &[&str] = &[
            "\\newcommand{\\x}[3]{<#1#2#3>}",
            "\\x ",
            "\\x{a}",
            "{b c}",
            "}",
            "{",
            "abc ",
            "\\emph{{{d}}}",
            "\\emph{ {e} }",
            "\\verb|v| ",
            "\\verb+w ",
            "\\verb!",
            "\n",
            "\n\n",
            "\\def\\a{\\iftrue p\\else q\\fi \\iftrue r}",
            "\\a ",
            "\\fi ",
            "\\iffalse s\\fi ",
            "\\begin{tabular}{l}t & u\\end{tabular}",
            "\\begin{tabular}{l}\\begin{tabular}{l}y\\end{tabular}\\\\\\end{tabular}",
            "\\documentclass{a}",
            "\\begin{document}",
            "\\end{document}",
            "\\newcommand{\\bg}{\\begingroup}",
            "\\newcommand{\\eg}{\\endgroup}",
            "\\bg ",
            "\\eg ",
            "\\begingroup ",
            "\\endgroup ",
        ];
        let mut state = 12_345u64;
        let mut next = |bound: usize| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            usize::try_from(state >> 33).unwrap_or(0) % bound
        };
        for _ in 0..3_000 {
            let length = 1 + next(12);
            let input: String = (0..length).map(|_| PARTS[next(PARTS.len())]).collect();
            let with_caches = format!("{:?}", convert(&input, "latex"));
            crate::parse::PLAIN_SCANS.with(|plain| plain.set(true));
            let plain = format!("{:?}", convert(&input, "latex"));
            crate::parse::PLAIN_SCANS.with(|plain| plain.set(false));
            assert_eq!(with_caches, plain, "{input:?}");
        }
    }

    #[test]
    fn repeated_endinput_includes_do_not_retain_ignored_tails_in_pool() {
        use weavon_core::PureHost;

        let tail = "Z".repeat(64 * 1024);
        let included = format!("ok \\endinput\n{tail}");
        let mut host = PureHost::default();
        host.files.insert("part.tex".into(), included.into_bytes());
        let mut context = Context::new(Box::new(host));
        let input = "\\input{part}\n".repeat(25);
        let mut parser =
            new_parser(&input, options("latex").extensions, &mut context).expect("parser");
        let blocks = Cold(&mut parser).document().expect("document");
        assert_eq!(blocks.len(), 1);
        // Only the active prefix ("ok ") of each include is retained in the pool,
        // never the 25 * 64 KiB ignored tails after \endinput.
        assert!(
            parser.pool_arena_len() < 1024,
            "pool retained ignored tail bytes: {}",
            parser.pool_arena_len()
        );
    }

    #[test]
    fn include_and_pool_byte_budget_returns_clean_error_without_panicking() {
        use weavon_core::PureHost;

        let mut host = PureHost::default();
        host.files.insert(
            "chunk.tex".into(),
            format!("ok \\endinput\n{}", "x".repeat(400)).into_bytes(),
        );
        let mut context = Context::new(Box::new(host));
        context.limits.max_input_size = 1000;
        let input = "\\input{chunk}\n\\input{chunk}\n\\input{chunk}\n";
        let err = read(&Sources::from_text(input), &options("latex"), &mut context)
            .expect_err("cumulative includes exceed max_input_size");
        assert!(
            matches!(err, Error::Parse(ref msg) if msg.contains("size limit")),
            "unexpected error: {err:?}"
        );

        // Exceeding the pool budget via synthetic tokens (active text) also fails cleanly.
        let mut host = PureHost::default();
        host.files
            .insert("active.tex".into(), "a".repeat(300).into_bytes());
        let mut context = Context::new(Box::new(host));
        context.limits.max_input_size = 500;
        let input = "\\input{active}\\input{active}";
        let err = read(&Sources::from_text(input), &options("latex"), &mut context)
            .expect_err("active pool bytes exceed max_input_size");
        assert!(
            matches!(err, Error::Parse(ref msg) if msg.contains("size limit")),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn make_lowercase_handles_mixed_script_greek_final_sigma() {
        let doc = convert(r"\MakeLowercase{AΣ}", "latex").expect("convert");
        assert_eq!(
            doc.blocks,
            vec![Block::Para(vec![Inline::Str("aς".into())])]
        );
    }

    #[test]
    fn vertical_tab_does_not_advance_line_in_error_position() {
        use weavon_core::{LogMessage, SourcePos};

        let mut context = Context::pure();
        context.hold_messages();
        read(
            &Sources::from_text("123456\n\x0B#"),
            &options("latex"),
            &mut context,
        )
        .expect("parse");
        let messages = context.release_messages();
        assert_eq!(
            messages,
            vec![LogMessage::ParsingUnescaped(
                "#".into(),
                SourcePos::new("", 2, 2),
            )]
        );
    }

    #[test]
    fn soul_st_and_ul_parse_as_strikeout_and_underline() {
        use weavon_core::CompatMode;

        let input = r"Keep \st{strike} and \ul{under} and \sout{also} please.";
        let expected = vec![Block::Para(vec![
            Inline::Str("Keep".into()),
            Inline::Space,
            Inline::Strikeout(vec![Inline::Str("strike".into())]),
            Inline::Space,
            Inline::Str("and".into()),
            Inline::Space,
            Inline::Underline(vec![Inline::Str("under".into())]),
            Inline::Space,
            Inline::Str("and".into()),
            Inline::Space,
            Inline::Strikeout(vec![Inline::Str("also".into())]),
            Inline::Space,
            Inline::Str("please.".into()),
        ])];
        for mode in [CompatMode::Native, CompatMode::Pandoc3_14] {
            for format in ["latex", "latex+raw_tex"] {
                let mut context = Context::pure().with_compat(mode);
                let doc = read(&Sources::from_text(input), &options(format), &mut context)
                    .expect("parse");
                assert_eq!(doc.blocks, expected, "mode={mode:?} format={format}");
            }
        }
        let spaces = convert(r"x\st{ a }y and x\ul{ b }y", "latex").expect("parse");
        assert_eq!(
            spaces.blocks,
            vec![Block::Para(vec![
                Inline::Str("x".into()),
                Inline::Space,
                Inline::Strikeout(vec![Inline::Str("a".into())]),
                Inline::Space,
                Inline::Str("y".into()),
                Inline::Space,
                Inline::Str("and".into()),
                Inline::Space,
                Inline::Str("x".into()),
                Inline::Underline(vec![Inline::Space, Inline::Str("b".into()), Inline::Space]),
                Inline::Str("y".into()),
            ])]
        );
    }

    #[test]
    fn bidi_commands_and_environments_preserve_text_and_direction() {
        let doc = convert_native(r"\RL{مرحبا} عالم \LR{hello} world", "latex").expect("parse");
        assert_eq!(
            doc.blocks,
            vec![Block::Para(vec![
                Inline::span(
                    Attr::new("", vec![], vec![("dir".into(), "rtl".into())]),
                    vec![Inline::Str("مرحبا".into())],
                ),
                Inline::Space,
                Inline::Str("عالم".into()),
                Inline::Space,
                Inline::span(
                    Attr::new("", vec![], vec![("dir".into(), "ltr".into())]),
                    vec![Inline::Str("hello".into())],
                ),
                Inline::Space,
                Inline::Str("world".into()),
            ])]
        );

        let envs = convert_native(
            "\\begin{RTL}\nمرحبا\n\\end{RTL}\n\n\\begin{LTR}\nhello\n\\end{LTR}\n",
            "latex",
        )
        .expect("parse");
        assert_eq!(
            envs.blocks,
            vec![
                Block::div(
                    Attr::new("", vec![], vec![("dir".into(), "rtl".into())]),
                    vec![Block::Para(vec![Inline::Str("مرحبا".into())])],
                ),
                Block::div(
                    Attr::new("", vec![], vec![("dir".into(), "ltr".into())]),
                    vec![Block::Para(vec![Inline::Str("hello".into())])],
                ),
            ]
        );
    }

    #[test]
    fn polyglossia_text_commands_and_foreignlanguage_preserve_content() {
        let cases = [
            (r"\textarabic{مرحبا}", "ar", "مرحبا"),
            (r"\texthebrew{שלום}", "he", "שלום"),
            (r"\textpersian{سلام}", "fa", "سلام"),
            (r"\textfarsi{فارسی}", "fa", "فارسی"),
            (r"\textgreek{Ελλάδα}", "el", "Ελλάδα"),
            (r"\textrussian{Привет}", "ru", "Привет"),
            (r"\texthindi{नमस्ते}", "hi", "नमस्ते"),
            (r"\textthai{สวัสดี}", "th", "สวัสดี"),
            (r"\textvietnamese{Xin}", "vi", "Xin"),
            (r"\textkorean{한국어}", "ko", "한국어"),
            (r"\textchinese{中文}", "zh", "中文"),
            (r"\textjapanese{日本語}", "ja", "日本語"),
            (r"\foreignlanguage{arabic}{مرحبا}", "ar", "مرحبا"),
        ];
        for (input, lang, expected_text) in cases {
            let doc = convert_native(input, "latex").expect("parse");
            assert_eq!(
                doc.blocks,
                vec![Block::Para(vec![Inline::span(
                    Attr::new("", vec![], vec![("lang".into(), lang.into())]),
                    vec![Inline::Str(expected_text.into())],
                )])],
                "failed for {input}"
            );
        }
    }

    #[test]
    fn compat_mode_preserves_pandoc_314_parity_for_bidi_and_extended_languages() {
        // \foreignlanguage{chinese}{中文} emits plain text in <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> compat mode.
        let fl = convert(r"\foreignlanguage{chinese}{中文}", "latex").expect("parse");
        assert_eq!(
            fl.blocks,
            vec![Block::Para(vec![Inline::Str("中文".into())])]
        );

        // Compat languages like french continue to emit lang spans in compat mode.
        let fr = convert(r"\foreignlanguage{french}{bonjour}", "latex").expect("parse");
        assert_eq!(
            fr.blocks,
            vec![Block::Para(vec![Inline::span(
                Attr::new("", vec![], vec![("lang".into(), "fr".into())]),
                vec![Inline::Str("bonjour".into())],
            )])]
        );

        // Under +raw_tex in compat mode, \RL, \LR, \textarabic, and RTL/LTR
        // stay unknown/raw just as <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> produces.
        let raw_rl = convert(r"a \RL{مرحبا} b", "latex+raw_tex").expect("parse");
        assert_eq!(
            raw_rl.blocks,
            vec![Block::Para(vec![
                Inline::Str("a".into()),
                Inline::Space,
                Inline::raw_inline(weavon_ast::Format::new("latex"), r"\RL{مرحبا}".into()),
                Inline::Space,
                Inline::Str("b".into()),
            ])]
        );

        let raw_block_rl = convert(r"\RL{مرحبا}", "latex+raw_tex").expect("parse");
        assert_eq!(
            raw_block_rl.blocks,
            vec![Block::raw_block(
                weavon_ast::Format::new("latex"),
                r"\RL{مرحبا}".into(),
            )]
        );

        let raw_arabic = convert(r"a \textarabic{مرحبا} b", "latex+raw_tex").expect("parse");
        assert_eq!(
            raw_arabic.blocks,
            vec![Block::Para(vec![
                Inline::Str("a".into()),
                Inline::Space,
                Inline::raw_inline(
                    weavon_ast::Format::new("latex"),
                    r"\textarabic{مرحبا}".into(),
                ),
                Inline::Space,
                Inline::Str("b".into()),
            ])]
        );

        let rtl_env = convert("\\begin{RTL}\nمرحبا\n\\end{RTL}\n", "latex").expect("parse");
        assert_eq!(
            rtl_env.blocks,
            vec![Block::div(
                Attr::new("", vec!["RTL".into()], vec![]),
                vec![Block::Para(vec![Inline::Str("مرحبا".into())])],
            )]
        );

        // Markdown raw_tex command_class keeps RL/LR/textarabic as Unknown for <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.
        assert_eq!(command_class("RL"), CommandClass::Unknown);
        assert_eq!(command_class("LR"), CommandClass::Unknown);
        assert_eq!(command_class("textarabic"), CommandClass::Unknown);
    }

    #[test]
    fn unicode_macro_names_and_unknown_unicode_control_words() {
        let doc = convert(r"Hello \newcommand{\café}{OK}\café.", "latex").expect("parse");
        assert_eq!(
            doc.blocks,
            vec![Block::Para(vec![
                Inline::Str("Hello".into()),
                Inline::Space,
                Inline::Str("OK.".into()),
            ])]
        );

        let alpha = convert(r"Hello \newcommand{\α}{OK}\α.", "latex").expect("parse");
        assert_eq!(
            alpha.blocks,
            vec![Block::Para(vec![
                Inline::Str("Hello".into()),
                Inline::Space,
                Inline::Str("OK.".into()),
            ])]
        );

        let eats_space = convert(r"\newcommand{\café}{OK}\café world", "latex").expect("parse");
        assert_eq!(
            eats_space.blocks,
            vec![Block::Para(vec![Inline::Str("OKworld".into())])]
        );

        let unknown_alpha = convert(r"a\α b", "latex").expect("parse");
        assert_eq!(
            unknown_alpha.blocks,
            vec![Block::Para(vec![Inline::Str("ab".into())])]
        );

        let unknown_sym = convert(r"a\§ b", "latex").expect("parse");
        assert_eq!(
            unknown_sym.blocks,
            vec![Block::Para(vec![
                Inline::Str("a".into()),
                Inline::Space,
                Inline::Str("b".into()),
            ])]
        );

        let symbols = convert(r"a\'e b\_c d\%e", "latex").expect("parse");
        assert_eq!(
            symbols.blocks,
            vec![Block::Para(vec![
                Inline::Str("aé".into()),
                Inline::Space,
                Inline::Str("b_c".into()),
                Inline::Space,
                Inline::Str("d%e".into()),
            ])]
        );

        assert!(convert(r"\newcommand{\foo1}{OK}\foo1", "latex").is_err());
    }

    #[test]
    fn multirow_row_spans_and_covered_cell_elision() {
        let table_rows = |input: &str| {
            let doc = convert(input, "latex").expect("parse");
            let Some(Block::Table(table)) = doc.blocks.into_iter().next() else {
                panic!("expected table for {input}");
            };
            (table.head.rows, table.bodies[0].body.clone())
        };

        // Basic multirow: row 1 emits rowspan=2, row 2 elides covered placeholder cell.
        let (head, body) =
            table_rows(r"\begin{tabular}{ll}\multirow{2}{*}{A} & 1 \\ & 2 \end{tabular}");
        assert!(head.is_empty());
        assert_eq!(body.len(), 2);
        assert_eq!(body[0].cells.len(), 2);
        assert_eq!(body[0].cells[0].row_span, 2);
        assert_eq!(
            body[0].cells[0].content,
            vec![Block::Plain(vec![Inline::Str("A".into())])]
        );
        assert_eq!(body[1].cells.len(), 1);
        assert_eq!(
            body[1].cells[0].content,
            vec![Block::Plain(vec![Inline::Str("2".into())])]
        );

        // Optional arguments [vpos], [bigstruts], [vmove].
        let (_, opt_body) = table_rows(
            r"\begin{tabular}{ll}\multirow[t]{2}[3]{*}[1pt]{A} & 1 \\ & 2 \end{tabular}",
        );
        assert_eq!(opt_body[0].cells[0].row_span, 2);
        assert_eq!(
            opt_body[0].cells[0].content,
            vec![Block::Plain(vec![Inline::Str("A".into())])]
        );
        assert_eq!(opt_body[1].cells.len(), 1);

        // Clamping when nrows > remaining rows.
        let (_, clamped) =
            table_rows(r"\begin{tabular}{ll}\multirow{5}{*}{A} & 1 \\ & 2 \end{tabular}");
        assert_eq!(clamped[0].cells[0].row_span, 2);
        assert_eq!(clamped[1].cells.len(), 1);

        // Non-positive nrows clamp to 1 without eliding following rows.
        for input in [
            r"\begin{tabular}{ll}\multirow{0}{*}{A} & 1 \\ & 2 \end{tabular}",
            r"\begin{tabular}{ll}\multirow{-2}{*}{A} & 1 \\ & 2 \end{tabular}",
        ] {
            let (_, rows) = table_rows(input);
            assert_eq!(rows[0].cells[0].row_span, 1, "{input}");
            assert_eq!(rows[1].cells.len(), 2, "{input}");
        }

        // Combined \multicolumn + \multirow elides both covered columns on row 2.
        for input in [
            r"\begin{tabular}{lll}\multicolumn{2}{c}{\multirow{2}{*}{AB}} & 1 \\ & & 2 \end{tabular}",
            r"\begin{tabular}{lll}\multicolumn{2}{c}{\multirow{2}{*}{AB}} & 1 \\ \multicolumn{2}{c}{} & 2 \end{tabular}",
        ] {
            let (_, rows) = table_rows(input);
            assert_eq!(rows[0].cells[0].col_span, 2, "{input}");
            assert_eq!(rows[0].cells[0].row_span, 2, "{input}");
            assert_eq!(
                rows[0].cells[0].align,
                weavon_ast::Alignment::AlignCenter,
                "{input}"
            );
            assert_eq!(
                rows[0].cells[0].content,
                vec![Block::Plain(vec![Inline::Str("AB".into())])],
                "{input}"
            );
            assert_eq!(rows[1].cells.len(), 1, "{input}");
            assert_eq!(
                rows[1].cells[0].content,
                vec![Block::Plain(vec![Inline::Str("2".into())])],
                "{input}"
            );
        }

        // A header row separated by \hline clamps its rowspan to the header section.
        let (hdr, bdy) =
            table_rows(r"\begin{tabular}{ll}\multirow{2}{*}{A} & 1 \\ \hline & 2 \end{tabular}");
        assert_eq!(hdr.len(), 1);
        assert_eq!(hdr[0].cells[0].row_span, 1);
        assert_eq!(bdy.len(), 1);
        assert_eq!(bdy[0].cells.len(), 2);

        // Nested multirows across three rows.
        let (_, nested) = table_rows(
            r"\begin{tabular}{lll}\multirow{3}{*}{A} & \multirow{2}{*}{B} & 1 \\ & & 2 \\ & C & 3 \end{tabular}",
        );
        assert_eq!(nested[0].cells.len(), 3);
        assert_eq!(nested[0].cells[0].row_span, 3);
        assert_eq!(nested[0].cells[1].row_span, 2);
        assert_eq!(nested[1].cells.len(), 1);
        assert_eq!(
            nested[1].cells[0].content,
            vec![Block::Plain(vec![Inline::Str("2".into())])]
        );
        assert_eq!(nested[2].cells.len(), 2);
        assert_eq!(
            nested[2].cells[0].content,
            vec![Block::Plain(vec![Inline::Str("C".into())])]
        );
        assert_eq!(
            nested[2].cells[1].content,
            vec![Block::Plain(vec![Inline::Str("3".into())])]
        );
    }

    #[test]
    fn emph_and_textbf_space_extraction_parity() {
        assert_eq!(
            convert(r"\emph{ }\emph{c}", "latex").expect("parse").blocks,
            vec![Block::Para(vec![
                Inline::Emph(vec![]),
                Inline::Space,
                Inline::Emph(vec![Inline::Str("c".into())]),
            ])]
        );
        assert_eq!(
            convert(r"x\emph{ }\emph{c}", "latex")
                .expect("parse")
                .blocks,
            vec![Block::Para(vec![
                Inline::Str("x".into()),
                Inline::Space,
                Inline::Emph(vec![]),
                Inline::Space,
                Inline::Emph(vec![Inline::Str("c".into())]),
            ])]
        );
        assert_eq!(
            convert(r"\emph{ }\emph{ }", "latex").expect("parse").blocks,
            vec![Block::Para(vec![
                Inline::Emph(vec![]),
                Inline::Space,
                Inline::Emph(vec![]),
            ])]
        );
        assert_eq!(
            convert("\\emph{\n}\\emph{c}", "latex")
                .expect("parse")
                .blocks,
            vec![Block::Para(vec![
                Inline::Emph(vec![]),
                Inline::SoftBreak,
                Inline::Emph(vec![Inline::Str("c".into())]),
            ])]
        );
        assert_eq!(
            convert(r"\textbf{ }\textbf{c}", "latex")
                .expect("parse")
                .blocks,
            vec![Block::Para(vec![
                Inline::Strong(vec![]),
                Inline::Space,
                Inline::Strong(vec![Inline::Str("c".into())]),
            ])]
        );
        assert_eq!(
            convert(r"\emph{}\emph{c}", "latex").expect("parse").blocks,
            vec![Block::Para(vec![Inline::Emph(vec![Inline::Str(
                "c".into()
            )])])]
        );
    }

    #[test]
    fn longtable_preserves_caption_label_and_endhead() {
        let simple = convert(
            "\\begin{longtable}{ll}\n\\caption{LT}\\\\\nc & d \\\\\n\\end{longtable}\n",
            "latex",
        )
        .expect("simple longtable");
        let [Block::Table(table)] = simple.blocks.as_slice() else {
            panic!("expected table: {:?}", simple.blocks);
        };
        assert_eq!(
            table.caption.long,
            vec![Block::Plain(vec![Inline::Str("LT".into())])]
        );
        assert!(table.head.rows.is_empty());
        assert_eq!(table.bodies[0].body.len(), 1);

        let endhead_only = convert(
            "\\begin{longtable}{ll}\nH1 & H2 \\\\\n\\endhead\nA & B \\\\\n\\end{longtable}\n",
            "latex",
        )
        .expect("endhead longtable");
        let [Block::Table(table)] = endhead_only.blocks.as_slice() else {
            panic!("expected table: {:?}", endhead_only.blocks);
        };
        assert_eq!(table.head.rows.len(), 1);
        assert_eq!(table.bodies[0].body.len(), 1);

        let full = convert(
            "\\begin{longtable}[]{@{}ll@{}}\n\
             \\caption{Title}\\label{tbl:x}\\tabularnewline\n\
             \\toprule\\noalign{}\n\
             A & B \\\\\n\
             \\midrule\\noalign{}\n\
             \\endfirsthead\n\
             \\toprule\\noalign{}\n\
             A & B \\\\\n\
             \\midrule\\noalign{}\n\
             \\endhead\n\
             \\bottomrule\\noalign{}\n\
             \\endlastfoot\n\
             1 & 2 \\\\\n\
             \\end{longtable}\n",
            "latex",
        )
        .expect("full longtable");
        let [Block::Table(table)] = full.blocks.as_slice() else {
            panic!("expected table: {:?}", full.blocks);
        };
        assert_eq!(table.attr.id.as_str(), "tbl:x");
        assert_eq!(
            table.caption.long,
            vec![Block::Plain(vec![Inline::Str("Title".into())])]
        );
        assert_eq!(table.head.rows.len(), 1);
        assert_eq!(table.bodies[0].body.len(), 2);

        // Rows between `\endfirsthead` and `\endhead` are preserved in the body,
        // matching <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.
        let distinct = convert(
            "\\begin{longtable}{l} First\\\\\\endfirsthead Repeated\\\\\\endhead Body\\\\\\end{longtable}\n",
            "latex",
        )
        .expect("distinct firsthead and head");
        let [Block::Table(table)] = distinct.blocks.as_slice() else {
            panic!("expected table: {:?}", distinct.blocks);
        };
        assert_eq!(table.head.rows.len(), 1);
        assert_eq!(
            table.head.rows[0].cells[0].content,
            vec![Block::Plain(vec![Inline::Str("First".into())])]
        );
        assert_eq!(table.bodies[0].body.len(), 2);
        assert_eq!(
            table.bodies[0].body[0].cells[0].content,
            vec![Block::Plain(vec![Inline::Str("Repeated".into())])]
        );
        assert_eq!(
            table.bodies[0].body[1].cells[0].content,
            vec![Block::Plain(vec![Inline::Str("Body".into())])]
        );
    }
}
