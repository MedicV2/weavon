//! Scan preprocessing: thresholds, deskew, removal of specks, scan borders
//! and ruling lines, and the crop to the content.

use crate::bitmap::{Bitmap, Labels};
use crate::image::{Gray, Rect};

/// The largest skew, in degrees, that the deskew step looks for.
pub const MAX_SKEW_DEGREES: f64 = 15.0;

const MAX_WORK_PIXELS: usize = 16_000_000;

const SAUVOLA_K: f64 = 0.3;

const LINE_HEIGHT_PERCENTILE: usize = 90;

/// A page ready for detection.
pub struct PreparedPage {
    /// The deskewed page, cropped to its content.
    pub gray: Gray,
    /// The text ink of `gray`, with specks, scan borders and rules removed.
    pub ink: Bitmap,
    /// The top-left corner of `gray` in the deskewed page.
    pub origin: (usize, usize),
    /// Each pixel of `gray` covers `scale` by `scale` pixels of the input.
    pub scale: usize,
    /// The skew that the deskew step removed, in degrees.
    pub skew_degrees: f64,
    /// The height of a full line of text, in pixels of `gray`.
    pub text_height: usize,
    /// The ruled tables, in the coordinates of `gray`.
    pub grids: Vec<Grid>,
}

/// The ruling lines of one table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grid {
    /// The bounding box of the rules.
    pub rect: Rect,
    /// The center row of each horizontal rule, from top to bottom.
    pub rows: Vec<usize>,
    /// The center column of each vertical rule, from left to right.
    pub columns: Vec<usize>,
}

/// Prepares a page for detection.
pub fn prepare(page: &Gray) -> PreparedPage {
    let pixels = page.width() * page.height();
    let scale = if pixels > MAX_WORK_PIXELS {
        (pixels as f64 / MAX_WORK_PIXELS as f64).sqrt().ceil() as usize
    } else {
        1
    };
    let reduced;
    let page = if scale > 1 {
        reduced = page.box_reduced(scale);
        &reduced
    } else {
        page
    };
    let rough = threshold(page, otsu(page));
    let rough_height = text_height(&rough.label(), rough.width(), rough.height());
    let skew_degrees = estimate_skew(&rough);
    let gray = if skew_degrees.abs() >= 0.05 {
        page.deskewed(skew_degrees)
    } else {
        page.clone()
    };
    let radius = rough_height.clamp(8, 64);
    let mut ink = sauvola(&gray, radius);
    let labels = ink.label();
    let text_height = text_height(&labels, ink.width(), ink.height());
    let grids = clean(&mut ink, &labels, text_height);
    let content = grids
        .iter()
        .map(|grid| grid.rect)
        .chain(ink.ink_rect())
        .reduce(|a, b| a.union(&b));
    let Some(content) = content else {
        return PreparedPage {
            gray,
            ink,
            origin: (0, 0),
            scale,
            skew_degrees,
            text_height,
            grids,
        };
    };
    let pad = text_height.max(4);
    let crop = Rect {
        x0: content.x0.saturating_sub(pad),
        y0: content.y0.saturating_sub(pad),
        x1: (content.x1 + pad).min(gray.width()),
        y1: (content.y1 + pad).min(gray.height()),
    };
    let grids = grids
        .into_iter()
        .map(|grid| Grid {
            rect: Rect {
                x0: grid.rect.x0 - crop.x0,
                y0: grid.rect.y0 - crop.y0,
                x1: grid.rect.x1 - crop.x0,
                y1: grid.rect.y1 - crop.y0,
            },
            rows: grid.rows.iter().map(|y| y - crop.y0).collect(),
            columns: grid.columns.iter().map(|x| x - crop.x0).collect(),
        })
        .collect();
    PreparedPage {
        gray: gray.crop(crop),
        ink: ink.crop(crop),
        origin: (crop.x0, crop.y0),
        scale,
        skew_degrees,
        text_height,
        grids,
    }
}

