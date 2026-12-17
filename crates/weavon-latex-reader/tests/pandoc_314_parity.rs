//! Oracle-verified Pandoc 3.14 compatibility tests for `weavon-latex-reader`.
//!
//! Each expected native output, standalone document, error message, or log line
//! in this file was captured from the live Pandoc 3.14 oracle.

mod support;

#[cfg(test)]
mod tests {
    use crate::support::eval;

    fn assert_ok(from: &str, input: &str, expected_native: &str) {
        let (code, stdout, stderr) = eval(from, input, false, false, &[]);
        assert_eq!(
            (code, stderr.as_str(), stdout.as_str()),
            (0, "", expected_native),
            "input: {input:?}"
        );
    }

    fn assert_standalone(from: &str, input: &str, expected_native: &str) {
        let (code, stdout, stderr) = eval(from, input, true, false, &[]);
        assert_eq!(
            (code, stderr.as_str(), stdout.as_str()),
            (0, "", expected_native),
            "input: {input:?}"
        );
    }

    fn assert_err(from: &str, input: &str, expected_stderr: &str) {
        let (code, stdout, stderr) = eval(from, input, false, false, &[]);
        assert_eq!(
            (code, stdout.as_str(), stderr.as_str()),
            (64, "", expected_stderr),
            "input: {input:?}"
        );
    }

    #[test]
    fn group1_multicitation_and_citation_key_validation() {
        assert_err(
            "latex",
            "\\cites[ x\n",
            "Error at (line 2, column 2):\nunexpected end of input\n\n ^\n",
        );
        assert_err(
            "latex",
            "\\cites(a\n",
            "Error at (line 2, column 2):\nunexpected ()\n\n ^\n",
        );
        assert_ok(
            "latex",
            "\\cites{a}[ x\n",
            "[ Para\n    [ Cite\n        [ Citation\n            { citationId = \"a\"\n            , citationPrefix = []\n            , citationSuffix = []\n            , citationMode = NormalCitation\n            , citationNoteNum = 0\n            , citationHash = 0\n            }\n        ]\n        [ RawInline (Format \"latex\") \"\\\\cites{a}\" ]\n    , Str \"[\"\n    , Space\n    , Str \"x\"\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\cite{a b}\n",
            "[ Para\n    [ Cite\n        [ Citation\n            { citationId = \"a\"\n            , citationPrefix = []\n            , citationSuffix = []\n            , citationMode = NormalCitation\n            , citationNoteNum = 0\n            , citationHash = 0\n            }\n        , Citation\n            { citationId = \"b\"\n            , citationPrefix = []\n            , citationSuffix = []\n            , citationMode = NormalCitation\n            , citationNoteNum = 0\n            , citationHash = 0\n            }\n        ]\n        [ RawInline (Format \"latex\") \"\\\\cite{a b}\" ]\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\cite{a_b, c:d-e.f/g}\n",
            "[ Para\n    [ Cite\n        [ Citation\n            { citationId = \"a_b\"\n            , citationPrefix = []\n            , citationSuffix = []\n            , citationMode = NormalCitation\n            , citationNoteNum = 0\n            , citationHash = 0\n            }\n        , Citation\n            { citationId = \"c:d-e.f/g\"\n            , citationPrefix = []\n            , citationSuffix = []\n            , citationMode = NormalCitation\n            , citationNoteNum = 0\n            , citationHash = 0\n            }\n        ]\n        [ RawInline (Format \"latex\") \"\\\\cite{a_b, c:d-e.f/g}\" ]\n    ]\n]\n",
        );
        assert_err(
            "latex",
            "\\cite{\\foo}\n",
            "Error at (line 1, column 7):\nunexpected \\foo\n\\cite{\\foo}\n      ^\n",
        );
        assert_err(
            "latex",
            "\\cite{a{b}}\n",
            "Error at (line 1, column 8):\nunexpected {\n\\cite{a{b}}\n       ^\n",
        );
        assert_err(
            "latex",
            "\\cite{a$b}\n",
            "Error at (line 1, column 8):\nunexpected $\n\\cite{a$b}\n       ^\n",
        );
    }

    #[test]
    fn group1_required_arguments_and_unbraced_forms() {
        for input in ["\\textup\n", "\\textmd\n", "\\textnormal\n"] {
            assert_err(
                "latex",
                input,
                "Error at (line 2, column 2):\nunexpected end of input\n\n ^\n",
            );
        }
        assert_ok(
            "latex",
            "\\textup a\n",
            "[ Para [ Span ( \"\" , [ \"upright\" ] , [] ) [ Str \"a\" ] ] ]\n",
        );
        assert_ok(
            "latex",
            "\\hypertarget{a} b\n",
            "[ Para [ Span ( \"a\" , [] , [] ) [ Str \"b\" ] ] ]\n",
        );
        assert_err(
            "latex",
            "\\hypertarget{a}\n",
            "Error at (line 2, column 2):\nunexpected ()\n\n ^\n",
        );
        assert_ok(
            "latex",
            "\\hyperref[a] b\n",
            "[ Para [ Link ( \"\" , [] , [] ) [ Str \"b\" ] ( \"#a\" , \"\" ) ] ]\n",
        );
        assert_err(
            "latex",
            "\\hyperref{a}{b}\n",
            "Error at (line 1, column 16):\nunexpected \n\n\\hyperref{a}{b}\n               ^\n",
        );
        assert_err(
            "latex",
            "\\hyperref{a}{b}{c}\n",
            "Error at (line 2, column 2):\nunexpected end of input\n\n ^\n",
        );
        assert_err(
            "latex",
            "\\hyperlink{a}\n",
            "Error at (line 2, column 2):\nunexpected end of input\n\n ^\n",
        );
        assert_ok(
            "latex",
            "\\textcolor{red} x\n",
            "[ Para\n    [ Span\n        ( \"\" , [] , [ ( \"style\" , \"color: red\" ) ] ) [ Str \"x\" ]\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\colorbox{red} x\n",
            "[ Para\n    [ Span\n        ( \"\" , [] , [ ( \"style\" , \"background-color: red\" ) ] )\n        [ Str \"x\" ]\n    ]\n]\n",
        );
        assert_err(
            "latex",
            "\\texorpdfstring{a}\n",
            "Error at (line 2, column 2):\nunexpected end of input\n\n ^\n",
        );
        assert_err(
            "latex",
            "\\addtocounter{c} {1}\n",
            "Error at (line 1, column 17):\nunexpected  \n\\addtocounter{c} {1}\n                ^\n",
        );
        assert_err(
            "latex",
            "\\addtocounter{c}\n",
            "Error at (line 1, column 17):\nunexpected \n\n\\addtocounter{c}\n                ^\n",
        );
        assert_err(
            "latex",
            "\\parbox{1cm}\n",
            "Error at (line 2, column 2):\nunexpected ()\n\n ^\n",
        );
        assert_err(
            "latex",
            "\\newenvironment{e}\n",
            "Error at (line 2, column 2):\nunexpected end of input\n\n ^\n",
        );
        assert_err(
            "latex",
            "\\newenvironment{e}{a}\n",
            "Error at (line 2, column 2):\nunexpected end of input\n\n ^\n",
        );
    }

    #[test]
    fn group1_kern_si_and_inline_listings() {
        assert_ok(
            "latex+raw_tex",
            "\\kern foo\n",
            "[ Para [ RawInline (Format \"latex\") \"\\\\kern \" , Str \"foo\" ]\n]\n",
        );
        assert_ok(
            "latex+raw_tex",
            "\\kern 1em x\n",
            "[ Para\n    [ RawInline (Format \"latex\") \"\\\\kern 1em\"\n    , Space\n    , Str \"x\"\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\si\\metre\\per\\second\n",
            "[ Para [ Str \"m\\160s\" , Superscript [ Str \"\\8722\\&1\" ] ] ]\n",
        );
        assert_err(
            "latex",
            "\\si\n",
            "Error at (line 2, column 2):\nunexpected ()\n\n ^\n",
        );
        assert_err(
            "latex",
            "\\lstinline\n",
            "Error at (line 1, column 11):\nunexpected \n\n\\lstinline\n          ^\n",
        );
        assert_ok(
            "latex",
            "\\lstinline[language=C]\n|a|\n",
            "[ Para [ Code ( \"\" , [ \"objectivec\" ] , [] ) \"a\" ] ]\n",
        );
        assert_err(
            "latex",
            "\\lstinline[language=C]\n\n|a|\n",
            "Error at (line 3, column 1):\nunexpected ()\n|a|\n^\n",
        );
        assert_err(
            "latex",
            "\\mintinline\n",
            "Error at (line 2, column 2):\nunexpected ()\n\n ^\n",
        );
        assert_err(
            "latex",
            "\\mintinline\n{py}|a|\n",
            "Error at (line 2, column 1):\nunexpected {\n{py}|a|\n^\n",
        );
        assert_ok(
            "latex",
            "\\mintinline[x]\n{py}|a|\n",
            "[ Para [ Code ( \"\" , [ \"py\" ] , [] ) \"a\" ] ]\n",
        );
        assert_err(
            "latex",
            "\\mintinline{py} |a|\n",
            "Error at (line 1, column 16):\nunexpected  \n\\mintinline{py} |a|\n               ^\n",
        );
    }

    #[test]
    fn group2_author_and_bibliography_metadata() {
        assert_standalone(
            "latex",
            "\\author{}\n",
            "Pandoc\n  Meta { unMeta = fromList [ ( \"author\" , MetaList [] ) ] }\n  []\n",
        );
        assert_standalone(
            "latex",
            "\\author{ }\n",
            "Pandoc\n  Meta\n    { unMeta =\n        fromList [ ( \"author\" , MetaList [ MetaInlines [] ] ) ]\n    }\n  []\n",
        );
        assert_err(
            "latex",
            "\\author{\\and Alice}\n",
            "Error at (line 1, column 9):\nunexpected \\and \n\\author{\\and Alice}\n        ^\n",
        );
        assert_err(
            "latex",
            "\\author{Alice \\and }\n",
            "Error at (line 1, column 20):\nunexpected }\n\\author{Alice \\and }\n                   ^\n",
        );
        assert_err(
            "latex",
            "\\author{Alice \\and \\and Bob}\n",
            "Error at (line 1, column 20):\nunexpected \\and \n\\author{Alice \\and \\and Bob}\n                   ^\n",
        );
        assert_err(
            "latex",
            "\\author{Alice {\\and} Bob}\n",
            "Error at (line 1, column 16):\nunexpected \\and\n\\author{Alice {\\and} Bob}\n               ^\n",
        );
        assert_standalone(
            "latex",
            "\\bibliography{}\n",
            "Pandoc\n  Meta\n    { unMeta = fromList [ ( \"bibliography\" , MetaList [] ) ] }\n  []\n",
        );
        assert_standalone(
            "latex",
            "\\bibliography{,a}\n",
            "Pandoc\n  Meta\n    { unMeta =\n        fromList\n          [ ( \"bibliography\"\n            , MetaList\n                [ MetaInlines [ Str \".bib\" ]\n                , MetaInlines [ Str \"a.bib\" ]\n                ]\n            )\n          ]\n    }\n  []\n",
        );
        assert_standalone(
            "latex",
            "\\addbibresource{}\n",
            "Pandoc\n  Meta\n    { unMeta = fromList [ ( \"bibliography\" , MetaList [] ) ] }\n  []\n",
        );
        assert_standalone(
            "latex",
            "\\addbibresource{  }\n",
            "Pandoc\n  Meta\n    { unMeta =\n        fromList\n          [ ( \"bibliography\"\n            , MetaList [ MetaInlines [ Str \".bib\" ] ]\n            )\n          ]\n    }\n  []\n",
        );
    }

    #[test]
    fn group2_float_captions_labels_and_subfloats() {
        assert_ok(
            "latex",
            "\\begin{figure}\\includegraphics{a.png}\\caption{Cap \\label{w}}\\end{figure}\n",
            "[ Figure\n    ( \"w\" , [] , [] )\n    (Caption\n       Nothing\n       [ Plain\n           [ Str \"Cap\"\n           , Space\n           , Span ( \"w\" , [] , [ ( \"label\" , \"w\" ) ] ) []\n           ]\n       ])\n    [ Plain [ Image ( \"\" , [] , [] ) [] ( \"a.png\" , \"\" ) ] ]\n]\n",
        );
        assert_ok(
            "latex+raw_tex",
            "\\begin{figure}\\includegraphics{a.png}\\caption{Cap \\label{w}}\\end{figure}\n",
            "[ Figure\n    ( \"\" , [] , [] )\n    (Caption\n       Nothing\n       [ Plain\n           [ Str \"Cap\"\n           , Space\n           , RawInline (Format \"latex\") \"\\\\label{w}\"\n           ]\n       ])\n    [ Plain [ Image ( \"\" , [] , [] ) [] ( \"a.png\" , \"\" ) ] ]\n]\n",
        );
        assert_ok(
            "latex+raw_tex",
            "\\begin{figure}\\includegraphics{a.png}\\caption{Cap}\\label{w}\\end{figure}\n",
            "[ Figure\n    ( \"w\" , [] , [] )\n    (Caption Nothing [ Plain [ Str \"Cap\" ] ])\n    [ Plain [ Image ( \"\" , [] , [] ) [] ( \"a.png\" , \"\" ) ] ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\begin{table}\\begin{tabular}{l}1\\\\\\end{tabular}\\caption{A \\label{w1} B \\label{w2}}\\end{table}\n",
            "[ Table\n    ( \"w2\" , [] , [] )\n    (Caption\n       Nothing\n       [ Plain\n           [ Str \"A\"\n           , Space\n           , Span ( \"w1\" , [] , [ ( \"label\" , \"w1\" ) ] ) []\n           , Space\n           , Str \"B\"\n           , Space\n           ]\n       ])\n    [ ( AlignLeft , ColWidthDefault ) ]\n    (TableHead ( \"\" , [] , [] ) [])\n    [ TableBody\n        ( \"\" , [] , [] )\n        (RowHeadColumns 0)\n        []\n        [ Row\n            ( \"\" , [] , [] )\n            [ Cell\n                ( \"\" , [] , [] )\n                AlignDefault\n                (RowSpan 1)\n                (ColSpan 1)\n                [ Plain [ Str \"1\" ] ]\n            ]\n        ]\n    ]\n    (TableFoot ( \"\" , [] , [] ) [])\n]\n",
        );
        assert_ok(
            "latex",
            "\\begin{figure}\\includegraphics{a.png}\\caption[ Short ]{ Long }\\end{figure}\n",
            "[ Figure\n    ( \"\" , [] , [] )\n    (Caption\n       (Just [ Space , Str \"Short\" , Space ])\n       [ Plain [ Space , Str \"Long\" , Space ] ])\n    [ Plain [ Image ( \"\" , [] , [] ) [] ( \"a.png\" , \"\" ) ] ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\begin{figure}\\includegraphics{a.png}\\caption{\\bibitem{w} word}\\end{figure}\n",
            "[ Figure\n    ( \"\" , [] , [] )\n    (Caption Nothing [ Plain [ Space , Str \"word\" ] ])\n    [ Plain [ Image ( \"\" , [] , [] ) [] ( \"a.png\" , \"\" ) ] ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\begin{table}\n\\begin{subtable}{0.5\\textwidth}\n\\begin{tabular}{ll}1&2\\\\\\end{tabular}\n\\caption{SubT}\n\\end{subtable}\n\\caption{MainT}\\label{tab:m}\n\\end{table}\n",
            "[ Div\n    ( \"\" , [ \"subtable\" ] , [] )\n    [ Para [ Span ( \"\" , [] , [] ) [ Str \"0.5\" ] ]\n    , Table\n        ( \"tab:m\" , [] , [] )\n        (Caption Nothing [ Plain [ Str \"MainT\" ] ])\n        [ ( AlignLeft , ColWidthDefault )\n        , ( AlignLeft , ColWidthDefault )\n        ]\n        (TableHead ( \"\" , [] , [] ) [])\n        [ TableBody\n            ( \"\" , [] , [] )\n            (RowHeadColumns 0)\n            []\n            [ Row\n                ( \"\" , [] , [] )\n                [ Cell\n                    ( \"\" , [] , [] )\n                    AlignDefault\n                    (RowSpan 1)\n                    (ColSpan 1)\n                    [ Plain [ Str \"1\" ] ]\n                , Cell\n                    ( \"\" , [] , [] )\n                    AlignDefault\n                    (RowSpan 1)\n                    (ColSpan 1)\n                    [ Plain [ Str \"2\" ] ]\n                ]\n            ]\n        ]\n        (TableFoot ( \"\" , [] , [] ) [])\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\begin{figure}\\begin{subfigure}{0.5\\textwidth}\\includegraphics{a.png}\\caption{Sub}\\end{subfigure}\\end{figure}\n",
            "[ Figure\n    ( \"\" , [] , [] )\n    (Caption Nothing [ Plain [ Str \"Sub\" ] ])\n    [ Figure\n        ( \"\" , [] , [] )\n        (Caption Nothing [ Plain [ Str \"Sub\" ] ])\n        [ Plain [ Image ( \"\" , [] , [] ) [] ( \"a.png\" , \"\" ) ] ]\n    ]\n]\n",
        );
    }

