use super::*;

#[test]
fn headings_with_notes_in_a_repeated_head() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "o"}]}]], [[{"t": "AlignDefault"}, {"t": "ColWidth", "c": 0.3}], [{"t": "AlignDefault"}, {"t": "ColWidth", "c": 0.3}], [{"t": "AlignDefault"}, {"t": "ColWidth", "c": 0.3}]], [["", [], []], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Header", "c": [2, ["", ["unnumbered"], []], [{"t": "Link", "c": [["k", [], []], [{"t": "Str", "c": "l"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "n"}]}]}], ["#i", ""]]}]]}]], [["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Header", "c": [2, ["", [], []], [{"t": "Str", "c": "a"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "n"}]}]}, {"t": "Str", "c": "b"}]]}]], [["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Header", "c": [2, ["", ["unnumbered"], []], [{"t": "Str", "c": "a"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "n"}]}]}]]}]]]]]], [[["", [], []], 0, [], []]], [["", [], []], []]]}]}"###;
    let expected = r###"\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 4\tabcolsep) * \real{0.3000}}
  >{\raggedright\arraybackslash}p{(\linewidth - 4\tabcolsep) * \real{0.3000}}
  >{\raggedright\arraybackslash}p{(\linewidth - 4\tabcolsep) * \real{0.3000}}@{}}
\caption{o}\tabularnewline
\toprule\noalign{}
\begin{minipage}[b]{\linewidth}\raggedright
\subsection*{\texorpdfstring{\protect\hypertarget{k}{}\hyperref[i]{l\pandocfootnotemark{1}}}{l}}
\addcontentsline{toc}{subsection}{}
\end{minipage} & \begin{minipage}[b]{\linewidth}\raggedright
\subsection[ab]{\texorpdfstring{a\pandocfootnotemark{2}b}{ab}}
\end{minipage} & \begin{minipage}[b]{\linewidth}\raggedright
\subsection*{\texorpdfstring{a\pandocfootnotemark{3}}{a}}
\addcontentsline{toc}{subsection}{a}
\end{minipage} \\
\midrule\noalign{}
\endfirsthead
\toprule\noalign{}
\begin{minipage}[b]{\linewidth}\raggedright
\subsection*{\texorpdfstring{\protect\hypertarget{k}{}\hyperref[i]{l{}}}{l}}
\addcontentsline{toc}{subsection}{\protect\hypertarget{k}{}{l{}}}
\end{minipage} & \begin{minipage}[b]{\linewidth}\raggedright
\subsection{\texorpdfstring{a{}b}{ab}}
\end{minipage} & \begin{minipage}[b]{\linewidth}\raggedright
\subsection*{\texorpdfstring{a{}}{a}}
\addcontentsline{toc}{subsection}{a{}}
\end{minipage} \\
\midrule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
\end{longtable}
\pandocfootnotetext{1}{n}
\pandocfootnotetext{2}{n}
\pandocfootnotetext{3}{n}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn tables_with_empty_captions() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, [{"t": "Plain", "c": []}]], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}]}]]]]]]], [["", [], []], []]]}, {"t": "Table", "c": [["", [], []], [null, [{"t": "Para", "c": []}]], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}]}]]]]]]], [["", [], []], []]]}, {"t": "Table", "c": [["", [], []], [[{"t": "Str", "c": "s"}], [{"t": "Plain", "c": []}]], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}]}]]]]]]], [["", [], []], []]]}, {"t": "Table", "c": [["", [], []], [[{"t": "Str", "c": "s"}], []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}]}]]]]]]], [["", [], []], []]]}, {"t": "Table", "c": [["", [], []], [[], []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}]}]]]]]]], [["", [], []], []]]}, {"t": "Table", "c": [["t", [], []], [[{"t": "Str", "c": "s"}], [{"t": "Plain", "c": []}]], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}]}]]]]]]], [["", [], []], []]]}, {"t": "Table", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Space"}]}]], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}l@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
c \\
\end{longtable}
}

