use super::*;
use weavon_ast::slicing::SliceExt as _;

/// Splits a single-font `Fonts::show` output (`BT ... /Fn sz Tf <hex> Tj ET\n`
/// or `[...] TJ ET\n`) into `(prefix_including_Tf_space, font_spec, glyph_body)`
/// so consecutive justified words can be merged into one `TJ` array.
pub(super) fn parse_simple_show(raw: &str) -> Option<(&str, &str, &str)> {
    let body = raw.strip_prefix("BT ")?.strip_suffix(" ET\n")?;
    if body.contains("/Span") || body.contains(" Tr ") {
        return None;
    }
    let (before_tf, after_tf) = body.split_once(" Tf ")?;
    if after_tf.contains(" Tf ") {
        return None;
    }
    let (font_start, _) = before_tf.rmatch_indices('/').next()?;
    let font_spec = before_tf.get(font_start..)?;
    // Include "BT " and everything through " Tf ".
    let prefix = raw.get(..3 + before_tf.len() + 4)?;
    let glyphs = if let Some(hex) = after_tf.strip_suffix(" Tj") {
        hex
    } else {
        after_tf
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix("] TJ"))?
    };
    Some((prefix, font_spec, glyphs))
}

/// Appends a 16-bit glyph ID as 4 uppercase hex characters without format overhead.
pub(super) fn push_hex_gid(out: &mut String, gid: u16) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    out.push(char::from(HEX[usize::from((gid >> 12) & 0xF)]));
    out.push(char::from(HEX[usize::from((gid >> 8) & 0xF)]));
    out.push(char::from(HEX[usize::from((gid >> 4) & 0xF)]));
    out.push(char::from(HEX[usize::from(gid & 0xF)]));
}

/// Appends a PDF `Tc` character-spacing number rounded to 4 decimal places,
/// trimming trailing zeros so streams stay compact and deterministic.
pub(super) fn push_tc_num(out: &mut String, value: f64) {
    let scaled = (value * 10_000.0).round() as i64;
    if scaled == 0 {
        out.push('0');
        return;
    }
    if scaled < 0 {
        out.push('-');
    }
    let abs = scaled.unsigned_abs();
    let int_part = abs / 10_000;
    let frac = abs % 10_000;
    push_i64(out, int_part as i64);
    if frac == 0 {
        return;
    }
    out.push('.');
    let digits = [
        (frac / 1000) as u8,
        ((frac / 100) % 10) as u8,
        ((frac / 10) % 10) as u8,
        (frac % 10) as u8,
    ];
    let mut len = 4usize;
    while len > 0 && digits[len - 1] == 0 {
        len -= 1;
    }
    for &d in &digits[..len] {
        out.push(char::from(b'0' + d));
    }
}