/// Returns the Otsu threshold: the gray level that best splits the
/// histogram into two classes. Pixels at or below it are ink.
pub fn otsu(image: &Gray) -> u8 {
    let mut histogram = [0u64; 256];
    for &value in image.pixels() {
        histogram[usize::from(value)] += 1;
    }
    let total: u64 = histogram.iter().sum();
    let sum: f64 = histogram
        .iter()
        .enumerate()
        .map(|(level, &count)| level as f64 * count as f64)
        .sum();
    let (mut background, mut sum_background) = (0u64, 0f64);
    let (mut best, mut best_variance) = (0u8, -1f64);
    for (level, &count) in histogram.iter().enumerate() {
        background += count;
        if background == 0 {
            continue;
        }
        let foreground = total - background;
        if foreground == 0 {
            break;
        }
        sum_background += level as f64 * count as f64;
        let mean_background = sum_background / background as f64;
        let mean_foreground = (sum - sum_background) / foreground as f64;
        let variance =
            background as f64 * foreground as f64 * (mean_background - mean_foreground).powi(2);
        if variance > best_variance {
            best_variance = variance;
            best = level as u8;
        }
    }
    best
}

fn threshold(image: &Gray, level: u8) -> Bitmap {
    let mut out = Bitmap::new(image.width(), image.height());
    for y in 0..image.height() {
        for x in 0..image.width() {
            out.set(x, y, image.get(x, y) <= level);
        }
    }
    out
}

/// Returns the Sauvola threshold of each pixel, from the mean and the
/// standard deviation of the gray levels in a square window of `radius`.
/// A pixel at or below its threshold is ink.
pub fn sauvola(image: &Gray, radius: usize) -> Bitmap {
    let (width, height) = (image.width(), image.height());
    let mut out = Bitmap::new(width, height);
    let mut column_sum = vec![0u64; width];
    let mut column_squares = vec![0u64; width];
    let add_row = |y: usize, sign: i64, sums: &mut [u64], squares: &mut [u64]| {
        for x in 0..width {
            let value = u64::from(image.get(x, y));
            if sign > 0 {
                sums[x] += value;
                squares[x] += value * value;
            } else {
                sums[x] -= value;
                squares[x] -= value * value;
            }
        }
    };
    for y in 0..=radius.min(height.saturating_sub(1)) {
        add_row(y, 1, &mut column_sum, &mut column_squares);
    }
    for y in 0..height {
        if y > 0 {
            if y + radius < height {
                add_row(y + radius, 1, &mut column_sum, &mut column_squares);
            }
            if y > radius {
                add_row(y - radius - 1, -1, &mut column_sum, &mut column_squares);
            }
        }
        let rows = (y + radius).min(height - 1) + 1 - y.saturating_sub(radius);
        let (mut sum, mut squares) = (0u64, 0u64);
        for x in 0..=radius.min(width.saturating_sub(1)) {
            sum += column_sum[x];
            squares += column_squares[x];
        }
        for x in 0..width {
            if x > 0 {
                if x + radius < width {
                    sum += column_sum[x + radius];
                    squares += column_squares[x + radius];
                }
                if x > radius {
                    sum -= column_sum[x - radius - 1];
                    squares -= column_squares[x - radius - 1];
                }
            }
            let columns = (x + radius).min(width - 1) + 1 - x.saturating_sub(radius);
            let count = (rows * columns) as f64;
            let mean = sum as f64 / count;
            let deviation = (squares as f64 / count - mean * mean).max(0.0).sqrt();
            let limit = mean * (1.0 + SAUVOLA_K * (deviation / 128.0 - 1.0));
            out.set(x, y, f64::from(image.get(x, y)) <= limit);
        }
    }
    out
}

