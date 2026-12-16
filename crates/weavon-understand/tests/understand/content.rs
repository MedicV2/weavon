use weavon_ast::{Attr, Block, Caption, Inline, Target};
use weavon_core::Error;
use weavon_pages::{GlyphRun, PageItem, Rect};
use weavon_understand::{BlockKind, UnderstandOptions, understand_page};

use crate::common::{
    MONO, SERIF, context, image, lines, page, para, text, text_box, understand, words,
};

#[test]
fn a_line_end_hyphen_goes_away_inside_a_word_and_stays_in_a_compound() {
    let mut page = page(1);
    lines(
        &mut page,
        72.0,
        100.0,
        &[
            "The infor-",
            "mation flow is well-",
            "known; the state-of-the-",
            "art method is well-known.",
        ],
    );
    lines(
        &mut page,
        72.0,
        160.0,
        &[
            "We co\u{ad}",
            "operate with Jean-",
            "Paul on pages 10-",
            "20 of the report.",
        ],
    );

    let understood = understand(&page, None);

    let blocks: Vec<&Block> = understood.blocks.iter().map(|block| &block.block).collect();
    assert_eq!(
        blocks,
        [
            &para("The information flow is well-known; the state-of-the-art method is well-known."),
            &para("We cooperate with Jean-Paul on pages 10-20 of the report."),
        ]
    );
}

#[test]
fn small_raised_and_lowered_runs_are_superscripts_and_subscripts() {
    let mut page = page(1);
    let push = |page: &mut weavon_pages::Page, size: f32, x: f32, baseline: f32, text: &str| {
        let width = text.chars().count() as f32 * 0.5 * size;
        let bbox = Rect::new(x, baseline - 0.8 * size, x + width, baseline + 0.2 * size).unwrap();
        page.items
            .push(PageItem::GlyphRun(GlyphRun::new(SERIF, size, text, bbox)));
        x + width
    };
    let x = push(&mut page, 10.0, 72.0, 200.0, "Water is H");
    let x = push(&mut page, 7.0, x, 202.0, "2");
    let x = push(&mut page, 10.0, x, 200.0, "O and energy is mc");
    push(&mut page, 7.0, x, 196.5, "2");

    let understood = understand(&page, None);

    let mut expected = words("Water is H");
    expected.push(Inline::Subscript(vec![Inline::Str("2".into())]));
    expected.extend(words("O and energy is mc"));
    expected.push(Inline::Superscript(vec![Inline::Str("2".into())]));
    assert_eq!(understood.blocks[0].block, Block::Para(expected));
}

#[test]
fn code_figures_and_captions_keep_their_layout_and_source_boxes() {
    let mut page = page(1);
    let intro = text(&mut page, SERIF, 10.0, 72.0, 380.0, "Run the program:");
    let code = [
        text(&mut page, MONO, 10.0, 72.0, 400.0, "fn main() {"),
        text(&mut page, MONO, 10.0, 96.0, 412.0, "println!(\"hi\");"),
        text(&mut page, MONO, 10.0, 72.0, 424.0, "}"),
        text(&mut page, MONO, 10.0, 72.0, 448.0, "// done"),
    ];
    let picture = Rect::new(150.0, 480.0, 450.0, 640.0).unwrap();
    image(&mut page, "img-1", picture);
    let caption = text(
        &mut page,
        SERIF,
        10.0,
        150.0,
        656.0,
        "Figure 1: A synthetic chart.",
    );

    let understood = understand(&page, None);

    let caption_inlines = words("Figure 1: A synthetic chart.");
    let figure = Block::figure(
        Attr::default(),
        Caption {
            short: None,
            long: vec![Block::Plain(caption_inlines.clone())],
        },
        vec![Block::Plain(vec![Inline::image(
            Attr::default(),
            caption_inlines,
            Target::new("img-1", ""),
        )])],
    );
    let blocks: Vec<&Block> = understood.blocks.iter().map(|block| &block.block).collect();
    assert_eq!(
        blocks,
        [
            &para("Run the program:"),
            &Block::code_block(
                Attr::default(),
                "fn main() {\n    println!(\"hi\");\n}\n\n// done".into()
            ),
            &figure,
        ]
    );
    let union = |boxes: &[Rect]| {
        boxes
            .iter()
            .copied()
            .reduce(|a, b| a.union(b).unwrap())
            .unwrap()
    };
    let sources: Vec<(BlockKind, Rect)> = understood
        .blocks
        .iter()
        .map(|block| (block.source.kind, block.source.bbox))
        .collect();
    assert_eq!(
        sources,
        [
            (BlockKind::Paragraph, intro),
            (BlockKind::CodeBlock, union(&code)),
            (BlockKind::Figure, union(&[picture, caption])),
        ]
    );
}

#[test]
fn a_monospace_word_inside_prose_is_inline_code() {
    let mut page = page(1);
    let x = text(&mut page, SERIF, 10.0, 72.0, 100.0, "Call").x1();
    let x = text(&mut page, MONO, 10.0, x + 3.0, 100.0, "main()").x1();
    text(&mut page, SERIF, 10.0, x + 3.0, 100.0, "to start.");

    let understood = understand(&page, None);

    let expected = vec![
        Inline::Str("Call".into()),
        Inline::Space,
        Inline::code(Attr::default(), "main()".into()),
        Inline::Space,
        Inline::Str("to".into()),
        Inline::Space,
        Inline::Str("start.".into()),
    ];
    assert_eq!(understood.blocks[0].block, Block::Para(expected));
    assert_eq!(
        understood.blocks[0].source.bbox,
        text_box(SERIF, 10.0, 72.0, 100.0, "Call")
            .union(text_box(SERIF, 10.0, x + 3.0, 100.0, "to start."))
            .unwrap()
    );
}

#[test]
fn a_line_too_wide_for_an_f32_box_is_an_error() {
    let mut page = page(1);
    for (x0, x1, word) in [(-3e38, 0.0, "left"), (0.0, 3e38, "right")] {
        let bbox = Rect::new(x0, 92.0, x1, 102.0).unwrap();
        page.items
            .push(PageItem::GlyphRun(GlyphRun::new(SERIF, 10.0, word, bbox)));
    }

    let result = understand_page(&page, None, &UnderstandOptions::default(), &context());

    assert!(matches!(result, Err(Error::Parse(_))), "{result:?}");
}

#[test]
fn a_line_break_between_han_characters_adds_no_space() {
    let mut page = page(1);
    lines(&mut page, 72.0, 100.0, &["計算", "機科學"]);
    lines(&mut page, 72.0, 160.0, &["ひらがな", "カタカナ"]);
    lines(&mut page, 72.0, 220.0, &["Hello", "world"]);
    lines(&mut page, 72.0, 280.0, &["한국어", "문장"]);

    let understood = understand(&page, None);

    let blocks: Vec<&Block> = understood.blocks.iter().map(|block| &block.block).collect();
    assert_eq!(
        blocks,
        [
            &para("計算機科學"),
            &para("ひらがなカタカナ"),
            &para("Hello world"),
            &para("한국어 문장"),
        ]
    );
}
