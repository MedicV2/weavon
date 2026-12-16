use weavon_core::Context;
use weavon_pages::{Page, PageItem};
use weavon_pdf::{PAGE_TRUNCATED_DIAGNOSTIC_CODE, extract_pdf_pages};

use super::{PageSource, document};

const OUTPUT_LIMIT: usize = 64 * 1024;

fn read_limited(content: &str) -> (Page, bool) {
    let bytes = document(
        "/MediaBox [0 0 612 792]",
        &[PageSource {
            entries: "",
            content,
        }],
    );
    let mut context = Context::pure();
    context.limits.max_output_size = OUTPUT_LIMIT as u64;
    let mut pages = extract_pdf_pages(&bytes, &context).expect("open the file");
    let page = pages.next().expect("one page").expect("read the page");
    let truncated = pages
        .diagnostics()
        .iter()
        .any(|diagnostic| diagnostic.code == PAGE_TRUNCATED_DIAGNOSTIC_CODE);
    (page, truncated)
}

#[test]
fn dash_copies_take_from_the_output_limit() {
    let dash = vec!["3"; 1000].join(" ");
    let mut content = format!("[{dash}] 0 d\n");
    for y in 0..200 {
        content.push_str(&format!("100 {y} m 200 {y} l S\n"));
    }
    let (page, truncated) = read_limited(&content);
    let dash_bytes: usize = page
        .items
        .iter()
        .filter_map(|item| match item {
            PageItem::Path(path) => path.stroke.as_ref(),
            _ => None,
        })
        .map(|stroke| stroke.dash.len() * size_of::<f32>())
        .sum();
    assert!(dash_bytes > 0, "no dashed stroke");
    assert!(
        dash_bytes <= OUTPUT_LIMIT,
        "{dash_bytes} bytes of dashes for a limit of {OUTPUT_LIMIT}"
    );
    assert!(truncated);
}

#[test]
fn a_long_string_keeps_the_glyphs_that_fit_the_output_limit() {
    let text = "x".repeat(20_000);
    let (page, truncated) = read_limited(&format!("BT /F1 1 Tf 0 400 Td ({text}) Tj ET"));
    let [PageItem::GlyphRun(run)] = page.items.as_slice() else {
        panic!("items {:?}", page.items.len());
    };
    let glyph_bytes = run.glyphs.len() * size_of::<weavon_pages::Glyph>();
    assert!(!run.glyphs.is_empty(), "the run keeps no glyph");
    assert!(
        glyph_bytes <= OUTPUT_LIMIT,
        "{glyph_bytes} bytes of glyphs for a limit of {OUTPUT_LIMIT}"
    );
    assert_eq!(run.text, "x".repeat(run.glyphs.len()));
    assert!(truncated);
}
