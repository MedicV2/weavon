use std::collections::HashSet;
use std::io::Write as _;

use weavon_core::{Context, Password, Result};

use super::document::{Document, Page};
use super::parser::{Dict, Object, find, parse_error};
use crate::pdf_err;

const CATALOG: u32 = 1;
const PAGE_TREE: u32 = 2;
const PAGE: u32 = 3;

/// Returns a PDF file with only page `page_number` of `bytes`. The first
/// page is 1.
///
/// The page keeps its media box, crop box, rotation, resources, content
/// streams, user unit and transparency group, also the values that it
/// inherits from the page tree. The file has each object that the resources
/// and the content streams reach, and each stream keeps its encoded data.
/// The page has no annotations. A page or a page tree node that the
/// resources reach becomes `null`, so the file has no other page. An object
/// that does not parse also becomes `null`.
///
/// The reader limits of [`crate::read_pdf`] apply, and the file is at most
/// the output size limit of `context`.
///
/// # Errors
///
/// [`weavon_core::Error::Parse`] for input that is not PDF, for an
/// encrypted file that the empty password does not open, for encrypted
/// stream data that is not valid, and for input above the reader limits.
/// [`weavon_core::Error::Pdf`] for a page number that the file does not
/// have, and for a file above the output size limit.
/// [`weavon_core::Error::Cancelled`] or [`weavon_core::Error::Timeout`] when
/// the cancel token or the deadline of `context` stops the copy.
pub fn copy_pdf_page(bytes: &[u8], page_number: usize, context: &Context) -> Result<Vec<u8>> {
    let mut document = Document::open(bytes, context, &Password::default())?;
    let pages = document.pages()?;
    let Some(page) = page_number
        .checked_sub(1)
        .and_then(|index| pages.get(index))
    else {
        return Err(pdf_err(weavon_ast::join_text!(
            "The PDF file has no page ",
            page_number,
            "."
        ))
        .into());
    };
    let max = usize::try_from(context.limits.max_output_size).unwrap_or(usize::MAX);
    let mut file = PageFile::default();
    file.out.extend_from_slice(b"%PDF-");
    file.out.extend_from_slice(version(bytes));
    file.out.extend_from_slice(b"\n%\xE2\xE3\xCF\xD3\n");
    file.begin();
    let _ = write!(
        file.out,
        "<</Type/Catalog/Pages {PAGE_TREE} 0 R>>\nendobj\n"
    );
    file.begin();
    let _ = write!(
        file.out,
        "<</Type/Pages/Kids[{PAGE} 0 R]/Count 1>>\nendobj\n"
    );
    file.begin();
    let _ = write!(file.out, "<</Type/Page/Parent {PAGE_TREE} 0 R");
    file.rectangle("MediaBox", page.media_box);
    if let Some(crop_box) = page.crop_box {
        file.rectangle("CropBox", crop_box);
    }
    if page.rotate != 0 {
        file.entry("Rotate", &Object::Int(page.rotate));
    }
    file.entry("Resources", &Object::Dict(page.resources.clone()));
    for key in ["Contents", "Group", "UserUnit"] {
        if let Some(value) = page.dict.get(key) {
            file.entry(key, value);
        }
    }
    file.out.extend_from_slice(b">>\nendobj\n");
    let mut next = 0;
    while let Some(&id) = file.input_ids.get(next) {
        next += 1;
        document.check_deadline()?;
        file.begin();
        match document.get(id).unwrap_or(Object::Null) {
            Object::Stream(stream) => {
                let filters = document.stream_filters(&stream.dict)?;
                let Some(data) = document.decrypted(&stream, filters.crypt.as_deref())? else {
                    return Err(parse_error(weavon_ast::join_text!(
                        "object ",
                        id,
                        " has encrypted stream data that is not valid"
                    ))
                    .into());
                };
                // The copy is not encrypted, so it has no `/Crypt` filter.
                let decrypted = filters.crypt.is_some();
                file.out.extend_from_slice(b"<<");
                for (key, value) in stream.dict.iter() {
                    match key.as_str() {
                        "Length" => {}
                        "Filter" | "DecodeParms" | "DP" if decrypted => {}
                        _ => file.entry(key, value),
                    }
                }
                if decrypted && !filters.names.is_empty() {
                    file.out.extend_from_slice(b"/Filter[");
                    for name in &filters.names {
                        file.name(name);
                    }
                    file.out.extend_from_slice(b"]/DecodeParms[");
                    let mut parms = filters.parms.into_iter();
                    for _ in &filters.names {
                        let parms = parms.next().flatten();
                        file.object(
                            &parms.map_or(Object::Null, |parms| Object::Dict(parms.into())),
                        );
                        file.out.push(b' ');
                    }
                    file.out.push(b']');
                }
                file.entry("Length", &Object::Int(data.len() as i64));
                file.out.extend_from_slice(b">>\nstream\n");
                file.out.extend_from_slice(&data);
                file.out.extend_from_slice(b"\nendstream");
            }
            Object::Dict(dict) if is_page_tree_node(&dict) => file.object(&Object::Null),
            object => file.object(&object),
        }
        file.out.extend_from_slice(b"\nendobj\n");
        if file.out.len() > max {
            return Err(pdf_err(weavon_ast::join_text!(
                "The one-page PDF file exceeds ",
                max,
                " bytes."
            ))
            .into());
        }
    }
    let start = file.out.len();
    let size = file.offsets.len() + 1;
    let _ = write!(file.out, "xref\n0 {size}\n0000000000 65535 f \n");
    for offset in &file.offsets {
        let _ = writeln!(file.out, "{offset:010} 00000 n ");
    }
    let _ = write!(
        file.out,
        "trailer\n<</Size {size}/Root {CATALOG} 0 R>>\nstartxref\n{start}\n%%EOF\n"
    );
    Ok(file.out)
}

