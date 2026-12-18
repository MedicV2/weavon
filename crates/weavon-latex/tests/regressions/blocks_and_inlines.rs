use super::*;

#[test]
fn unicode_spaces_and_spanish_ligatures() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Str", "c": "x\u200by\u00adz\u202fw!`e?`f"}]}]}"###;
    let expected = r###"x\hspace{0pt}y\-z\,w!{\kern0pt}`e?{\kern0pt}`f"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn unicode_spaces_without_smart() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Str", "c": "x\u200by\u00adz\u202fw!`e"}]}]}"###;
    let expected = r###"x\hspace{0pt}y\-z\,w!`e"###;
    assert_eq!(
        render(input, "latex-smart", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn nonbreaking_space_in_code() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Code", "c": [["", [], []], "a\u00a0b\u200bc"]}]}]}"###;
    let expected = r###"\texttt{a~b\hspace{0pt}c}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn dimension_without_integer_part() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Image", "c": [["", [], [["width", ".5cm"]]], [], ["a.png", ""]]}]}]}"###;
    let expected = r###"\pandocbounded{\includegraphics[keepaspectratio]{a.png}}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn dimension_without_fraction_digits() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Image", "c": [["", [], [["width", "5.in"]]], [], ["a.png", ""]]}]}]}"###;
    let expected = r###"\pandocbounded{\includegraphics[keepaspectratio]{a.png}}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn dimension_with_leading_space() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Image", "c": [["", [], [["width", " 3cm"]]], [], ["a.png", ""]]}]}]}"###;
    let expected = r###"\pandocbounded{\includegraphics[keepaspectratio]{a.png}}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn dimension_with_fractional_pixels() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Image", "c": [["", [], [["width", "100.7px"]]], [], ["a.png", ""]]}]}]}"###;
    let expected =
        r###"\includegraphics[width=1.04167in,height=\textheight,keepaspectratio]{a.png}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn code_with_end_verbatim() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "CodeBlock", "c": [["", [], []], "\\end{verbatim}"]}]}"###;
    let expected = r###"\begin{Shaded}
\begin{Highlighting}[]
\NormalTok{\textbackslash{}end\{verbatim\}}
\end{Highlighting}
\end{Shaded}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn code_with_end_verbatim_no_highlighting() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "CodeBlock", "c": [["", [], []], "x\n\\end{verbatim}"]}]}"###;
    let expected = r###"\begin{Shaded}
\begin{Highlighting}[]
\NormalTok{x}
\NormalTok{\textbackslash{}end\{verbatim\}}
\end{Highlighting}
\end{Shaded}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
            options.highlight_style = None;
        }),
        expected
    );
}

#[test]
fn item_with_only_a_list_is_tight() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "BulletList", "c": [[{"t": "BulletList", "c": [[{"t": "Plain", "c": [{"t": "Str", "c": "x"}]}]]}]]}]}"###;
    let expected = r###"\begin{itemize}
\tightlist
\item
  \begin{itemize}
  \tightlist
  \item
    x
  \end{itemize}
\end{itemize}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn item_with_a_loose_list_is_loose() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "BulletList", "c": [[{"t": "BulletList", "c": [[{"t": "Para", "c": [{"t": "Str", "c": "x"}]}]]}]]}]}"###;
    let expected = r###"\begin{itemize}
\item
  \begin{itemize}
  \item
    x
  \end{itemize}
\end{itemize}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn inline_code_with_number_lines() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Code", "c": [["", ["numberLines"], []], "a"]}]}]}"###;
    let expected = r###"\VERB|\NormalTok{a}|"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn code_with_final_newline() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "CodeBlock", "c": [["", ["unknown"], []], "a\n"]}]}"###;
    let expected = r###"\begin{Shaded}
\begin{Highlighting}[]
\NormalTok{a}
\end{Highlighting}
\end{Shaded}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn listings_fortran() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "CodeBlock", "c": [["", ["fortran"], []], ""]}]}"###;
    let expected = r###"\begin{lstlisting}[language=Fortran]
\end{lstlisting}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
            options.listings = true;
        }),
        expected
    );
}

#[test]
fn listings_lisp_inline() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Code", "c": [["", ["lisp"], []], "x"]}]}]}"###;
    let expected = r###"\passthrough{\lstinline[language=Lisp]!x!}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
            options.listings = true;
        }),
        expected
    );
}

#[test]
fn code_in_figure_caption() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Figure", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Code", "c": [["", [], []], "c"]}]}]], [{"t": "Plain", "c": [{"t": "Image", "c": [["", [], []], [], ["a.png", ""]]}]}]]}]}"###;
    let expected = r###"\begin{figure}
\centering
\pandocbounded{\includegraphics[keepaspectratio]{a.png}}
\caption{\protect\texttt{c}}
\end{figure}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn empty_paragraphs_extension() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": []}, {"t": "Para", "c": [{"t": "Str", "c": "x"}]}, {"t": "Para", "c": []}]}"###;
    let expected = r###"\hfill\par

x

\hfill\par"###;
    assert_eq!(
        render(input, "latex+empty_paragraphs", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn literate_haskell_extension() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "CodeBlock", "c": [["", ["literate", "haskell"], []], "x"]}]}"###;
    let expected = r###"\begin{code}
x
\end{code}"###;
    assert_eq!(
        render(input, "latex+literate_haskell", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn link_in_strikeout() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Strikeout", "c": [{"t": "Link", "c": [["", [], []], [{"t": "Str", "c": "t"}], ["http://a", ""]]}]}]}]}"###;
    let expected = r###"\st{\mbox{\href{http://a}{t}}}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn display_math_in_strikeout() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Strikeout", "c": [{"t": "Math", "c": [{"t": "DisplayMath"}, "x"]}]}]}]}"###;
    let expected = r###"\st{$$x$$}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn curly_quotes_in_two_strings() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Str", "c": "\u201cq\u201d"}, {"t": "Str", "c": "\u201cq\u201d"}]}]}"###;
    let expected = r###"``q''``q''"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn note_text_after_the_paragraph() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Str", "c": "a"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "x"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "in"}]}]}, {"t": "Str", "c": "y"}]}]}, {"t": "Str", "c": "after"}, {"t": "Space"}, {"t": "Str", "c": "more"}]}]}"###;
    let expected = r###"a\footnote{x\pandocfootnotemark{1}y}after more
\pandocfootnotetext{1}{in}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn negative_heading_level() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [-3, ["", [], []], [{"t": "Str", "c": "T"}]]}]}"###;
    let expected = r###"\{T}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn minimum_list_start() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "OrderedList", "c": [[-9223372036854775808, {"t": "Decimal"}, {"t": "Period"}], [[{"t": "Plain", "c": [{"t": "Str", "c": "a"}]}]]]}]}"###;
    let expected = r###"\begin{enumerate}
\def\labelenumi{\arabic{enumi}.}
\setcounter{enumi}{9223372036854775807}
\tightlist
\item
  a
\end{enumerate}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn task_marker_in_ordered_list() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "OrderedList", "c": [[1, {"t": "Decimal"}, {"t": "Period"}], [[{"t": "Plain", "c": [{"t": "Str", "c": "\u2610"}, {"t": "Space"}, {"t": "Str", "c": "a"}]}]]]}]}"###;
    let expected = r###"\begin{enumerate}
