use super::*;

#[test]
fn heading_in_a_note_in_a_heading() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [4, ["", [], []], [{"t": "Link", "c": [["lb", [], []], [{"t": "Str", "c": "x"}], ["u", ""]]}, {"t": "Note", "c": [{"t": "Header", "c": [3, ["", [], []], [{"t": "Str", "c": ""}]]}]}]]}, {"t": "Header", "c": [1, ["hh", [], []], [{"t": "Span", "c": [["b", [], []], [{"t": "Str", "c": "x"}]]}, {"t": "Note", "c": [{"t": "Header", "c": [2, ["", [], []], [{"t": "Str", "c": ""}]]}]}, {"t": "Span", "c": [["c", [], []], [{"t": "Str", "c": "x"}]]}]]}, {"t": "Header", "c": [1, ["", [], []], [{"t": "Note", "c": [{"t": "Header", "c": [2, ["", [], []], [{"t": "Str", "c": ""}]]}]}, {"t": "Code", "c": [["", ["python"], []], "x"]}, {"t": "Image", "c": [["", [], []], [], ["a.png", ""]]}]]}, {"t": "Header", "c": [1, ["", [], []], [{"t": "Note", "c": [{"t": "Header", "c": [7, ["", [], []], [{"t": "Str", "c": "s"}]]}]}, {"t": "Span", "c": [["a", [], []], [{"t": "Str", "c": "x"}]]}]]}]}"###;
    let expected = r###"\paragraph[\protect\phantomsection\label{lb}\href{u}{x}]{\texorpdfstring{\protect\hypertarget{lb}{}\href{u}{x}\footnote{\subsubsection{}}}{x}}

\section{\texorpdfstring{\protect\hypertarget{b}{}{x}\footnote{\subsection{}}\protect\phantomsection\label{c}{x}}{xx}}\label{hh}

\section[\VERB|\NormalTok{x}|]{\texorpdfstring{\footnote{\subsection{}}\VERB|\NormalTok{x}|\pandocbounded{\includegraphics[keepaspectratio]{a.png}}}{x}}

\section{\texorpdfstring{\footnote{s}\protect\phantomsection\label{a}{x}}{x}}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn anchors_of_divs_with_headings_in_a_note_in_a_heading() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "x"}, {"t": "Note", "c": [{"t": "Div", "c": [["a", [], []], [{"t": "Para", "c": [{"t": "Str", "c": "p"}]}]]}]}]]}, {"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "x"}, {"t": "Note", "c": [{"t": "Div", "c": [["b", [], []], [{"t": "Header", "c": [2, ["h", [], []], [{"t": "Str", "c": "y"}]]}]]}]}]]}, {"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "x"}, {"t": "Note", "c": [{"t": "Div", "c": [["c", [], []], [{"t": "Header", "c": [2, ["c", [], []], [{"t": "Str", "c": "y"}]]}]]}]}]]}, {"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "x"}, {"t": "Note", "c": [{"t": "Div", "c": [["d", [], []], [{"t": "Para", "c": [{"t": "Str", "c": "p"}]}, {"t": "Header", "c": [2, ["", [], []], [{"t": "Str", "c": "y"}]]}]]}]}]]}, {"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "x"}, {"t": "Note", "c": [{"t": "Div", "c": [["e", [], []], [{"t": "Div", "c": [["f", [], []], [{"t": "Header", "c": [2, ["", [], []], [{"t": "Str", "c": "y"}]]}]]}]]}]}]]}, {"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "x"}, {"t": "Note", "c": [{"t": "Div", "c": [["g", [], []], [{"t": "Para", "c": [{"t": "Str", "c": "p"}, {"t": "Note", "c": [{"t": "Header", "c": [3, ["", [], []], [{"t": "Str", "c": "z"}]]}]}]}]]}]}]]}]}"###;
    let expected = r###"\section[x]{\texorpdfstring{x\footnote{\protect\hypertarget{a}{}
  p}}{x}}

