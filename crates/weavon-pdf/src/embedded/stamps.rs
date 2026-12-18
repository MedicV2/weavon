use super::*;

/// Measures stamp text at size 1 using direction-aware BiDi shaping.
pub(super) fn measure_stamp_text(fonts: &mut Fonts, text: &str, font: Font) -> f64 {
    if !text.chars().any(layout::is_rtl) {
        return fonts.measure(text, font);
    }
    reorder_bidi(text, None)
        .into_iter()
        .map(|run| fonts.measure_with_dir(text.get(run.range).unwrap_or(""), font, run.direction))
        .sum()
}

/// Emits PDF drawing operators for stamp text with direction-aware BiDi shaping.
pub(super) fn show_stamp_text(
    fonts: &mut Fonts,
    ops: &mut String,
    text: &str,
    font: Font,
    size: f64,
    color: [f64; 3],
    origin: (f64, f64),
) {
    if !text.chars().any(layout::is_rtl) {
        fonts.show(ops, text, font, size, color, origin, Direction::Ltr, 1.0);
        return;
    }
    let mut cursor = origin.0;
    for run in reorder_bidi(text, None) {
        let slice = text.get(run.range).unwrap_or("");
        fonts.show(
            ops,
            slice,
            font,
            size,
            color,
            (cursor, origin.1),
            run.direction,
            1.0,
        );
        cursor += fonts.measure_with_dir(slice, font, run.direction) * size;
    }
}

/// Returns `(displayed_width, displayed_height, display_to_user_cm)` mapping
/// displayed (post-`/Rotate`) coordinates `(u, v)` with `(0, 0)` at bottom-left
/// back into the page's unrotated PDF user space `[x1, y1, x2, y2]`.
pub(super) fn display_to_user_transform(
    [x1, y1, x2, y2]: [f64; 4],
    rotate: i64,
) -> (f64, f64, [f64; 6]) {
    let w = (x2 - x1).max(72.0);
    let h = (y2 - y1).max(72.0);
    match rotate.rem_euclid(360) {
        90 => (h, w, [0.0, 1.0, -1.0, 0.0, x2, y1]),
        180 => (w, h, [-1.0, 0.0, 0.0, -1.0, x2, y2]),
        270 => (h, w, [0.0, -1.0, 1.0, 0.0, x1, y2]),
        _ => (w, h, [1.0, 0.0, 0.0, 1.0, x1, y1]),
    }
}

