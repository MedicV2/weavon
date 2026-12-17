use super::flow::{is_flow_indicator, key_kind_message};
use super::scalar::CONTINUED_SCALAR;
use super::{
    Context, Parsed, Parser, Props, Raw, RawKind, Result, Scalar, Segment, Stop, Style, YamlError,
    empty_scalar, empty_scalar_at, scalar_raw, shown,
};

/// The index of the first `:` of a key text that a character that starts a
/// value follows: the author forgot the space after `:`.
fn colon_without_space(text: &str) -> Option<usize> {
    text.match_indices(':').map(|(i, _)| i).find(|&i| {
        text.get(i + 1..)
            .and_then(|t| t.chars().next())
            .is_some_and(|after| after.is_alphanumeric() || "[{\"'".contains(after))
    })
}

enum MappingValueStart {
    Inline,
    Block,
    Empty,
}

impl Parser<'_, '_> {
    /// Reads a node in block context. The position is at its first character.
    /// `parent` is the indentation of the parent collection, or -1.
    pub(super) fn block_node(
        &mut self,
        parent: isize,
        context: Context,
        depth: usize,
    ) -> Result<Raw> {
        self.check_depth(depth)?;
        let node_col = self.column(self.pos);
        let mut props = self.properties(None)?;
        let parsed = if !props.is_empty() && self.at_comment_or_eol() {
            self.below_properties(&mut props, node_col, parent, context, depth)?
        } else {
            let col = if props.is_empty() {
                node_col
            } else {
                // Properties in front of a mapping belong to its first key.
                let content_col = self.column(self.pos);
                if self.line_is_key() {
                    node_col
                } else {
                    content_col
                }
            };
            self.key_props = Some(props);
            let parsed = self.block_content(col, parent, context, depth)?;
            let props = self.key_props.take().unwrap_or_default();
            return Ok(self.finish_node(parsed, props));
        };
        Ok(self.finish_node(parsed, props))
    }

    /// Reads the node below properties that end their line. More lines with
    /// only properties add to them: a node has at most one anchor and one
    /// tag. Properties in front of a mapping key belong to that key.
    fn below_properties(
        &mut self,
        props: &mut Props,
        mut props_col: usize,
        parent: isize,
        context: Context,
        depth: usize,
    ) -> Result<Parsed> {
        let here = self.pos;
        let mut lowest_col = props_col;
        loop {
            let _ = self.finish_line();
            let line = self.pos;
            self.skip_blank_lines();
            self.skip_spaces();
            let at = self.pos;
            let more = matches!(self.peek(), Some('&' | '!'));
            if more && context == Context::AfterKey {
                let end = at + self.rest().find('\n').unwrap_or(self.rest().len());
                return Err(self.error(end, "unexpected end of line"));
            }
            if !more || self.column(at) as isize <= parent || self.key_after_properties() {
                if self.peek() == Some('*')
                    && self.column(at) as isize > parent
                    && !self.line_is_key()
                {
                    let end = at + self.rest().find('\n').unwrap_or(self.rest().len());
                    self.bump();
                    self.take_name();
                    let name_end = self.pos;
                    self.skip_spaces();
                    let col = self.column(at);
                    let key =
                        context != Context::AfterKey && (col == props_col || col == lowest_col);
                    return Err(match self.peek() {
                        Some('#') if key => self.error(name_end, "expected ':' after the key"),
                        None | Some('\n') if key => self.error(end, "expected ':' after the key"),
                        None | Some('\n') => self.error(end, "unexpected end of line"),
                        Some(_) => self.unexpected_here(),
                    });
                }
                self.pos = line;
                break;
            }
            let added = self.properties(None)?;
            if !props.add(added) {
                if self.at_comment_or_eol() {
                    return Err(self.error(
                        at,
                        "an anchor or a tag cannot be on a line of its own here, write it after the key or the '-'",
                    ));
                }
                let end = self.pos + self.rest().find('\n').unwrap_or(self.rest().len());
                // The text depends on the lines of the properties above.
                let col = self.column(at);
                let message = if col == props_col || col == lowest_col {
                    "expected ':' after the key"
                } else {
                    "unexpected end of line"
                };
                return Err(self.error(end, message));
            }
            props_col = self.column(at);
            lowest_col = lowest_col.min(props_col);
            if !self.at_comment_or_eol() {
                let col = self.column(self.pos);
                self.key_props = None;
                return self.block_content(col, parent, Context::Block, depth);
            }
        }
        let same_level_list = matches!(context, Context::AfterKey | Context::BelowKey);
        Ok(match self.parsed_below(parent, same_level_list, depth)? {
            // `parsed_below` gives a scalar only for an empty value.
            Parsed::Scalar(mut s) => {
                s.pos = here;
                Parsed::Scalar(s)
            }
            parsed => parsed,
        })
    }

