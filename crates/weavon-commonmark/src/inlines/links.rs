use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Attr, Inline, Target, Text};
use weavon_core::shared::text_from;

use super::{Bracket, Kind, LinkDef, Parser};
use crate::FastHashMap;
use crate::scan::{
    normalize_label_cow, scan_link_destination, scan_link_label, scan_link_title, skip_spnl,
    unescape_destination_str, unescape_str,
};

impl<'a, 'e> Parser<'a, 'e> {
    pub(super) fn parse_bare_autolink(&mut self) -> bool {
        if !self.has_dot {
            return false;
        }
        let Some(first) = self.char_at(self.pos) else {
            return false;
        };
        if !(is_word_char(first) || matches!(first, '.' | '-' | '_' | '+'))
            || (is_word_char(first) && self.char_before(self.pos).is_some_and(is_word_char))
        {
            return false;
        }
        let preceded_ok = match self.char_before(self.pos) {
            None => true,
            Some(c) if c.is_whitespace() => true,
            Some(c) if is_word_char(c) => false,
            Some(c) => matches!(c, '(' | '*' | '_' | '~' | '['),
        };
        let start = self.pos;
        let mut prefix = "";
        let mut end = None;
        if preceded_ok {
            let word_end = self.word_end(start);
            let word = self.slice(start, word_end);
            if word == "www" {
                if let Some(p) = self.valid_domain(start) {
                    end = Some(self.link_path(p));
                    prefix = "http://";
                }
            } else if weavon_ast::is_name!(word, "http" | "https" | "ftp")
                && self.s.get(word_end..word_end + 3) == Some(b"://")
                && let Some(p) = self.valid_domain(word_end + 3)
            {
                end = Some(self.link_path(p));
            }
        }
        if end.is_none() && self.has_at {
            let p = self.runs().email_end.get(start).copied().unwrap_or(start);
            if p > start
                && self.byte(p) == b'@'
                && let Some(domain_end) = self.valid_domain(p + 1)
            {
                end = Some(domain_end);
                prefix = "mailto:";
            }
        }
        let Some(end) = end else {
            return false;
        };
        let slice = self.slice(start, end);
        let label = crate::builder::text(slice);
        let mut url = weavon_ast::Text::with_capacity(prefix.len() + slice.len());
        url.push_str(prefix);
        url.push_str(slice);
        self.pos = end;
        self.append_inline(Inline::link(Attr::default(), label, Target::new(url, "")));
        true
    }

    fn word_end(&self, mut p: usize) -> usize {
        while let Some(c) = self.char_at(p) {
            crate::steps::add(1);
            if is_word_char(c) {
                p += c.len_utf8();
            } else {
                break;
            }
        }
        p
    }

    /// The run tables of the text, made at the first use.
    fn runs(&mut self) -> &Runs {
        let text = self.text;
        self.runs.get_or_insert_with(|| Runs::new(text))
    }

    /// Returns the end of one domain part: a run of word characters, `-` and
    /// `_` that ends with a word character.
    fn domain_part(&mut self, start: usize) -> Option<usize> {
        let end = self.runs().domain_end.get(start).copied().unwrap_or(start);
        (end > start && self.char_before(end).is_some_and(is_word_char)).then_some(end)
    }

    /// Returns the end of a domain that starts at `start`: parts joined by dots,
    /// at least two. The result after each part is kept, so that each part is read once.
    fn valid_domain(&mut self, start: usize) -> Option<usize> {
        let first = self.domain_part(start)?;
        let mut path = Vec::new();
        let mut p = first;
        let (mut end, mut parts) = loop {
            crate::steps::add(1);
            if let Some(chain) = &self.domain_chain
                && let Some(&known) = chain.get(&p)
            {
                break known;
            }
            if self.byte(p) == b'.'
                && let Some(next) = self.domain_part(p + 1)
            {
                path.push(p);
                p = next;
            } else {
                break (p, 0);
            }
        };
        let chain = self.domain_chain.get_or_insert_with(FastHashMap::default);
        chain.insert(p, (end, parts));
        while let Some(position) = path.pop() {
            parts += 1;
            chain.insert(position, (end, parts));
        }
        if parts == 0 {
            end = first;
        }
        (parts > 0).then_some(end)
    }

