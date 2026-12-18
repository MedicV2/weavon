use super::*;
use weavon_core::shared::{IntoText, text_from};

impl<'a, 'c> Cold<'_, 'a, 'c> {
    pub(super) fn reference_command(
        &mut self,
        name: &str,
        source: &str,
        out: &mut Inlines,
    ) -> R<()> {
        match name {
            "url" => {
                let url = self.argument_text()?;
                let url = unescape(&self.expand_text(url)?, URL_ESCAPES);
                out.push(Inline::link(
                    Attr::new("", vec!["uri".into_text()], vec![]),
                    vec![Inline::Str(url.clone())],
                    Target::new(url, ""),
                ));
            }
            "nolinkurl" => {
                let url = unescape(&self.argument_text()?, URL_ESCAPES);
                out.push(Inline::code(Attr::default(), url));
            }
            "hyperlink" | "hypertarget" | "hyperref" => {
                let target = if name == "hyperref" {
                    if let Some(label) = self.bracket_tokens() {
                        self.require_link_text()?;
                        weavon_ast::join_text!("#", self.tokens_text(&label))
                    } else {
                        let url = self.argument_text()?;
                        self.as_ref().require_group_arg(true, true)?;
                        self.argument_tokens();
                        self.as_ref().require_group_arg(true, true)?;
                        self.argument_tokens();
                        self.require_text_argument()?;
                        url.into_string()
                    }
                } else {
                    let label = self.argument_text()?;
                    if name == "hyperlink" {
                        self.require_text_argument()?;
                        weavon_ast::join_text!("#", label)
                    } else {
                        self.require_link_text()?;
                        label.into_string()
                    }
                };
                let text = self.argument_inlines_untrimmed()?;
                if name == "hypertarget" {
                    out.push(Inline::span(Attr::new(target, vec![], vec![]), text));
                } else {
                    out.push(Inline::link(Attr::default(), text, Target::new(target, "")));
                }
            }
            "href" => {
                let url = self.argument_text()?;
                let url = unescape(&self.expand_text(url)?, URL_ESCAPES);
                self.require_link_text()?;
                let text = self.argument_inlines_untrimmed()?;
                out.push(Inline::link(Attr::default(), text, Target::new(url, "")));
            }
            "label" if self.raw_tex() => {
                // Pandoc keeps the label without its star.
                self.label_star();
                self.unknown_inline(source, out)?;
            }
            "label" => {
                self.label_star();
                let label = self.argument_text()?;
                if let Some(float) = self.floats.last_mut() {
                    float.label = Some(label.clone());
                }
                if let Some(number) = self.active_note {
                    let mut num = Text::default();
                    let _ = std::fmt::Write::write_fmt(&mut num, format_args!("{number}"));
                    self.section_numbers.push((label.clone(), num));
                }
                out.push(Inline::span(
                    Attr::new(label.clone(), vec![], vec![("label".into_text(), label)]),
                    vec![],
                ));
            }
            "ref" | "vref" | "eqref" | "autoref" | "cref" | "Cref" if self.raw_tex() => {
                self.unknown_inline(source, out)?;
            }
            "ref" | "vref" | "eqref" | "autoref" | "cref" | "Cref" => {
                self.has_section_refs = true;
                let label = self.argument_text()?;
                let kind = match name {
                    "vref" => "ref",
                    "autoref" | "cref" => "ref+label",
                    "Cref" => "ref+Label",
                    other => other,
                };
                let mut display = Text::with_capacity(label.len() + 2);
                display.push('[');
                display.push_str(&label);
                display.push(']');
                let mut url = Text::with_capacity(label.len() + 1);
                url.push('#');
                url.push_str(&label);
                out.push(Inline::link(
                    Attr::new(
                        "",
                        vec![],
                        vec![
                            ("reference-type".into_text(), text_from(kind)),
                            ("reference".into_text(), label),
                        ],
                    ),
                    vec![Inline::Str(display)],
                    Target::new(url, ""),
                ));
            }
            "includegraphics" => {
                self.star();
                let options = self.bracket_tokens().map(|tokens| {
                    let mut keep = without_comments();
                    tokens
                        .iter()
                        .filter(|tok| keep(tok))
                        .map(|tok| self.tok_text(tok))
                        .collect::<Text>()
                });
                let mut path = self.argument_text_with(false, without_comments())?;
                if !path.is_empty()
                    && std::path::Path::new(&path).extension().is_none()
                    && !self.context.host().file_exists(&path)
                {
                    for extension in [
                        "pdf", "png", "jpg", "jpeg", "mps", "jbig2", "jb2", "svg", "eps",
                    ] {
                        let mut candidate = Text::with_capacity(path.len() + 1 + extension.len());
                        candidate.push_str(&path);
                        candidate.push('.');
                        candidate.push_str(extension);
                        if self.context.host().file_exists(&candidate) {
                            path = candidate;
                            break;
                        }
                    }
                }
                let mut attr = Attr::default();
                let mut alt = text_from("image");
                for (key, value) in options.iter().flat_map(|text| key_value_options(text)) {
                    weavon_ast::match_name! { key,
                        "width" | "height" => {
                            attr.attributes.push((text_from(key), dimension(value)))
                        },
                        "alt" => alt = text_from(value),
                        _ => {}
                    }
                }
                let alt = vec![Inline::Str(alt)];
                out.push(Inline::image(attr, alt, Target::new(path, "")));
            }
            _ => return Err(self.stuck("has no reference command handler")),
        }
        Ok(())
    }

    pub(super) fn quoted_argument(&mut self, name: &str, out: &mut Inlines) -> R<()> {
        let starred = self.star();
        let language = if matches!(name, "foreignquote" | "hyphenquote") {
            babel_language(&self.argument_text()?, self.native_features)
        } else {
            None
        };
        let single = starred != (self.quote_kinds.last() == Some(&QuoteType::DoubleQuote));
        if name == "enquote" {
            self.skip_options()?;
        }
        let kind = if single {
            QuoteType::SingleQuote
        } else {
            QuoteType::DoubleQuote
        };
        self.require_link_text()?;
        self.quote_kinds.push(kind);
        let content = self.argument_inlines_untrimmed();
        self.quote_kinds.pop();
        let mut content = content?;
        if let Some(language) = language {
            content = vec![Inline::span(language_attr(language), content)];
        }
        out.push(Inline::Quoted(kind, content));
        Ok(())
    }

    pub(super) fn color_attributes(&mut self, name: &str) -> R<Attr> {
        self.skip_options()?;
        let value = self.argument_text()?;
        let property = if name == "textcolor" {
            "color"
        } else {
            "background-color"
        };
        let mut style = Text::with_capacity(property.len() + 2 + value.len());
        style.push_str(property);
        style.push_str(": ");
        style.push_str(&value);
        Ok(Attr::new("", vec![], vec![("style".into_text(), style)]))
    }

    /// A citation command. With `star_not_in_raw`, a star is not part of
    /// the raw text, as in Pandoc for `\textcite*`.
    pub(super) fn citation(
        &mut self,
        source: &str,
        mode: CitationMode,
        star_not_in_raw: bool,
        out: &mut Inlines,
    ) -> R<()> {
        self.skip_word_spaces();
        self.start_record();
        let recorders = std::mem::take(&mut self.recorders);
        let starred = self
            .peek_raw()
            .is_some_and(|tok| tok.kind() == Kind::Other('*'));
        if starred && !star_not_in_raw {
            self.recorders = recorders;
            self.star();
            let recorders = std::mem::take(&mut self.recorders);
            self.skip_word_spaces();
            self.recorders = recorders;
        } else {
            self.star();
            self.skip_word_spaces();
            self.recorders = recorders;
        }
        let first = self.bracket_inlines();
        let second = match first {
            Ok(Some(_)) => self.bracket_inlines(),
            _ => Ok(None),
        };
        self.skip_spaces();
        let has_keys_group = self
            .peek_raw()
            .is_some_and(|tok| tok.tag() == KindTag::Open);
        let keys = self.citation_keys_text()?;
        if !has_keys_group && keys.is_empty() {
            self.recorders.discard();
            return Ok(());
        }
        let rest = self.stop_record();
        let mut raw = Text::with_capacity(source.len() + rest.len());
        raw.push_str(source);
        raw.push_str(&rest);
        let citations = key_group(mode, (first?, second?), &keys);
        out.push(Inline::cite(
            citations,
            vec![Inline::raw_inline(Format::new("latex"), raw)],
        ));
        Ok(())
    }

    /// `\cites(pre)(post)[p][s]{a}[p][s]{b}` and the other biblatex
    /// commands with several key groups. One `(...)` is the global suffix.
    pub(super) fn multi_citation(
        &mut self,
        source: &str,
        name: &str,
        first_mode: CitationMode,
        out: &mut Inlines,
    ) -> R<()> {
        self.skip_word_spaces();
        if name == "cites" {
            self.star();
        }
        self.start_record();
        let first = self.paren_inlines()?;
        let second = match first {
            Some(_) => self.paren_inlines()?,
            None => None,
        };
        let (global_prefix, global_suffix) = match (first, second) {
            (Some(prefix), Some(suffix)) => (Some(prefix), Some(suffix)),
            (Some(suffix), None) => (None, Some(suffix)),
            _ => (None, None),
        };
        let mut citations: Vec<Citation> = Vec::new();
        let mut rounds = Rounds::default();
        while self.key_group_ahead() {
            self.round(&mut rounds)?;
            self.skip_spaces();
            let options = self.bracket_inlines()?;
            self.skip_spaces();
            let options = match options {
                Some(first) => (Some(first), self.bracket_inlines()?),
                None => (None, None),
            };
            let keys = self.citation_keys_text()?;
            citations.extend(key_group(CitationMode::NormalCitation, options, &keys));
        }
        if let Some(first) = citations.first_mut() {
            first.mode = first_mode;
        }
        let rest = self.stop_record();
        let mut raw = Text::with_capacity(source.len() + rest.len());
        raw.push_str(source);
        raw.push_str(&rest);
        if let (Some(prefix), Some(first)) = (
            global_prefix.filter(|p| !p.is_empty()),
            citations.first_mut(),
        ) {
            let mut joined = prefix;
            if !first.prefix.is_empty() {
                joined.push(Inline::Space);
            }
            joined.append(&mut first.prefix);
            first.prefix = joined;
        }
        if let (Some(suffix), Some(last)) = (
            global_suffix.filter(|s| !s.is_empty()),
            citations.last_mut(),
        ) {
            last.suffix.push(Inline::Str(",".into_text()));
            last.suffix.push(Inline::Space);
            last.suffix.extend(suffix);
        }
        let cite = Inline::cite(
            citations,
            vec![Inline::raw_inline(Format::new("latex"), raw)],
        );
        if name == "footcites" {
            out.push(Inline::Note(vec![Block::Para(vec![
                cite,
                Inline::Str(".".into_text()),
            ])]));
        } else {
            out.push(cite);
        }
        Ok(())
    }

    pub(super) fn citetext(&mut self, source: &str, out: &mut Inlines) -> R<()> {
        self.as_ref().require_group_arg(false, true)?;
        self.skip_spaces();
        let Some(&open) = self.peek_raw() else {
            return self.ends_inside("unexpected ()");
        };
        self.start_record();
        self.bump();
        if self.peek_kind()? == Some(Kind::Close)
            && let Some(close) = self.peek_raw()
        {
            return Err(self.error_at(close, "unexpected }"));
        }
        let mut citations: Vec<Citation> = Vec::new();
        let mut nesting = 0usize;
        let mut rounds = Rounds::default();
        loop {
            self.round(&mut rounds)?;
            if self.peek_kind()?.is_none() {
                return self.ends_inside("unexpected ()");
            }
            let Some(tok) = self.bump() else {
                break;
            };
            match tok.kind() {
                Kind::Close if nesting == 0 => break,
                Kind::Close => nesting -= 1,
                Kind::Open => nesting += 1,
                Kind::Par if self.tok_text(&tok).matches('\n').count() > 1 => {
                    let (line, _) = self.tok_position(&tok);
                    self.stop_at(line + 2, 1, "unexpected ()")?;
                }
                Kind::Word if nesting == 0 => {
                    let Some(name) = self.tok_word(&tok).filter(|name| {
                        *name == "citetext"
                            || citation_mode(name).is_some()
                            || multi_citation_mode(name).is_some()
                    }) else {
                        continue;
                    };
                    let name = name.to_owned();
                    let command = self.tok_text(&tok).to_owned();
                    let mut cite = Inlines::default();
                    self.command(
                        &name,
                        &command,
                        u32::from(tok.depth),
                        &mut cite,
                        Until::Close,
                    )?;
                    for inline in cite.0 {
                        if let Inline::Cite(found) = inline {
                            citations.extend(found.0);
                        }
                    }
                }
                _ => {}
            }
        }
        let rest = self.stop_record();
        let Some(first) = citations.first_mut() else {
            return Err(self.error_at(&open, "unexpected {"));
        };
        first.mode = CitationMode::NormalCitation;
        let mut raw = Text::with_capacity(source.len() + rest.len());
        raw.push_str(source);
        raw.push_str(&rest);
        out.push(Inline::cite(
            citations,
            vec![Inline::raw_inline(Format::new("latex"), raw)],
        ));
        Ok(())
    }

    /// Reads a `{keys}` citation argument after macro expansion, rejecting
    /// unexpanded control sequences and special TeX tokens as Pandoc does.
    pub(super) fn citation_keys_text(&mut self) -> R<Text> {
        self.skip_spaces();
        if !self
            .peek_raw()
            .is_some_and(|tok| tok.tag() == KindTag::Open)
        {
            return Ok(self.argument_source_text());
        }
        self.bump();
        let mut text = Text::default();
        let mut rounds = Rounds::default();
        while let Some(kind) = self.peek_kind()? {
            self.round(&mut rounds)?;
            match kind {
                Kind::Close => {
                    self.bump();
                    return Ok(text);
                }
                Kind::Word
                | Kind::Symbol(_)
                | Kind::Open
                | Kind::Tilde
                | Kind::Dollar
                | Kind::Param(_)
                | Kind::Sup => {
                    if let Some(tok) = self.peek_raw() {
                        let shown = self.tok_first_text(tok);
                        return Err(
                            self.error_at(tok, &weavon_ast::join_text!("unexpected ", shown))
                        );
                    }
                }
                _ => {
                    if let Some(tok) = self.bump()
                        && tok.tag() != KindTag::Comment
                    {
                        text.push_str(self.tok_text(&tok));
                    }
                }
            }
        }
        self.ends_inside("unexpected ()")?;
        Ok(text)
    }

    /// The inlines of a `(...)` argument of `\cites`.
    fn paren_inlines(&mut self) -> R<Option<Vec<Inline>>> {
        if !self
            .peek_raw()
            .is_some_and(|tok| tok.kind() == Kind::Other('('))
        {
            return Ok(None);
        }
        self.bump();
        let mut tokens = Vec::new();
        while let Some(tok) = self.bump() {
            if tok.kind() == Kind::Other(')') {
                break;
            }
            tokens.push(tok);
        }
        let recorders = std::mem::take(&mut self.recorders);
        let inlines = self.inlines_of(tokens);
        self.recorders = recorders;
        Ok(Some(inlines?))
    }

    /// True when spaces, at most two `[...]` and a `{` come next. An option
    /// longer than `MAX_OPTION_TOKENS` ends the command, so that a run of
    /// unclosed options is linear.
    fn key_group_ahead(&self) -> bool {
        let mut tokens = self.scan().skip_while(|tok| {
            matches!(
                tok.tag(),
                KindTag::Space | KindTag::Newline | KindTag::Comment
            )
        });
        for _ in 0..3 {
            match tokens.next().map(|tok| tok.kind()) {
                Some(Kind::Open) => return true,
                Some(Kind::Other('[')) => {
                    let Some(end) = option_end(tokens.clone().take(MAX_OPTION_TOKENS)) else {
                        return false;
                    };
                    tokens.nth(end);
                    let mut rest = tokens.clone().peekable();
                    while rest
                        .peek()
                        .is_some_and(|tok| matches!(tok.tag(), KindTag::Space | KindTag::Newline))
                    {
                        rest.next();
                        tokens.next();
                    }
                }
                _ => return false,
            }
        }
        false
    }
}

