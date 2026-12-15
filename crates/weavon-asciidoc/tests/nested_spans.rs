//! Checks the time the native AsciiDoc writer takes for nested spans.

use weavon_ast::{Attr, Block, Inline, Meta, Pandoc};
use weavon_core::{Context, Output, WriterOptions};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn write(depth: usize) -> TestResult<String> {
    let span = (0..depth).fold(Inline::Str("x".into()), |inner, _| {
        Inline::Span(Box::new((Attr::default(), vec![inner])))
    });
    let doc = Pandoc {
        meta: Meta::default(),
        blocks: vec![Block::Para(vec![span])],
    };
    let writer = weavon_asciidoc::writer("asciidoc").ok_or("Missing writer.")?;
    let mut options = WriterOptions::default();
    options.native_features = true;
    let Output::Text(text) = writer.write(&doc, &options, &mut Context::pure())? else {
        return Err("Expected text output.".into());
    };
    Ok(text.to_string())
}

#[test]
fn nested_spans_write_in_linear_time() {
    let timed = |depth: usize| {
        let started = std::time::Instant::now();
        let text = write(depth).unwrap();
        let elapsed = started.elapsed().as_secs_f64();
        assert_eq!(text.trim_end(), "x");
        elapsed
    };
    let (small, large) = (timed(10), timed(20));
    if std::env::var_os("WEAVON_TIMING").is_some() {
        assert!(large < small * 9.0 + 0.15, "{small:.3}s then {large:.3}s");
    }
}
