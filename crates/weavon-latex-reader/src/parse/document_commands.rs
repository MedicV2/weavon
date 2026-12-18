use super::*;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::{IntoText, text_from};

impl<'a, 'c> Cold<'_, 'a, 'c> {
    /// Handles a command that makes a block. Returns false for other commands.
    pub(super) fn block_command(&mut self, name: &str, blocks: &mut Vec<Block>) -> R<bool> {
        if self.section_command(name, blocks)? {
            return Ok(true);
        }
        match name {
            "rule" => self.rule_command(blocks),
            "hypertarget" => self.hypertarget_command(blocks),
            name if is_meta_command(name) => self.meta_command(name),
            "centerline" => self.centerline_command(blocks),
            "caption" => self.caption_command(),
            "label"
                if self.floats.last().is_some_and(|float| float.is_figure)
                    && !self.starred_label_at(1) =>
            {
                self.figure_label_command()
            }
            "item" | "raggedright" => self.item_command(name),
            "bibliography" | "addbibresource" => self.bibliography_command(),
            "epigraph" => self.epigraph_command(name, blocks),
            "parbox" => self.parbox_command(blocks),
            "write" if self.write_stream() => self.write_command(blocks),
            "hskip" | "kern" if self.raw_tex() && self.field.is_none() => {
                self.skip_command(name, blocks)
            }
            "endinput" if !self.raw_tex() => {
                self.finished = true;
                Ok(true)
            }
            "subfile" => self.subfile_command(blocks),
            "include" if !self.raw_tex() => self.include_command(),
            "newtheorem" | "theoremstyle" => {
                self.theorem_definition(name)?;
                Ok(true)
            }
            "lstinputlisting" => self.lstinputlisting_command(blocks),
            "setmainlanguage" | "setdefaultlanguage" => self.main_language_command(),
            "graphicspath" => self.graphicspath_command(),
            "addtocounter" => self.addtocounter_command(blocks),
            "maketitle" | "bibliographystyle" | "listoffigures" | "listoftables" => {
                self.title_list_command(name, blocks)
            }
            "usepackage" => self.usepackage_command(blocks),
            "include" => self.include_raw_command(blocks),
            "documentclass" => self.documentclass_command(blocks),
            "textcolor" | "colorbox" if self.color_holds_block() => {
                self.color_block_command(name, blocks)
            }
            "blockquote" | "blockcquote" | "foreignblockquote" => {
                self.blockquote_command(name, blocks)
            }
            "DeclareTitlecaseExclusions" => self.titlecase_exclusions_command(),
            "ExplSyntaxOn" | "ExplSyntaxOff" if !self.raw_tex() => self.expl_syntax_command(),
            _ if self.is_active_definition(name) => self.active_definition_command(name),
            _ if is_definition(name) => self.definition_command(blocks),
            _ if is_latex_unknown_command(name, self.native_features)
                && !self.is_active_definition(name) =>
            {
                self.unknown_block_command(blocks)
            }
            _ => Ok(false),
        }
    }

    fn section_command(&mut self, name: &str, blocks: &mut Vec<Block>) -> R<bool> {
        if name == "minisec" {
            self.bump();
            self.skip_word_spaces();
            self.star();
            let title = self.argument_inlines_untrimmed()?;
            self.heading(6, None, title, blocks)?;
            if let Some(Block::Header(b)) = blocks.last_mut() {
                b.1.classes.push("unlisted".into_text());
            }
            return Ok(true);
        }
        if let Some(unit) = SectionUnit::from_name(name) {
            self.bump();
            self.skip_overlay(true);
            self.skip_word_spaces();
            let star = self.star();
            self.skip_options()?;
            let title = self.argument_inlines_untrimmed()?;
            self.heading(
                unit.header_level() + self.level_offset,
                Some(Sectioning { unit, star }),
                title,
                blocks,
            )?;
            return Ok(true);
        }
        Ok(false)
    }

    fn rule_command(&mut self, blocks: &mut Vec<Block>) -> R<bool> {
        self.bump();
        self.star();
        self.skip_options()?;
        for _ in 0..2 {
            self.skip_spaces();
            match self.peek_raw() {
                Some(tok) if self.is_word(tok, "end") => {
                    return Err(self.error_at(tok, "unexpected \\end"));
                }
                Some(tok) if tok.tag() == KindTag::Open => {
                    self.bump();
                    if !self.tokens_until_close_or_end().1 {
                        self.ends_inside("unexpected ()")?;
                    }
                }
                _ => {
                    if self.argument_tokens().is_none() {
                        self.ends_inside("unexpected end of input")?;
                    }
                }
            }
        }
        blocks.push(Block::HorizontalRule);
        Ok(true)
    }

    fn hypertarget_command(&mut self, blocks: &mut Vec<Block>) -> R<bool> {
        // Only take the block path when the body is a `{...}` group or missing;
        // an unbraced body like `\hypertarget{a} b` stays an inline Span.
        let has_block_body = {
            let mut look = self.scan().skip(1).peekable();
            if look
                .peek()
                .is_some_and(|tok| tok.kind() == Kind::Other('*'))
            {
                look.next();
            }
            while look.peek().is_some_and(|tok| {
                matches!(
                    tok.tag(),
                    KindTag::Space | KindTag::Newline | KindTag::Comment
                )
            }) {
                look.next();
            }
            if look.peek().is_some_and(|tok| tok.tag() == KindTag::Open) {
                look.next();
                let mut depth = 1usize;
                for tok in look.by_ref() {
                    match tok.kind() {
                        Kind::Open => depth += 1,
                        Kind::Close => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                while look.peek().is_some_and(|tok| {
                    matches!(
                        tok.tag(),
                        KindTag::Space | KindTag::Newline | KindTag::Comment | KindTag::Par
                    )
                }) {
                    look.next();
                }
                look.peek().is_none_or(|tok| tok.tag() == KindTag::Open)
            } else {
                true
            }
        };
        if !has_block_body {
            return Ok(false);
        }
        self.bump();
        self.star();
        let label = self.argument_text()?;
        self.require_link_text()?;
        let body = self.argument_blocks()?;
        if matches!(body.as_slice(), [Block::Header(b)] if b.1.id == label) {
            blocks.extend(body);
        } else {
            blocks.push(Block::div(Attr::new(label, vec![], vec![]), body));
        }
        Ok(true)
    }

    fn meta_command(&mut self, name: &str) -> R<bool> {
        self.bump();
        self.star();
        self.skip_options()?;
        let value = match name {
            "author" => self.author_meta_value()?,
            "title" => {
                let tokens = self.argument_tokens().unwrap_or_default();
                MetaValue::MetaInlines(self.inlines_of_untrimmed(tokens)?)
            }
            _ => {
                let tokens = self.meta_argument_tokens()?;
                MetaValue::MetaInlines(self.inlines_of_untrimmed(tokens)?)
            }
        };
        self.append_meta(name, value);
        Ok(true)
    }

    fn centerline_command(&mut self, blocks: &mut Vec<Block>) -> R<bool> {
        self.bump();
        self.star();
        self.skip_options()?;
        blocks.push(Block::Para(self.argument_inlines()?));
        Ok(true)
    }

    fn caption_command(&mut self) -> R<bool> {
        self.bump();
        self.star();
        let short = if self.bracket_gap().is_some_and(|(_, line_end)| line_end) {
            None
        } else {
            self.inlines_until_bracket(false)?
        };
        self.skip_blank();
        // Pandoc reads one token as the caption, and a `}` is not one.
        match self.peek_raw() {
            None => self.ends_inside("unexpected end of input")?,
            Some(tok) if !self.native_features && tok.literal_tag() == KindTag::Close => {
                return Err(self.error_at(tok, "unexpected }"));
            }
            Some(_) => {}
        }
        let long = self.argument_inlines_untrimmed()?;
        if let Some(float) = self.floats.last_mut() {
            float.caption = Some((short, long));
        }
        self.skip_blank();
        let takes_label = self
            .scan()
            .next()
            .is_some_and(|tok| self.is_word(tok, "label"))
            && !self.starred_label_at(1);
        if takes_label {
            self.bump();
            self.star();
            let label = self.argument_text()?;
            if let Some(float) = self.floats.last_mut() {
                float.label = Some(label);
            }
        }
        Ok(true)
    }

    fn figure_label_command(&mut self) -> R<bool> {
        self.bump();
        self.star();
        let label = self.argument_text()?;
        if let Some(float) = self.floats.last_mut() {
            float.label = Some(label);
        }
        Ok(true)
    }

    fn item_command(&mut self, name: &str) -> R<bool> {
        self.bump();
        self.skip_overlay(true);
        self.skip_word_spaces();
        self.star();
        if name == "item" {
            self.skip_options()?;
        }
        Ok(true)
    }

    fn bibliography_command(&mut self) -> R<bool> {
        self.bump();
        self.star();
        self.skip_options()?;
        let names = self.argument_text()?;
        if names.is_empty() {
            self.meta
                .0
                .entry("bibliography".into_text())
                .or_insert_with(|| MetaValue::MetaList(Vec::new()));
        } else {
            for entry in names.trim_end_matches(',').split(',').map(str::trim) {
                let filename = if entry.is_empty() {
                    text_from(".bib")
                } else {
                    let path = std::path::Path::new(entry).with_extension("bib");
                    text_from(path.to_string_lossy().as_ref())
                };
                let value = MetaValue::MetaInlines(vec![Inline::Str(filename)]);
                self.meta
                    .0
                    .entry("bibliography".into_text())
                    .and_modify(|entries| {
                        if let MetaValue::MetaList(entries) = entries {
                            entries.push(value.clone());
                        }
                    })
                    .or_insert_with(|| MetaValue::MetaList(vec![value]));
            }
        }
        Ok(true)
    }

    fn epigraph_command(&mut self, name: &str, blocks: &mut Vec<Block>) -> R<bool> {
        self.bump();
        let mut content = self.argument_blocks()?;
        content.extend(self.argument_blocks()?);
        blocks.push(Block::div(
            Attr::new("", vec![name.into_text()], vec![]),
            content,
        ));
        Ok(true)
    }

    fn parbox_command(&mut self, blocks: &mut Vec<Block>) -> R<bool> {
        self.bump();
        self.star();
        self.skip_options()?;
        self.argument_tokens();
        self.as_ref().require_group_arg(false, true)?;
        blocks.extend(self.argument_blocks()?);
        Ok(true)
    }

    fn write_command(&mut self, blocks: &mut Vec<Block>) -> R<bool> {
        self.start_record();
        self.bump();
        self.bump();
        self.argument_tokens();
        let raw = self.stop_record();
        if self.raw_tex() {
            blocks.push(Block::raw_block(Format::new("latex"), raw));
        }
        Ok(true)
    }

    fn skip_command(&mut self, name: &str, blocks: &mut Vec<Block>) -> R<bool> {
        if name == "kern" && !self.has_tex_length_ahead(1, true) {
            self.start_record();
            let mut consumed = Vec::new();
            self.unknown_command_tokens(&mut consumed);
            let raw = self.stop_record();
            if matches!(
                self.peek_raw().map(|tok| tok.kind()),
                Some(Kind::Par | Kind::Newline)
            ) {
                blocks.push(Block::raw_block(Format::new("latex"), raw));
                return Ok(true);
            }
            self.unread(consumed);
            return Ok(false);
        }
        let source = self
            .bump()
            .map(|token| self.tok_text_cow(&token))
            .unwrap_or_default();
        let mut content = self.take_inlines();
        if let Err(err) = self.skip_dimension(name, &source, &mut content) {
            self.recycle_inlines(content);
            return Err(err);
        }
        if matches!(
            self.scan()
                .find(|tok| tok.tag() != KindTag::Space)
                .map(|tok| tok.kind()),
            None | Some(Kind::Newline | Kind::Par)
        ) && let [Inline::RawInline(b)] = content.0.as_mut_slice()
        {
            let (_, text) = &mut **b;
            blocks.push(Block::raw_block(Format::new("latex"), std::mem::take(text)));
            self.recycle_inlines(content);
        } else {
            let read = self.inlines_into_trimmed(&mut content, Until::Paragraph);
            let trimmed = self.finish_inlines_trimmed(content);
            if !trimmed.is_empty() {
                blocks.push(Block::Para(trimmed));
            }
            read?;
        }
        Ok(true)
    }

    fn subfile_command(&mut self, blocks: &mut Vec<Block>) -> R<bool> {
        if self.raw_tex() {
            let raw = self.unknown_command_raw()?;
            blocks.push(Block::raw_block(Format::new("latex"), raw));
            return Ok(true);
        }
        let depth = self.next_depth();
        self.bump();
        self.skip_options()?;
        self.include_file(depth, true)?;
        Ok(true)
    }

    fn include_command(&mut self) -> R<bool> {
        let depth = self.next_depth();
        self.bump();
        self.star();
        self.skip_options()?;
        self.include_file(depth, false)?;
        Ok(true)
    }

    fn lstinputlisting_command(&mut self, blocks: &mut Vec<Block>) -> R<bool> {
        self.bump();
        let options = self
            .bracket_tokens()
            .map_or_else(Text::default, |tokens| self.tokens_text(&tokens));
        let path = self.argument_text()?;
        let mut attr = code_attributes("lstlisting", &weavon_ast::join_text!("[", options, "]")).0;
        if attr.classes.is_empty()
            && let Some(class) = listing_extension(&path)
        {
            attr.classes.push(class.into_text());
        }
        let limit = usize::try_from(self.context.limits.max_input_size).unwrap_or(usize::MAX);
        let text = self.file_contents.get(&path).cloned().or_else(|| {
            self.context
                .read_file_limited(&path, limit)
                .ok()
                .map(|bytes| Text::new(String::from_utf8_lossy(&bytes)))
        });
        if let Some(text) = text {
            blocks.push(Block::code_block(
                attr,
                text.trim_end_matches(['\r', '\n']).into_text(),
            ));
        } else {
            let pos = self.position_of_next();
            self.context
                .report(LogMessage::CouldNotLoadIncludeFile(path, pos));
        }
        Ok(true)
    }

    fn main_language_command(&mut self) -> R<bool> {
        self.bump();
        self.caption_language()?;
        Ok(true)
    }

    fn graphicspath_command(&mut self) -> R<bool> {
        self.bump();
        self.expand()?;
        self.star();
        self.skip_spaces();
        if !self
            .peek_raw()
            .is_some_and(|tok| tok.literal_tag() == KindTag::Open)
        {
            self.argument_tokens();
            return Ok(true);
        }
        self.bump();
        loop {
            self.skip_blank();
            self.expand()?;
            match self.peek_raw().map(Tok::literal_kind) {
                Some(Kind::Close) => {
                    self.bump();
                    return Ok(true);
                }
                Some(Kind::Open) => {
                    let folder = self.argument_text_with(false, |_| true)?;
                    self.context.state.resource_path.push(folder);
                }
                Some(_) => return Err(self.unexpected_word()),
                None => {
                    self.ends_inside("unexpected end of input")?;
                    return Ok(true);
                }
            }
        }
    }

    fn addtocounter_command(&mut self, blocks: &mut Vec<Block>) -> R<bool> {
        self.start_record();
        self.bump();
        self.skip_word_spaces();
        self.star();
        self.argument_tokens();
        let check = self.as_ref().require_group_arg(true, false);
        if let Err(err) = check {
            let _ = self.stop_record();
            return Err(err);
        }
        self.argument_tokens();
        let raw = self.stop_record();
        if self.raw_tex() && !self.in_preamble {
            blocks.push(Block::raw_block(Format::new("latex"), raw));
        }
        Ok(true)
    }

    fn title_list_command(&mut self, name: &str, blocks: &mut Vec<Block>) -> R<bool> {
        let raw = self.unknown_command_raw()?;
        if self.raw_tex() && (!self.in_preamble || name == "maketitle") {
            blocks.push(Block::raw_block(Format::new("latex"), raw));
        } else if !self.raw_tex() && self.field.is_none() && self.context.records_info() {
            let pos = self.position_of_next();
            self.context.report(LogMessage::SkippedContent(raw, pos));
        }
        Ok(true)
    }

    fn usepackage_command(&mut self, blocks: &mut Vec<Block>) -> R<bool> {
        if self.raw_tex() {
            let raw = self.unknown_command_raw()?;
            if !self.in_preamble {
                blocks.push(Block::raw_block(Format::new("latex"), raw));
            }
            return Ok(true);
        }
        self.bump();
        self.star();
        self.skip_options()?;
        let packages = self.argument_text()?;
        if self.field.is_none() {
            for package in packages.split(',').map(str::trim).filter(|p| !p.is_empty()) {
                self.use_package(package)?;
            }
        }
        Ok(true)
    }

    fn include_raw_command(&mut self, blocks: &mut Vec<Block>) -> R<bool> {
        let raw = self.unknown_command_raw()?;
        if self.raw_tex() && !self.in_preamble {
            blocks.push(Block::raw_block(Format::new("latex"), raw));
        }
        Ok(true)
    }

    fn documentclass_command(&mut self, blocks: &mut Vec<Block>) -> R<bool> {
        self.unknown_command_raw()?;
        if !self.in_preamble {
            self.preamble(blocks)?;
        }
        Ok(true)
    }

    fn color_block_command(&mut self, name: &str, blocks: &mut Vec<Block>) -> R<bool> {
        self.bump();
        let attr = self.color_attributes(name)?;
        blocks.push(Block::div(attr, self.argument_blocks()?));
        Ok(true)
    }

    fn blockquote_command(&mut self, name: &str, blocks: &mut Vec<Block>) -> R<bool> {
        self.bump();
        self.skip_word_spaces();
        let language = if name == "foreignblockquote" {
            babel_language(&self.argument_text()?, self.native_features)
        } else {
            None
        };
        let citation = if name == "blockcquote" {
            let first = self.bracket_inlines()?;
            let second = if first.is_some() {
                self.bracket_inlines()?
            } else {
                None
            };
            let keys = self.argument_text()?;
            Some(key_group(
                CitationMode::NormalCitation,
                (first, second),
                &keys,
            ))
        } else {
            None
        };
        let attribution = if citation.is_none() {
            let text = self.bracket_inlines()?;
            if text.is_some() {
                self.bracket_inlines()?;
            }
            text
        } else {
            None
        };
        let mut body = self.argument_blocks()?;
        if let Some(text) = attribution.filter(|text| !text.is_empty()) {
            body.push(Block::Para(text));
        }
        if let Some(language) = language {
            body = vec![Block::div(language_attr(language), body)];
        }
        if let Some(citations) = citation {
            body.push(Block::Para(vec![Inline::cite(citations, vec![])]));
        }
        blocks.push(Block::BlockQuote(body));
        Ok(true)
    }

    fn titlecase_exclusions_command(&mut self) -> R<bool> {
        self.bump();
        self.titlecase_exclusions = self
            .argument_text()?
            .split(',')
            .map(|word| weavon_core::shared::text_owned(word.trim().to_lowercase()))
            .collect();
        Ok(true)
    }

    fn expl_syntax_command(&mut self) -> R<bool> {
        self.bump();
        self.skip_spaces();
        Ok(true)
    }

    fn active_definition_command(&mut self, name: &str) -> R<bool> {
        if let Some(tok) = self.bump() {
            let origin = self.tok_origin(&tok);
            self.definition(name, origin)?;
        }
        Ok(true)
    }

    fn definition_command(&mut self, blocks: &mut Vec<Block>) -> R<bool> {
        let raw = self.definition_raw();
        blocks.push(Block::raw_block(Format::new("latex"), raw));
        Ok(true)
    }

    fn author_meta_value(&mut self) -> R<MetaValue> {
        self.skip_spaces();
        if !self
            .peek_raw()
            .is_some_and(|tok| tok.tag() == KindTag::Open)
        {
            let tokens = self.argument_tokens().unwrap_or_default();
            if tokens.is_empty() {
                return Ok(MetaValue::MetaList(Vec::new()));
            }
            return Ok(MetaValue::MetaList(vec![MetaValue::MetaInlines(
                self.inlines_of(tokens)?,
            )]));
        }
        self.bump();
        let mut tokens = Vec::new();
        let mut close_tok = None;
        let mut depth = 0usize;
        while let Some(tok) = self.bump() {
            match tok.kind() {
                Kind::Open => {
                    depth += 1;
                    tokens.push(tok);
                }
                Kind::Close if depth == 0 => {
                    close_tok = Some(tok);
                    break;
                }
                Kind::Close => {
                    depth -= 1;
                    tokens.push(tok);
                }
                _ => tokens.push(tok),
            }
        }
        if tokens.is_empty() {
            return Ok(MetaValue::MetaList(Vec::new()));
        }
        let mut parts: Vec<Vec<Tok>> = vec![Vec::new()];
        let mut brace_depth = 0usize;
        let mut after_and = false;
        let mut idx = 0usize;
        while idx < tokens.len() {
            let tok = tokens[idx];
            if after_and
                && matches!(
                    tok.tag(),
                    KindTag::Space | KindTag::Newline | KindTag::Comment
                )
            {
                idx += 1;
                continue;
            }
            if tok.is_word("and", self.input, &self.pool) {
                let trailing_space = tokens
                    .get(idx + 1)
                    .is_some_and(|next| next.tag() == KindTag::Space);
                let msg = if trailing_space {
                    "unexpected \\and "
                } else {
                    "unexpected \\and"
                };
                if brace_depth > 0 || after_and || parts.last().is_some_and(Vec::is_empty) {
                    return Err(self.error_at(&tok, msg));
                }
                parts.push(Vec::new());
                after_and = true;
                idx += 1;
                continue;
            }
            after_and = false;
            match tok.kind() {
                Kind::Open => brace_depth += 1,
                Kind::Close => brace_depth = brace_depth.saturating_sub(1),
                _ => {}
            }
            if let Some(part) = parts.last_mut() {
                part.push(tok);
            }
            idx += 1;
        }
        if after_and {
            if let Some(tok) = close_tok {
                return Err(self.error_at(&tok, "unexpected }"));
            }
            self.ends_inside("unexpected end of input")?;
        }
        let mut authors = Vec::with_capacity(parts.len());
        for part in parts {
            authors.push(MetaValue::MetaInlines(self.inlines_of(part)?));
        }
        Ok(MetaValue::MetaList(authors))
    }

    pub(super) fn append_meta(&mut self, name: &str, value: MetaValue) {
        use std::collections::btree_map::Entry;
        match self.meta.0.entry(name.into_text()) {
            Entry::Vacant(entry) => {
                entry.insert(value);
            }
            Entry::Occupied(mut entry) => match entry.get_mut() {
                MetaValue::MetaList(values) => match value {
                    MetaValue::MetaList(more) => values.extend(more),
                    value => values.push(value),
                },
                current => {
                    let previous = std::mem::replace(current, MetaValue::MetaList(Vec::new()));
                    *current = MetaValue::MetaList(vec![previous, value]);
                }
            },
        }
    }

    fn heading(
        &mut self,
        level: i64,
        section: Option<Sectioning>,
        title: Vec<Inline>,
        blocks: &mut Vec<Block>,
    ) -> R<()> {
        let mut attr = Attr::default();
        if section.is_none_or(|section| section.star) {
            attr.classes.push("unnumbered".into_text());
        }
        let number = section.and_then(|section| self.sections.count(section));
        self.skip_blank();
        if self
            .peek_raw()
            .is_some_and(|tok| self.is_word(tok, "label"))
        {
            self.bump();
            attr.id = self.argument_text()?;
            self.identifiers.register(&attr.id);
            if let Some(number) = number {
                self.section_numbers.push((attr.id.clone(), number));
            }
        }
        if attr.id.is_empty() && self.extensions.contains(Extension::AutoIdentifiers) {
            let exts = self.extensions;
            attr.id = self.identifiers.unique(&auto_identifier(&title, exts));
        }
        blocks.push(Block::header(level, attr, title));
        Ok(())
    }

    /// The file name of `\input name`, without braces. TeX reads it up to
    /// a space, a line end or a command.
    fn bare_file_name(&mut self) -> Text {
        let mut name = Text::default();
        while self
            .peek_raw()
            .is_some_and(|tok| matches!(tok.kind(), Kind::Letters | Kind::Other(_)))
        {
            if let Some(tok) = self.bump() {
                name.push_str(self.tok_text(&tok));
            }
        }
        name
    }

    pub(super) fn include_file(&mut self, depth: u32, subfile: bool) -> R<()> {
        if self.native_features {
            self.skip_spaces();
        }
        let argument = if self.native_features
            && self
                .peek_raw()
                .is_some_and(|tok| tok.tag() != KindTag::Open)
        {
            self.bare_file_name()
        } else {
            self.argument_text_with(false, |tok| tok.tag() != KindTag::Comment)?
        };
        if self.field.is_some() {
            return Ok(());
        }
        let name = argument.trim();
        let pos = self.position_of_next();
        let path = if std::path::Path::new(name).extension().is_some() {
            text_from(name)
        } else {
            let mut p = text_from(name);
            p.push_str(".tex");
            p
        };
        let remaining = self.max_input_bytes.saturating_sub(self.included_bytes);
        let bytes = match self.context.read_file_limited(&path, remaining) {
            Ok(bytes) => bytes,
            Err(weavon_core::Error::Io(ref msg)) if msg.contains("is larger than ") => {
                return Err(Stop::InputLimit);
            }
            Err(_) => {
                let warning = LogMessage::CouldNotLoadIncludeFile(path, pos);
                if self.cell_copies > 0 {
                    self.context.report(warning.clone());
                }
                self.context.report(warning);
                return Ok(());
            }
        };
        self.included_bytes = self
            .included_bytes
            .checked_add(bytes.len())
            .filter(|&total| total <= self.max_input_bytes)
            .ok_or(Stop::InputLimit)?;
        let text = String::from_utf8_lossy(&bytes).replace('\r', "");
        let mut temp_pool = TextPool::with_max_bytes(self.max_input_bytes);
        let mut tokens = tokenize_for_include(
            &text,
            &mut temp_pool,
            self.extensions.contains(Extension::LiterateHaskell),
        )?;
        if subfile
            && let Some(begin) = tokens.iter().enumerate().find_map(|(index, tok)| {
                tok.is_word("begin", &text, &temp_pool)
                    .then(|| after_document(tokens.at(index + 1..), &text, &temp_pool))
                    .flatten()
                    .map(|length| index + 1 + length)
            })
        {
            let end = tokens
                .at(begin..)
                .iter()
                .rposition(|tok| tok.is_word("end", &text, &temp_pool))
                .filter(|&index| {
                    after_document(tokens.at(begin + index + 1..), &text, &temp_pool).is_some()
                })
                .map_or(tokens.len(), |index| begin + index);
            tokens.truncate(end);
            tokens.drain(..begin);
        }
        self.pool
            .commit_source_tokens(&path, &text, &temp_pool, &mut tokens)?;
        if tokens
            .last()
            .is_some_and(|tok| tok.tag() == KindTag::Newline)
        {
            let merge = {
                let mut look = self.scan().peekable();
                let mut spaces = 0usize;
                while look.peek().is_some_and(|tok| tok.tag() == KindTag::Space) {
                    look.next();
                    spaces += 1;
                }
                look.peek()
                    .is_some_and(|tok| tok.tag() == KindTag::Newline)
                    .then_some(spaces)
            };
            if let Some(spaces) = merge {
                for _ in 0..=spaces {
                    self.bump();
                }
                tokens.pop();
                tokens.push(self.synthetic(Kind::Par, "\n\n")?);
            }
        }
        let floor = self.pending.len();
        self.push_tokens(&path, depth, tokens)?;
        self.pending_origins.push((floor, Origin::Included));
        Ok(())
    }

    /// Wraps the rest of the group in an element, for a declaration such as `\bf`.
    pub(super) fn declaration(
        &mut self,
        until: Until,
        out: &mut Inlines,
        wrap: impl FnOnce(Vec<Inline>) -> Inline,
    ) -> R<()> {
        self.skip_word_spaces();
        let mut rest = self.inlines(until)?;
        push_extracting_spaces_from(out, &mut rest, wrap);
        self.recycle_inlines(rest);
        Ok(())
    }
}

pub(super) fn trim_number(value: f64) -> Text {
    let text = format!("{value:.6}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    text_from(text)
}

impl Cold<'_, '_, '_> {
    /// Pandoc reads the argument after spaces, comments, line ends and blank
    /// lines, as one group or one token. It stops at the end of the input and
    /// at a blank line in the group.
    fn meta_argument_tokens(&mut self) -> R<Vec<Tok>> {
        let mut line_ends = 0;
        while let Some(tok) = self.peek_raw().filter(|tok| {
            matches!(
                tok.tag(),
                KindTag::Space | KindTag::Newline | KindTag::Comment | KindTag::Par
            )
        }) {
            line_ends += self.tok_text(tok).matches('\n').count();
            self.bump();
        }
        if self.peek_raw().is_none() {
            self.ends_inside(if line_ends > 1 {
                "unexpected end of input"
            } else {
                "unexpected ()"
            })?;
        }
        let tokens = self.argument_tokens().unwrap_or_default();
        if let Some(blank) = tokens.iter().find(|tok| tok.tag() == KindTag::Par) {
            // Pandoc stops at the line after the first blank line.
            let (line, _) = self.tok_position(blank);
            self.stop_at(line + 2, 1, "unexpected ()")?;
        }
        Ok(tokens)
    }
}
