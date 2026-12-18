use super::*;

#[test]
fn natbib_without_citations() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Cite", "c": [[], [{"t": "Str", "c": "x"}]]}]}]}"###;
    let expected = r###"\citep{}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
            options.cite_method = CiteMethod::Natbib;
        }),
        expected
    );
}

#[test]
fn empty_refs_div() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Str", "c": "x"}]}, {"t": "Div", "c": [["refs", [], []], []]}]}"###;
    let expected = r###"x

\protect\phantomsection\label{refs}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn empty_refs_div_with_natbib() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Str", "c": "x"}]}, {"t": "Div", "c": [["refs", [], []], []]}]}"###;
    let expected = r###"x"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
            options.cite_method = CiteMethod::Natbib;
        }),
        expected
    );
}

#[test]
fn full_refs_div_with_biblatex() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Str", "c": "x"}]}, {"t": "Div", "c": [["refs", [], []], [{"t": "Para", "c": [{"t": "Str", "c": "y"}]}]]}]}"###;
    let expected = r###"x"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
            options.cite_method = CiteMethod::Biblatex;
        }),
        expected
    );
}

#[test]
fn last_empty_section_with_natbib() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Str", "c": "a"}]}, {"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "References"}]]}]}"###;
    let expected = r###"a"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
            options.cite_method = CiteMethod::Natbib;
        }),
        expected
    );
}

#[test]
fn last_section_with_refs_with_biblatex() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Str", "c": "a"}]}, {"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "Other"}]]}, {"t": "Div", "c": [["refs", [], []], []]}]}"###;
    let expected = r###"\begin{frame}
a
\end{frame}"###;
    assert_eq!(
        render(input, "beamer", |options| {
            let _ = &options;
            options.cite_method = CiteMethod::Biblatex;
        }),
        expected
    );
}

#[test]
fn refs_div_between_sections_with_natbib() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "Refs"}]]}, {"t": "Div", "c": [["refs", [], []], []]}, {"t": "Header", "c": [1, ["", [], []], [{"t": "Str", "c": "After"}]]}, {"t": "Para", "c": [{"t": "Str", "c": "y"}]}]}"###;
    let expected = r###"\section{Refs}

\section{After}

y"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
            options.cite_method = CiteMethod::Natbib;
        }),
        expected
    );
}

#[test]
fn last_subsection_stays_with_natbib() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Str", "c": "a"}]}, {"t": "Header", "c": [2, ["", [], []], [{"t": "Str", "c": "R"}]]}]}"###;
    let expected = r###"a

\subsection{R}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
            options.cite_method = CiteMethod::Natbib;
        }),
        expected
    );
}

#[test]
fn nested_refs_div_stays_with_natbib() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Div", "c": [["", [], []], [{"t": "Div", "c": [["refs", [], []], []]}]]}]}"###;
    let expected = r###"\protect\phantomsection\label{refs}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
            options.cite_method = CiteMethod::Natbib;
        }),
        expected
    );
}

#[test]
fn biblatex_suffix_of_spaces() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Cite", "c": [[{"citationId": "k", "citationPrefix": [], "citationSuffix": [{"t": "Space"}, {"t": "Space"}, {"t": "Str", "c": "x"}], "citationMode": {"t": "NormalCitation"}, "citationNoteNum": 0, "citationHash": 0}], []]}]}]}"###;
    let expected = r###"\autocite[ x]{k}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
            options.cite_method = CiteMethod::Biblatex;
        }),
        expected
    );
}

#[test]
fn biblatex_page_label_after_spaces() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Cite", "c": [[{"citationId": "k", "citationPrefix": [], "citationSuffix": [{"t": "Space"}, {"t": "Space"}, {"t": "Str", "c": "p."}, {"t": "Space"}, {"t": "Space"}, {"t": "Str", "c": "4"}], "citationMode": {"t": "NormalCitation"}, "citationNoteNum": 0, "citationHash": 0}], []]}]}]}"###;
    let expected = r###"\autocite[4]{k}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
            options.cite_method = CiteMethod::Biblatex;
        }),
        expected
    );
}

#[test]
fn natbib_suffix_with_a_brace_after_the_comma() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Cite", "c": [[{"citationId": "k", "citationPrefix": [], "citationSuffix": [{"t": "Str", "c": ",{}"}, {"t": "Space"}, {"t": "Str", "c": "x"}], "citationMode": {"t": "NormalCitation"}, "citationNoteNum": 0, "citationHash": 0}], []]}]}]}"###;
    let expected = r###"\citep[ x]{k}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
            options.cite_method = CiteMethod::Natbib;
        }),
        expected
    );
}