    #[test]
    fn group2_unknown_blocks_booktabs_raw_dimensions_and_code_attrs() {
        assert_ok(
            "latex",
            "\\hypersetup{colorlinks=true}\n\\hypertarget{t1}{Target}\n",
            "[ Div ( \"t1\" , [] , [] ) [ Para [ Str \"Target\" ] ] ]\n",
        );
        assert_ok(
            "latex",
            "\\begin{tabular}{lll}\n\\toprule\nA & B & C \\\\\n\\cmidrule(lr){1-2}\\cmidrule(l){3-3}\n1 & 2 & 3 \\\\\n\\addlinespace[4pt]\n4 & 5 & 6 \\\\\n\\bottomrule\n\\end{tabular}\n",
            "[ Table\n    ( \"\" , [] , [] )\n    (Caption Nothing [])\n    [ ( AlignLeft , ColWidthDefault )\n    , ( AlignLeft , ColWidthDefault )\n    , ( AlignLeft , ColWidthDefault )\n    ]\n    (TableHead\n       ( \"\" , [] , [] )\n       [ Row\n           ( \"\" , [] , [] )\n           [ Cell\n               ( \"\" , [] , [] )\n               AlignDefault\n               (RowSpan 1)\n               (ColSpan 1)\n               [ Plain [ Str \"A\" ] ]\n           , Cell\n               ( \"\" , [] , [] )\n               AlignDefault\n               (RowSpan 1)\n               (ColSpan 1)\n               [ Plain [ Str \"B\" ] ]\n           , Cell\n               ( \"\" , [] , [] )\n               AlignDefault\n               (RowSpan 1)\n               (ColSpan 1)\n               [ Plain [ Str \"C\" ] ]\n           ]\n       ])\n    [ TableBody\n        ( \"\" , [] , [] )\n        (RowHeadColumns 0)\n        []\n        [ Row\n            ( \"\" , [] , [] )\n            [ Cell\n                ( \"\" , [] , [] )\n                AlignDefault\n                (RowSpan 1)\n                (ColSpan 1)\n                [ Plain\n                    [ Span ( \"\" , [] , [] ) [ Str \"1-2\" ]\n                    , Str \"(l)\"\n                    , Span ( \"\" , [] , [] ) [ Str \"3-3\" ]\n                    , SoftBreak\n                    , Str \"1\"\n                    ]\n                ]\n            , Cell\n                ( \"\" , [] , [] )\n                AlignDefault\n                (RowSpan 1)\n                (ColSpan 1)\n                [ Plain [ Str \"2\" ] ]\n            , Cell\n                ( \"\" , [] , [] )\n                AlignDefault\n                (RowSpan 1)\n                (ColSpan 1)\n                [ Plain [ Str \"3\" ] ]\n            ]\n        , Row\n            ( \"\" , [] , [] )\n            [ Cell\n                ( \"\" , [] , [] ) AlignDefault (RowSpan 1) (ColSpan 1) []\n            , Cell\n                ( \"\" , [] , [] )\n                AlignDefault\n                (RowSpan 1)\n                (ColSpan 1)\n                [ Plain [ Str \"5\" ] ]\n            , Cell\n                ( \"\" , [] , [] )\n                AlignDefault\n                (RowSpan 1)\n                (ColSpan 1)\n                [ Plain [ Str \"6\" ] ]\n            ]\n        ]\n    ]\n    (TableFoot ( \"\" , [] , [] ) [])\n]\n",
        );
        assert_ok(
            "latex+raw_tex",
            "\\foo -4.5pt\n",
            "[ RawBlock (Format \"latex\") \"\\\\foo -4.5pt\" ]\n",
        );
        assert_ok(
            "latex+raw_tex",
            "\\foo 4a\n",
            "[ Para [ RawInline (Format \"latex\") \"\\\\foo \" , Str \"4a\" ] ]\n",
        );
        assert_ok(
            "latex+raw_tex",
            "\\foo{a} 4\n",
            "[ Para\n    [ RawInline (Format \"latex\") \"\\\\foo{a}\" , Space , Str \"4\" ]\n]\n",
        );
        assert_ok(
            "latex+raw_tex",
            "\\foo=4pt{x}\n",
            "[ RawBlock (Format \"latex\") \"\\\\foo=4pt{x}\" ]\n",
        );
        assert_ok(
            "latex+raw_tex",
            "\\begin{quote}\\foo{a}\\end{quote}\n",
            "[ BlockQuote\n    [ Para [ RawInline (Format \"latex\") \"\\\\foo{a}\" ] ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\DeclareMathOperator{\\x}{op}\\x[o]{a} c\n",
            "[ Para\n    [ Str \"[o]\"\n    , Span ( \"\" , [] , [] ) [ Str \"a\" ]\n    , Space\n    , Str \"c\"\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\DeclareMathOperator*{\\x}{op}\\x[o]{a} c\n",
            "[ Para\n    [ Str \"[o]\"\n    , Span ( \"\" , [] , [] ) [ Str \"a\" ]\n    , Space\n    , Str \"c\"\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\begin{Verbatim}[numbers=left,firstnumber=5]\nhi\n\\end{Verbatim}\n",
            "[ CodeBlock\n    ( \"\"\n    , [ \"numberLines\" ]\n    , [ ( \"numbers\" , \"left\" ) , ( \"startFrom\" , \"5\" ) ]\n    )\n    \"hi\"\n]\n",
        );
        assert_ok(
            "latex",
            "\\begin{lstlisting}[language=Python,numbers=left,firstnumber=5]\nx=1\n\\end{lstlisting}\n",
            "[ CodeBlock\n    ( \"\"\n    , [ \"numberLines\" , \"python\" ]\n    , [ ( \"language\" , \"Python\" )\n      , ( \"numbers\" , \"left\" )\n      , ( \"startFrom\" , \"5\" )\n      ]\n    )\n    \"x=1\"\n]\n",
        );
        assert_ok(
            "latex",
            "\\begin{minted}[linenos=true,firstnumber=5]{rust}\nfn f() {}\n\\end{minted}\n",
            "[ CodeBlock\n    ( \"\"\n    , [ \"rust\" , \"numberLines\" ]\n    , [ ( \"linenos\" , \"true\" ) , ( \"startFrom\" , \"5\" ) ]\n    )\n    \"fn f() {}\"\n]\n",
        );
    }

    #[test]
    fn group3_macros_error_positions_and_depth_limit() {
        assert_err(
            "latex",
            "\\newcommand{\\myouter}{\\end{word}}\\myouter\n",
            "Error at (line 1, column 34):\nunexpected Tok (line 1, column 34) (CtrlSeq \"myouter\") \"\\\\myouter\"\nexpecting end of input\nMacro not found\n\\newcommand{\\myouter}{\\end{word}}\\myouter\n                                 ^\n",
        );
        assert_err(
            "latex",
            "\\newcommand{\\myouter}{\\end{word}}\n\\myouter\n",
            "Error at (line 2, column 1):\nunexpected Tok (line 2, column 1) (CtrlSeq \"myouter\") \"\\\\myouter\"\nexpecting end of input\n\\myouter\n^\n",
        );
        assert_err(
            "latex",
            "\\newcommand{\\x}{\\section|}\\x\n",
            "Error at (line 1, column 27):\nunexpected Tok (line 1, column 27) (CtrlSeq \"x\") \"\\\\x\"\nexpecting end of input\nMacro not found\n\\newcommand{\\x}{\\section|}\\x\n                          ^\n",
        );
        assert_err(
            "latex",
            "\\newcommand{\\x}{\\section|}\n\\x\n",
            "Error at (line 2, column 1):\nunexpected Tok (line 2, column 1) (CtrlSeq \"x\") \"\\\\x\"\nexpecting end of input\n\\x\n^\n",
        );
        assert_err(
            "latex",
            "\\def\\x{\\label|}\n\\x\n",
            "Error at (line 2, column 1):\nunexpected Tok (line 2, column 1) (CtrlSeq \"x\") \"\\\\x\"\nexpecting end of input\n\\x\n^\n",
        );
        assert_ok(
            "latex",
            "\\newcommand{\\x}{\\textbf}\\x\\x{m}{n}\n",
            "[ Para\n    [ Strong [ Strong [ Str \"m\" ] ]\n    , Span ( \"\" , [] , [] ) [ Str \"n\" ]\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\newcommand{\\x}{\\emph}\\x\\x{m}{n}\n",
            "[ Para\n    [ Emph [ Emph [ Str \"m\" ] ]\n    , Span ( \"\" , [] , [] ) [ Str \"n\" ]\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\newcommand{\\x}{\\textbf}\\x\\'e\n",
            "[ Para [ Strong [ Str \"\\233\" ] ] ]\n",
        );
        assert_err(
            "latex",
            "\\newcommand{\\x}{\\textbf}\\x\n",
            "Error at (line 2, column 2):\nunexpected end of input\n\n ^\n",
        );
        assert_ok(
            "latex",
            "\\newenvironment{e}{a}{b}\\begin{e}x\n",
            "[ Para [ Str \"ax\" ] ]\n",
        );
        assert_ok(
            "latex",
            "\\NewDocumentEnvironment{e}{}{a}{b}\\begin{e}x\n",
            "[ Para [ Str \"ax\" ] ]\n",
        );
        let mut chain19 = String::new();
        for i in 0..19u8 {
            let cur = char::from(b'A' + i);
            let next = char::from(b'B' + i);
            chain19.push_str(&format!("\\newcommand{{\\m{cur}}}{{\\m{next}}}"));
        }
        chain19.push_str("\\newcommand{\\mT}{ok}\\mA\n");
        assert_ok("latex", &chain19, "[ Para [ Str \"ok\" ] ]\n");

        let mut chain20 = String::new();
        for i in 0..20u8 {
            let cur = char::from(b'A' + i);
            let next = char::from(b'B' + i);
            chain20.push_str(&format!("\\newcommand{{\\m{cur}}}{{\\m{next}}}"));
        }
        chain20.push_str("\\newcommand{\\mU}{ok}\\mA\n");
        let (code, stdout, stderr) = eval("latex", &chain20, false, false, &[]);
        assert_eq!(
            (code, stdout.as_str(), stderr.as_str()),
            (91, "", "Loop encountered in expanding macro mU\n")
        );
    }

    #[test]
    fn group3_footnotes_math_def_delimiters_and_conditionals() {
        assert_err(
            "latex",
            "Text\\footnote{\\documentclass{word}} end.\n",
            "Error at (line 2, column 2):\nunexpected end of input\nexpecting \\begin{document}\n\n ^\n",
        );
        assert_err(
            "latex",
            "Text\\footnote{\\begin{document}{word}\nbody text\n\\end{document}} end.\n",
            "Error at (line 4, column 2):\nunexpected end of input\n\n ^\n",
        );
        assert_err(
            "latex",
            "a\\footnote{\\begin{document}x}b\n",
            "Error at (line 1, column 29):\nunexpected }\nexpecting \\end{document}\na\\footnote{\\begin{document}x}b\n                            ^\n",
        );
        assert_ok(
            "latex",
            "$\\newif\\ifword \\wordtrue\\ifword yes\\fi$\n",
            "[ Para\n    [ Math\n        InlineMath \"\\\\newif\\\\ifword \\\\wordtrue\\\\ifword yes\\\\fi\"\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "Text\\footnote{\\expandafter{word}} end.\n",
            "[ Para\n    [ Str \"Text\"\n    , Note [ Para [ Str \"word\" ] ]\n    , Space\n    , Str \"end.\"\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "Text\\footnote{\\xspace{word}} end.\n",
            "[ Para\n    [ Str \"Text\"\n    , Note [ Para [ Str \"word\" ] ]\n    , Space\n    , Str \"end.\"\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\newcommand{\\x}[2]{#1}$\\x{a}$ b\n",
            "[ Para [ Math InlineMath \"\\\\x{a}\" , Space , Str \"b\" ] ]\n",
        );
        assert_err(
            "latex",
            "\\newcommand{\\x}[2]{#1}\\(\\x{a}\\) b\n",
            "Error at (line 2, column 2):\nunexpected end of input\n\n ^\n",
        );
        assert_err(
            "latex",
            "\\newcommand{\\x}[2]{#1}\\[\\x{a}\\] b\n",
            "Error at (line 2, column 2):\nunexpected end of input\n\n ^\n",
        );
        assert_err(
            "latex",
            "\\def\\x#1 #2.{<#1|#2>}\\x a b.\n",
            "Error at (line 1, column 9):\nunexpected  \n\\def\\x#1 #2.{<#1|#2>}\\x a b.\n        ^\n",
        );
        assert_err(
            "latex",
            "\\def\\x#1\\foo#2.{<#1|#2>}\\x a\\foo b.\n",
            "Error at (line 1, column 13):\nunexpected Tok (line 1, column 13) (Arg 2) \"#2\"\nexpecting end of input\n\\def\\x#1\\foo#2.{<#1|#2>}\\x a\\foo b.\n            ^\n",
        );
        assert_err(
            "latex",
            "\\def\\x#1\\foo{#1}\\x a\\foo\n",
            "Error at (line 1, column 14):\nunexpected #1\n\\def\\x#1\\foo{#1}\\x a\\foo\n             ^\n",
        );
        assert_ok(
            "latex",
            "\\def\\x\\textbf\\x{hi}\n",
            "[ Para [ Strong [ Str \"hi\" ] ] ]\n",
        );
        assert_err(
            "latex",
            "hello #1\n",
            "Error at (line 1, column 7):\nunexpected Tok (line 1, column 7) (Arg 1) \"#1\"\nexpecting end of input\nhello #1\n      ^\n",
        );
        assert_err(
            "latex",
            "{#1}\n",
            "Error at (line 1, column 2):\nunexpected #1\n{#1}\n ^\n",
        );
        assert_ok(
            "latex",
            "\\iffalse\\verb|%\\fi|\\fi ok\n",
            "[ Para [ Code ( \"\" , [] , [] ) \"%\\\\fi\" , Str \"ok\" ] ]\n",
        );
        assert_ok(
            "latex",
            "\\iffalse\\verb|\\fi|\\fi ok\n",
            "[ Para [ Str \"|ok\" ] ]\n",
        );
        assert_ok(
            "latex",
            "\\iffalse\\verb|\\else|yes\\fi ok\n",
            "[ Para [ Str \"|yesok\" ] ]\n",
        );
        assert_ok(
            "latex",
            "\\iffalse\\verb|%|\n\\fi ok\n",
            "[ Para [ Str \"ok\" ] ]\n",
        );
    }

