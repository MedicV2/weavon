//! The fields of a `TSWP.StorageArchive`.
//!
//! | Field | Content |
//! | --- | --- |
//! | 1 | kind of the text: 0 body, 3 text box (the default), and others |
//! | 3 | text, repeated, in order |
//! | 5 | paragraph styles, a `TSWP.ObjectAttributeTable` |
//! | 9 | attachments, a `TSWP.ObjectAttributeTable` |
//!
//! Each entry (field 1) of an attribute table has a character index (field
//! 1), in UTF-16 code units, and a `TSP.Reference` (field 2). A paragraph
//! ends at a line feed, a carriage return, U+2029, a page break (U+000C), or
//! a section break (U+0004). U+2028 and the vertical tab are line breaks. U+FFFC marks
//! the place of an attachment.

use weavon_ast::{Attr, Block, Inline};
use weavon_plugin_sdk::Failure;

use crate::MAX_INLINES;
use crate::proto::{Message, Value};
use crate::render::DocumentWriter;
use crate::store::ObjectId;

pub(crate) const KIND_BODY: u64 = 0;
pub(crate) const KIND_TEXT_BOX: u64 = 3;

#[derive(Debug)]
pub(crate) struct Storage<'a> {
    pub(crate) kind: u64,
    text: Vec<&'a str>,
    styles: Vec<(u64, ObjectId)>,
    attachments: Vec<(u64, ObjectId)>,
}

fn attribute_table(table: Option<Message<'_>>) -> Result<Vec<(u64, ObjectId)>, Failure> {
    let mut entries = Vec::new();
    if let Some(table) = table {
        for entry in table.messages(1) {
            let entry = entry?;
            if let (Some(index), Some(object)) = (entry.uint(1)?, entry.reference(2)?) {
                entries.push((index, object));
            }
        }
    }
    entries.sort_by_key(|(index, _)| *index);
    Ok(entries)
}

impl<'a> Storage<'a> {
    pub(crate) fn read(message: Message<'a>) -> Result<Self, Failure> {
        let text = message
            .repeated(3)
            .map(|value| match value? {
                Value::Bytes(bytes) => std::str::from_utf8(bytes).map_err(|_| Failure::Malformed),
                _ => Err(Failure::Malformed),
            })
            .collect::<Result<_, _>>()?;
        Ok(Storage {
            kind: message.uint(1)?.unwrap_or(KIND_TEXT_BOX),
            text,
            styles: attribute_table(message.message(5)?)?,
            attachments: attribute_table(message.message(9)?)?,
        })
    }

    fn chars(&self) -> impl Iterator<Item = char> {
        self.text.iter().flat_map(|piece| piece.chars())
    }

    pub(crate) fn has_text(&self) -> bool {
        self.chars().any(|c| matches!(Char::of(c), Char::Text(_)))
    }

    pub(crate) fn plain(&self) -> String {
        self.chars()
            .filter_map(|c| match Char::of(c) {
                Char::Text(c) => Some(c),
                Char::Space | Char::LineBreak | Char::ParagraphEnd => Some(' '),
                Char::Attachment | Char::Ignored => None,
            })
            .collect()
    }

    fn style_at(&self, index: u64) -> Option<ObjectId> {
        let after = self.styles.partition_point(|(start, _)| *start <= index);
        after
            .checked_sub(1)
            .and_then(|last| self.styles.get(last))
            .map(|(_, style)| *style)
    }