impl<'d> Layout<'d, '_> {
    /// Writes a text object into the foreground of the current page.
    #[expect(
        clippy::too_many_arguments,
        reason = "one text object needs each value"
    )]
    pub(super) fn show_text(
        &mut self,
        mark: Mark,
        text: &str,
        font: Font,
        size: f64,
        color: Rgb,
        at: (f64, f64),
        dir: Direction,
    ) {
        let index = self.page;
        let Some(page) = self.pages.get_mut(index) else {
            return;
        };
        self.tags.mark(&mut page.fg, index, mark);
        self.ts
            .fonts
            .show(&mut page.fg, text, font, size, color, at, dir, 1.0);
    }

    /// Writes a text object into the foreground like [`Layout::show_text`],
    /// resolving shared CJK marks from the CJK fallback faces first.
    #[expect(
        clippy::too_many_arguments,
        reason = "one text object needs each value"
    )]
    pub(super) fn show_text_prefer_cjk(
        &mut self,
        mark: Mark,
        text: &str,
        font: Font,
        size: f64,
        color: Rgb,
        at: (f64, f64),
        dir: Direction,
    ) {
        let index = self.page;
        let Some(page) = self.pages.get_mut(index) else {
            return;
        };
        self.tags.mark(&mut page.fg, index, mark);
        self.ts
            .fonts
            .show_prefer_cjk(&mut page.fg, text, font, size, color, at, dir, 1.0);
    }

    /// Writes a text object into the foreground of the current page, wrapping
    /// its glyph run in `/Span << /ActualText ... >> BDC ... EMC` when outside
    /// artifact content.
    #[expect(
        clippy::too_many_arguments,
        reason = "one text object needs each value"
    )]
    pub(super) fn show_text_with_actual(
        &mut self,
        mark: Mark,
        text: &str,
        actual: &str,
        font: Font,
        size: f64,
        color: Rgb,
        at: (f64, f64),
        dir: Direction,
    ) {
        let artifact = self.tags.is_artifact() || mark == Mark::Artifact;
        let index = self.page;
        let Some(page) = self.pages.get_mut(index) else {
            return;
        };
        self.tags.mark(&mut page.fg, index, mark);
        if artifact {
            self.ts
                .fonts
                .show(&mut page.fg, text, font, size, color, at, dir, 1.0);
        } else {
            self.ts.fonts.show_with_actual(
                &mut page.fg,
                text,
                actual,
                font,
                size,
                color,
                at,
                dir,
                1.0,
            );
        }
    }

    /// Writes a sequence of same-style LTR positioned pieces
    /// `(text, x, lead_shift, raw_scaled, extra_advance)` as a single PDF `TJ`
    /// array when all pieces share one embedded font run, falling back to
    /// individual text objects when fallback fonts or `/ActualText` are involved.
    #[expect(
        clippy::too_many_arguments,
        reason = "one justified text run needs each value"
    )]
    pub(super) fn show_justified_text(
        &mut self,
        mark: Mark,
        pieces: &[(&str, f64, f64, f64, f64)],
        font: Font,
        size: f64,
        color: Rgb,
        y: f64,
        tz: f64,
        cjk_precise: bool,
        prefer_cjk: bool,
    ) {
        let index = self.page;
        let Some(page) = self.pages.get_mut(index) else {
            return;
        };
        self.tags.mark(&mut page.fg, index, mark);

        // Fast direct emission for justified CJK lines: resolves single-char
        // glyphs directly without temporary string formatting/re-parsing, uses
        // PDF `Tc` for the line's dominant inter-character spacing, and
        // coalesces consecutive zero-adjustment glyphs into one hex string.
        if cjk_precise && !pieces.is_empty() {
            let (fast_ok, fast_variant, fast_gids) =
                cjk_single_glyphs(&mut self.ts.fonts, pieces, font, prefer_cjk);
            if fast_ok
                && let Some(v_idx) = fast_variant
                && let Some(font_name) = self.ts.fonts.variant_name(v_idx)
            {
                write_cjk_glyph_run(&mut page.fg, &fast_gids, font_name, color, size, y, tz);
                return;
            }
        }

        let mut rendered: Vec<String> = Vec::with_capacity(pieces.len());
        for (text, x, lead_shift, _, _) in pieces {
            let mut buf = String::new();
            if prefer_cjk {
                self.ts.fonts.show_prefer_cjk(
                    &mut buf,
                    text,
                    font,
                    size,
                    color,
                    (*x + *lead_shift, y),
                    Direction::Ltr,
                    1.0,
                );
            } else {
                self.ts.fonts.show(
                    &mut buf,
                    text,
                    font,
                    size,
                    color,
                    (*x + *lead_shift, y),
                    Direction::Ltr,
                    1.0,
                );
            }
            rendered.push(buf);
        }

        write_merged_tj(&mut page.fg, rendered, pieces, size, tz, cjk_precise);
    }

    /// Interns a style and adds the NFC-normalized words of a text.
    pub(super) fn words(
        &mut self,
        out: &mut Vec<Piece>,
        text: &str,
        style: &RunStyle,
    ) -> Result<()> {
        let id = self.ts.intern(style)?;
        let norm = normalize_nfc(text);
        push_words_with(
            out,
            &norm,
            id,
            style.caps,
            self.s.line_break,
            self.s.word_break,
        );
        Ok(())
    }
}

