use super::*;

/// Writes an image object and its soft mask.
pub(super) fn write_image(
    file: &mut PdfFile,
    image: &Image,
    id: u32,
    alpha_id: Option<u32>,
) -> Result<()> {
    let size = weavon_ast::join_text!(
        " /Type /XObject /Subtype /Image /Width ",
        image.width,
        " /Height ",
        image.height
    );
    let mut entries = format!(
        "{size} /ColorSpace /{} /BitsPerComponent 8",
        image.color.name()
    );
    entries.push_str(match image.filter {
        Filter::Dct => " /Filter /DCTDecode",
        Filter::Flate => " /Filter /FlateDecode",
    });
    if image.inverted {
        entries.push_str(" /Decode [1 0 1 0 1 0 1 0]");
    }
    if let Some(alpha_id) = alpha_id {
        let _ = write!(entries, " /SMask {alpha_id} 0 R");
    }
    file.stream(id, &entries, &image.data)?;
    if let (Some(alpha_id), Some(alpha)) = (alpha_id, &image.alpha) {
        file.stream_fmt(
            alpha_id,
            format_args!("{size} /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode"),
            alpha,
        )?;
    }
    Ok(())
}

/// Writes a form XObject. Its matrix maps the form to the unit square, as
/// an image, so one drawing operator places both.
pub(super) fn write_form(
    file: &mut PdfFile,
    form: &Form,
    id: u32,
    resources: u32,
    font_entries: &str,
    maps: &GlyphMaps,
) -> Result<()> {
    match form {
        Form::Vector {
            ops,
            width,
            height,
            gstates,
        } => {
            let (w, h) = (width.max(0.01), height.max(0.01));
            let res_ref = if gstates.is_empty() {
                weavon_ast::join_text!(resources, " 0 R")
            } else {
                let mut gs_dict = String::new();
                for gs in gstates {
                    let _ = write!(
                        gs_dict,
                        " /{} << /Type /ExtGState /ca {} /CA {} >>",
                        gs.name,
                        Real(f64::from(gs.fill_alpha)),
                        Real(f64::from(gs.stroke_alpha))
                    );
                }
                weavon_ast::join_text!(
                    "<< /Font <<",
                    font_entries,
                    " >> /ExtGState <<",
                    gs_dict,
                    " >> /ProcSet [/PDF /Text] >>"
                )
            };
            file.flate_stream_fmt(
                id,
                format_args!(
                    " /Type /XObject /Subtype /Form /BBox [0 0 {} {}] /Matrix [{} 0 0 {} 0 0] /Resources {res_ref}",
                    Num(w),
                    Num(h),
                    Real(1.0 / w),
                    Real(1.0 / h)
                ),
                remap_glyphs(ops, maps).as_bytes(),
            )
        }
        Form::Page(page) => write_page_form(file, page, id),
        Form::Svg { .. } => file.flate_stream_fmt(
            id,
            format_args!(
                " /Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources {resources} 0 R"
            ),
            b"",
        ),
    }
}

