use weavon_ast::{Block, Inline};
use weavon_core::{Context, PureHost};
use weavon_pages::{
    Color, DocumentSummary, DocumentSummaryBuilder, GlyphRun, Page, PageBoxes, PageImage, PageItem,
    PageNumber, PathOp, Point, Rect, Stroke, Transform2D, VectorPath,
};
use weavon_understand::{PageUnderstanding, UnderstandOptions, understand_page};

pub(crate) const SERIF: &str = "Times-Roman";
pub(crate) const SERIF_BOLD: &str = "Times-Bold";
pub(crate) const MONO: &str = "DejaVuSansMono";

pub(crate) fn page(number: u32) -> Page {
    let media = Rect::new(0.0, 0.0, 612.0, 792.0).unwrap();
    Page::new(PageNumber::new(number).unwrap(), PageBoxes::new(media))
}

pub(crate) fn context() -> Context {
    Context::new(Box::new(PureHost::default()))
}

pub(crate) fn text_box(font: &str, size: f32, x: f32, baseline: f32, text: &str) -> Rect {
    let advance = if font == MONO { 0.6 } else { 0.5 };
    let width = text.chars().count() as f32 * advance * size;
    Rect::new(x, baseline - 0.8 * size, x + width, baseline + 0.2 * size).unwrap()
}

pub(crate) fn text(
    page: &mut Page,
    font: &str,
    size: f32,
    x: f32,
    baseline: f32,
    text: &str,
) -> Rect {
    let bbox = text_box(font, size, x, baseline, text);
    page.items
        .push(PageItem::GlyphRun(GlyphRun::new(font, size, text, bbox)));
    bbox
}

pub(crate) fn lines(page: &mut Page, x: f32, baseline: f32, lines: &[&str]) -> Rect {
    lines
        .iter()
        .enumerate()
        .map(|(index, line)| text(page, SERIF, 10.0, x, baseline + 12.0 * index as f32, line))
        .reduce(|a, b| a.union(b).unwrap())
        .unwrap()
}

pub(crate) fn rule(page: &mut Page, x0: f32, y0: f32, x1: f32, y1: f32) {
    let ops = vec![
        PathOp::MoveTo {
            to: Point::new(x0, y0).unwrap(),
        },
        PathOp::LineTo {
            to: Point::new(x1, y1).unwrap(),
        },
    ];
    let mut path = VectorPath::new(ops, Rect::new(x0, y0, x1, y1).unwrap());
    path.stroke = Some(Stroke::new(Color::BLACK, 0.5));
    page.items.push(PageItem::Path(path));
}

pub(crate) fn image(page: &mut Page, key: &str, bbox: Rect) {
    page.items.push(PageItem::Image(PageImage::new(
        key,
        300,
        200,
        bbox,
        Transform2D::IDENTITY,
    )));
}

pub(crate) fn summary_of(pages: impl IntoIterator<Item = Page>) -> DocumentSummary {
    let mut builder = DocumentSummaryBuilder::default();
    for page in pages {
        builder.observe(&page);
    }
    builder.finish()
}

pub(crate) fn understand(page: &Page, summary: Option<&DocumentSummary>) -> PageUnderstanding {
    understand_page(page, summary, &UnderstandOptions::default(), &context()).unwrap()
}

pub(crate) fn inline_text(inlines: &[Inline]) -> String {
    let mut out = String::new();
    for inline in inlines {
        match inline {
            Inline::Str(text) => out.push_str(text),
            Inline::Space | Inline::SoftBreak => out.push(' '),
            Inline::Code(code) => out.push_str(&code.1),
            Inline::Emph(children)
            | Inline::Strong(children)
            | Inline::Superscript(children)
            | Inline::Subscript(children) => out.push_str(&inline_text(children)),
            other => panic!("no text for {other:?}"),
        }
    }
    out
}

pub(crate) fn block_text(block: &Block) -> String {
    match block {
        Block::Para(inlines) | Block::Plain(inlines) => inline_text(inlines),
        Block::Header(header) => inline_text(&header.2),
        Block::CodeBlock(code) => code.1.to_string(),
        Block::Div(div) => div.1.iter().map(block_text).collect::<Vec<_>>().join("\n"),
        Block::BulletList(items) => items
            .iter()
            .flatten()
            .map(block_text)
            .collect::<Vec<_>>()
            .join("\n"),
        Block::OrderedList(list) => list
            .1
            .iter()
            .flatten()
            .map(block_text)
            .collect::<Vec<_>>()
            .join("\n"),
        other => panic!("no text for {other:?}"),
    }
}

pub(crate) fn texts(understood: &PageUnderstanding) -> Vec<String> {
    understood
        .blocks
        .iter()
        .map(|positioned| block_text(&positioned.block))
        .collect()
}

pub(crate) fn words(text: &str) -> Vec<Inline> {
    let mut inlines = Vec::new();
    for (index, word) in text.split(' ').enumerate() {
        if index > 0 {
            inlines.push(Inline::Space);
        }
        inlines.push(Inline::Str(word.into()));
    }
    inlines
}

pub(crate) fn para(text: &str) -> Block {
    Block::Para(words(text))
}

pub(crate) fn plain(text: &str) -> Block {
    Block::Plain(words(text))
}
