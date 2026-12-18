use super::*;

/// The subset glyph ID of each glyph, for each font resource name.
pub(super) type GlyphMaps = Vec<(String, GidMap)>;

/// The PDF objects of one embedded font program.
/// The kind of an embedded font program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Program {
    /// A TrueType font (`/FontFile2`, `CIDFontType2`).
    TrueType,
    /// A bare CFF table (`/FontFile3 /CIDFontType0C`, `CIDFontType0`).
    Cff,
    /// A whole OpenType font with CFF outlines (`/FontFile3 /OpenType`,
    /// `CIDFontType0`).
    OpenType,
}

pub(super) struct FaceObjects {
    pub(super) program: u32,
    pub(super) to_unicode: u32,
    pub(super) widths: String,
    pub(super) kind: Program,
    /// The subset prefix and the PostScript name, for example
    /// `ABCDEF+Arimo-Regular`.
    pub(super) name: String,
    pub(super) bbox: [i64; 4],
    pub(super) ascent: i64,
    pub(super) descent: i64,
    pub(super) cap_height: i64,
    pub(super) italic_angle: f64,
    /// The subset glyph ID of each glyph, or `None` when the IDs stay.
    pub(super) map: Option<GidMap>,
    /// The `/CIDSystemInfo` dictionary: the character collection of a
    /// CID-keyed CFF face, else `Adobe-Identity-0`.
    pub(super) system_info: String,
}

/// Returns the `/CIDSystemInfo` dictionary of a character collection.
pub(super) fn cid_system_info(info: Option<CidSystemInfo>) -> String {
    let info = info.unwrap_or_else(|| CidSystemInfo {
        registry: "Adobe".to_owned(),
        ordering: "Identity".to_owned(),
        supplement: 0,
    });
    let mut out = String::from("<< /Registry ");
    push_literal(&mut out, info.registry.as_bytes());
    out.push_str(" /Ordering ");
    push_literal(&mut out, info.ordering.as_bytes());
    let _ = write!(out, " /Supplement {} >>", info.supplement);
    out
}

pub(super) struct WrittenFonts {
    pub(super) entries: String,
    pub(super) maps: GlyphMaps,
}

/// Writes the fonts of each used resource. Returns the font resource
/// entries and the glyph map of each resource name.
pub(super) fn write_fonts(
    file: &mut PdfFile,
    fonts: &Fonts,
    context: &mut Context,
) -> Result<WrittenFonts> {
    let mut entries = String::new();
    let mut maps: GlyphMaps = Vec::new();
    let mut embedded: Vec<Option<FaceObjects>> = fonts.faces.iter().map(|_| None).collect();
    for variant in &fonts.variants {
        context.check_deadline()?;
        let Some(face) = fonts.faces.get(variant.face) else {
            continue;
        };
        let Some(slot) = embedded.get_mut(variant.face) else {
            continue;
        };
        if slot.is_none() {
            *slot = Some(embed_face(file, face, context)?);
        }
        let Some(objects) = slot.as_ref() else {
            continue;
        };
        if let Some(map) = &objects.map {
            if let Some(slot) = maps.iter_mut().find(|(k, _)| k == &variant.name) {
                slot.1 = map.clone();
            } else {
                maps.push((variant.name.clone(), map.clone()));
            }
        }
        let mono = face.mono;
        let bold = variant.bold || face.bold;
        let suffix = match (variant.bold, variant.italic) {
            (true, true) => "-BoldOblique",
            (true, false) => "-Bold",
            (false, true) => "-Oblique",
            (false, false) => "",
        };
        let name = format!("{}{suffix}", objects.name);
        let flags = 4
            | u32::from(mono)
            | if variant.italic { 64 } else { 0 }
            | if bold { 0x40000 } else { 0 };
        let angle = if variant.italic {
            -12.0
        } else {
            objects.italic_angle
        };
        let [x1, y1, x2, y2] = objects.bbox;
        let (descriptor, cid, type0) = (file.alloc(), file.alloc(), file.alloc());
        file.object_fmt(
            descriptor,
            format_args!(
                "<< /Type /FontDescriptor /FontName /{name} /Flags {flags} /FontBBox [{x1} {y1} {x2} {y2}] /ItalicAngle {} /Ascent {} /Descent {} /CapHeight {} /StemV {} /FontWeight {} /{} {} 0 R >>",
                Num(angle),
                objects.ascent,
                objects.descent,
                objects.cap_height,
                if bold { 120 } else { 80 },
                if bold { 700 } else { 400 },
                if objects.kind == Program::TrueType { "FontFile2" } else { "FontFile3" },
                objects.program
            ),
        )?;
        let (subtype, map) = if objects.kind == Program::TrueType {
            ("CIDFontType2", " /CIDToGIDMap /Identity")
        } else {
            ("CIDFontType0", "")
        };
        file.object_fmt(
            cid,
            format_args!(
                "<< /Type /Font /Subtype /{subtype} /BaseFont /{name} /CIDSystemInfo {} /FontDescriptor {descriptor} 0 R /W {}{map} >>",
                objects.system_info, objects.widths
            ),
        )?;
        file.object_fmt(
            type0,
            format_args!(
                "<< /Type /Font /Subtype /Type0 /BaseFont /{name} /Encoding /Identity-H /DescendantFonts [{cid} 0 R] /ToUnicode {} 0 R >>",
                objects.to_unicode
            ),
        )?;
        let _ = write!(entries, " /{} {type0} 0 R", variant.name);
    }
    Ok(WrittenFonts { entries, maps })
}