/// The citations of one key group: `[prefix][suffix]{keys}`. One optional
/// argument is the suffix.
pub(super) fn key_group(
    mode: CitationMode,
    options: (Option<Vec<Inline>>, Option<Vec<Inline>>),
    keys: &str,
) -> Vec<Citation> {
    let (prefix, suffix) = match options {
        (Some(prefix), Some(suffix)) => (prefix, suffix),
        (Some(suffix), None) => (Vec::new(), suffix),
        _ => (Vec::new(), Vec::new()),
    };
    let keys: Vec<Text> = keys
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|key| !key.is_empty())
        .map(Text::new)
        .collect();
    let count = keys.len();
    keys.into_iter()
        .enumerate()
        .map(|(index, id)| Citation {
            id,
            prefix: if index == 0 {
                prefix.clone()
            } else {
                Vec::new()
            },
            suffix: if index + 1 == count {
                suffix.clone()
            } else {
                Vec::new()
            },
            mode: if index > 0 && mode == CitationMode::AuthorInText {
                CitationMode::NormalCitation
            } else {
                mode
            },
            note_num: 0,
            hash: 0,
        })
        .collect()
}

/// The section number for the text of a `\ref`, `\autoref` or `\cref` link.
pub(super) fn section_reference(attr: &Attr, numbers: &HashMap<Text, Text>) -> Option<Text> {
    let value = |key: &str| {
        attr.attributes
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
    };
    if !weavon_ast::is_name!(
        value("reference-type")?.as_str(),
        "ref" | "ref+label" | "ref+Label"
    ) {
        return None;
    }
    numbers.get(value("reference")?).cloned()
}

