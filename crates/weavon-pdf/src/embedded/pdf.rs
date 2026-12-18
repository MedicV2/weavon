//! The PDF 1.7 file structure: objects, streams, the cross-reference table
//! and the trailer.
//!
//! The page content streams are compressed with zlib (`/FlateDecode`). The
//! compression depends on the input bytes only, so the output stays
//! reproducible. The XMP metadata stream stays uncompressed, as PDF/UA
//! and PDF/A expect.
//!
//! Each font is a `Type0` font with the `Identity-H` encoding, the `/W`
//! widths and a `/ToUnicode` CMap. A TrueType font embeds as a subset
//! (`/FontFile2`) of a `CIDFontType2` font with `/CIDToGIDMap /Identity`.
//! A CFF or CFF2 font embeds as a CID-keyed CFF subset (`/FontFile3` with
//! `/Subtype /CIDFontType0C`) of a `CIDFontType0` font, where the CID of
//! each glyph is its subset glyph ID. The layout writes the glyph IDs of
//! the full fonts; the writer maps them to the subset glyph IDs. A PDF/A
//! file has the sRGB output intent and the `pdfaid` XMP properties.

use std::fmt::{self, Write as _};
use std::sync::Arc;
use weavon_ast::SortCold as _;

use weavon_core::shared::{civil_date, sha256_parts};
use weavon_core::{Context, Diagnostic};

use crate::{PdfResult as Result, pdf_err};
use weavon_data::fonts::srgb_v2_icc;
use weavon_font::{
    CidSystemInfo, FaceData, FontError, GidMap, GlyphId, SubsetFormat, subset, to_unicode_cmap,
};

use super::DocInfo;
use super::font::{Face, Fonts};
use super::image::{Filter, Form, Image, deflate};
use super::layout::{Action, Outline, Rendered};
use super::page_import::{ImportedDocument, ImportedPage};
use super::tags::AnnotRef;
pub(crate) use weavon_data::push_u64;

mod fonts;
mod metadata;
mod syntax;
mod xobjects;

#[cfg(test)]
use fonts::cid_system_info;
use fonts::{GlyphMaps, WrittenFonts, write_fonts};
pub(super) use fonts::{remap_glyphs, unusable_face};
#[cfg(test)]
use metadata::xml_escape;
use metadata::{Real, language_tag, write_outlines, xmp};
pub(super) use syntax::{Num, pdf_date, push_literal, text_string};
pub(crate) use syntax::{
    cat_u, cat_u2, cat_us, cat2, cat3, concat_parts, push_hex_u16, push_i64, push_num, push_parts,
    push_pdf_op, push_pdf_op_sp, push_pdf_op_with, push_rect,
};
use syntax::{date_parts, uri_string};
use xobjects::{write_form, write_image, write_imported_document};

/// External PDF documents to prepend before and append after the body pages.
#[derive(Default)]
pub(super) struct AssemblyDocs {
    pub(super) prepend: Vec<ImportedDocument>,
    pub(super) append: Vec<ImportedDocument>,
}

/// Per-page watermark and Bates stamp overlay content streams in global page
/// order (prepended pages, then body pages, then appended pages).
#[derive(Default)]
pub(super) struct PageStamps {
    /// One overlay content stream per global page (empty string if unstamped).
    pub(super) overlays: Vec<String>,
    /// Whether any overlay references the translucent watermark graphics state `/WvnWmGs`.
    pub(super) has_watermark: bool,
}

/// The ExtGState resource name used for translucent diagonal watermarks.
pub(super) const WATERMARK_GS_NAME: &str = "WvnWmGs";

/// The standards that the file claims.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Profile {
    /// The PDF/A-2 conformance level: `B` or `U`.
    pub(super) archive: Option<char>,
    /// PDF/UA-1.
    pub(super) ua: bool,
}

