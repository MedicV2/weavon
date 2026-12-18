#![no_main]

use std::collections::BTreeMap;

use libfuzzer_sys::fuzz_target;
use weavon_core::Limits;
use weavon_core::locator::{Locator, PageNo};
use weavon_office::edit::{EditOptions, FillMode, PptxEdit, TextTarget, edit_pptx, fill_pptx};

const MAX_INPUT: usize = 256 << 10;

fuzz_target!(|data: &[u8]| {
    if data.len() > MAX_INPUT {
        return;
    }
    let Some((&mode, rest)) = data.split_first() else {
        return;
    };
    let options = EditOptions::new("fuzz.pptx").with_limits(Limits {
        max_archive_entries: 256,
        max_archive_size: 2 << 20,
        max_resource_size: 512 << 10,
        ..Limits::restricted()
    });
    let (Ok(slide_loc), Ok(block_loc)) = (
        "fuzz.pptx#p1".parse::<Locator>(),
        "fuzz.pptx#p1/b1".parse::<Locator>(),
    ) else {
        return;
    };
    let slide1 = slide_loc.part().clone();
    let block1 = block_loc.part().clone();
    let Some(page1) = PageNo::new(1) else {
        return;
    };

    match mode % 7 {
        0 => {
            let edit = PptxEdit::SetText {
                target: TextTarget::Part(block1),
                text: "Updated\nLine 2".to_owned(),
            };
            let _ = edit_pptx(rest, &edit, &options);
        }
        1 => {
            let edit = PptxEdit::ReplaceText {
                target: TextTarget::Part(slide1),
                find: "Title".to_owned(),
                replace: "Heading".to_owned(),
                all: mode & 0x10 != 0,
            };
            let _ = edit_pptx(rest, &edit, &options);
        }
        2 => {
            let edit = PptxEdit::DuplicateSlide {
                slide: slide1,
                to: page1,
            };
            let _ = edit_pptx(rest, &edit, &options);
        }
        3 => {
            let edit = PptxEdit::InsertSlide {
                to: page1,
                title: "Added Slide".to_owned(),
                body: vec!["First bullet".to_owned(), "Second bullet".to_owned()],
            };
            let _ = edit_pptx(rest, &edit, &options);
        }
        4 => {
            let edit = PptxEdit::DeleteSlide { slide: slide1 };
            let _ = edit_pptx(rest, &edit, &options);
        }
        5 => {
            let edit = PptxEdit::MoveSlide {
                slide: slide1,
                to: page1,
            };
            let _ = edit_pptx(rest, &edit, &options);
        }
        _ => {
            let mut values = BTreeMap::new();
            values.insert("title".to_owned(), "Deck".to_owned());
            values.insert("subtitle".to_owned(), "Summary".to_owned());
            let fill_mode = if mode & 0x10 != 0 {
                FillMode::Strict
            } else {
                FillMode::BestEffort
            };
            let _ = fill_pptx(rest, &values, fill_mode, &options);
        }
    }
});
