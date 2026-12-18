use super::*;

#[test]
fn line_blocks_with_breaks_in_cells_with_no_width() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "LineBlock", "c": [[{"t": "Str", "c": "a"}, {"t": "LineBreak"}, {"t": "Str", "c": "b"}], [{"t": "Str", "c": "c"}]]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "LineBlock", "c": [[{"t": "LineBreak"}], [{"t": "Str", "c": "a"}]]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "LineBlock", "c": [[{"t": "Str", "c": "a"}], [{"t": "LineBreak"}, {"t": "Str", "c": "b"}]]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "LineBlock", "c": [[{"t": "LineBreak"}, {"t": "SoftBreak"}], []]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "LineBlock", "c": [[{"t": "SoftBreak"}, {"t": "LineBreak"}, {"t": "Str", "c": "~"}], []]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "LineBlock", "c": [[{"t": "Str", "c": "a"}], [], [{"t": "Str", "c": "b"}, {"t": "LineBreak"}, {"t": "Str", "c": "c"}]]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "LineBlock", "c": [[], [{"t": "LineBreak"}, {"t": "LineBreak"}], [{"t": "Str", "c": "a"}, {"t": "LineBreak"}, {"t": "Str", "c": "b"}]]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 0\tabcolsep) * \real{1.0000}}@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
\vtop{\hbox{\strut a}\hbox{\strut b}}\\
c \\
\hfill\break
a \\
a\\
\vtop{\hbox{\strut }\hbox{\strut b}} \\
\vtop{\hbox{\strut }\hbox{\strut  }}\\
 \\
\vtop{\hbox{\strut  }\hbox{\strut \textasciitilde{}}}\\
 \\
a\\
\strut \\
\vtop{\hbox{\strut b}\hbox{\strut c}} \\
\hfill\break
\hfill\break
\vtop{\hbox{\strut a}\hbox{\strut b}} \\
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
fn tables_in_a_cell_with_no_width() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidth", "c": 0.4}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Para", "c": [{"t": "Str", "c": "a"}, {"t": "LineBreak"}, {"t": "Str", "c": "b"}]}]]]]]]], [["", [], []], []]]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidth", "c": 0.4}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Para", "c": [{"t": "Emph", "c": [{"t": "Str", "c": "a"}, {"t": "LineBreak"}]}]}]]]]]]], [["", [], []], []]]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidth", "c": 0.4}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "LineBlock", "c": [[{"t": "Str", "c": "a"}], [{"t": "Str", "c": "b"}]]}]]]]]]], [["", [], []], []]]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidth", "c": 0.4}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "LineBlock", "c": [[], [{"t": "LineBreak"}]]}, {"t": "Header", "c": [4, ["x", [], []], []]}]]]]]]], [["", [], []], []]]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidth", "c": 0.4}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Para", "c": [{"t": "Str", "c": "a"}, {"t": "LineBreak"}]}]]]]]]], [["", [], []], []]]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}], [{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Para", "c": [{"t": "Str", "c": "a"}, {"t": "LineBreak"}, {"t": "Str", "c": "b"}]}]], [["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "k"}]}]]]]]]], [["", [], []], []]]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}], [{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Para", "c": [{"t": "Emph", "c": [{"t": "Str", "c": "a"}, {"t": "LineBreak"}]}]}]], [["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "k"}]}]]]]]]], [["", [], []], []]]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 0\tabcolsep) * \real{1.0000}}@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 0\tabcolsep) * \real{0.4000}}@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
\vtop{\hbox{\strut a}\hbox{\strut b}} \\
\end{longtable}
} \\
{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 0\tabcolsep) * \real{0.4000}}@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
\emph{a} \\
\end{longtable}
} \\
{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 0\tabcolsep) * \real{0.4000}}@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
\begin{minipage}[t]{\linewidth}\raggedright
a\\
b
\end{minipage} \\
\end{longtable}
} \\
{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 0\tabcolsep) * \real{0.4000}}@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
\begin{minipage}[t]{\linewidth}\raggedright
\hfill\break