fn cjk_single_glyphs(
    fonts: &mut Fonts,
    pieces: &[(&str, f64, f64, f64, f64)],
    font: Font,
    prefer_cjk: bool,
) -> (bool, Option<usize>, Vec<(u16, f64, f64)>) {
    let mut fast_variant: Option<usize> = None;
    let mut fast_gids: Vec<(u16, f64, f64)> = Vec::with_capacity(pieces.len());
    let mut fast_ok = true;
    for (text, x, lead_shift, raw_scaled, _) in pieces {
        let mut it = text.chars();
        let (Some(ch), None) = (it.next(), it.next()) else {
            fast_ok = false;
            break;
        };
        let Some((v_idx, gid)) = fonts.resolve_single_glyph_cjk(ch, font, prefer_cjk) else {
            fast_ok = false;
            break;
        };
        if let Some(prev_v) = fast_variant {
            if prev_v != v_idx {
                fast_ok = false;
                break;
            }
        } else {
            fast_variant = Some(v_idx);
        }
        fast_gids.push((gid, *x + *lead_shift, *raw_scaled));
    }
    (fast_ok, fast_variant, fast_gids)
}

fn write_cjk_glyph_run(
    fg: &mut String,
    fast_gids: &[(u16, f64, f64)],
    font_name: &str,
    color: Rgb,
    size: f64,
    y: f64,
    tz: f64,
) {
    let tz_scale = tz / 100.0;
    let denom = (size * tz_scale).max(1e-6);
    // Find the dominant inter-glyph gap via O(N) majority vote so
    // PDF `Tc` carries uniform CJK justification spacing with zero
    // per-character `TJ` overhead.
    let mut cand_q = 0i32;
    let mut votes = 0i32;
    for i in 0..fast_gids.len().saturating_sub(1) {
        let gap = fast_gids.at(i + 1).1 - (fast_gids[i].1 + fast_gids[i].2);
        let q = (gap * 1000.0).round() as i32;
        if votes == 0 {
            cand_q = q;
            votes = 1;
        } else if (q - cand_q).abs() <= 2 {
            votes += 1;
        } else {
            votes -= 1;
        }
    }
    let mut cand_sum = 0.0f64;
    let mut cand_matches = 0usize;
    for i in 0..fast_gids.len().saturating_sub(1) {
        let gap = fast_gids.at(i + 1).1 - (fast_gids[i].1 + fast_gids[i].2);
        let q = (gap * 1000.0).round() as i32;
        if (q - cand_q).abs() <= 2 {
            cand_sum += gap;
            cand_matches += 1;
        }
    }
    let tc_emitted = if cand_matches >= 3 && cand_q.abs() >= 5 {
        let mean_gap = cand_sum / (cand_matches as f64);
        let raw_tc = mean_gap / tz_scale.max(1e-6);
        (raw_tc * 10_000.0).round() / 10_000.0
    } else {
        0.0
    };
    let tc_scaled = tc_emitted * tz_scale;

    use std::fmt::Write as _;
    let [r, g, b] = color;
    let _ = write!(
        fg,
        "BT {} {} {} rg {} {} Td /{} {} Tf ",
        super::super::pdf::Num(r),
        super::super::pdf::Num(g),
        super::super::pdf::Num(b),
        super::super::pdf::Num(fast_gids[0].1),
        super::super::pdf::Num(y),
        font_name,
        super::super::pdf::Num(size)
    );
    if tc_emitted != 0.0 {
        push_tc_num(fg, tc_emitted);
        fg.push_str(" Tc ");
    }

    // Check whether any boundary still needs a `TJ` adjustment
    // relative to `tc_scaled`.
    let mut pdf_cursor = fast_gids[0].1;
    let mut any_adjust = false;
    for i in 0..fast_gids.len().saturating_sub(1) {
        pdf_cursor += fast_gids[i].2 + tc_scaled;
        let target = fast_gids.at(i + 1).1;
        let adjust = (-(target - pdf_cursor) / denom * 1000.0).round() as i32;
        if adjust != 0 {
            any_adjust = true;
            break;
        }
    }

    if !any_adjust {
        fg.push('<');
        for &(gid, _, _) in fast_gids {
            push_hex_gid(fg, gid);
        }
        fg.push_str("> Tj");
    } else {
        fg.push_str("[<");
        let mut pdf_cursor = fast_gids[0].1;
        for (i, &(gid, _, raw_scaled)) in fast_gids.iter().enumerate() {
            push_hex_gid(fg, gid);
            pdf_cursor += raw_scaled + tc_scaled;
            if let Some(&(_, next_target, _)) = fast_gids.get(i + 1) {
                let adjust = (-(next_target - pdf_cursor) / denom * 1000.0).round() as i32;
                if adjust != 0 {
                    fg.push_str("> ");
                    push_i64(fg, i64::from(adjust));
                    fg.push_str(" <");
                    pdf_cursor -= f64::from(adjust) / 1000.0 * denom;
                }
            }
        }
        fg.push_str(">] TJ");
    }
    if tc_emitted != 0.0 {
        fg.push_str(" 0 Tc");
    }
    fg.push_str(" ET\n");
}