\section[x]{\texorpdfstring{x\footnote{\protect\phantomsection\label{b}
  \subsection{y}\label{h}}}{x}}

\section[x]{\texorpdfstring{x\footnote{\protect\phantomsection\label{c}
  \subsection{y}\label{c}}}{x}}

\section[x]{\texorpdfstring{x\footnote{\protect\phantomsection\label{d}
  p

  \subsection{y}}}{x}}

\section[x]{\texorpdfstring{x\footnote{\protect\phantomsection\label{e}
  \subsection{y}\label{f}}}{x}}

\section[x]{\texorpdfstring{x\footnote{\protect\phantomsection\label{g}
  p\pandocfootnotemark{1}}}{x}}
\pandocfootnotetext{1}{\subsubsection{z}}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn anchor_of_a_link_with_a_heading_in_a_note() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [4, ["h", [], []], [{"t": "Link", "c": [["a", [], []], [{"t": "Str", "c": "x"}, {"t": "Note", "c": [{"t": "Header", "c": [3, ["", [], []], [{"t": "Str", "c": ""}]]}]}], ["u", ""]]}, {"t": "Str", "c": "y"}]]}, {"t": "Header", "c": [4, ["", [], []], [{"t": "Span", "c": [["d", [], []], [{"t": "Str", "c": "x"}, {"t": "Note", "c": [{"t": "Header", "c": [3, ["", [], []], [{"t": "Str", "c": ""}]]}]}]]}]]}]}"###;
    let expected = r###"\paragraph[y]{\texorpdfstring{\protect\phantomsection\label{a}\href{u}{x\footnote{\subsubsection{}}}y}{xy}}\label{h}

\paragraph{\texorpdfstring{\protect\hypertarget{d}{}{x\footnote{\subsubsection{}}}}{x}}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn anchors_of_links_in_soul_commands() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Str", "c": "a"}, {"t": "Space"}, {"t": "Strikeout", "c": [{"t": "Str", "c": "b"}, {"t": "Space"}, {"t": "Link", "c": [["k", [], []], [{"t": "Str", "c": "x"}], ["http://e.org", ""]]}, {"t": "Space"}, {"t": "Str", "c": "c"}]}, {"t": "Space"}, {"t": "Str", "c": "d"}]}, {"t": "Para", "c": [{"t": "Underline", "c": [{"t": "Str", "c": "a"}, {"t": "Space"}, {"t": "Link", "c": [["k3", [], []], [{"t": "Str", "c": "x"}], ["http://e.org", ""]]}]}]}, {"t": "Header", "c": [1, ["h-x", [], []], [{"t": "Str", "c": "h"}, {"t": "Space"}, {"t": "Strikeout", "c": [{"t": "Link", "c": [["k4", [], []], [{"t": "Str", "c": "x"}], ["http://e.org", ""]]}]}]]}]}"###;
    let expected = r###"a \st{b \protect\phantomsection\label{k}\mbox{\href{http://e.org}{x}} c}
d

