//! Page footnotes of the embedded engine in native mode (#197).

use super::*;
use weavon_core::templates::Val;

/// The bottom margin of the default page.
const MARGIN: f64 = 72.0;
/// The body text size and the note text size of the default settings.
const BODY: f64 = 11.0;
const NOTE: f64 = 9.35;

/// One text object of a page.
#[derive(Clone, Debug)]
struct Glyphs {
    text: String,
    x: f64,
    y: f64,
    size: f64,
}

/// The text objects and the horizontal 0.6 pt rules of one page.
#[derive(Debug)]
struct Page {
    texts: Vec<Glyphs>,
    rules: Vec<f64>,
    margin: f64,
}

impl Page {
    fn find(&self, text: &str) -> Option<&Glyphs> {
        self.texts.iter().find(|glyphs| glyphs.text == text)
    }

    fn has(&self, text: &str) -> bool {
        self.find(text).is_some()
    }

    /// The text above the rule, without the page number in the margin.
    fn body(&self) -> Vec<&Glyphs> {
        let rule = self.rules.first().copied().unwrap_or(self.margin);
        self.texts
            .iter()
            .filter(|glyphs| glyphs.y > rule && glyphs.y > self.margin)
            .collect()
    }

    /// The text under the rule and above the bottom margin.
    fn notes(&self) -> Vec<&Glyphs> {
        let Some(&rule) = self.rules.first() else {
            return Vec::new();
        };
        self.texts
            .iter()
            .filter(|glyphs| glyphs.y < rule && glyphs.y > self.margin - 1.0)
            .collect()
    }
}

fn native_with(doc: &Pandoc, options: &EmbeddedPdfOptions) -> (Vec<u8>, Context) {
    let mut context = Context::pure().with_compat(CompatMode::Native);
    let pdf = write_embedded_pdf(doc, options, &mut context).unwrap();
    (pdf, context)
}

fn native(doc: &Pandoc) -> Vec<u8> {
    native_with(doc, &EmbeddedPdfOptions::default()).0
}

fn strings(segment: &str) -> String {
    let mut out = String::new();
    let mut chars = segment.chars();
    let mut depth = 0usize;
    while let Some(c) = chars.next() {
        match c {
            '\\' if depth > 0 => {
                if let Some(next) = chars.next() {
                    out.push(next);
                }
            }
            '(' => {
                if depth > 0 {
                    out.push(c);
                }
                depth += 1;
            }
            ')' => {
                depth = depth.saturating_sub(1);
                if depth > 0 {
                    out.push(c);
                }
            }
            _ if depth > 0 => out.push(c),
            _ => {}
        }
    }
    out
}

fn numbers_before(segment: &str, operator: &str) -> Vec<f64> {
    let Some(end) = segment.find(operator) else {
        return Vec::new();
    };
    segment[..end]
        .split_whitespace()
        .rev()
        .map_while(|word| word.parse().ok())
        .collect::<Vec<f64>>()
        .into_iter()
        .rev()
        .collect()
}

/// Reads the text objects of each page with their position, including the
/// horizontal offset of a second column.
fn read_pages(pdf: &[u8], margin: f64) -> Vec<Page> {
    let mut out = Vec::new();
    for stream in content_streams(pdf) {
        let mut page = Page {
            texts: Vec::new(),
            rules: Vec::new(),
            margin,
        };
        let mut offsets = vec![0.0];
        let mut text_object = String::new();
        for line in stream.lines() {
            let dx = offsets.last().copied().unwrap_or(0.0);
            if line == "q" || line.starts_with("q ") {
                offsets.push(dx);
            }
            if line.ends_with(" cm") {
                let numbers = numbers_before(line, " cm");
                if let [_, _, _, _, x, _] = numbers.as_slice()
                    && let Some(last) = offsets.last_mut()
                {
                    *last += x;
                }
            }
            if line == "Q" || line.ends_with(" Q") {
                offsets.pop();
            }
            if line.contains(" 0.6 w ") && line.ends_with(" l S") {
                let numbers = numbers_before(line, " m ");
                if let Some(y) = numbers.last() {
                    page.rules.push(*y);
                }
            }
            if line.starts_with("BT") || !text_object.is_empty() {
                text_object.push_str(line);
                text_object.push(' ');
                if line.ends_with("ET") {
                    let position = numbers_before(&text_object, " Td");
                    let size = numbers_before(&text_object, " Tf");
                    if let ([.., x, y], Some(size)) = (position.as_slice(), size.last()) {
                        page.texts.push(Glyphs {
                            text: strings(&text_object),
                            x: x + dx,
                            y: *y,
                            size: *size,
                        });
                    }
                    text_object.clear();
                }
            }
        }
        out.push(page);
    }
    out
}

fn note(text: &str) -> Inline {
    Inline::Note(vec![para(text)])
}

fn lines(prefix: &str, count: usize) -> Vec<Inline> {
    let mut out = Vec::new();
    for number in 1..=count {
        if number > 1 {
            out.push(Inline::LineBreak);
        }
        out.push(Inline::Str(format!("{prefix}{number}").into()));
    }
    out
}

fn page_of(pages: &[Page], text: &str) -> Option<usize> {
    pages.iter().position(|page| page.has(text))
}

