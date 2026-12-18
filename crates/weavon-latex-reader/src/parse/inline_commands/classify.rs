use super::*;

#[inline]
pub(in super::super) fn is_latex_block_only(name: &str) -> bool {
    let bytes = name.as_bytes();
    let Some(&b0) = bytes.first() else {
        return false;
    };
    if !matches!(
        b0,
        b'a' | b'b'
            | b'c'
            | b'd'
            | b'e'
            | b'f'
            | b'g'
            | b'i'
            | b'l'
            | b'm'
            | b'n'
            | b'p'
            | b'r'
            | b's'
            | b't'
            | b'u'
            | b'D'
            | b'E'
    ) || bytes.last() == Some(&b'k')
        || (b0 == b't' && bytes.get(1) == Some(&b'e'))
    {
        return false;
    }
    is_block_only(name)
        || weavon_ast::is_name!(name, "minisec" | "endinput" | "subfile" | "epigraph")
}

pub(in super::super) fn is_latex_unknown_command(name: &str, native: bool) -> bool {
    is_unknown_command_for_mode(name, native)
        && !is_latex_block_only(name)
        && !weavon_ast::is_name!(
            name,
            "vdots"
                | "lettrine"
                | "alert"
                | "hl"
                | "passthrough"
                | "pandocbounded"
                | "faCheck"
                | "faClose"
                | "faTimes"
                | "faRemove"
        )
}

pub(in super::super) fn is_meta_command(name: &str) -> bool {
    weavon_ast::is_name!(
        name,
        "title"
            | "subtitle"
            | "author"
            | "date"
            | "address"
            | "dedication"
            | "extratitle"
            | "lowertitleback"
            | "publishers"
            | "subject"
            | "titlehead"
            | "uppertitleback"
    )
}

pub(crate) fn is_block_only(name: &str) -> bool {
    SectionUnit::from_name(name).is_some()
        || is_meta_command(name)
        || weavon_ast::is_name!(
            name,
            "item"
                | "rule"
                | "centerline"
                | "maketitle"
                | "caption"
                | "documentclass"
                | "bibliography"
                | "addbibresource"
                | "bibliographystyle"
                | "usepackage"
                | "listoffigures"
                | "listoftables"
                | "newtheorem"
                | "theoremstyle"
                | "addtocounter"
                | "graphicspath"
                | "setmainlanguage"
                | "setdefaultlanguage"
                | "lstinputlisting"
                | "raggedright"
                | "parbox"
                | "include"
                | "ExplSyntaxOn"
                | "ExplSyntaxOff"
                | "DeclareTitlecaseExclusions"
                | "blockquote"
                | "blockcquote"
                | "foreignblockquote"
        )
}

pub(super) fn is_size_or_fill(name: &str) -> bool {
    weavon_ast::is_name!(
        name,
        "small"
            | "footnotesize"
            | "large"
            | "Large"
            | "tiny"
            | "scriptsize"
            | "normalsize"
            | "huge"
            | "LARGE"
            | "Huge"
            | "rm"
            | "hfill"
            | "vfill"
    )
}

/// A command that the reader does not know. With `raw_tex`, it is raw TeX.
pub(crate) fn is_unknown_command(name: &str) -> bool {
    is_unknown_command_for_mode(name, false)
}

fn is_unknown_command_for_mode(name: &str, native: bool) -> bool {
    acronym_form(name).is_none()
        && language_command(name, native).is_none()
        && caption_term(name).is_none()
        && !(native && matches!(name, "RL" | "LR"))
        && !weavon_ast::is_name!(
            name,
            "emph"
                | "textit"
                | "textsl"
                | "textbf"
                | "underline"
                | "uline"
                | "ul"
                | "sout"
                | "st"
                | "textsc"
                | "textsuperscript"
                | "textsubscript"
                | "textsf"
                | "textrm"
                | "em"
                | "it"
                | "itshape"
                | "sl"
                | "slshape"
                | "bf"
                | "bfseries"
                | "texttt"
                | "textnhtt"
                | "nhttfamily"
                | "nohyphens"
                | "tt"
                | "ttfamily"
                | "scshape"
                | "textup"
                | "textmd"
                | "textnormal"
                | "vbox"
                | "nolinkurl"
                | "hyperlink"
                | "hyperref"
                | "hypertarget"
                | "textcolor"
                | "colorbox"
                | "gls"
                | "Gls"
                | "glspl"
                | "ac"
                | "foreignquote"
                | "hyphenquote"
                | "foreignlanguage"
                | "vref"
                | "MakeUppercase"
                | "MakeLowercase"
                | "MakeTitlecase"
                | "NoCaseChange"
                | "uppercase"
                | "lowercase"
                | "SI"
                | "SIrange"
                | "si"
                | "unit"
                | "qty"
                | "qtylist"
                | "qtyrange"
                | "ang"
                | "num"
                | "numlist"
                | "numrange"
                | "SIlist"
                | "ensuremath"
                | "footnotemark"
                | "footnotetext"
                | "pandocfootnotemark"
                | "pandocfootnotetext"
                | "t"
                | "lstinline"
                | "mintinline"
                | "hskip"
                | "vskip"
                | "kern"
                | "mbox"
                | "hbox"
                | "LaTeX"
                | "TeX"
                | "ldots"
                | "newline"
                | "NeedsTeXFormat"
                | "dots"
                | "footnote"
                | "thanks"
                | "url"
                | "href"
                | "label"
                | "caption"
                | "ref"
                | "eqref"
                | "autoref"
                | "cref"
                | "Cref"
                | "pageref"
                | "includegraphics"
                | "c"
                | "v"
                | "u"
                | "H"
                | "r"
                | "k"
                | "d"
                | "b"
                | "verb"
                | "input"
                | "include"
                | "today"
                | "nocite"
                | "enquote"
                | "texorpdfstring"
                | "char"
                | "ifdim"
                | "footcite"
                | "citetext"
                | "begin"
                | "end"
                | "item"
        )
        && !is_size_or_fill(name)
        && !is_block_only(name)
        && letter_symbol(name).is_none()
        && citation_mode(name).is_none()
        && multi_citation_mode(name).is_none()
}
