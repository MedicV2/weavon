//! Checks that the Texinfo writer stops nested tables at the output size
//! limit.

use weavon_ast::Block;
use weavon_core::{Context, WriterOptions};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const DOCUMENT_AND_PARAGRAPH_LEVELS: usize = 2;

fn nested_tables(depth: usize) -> TestResult<weavon_ast::Pandoc> {
    let json = r#"{"pandoc-api-version":[1,23,1,2],"meta":{},"blocks":[{"t":"Table","c":[["",[],[]],[null,[]],[[{"t":"AlignDefault"},{"t":"ColWidthDefault"}]],[["",[],[]],[]],[[["",[],[]],0,[],[[["",[],[]],[[["",[],[]],{"t":"AlignDefault"},1,1,[{"t":"Para","c":[{"t":"Str","c":"x"}]}]]]]]]],[["",[],[]],[]]]}]}"#;
    let mut doc = weavon_ast::json::from_json(json)?;
    for _ in 1..depth {
        let mut table = doc.blocks.clone();
        let Some(Block::Table(outer)) = table.first_mut() else {
            return Err("The table is missing.".into());
        };
        let cell = outer
            .bodies
            .first_mut()
            .and_then(|body| body.body.first_mut())
            .and_then(|row| row.cells.first_mut())
            .ok_or("The cell is missing.")?;
        cell.content = std::mem::take(&mut doc.blocks);
        doc.blocks = table;
    }
    Ok(doc)
}

fn write(doc: &weavon_ast::Pandoc, max_output_size: u64) -> TestResult<String> {
    let writer = weavon_tail_writers::writer("texinfo").ok_or("Missing writer.")?;
    let mut context = Context::pure();
    context.limits.max_output_size = max_output_size;
    let output = writer.write(doc, &WriterOptions::default(), &mut context)?;
    Ok(String::from_utf8(output.into_bytes())?)
}

#[test]
fn nested_tables_stop_with_the_output_size_error() -> TestResult {
    let depth = Context::pure().limits.max_nesting_depth - DOCUMENT_AND_PARAGRAPH_LEVELS;
    for depth in [16, depth] {
        let doc = nested_tables(depth)?;
        let Err(error) = write(&doc, 64 << 10) else {
            return Err(format!("{depth} nested tables passed the output size limit.").into());
        };
        assert_eq!(error.to_string(), "The output exceeds the size limit.");
    }
    Ok(())
}

#[test]
fn nested_tables_below_the_output_size_limit_keep_their_text() -> TestResult {
    let doc = nested_tables(6)?;
    let output = write(&doc, 64 << 10)?;
    assert_eq!(output, write(&doc, u64::MAX)?);
    assert!(output.len() > 1000, "{output}");
    Ok(())
}