\def\labelenumi{\arabic{enumi}.}
\tightlist
\item
  ☐ a
\end{enumerate}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn underline_class_span() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Span", "c": [["", ["underline"], []], [{"t": "Str", "c": "a"}]]}]}]}"###;
    let expected = r###"{a}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn underline_and_mark_span() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Span", "c": [["", ["underline", "mark"], []], [{"t": "Str", "c": "a"}]]}]}]}"###;
    let expected = r###"{a}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn autolink_with_non_ascii() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Link", "c": [["", [], []], [{"t": "Str", "c": "http://x.org/\u00e9"}], ["http://x.org/\u00e9", ""]]}]}]}"###;
    let expected = r###"\href{http://x.org/é}{http://x.org/é}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn image_options_order() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Image", "c": [["", [], [["page", "2"], ["trim", "1 2 3 4"], ["clip", "true"]]], [{"t": "Str", "c": "a"}], ["a.png", ""]]}]}]}"###;
    let expected = r###"\pandocbounded{\includegraphics[keepaspectratio,page=2,trim=1 2 3 4,alt={a},clip]{a.png}}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn note_ends_with_line_break() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Str", "c": "a"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "x"}, {"t": "LineBreak"}]}]}]}]}"###;
    let expected = r###"a\footnote{x\\
}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn definition_starts_with_definition_list() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "DefinitionList", "c": [[[{"t": "Str", "c": "t"}], [[{"t": "DefinitionList", "c": [[[{"t": "Str", "c": "u"}], [[{"t": "Plain", "c": [{"t": "Str", "c": "d"}]}]]]]}]]]]}]}"###;
    let expected = r###"\begin{description}
\item[t]
\begin{description}
\tightlist
\item[u]
d
\end{description}
\end{description}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn unnumbered_heading_note_in_superscript() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [1, ["h", ["unnumbered"], []], [{"t": "Superscript", "c": [{"t": "Str", "c": "x"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "n"}]}]}]}, {"t": "Space"}, {"t": "Str", "c": "y"}]]}]}"###;
    let expected = r###"\section*{\texorpdfstring{\textsuperscript{x\footnote{n}}
y}{x y}}\label{h}
\addcontentsline{toc}{section}{ y}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn listings_label_with_space() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "CodeBlock", "c": [["weird id_1", [], []], "x"]}]}"###;
    let expected = r###"\begin{lstlisting}[label=weirdux20id_1]
x
\end{lstlisting}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
            options.listings = true;
        }),
        expected
    );
}

#[test]
fn seven_nested_ordered_lists() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "OrderedList", "c": [[1, {"t": "LowerAlpha"}, {"t": "OneParen"}], [[{"t": "Plain", "c": [{"t": "Str", "c": "x"}]}, {"t": "OrderedList", "c": [[1, {"t": "LowerAlpha"}, {"t": "OneParen"}], [[{"t": "Plain", "c": [{"t": "Str", "c": "x"}]}, {"t": "OrderedList", "c": [[1, {"t": "LowerAlpha"}, {"t": "OneParen"}], [[{"t": "Plain", "c": [{"t": "Str", "c": "x"}]}, {"t": "OrderedList", "c": [[1, {"t": "LowerAlpha"}, {"t": "OneParen"}], [[{"t": "Plain", "c": [{"t": "Str", "c": "x"}]}, {"t": "OrderedList", "c": [[1, {"t": "LowerAlpha"}, {"t": "OneParen"}], [[{"t": "Plain", "c": [{"t": "Str", "c": "x"}]}, {"t": "OrderedList", "c": [[1, {"t": "LowerAlpha"}, {"t": "OneParen"}], [[{"t": "Plain", "c": [{"t": "Str", "c": "x"}]}, {"t": "OrderedList", "c": [[1, {"t": "LowerAlpha"}, {"t": "OneParen"}], [[{"t": "Plain", "c": [{"t": "Str", "c": "x"}]}]]]}]]]}]]]}]]]}]]]}]]]}]]]}]}"###;
    let expected = r###"\begin{enumerate}
\def\labelenumi{\alph{enumi})}
\tightlist
\item
  x

  \begin{enumerate}
  \def\labelenumii{\alph{enumii})}
  \tightlist
  \item
    x

    \begin{enumerate}
    \def\labelenumiii{\alph{enumiii})}
    \tightlist
    \item
      x

      \begin{enumerate}
      \def\labelenumiv{\alph{enumiv})}
      \tightlist
      \item
        x

        \begin{enumerate}
        \def\labelenumv{\alph{enumv})}
        \tightlist
        \item
          x

          \begin{enumerate}
          \def\labelenumvi{\alph{enumvi})}
          \tightlist
          \item
            x

            \begin{enumerate}
            \def\labelenumvii{\alph{enumvii})}
            \tightlist
            \item
              x
            \end{enumerate}
          \end{enumerate}
        \end{enumerate}
      \end{enumerate}
    \end{enumerate}
  \end{enumerate}
\end{enumerate}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn figure_with_two_paragraphs() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Figure", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}]}]], [{"t": "Para", "c": [{"t": "Str", "c": "x"}]}, {"t": "Para", "c": [{"t": "Str", "c": "y"}]}]]}]}"###;
    let expected = r###"\begin{figure}
\centering
\begin{minipage}[t]{0.45\linewidth}
x
\end{minipage}
\hfill
\begin{minipage}[t]{0.45\linewidth}
y
\end{minipage}
\caption{c}
\end{figure}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn heading_with_lang_and_dir() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [2, ["h", [], [["lang", "de"], ["dir", "rtl"]]], [{"t": "Str", "c": "T"}]]}]}"###;
    let expected = r###"\begin{RTL}
\begin{otherlanguage}{ngerman}

\subsection{T}\label{h}

\end{otherlanguage}
\end{RTL}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn line_break_after_code() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Code", "c": [["", [], []], "x"]}, {"t": "LineBreak"}, {"t": "Str", "c": "b"}]}]}"###;
    let expected = r###"\texttt{x}\strut \\
b"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn line_break_after_html_raw() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "LineBlock", "c": [[{"t": "Str", "c": "a"}], [{"t": "RawInline", "c": ["html", "r"]}, {"t": "LineBreak"}]]}]}"###;
    let expected = r###"a\\
\strut \\"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn term_with_an_internal_link() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "DefinitionList", "c": [[[{"t": "Link", "c": [["", [], []], [{"t": "Str", "c": "l"}], ["#x", ""]]}], [[{"t": "Plain", "c": [{"t": "Str", "c": "d"}]}]]], [[{"t": "Math", "c": [{"t": "DisplayMath"}, "x"]}], [[{"t": "Plain", "c": [{"t": "Str", "c": "d"}]}]]]]}]}"###;
    let expected = r###"\begin{description}