    /// Returns the end of the path of a bare autolink, as `linkPath` of
    /// `Commonmark/Extensions/Autolink.hs` reads it. Spaces, line ends, `<`
    /// and an unmatched `)` or `]` end the path. A run of trailing punctuation
    /// (which can hold `)` and `<`) stays in the path only when the path goes
    /// on after the run. `&` ends the path when an entity and the end of the
    /// link follow it.
    fn link_path(&self, start: usize) -> usize {
        let mut p = start;
        let (mut parens, mut brackets) = (0usize, 0usize);
        loop {
            crate::steps::add(1);
            let Some(c) = self.char_at(p) else {
                return p;
            };
            match c {
                '&' if self.entity_ends_link(p) => return p,
                '(' => parens += 1,
                ')' if parens > 0 => parens -= 1,
                '[' => brackets += 1,
                ']' if brackets > 0 => brackets -= 1,
                ')' | ']' | '<' | ' ' | '\t' | '\n' | '\r' => return p,
                c if is_link_trailing(c) => {
                    let run_end = self.trailing_run_end(p);
                    let goes_on = match self.char_at(run_end) {
                        None | Some(' ' | '\t' | '\n' | '\r') => false,
                        Some('&') => !self.entity_ends_link(run_end),
                        Some(']') => brackets > 0,
                        Some(_) => true,
                    };
                    if !goes_on {
                        return p;
                    }
                    p = run_end;
                    continue;
                }
                _ => {}
            }
            p += c.len_utf8();
        }
    }

    /// Returns the end of the run of trailing punctuation at `p`.
    fn trailing_run_end(&self, mut p: usize) -> usize {
        while self.char_at(p).is_some_and(is_link_trailing) {
            crate::steps::add(1);
            p += 1;
        }
        p
    }

    /// Returns `true` when the `&` at `p` starts a word, `;`, trailing
    /// punctuation and then white space or the end of the text.
    fn entity_ends_link(&self, p: usize) -> bool {
        let word_end = self.word_end(p + 1);
        if word_end == p + 1 || self.byte(word_end) != b';' {
            return false;
        }
        let end = self.trailing_run_end(word_end + 1);
        matches!(self.char_at(end), None | Some(' ' | '\t' | '\n' | '\r'))
    }

    fn pop_bracket(&mut self) {
        self.brackets.pop();
        self.link_floor = self.link_floor.min(self.brackets.len());
    }

    pub(super) fn push_bracket(&mut self, node: usize, image: bool, start: usize) {
        self.bracket_bottom.get_or_insert(start.saturating_sub(1));
        if let Some(last) = self.brackets.last_mut() {
            last.bracket_after = true;
        }
        self.brackets.push(Bracket {
            node,
            image,
            bracket_after: false,
            start,
        });
    }

    pub(super) fn parse_open_bracket(&mut self) -> bool {
        let wiki = self.config().wiki_after || self.config().wiki_before;
        if wiki && self.parse_wikilink() {
            return true;
        }
        if self.config().footnotes && self.byte(self.pos + 1) == b'^' && self.parse_note_ref() {
            return true;
        }
        self.pos += 1;
        let node = self.append(Kind::Bracket("["));
        self.push_bracket(node, false, self.pos);
        true
    }

    /// Returns the position of the next `]` at or after `from`. The last search is
    /// kept, so that many open wikilinks read the text once.
    fn next_close_bracket(&mut self, from: usize) -> Option<usize> {
        if let Some((searched, found)) = self.close_memo
            && searched <= from
            && found.is_none_or(|f| f >= from)
        {
            return found;
        }
        let found = self
            .s
            .get(from..)
            .and_then(|r| r.iter().position(|&b| b == b']'))
            .map(|i| from + i);
        crate::steps::add(found.map_or(self.s.len(), |f| f + 1).saturating_sub(from) as u64);
        self.close_memo = Some((from, found));
        found
    }

    fn parse_wikilink(&mut self) -> bool {
        if self.s.get(self.pos..self.pos + 2) != Some(b"[[") || self.byte(self.pos + 2) == b'[' {
            return false;
        }
        let start = self.pos + 2;
        let Some(close) = self.next_close_bracket(start) else {
            return false;
        };
        if self.byte(close + 1) != b']' {
            return false;
        }
        let inner = self.slice(start, close);
        let (title, url) = match inner.split_once('|') {
            None => (inner, inner),
            Some((a, b)) if self.config().wiki_before => (a, b),
            Some((a, b)) => (b, a),
        };
        let title = unescape_str(title);
        let url = unescape_str(url);
        fn trim(s: &str) -> &str {
            s.trim_matches([' ', '\t', '\n', '\r'])
        }
        self.pos = close + 2;
        self.append_inline(Inline::link(
            Attr::new("", vec!["wikilink".into()], Vec::new()),
            crate::builder::text(trim(&title)),
            Target::new(trim(&url), ""),
        ));
        true
    }