    fn key_after_properties(&mut self) -> bool {
        let start = self.pos;
        while matches!(self.peek(), Some('&' | '!')) {
            let word = self
                .rest()
                .find([' ', '\t', '\n'])
                .unwrap_or(self.rest().len());
            self.pos += word;
            self.skip_spaces();
        }
        let key = !self.at_comment_or_eol() && self.line_is_key();
        self.pos = start;
        key
    }

    /// Reads a node that starts on a later line, or gives an empty scalar.
    /// `same_level_list` permits a list at the indentation of `parent`.
    fn parsed_below(
        &mut self,
        parent: isize,
        same_level_list: bool,
        depth: usize,
    ) -> Result<Parsed> {
        self.skip_blank_lines();
        let empty = empty_scalar(self.pos);
        if self.eof() {
            return Ok(empty);
        }
        let spaces = self.rest().bytes().take_while(|b| *b == b' ').count();
        if spaces as isize > parent && self.rest().as_bytes().get(spaces) == Some(&b'\t') {
            // After enough spaces, a tab separates a scalar or a flow node,
            // but it cannot indent a block collection.
            let line_start = self.pos;
            self.pos += spaces;
            self.skip_spaces();
            if !(self.at_dash_item() || self.line_is_key() || self.at_comment_or_eol()) {
                return Ok(Parsed::Below(self.block_node(
                    parent,
                    Context::Block,
                    depth + 1,
                )?));
            }
            self.pos = line_start;
        }
        let n = self.indent_here()?;
        let start = self.pos;
        self.pos += n;
        if n as isize > parent {
            let context = if same_level_list {
                Context::BelowKey
            } else {
                Context::Block
            };
            return Ok(Parsed::Below(self.block_node(
                parent,
                context,
                depth + 1,
            )?));
        }
        if same_level_list && n as isize == parent && self.at_dash_item() {
            let pos = self.pos;
            let kind = self.block_sequence(n, true, depth + 1)?;
            return Ok(Parsed::Node(kind, pos));
        }
        self.pos = start;
        Ok(empty)
    }

    pub(super) fn alias(&mut self) -> Result<RawKind> {
        let star = self.pos;
        self.bump();
        let name = self.take_name();
        if name.is_empty() {
            let at = if self.flow.kinds.is_empty() {
                self.pos
            } else {
                star
            };
            return Err(self.error(at, "expected an alias name after '*'"));
        }
        let target = self.anchors.get(name).copied();
        Ok(RawKind::Alias {
            name: name.to_string(),
            target,
        })
    }

    fn line_is_key(&self) -> bool {
        match self.peek() {
            Some(quote @ ('"' | '\'')) => {
                let line = self.rest().split('\n').next().unwrap_or("");
                let mut chars = line.char_indices().skip(1);
                let mut end = None;
                while let Some((i, c)) = chars.next() {
                    if quote == '"' && c == '\\' {
                        chars.next();
                    } else if c == quote {
                        if quote == '\'' && line.get(i + 1..).is_some_and(|r| r.starts_with('\'')) {
                            chars.next();
                            continue;
                        }
                        end = Some(i + 1);
                        break;
                    }
                }
                end.and_then(|e| line.get(e..)).is_some_and(|after| {
                    let after = after.trim_start_matches([' ', '\t']);
                    after.starts_with(':')
                        && matches!(after.as_bytes().get(1), None | Some(b' ' | b'\t'))
                })
            }
            Some('[' | '{' | '|' | '>') | None => false,
            _ => matches!(self.scan_plain(false).1, Stop::Colon(_)),
        }
    }

