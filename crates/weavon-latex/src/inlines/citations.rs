use super::*;

/// One part of a cleaned citation suffix.
#[derive(Debug, PartialEq)]
pub(super) enum SuffixPiece<'a> {
    /// Text of a `Str`, with locator braces removed.
    Text(String),
    /// Any other inline.
    Inline(&'a Inline),
    /// The contents of emphasis around a locator, which loses each level
    /// of emphasis.
    Unwrapped(&'a [Inline]),
}

pub(super) fn is_space(piece: &SuffixPiece<'_>) -> bool {
    matches!(
        piece,
        SuffixPiece::Inline(Inline::Space | Inline::SoftBreak)
    )
}

/// Removes a leading comma and locator braces from a citation suffix. For
/// biblatex it also removes a page label.
fn clean_suffix<'a>(
    suffix: &'a [Inline],
    biblatex: bool,
    lang: Option<&str>,
) -> Vec<SuffixPiece<'a>> {
    let mut items: Vec<SuffixPiece<'_>> = suffix
        .iter()
        .map(|inline| match inline {
            Inline::Str(text) => SuffixPiece::Text(text.replace(['{', '}'], "")),
            other => SuffixPiece::Inline(other),
        })
        .collect();
    // The pieces before `start` go away in one drain, so that a long run of
    // spaces costs linear time.
    let mut start = 0;
    if let Some(Inline::Str(text)) = suffix.first()
        && let Some(rest) = text.strip_prefix(',')
    {
        if rest.is_empty() {
            start = after_spaces(&items, 1);
        } else if let Some(first) = items.first_mut() {
            *first = SuffixPiece::Text(rest.replace(['{', '}'], ""));
        }
    }
    if biblatex {
        if let Some(label) = weavon_citeproc::biblatex_page_label(suffix, lang) {
            start = label.inline_index;
            if let Some(Inline::Str(text)) = suffix.get(start) {
                *items.at_mut(start) =
                    SuffixPiece::Text(text.at(label.byte_offset..).replace(['{', '}'], ""));
            }
        }
        // Biblatex sets the leading locators itself, so their emphasis goes.
        for piece in items.iter_mut().skip(start) {
            match piece {
                SuffixPiece::Text(text) if text == "," => {}
                SuffixPiece::Inline(Inline::Emph(inner) | Inline::Strong(inner))
                    if weavon_core::shared::stringify(inner)
                        .chars()
                        .any(|c| c.is_ascii_digit()) =>
                {
                    *piece = SuffixPiece::Unwrapped(inner);
                }
                other if is_space(other) => {}
                _ => break,
            }
        }
    }
    items.drain(..start);
    items
}

