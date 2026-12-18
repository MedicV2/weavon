/// A length from an image attribute such as `width="50%"`.
#[derive(Debug, Clone, PartialEq)]
pub enum Dimension {
    /// Pixels: the digits of the integer part, without leading zeros.
    /// Pandoc keeps pixel values of any size.
    Pixel(String),
    /// A length with a unit.
    Length(f64, Unit),
}

/// The unit of a [`Dimension::Length`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    /// Centimeters.
    Centimeter,
    /// Millimeters.
    Millimeter,
    /// Inches.
    Inch,
    /// Points.
    Point,
    /// Picas.
    Pica,
    /// Em units.
    Em,
    /// A percentage of the text width.
    Percent,
}

impl Dimension {
    /// Parses a length as <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> does: digits, an optional fraction
    /// (`.` and digits), optional spaces and a unit: `px`, `cm`, `mm`, `in`,
    /// `inch`, `pt`, `pc`, `em` or `%`. A number without a unit is in pixels.
    /// A number too large for an `f64` gives an infinite length, as in
    /// Pandoc; [`Dimension::parse_finite`] rejects it.
    pub fn parse(text: &str) -> Option<Dimension> {
        let integer_end = text
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(text.len());
        if integer_end == 0 {
            return None;
        }
        let (integer, rest) = text.split_at(integer_end);
        let (fraction, rest) = match rest.strip_prefix('.') {
            Some(after) => {
                let end = after
                    .find(|c: char| !c.is_ascii_digit())
                    .unwrap_or(after.len());
                if end == 0 {
                    return None;
                }
                after.split_at(end)
            }
            None => ("", rest),
        };
        let unit = weavon_ast::match_name! { rest.trim_start_matches(char::is_whitespace),
            "" | "px" => {
                let digits = integer.trim_start_matches('0');
                let digits = if digits.is_empty() { "0" } else { digits };
                return Some(Dimension::Pixel(digits.to_owned()));
            },
            "cm" => Unit::Centimeter,
            "mm" => Unit::Millimeter,
            "in" | "inch" => Unit::Inch,
            "pt" => Unit::Point,
            "pc" => Unit::Pica,
            "em" => Unit::Em,
            "%" => Unit::Percent,
            _ => return None,
        };
        let number = if fraction.is_empty() {
            integer.to_owned()
        } else {
            weavon_ast::join_text!(integer, ".", fraction)
        };
        Some(Dimension::Length(number.parse().ok()?, unit))
    }

    /// Parses a length as [`Dimension::parse`] does, but a number too large
    /// for a finite `f64` is no length. <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> writes `Infinity` for
    /// it, which is not a valid length in an XML length attribute.
    pub fn parse_finite(text: &str) -> Option<Dimension> {
        Dimension::parse(text).filter(|dimension| match dimension {
            Dimension::Pixel(_) => true,
            Dimension::Length(value, _) => value.is_finite(),
        })
    }

    /// Returns the CSS form of the length, for example `50.0%` or `2.5in`.
    pub fn css(&self) -> String {
        match self {
            Dimension::Pixel(digits) => weavon_ast::join_text!(digits, "px"),
            Dimension::Length(value, Unit::Percent) => {
                weavon_ast::join_text!(show_double(*value), "%")
            }
            Dimension::Length(value, unit) => {
                let name = match unit {
                    Unit::Centimeter => "cm",
                    Unit::Millimeter => "mm",
                    Unit::Inch => "in",
                    Unit::Point => "pt",
                    Unit::Pica => "pc",
                    Unit::Em | Unit::Percent => "em",
                };
                format!("{}{name}", show_fixed(*value))
            }
        }
    }
}