/// Asserts that no body text goes into the note area of any page and that
/// each page with notes has one rule above them.
fn assert_clear_note_areas(pages: &[Page]) {
    for (index, page) in pages.iter().enumerate() {
        assert!(page.rules.len() <= 1, "page {index}: {:?}", page.rules);
        let Some(&rule) = page.rules.first() else {
            continue;
        };
        for glyphs in &page.texts {
            if glyphs.y > rule {
                assert!(
                    glyphs.y - 0.25 * glyphs.size > rule,
                    "page {index}: body text {glyphs:?} touches the rule at {rule}"
                );
            } else if glyphs.y > page.margin - 1.0 {
                assert!(
                    (glyphs.size - NOTE).abs() < 0.01 || glyphs.size < NOTE,
                    "page {index}: body text {glyphs:?} under the rule at {rule}"
                );
            }
        }
        assert!(
            !page.notes().is_empty(),
            "page {index}: a rule without notes"
        );
    }
}

#[test]
fn a_note_sits_at_the_foot_of_the_page_of_its_call() {
    let document = doc(
        &[],
        vec![Block::Para(vec![
            Inline::Str("A".into()),
            note("note text"),
        ])],
    );
    let pdf = native(&document);
    check_structure(&pdf);
    check_parent_tree_matches_streams(&pdf);
    let pages = read_pages(&pdf, MARGIN);
    assert_eq!(pages.len(), 1);
    let page = &pages[0];
    assert!(!page.has("Notes"), "{page:?}");
    assert_eq!(page.rules.len(), 1, "{page:?}");
    let rule = page.rules[0];
    let call = page.find("1").unwrap();
    assert!((call.size - 0.7 * BODY).abs() < 0.01, "{call:?}");
    let body = page.find("A").unwrap();
    assert!(body.y - 0.25 * BODY > rule && call.y > rule);
    let label = page.find("1.").unwrap();
    let line = page.find("note text").unwrap();
    assert!((label.y - line.y).abs() < 0.01 && label.x < line.x);
    assert!((line.size - NOTE).abs() < 0.01, "{line:?}");
    assert!(line.y < rule);
    assert!(
        line.y > MARGIN && line.y - MARGIN < NOTE * 1.4,
        "the last note line ends at the bottom margin: {line:?}"
    );
    let footer: Vec<&str> = page
        .texts
        .iter()
        .filter(|glyphs| glyphs.y < MARGIN)
        .map(|glyphs| glyphs.text.as_str())
        .collect();
    assert_eq!(footer, ["1"]);
    let dest = text(&pdf)
        .split("/XYZ ")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().nth(1)?.parse::<f64>().ok())
        .unwrap();
    assert!(
        dest < rule && dest > line.y,
        "the call links to the note: {dest}"
    );
}

#[test]
fn a_document_without_notes_has_no_note_area() {
    let pdf = native(&doc(&[], vec![para("Only body text.")]));
    let pages = read_pages(&pdf, MARGIN);
    assert!(pages[0].rules.is_empty());
    assert!(!text(&pdf).contains("/IDTree"));
}

#[test]
fn labels_follow_the_calls_across_nine_and_ten() {
    let mut first = vec![Inline::Str("One".into()), note("note 1")];
    first.extend([Inline::Space, Inline::Str("two".into()), note("note 2")]);
    let mut second = Vec::new();
    for number in 3..=12 {
        second.push(Inline::Str(format!("w{number}").into()));
        if number == 5 {
            second.push(Inline::Note(vec![Block::Para(vec![
                Inline::Str("note".into()),
                Inline::Space,
                Inline::Str("5".into()),
                Inline::Note(vec![para("inner note")]),
            ])]));
        } else {
            second.push(note(&format!("note {number}")));
        }
        second.push(Inline::Space);
    }
    let document = doc(&[], vec![Block::Para(first), Block::Para(second)]);
    let pdf = native(&document);
    check_parent_tree_matches_streams(&pdf);
    let pages = read_pages(&pdf, MARGIN);
    assert_eq!(pages.len(), 1, "{pages:?}");
    let page = &pages[0];
    assert_clear_note_areas(&pages);
    let one = page.find("One").unwrap();
    assert!((page.find("2").unwrap().y - page.find("1").unwrap().y).abs() < 0.01);
    assert!(page.find("2").unwrap().y > one.y);
    let mut previous = f64::INFINITY;
    for number in 1..=13 {
        let label = page
            .find(&format!("{number}."))
            .unwrap_or_else(|| panic!("label {number}: {page:?}"));
        assert!(
            label.y < previous,
            "label {number} follows label {}",
            number - 1
        );
        previous = label.y;
        let expected = match number {
            5 => "note 5".to_owned(),
            13 => "inner note".to_owned(),
            _ => format!("note {number}"),
        };
        let text = page
            .texts
            .iter()
            .find(|glyphs| {
                glyphs.text.starts_with(&expected)
                    && glyphs.y < label.y + 0.01
                    && glyphs.y > label.y - 0.01
            })
            .unwrap_or_else(|| panic!("text of note {number}: {page:?}"));
        assert!(text.x > label.x);
        assert_eq!(
            page.texts
                .iter()
                .filter(|g| g.text == format!("{number}."))
                .count(),
            1
        );
    }
    let body = text(&pdf);
    assert_eq!(body.matches("/S /Note ").count(), 13, "{body}");
    assert_eq!(body.matches("/S /Lbl ").count(), 13);
}

fn small_page(height: f64) -> EmbeddedPdfOptions {
    EmbeddedPdfOptions {
        page_size: PageSize::Custom {
            width_pt: 240.0,
            height_pt: height,
        },
        margin_pt: 24.0,
        ..EmbeddedPdfOptions::default()
    }
}

/// Lines `L1` to `Lcount` and a call at the end of the last line.
fn call_after(count: usize) -> Pandoc {
    let mut inlines = lines("L", count);
    inlines.push(note("moved note"));
    doc(&[], vec![Block::Para(inlines)])
}