/// The time and the identity seed of one file.
pub(super) struct Stamp {
    /// The seconds since 1970-01-01 00:00:00 UTC.
    pub(super) seconds: i64,
    /// Extra bytes for the file identifier. With `SOURCE_DATE_EPOCH`, the
    /// salt is the epoch seconds, so the identifier is the same on each run.
    /// Without it, the salt is the current time with nanoseconds.
    pub(super) salt: Vec<u8>,
}

/// A PDF file in progress.
struct PdfFile {
    buf: Vec<u8>,
    offsets: Vec<Option<usize>>,
    limit: u64,
}

impl PdfFile {
    fn new(limit: u64) -> Self {
        PdfFile {
            buf: b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec(),
            offsets: Vec::new(),
            limit,
        }
    }

    /// Reserves the next object number.
    fn alloc(&mut self) -> u32 {
        self.offsets.push(None);
        self.offsets.len() as u32
    }

    #[inline(never)]
    fn begin(&mut self, id: u32) {
        if let Some(slot) = self.offsets.get_mut((id as usize).saturating_sub(1)) {
            *slot = Some(self.buf.len());
        }
        let _ = std::io::Write::write_fmt(&mut self.buf, format_args!("{id} 0 obj\n"));
    }

    #[inline(never)]
    fn end(&mut self) -> Result<()> {
        self.buf.extend_from_slice(b"\nendobj\n");
        self.check()
    }

    #[inline(never)]
    fn check(&self) -> Result<()> {
        if self.buf.len() as u64 > self.limit {
            return Err(pdf_err(weavon_ast::join_text!(
                "The PDF output exceeds ",
                self.limit,
                " bytes."
            )));
        }
        Ok(())
    }

    #[inline(never)]
    fn object(&mut self, id: u32, body: &str) -> Result<()> {
        self.begin(id);
        self.buf.extend_from_slice(body.as_bytes());
        self.end()
    }

    #[inline(never)]
    fn object_fmt(&mut self, id: u32, args: fmt::Arguments<'_>) -> Result<()> {
        self.begin(id);
        let _ = std::io::Write::write_fmt(&mut self.buf, args);
        self.end()
    }

    /// Writes a stream object. `entries` are more dictionary entries, each
    /// with a leading space.
    #[inline(never)]
    fn stream(&mut self, id: u32, entries: &str, data: &[u8]) -> Result<()> {
        self.stream_fmt(id, format_args!("{entries}"), data)
    }

    #[inline(never)]
    fn stream_fmt(&mut self, id: u32, entries: fmt::Arguments<'_>, data: &[u8]) -> Result<()> {
        self.begin(id);
        let _ = std::io::Write::write_fmt(
            &mut self.buf,
            format_args!("<< /Length {}{entries} >>\nstream\n", data.len()),
        );
        self.buf.extend_from_slice(data);
        self.buf.extend_from_slice(b"\nendstream");
        self.end()
    }

    /// Writes a stream object with the data compressed by zlib.
    #[inline(never)]
    fn flate_stream(&mut self, id: u32, entries: &str, data: &[u8]) -> Result<()> {
        self.flate_stream_fmt(id, format_args!("{entries}"), data)
    }

    #[inline(never)]
    fn flate_stream_fmt(
        &mut self,
        id: u32,
        entries: fmt::Arguments<'_>,
        data: &[u8],
    ) -> Result<()> {
        let compressed = deflate(data).map_err(|error| {
            pdf_err(weavon_ast::join_text!(
                "The stream compression failed: ",
                error
            ))
        })?;
        self.stream_fmt(
            id,
            format_args!(" /Filter /FlateDecode{entries}"),
            &compressed,
        )
    }