/// Formats a number as the Haskell `show` function formats a `Double`:
/// decimal form from 0.1 to 10^7, exponent form outside, and always a
/// decimal point in the digits (`50.0`, `5.0e-2`, `1.2345678e7`).
fn show_double(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_owned();
    }
    if value.is_infinite() {
        return if value.is_sign_positive() {
            "Infinity"
        } else {
            "-Infinity"
        }
        .to_owned();
    }
    let magnitude = value.abs();
    if value == 0.0 || (0.1..1e7).contains(&magnitude) {
        let text = format!("{value}");
        return if text.contains('.') {
            text
        } else {
            weavon_ast::join_text!(text, ".0")
        };
    }
    let text = format!("{value:e}");
    match text.split_once('e') {
        Some((mantissa, exponent)) if !mantissa.contains('.') => {
            weavon_ast::join_text!(mantissa, ".0e", exponent)
        }
        _ => text,
    }
}

/// Formats a number with at most five decimals and no trailing zeros, as
/// Pandoc writes a length in a unit (`1.12346`, `2`, `0.0001`).
pub fn show_fixed(value: f64) -> String {
    // Pandoc rounds the value times 10^5 to an integer, with ties to even.
    // From 2^52 each `f64` is an integer already, and Pandoc writes all of
    // its digits: the product could lose precision or overflow.
    if !value.is_finite() {
        return show_double(value);
    }
    if value.abs() >= 4_503_599_627_370_496.0 {
        return format!("{value}");
    }
    let rounded = (value * 1e5).round_ties_even() / 1e5;
    format!("{rounded}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dimensions_as_pandoc() {
        // Each expected value comes from Pandoc (`width=...` on an image).
        let px = |d: &str| Some(Dimension::Pixel(d.to_owned()));
        assert_eq!(Dimension::parse("300"), px("300"));
        assert_eq!(Dimension::parse("10.7"), px("10"));
        assert_eq!(Dimension::parse("00012"), px("12"));
        assert_eq!(Dimension::parse("0"), px("0"));
        assert_eq!(Dimension::parse("5 px"), px("5"));
        assert_eq!(
            Dimension::parse("1000000000000000000000"),
            px("1000000000000000000000")
        );
        for bad in [
            ".5em", "5.in", "+5", "-5", "1e3px", "5PX", "5%%", "3ex", "1_0", "", "x",
        ] {
            assert_eq!(Dimension::parse(bad), None, "{bad}");
        }
        let css = |t: &str| Dimension::parse(t).map(|d| d.css());
        assert_eq!(css("1.00000000001cm").as_deref(), Some("1cm"));
        assert_eq!(css("1.123456789in").as_deref(), Some("1.12346in"));
        assert_eq!(css("1.999999in").as_deref(), Some("2in"));
        assert_eq!(css("0.0001cm").as_deref(), Some("0.0001cm"));
        assert_eq!(css("2inch").as_deref(), Some("2in"));
        assert_eq!(css("1pt").as_deref(), Some("1pt"));
        assert_eq!(css("3pc").as_deref(), Some("3pc"));
        assert_eq!(css("2em").as_deref(), Some("2em"));
        assert_eq!(css("1mm").as_deref(), Some("1mm"));
        assert_eq!(css("0.05%").as_deref(), Some("5.0e-2%"));
        assert_eq!(css("12345678%").as_deref(), Some("1.2345678e7%"));
        assert_eq!(css("50%").as_deref(), Some("50.0%"));
        assert_eq!(css("100.5%").as_deref(), Some("100.5%"));
        assert_eq!(css("0.1%").as_deref(), Some("0.1%"));
        assert_eq!(css("7px").as_deref(), Some("7px"));
        assert_eq!(show_double(0.0), "0.0");
        assert_eq!(show_double(1e22), "1.0e22");
        assert_eq!(show_double(f64::INFINITY), "Infinity");
        assert_eq!(show_double(f64::NEG_INFINITY), "-Infinity");
        assert_eq!(show_double(f64::NAN), "NaN");
        assert_eq!(show_fixed(3.0), "3");
        // Ties go to the even neighbour, as in the oracle.
        assert_eq!(css("0.000005cm").as_deref(), Some("0cm"));
        assert_eq!(css("1.234575cm").as_deref(), Some("1.23458cm"));
        assert_eq!(css("5\tcm").as_deref(), Some("5cm"));
        assert_eq!(
            css(&format!("{}cm", "9".repeat(400))).as_deref(),
            Some("Infinitycm")
        );
    }
}