\tightlist
\item[{\hyperref[x]{l}}]
d
\item[\[x\]]
d
\end{description}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn term_braces() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "DefinitionList", "c": [[[{"t": "Image", "c": [["", [], []], [{"t": "Str", "c": "a"}], ["a.png", ""]]}], [[{"t": "Plain", "c": [{"t": "Str", "c": "d"}]}]]], [[{"t": "Image", "c": [["", [], []], [], ["b.svg", ""]]}], [[{"t": "Plain", "c": [{"t": "Str", "c": "d"}]}]]], [[{"t": "Math", "c": [{"t": "InlineMath"}, "[a]"]}], [[{"t": "Plain", "c": [{"t": "Str", "c": "d"}]}]]], [[{"t": "RawInline", "c": ["tex", "x]"]}], [[{"t": "Plain", "c": [{"t": "Str", "c": "d"}]}]]], [[{"t": "Str", "c": "a=b"}], [[{"t": "Plain", "c": [{"t": "Str", "c": "d"}]}]]], [[{"t": "Link", "c": [["", [], []], [{"t": "Str", "c": "l"}], ["#i", ""]]}], [[{"t": "Plain", "c": [{"t": "Str", "c": "d"}]}]]], [[{"t": "Str", "c": "a"}, {"t": "Space"}, {"t": "Link", "c": [["", [], []], [{"t": "Str", "c": "l"}], ["#i", ""]]}], [[{"t": "Plain", "c": [{"t": "Str", "c": "d"}]}]]], [[{"t": "Emph", "c": [{"t": "Link", "c": [["", [], []], [{"t": "Str", "c": "l"}], ["#i", ""]]}]}], [[{"t": "Plain", "c": [{"t": "Str", "c": "d"}]}]]], [[{"t": "Quoted", "c": [{"t": "SingleQuote"}, [{"t": "Link", "c": [["", [], []], [{"t": "Str", "c": "l"}], ["#i", ""]]}]]}], [[{"t": "Plain", "c": [{"t": "Str", "c": "d"}]}]]], [[{"t": "Link", "c": [["", [], []], [{"t": "Link", "c": [["", [], []], [{"t": "Str", "c": "l"}], ["#i", ""]]}], ["u", ""]]}], [[{"t": "Plain", "c": [{"t": "Str", "c": "d"}]}]]], [[{"t": "Span", "c": [["", [], []], [{"t": "Link", "c": [["", [], []], [{"t": "Str", "c": "l"}], ["#i", ""]]}]]}], [[{"t": "Plain", "c": [{"t": "Str", "c": "d"}]}]]], [[{"t": "Emph", "c": [{"t": "Str", "c": "a=b"}]}], [[{"t": "Plain", "c": [{"t": "Str", "c": "d"}]}]]]]}]}"###;
    let expected = r###"\begin{description}
\tightlist
\item[\pandocbounded{\includegraphics[keepaspectratio,alt={a}]{a.png}}]
d
\item[\pandocbounded{\includesvg[keepaspectratio]{b.svg}}]
d
\item[\([a]\)]
d
\item[x]]
d
\item[{a=b}]
d
\item[{\hyperref[i]{l}}]
d
\item[{a \hyperref[i]{l}}]
d
\item[\emph{\hyperref[i]{l}}]
d
\item[`\hyperref[i]{l}']
d
\item[\href{u}{\hyperref[i]{l}}]
d
\item[{\hyperref[i]{l}}]
d
\item[\emph{a=b}]
d
\end{description}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn term_braces_in_beamer() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "DefinitionList", "c": [[[{"t": "Image", "c": [["", [], []], [{"t": "Str", "c": "a"}], ["a.png", ""]]}], [[{"t": "Plain", "c": [{"t": "Str", "c": "d"}]}]]], [[{"t": "Image", "c": [["", [], []], [], ["b.svg", ""]]}], [[{"t": "Plain", "c": [{"t": "Str", "c": "d"}]}]]], [[{"t": "Math", "c": [{"t": "InlineMath"}, "[a]"]}], [[{"t": "Plain", "c": [{"t": "Str", "c": "d"}]}]]], [[{"t": "RawInline", "c": ["tex", "x]"]}], [[{"t": "Plain", "c": [{"t": "Str", "c": "d"}]}]]], [[{"t": "Str", "c": "a=b"}], [[{"t": "Plain", "c": [{"t": "Str", "c": "d"}]}]]], [[{"t": "Link", "c": [["", [], []], [{"t": "Str", "c": "l"}], ["#i", ""]]}], [[{"t": "Plain", "c": [{"t": "Str", "c": "d"}]}]]], [[{"t": "Str", "c": "a"}, {"t": "Space"}, {"t": "Link", "c": [["", [], []], [{"t": "Str", "c": "l"}], ["#i", ""]]}], [[{"t": "Plain", "c": [{"t": "Str", "c": "d"}]}]]], [[{"t": "Emph", "c": [{"t": "Link", "c": [["", [], []], [{"t": "Str", "c": "l"}], ["#i", ""]]}]}], [[{"t": "Plain", "c": [{"t": "Str", "c": "d"}]}]]], [[{"t": "Quoted", "c": [{"t": "SingleQuote"}, [{"t": "Link", "c": [["", [], []], [{"t": "Str", "c": "l"}], ["#i", ""]]}]]}], [[{"t": "Plain", "c": [{"t": "Str", "c": "d"}]}]]], [[{"t": "Link", "c": [["", [], []], [{"t": "Link", "c": [["", [], []], [{"t": "Str", "c": "l"}], ["#i", ""]]}], ["u", ""]]}], [[{"t": "Plain", "c": [{"t": "Str", "c": "d"}]}]]], [[{"t": "Span", "c": [["", [], []], [{"t": "Link", "c": [["", [], []], [{"t": "Str", "c": "l"}], ["#i", ""]]}]]}], [[{"t": "Plain", "c": [{"t": "Str", "c": "d"}]}]]], [[{"t": "Emph", "c": [{"t": "Str", "c": "a=b"}]}], [[{"t": "Plain", "c": [{"t": "Str", "c": "d"}]}]]]]}]}"###;
    let expected = r###"\begin{frame}
\begin{description}
\tightlist
\item[\pandocbounded{\includegraphics[keepaspectratio,alt={a}]{a.png}}]
d
\item[\pandocbounded{\includesvg[keepaspectratio]{b.svg}}]
d
\item[\([a]\)]
d
\item[x]]
d
\item[{a=b}]
d
\item[{\hyperlink{i}{l}}]
d
\item[{a \hyperlink{i}{l}}]
d
\item[\emph{\hyperlink{i}{l}}]
d
\item[`\hyperlink{i}{l}']
d
\item[\href{u}{\hyperlink{i}{l}}]
d
\item[{\hyperlink{i}{l}}]
d
\item[\emph{a=b}]
d
\end{description}
\end{frame}"###;
    assert_eq!(
        render(input, "beamer", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn term_braces_with_natbib() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "DefinitionList", "c": [[[{"t": "Cite", "c": [[{"citationId": "k", "citationPrefix": [], "citationSuffix": [{"t": "Str", "c": ", p. 1"}], "citationMode": {"t": "NormalCitation"}, "citationNoteNum": 0, "citationHash": 0}], []]}], [[{"t": "Plain", "c": [{"t": "Str", "c": "d"}]}]]], [[{"t": "Str", "c": "x"}, {"t": "Cite", "c": [[{"citationId": "k", "citationPrefix": [], "citationSuffix": [{"t": "Str", "c": "p. 2"}], "citationMode": {"t": "NormalCitation"}, "citationNoteNum": 0, "citationHash": 0}], []]}], [[{"t": "Plain", "c": [{"t": "Str", "c": "d"}]}]]]]}]}"###;
    let expected = r###"\begin{description}