{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}l@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
c \\
\end{longtable}
}

{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}l@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
c \\
\end{longtable}
}

{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}l@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
c \\
\end{longtable}
}

{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}l@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
c \\
\end{longtable}
}

\begin{longtable}[]{@{}l@{}}
\caption[s]{}\label{t}\tabularnewline
\toprule\noalign{}
\endfirsthead
\endhead
\bottomrule\noalign{}
\endlastfoot
c \\
\end{longtable}

\begin{longtable}[]{@{}l@{}}
\caption{ }\tabularnewline
\toprule\noalign{}
\endfirsthead
\endhead
\bottomrule\noalign{}
\endlastfoot
c \\
\end{longtable}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn captions_with_notes_in_a_repeated_head() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "o"}]}]], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Table", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "x"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "nx"}]}]}]}]], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}]}]]]]]]], [["", [], []], []]]}]]]]]], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}]}]]]]]]], [["", [], []], []]]}, {"t": "Table", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "o"}]}]], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Table", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Image", "c": [["", [], []], [{"t": "Note", "c": []}], ["a.png", ""]]}]}]], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}]}]]]]]]], [["", [], []], []]]}]]]]]], [[["", [], []], 0, [], []]], [["", [], []], []]]}]}"###;
    let expected = r###"\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 0\tabcolsep) * \real{1.0000}}@{}}
\caption{o}\tabularnewline
\toprule\noalign{}
\begin{longtable}[]{@{}l@{}}
\caption[x]{x\pandocfootnotemark{1}}\tabularnewline
\toprule\noalign{}
\endfirsthead
\endhead
\bottomrule\noalign{}
\endlastfoot
c \\
\end{longtable}
\pandocfootnotetext{1}{nx} \\
\midrule\noalign{}
\endfirsthead
\toprule\noalign{}
\begin{longtable}[]{@{}l@{}}
\caption{x{}}\tabularnewline
\toprule\noalign{}
\endfirsthead
\endhead
\bottomrule\noalign{}
\endlastfoot
c \\
\end{longtable} \\
\midrule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
c \\
\end{longtable}

\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 0\tabcolsep) * \real{1.0000}}@{}}
\caption{o}\tabularnewline
\toprule\noalign{}
\begin{longtable}[]{@{}l@{}}
\caption[\pandocbounded{\includegraphics[keepaspectratio,alt={}]{a.png}}]{\pandocbounded{\includegraphics[keepaspectratio,alt={}]{a.png}}}\tabularnewline
\toprule\noalign{}
\endfirsthead
\endhead
\bottomrule\noalign{}
\endlastfoot
c \\
\end{longtable} \\
\midrule\noalign{}
\endfirsthead
\toprule\noalign{}
\begin{longtable}[]{@{}l@{}}
\caption{\pandocbounded{\includegraphics[keepaspectratio,alt={}]{a.png}}}\tabularnewline
\toprule\noalign{}
\endfirsthead
\endhead
\bottomrule\noalign{}
\endlastfoot
c \\
\end{longtable} \\
\midrule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
\end{longtable}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn empty_sized_header_cell() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidth", "c": 1}]], [["", [], []], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, []]]]]], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "x"}]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 0\tabcolsep) * \real{1.0000}}@{}}
\toprule\noalign{}
\begin{minipage}[b]{\linewidth}\raggedright
\end{minipage} \\
\midrule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
x \\
\end{longtable}
}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn cell_after_the_last_column() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}], [{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 2, [{"t": "Plain", "c": [{"t": "Str", "c": "x"}]}]], [["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "BulletList", "c": [[{"t": "Plain", "c": [{"t": "Str", "c": "hidden"}]}]]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}ll@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
\multicolumn{2}{@{}l@{}}{%
x} \\
\end{longtable}
}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn row_end_at_narrow_width() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "cap"}]}]], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "x"}]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"\begin{longtable}[]{@{}l@{}}
\caption{cap}\tabularnewline
\toprule\noalign{}
\endfirsthead
\endhead
\bottomrule\noalign{}
\endlastfoot
x \\
\end{longtable}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
            options.columns = 1;
        }),
        expected
    );
}

