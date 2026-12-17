//! 8-bit gray images and axis-aligned rectangles.

/// A rectangle of pixels. `x1` and `y1` are exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    /// The first column.
    pub x0: usize,
    /// The first row.
    pub y0: usize,
    /// The column after the last column.
    pub x1: usize,
    /// The row after the last row.
    pub y1: usize,
}

impl Rect {
    /// Returns the width.
    pub fn width(&self) -> usize {
        self.x1 - self.x0
    }

    /// Returns the height.
    pub fn height(&self) -> usize {
        self.y1 - self.y0
    }

    /// Returns the smallest rectangle that holds both.
    pub fn union(&self, other: &Rect) -> Rect {
        Rect {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }

    /// Returns the center, in pixels times two, so it stays an integer.
    pub fn center2(&self) -> (usize, usize) {
        (self.x0 + self.x1, self.y0 + self.y1)
    }

    /// Returns the rectangle moved by `dx` and `dy`.
    pub fn offset(&self, dx: usize, dy: usize) -> Rect {
        Rect {
            x0: self.x0 + dx,
            y0: self.y0 + dy,
            x1: self.x1 + dx,
            y1: self.y1 + dy,
        }
    }

    /// Returns the rows that both rectangles cover.
    pub fn row_overlap(&self, other: &Rect) -> usize {
        self.y1.min(other.y1).saturating_sub(self.y0.max(other.y0))
    }

    /// Returns the columns that both rectangles cover.
    pub fn column_overlap(&self, other: &Rect) -> usize {
        self.x1.min(other.x1).saturating_sub(self.x0.max(other.x0))
    }
}

/// An 8-bit gray image. 0 is black and 255 is white.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gray {
    width: usize,
    height: usize,
    pixels: Vec<u8>,
}

impl Gray {
    /// Returns an image with each pixel set to `fill`.
    pub fn new(width: usize, height: usize, fill: u8) -> Gray {
        Gray {
            width,
            height,
            pixels: vec![fill; width * height],
        }
    }

    /// Returns the image of `pixels`, row by row, or `None` when the count
    /// does not match the size.
    pub fn from_pixels(width: usize, height: usize, pixels: Vec<u8>) -> Option<Gray> {
        (width.checked_mul(height) == Some(pixels.len())).then_some(Gray {
            width,
            height,
            pixels,
        })
    }

    /// Returns the width.
    pub fn width(&self) -> usize {
        self.width
    }

    /// Returns the height.
    pub fn height(&self) -> usize {
        self.height
    }

    /// Returns the pixels, row by row.
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// Returns the pixel at `(x, y)`.
    pub fn get(&self, x: usize, y: usize) -> u8 {
        self.pixels[y * self.width + x]
    }

    /// Sets the pixel at `(x, y)`.
    pub fn set(&mut self, x: usize, y: usize, value: u8) {
        self.pixels[y * self.width + x] = value;
    }

    /// Fills `rect`, clipped to the image, with `value`.
    pub fn fill(&mut self, rect: Rect, value: u8) {
        for y in rect.y0..rect.y1.min(self.height) {
            for x in rect.x0..rect.x1.min(self.width) {
                self.set(x, y, value);
            }
        }
    }

    /// Returns the part of the image in `rect`, clipped to the image.
    pub fn crop(&self, rect: Rect) -> Gray {
        let x1 = rect.x1.min(self.width);
        let y1 = rect.y1.min(self.height);
        let x0 = rect.x0.min(x1);
        let y0 = rect.y0.min(y1);
        let mut pixels = Vec::with_capacity((x1 - x0) * (y1 - y0));
        for y in y0..y1 {
            pixels.extend_from_slice(&self.pixels[y * self.width + x0..y * self.width + x1]);
        }
        Gray {
            width: x1 - x0,
            height: y1 - y0,
            pixels,
        }
    }

    fn sample(&self, x: f64, y: f64) -> f64 {
        let fx = x.floor();
        let fy = y.floor();
        let (dx, dy) = (x - fx, y - fy);
        let at = |px: f64, py: f64| -> f64 {
            if px < 0.0 || py < 0.0 || px >= self.width as f64 || py >= self.height as f64 {
                255.0
            } else {
                f64::from(self.get(px as usize, py as usize))
            }
        };
        let top = at(fx, fy) * (1.0 - dx) + at(fx + 1.0, fy) * dx;
        let bottom = at(fx, fy + 1.0) * (1.0 - dx) + at(fx + 1.0, fy + 1.0) * dx;
        top * (1.0 - dy) + bottom * dy
    }