/// Returns the first used CFF face that the PDF cannot embed, with the
/// cause: the subsetter refuses its glyphs, or the face is too large to
/// subset and is CID-keyed without one CID for each glyph. The writer then
/// lays out the document again without the face, so the text uses the next
/// face of its fallback chain. A CFF face that this function accepts embeds
/// as a subset, or whole with `W_PDF_FONT_NOT_SUBSET` when it is too
/// large.
pub(in super::super) fn unusable_face(fonts: &Fonts) -> Option<(Arc<FaceData>, FontError)> {
    fonts
        .faces
        .iter()
        .filter(|face| face.data.is_cff() && !face.used.is_empty())
        .find_map(|face| {
            let data = face.data.face();
            match subset(&data, &face.used) {
                Err(FontError::Overflow(_)) if whole_cff_maps(&data) => None,
                Err(error) => Some((Arc::clone(&face.data), error)),
                Ok(_) => None,
            }
        })
}

/// Returns `true` when the content stream can select each glyph of a
/// whole CFF face: by glyph ID for a name-keyed face, by CID for a
/// CID-keyed face with one CID for each glyph.
pub(super) fn whole_cff_maps(data: &weavon_font::Face<'_>) -> bool {
    !data.is_cid_keyed_cff() || data.cid_map().is_some()
}