#[test]
fn a_call_moves_with_its_note_when_the_note_does_not_fit() {
    let count = 9;
    let stays = |height: f64| {
        let (pdf, _) = native_with(&call_after(count), &small_page(height));
        page_of(&read_pages(&pdf, 24.0), &format!("L{count}")) == Some(0)
    };
    let (mut low, mut high) = (150.0, 260.0);
    assert!(!stays(low) && stays(high));
    for _ in 0..16 {
        let middle = (low + high) / 2.0;
        if stays(middle) {
            high = middle;
        } else {
            low = middle;
        }
    }
    let (fit, _) = native_with(&call_after(count), &small_page(high));
    let fit_pages = read_pages(&fit, 24.0);
    assert_clear_note_areas(&fit_pages);
    assert_eq!(page_of(&fit_pages, "moved note"), Some(0));
    let text = fit_pages[0].find("moved note").unwrap();
    assert!(
        text.y > 24.0 && text.y - 24.0 < NOTE * 1.4,
        "exact fit: {text:?}"
    );

    let (short, _) = native_with(&call_after(count), &small_page(high - 1.0));
    let short_pages = read_pages(&short, 24.0);
    assert_clear_note_areas(&short_pages);
    assert_eq!(page_of(&short_pages, &format!("L{}", count - 1)), Some(0));
    assert_eq!(page_of(&short_pages, &format!("L{count}")), Some(1));
    assert_eq!(page_of(&short_pages, "moved note"), Some(1));
    assert!(short_pages[0].rules.is_empty(), "no rule on the old page");
    assert_eq!(
        short_pages
            .iter()
            .filter(|page| page.has("moved note"))
            .count(),
        1
    );
    let plain = doc(&[], vec![Block::Para(lines("L", count))]);
    let (plain, _) = native_with(&plain, &small_page(high - 1.0));
    assert_eq!(
        page_of(&read_pages(&plain, 24.0), &format!("L{count}")),
        Some(0),
        "the line moves only because of its note"
    );
}

#[test]
fn a_list_marker_moves_with_the_line_that_calls_a_note() {
    let mut item = words("item");
    item.push(note("list note"));
    let mut blocks: Vec<Block> = vec![Block::Para(lines("L", 9))];
    blocks.push(Block::OrderedList(Box::new((
        ListAttributes {
            start: 1,
            style: ListNumberStyle::Decimal,
            delim: ListNumberDelim::Period,
        },
        vec![vec![Block::Plain(item)]],
    ))));
    let mut moved = 0;
    for height in (180..=260).step_by(4) {
        let (pdf, _) = native_with(&doc(&[], blocks.clone()), &small_page(f64::from(height)));
        let pages = read_pages(&pdf, 24.0);
        assert_clear_note_areas(&pages);
        let page = page_of(&pages, "item").unwrap();
        if page_of(&pages, "L9") != Some(page) {
            moved += 1;
        }
        assert_eq!(page_of(&pages, "list note"), Some(page), "height {height}");
        let line = pages[page].find("item").unwrap();
        assert!(
            pages[page]
                .texts
                .iter()
                .any(|g| g.text == "1." && (g.y - line.y).abs() < 0.01),
            "height {height}: the marker is on the line of the item"
        );
        let labels = pages
            .iter()
            .flat_map(|p| &p.texts)
            .filter(|g| g.text == "1.");
        assert_eq!(
            labels.count(),
            2,
            "height {height}: one marker and one note label"
        );
    }
    assert!(
        moved > 0 && moved < 21,
        "{moved} of 21 heights move the item"
    );
}

#[test]
fn a_heading_moves_with_its_note_and_reserves_the_room_once() {
    let mut moved = 0;
    for height in (200..=264).step_by(4) {
        let heading = Block::header(
            2,
            Attr::new("h", vec![], vec![]),
            vec![Inline::Str("Title".into()), note("heading note")],
        );
        let blocks = vec![
            Block::Para(lines("L", 9)),
            heading,
            Block::Para(lines("B", 30)),
        ];
        let (pdf, _) = native_with(&doc(&[], blocks), &small_page(f64::from(height)));
        check_parent_tree_matches_streams(&pdf);
        let pages = read_pages(&pdf, 24.0);
        assert_clear_note_areas(&pages);
        let page = heading_page(&pages, "Title").unwrap();
        if page_of(&pages, "L9") != Some(page) {
            moved += 1;
        }
        assert_eq!(
            page_of(&pages, "heading note"),
            Some(page),
            "height {height}"
        );
        let line = pages[page].find("heading note").unwrap();
        assert!(
            line.y > 24.0 && line.y - 24.0 < NOTE * 1.4,
            "height {height}: the note ends at the bottom margin: {line:?}"
        );
        let labels = pages
            .iter()
            .flat_map(|p| &p.texts)
            .filter(|g| g.text == "1.");
        assert_eq!(labels.count(), 1, "height {height}");
    }
    assert!(
        moved > 0 && moved < 17,
        "{moved} of 17 heights move the heading"
    );
}