    fn finish(mut self, root: u32, info: u32, salt: &[u8]) -> Result<Vec<u8>> {
        let mut id = String::with_capacity(32);
        for &byte in &sha256_parts(&[&self.buf, salt])[..16] {
            let _ = write!(id, "{byte:02x}");
        }
        let start = self.buf.len();
        let size = self.offsets.len() + 1;
        let _ = std::io::Write::write_fmt(
            &mut self.buf,
            format_args!("xref\n0 {size}\n0000000000 65535 f \n"),
        );
        for offset in &self.offsets {
            let offset = offset
                .ok_or_else(|| pdf_err("The embedded PDF engine left an object unwritten."))?;
            let _ =
                std::io::Write::write_fmt(&mut self.buf, format_args!("{offset:010} 00000 n \n"));
        }
        let _ = std::io::Write::write_fmt(
            &mut self.buf,
            format_args!(
                "trailer\n<< /Size {size} /Root {root} 0 R /Info {info} 0 R /ID [<{id}> <{id}>] >>\nstartxref\n{start}\n%%EOF\n"
            ),
        );
        self.check()?;
        Ok(self.buf)
    }
}

/// Writes the pages, the links, the outline, the images, the structure
/// tree and the metadata as a PDF file.
pub(super) fn assemble(
    rendered: &Rendered,
    info: &DocInfo,
    stamp: &Stamp,
    profile: Profile,
    attachments: &AssemblyDocs,
    stamps: &PageStamps,
    context: &mut Context,
) -> Result<Vec<u8>> {
    let has_attachments = !attachments.prepend.is_empty() || !attachments.append.is_empty();
    check_attachments(profile, attachments, has_attachments, context)?;

    let mut file = PdfFile::new(context.limits.max_output_size);
    let ids = ObjectIds::allocate(&mut file, rendered, attachments, stamps);
    let ObjectIds {
        catalog,
        pages,
        info: info_id,
        resources,
        watermark_gs: watermark_gs_id,
        outline_root,
        metadata,
        ..
    } = ids;
    let page_ids = &ids.body_pages;
    let image_ids = &ids.images;

    if let Some(gs_id) = watermark_gs_id {
        file.object(gs_id, "<< /Type /ExtGState /ca 0.16 /CA 0.16 >>")?;
    }

    let fonts = write_fonts(&mut file, &rendered.fonts, context)?;
    let WrittenFonts {
        entries: font_entries,
        maps,
    } = &fonts;
    let mut resource_dict = weavon_ast::join_text!("<< /Font <<", font_entries, " >>");
    if let Some(gs_id) = watermark_gs_id {
        let _ = write!(
            resource_dict,
            " /ExtGState << /{WATERMARK_GS_NAME} {gs_id} 0 R >>"
        );
    }
    if image_ids.is_empty() {
        resource_dict.push_str(" /ProcSet [/PDF /Text] >>");
    } else {
        resource_dict.push_str(" /XObject <<");
        for (index, (id, _)) in image_ids.iter().enumerate() {
            let _ = write!(resource_dict, " /Im{} {id} 0 R", index + 1);
        }
        resource_dict.push_str(" >> /ProcSet [/PDF /Text /ImageB /ImageC] >>");
    }
    file.object(resources, &resource_dict)?;

    for (image, &(id, alpha_id)) in rendered.images.iter().zip(image_ids) {
        context.check_deadline()?;
        match &image.form {
            Some(form) => write_form(&mut file, form, id, resources, font_entries, maps)?,
            None => write_image(&mut file, image, id, alpha_id)?,
        }
    }

    let dest = |page: usize, x: f64, y: f64| {
        let page_id = page_ids.get(page).map_or(0, |p| p.0);
        format!("[{page_id} 0 R /XYZ {} {} null]", Num(x), Num(y))
    };

    let annot_refs = write_annots(&mut file, rendered, &ids.annots, &dest)?;

    write_page_tree(
        &mut file,
        rendered,
        attachments,
        &ids,
        &fonts,
        stamps,
        context,
    )?;

    if let Some(root) = outline_root {
        write_outlines(
            &mut file,
            root,
            &ids.outlines,
            &rendered.outlines,
            &dest,
            context,
        )?;
    }

    context.check_deadline()?;
    let page_objects: Vec<u32> = page_ids.iter().map(|(id, _)| *id).collect();
    let tree = rendered.tree.objects(
        &mut || file.alloc(),
        &page_objects,
        &annot_refs,
        &text_string,
    );
    for (id, body) in &tree.objects {
        file.object(*id, body)?;
    }

    let date = pdf_date(stamp.seconds);
    let mut info_dict = String::from("<<");
    if let Some(title) = &info.title {
        let _ = write!(info_dict, " /Title {}", text_string(title));
    }
    if !info.authors.is_empty() {
        let _ = write!(
            info_dict,
            " /Author {}",
            text_string(&info.authors.join(", "))
        );
    }
    let _ = write!(
        info_dict,
        " /Creator (Weavon) /Producer (Weavon Embedded PDF Engine) /CreationDate ({date}) /ModDate ({date}) >>"
    );
    file.object(info_id, &info_dict)?;

    let lang_code = language_tag(&info.lang);
    file.stream(
        metadata,
        " /Type /Metadata /Subtype /XML",
        xmp(info, &lang_code, stamp.seconds, profile).as_bytes(),
    )?;
    let intents = match profile.archive {
        Some(_) => {
            let icc = srgb_v2_icc();
            if icc.is_empty() {
                return Err(pdf_err("The sRGB color profile for PDF/A is missing."));
            }
            let id = file.alloc();
            file.flate_stream(id, " /N 3", icc)?;
            format!(
                " /OutputIntents [<< /Type /OutputIntent /S /GTS_PDFA1 /OutputConditionIdentifier (sRGB) /RegistryName (http://www.color.org) /Info (sRGB IEC61966-2.1) /DestOutputProfile {id} 0 R >>]"
            )
        }
        None => String::new(),
    };

    let names = if rendered.named_dests.is_empty() {
        String::new()
    } else {
        let dests_id = file.alloc();
        let mut body = String::from("<< /Names [");
        for (name, page, x, y) in &rendered.named_dests {
            if *page < page_ids.len() {
                body.push(' ');
                push_literal(&mut body, name.as_bytes());
                let _ = write!(body, " {}", dest(*page, *x, *y));
            }
        }
        body.push_str(" ] >>");
        file.object(dests_id, &body)?;
        weavon_ast::join_text!(" /Names << /Dests ", dests_id, " 0 R >>")
    };
    let mut lang = String::new();
    push_literal(&mut lang, lang_code.as_bytes());
    let outlines = outline_root.map_or(String::new(), |root| {
        weavon_ast::join_text!(" /Outlines ", root, " 0 R /PageMode /UseOutlines")
    });
    let mark_info = if has_attachments && !profile.ua {
        ""
    } else {
        " /MarkInfo << /Marked true >>"
    };
    file.object_fmt(
        catalog,
        format_args!(
            "<< /Type /Catalog /Pages {pages} 0 R{outlines}{names} /Lang {lang} /ViewerPreferences << /DisplayDocTitle true >>{mark_info} /StructTreeRoot {} 0 R /Metadata {metadata} 0 R{intents} >>",
            tree.root
        ),
    )?;
    file.finish(catalog, info_id, &stamp.salt)
}