    /// Returns the end and the label of a footnote reference `[^label]` at `pos`
    /// when the label has a definition.
    pub(super) fn note_label_at(&self, pos: usize) -> Option<(usize, String)> {
        if self.byte(pos) != b'[' || self.byte(pos + 1) != b'^' {
            return None;
        }
        let end = crate::scan::scan_note_label(self.s, pos)?;
        let label = normalize_label_cow(self.slice(pos + 2, end - 1));
        if label.is_empty() || self.env.current_note == Some(label.as_ref()) {
            return None;
        }
        self.env
            .notes
            .contains_key(label.as_ref())
            .then(|| (end, label.into_owned()))
    }

    fn parse_note_ref(&mut self) -> bool {
        let Some((end, label)) = self.note_label_at(self.pos) else {
            return false;
        };
        let Some(blocks) = self.env.notes.get(&label) else {
            return false;
        };
        self.pos = end;
        if self.env.current_note.is_some() {
            self.append_inline(Inline::Str(weavon_ast::Text::default()));
        } else {
            let blocks = blocks.clone();
            self.append_inline(Inline::Note(blocks));
        }
        true
    }

    pub(super) fn close_bracket(&mut self) {
        self.pos += 1;
        let after = self.pos;
        let Some(opener) = self.brackets.last().cloned() else {
            self.append_text("]");
            return;
        };
        if self.config().spans
            && self.peek() == b'{'
            && let Some((end, pairs)) = crate::attrs::parse_attributes(self.text, self.pos)
        {
            self.pos = end;
            self.bracket_end = Some(end);
            let attr = crate::attrs::merge(pairs, Attr::default());
            self.finish_bracket(&opener, after, opener.image, |children| {
                Inline::span(attr, children)
            });
            return;
        }
        let index = self.brackets.len().saturating_sub(1);
        if !opener.image && index < self.link_floor {
            self.bracket_end = Some(after);
            self.pop_bracket();
            self.append_text("]");
            return;
        }
        let mut found: Option<(Target, Attr)> = None;
        if self.peek() == b'(' {
            let p = skip_spnl(self.s, self.pos + 1);
            if let Some((dest_end, dest)) = scan_link_destination(self.s, p) {
                let mut q = skip_spnl(self.s, dest_end);
                let mut title = Text::default();
                let space_before = q > dest_end;
                let mut has_title = false;
                if space_before && let Some((title_end, raw)) = scan_link_title(self.s, q) {
                    let raw_str = std::str::from_utf8(raw).unwrap_or("");
                    title = text_from(unescape_str(raw_str).as_ref());
                    q = skip_spnl(self.s, title_end);
                    has_title = true;
                }
                if self.byte(q) == b')' && (has_title || !space_before) {
                    let dest_str = std::str::from_utf8(dest).unwrap_or("");
                    let unescaped = unescape_destination_str(dest_str);
                    let rebased = crate::rebase::rebase_path_cow(self.env.dir, unescaped);
                    found = Some((Target::new(rebased.as_ref(), title), Attr::default()));
                    self.pos = q + 1;
                }
            }
        }
        if found.is_none() {
            let label_end = scan_link_label(self.s, self.pos);
            let label = match label_end {
                Some(end) if end > self.pos + 2 => Some(self.slice(self.pos + 1, end - 1)),
                _ if !opener.bracket_after => Some(self.slice(opener.start, after - 1)),
                _ => None,
            };
            if let Some(label) = label
                && let Some(def) = self.lookup(label)
            {
                found = Some((
                    Target::new(def.url.clone(), def.title.clone()),
                    def.attr.clone(),
                ));
                if let Some(end) = label_end {
                    self.pos = end;
                }
            }
        }
        match found {
            Some((target, mut attr)) => {
                self.bracket_end = Some(self.pos);
                if self.config().attributes
                    && let Some((end, extra)) = crate::attrs::parse_attributes(self.text, self.pos)
                {
                    self.pos = end;
                    attr = crate::attrs::merge(extra, attr);
                }
                let image = opener.image;
                let made = self.finish_bracket(&opener, after, false, |children| {
                    if image {
                        Inline::image(attr, children, target)
                    } else {
                        Inline::link(attr, children, target)
                    }
                });
                if made && !image {
                    self.link_floor = self.brackets.len();
                }
            }
            None => {
                self.pop_bracket();
                self.pos = after;
                self.bracket_end = Some(after);
                self.append_text("]");
                // With no chunk between the bottom and the opener, `processBs` moves its
                // bottom after the closer, and a `[]` right after it never pairs: it
                // stays text, and attributes after it go to the token `]` only.
                let opener_at = opener.start.saturating_sub(1);
                if self.bracket_bottom.is_none_or(|bottom| opener_at <= bottom) {
                    self.bracket_bottom = Some(after);
                    if self.s.get(after..after + 2) == Some(b"[]") {
                        self.token_start = after;
                        self.pos = after + 1;
                        self.append_text("[");
                        self.token_start = self.pos;
                        self.pos += 1;
                        self.append(Kind::Token("]".into()));
                    }
                }
            }
        }
    }