\ul{a \protect\phantomsection\label{k3}\mbox{\href{http://e.org}{x}}}

\section{\texorpdfstring{h
\st{\protect\hypertarget{k4}{}\mbox{\href{http://e.org}{x}}}}{h x}}\label{h-x}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn short_heading_forms() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [4, ["", [], []], [{"t": "Image", "c": [["", [], []], [{"t": "Note", "c": []}], ["a.png", ""]]}, {"t": "RawInline", "c": ["html", "r"]}]]}, {"t": "Header", "c": [4, ["", [], []], [{"t": "Image", "c": [["", [], []], [{"t": "Note", "c": []}], ["a.png", ""]]}, {"t": "Image", "c": [["", [], []], [{"t": "Str", "c": "a"}], ["a.png", ""]]}]]}, {"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "x"}, {"t": "Cite", "c": [[{"citationId": "k", "citationPrefix": [], "citationSuffix": [], "citationMode": {"t": "NormalCitation"}, "citationNoteNum": 0, "citationHash": 0}], [{"t": "Str", "c": "c"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "q"}]}]}]]}]]}, {"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "x"}, {"t": "Cite", "c": [[{"citationId": "k", "citationPrefix": [], "citationSuffix": [{"t": "Str", "c": "s"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "q"}]}]}], "citationMode": {"t": "NormalCitation"}, "citationNoteNum": 0, "citationHash": 0}], [{"t": "Str", "c": "c"}]]}]]}, {"t": "Header", "c": [1, ["", [], []], [{"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "q"}]}]}, {"t": "Cite", "c": [[{"citationId": "k", "citationPrefix": [], "citationSuffix": [], "citationMode": {"t": "NormalCitation"}, "citationNoteNum": 0, "citationHash": 0}], [{"t": "Str", "c": "c"}, {"t": "Image", "c": [["", [], []], [], ["a.png", ""]]}]]}]]}, {"t": "Header", "c": [1, ["", ["unnumbered"], []], [{"t": "Str", "c": "x"}, {"t": "Cite", "c": [[{"citationId": "k", "citationPrefix": [], "citationSuffix": [], "citationMode": {"t": "NormalCitation"}, "citationNoteNum": 0, "citationHash": 0}], [{"t": "Str", "c": "c"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "q"}]}]}]]}, {"t": "RawInline", "c": ["html", "r"]}]]}, {"t": "Para", "c": [{"t": "Str", "c": "end"}]}]}"###;
    let expected = r###"\paragraph[]{\texorpdfstring{\protect\pandocbounded{\includegraphics[keepaspectratio,alt={}]{a.png}}}{}}

\paragraph{\texorpdfstring{\protect\pandocbounded{\includegraphics[keepaspectratio,alt={}]{a.png}}\protect\pandocbounded{\includegraphics[keepaspectratio,alt={a}]{a.png}}}{a}}

\section[x]{\texorpdfstring{xc\footnote{q}}{xc}}

\section[x]{xc}

\section{\texorpdfstring{\footnote{q}c\protect\pandocbounded{\includegraphics[keepaspectratio]{a.png}}}{c}}

\section*{\texorpdfstring{xc\footnote{q}}{xc}}
\addcontentsline{toc}{section}{x}

end"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn short_heading_forms_with_natbib() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [4, ["", [], []], [{"t": "Image", "c": [["", [], []], [{"t": "Note", "c": []}], ["a.png", ""]]}, {"t": "RawInline", "c": ["html", "r"]}]]}, {"t": "Header", "c": [4, ["", [], []], [{"t": "Image", "c": [["", [], []], [{"t": "Note", "c": []}], ["a.png", ""]]}, {"t": "Image", "c": [["", [], []], [{"t": "Str", "c": "a"}], ["a.png", ""]]}]]}, {"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "x"}, {"t": "Cite", "c": [[{"citationId": "k", "citationPrefix": [], "citationSuffix": [], "citationMode": {"t": "NormalCitation"}, "citationNoteNum": 0, "citationHash": 0}], [{"t": "Str", "c": "c"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "q"}]}]}]]}]]}, {"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "x"}, {"t": "Cite", "c": [[{"citationId": "k", "citationPrefix": [], "citationSuffix": [{"t": "Str", "c": "s"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "q"}]}]}], "citationMode": {"t": "NormalCitation"}, "citationNoteNum": 0, "citationHash": 0}], [{"t": "Str", "c": "c"}]]}]]}, {"t": "Header", "c": [1, ["", [], []], [{"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "q"}]}]}, {"t": "Cite", "c": [[{"citationId": "k", "citationPrefix": [], "citationSuffix": [], "citationMode": {"t": "NormalCitation"}, "citationNoteNum": 0, "citationHash": 0}], [{"t": "Str", "c": "c"}, {"t": "Image", "c": [["", [], []], [], ["a.png", ""]]}]]}]]}, {"t": "Header", "c": [1, ["", ["unnumbered"], []], [{"t": "Str", "c": "x"}, {"t": "Cite", "c": [[{"citationId": "k", "citationPrefix": [], "citationSuffix": [], "citationMode": {"t": "NormalCitation"}, "citationNoteNum": 0, "citationHash": 0}], [{"t": "Str", "c": "c"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "q"}]}]}]]}, {"t": "RawInline", "c": ["html", "r"]}]]}, {"t": "Para", "c": [{"t": "Str", "c": "end"}]}]}"###;
    let expected = r###"\paragraph[]{\texorpdfstring{\protect\pandocbounded{\includegraphics[keepaspectratio,alt={}]{a.png}}}{}}

