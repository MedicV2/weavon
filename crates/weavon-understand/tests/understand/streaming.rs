use std::cell::Cell;
use std::time::Instant;

use weavon_core::{CancelToken, Error};
use weavon_pages::{DocumentSummaryBuilder, Page};
use weavon_understand::{
    AnalysisMode, BlockKind, UnderstandOptions, understand_page, understand_pages,
};

use crate::common::{SERIF, block_text, context, lines, page, text, texts, understand};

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