    #[test]
    fn group4_quotes_description_accent_and_number() {
        assert_ok(
            "latex",
            "``outer `inner' isn't''\n",
            "[ Para\n    [ Quoted\n        DoubleQuote\n        [ Str \"outer\"\n        , Space\n        , Quoted SingleQuote [ Str \"inner\" ]\n        , Space\n        , Str \"isn\\8217t\"\n        ]\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "`` `` ``\n",
            "[ Para\n    [ Str \"\\8220\" , Space , Str \"\\8220\" , Space , Str \"\\8220\" ]\n]\n",
        );
        let deep_unclosed = format!("{}\n", "`` ".repeat(25_000));
        let (code, stdout, stderr) = eval("latex", &deep_unclosed, false, false, &[]);
        assert_eq!((code, stderr.as_str()), (0, ""));
        assert!(stdout.starts_with("[ Para\n    [ Str \"\\8220\""));
        assert_eq!(stdout.matches("Str \"\\8220\"").count(), 25_000);

        let deep_closed = format!("{}''\n", "`` ".repeat(25_000));
        let (code, stdout, stderr) = eval("latex", &deep_closed, false, false, &[]);
        assert_eq!((code, stderr.as_str()), (0, ""));
        assert!(stdout.contains("Quoted DoubleQuote"));

        assert_ok(
            "latex",
            "\\begin{description}\\item[\\parencite[5]{k}] d\\end{description}\n",
            "[ DefinitionList\n    [ ( []\n      , [ [ Para\n              [ Span ( \"\" , [] , [] ) [ Str \"k\" ]\n              , Str \"]\"\n              , Space\n              , Str \"d\"\n              ]\n          ]\n        ]\n      )\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "a \\number 5 b\n",
            "[ Para [ Str \"a\" , Space , Str \"b\" ] ]\n",
        );
        assert_ok(
            "latex",
            "a \\number-12 b\n",
            "[ Para [ Str \"a\" , Space , Str \"b\" ] ]\n",
        );
        assert_ok("latex", "\\'{ e}\n", "[ Para [ Str \"e\" ] ]\n");
        assert_ok(
            "latex",
            "\\'{\\textbf{e}}\n",
            "[ Para [ Strong [ Str \"e\" ] ] ]\n",
        );
    }

    #[test]
    fn group4_verbose_info_includes_siunitx_longtable_and_listings() {
        assert_eq!(
            eval("latex", "\\maketitle\n", false, true, &[]),
            (
                0,
                "[]\n".to_string(),
                "[INFO] Skipped '\\maketitle' at line 1 column 11\n".to_string(),
            )
        );
        assert_eq!(
            eval("latex", "\\bibliographystyle{plain}\n", false, true, &[]),
            (
                0,
                "[]\n".to_string(),
                "[INFO] Skipped '\\bibliographystyle{plain}' at line 1 column 26\n".to_string(),
            )
        );
        assert_eq!(
            eval("latex", "\\listoffigures\\listoftables\n", false, true, &[]),
            (
                0,
                "[]\n".to_string(),
                "[INFO] Skipped '\\listoffigures' at line 1 column 15\n[INFO] Skipped '\\listoftables' at line 1 column 28\n".to_string(),
            )
        );
        assert_eq!(
            eval("latex", "a & b\n", false, true, &[]),
            (
                0,
                "[ Para [ Str \"a\" , Space , Str \"&\" , Space , Str \"b\" ] ]\n".to_string(),
                "[INFO] Parsing unescaped '&' at line 1 column 3\n".to_string(),
            )
        );
        assert_eq!(
            eval(
                "latex",
                "\\usepackage{mytestpkg}\n\\mycmd\n",
                false,
                false,
                &[("mytestpkg.sty", "\\newcommand{\\mycmd}{fromsty}\n")],
            ),
            (
                0,
                "[ Para [ Str \"fromsty\" ] ]\n".to_string(),
                String::new()
            )
        );
        assert_eq!(
            eval(
                "latex",
                "a \\input{inc} b\n",
                false,
                false,
                &[("inc.tex", "Included \\emph{text}.\n")],
            ),
            (
                0,
                "[ Para\n    [ Str \"a\"\n    , Space\n    , Str \"Included\"\n    , Space\n    , Emph [ Str \"text\" ]\n    , Str \".\"\n    , SoftBreak\n    , Str \"b\"\n    ]\n]\n"
                    .to_string(),
                String::new(),
            )
        );
        assert_eq!(
            eval(
                "latex",
                "a \\include{inc} b\n",
                false,
                false,
                &[("inc.tex", "Included \\emph{text}.\n")],
            ),
            (
                0,
                "[ Para [ Str \"a\" ]\n, Para\n    [ Str \"Included\"\n    , Space\n    , Emph [ Str \"text\" ]\n    , Str \".\"\n    , SoftBreak\n    , Str \"b\"\n    ]\n]\n"
                    .to_string(),
                String::new(),
            )
        );
        assert_eq!(
            eval(
                "latex",
                "Before\n\\include{inc}\nAfter\n",
                false,
                false,
                &[("inc.tex", "Inside.\n")],
            ),
            (
                0,
                "[ Para [ Str \"Before\" ]\n, Para [ Str \"Inside.\" ]\n, Para [ Str \"After\" ]\n]\n"
                    .to_string(),
                String::new(),
            )
        );
        assert_eq!(
            eval(
                "latex",
                "Before\n\\input{inc}\nAfter\n",
                false,
                false,
                &[("inc.tex", "Inside.\n")],
            ),
            (
                0,
                "[ Para [ Str \"Before\" , SoftBreak , Str \"Inside.\" ]\n, Para [ Str \"After\" ]\n]\n"
                    .to_string(),
                String::new(),
            )
        );
        assert_ok(
            "latex",
            "\\unit{m/s} \\qty{1.23(4)e5}{\\metre} \\qty{1.23 +- 0.04 e5}{\\metre} \\qtyrange{1}{2}{\\metre} \\qtylist[per-mode=symbol]{1;2}{\\metre\\per\\second} \\numlist{1;2}\n",
            "[ Para\n    [ Str \"m/s\"\n    , Space\n    , Str \"1.23\\160\\177\\160\\&0.04\\160\\215\\160\\&10\"\n    , Superscript [ Str \"5\" ]\n    , Str \"\\160m\"\n    , Space\n    , Str \"1.23\\160\\177\\160\\&0.04\\160\\215\\160\\&10\"\n    , Superscript [ Str \"5\" ]\n    , Str \"\\160m\"\n    , Space\n    , Str \"1\\160m\\8211\\&2\\160m\"\n    , Space\n    , Str \"1\\160m/s,\"\n    , Space\n    , Str \"&\"\n    , Space\n    , Str \"2\\160m/s\"\n    , Space\n    , Str \"1,\"\n    , Space\n    , Str \"&\"\n    , Space\n    , Str \"2\"\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\num{1.23(45)} \\num{1.23(0)} \\num{1.2(34)}\n",
            "[ Para\n    [ Str \"1.23\\160\\177\\160.45\"\n    , Space\n    , Str \"1.23\\160\\177\\160\\&0.0\"\n    , Space\n    , Str \"1.2\\160\\177\\160\\&3.4\"\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\begin{longtable}{ll}\nA & B\\\\\n\\endhead\n\\endlastfoot\n1 & 2\\\\\n\\end{longtable}\n",
            "[ Table\n    ( \"\" , [] , [] )\n    (Caption Nothing [])\n    [ ( AlignLeft , ColWidthDefault )\n    , ( AlignLeft , ColWidthDefault )\n    ]\n    (TableHead\n       ( \"\" , [] , [] )\n       [ Row\n           ( \"\" , [] , [] )\n           [ Cell\n               ( \"\" , [] , [] )\n               AlignDefault\n               (RowSpan 1)\n               (ColSpan 1)\n               [ Plain [ Str \"A\" ] ]\n           , Cell\n               ( \"\" , [] , [] )\n               AlignDefault\n               (RowSpan 1)\n               (ColSpan 1)\n               [ Plain [ Str \"B\" ] ]\n           ]\n       ])\n    [ TableBody\n        ( \"\" , [] , [] )\n        (RowHeadColumns 0)\n        []\n        [ Row\n            ( \"\" , [] , [] )\n            [ Cell\n                ( \"\" , [] , [] ) AlignDefault (RowSpan 1) (ColSpan 1) []\n            , Cell\n                ( \"\" , [] , [] )\n                AlignDefault\n                (RowSpan 1)\n                (ColSpan 1)\n                [ Plain [ Str \"2\" ] ]\n            ]\n        ]\n    ]\n    (TableFoot ( \"\" , [] , [] ) [])\n]\n",
        );
        assert_ok(
            "latex+raw_tex",
            "\\begin{longtable}{ll}\nA & B\\\\\n\\endlastfoot\n\\end{longtable}\n",
            "[ Table\n    ( \"\" , [] , [] )\n    (Caption Nothing [])\n    [ ( AlignLeft , ColWidthDefault )\n    , ( AlignLeft , ColWidthDefault )\n    ]\n    (TableHead ( \"\" , [] , [] ) [])\n    [ TableBody\n        ( \"\" , [] , [] )\n        (RowHeadColumns 0)\n        []\n        [ Row\n            ( \"\" , [] , [] )\n            [ Cell\n                ( \"\" , [] , [] )\n                AlignDefault\n                (RowSpan 1)\n                (ColSpan 1)\n                [ Para [ Str \"A\" ] ]\n            , Cell\n                ( \"\" , [] , [] )\n                AlignDefault\n                (RowSpan 1)\n                (ColSpan 1)\n                [ Para [ Str \"B\" ] ]\n            ]\n        , Row\n            ( \"\" , [] , [] )\n            [ Cell\n                ( \"\" , [] , [] )\n                AlignDefault\n                (RowSpan 1)\n                (ColSpan 1)\n                [ RawBlock (Format \"latex\") \"\\\\endlastfoot\" ]\n            , Cell\n                ( \"\" , [] , [] ) AlignDefault (RowSpan 1) (ColSpan 1) []\n            ]\n        ]\n    ]\n    (TableFoot ( \"\" , [] , [] ) [])\n]\n",
        );
        assert_ok(
            "latex",
            "\\begin{lstlisting}[language=Rust]\nfn f() {}\n\\end{lstlisting}\n\\begin{lstlisting}[language={[LaTeX]TeX}]\n\\foo\n\\end{lstlisting}\n\\lstinline[language=Rust]{x} \\lstinline[language={[LaTeX]TeX}]{y} \\lstinline[language=TeX]{z}\n",
            "[ CodeBlock\n    ( \"\" , [ \"Rust\" ] , [ ( \"language\" , \"Rust\" ) ] )\n    \"fn f() {}\"\n, CodeBlock\n    ( \"\"\n    , [ \"[LaTeX]TeX\" ]\n    , [ ( \"language\" , \"[LaTeX]TeX\" ) ]\n    )\n    \"\\\\foo\"\n, Para\n    [ Code ( \"\" , [ \"Rust\" ] , [] ) \"x\"\n    , Space\n    , Code ( \"\" , [ \"[LaTeX]TeX\" ] , [] ) \"y\"\n    , Space\n    , Code ( \"\" , [ \"latex\" ] , [] ) \"z\"\n    ]\n]\n",
        );
    }

    #[test]
    fn closed_issue_spot_checks() {
        assert_ok("latex", "\\;{a}\n", "[]\n");
        assert_err(
            "latex",
            "\\includegraphics[a][b]{x}\n",
            "Error at (line 1, column 20):\nunexpected [\n\\includegraphics[a][b]{x}\n                   ^\n",
        );
        assert_ok(
            "latex",
            "\\footnote%c\n[0]{x}\n",
            "[ Para [ Note [ Para [ Str \"x\" ] ] ] ]\n",
        );
        assert_ok(
            "latex",
            "\\includegraphics[width=+0.5\\linewidth]{a.png}\n",
            "[ Para\n    [ Image\n        ( \"\" , [] , [ ( \"width\" , \"+0.5\\\\linewidth\" ) ] )\n        [ Str \"image\" ]\n        ( \"a.png\" , \"\" )\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\footnotemark[a][b]\n",
            "[ Para [ Str \"\" , Str \"[b]\" ] ]\n",
        );
        assert_ok(
            "latex",
            "\\begin{lstlisting}[a][b]\nc\n\\end{lstlisting}\n",
            "[ CodeBlock ( \"\" , [] , [ ( \"a\" , \"\" ) ] ) \"[b]\\nc\" ]\n",
        );
        assert_ok("latex", "\\item[a][b] x\n", "[ Para [ Str \"x\" ] ]\n");
        assert_ok(
            "latex",
            "\\begin{proof}[a]x\\end{proof}\n",
            "[ Div\n    ( \"\" , [ \"proof\" ] , [] )\n    [ Para\n        [ Emph [ Str \"a.\" ] , Space , Str \"x\" , Str \"\\160\\9723\" ]\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\begin{minipage}\n\n[t]{5cm}x\\end{minipage}\n",
            "[ Div\n    ( \"\" , [ \"minipage\" ] , [] )\n    [ Para\n        [ Str \"[t]\"\n        , Span ( \"\" , [] , [] ) [ Str \"5cm\" ]\n        , Str \"x\"\n        ]\n    ]\n]\n",
        );
        assert_err(
            "latex",
            "\\newcommand{\\m}{\\includegraphics[a][b]{x}}\n\\m\n",
            "Error at (line 2, column 1):\nunexpected Tok (line 2, column 1) (CtrlSeq \"m\") \"\\\\m\"\nexpecting end of input\n\\m\n^\n",
        );
    }