\tightlist
\item[\citep[ p. 1]{k}]
d
\item[x\citep[p. 2]{k}]
d
\end{description}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
            options.cite_method = CiteMethod::Natbib;
        }),
        expected
    );
}

#[test]
fn term_braces_with_biblatex() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "DefinitionList", "c": [[[{"t": "Cite", "c": [[{"citationId": "k", "citationPrefix": [], "citationSuffix": [{"t": "Str", "c": ", p. 1"}], "citationMode": {"t": "NormalCitation"}, "citationNoteNum": 0, "citationHash": 0}], []]}], [[{"t": "Plain", "c": [{"t": "Str", "c": "d"}]}]]], [[{"t": "Str", "c": "x"}, {"t": "Cite", "c": [[{"citationId": "k", "citationPrefix": [], "citationSuffix": [{"t": "Str", "c": "p. 2"}], "citationMode": {"t": "NormalCitation"}, "citationNoteNum": 0, "citationHash": 0}], []]}], [[{"t": "Plain", "c": [{"t": "Str", "c": "d"}]}]]]]}]}"###;
    let expected = r###"\begin{description}
\tightlist
\item[\autocite[1]{k}]
d
\item[x\autocite[2]{k}]
d
\end{description}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
            options.cite_method = CiteMethod::Biblatex;
        }),
        expected
    );
}

#[test]
fn highlighted_code_in_a_term() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "DefinitionList", "c": [[[{"t": "Code", "c": [["", ["python"], []], "x = 1"]}], [[{"t": "Plain", "c": [{"t": "Str", "c": "d"}]}]]], [[{"t": "Emph", "c": [{"t": "Code", "c": [["", ["c"], []], "x"]}]}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Code", "c": [["", ["python"], []], "y"]}]}]}], [[{"t": "Plain", "c": [{"t": "Str", "c": "d"}]}]]], [[{"t": "Code", "c": [["", ["numberLines"], []], "z"]}], [[{"t": "Plain", "c": [{"t": "Code", "c": [["", ["python"], []], "w"]}]}]]]]}]}"###;
    let expected = r###"\begin{description}
\tightlist
\item[\texttt{x\ =\ 1}]
d
\item[\emph{\texttt{x}}\pandocfootnotemark{1}]
d
\item[\texttt{z}]
\VERB|\NormalTok{w}|
\end{description}
\pandocfootnotetext{1}{\texttt{y}}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn span_with_identifier_and_mark() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Span", "c": [["s", ["mark"], []], [{"t": "Str", "c": "a"}]]}]}]}"###;
    let expected = r###"\protect\phantomsection\label{s}{a}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn mark_span_with_other_attributes() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Span", "c": [["", ["mark"], []], [{"t": "Str", "c": "a"}, {"t": "LineBreak"}]]}, {"t": "Span", "c": [["", ["mark"], [["startFrom", "3"]]], [{"t": "LineBreak"}]]}]}, {"t": "Para", "c": [{"t": "Span", "c": [["", ["numberLines", "mark"], []], [{"t": "Str", "c": "b"}]]}, {"t": "Span", "c": [["", ["mark"], [["dir", "rtl"]]], [{"t": "Str", "c": "c"}]]}]}, {"t": "Para", "c": [{"t": "Span", "c": [["", ["csl-no-emph", "mark"], []], [{"t": "Str", "c": "d"}]]}, {"t": "Span", "c": [["", ["mark"], [["lang", "de"]]], [{"t": "Str", "c": "e"}]]}]}]}"###;
    let expected = r###"\hl{a\\
}{\hfill\break
}

{b}\RL{c}

\textup{d}\foreignlanguage{ngerman}{e}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn emphasis_around_an_empty_note() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Str", "c": "a"}, {"t": "Emph", "c": [{"t": "Str", "c": "b"}, {"t": "Note", "c": []}, {"t": "Str", "c": "c"}]}]}, {"t": "Para", "c": [{"t": "Str", "c": "a"}, {"t": "Strong", "c": [{"t": "Str", "c": "b"}, {"t": "Note", "c": []}, {"t": "Str", "c": "c"}]}]}, {"t": "Para", "c": [{"t": "Str", "c": "a"}, {"t": "Underline", "c": [{"t": "Str", "c": "b"}, {"t": "Note", "c": []}, {"t": "Str", "c": "c"}]}]}, {"t": "Para", "c": [{"t": "Str", "c": "a"}, {"t": "Strikeout", "c": [{"t": "Str", "c": "b"}, {"t": "Note", "c": []}, {"t": "Str", "c": "c"}]}]}]}"###;
    let expected = r###"a\emph{b}\footnote{}\emph{c}

a\textbf{b}\footnote{}\textbf{c}

a\ul{b}\footnote{}\ul{c}

a\st{b}\footnote{}\st{c}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn line_break_at_the_start_of_strong() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Str", "c": "a"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Strong", "c": [{"t": "Space"}, {"t": "LineBreak"}, {"t": "Str", "c": "b"}]}]}]}]}]}"###;
    let expected = r###"a\footnote{\textbf{ \strut \\
  b}}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn line_break_after_quoted_code() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Quoted", "c": [{"t": "SingleQuote"}, [{"t": "Code", "c": [["", [], []], "c"]}]]}, {"t": "LineBreak"}, {"t": "Str", "c": "b"}]}]}"###;
    let expected = r###"`\texttt{c}'\strut \\
b"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn definition_starts_with_a_loose_list() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "DefinitionList", "c": [[[{"t": "Str", "c": "t"}], [[{"t": "OrderedList", "c": [[1, {"t": "Decimal"}, {"t": "Period"}], [[{"t": "Para", "c": [{"t": "Str", "c": "a"}]}]]]}]]]]}]}"###;
    let expected = r###"\begin{description}
\item[t]
\hfill
\begin{enumerate}
\def\labelenumi{\arabic{enumi}.}
\item
  a
\end{enumerate}
\end{description}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn two_notes_in_a_note() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Str", "c": "a"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "x"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "one"}]}]}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "two"}]}]}]}]}]}]}"###;
    let expected = r###"a\footnote{x\pandocfootnotemark{1}\pandocfootnotemark{2}}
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
fn internal_link_in_underline() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Underline", "c": [{"t": "Link", "c": [["", [], []], [{"t": "Str", "c": "t"}], ["#x", ""]]}]}]}]}"###;
    let expected = r###"\ul{\hyperref[x]{t}}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn heading_takes_the_identifier_of_its_div() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["d1", [], []], [{"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "T"}]]}, {"t": "Para", "c": [{"t": "Str", "c": "x"}]}]]}]}"###;
    let expected = r###"\section{T}\label{d1}