#[test]
fn code_in_table_caption() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Code", "c": [["", [], []], "c"]}]}]], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "x"}]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"\begin{longtable}[]{@{}l@{}}
\caption{\protect\texttt{c}}\tabularnewline
\toprule\noalign{}
\endfirsthead
\endhead
\bottomrule\noalign{}
\endlastfoot
x \\
\end{longtable}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn sized_cell_with_line_break() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignLeft"}, {"t": "ColWidth", "c": 0.5}], [{"t": "AlignLeft"}, {"t": "ColWidth", "c": 0.5}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "a"}, {"t": "LineBreak"}, {"t": "Str", "c": "b"}]}]], [["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "x"}]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 2\tabcolsep) * \real{0.5000}}
  >{\raggedright\arraybackslash}p{(\linewidth - 2\tabcolsep) * \real{0.5000}}@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
\begin{minipage}[t]{\linewidth}\raggedright
a\\
b\strut
\end{minipage} & x \\
\end{longtable}
}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn sized_cell_ends_with_line_break() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignLeft"}, {"t": "ColWidth", "c": 0.5}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "a"}, {"t": "LineBreak"}]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 0\tabcolsep) * \real{0.5000}}@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
\begin{minipage}[t]{\linewidth}\raggedright
a\\
\strut
\end{minipage} \\
\end{longtable}
}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn table_with_identifier_and_no_caption() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["tid", ["c"], [["k", "v"]]], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "1"}]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"\begin{longtable}[]{@{}l@{}}
\caption{}\label{tid}\tabularnewline
\toprule\noalign{}
\endfirsthead
\endhead
\bottomrule\noalign{}
\endlastfoot
1 \\
\end{longtable}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn display_math_in_table_cell() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Math", "c": [{"t": "DisplayMath"}, "x"]}]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}l@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
\(x\) \\
\end{longtable}
}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn figure_with_only_a_table() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Figure", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}]}]], [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "x"}]}]]]]]]], [["", [], []], []]]}]]}]}"###;
    let expected = r###"{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}l@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
x \\
\end{longtable}
}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn table_without_column_specs() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "x"}]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}l@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
 \\
\end{longtable}
}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn code_block_in_cell() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "CodeBlock", "c": [["", [], []], "c"]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 0\tabcolsep) * \real{1.0000}}@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
\begin{verbatim}
c
\end{verbatim}
 \\
\end{longtable}
}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn figure_with_a_table_and_more() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Figure", "c": [["f", [], []], [null, []], [{"t": "HorizontalRule"}, {"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "x"}]}]]]]]]], [["", [], []], []]]}, {"t": "Para", "c": [{"t": "Str", "c": "z"}]}]]}]}"###;
    let expected = r###"\begin{minipage}[t]{0.3\linewidth}
\begin{center}\rule{0.5\linewidth}{0.5pt}\end{center}
\end{minipage}
\hfill
\begin{minipage}[t]{0.3\linewidth}
{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}l@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
x \\
\end{longtable}
}
\end{minipage}
\hfill
\begin{minipage}[t]{0.3\linewidth}
z
\end{minipage}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn figure_in_minipage_cell() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidth", "c": 0.5}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Figure", "c": [["fid", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "cap"}]}]], [{"t": "Plain", "c": [{"t": "Str", "c": "x"}]}]]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 0\tabcolsep) * \real{0.5000}}@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
\begin{minipage}[t]{\linewidth}\raggedright
\begin{center}
x

cap
\end{center}
\end{minipage} \\
\end{longtable}
}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn table_with_empty_head_row() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [], [["", [], []], [[["", [], []], []]]], [[["", [], []], 0, [], []]], [["", [], []], []]]}]}"###;
    let expected = r###"{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}l@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
