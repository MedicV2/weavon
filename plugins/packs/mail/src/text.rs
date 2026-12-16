//! Plain text as Pandoc inlines and blocks.
//!
//! A blank line ends a paragraph. A line break inside a paragraph is a
//! `SoftBreak`, so an output format can wrap the text again. Lines that
//! start with `>` are a block quote, and `>>` is a quote in a quote. A
//! paragraph holds at most `MAX_BUFFERED_INLINES` inlines, and the text
//! after them starts a new paragraph.

use weavon_ast::{Block, Inline};

use crate::MailError;
use crate::render::DocumentWriter;

const MAX_QUOTE_DEPTH: usize = 16;
const MAX_BUFFERED_INLINES: usize = 8_192;

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| c.is_ascii_whitespace())
        .filter(|word| !word.is_empty())
}

pub(crate) fn inlines(text: &str) -> Vec<Inline> {
    let mut out = Vec::new();
    for word in words(text) {
        if !out.is_empty() {
            out.push(Inline::Space);
        }
        out.push(Inline::Str(word.into()));
    }
    out
}

fn quote(line: &str) -> (usize, &str) {
    let mut depth = 0;
    let mut rest = line;
    while depth < MAX_QUOTE_DEPTH {
        match rest.trim_start_matches(' ').strip_prefix('>') {
            Some(after) => {
                depth += 1;
                rest = after;
            }
            None => break,
        }
    }
    (depth, rest)
}

struct TextWriter<'d, 'o> {
    doc: &'d mut DocumentWriter<'o>,
    depth: usize,
    paragraph: Vec<Inline>,
}

impl TextWriter<'_, '_> {
    fn end_paragraph(&mut self) -> Result<(), MailError> {
        if self.paragraph.is_empty() {
            return Ok(());
        }
        let inlines = std::mem::take(&mut self.paragraph);
        self.doc.block(&Block::Para(inlines))
    }

    fn set_depth(&mut self, depth: usize) -> Result<(), MailError> {
        while self.depth < depth {
            self.doc.open_quote()?;
            self.depth += 1;
        }
        while self.depth > depth {
            self.doc.close_quote()?;
            self.depth -= 1;
        }
        Ok(())
    }

    fn line(&mut self, line: &str) -> Result<(), MailError> {
        let (depth, text) = quote(line);
        if depth != self.depth {
            self.end_paragraph()?;
            self.set_depth(depth)?;
        }
        let mut words = words(text).peekable();
        if words.peek().is_none() {
            return self.end_paragraph();
        }
        let mut separator = Inline::SoftBreak;
        for word in words {
            self.word(separator, word)?;
            separator = Inline::Space;
        }
        Ok(())
    }

    fn word(&mut self, separator: Inline, word: &str) -> Result<(), MailError> {
        if self.paragraph.len() + 2 > MAX_BUFFERED_INLINES {
            self.end_paragraph()?;
        }
        if !self.paragraph.is_empty() {
            self.paragraph.push(separator);
        }
        self.paragraph.push(Inline::Str(word.into()));
        Ok(())
    }
}

pub(crate) fn write_text(doc: &mut DocumentWriter<'_>, text: &str) -> Result<(), MailError> {
    let mut writer = TextWriter {
        doc,
        depth: 0,
        paragraph: Vec::new(),
    };
    for line in text.split('\n') {
        writer.line(line)?;
    }
    writer.end_paragraph()?;
    writer.set_depth(0)
}
