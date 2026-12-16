use weavon_pages::{
    AnalysisMode, DocumentSummary, DocumentSummaryBuilder, GlyphRun, Page, PageBoxes, PageImage,
    PageItem, RepeatedBand, SummaryLimits, TextRenderMode, Transform2D, VectorPath,
    WritingDirection,
};

use crate::common::{page_number, rect};

const PAGES: u32 = 5000;
const CALLOUTS: std::ops::RangeInclusive<u32> = 2001..=2012;

fn run(size: f32, text: &str, x: f32, baseline: f32) -> GlyphRun {
    let width = text.chars().count() as f32 * size * 0.5;
    GlyphRun::new(
        "Serif",
        size,
        text,
        rect(x, baseline - size, x + width, baseline),
    )
}

fn sized(size: f32, text: &str) -> GlyphRun {
    GlyphRun::new("Serif", size, text, rect(72.0, 390.0, 300.0, 400.0))
}

fn letters(mut n: u32) -> String {
    let mut word = String::new();
    loop {
        word.push(char::from(b'a' + (n % 26) as u8));
        n /= 26;
        if n == 0 {
            return word;
        }
    }
}

fn running_lines(n: u32) -> [GlyphRun; 3] {
    [
        run(9.0, &format!("Chapter 1 - Page {n} of {PAGES}"), 72.0, 40.0),
        run(9.0, &format!("Note {}", letters(n)), 72.0, 60.0),
        run(9.0, "Confidential 2026", 72.0, 770.0),
    ]
}

fn body_or_callouts(n: u32) -> Vec<GlyphRun> {
    let (size, text) = if CALLOUTS.contains(&n) {
        (14.0, "A callout in large type that runs across the page")
    } else {
        (10.0, "Body text of the report runs here in ten point type")
    };
    let mut runs: Vec<GlyphRun> = (0..4)
        .map(|row| run(size, text, 72.0, 200.0 + row as f32 * 30.0))
        .collect();
    if n % 10 == 1 {
        runs.push(run(14.0, &format!("Section {n}"), 72.0, 120.0));
    }
    runs
}

fn hidden_text_layer() -> GlyphRun {
    let mut hidden = run(8.0, &"ocr ".repeat(200), 0.0, 500.0);
    hidden.render_mode = TextRenderMode::Invisible;
    hidden
}

fn report_page(n: u32) -> Page {
    let media = if n.is_multiple_of(100) {
        rect(0.0, 0.0, 595.0, 842.0)
    } else {
        rect(0.0, 0.0, 612.0, 792.0)
    };
    let mut page = Page::new(page_number(n as usize), PageBoxes::new(media));
    let odd_size = sized(20.0 + n as f32 * 0.25, "x");
    let runs = running_lines(n)
        .into_iter()
        .chain(body_or_callouts(n))
        .chain([odd_size, hidden_text_layer()]);
    page.items.extend(runs.map(PageItem::GlyphRun));
    let rule = VectorPath::new(Vec::new(), rect(0.0, 0.0, 1.0, 1.0));
    page.items.push(PageItem::Path(rule));
    if n.is_multiple_of(50) {
        let image = PageImage::new("Im", 1, 1, rect(0.0, 0.0, 1.0, 1.0), Transform2D::IDENTITY);
        page.items.push(PageItem::Image(image));
    }
    page
}

fn observe_report(
    limits: SummaryLimits,
    pages: impl Iterator<Item = u32>,
) -> DocumentSummaryBuilder {
    let mut builder = DocumentSummaryBuilder::new(limits);
    for n in pages {
        builder.observe(&report_page(n));
        assert!(builder.font_buckets() <= limits.max_font_buckets);
        assert!(builder.page_size_buckets() <= limits.max_page_size_buckets);
        assert!(builder.margin_candidates() <= limits.max_margin_candidates);
    }
    builder
}

