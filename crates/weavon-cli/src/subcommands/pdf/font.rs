use weavon::Result;
use weavon_cos::EmbeddedFont;
use weavon_font::{Face, FontLimits, GlyphId, GlyphSet, subset};

use super::edit::failed;

pub(super) fn arimo(text: &str) -> Result<EmbeddedFont> {
    let data = weavon_data::fonts::arimo_regular();
    let face = Face::parse(data, &FontLimits::default()).map_err(failed)?;
    let found = text
        .chars()
        .map(|c| match face.glyph(c) {
            Some(glyph) if glyph.0 != 0 => Ok((c, glyph)),
            _ => Err(failed(format_args!(
                "the stamp font has no glyph for {c:?}"
            ))),
        })
        .collect::<Result<Vec<(char, GlyphId)>>>()?;
    let mut used = GlyphSet::new();
    for &(c, glyph) in &found {
        let chars = used.entry_or_default(glyph);
        if chars.is_empty() {
            chars.push(c);
        }
    }
    let sub = subset(&face, &used).map_err(failed)?;
    let em = 1000.0 / f64::from(sub.units_per_em);
    let mut font = EmbeddedFont::new(face.postscript_name().unwrap_or_default(), sub.bytes);
    for (c, glyph) in found {
        if let Some(&id) = sub.gid_map.get(&glyph) {
            let advance = f64::from(face.advance(glyph)) * em;
            font.glyphs.insert(c, (id, advance));
        }
    }
    let metrics = face.metrics();
    font.ascent = f64::from(metrics.ascender) * em;
    font.descent = f64::from(metrics.descender) * em;
    font.cap_height = f64::from(metrics.cap_height) * em;
    font.italic_angle = f64::from(metrics.italic_angle);
    font.bbox = [0.0, font.descent, 1000.0, font.ascent];
    for rect in used.keys().filter_map(|&glyph| face.bbox(glyph)) {
        let [left, bottom, right, top] = &mut font.bbox;
        *left = left.min(f64::from(rect.x_min) * em);
        *bottom = bottom.min(f64::from(rect.y_min) * em);
        *right = right.max(f64::from(rect.x_max) * em);
        *top = top.max(f64::from(rect.y_max) * em);
    }
    Ok(font)
}
