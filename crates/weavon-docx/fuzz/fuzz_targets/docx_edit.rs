#![no_main]

use std::collections::BTreeMap;
use std::num::NonZeroU32;

use libfuzzer_sys::fuzz_target;
use weavon_archive::zip::ArchiveLimits;
use weavon_core::Limits;
use weavon_docx::edit::{
    Attribution, CommentAnchor, DocxComment, DocxInsert, EditScope, EditTarget, FillOptions,
    MissingKeyPolicy, ParagraphAnchor, TemplateValue, TextEdit, comment_docx, edit_docx_text,
    fill_docx_template, index_docx, insert_docx, lint_docx_template,
};

const MAX_INPUT: usize = 256 << 10;

fuzz_target!(|data: &[u8]| {
    if data.len() > MAX_INPUT {
        return;
    }
    let Some((&mode, rest)) = data.split_first() else {
        return;
    };
    let limits = ArchiveLimits::from_limits(&Limits {
        max_archive_entries: 256,
        max_archive_size: 2 << 20,
        max_resource_size: 512 << 10,
        ..Limits::restricted()
    });
    let Ok(author) = Attribution::new("Fuzzer", "2026-12-18T00:00:00Z") else {
        return;
    };

    match mode % 6 {
        0 => {
            let _ = index_docx(rest, "fuzz.docx", limits);
            let _ = lint_docx_template(rest, limits);
        }
        1 => {
            let edit = TextEdit::new(
                EditTarget::WholeDocument(EditScope::AllParts),
                "One",
                "Replaced\tline\nnext",
            )
            .with_replace_all(true);
            let _ = edit_docx_text(rest, "fuzz.docx", &edit, limits);
        }
        2 => {
            let edit = TextEdit::new(
                EditTarget::WholeDocument(EditScope::BodyHeadersFooters),
                "One",
                "Tracked",
            )
            .with_replace_all(true)
            .with_tracked_changes(author);
            let _ = edit_docx_text(rest, "fuzz.docx", &edit, limits);
        }
        3 => {
            let anchor = if mode & 0x08 != 0 {
                CommentAnchor::Paragraph(ParagraphAnchor::Block(NonZeroU32::MIN))
            } else {
                CommentAnchor::Text {
                    target: EditTarget::WholeDocument(EditScope::Body),
                    find: "One".to_owned(),
                }
            };
            let comment = DocxComment::new(anchor, "Review note\nline 2", author);
            let _ = comment_docx(rest, "fuzz.docx", &comment, limits);
        }
        4 => {
            let insert = if mode & 0x08 != 0 {
                DocxInsert::TableRow {
                    table: NonZeroU32::MIN,
                    after_row: 0,
                    cells: vec!["A".to_owned(), "B".to_owned()],
                }
            } else {
                DocxInsert::Paragraph {
                    after: ParagraphAnchor::Block(NonZeroU32::MIN),
                    text: "Inserted\ttext\nbreak".to_owned(),
                }
            };
            let _ = insert_docx(rest, "fuzz.docx", &insert, limits);
        }
        _ => {
            let mut values = BTreeMap::new();
            values.insert("name".to_owned(), TemplateValue::Text("Acme".to_owned()));
            values.insert("show".to_owned(), TemplateValue::Bool(true));
            let mut row = BTreeMap::new();
            row.insert("item".to_owned(), TemplateValue::Text("Widget".to_owned()));
            values.insert("items".to_owned(), TemplateValue::List(vec![row]));
            let policy = if mode & 0x08 != 0 {
                MissingKeyPolicy::Empty
            } else {
                MissingKeyPolicy::Keep
            };
            let _ = fill_docx_template(
                rest,
                "fuzz.docx",
                &values,
                &FillOptions::default().with_missing(policy),
                limits,
            );
        }
    }
});