\paragraph{\texorpdfstring{\protect\pandocbounded{\includegraphics[keepaspectratio,alt={}]{a.png}}\protect\pandocbounded{\includegraphics[keepaspectratio,alt={a}]{a.png}}}{a}}

\section[x]{\texorpdfstring{x\citep{k}}{xc}}

\section[x]{\texorpdfstring{x\citep[s\footnote{q}]{k}}{xc}}

\section{\texorpdfstring{\footnote{q}\citep{k}}{c}}

\section*{\texorpdfstring{x\citep{k}}{xc}}
\addcontentsline{toc}{section}{x}

end"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
            options.cite_method = CiteMethod::Natbib;
        }),
        expected
    );
}

#[test]
fn links_in_contents_lines() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [1, ["a-x-b", ["unnumbered"], []], [{"t": "Str", "c": "A"}, {"t": "Space"}, {"t": "Link", "c": [["k", [], []], [{"t": "Str", "c": "x"}], ["u", ""]]}, {"t": "Space"}, {"t": "Str", "c": "b"}]]}, {"t": "Header", "c": [1, ["a-x-b-1", ["unnumbered"], []], [{"t": "Str", "c": "A"}, {"t": "Space"}, {"t": "Link", "c": [["", [], [["lang", "fr"]]], [{"t": "Str", "c": "x"}], ["#i", ""]]}, {"t": "Space"}, {"t": "Str", "c": "b"}]]}, {"t": "Header", "c": [1, ["a-x-b-2", ["unnumbered"], []], [{"t": "Str", "c": "A"}, {"t": "Space"}, {"t": "Link", "c": [["", ["mark"], []], [{"t": "Str", "c": "x"}], ["u", ""]]}, {"t": "Space"}, {"t": "Str", "c": "b"}]]}, {"t": "Header", "c": [1, ["a-x-b-3", ["unnumbered"], []], [{"t": "Str", "c": "A"}, {"t": "Space"}, {"t": "Link", "c": [["", [], [["dir", "rtl"]]], [{"t": "Str", "c": "x"}], ["u", ""]]}, {"t": "Space"}, {"t": "Str", "c": "b"}]]}, {"t": "Header", "c": [3, ["", ["unnumbered"], []], [{"t": "Link", "c": [["a b", [], []], [{"t": "SoftBreak"}], ["#i", ""]]}, {"t": "Code", "c": [["", [], []], "a b"]}]]}]}"###;
    let expected = r###"\section*{\texorpdfstring{A \protect\hypertarget{k}{}\href{u}{x}
b}{A x b}}\label{a-x-b}
\addcontentsline{toc}{section}{A \protect\hypertarget{k}{}{x} b}

\section*{\texorpdfstring{A \hyperref[i]{x} b}{A x b}}\label{a-x-b-1}
\addcontentsline{toc}{section}{A \foreignlanguage{french}{x} b}

\section*{\texorpdfstring{A \href{u}{x} b}{A x b}}\label{a-x-b-2}
\addcontentsline{toc}{section}{A \hl{x} b}