\end{longtable}
}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn strut_after_a_quote_in_a_cell() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidth", "c": 0.5}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "a"}, {"t": "LineBreak"}, {"t": "Str", "c": "b"}]}, {"t": "BlockQuote", "c": [{"t": "Para", "c": [{"t": "Str", "c": "q"}]}]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 0\tabcolsep) * \real{0.5000}}@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
\begin{minipage}[t]{\linewidth}\raggedright
a\\
b

\begin{quote}
q
\end{quote}\strut
\end{minipage} \\
\end{longtable}
}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn display_math_in_a_sized_cell() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidth", "c": 0.5}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Emph", "c": [{"t": "Math", "c": [{"t": "DisplayMath"}, "x"]}]}]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 0\tabcolsep) * \real{0.5000}}@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
\emph{\(x\)} \\
\end{longtable}
}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn line_break_in_emphasis_in_a_cell() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}], [{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "a"}, {"t": "Emph", "c": [{"t": "Str", "c": "b"}, {"t": "Space"}, {"t": "LineBreak"}, {"t": "Str", "c": "c"}]}]}]], [["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "d"}]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 2\tabcolsep) * \real{0.5000}}
  >{\raggedright\arraybackslash}p{(\linewidth - 2\tabcolsep) * \real{0.5000}}@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
a\emph{\vtop{\hbox{\strut b }\hbox{\strut c}}} & d \\
\end{longtable}
}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn table_of_contents_entry_without_links() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [1, ["h", ["unnumbered"], []], [{"t": "Str", "c": "x"}]]}, {"t": "Header", "c": [1, ["g", ["unnumbered"], []], [{"t": "Link", "c": [["", [], []], [{"t": "Str", "c": "L"}], ["http://x", ""]]}]]}]}"###;
    let expected = r###"\section*{x}\label{h}
\addcontentsline{toc}{section}{x}

\section*{\texorpdfstring{\href{http://x}{L}}{L}}\label{g}
\addcontentsline{toc}{section}{{L}}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn tables_in_notes_in_a_table() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}], [{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Para", "c": [{"t": "Str", "c": "a"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "na"}]}]}]}]], [["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Para", "c": [{"t": "Str", "c": "b"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "nb"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "nc"}]}]}]}]}]}]]]]]]], [["", [], []], []]]}, {"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}], [{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Para", "c": [{"t": "Str", "c": "a"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "na"}]}]}]}]], [["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Para", "c": [{"t": "Str", "c": "b"}, {"t": "Note", "c": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}]}]]]]]]], [["", [], []], []]]}, {"t": "Para", "c": [{"t": "Str", "c": "nb"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "nc"}]}]}]}]}]}]]]]]]], [["", [], []], []]]}, {"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}], [{"t": "AlignDefault"}, {"t": "ColWidthDefault"}], [{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Para", "c": [{"t": "Str", "c": "a"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "na"}]}]}]}]], [["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Para", "c": [{"t": "Str", "c": "b"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "nb"}]}, {"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}]}]]]]]]], [["", [], []], []]]}]}]}]], [["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Para", "c": [{"t": "Str", "c": "d"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "nd"}]}]}]}]]]]]]], [["", [], []], []]]}, {"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}], [{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Para", "c": [{"t": "Str", "c": "a"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "na"}]}]}]}]], [["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Para", "c": [{"t": "Str", "c": "b"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "nb"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "nc"}]}, {"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}]}]]]]]]], [["", [], []], []]]}]}]}]}]}]]]]]]], [["", [], []], []]]}, {"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}], [{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Para", "c": [{"t": "Str", "c": "a"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "na"}]}]}]}]], [["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Para", "c": [{"t": "Str", "c": "b"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "nb"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "nc"}]}]}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "nd"}]}]}]}, {"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}]}]]]]]]], [["", [], []], []]]}]}]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}ll@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
a\pandocfootnotemark{1} & b\pandocfootnotemark{3} \\
\end{longtable}
}
\pandocfootnotetext{1}{na}
\pandocfootnotetext{3}{nb\pandocfootnotemark{2}}
\pandocfootnotetext{2}{nc}