/// Builds per-page diagonal watermark and legal Bates stamp overlays for every
/// page across the assembled PDF (prepended, body, and appended), recording all
/// required glyphs in `rendered.fonts` before font subsetting.
pub(super) fn build_page_stamps(
    rendered: &mut layout::Rendered,
    attachments: &pdf::AssemblyDocs,
    watermark: Option<&str>,
    bates: Option<&BatesSpec>,
) -> PdfResult<pdf::PageStamps> {
    if watermark.is_none() && bates.is_none() {
        return Ok(pdf::PageStamps::default());
    }
    let mut boxes: Vec<([f64; 4], i64)> = Vec::new();
    for doc in &attachments.prepend {
        for page in &doc.pages {
            boxes.push((
                page.crop_box.unwrap_or(page.media_box),
                page.rotate.unwrap_or(0),
            ));
        }
    }
    for index in 0..rendered.pages.len() {
        let (pw, ph) = rendered
            .page_sizes
            .get(index)
            .copied()
            .unwrap_or((rendered.width, rendered.height));
        boxes.push(([0.0, 0.0, pw, ph], 0));
    }
    for doc in &attachments.append {
        for page in &doc.pages {
            boxes.push((
                page.crop_box.unwrap_or(page.media_box),
                page.rotate.unwrap_or(0),
            ));
        }
    }

    let mut overlays = Vec::with_capacity(boxes.len());
    let wm_unit_width =
        watermark.map(|text| measure_stamp_text(&mut rendered.fonts, text, Font::BOLD));
    for (global_idx, (rect, rotate)) in boxes.into_iter().enumerate() {
        let mut ops = String::new();
        let (disp_w, disp_h, [a, b, c, d, e, f]) = display_to_user_transform(rect, rotate);
        let needs_cm = rotate.rem_euclid(360) != 0 || e != 0.0 || f != 0.0;
        if let (Some(text), Some(unit_w)) = (watermark, wm_unit_width) {
            let target_w = disp_w.min(disp_h) * 0.72;
            let font_size = if unit_w > 0.01 {
                (target_w / unit_w).clamp(18.0, 72.0)
            } else {
                48.0
            };
            let text_w = unit_w * font_size;
            let cx = disp_w * 0.5;
            let cy = disp_h * 0.5;
            let cos45 = std::f64::consts::FRAC_1_SQRT_2;
            ops.push_str("/Artifact <</Type /Background>> BDC\nq\n");
            if needs_cm {
                let _ = writeln!(
                    ops,
                    "{} {} {} {} {} {} cm",
                    pdf::Num(a),
                    pdf::Num(b),
                    pdf::Num(c),
                    pdf::Num(d),
                    pdf::Num(e),
                    pdf::Num(f),
                );
            }
            let _ = writeln!(
                ops,
                "/{} gs\n{cos45:.6} {cos45:.6} -{cos45:.6} {cos45:.6} {} {} cm",
                pdf::WATERMARK_GS_NAME,
                pdf::Num(cx),
                pdf::Num(cy),
            );
            show_stamp_text(
                &mut rendered.fonts,
                &mut ops,
                text,
                Font::BOLD,
                font_size,
                [0.45, 0.45, 0.48],
                (-text_w * 0.5, -font_size * 0.35),
            );
            ops.push_str("Q\nEMC\n");
        }
        if let Some(spec) = bates {
            let label = spec
                .format_page(global_idx)
                .ok_or_else(|| pdf_err("The Bates page counter overflowed u64."))?;
            let unit_w = measure_stamp_text(&mut rendered.fonts, &label, Font::MONO);
            let margin_l = 18.0_f64.min(disp_w * 0.05);
            let margin_r = 36.0_f64.min(disp_w * 0.1);
            let max_w = (disp_w - margin_l - margin_r).max(36.0);
            let size = if unit_w * 9.0 > max_w && unit_w > 0.01 {
                (max_w / unit_w).clamp(4.0, 9.0)
            } else {
                9.0
            };
            let text_w = unit_w * size;
            if text_w * 0.1 > max_w {
                return Err(pdf_err(weavon_ast::join_text!(
                    "The Bates label `",
                    label,
                    "` is too wide to fit on the page."
                )));
            }
            let scale_x = if text_w > max_w && text_w > 0.01 {
                (max_w / text_w).clamp(0.1, 1.0)
            } else {
                1.0
            };
            let rendered_w = text_w * scale_x;
            let bx = (disp_w - margin_r - rendered_w).max(margin_l);
            let by = 22.0_f64.min(disp_h * 0.15);
            ops.push_str("/Artifact <</Type /Pagination /Subtype /Footer>> BDC\nq\n");
            if needs_cm {
                let _ = writeln!(
                    ops,
                    "{} {} {} {} {} {} cm",
                    pdf::Num(a),
                    pdf::Num(b),
                    pdf::Num(c),
                    pdf::Num(d),
                    pdf::Num(e),
                    pdf::Num(f),
                );
            }
            if scale_x < 0.9999 {
                let _ = writeln!(
                    ops,
                    "{scale_x:.6} 0 0 1 {} {} cm",
                    pdf::Num(bx),
                    pdf::Num(by)
                );
                show_stamp_text(
                    &mut rendered.fonts,
                    &mut ops,
                    &label,
                    Font::MONO,
                    size,
                    [0.25, 0.25, 0.28],
                    (0.0, 0.0),
                );
            } else {
                show_stamp_text(
                    &mut rendered.fonts,
                    &mut ops,
                    &label,
                    Font::MONO,
                    size,
                    [0.25, 0.25, 0.28],
                    (bx, by),
                );
            }
            ops.push_str("Q\nEMC\n");
        }
        overlays.push(ops);
    }

    Ok(pdf::PageStamps {
        overlays,
        has_watermark: watermark.is_some(),
    })
}