#[test]
fn a_long_report_streams_into_a_bounded_summary() {
    let limits = SummaryLimits::default();
    let builder = observe_report(limits, 1..=PAGES);
    assert_eq!(
        builder.font_buckets(),
        limits.max_font_buckets,
        "the cap was reached"
    );
    assert_eq!(builder.margin_candidates(), limits.max_margin_candidates);
    let summary = builder.finish();

    assert_eq!(summary.mode(), AnalysisMode::DocumentSummary);
    assert_eq!(summary.page_count(), PAGES);
    assert_eq!(summary.total_runs(), u64::from(PAGES) * 9 + 500);
    assert_eq!(summary.total_paths(), u64::from(PAGES));
    assert_eq!(summary.total_images(), 100);
    assert_eq!(summary.dominant_body_font_size(), Some(10.0));
    assert!(summary.is_heading_candidate(14.0));
    assert!(!summary.is_heading_candidate(10.0));
    assert!(!summary.is_heading_candidate(11.0));
    assert!(!summary.is_heading_candidate(f32::NAN));
    assert_eq!(summary.median_page_size(), Some((612.0, 792.0)));
    assert_eq!(
        summary.dominant_writing_direction(),
        WritingDirection::HorizontalLtr
    );

    let headers: Vec<(&str, u32)> = summary
        .repeated_header_patterns()
        .iter()
        .map(|band| (band.text.as_str(), band.pages))
        .collect();
    assert_eq!(headers, [("Chapter # - Page # of #", PAGES)]);
    let footers: Vec<(&str, u32)> = summary
        .repeated_footer_patterns()
        .iter()
        .map(|band| (band.text.as_str(), band.pages))
        .collect();
    assert_eq!(footers, [("Confidential #", PAGES)]);
    assert!(summary.is_repeated_running_text("Chapter 1 - Page 4999 of 5000", true));
    assert!(!summary.is_repeated_running_text("Chapter 1 - Page 4999 of 5000", false));
    assert!(summary.is_repeated_running_text(" Confidential\t2027 ", false));
    assert!(!summary.is_repeated_running_text("Note abc", true));
    assert!(
        !summary
            .is_repeated_running_text("Body text of the report runs here in ten point type", true)
    );
}

#[test]
fn a_window_of_nine_pages_would_take_the_callouts_for_body_text() {
    let window = observe_report(SummaryLimits::default(), 2002..=2010).finish();
    assert_eq!(window.dominant_body_font_size(), Some(14.0));
    let whole = observe_report(SummaryLimits::default(), 1..=PAGES).finish();
    assert_eq!(whole.dominant_body_font_size(), Some(10.0));
}

#[test]
fn small_caps_hold_and_still_find_the_body_and_the_header() {
    let mut limits = SummaryLimits::default();
    limits.max_font_buckets = 8;
    limits.max_margin_candidates = 4;
    let summary = observe_report(limits, 1..=600).finish();
    assert_eq!(summary.dominant_body_font_size(), Some(10.0));
    assert!(summary.is_repeated_running_text("Chapter 1 - Page 1 of 5000", true));
    assert!(summary.is_repeated_running_text("Confidential 2026", false));
    assert_eq!(summary.median_page_size(), Some((612.0, 792.0)));

    limits.max_font_buckets = 0;
    limits.max_margin_candidates = 0;
    let empty = observe_report(limits, 1..=5).finish();
    assert_eq!(empty.dominant_body_font_size(), None);
    assert!(empty.repeated_header_patterns().is_empty());
}

#[test]
fn body_text_and_a_header_that_start_after_the_tables_fill_still_win() {
    let mut limits = SummaryLimits::default();
    limits.max_font_buckets = 8;
    limits.max_margin_candidates = 4;
    let mut builder = DocumentSummaryBuilder::new(limits);
    for n in 1..=1000 {
        let mut page = Page::new(
            page_number(n as usize),
            PageBoxes::new(rect(0.0, 0.0, 612.0, 792.0)),
        );
        page.items
            .push(PageItem::GlyphRun(sized(20.0 + n as f32, "x")));
        page.items.push(PageItem::GlyphRun(run(
            9.0,
            &format!("Note {}", letters(n)),
            72.0,
            60.0,
        )));
        if n > 300 {
            let body = "Body text of the report runs here";
            page.items
                .push(PageItem::GlyphRun(run(10.0, body, 72.0, 300.0)));
            page.items.push(PageItem::GlyphRun(run(
                9.0,
                &format!("Chapter {n}"),
                72.0,
                30.0,
            )));
        }
        builder.observe(&page);
    }
    let summary = builder.finish();
    assert_eq!(summary.dominant_body_font_size(), Some(10.0));
    let header = &summary.repeated_header_patterns();
    assert_eq!(header.len(), 1);
    assert_eq!(header[0].text, "Chapter #");
    assert!(
        header[0].pages >= 500 && header[0].pages <= 700,
        "{}",
        header[0].pages
    );
}