    fn assert_exit(input: &str, expected: (i32, &str, &str)) {
        let (code, stdout, stderr) = eval("latex", input, false, false, &[]);
        assert_eq!(
            (code, stdout.as_str(), stderr.as_str()),
            expected,
            "input: {input:?}"
        );
    }

    /// A definition is not read again when it fails, also as the first
    /// element of an environment.
    #[test]
    fn a_failed_definition_in_an_environment_stops_the_document() {
        assert_err(
            "latex",
            "\\begin{center}\\let[o]{a}\\end{center}\n",
            "Error at (line 1, column 19):\nunexpected [\n\\begin{center}\\let[o]{a}\\end{center}\n                  ^\n",
        );
    }

    /// Pandoc reads the chosen branch of a conditional as an expansion. A
    /// branch and a macro body share one depth limit: the 21st expansion in
    /// a chain stops with the loop error of the macro or the conditional.
    #[test]
    fn conditional_branches_share_the_expansion_depth_limit() {
        let para_x = "[ Para [ Str \"x\" ] ]\n";
        let nested = |open: &str, n: usize| format!("{}x{}\n", open.repeat(n), " \\fi".repeat(n));
        let iftrue = |n: usize| nested("\\iftrue ", n);
        let iffalse = |n: usize| nested("\\iffalse\\else ", n);
        // A macro that expands to `\iftrue`: two expansions for each one.
        let mixed = |n: usize| {
            format!(
                "\\def\\t{{\\iftrue}}{}x{}\n",
                "\\t ".repeat(n),
                " \\fi".repeat(n)
            )
        };
        // The body of a macro: one expansion before the first conditional.
        let in_body = |n: usize| {
            format!(
                "\\def\\b{{{}x{}}}\\b\n",
                "\\iftrue ".repeat(n),
                " \\fi".repeat(n)
            )
        };
        let loop_of = |name: &str| format!("Loop encountered in expanding macro {name}\n");
        assert_exit(&iftrue(20), (0, para_x, ""));
        assert_exit(&iftrue(21), (91, "", &loop_of("iftrue")));
        assert_exit(&iffalse(20), (0, para_x, ""));
        assert_exit(&iffalse(21), (91, "", &loop_of("iffalse")));
        assert_exit(&mixed(10), (0, para_x, ""));
        assert_exit(&mixed(11), (91, "", &loop_of("t")));
        assert_exit(&in_body(19), (0, para_x, ""));
        assert_exit(&in_body(20), (91, "", &loop_of("iftrue")));
        // The `\\fi` of a conditional from a macro body is in the input.
        for (input, text) in [
            ("\\def\\t{\\iffalse}\\t x\\fi y\n", "y"),
            ("\\def\\t{\\iftrue}\\t x\\else z\\fi y\n", "xy"),
            ("\\def\\t{\\iffalse}\\t x\\else z\\fi y\n", "zy"),
        ] {
            assert_exit(input, (0, &format!("[ Para [ Str \"{text}\" ] ]\n"), ""));
        }
        assert_exit(
            &"\\iftrue a\\fi ".repeat(21),
            (0, "[ Para [ Str \"aaaaaaaaaaaaaaaaaaaaa\" ] ]\n", ""),
        );
    }

    /// Pandoc reads an environment as raw TeX when its body fails before
    /// the first element of the body is complete. After that element, the
    /// failure stops the document.
    #[test]
    fn a_failure_in_the_first_element_of_an_environment_reads_it_as_raw() {
        let unclosed = |name: &str| {
            format!(
                "Error at (line 2, column 2):\nunexpected end of input\nexpecting \\end{{{name}}}\n\n ^\n"
            )
        };
        for body in [
            "\\cites[o",
            "\\parbox{a",
            "\\hyperref{}",
            "\\documentclass{a",
        ] {
            assert_err(
                "latex",
                &format!("\\begin{{quote}}{body}\n"),
                &unclosed("quote"),
            );
        }
        assert_err(
            "latex",
            "\\begin{quote}\\begin{center}\\hyperref{}\n",
            &unclosed("quote"),
        );
        for name in [
            "quote", "center", "figure", "minipage", "verse", "proof", "document",
        ] {
            assert_ok(
                "latex",
                &format!("\\begin{{{name}}}\\hyperref{{}}\\end{{{name}}}\n"),
                "[]\n",
            );
        }
        // A line end before the failure is a complete first element.
        assert_err(
            "latex",
            "\\begin{quote}\n}\n\\end{quote}\n",
            "Error at (line 2, column 1):\nunexpected }\nexpecting \\end{quote}\n}\n^\n",
        );
        assert_err(
            "latex",
            "\\begin{quote}\n\\end{word}\n\\end{quote}\n",
            "Error at (line 2, column 11):\nexpecting \\end{quote}\n\\end{word}\n          ^\n",
        );
        for body in [
            "\\emph{x\\hyperref{}}",
            "{\\hyperref{}}",
            "\\hyperref{} x\n",
        ] {
            assert_ok(
                "latex",
                &format!("\\begin{{quote}}{body}\\end{{quote}}\n"),
                "[]\n",
            );
        }
        assert_ok(
            "latex+raw_tex",
            "\\begin{quote}\\hyperref{}\\end{quote}\n",
            "[ RawBlock\n    (Format \"latex\") \"\\\\begin{quote}\\\\hyperref{}\\\\end{quote}\"\n]\n",
        );
        assert_ok(
            "latex",
            "\\begin{quote}\\begin{center}\\hyperref{}\\end{center}x\\end{quote}\n",
            "[ BlockQuote [ Para [ Str \"x\" ] ] ]\n",
        );
        for (input, column) in [
            ("\\begin{quote}x\\hyperref{}\\end{quote}", 26),
            ("\\begin{quote} \\hyperref{}\\end{quote}", 26),
            ("\\begin{quote}[o]\\hyperref{}\\end{quote}", 28),
            ("\\begin{quote}\\label{a}\\hyperref{}\\end{quote}", 34),
            ("\\begin{quote}{x}\\hyperref{}\\end{quote}", 28),
            ("\\begin{figure}[h]\\hyperref{}\\end{figure}", 29),
            // An accent is not read again when it fails.
            ("\\begin{document}\\t{a\\end{document}", 21),
        ] {
            let caret = " ".repeat(column - 1);
            assert_err(
                "latex",
                &format!("{input}\n"),
                &format!(
                    "Error at (line 1, column {column}):\nunexpected \\end\n{input}\n{caret}^\n"
                ),
            );
        }
    }

    #[test]
    fn issue98_metadata_commands() {
        assert_standalone(
            "latex",
            "\\documentclass{beamer}\n\\title{Main}\n\\subtitle{Sub}\n\\begin{document}\n\\maketitle\n\\end{document}\n",
            "Pandoc\n  Meta\n    { unMeta =\n        fromList\n          [ ( \"subtitle\" , MetaInlines [ Str \"Sub\" ] )\n          , ( \"title\" , MetaInlines [ Str \"Main\" ] )\n          ]\n    }\n  []\n",
        );
        assert_standalone(
            "latex",
            "\\subtitle[Short]{Long \\emph{Sub}}\n\\subtitle*{B}\n",
            "Pandoc\n  Meta\n    { unMeta =\n        fromList\n          [ ( \"subtitle\"\n            , MetaList\n                [ MetaInlines\n                    [ Str \"Long\" , Space , Emph [ Str \"Sub\" ] ]\n                , MetaInlines [ Str \"B\" ]\n                ]\n            )\n          ]\n    }\n  []\n",
        );
        assert_standalone(
            "latex",
            "Before \\subtitle{x} after\n",
            "Pandoc\n  Meta\n    { unMeta =\n        fromList [ ( \"subtitle\" , MetaInlines [ Str \"x\" ] ) ]\n    }\n  [ Para [ Str \"Before\" ] , Para [ Str \"after\" ] ]\n",
        );
        assert_standalone(
            "latex",
            "\\title{T}\\subtitle{}\n",
            "Pandoc\n  Meta\n    { unMeta =\n        fromList\n          [ ( \"subtitle\" , MetaInlines [] )\n          , ( \"title\" , MetaInlines [ Str \"T\" ] )\n          ]\n    }\n  []\n",
        );
        assert_standalone(
            "latex",
            "\\documentclass{elsarticle}\n\\begin{document}\n\\begin{frontmatter}\n\\title{T}\n\\author{A}\n\\address{Dept., University}\n\\end{frontmatter}\nBody.\n\\end{document}\n",
            "Pandoc\n  Meta\n    { unMeta =\n        fromList\n          [ ( \"address\"\n            , MetaInlines [ Str \"Dept.,\" , Space , Str \"University\" ]\n            )\n          , ( \"author\" , MetaList [ MetaInlines [ Str \"A\" ] ] )\n          , ( \"title\" , MetaInlines [ Str \"T\" ] )\n          ]\n    }\n  [ Div ( \"\" , [ \"frontmatter\" ] , [] ) []\n  , Para [ Str \"Body.\" ]\n  ]\n",
        );
        assert_standalone(
            "latex",
            "\\address{Line one\\\\Line two}\n\\address[l1]{B}\n",
            "Pandoc\n  Meta\n    { unMeta =\n        fromList\n          [ ( \"address\"\n            , MetaList\n                [ MetaInlines\n                    [ Str \"Line\"\n                    , Space\n                    , Str \"one\"\n                    , LineBreak\n                    , Str \"Line\"\n                    , Space\n                    , Str \"two\"\n                    ]\n                , MetaInlines [ Str \"B\" ]\n                ]\n            )\n          ]\n    }\n  []\n",
        );
        assert_standalone(
            "latex",
            "\\dedication{D}\\publishers{P}\\subject{S}\\titlehead{H}\n\\extratitle{E}\\uppertitleback{U}\\lowertitleback{L}\n",
            "Pandoc\n  Meta\n    { unMeta =\n        fromList\n          [ ( \"dedication\" , MetaInlines [ Str \"D\" ] )\n          , ( \"extratitle\" , MetaInlines [ Str \"E\" ] )\n          , ( \"lowertitleback\" , MetaInlines [ Str \"L\" ] )\n          , ( \"publishers\" , MetaInlines [ Str \"P\" ] )\n          , ( \"subject\" , MetaInlines [ Str \"S\" ] )\n          , ( \"titlehead\" , MetaInlines [ Str \"H\" ] )\n          , ( \"uppertitleback\" , MetaInlines [ Str \"U\" ] )\n          ]\n    }\n  []\n",
        );
    }

    #[test]
    fn issue100_sep_is_a_comma() {
        assert_ok(
            "latex",
            "\\documentclass{elsarticle}\n\\begin{document}\n\\begin{frontmatter}\n\\title{T}\n\\author{A}\n\\address{Dept., University}\n\\begin{keyword}\nalpha \\sep beta\n\\end{keyword}\n\\end{frontmatter}\nBody.\n\\end{document}\n",
            "[ Div\n    ( \"\" , [ \"frontmatter\" ] , [] )\n    [ Div\n        ( \"\" , [ \"keyword\" ] , [] )\n        [ Para [ Str \"alpha\" , Space , Str \",beta\" ] ]\n    ]\n, Para [ Str \"Body.\" ]\n]\n",
        );
        assert_ok("latex", "a\\sep b\n", "[ Para [ Str \"a,b\" ] ]\n");
        assert_ok(
            "latex",
            "\\documentclass{elsarticle}\n\\begin{document}\n\\begin{keyword}\na\\sep\nb\n\\end{keyword}\n\\end{document}\n",
            "[ Div\n    ( \"\" , [ \"keyword\" ] , [] )\n    [ Para [ Str \"a,\" , SoftBreak , Str \"b\" ] ]\n]\n",
        );
        assert_ok(
            "latex",
            "x \\sep{} y\n",
            "[ Para [ Str \"x\" , Space , Str \",\" , Space , Str \"y\" ] ]\n",
        );
        assert_ok(
            "latex",
            "x \\sep{y}\n",
            "[ Para\n    [ Str \"x\"\n    , Space\n    , Str \",\"\n    , Span ( \"\" , [] , [] ) [ Str \"y\" ]\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "a \\sep\\sep b\n",
            "[ Para [ Str \"a\" , Space , Str \",,b\" ] ]\n",
        );
        assert_ok(
            "latex",
            "\\emph{a \\sep b}\n",
            "[ Para [ Emph [ Str \"a\" , Space , Str \",b\" ] ] ]\n",
        );
        assert_ok("latex", "\\sep*\n", "[ Para [ Str \",\" ] ]\n");
        assert_ok("latex+raw_tex", "a\\sep b\n", "[ Para [ Str \"a,b\" ] ]\n");
    }