impl LatexWriter<'_> {
    pub(super) fn write_cite(&mut self, citations: &[Citation], inlines: &[Inline]) -> Result<()> {
        match self.options.cite_method {
            CiteMethod::Citeproc => {
                let was_in_cite = std::mem::replace(&mut self.in_cite, true);
                let res = self.write_inlines(inlines);
                self.in_cite = was_in_cite;
                res
            }
            CiteMethod::Natbib => self.write_natbib(citations),
            CiteMethod::Biblatex => self.write_biblatex(citations),
        }
    }

    /// Renders the optional arguments and the key of one citation.
    fn write_cite_arguments(
        &mut self,
        prefix: &[Inline],
        suffix: &[Inline],
        key: &str,
        biblatex: bool,
    ) -> Result<()> {
        let prefix_tape = self.record(|w| w.write_inlines(prefix))?;
        let suffix_tape = self.record(|w| {
            for piece in clean_suffix(suffix, biblatex, w.citation_lang.as_deref()) {
                match piece {
                    SuffixPiece::Text(text) => {
                        let escaped = w.escape(StringContext::Text, &text);
                        w.out.text(&escaped);
                    }
                    SuffixPiece::Inline(inline) => w.write_inline(inline)?,
                    SuffixPiece::Unwrapped(inlines) => {
                        let mut flat = Vec::new();
                        let budget = w.max_depth.saturating_sub(w.depth);
                        without_emphasis(inlines, &mut flat, budget)?;
                        w.write_inline_seq(flat.into_iter())?;
                    }
                }
            }
            Ok(())
        })?;
        match (prefix_tape.is_empty(), suffix_tape.is_empty()) {
            (true, true) => {
                self.out.recycle(prefix_tape);
                self.out.recycle(suffix_tape);
            }
            (true, false) => {
                self.out.recycle(prefix_tape);
                self.out.text("[");
                self.emit(suffix_tape);
                self.out.text("]");
            }
            (false, _) => {
                self.out.text("[");
                self.emit(prefix_tape);
                self.out.text("][");
                self.emit(suffix_tape);
                self.out.text("]");
            }
        }
        self.out.text_parts(&["{", key, "}"]);
        Ok(())
    }

    fn write_cite_command(
        &mut self,
        command: &str,
        citation: &Citation,
        biblatex: bool,
    ) -> Result<()> {
        self.out.text(command);
        self.write_cite_arguments(&citation.prefix, &citation.suffix, &citation.id, biblatex)
    }

    fn write_natbib(&mut self, citations: &[Citation]) -> Result<()> {
        self.write_natbib_with(citations, None)
    }

    /// Renders natbib citations. `first_mode` replaces the mode of the first citation.
    fn write_natbib_with(
        &mut self,
        citations: &[Citation],
        first_mode: Option<CitationMode>,
    ) -> Result<()> {
        let (Some(first), Some(last)) = (citations.first(), citations.last()) else {
            self.out.text("\\citep{}");
            return Ok(());
        };
        let mode_of = |index: usize, citation: &Citation| match first_mode {
            Some(mode) if index == 0 => mode,
            _ => citation.mode,
        };
        if citations.len() == 1 {
            let command = match mode_of(0, first) {
                CitationMode::AuthorInText => "\\citet",
                CitationMode::SuppressAuthor => "\\citeyearpar",
                CitationMode::NormalCitation => "\\citep",
            };
            return self.write_cite_command(command, first, false);
        }
        let all_normal = citations
            .iter()
            .enumerate()
            .all(|(index, c)| mode_of(index, c) == CitationMode::NormalCitation);
        let inner_affixes = citations.iter().skip(1).any(|c| !c.prefix.is_empty())
            || citations.iter().rev().skip(1).any(|c| !c.suffix.is_empty());
        if all_normal && !inner_affixes {
            let keys: Vec<&str> = citations.iter().map(|c| c.id.as_str()).collect();
            self.out.text("\\citep");
            return self.write_cite_arguments(&first.prefix, &last.suffix, &keys.join(", "), false);
        }
        if mode_of(0, first) == CitationMode::AuthorInText {
            self.out.text_parts(&["\\citeauthor{", &first.id, "}"]);
            self.out.space();
            return self.write_natbib_with(citations, Some(CitationMode::SuppressAuthor));
        }
        self.out.text("\\citetext{");
        for (index, citation) in citations.iter().enumerate() {
            if index > 0 {
                self.out.text("; ");
            }
            let command = match mode_of(index, citation) {
                CitationMode::AuthorInText => "\\citealt",
                CitationMode::SuppressAuthor => "\\citeyear",
                CitationMode::NormalCitation => "\\citealp",
            };
            self.write_cite_command(command, citation, false)?;
        }
        self.out.text("}");
        Ok(())
    }

    fn write_biblatex(&mut self, citations: &[Citation]) -> Result<()> {
        let Some(first) = citations.first() else {
            return Ok(());
        };
        let single = match first.mode {
            CitationMode::AuthorInText => "\\textcite",
            CitationMode::SuppressAuthor => "\\autocite*",
            CitationMode::NormalCitation => "\\autocite",
        };
        if citations.len() == 1 {
            return self.write_cite_command(single, first, true);
        }
        if citations
            .iter()
            .all(|c| c.prefix.is_empty() && c.suffix.is_empty())
        {
            let keys: Vec<&str> = citations.iter().map(|c| c.id.as_str()).collect();
            let joined = keys.join(",");
            self.out.text_parts(&[single, "{", &joined, "}"]);
            return Ok(());
        }
        let plural = match first.mode {
            CitationMode::AuthorInText => "\\textcites",
            CitationMode::SuppressAuthor => "\\autocites*",
            CitationMode::NormalCitation => "\\autocites",
        };
        self.out.text(plural);
        let mut rest = citations.iter().peekable();
        while let Some(citation) = rest.next() {
            let mut keys = citation.id.clone();
            if citation.suffix.is_empty() {
                while let Some(next) = rest.next_if(|c| c.prefix.is_empty() && c.suffix.is_empty())
                {
                    keys.push(',');
                    keys.push_str(&next.id);
                }
            }
            self.write_cite_arguments(&citation.prefix, &citation.suffix, &keys, true)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn citation_suffixes_lose_a_leading_comma_and_page_labels() {
        let text = |t: &str| SuffixPiece::Text(t.into());
        let suffix = vec![
            Inline::Str(",".into()),
            Inline::Space,
            Inline::Str("p.\u{a0}3".into()),
        ];
        assert_eq!(clean_suffix(&suffix, false, None), vec![text("p.\u{a0}3")]);
        assert_eq!(clean_suffix(&suffix, true, None), vec![text("3")]);
        let spaced = vec![Inline::Space, Inline::Str("{p.}".into())];
        assert_eq!(
            clean_suffix(&spaced, false, None),
            vec![SuffixPiece::Inline(&Inline::Space), text("p.")]
        );
        let labelled = vec![
            Inline::Space,
            Inline::Str("page".into()),
            Inline::Space,
            Inline::Str("3".into()),
        ];
        assert_eq!(clean_suffix(&labelled, true, None), vec![text("3")]);
        let comma_word = vec![Inline::Str(",x".into())];
        assert_eq!(clean_suffix(&comma_word, false, None), vec![text("x")]);
    }
}