#[test]
fn a_common_page_size_survives_many_odd_sizes() {
    let mut limits = SummaryLimits::default();
    limits.max_page_size_buckets = 8;
    let mut builder = DocumentSummaryBuilder::new(limits);
    for n in 1..=2000 {
        let width = if n % 2 == 0 { 612.0 } else { 1000.0 + n as f32 };
        builder.observe(&Page::new(
            page_number(n),
            PageBoxes::new(rect(0.0, 0.0, width, 792.0)),
        ));
        assert!(builder.page_size_buckets() <= 8);
    }
    assert_eq!(builder.page_size_buckets(), 8);
    assert_eq!(builder.finish().median_page_size(), Some((612.0, 792.0)));
}

#[test]
fn hidden_text_does_not_change_the_body_size() {
    let mut builder = DocumentSummaryBuilder::default();
    let mut page = Page::new(page_number(1), PageBoxes::new(rect(0.0, 0.0, 612.0, 792.0)));
    page.items
        .push(PageItem::GlyphRun(run(10.0, "visible body", 72.0, 300.0)));
    for mode in [TextRenderMode::Invisible, TextRenderMode::Clip] {
        let mut hidden = run(7.0, &"hidden ".repeat(500), 72.0, 320.0);
        hidden.render_mode = mode;
        page.items.push(PageItem::GlyphRun(hidden));
    }
    let mut clear = run(6.0, &"clear ".repeat(500), 72.0, 340.0);
    clear.opacity = 0.0;
    page.items.push(PageItem::GlyphRun(clear));
    for size in [f32::NAN, f32::INFINITY, -12.0, 0.0, 0.1] {
        page.items
            .push(PageItem::GlyphRun(sized(size, &"bad ".repeat(500))));
    }
    builder.observe(&page);
    let summary = builder.finish();
    assert_eq!(summary.dominant_body_font_size(), Some(10.0));
    assert_eq!(summary.total_runs(), 9);
}

#[test]
fn a_template_repeats_on_three_pages_and_half_of_the_pages() {
    let summarize = |pages: u32, with_header: u32| {
        let mut builder = DocumentSummaryBuilder::default();
        for n in 1..=pages {
            let mut page = Page::new(
                page_number(n as usize),
                PageBoxes::new(rect(0.0, 0.0, 612.0, 792.0)),
            );
            if n <= with_header {
                page.items.push(PageItem::GlyphRun(run(
                    9.0,
                    &format!("Page {n}"),
                    72.0,
                    40.0,
                )));
            }
            builder.observe(&page);
        }
        builder.finish()
    };
    assert_eq!(summarize(10, 5).repeated_header_patterns().len(), 1);
    assert!(summarize(10, 4).repeated_header_patterns().is_empty());
    assert!(summarize(2, 2).repeated_header_patterns().is_empty());
    assert_eq!(summarize(3, 3).repeated_header_patterns()[0].pages, 3);
}

#[test]
fn runs_on_one_line_join_into_one_template() {
    let mut builder = DocumentSummaryBuilder::default();
    for n in 1..=4 {
        let mut page = Page::new(page_number(n), PageBoxes::new(rect(0.0, 0.0, 612.0, 792.0)));
        for (text, x) in [
            (format!("{n}"), 500.0),
            ("Annual".to_string(), 72.0),
            ("report".to_string(), 120.0),
        ] {
            page.items
                .push(PageItem::GlyphRun(run(9.0, &text, x, 40.0)));
        }
        builder.observe(&page);
    }
    let summary = builder.finish();
    assert_eq!(
        summary.repeated_header_patterns()[0].text,
        "Annual report #"
    );
}

#[test]
fn runs_with_no_gap_join_without_a_space() {
    let mut builder = DocumentSummaryBuilder::default();
    for n in 1..=3 {
        let mut page = Page::new(page_number(n), PageBoxes::new(rect(0.0, 0.0, 612.0, 792.0)));
        for (text, x) in [("Head", 72.0), ("er", 90.0), ("report", 120.0)] {
            page.items.push(PageItem::GlyphRun(run(9.0, text, x, 40.0)));
        }
        builder.observe(&page);
    }
    let summary = builder.finish();
    assert_eq!(summary.repeated_header_patterns()[0].text, "Header report");
}