/// Writes the font program and the `/ToUnicode` CMap of a face. A face
/// embeds as a subset. [`unusable_face`] accepted each CFF face, so its
/// subset fails only when it is too large for the CFF format: the face then
/// embeds whole with the warning `W_PDF_FONT_NOT_SUBSET`. A face of a
/// collection embeds as a standalone font. The glyphs of a whole CID-keyed
/// CFF face go into the PDF by CID, from the charset of the font. A
/// TrueType face that cannot be subset embeds whole.
pub(super) fn embed_face(
    file: &mut PdfFile,
    face: &Face,
    context: &mut Context,
) -> Result<FaceObjects> {
    let data = face.data.face();
    let standalone = || -> Result<Vec<u8>> {
        data.standalone_sfnt()
            .map(std::borrow::Cow::into_owned)
            .map_err(|error| {
                pdf_err(weavon_ast::join_text!(
                    "The embedded PDF engine cannot extract a font face: ",
                    error,
                    "."
                ))
            })
    };
    let upem = i64::from(data.units_per_em().max(1));
    let scale = |value: i64| value.wrapping_mul(1000).checked_div(upem).unwrap_or(0);
    // The widths and the `/ToUnicode` CMap of the used glyphs, by the code
    // that the content stream gives for each glyph.
    let coded = |code: &dyn Fn(GlyphId) -> u16| -> (Vec<(u16, u16)>, Vec<u8>) {
        let mut widths: Vec<(u16, u16)> = face
            .used
            .keys()
            .map(|glyph| (code(*glyph), data.advance(*glyph)))
            .collect();
        let mut text: Vec<(u16, String)> = face
            .used
            .iter()
            .map(|(glyph, chars)| (code(*glyph), chars.iter().collect()))
            .collect();
        widths.sort_cold();
        text.sort_cold();
        (widths, to_unicode_cmap(&text))
    };
    let cff = face.data.is_cff();
    let (kind, program, map, widths, cmap) = match subset(&data, &face.used) {
        Ok(subset) => (
            match subset.format {
                SubsetFormat::TrueType => Program::TrueType,
                SubsetFormat::Cff => Program::Cff,
            },
            subset.bytes,
            Some(subset.gid_map),
            subset.widths,
            subset.to_unicode_cmap,
        ),
        Err(error @ FontError::Overflow(_)) if cff && whole_cff_maps(&data) => {
            context.emit_diagnostic(
                Diagnostic::warning(
                    "W_PDF_FONT_NOT_SUBSET",
                    format!(
                        "The font {} cannot be subset ({error}), so the PDF embeds the whole font.",
                        face.data.postscript_name().unwrap_or("without a name")
                    ),
                )
                .with_help("Use a font with fewer or simpler glyphs to make the PDF smaller."),
            );
            match data.cid_map() {
                // The content stream selects the glyphs of a CID-keyed face by CID.
                Some(cids) => {
                    let cid = |glyph: GlyphId| cids.get(usize::from(glyph.0)).copied().unwrap_or(0);
                    let map = GidMap::from_sorted(
                        face.used
                            .keys()
                            .map(|glyph| (*glyph, cid(*glyph)))
                            .collect(),
                    );
                    let (widths, cmap) = coded(&cid);
                    (Program::OpenType, standalone()?, Some(map), widths, cmap)
                }
                None => {
                    let (widths, cmap) = coded(&|glyph| glyph.0);
                    (Program::OpenType, standalone()?, None, widths, cmap)
                }
            }
        }
        // `unusable_face` removed each such face before the writer started.
        Err(error) if cff => {
            return Err(pdf_err(format!(
                "the font {} cannot be subset ({error})",
                face.data.postscript_name().unwrap_or("without a name")
            )));
        }
        Err(_) => {
            let (widths, cmap) = coded(&|glyph| glyph.0);
            (Program::TrueType, standalone()?, None, widths, cmap)
        }
    };
    let digest = sha256_parts(&[&program]);
    let tag: String = digest[..6]
        .iter()
        .map(|byte| char::from(b'A' + byte % 26))
        .collect();
    let base: String = face
        .data
        .postscript_name()
        .unwrap_or("Font")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .take(48)
        .collect();
    let base = if base.is_empty() {
        "Font".to_owned()
    } else {
        base
    };
    let program_id = file.alloc();
    let to_unicode = file.alloc();
    match kind {
        Program::Cff => file.flate_stream(program_id, " /Subtype /CIDFontType0C", &program)?,
        Program::OpenType => file.flate_stream(program_id, " /Subtype /OpenType", &program)?,
        Program::TrueType => file.flate_stream(
            program_id,
            &weavon_ast::join_text!(" /Length1 ", program.len()),
            &program,
        )?,
    }
    file.flate_stream(to_unicode, "", &cmap)?;
    let metrics = data.metrics();
    let mut bbox = [
        0i64,
        scale(i64::from(metrics.descender)),
        1000,
        scale(i64::from(metrics.ascender)),
    ];
    for glyph in face.used.keys() {
        if let Some(rect) = data.bbox(*glyph) {
            bbox[0] = bbox[0].min(scale(i64::from(rect.x_min)));
            bbox[1] = bbox[1].min(scale(i64::from(rect.y_min)));
            bbox[2] = bbox[2].max(scale(i64::from(rect.x_max)));
            bbox[3] = bbox[3].max(scale(i64::from(rect.y_max)));
        }
    }
    Ok(FaceObjects {
        program: program_id,
        to_unicode,
        widths: w_array(&widths, upem),
        kind,
        name: weavon_ast::join_text!(tag, "+", base),
        bbox,
        ascent: scale(i64::from(metrics.ascender)),
        descent: scale(i64::from(metrics.descender)),
        cap_height: scale(i64::from(if metrics.cap_height > 0 {
            metrics.cap_height
        } else {
            metrics.ascender
        })),
        italic_angle: f64::from(metrics.italic_angle),
        map,
        // A subset uses `Adobe-Identity-0`; a whole CID-keyed face keeps
        // its character collection.
        system_info: cid_system_info(if kind == Program::OpenType {
            data.cid_system_info()
        } else {
            None
        }),
    })
}