    /// Reads an alias at the column of block mapping keys. Its name can end
    /// with `:` only when a separate `:` follows it.
    fn alias_key(&mut self) -> Result<RawKind> {
        let kind = self.alias()?;
        if let RawKind::Alias { name, .. } = &kind
            && name.ends_with(':')
            && matches!(self.peek(), None | Some(' ' | '\t' | '\n'))
            && !self.rest().trim_start_matches([' ', '\t']).starts_with(':')
        {
            return Err(self.alias_colon_error(self.pos));
        }
        Ok(kind)
    }

    /// The error at a character that cannot follow the alias `name`.
    /// `after_colon` is `true` after the `:` of an alias key.
    fn unexpected_after_alias(&self, name: &str, after_colon: bool, context: Context) -> YamlError {
        match self.peek() {
            Some(c) if !after_colon && name.ends_with(['\'', '"']) => self.error(
                self.pos,
                format!("unexpected {} after the end of a quoted scalar", shown(c)),
            ),
            Some(':') if after_colon && name.ends_with(':') => {
                self.colon_after_key(self.pos, context)
            }
            Some(':') if after_colon => self.error(self.pos, CONTINUED_SCALAR),
            Some('#') if after_colon => self.error(
                self.pos,
                "unexpected '#', a comment needs a space before it",
            ),
            Some('-') if after_colon => self.error(
                self.pos,
                "unexpected '-', a list cannot start on the line of its key",
            ),
            _ => self.unexpected_here(),
        }
    }

    pub(super) fn alias_colon_error(&self, name_end: usize) -> YamlError {
        self.error(
            name_end - 1,
            "the name of the alias includes the ':', write a space before ':' if the alias is a key",
        )
    }

    fn block_content(
        &mut self,
        col: usize,
        parent: isize,
        context: Context,
        depth: usize,
    ) -> Result<Parsed> {
        let start = self.pos;
        let after_key = !context.own_line();
        match self.peek() {
            None => Ok(empty_scalar(start)),
            Some('-') if self.at_dash_item() => {
                if self.key_props.as_ref().is_some_and(|p| !p.is_empty()) {
                    return Err(self.error(
                        start,
                        "unexpected '-', a list cannot start on the line of its anchor or tag",
                    ));
                }
                if after_key {
                    let message = if context == Context::Marker {
                        "unexpected '-', a list cannot start on the line of '---'"
                    } else {
                        "unexpected '-', a list cannot start on the line of its key"
                    };
                    return Err(self.error(start, message));
                }
                Ok(Parsed::Node(self.block_sequence(col, false, depth)?, start))
            }
            Some('|' | '>') => Ok(Parsed::Scalar(self.block_scalar(parent)?)),
            Some(open @ ('[' | '{')) => self.flow_content(open, start, parent, depth),
            Some(quote @ ('"' | '\'')) => self.quoted_content(quote, start, col, parent, context, depth),
            Some('*') => {
                let save = self.pos;
                let value = self.alias()?;
                let name_end = self.pos;
                self.skip_spaces();
                // After a name that ends with `:`, only a separate `:` of a
                // key on its own line can follow.
                if self.slice(save, name_end).ends_with(':')
                    && !self.at_comment_or_eol()
                    && (after_key || self.peek() != Some(':'))
                {
                    return Err(self.alias_colon_error(name_end));
                }
                if self.peek() == Some(':') && matches!(self.peek_second(), None | Some(' ' | '\t' | '\n')) {
                    if after_key {
                        return Err(if context == Context::AfterKey {
                            self.unexpected_after_alias(self.slice(save + 1, name_end), false, context)
                        } else {
                            self.colon_after_key(self.pos, context)
                        });
                    }
                    self.pos = save;
                    return Ok(Parsed::Node(self.block_mapping(col, depth)?, start));
                }
                let after_colon = self.peek() == Some(':') && !after_key;
                if after_colon {
                    self.bump();
                }
                if self.finish_line().is_err() {
                    let name = self.slice(save + 1, name_end);
                    return Err(self.unexpected_after_alias(name, after_colon, context));
                }
                Ok(Parsed::Node(value, start))
            }
            Some('%') if self.explicit && col == 0 && self.peek_second().is_some_and(|c| !c.is_whitespace()) => {
                Err(self.error(
                    start,
                    "unexpected '%', a directive needs '...' on a line above it to end the document",
                ))
            }
            Some(c @ ('@' | '`' | '%')) => Err(self.error(
                start,
                format!("unexpected {}, a plain scalar cannot start with it, quote the value", shown(c)),
            )),
            Some('?') if !self.plain_indicator() && context.own_line() => {
                Ok(Parsed::Node(self.block_mapping(col, depth)?, start))
            }
            Some('?') if self.plain_indicator() => self.block_plain_or_mapping(col, parent, context, depth),
            Some('?' | ']' | '}' | ',') => Err(self.unexpected_here()),
            Some(_) => self.block_plain_or_mapping(col, parent, context, depth),
        }
    }