#[test]
fn a_long_note_continues_on_the_next_pages_in_order() {
    let long = lines("n", 120);
    let document = doc(
        &[],
        vec![
            Block::Para(vec![
                Inline::Str("Body".into()),
                Inline::Note(vec![Block::Para(long.clone())]),
            ]),
            Block::Para(vec![Inline::Str("After".into()), note("short note")]),
        ],
    );
    let pdf = native(&document);
    check_parent_tree_matches_streams(&pdf);
    let pages = read_pages(&pdf, MARGIN);
    assert_clear_note_areas(&pages);
    let mut seen = Vec::new();
    for page in &pages {
        for glyphs in page.notes() {
            if let Some(number) = glyphs
                .text
                .strip_prefix('n')
                .and_then(|n| n.parse::<usize>().ok())
            {
                seen.push(number);
            }
        }
    }
    assert_eq!(seen, (1..=120).collect::<Vec<_>>());
    assert_eq!(page_of(&pages, "n1"), Some(0));
    let last = page_of(&pages, "n120").unwrap();
    assert!(last >= 2, "the note needs more than two pages");
    for page in &pages[..=last] {
        assert_eq!(page.rules.len(), 1);
    }
    assert_eq!(pages.iter().filter(|page| page.has("1.")).count(), 1);
    let short = page_of(&pages, "short note").unwrap();
    assert!(short >= last, "the short note follows the long note");
    if short == last {
        assert!(pages[last].find("short note").unwrap().y < pages[last].find("n120").unwrap().y);
    }
    assert!(
        pages
            .last()
            .is_some_and(|page| !page.texts.iter().all(|g| g.y < MARGIN))
    );

    let only = doc(
        &[],
        vec![Block::Para(vec![
            Inline::Str("Body".into()),
            Inline::Note(vec![Block::Para(long)]),
        ])],
    );
    let only_pages = read_pages(&native(&only), MARGIN);
    assert_clear_note_areas(&only_pages);
    let last = only_pages.last().unwrap();
    assert!(last.has("n120"), "no blank page after the last note line");
    let all: Vec<&str> = only_pages
        .iter()
        .flat_map(|page| page.texts.iter().map(|g| g.text.as_str()))
        .filter(|text| text.starts_with('n'))
        .collect();
    assert_eq!(all.len(), 120);
}

#[test]
fn twice_the_note_lines_need_at_most_twice_the_pages() {
    let count_pages = |count: usize| {
        let document = doc(
            &[],
            vec![Block::Para(vec![
                Inline::Str("Body".into()),
                Inline::Note(vec![Block::Para(lines("n", count))]),
            ])],
        );
        page_count(&native(&document))
    };
    let one = count_pages(120);
    let two = count_pages(240);
    assert!(two <= 2 * one + 1 && two > one, "{one} {two}");
}

#[test]
fn an_empty_note_keeps_its_label() {
    let document = doc(
        &[],
        vec![Block::Para(vec![
            Inline::Str("Empty".into()),
            Inline::Note(vec![]),
        ])],
    );
    let pdf = native(&document);
    check_parent_tree_matches_streams(&pdf);
    let pages = read_pages(&pdf, MARGIN);
    assert!(pages[0].notes().iter().any(|g| g.text == "1."), "{pages:?}");
}

#[test]
fn the_note_area_clears_every_column_of_the_page() {
    let mut blocks: Vec<Block> = (1..=52).map(|n| para(&format!("Filler {n}"))).collect();
    blocks.push(Block::Para(vec![
        Inline::Str("Late".into()),
        note("column note"),
    ]));
    let options = EmbeddedPdfOptions {
        columns: 2,
        ..EmbeddedPdfOptions::default()
    };
    let (pdf, _) = native_with(&doc(&[], blocks), &options);
    check_parent_tree_matches_streams(&pdf);
    let pages = read_pages(&pdf, MARGIN);
    assert_clear_note_areas(&pages);
    let call = page_of(&pages, "Late").unwrap();
    assert_eq!(page_of(&pages, "column note"), Some(call));
    let page = &pages[call];
    let rule = page.rules[0];
    let label = page.find("1.").unwrap();
    assert!(
        label.x < 100.0,
        "the note area spans the full width: {label:?}"
    );
    let first_column = pages[0]
        .body()
        .iter()
        .map(|g| g.x)
        .fold(f64::INFINITY, f64::min);
    let second_column = pages[0].body().iter().map(|g| g.x).fold(0.0, f64::max);
    assert!(second_column > first_column + 100.0, "two columns");
    assert!(page.body().iter().all(|g| g.y - 0.25 * g.size > rule));
}

#[test]
fn a_column_div_note_clears_the_column_that_runs_ahead() {
    let columns = Block::Div(Box::new((
        Attr::new("", vec!["columns".into()], vec![]),
        vec![
            Block::Div(Box::new((
                Attr::new("", vec!["column".into()], vec![]),
                (1..=70).map(|n| para(&format!("Left {n}"))).collect(),
            ))),
            Block::Div(Box::new((
                Attr::new("", vec!["column".into()], vec![]),
                vec![Block::Para(vec![
                    Inline::Str("Right".into()),
                    note("right note"),
                ])],
            ))),
        ],
    )));
    let pdf = native(&doc(&[], vec![columns]));
    check_parent_tree_matches_streams(&pdf);
    let pages = read_pages(&pdf, MARGIN);
    assert_clear_note_areas(&pages);
    let call = page_of(&pages, "Right").unwrap();
    assert_eq!(page_of(&pages, "right note"), Some(call));
}

fn table_with_notes(rows: usize) -> Block {
    let cell = |inlines: Vec<Inline>| Cell {
        attr: Attr::default(),
        align: Alignment::AlignDefault,
        row_span: 1,
        col_span: 1,
        content: vec![Block::Plain(inlines)],
    };
    let row = |cells: Vec<Cell>| Row {
        attr: Attr::default(),
        cells,
    };
    let mut head = words("Head");
    head.push(note("head note"));
    let body = (1..=rows)
        .map(|n| {
            let mut first = vec![Inline::Str(format!("r{n}").into())];
            if n % 10 == 0 {
                first.push(note(&format!("row note {n}")));
            }
            row(vec![cell(first), cell(words("value"))])
        })
        .collect();
    Block::Table(Box::new(Table {
        attr: Attr::default(),
        caption: Caption {
            short: None,
            long: vec![Block::Plain(vec![
                Inline::Str("Caption".into()),
                note("caption note"),
            ])],
        },
        col_specs: vec![
            ColSpec {
                align: Alignment::AlignDefault,
                width: ColWidth::ColWidthDefault,
            };
            2
        ],
        head: TableHead {
            attr: Attr::default(),
            rows: vec![row(vec![cell(head), cell(words("Other"))])],
        },
        bodies: vec![TableBody {
            attr: Attr::default(),
            row_head_columns: 0,
            head: vec![],
            body,
        }],
        foot: TableFoot::default(),
    }))
}

