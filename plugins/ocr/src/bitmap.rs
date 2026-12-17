//! Ink bitmaps and their connected components.

use crate::image::Rect;

/// A bitmap of ink pixels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bitmap {
    width: usize,
    height: usize,
    ink: Vec<bool>,
}

/// One 8-connected group of ink pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Component {
    /// The bounding box.
    pub rect: Rect,
    /// The number of pixels.
    pub area: usize,
}

/// The connected components of a bitmap, and the component of each pixel.
pub struct Labels {
    width: usize,
    map: Vec<u32>,
    /// The components. Component `i` has the label `i + 1` in the map.
    pub components: Vec<Component>,
}

impl Labels {
    /// Returns the index of the component at `(x, y)`, or `None` for
    /// paper.
    pub fn at(&self, x: usize, y: usize) -> Option<usize> {
        match self.map[y * self.width + x] {
            0 => None,
            label => Some(label as usize - 1),
        }
    }
}

impl Bitmap {
    /// Returns a bitmap with no ink.
    pub fn new(width: usize, height: usize) -> Bitmap {
        Bitmap {
            width,
            height,
            ink: vec![false; width * height],
        }
    }

    /// Returns the width.
    pub fn width(&self) -> usize {
        self.width
    }

    /// Returns the height.
    pub fn height(&self) -> usize {
        self.height
    }

    /// Returns `true` when `(x, y)` is ink.
    pub fn get(&self, x: usize, y: usize) -> bool {
        self.ink[y * self.width + x]
    }

    /// Sets the pixel at `(x, y)`.
    pub fn set(&mut self, x: usize, y: usize, ink: bool) {
        self.ink[y * self.width + x] = ink;
    }

    /// Returns the part of the bitmap in `rect`.
    pub fn crop(&self, rect: Rect) -> Bitmap {
        let mut out = Bitmap::new(rect.width(), rect.height());
        for y in rect.y0..rect.y1 {
            for x in rect.x0..rect.x1 {
                out.set(x - rect.x0, y - rect.y0, self.get(x, y));
            }
        }
        out
    }

    /// Returns the bounding box of the ink, or `None` when there is none.
    pub fn ink_rect(&self) -> Option<Rect> {
        let mut rect: Option<Rect> = None;
        for y in 0..self.height {
            for x in 0..self.width {
                if self.get(x, y) {
                    let pixel = Rect {
                        x0: x,
                        y0: y,
                        x1: x + 1,
                        y1: y + 1,
                    };
                    rect = Some(rect.map_or(pixel, |r| r.union(&pixel)));
                }
            }
        }
        rect
    }

    /// Labels the 8-connected components.
    pub fn label(&self) -> Labels {
        let mut map = vec![0u32; self.ink.len()];
        let mut components = Vec::new();
        let mut stack = Vec::new();
        for start in 0..self.ink.len() {
            if !self.ink[start] || map[start] != 0 {
                continue;
            }
            let label = components.len() as u32 + 1;
            let (sx, sy) = (start % self.width, start / self.width);
            let mut rect = Rect {
                x0: sx,
                y0: sy,
                x1: sx + 1,
                y1: sy + 1,
            };
            let mut area = 0;
            map[start] = label;
            stack.push(start);
            while let Some(index) = stack.pop() {
                area += 1;
                let (x, y) = (index % self.width, index / self.width);
                rect = rect.union(&Rect {
                    x0: x,
                    y0: y,
                    x1: x + 1,
                    y1: y + 1,
                });
                for ny in y.saturating_sub(1)..(y + 2).min(self.height) {
                    for nx in x.saturating_sub(1)..(x + 2).min(self.width) {
                        let next = ny * self.width + nx;
                        if self.ink[next] && map[next] == 0 {
                            map[next] = label;
                            stack.push(next);
                        }
                    }
                }
            }
            components.push(Component { rect, area });
        }
        Labels {
            width: self.width,
            map,
            components,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Bitmap;

    #[test]
    fn diagonal_pixels_form_one_component_and_a_gap_splits_two() {
        let mut bitmap = Bitmap::new(6, 3);
        bitmap.set(0, 0, true);
        bitmap.set(1, 1, true);
        bitmap.set(4, 1, true);
        bitmap.set(5, 2, true);
        let labels = bitmap.label();
        assert_eq!(labels.components.len(), 2);
        assert_eq!(labels.components[0].area, 2);
        assert_eq!(labels.at(1, 1), Some(0));
        assert_eq!(labels.at(5, 2), Some(1));
        assert_eq!(labels.at(2, 0), None);
    }
}
