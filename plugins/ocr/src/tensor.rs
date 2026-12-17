//! The input tensor of a text line for a PP-OCRv5 recognition model.

use crate::image::Gray;

/// The height of a line tensor, in pixels.
pub const LINE_HEIGHT: usize = 48;

/// The largest width of a line tensor. A longer line is squeezed to it.
pub const MAX_LINE_WIDTH: usize = 8192;

/// One text line as a `3 x 48 x width` float tensor, channel by channel and
/// row by row. Each value is `(gray / 255 - 0.5) / 0.5`, so paper is 1 and
/// ink is -1. The three channels are equal because the page is gray.
#[derive(Debug, Clone, PartialEq)]
pub struct LineTensor {
    width: usize,
    data: Vec<f32>,
}

impl LineTensor {
    /// Scales `crop` to the height 48 and keeps its aspect ratio.
    pub fn from_crop(crop: &Gray) -> LineTensor {
        let width = if crop.height() == 0 {
            1
        } else {
            ((crop.width() * LINE_HEIGHT) as f64 / crop.height() as f64)
                .round()
                .clamp(1.0, MAX_LINE_WIDTH as f64) as usize
        };
        let scaled = crop.resized(width, LINE_HEIGHT);
        let plane: Vec<f32> = scaled
            .pixels()
            .iter()
            .map(|&value| (f32::from(value) / 255.0 - 0.5) / 0.5)
            .collect();
        LineTensor {
            width,
            data: plane.repeat(3),
        }
    }

    /// Returns the width.
    pub fn width(&self) -> usize {
        self.width
    }

    /// Returns the values, channel by channel and row by row.
    pub fn data(&self) -> &[f32] {
        &self.data
    }

    /// Returns the first channel as a gray image.
    pub fn gray(&self) -> Gray {
        let pixels = self.data[..self.width * LINE_HEIGHT]
            .iter()
            .map(|&value| ((value * 0.5 + 0.5) * 255.0).round().clamp(0.0, 255.0) as u8)
            .collect();
        Gray::from_pixels(self.width, LINE_HEIGHT, pixels).unwrap_or_else(|| Gray::new(1, 1, 255))
    }
}

#[cfg(test)]
mod tests {
    use super::{LINE_HEIGHT, LineTensor};
    use crate::image::Gray;

    #[test]
    fn a_crop_scales_to_height_48_with_paper_at_1_and_ink_at_minus_1() {
        let mut crop = Gray::new(100, 24, 255);
        crop.set(0, 0, 0);
        let tensor = LineTensor::from_crop(&crop);
        assert_eq!(tensor.width(), 200);
        assert_eq!(tensor.data().len(), 3 * LINE_HEIGHT * 200);
        assert_eq!(tensor.data()[0], -1.0);
        assert_eq!(tensor.data()[LINE_HEIGHT * 200 - 1], 1.0);
        assert_eq!(tensor.gray().get(199, 47), 255);
    }
}
