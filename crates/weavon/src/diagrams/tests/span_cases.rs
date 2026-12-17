use super::*;

const UNDRAWABLE_DUPLICATES: &str =
    "```mermaid\nmindmap\n root\n```\n\n```mermaid\nmindmap\n root\n```\n";

/// Reads Markdown with the source map of its text, so a diagnostic span
/// resolves.
fn markdown(text: &str, context: &mut Context, track_spans: bool) -> Pandoc {
    context.set_track_source_spans(track_spans);
    let sources = weavon_core::Sources::from_text(text);
    *context.source_map_mut() = weavon_core::SourceMap::from_sources(&sources);
    let reader = crate::formats::text_reader("markdown").unwrap();
    let mut options = weavon_core::ReaderOptions::default();
    options.extensions = weavon_core::default_extensions("markdown");
    reader.read(&sources, &options, context).unwrap()
}

/// Returns the span of each diagnostic that has one.
fn warning_spans(context: &Context) -> Vec<ByteSpan> {
    context
        .diagnostics()
        .iter()
        .filter_map(|diagnostic| diagnostic.primary)
        .collect()
}

/// Reads `text` with the span table, changes its first block with `edit`,
/// and expands the diagrams.
fn edited_spans(text: &str, edit: impl FnOnce(&mut Block)) -> Vec<ByteSpan> {
    let mut context = Context::pure();
    let mut doc = markdown(text, &mut context, true);
    edit(&mut doc.blocks[0]);
    expand_diagrams(&mut doc, &DiagramOptions::default(), &mut context).unwrap();
    warning_spans(&context)
}

/// Returns a note with a code block.
fn note() -> Inline {
    Inline::Note(vec![Block::code_block(Attr::default(), "x".into())])
}

#[test]
fn a_warning_points_at_its_own_duplicate_code_block() {
    let mut context = Context::pure();
    let mut doc = markdown(UNDRAWABLE_DUPLICATES, &mut context, true);
    expand_diagrams(&mut doc, &DiagramOptions::default(), &mut context).unwrap();
    let spans = warning_spans(&context);
    assert_eq!(spans.len(), 2, "{:?}", context.diagnostics());
    let second = UNDRAWABLE_DUPLICATES.rfind("```mermaid").unwrap();
    assert!(spans[0].start < second as u32, "{spans:?}");
    assert_eq!(spans[1].start as usize, second, "{spans:?}");
    assert_eq!(spans[1].file, FileId(0));
}

#[test]
fn the_text_search_advances_past_each_duplicate() {
    let mut context = Context::pure();
    let mut doc = markdown(UNDRAWABLE_DUPLICATES, &mut context, false);
    expand_diagrams(&mut doc, &DiagramOptions::default(), &mut context).unwrap();
    let spans = warning_spans(&context);
    assert_eq!(spans.len(), 2, "{:?}", context.diagnostics());
    let second = UNDRAWABLE_DUPLICATES.rfind("mindmap").unwrap();
    assert!(spans[0].start < spans[1].start, "{spans:?}");
    assert_eq!(spans[1].start as usize, second, "{spans:?}");
}

#[test]
fn the_text_search_continues_after_a_match() {
    let source = "one\ntwo\none\n";
    let (first, after) = find_span_from(source, "one", 0).unwrap();
    assert_eq!((first.start, first.end), (0, 3));
    let (second, _) = find_span_from(source, "one", after).unwrap();
    assert_eq!(second.start, 8);
    assert_eq!(find_span_from(source, "three", 0), None);
}

#[test]
fn a_note_in_a_short_caption_keeps_the_next_warning_span() {
    let figure = "![A figure](a.png)\n\n```mermaid\nmindmap\n root\n```\n";
    let table = "| a |\n|---|\n| b |\n\n: A table\n\n```mermaid\nmindmap\n root\n```\n";
    for text in [figure, table] {
        let spans = edited_spans(text, |block| {
            let caption = match block {
                Block::Figure(figure) => &mut figure.1,
                Block::Table(table) => &mut table.caption,
                other => panic!("{other:?}"),
            };
            caption.short = Some(vec![note()]);
        });
        let fence = text.find("```mermaid").unwrap();
        assert_eq!(spans.len(), 1, "{text}");
        assert_eq!(spans[0].start as usize, fence, "{text}");
    }
}

#[test]
fn a_note_in_a_citation_keeps_the_next_warning_span() {
    let text = "See [@doe].\n\n```mermaid\nmindmap\n root\n```\n";
    let spans = edited_spans(text, |block| {
        let Block::Para(inlines) = block else {
            panic!("{block:?}");
        };
        let Some(Inline::Cite(cite)) = inlines.iter_mut().find(|i| matches!(i, Inline::Cite(_)))
        else {
            panic!("{inlines:?}");
        };
        cite.0[0].prefix = vec![note()];
        cite.0[0].suffix = vec![note()];
    });
    let fence = text.find("```mermaid").unwrap();
    assert_eq!(spans.len(), 1, "{spans:?}");
    assert_eq!(spans[0].start as usize, fence, "{spans:?}");
}

#[test]
fn a_moved_block_still_gets_its_warning_span() {
    let text = "```mermaid\nmindmap\n root\n```\n\n```pikchr\nbox \"x\"\n```\n";
    let mut context = Context::pure();
    let mut doc = markdown(text, &mut context, false);
    doc.blocks.swap(0, 1);
    expand_diagrams(&mut doc, &DiagramOptions::default(), &mut context).unwrap();
    let starts: Vec<usize> = warning_spans(&context)
        .iter()
        .map(|span| span.start as usize)
        .collect();
    let expected = [text.find("box").unwrap(), text.find("mindmap").unwrap()];
    assert_eq!(starts, expected, "{:?}", context.diagnostics());
}