    /// Returns `true` when an indicator `?`, `-` or `:` at the position starts
    /// a plain scalar, because a character that is not a space follows it.
    pub(super) fn plain_indicator(&self) -> bool {
        let flow = !self.flow.kinds.is_empty();
        self.peek_second()
            .is_some_and(|c| !c.is_whitespace() && !(flow && is_flow_indicator(c)))
    }

    fn block_plain_or_mapping(
        &mut self,
        col: usize,
        parent: isize,
        context: Context,
        depth: usize,
    ) -> Result<Parsed> {
        let start = self.pos;
        let (_, stop) = self.scan_plain(false);
        if let Stop::Colon(colon) = stop {
            if !context.own_line() {
                if colon == start && context == Context::AfterKey {
                    return Err(self.error(colon, "unexpected ':'"));
                }
                return Err(self.colon_after_key(colon, context));
            }
            return Ok(Parsed::Node(self.block_mapping(col, depth)?, start));
        }
        Ok(Parsed::Scalar(self.block_plain(parent)?))
    }

    pub(super) fn colon_after_key(&self, pos: usize, context: Context) -> YamlError {
        if context == Context::Marker {
            self.error(
                pos,
                "unexpected ':', a mapping cannot start on the line of '---'",
            )
        } else {
            self.error(pos, "unexpected ':', quote the value if it contains \": \"")
        }
    }

    /// Reads a block sequence whose `-` indicators are at column `col`.
    /// `same_level` is `true` for a list at the indentation of its key.
    fn block_sequence(&mut self, col: usize, same_level: bool, depth: usize) -> Result<RawKind> {
        self.check_depth(depth)?;
        let mut items = Vec::new();
        loop {
            self.bump();
            self.skip_spaces();
            self.path.push(Segment::Index(items.len()));
            let item = if self.at_comment_or_eol() {
                let _ = self.finish_line();
                let parsed = self.parsed_below(col as isize, false, depth)?;
                self.finish_node(parsed, Props::default())
            } else {
                self.block_node(col as isize, Context::Block, depth + 1)?
            };
            self.path.pop();
            items.push(item);
            self.skip_blank_lines();
            if self.eof() {
                break;
            }
            let n = self.indent_here()?;
            if n < col {
                break;
            }
            let line_start = self.pos;
            self.pos += n;
            if n > col {
                return Err(self.error(self.pos, "unexpected indentation"));
            }
            if self.at_dash_item() {
                continue;
            }
            if same_level {
                self.pos = line_start;
                break;
            }
            if self.peek() == Some('-') {
                return Err(self.error(self.pos + 1, "expected a space after '-'"));
            }
            if let (_, Stop::Colon(_)) = self.scan_plain(false) {
                return Err(self.error(self.pos, "unexpected key among list items"));
            }
            return Err(self.error(self.pos, "unexpected value among list items"));
        }
        Ok(RawKind::Sequence(items))
    }