{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}ll@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
a\pandocfootnotemark{4} & b\pandocfootnotemark{6} \\
\end{longtable}
}
\pandocfootnotetext{5}{nc}
\pandocfootnotetext{6}{{\def\LTcaptype{none} % do not increment counter
  \begin{longtable}[]{@{}l@{}}
  \toprule\noalign{}
  \endhead
  \bottomrule\noalign{}
  \endlastfoot
  c \\
  \end{longtable}
  }
  \pandocfootnotetext{4}{na}

  nb\pandocfootnotemark{5}}

{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}lll@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
a\pandocfootnotemark{7} & b\pandocfootnotemark{8} &
d\pandocfootnotemark{9} \\
\end{longtable}
}
\pandocfootnotetext{8}{nb

  {\def\LTcaptype{none} % do not increment counter
  \begin{longtable}[]{@{}l@{}}
  \toprule\noalign{}
  \endhead
  \bottomrule\noalign{}
  \endlastfoot
  c \\
  \end{longtable}
  }
  \pandocfootnotetext{7}{na}}
\pandocfootnotetext{9}{nd}

{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}ll@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
a\pandocfootnotemark{10} & b\pandocfootnotemark{12} \\
\end{longtable}
}
\pandocfootnotetext{11}{nc

  {\def\LTcaptype{none} % do not increment counter
  \begin{longtable}[]{@{}l@{}}
  \toprule\noalign{}
  \endhead
  \bottomrule\noalign{}
  \endlastfoot
  c \\
  \end{longtable}
  }
  \pandocfootnotetext{10}{na}}
\pandocfootnotetext{12}{nb\pandocfootnotemark{11}}

{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}ll@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
a\pandocfootnotemark{13} & b\pandocfootnotemark{16} \\
\end{longtable}
}
\pandocfootnotetext{16}{nb\pandocfootnotemark{14}\pandocfootnotemark{15}

  {\def\LTcaptype{none} % do not increment counter
  \begin{longtable}[]{@{}l@{}}
  \toprule\noalign{}
  \endhead
  \bottomrule\noalign{}
  \endlastfoot
  c \\
  \end{longtable}
  }
  \pandocfootnotetext{13}{na}
  \pandocfootnotetext{14}{nc}
  \pandocfootnotetext{15}{nd}}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn two_notes_in_a_table_cell() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "a"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "one"}]}]}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "two"}]}]}]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}l@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
a\pandocfootnotemark{1}\pandocfootnotemark{2} \\
\end{longtable}
}
\pandocfootnotetext{1}{one}
\pandocfootnotetext{2}{two}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn line_break_in_strong_in_a_sized_cell() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidth", "c": 0.5}]], [["", [], []], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Strong", "c": [{"t": "Str", "c": "h"}, {"t": "LineBreak"}, {"t": "Str", "c": "i"}]}]}]]]]]], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Strong", "c": [{"t": "Str", "c": "a"}, {"t": "LineBreak"}, {"t": "Str", "c": "b"}]}]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 0\tabcolsep) * \real{0.5000}}@{}}
\toprule\noalign{}
\begin{minipage}[b]{\linewidth}\raggedright
\textbf{h\\
i}\strut
\end{minipage} \\
\midrule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
\begin{minipage}[t]{\linewidth}\raggedright
\textbf{a\\
b}\strut
\end{minipage} \\
\end{longtable}
}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn line_break_at_the_end_of_a_cell() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}], [{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "a"}, {"t": "Strikeout", "c": [{"t": "Str", "c": "b"}, {"t": "Space"}, {"t": "LineBreak"}]}]}]], [["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}, {"t": "Space"}, {"t": "LineBreak"}]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 2\tabcolsep) * \real{0.5000}}
  >{\raggedright\arraybackslash}p{(\linewidth - 2\tabcolsep) * \real{0.5000}}@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
a\st{b } & c  \\
\end{longtable}
}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn note_in_a_repeated_table_head() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "cap"}]}]], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "h"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "n"}]}]}]}]]]]]], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "x"}]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"\begin{longtable}[]{@{}l@{}}
\caption{cap}\tabularnewline
\toprule\noalign{}
h\pandocfootnotemark{1} \\
\midrule\noalign{}
\endfirsthead
\toprule\noalign{}
h{} \\
\midrule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
x \\
\end{longtable}
\pandocfootnotetext{1}{n}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn line_break_in_an_image_description_in_a_cell() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}], [{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Image", "c": [["", [], []], [{"t": "LineBreak"}, {"t": "Str", "c": "a"}], ["a.png", ""]]}]}]], [["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "w"}]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 2\tabcolsep) * \real{0.5000}}
  >{\raggedright\arraybackslash}p{(\linewidth - 2\tabcolsep) * \real{0.5000}}@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
