#![no_main]

use libfuzzer_sys::fuzz_target;
use weavon_archive::ooxml::{Dialect, extract_run_text, extract_run_text_with_namespaces};

const MAX_INPUT: usize = 128 << 10;

fuzz_target!(|data: &[u8]| {
    if data.len() > MAX_INPUT {
        return;
    }
    let Some((&mode, xml)) = data.split_first() else {
        return;
    };
    let dialect = if mode & 1 == 0 {
        Dialect::Word
    } else {
        Dialect::Drawing
    };
    let run_text = if mode & 2 == 0 {
        extract_run_text(xml, 0..xml.len(), dialect)
    } else {
        let bindings = [
            (
                "w",
                "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
            ),
            ("a", "http://schemas.openxmlformats.org/drawingml/2006/main"),
            (
                "mc",
                "http://schemas.openxmlformats.org/markup-compatibility/2006",
            ),
        ];
        extract_run_text_with_namespaces(xml, 0..xml.len(), dialect, &bindings)
    };
    let Ok(extracted) = run_text else {
        return;
    };
    let text = extracted.text();
    if text.is_empty() {
        return;
    }
    let needle = text
        .char_indices()
        .nth(4)
        .map_or(text, |(end, _)| &text[..end]);
    let replacement = if mode & 4 == 0 {
        "replaced"
    } else {
        " lead\tmid\ntrail "
    };
    let all = mode & 8 != 0;
    if let Ok(plan) = extracted.plan_replace(xml, needle, replacement, all) {
        if let Ok(patched) = plan.splices.apply(xml) {
            let _ = extract_run_text(&patched, 0..patched.len(), dialect);
        }
    }
});