/// What a star after a citation command does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Star {
    /// The citation suppresses the author: `\parencite*`.
    SuppressAuthor,
    /// The star is not part of the raw text: `\textcite*`.
    NotInRaw,
    /// The star stays in the raw text and changes nothing: `\citep*`.
    Kept,
}

pub(super) fn citation_star(name: &str) -> Star {
    weavon_ast::match_name! { name,
        "cite" | "Cite" | "parencite" | "Parencite" | "autocite" | "Autocite" => {
            Star::SuppressAuthor
        },
        "textcite" | "Textcite" | "citeauthor" | "citeyear" => Star::NotInRaw,
        _ => Star::Kept,
    }
}

#[inline]
pub(super) fn citation_mode(name: &str) -> Option<CitationMode> {
    if !matches!(name.as_bytes().first(), Some(b'c' | b'C')) && !name.ends_with("cite") {
        return None;
    }
    Some(weavon_ast::match_name! { name,
        "cite" | "citep" | "citealp" | "parencite" | "autocite" | "Cite" | "Parencite"
        | "Autocite" => CitationMode::NormalCitation,
        "citet" | "citealt" | "textcite" | "Textcite" | "Citet" | "Citep" | "citeauthor" => {
            CitationMode::AuthorInText
        },
        "citeyear" | "citeyearpar" => CitationMode::SuppressAuthor,
        _ => return None,
    })
}
/// The mode of the first citation of a biblatex command with several key
/// groups, such as `\cites`. The other citations are normal.
#[inline]
pub(super) fn multi_citation_mode(name: &str) -> Option<CitationMode> {
    if !name.ends_with("cites") && name != "Cites" {
        return None;
    }
    Some(weavon_ast::match_name! { name,
        "cites" | "Cites" | "parencites" | "Parencites" | "autocites" | "Autocites"
        | "supercites" | "footcites" => CitationMode::NormalCitation,
        "textcites" | "Textcites" => CitationMode::AuthorInText,
        _ => return None,
    })
}