    #[test]
    fn issue101_label_after_caption_outside_a_float() {
        assert_ok(
            "latex",
            "\\begin{wrapfigure}{r}{0.4\\textwidth}\n\\includegraphics{fig.png}\n\\caption{Cap}\\label{f1}\n\\end{wrapfigure}\n",
            "[ Div\n    ( \"\" , [ \"wrapfigure\" ] , [] )\n    [ Para\n        [ Span ( \"\" , [] , [] ) [ Str \"r\" ]\n        , Span ( \"\" , [] , [] ) [ Str \"0.4\" ]\n        , SoftBreak\n        , Image ( \"\" , [] , [] ) [ Str \"image\" ] ( \"fig.png\" , \"\" )\n        ]\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\begin{wraptable}{r}{3cm}\n\\begin{tabular}{l}a\\end{tabular}\n\\caption{Cap}\\label{t1}\n\\end{wraptable}\n",
            "[ Div\n    ( \"\" , [ \"wraptable\" ] , [] )\n    [ Para\n        [ Span ( \"\" , [] , [] ) [ Str \"r\" ]\n        , Span ( \"\" , [] , [] ) [ Str \"3cm\" ]\n        ]\n    , Table\n        ( \"\" , [] , [] )\n        (Caption Nothing [])\n        [ ( AlignLeft , ColWidthDefault ) ]\n        (TableHead ( \"\" , [] , [] ) [])\n        [ TableBody\n            ( \"\" , [] , [] )\n            (RowHeadColumns 0)\n            []\n            [ Row\n                ( \"\" , [] , [] )\n                [ Cell\n                    ( \"\" , [] , [] )\n                    AlignDefault\n                    (RowSpan 1)\n                    (ColSpan 1)\n                    [ Plain [ Str \"a\" ] ]\n                ]\n            ]\n        ]\n        (TableFoot ( \"\" , [] , [] ) [])\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\begin{wrapfigure}[10]{r}{3cm}\n\\includegraphics{fig.png}\n\\caption{Cap}\n\\label{f1}\n\\end{wrapfigure}\n",
            "[ Div\n    ( \"\" , [ \"wrapfigure\" ] , [] )\n    [ Para\n        [ Span ( \"\" , [] , [] ) [ Str \"r\" ]\n        , Span ( \"\" , [] , [] ) [ Str \"3cm\" ]\n        , SoftBreak\n        , Image ( \"\" , [] , [] ) [ Str \"image\" ] ( \"fig.png\" , \"\" )\n        ]\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\begin{center}\n\\caption{Cap}\\label{c1}\n\\end{center}\n",
            "[ Div ( \"\" , [ \"center\" ] , [] ) [] ]\n",
        );
        assert_ok(
            "latex",
            "\\begin{minipage}{3cm}\n\\caption{Cap}\\label{m1}\n\\end{minipage}\n",
            "[ Div ( \"\" , [ \"minipage\" ] , [] ) [] ]\n",
        );
        assert_ok("latex", "\\caption{Cap}\\label{x1}\n", "[]\n");
        assert_ok(
            "latex",
            "\\begin{quote}\n\\caption{Cap}\\label{q1}\n\\end{quote}\n",
            "[ BlockQuote [] ]\n",
        );
        assert_ok(
            "latex",
            "\\begin{wrapfigure}{r}{3cm}\n\\caption{Cap}\\label{f1}\\label{f2}\n\\end{wrapfigure}\n",
            "[ Div\n    ( \"\" , [ \"wrapfigure\" ] , [] )\n    [ Para\n        [ Span ( \"\" , [] , [] ) [ Str \"r\" ]\n        , Span ( \"\" , [] , [] ) [ Str \"3cm\" ]\n        ]\n    , Para [ Span ( \"f2\" , [] , [ ( \"label\" , \"f2\" ) ] ) [] ]\n    ]\n]\n",
        );
        assert_ok("latex", "\\caption{a}\n\n\\label{x}\n", "[]\n");
        assert_ok(
            "latex",
            "a \\caption{b}\\label{y} c\n",
            "[ Para [ Str \"a\" ] , Para [ Str \"c\" ] ]\n",
        );
        assert_ok(
            "latex",
            "\\begin{center}\n\\caption{a}\n% comment\n\\label{z}\ntext\n\\end{center}\n",
            "[ Div ( \"\" , [ \"center\" ] , [] ) [ Para [ Str \"text\" ] ] ]\n",
        );
        assert_ok(
            "latex",
            "\\caption{a}  \\label*{x}\n",
            "[ Para [ Span ( \"x\" , [] , [ ( \"label\" , \"x\" ) ] ) [] ] ]\n",
        );
    }

    #[test]
    fn issue95_centerline_is_a_paragraph() {
        assert_ok(
            "latex",
            "\\centerline{\\includegraphics{fig.png}}\n",
            "[ Para\n    [ Image ( \"\" , [] , [] ) [ Str \"image\" ] ( \"fig.png\" , \"\" )\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\centerline{hello}\n",
            "[ Para [ Str \"hello\" ] ]\n",
        );
        assert_ok(
            "latex",
            "\\begin{figure}\n\\centerline{\\includegraphics{fig.png}}\n\\caption{Cap}\n\\end{figure}\n",
            "[ Figure\n    ( \"\" , [] , [] )\n    (Caption Nothing [ Plain [ Str \"Cap\" ] ])\n    [ Plain [ Image ( \"\" , [] , [] ) [] ( \"fig.png\" , \"\" ) ] ]\n]\n",
        );
        assert_ok(
            "latex",
            "a \\centerline{b} c\n",
            "[ Para [ Str \"a\" ] , Para [ Str \"b\" ] , Para [ Str \"c\" ] ]\n",
        );
        assert_ok(
            "latex",
            "\\centerline{a \\emph{b} c}\n",
            "[ Para\n    [ Str \"a\" , Space , Emph [ Str \"b\" ] , Space , Str \"c\" ]\n]\n",
        );
        assert_ok("latex", "\\centerline x\n", "[ Para [ Str \"x\" ] ]\n");
        assert_ok("latex", "\\centerline{}\n", "[ Para [] ]\n");
        assert_ok(
            "latex",
            "\\centerline{a}\\centerline{b}\n",
            "[ Para [ Str \"a\" ] , Para [ Str \"b\" ] ]\n",
        );
        assert_ok(
            "latex",
            "para\n\n\\centerline{one}\n\nafter\n",
            "[ Para [ Str \"para\" ]\n, Para [ Str \"one\" ]\n, Para [ Str \"after\" ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\begin{center}\\centerline{x}\\end{center}\n",
            "[ Div ( \"\" , [ \"center\" ] , [] ) [ Para [ Str \"x\" ] ] ]\n",
        );
        assert_ok("latex", "\\centerline*{a}\n", "[ Para [ Str \"a\" ] ]\n");
        assert_ok("latex", "\\centerline[o]{a}\n", "[ Para [ Str \"a\" ] ]\n");
        assert_ok(
            "latex",
            "\\begin{itemize}\\item x \\centerline{y} z\\end{itemize}\n",
            "[ BulletList\n    [ [ Para [ Str \"x\" ] , Para [ Str \"y\" ] , Para [ Str \"z\" ] ]\n    ]\n]\n",
        );
        assert_ok(
            "latex+raw_tex",
            "a \\centerline{b} c\n",
            "[ Para [ Str \"a\" ] , Para [ Str \"b\" ] , Para [ Str \"c\" ] ]\n",
        );
        assert_err(
            "latex",
            "\\centerline{a\n\nb}\n",
            "Error at (line 3, column 1):\nunexpected ()\nb}\n^\n",
        );
    }

    #[test]
    fn issue99_citetext_collects_the_citations() {
        assert_ok(
            "latex",
            "Before \\citetext{see \\citealp{a}} after.\n",
            "[ Para\n    [ Str \"Before\"\n    , Space\n    , Cite\n        [ Citation\n            { citationId = \"a\"\n            , citationPrefix = []\n            , citationSuffix = []\n            , citationMode = NormalCitation\n            , citationNoteNum = 0\n            , citationHash = 0\n            }\n        ]\n        [ RawInline (Format \"latex\") \"\\\\citetext{see \\\\citealp{a}}\"\n        ]\n    , Space\n    , Str \"after.\"\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\citetext{\\citealp{a}}\n",
            "[ Para\n    [ Cite\n        [ Citation\n            { citationId = \"a\"\n            , citationPrefix = []\n            , citationSuffix = []\n            , citationMode = NormalCitation\n            , citationNoteNum = 0\n            , citationHash = 0\n            }\n        ]\n        [ RawInline (Format \"latex\") \"\\\\citetext{\\\\citealp{a}}\" ]\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\citetext{\\citealp{a}; \\citealp{b}}\n",
            "[ Para\n    [ Cite\n        [ Citation\n            { citationId = \"a\"\n            , citationPrefix = []\n            , citationSuffix = []\n            , citationMode = NormalCitation\n            , citationNoteNum = 0\n            , citationHash = 0\n            }\n        , Citation\n            { citationId = \"b\"\n            , citationPrefix = []\n            , citationSuffix = []\n            , citationMode = NormalCitation\n            , citationNoteNum = 0\n            , citationHash = 0\n            }\n        ]\n        [ RawInline\n            (Format \"latex\") \"\\\\citetext{\\\\citealp{a}; \\\\citealp{b}}\"\n        ]\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\citetext{see \\citealp{a,b}}\n",
            "[ Para\n    [ Cite\n        [ Citation\n            { citationId = \"a\"\n            , citationPrefix = []\n            , citationSuffix = []\n            , citationMode = NormalCitation\n            , citationNoteNum = 0\n            , citationHash = 0\n            }\n        , Citation\n            { citationId = \"b\"\n            , citationPrefix = []\n            , citationSuffix = []\n            , citationMode = NormalCitation\n            , citationNoteNum = 0\n            , citationHash = 0\n            }\n        ]\n        [ RawInline\n            (Format \"latex\") \"\\\\citetext{see \\\\citealp{a,b}}\"\n        ]\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\citetext{\\citealp[p.~2]{a}}\n",
            "[ Para\n    [ Cite\n        [ Citation\n            { citationId = \"a\"\n            , citationPrefix = []\n            , citationSuffix = [ Str \"p.\\160\\&2\" ]\n            , citationMode = NormalCitation\n            , citationNoteNum = 0\n            , citationHash = 0\n            }\n        ]\n        [ RawInline\n            (Format \"latex\") \"\\\\citetext{\\\\citealp[p.~2]{a}}\"\n        ]\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\citetext{see \\citealp{a} and \\citealt{b}}\n",
            "[ Para\n    [ Cite\n        [ Citation\n            { citationId = \"a\"\n            , citationPrefix = []\n            , citationSuffix = []\n            , citationMode = NormalCitation\n            , citationNoteNum = 0\n            , citationHash = 0\n            }\n        , Citation\n            { citationId = \"b\"\n            , citationPrefix = []\n            , citationSuffix = []\n            , citationMode = AuthorInText\n            , citationNoteNum = 0\n            , citationHash = 0\n            }\n        ]\n        [ RawInline\n            (Format \"latex\")\n            \"\\\\citetext{see \\\\citealp{a} and \\\\citealt{b}}\"\n        ]\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\citetext{\\citet{a}}\n",
            "[ Para\n    [ Cite\n        [ Citation\n            { citationId = \"a\"\n            , citationPrefix = []\n            , citationSuffix = []\n            , citationMode = NormalCitation\n            , citationNoteNum = 0\n            , citationHash = 0\n            }\n        ]\n        [ RawInline (Format \"latex\") \"\\\\citetext{\\\\citet{a}}\" ]\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\citetext{\\cite{a}}\n",
            "[ Para\n    [ Cite\n        [ Citation\n            { citationId = \"a\"\n            , citationPrefix = []\n            , citationSuffix = []\n            , citationMode = NormalCitation\n            , citationNoteNum = 0\n            , citationHash = 0\n            }\n        ]\n        [ RawInline (Format \"latex\") \"\\\\citetext{\\\\cite{a}}\" ]\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\citetext{see \\emph{x} \\citealp{a}}\n",
            "[ Para\n    [ Cite\n        [ Citation\n            { citationId = \"a\"\n            , citationPrefix = []\n            , citationSuffix = []\n            , citationMode = NormalCitation\n            , citationNoteNum = 0\n            , citationHash = 0\n            }\n        ]\n        [ RawInline\n            (Format \"latex\") \"\\\\citetext{see \\\\emph{x} \\\\citealp{a}}\"\n        ]\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\citetext{\\citealp*{a}}\n",
            "[ Para\n    [ Cite\n        [ Citation\n            { citationId = \"a\"\n            , citationPrefix = []\n            , citationSuffix = []\n            , citationMode = NormalCitation\n            , citationNoteNum = 0\n            , citationHash = 0\n            }\n        ]\n        [ RawInline (Format \"latex\") \"\\\\citetext{\\\\citealp*{a}}\" ]\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\citetext{\\citealp{a} more}\n",
            "[ Para\n    [ Cite\n        [ Citation\n            { citationId = \"a\"\n            , citationPrefix = []\n            , citationSuffix = []\n            , citationMode = NormalCitation\n            , citationNoteNum = 0\n            , citationHash = 0\n            }\n        ]\n        [ RawInline (Format \"latex\") \"\\\\citetext{\\\\citealp{a} more}\"\n        ]\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\citetext{see {x} \\citealp{a}}\n",
            "[ Para\n    [ Cite\n        [ Citation\n            { citationId = \"a\"\n            , citationPrefix = []\n            , citationSuffix = []\n            , citationMode = NormalCitation\n            , citationNoteNum = 0\n            , citationHash = 0\n            }\n        ]\n        [ RawInline\n            (Format \"latex\") \"\\\\citetext{see {x} \\\\citealp{a}}\"\n        ]\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\citetext{\\citet{a} \\citet{b}}\n",
            "[ Para\n    [ Cite\n        [ Citation\n            { citationId = \"a\"\n            , citationPrefix = []\n            , citationSuffix = []\n            , citationMode = NormalCitation\n            , citationNoteNum = 0\n            , citationHash = 0\n            }\n        , Citation\n            { citationId = \"b\"\n            , citationPrefix = []\n            , citationSuffix = []\n            , citationMode = AuthorInText\n            , citationNoteNum = 0\n            , citationHash = 0\n            }\n        ]\n        [ RawInline\n            (Format \"latex\") \"\\\\citetext{\\\\citet{a} \\\\citet{b}}\"\n        ]\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\citetext{\\citep{a} \\citeyear{b}}\n",
            "[ Para\n    [ Cite\n        [ Citation\n            { citationId = \"a\"\n            , citationPrefix = []\n            , citationSuffix = []\n            , citationMode = NormalCitation\n            , citationNoteNum = 0\n            , citationHash = 0\n            }\n        , Citation\n            { citationId = \"b\"\n            , citationPrefix = []\n            , citationSuffix = []\n            , citationMode = SuppressAuthor\n            , citationNoteNum = 0\n            , citationHash = 0\n            }\n        ]\n        [ RawInline\n            (Format \"latex\") \"\\\\citetext{\\\\citep{a} \\\\citeyear{b}}\"\n        ]\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\citetext{\\citealp[see][p.~2]{a}}\n",
            "[ Para\n    [ Cite\n        [ Citation\n            { citationId = \"a\"\n            , citationPrefix = [ Str \"see\" ]\n            , citationSuffix = [ Str \"p.\\160\\&2\" ]\n            , citationMode = NormalCitation\n            , citationNoteNum = 0\n            , citationHash = 0\n            }\n        ]\n        [ RawInline\n            (Format \"latex\") \"\\\\citetext{\\\\citealp[see][p.~2]{a}}\"\n        ]\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\citetext{\\citealp{a}\\citealp{b}}\n",
            "[ Para\n    [ Cite\n        [ Citation\n            { citationId = \"a\"\n            , citationPrefix = []\n            , citationSuffix = []\n            , citationMode = NormalCitation\n            , citationNoteNum = 0\n            , citationHash = 0\n            }\n        , Citation\n            { citationId = \"b\"\n            , citationPrefix = []\n            , citationSuffix = []\n            , citationMode = NormalCitation\n            , citationNoteNum = 0\n            , citationHash = 0\n            }\n        ]\n        [ RawInline\n            (Format \"latex\") \"\\\\citetext{\\\\citealp{a}\\\\citealp{b}}\"\n        ]\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\citetext*{\\citealp{a}}\n",
            "[ Para\n    [ Cite\n        [ Citation\n            { citationId = \"a\"\n            , citationPrefix = []\n            , citationSuffix = []\n            , citationMode = NormalCitation\n            , citationNoteNum = 0\n            , citationHash = 0\n            }\n        ]\n        [ RawInline (Format \"latex\") \"\\\\citetext{\\\\citealp{a}}\" ]\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\citetext{\\citealp{a} %c\n}\n",
            "[ Para\n    [ Cite\n        [ Citation\n            { citationId = \"a\"\n            , citationPrefix = []\n            , citationSuffix = []\n            , citationMode = NormalCitation\n            , citationNoteNum = 0\n            , citationHash = 0\n            }\n        ]\n        [ RawInline (Format \"latex\") \"\\\\citetext{\\\\citealp{a} %c\\n}\"\n        ]\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\citetext{\\citealp{a}}\\citetext{\\citealp{b}}\n",
            "[ Para\n    [ Cite\n        [ Citation\n            { citationId = \"a\"\n            , citationPrefix = []\n            , citationSuffix = []\n            , citationMode = NormalCitation\n            , citationNoteNum = 0\n            , citationHash = 0\n            }\n        ]\n        [ RawInline (Format \"latex\") \"\\\\citetext{\\\\citealp{a}}\" ]\n    , Cite\n        [ Citation\n            { citationId = \"b\"\n            , citationPrefix = []\n            , citationSuffix = []\n            , citationMode = NormalCitation\n            , citationNoteNum = 0\n            , citationHash = 0\n            }\n        ]\n        [ RawInline (Format \"latex\") \"\\\\citetext{\\\\citealp{b}}\" ]\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\citetext{$x$ \\citealp{a}}\n",
            "[ Para\n    [ Cite\n        [ Citation\n            { citationId = \"a\"\n            , citationPrefix = []\n            , citationSuffix = []\n            , citationMode = NormalCitation\n            , citationNoteNum = 0\n            , citationHash = 0\n            }\n        ]\n        [ RawInline (Format \"latex\") \"\\\\citetext{$x$ \\\\citealp{a}}\"\n        ]\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "x \\citetext {\\citealp{a}}\n",
            "[ Para\n    [ Str \"x\"\n    , Space\n    , Cite\n        [ Citation\n            { citationId = \"a\"\n            , citationPrefix = []\n            , citationSuffix = []\n            , citationMode = NormalCitation\n            , citationNoteNum = 0\n            , citationHash = 0\n            }\n        ]\n        [ RawInline (Format \"latex\") \"\\\\citetext{\\\\citealp{a}}\" ]\n    ]\n]\n",
        );
        assert_ok(
            "latex+raw_tex",
            "Before \\citetext{see \\citealp{a}} after.\n",
            "[ Para\n    [ Str \"Before\"\n    , Space\n    , Cite\n        [ Citation\n            { citationId = \"a\"\n            , citationPrefix = []\n            , citationSuffix = []\n            , citationMode = NormalCitation\n            , citationNoteNum = 0\n            , citationHash = 0\n            }\n        ]\n        [ RawInline (Format \"latex\") \"\\\\citetext{see \\\\citealp{a}}\"\n        ]\n    , Space\n    , Str \"after.\"\n    ]\n]\n",
        );
        assert_err(
            "latex",
            "\\citetext{no cite here}\n",
            "Error at (line 1, column 10):\nunexpected {\n\\citetext{no cite here}\n         ^\n",
        );
        assert_err(
            "latex",
            "\\citetext{}\n",
            "Error at (line 1, column 11):\nunexpected }\n\\citetext{}\n          ^\n",
        );
        assert_err(
            "latex",
            "\\citetext x\n",
            "Error at (line 1, column 11):\nunexpected x\n\\citetext x\n          ^\n",
        );
        assert_err(
            "latex",
            "\\citetext[o]{\\citealp{a}}\n",
            "Error at (line 1, column 10):\nunexpected [\n\\citetext[o]{\\citealp{a}}\n         ^\n",
        );
        assert_err(
            "latex",
            "\\citetext{see \\textbf{\\citealp{a}}}\n",
            "Error at (line 1, column 10):\nunexpected {\n\\citetext{see \\textbf{\\citealp{a}}}\n         ^\n",
        );
        assert_err(
            "latex",
            "\\citetext{\\nocite{a}}\n",
            "Error at (line 1, column 10):\nunexpected {\n\\citetext{\\nocite{a}}\n         ^\n",
        );
        assert_err(
            "latex",
            "\\citetext\n",
            "Error at (line 2, column 2):\nunexpected ()\n\n ^\n",
        );
        assert_err(
            "latex",
            "\\citetext{\\citealp{a}\n\nb}\n",
            "Error at (line 3, column 1):\nunexpected ()\nb}\n^\n",
        );
        assert_err(
            "latex",
            "\\citetext{\\citealp{a}\n",
            "Error at (line 2, column 2):\nunexpected ()\n\n ^\n",
        );
    }