\paragraph{}\label{x}
\end{minipage} \\
\end{longtable}
} \\
{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 0\tabcolsep) * \real{0.4000}}@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
a \\
\end{longtable}
} \\
{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}ll@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
\vtop{\hbox{\strut a}\hbox{\strut b}} & k \\
\end{longtable}
} \\
{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}ll@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
\emph{a} & k \\
\end{longtable}
} \\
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
fn tables_with_blocks_in_a_cell_with_no_width() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "a"}]}, {"t": "Para", "c": [{"t": "Str", "c": "b"}]}]]]]]]], [["", [], []], []]]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "LineBlock", "c": [[{"t": "Str", "c": "a"}]]}]]]]]]], [["", [], []], []]]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Para", "c": [{"t": "Str", "c": "a"}, {"t": "LineBreak"}, {"t": "Str", "c": "b"}]}, {"t": "Para", "c": [{"t": "Str", "c": "c"}]}]]]]]]], [["", [], []], []]]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Para", "c": [{"t": "Emph", "c": [{"t": "Str", "c": "a"}, {"t": "LineBreak"}]}]}]]]]]]], [["", [], []], []]]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 0\tabcolsep) * \real{1.0000}}@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 0\tabcolsep) * \real{1.0000}}@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
a

b \\
\end{longtable}
} \\
{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 0\tabcolsep) * \real{1.0000}}@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
a \\
\end{longtable}
} \\
{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 0\tabcolsep) * \real{1.0000}}@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
\vtop{\hbox{\strut a}\hbox{\strut b}}

c \\
\end{longtable}
} \\
{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}l@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
\emph{a} \\
\end{longtable}
} \\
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
fn display_math_in_a_table_in_a_cell_with_no_width() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidth", "c": 0.4}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Header", "c": [2, ["", [], []], [{"t": "Str", "c": "a"}, {"t": "Math", "c": [{"t": "DisplayMath"}, "x^2"]}]]}]]]]]]], [["", [], []], []]]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidth", "c": 0.4}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Para", "c": [{"t": "Str", "c": "a"}, {"t": "Math", "c": [{"t": "DisplayMath"}, "x^2"]}]}, {"t": "Div", "c": [["", [], []], []]}]]]]]]], [["", [], []], []]]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 0\tabcolsep) * \real{1.0000}}@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 0\tabcolsep) * \real{0.4000}}@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
\begin{minipage}[t]{\linewidth}\raggedright
\subsection{\texorpdfstring{a\(x^2\)}{ax\^{}2}}
\end{minipage} \\
\end{longtable}
} \\
{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 0\tabcolsep) * \real{0.4000}}@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
\begin{minipage}[t]{\linewidth}\raggedright
a\(x^2\)
\end{minipage} \\
\end{longtable}
} \\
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
fn short_captions_for_notes_out_of_sight() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Figure", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Image", "c": [["", [], []], [{"t": "Note", "c": []}], ["a.png", ""]]}, {"t": "Str", "c": "x"}]}]], [{"t": "Plain", "c": [{"t": "Str", "c": "b"}]}]]}, {"t": "Figure", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "x"}, {"t": "Cite", "c": [[{"citationId": "k", "citationPrefix": [], "citationSuffix": [{"t": "Str", "c": "s"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "q"}]}]}], "citationMode": {"t": "NormalCitation"}, "citationNoteNum": 0, "citationHash": 0}], [{"t": "Str", "c": "c"}]]}]}]], [{"t": "Plain", "c": [{"t": "Str", "c": "b"}]}]]}, {"t": "Table", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Link", "c": [["", [], []], [{"t": "Image", "c": [["", [], []], [{"t": "Str", "c": "a"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "q"}]}]}], ["a.png", ""]]}], ["u", ""]]}]}]], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"\begin{figure}
\centering
b
\caption[\pandocbounded{\includegraphics[keepaspectratio,alt={}]{a.png}}x]{\pandocbounded{\includegraphics[keepaspectratio,alt={}]{a.png}}x}
\end{figure}

\begin{figure}
\centering
b
\caption[xc]{xc}
\end{figure}

\begin{longtable}[]{@{}l@{}}
\caption[\href{u}{\pandocbounded{\includegraphics[keepaspectratio,alt={a}]{a.png}}}]{\href{u}{\pandocbounded{\includegraphics[keepaspectratio,alt={a}]{a.png}}}}\tabularnewline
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
fn figures_with_tables_start_a_line() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Plain", "c": [{"t": "Note", "c": [{"t": "Figure", "c": [["", [], []], [null, []], [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}]}]]]]]]], [["", [], []], []]]}]]}]}]}, {"t": "Plain", "c": [{"t": "Note", "c": [{"t": "Figure", "c": [["", [], []], [null, []], [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}]}]]]]]]], [["", [], []], []]]}, {"t": "Plain", "c": [{"t": "Str", "c": "b"}]}]]}]}]}, {"t": "Plain", "c": [{"t": "Note", "c": [{"t": "Figure", "c": [["", [], []], [null, []], [{"t": "Div", "c": [["", [], []], [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}]}]]]]]]], [["", [], []], []]]}]]}]]}]}]}, {"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}], [{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "a"}]}]], [["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Figure", "c": [["", [], []], [null, []], [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}]}]]]]]]], [["", [], []], []]]}]]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "a"}]}]], [["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Figure", "c": [["", [], []], [null, []], [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}]}]]]]]]], [["", [], []], []]]}, {"t": "Plain", "c": [{"t": "Str", "c": "b"}]}]]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "a"}]}]], [["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Figure", "c": [["", [], []], [null, []], [{"t": "Div", "c": [["", [], []], [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}]}]]]]]]], [["", [], []], []]]}]]}]]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"\footnote{
  {\def\LTcaptype{none} % do not increment counter
  \begin{longtable}[]{@{}l@{}}
  \toprule\noalign{}
  \endhead
  \bottomrule\noalign{}
  \endlastfoot
  c \\
  \end{longtable}
  }}

