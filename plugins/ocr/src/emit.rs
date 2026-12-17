//! The Pandoc JSON document of the blocks of a page.
//!
//! Each block has the class `ocr` and two attributes: `confidence`, the mean
//! confidence of its characters with three decimals, and `bbox`, the
//! bounding box `x0 y0 x1 y1` in pixels of the deskewed page image. A
//! heading and a table hold the attributes themselves. A paragraph is a
//! `Para` in a `Div` that holds them, because a `Para` has no attributes.

use weavon_ast::{
    Attr, Block as AstBlock, Cell, ColSpec, Inline, Pandoc, Row, Table, TableBody, TableHead, Text,
};

use crate::image::Rect;
use crate::layout::{Block, BlockKind};

/// The class of each block that the OCR program writes.
pub const CLASS: &str = "ocr";

/// Returns the document of `blocks`. `origin` and `scale` map a rectangle
/// of the prepared page to the pixels of the input image.
pub fn document(blocks: &[Block], origin: (usize, usize), scale: usize) -> Pandoc {
    Pandoc {
        meta: Default::default(),
        blocks: blocks
            .iter()
            .map(|block| {
                let attr = attributes(block, origin, scale);
                match &block.kind {
                    BlockKind::Heading { level, text } => {
                        AstBlock::Header(Box::new((*level as i64, attr, inlines(text))))
                    }
                    BlockKind::Paragraph { text } => {
                        AstBlock::Div(Box::new((attr, vec![AstBlock::Para(inlines(text))])))
                    }
                    BlockKind::Table { rows } => AstBlock::Table(Box::new(table(attr, rows))),
                }
            })
            .collect(),
    }
}

fn attributes(block: &Block, (dx, dy): (usize, usize), scale: usize) -> Attr {
    let Rect { x0, y0, x1, y1 } = block.rect.offset(dx, dy);
    Attr {
        id: Text::default(),
        classes: vec![CLASS.into()],
        attributes: vec![
            (
                "confidence".into(),
                format!("{:.3}", block.confidence).into(),
            ),
            (
                "bbox".into(),
                format!(
                    "{} {} {} {}",
                    x0 * scale,
                    y0 * scale,
                    x1 * scale,
                    y1 * scale
                )
                .into(),
            ),
        ],
    }
}

fn inlines(text: &str) -> Vec<Inline> {
    let mut out = Vec::new();
    for word in text.split(' ').filter(|word| !word.is_empty()) {
        if !out.is_empty() {
            out.push(Inline::Space);
        }
        out.push(Inline::Str(word.into()));
    }
    out
}

fn table(attr: Attr, rows: &[Vec<String>]) -> Table {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let row = |cells: &Vec<String>| Row {
        attr: Attr::default(),
        cells: cells
            .iter()
            .map(|text| Cell {
                content: if text.is_empty() {
                    Vec::new()
                } else {
                    vec![AstBlock::Plain(inlines(text))]
                },
                ..Cell::default()
            })
            .collect(),
    };
    let mut rows = rows.iter();
    Table {
        attr,
        col_specs: vec![ColSpec::default(); columns],
        head: TableHead {
            attr: Attr::default(),
            rows: rows.next().map(row).into_iter().collect(),
        },
        bodies: vec![TableBody {
            body: rows.map(row).collect(),
            ..TableBody::default()
        }],
        ..Table::default()
    }
}

#[cfg(test)]
mod tests {
    use super::document;
    use crate::image::Rect;
    use crate::layout::{Block, BlockKind};

    #[test]
    fn the_blocks_write_valid_pandoc_json_with_confidence_and_bbox() {
        let rect = Rect {
            x0: 1,
            y0: 2,
            x1: 3,
            y1: 4,
        };
        let blocks = [
            Block {
                kind: BlockKind::Heading {
                    level: 2,
                    text: "Quarterly report".to_owned(),
                },
                confidence: 0.98765,
                rect,
            },
            Block {
                kind: BlockKind::Paragraph {
                    text: "日本語 text".to_owned(),
                },
                confidence: 0.5,
                rect,
            },
            Block {
                kind: BlockKind::Table {
                    rows: vec![
                        vec!["Region".to_owned(), "Total".to_owned()],
                        vec!["North".to_owned(), String::new()],
                    ],
                },
                confidence: 1.0,
                rect,
            },
        ];
        let json = weavon_ast::json::to_json(&document(&blocks, (10, 20), 2));
        let back = weavon_ast::json::from_json(&json).unwrap();
        assert_eq!(back.blocks.len(), 3);
        assert!(
            json.contains(r#"[["confidence","0.988"],["bbox","22 44 26 48"]]"#),
            "{json}"
        );
        assert!(json.contains(r#"{"t":"Str","c":"日本語"},{"t":"Space"},{"t":"Str","c":"text"}"#));
    }
}
