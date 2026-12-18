use super::*;
use weavon_core::shared::{IntoText, text_from};

impl<'a, 'c> Cold<'_, 'a, 'c> {
    /// The preamble after `\documentclass`: definitions and metadata count,
    /// other content does not.
    pub(super) fn preamble(&mut self, blocks: &mut Vec<Block>) -> R<()> {
        let outer = std::mem::replace(&mut self.in_preamble, true);
        let preamble = self.preamble_items(blocks);
        self.in_preamble = outer;
        preamble
    }

    fn preamble_items(&mut self, blocks: &mut Vec<Block>) -> R<()> {
        let mut rounds = Rounds::default();
        loop {
            if self.finished {
                return Ok(());
            }
            self.round(&mut rounds)?;
            let Some(kind) = self.peek_kind()? else {
                if self.group_level > 0 {
                    return self
                        .ends_inside("unexpected end of input\nexpecting \\begin{document}");
                }
                return Ok(());
            };
            let definition = self.peek_raw().is_some_and(|tok| {
                tok.tag() == KindTag::Word && self.tok_word(tok).is_some_and(is_definition)
            });
            match self.preamble_item(kind, blocks) {
                Ok(Item::Read) => {}
                Ok(Item::Document) => return Ok(()),
                // Pandoc skips an item of the preamble that fails, unless
                // it is a definition. The reader skips the token where the
                // item fails, unless the document begins there.
                Err(Stop::Unexpected(_)) if !definition && self.peek_raw().is_some() => {
                    if !self.document_ahead() {
                        self.bump();
                    }
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// Reads one item of a preamble. An item is a command, a group or a token.
    fn preamble_item(&mut self, kind: Kind, blocks: &mut Vec<Block>) -> R<Item> {
        if self.package_end.is_none() {
            // In the main preamble, Pandoc skips a brace group without
            // reading its content, and a `$` that no `$` closes.
            if self
                .peek_raw()
                .is_some_and(|tok| tok.literal_tag() == KindTag::Open)
            {
                self.bump();
                if !self.skip_until_close_or_end() {
                    self.ends_inside("unexpected end of input")?;
                }
                return Ok(Item::Read);
            }
            if kind == Kind::Dollar && !self.math_closes_before_document() {
                self.bump();
                return Ok(Item::Read);
            }
        }
        if kind == Kind::Word {
            let name = self
                .peek_raw()
                .and_then(|tok| self.tok_word_cow(tok))
                .unwrap_or_default();
            if self.document_ahead() {
                return Ok(Item::Document);
            }
            self.check_argument(&name, 1)?;
            let mut ignored = Vec::new();
            if is_definition(&name) && !self.is_active_definition(&name) {
                blocks.push(Block::raw_block(
                    Format::new("latex"),
                    self.definition_raw(),
                ));
                return Ok(Item::Read);
            }
            if name == "begin"
                && let Some(environment) = self.environment_name_ahead()
                && environment_class(&environment, false, self.native_features).kind
                    == EnvironmentKind::FileContents
            {
                self.known_environment(
                    &environment,
                    EnvironmentKind::FileContents,
                    &mut ignored,
                    false,
                )?;
                return Ok(Item::Read);
            }
            if self.block_command(&name, &mut ignored)? {
                return Ok(Item::Read);
            }
        }
        self.nested(|parser| parser.inline(&mut Inlines::default(), Until::Paragraph))?;
        Ok(Item::Read)
    }

    fn document_ahead(&self) -> bool {
        self.peek_raw()
            .is_some_and(|tok| self.tok_word(tok) == Some("begin"))
            && self.environment_name_ahead().as_deref() == Some("document")
    }

    /// True when a `$` after the next one comes before `\begin{document}`.
    fn math_closes_before_document(&self) -> bool {
        let mut tokens = self.scan().skip(1);
        while let Some(tok) = tokens.next() {
            match tok.kind() {
                Kind::Dollar => return true,
                Kind::Word if self.tok_word(tok) == Some("begin") => {
                    let mut name = tokens.clone();
                    if let (Some(open), Some(word), Some(close)) =
                        (name.next(), name.next(), name.next())
                        && open.tag() == KindTag::Open
                        && self.tok_text(word) == "document"
                        && close.tag() == KindTag::Close
                    {
                        return false;
                    }
                }
                _ => {}
            }
        }
        false
    }

    /// Reads the file of `\usepackage{NAME}` when it exists. Its
    /// definitions count, its content does not. At the first item that
    /// fails, Pandoc warns, keeps the definitions before the item, and
    /// reads on after `\usepackage`. A definition or a `$` that fails at
    /// the top of the file stops the document. In the preamble of the
    /// document, such a failure drops each definition of the file, without
    /// a message. In a package file, it fails the `\usepackage` item.
    pub(super) fn use_package(&mut self, name: &str) -> R<()> {
        let mut path = text_from(name);
        if !name.ends_with(".sty") {
            path.push_str(".sty");
        }
        let remaining = self.max_input_bytes.saturating_sub(self.included_bytes);
        let Ok(bytes) = self.context.read_file_limited(&path, remaining) else {
            return Ok(());
        };
        self.included_bytes = self
            .included_bytes
            .checked_add(bytes.len())
            .filter(|&total| total <= self.max_input_bytes)
            .ok_or(Stop::InputLimit)?;
        let text = String::from_utf8_lossy(&bytes).replace('\r', "");
        let mut temp_pool = TextPool::with_max_bytes(self.max_input_bytes);
        let lhs = self.extensions.contains(Extension::LiterateHaskell);
        let mut tokens = tokenize_for_include(&text, &mut temp_pool, lhs)?;
        self.pool
            .commit_source_tokens(&path, &text, &temp_pool, &mut tokens)?;
        let Some(last) = tokens.last() else {
            return Ok(());
        };
        let end = self.position_after(last);
        self.input_tokens = self.input_tokens.saturating_add(tokens.len());
        let in_main_preamble = self.in_preamble && self.package_end.is_none();
        let native = self.native_features;
        let before =
            (in_main_preamble || native).then(|| (self.macros.clone(), self.environments.clone()));
        // A package holds code of the LaTeX kernel that the reader does not
        // model, so native mode reads it with the rules of Pandoc too.
        let failed = self.with_tokens(tokens, |parser| {
            let saved = (
                parser.cell_copies,
                parser.top_depth,
                parser.package_end.replace(end),
                std::mem::replace(&mut parser.native_features, false),
            );
            (parser.cell_copies, parser.top_depth) = (parser.copies, parser.depth);
            let failed = parser.package_items();
            (
                parser.cell_copies,
                parser.top_depth,
                parser.package_end,
                parser.native_features,
            ) = saved;
            failed
        });
        // Native mode also drops a package that loops, and reads on.
        let drops = match &failed {
            Err(Stop::Unexpected(_)) => true,
            Err(Stop::Loop(_)) => native,
            _ => false,
        };
        if drops && let Some((macros, environments)) = before {
            (self.macros, self.environments) = (macros, environments);
            return Ok(());
        }
        let failed = failed?;
        if let Some(pos) = failed {
            self.context
                .report(LogMessage::CouldNotParseIncludeFile(name.into_text(), pos));
        }
        Ok(())
    }

    /// The items of a package file. Returns the position of the first item
    /// that fails, or `None`.
    fn package_items(&mut self) -> R<Option<SourcePos>> {
        let mut rounds = Rounds::default();
        loop {
            self.round(&mut rounds)?;
            let Some(&first) = self.peek_raw() else {
                return Ok(None);
            };
            let start = self.tok_source_pos(&first);
            let Some(kind) = self.peek_kind()? else {
                return Ok(None);
            };
            if kind == Kind::Close {
                if !self.peek_raw().is_some_and(Tok::is_group_word) {
                    return Ok(Some(start));
                }
                self.bump();
                continue;
            }
            let word = self.peek_raw().and_then(|tok| self.tok_word(tok));
            let document_definition =
                word.is_some_and(|word| xparse::definition_kind(word).is_some());
            let stops_document = self.peek_raw().is_some_and(|tok| match tok.kind() {
                Kind::Word => !document_definition && word.is_some_and(is_definition),
                Kind::Dollar => self
                    .scan()
                    .nth(1)
                    .is_none_or(|next| next.tag() != KindTag::Dollar),
                _ => false,
            });
            // Pandoc skips an xparse definition that fails. When its name is
            // not in braces, the item that fails starts at the name.
            let start = match self.scan().skip(1).find(|tok| tok.tag() != KindTag::Space) {
                Some(name)
                    if document_definition
                        && matches!(name.kind(), Kind::Word | Kind::Symbol(_)) =>
                {
                    self.tok_source_pos(name)
                }
                _ => start,
            };
            match self.preamble_item(kind, &mut Vec::new()) {
                Ok(Item::Read) => {}
                Ok(Item::Document) => return Ok(None),
                Err(Stop::Unexpected(_)) if !stops_document => return Ok(Some(start)),
                Err(error) => return Err(error),
            }
        }
    }
}

/// The result of one item of a preamble.
#[derive(PartialEq, Eq)]
enum Item {
    Read,
    Document,
}
