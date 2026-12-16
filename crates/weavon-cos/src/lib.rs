//! PDF objects (the COS layer of ISO 32000-1, clause 7), read at random
//! offsets from a [`ByteSource`](weavon_core::byte_source::ByteSource),
//! and an append-only incremental writer.
//!
//! [`CosDoc::open`] reads the `%PDF-x.y` header, the `startxref` value at
//! the end of the file, and each cross-reference section on the `/Prev`
//! chain. A section is a table, a cross-reference stream, or both in a
//! hybrid file. Then
//! [`CosDoc::get_object`] reads one object at a time. A read takes a small
//! window of the source, and a stream stays in the source until
//! [`CosDoc::decode_stream`] decodes it, so a file of hundreds of megabytes
//! never needs memory of its size. [`CosLimits`] limits each read of
//! untrusted bytes, and a cancel token or a deadline can stop a read or a
//! write.
//!
//! [`IncrementalWriter`] copies each byte of the source unchanged and adds
//! the changed objects after it, as ADR 0008 asks of the `EditOverlay`
//! storage mode. The bytes that an earlier signature covers do not change.
//!
//! ```
//! use weavon_core::byte_source::SliceSource;
//! use weavon_cos::{CosDoc, CosLimits, IncrementalWriter, Indirect, Object, ObjRef};
//!
//! let pdf = b"%PDF-1.4\n1 0 obj\n<</Type /Catalog /Pages 2 0 R>>\nendobj\n\
//! 2 0 obj\n<</Type /Pages /Kids [] /Count 0>>\nendobj\n\
//! xref\n0 3\n0000000000 65535 f\r\n0000000009 00000 n\r\n0000000056 00000 n\r\n\
//! trailer\n<</Size 3 /Root 1 0 R>>\nstartxref\n106\n%%EOF\n";
//! let source = SliceSource(&pdf[..]);
//! let doc = CosDoc::open(&source, CosLimits::default())?;
//! let catalog = doc.get_object(doc.root().ok_or("no root")?)?;
//! assert_eq!(catalog.dict().and_then(|dict| dict.get_ref(b"Pages")), Some(ObjRef::new(2, 0)));
//!
//! let mut writer = IncrementalWriter::new(&doc)?;
//! let note = writer.add_object(Object::Int(42));
//! let mut updated = Vec::new();
//! writer.write_to(&mut updated)?;
//! assert!(updated.starts_with(pdf));
//!
//! let source = SliceSource(updated);
//! let doc = CosDoc::open(&source, CosLimits::default())?;
//! assert_eq!(doc.get_object(note)?, Indirect::Object(Object::Int(42)));
//! assert_eq!(doc.revisions().len(), 2);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::disallowed_methods))]

mod assemble;
mod cmap;
mod content;
mod cursor;
mod dests;
mod doc;
mod edit;
mod encoding;
mod error;
mod filters;
mod font;
mod forms;
mod geometry;
mod incremental;
mod layers;
mod lexer;
mod limits;
mod object;
mod objstm;
mod optimize;
mod outline;
mod output;
mod overlay;
mod page_edit;
mod page_range;
mod pages;
mod parser;
mod redact;
mod repair;
mod rewrite;
mod serialize;
mod stamp;
mod stream;
mod text;
mod xref;

pub use assemble::{extract_pages, merge_documents, repair_document};
pub use doc::CosDoc;
pub use edit::{InfoKey, Rect, Rotation, Turn, crop_pages, rotate_pages, set_info};
pub use error::CosError;
pub use font::StandardFont;
pub use forms::{
    FieldKind, FieldValue, FillOptions, FillValue, FormField, Widget, fill_form, list_form_fields,
};
pub use incremental::IncrementalWriter;
pub use limits::{CosLimits, Limit};
pub use object::{Dict, Indirect, Name, ObjRef, Object, PdfString, StreamRef, StringForm};
pub use optimize::{OptimizeOptions, OptimizeStats, optimize_pdf};
pub use page_range::{PageRange, PageRangeError};
pub use pages::Page;
pub use parser::parse_object;
pub use redact::{
    LeakPlace, RedactOptions, RedactStats, RedactTarget, RedactionLeak, RedactionReport,
    redact_pdf, verify_redaction,
};
pub use serialize::write_object;
pub use stamp::{
    ImageStamp, Layer, Placement, Stamp, StampContent, StampImage, TextStamp, stamp_pages,
};
pub use xref::{Revision, Version, XrefEntry, XrefKind};