/// Returns a CIDFont `/W` array for (glyph ID, advance) pairs in order.
pub(super) fn w_array(widths: &[(u16, u16)], upem: i64) -> String {
    let mut out = String::from("[");
    let mut prev: Option<u16> = None;
    for &(glyph, advance) in widths {
        let width = (i64::from(advance) * 1000 + upem / 2) / upem;
        if prev.is_some_and(|p| p.checked_add(1) == Some(glyph)) {
            let _ = write!(out, " {width}");
        } else {
            if prev.is_some() {
                out.push_str("] ");
            }
            let _ = write!(out, "{glyph} [{width}");
        }
        prev = Some(glyph);
    }
    if prev.is_some() {
        out.push(']');
    }
    out.push(']');
    out
}

/// Maps the glyph IDs in the hex strings of a content stream to the subset
/// glyph IDs of the current font. The engine writes each content stream,
/// so the strings are hex strings with four digits for each glyph, and a
/// `Tf` operator selects the font before them.
pub(in super::super) fn remap_glyphs(content: &str, maps: &GlyphMaps) -> String {
    if maps.is_empty() {
        return content.to_owned();
    }
    let bytes = content.as_bytes();
    let mut out = String::with_capacity(content.len());
    let mut map: Option<&GidMap> = None;
    let mut name: &str = "";
    let mut copied = 0;
    let mut index = 0;
    // A hex string in a dictionary, for example `/ActualText`, is text.
    let mut depth = 0usize;
    while index < bytes.len() {
        match bytes[index] {
            b'<' if bytes.get(index + 1) == Some(&b'<') => {
                depth += 1;
                index += 2;
            }
            b'>' if bytes.get(index + 1) == Some(&b'>') => {
                depth = depth.saturating_sub(1);
                index += 2;
            }
            b'<' => {
                let end = content
                    .get(index..)
                    .and_then(|s| s.find('>'))
                    .map_or(bytes.len(), |end| index + end);
                if let Some(map) = map.filter(|_| depth == 0) {
                    if let Some(prefix) = content.get(copied..=index) {
                        out.push_str(prefix);
                    }
                    if let Some(hex_bytes) = bytes.get(index + 1..end) {
                        for chunk in hex_bytes.chunks(4) {
                            let glyph = std::str::from_utf8(chunk)
                                .ok()
                                .and_then(|hex| u16::from_str_radix(hex, 16).ok())
                                .unwrap_or(0);
                            let mapped = map.get(&GlyphId(glyph)).copied().unwrap_or(0);
                            let _ = write!(out, "{mapped:04X}");
                        }
                    }
                    copied = end;
                }
                index = end + 1;
            }
            b'/' => {
                let start = index + 1;
                let mut end = start;
                while bytes
                    .get(end)
                    .is_some_and(|b| !matches!(b, b' ' | b'\n' | b'/' | b'<' | b'>' | b'[' | b'('))
                {
                    end += 1;
                }
                name = content.get(start..end).unwrap_or("");
                index = end;
            }
            b'T' if bytes.get(index + 1) == Some(&b'f')
                && index.checked_sub(1).and_then(|i| bytes.get(i)) == Some(&b' ')
                && bytes
                    .get(index + 2)
                    .is_none_or(|next| matches!(next, b' ' | b'\n')) =>
            {
                map = maps.iter().find(|(k, _)| k == name).map(|(_, v)| v);
                index += 2;
            }
            _ => index += 1,
        }
    }
    if let Some(tail) = content.get(copied.min(content.len())..) {
        out.push_str(tail);
    }
    out
}