fn check_attachments(
    profile: Profile,
    attachments: &AssemblyDocs,
    has_attachments: bool,
    context: &mut Context,
) -> Result<()> {
    if profile.ua && has_attachments {
        return Err(pdf_err(
            "PDF/UA-1 cannot be combined with prepended or appended PDFs because imported pages cannot preserve full /StructTreeRoot and /ParentTree remapping.",
        ));
    }
    if profile.archive.is_some() {
        for (kind, list) in [
            ("prepended", &attachments.prepend),
            ("appended", &attachments.append),
        ] {
            for (idx, doc) in list.iter().enumerate() {
                if doc.uses_device_cmyk() {
                    let message = format!(
                        "Cannot assemble {kind} PDF #{} under PDF/A-2: it uses DeviceCMYK color space, which is incompatible with the emitted sRGB OutputIntent.",
                        idx + 1
                    );
                    context.emit_diagnostic(Diagnostic::error(
                        "E_PDF_PDFA_CMYK_ATTACHMENT",
                        message.clone(),
                    ));
                    return Err(pdf_err(message));
                }
            }
        }
    }
    Ok(())
}

struct ObjectIds {
    catalog: u32,
    pages: u32,
    info: u32,
    resources: u32,
    watermark_gs: Option<u32>,
    prepend_pages: Vec<Vec<(u32, u32)>>,
    body_pages: Vec<(u32, u32)>,
    append_pages: Vec<Vec<(u32, u32)>>,
    annots: Vec<u32>,
    outline_root: Option<u32>,
    outlines: Vec<u32>,
    images: Vec<(u32, Option<u32>)>,
    metadata: u32,
}

