use crate::edit::Rect;
use crate::object::Object;

/// A transformation matrix `[a b c d e f]`. A point `(x, y)` goes to
/// `(a x + c y + e, b x + d y + f)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Matrix(pub(crate) [f64; 6]);

impl Matrix {
    pub(crate) const IDENTITY: Matrix = Matrix([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    pub(crate) fn translate(x: f64, y: f64) -> Matrix {
        Matrix([1.0, 0.0, 0.0, 1.0, x, y])
    }

    pub(crate) fn scale(x: f64, y: f64) -> Matrix {
        Matrix([x, 0.0, 0.0, y, 0.0, 0.0])
    }

    pub(crate) fn rotate(degrees: f64) -> Matrix {
        let (sin, cos) = degrees.to_radians().sin_cos();
        Matrix([cos, sin, -sin, cos, 0.0, 0.0])
    }

    pub(crate) fn from_objects(items: &[Object]) -> Option<Matrix> {
        let mut values = [0.0; 6];
        if items.len() != 6 {
            return None;
        }
        for (slot, item) in values.iter_mut().zip(items) {
            *slot = item.as_number().filter(|value| value.is_finite())?;
        }
        Some(Matrix(values))
    }

    pub(crate) fn then(self, next: Matrix) -> Matrix {
        let [a, b, c, d, e, f] = self.0;
        let [na, nb, nc, nd, ne, nf] = next.0;
        Matrix([
            a * na + b * nc,
            a * nb + b * nd,
            c * na + d * nc,
            c * nb + d * nd,
            e * na + f * nc + ne,
            e * nb + f * nd + nf,
        ])
    }

    pub(crate) fn apply(self, x: f64, y: f64) -> (f64, f64) {
        let [a, b, c, d, e, f] = self.0;
        (a * x + c * y + e, b * x + d * y + f)
    }

    pub(crate) fn bounds(self, bounds: Bounds) -> Bounds {
        Bounds::around(
            [
                (bounds.x0, bounds.y0),
                (bounds.x1, bounds.y0),
                (bounds.x0, bounds.y1),
                (bounds.x1, bounds.y1),
            ]
            .map(|(x, y)| self.apply(x, y)),
        )
    }

    pub(crate) fn is_finite(self) -> bool {
        self.0.iter().all(|value| value.is_finite())
    }

    pub(crate) fn to_objects(self) -> Vec<Object> {
        self.0.iter().map(|&value| number(value)).collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Bounds {
    pub(crate) x0: f64,
    pub(crate) y0: f64,
    pub(crate) x1: f64,
    pub(crate) y1: f64,
}

impl Bounds {
    pub(crate) fn new(x0: f64, y0: f64, x1: f64, y1: f64) -> Bounds {
        Bounds {
            x0: x0.min(x1),
            y0: y0.min(y1),
            x1: x0.max(x1),
            y1: y0.max(y1),
        }
    }

    pub(crate) fn around<const N: usize>(points: [(f64, f64); N]) -> Bounds {
        let mut out = Bounds {
            x0: f64::INFINITY,
            y0: f64::INFINITY,
            x1: f64::NEG_INFINITY,
            y1: f64::NEG_INFINITY,
        };
        for (x, y) in points {
            out.x0 = out.x0.min(x);
            out.y0 = out.y0.min(y);
            out.x1 = out.x1.max(x);
            out.y1 = out.y1.max(y);
        }
        out
    }

    pub(crate) fn of_rect(rect: Rect) -> Bounds {
        let [x0, y0, x1, y1] = rect.coords();
        Bounds { x0, y0, x1, y1 }
    }

    /// Returns the box of four numbers in any corner order, as a `/Rect`
    /// or a `/BBox` holds it.
    pub(crate) fn from_objects(items: &[Object]) -> Option<Bounds> {
        match items {
            [x0, y0, x1, y1] => {
                let value = |item: &Object| item.as_number().filter(|value| value.is_finite());
                Some(Bounds::new(value(x0)?, value(y0)?, value(x1)?, value(y1)?))
            }
            _ => None,
        }
    }

    pub(crate) fn width(self) -> f64 {
        self.x1 - self.x0
    }

    pub(crate) fn height(self) -> f64 {
        self.y1 - self.y0
    }

    pub(crate) fn overlaps(self, other: Bounds) -> bool {
        self.x0 <= other.x1 && other.x0 <= self.x1 && self.y0 <= other.y1 && other.y0 <= self.y1
    }

    pub(crate) fn intersection(self, other: Bounds) -> Option<Bounds> {
        self.overlaps(other).then(|| Bounds {
            x0: self.x0.max(other.x0),
            y0: self.y0.max(other.y0),
            x1: self.x1.min(other.x1),
            y1: self.y1.min(other.y1),
        })
    }

    pub(crate) fn union(self, other: Bounds) -> Bounds {
        Bounds {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }

    pub(crate) fn is_finite(self) -> bool {
        [self.x0, self.y0, self.x1, self.y1]
            .iter()
            .all(|value| value.is_finite())
    }

    pub(crate) fn to_objects(self) -> Vec<Object> {
        [self.x0, self.y0, self.x1, self.y1]
            .iter()
            .map(|&value| number(value))
            .collect()
    }
}

/// Returns an integer object for a whole number, else a real number. A
/// value that is not finite has no PDF form (ISO 32000-1, 7.3.3) and
/// becomes 0.
pub(crate) fn number(value: f64) -> Object {
    if !value.is_finite() {
        return Object::Int(0);
    }
    let rounded = (value * 10_000.0).round() / 10_000.0;
    if rounded.fract() == 0.0 && rounded.abs() < 1e15 {
        Object::Int(rounded as i64)
    } else {
        Object::Real(rounded)
    }
}