/// Writes an imported PDF's copied objects once and emits each of its pages
/// as a standalone `/Page` object, preserving `/Annots`, `/Group`, and `/UserUnit`.
/// When stamped with watermark/Bates overlays, wraps the imported page's content
/// stream inside an isolated Form XObject so unbalanced `q`/`Q` or graphics state
/// mutations in the imported page can never corrupt the stamps.
#[expect(
    clippy::too_many_arguments,
    reason = "imported page emission coordinates document objects, stamps, and global page indexing"
)]
pub(super) fn write_imported_document(
    file: &mut PdfFile,
    doc: &ImportedDocument,
    doc_page_ids: &[(u32, u32)],
    pages_parent: u32,
    font_entries: &str,
    watermark_gs_id: Option<u32>,
    maps: &GlyphMaps,
    overlays: &[String],
    global_page_idx: &mut usize,
    context: &Context,
) -> Result<()> {
    let imported_page_obj_ids: Vec<u32> = doc_page_ids.iter().map(|(id, _)| *id).collect();
    let obj_ids: Vec<u32> = doc.objects.iter().map(|_| file.alloc()).collect();
    for (object, &object_id) in doc.objects.iter().zip(&obj_ids) {
        context.check_deadline()?;
        file.begin(object_id);
        match &object.stream {
            Some(data) => {
                let dict = doc.serialize_dict(
                    &object.value,
                    &obj_ids,
                    &imported_page_obj_ids,
                    Some(data.len()),
                );
                file.buf.extend(dict.as_bytes());
                file.buf.extend(b"\nstream\n");
                file.buf.extend(data);
                file.buf.extend(b"\nendstream");
            }
            None => file.buf.extend(
                doc.serialize(&object.value, &obj_ids, &imported_page_obj_ids)
                    .as_bytes(),
            ),
        }
        file.end()?;
    }

    for (page, &(page_id, content_id)) in doc.pages.iter().zip(doc_page_ids) {
        context.check_deadline()?;
        let overlay = overlays
            .get(*global_page_idx)
            .map(String::as_str)
            .unwrap_or("");
        *global_page_idx += 1;

        let imported_resources = doc.serialize(&page.resources, &obj_ids, &imported_page_obj_ids);
        let [mx1, my1, mx2, my2] = page.media_box;
        let resources_str = if overlay.is_empty() {
            file.flate_stream(content_id, "", &page.content)?;
            imported_resources
        } else {
            // Wrap imported page content in a Form XObject so its graphics state and
            // resource namespace are completely isolated from our watermark/Bates stamps.
            let form_id = file.alloc();
            let [bx1, by1, bx2, by2] = match page.crop_box {
                Some([cx1, cy1, cx2, cy2]) => {
                    [mx1.min(cx1), my1.min(cy1), mx2.max(cx2), my2.max(cy2)]
                }
                None => [mx1, my1, mx2, my2],
            };
            file.flate_stream(
                form_id,
                &format!(
                    " /Type /XObject /Subtype /Form /BBox [{} {} {} {}] /Resources {imported_resources}",
                    Num(bx1),
                    Num(by1),
                    Num(bx2),
                    Num(by2),
                ),
                &page.content,
            )?;

            let remapped = remap_glyphs(overlay, maps);
            let mut content = String::with_capacity(remapped.len() + 32);
            content.push_str("q\n/WvnImpPage Do\nQ\n");
            content.push_str(&remapped);
            file.flate_stream(content_id, "", content.as_bytes())?;

            let gs_entry = watermark_gs_id.map_or(String::new(), |gs_id| {
                weavon_ast::join_text!(" /ExtGState << /", WATERMARK_GS_NAME, " ", gs_id, " 0 R >>")
            });
            format!(
                "<< /XObject << /WvnImpPage {form_id} 0 R >> /Font <<{font_entries} >>{gs_entry} /ProcSet [/PDF /Text /ImageB /ImageC /ImageI] >>"
            )
        };

        let media_box = format!("[{} {} {} {}]", Num(mx1), Num(my1), Num(mx2), Num(my2));
        let crop_box = page.crop_box.map_or(String::new(), |[cx1, cy1, cx2, cy2]| {
            format!(
                " /CropBox [{} {} {} {}]",
                Num(cx1),
                Num(cy1),
                Num(cx2),
                Num(cy2)
            )
        });
        let rotate = page
            .rotate
            .filter(|&angle| angle != 0)
            .map_or(String::new(), |angle| {
                weavon_ast::join_text!(" /Rotate ", angle)
            });
        let annots = page.annots.as_ref().map_or(String::new(), |obj| {
            weavon_ast::join_text!(
                " /Annots ",
                doc.serialize(obj, &obj_ids, &imported_page_obj_ids),
                " /Tabs /S"
            )
        });
        let group = page.group.as_ref().map_or(String::new(), |obj| {
            weavon_ast::join_text!(
                " /Group ",
                doc.serialize(obj, &obj_ids, &imported_page_obj_ids)
            )
        });
        let user_unit = page.user_unit.map_or(String::new(), |u| {
            weavon_ast::join_text!(" /UserUnit ", Real(u))
        });
        file.object_fmt(
            page_id,
            format_args!(
                "<< /Type /Page /Parent {pages_parent} 0 R /MediaBox {media_box}{crop_box}{rotate}{user_unit}{group}{annots} /Resources {resources_str} /Contents {content_id} 0 R >>"
            ),
        )?;
    }
    Ok(())
}

/// Writes an imported page as a form XObject with its objects.
pub(super) fn write_page_form(file: &mut PdfFile, page: &ImportedPage, id: u32) -> Result<()> {
    let ids: Vec<u32> = page.objects.iter().map(|_| file.alloc()).collect();
    for (object, &object_id) in page.objects.iter().zip(&ids) {
        file.begin(object_id);
        match &object.stream {
            Some(data) => {
                let dict = page.serialize_dict(&object.value, &ids, Some(data.len()));
                file.buf.extend(dict.as_bytes());
                file.buf.extend(b"\nstream\n");
                file.buf.extend(data);
                file.buf.extend(b"\nendstream");
            }
            None => file
                .buf
                .extend(page.serialize(&object.value, &ids).as_bytes()),
        }
        file.end()?;
    }
    let [x1, y1, x2, y2] = page.bbox;
    let (w, h) = ((x2 - x1).max(0.01), (y2 - y1).max(0.01));
    file.flate_stream(
        id,
        &format!(
            " /Type /XObject /Subtype /Form /BBox [{} {} {} {}] /Matrix [{} 0 0 {} {} {}] /Resources {}",
            Num(x1),
            Num(y1),
            Num(x2),
            Num(y2),
            Real(1.0 / w),
            Real(1.0 / h),
            Real(-x1 / w),
            Real(-y1 / h),
            page.serialize(&page.resources, &ids)
        ),
        &page.content,
    )
}