impl ObjectIds {
    fn allocate(
        file: &mut PdfFile,
        rendered: &Rendered,
        attachments: &AssemblyDocs,
        stamps: &PageStamps,
    ) -> Self {
        let catalog = file.alloc();
        let pages = file.alloc();
        let info_id = file.alloc();
        let resources = file.alloc();
        let watermark_gs_id = stamps.has_watermark.then(|| file.alloc());
        let prepend_page_ids: Vec<Vec<(u32, u32)>> = attachments
            .prepend
            .iter()
            .map(|doc| {
                doc.pages
                    .iter()
                    .map(|_| (file.alloc(), file.alloc()))
                    .collect()
            })
            .collect();
        let page_ids: Vec<(u32, u32)> = rendered
            .pages
            .iter()
            .map(|_| (file.alloc(), file.alloc()))
            .collect();
        let append_page_ids: Vec<Vec<(u32, u32)>> = attachments
            .append
            .iter()
            .map(|doc| {
                doc.pages
                    .iter()
                    .map(|_| (file.alloc(), file.alloc()))
                    .collect()
            })
            .collect();
        let annot_ids: Vec<u32> = rendered.annots.iter().map(|_| file.alloc()).collect();
        let outline_root = (!rendered.outlines.is_empty()).then(|| file.alloc());
        let outline_ids: Vec<u32> = rendered.outlines.iter().map(|_| file.alloc()).collect();
        let image_ids: Vec<(u32, Option<u32>)> = rendered
            .images
            .iter()
            .map(|image| (file.alloc(), image.alpha.as_ref().map(|_| file.alloc())))
            .collect();
        let metadata = file.alloc();
        Self {
            catalog,
            pages,
            info: info_id,
            resources,
            watermark_gs: watermark_gs_id,
            prepend_pages: prepend_page_ids,
            body_pages: page_ids,
            append_pages: append_page_ids,
            annots: annot_ids,
            outline_root,
            outlines: outline_ids,
            images: image_ids,
            metadata,
        }
    }
}

fn write_annots(
    file: &mut PdfFile,
    rendered: &Rendered,
    annot_ids: &[u32],
    dest: &dyn Fn(usize, f64, f64) -> String,
) -> Result<Vec<Option<AnnotRef>>> {
    // Each tagged annotation gets a parent tree key after the page keys.
    let page_count = rendered.pages.len();
    let mut annot_refs: Vec<Option<AnnotRef>> = Vec::with_capacity(rendered.annots.len());
    let mut next_key = page_count;
    for (annot, &id) in rendered.annots.iter().zip(annot_ids) {
        let tagged = annot.elem.map(|_| {
            next_key += 1;
            AnnotRef {
                obj: id,
                page: annot.page,
                key: next_key - 1,
            }
        });
        let [x1, y1, x2, y2] = annot.rect;
        let target = match &annot.action {
            Action::Uri(uri) => {
                weavon_ast::join_text!("/A << /S /URI /URI ", uri_string(uri), " >>")
            }
            Action::Dest { page, x, y } => weavon_ast::join_text!("/Dest ", dest(*page, *x, *y)),
        };
        let contents_text = if annot.contents.is_empty() {
            match &annot.action {
                Action::Uri(uri) if !uri.is_empty() => uri.as_str(),
                _ => "Link",
            }
        } else {
            annot.contents.as_str()
        };
        let contents = weavon_ast::join_text!(" /Contents ", text_string(contents_text));
        let parent = tagged.as_ref().map_or(String::new(), |tagged| {
            weavon_ast::join_text!(" /StructParent ", tagged.key)
        });
        file.object_fmt(
            id,
            format_args!(
                "<< /Type /Annot /Subtype /Link /Rect [{} {} {} {}] /Border [0 0 0] {target} /F 4{contents}{parent} >>",
                Num(x1),
                Num(y1),
                Num(x2),
                Num(y2)
            ),
        )?;
        annot_refs.push(tagged);
    }
    Ok(annot_refs)
}

