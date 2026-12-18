use std::fmt::Write;

use crate::Result;
use weavon_ast::{Attr, Block, Inline};

use super::blocks::Flow;
use super::inlines::Run;
use super::styles::Kind;
use super::xml::{WORD_NAMESPACES, Xml};
use super::{LinkPart, Renderer};

pub(super) const SEPARATORS: &str = concat!(
    r#"<w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator /></w:r></w:p></w:footnote>"#,
    r#"<w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator /></w:r></w:p></w:footnote>"#,
);

impl Renderer<'_> {
    pub(super) fn note(&mut self, out: &mut Xml, blocks: &[Block], depth: usize) -> Result<()> {
        let id = self.word_id();
        let mut note = self.budget.xml();
        let _ = write!(note, "<w:footnote w:id=\"{id}\"");
        if self.part_links.is_some() {
            let _ = write!(note, " {WORD_NAMESPACES}");
        }
        note.raw(">");
        let mut flow = Flow {
            style: Some("FootnoteText"),
            note: true,
            ..Flow::default()
        };
        if !matches!(
            blocks.first(),
            Some(Block::Plain(_) | Block::Para(_) | Block::LineBlock(_))
        ) {
            self.open_paragraph(&mut note, &mut flow, None);
            note.raw("</w:p>");
        }
        let first = self.first;
        let part = std::mem::replace(&mut self.link_part, LinkPart::Footnotes);
        let result = self.blocks(&mut note, blocks, flow, depth);
        self.link_part = part;
        self.first = first;
        result?;
        note.raw("</w:footnote>");
        self.notes.append(note);
        let reference = weavon_ast::join_text!("<w:footnoteReference w:id=\"", id, "\" />");
        // Pandoc gives the reference run only the character style.
        Run::default()
            .styled(self.styles.id(Kind::Character, "FootnoteReference"))
            .markup(out, &reference);
        Ok(())
    }

    pub(super) fn comment(
        &mut self,
        out: &mut Xml,
        attr: &Attr,
        content: &[Inline],
        run: Run<'_>,
        depth: usize,
    ) -> Result<()> {
        let key = attr
            .get("id")
            .or_else(|| attr.get("comment-id"))
            .unwrap_or(&attr.id);
        let original = key
            .parse::<u64>()
            .ok()
            .filter(|id| self.source_comments.iter().any(|(k, _)| k == id));
        if attr.has_class("comment-start") {
            self.budget.charge(key.len().saturating_add(32))?;
            let retained = original.filter(|id| {
                self.source_comments
                    .iter()
                    .find(|(k, _)| k == id)
                    .is_some_and(|(_, text)| {
                        text == weavon_core::shared::stringify(content).as_str()
                    })
            });
            let id = if let Some(id) = original {
                id
            } else if self.collab.tracking {
                self.word_id()
            } else {
                key.parse::<u64>()
                    .ok()
                    .filter(|id| {
                        if u32::try_from(*id).is_ok() && !self.used_comment_ids.contains(id) {
                            self.used_comment_ids.push(*id);
                            true
                        } else {
                            false
                        }
                    })
                    .unwrap_or_else(|| {
                        loop {
                            let id = self.word_id();
                            if !self.used_comment_ids.contains(&id) {
                                self.used_comment_ids.push(id);
                                break id;
                            }
                        }
                    })
            };
            if let Some((_, existing)) = self.comment_ids.iter_mut().find(|(k, _)| k == key) {
                *existing = id;
            } else {
                self.comment_ids.push((key.to_owned(), id));
            }
            if retained.is_none() {
                if original.is_some() && !self.updated_comment_ids.contains(&id) {
                    self.updated_comment_ids.push(id);
                }
                self.comment_text(id, attr, content, depth)?;
            }
            let _ = write!(out, "<w:commentRangeStart w:id=\"{id}\" />");
        } else {
            let existing = self
                .comment_ids
                .iter()
                .position(|(k, _)| k == key)
                .map(|idx| self.comment_ids.swap_remove(idx).1);
            if let Some(id) = existing.or(original) {
                let _ = write!(out, "<w:commentRangeEnd w:id=\"{id}\" />");
                self.comment_reference(out, id, run);
            }
            self.inlines(out, content, run, depth)?;
        }
        Ok(())
    }

    /// Adds the comment `id` with the text `content` to `word/comments.xml`.
    /// The `author` and `date` pairs of `attr` give the comment attributes.
    pub(super) fn comment_text(
        &mut self,
        id: u64,
        attr: &Attr,
        content: &[Inline],
        depth: usize,
    ) -> Result<()> {
        let mut comment = self.budget.xml();
        let _ = write!(comment, "<w:comment w:id=\"{id}\"");
        if let Some(author) = self.comment_author(attr) {
            comment.raw(" w:author=\"");
            comment.escaped(author);
            comment.raw("\"");
        }
        if let Some(date) = self.date_of(attr) {
            comment.raw(" w:date=\"");
            comment.escaped(&date);
            comment.raw("\"");
        }
        if self.part_links.is_some() {
            let _ = write!(comment, " {WORD_NAMESPACES}");
        }
        comment.raw(">");
        let first = self.first;
        let part = std::mem::replace(&mut self.link_part, LinkPart::Comments);
        let result = self.untracked(|this| {
            this.open_paragraph(&mut comment, &mut Flow::default(), Some("CommentText"));
            Run::default()
                .styled(this.styles.id(Kind::Character, "CommentReference"))
                .markup(&mut comment, "<w:annotationRef />");
            this.inlines(&mut comment, content, Run::default(), depth)
        });
        self.link_part = part;
        self.first = first;
        result?;
        comment.raw("</w:p></w:comment>");
        self.comments.append(comment);
        Ok(())
    }

    /// Writes the reference run of the comment `id`.
    pub(super) fn comment_reference(&mut self, out: &mut Xml, id: u64, run: Run<'_>) {
        run.styled(self.styles.id(Kind::Character, "CommentReference"))
            .markup(
                out,
                &weavon_ast::join_text!("<w:commentReference w:id=\"", id, "\" />"),
            );
    }
}
