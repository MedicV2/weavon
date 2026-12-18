#![no_main]

use std::collections::BTreeMap;
use std::num::NonZeroU32;

use libfuzzer_sys::fuzz_target;
use weavon_core::Limits;
use weavon_core::locator::{Locator, RowNo};
use weavon_office::edit::{
    CellTarget, CellValue, EditOptions, FillMode, XlsxEdit, edit_xlsx, fill_xlsx,
};

const MAX_INPUT: usize = 256 << 10;

fuzz_target!(|data: &[u8]| {
    if data.len() > MAX_INPUT {
        return;
    }
    let Some((&mode, rest)) = data.split_first() else {
        return;
    };
    let options = EditOptions::new("fuzz.xlsx").with_limits(Limits {
        max_archive_entries: 256,
        max_archive_size: 2 << 20,
        max_resource_size: 512 << 10,
        ..Limits::restricted()
    });
    let Ok(range_loc) = "fuzz.xlsx#Data Set/A1:B1".parse::<Locator>() else {
        return;
    };
    let target = if mode & 0x08 != 0 {
        CellTarget::Name("Range1".to_owned())
    } else {
        CellTarget::Part(range_loc.part().clone())
    };

    let Some(row1) = RowNo::new(1) else {
        return;
    };

    match mode % 5 {
        0 => {
            let edit = XlsxEdit::SetCells {
                target,
                values: vec![vec![
                    CellValue::Text("Updated".to_owned()),
                    CellValue::Number(42.5),
                ]],
            };
            let _ = edit_xlsx(rest, &edit, &options);
        }
        1 => {
            let edit = XlsxEdit::ReplaceText {
                target,
                find: "Name".to_owned(),
                replace: "Title".to_owned(),
                all: mode & 0x10 != 0,
            };
            let _ = edit_xlsx(rest, &edit, &options);
        }
        2 => {
            let edit = XlsxEdit::InsertRows {
                sheet: "Data Set".to_owned(),
                at: row1,
                count: NonZeroU32::MIN,
            };
            let _ = edit_xlsx(rest, &edit, &options);
        }
        3 => {
            let edit = XlsxEdit::DeleteRows {
                sheet: "Data Set".to_owned(),
                at: row1,
                count: NonZeroU32::MIN,
            };
            let _ = edit_xlsx(rest, &edit, &options);
        }
        _ => {
            let mut values = BTreeMap::new();
            values.insert("title".to_owned(), CellValue::Text("Q4".to_owned()));
            values.insert("total".to_owned(), CellValue::Number(123.0));
            values.insert("flag".to_owned(), CellValue::Bool(true));
            let fill_mode = if mode & 0x10 != 0 {
                FillMode::Strict
            } else {
                FillMode::BestEffort
            };
            let _ = fill_xlsx(rest, &values, fill_mode, &options);
        }
    }
});