x"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn short_caption_keeps_images() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Image", "c": [["", [], []], [{"t": "Str", "c": "i"}], ["a.png", ""]]}, {"t": "Str", "c": "c"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "n"}]}]}]}]], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "x"}]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"\begin{longtable}[]{@{}l@{}}
\caption[\pandocbounded{\includegraphics[keepaspectratio,alt={i}]{a.png}}c]{\pandocbounded{\includegraphics[keepaspectratio,alt={i}]{a.png}}c\pandocfootnotemark{1}}\tabularnewline
\toprule\noalign{}
\endfirsthead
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
fn caption_note_with_inner_figure() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Figure", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "Cap"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "t"}]}, {"t": "Figure", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "in"}]}]], [{"t": "Plain", "c": [{"t": "Str", "c": "x"}]}]]}]}]}]], [{"t": "Plain", "c": [{"t": "Str", "c": "y"}]}]]}]}"###;
    let expected = r###"\begin{figure}
\centering
y
\caption[Cap]{Cap\pandocfootnotemark{1}}
\end{figure}
\pandocfootnotetext{1}{t

  \begin{figure}
  \centering
  x
  \caption{in}
  \end{figure}}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn line_break_after_a_leading_line_break() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "LineBreak"}, {"t": "Space"}, {"t": "LineBreak"}, {"t": "Str", "c": "x"}]}]}"###;
    let expected = r###"\hfill\break
\\
x"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn line_break_after_code_in_a_figure_caption() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Figure", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Code", "c": [["", [], []], "c"]}, {"t": "LineBreak"}, {"t": "Str", "c": "y"}]}]], [{"t": "Plain", "c": [{"t": "Str", "c": "i"}]}]]}]}"###;
    let expected = r###"\begin{figure}
\centering
i
\caption{\protect\texttt{c}\strut \\
y}
\end{figure}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn line_break_after_a_dropped_note_in_a_heading() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [3, ["", [], []], [{"t": "Note", "c": []}, {"t": "LineBreak"}]]}, {"t": "Header", "c": [1, ["", [], []], [{"t": "Strong", "c": [{"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "n"}]}]}]}, {"t": "LineBreak"}, {"t": "Str", "c": "x"}]]}, {"t": "Header", "c": [1, ["", ["unnumbered"], []], [{"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "n"}]}]}, {"t": "LineBreak"}, {"t": "Str", "c": "x"}]]}]}"###;
    let expected = r###"\subsubsection[\hfill\break
]{\texorpdfstring{\footnote{}\\
}{ }}

\section[\hfill\break
x]{\texorpdfstring{\textbf{\footnote{n}}\\
x}{ x}}

\section*{\texorpdfstring{\footnote{n}\\
x}{ x}}
\addcontentsline{toc}{section}{\hfill\break
x}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn line_break_after_a_note_in_a_short_caption() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Figure", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Strong", "c": [{"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "n"}]}]}, {"t": "LineBreak"}]}]}]], [{"t": "Plain", "c": [{"t": "Str", "c": "x"}]}]]}]}"###;
    let expected = r###"\begin{figure}
\centering
x
\caption[\textbf{\\
}]{\textbf{\pandocfootnotemark{1}\\
}}
\end{figure}
\pandocfootnotetext{1}{n}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn note_texts_after_a_figure_at_the_start_of_a_definition() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "DefinitionList", "c": [[[{"t": "Str", "c": "t"}], [[{"t": "Figure", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "a"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "na"}]}]}]}]], [{"t": "Plain", "c": [{"t": "Str", "c": "b"}]}]]}]]]]}, {"t": "Para", "c": [{"t": "Str", "c": "p"}]}, {"t": "DefinitionList", "c": [[[{"t": "Str", "c": "t"}], [[{"t": "Figure", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "b"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "nb"}]}]}]}]], [{"t": "Plain", "c": [{"t": "Str", "c": "b"}]}]]}]]], [[{"t": "Str", "c": "u"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "tn"}]}]}], [[{"t": "Para", "c": [{"t": "Str", "c": "q"}]}]]], [[{"t": "Str", "c": "v"}], [[{"t": "Figure", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "nc"}]}]}]}]], [{"t": "Plain", "c": [{"t": "Str", "c": "b"}]}]]}], [{"t": "Figure", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "d"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "nd"}]}]}]}]], [{"t": "Plain", "c": [{"t": "Str", "c": "b"}]}]]}]]]]}]}"###;
    let expected = r###"\begin{description}
\item[t]
\begin{figure}
\centering
b
\caption[a]{a\pandocfootnotemark{1}}
\end{figure}
\end{description}
\pandocfootnotetext{1}{na}

p

\begin{description}
\item[t]
\begin{figure}
\centering
b
\caption[b]{b\pandocfootnotemark{2}}
\end{figure}
\item[u\pandocfootnotemark{3}]
q
\item[v]
\begin{figure}
\centering
b
\caption[c]{c\pandocfootnotemark{4}}
\end{figure}

\begin{figure}
\centering
b
\caption[d]{d\pandocfootnotemark{5}}
\end{figure}
\pandocfootnotetext{2}{nb}
\pandocfootnotetext{3}{tn}
\pandocfootnotetext{4}{nc}
\pandocfootnotetext{5}{nd}
\end{description}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn note_texts_of_a_figure_in_a_footnote() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Str", "c": "a"}, {"t": "Note", "c": [{"t": "Figure", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "e"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "ne"}]}]}]}]], [{"t": "Plain", "c": [{"t": "Str", "c": "b"}]}]]}]}, {"t": "Str", "c": "z"}]}, {"t": "Para", "c": [{"t": "Str", "c": "a"}, {"t": "Note", "c": [{"t": "Figure", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "f"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "nf"}]}]}]}]], [{"t": "Plain", "c": [{"t": "Str", "c": "b"}]}]]}, {"t": "Table", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "g"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "ng"}]}]}]}]], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}]}]]]]]]], [["", [], []], []]]}]}, {"t": "Str", "c": "z"}]}]}"###;
    let expected = r###"a\footnote{
  \begin{figure}
  \centering
  b
  \caption[e]{e\pandocfootnotemark{1}}
  \end{figure}}z
\pandocfootnotetext{1}{ne}

a\footnote{
  \begin{figure}
  \centering
  b
  \caption[f]{f\pandocfootnotemark{2}}
  \end{figure}

  \begin{longtable}[]{@{}l@{}}
  \caption[g]{g\pandocfootnotemark{3}}\tabularnewline
  \toprule\noalign{}
  \endfirsthead
  \endhead
  \bottomrule\noalign{}
  \endlastfoot
  c \\
  \end{longtable}
  \pandocfootnotetext{2}{nf}
  \pandocfootnotetext{3}{ng}}z"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn note_texts_before_a_table() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "DefinitionList", "c": [[[{"t": "Str", "c": "t"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "tn"}]}]}], [[{"t": "Table", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "h"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "nh"}]}]}]}]], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}]}]]]]]]], [["", [], []], []]]}]]]]}, {"t": "Table", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "j"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "nj"}]}]}]}]], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}], [{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Figure", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "i"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "ni"}]}]}]}]], [{"t": "Plain", "c": [{"t": "Str", "c": "b"}]}]]}]], [["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "cn"}]}]}]}]]]]]]], [["", [], []], []]]}, {"t": "Table", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "k"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "nk"}]}]}]}]], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "cn"}]}]}]}, {"t": "Table", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "l"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "nl"}]}]}]}]], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}]}]]]]]]], [["", [], []], []]]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"\begin{description}
\item[t\pandocfootnotemark{1}]
\begin{longtable}[]{@{}l@{}}
\caption[h]{h\pandocfootnotemark{2}}\tabularnewline
\toprule\noalign{}
\endfirsthead
\endhead
\bottomrule\noalign{}
\endlastfoot
c \\
\end{longtable}
\pandocfootnotetext{1}{tn}
\pandocfootnotetext{2}{nh}
\end{description}

\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 2\tabcolsep) * \real{0.5000}}
  >{\raggedright\arraybackslash}p{(\linewidth - 2\tabcolsep) * \real{0.5000}}@{}}
