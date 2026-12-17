//! The expected compat values are the output of
//! <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.

use weavon_ast::{Block, Format, Inline, Meta, Pandoc};
use weavon_core::{CompatMode, Context, Output, WriterOptions};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const END: &str = "\u{1b}[0m\u{1b}]8;;\u{1b}\\\n";

fn write(blocks: Vec<Block>, mode: CompatMode) -> TestResult<String> {
    let doc = Pandoc {
        meta: Meta::default(),
        blocks,
    };
    let writer = weavon_tail_writers::writer("ansi").ok_or("Missing writer.")?;
    let mut context = Context::pure().with_compat(mode);
    let Output::Text(text) = writer.write(&doc, &WriterOptions::default(), &mut context)? else {
        return Err("Expected text output.".into());
    };
    Ok(format!("{text}\n"))
}

fn str(text: &str) -> Inline {
    Inline::Str(text.into())
}

fn raw_block(text: &str) -> Block {
    Block::RawBlock(Box::new((Format("ansi".into()), text.into())))
}

fn raw_inline(text: &str) -> Inline {
    Inline::RawInline(Box::new((Format("ansi".into()), text.into())))
}

#[test]
fn compat_mode_leaves_out_raw_ansi_like_pandoc() -> TestResult {
    let compat = CompatMode::Pandoc3_14;
    assert_eq!(
        write(vec![Block::Para(vec![str("a")]), raw_block("x")], compat)?,
        format!("a{END}")
    );
    assert_eq!(
        write(vec![raw_block("x"), Block::Para(vec![str("a")])], compat)?,
        format!("a{END}")
    );
    assert_eq!(
        write(
            vec![Block::Para(vec![str("a"), raw_inline("X"), str("b")])],
            compat
        )?,
        format!("ab{END}")
    );
    Ok(())
}

#[test]
fn native_mode_writes_raw_ansi() -> TestResult {
    let native = CompatMode::Native;
    assert_eq!(
        write(vec![Block::Para(vec![str("a")]), raw_block("x")], native)?,
        format!("a\n\nx{END}")
    );
    assert_eq!(
        write(
            vec![Block::Para(vec![str("a"), raw_inline("X"), str("b")])],
            native
        )?,
        format!("aXb{END}")
    );
    Ok(())
}
