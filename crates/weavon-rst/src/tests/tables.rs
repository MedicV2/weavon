//! The Pandoc oracle gave each expected text.

use weavon_ast::{Block, Cell, ColSpec, ColWidth, Inline, Row, Table, TableBody, TableHead};
use weavon_core::{WrapOption, WriterOptions};

use super::write;

fn cell(words: &[&str]) -> Cell {
    let mut inlines = Vec::new();
    for word in words {
        if !inlines.is_empty() {
            inlines.push(Inline::Space);
        }
        inlines.push(Inline::Str((*word).into()));
    }
    Cell {
        content: vec![Block::Plain(inlines)],
        ..Default::default()
    }
}

fn row(cells: Vec<Cell>) -> Row {
    Row {
        cells,
        ..Default::default()
    }
}

fn table() -> Vec<Block> {
    let column = ColSpec {
        width: ColWidth::ColWidth(0.25),
        ..Default::default()
    };
    vec![Block::Table(Box::new(Table {
        col_specs: vec![column, column],
        head: TableHead {
            rows: vec![row(vec![cell(&["a"]), cell(&["b"])])],
            ..Default::default()
        },
        bodies: vec![TableBody {
            body: vec![row(vec![
                cell(&["one", "two", "three", "four", "five"]),
                cell(&["x"]),
            ])],
            ..Default::default()
        }],
        ..Default::default()
    }))]
}

#[test]
fn a_column_without_wrapping_is_as_wide_as_its_widest_line() {
    let cases = [
        (
            WrapOption::WrapAuto,
            "+-----------------+-----------------+\n\
             | a               | b               |\n\
             +=================+=================+\n\
             | one two three   | x               |\n\
             | four five       |                 |\n\
             +-----------------+-----------------+\n",
        ),
        (
            WrapOption::WrapNone,
            "+-------------------------+-----------------+\n\
             | a                       | b               |\n\
             +=========================+=================+\n\
             | one two three four five | x               |\n\
             +-------------------------+-----------------+\n",
        ),
        (
            WrapOption::WrapPreserve,
            "+-----------------+-----------------+\n\
             | a               | b               |\n\
             +=================+=================+\n\
             | one two three   | x               |\n\
             | four five       |                 |\n\
             +-----------------+-----------------+\n",
        ),
    ];
    for (wrap_text, expected) in cases {
        let mut options = WriterOptions::default();
        options.wrap_text = wrap_text;
        assert_eq!(write(table(), &options), expected, "{wrap_text:?}");
    }
}