\section*{\texorpdfstring{A \href{u}{x} b}{A x b}}\label{a-x-b-3}
\addcontentsline{toc}{section}{A \RL{x} b}

\subsubsection*{\texorpdfstring{\protect\hypertarget{aux20b}{}\hyperref[i]{
}\texttt{a\ b}}{ a b}}
\addcontentsline{toc}{subsubsection}{\protect\hypertarget{aux20b}{}{
}\texttt{a\ b}}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn bookmarks_of_headings_in_cells_with_no_width() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Header", "c": [2, ["", [], []], [{"t": "Str", "c": "a"}, {"t": "LineBreak"}, {"t": "Str", "c": "b"}]]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Header", "c": [2, ["", [], []], [{"t": "Str", "c": "a"}, {"t": "Space"}, {"t": "LineBreak"}, {"t": "Str", "c": "b"}]]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Header", "c": [2, ["", [], []], [{"t": "Emph", "c": [{"t": "Str", "c": "a"}, {"t": "LineBreak"}]}, {"t": "Str", "c": "b"}]]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Header", "c": [2, ["", [], []], [{"t": "Link", "c": [["", [], []], [{"t": "LineBreak"}], ["mailto:m@x.org", ""]]}, {"t": "Code", "c": [["", [], []], "q"]}]]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Header", "c": [2, ["", [], []], [{"t": "Str", "c": "a"}, {"t": "LineBreak"}, {"t": "LineBreak"}, {"t": "Str", "c": "b"}]]}]]]]]]], [["", [], []], []]]}, {"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidth", "c": 0.5}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Header", "c": [2, ["", [], []], [{"t": "Str", "c": "a"}, {"t": "LineBreak"}, {"t": "Str", "c": "b"}]]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Header", "c": [2, ["", [], []], [{"t": "Str", "c": "a"}, {"t": "Space"}, {"t": "LineBreak"}, {"t": "Str", "c": "b"}]]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Header", "c": [2, ["", [], []], [{"t": "Emph", "c": [{"t": "Str", "c": "a"}, {"t": "LineBreak"}]}, {"t": "Str", "c": "b"}]]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Header", "c": [2, ["", [], []], [{"t": "Link", "c": [["", [], []], [{"t": "LineBreak"}], ["mailto:m@x.org", ""]]}, {"t": "Code", "c": [["", [], []], "q"]}]]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Header", "c": [2, ["", [], []], [{"t": "Str", "c": "a"}, {"t": "LineBreak"}, {"t": "LineBreak"}, {"t": "Str", "c": "b"}]]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 0\tabcolsep) * \real{1.0000}}@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
\subsection{\texorpdfstring{\vtop{\hbox{\strut a}\hbox{\strut b}}}{ab}} \\
\subsection{\texorpdfstring{\vtop{\hbox{\strut a
}\hbox{\strut b}}}{a b}} \\
\subsection{\texorpdfstring{\emph{a}b}{ab}} \\
\subsection{\texorpdfstring{\href{mailto:m@x.org}{}\texttt{q}}{q}} \\
\subsection{\texorpdfstring{\vtop{\hbox{\strut a}\hbox{\strut b}}}{ab}} \\
\end{longtable}
}

