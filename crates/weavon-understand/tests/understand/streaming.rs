use std::cell::{Cell, RefCell};
use std::io;
use std::rc::Rc;
use std::time::Instant;

use weavon_ast::json::parse_json_tape;
use weavon_core::{CancelToken, Error};
use weavon_pages::{DocumentSummary, DocumentSummaryBuilder, Page};
use weavon_understand::{
    AnalysisMode, BlockKind, NdjsonWriter, UnderstandOptions, understand_page, understand_pages,
};

use crate::common::{SERIF, block_text, context, lines, page, summary_of, text, texts, understand};

fn report_page(number: u32) -> Page {
    let mut page = page(number);
    text(&mut page, SERIF, 9.0, 72.0, 40.0, "Streaming Report");
    text(&mut page, SERIF, 9.0, 520.0, 40.0, &number.to_string());
    text(
        &mut page,
        SERIF,
        14.0,
        72.0,
        130.0,
        &format!("Section {number}"),
    );
    lines(
        &mut page,
        72.0,
        150.0,
        &[
            "Each page of the report has the same shape,",
            "so the analysis of one page must not depend",
            "on the pages that it read before this one.",
        ],
    );
    text(&mut page, SERIF, 9.0, 290.0, 760.0, &format!("{number}"));
    page
}

#[test]
fn a_cancelled_context_stops_the_analysis_of_a_page() {
    let token = CancelToken::new();
    token.cancel();
    let mut context = context();
    context.set_cancel_token(Some(token));

    let result = understand_page(
        &report_page(1),
        None,
        &UnderstandOptions::default(),
        &context,
    );

    assert_eq!(result, Err(Error::Cancelled));
}

#[test]
fn understand_pages_reads_no_page_after_the_cancel() {
    let pages: Vec<Page> = (1..=10).map(report_page).collect();
    let token = CancelToken::new();
    let mut context = context();
    context.set_cancel_token(Some(token.clone()));
    let pulled = Cell::new(0);
    let stream = pages.iter().inspect(|page| {
        pulled.set(pulled.get() + 1);
        if page.number.get() == 3 {
            token.cancel();
        }
    });

    let result = understand_pages(stream, None, &UnderstandOptions::default(), &context);

    assert_eq!(result.err(), Some(Error::Cancelled));
    assert_eq!(pulled.get(), 3);
}

#[test]
fn a_passed_deadline_stops_the_analysis_with_a_timeout() {
    let mut context = context();
    context.set_deadline(Some(Instant::now()));

    let result = understand_page(
        &report_page(1),
        None,
        &UnderstandOptions::default(),
        &context,
    );

    assert_eq!(result, Err(Error::Timeout));
}

#[test]
fn two_hundred_pages_stream_one_at_a_time_with_no_state_between_pages() {
    let mut builder = DocumentSummaryBuilder::default();
    for number in 1..=200 {
        builder.observe(&report_page(number));
    }
    let summary = builder.finish();
    let alone = understand(&report_page(100), Some(&summary));

    for number in 1..=200 {
        let understood = understand(&report_page(number), Some(&summary));

        assert_eq!(understood.mode, AnalysisMode::DocumentWide);
        let kinds: Vec<BlockKind> = understood
            .blocks
            .iter()
            .map(|block| block.source.kind)
            .collect();
        assert_eq!(
            kinds,
            [BlockKind::Heading { level: 2 }, BlockKind::Paragraph]
        );
        assert_eq!(
            block_text(&understood.blocks[0].block),
            format!("Section {number}")
        );
        if number == 100 {
            assert_eq!(understood, alone);
        }
    }
}

#[test]
fn a_one_pass_stream_removes_a_running_title_from_its_third_page_on() {
    let mut builder = DocumentSummaryBuilder::default();
    for number in 1..=6 {
        let page = report_page(number);
        builder.observe(&page);
        let snapshot = builder.snapshot();

        let understood = understand(&page, Some(&snapshot));

        assert_eq!(understood.mode, AnalysisMode::PriorPages);
        let has_title = texts(&understood)
            .iter()
            .any(|text| text == "Streaming Report");
        assert_eq!(has_title, number < 3, "page {number}");
    }
}