pub(super) fn check_streams(
    document: &mut Document<'_>,
    page: &Page,
    checked: &mut HashSet<u32>,
) -> crate::PdfResult<()> {
    fn collect(object: &Object, checked: &mut HashSet<u32>, ids: &mut Vec<u32>) {
        match object {
            Object::Ref(id, _) if checked.insert(*id) => ids.push(*id),
            Object::Array(items) => {
                for item in items.iter() {
                    collect(item, checked, ids);
                }
            }
            Object::Dict(dict) => {
                for value in dict.values() {
                    collect(value, checked, ids);
                }
            }
            _ => {}
        }
    }

    let mut ids = Vec::new();
    collect(&Object::Dict(page.resources.clone()), checked, &mut ids);
    for key in ["Contents", "Group", "UserUnit"] {
        if let Some(value) = page.dict.get(key) {
            collect(value, checked, &mut ids);
        }
    }
    let mut next = 0;
    while let Some(&id) = ids.get(next) {
        next += 1;
        document.check_deadline()?;
        match document.get(id).unwrap_or(Object::Null) {
            Object::Stream(stream) => {
                if document.encoded_stream_bytes(&stream)?.is_none() {
                    return Err(parse_error(format!(
                        "object {id} has encrypted stream data that is not valid"
                    )));
                }
                for (key, value) in stream.dict.iter() {
                    if key != "Length" {
                        collect(value, checked, &mut ids);
                    }
                }
            }
            Object::Dict(dict) if is_page_tree_node(&dict) => {}
            value => collect(&value, checked, &mut ids),
        }
    }
    Ok(())
}

fn version(bytes: &[u8]) -> &[u8] {
    find(&bytes[..bytes.len().min(1024)], b"%PDF-", 0)
        .and_then(|at| bytes.get(at + 5..at + 8))
        .filter(|v| v[0].is_ascii_digit() && v[1] == b'.' && v[2].is_ascii_digit())
        .unwrap_or(b"1.7")
}

fn is_page_tree_node(dict: &Dict) -> bool {
    matches!(
        dict.get("Type").and_then(Object::as_name),
        Some("Page" | "Pages")
    )
}

#[derive(Default)]
struct PageFile {
    out: Vec<u8>,
    offsets: Vec<usize>,
    new_ids: crate::U32Map<u32>,
    input_ids: Vec<u32>,
}

impl PageFile {
    fn begin(&mut self) {
        self.offsets.push(self.out.len());
        let _ = writeln!(self.out, "{} 0 obj", self.offsets.len());
    }

    fn entry(&mut self, key: &str, value: &Object) {
        self.name(key);
        self.out.push(b' ');
        self.object(value);
    }

    fn rectangle(&mut self, key: &str, rectangle: [f64; 4]) {
        let items: Vec<Object> = rectangle.into_iter().map(Object::Real).collect();
        self.entry(key, &Object::Array(items.into()));
    }

    fn name(&mut self, name: &str) {
        self.out.push(b'/');
        for &byte in name.as_bytes() {
            if byte.is_ascii_graphic() && !b"#%()/<>[]{}".contains(&byte) {
                self.out.push(byte);
            } else {
                let _ = write!(self.out, "#{byte:02X}");
            }
        }
    }

    /// A stream is always an indirect object, so a stream here becomes `null`.
    fn object(&mut self, object: &Object) {
        match object {
            Object::Null | Object::Stream(_) => self.out.extend_from_slice(b"null"),
            Object::Bool(value) => {
                let _ = write!(self.out, "{value}");
            }
            Object::Int(value) => {
                let _ = write!(self.out, "{value}");
            }
            Object::Real(value) => {
                let _ = write!(self.out, "{}", if value.is_finite() { *value } else { 0.0 });
            }
            Object::Name(name) => self.name(name),
            Object::Str(bytes) => {
                self.out.push(b'<');
                for byte in bytes.iter() {
                    let _ = write!(self.out, "{byte:02X}");
                }
                self.out.push(b'>');
            }
            Object::Array(items) => {
                self.out.push(b'[');
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        self.out.push(b' ');
                    }
                    self.object(item);
                }
                self.out.push(b']');
            }
            Object::Dict(dict) => {
                self.out.extend_from_slice(b"<<");
                for (key, value) in dict.iter() {
                    self.entry(key, value);
                }
                self.out.extend_from_slice(b">>");
            }
            Object::Ref(id, _) => {
                let new = match self.new_ids.get(id) {
                    Some(&new) => new,
                    None => {
                        let new = PAGE + 1 + self.input_ids.len() as u32;
                        self.new_ids.insert(*id, new);
                        self.input_ids.push(*id);
                        new
                    }
                };
                let _ = write!(self.out, "{new} 0 R");
            }
        }
    }
}