    #[test]
    fn issue96_float_caption_before_center() {
        assert_ok(
            "latex",
            "\\documentclass{article}\n\\begin{document}\n\\begin{table}\n\\caption{Cap}\\label{t1}\n\\begin{center}\n\\begin{tabular}{ll}\na & b\n\\end{tabular}\n\\end{center}\n\\end{table}\n\\end{document}\n",
            "[ Div\n    ( \"\" , [ \"center\" ] , [] )\n    [ Table\n        ( \"t1\" , [] , [] )\n        (Caption Nothing [ Plain [ Str \"Cap\" ] ])\n        [ ( AlignLeft , ColWidthDefault )\n        , ( AlignLeft , ColWidthDefault )\n        ]\n        (TableHead ( \"\" , [] , [] ) [])\n        [ TableBody\n            ( \"\" , [] , [] )\n            (RowHeadColumns 0)\n            []\n            [ Row\n                ( \"\" , [] , [] )\n                [ Cell\n                    ( \"\" , [] , [] )\n                    AlignDefault\n                    (RowSpan 1)\n                    (ColSpan 1)\n                    [ Plain [ Str \"a\" ] ]\n                , Cell\n                    ( \"\" , [] , [] )\n                    AlignDefault\n                    (RowSpan 1)\n                    (ColSpan 1)\n                    [ Plain [ Str \"b\" ] ]\n                ]\n            ]\n        ]\n        (TableFoot ( \"\" , [] , [] ) [])\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\documentclass{article}\n\\begin{document}\n\\begin{table}\n\\caption{Cap}\\label{t1}\n\\begin{tabular}{ll}\na & b\n\\end{tabular}\n\\end{table}\n\\end{document}\n",
            "[ Table\n    ( \"t1\" , [] , [] )\n    (Caption Nothing [ Plain [ Str \"Cap\" ] ])\n    [ ( AlignLeft , ColWidthDefault )\n    , ( AlignLeft , ColWidthDefault )\n    ]\n    (TableHead ( \"\" , [] , [] ) [])\n    [ TableBody\n        ( \"\" , [] , [] )\n        (RowHeadColumns 0)\n        []\n        [ Row\n            ( \"\" , [] , [] )\n            [ Cell\n                ( \"\" , [] , [] )\n                AlignDefault\n                (RowSpan 1)\n                (ColSpan 1)\n                [ Plain [ Str \"a\" ] ]\n            , Cell\n                ( \"\" , [] , [] )\n                AlignDefault\n                (RowSpan 1)\n                (ColSpan 1)\n                [ Plain [ Str \"b\" ] ]\n            ]\n        ]\n    ]\n    (TableFoot ( \"\" , [] , [] ) [])\n]\n",
        );
        assert_ok(
            "latex",
            "\\begin{table}\n\\label{t1}\\caption{Cap}\n\\begin{center}\n\\begin{tabular}{ll}\na & b\n\\end{tabular}\n\\end{center}\n\\end{table}\n",
            "[ Para [ Span ( \"t1\" , [] , [ ( \"label\" , \"t1\" ) ] ) [] ]\n, Div\n    ( \"\" , [ \"center\" ] , [] )\n    [ Table\n        ( \"t1\" , [] , [] )\n        (Caption Nothing [ Plain [ Str \"Cap\" ] ])\n        [ ( AlignLeft , ColWidthDefault )\n        , ( AlignLeft , ColWidthDefault )\n        ]\n        (TableHead ( \"\" , [] , [] ) [])\n        [ TableBody\n            ( \"\" , [] , [] )\n            (RowHeadColumns 0)\n            []\n            [ Row\n                ( \"\" , [] , [] )\n                [ Cell\n                    ( \"\" , [] , [] )\n                    AlignDefault\n                    (RowSpan 1)\n                    (ColSpan 1)\n                    [ Plain [ Str \"a\" ] ]\n                , Cell\n                    ( \"\" , [] , [] )\n                    AlignDefault\n                    (RowSpan 1)\n                    (ColSpan 1)\n                    [ Plain [ Str \"b\" ] ]\n                ]\n            ]\n        ]\n        (TableFoot ( \"\" , [] , [] ) [])\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\begin{table}\n\\begin{center}\n\\caption{Cap}\\label{t1}\n\\begin{tabular}{ll}\na & b\n\\end{tabular}\n\\end{center}\n\\end{table}\n",
            "[ Div\n    ( \"\" , [ \"center\" ] , [] )\n    [ Table\n        ( \"t1\" , [] , [] )\n        (Caption Nothing [ Plain [ Str \"Cap\" ] ])\n        [ ( AlignLeft , ColWidthDefault )\n        , ( AlignLeft , ColWidthDefault )\n        ]\n        (TableHead ( \"\" , [] , [] ) [])\n        [ TableBody\n            ( \"\" , [] , [] )\n            (RowHeadColumns 0)\n            []\n            [ Row\n                ( \"\" , [] , [] )\n                [ Cell\n                    ( \"\" , [] , [] )\n                    AlignDefault\n                    (RowSpan 1)\n                    (ColSpan 1)\n                    [ Plain [ Str \"a\" ] ]\n                , Cell\n                    ( \"\" , [] , [] )\n                    AlignDefault\n                    (RowSpan 1)\n                    (ColSpan 1)\n                    [ Plain [ Str \"b\" ] ]\n                ]\n            ]\n        ]\n        (TableFoot ( \"\" , [] , [] ) [])\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\begin{table*}\n\\caption{Cap}\\label{t1}\n\\begin{center}\n\\begin{tabular}{ll}\na & b\n\\end{tabular}\n\\end{center}\n\\end{table*}\n",
            "[ Div\n    ( \"\" , [ \"table*\" ] , [] )\n    [ Div\n        ( \"\" , [ \"center\" ] , [] )\n        [ Table\n            ( \"\" , [] , [] )\n            (Caption Nothing [])\n            [ ( AlignLeft , ColWidthDefault )\n            , ( AlignLeft , ColWidthDefault )\n            ]\n            (TableHead ( \"\" , [] , [] ) [])\n            [ TableBody\n                ( \"\" , [] , [] )\n                (RowHeadColumns 0)\n                []\n                [ Row\n                    ( \"\" , [] , [] )\n                    [ Cell\n                        ( \"\" , [] , [] )\n                        AlignDefault\n                        (RowSpan 1)\n                        (ColSpan 1)\n                        [ Plain [ Str \"a\" ] ]\n                    , Cell\n                        ( \"\" , [] , [] )\n                        AlignDefault\n                        (RowSpan 1)\n                        (ColSpan 1)\n                        [ Plain [ Str \"b\" ] ]\n                    ]\n                ]\n            ]\n            (TableFoot ( \"\" , [] , [] ) [])\n        ]\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\begin{table}\n\\caption{Cap}\n\\label{t1}\n\\begin{center}\n\\begin{tabular}{ll}\na & b\n\\end{tabular}\n\\end{center}\n\\end{table}\n",
            "[ Div\n    ( \"\" , [ \"center\" ] , [] )\n    [ Table\n        ( \"t1\" , [] , [] )\n        (Caption Nothing [ Plain [ Str \"Cap\" ] ])\n        [ ( AlignLeft , ColWidthDefault )\n        , ( AlignLeft , ColWidthDefault )\n        ]\n        (TableHead ( \"\" , [] , [] ) [])\n        [ TableBody\n            ( \"\" , [] , [] )\n            (RowHeadColumns 0)\n            []\n            [ Row\n                ( \"\" , [] , [] )\n                [ Cell\n                    ( \"\" , [] , [] )\n                    AlignDefault\n                    (RowSpan 1)\n                    (ColSpan 1)\n                    [ Plain [ Str \"a\" ] ]\n                , Cell\n                    ( \"\" , [] , [] )\n                    AlignDefault\n                    (RowSpan 1)\n                    (ColSpan 1)\n                    [ Plain [ Str \"b\" ] ]\n                ]\n            ]\n        ]\n        (TableFoot ( \"\" , [] , [] ) [])\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\caption{Cap}\\label{t1}\nx\n",
            "[ Para [ Str \"x\" ] ]\n",
        );
        assert_ok(
            "latex",
            "\\caption{Cap}\\label{t1}\n\nx\n",
            "[ Para [ Str \"x\" ] ]\n",
        );
        assert_ok(
            "latex",
            "\\begin{foo}\n\\caption{Cap}\\label{t1}\nx\n\\end{foo}\n",
            "[ Div ( \"\" , [ \"foo\" ] , [] ) [ Para [ Str \"x\" ] ] ]\n",
        );
    }

    #[test]
    fn def_parameter_text_matches_whole_words() {
        let cases = [
            ("\\def\\a b{X}\\a b\n", "[ Para [ Str \"X\" ] ]\n"),
            ("\\def\\a b{X}\\a c\n", "[ Para [ Str \"c\" ] ]\n"),
            ("\\def\\a b{(\\a)}\\a b\n", "[ Para [ Str \"()\" ] ]\n"),
            (
                "\\def\\a#1end{(#1)}\\a x end z\n",
                "[ Para [ Str \"(x\" , Space , Str \")\" , Space , Str \"z\" ] ]\n",
            ),
            (
                "\\def\\a#1b{(#1)}\\a xyb z\n",
                "[ Para [ Str \"xyb\" , Space , Str \"z\" ] ]\n",
            ),
            (
                "\\def\\a#1.b{(#1)}\\a x.b y\n",
                "[ Para [ Str \"(x)\" , Space , Str \"y\" ] ]\n",
            ),
            ("\\def\\a b#1{(#1)}\\a b{y}\n", "[ Para [ Str \"(y)\" ] ]\n"),
            (
                "\\def\\a#1#2b{(#1/#2)}\\a xyz b w\n",
                "[ Para [ Str \"(x/yz\" , Space , Str \")\" , Space , Str \"w\" ] ]\n",
            ),
        ];
        for (input, expected) in cases {
            assert_ok("latex", input, expected);
        }
    }