#[test]
fn running_text_normalizes_digits_and_white_space() {
    let cases = [
        ("Page 9 of 500", "Page # of #"),
        ("Page 10 of 500", "Page # of #"),
        ("  Page\t10\n\u{3000}of  500 ", "Page # of #"),
        ("2026-12-14", "#-#-#"),
        ("C##", "C##"),
        ("### Draft", "### Draft"),
        ("Issue #12", "Issue ##"),
        ("Seite ٣", "Seite ٣"),
        ("", ""),
        (" \t ", ""),
    ];
    for (text, template) in cases {
        assert_eq!(
            DocumentSummary::normalize_running_text(text),
            template,
            "{text:?}"
        );
    }
}

#[test]
fn a_long_header_is_cut_and_still_matches() {
    let mut limits = SummaryLimits::default();
    limits.max_margin_text_bytes = 16;
    let long = format!("Running title {}", "é".repeat(5000));
    let mut builder = DocumentSummaryBuilder::new(limits);
    for n in 1..=3 {
        let mut page = Page::new(page_number(n), PageBoxes::new(rect(0.0, 0.0, 612.0, 792.0)));
        page.items
            .push(PageItem::GlyphRun(run(9.0, &long, 72.0, 40.0)));
        builder.observe(&page);
    }
    let summary = builder.finish();
    let template = &summary.repeated_header_patterns()[0].text;
    assert_eq!(template, "Running title é");
    assert!(summary.is_repeated_running_text(&long, true));
}

#[test]
fn band_ratios_stay_between_zero_and_half_the_page() {
    let header_pages = |ratio: f32| {
        let mut limits = SummaryLimits::default();
        limits.header_band_ratio = ratio;
        let mut builder = DocumentSummaryBuilder::new(limits);
        for n in 1..=3 {
            let mut page = Page::new(page_number(n), PageBoxes::new(rect(0.0, 0.0, 612.0, 792.0)));
            page.items
                .push(PageItem::GlyphRun(run(9.0, "middle", 72.0, 390.0)));
            page.items
                .push(PageItem::GlyphRun(run(9.0, "top", 72.0, 20.0)));
            builder.observe(&page);
        }
        builder.finish().repeated_header_patterns().len()
    };
    assert_eq!(header_pages(f32::NAN), 0);
    assert_eq!(header_pages(-1.0), 0);
    assert_eq!(header_pages(0.12), 1);
    assert_eq!(header_pages(0.9), 2, "the band stops at half the page");
}

fn band_texts(bands: &[RepeatedBand]) -> Vec<&str> {
    bands.iter().map(|band| band.text.as_str()).collect()
}

#[test]
fn a_band_holds_only_runs_on_the_page() {
    let summarize = |ratio: f32| {
        let mut limits = SummaryLimits::default();
        limits.header_band_ratio = ratio;
        limits.footer_band_ratio = ratio;
        let mut builder = DocumentSummaryBuilder::new(limits);
        for n in 1..=3 {
            let mut page = Page::new(page_number(n), PageBoxes::new(rect(0.0, 0.0, 612.0, 792.0)));
            for (text, baseline) in [
                ("Crop mark", -8.0),
                ("Running head", 40.0),
                ("Running foot", 770.0),
                ("Slug line", 812.0),
            ] {
                page.items
                    .push(PageItem::GlyphRun(run(12.0, text, 72.0, baseline)));
            }
            builder.observe(&page);
        }
        builder.finish()
    };
    let none = summarize(0.0);
    assert!(none.repeated_header_patterns().is_empty());
    assert!(none.repeated_footer_patterns().is_empty());
    let bands = summarize(SummaryLimits::default().header_band_ratio);
    assert_eq!(
        band_texts(bands.repeated_header_patterns()),
        ["Running head"]
    );
    assert_eq!(
        band_texts(bands.repeated_footer_patterns()),
        ["Running foot"]
    );
}