fn write_merged_tj(
    fg: &mut String,
    rendered: Vec<String>,
    pieces: &[(&str, f64, f64, f64, f64)],
    size: f64,
    tz: f64,
    cjk_precise: bool,
) {
    let mut first_prefix: Option<&str> = None;
    let mut expected_font: Option<&str> = None;
    let mut parts: Vec<(&str, f64, f64, f64, f64)> = Vec::with_capacity(rendered.len());
    let mut can_merge = true;

    for (raw, (_, x, lead_shift, raw_scaled, extra)) in rendered.iter().zip(pieces) {
        if raw.is_empty() {
            continue;
        }
        let Some((prefix, font_spec, glyph_body)) = parse_simple_show(raw) else {
            can_merge = false;
            break;
        };
        if let Some(prev_font) = expected_font {
            if prev_font != font_spec {
                can_merge = false;
                break;
            }
        } else {
            first_prefix = Some(prefix);
            expected_font = Some(font_spec);
        }
        parts.push((glyph_body, *x, *lead_shift, *raw_scaled, *extra));
    }

    if can_merge
        && let Some(prefix) = first_prefix
        && !parts.is_empty()
    {
        let denom = (size * (tz / 100.0)).max(1e-6);
        fg.push_str(prefix);
        fg.push('[');
        if cjk_precise {
            let mut pdf_cursor = parts.at(0).1 + parts.at(0).2;
            for (idx, &(body, _, _, raw_scaled, _)) in parts.iter().enumerate() {
                if idx > 0 {
                    fg.push(' ');
                }
                fg.push_str(body);
                pdf_cursor += raw_scaled;
                if let Some(&(_, next_x, next_lead, _, _)) = parts.get(idx + 1) {
                    let target = next_x + next_lead;
                    let adjust = (-(target - pdf_cursor) / denom * 1000.0).round() as i32;
                    if adjust != 0 {
                        fg.push(' ');
                        push_i64(fg, i64::from(adjust));
                        pdf_cursor -= f64::from(adjust) / 1000.0 * denom;
                    }
                }
            }
        } else {
            for (idx, &(body, _, _, _, extra)) in parts.iter().enumerate() {
                if idx > 0 {
                    fg.push(' ');
                }
                fg.push_str(body);
                if idx + 1 < parts.len() {
                    let adjust = (-extra / denom * 1000.0).round() as i32;
                    if adjust != 0 {
                        fg.push(' ');
                        push_i64(fg, i64::from(adjust));
                    }
                }
            }
        }
        fg.push_str("] TJ ET\n");
    } else {
        for raw in rendered {
            fg.push_str(&raw);
        }
    }
}