    /// A package file shares its definitions and drops its content. It stops
    /// at the first item that fails, with a warning.
    #[test]
    fn a_package_file_keeps_definitions_up_to_its_first_failure() {
        type Files = &'static [(&'static str, &'static str)];
        let main = "\\usepackage{x}\n\\xa\\xb\n";
        let cases: [(Files, &str, &str); 4] = [
            (
                &[("x.sty", "\\def\\xa{A}\n\\textbf{drop}\n\\def\\xb{B}\n")],
                "[ Para [ Str \"AB\" ] ]\n",
                "",
            ),
            (
                &[("x.sty", "\\def\\xa{A}\nab}\n\\def\\xb{B}\n")],
                "[ Para [ Str \"A\" ] ]\n",
                "[WARNING] Parsing include file x failed at x.sty line 2 column 3\n",
            ),
            (
                &[
                    ("x.sty", "\\usepackage{y}\n\\def\\xa{A}\n"),
                    ("y.sty", "\\def\\xb{B}\nq}\n"),
                ],
                "[ Para [ Str \"AB\" ] ]\n",
                "[WARNING] Parsing include file y failed at y.sty line 2 column 2\n",
            ),
            (
                &[(
                    "x.sty",
                    "\\def\\xa{A}\n\\newcommand{\\xa}{B}\n\\def\\xb{B}\n",
                )],
                "[ Para [ Str \"AB\" ] ]\n",
                "[WARNING] Macro '\\xa' already defined, ignoring at x.sty line 2 column 1\n",
            ),
        ];
        for (files, native, stderr) in cases {
            let result = eval("latex", main, false, false, files);
            assert_eq!(
                result,
                (0, native.into(), stderr.into()),
                "files: {files:?}"
            );
        }
        let result = eval(
            "latex",
            "\\usepackage[opt]{x,y}\n\\xa\\xb\n",
            false,
            false,
            &[("x.sty", "\\def\\xa{A}\n"), ("y.sty", "\\def\\xb{B}\n")],
        );
        assert_eq!(
            result,
            (0, "[ Para [ Str \"AB\" ] ]\n".into(), String::new())
        );
    }

    #[test]
    fn messages_in_an_included_file_name_that_file() {
        let result = eval(
            "latex",
            "a\n\\input{inc}\n",
            false,
            false,
            &[("inc.tex", "b\n\\end{foo}\n")],
        );
        assert_eq!(
            result,
            (
                64,
                String::new(),
                "Error at \"inc.tex\" (line 2, column 1):\nunexpected Tok \"inc.tex\" (line 2, column 1) (CtrlSeq \"end\") \"\\\\end\"\nexpecting end of input\n".into()
            )
        );
        let (code, _, stderr) = eval(
            "latex",
            "a\n\\input{inc}\n",
            false,
            true,
            &[("inc.tex", "b\n  \\foo\n")],
        );
        assert_eq!(
            (code, stderr.as_str()),
            (0, "[INFO] Skipped '\\foo' at inc.tex line 2 column 7\n")
        );
    }

    /// A definition body and a token argument count only `{` and `}` as
    /// braces. There, a group word such as `\begingroup` is one token. The parser
    /// reads a group word as a brace, and ignores it when it has no pair.
    #[test]
    fn group_words_are_braces_only_to_the_parser() {
        let cases = [
            (
                "\\def\\m{\\begingroup}\\def\\l{L}\\l y\n",
                "[ Para [ Str \"Ly\" ] ]\n",
            ),
            ("\\def\\m{\\endgroup}\\m x\n", "[ Para [ Str \"x\" ] ]\n"),
            (
                "\\def\\m#1{(#1)}\\m\\begingroup ab\\endgroup\n",
                "[ Para [ Str \"(\" , Span ( \"\" , [] , [] ) [ Str \")ab\" ] ] ]\n",
            ),
            (
                "\\AtBeginDocument{a\\begingroup b}c\n",
                "[ Para [ Str \"c\" ] ]\n",
            ),
            ("\\begingroup x\n", "[ Para [ Str \"x\" ] ]\n"),
            ("a\\begingroup b\n", "[ Para [ Str \"ab\" ] ]\n"),
            ("a\\begingroup\\def\\x{B}\\x\n", "[ Para [ Str \"aB\" ] ]\n"),
            ("x\\endgroup y\n", "[ Para [ Str \"xy\" ] ]\n"),
            (
                "\\textbf\\begingroup x\\endgroup y\n",
                "[ Para [ Strong [ Str \"x\" ] , Str \"y\" ] ]\n",
            ),
        ];
        for (input, expected) in cases {
            assert_ok("latex", input, expected);
        }
        let main = "\\usepackage{x}\n\\xa\\xb\n";
        let packages = [
            ("\\def\\xa{A}\n\\endgroup\n\\def\\xb{B}\n", "AB", ""),
            ("\\def\\xa{A}\n\\begingroup\n\\def\\xb{B}\n", "AB", ""),
            (
                "\\def\\xa{A}\n\\AtBeginDocument{\\def\\m{\\begingroup}}\n}\n\\def\\xb{B}\n",
                "A",
                "[WARNING] Parsing include file x failed at x.sty line 3 column 1\n",
            ),
        ];
        for (package, text, stderr) in packages {
            let native = format!("[ Para [ Str \"{text}\" ] ]\n");
            let result = eval("latex", main, false, false, &[("x.sty", package)]);
            assert_eq!(result, (0, native, stderr.into()), "package: {package:?}");
        }
    }

    /// A braced definition name is one control sequence, and `@` is not a
    /// letter of it. The parameter text of `\def` does not go past the end
    /// of the line.
    #[test]
    fn definition_names_stop_at_their_first_token() {
        let cases = [
            (
                "\\newcommand{\\@LN}[2]{}z\n",
                "Error at (line 1, column 15):\nunexpected LN\n\\newcommand{\\@LN}[2]{}z\n              ^\n",
            ),
            (
                "\\newcommand{\\xa@}{A}z\n",
                "Error at (line 1, column 16):\nunexpected @\n\\newcommand{\\xa@}{A}z\n               ^\n",
            ),
            (
                "\\def\\xc\n{A}\\xc\n",
                "Error at (line 1, column 8):\nunexpected \n\n\\def\\xc\n       ^\n",
            ),
            (
                "\\def\\xc %\n{A}\\xc\n",
                "Error at (line 1, column 9):\nunexpected %\n\\def\\xc %\n        ^\n",
            ),
        ];
        for (input, stderr) in cases {
            assert_err("latex", input, stderr);
        }
    }

    /// A package that stops the document fails the `\usepackage` item of
    /// the package that loads it. In the preamble of the document, it
    /// drops each of its definitions without a message.
    #[test]
    fn a_failed_package_fails_its_usepackage_item() {
        let nested = eval(
            "latex",
            "\\usepackage{x}\n\\xa\\xb\n",
            false,
            false,
            &[
                ("x.sty", "\\def\\xa{A}\n\\usepackage{y}\n\\def\\xb{B}\n"),
                ("y.sty", "\\def\\xc\n"),
            ],
        );
        assert_eq!(
            nested,
            (
                0,
                "[ Para [ Str \"A\" ] ]\n".into(),
                "[WARNING] Parsing include file x failed at x.sty line 2 column 1\n".into()
            )
        );
        let preamble = eval(
            "latex",
            "\\documentclass{article}\n\\usepackage{x}\n\\begin{document}\n\\xa\\xb\n\\end{document}\n",
            false,
            false,
            &[(
                "x.sty",
                "\\def\\xa{A}\n\\newcommand{\\@LN}[2]{}\n\\def\\xb{B}\n",
            )],
        );
        assert_eq!(preamble, (0, "[]\n".into(), String::new()));
        let unclosed = [
            ("\\def\\y{", 8),
            ("\\newcommand{\\y}{", 17),
            ("\\newcommand\\y{", 15),
        ];
        for (definition, column) in unclosed {
            let file = [("p1.sty", &*format!("\\def\\ok{{OK}}\n{definition}"))];
            assert_eq!(
                eval("latex", "\\usepackage{p1}\nx\\ok\n", false, false, &file),
                (
                    64,
                    String::new(),
                    format!(
                        "Error at \"p1.sty\" (line 2, column {column}):\nunexpected end of input\n"
                    )
                ),
                "{definition}"
            );
            assert_eq!(
                eval(
                    "latex",
                    "\\documentclass{article}\n\\usepackage{p1}\n\\begin{document}\nx\\ok\n\\end{document}\n",
                    false,
                    false,
                    &file,
                ),
                (0, "[ Para [ Str \"x\" ] ]\n".into(), String::new()),
                "{definition}"
            );
        }
    }

    /// A definition stops at the first token that cannot start its name,
    /// and at the end of the input before its name, body or target. In a
    /// package file, Pandoc skips an xparse definition that fails.
    #[test]
    fn a_definition_stops_where_pandoc_stops() {
        #[rustfmt::skip]
        let package = [
            ("\\def", (64, "", "Error at \"p1.sty\" (line 2, column 5):\nunexpected end of input\n")),
            ("\\def\n", (64, "", "Error at \"p1.sty\" (line 2, column 5):\nunexpected \n\n")),
            ("\\def\\y", (64, "", "Error at \"p1.sty\" (line 2, column 7):\nunexpected end of input\n")),
            ("\\gdef %x\n\\y{b}", (64, "", "Error at \"p1.sty\" (line 2, column 7):\nunexpected %x\n")),
            ("\\let\\y", (64, "", "Error at \"p1.sty\" (line 2, column 7):\nunexpected end of input\n")),
            ("\\let\\y=", (64, "", "Error at \"p1.sty\" (line 2, column 8):\nunexpected end of input\n")),
            ("\\global", (64, "", "Error at \"p1.sty\" (line 2, column 8):\nunexpected end of input\n")),
            ("\\global\\def", (64, "", "Error at \"p1.sty\" (line 2, column 12):\nunexpected end of input\n")),
            ("\\newcommand{\\y", (64, "", "Error at \"p1.sty\" (line 2, column 15):\nunexpected end of input\n")),
            ("\\newcommand{\\y}", (64, "", "Error at \"p1.sty\" (line 2, column 16):\nunexpected end of input\n")),
            ("\\newcommand{\\y}[1][d]", (64, "", "Error at \"p1.sty\" (line 2, column 22):\nunexpected end of input\n")),
            ("\\DeclareRobustCommand{\\y}", (64, "", "Error at \"p1.sty\" (line 2, column 26):\nunexpected end of input\n")),
            ("\\newenvironment{e}", (64, "", "Error at \"p1.sty\" (line 2, column 19):\nunexpected end of input\n")),
            ("\\newenvironment{e}[1", (0, "[ Para [ Str \"xOK\" ] ]\n", "")),
            ("\\NewDocumentCommand{\\y}", (0, "[ Para [ Str \"xOK\" ] ]\n", "")),
            ("\\NewDocumentCommand{\\y}{m}{b#1", (0, "[ Para [ Str \"xOK\" ] ]\n", "[WARNING] Parsing include file p1 failed at p1.sty line 2 column 1\n")),
            ("A\\NewDocumentCommand \\y{m}{b#1", (0, "[ Para [ Str \"xOK\" ] ]\n", "[WARNING] Parsing include file p1 failed at p1.sty line 2 column 22\n")),
            ("\\newcommand{\\y}\n\n", (64, "", "Error at \"p1.sty\" (line 3, column 2):\nunexpected end of input\n")),
            ("\\newcommand{\\y}\n  \n  \n", (64, "", "Error at \"p1.sty\" (line 4, column 4):\nunexpected end of input\n")),
            ("\\let\\y= %c\n", (64, "", "Error at \"p1.sty\" (line 2, column 12):\nunexpected end of input\n")),
        ];
        for (definition, (code, stdout, stderr)) in package {
            let file = [("p1.sty", &*format!("\\def\\ok{{OK}}\n{definition}"))];
            assert_eq!(
                eval("latex", "\\usepackage{p1}\nx\\ok\n", false, false, &file),
                (code, stdout.into(), stderr.into()),
                "{definition:?}"
            );
        }
        #[rustfmt::skip]
        let document = [
            ("a\\def\n\\y{b} c\\y\n", (64, "", "Error at (line 1, column 6):\nunexpected \n\na\\def\n     ^\n")),
            ("a\\newcommand %\n\\y{b} c\\y\n", (64, "", "Error at (line 1, column 14):\nunexpected %\na\\newcommand %\n             ^\n")),
            ("a\\newcommand{\\y\n}{b} c\\y\n", (0, "[ Para [ Str \"a\" , Space , Str \"cb\" ] ]\n", "")),
            ("a\\newcommand{\\y}\n", (64, "", "Error at (line 2, column 2):\nunexpected end of input\n\n ^\n")),
            ("a\\newcommand{\\y}[1]\n", (64, "", "Error at (line 2, column 2):\nunexpected end of input\n\n ^\n")),
            ("a\\let\\y=\n", (64, "", "Error at (line 2, column 2):\nunexpected end of input\n\n ^\n")),
            ("a\\newcommand{\\y}[1{b} c\\y\n", (0, "[ Para\n    [ Str \"a1\"\n    , Span ( \"\" , [] , [] ) [ Str \"b\" ]\n    , Space\n    , Str \"c[\"\n    ]\n]\n", "")),
            ("a\\newenvironment{e}[1{b}{c}\\begin{e}x\\end{e}\n", (0, "[ Para\n    [ Str \"a\"\n    , Span ( \"\" , [] , [] ) [ Str \"b\" ]\n    , Span ( \"\" , [] , [] ) [ Str \"c\" ]\n    , Span ( \"\" , [] , [] ) [ Str \"[x1\" ]\n    ]\n]\n", "")),
            ("a\\let\\y\n\\textbf c\\y{d}\n", (0, "[ Para [ Str \"ac\" , Strong [ Str \"d\" ] ] ]\n", "")),
            ("a\\NewDocumentCommand{\\y\n", (64, "", "Error at (line 2, column 2):\nunexpected end of input\n\n ^\n")),
            ("a\\global\n", (64, "", "Error at (line 1, column 9):\nunexpected \n\na\\global\n        ^\n")),
            ("a\\newcommand{\\y\n", (64, "", "Error at (line 2, column 2):\nunexpected end of input\n\n ^\n")),
            ("a\\newcommand{\n", (64, "", "Error at (line 2, column 2):\nunexpected end of input\n\n ^\n")),
            ("a\\newcommand{\\y}\n\n{b} c\\y\n", (0, "[ Para [ Str \"a\" , Space , Str \"cb\" ] ]\n", "")),
            ("a\\let\\y=\n\n\\textbf c\\y{d}\n", (0, "[ Para [ Str \"ac\" , Strong [ Str \"d\" ] ] ]\n", "")),
        ];
        for (input, expected) in document {
            assert_exit(input, expected);
        }
    }