#[test]
fn a_cancel_after_the_last_page_gives_no_result() {
    let pages = [report_page(1)];
    let token = CancelToken::new();
    let mut context = context();
    context.set_cancel_token(Some(token.clone()));
    let mut remaining = pages.iter();
    let stream = std::iter::from_fn(|| {
        let page = remaining.next();
        if page.is_none() {
            token.cancel();
        }
        page
    });

    let result = understand_pages(stream, None, &UnderstandOptions::default(), &context);

    assert_eq!(result.err(), Some(Error::Cancelled));
}

#[test]
fn the_analysis_identity_follows_the_summary_and_the_options() {
    let summary = summary_of((1..=4).map(report_page));
    let page = report_page(2);
    let with = |summary, options: &UnderstandOptions| {
        understand_page(&page, summary, options, &context())
            .unwrap()
            .analysis
    };
    let defaults = UnderstandOptions::default();
    let mut kept = UnderstandOptions::default();
    kept.keep_headers_footers = true;

    let document = with(Some(&summary), &defaults);

    assert_eq!(document.segmentation_version, "understand-1");
    assert_eq!(document, with(Some(&summary), &defaults));
    assert_ne!(document, with(None, &defaults));
    assert_ne!(document, with(Some(&summary), &kept));
    assert_ne!(
        document,
        with(Some(&summary_of((1..=5).map(report_page))), &defaults)
    );
    assert_eq!(understand(&page, None).display_size, (612.0, 792.0));
}

#[derive(Default)]
struct Received {
    records: usize,
    pages: Vec<(u64, u64)>,
    locators: Vec<String>,
    writes_with_one_record: bool,
}

struct Sink(Rc<RefCell<Received>>);

impl io::Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut received = self.0.borrow_mut();
        let text = std::str::from_utf8(bytes).map_err(io::Error::other)?;
        let one_record = text.ends_with('\n') && text.matches('\n').count() == 1;
        received.writes_with_one_record &= one_record;
        let tape = parse_json_tape(text.trim_end(), 64).map_err(io::Error::other)?;
        let field = |key| tape.root().lookup(key);
        received.records += 1;
        if field("record").and_then(|value| value.as_str()) == Some("page") {
            let number = |key| field(key).and_then(|value| value.as_u64()).unwrap_or(0);
            received
                .pages
                .push((number("page"), number("original_page")));
        } else if let Some(locator) = field("locator").and_then(|value| value.as_str()) {
            received.locators.push(locator.to_owned());
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

const LONG_DOCUMENT: u32 = 2_000;

fn long_document_summary() -> DocumentSummary {
    let mut builder = DocumentSummaryBuilder::default();
    for number in 1..=LONG_DOCUMENT {
        builder.observe(&report_page(number));
    }
    builder.finish()
}

fn stream(numbers: impl IntoIterator<Item = u32>) -> Rc<RefCell<Received>> {
    let summary = long_document_summary();
    let received = Rc::new(RefCell::new(Received {
        writes_with_one_record: true,
        ..Received::default()
    }));
    let mut writer = NdjsonWriter::new(Sink(Rc::clone(&received)), "long.pdf").unwrap();
    for (written, number) in numbers.into_iter().enumerate() {
        let understood = understand(&report_page(number), Some(&summary));
        assert_eq!(understood.blocks.len(), 2, "page {number}");

        writer.write_page(&understood, None).unwrap();

        assert_eq!(
            received.borrow().records,
            3 * (written + 1),
            "page {number}"
        );
    }
    received
}

#[test]
fn two_thousand_pages_stream_to_records_one_record_at_a_time() {
    let received = stream(1..=LONG_DOCUMENT);

    let received = received.borrow();
    let every_page: Vec<(u64, u64)> = (1..=LONG_DOCUMENT)
        .map(|number| (number.into(), number.into()))
        .collect();
    assert_eq!(received.pages, every_page);
    assert!(received.writes_with_one_record);
}

#[test]
fn a_sparse_page_selection_keeps_the_original_page_numbers() {
    let selection = (10..=12).chain(1000..=1002);

    let received = stream(selection);

    let received = received.borrow();
    assert_eq!(
        received.pages,
        [(1, 10), (2, 11), (3, 12), (4, 1000), (5, 1001), (6, 1002)]
    );
    assert_eq!(
        received.locators[6..8],
        ["long.pdf#p1000/b1", "long.pdf#p1000/b2"]
    );
}
