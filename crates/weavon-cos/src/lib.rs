#![cfg_attr(
    not(feature = "document"),
    doc = "Without the `document` feature, only the PDF header version is available."
)]
#![cfg_attr(feature = "document", doc = include_str!("document.md"))]
#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::disallowed_methods))]

mod header;
pub use header::Version;

#[cfg(feature = "document")]
mod assemble;
#[cfg(feature = "document")]
mod cmap;
#[cfg(feature = "document")]
mod content;
#[cfg(feature = "document")]
mod cursor;
#[cfg(feature = "document")]
mod dests;
#[cfg(feature = "document")]
mod doc;
#[cfg(feature = "document")]
mod edit;
#[cfg(feature = "document")]
mod encoding;
#[cfg(feature = "document")]
mod error;
#[cfg(feature = "document")]
mod filters;
#[cfg(feature = "document")]
mod font;
#[cfg(feature = "document")]
mod forms;
#[cfg(feature = "document")]
mod geometry;
#[cfg(feature = "document")]
mod incremental;
#[cfg(feature = "document")]
mod layers;
#[cfg(feature = "document")]
mod lexer;
#[cfg(feature = "document")]
mod limits;
#[cfg(feature = "document")]
mod object;
#[cfg(feature = "document")]
mod objstm;
#[cfg(feature = "document")]
mod optimize;
#[cfg(feature = "document")]
mod outline;
#[cfg(feature = "document")]
mod output;
#[cfg(feature = "document")]
mod overlay;
#[cfg(feature = "document")]
mod page_edit;
#[cfg(feature = "document")]
mod page_range;
#[cfg(feature = "document")]
mod pages;
#[cfg(feature = "document")]
mod parser;
#[cfg(feature = "document")]
mod redact;
#[cfg(feature = "document")]
mod repair;
#[cfg(feature = "document")]
mod rewrite;
#[cfg(feature = "document")]
mod serialize;
#[cfg(feature = "document")]
mod stamp;
#[cfg(feature = "document")]
mod stamp_font;
#[cfg(feature = "document")]
mod stream;
#[cfg(feature = "document")]
mod text;
#[cfg(feature = "document")]
mod xref;

#[cfg(feature = "document")]
pub use {
    assemble::{extract_pages, merge_documents, repair_document},
    doc::CosDoc,
    edit::{
        InfoKey, Rect, Rotation, Turn, crop_pages, rect_of, reorder_pages, rotate_pages, set_info,
    },
    error::CosError,
    font::StandardFont,
    forms::{
        FieldKind, FieldOption, FieldValue, FillOptions, FillValue, FormField, Widget, fill_form,
        list_form_fields,
    },
    incremental::IncrementalWriter,
    limits::{CosLimits, Limit},
    object::{Dict, Indirect, Name, ObjRef, Object, PdfString, StreamRef, StringForm},
    optimize::{OptimizeOptions, OptimizeStats, optimize_pdf},
    page_range::{PageRange, PageRangeError},
    pages::Page,
    parser::parse_object,
    redact::{
        LeakPlace, RedactOptions, RedactStats, RedactTarget, RedactionLeak, RedactionReport,
        redact_pdf, verify_redaction,
    },
    serialize::write_object,
    stamp::{
        ImageStamp, Layer, Placement, Stamp, StampContent, StampImage, TextStamp, stamp_pages,
    },
    stamp_font::{EmbeddedFont, StampFont},
    xref::{Revision, XrefEntry, XrefKind},
};