    pub(super) fn block_mapping(&mut self, col: usize, depth: usize) -> Result<RawKind> {
        self.check_depth(depth)?;
        let mut entries = Vec::new();
        loop {
            // An explicit key skips `block_key`, so that a chain of explicit
            // keys has one stack frame less for each level.
            let explicit = self.key_props.as_ref().is_none_or(Props::is_empty)
                && self.peek() == Some('?')
                && !self.plain_indicator();
            let (key, value_start) = if explicit {
                self.key_props = None;
                self.explicit_key(col, depth)?
            } else {
                (self.block_key()?, MappingValueStart::Inline)
            };
            self.path
                .push(Segment::Key(key.text().unwrap_or_default().to_string()));
            let value = match value_start {
                MappingValueStart::Empty => scalar_raw(empty_scalar_at(self.pos)),
                start => {
                    self.skip_spaces();
                    if self.at_comment_or_eol() {
                        let _ = self.finish_line();
                        let parsed = self.parsed_below(col as isize, true, depth)?;
                        self.finish_node(parsed, Props::default())
                    } else {
                        let context = match start {
                            MappingValueStart::Block => Context::Block,
                            _ => Context::AfterKey,
                        };
                        self.block_node(col as isize, context, depth + 1)?
                    }
                }
            };
            self.path.pop();
            entries.push((key, value));
            self.skip_blank_lines();
            if self.eof() {
                break;
            }
            let n = self.indent_here()?;
            if n < col {
                break;
            }
            self.pos += n;
            if n > col {
                return Err(self.error(self.pos, "unexpected indentation"));
            }
            if self.at_dash_item() {
                return Err(self.error(self.pos, "unexpected list item among mapping entries"));
            }
        }
        Ok(RawKind::Mapping(entries))
    }