\caption[j]{j\pandocfootnotemark{3}}\tabularnewline
\toprule\noalign{}
\endfirsthead
\endhead
\bottomrule\noalign{}
\endlastfoot
\begin{figure}
\centering
b
\caption[i]{i\pandocfootnotemark{4}}
\end{figure} & c\pandocfootnotemark{5} \\
\end{longtable}
\pandocfootnotetext{3}{nj}
\pandocfootnotetext{4}{ni}
\pandocfootnotetext{5}{cn}

\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 0\tabcolsep) * \real{1.0000}}@{}}
\caption[k]{k\pandocfootnotemark{6}}\tabularnewline
\toprule\noalign{}
\endfirsthead
\endhead
\bottomrule\noalign{}
\endlastfoot
c\pandocfootnotemark{7}

\begin{longtable}[]{@{}l@{}}
\caption[l]{l\pandocfootnotemark{8}}\tabularnewline
\toprule\noalign{}
\endfirsthead
\endhead
\bottomrule\noalign{}
\endlastfoot
c \\
\end{longtable}
\pandocfootnotetext{6}{nk}
\pandocfootnotetext{7}{cn}
\pandocfootnotetext{8}{nl} \\
\end{longtable}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn figure_caption_before_a_lone_table() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Figure", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Math", "c": [{"t": "InlineMath"}, "x"]}]}]], [{"t": "Table", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "SoftBreak"}, {"t": "LineBreak"}, {"t": "Str", "c": "a"}]}]], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}]}]]]]]]], [["", [], []], []]]}]]}, {"t": "Figure", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "f"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "nf"}]}]}]}]], [{"t": "Table", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "g"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "ng"}]}]}]}]], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}]}]]]]]]], [["", [], []], []]]}]]}, {"t": "Figure", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "f"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "nf"}]}]}]}]], [{"t": "Table", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "h"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "nh"}]}]}]}]], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "c"}]}]]]]]]], [["", [], []], []]]}, {"t": "Para", "c": [{"t": "Str", "c": "x"}]}]]}]}"###;
    let expected = r###"\begin{longtable}[]{@{}l@{}}
\caption{ \\
a}\tabularnewline
\toprule\noalign{}
\endfirsthead
\endhead
\bottomrule\noalign{}
\endlastfoot
c \\
\end{longtable}

\begin{longtable}[]{@{}l@{}}
\caption[g]{g\pandocfootnotemark{2}}\tabularnewline
\toprule\noalign{}
\endfirsthead
\endhead
\bottomrule\noalign{}
\endlastfoot
c \\
\end{longtable}
\pandocfootnotetext{1}{nf}
\pandocfootnotetext{2}{ng}

\begin{minipage}[t]{0.45\linewidth}
\begin{longtable}[]{@{}l@{}}
\caption[h]{h\pandocfootnotemark{4}}\tabularnewline
\toprule\noalign{}
\endfirsthead
\endhead
\bottomrule\noalign{}
\endlastfoot
c \\
\end{longtable}
\pandocfootnotetext{3}{nf}
\pandocfootnotetext{4}{nh}
\end{minipage}
\hfill
\begin{minipage}[t]{0.45\linewidth}
x
\end{minipage}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn figures_in_minipage_cells() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidth", "c": 0.5}]], [["", [], []], []], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Figure", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "f"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "nf"}]}]}]}]], [{"t": "Para", "c": [{"t": "Str", "c": "x"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "nx"}]}]}]}]]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Figure", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Str", "c": "f"}]}]], [{"t": "Para", "c": [{"t": "Str", "c": "x"}]}, {"t": "Para", "c": [{"t": "Str", "c": "y"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "ny"}]}]}]}]]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Figure", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Code", "c": [["", [], []], "x"]}, {"t": "LineBreak"}]}]], [{"t": "Para", "c": [{"t": "Code", "c": [["", [], []], "x"]}, {"t": "LineBreak"}, {"t": "Str", "c": "b"}]}]]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Figure", "c": [["", [], []], [null, []], [{"t": "Para", "c": [{"t": "Str", "c": "x"}]}]]}]]]], [["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Figure", "c": [["", [], []], [null, []], [{"t": "RawBlock", "c": ["html", "r"]}, {"t": "RawBlock", "c": ["html", "r"]}]]}]]]]]]], [["", [], []], []]]}]}"###;
    let expected = r###"{\def\LTcaptype{none} % do not increment counter
\begin{longtable}[]{@{}
  >{\raggedright\arraybackslash}p{(\linewidth - 0\tabcolsep) * \real{0.5000}}@{}}
\toprule\noalign{}
\endhead
\bottomrule\noalign{}
\endlastfoot
\begin{minipage}[t]{\linewidth}\raggedright
\begin{center}
x\pandocfootnotemark{2}

f\pandocfootnotemark{1}
\end{center}
\end{minipage} \\
\begin{minipage}[t]{\linewidth}\raggedright
\begin{center}
\begin{minipage}[t]{0.45\linewidth}
x
\end{minipage}
\hfill
\begin{minipage}[t]{0.45\linewidth}
y\pandocfootnotemark{3}
\end{minipage}

f
\end{center}
\end{minipage} \\
\begin{minipage}[t]{\linewidth}\raggedright
\begin{center}
\texttt{x}\strut \\
b

\protect\texttt{x}\strut \\
\end{center}\strut
\end{minipage} \\
\begin{minipage}[t]{\linewidth}\raggedright
\begin{center}
x

\end{center}
\end{minipage} \\
\begin{minipage}[t]{\linewidth}\raggedright
\begin{center}
\begin{minipage}[t]{0.45\linewidth}
\end{minipage}
\hfill
\begin{minipage}[t]{0.45\linewidth}
\end{minipage}

\end{center}
\end{minipage} \\
\end{longtable}
}
\pandocfootnotetext{1}{nf}
\pandocfootnotetext{2}{nx}
\pandocfootnotetext{3}{ny}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn figure_in_a_quote_beside_code_in_a_figure() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Figure", "c": [["", [], []], [null, []], [{"t": "CodeBlock", "c": [["", [], []], "x"]}, {"t": "BlockQuote", "c": [{"t": "Figure", "c": [["", [], []], [null, []], []]}]}]]}]}"###;
    let expected = r###"\begin{figure}