    /// Makes an inline from the nodes after the opener. Returns `false` when the
    /// nesting limit stops it.
    /// Makes an inline from the nodes after the opener. When the nesting limit
    /// stops it, the text after `]` (at `after`) is read again as text.
    fn finish_bracket(
        &mut self,
        opener: &Bracket,
        after: usize,
        bang: bool,
        make: impl FnOnce(Vec<Inline>) -> Inline,
    ) -> bool {
        if self.exhausted {
            self.pop_bracket();
            self.pos = after;
            self.append_text("]");
            return false;
        }
        self.process_emphasis(Some(opener.node));
        self.pop_bracket();
        let mut depth = 0;
        let mut cursor = self.nodes.get(opener.node).and_then(|n| n.next);
        while let Some(index) = cursor {
            crate::steps::add(1);
            depth = depth.max(self.node_depth(index));
            cursor = self.nodes.get(index).and_then(|n| n.next);
        }
        if depth + 1 >= self.env.depth_budget {
            self.exhausted = true;
            self.pos = after;
            self.append_text("]");
            return false;
        }
        let (children, depth) = self.take_between(opener.node, None);
        let node = opener.node;
        let inline = make(children);
        let start = self.nodes.at(node).source.start + usize::from(bang);
        let end = if matches!(inline, Inline::Span(..)) {
            self.pos
        } else {
            self.bracket_end.unwrap_or(self.pos)
        };
        let index = self.insert_after(node, Kind::Inline(inline, depth + 1));
        self.nodes[index].source = start..end;
        if bang {
            if let Some(n) = self.nodes.get_mut(node) {
                n.kind = Kind::Token("!".into());
                n.source.end = start;
            }
        } else {
            self.unlink(node);
        }
        self.tail = Some(index);
        true
    }

    fn lookup(&self, label: &str) -> Option<&'e LinkDef> {
        let key = normalize_label_cow(label);
        if key.is_empty() {
            return None;
        }
        self.env
            .refs
            .get(key.as_ref())
            .or_else(|| self.env.implicit_refs.get(key.as_ref()))
    }
}

/// The kind of character next to a delimiter run, as the `commonmark` tokenizer classifies it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CharClass {
    Space,
    Word,
    Symbol,
}

/// Returns `true` for a letter, a number or a combining mark (the Unicode
/// categories L, N and M), as the `commonmark` tokenizer groups word characters.
pub(crate) fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || crate::marks::is_mark(c)
}

/// The trailing punctuation of `Commonmark/Extensions/Autolink.hs`.
fn is_link_trailing(c: char) -> bool {
    matches!(
        c,
        '!' | '"' | '\'' | ')' | '*' | ',' | '.' | ':' | ';' | '?' | '_' | '~' | '<'
    )
}

pub(super) fn classify(c: Option<char>) -> CharClass {
    match c {
        None => CharClass::Space,
        Some(c) if c.is_whitespace() => CharClass::Space,
        Some(c) if is_word_char(c) => CharClass::Word,
        Some(_) => CharClass::Symbol,
    }
}

pub(super) use weavon_commonmark_cold::cold_helpers::Runs;