    fn attachment_at(&self, index: u64) -> Option<ObjectId> {
        let at = self
            .attachments
            .binary_search_by_key(&index, |(start, _)| *start)
            .ok()?;
        self.attachments.get(at).map(|(_, object)| *object)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Char {
    Text(char),
    Space,
    LineBreak,
    ParagraphEnd,
    Attachment,
    Ignored,
}

impl Char {
    fn of(c: char) -> Char {
        match c {
            '\n' | '\r' | '\u{2029}' | '\u{000C}' | '\u{0004}' => Char::ParagraphEnd,
            '\u{2028}' | '\u{000B}' => Char::LineBreak,
            '\u{FFFC}' => Char::Attachment,
            '\u{00A0}' | '\u{2007}' | '\u{202F}' => Char::Text(c),
            c if c.is_whitespace() => Char::Space,
            c if c.is_control() || ('\u{FFF9}'..='\u{FFFB}').contains(&c) => Char::Ignored,
            c => Char::Text(c),
        }
    }
}

pub(crate) fn inline_runs(
    text: &str,
    mut emit: impl FnMut(Vec<Inline>) -> Result<(), Failure>,
) -> Result<(), Failure> {
    let mut words = Words::default();
    for c in text.chars() {
        match Char::of(c) {
            Char::Text(c) => {
                if words.is_full() {
                    emit(std::mem::take(&mut words).finish())?;
                }
                words.push(c);
            }
            Char::Space | Char::LineBreak | Char::ParagraphEnd => words.separate(Inline::Space),
            Char::Attachment | Char::Ignored => {}
        }
    }
    let rest = words.finish();
    if rest.is_empty() { Ok(()) } else { emit(rest) }
}

pub(crate) fn inlines(text: &str) -> Result<Vec<Inline>, Failure> {
    let mut inlines = Vec::new();
    inline_runs(text, |run| {
        if inlines.is_empty() {
            inlines = run;
            Ok(())
        } else {
            Err(Failure::Limit)
        }
    })?;
    Ok(inlines)
}

#[derive(Default)]
struct Words {
    inlines: Vec<Inline>,
    word: String,
    separator: Option<Inline>,
}

impl Words {
    fn push(&mut self, c: char) {
        self.word.push(c);
    }

    fn is_full(&self) -> bool {
        self.word.is_empty() && self.inlines.len() + 2 > MAX_INLINES
    }

    fn end_word(&mut self) {
        if self.word.is_empty() {
            return;
        }
        if !self.inlines.is_empty() {
            self.inlines
                .push(self.separator.take().unwrap_or(Inline::Space));
        }
        self.separator = None;
        self.inlines.push(Inline::Str(self.word.as_str().into()));
        self.word.clear();
    }

    fn separate(&mut self, separator: Inline) {
        self.end_word();
        if self.inlines.is_empty() {
            return;
        }
        if separator == Inline::LineBreak || self.separator.is_none() {
            self.separator = Some(separator);
        }
    }

    fn finish(mut self) -> Vec<Inline> {
        self.end_word();
        self.inlines
    }
}

pub(crate) struct ParagraphWriter<'d, 'o, H, A> {
    pub(crate) doc: &'d mut DocumentWriter<'o>,
    pub(crate) heading_level_of: H,
    pub(crate) attachment_block_of: A,
}

impl<H, A> ParagraphWriter<'_, '_, H, A>
where
    H: FnMut(ObjectId) -> Result<Option<i64>, Failure>,
    A: FnMut(ObjectId) -> Result<Option<Block>, Failure>,
{
    pub(crate) fn write(&mut self, storage: &Storage<'_>) -> Result<(), Failure> {
        let mut words = Words::default();
        let mut index: u64 = 0;
        let mut start: u64 = 0;
        for c in storage.chars() {
            match Char::of(c) {
                Char::Text(c) => {
                    if words.is_full() {
                        self.paragraph(storage, start, &mut words)?;
                    }
                    words.push(c);
                }
                Char::Space => words.separate(Inline::Space),
                Char::LineBreak => words.separate(Inline::LineBreak),
                Char::ParagraphEnd => {
                    self.paragraph(storage, start, &mut words)?;
                    start = index + c.len_utf16() as u64;
                }
                Char::Attachment => {
                    if let Some(block) = storage
                        .attachment_at(index)
                        .map(&mut self.attachment_block_of)
                        .transpose()?
                        .flatten()
                    {
                        self.paragraph(storage, start, &mut words)?;
                        self.doc.block(&block)?;
                    }
                }
                Char::Ignored => {}
            }
            index += c.len_utf16() as u64;
        }
        self.paragraph(storage, start, &mut words)
    }

    fn paragraph(
        &mut self,
        storage: &Storage<'_>,
        start: u64,
        words: &mut Words,
    ) -> Result<(), Failure> {
        let inlines = std::mem::take(words).finish();
        if inlines.is_empty() {
            return Ok(());
        }
        let level = match storage.style_at(start) {
            Some(style) => (self.heading_level_of)(style)?,
            None => None,
        };
        let block = match level {
            Some(level) => Block::header(level, Attr::default(), inlines),
            None => Block::Para(inlines),
        };
        self.doc.block(&block)
    }
}