    fn block_key(&mut self) -> Result<Raw> {
        let props_at = self.pos;
        let props = match self.key_props.take() {
            Some(props) => props,
            None => self.properties(None)?,
        };
        if !props.is_empty() && self.at_comment_or_eol() {
            return Err(self.error(
                props_at,
                "an anchor or a tag cannot be on a line of its own here, write it after the key or the '-'",
            ));
        }
        let start = self.pos;
        match self.peek() {
            Some('%')
                if self.explicit
                    && self.column(start) == 0
                    && self.peek_second().is_some_and(|c| !c.is_whitespace()) =>
            {
                return Err(self.error(
                    start,
                    "unexpected '%', a directive needs '...' on a line above it to end the document",
                ));
            }
            Some(c @ ('@' | '`' | '%')) => {
                return Err(self.error(
                    start,
                    format!(
                        "unexpected {}, a plain scalar cannot start with it, quote the value",
                        shown(c)
                    ),
                ));
            }
            Some(',' | ']' | '}' | '|' | '>') => return Err(self.unexpected_here()),
            _ => {}
        }
        if self.peek() == Some('*') {
            let kind = self.alias_key()?;
            let name_end = self.pos;
            self.skip_spaces();
            match self.peek() {
                Some(':') => {
                    self.bump();
                    if !matches!(self.peek(), None | Some(' ' | '\t' | '\n')) {
                        let name = self.slice(start + 1, name_end);
                        return Err(self.unexpected_after_alias(name, true, Context::Block));
                    }
                }
                Some(_) if !self.at_comment_or_eol() => {
                    let name = self.slice(start + 1, name_end);
                    return Err(self.unexpected_after_alias(name, false, Context::Block));
                }
                _ => {
                    if let Some(i) = colon_without_space(self.slice(start + 1, name_end)) {
                        return Err(self.error(start + i + 2, "expected a space after ':'"));
                    }
                    let at = if self.peek() == Some('#') {
                        name_end
                    } else {
                        self.pos
                    };
                    return Err(self.error(at, "expected ':' after the key"));
                }
            }
            return Ok(self.finish_node(Parsed::Node(kind, start), props));
        }
        let (text, style) = match self.peek() {
            Some(quote @ ('"' | '\'')) => {
                let key = self.quoted(quote, 0)?;
                if self.source_has_break(start) {
                    self.skip_spaces();
                    return Err(
                        self.error(self.pos, "unexpected ':', a key must be on a single line")
                    );
                }
                self.skip_spaces();
                if self.peek() == Some(':')
                    && !matches!(self.peek_second(), None | Some(' ' | '\t' | '\n'))
                {
                    self.bump();
                    return Err(self.unexpected_here());
                }
                let style = if quote == '"' {
                    Style::DoubleQuoted
                } else {
                    Style::SingleQuoted
                };
                (key, style)
            }
            Some(open @ ('[' | '{')) => {
                let line = self.rest().split('\n').next().unwrap_or("");
                let line = line.split(" #").next().unwrap_or(line).trim_end();
                if !(line.contains(": ") || line.contains(":\t") || line.ends_with(':')) {
                    let end = self.pos + self.rest().find('\n').unwrap_or(self.rest().len());
                    return Err(self.error(end, "expected ':' after the key"));
                }
                return Err(self.path_error(start, key_kind_message(open)));
            }
            Some('-') if self.at_dash_item() => {
                return Err(self.error(start, "unexpected list item among mapping entries"));
            }
            Some('?') if !self.plain_indicator() => return Err(self.unexpected_here()),
            _ => {
                let (end, stop) = self.scan_plain(false);
                let key = self.slice(start, end).to_string();
                match stop {
                    Stop::Colon(colon) => self.pos = colon,
                    _ => self.pos = end,
                }
                (key, Style::Plain)
            }
        };
        if self.peek() != Some(':')
            && style == Style::Plain
            && let Some(i) = colon_without_space(&text)
        {
            return Err(self.error(start + i + 1, "expected a space after ':'"));
        }
        if self.peek() == Some(':') {
            self.bump();
            Ok(self.finish_node(
                Parsed::Scalar(Scalar {
                    text,
                    style,
                    pos: start,
                }),
                props,
            ))
        } else {
            let line_end = self.pos + self.rest().find('\n').unwrap_or(self.rest().len());
            Err(self.error(line_end, "expected ':' after the key"))
        }
    }

    /// Reads an explicit key `? key` and the `:` line after it. Without a
    /// `:` line, the value is empty.
    fn explicit_key(&mut self, col: usize, depth: usize) -> Result<(Raw, MappingValueStart)> {
        self.bump();
        self.skip_spaces();
        let key = if self.at_comment_or_eol() {
            let here = self.pos;
            let _ = self.finish_line();
            let parsed = match self.parsed_below(col as isize, false, depth)? {
                // `parsed_below` gives a scalar only for an empty value.
                Parsed::Scalar(mut s) => {
                    s.pos = here;
                    Parsed::Scalar(s)
                }
                parsed => parsed,
            };
            self.finish_node(parsed, Props::default())
        } else {
            self.block_node(col as isize, Context::Block, depth + 1)?
        };
        let line_start = self.pos;
        self.skip_blank_lines();
        let n = self.indent_here()?;
        let at = self.pos + n;
        let colon = self.text.get(at..).unwrap_or("");
        let start = if n == col
            && colon.starts_with(':')
            && matches!(colon.as_bytes().get(1), None | Some(b' ' | b'\t' | b'\n'))
        {
            self.pos = at + 1;
            MappingValueStart::Block
        } else {
            self.pos = line_start;
            MappingValueStart::Empty
        };
        Ok((key, start))
    }
}