#[test]
fn a_tall_blank_run_does_not_join_two_header_lines() {
    let mut builder = DocumentSummaryBuilder::default();
    for n in 1..=3 {
        let mut page = Page::new(page_number(n), PageBoxes::new(rect(0.0, 0.0, 612.0, 792.0)));
        let blank = GlyphRun::new("Serif", 40.0, " ", rect(300.0, 15.0, 310.0, 55.0));
        page.items.push(PageItem::GlyphRun(blank));
        page.items
            .push(PageItem::GlyphRun(run(9.0, "Annual report", 72.0, 29.0)));
        page.items.push(PageItem::GlyphRun(run(
            9.0,
            &format!("Draft {n}"),
            72.0,
            49.0,
        )));
        builder.observe(&page);
    }
    let summary = builder.finish();
    assert_eq!(
        band_texts(summary.repeated_header_patterns()),
        ["Annual report", "Draft #"]
    );
}

#[test]
fn the_direction_with_the_most_characters_wins() {
    let summarize = |runs: &[(WritingDirection, &str)]| {
        let mut page = Page::new(page_number(1), PageBoxes::new(rect(0.0, 0.0, 612.0, 792.0)));
        for (direction, text) in runs {
            let mut glyphs = run(10.0, text, 72.0, 300.0);
            glyphs.direction = *direction;
            page.items.push(PageItem::GlyphRun(glyphs));
        }
        let mut builder = DocumentSummaryBuilder::default();
        builder.observe(&page);
        builder.finish().dominant_writing_direction()
    };
    let rtl = WritingDirection::HorizontalRtl;
    let ltr = WritingDirection::HorizontalLtr;
    let vertical = WritingDirection::VerticalRl;
    assert_eq!(summarize(&[(ltr, "abc"), (rtl, "שלום עולם")]), rtl);
    assert_eq!(summarize(&[(vertical, "縦書き"), (ltr, "ab")]), vertical);
    assert_eq!(summarize(&[(rtl, "ab"), (ltr, "cd")]), ltr);
    assert_eq!(summarize(&[]), ltr);
}

#[test]
fn an_empty_summary_has_no_facts() {
    let summary = DocumentSummaryBuilder::default().finish();
    assert_eq!(summary.page_count(), 0);
    assert_eq!(summary.dominant_body_font_size(), None);
    assert_eq!(summary.median_page_size(), None);
    assert!(!summary.is_heading_candidate(30.0));
    assert!(!summary.is_repeated_running_text("", true));
}

#[test]
fn the_fingerprint_is_stable_and_follows_the_facts() {
    let first = observe_report(SummaryLimits::default(), 1..=PAGES);
    let second = observe_report(SummaryLimits::default(), 1..=PAGES);
    let stream = first.snapshot();
    assert_eq!(stream.mode(), AnalysisMode::PageLocalStream);
    let (first, second) = (first.finish(), second.finish());
    assert_eq!(first, second);
    assert_eq!(first.fingerprint(), second.fingerprint());
    assert_ne!(
        stream.fingerprint(),
        first.fingerprint(),
        "the mode is a fact"
    );

    let mut builder = observe_report(SummaryLimits::default(), 1..=PAGES - 1);
    let mut last = report_page(PAGES);
    last.items.push(PageItem::Image(PageImage::new(
        "extra",
        1,
        1,
        rect(0.0, 0.0, 1.0, 1.0),
        Transform2D::IDENTITY,
    )));
    builder.observe(&last);
    let changed = builder.finish();
    assert_eq!(changed.total_images(), first.total_images() + 1);
    assert_ne!(changed.fingerprint(), first.fingerprint());

    let shorter = observe_report(SummaryLimits::default(), 1..=PAGES - 1).finish();
    assert_ne!(shorter.fingerprint(), first.fingerprint());
}

#[test]
fn the_largest_page_size_and_no_page_size_have_different_fingerprints() {
    let huge = Page::new(page_number(1), PageBoxes::new(rect(0.0, 0.0, 1e15, 1e15)));
    let mut builder = DocumentSummaryBuilder::default();
    builder.observe(&huge);
    let largest = builder.finish();
    let mut limits = SummaryLimits::default();
    limits.max_page_size_buckets = 0;
    let mut builder = DocumentSummaryBuilder::new(limits);
    builder.observe(&huge);
    let unknown = builder.finish();

    let side = u32::MAX as f32;
    assert_eq!(largest.median_page_size(), Some((side, side)));
    assert_eq!(unknown.median_page_size(), None);
    assert_ne!(largest.fingerprint(), unknown.fingerprint());
}
