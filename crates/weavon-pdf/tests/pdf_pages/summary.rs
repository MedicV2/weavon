use weavon_core::Context;
use weavon_pdf::extract_pdf_pages;

use super::{PageSource, document};

#[test]
fn a_header_that_a_string_split_inside_a_word_repeats_as_one_word() {
    let content = "BT /F1 10 Tf 72 760 Td [(Head) 0 (er)] TJ ET\n\
                   BT /F1 10 Tf 72 740 Td [(Two) -300 (words)] TJ ET\n\
                   BT /F1 10 Tf 72 400 Td (Body text) Tj ET";
    let page = PageSource {
        entries: "",
        content,
    };
    let bytes = document("/MediaBox [0 0 612 792]", &[page; 3]);
    let context = Context::pure();
    let pages = extract_pdf_pages(&bytes, &context).expect("open the file");
    let summary = pages.finish().expect("read the pages");
    let headers: Vec<&str> = summary
        .repeated_header_patterns()
        .iter()
        .map(|band| band.text.as_str())
        .collect();
    assert_eq!(headers, ["Header", "Two words"]);
}