    /// Returns the image turned about its center so that a line with the
    /// slope `tan(degrees)` becomes level. The size stays the same, and the
    /// corners that come in from outside are white.
    pub fn deskewed(&self, degrees: f64) -> Gray {
        let (sin, cos) = degrees.to_radians().sin_cos();
        let cx = self.width as f64 / 2.0;
        let cy = self.height as f64 / 2.0;
        let mut out = Gray::new(self.width, self.height, 255);
        for y in 0..self.height {
            let ry = y as f64 + 0.5 - cy;
            for x in 0..self.width {
                let rx = x as f64 + 0.5 - cx;
                let sx = cx + rx * cos - ry * sin - 0.5;
                let sy = cy + rx * sin + ry * cos - 0.5;
                out.set(x, y, self.sample(sx, sy).round() as u8);
            }
        }
        out
    }

    /// Returns the image turned clockwise by `quarters` quarter turns.
    pub fn turned(&self, quarters: u32) -> Gray {
        let mut out = self.clone();
        for _ in 0..quarters % 4 {
            let mut next = Gray::new(out.height, out.width, 255);
            for y in 0..out.height {
                for x in 0..out.width {
                    next.set(out.height - 1 - y, x, out.get(x, y));
                }
            }
            out = next;
        }
        out
    }

    /// Returns the image scaled to `width` by `height`. A reduction by two
    /// or more averages boxes of pixels first, so thin strokes stay.
    pub fn resized(&self, width: usize, height: usize) -> Gray {
        if self.width == 0 || self.height == 0 || width == 0 || height == 0 {
            return Gray::new(width, height, 255);
        }
        let factor = (self.width / width).min(self.height / height);
        let source = if factor >= 2 {
            self.box_reduced(factor)
        } else {
            self.clone()
        };
        let sx = source.width as f64 / width as f64;
        let sy = source.height as f64 / height as f64;
        let mut out = Gray::new(width, height, 255);
        for y in 0..height {
            let fy = ((y as f64 + 0.5) * sy - 0.5).clamp(0.0, (source.height - 1) as f64);
            for x in 0..width {
                let fx = ((x as f64 + 0.5) * sx - 0.5).clamp(0.0, (source.width - 1) as f64);
                out.set(x, y, source.sample_clamped(fx, fy).round() as u8);
            }
        }
        out
    }

    fn sample_clamped(&self, x: f64, y: f64) -> f64 {
        let x0 = x.floor() as usize;
        let y0 = y.floor() as usize;
        let x1 = (x0 + 1).min(self.width - 1);
        let y1 = (y0 + 1).min(self.height - 1);
        let (dx, dy) = (x - x0 as f64, y - y0 as f64);
        let top = f64::from(self.get(x0, y0)) * (1.0 - dx) + f64::from(self.get(x1, y0)) * dx;
        let bottom = f64::from(self.get(x0, y1)) * (1.0 - dx) + f64::from(self.get(x1, y1)) * dx;
        top * (1.0 - dy) + bottom * dy
    }

    /// Returns the image with each `factor` by `factor` box averaged into one
    /// pixel.
    pub fn box_reduced(&self, factor: usize) -> Gray {
        let width = self.width.div_ceil(factor);
        let height = self.height.div_ceil(factor);
        let mut out = Gray::new(width, height, 255);
        for y in 0..height {
            for x in 0..width {
                let mut sum = 0u32;
                let mut count = 0u32;
                for sy in y * factor..((y + 1) * factor).min(self.height) {
                    for sx in x * factor..((x + 1) * factor).min(self.width) {
                        sum += u32::from(self.get(sx, sy));
                        count += 1;
                    }
                }
                out.set(x, y, (sum / count.max(1)) as u8);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::{Gray, Rect};

    #[test]
    fn a_quarter_turn_moves_the_top_left_pixel_to_the_top_right() {
        let mut image = Gray::new(3, 2, 255);
        image.set(0, 0, 0);
        let turned = image.turned(1);
        assert_eq!((turned.width(), turned.height()), (2, 3));
        assert_eq!(turned.get(1, 0), 0);
        assert_eq!(turned.turned(3), image);
    }

    #[test]
    fn a_box_reduction_keeps_a_one_pixel_line_as_gray() {
        let mut image = Gray::new(8, 8, 255);
        image.fill(
            Rect {
                x0: 0,
                y0: 3,
                x1: 8,
                y1: 4,
            },
            0,
        );
        let small = image.resized(2, 2);
        assert!(small.get(0, 0) < 255 || small.get(0, 1) < 255);
    }

    #[test]
    fn deskewing_by_zero_keeps_the_image() {
        let mut image = Gray::new(5, 4, 200);
        image.set(2, 1, 10);
        assert_eq!(image.deskewed(0.0), image);
    }
}