\pandocbounded{\includegraphics[keepaspectratio,alt={a}]{a.png}} & w \\
\end{longtable}
}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn line_break_in_a_note_in_a_cell() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Note", "c": [{"t": "Para", "c": [{"t": "LineBreak"}, {"t": "Str", "c": "x"}]}]}]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 0\tabcolsep) * \real{1.0000}}@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
\pandocfootnotemark{1} \\
\end{longtable}
}
\pandocfootnotetext{1}{\vtop{\hbox{\strut }\hbox{\strut x}}}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn line_break_in_a_list_in_a_note_in_a_sized_cell() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidth", "c": 0.5}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Note", "c": [{"t": "BulletList", "c": [[{"t": "Plain", "c": [{"t": "Str", "c": "x"}, {"t": "LineBreak"}, {"t": "Str", "c": "y"}]}]]}]}]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 0\tabcolsep) * \real{0.5000}}@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
\begin{minipage}[t]{\linewidth}\raggedright
\pandocfootnotemark{1}\strut
\end{minipage} \\
\end{longtable}
}
\pandocfootnotetext{1}{\begin{itemize}
  \tightlist
  \item
    x\\
    y
  \end{itemize}}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn line_breaks_in_a_row_in_a_cell_with_no_width() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignLeft"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "x"}, {"t": "LineBreak"}, {"t": "LineBreak"}, {"t": "Str", "c": "y"}]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "LineBreak"}, {"t": "LineBreak"}, {"t": "LineBreak"}, {"t": "Str", "c": "y"}, {"t": "LineBreak"}, {"t": "Str", "c": "z"}]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "w"}, {"t": "Quoted", "c": [{"t": "SingleQuote"}, [{"t": "LineBreak"}, {"t": "LineBreak"}, {"t": "Str", "c": "y"}]]}]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 0\tabcolsep) * \real{1.0000}}@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