\centering
\begin{minipage}[t]{0.45\linewidth}
\begin{verbatim}
x
\end{verbatim}
\end{minipage}
\hfill
\begin{minipage}[t]{0.45\linewidth}
\begin{quote}
\centering
\caption{}
\end{quote}
\end{minipage}
\caption{}
\end{figure}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn block_anchors_in_a_note_in_a_heading() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "t"}, {"t": "Note", "c": [{"t": "CodeBlock", "c": [["c1", [], []], "x"]}]}]]}, {"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "t"}, {"t": "Note", "c": [{"t": "BulletList", "c": [[{"t": "Div", "c": [["d1", [], []], [{"t": "Para", "c": [{"t": "Str", "c": "x"}]}]]}]]}]}]]}, {"t": "Para", "c": [{"t": "Str", "c": "p"}, {"t": "Note", "c": [{"t": "CodeBlock", "c": [["c2", [], []], "x"]}]}]}]}"###;
    let expected = r###"\section[t]{\texorpdfstring{t\footnote{\protect\hypertarget{c1}{}%
\begin{Verbatim}
x
\end{Verbatim}
}}{t}}

\section[t]{\texorpdfstring{t\footnote{\begin{itemize}
  \item
    \protect\hypertarget{d1}{}
    x
  \end{itemize}}}{t}}

p\footnote{\protect\phantomsection\label{c2}%
\begin{Verbatim}
x
\end{Verbatim}
}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn code_in_underline_and_strikeout_in_a_caption() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Figure", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Underline", "c": [{"t": "Code", "c": [["", [], []], "x"]}]}, {"t": "Space"}, {"t": "Code", "c": [["", [], []], "y"]}, {"t": "Space"}, {"t": "Strikeout", "c": [{"t": "Code", "c": [["", ["python"], []], "x=1"]}]}]}]], [{"t": "Plain", "c": [{"t": "Str", "c": "b"}]}]]}]}"###;
    let expected = r###"\begin{figure}
\centering
b
\caption{\ul{\mbox{\texttt{x}}} \protect\texttt{y}
\st{\mbox{\VERB|\NormalTok{x}\OperatorTok{=}\DecValTok{1}|}}}
\end{figure}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn line_break_after_code_at_the_start_of_a_definition() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "DefinitionList", "c": [[[{"t": "Str", "c": "t"}], [[{"t": "LineBlock", "c": [[{"t": "Code", "c": [["", [], []], "x"]}], []]}], [{"t": "Para", "c": [{"t": "Code", "c": [["", [], []], "x"]}, {"t": "LineBreak"}, {"t": "Str", "c": "b"}]}]]], [[{"t": "Code", "c": [["", [], []], "c"]}], [[{"t": "Para", "c": [{"t": "Code", "c": [["", [], []], "x"]}, {"t": "LineBreak"}, {"t": "Str", "c": "b"}]}]]], [[{"t": "Str", "c": "u"}], [[{"t": "BlockQuote", "c": [{"t": "Para", "c": [{"t": "Code", "c": [["", [], []], "x"]}, {"t": "LineBreak"}, {"t": "Str", "c": "b"}]}]}]]]]}]}"###;
    let expected = r###"\begin{description}
\item[t]
\texttt{x}\\

\texttt{x}\strut \\
b
\item[\texttt{c}]
\texttt{x}\\
b
\item[u]
\begin{quote}
\texttt{x}\strut \\
b
\end{quote}
\end{description}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn list_in_a_list_in_a_definition() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "DefinitionList", "c": [[[{"t": "Str", "c": "t"}], [[{"t": "BulletList", "c": [[{"t": "BulletList", "c": [[{"t": "Plain", "c": [{"t": "Str", "c": "x"}]}]]}]]}]]]]}]}"###;
    let expected = r###"\begin{description}
\tightlist
\item[t]
\hfill
\begin{itemize}
\tightlist
\item
  \hfill
  \begin{itemize}
  \tightlist
  \item
    x
  \end{itemize}
\end{itemize}
\end{description}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn list_in_a_quote_in_a_definition() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "DefinitionList", "c": [[[{"t": "Str", "c": "t"}], [[{"t": "BlockQuote", "c": [{"t": "BulletList", "c": [[{"t": "Plain", "c": [{"t": "Str", "c": "x"}]}]]}]}]]]]}]}"###;
    let expected = r###"\begin{description}
\item[t]
\begin{quote}
\hfill
\begin{itemize}
\tightlist
\item
  x
\end{itemize}
\end{quote}
\end{description}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn list_in_a_second_definition() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "DefinitionList", "c": [[[{"t": "Str", "c": "t"}], [[{"t": "Para", "c": [{"t": "Str", "c": "p"}]}], [{"t": "BulletList", "c": [[{"t": "Plain", "c": [{"t": "Str", "c": "x"}]}]]}]]]]}]}"###;
    let expected = r###"\begin{description}
\item[t]
p

\begin{itemize}
\tightlist
\item
  x
\end{itemize}
\end{description}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn list_after_a_paragraph_in_a_div_in_a_definition() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "DefinitionList", "c": [[[{"t": "Str", "c": "t"}], [[{"t": "Div", "c": [["", [], []], [{"t": "Para", "c": [{"t": "Str", "c": "p"}]}, {"t": "BulletList", "c": [[{"t": "BulletList", "c": [[{"t": "Plain", "c": [{"t": "Str", "c": "x"}]}]]}]]}]]}]]]]}]}"###;
    let expected = r###"\begin{description}
\item[t]
p

\hfill
\begin{itemize}
\tightlist
\item
  \hfill
  \begin{itemize}
  \tightlist
  \item
    x
  \end{itemize}
\end{itemize}
\end{description}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn lists_in_later_items_in_a_definition() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "DefinitionList", "c": [[[{"t": "Str", "c": "t"}], [[{"t": "BulletList", "c": [[{"t": "Plain", "c": [{"t": "Str", "c": "x"}]}], [{"t": "Plain", "c": [{"t": "Str", "c": "x"}]}, {"t": "BulletList", "c": [[{"t": "Plain", "c": [{"t": "Str", "c": "x"}]}]]}], [{"t": "BulletList", "c": [[{"t": "Plain", "c": [{"t": "Str", "c": "x"}]}]]}]]}]]]]}]}"###;
    let expected = r###"\begin{description}
\tightlist
\item[t]
\hfill
\begin{itemize}
\tightlist
\item
  x
\item
  x

  \hfill
  \begin{itemize}
  \tightlist
  \item
    x
  \end{itemize}
\item
  \hfill
  \begin{itemize}
  \tightlist
  \item
    x
  \end{itemize}
\end{itemize}
\end{description}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn list_after_a_div_in_a_definition() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "DefinitionList", "c": [[[{"t": "Str", "c": "t"}], [[{"t": "Div", "c": [["", [], []], [{"t": "LineBlock", "c": [[{"t": "Str", "c": "l"}]]}, {"t": "Para", "c": [{"t": "Str", "c": "p"}]}]]}, {"t": "OrderedList", "c": [[1, {"t": "Decimal"}, {"t": "Period"}], [[{"t": "Plain", "c": [{"t": "Str", "c": "x"}]}]]]}]]]]}]}"###;
    let expected = r###"\begin{description}
\item[t]
l

p

\begin{enumerate}
\def\labelenumi{\arabic{enumi}.}
\tightlist
\item
  x
\end{enumerate}
\end{description}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn listings_code_in_a_heading() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [1, ["h", [], []], [{"t": "Str", "c": "The"}, {"t": "Space"}, {"t": "Code", "c": [["", [], []], "c"]}]]}]}"###;
    let expected = r###"\section{\texorpdfstring{The \texttt{c}}{The c}}\label{h}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
            options.listings = true;
        }),
        expected
    );
}