\footnote{
  \begin{minipage}[t]{0.45\linewidth}
  {\def\LTcaptype{none} % do not increment counter
  \begin{longtable}[]{@{}l@{}}
  \toprule\noalign{}
  \endhead
  \bottomrule\noalign{}
  \endlastfoot
  c \\
  \end{longtable}
  }
  \end{minipage}
  \hfill
  \begin{minipage}[t]{0.45\linewidth}
  b
  \end{minipage}}

\footnote{
  {\def\LTcaptype{none} % do not increment counter
  \begin{longtable}[]{@{}l@{}}
  \toprule\noalign{}
  \endhead
  \bottomrule\noalign{}
  \endlastfoot
  c \\
  \end{longtable}
  }}

{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 2\tabcolsep) * \real{0.5000}}
  >{\raggedright\arraybackslash}p{(\linewidth - 2\tabcolsep) * \real{0.5000}}@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
a &
{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}l@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
c \\
\end{longtable}
} \\
a &
\begin{minipage}[t]{0.45\linewidth}
{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}l@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
c \\
\end{longtable}
}
\end{minipage}
\hfill
\begin{minipage}[t]{0.45\linewidth}
b
\end{minipage} \\
a &
{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}l@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
c \\
\end{longtable}
} \\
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
fn figures_with_tables_in_their_blocks() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Figure", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "cap"}]}]], [{"t": "Div", "c": [["", [], []], [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}]}]]]]]]], [["", [], []], []]]}]]}]]}, {"t": "Figure", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "cap"}]}]], [{"t": "Plain", "c": [{"t": "Str", "c": "x"}]}, {"t": "BlockQuote", "c": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}]}]]]]]]], [["", [], []], []]]}]}]]}, {"t": "Figure", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "cap"}]}]], [{"t": "Plain", "c": [{"t": "Str", "c": "x"}, {"t": "Note", "c": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}]}]]]]]]], [["", [], []], []]]}]}]}]]}, {"t": "Figure", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}, {"t": "Note", "c": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}]}]]]]]]], [["", [], []], []]]}]}]}]], [{"t": "Plain", "c": [{"t": "Str", "c": "x"}]}]]}]}"###;
    let expected = r###"{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}l@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
c \\
\end{longtable}
}

\begin{minipage}[t]{0.45\linewidth}
x
\end{minipage}
\hfill
\begin{minipage}[t]{0.45\linewidth}
\begin{quote}
{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}l@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
c \\
\end{longtable}
}
\end{quote}
\end{minipage}

x\footnote{{\def\LTcaptype{none} % do not increment counter
  \begin{longtable}[]{@{}l@{}}
  \toprule\noalign{}
  \endhead
  \bottomrule\noalign{}
  \endlastfoot
  c \\
  \end{longtable}
  }}

\begin{figure}
\centering
x
\caption[c]{c\pandocfootnotemark{1}}
\end{figure}
\pandocfootnotetext{1}{{\def\LTcaptype{none} % do not increment counter
  \begin{longtable}[]{@{}l@{}}
  \toprule\noalign{}
  \endhead
  \bottomrule\noalign{}
  \endlastfoot
  c \\
  \end{longtable}
  }}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}