#[test]
fn table_notes_appear_once_although_the_header_repeats() {
    let pdf = native(&doc(&[], vec![table_with_notes(90)]));
    check_parent_tree_matches_streams(&pdf);
    let pages = read_pages(&pdf, MARGIN);
    assert!(pages.len() >= 2, "the table spans pages");
    assert_clear_note_areas(&pages);
    assert!(
        pages.iter().filter(|page| page.has("Head")).count() >= 2,
        "the header repeats"
    );
    let mut expected = vec!["caption note".to_owned(), "head note".to_owned()];
    expected.extend((1..=9).map(|n| format!("row note {}", n * 10)));
    for text in &expected {
        let count = pages
            .iter()
            .flat_map(|page| page.notes())
            .filter(|g| &g.text == text)
            .count();
        assert_eq!(count, 1, "{text}");
    }
    for n in (10..=90).step_by(10) {
        let row = page_of(&pages, &format!("r{n}")).unwrap();
        assert_eq!(
            page_of(&pages, &format!("row note {n}")),
            Some(row),
            "row {n}"
        );
    }
    let body = text(&pdf);
    assert_eq!(body.matches("/S /Note ").count(), expected.len());
}

#[test]
fn contents_page_numbers_include_pages_that_notes_push() {
    let mut blocks = Vec::new();
    for section in 1..=12 {
        blocks.push(header(
            1,
            &format!("s{section}"),
            &format!("Section {section}"),
        ));
        let mut inlines = lines("x", 20);
        inlines.push(Inline::Note(vec![Block::Para(lines("y", 12))]));
        blocks.push(Block::Para(inlines));
    }
    let options = EmbeddedPdfOptions {
        table_of_contents: true,
        ..EmbeddedPdfOptions::default()
    };
    let (pdf, context) = native_with(&doc(&[], blocks.clone()), &options);
    assert!(!codes(&context).contains(&"W_PDF_TARGET_COUNTER_UNCONVERGED".to_owned()));
    let pages = read_pages(&pdf, MARGIN);
    assert_clear_note_areas(&pages);
    for section in 1..=12 {
        let title = format!("Section {section}");
        let entry = pages[0]
            .texts
            .iter()
            .find(|g| g.text == title && g.size <= BODY)
            .unwrap();
        let printed: usize = pages[0]
            .texts
            .iter()
            .find(|g| (g.y - entry.y).abs() < 0.01 && g.text.starts_with(" \u{2026}"))
            .and_then(|g| g.text.rsplit(' ').next()?.parse().ok())
            .unwrap();
        assert_eq!(Some(printed - 1), heading_page(&pages, &title), "{title}");
    }
    let (again, _) = native_with(&doc(&[], blocks.clone()), &options);
    assert_eq!(pdf, again, "the same input gives the same bytes");
    let endnotes = [("pdf-notes", MetaValue::MetaString("endnotes".into()))];
    let (end, _) = native_with(&doc(&endnotes, blocks), &options);
    assert!(
        heading_page(&pages, "Section 12") > heading_page(&read_pages(&end, MARGIN), "Section 12"),
        "the notes push the sections to later pages"
    );
}

fn heading_page(pages: &[Page], title: &str) -> Option<usize> {
    pages
        .iter()
        .position(|page| page.texts.iter().any(|g| g.text == title && g.size > BODY))
}

fn writer(
    meta: &[(&str, &str)],
    variables: &[(&str, &str)],
    compat: CompatMode,
) -> (Vec<u8>, Context) {
    let meta: Vec<(&str, MetaValue)> = meta
        .iter()
        .map(|(key, value)| (*key, MetaValue::MetaString((*value).into())))
        .collect();
    let document = doc(
        &meta,
        vec![Block::Para(vec![
            Inline::Str("Body".into()),
            note("option note"),
        ])],
    );
    let mut options = WriterOptions::default();
    for (key, value) in variables {
        options.variables.insert(*key, *value);
    }
    let mut context = Context::pure().with_compat(compat);
    let pdf = write_embedded_pdf_from_writer_options(&document, &options, &mut context).unwrap();
    (pdf, context)
}

fn is_end_section(pdf: &[u8]) -> bool {
    let pages = read_pages(pdf, MARGIN);
    pages.iter().any(|page| page.has("Notes"))
}

#[test]
fn pdf_notes_selects_end_notes_and_the_variable_wins() {
    let native = CompatMode::Native;
    assert!(!is_end_section(&writer(&[], &[], native).0));
    assert!(is_end_section(
        &writer(&[("pdf-notes", "endnotes")], &[], native).0
    ));
    assert!(is_end_section(
        &writer(&[], &[("pdf-notes", "endnotes")], native).0
    ));
    assert!(is_end_section(
        &writer(
            &[("pdf-notes", "footnotes")],
            &[("pdf-notes", "endnotes")],
            native
        )
        .0
    ));
    assert!(!is_end_section(
        &writer(
            &[("pdf-notes", "endnotes")],
            &[("pdf-notes", " Footnotes ")],
            native
        )
        .0
    ));
    let direct = doc(
        &[("pdf-notes", MetaValue::MetaString("endnotes".into()))],
        vec![Block::Para(vec![
            Inline::Str("Body".into()),
            note("direct note"),
        ])],
    );
    assert!(is_end_section(
        &native_with(&direct, &EmbeddedPdfOptions::default()).0
    ));
    let (pdf, context) = writer(&[], &[("pdf-notes", "endnotes")], native);
    assert!(context.diagnostics().is_empty(), "{:?}", codes(&context));
    check_parent_tree_matches_streams(&pdf);
}