\vtop{\hbox{\strut x}\hbox{\strut y}} \\
\vtop{\hbox{\strut }\hbox{\strut y}\hbox{\strut z}} \\
w`\vtop{\hbox{\strut }\hbox{\strut y}}' \\
\end{longtable}
}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn strut_after_a_line_break_in_blocks_of_a_minipage_cell() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidth", "c": 0.5}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "BulletList", "c": [[{"t": "Para", "c": [{"t": "Str", "c": "x"}, {"t": "LineBreak"}, {"t": "Str", "c": "y"}]}]]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "BlockQuote", "c": [{"t": "Para", "c": [{"t": "Str", "c": "x"}, {"t": "LineBreak"}, {"t": "Str", "c": "y"}]}]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "DefinitionList", "c": [[[{"t": "LineBreak"}], []]]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "x"}, {"t": "LineBreak"}, {"t": "Str", "c": "y"}]]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Figure", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "a"}, {"t": "LineBreak"}, {"t": "Str", "c": "b"}]}]], [{"t": "Para", "c": [{"t": "Str", "c": "x"}]}]]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "LineBlock", "c": [[{"t": "Str", "c": "x"}], [{"t": "Str", "c": "y"}]]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 0\tabcolsep) * \real{0.5000}}@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
\begin{minipage}[t]{\linewidth}\raggedright
\begin{itemize}
\item
  x\\
  y
\end{itemize}\strut
\end{minipage} \\
\begin{minipage}[t]{\linewidth}\raggedright
\begin{quote}
x\\
y
\end{quote}\strut
\end{minipage} \\
\begin{minipage}[t]{\linewidth}\raggedright
\begin{description}
\tightlist
\item[\hfill\break
]
\end{description}\strut
\end{minipage} \\
\begin{minipage}[t]{\linewidth}\raggedright
\section{\texorpdfstring{x\\
y}{x y}}\strut
\end{minipage} \\
\begin{minipage}[t]{\linewidth}\raggedright
\begin{center}
x

a\\
b
\end{center}\strut
\end{minipage} \\
\begin{minipage}[t]{\linewidth}\raggedright
x\\
y
\end{minipage} \\
\end{longtable}
}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn line_blocks_in_a_cell_with_no_width() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "LineBlock", "c": [[{"t": "Str", "c": "x"}], [{"t": "Str", "c": "y"}]]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "LineBlock", "c": [[{"t": "Code", "c": [["", [], []], "c"]}], []]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "LineBlock", "c": [[{"t": "Emph", "c": [{"t": "Str", "c": "a"}, {"t": "LineBreak"}, {"t": "Str", "c": "b"}]}], [{"t": "Str", "c": "y"}]]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "LineBlock", "c": [[], [{"t": "Str", "c": "y"}]]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "OrderedList", "c": [[2, {"t": "Decimal"}, {"t": "Period"}], [[{"t": "LineBlock", "c": [[{"t": "Math", "c": [{"t": "DisplayMath"}, "x"]}], []]}]]]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 0\tabcolsep) * \real{1.0000}}@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
x\\
y \\
\texttt{c}\strut \\
 \\
\emph{\vtop{\hbox{\strut a}\hbox{\strut b}}}\\
y \\
\hfill\break
y \\
\begin{enumerate}
\def\labelenumi{\arabic{enumi}.}
\setcounter{enumi}{1}
\item
  \(x\)\\
\end{enumerate} \\
\end{longtable}
}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn display_math_in_soul_commands_in_cells() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}], [{"t": "AlignDefault"}, {"t": "ColWidth", "c": 0.5}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Underline", "c": [{"t": "Math", "c": [{"t": "DisplayMath"}, "x"]}]}]}]], [["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Strikeout", "c": [{"t": "Math", "c": [{"t": "DisplayMath"}, "y"]}]}]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 2\tabcolsep) * \real{0.0000}}
  >{\raggedright\arraybackslash}p{(\linewidth - 2\tabcolsep) * \real{0.5000}}@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
\ul{$x$} & \st{$y$} \\
\end{longtable}
}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn sized_table_in_a_list() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "BulletList", "c": [[{"t": "OrderedList", "c": [[1, {"t": "Decimal"}, {"t": "Period"}], [[{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignCenter"}, {"t": "ColWidth", "c": 0.5}], [{"t": "AlignRight"}, {"t": "ColWidth", "c": 0.5}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "a"}]}]], [["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "b"}]}]]]]]]], [["", [], []], []]]}]]]}]]}]}"###;
    let expected = r###"\begin{itemize}
\item
  \begin{enumerate}
  \def\labelenumi{\arabic{enumi}.}
  \item
    {\def\LTcaptype{none} % do not increment counter
    \begin{longtable}[]{@{}
      >{\centering\arraybackslash}p{(\linewidth - 2\tabcolsep) * \real{0.5000}}
      >{\raggedleft\arraybackslash}p{(\linewidth - 2\tabcolsep) * \real{0.5000}}@{}}
    \toprule\noalign{}
    \endhead
    \bottomrule\noalign{}
    \endlastfoot
    a & b \\
    \end{longtable}
    }
  \end{enumerate}
\end{itemize}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}
