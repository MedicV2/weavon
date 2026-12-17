//! Text boxes from a text probability map, by the rule of the DB
//! (differentiable binarization) detectors: threshold the map, take the
//! connected regions, score each region by its mean probability, and expand
//! each kept box by its "unclip" distance.

use crate::bitmap::Bitmap;
use crate::image::Rect;

/// A pixel with a higher probability is text.
pub const PIXEL_THRESHOLD: f32 = 0.3;

/// A region with a lower mean probability is dropped.
pub const BOX_THRESHOLD: f32 = 0.6;

/// The probability that each pixel is text.
#[derive(Debug, Clone, PartialEq)]
pub struct ProbMap {
    /// The width of the map.
    pub width: usize,
    /// The height of the map.
    pub height: usize,
    /// Page pixels for each map pixel, across.
    pub scale_x: f64,
    /// Page pixels for each map pixel, down.
    pub scale_y: f64,
    /// The unclip ratio. A DB model marks a shrunk core of each text
    /// region, and the box grows by `area * ratio / perimeter`. A map that
    /// marks the full region has the ratio 0.
    pub unclip_ratio: f64,
    /// The probabilities, row by row.
    pub data: Vec<f32>,
}

/// One text box, in page pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextBox {
    /// The box.
    pub rect: Rect,
    /// The mean probability of the region.
    pub score: f32,
}

/// Returns the text boxes of `map`, clipped to a page of `page_width` by
/// `page_height` pixels, from top to bottom and left to right.
pub fn text_boxes(map: &ProbMap, page_width: usize, page_height: usize) -> Vec<TextBox> {
    let mut text = Bitmap::new(map.width, map.height);
    for y in 0..map.height {
        for x in 0..map.width {
            text.set(x, y, map.data[y * map.width + x] > PIXEL_THRESHOLD);
        }
    }
    let labels = text.label();
    let mut sums = vec![0f64; labels.components.len()];
    for y in 0..map.height {
        for x in 0..map.width {
            if let Some(index) = labels.at(x, y) {
                sums[index] += f64::from(map.data[y * map.width + x]);
            }
        }
    }
    let mut boxes: Vec<TextBox> = labels
        .components
        .iter()
        .zip(sums)
        .filter_map(|(component, sum)| {
            let score = (sum / component.area as f64) as f32;
            let rect = component.rect;
            if score < BOX_THRESHOLD || rect.width().min(rect.height()) < 2 {
                return None;
            }
            let (w, h) = (rect.width() as f64, rect.height() as f64);
            let grow = w * h * map.unclip_ratio / (2.0 * (w + h));
            let x0 = ((rect.x0 as f64 - grow) * map.scale_x).floor().max(0.0) as usize;
            let y0 = ((rect.y0 as f64 - grow) * map.scale_y).floor().max(0.0) as usize;
            let x1 = (((rect.x1 as f64 + grow) * map.scale_x).ceil() as usize).min(page_width);
            let y1 = (((rect.y1 as f64 + grow) * map.scale_y).ceil() as usize).min(page_height);
            (x1 > x0 && y1 > y0).then_some(TextBox {
                rect: Rect { x0, y0, x1, y1 },
                score,
            })
        })
        .collect();
    boxes.sort_by_key(|b| (b.rect.y0, b.rect.x0));
    boxes
}

#[cfg(test)]
mod tests {
    use super::{ProbMap, text_boxes};
    use crate::image::Rect;

    #[test]
    fn a_shrunk_core_grows_by_its_unclip_distance_and_scales_to_the_page() {
        let mut data = vec![0.0; 20 * 10];
        for y in 4..6 {
            for x in 2..12 {
                data[y * 20 + x] = 0.9;
            }
        }
        data[9 * 20 + 19] = 0.95;
        let map = ProbMap {
            width: 20,
            height: 10,
            scale_x: 2.0,
            scale_y: 2.0,
            unclip_ratio: 1.5,
            data,
        };
        let boxes = text_boxes(&map, 20, 100);
        assert_eq!(boxes.len(), 1);
        let grow = 10.0 * 2.0 * 1.5 / 24.0;
        let expected = Rect {
            x0: ((2.0 - grow) * 2.0_f64).floor() as usize,
            y0: ((4.0 - grow) * 2.0_f64).floor() as usize,
            x1: 20,
            y1: ((6.0 + grow) * 2.0_f64).ceil() as usize,
        };
        assert_eq!(boxes[0].rect, expected);
    }

    #[test]
    fn a_region_with_a_low_mean_probability_is_dropped() {
        let map = ProbMap {
            width: 4,
            height: 4,
            scale_x: 1.0,
            scale_y: 1.0,
            unclip_ratio: 0.0,
            data: vec![0.4; 16],
        };
        assert!(text_boxes(&map, 4, 4).is_empty());
    }
}