/// Returns `true` when the PDF has an end section for the given metadata
/// and template variables.
fn ends_with_notes(meta: &[(&str, MetaValue)], variables: &[(&str, Val)]) -> bool {
    let document = doc(
        meta,
        vec![Block::Para(vec![
            Inline::Str("Body".into()),
            note("alias note"),
        ])],
    );
    let mut options = WriterOptions::default();
    for (key, value) in variables {
        options.variables.insert(*key, value.clone());
    }
    let mut context = Context::pure().with_compat(CompatMode::Native);
    let pdf = write_embedded_pdf_from_writer_options(&document, &options, &mut context).unwrap();
    assert!(context.diagnostics().is_empty(), "{:?}", codes(&context));
    is_end_section(&pdf)
}

#[test]
fn the_notes_and_endnotes_aliases_select_the_placement() {
    let text = |value: &str| MetaValue::MetaString(value.into());
    let var = |value: &str| Val::from(value);
    for value in ["endnotes", "endnote", "Endnote"] {
        assert!(
            ends_with_notes(&[], &[("notes", var(value))]),
            "-V notes={value}"
        );
        assert!(
            ends_with_notes(&[("notes", text(value))], &[]),
            "notes: {value}"
        );
    }
    for value in ["footnotes", "footnote"] {
        assert!(
            !ends_with_notes(&[], &[("notes", var(value))]),
            "-V notes={value}"
        );
    }
    assert!(
        ends_with_notes(&[], &[("endnotes", Val::Bool(true))]),
        "-V endnotes"
    );
    assert!(ends_with_notes(
        &[("endnotes", MetaValue::MetaBool(true))],
        &[]
    ));
    assert!(!ends_with_notes(
        &[("endnotes", MetaValue::MetaBool(false))],
        &[]
    ));
}