    #[test]
    fn an_error_from_a_macro_in_an_included_file_names_that_file() {
        let result = eval(
            "latex",
            "a\n\\input{inc}\n",
            false,
            false,
            &[("inc.tex", "\\def\\m{\\global\\xx}\nb\n\\m\n")],
        );
        assert_eq!(
            result,
            (
                64,
                String::new(),
                "Error at \"inc.tex\" (line 3, column 1):\nunexpected \\xx\n".into()
            )
        );
    }

    /// The glue of `\hskip` and `\vskip`: a length with an optional unit in
    /// the same word or a control word after it, then `plus` and `minus`
    /// clauses. A clause that is not glue stays in the text.
    #[test]
    fn skip_glue_reads_lengths_as_pandoc_does() {
        let cases = [
            (
                "a\\hskip-0,75cm x\n",
                "[ Para [ Str \"a,75cm\" , Space , Str \"x\" ] ]\n",
            ),
            (
                "a\\hskip3 pt x\n",
                "[ Para [ Str \"a\" , Space , Str \"pt\" , Space , Str \"x\" ] ]\n",
            ),
            (
                "a\\vskip3 x\n",
                "[ Para [ Str \"a\" , Space , Str \"x\" ] ]\n",
            ),
            (
                "a\\hskip3.em x\n",
                "[ Para [ Str \"a\" , Space , Str \"x\" ] ]\n",
            ),
            (
                "a\\hskip-.em x\n",
                "[ Para [ Str \"a\" , Space , Str \"x\" ] ]\n",
            ),
            (
                "a\\hskip3. em x\n",
                "[ Para [ Str \"a.\" , Space , Str \"em\" , Space , Str \"x\" ] ]\n",
            ),
            (
                "a\\hskip -.5\\baselineskip x\n",
                "[ Para [ Str \"ax\" ] ]\n",
            ),
            (
                "a\\hskip3 \\relax x\n",
                "[ Para [ Str \"a\" , Space , Str \"x\" ] ]\n",
            ),
            (
                "a\\hskip3pt plus x\n",
                "[ Para [ Str \"a\" , Space , Str \"plus\" , Space , Str \"x\" ] ]\n",
            ),
            (
                "a\\hskip3pt plus 1fil x\n",
                "[ Para\n    [ Str \"a\"\n    , Space\n    , Str \"plus\"\n    , Space\n    , Str \"1fil\"\n    , Space\n    , Str \"x\"\n    ]\n]\n",
            ),
            (
                "a\\hskip3pt plus 1pt minus 2pt plus 3pt x\n",
                "[ Para [ Str \"a\" , Space , Str \"x\" ] ]\n",
            ),
        ];
        for (input, expected) in cases {
            assert_ok("latex", input, expected);
        }
        let errors = [
            (
                "a\\hskip3cmx y\n",
                "Error at (line 1, column 12):\nunexpected  \na\\hskip3cmx y\n           ^\n",
            ),
            (
                "a\\hskip3.5x y\n",
                "Error at (line 1, column 8):\nunexpected 3\na\\hskip3.5x y\n       ^\n",
            ),
            (
                "a\\hskip. y\n",
                "Error at (line 1, column 9):\nunexpected  \na\\hskip. y\n        ^\n",
            ),
            (
                "a\\hskip+3pt y\n",
                "Error at (line 1, column 8):\nunexpected +\na\\hskip+3pt y\n       ^\n",
            ),
        ];
        for (input, stderr) in errors {
            assert_err("latex", input, stderr);
        }
    }

    #[test]
    fn graphics_options_are_a_key_value_list() {
        let image = "[ Para\n    [ Str \"x\"\n    , Space\n    , Image ( \"\" , [] , [] ) [ Str \"image\" ] ( \"a\" , \"\" )\n    ]\n]\n";
        for options in ["a b=1,c-d_e=x{,}y, ", "%c\na=1,", "a=1\n\nb", "a=\n\nb"] {
            assert_ok(
                "latex",
                &format!("x \\includegraphics[{options}]{{a}}\n"),
                image,
            );
        }
        let cases = [
            (
                "a=1,, b",
                "Error at (line 1, column 24):\nunexpected ,\nx \\includegraphics[a=1,, b]{a}\n                       ^\n",
            ),
            (
                " ",
                "Error at (line 1, column 21):\nunexpected ]\nx \\includegraphics[ ]{a}\n                    ^\n",
            ),
            (
                "a.b=1",
                "Error at (line 1, column 21):\nunexpected .\nx \\includegraphics[a.b=1]{a}\n                    ^\n",
            ),
            (
                "{a},b",
                "Error at (line 1, column 20):\nunexpected {\nx \\includegraphics[{a},b]{a}\n                   ^\n",
            ),
            (
                "a=,b",
                "Error at (line 1, column 22):\nunexpected ,\nx \\includegraphics[a=,b]{a}\n                     ^\n",
            ),
            (
                "a=1, %x\n,b",
                "Error at (line 2, column 1):\nunexpected ,\n,b]{a}\n^\n",
            ),
            (
                "a=}",
                "Error at (line 1, column 22):\nunexpected }\nx \\includegraphics[a=}]{a}\n                     ^\n",
            ),
        ];
        for (options, expected) in cases {
            assert_err(
                "latex",
                &format!("x \\includegraphics[{options}]{{a}}\n"),
                expected,
            );
        }
        #[rustfmt::skip]
        let ends = [
            ("x \\includegraphics[=x]{a}\n", (64, "", "Error at (line 1, column 21):\nunexpected Tok (line 1, column 20) Symbol \"=\"\nx \\includegraphics[=x]{a}\n                    ^\n")),
            ("x \\includegraphics[a=1,\n =x]{a}\n", (64, "", "Error at (line 2, column 3):\nunexpected Tok (line 2, column 2) Symbol \"=\"\n =x]{a}\n  ^\n")),
            ("x \\includegraphics[a={x}{y}]{a}\n", (64, "", "Error at (line 1, column 25):\nunexpected {\nx \\includegraphics[a={x}{y}]{a}\n                        ^\n")),
            ("x \\includegraphics[a={x} y{z}]{a}\n", (64, "", "Error at (line 1, column 27):\nunexpected {\nx \\includegraphics[a={x} y{z}]{a}\n                          ^\n")),
            ("x \\includegraphics[a\n", (64, "", "Error at (line 2, column 2):\nunexpected ()\n\n ^\n")),
            ("x \\includegraphics[a={x}y\n", (64, "", "Error at (line 2, column 2):\nunexpected ()\n\n ^\n")),
            ("x \\includegraphics[a=1\n", (64, "", "Error at (line 2, column 2):\nunexpected end of input\n\n ^\n")),
            ("x \\includegraphics[a=b {x}\n", (64, "", "Error at (line 2, column 2):\nunexpected end of input\n\n ^\n")),
            ("x \\includegraphics[a={x]]{a}\n", (64, "", "Error at (line 2, column 2):\nunexpected end of input\n\n ^\n")),
            ("x \\includegraphics[]{a\n", (64, "", "Error at (line 2, column 2):\nunexpected end of input\n\n ^\n")),
            ("x \\includegraphics{{a}\n", (64, "", "Error at (line 2, column 2):\nunexpected end of input\n\n ^\n")),
            ("x \\includegraphics[a\n\nb=1]{a}\n", (64, "", "Error at (line 3, column 1):\nunexpected ()\nb=1]{a}\n^\n")),
            ("x \\includegraphics[a={x}\n\n]{a}\n", (64, "", "Error at (line 3, column 1):\nunexpected ()\n]{a}\n^\n")),
            ("x \\includegraphics[a=1\n\n,=x]{a}\n", (64, "", "Error at (line 3, column 3):\nunexpected Tok (line 3, column 2) Symbol \"=\"\n,=x]{a}\n  ^\n")),
            ("x \\includegraphics[a\n\n", (64, "", "Error at (line 3, column 1):\nunexpected ()\n\n^\n")),
            ("x \\includegraphics[a=1\n\n", (64, "", "Error at (line 3, column 2):\nunexpected end of input\n\n ^\n")),
            ("x \\includegraphics[a", (64, "", "Error at (line 2, column 2):\nunexpected ()\n\n ^\n")),
        ];
        for (input, expected) in ends {
            assert_exit(input, expected);
        }
    }

    #[test]
    fn a_failed_item_of_the_preamble_is_skipped() {
        let cases = [
            (
                "\\documentclass{article}\n\\newcolumntype{P}[1]{p{#1}}\n\\textbf{#1}\\def\\q{Q}\nx\\end{align}y {a\\end{align}b}\n\\begin{document}\nz\\q\n\\end{document}\n",
                "[ Para [ Str \"zQ\" ] ]\n",
            ),
            (
                "\\documentclass{article}\n$x\n\\begin{document}\nx\n\\end{document}\n",
                "[ Para [ Str \"x\" ] ]\n",
            ),
            ("\\documentclass{article}\n$x\n", "[]\n"),
            (
                "\\documentclass{article}\n{\\gdef\\q{Q}\\end{x}}\n\\begin{document}\nx\\q\n\\end{document}\n",
                "[ Para [ Str \"x\" ] ]\n",
            ),
            (
                "\\documentclass{article}\n\\begingroup\\def\\q{Q}\n\\begin{document}\nx\\q\n\\end{document}\\endgroup\n",
                "[ Para [ Str \"x\" ] ]\n",
            ),
            (
                "\\documentclass{article}\n\\begingroup x\n\\endinput\n",
                "[]\n",
            ),
        ];
        for (input, expected) in cases {
            assert_ok("latex", input, expected);
        }
        assert_err(
            "latex",
            "\\documentclass{article}\n{\\def\\q{Q}\n\\begin{document}\nx\\q\n\\end{document}\n",
            "Error at (line 6, column 2):\nunexpected end of input\n\n ^\n",
        );
    }

    #[test]
    fn bar_is_a_vertical_bar_without_an_argument() {
        let span = "[ Para\n    [ Str \"|\"\n    , Span ( \"\" , [] , [] ) [ Str \"L\" ]\n    , Space\n    , Str \"x\"\n    ]\n]\n";
        assert_ok("latex", "\\bar{L} x\n", span);
        assert_ok("latex", "\\bar*{L} x\n", span);
        assert_ok("latex", "a\\bar b\n", "[ Para [ Str \"a|b\" ] ]\n");
        assert_ok(
            "latex",
            "\\bar{L} x a\\bar b \\bar*{L}\n",
            "[ Para\n    [ Str \"|\"\n    , Span ( \"\" , [] , [] ) [ Str \"L\" ]\n    , Space\n    , Str \"x\"\n    , Space\n    , Str \"a|b\"\n    , Space\n    , Str \"|\"\n    , Span ( \"\" , [] , [] ) [ Str \"L\" ]\n    ]\n]\n",
        );
    }

    #[test]
    fn a_beamer_mode_name_is_an_overlay() {
        assert_ok(
            "latex",
            "\\begin{itemize}\n\\item<handout> four\n\\item<beamer|handout:0> five\n\\end{itemize}\n",
            "[ BulletList\n    [ [ Para [ Str \"four\" ] ] , [ Para [ Str \"five\" ] ] ]\n]\n",
        );
        for mode in [
            "beamer",
            "second",
            "handout",
            "trans",
            "presentation",
            "article",
        ] {
            assert_ok(
                "latex",
                &format!("a \\textbf<{mode}>{{x}} b\n"),
                "[ Para\n    [ Str \"a\" , Space , Strong [ Str \"x\" ] , Space , Str \"b\" ]\n]\n",
            );
        }
        assert_ok(
            "latex",
            "a \\textbf<all>{x} b\n",
            "[ Para\n    [ Str \"a\"\n    , Space\n    , Strong [ Str \"<\" ]\n    , Str \"all>\"\n    , Span ( \"\" , [] , [] ) [ Str \"x\" ]\n    , Space\n    , Str \"b\"\n    ]\n]\n",
        );
    }

    #[test]
    fn a_definition_in_an_option_stays_after_the_option() {
        assert_ok(
            "latex",
            "\\begin{description}\\item[\\def\\x{Y}k] b \\x\\end{description}\\x\n",
            "[ DefinitionList\n    [ ( [ Str \"k\" ]\n      , [ [ Para [ Str \"b\" , Space , Str \"Y\" ] ] ]\n      )\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\cite[\\def\\x{q}]{a}\\x\n",
            "[ Para\n    [ Cite\n        [ Citation\n            { citationId = \"a\"\n            , citationPrefix = []\n            , citationSuffix = []\n            , citationMode = NormalCitation\n            , citationNoteNum = 0\n            , citationHash = 0\n            }\n        ]\n        [ RawInline (Format \"latex\") \"\\\\cite[\\\\def\\\\x{q}]{a}\" ]\n    , Str \"q\"\n    ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\begin{proof}[\\def\\x{q}P]a\\end{proof}\\x\n",
            "[ Div\n    ( \"\" , [ \"proof\" ] , [] )\n    [ Para\n        [ Emph [ Str \"P.\" ] , Space , Str \"a\" , Str \"\\160\\9723\" ]\n    ]\n, Para [ Str \"q\" ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\begin{itemize}\\item[\\def\\x{Y}k] b \\x\\end{itemize}\n",
            "[ BulletList [ [ Para [ Str \"b\" ] ] ] ]\n",
        );
        assert_ok(
            "latex",
            "\\newtheorem{theorem}{Theorem}\\begin{theorem}[\\def\\x{q}n]a\\end{theorem}\\x\n",
            "[ Div\n    ( \"\" , [ \"theorem\" ] , [] )\n    [ Para\n        [ Strong [ Str \"Theorem\" , Space , Str \"1\" ]\n        , Space\n        , Str \"(n).\"\n        , Space\n        , Space\n        , Emph [ Str \"a\" ]\n        ]\n    ]\n, Para [ Str \"q\" ]\n]\n",
        );
    }

    #[test]
    fn a_document_environment_keeps_its_end_code_in_a_macro() {
        assert_ok(
            "latex",
            "\\NewDocumentEnvironment{foo}{}{[}{]}\\begin{foo}a one\\end{foo}\n",
            "[ Para\n    [ Span ( \"\" , [] , [] ) [ Str \"[a\" , Space , Str \"one]\" ] ]\n]\n",
        );
        assert_ok(
            "latex",
            "\\NewDocumentEnvironment{foo}{m}{A#1}{B#1}\\begin{foo}{z}x\\def\\pandocxparseenvendfoo{Q}\\end{foo} \\pandocxparseenvendfoo\n",
            "[ Para [ Span ( \"\" , [] , [] ) [ Str \"AzxQ\" ] ] ]\n",
        );
        assert_ok(
            "latex",
            "\\NewDocumentEnvironment{foo}{}{A}{B}\\end{foo}\n",
            "[]\n",
        );
    }
}
