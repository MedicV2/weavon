//! Pandoc JSON output, written one block at a time, and the inlines of
//! plain text.

use std::io::Write;

use weavon_ast::json::ToJson;
use weavon_ast::{
    API_VERSION, Attr, Block, Caption, Cell, ColSpec, Inline, Meta, MetaValue, Row, Table,
    TableBody, TableHead,
};
use weavon_plugin_sdk::Failure;

/// A receiver of blocks, such as a list in memory or the output document.
pub trait Sink {
    /// Takes the next block.
    ///
    /// # Errors
    ///
    /// [`Failure::Output`] when the host refuses a write.
    fn push(&mut self, block: Block) -> Result<(), Failure>;
}

impl Sink for Vec<Block> {
    fn push(&mut self, block: Block) -> Result<(), Failure> {
        Vec::push(self, block);
        Ok(())
    }
}

fn encode<T: ToJson + ?Sized>(value: &T, json: &mut Vec<u8>) {
    value.encode(json);
}

/// Writes a Pandoc JSON document and gives the host each block when it
/// ends, so the memory of the plugin holds one block at a time.
pub struct DocumentWriter<'a> {
    out: &'a mut dyn Write,
    json: Vec<u8>,
    needs_comma: bool,
}

impl<'a> DocumentWriter<'a> {
    /// Writes the start of the document with its metadata.
    ///
    /// # Errors
    ///
    /// [`Failure::Output`] when the host refuses the write.
    pub fn start(out: &'a mut dyn Write, meta: &Meta) -> Result<Self, Failure> {
        let [major, minor, patch, build] = API_VERSION;
        let mut json =
            format!("{{\"pandoc-api-version\":[{major},{minor},{patch},{build}],\"meta\":")
                .into_bytes();
        encode(meta, &mut json);
        json.extend_from_slice(b",\"blocks\":[");
        let mut doc = DocumentWriter {
            out,
            json,
            needs_comma: false,
        };
        doc.write()?;
        Ok(doc)
    }

    fn write(&mut self) -> Result<(), Failure> {
        let result = self.out.write_all(&self.json);
        self.json.clear();
        result.map_err(|_| Failure::Output)
    }

    /// Writes the next block.
    ///
    /// # Errors
    ///
    /// [`Failure::Output`] when the host refuses the write.
    pub fn block(&mut self, block: &Block) -> Result<(), Failure> {
        if self.needs_comma {
            self.json.push(b',');
        }
        self.needs_comma = true;
        encode(block, &mut self.json);
        self.write()
    }

    /// Writes the end of the document.
    ///
    /// # Errors
    ///
    /// [`Failure::Output`] when the host refuses the write.
    pub fn finish(mut self) -> Result<(), Failure> {
        self.json.extend_from_slice(b"]}");
        self.write()
    }
}

impl Sink for DocumentWriter<'_> {
    fn push(&mut self, block: Block) -> Result<(), Failure> {
        self.block(&block)
    }
}

fn is_space_byte(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0C)
}

/// Appends the words of `text` to `inlines`, with one `Space` for each run
/// of white space between words.
pub fn push_words(inlines: &mut Vec<Inline>, text: &str) {
    let mut rest = text;
    while !rest.is_empty() {
        let word_end = rest.bytes().position(is_space_byte).unwrap_or(rest.len());
        let (word, tail) = rest.split_at(word_end);
        if !word.is_empty() {
            match inlines.last_mut() {
                Some(Inline::Str(last)) => last.push_str(word),
                _ => inlines.push(Inline::Str(word.into())),
            }
        }
        let space_end = tail
            .bytes()
            .position(|byte| !is_space_byte(byte))
            .unwrap_or(tail.len());
        if space_end > 0 && !matches!(inlines.last(), None | Some(Inline::Space)) {
            inlines.push(Inline::Space);
        }
        rest = tail.get(space_end..).unwrap_or_default();
    }
}

/// The words of `text`, with no space at the end.
pub fn words(text: &str) -> Vec<Inline> {
    let mut inlines = Vec::new();
    push_words(&mut inlines, text);
    trim_end(&mut inlines);
    inlines
}

/// Removes the spaces and breaks at the end of `inlines`.
pub fn trim_end(inlines: &mut Vec<Inline>) {
    while matches!(
        inlines.last(),
        Some(Inline::Space | Inline::SoftBreak | Inline::LineBreak)
    ) {
        inlines.pop();
    }
}

/// The words of `text` as a metadata value, or `None` when `text` has no
/// word.
pub fn meta_text(text: &str) -> Option<MetaValue> {
    let inlines = words(text);
    (!inlines.is_empty()).then_some(MetaValue::MetaInlines(inlines))
}

/// A table with the header row `head`, or no header row when `head` is
/// empty. Short rows get empty cells, so each row has the same number of
/// cells.
pub fn table(head: Vec<Vec<Block>>, rows: Vec<Vec<Vec<Block>>>) -> Block {
    let columns = rows.iter().map(Vec::len).chain([head.len()]).max();
    let columns = columns.unwrap_or_default();
    let row = |cells: Vec<Vec<Block>>| {
        let mut cells: Vec<Cell> = cells
            .into_iter()
            .map(|content| Cell {
                content,
                ..Cell::default()
            })
            .collect();
        cells.resize_with(columns, Cell::default);
        Row {
            attr: Attr::default(),
            cells,
        }
    };
    let head_rows = if head.is_empty() {
        Vec::new()
    } else {
        vec![row(head)]
    };
    Block::Table(Box::new(Table {
        attr: Attr::default(),
        caption: Caption::default(),
        col_specs: vec![ColSpec::default(); columns],
        head: TableHead {
            attr: Attr::default(),
            rows: head_rows,
        },
        bodies: vec![TableBody {
            attr: Attr::default(),
            row_head_columns: 0,
            head: Vec::new(),
            body: rows.into_iter().map(row).collect(),
        }],
        ..Table::default()
    }))
}

/// One plain cell with the words of `text`.
pub fn text_cell(text: &str) -> Vec<Block> {
    let inlines = words(text);
    if inlines.is_empty() {
        Vec::new()
    } else {
        vec![Block::Plain(inlines)]
    }
}

#[cfg(test)]
mod tests {
    use weavon_ast::Inline;

    use super::{push_words, words};

    #[test]
    fn white_space_becomes_one_space_between_words() {
        assert_eq!(
            words("  one \n\t two  "),
            [
                Inline::Str("one".into()),
                Inline::Space,
                Inline::Str("two".into())
            ]
        );
        let mut inlines = vec![Inline::Str("a".into())];
        push_words(&mut inlines, "b c");
        assert_eq!(inlines[0], Inline::Str("ab".into()));
    }
}