{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 0\tabcolsep) * \real{0.5000}}@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
\begin{minipage}[t]{\linewidth}\raggedright
\subsection{\texorpdfstring{a\\
b}{a b}}\strut
\end{minipage} \\
\begin{minipage}[t]{\linewidth}\raggedright
\subsection{\texorpdfstring{a \\
b}{a  b}}\strut
\end{minipage} \\
\begin{minipage}[t]{\linewidth}\raggedright
\subsection{\texorpdfstring{\emph{a\\
}b}{a b}}\strut
\end{minipage} \\
\begin{minipage}[t]{\linewidth}\raggedright
\subsection{\texorpdfstring{\href{mailto:m@x.org}{\hfill\break
}\texttt{q}}{ q}}\strut
\end{minipage} \\
\begin{minipage}[t]{\linewidth}\raggedright
\subsection{\texorpdfstring{a\\
\strut \\
b}{a  b}}\strut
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
fn section_language_covers_the_section() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [1, ["t", [], [["lang", "fr"]]], [{"t": "Str", "c": "T"}]]}, {"t": "Para", "c": [{"t": "Str", "c": "x"}]}, {"t": "Header", "c": [2, ["", [], []], [{"t": "Str", "c": "V"}]]}, {"t": "Para", "c": [{"t": "Str", "c": "z"}]}, {"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "U"}]]}, {"t": "Para", "c": [{"t": "Str", "c": "y"}]}]}"###;
    let expected = r###"\begin{otherlanguage}{french}

\section{T}\label{t}

x

\subsection{V}

z

\end{otherlanguage}

\section{U}

y"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn section_direction_and_nested_language() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [1, ["", [], [["lang", "fr"]]], [{"t": "Str", "c": "A"}]]}, {"t": "Header", "c": [2, ["", [], [["lang", "de"], ["dir", "rtl"]]], [{"t": "Str", "c": "B"}]]}, {"t": "Para", "c": [{"t": "Str", "c": "x"}]}, {"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "C"}]]}, {"t": "Para", "c": [{"t": "Str", "c": "y"}]}]}"###;
    let expected = r###"\begin{otherlanguage}{french}

\section{A}

\begin{RTL}
\begin{otherlanguage}{ngerman}

\subsection{B}

x

\end{otherlanguage}
\end{RTL}

\end{otherlanguage}

\section{C}

y"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn section_div_takes_the_language_of_its_heading() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["", [], [["lang", "de"]]], [{"t": "Header", "c": [1, ["", [], [["lang", "fr"]]], [{"t": "Str", "c": "T"}]]}, {"t": "Para", "c": [{"t": "Str", "c": "x"}]}]]}, {"t": "Div", "c": [["d", [], [["lang", "de"]]], [{"t": "Header", "c": [1, ["u", [], [["dir", "rtl"]]], [{"t": "Str", "c": "U"}]]}, {"t": "Para", "c": [{"t": "Str", "c": "y"}]}]]}, {"t": "Para", "c": [{"t": "Str", "c": "z"}]}]}"###;
    let expected = r###"\begin{otherlanguage}{french}

\section{T}

x

\end{otherlanguage}

\protect\phantomsection\label{d}
\begin{RTL}
\begin{otherlanguage}{ngerman}

\section{U}\label{u}

y

\end{otherlanguage}
\end{RTL}

z"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn columns_div_with_a_language_heading_is_not_a_section() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["", ["columns"], [["lang", "de"]]], [{"t": "Header", "c": [1, ["", [], [["lang", "fr"]]], [{"t": "Str", "c": "T"}]]}, {"t": "Para", "c": [{"t": "Str", "c": "x"}]}]]}, {"t": "Para", "c": [{"t": "Str", "c": "y"}]}]}"###;
    let expected = r###"\begin{otherlanguage}{ngerman}

\begin{otherlanguage}{french}

\section{T}

x

\end{otherlanguage}

\end{otherlanguage}

y"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn heading_language_in_a_list_and_a_quote() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "BulletList", "c": [[{"t": "Header", "c": [1, ["", [], [["lang", "fr"]]], [{"t": "Str", "c": "T"}]]}, {"t": "Para", "c": [{"t": "Str", "c": "x"}]}]]}, {"t": "BlockQuote", "c": [{"t": "Header", "c": [2, ["", [], [["dir", "rtl"]]], [{"t": "Str", "c": "Q"}]]}]}]}"###;
    let expected = r###"\begin{itemize}
\item ~
  \section{T}

  x
\end{itemize}

\begin{quote}
\mbox{}%
\subsection{Q}
\end{quote}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}
