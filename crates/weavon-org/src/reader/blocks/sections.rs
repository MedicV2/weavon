use crate::CrateResult as Result;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Attr, Block, Inline, ListAttributes};
use weavon_core::Extension;
use weavon_core::shared::auto_identifier;

use super::{Boundaries, heading_tags};
use crate::reader::Parser;

impl Parser<'_> {
    pub(super) fn section_list(
        &self,
        blocks: &mut std::iter::Peekable<std::vec::IntoIter<Block>>,
        parent: i64,
        depth: usize,
    ) -> Result<Block> {
        self.check_depth(depth)?;
        let mut items = Vec::new();
        while matches!(blocks.peek(), Some(Block::Header(b)) if b.0 > parent) {
            let Some(Block::Header(b)) = blocks.next() else {
                break;
            };
            let (level, _, title) = *b;
            let mut item = vec![Block::Para(title)];
            while blocks
                .peek()
                .is_some_and(|block| !matches!(block, Block::Header(_)))
            {
                item.extend(blocks.next());
            }
            if matches!(blocks.peek(), Some(Block::Header(b)) if b.0 > level) {
                item.push(self.section_list(blocks, level, depth + 1)?);
            }
            items.push(item);
        }
        Ok(Block::ordered_list(ListAttributes::default(), items))
    }

    pub(super) fn selected_headings(&self, lines: &[&str], boundaries: &Boundaries) -> Vec<bool> {
        let mut entries = vec![false; lines.len()];
        let mut ancestors = Vec::<(i64, usize, bool)>::new();
        for (position, level, title) in boundaries.headings(lines) {
            while ancestors
                .last()
                .is_some_and(|(previous, _, _)| *previous >= level)
            {
                ancestors.pop();
            }
            let tagged = heading_tags(title)
                .1
                .iter()
                .any(|tag| self.select.iter().any(|item| item == tag));
            if tagged {
                for (_, index, _) in ancestors.iter().rev() {
                    if entries.copy_at(*index) {
                        break;
                    }
                    *entries.at_mut(*index) = true;
                }
            }
            let active = tagged || ancestors.last().is_some_and(|(_, _, active)| *active);
            *entries.at_mut(position) = active;
            ancestors.push((level, position, active));
        }
        entries
    }

    pub(super) fn header(
        &mut self,
        level: i64,
        title: &str,
        tags: &[&str],
        mut attr: Attr,
        depth: usize,
    ) -> Result<Block> {
        let (word, rest) = title.split_once(char::is_whitespace).unwrap_or((title, ""));
        let keyword = self
            .keywords
            .iter()
            .find(|(k, _)| k == word)
            .map(|&(_, done)| done)
            .filter(|_| !rest.is_empty() || !tags.is_empty());
        let title = if keyword.is_some() {
            rest.trim_start()
        } else {
            title
        };
        let text = self.inlines(title, depth + 1)?;
        if attr.id.is_empty() && self.enabled(Extension::AutoIdentifiers) {
            let base = auto_identifier(&text, self.options.extensions);
            if base.is_empty() {
                self.empty_headings += 1;
                attr.id = self.ids.unique(&weavon_data::prefix_u64(
                    "section-",
                    (self.empty_headings) as u64,
                ));
            } else {
                attr.id = self.ids.unique(&base);
            }
        } else if !attr.id.is_empty() {
            self.ids.register(&attr.id);
        }
        let mut content = Vec::new();
        if let Some(done) = keyword.filter(|_| self.setting("todo", "t") != "nil") {
            content.push(Inline::span(
                Attr::new(
                    "",
                    vec![
                        weavon_core::shared::text_from(if done { "done" } else { "todo" }),
                        weavon_core::shared::text_from(word),
                    ],
                    vec![],
                ),
                vec![Inline::Str(weavon_core::shared::text_from(word))],
            ));
            if !text.is_empty() {
                content.push(Inline::Space);
            }
        }
        content.extend(text);
        if !tags.is_empty() && self.setting("tags", "t") != "nil" {
            content.push(Inline::Space);
            for (i, tag) in tags.iter().enumerate() {
                if i > 0 {
                    content.push(Inline::Str(weavon_core::shared::text_from("\u{a0}")));
                }
                content.push(Inline::span(
                    Attr::new(
                        "",
                        vec![weavon_core::shared::text_from("tag")],
                        vec![(
                            weavon_core::shared::text_from("tag-name"),
                            weavon_core::shared::text_from(tag),
                        )],
                    ),
                    vec![Inline::SmallCaps(vec![Inline::Str(
                        weavon_core::shared::text_from(tag),
                    )])],
                ));
            }
        }
        Ok(Block::header(
            level.saturating_add(self.heading_shift).max(1),
            attr,
            content,
        ))
    }
}

pub(super) fn planning_block(entries: Vec<(&str, &str)>) -> Block {
    let mut content = Vec::new();
    for (key, timestamp) in entries {
        if !content.is_empty() {
            content.push(Inline::Space);
        }
        content.push(Inline::Strong(vec![Inline::Str(
            weavon_core::shared::text_from(key),
        )]));
        content.push(Inline::Space);
        content.push(Inline::Emph(vec![Inline::Str(
            weavon_core::shared::text_from(timestamp),
        )]));
    }
    Block::Plain(content)
}

pub(super) fn property(line: &str) -> Option<(&str, &str)> {
    line.trim()
        .strip_prefix(':')?
        .split_once(':')
        .map(|(key, value)| (key, value.trim()))
}

pub(super) fn heading_properties(lines: &[&str]) -> Attr {
    let mut attr = Attr::default();
    let mut id = "";
    for line in lines {
        if let Some((key, value)) = property(line) {
            match key.to_ascii_lowercase().as_str() {
                "custom_id" => attr.id = weavon_core::shared::text_from(value),
                "id" => id = value,
                "class" => attr
                    .classes
                    .extend(value.split_whitespace().map(Into::into)),
                "unnumbered" if value != "nil" => attr
                    .classes
                    .push(weavon_core::shared::text_from("unnumbered")),
                "unnumbered" => {}
                key => attr.attributes.push((
                    weavon_core::shared::text_from(key),
                    weavon_core::shared::text_from(value),
                )),
            }
        }
    }
    if attr.id.is_empty() {
        attr.id = weavon_core::shared::text_from(id);
    }
    attr
}