/// Metadata, template variables and whether the notes go to the end.
type NotesCase<'a> = (&'a [(&'a str, MetaValue)], &'a [(&'a str, Val)], bool);

#[test]
fn a_variable_beats_metadata_and_pdf_notes_beats_its_aliases() {
    let text = |value: &str| MetaValue::MetaString(value.into());
    let var = |value: &str| Val::from(value);
    let cases: [NotesCase; 6] = [
        (
            &[("pdf-notes", text("endnotes"))],
            &[("notes", var("footnotes"))],
            false,
        ),
        (
            &[("pdf-notes", text("footnotes"))],
            &[("endnotes", Val::Bool(true))],
            true,
        ),
        (
            &[
                ("pdf-notes", text("endnotes")),
                ("notes", text("footnotes")),
            ],
            &[],
            true,
        ),
        (
            &[
                ("pdf-notes", text("footnotes")),
                ("endnotes", MetaValue::MetaBool(true)),
            ],
            &[],
            false,
        ),
        (
            &[],
            &[("pdf-notes", var("footnotes")), ("notes", var("endnotes"))],
            false,
        ),
        (
            &[],
            &[
                ("pdf-notes", var("endnotes")),
                ("endnotes", Val::Bool(false)),
            ],
            true,
        ),
    ];
    for (meta, variables, end) in cases {
        let keys = |names: Vec<&str>| names.join(",");
        assert_eq!(
            ends_with_notes(meta, variables),
            end,
            "metadata {} and variables {}",
            keys(meta.iter().map(|(key, _)| *key).collect()),
            keys(variables.iter().map(|(key, _)| *key).collect())
        );
    }
}

#[test]
fn an_invalid_pdf_notes_value_warns_once_and_keeps_footnotes() {
    let (pdf, context) = writer(&[("pdf-notes", "sidenotes")], &[], CompatMode::Native);
    assert!(!is_end_section(&pdf));
    let warnings: Vec<_> = context
        .diagnostics()
        .iter()
        .filter(|d| d.code == "W_PDF_NOTES_INVALID")
        .collect();
    assert_eq!(warnings.len(), 1, "{:?}", codes(&context));
    assert!(warnings[0].message.contains("sidenotes"));
    let options = EmbeddedPdfOptions {
        table_of_contents: true,
        ..EmbeddedPdfOptions::default()
    };
    let document = doc(
        &[("pdf-notes", MetaValue::MetaString("bad".into()))],
        vec![
            header(1, "a", "A"),
            Block::Para(vec![Inline::Str("x".into()), note("n")]),
        ],
    );
    let (_, context) = native_with(&document, &options);
    assert_eq!(
        codes(&context)
            .iter()
            .filter(|code| *code == "W_PDF_NOTES_INVALID")
            .count(),
        1,
        "one warning across layout passes"
    );
}

#[test]
fn compatibility_mode_keeps_the_end_section() {
    let (pdf, context) = writer(&[("pdf-notes", "sidenotes")], &[], CompatMode::Pandoc3_14);
    assert!(is_end_section(&pdf));
    assert!(context.diagnostics().is_empty(), "{:?}", codes(&context));
}

#[test]
fn many_calls_on_a_tiny_page_place_each_note_once() {
    let mut inlines = Vec::new();
    for number in 1..=6 {
        inlines.push(Inline::Str(format!("c{number}").into()));
        inlines.push(Inline::Note(vec![Block::Para(lines(
            &format!("t{number}-"),
            4,
        ))]));
    }
    let options = EmbeddedPdfOptions {
        page_size: PageSize::Custom {
            width_pt: 160.0,
            height_pt: 130.0,
        },
        margin_pt: 20.0,
        ..EmbeddedPdfOptions::default()
    };
    let (pdf, _) = native_with(&doc(&[], vec![Block::Para(inlines)]), &options);
    check_parent_tree_matches_streams(&pdf);
    let pages = read_pages(&pdf, 20.0);
    assert!(pages.len() < 20, "{}", pages.len());
    for number in 1..=6 {
        for line in 1..=4 {
            let text = format!("t{number}-{line}");
            let count = pages
                .iter()
                .flat_map(|p| &p.texts)
                .filter(|g| g.text == text)
                .count();
            assert_eq!(count, 1, "{text}");
        }
    }
    for page in &pages {
        let Some(&rule) = page.rules.first() else {
            continue;
        };
        for glyphs in page.texts.iter().filter(|g| g.y > rule) {
            assert!(glyphs.y - 0.25 * glyphs.size > rule, "{glyphs:?}");
        }
    }
}

#[test]
fn a_page_limit_or_a_note_block_taller_than_the_page_is_an_error() {
    let long = doc(
        &[],
        vec![Block::Para(vec![
            Inline::Str("Body".into()),
            Inline::Note(vec![Block::Para(lines("n", 120))]),
        ])],
    );
    let options = EmbeddedPdfOptions {
        max_pages: 1,
        ..EmbeddedPdfOptions::default()
    };
    let mut context = Context::pure().with_compat(CompatMode::Native);
    let error = write_embedded_pdf(&long, &options, &mut context).unwrap_err();
    assert!(error.to_string().contains("more than 1 pages"), "{error}");

    let code: String = (1..=80).map(|n| format!("code line {n}\n")).collect();
    let tall = doc(
        &[],
        vec![Block::Para(vec![
            Inline::Str("Body".into()),
            Inline::Note(vec![Block::CodeBlock(Box::new((
                Attr::default(),
                code.into(),
            )))]),
        ])],
    );
    let mut context = Context::pure().with_compat(CompatMode::Native);
    let error =
        write_embedded_pdf(&tall, &EmbeddedPdfOptions::default(), &mut context).unwrap_err();
    assert!(
        error.to_string().contains("taller than the page"),
        "{error}"
    );
}

#[test]
fn notes_keep_pdf_a_and_pdf_ua_structure() {
    let mut inlines = words("Call");
    inlines.push(note("first note with a link"));
    inlines.push(Inline::Space);
    inlines.push(link("https://example.org", "site"));
    inlines.push(Inline::Note(vec![Block::Para(vec![
        Inline::Str("See".into()),
        Inline::Space,
        link("https://example.com", "this"),
    ])]));
    let document = doc(
        &[
            ("title", meta_text("Notes")),
            ("lang", MetaValue::MetaString("en".into())),
        ],
        vec![
            Block::header(
                1,
                Attr::new("h", vec![], vec![]),
                vec![Inline::Str("Heading".into()), note("heading note")],
            ),
            Block::Para(inlines),
            Block::BulletList(vec![vec![Block::Plain(vec![
                Inline::Str("item".into()),
                note("list note"),
            ])]]),
            table_with_notes(12),
        ],
    );
    let pdf = native(&document);
    check_structure(&pdf);
    check_pdfa2u_pdfua1(&pdf);
    let report = weavon_pdf::check_pdf_compliance(&pdf, weavon_pdf::ComplianceStandard::All);
    assert!(report.passed, "{}", report.format_human());
    let body = text(&pdf);
    let objects = parse_pdf_objects(&String::from_utf8_lossy(&inflate_streams(&pdf)));
    let mut notes = 0;
    for (id, (object, _)) in &objects {
        if !object.contains("/S /Note ") {
            continue;
        }
        notes += 1;
        assert!(object.contains("/ID (note-"), "{object}");
        let parent = object
            .split("/P ")
            .nth(1)
            .and_then(|rest| rest.split_whitespace().next()?.parse::<u32>().ok())
            .unwrap();
        let (parent_body, _) = &objects[&parent];
        for tag in ["/S /TR ", "/S /Link ", "/S /Table ", "/S /L ", "/S /LI "] {
            assert!(!parent_body.contains(tag), "note {id} under {parent_body}");
        }
        let first_kid = object
            .split("/K [")
            .nth(1)
            .and_then(|rest| rest.split_whitespace().next()?.parse::<u32>().ok())
            .unwrap();
        assert!(
            objects[&first_kid].0.contains("/S /Lbl "),
            "the label comes first in note {id}"
        );
    }
    assert_eq!(notes, 7, "{body}");
    assert!(body.contains("/IDTree"));
}

/// ISO 14289-1 clause 7.9 (LIM-465). Each `/Note` has an `/ID`, and the
/// `/IDTree` of ISO 32000-1 14.7.2 maps each ID to its note in byte order.
#[test]
fn pdf_ua_notes_have_unique_ids_in_a_sorted_id_tree() {
    let mut inlines = words("Calls");
    for n in 1..=11 {
        inlines.push(note(&format!("note {n}")));
    }
    let options = EmbeddedPdfOptions {
        standards: Some(vec![PdfStandard::Ua1]),
        ..EmbeddedPdfOptions::default()
    };
    let (pdf, _) = native_with(
        &doc(
            &[("lang", MetaValue::MetaString("en".into()))],
            vec![Block::Para(inlines)],
        ),
        &options,
    );
    check_structure(&pdf);
    let report = weavon_pdf::check_pdf_compliance(&pdf, weavon_pdf::ComplianceStandard::PdfUa1);
    assert!(report.passed, "{}", report.format_human());
    let objects = parse_pdf_objects(&String::from_utf8_lossy(&inflate_streams(&pdf)));
    let mut notes: Vec<(String, u32)> = objects
        .iter()
        .filter(|(_, (body, _))| body.contains("/S /Note "))
        .map(|(id, (body, _))| {
            let key = body
                .split("/ID (")
                .nth(1)
                .and_then(|rest| rest.split(')').next());
            (
                key.unwrap_or_else(|| panic!("note {id} has no /ID: {body}"))
                    .to_owned(),
                *id,
            )
        })
        .collect();
    assert_eq!(notes.len(), 11);
    notes.sort();
    notes.dedup_by(|a, b| a.0 == b.0);
    assert_eq!(notes.len(), 11, "each note has its own ID");
    let root = objects
        .values()
        .map(|(body, _)| body)
        .find(|body| body.contains("/Type /StructTreeRoot"))
        .unwrap();
    let names = root
        .split("/IDTree << /Names [")
        .nth(1)
        .and_then(|rest| rest.split(']').next())
        .unwrap_or_else(|| panic!("no /IDTree: {root}"));
    let entries: Vec<(String, u32)> = names
        .split(" 0 R")
        .filter_map(|entry| {
            let (key, id) = entry.trim().strip_prefix('(')?.split_once(") ")?;
            Some((key.to_owned(), id.parse().ok()?))
        })
        .collect();
    assert_eq!(entries, notes, "the tree lists each note ID in byte order");
}

#[test]
fn a_cell_note_in_a_split_row_stays_with_its_line() {
    let mut cell = lines("k", 60);
    cell.insert(2 * 45 - 1, Inline::Note(vec![para("deep cell note")]));
    let table = table_of(
        vec![vec![para("Head")]],
        vec![vec![vec![Block::Plain(cell)]]],
    );
    let pdf = native(&doc(&[], vec![table]));
    check_parent_tree_matches_streams(&pdf);
    let pages = read_pages(&pdf, MARGIN);
    assert_clear_note_areas(&pages);
    assert_eq!(page_of(&pages, "k1"), Some(0));
    assert_eq!(
        page_of(&pages, "k45"),
        Some(1),
        "the row continues on the next page"
    );
    assert_eq!(page_of(&pages, "deep cell note"), Some(1));
}

/// The call `First` of a note that continues on the next pages, then the
/// block `second` that calls the note `SHORTNOTE`.
fn after_a_continuing_note(second: Block) -> Vec<Block> {
    let tall = vec![para(&format!("{}END", "TALL ".repeat(300)))];
    vec![
        Block::Para(vec![Inline::Str("First".into()), Inline::Note(tall)]),
        second,
    ]
}

fn second_call() -> Vec<Inline> {
    vec![Inline::Str("Second".into()), note("SHORTNOTE")]
}

/// Lays out `blocks` on a 300 pt by 240 pt page with the CSS `extra`, checks
/// the note areas, PDF/A-2u, PDF/UA-1 and the same output on a second run,
/// and returns the pages of `Second` and of `SHORTNOTE`.
fn second_note_pages(blocks: Vec<Block>, extra: &str) -> (usize, usize) {
    let options = EmbeddedPdfOptions {
        css: Some(format!("@page {{size:300pt 240pt;margin:24pt;}} {extra}")),
        ..EmbeddedPdfOptions::default()
    };
    let document = doc(&[("lang", MetaValue::MetaString("en".into()))], blocks);
    let (pdf, context) = native_with(&document, &options);
    let (again, _) = native_with(&document, &options);
    assert!(pdf == again, "the output is the same on each run");
    assert!(
        context
            .diagnostics()
            .iter()
            .all(|d| d.code != "W_PDF_FOOTNOTE_MOVED"),
        "{:?}",
        context.diagnostics()
    );
    check_parent_tree_matches_streams(&pdf);
    let report = weavon_pdf::check_pdf_compliance(&pdf, weavon_pdf::ComplianceStandard::All);
    assert!(report.passed, "{}", report.format_human());
    let pages = read_pages(&pdf, 24.0);
    assert_clear_note_areas(&pages);
    let end = pages
        .iter()
        .position(|page| page.notes().iter().any(|g| g.text.ends_with("END")));
    assert!(end >= Some(2), "the first note continues: {end:?}");
    (
        page_of(&pages, "Second").unwrap(),
        page_of(&pages, "SHORTNOTE").unwrap(),
    )
}

#[test]
fn a_call_after_a_continuing_note_moves_to_the_page_of_its_note_in_columns() {
    let body = || after_a_continuing_note(Block::Para(second_call()));
    for extra in ["body {columns:1;}", "body {columns:2;}"] {
        let (call, note) = second_note_pages(body(), extra);
        assert_eq!(call, note, "{extra}");
    }

    let column = |blocks: Vec<Block>| {
        Block::Div(Box::new((
            Attr::new("", vec!["column".into()], vec![]),
            blocks,
        )))
    };
    let [first, second] = after_a_continuing_note(Block::Para(second_call()))
        .try_into()
        .unwrap();
    let div = Block::Div(Box::new((
        Attr::new("", vec!["columns".into()], vec![]),
        vec![column(vec![first]), column(vec![second])],
    )));
    let (call, note) = second_note_pages(vec![div], "");
    assert_eq!(call, note, ".columns div");

    let heading = Block::header(1, Attr::default(), second_call());
    let (call, note) = second_note_pages(after_a_continuing_note(heading), "body {columns:2;}");
    assert_eq!(call, note, "heading");

    let table = table_of(
        vec![vec![para("Head")]],
        vec![vec![vec![Block::Plain(second_call())]]],
    );
    let (call, note) = second_note_pages(after_a_continuing_note(table), "body {columns:2;}");
    assert_eq!(call, note, "table cell");
}