#[test]
fn listings_code_in_a_term() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "DefinitionList", "c": [[[{"t": "Code", "c": [["", [], []], "-v"]}], [[{"t": "Plain", "c": [{"t": "Str", "c": "x"}]}]]]]}]}"###;
    let expected = r###"\begin{description}
\tightlist
\item[\texttt{-v}]
x
\end{description}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
            options.listings = true;
        }),
        expected
    );
}

#[test]
fn listings_code_in_a_caption() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Figure", "c": [["", [], []], [null, [{"t": "Plain", "c": [{"t": "Code", "c": [["", [], []], "cap"]}]}]], [{"t": "Plain", "c": [{"t": "Image", "c": [["", [], []], [], ["a.png", ""]]}]}]]}]}"###;
    let expected = r###"\begin{figure}
\centering
\pandocbounded{\includegraphics[keepaspectratio]{a.png}}
\caption{\protect\passthrough{\lstinline!cap!}}
\end{figure}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
            options.listings = true;
        }),
        expected
    );
}

#[test]
fn image_path_with_brackets() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Image", "c": [["", [], []], [{"t": "Str", "c": "alt"}], ["a[1]^`{|}.png", ""]]}]}]}"###;
    let expected = r###"\pandocbounded{\includegraphics[keepaspectratio,alt={alt}]{a\%5B1\%5D\%5E\%60\%7B\%7C\%7D.png}}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn identifiers_with_special_characters() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Span", "c": [["a[b%c#d\\e", [], []], [{"t": "Str", "c": "x"}]]}, {"t": "Link", "c": [["", [], []], [{"t": "Str", "c": "y"}], ["#a%5Bb%c#d\\e", ""]]}]}]}"###;
    let expected = r###"\protect\phantomsection\label{aux5cux255Bbux5cux25cux5cux23dux2fe}{x}\hyperref[aux5cux255Bbux5cux25cux5cux23dux2fe]{y}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn raw_block_in_a_caption() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Figure", "c": [["", [], []], [null, [{"t": "RawBlock", "c": ["latex", "x"]}]], []]}]}"###;
    let expected = r###"\begin{figure}
\centering
\caption{x}
\end{figure}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn blocks_in_a_caption() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Figure", "c": [["", [], []], [null, [{"t": "Para", "c": [{"t": "Str", "c": "a"}]}, {"t": "CodeBlock", "c": [["", [], []], "c d"]}, {"t": "HorizontalRule"}, {"t": "BulletList", "c": [[{"t": "Plain", "c": [{"t": "Str", "c": "b"}]}], [{"t": "Plain", "c": [{"t": "Str", "c": "c"}]}]]}, {"t": "DefinitionList", "c": [[[{"t": "Str", "c": "t"}], [[{"t": "Plain", "c": [{"t": "Str", "c": "d"}]}]]]]}, {"t": "LineBlock", "c": [[{"t": "Str", "c": "l"}], [{"t": "Str", "c": "m"}]]}, {"t": "Table", "c": [["", [], []], [null, []], [[{"t": "AlignDefault"}, {"t": "ColWidthDefault"}], [{"t": "AlignDefault"}, {"t": "ColWidthDefault"}]], [["", [], []], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "h1"}]}]], [["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "h2"}]}]]]]]], [[["", [], []], 0, [], [[["", [], []], [[["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "b1"}]}]], [["", [], []], {"t": "AlignDefault"}, 1, 1, [{"t": "Plain", "c": [{"t": "Str", "c": "b2"}]}]]]]]]], [["", [], []], []]]}]], [{"t": "Plain", "c": [{"t": "Str", "c": "i"}]}]]}]}"###;
    let expected = r###"\begin{figure}
\centering
i
\caption{a\\
\protect\texttt{c\ d}\strut \\
\strut \\
bc\\
t: d\\
l\\
m\\
h1h2\\
b1b2}
\end{figure}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn code_note_in_emphasis() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Emph", "c": [{"t": "Note", "c": [{"t": "CodeBlock", "c": [["", [], []], "x"]}]}]}]}]}"###;
    let expected = r###"\emph{}\footnote{\begin{Verbatim}
x
\end{Verbatim}
}\emph{}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn list_note_in_strong_in_emphasis() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Emph", "c": [{"t": "Str", "c": "a"}, {"t": "Strong", "c": [{"t": "Str", "c": "b"}, {"t": "Note", "c": [{"t": "BulletList", "c": [[{"t": "Para", "c": [{"t": "Str", "c": "l"}]}]]}]}, {"t": "Str", "c": "c"}]}, {"t": "Str", "c": "d"}]}]}]}"###;
    let expected = r###"\emph{a\textbf{b}}\footnote{\begin{itemize}
  \item
    l
  \end{itemize}}\emph{\textbf{c}d}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn code_note_in_strikeout() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Strikeout", "c": [{"t": "Str", "c": "a"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "p"}]}, {"t": "CodeBlock", "c": [["", [], []], "x"]}]}]}]}]}"###;
    let expected = r###"\st{a}\footnote{p

\begin{Verbatim}
x
\end{Verbatim}
}\st{}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn paragraph_note_stays_in_emphasis() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Emph", "c": [{"t": "Str", "c": "a"}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Str", "c": "x"}]}]}]}]}, {"t": "Para", "c": [{"t": "SmallCaps", "c": [{"t": "Str", "c": "a"}, {"t": "Note", "c": [{"t": "CodeBlock", "c": [["", [], []], "x"]}]}]}]}]}"###;
    let expected = r###"\emph{a\footnote{x}}

\textsc{a\footnote{\begin{Verbatim}
x
\end{Verbatim}
}}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn end_of_verbatim_in_a_note() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Note", "c": [{"t": "CodeBlock", "c": [["", [], []], "\\end{Verbatim}"]}]}]}, {"t": "Para", "c": [{"t": "Note", "c": [{"t": "CodeBlock", "c": [["", [], []], "\\end{verbatim}"]}]}]}]}"###;
    let expected = r###"\footnote{\begin{Shaded}
\begin{Highlighting}[]
\NormalTok{\textbackslash{}end\{Verbatim\}}
\end{Highlighting}
\end{Shaded}
}

\footnote{\begin{Verbatim}
\end{verbatim}
\end{Verbatim}
}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn control_words_before_unicode_characters() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Str", "c": "a'\u00a0b<\u2028c|\u2029d~\u0085e\\\u202ff'\u0345g'\u2160h'\u24b6i'\u1c89j'\u00e9k'\u3000l'\u1680m"}]}]}"###;
    let expected = r###"a\textquotesingle~b\textless c\textbar d\textasciitildee\textbackslash\,f\textquotesingleͅg\textquotesingleⅠh\textquotesingleⒶi\textquotesingleᲉj\textquotesingle ék\textquotesingle{}　l\textquotesingle{} m"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn unicode_line_separators_in_a_url() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Link", "c": [["", [], []], [{"t": "Str", "c": "l"}], ["http://x.org/a\u2028b\u0085c\u2029d\u00a0e f", ""]]}]}]}"###;
    let expected = r###"\href{http://x.org/a bc d\%C2\%A0e\%20f}{l}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}