/// Returns the skew of the text lines, in degrees: the angle at which the
/// projection profile of the ink has the sharpest rows. A positive angle
/// means that a line goes down from left to right.
pub fn estimate_skew(ink: &Bitmap) -> f64 {
    let mut points = Vec::new();
    for y in 0..ink.height() {
        for x in 0..ink.width() {
            if ink.get(x, y) {
                points.push((x as f64, y as f64));
            }
        }
    }
    if points.len() < 16 {
        return 0.0;
    }
    let step = points.len().div_ceil(200_000);
    let points: Vec<(f64, f64)> = points.into_iter().step_by(step).collect();
    let span = (ink.width() as f64) * MAX_SKEW_DEGREES.to_radians().tan();
    let offset = span.ceil() as usize + 1;
    let mut bins = vec![0u32; ink.height() + 2 * offset + 2];
    let mut sharpness = |degrees: f64| -> f64 {
        bins.iter_mut().for_each(|bin| *bin = 0);
        let slope = degrees.to_radians().tan();
        for &(x, y) in &points {
            let row = (y - x * slope + offset as f64).round();
            if row >= 0.0 && (row as usize) < bins.len() {
                bins[row as usize] += 1;
            }
        }
        bins.iter().map(|&count| f64::from(count).powi(2)).sum()
    };
    let search = |from: f64, to: f64, step: f64, sharpness: &mut dyn FnMut(f64) -> f64| {
        let mut best: (f64, f64) = (0.0, f64::MIN);
        let mut angle = from;
        while angle <= to + 1e-9 {
            let score = sharpness(angle);
            if score > best.1 + 1e-9 || (score >= best.1 - 1e-9 && angle.abs() < best.0.abs()) {
                best = (angle, score);
            }
            angle += step;
        }
        best.0
    };
    let coarse = search(-MAX_SKEW_DEGREES, MAX_SKEW_DEGREES, 0.5, &mut sharpness);
    search(coarse - 0.5, coarse + 0.5, 0.05, &mut sharpness)
}

fn text_height(labels: &Labels, width: usize, height: usize) -> usize {
    let mut heights: Vec<usize> = labels
        .components
        .iter()
        .filter(|c| {
            c.area >= 4
                && c.rect.height() >= 4
                && c.rect.height() <= height / 3
                && c.rect.width() <= width / 3
        })
        .map(|c| c.rect.height())
        .collect();
    heights.sort_unstable();
    heights
        .get(heights.len() * LINE_HEIGHT_PERCENTILE / 100)
        .copied()
        .unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Text,
    Speck,
    Border,
    Rule,
    Grid,
}

fn role(rect: Rect, area: usize, text_height: usize, width: usize, height: usize) -> Role {
    let (w, h) = (rect.width(), rect.height());
    let touches_edge = rect.x0 == 0 || rect.y0 == 0 || rect.x1 == width || rect.y1 == height;
    let thin = (text_height / 4).max(2);
    if area < (text_height * text_height / 300).max(3) {
        Role::Speck
    } else if touches_edge && (w > width / 3 || h > height / 3) {
        Role::Border
    } else if w >= 4 * text_height && h >= 2 * text_height && area * 5 < w * h {
        Role::Grid
    } else if (h <= thin && w >= 3 * text_height) || (w <= thin && h >= 3 * text_height) {
        Role::Rule
    } else {
        Role::Text
    }
}

fn clean(ink: &mut Bitmap, labels: &Labels, text_height: usize) -> Vec<Grid> {
    let (width, height) = (ink.width(), ink.height());
    let roles: Vec<Role> = labels
        .components
        .iter()
        .map(|c| {
            if text_height == 0 {
                Role::Text
            } else {
                role(c.rect, c.area, text_height, width, height)
            }
        })
        .collect();
    let mut grids = Vec::new();
    for (index, component) in labels.components.iter().enumerate() {
        if roles[index] != Role::Grid {
            continue;
        }
        let rect = component.rect;
        let mut row_counts = vec![0usize; rect.height()];
        let mut column_counts = vec![0usize; rect.width()];
        for y in rect.y0..rect.y1 {
            for x in rect.x0..rect.x1 {
                if labels.at(x, y) == Some(index) {
                    row_counts[y - rect.y0] += 1;
                    column_counts[x - rect.x0] += 1;
                }
            }
        }
        let rows = rule_centers(&row_counts, rect.width() / 2, rect.y0);
        let columns = rule_centers(&column_counts, rect.height() / 2, rect.x0);
        if rows.len() >= 2 && columns.len() >= 2 {
            grids.push(Grid {
                rect,
                rows,
                columns,
            });
        }
    }
    for y in 0..height {
        for x in 0..width {
            if let Some(index) = labels.at(x, y)
                && roles[index] != Role::Text
            {
                ink.set(x, y, false);
            }
        }
    }
    grids
}