fn write_page_tree(
    file: &mut PdfFile,
    rendered: &Rendered,
    attachments: &AssemblyDocs,
    ids: &ObjectIds,
    fonts: &WrittenFonts,
    stamps: &PageStamps,
    context: &Context,
) -> Result<()> {
    let &ObjectIds {
        pages,
        resources,
        watermark_gs: watermark_gs_id,
        prepend_pages: ref prepend_page_ids,
        body_pages: ref page_ids,
        append_pages: ref append_page_ids,
        annots: ref annot_ids,
        ..
    } = ids;
    let WrittenFonts {
        entries: font_entries,
        maps,
    } = fonts;
    let page_count = rendered.pages.len();
    let mut global_page_idx = 0usize;
    let mut all_page_ids: Vec<u32> = Vec::new();

    for (doc, doc_page_ids) in attachments.prepend.iter().zip(prepend_page_ids) {
        write_imported_document(
            file,
            doc,
            doc_page_ids,
            pages,
            font_entries,
            watermark_gs_id,
            maps,
            &stamps.overlays,
            &mut global_page_idx,
            context,
        )?;
        all_page_ids.extend(doc_page_ids.iter().map(|(id, _)| *id));
    }

    let mut by_page: Vec<Vec<u32>> = vec![Vec::new(); page_count];
    for (annot, &id) in rendered.annots.iter().zip(annot_ids) {
        if let Some(ids) = by_page.get_mut(annot.page) {
            ids.push(id);
        }
    }
    for (index, ((content, &(page_id, content_id)), page_annots)) in rendered
        .pages
        .iter()
        .zip(page_ids)
        .zip(&by_page)
        .enumerate()
    {
        context.check_deadline()?;
        let mut combined = remap_glyphs(content, maps);
        if let Some(overlay) = stamps.overlays.get(global_page_idx)
            && !overlay.is_empty()
        {
            combined.push('\n');
            combined.push_str(&remap_glyphs(overlay, maps));
        }
        global_page_idx += 1;
        file.flate_stream(content_id, "", combined.as_bytes())?;
        let (pw, ph) = rendered
            .page_sizes
            .get(index)
            .copied()
            .unwrap_or((rendered.width, rendered.height));
        let media_box = weavon_ast::join_text!("[0 0 ", Num(pw), " ", Num(ph), "]");
        let mut annots = String::new();
        for id in page_annots {
            let _ = write!(annots, " {id} 0 R");
        }
        let annots = if annots.is_empty() {
            String::new()
        } else {
            weavon_ast::join_text!(" /Annots [", annots, " ]")
        };
        file.object_fmt(
            page_id,
            format_args!(
                "<< /Type /Page /Parent {pages} 0 R /MediaBox {media_box} /Resources {resources} 0 R /Contents {content_id} 0 R{annots} /StructParents {index} /Tabs /S >>"
            ),
        )?;
        all_page_ids.push(page_id);
    }

    for (doc, doc_page_ids) in attachments.append.iter().zip(append_page_ids) {
        write_imported_document(
            file,
            doc,
            doc_page_ids,
            pages,
            font_entries,
            watermark_gs_id,
            maps,
            &stamps.overlays,
            &mut global_page_idx,
            context,
        )?;
        all_page_ids.extend(doc_page_ids.iter().map(|(id, _)| *id));
    }

    let mut kids = String::new();
    for (idx, id) in all_page_ids.iter().enumerate() {
        if idx > 0 {
            kids.push(' ');
        }
        let _ = write!(kids, "{id} 0 R");
    }
    file.object_fmt(
        pages,
        format_args!(
            "<< /Type /Pages /Kids [{kids}] /Count {} >>",
            all_page_ids.len()
        ),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cid_system_info_gives_the_character_collection_of_the_face() {
        assert_eq!(
            cid_system_info(None),
            "<< /Registry (Adobe) /Ordering (Identity) /Supplement 0 >>"
        );
        let japan = CidSystemInfo {
            registry: "Adobe".to_owned(),
            ordering: "Japan1".to_owned(),
            supplement: 6,
        };
        assert_eq!(
            cid_system_info(Some(japan)),
            "<< /Registry (Adobe) /Ordering (Japan1) /Supplement 6 >>"
        );
    }

    #[test]
    fn formats_numbers_dates_and_strings() {
        assert_eq!(Num(12.0).to_string(), "12");
        assert_eq!(Num(12.345).to_string(), "12.35");
        assert_eq!(Num(-0.001).to_string(), "0");
        assert_eq!(Num(0.5).to_string(), "0.5");
        assert_eq!(pdf_date(0), "D:19700101000000Z");
        assert_eq!(pdf_date(1_700_000_000), "D:20231114221320Z");
        assert_eq!(text_string("A\u{e9}"), "<FEFF004100E9>");
        let mut out = String::new();
        push_literal(&mut out, b"a(b)\\c\x97");
        assert_eq!(out, "(a\\(b\\)\\\\c\\227)");
        assert_eq!(uri_string("https://x.org/a b"), "(https://x.org/a%20b)");
    }

    #[test]
    fn remapping_keeps_the_hex_strings_of_dictionaries() {
        let maps: GlyphMaps = vec![(
            "F1".to_owned(),
            GidMap::from([(GlyphId(9), 3), (GlyphId(5), 4)]),
        )];
        let content = "/Artifact <</Type /Pagination /Subtype /Footer>> BDC EMC /P <</MCID 0>> BDC BT /F1 11 Tf <0005> Tj /Span << /ActualText <FEFF2215> >> BDC /F1 11 Tf <0009> Tj EMC ET EMC";
        assert_eq!(
            remap_glyphs(content, &maps),
            "/Artifact <</Type /Pagination /Subtype /Footer>> BDC EMC /P <</MCID 0>> BDC BT /F1 11 Tf <0004> Tj /Span << /ActualText <FEFF2215> >> BDC /F1 11 Tf <0003> Tj EMC ET EMC"
        );
    }

    #[test]
    fn numbers_that_are_not_finite_stay_valid_pdf_syntax() {
        let cases = [
            (f64::INFINITY, "0"),
            (f64::NEG_INFINITY, "0"),
            (f64::NAN, "0"),
            (1e308, "1000000000"),
            (-1e308, "-1000000000"),
            (1e9 + 50.0, "1000000000"),
            (-(1e9 + 50.0), "-1000000000"),
            (-0.001, "0"),
            (12.345, "12.35"),
            (0.5, "0.5"),
        ];
        for (value, expected) in cases {
            assert_eq!(Num(value).to_string(), expected, "Num({value})");
            let mut buf = String::new();
            push_num(&mut buf, value);
            assert_eq!(buf, expected, "push_num({value})");
        }
    }

    #[test]
    fn dates_keep_four_digit_years() {
        assert_eq!(pdf_date(i64::MIN), "D:00000101000000Z");
        assert_eq!(pdf_date(i64::MAX), "D:99991231235959Z");
    }

    #[test]
    fn xml_escape_leaves_out_characters_that_xml_does_not_allow() {
        assert_eq!(
            xml_escape("a\u{FFFE}b\u{FFFF}c\u{1}d\re<&\t\n"),
            "abcde&lt;&amp;\t\n"
        );
    }
}
