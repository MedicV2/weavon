use std::collections::BTreeMap;

use weavon_core::{Error, Result};
use weavon_pages::{GlyphRun, Page, PageItem, Rect, WritingDirection};

const DESCENT_RATIO: f32 = 0.2;
const MAX_UPRIGHT_SLOPE: f32 = 0.25;

const BOLD_MARKS: &[&str] = &["bold", "black", "heavy", "semibold", "demi"];
const ITALIC_MARKS: &[&str] = &["italic", "oblique", "slanted"];
const MONO_MARKS: &[&str] = &[
    "mono",
    "courier",
    "consolas",
    "menlo",
    "typewriter",
    "code",
    "fixed",
];
const TEX_BOLD: &[&str] = &["cmbx", "cmb", "sfbx", "ecbx"];
const TEX_ITALIC: &[&str] = &["cmti", "cmsl", "sfti", "sfsl", "ecti"];
const TEX_MONO: &[&str] = &["cmtt", "sftt", "ectt"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct FontStyle {
    pub(crate) bold: bool,
    pub(crate) italic: bool,
    pub(crate) mono: bool,
}

impl FontStyle {
    pub(crate) fn of_font(font: &str) -> Self {
        let name = font.to_ascii_lowercase();
        let family = name.split_once('+').map_or(name.as_str(), |(_, rest)| rest);
        let has = |marks: &[&str], tex: &[&str]| {
            marks.iter().any(|mark| family.contains(mark))
                || tex.iter().any(|prefix| family.starts_with(prefix))
        };
        Self {
            bold: has(BOLD_MARKS, TEX_BOLD),
            italic: has(ITALIC_MARKS, TEX_ITALIC),
            mono: has(MONO_MARKS, TEX_MONO),
        }
    }

    pub(crate) fn common(self, other: Self) -> Self {
        Self {
            bold: self.bold && other.bold,
            italic: self.italic && other.italic,
            mono: self.mono && other.mono,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct TextRun<'p> {
    pub(crate) text: &'p str,
    pub(crate) bbox: Rect,
    pub(crate) size: f32,
    pub(crate) baseline: f32,
    pub(crate) style: FontStyle,
    pub(crate) direction: WritingDirection,
    pub(crate) upright: bool,
}

impl TextRun<'_> {
    pub(crate) fn chars(&self) -> usize {
        self.text.chars().filter(|c| !c.is_whitespace()).count()
    }

    pub(crate) fn is_rtl(&self) -> bool {
        self.direction == WritingDirection::HorizontalRtl
    }

    pub(crate) fn is_vertical(&self) -> bool {
        matches!(
            self.direction,
            WritingDirection::VerticalRl | WritingDirection::VerticalLr
        )
    }

    pub(crate) fn into_line_frame(self) -> Result<Self> {
        let bbox = into_line_frame(self.direction, self.bbox)?;
        Ok(Self {
            bbox,
            baseline: bbox.y1() - DESCENT_RATIO * self.size,
            direction: WritingDirection::HorizontalLtr,
            ..self
        })
    }
}

pub(crate) fn into_line_frame(direction: WritingDirection, rect: Rect) -> Result<Rect> {
    let turned = match direction {
        WritingDirection::VerticalRl => Rect::new(rect.y0(), -rect.x1(), rect.y1(), -rect.x0()),
        WritingDirection::VerticalLr => Rect::new(rect.y0(), rect.x0(), rect.y1(), rect.x1()),
        _ => Some(rect),
    };
    turned.ok_or_else(too_large)
}

pub(crate) fn from_line_frame(direction: WritingDirection, rect: Rect) -> Result<Rect> {
    let turned = match direction {
        WritingDirection::VerticalRl => Rect::new(-rect.y1(), rect.x0(), -rect.y0(), rect.x1()),
        WritingDirection::VerticalLr => Rect::new(rect.y0(), rect.x0(), rect.y1(), rect.x1()),
        _ => Some(rect),
    };
    turned.ok_or_else(too_large)
}

pub(crate) fn too_large() -> Error {
    Error::Parse("the box of a block is too large for an f32".into())
}

pub(crate) fn text_runs(page: &Page) -> Vec<TextRun<'_>> {
    page.items
        .iter()
        .filter_map(|item| match item {
            PageItem::GlyphRun(run) => text_run(run),
            _ => None,
        })
        .collect()
}

fn text_run(run: &GlyphRun) -> Option<TextRun<'_>> {
    let size = run.font_size.abs();
    if run.is_invisible() || !size.is_finite() || size <= 0.0 || run.text.trim().is_empty() {
        return None;
    }
    let [a, b, c, d, ..] = run.transform.coefficients();
    let baseline = run.glyphs.first().map_or_else(
        || run.bbox.y1() - DESCENT_RATIO * size,
        |glyph| glyph.origin.y(),
    );
    let upright = match run.direction {
        WritingDirection::VerticalRl | WritingDirection::VerticalLr => {
            c.abs() <= d.abs() * MAX_UPRIGHT_SLOPE
        }
        _ => b.abs() <= a * MAX_UPRIGHT_SLOPE,
    };
    Some(TextRun {
        text: &run.text,
        bbox: run.bbox,
        size,
        baseline,
        style: FontStyle::of_font(&run.font),
        direction: run.direction,
        upright,
    })
}

pub(crate) fn modal_size<'a, 'p: 'a>(
    runs: impl IntoIterator<Item = &'a TextRun<'p>>,
) -> Option<f32> {
    let mut weights = BTreeMap::<u32, usize>::new();
    for run in runs {
        let quarters = (run.size * 4.0).round();
        if quarters >= 1.0 && quarters < u32::MAX as f32 {
            *weights.entry(quarters as u32).or_default() += run.chars();
        }
    }
    weights
        .into_iter()
        .filter(|&(_, weight)| weight > 0)
        .max_by(|(size_a, weight_a), (size_b, weight_b)| {
            weight_a.cmp(weight_b).then(size_b.cmp(size_a))
        })
        .map(|(quarters, _)| quarters as f32 / 4.0)
}

pub(crate) fn union(a: Rect, b: Rect) -> Result<Rect> {
    a.union(b).ok_or_else(too_large)
}

pub(crate) fn union_all(rects: impl IntoIterator<Item = Rect>) -> Result<Option<Rect>> {
    let mut rects = rects.into_iter();
    rects
        .next()
        .map(|first| rects.try_fold(first, union))
        .transpose()
}