fn rule_centers(counts: &[usize], minimum: usize, start: usize) -> Vec<usize> {
    let mut centers = Vec::new();
    let mut run: Option<usize> = None;
    for (i, &count) in counts.iter().chain(std::iter::once(&0)).enumerate() {
        match (count >= minimum.max(1), run) {
            (true, None) => run = Some(i),
            (false, Some(first)) => {
                centers.push(start + (first + i - 1) / 2);
                run = None;
            }
            _ => {}
        }
    }
    centers
}

#[cfg(test)]
mod tests {
    use super::{estimate_skew, otsu, prepare, sauvola};
    use crate::ctc::Dictionary;
    use crate::glyph::draw_text;
    use crate::image::{Gray, Rect};

    fn lines_page(width: usize, height: usize) -> Gray {
        let mut page = Gray::new(width, height, 255);
        for line in 0..6 {
            let y0 = 40 + line * 40;
            for word in 0..8 {
                let x0 = 30 + word * 60;
                page.fill(
                    Rect {
                        x0,
                        y0,
                        x1: x0 + 45,
                        y1: y0 + 16,
                    },
                    20,
                );
            }
        }
        page
    }

    #[test]
    fn the_skew_estimate_finds_a_known_rotation() {
        let page = lines_page(560, 320);
        for degrees in [-4.0, -1.5, 0.0, 2.25, 6.0] {
            let turned = page.deskewed(-degrees);
            let ink = super::threshold(&turned, otsu(&turned));
            let found = estimate_skew(&ink);
            assert!((found - degrees).abs() <= 0.15, "{degrees} gave {found}");
        }
    }

    #[test]
    fn sauvola_reads_low_contrast_ink_and_leaves_flat_paper_empty() {
        let mut page = Gray::new(60, 40, 190);
        page.fill(
            Rect {
                x0: 20,
                y0: 10,
                x1: 30,
                y1: 30,
            },
            70,
        );
        let ink = sauvola(&page, 10);
        assert!(ink.get(25, 20));
        assert!(!ink.get(5, 5));
        assert!(!ink.get(45, 35));
    }

    #[test]
    fn preparing_a_page_removes_a_scan_border_and_records_a_ruled_grid() {
        let mut page = lines_page(560, 400);
        page.fill(
            Rect {
                x0: 0,
                y0: 0,
                x1: 8,
                y1: 400,
            },
            0,
        );
        for y in [300, 330, 360] {
            page.fill(
                Rect {
                    x0: 100,
                    y0: y,
                    x1: 400,
                    y1: y + 2,
                },
                0,
            );
        }
        for x in [100, 250, 398] {
            page.fill(
                Rect {
                    x0: x,
                    y0: 300,
                    x1: x + 2,
                    y1: 362,
                },
                0,
            );
        }
        let prepared = prepare(&page);
        assert_eq!(prepared.grids.len(), 1);
        let grid = &prepared.grids[0];
        assert_eq!(grid.rows.len(), 3);
        assert_eq!(grid.columns.len(), 3);
        assert!(prepared.origin.0 > 8, "{:?}", prepared.origin);
        assert_eq!(prepared.text_height, 16);
    }

    #[test]
    fn a_bar_with_no_joined_bit_stays_text_among_the_short_bit_components() {
        let dictionary = Dictionary::parse(b"a\nc\nd\ne\ng\nn\no\np\ns\n").unwrap();
        let mut page = Gray::new(600, 160, 255);
        draw_text(&mut page, (40, 50), 4, "second page", &dictionary, 0).unwrap();
        let drawn = page.pixels().iter().filter(|&&value| value == 0).count();
        let prepared = prepare(&page);
        let kept = (0..prepared.ink.height())
            .flat_map(|y| (0..prepared.ink.width()).map(move |x| (x, y)))
            .filter(|&(x, y)| prepared.ink.get(x, y))
            .count();
        assert_eq!(kept, drawn);
    }
}