#[test]
fn biblatex_emphasized_locators() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Cite", "c": [[{"citationId": "k", "citationPrefix": [], "citationSuffix": [{"t": "Str", "c": ","}, {"t": "Space"}, {"t": "Emph", "c": [{"t": "Str", "c": "4"}]}, {"t": "Str", "c": ","}, {"t": "Space"}, {"t": "Strong", "c": [{"t": "Emph", "c": [{"t": "Str", "c": "p.\u00a05"}]}]}, {"t": "Space"}, {"t": "Emph", "c": [{"t": "Str", "c": "x"}]}], "citationMode": {"t": "NormalCitation"}, "citationNoteNum": 0, "citationHash": 0}], []]}]}]}"###;
    let expected = r###"\autocite[4, p.~5 \emph{x}]{k}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
            options.cite_method = CiteMethod::Biblatex;
        }),
        expected
    );
}

#[test]
fn biblatex_emphasis_without_a_number() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Cite", "c": [[{"citationId": "k", "citationPrefix": [], "citationSuffix": [{"t": "Str", "c": ","}, {"t": "Space"}, {"t": "Emph", "c": [{"t": "Str", "c": "iv"}]}], "citationMode": {"t": "NormalCitation"}, "citationNoteNum": 0, "citationHash": 0}], []]}]}]}"###;
    let expected = r###"\autocite[\emph{iv}]{k}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
            options.cite_method = CiteMethod::Biblatex;
        }),
        expected
    );
}

#[test]
fn babel_names_of_five_languages() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Span", "c": [["", [], [["lang", "as"]]], [{"t": "Str", "c": "x"}]]}, {"t": "Span", "c": [["", [], [["lang", "gu"]]], [{"t": "Str", "c": "x"}]]}, {"t": "Span", "c": [["", [], [["lang", "ie"]]], [{"t": "Str", "c": "x"}]]}, {"t": "Span", "c": [["", [], [["lang", "or"]]], [{"t": "Str", "c": "x"}]]}, {"t": "Span", "c": [["", [], [["lang", "ti"]]], [{"t": "Str", "c": "x"}]]}]}]}"###;
    let expected = r###"\foreignlanguage{assamese}{x}\foreignlanguage{gujarati}{x}\foreignlanguage{interlingua}{x}\foreignlanguage{oriya}{x}\foreignlanguage{ethiopic}{x}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn babel_name_of_geez() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Span", "c": [["", [], [["lang", "gez"]]], [{"t": "Str", "c": "x"}]]}]}]}"###;
    let expected = r###"\foreignlanguage{ethiopic}{x}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn citeproc_links_inside_citations() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Str", "c": "x"}, {"t": "Link", "c": [["", [], []], [{"t": "Str", "c": "o"}], ["#ref-a", ""]]}, {"t": "Cite", "c": [[{"citationId": "a", "citationPrefix": [], "citationSuffix": [], "citationMode": {"t": "NormalCitation"}, "citationNoteNum": 1, "citationHash": 0}], [{"t": "Str", "c": "("}, {"t": "Emph", "c": [{"t": "Link", "c": [["", [], []], [{"t": "Str", "c": "Doe"}], ["#ref-a_b", ""]]}]}, {"t": "Link", "c": [["", [], []], [{"t": "Str", "c": "y"}], ["#x", ""]]}, {"t": "Str", "c": ")"}]]}, {"t": "Note", "c": [{"t": "Para", "c": [{"t": "Cite", "c": [[], [{"t": "Link", "c": [["", [], []], [{"t": "Str", "c": "n"}], ["#ref-q", ""]]}]]}]}]}]}]}"###;
    let expected = r###"x\hyperref[ref-a]{o}(\emph{\citeproc{ref-a_b}{Doe}}\hyperref[x]{y})\footnote{\citeproc{ref-q}{n}}"###;
    assert_eq!(
        render(input, "latex", |options| {
            let _ = &options;
        }),
        expected
    );
}

#[test]
fn citeproc_links_inside_citations_in_beamer() {
    let input = r###"{"pandoc-api-version": [1, 23, 1, 2], "meta": {}, "blocks": [{"t": "Para", "c": [{"t": "Cite", "c": [[], [{"t": "Link", "c": [["", [], []], [{"t": "Str", "c": "w"}], ["#ref-a", ""]]}, {"t": "Link", "c": [["", [], []], [{"t": "Str", "c": "v"}], ["#x", ""]]}]]}]}]}"###;
    let expected = r###"\begin{frame}
\citeproc{ref-a}{w}\hyperlink{x}{v}
\end{frame}"###;
    assert_eq!(
        render(input, "beamer", |options| {
            let _ = &options;
        }),
        expected
    );
}
