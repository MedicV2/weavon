#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Shade {
    Known(Rgb),
    Unknown,
}

impl Shade {
    pub(crate) fn known(self) -> Option<Rgb> {
        match self {
            Shade::Known(color) => Some(color),
            Shade::Unknown => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Rgb {
    pub(crate) red: f32,
    pub(crate) green: f32,
    pub(crate) blue: f32,
    pub(crate) alpha: f32,
}

impl Rgb {
    pub(crate) const WHITE: Rgb = Rgb::new(1.0, 1.0, 1.0);
    pub(crate) const TRANSPARENT: Rgb = Rgb::WHITE.with_alpha(0.0);

    /// Returns an opaque color. A component outside 0 to 1 is clamped, as a
    /// renderer does.
    pub(crate) const fn new(red: f32, green: f32, blue: f32) -> Self {
        Rgb {
            red: unit(red),
            green: unit(green),
            blue: unit(blue),
            alpha: 1.0,
        }
    }

    #[must_use]
    pub(crate) const fn with_alpha(self, alpha: f32) -> Self {
        Rgb {
            alpha: unit(alpha),
            ..self
        }
    }

    /// Returns the color that a person sees when this color is painted with
    /// its opacity over `background`.
    #[must_use]
    pub(crate) fn over(self, background: Rgb) -> Rgb {
        let mix = |front: f32, back: f32| front * self.alpha + back * (1.0 - self.alpha);
        Rgb::new(
            mix(self.red, background.red),
            mix(self.green, background.green),
            mix(self.blue, background.blue),
        )
    }

    pub(crate) fn from_bytes(red: u8, green: u8, blue: u8) -> Self {
        Rgb::new(
            f32::from(red) / 255.0,
            f32::from(green) / 255.0,
            f32::from(blue) / 255.0,
        )
    }

    /// Returns the relative luminance of WCAG 2.
    pub(crate) fn luminance(self) -> f32 {
        let channel = |value: f32| {
            if value <= 0.039_28 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(self.red) + 0.7152 * channel(self.green) + 0.0722 * channel(self.blue)
    }

    pub(crate) fn nearly_transparent(self) -> bool {
        self.alpha < 0.1
    }

    pub(crate) fn hides_on(self, background: Rgb) -> bool {
        if self.nearly_transparent() {
            return true;
        }
        let (light, dark) = {
            let (a, b) = (self.over(background).luminance(), background.luminance());
            if a > b { (a, b) } else { (b, a) }
        };
        (light + 0.05) / (dark + 0.05) < 1.3
    }
}

const fn unit(value: f32) -> f32 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(0.0, 1.0)
    }
}

/// Reads six hexadecimal digits, as Office writes a color, or eight with
/// the opacity first, as SpreadsheetML writes it.
pub(crate) fn parse_hex(value: &str) -> Option<Rgb> {
    let value = value.trim().trim_start_matches('#');
    let (width, first) = match value.len() {
        3 => (1, 0),
        6 => (2, 0),
        8 => (2, 2),
        _ => return None,
    };
    let byte = |at: usize| {
        let digits = value.get(at..at + width)?;
        let scale = if width == 1 { 17 } else { 1 };
        Some(u8::from_str_radix(digits, 16).ok()? * scale)
    };
    let rgb = Rgb::from_bytes(byte(first)?, byte(first + width)?, byte(first + 2 * width)?);
    if first == 0 {
        return Some(rgb);
    }
    Some(rgb.with_alpha(f32::from(byte(0)?) / 255.0))
}

/// Removes a trailing `!important` from a lowercase CSS value.
pub(crate) fn without_important(value: &str) -> &str {
    let value = value.trim();
    value
        .strip_suffix("important")
        .and_then(|rest| rest.trim_end().strip_suffix('!'))
        .map_or(value, str::trim_end)
}

pub(crate) fn parse_css(value: &str) -> Option<Rgb> {
    let lower = value.to_ascii_lowercase();
    let value = without_important(&lower);
    if let Some(hex) = value.strip_prefix('#') {
        return match hex.len() {
            4 | 8 => {
                let (color, digits) = hex.split_at_checked(hex.len() * 3 / 4)?;
                let rgb = parse_hex(color)?;
                let mut alpha = u8::from_str_radix(digits, 16).ok()?;
                if digits.len() == 1 {
                    alpha *= 17;
                }
                Some(rgb.with_alpha(f32::from(alpha) / 255.0))
            }
            _ => parse_hex(hex),
        };
    }
    let Some((function, inner)) = value
        .strip_suffix(')')
        .and_then(|rest| rest.split_once('('))
    else {
        return named(value);
    };
    let mut arguments = [None; 4];
    let parts = inner.split([',', ' ', '/']).filter(|part| !part.is_empty());
    for (slot, part) in arguments.iter_mut().zip(parts) {
        *slot = Some(part);
    }
    let argument = |index: usize| arguments.get(index).copied().flatten();
    let rgb = weavon_ast::match_name! { function,
        "rgb" | "rgba" => {
            let channel = |text: &str| -> Option<f32> {
                match text.strip_suffix('%') {
                    Some(percent) => percent.trim().parse::<f32>().ok().map(|p| p / 100.0),
                    None => text.trim().parse::<f32>().ok().map(|v| v / 255.0),
                }
            };
            Rgb::new(
                channel(argument(0)?)?,
                channel(argument(1)?)?,
                channel(argument(2)?)?,
            )
        },
        "hsl" | "hsla" => {
            let hue = argument(0)?
                .trim_end_matches("deg")
                .trim()
                .parse::<f32>()
                .ok()?;
            let percent = |text: &str| text.trim().trim_end_matches('%').parse::<f32>().ok();
            hsl(
                hue,
                unit(percent(argument(1)?)? / 100.0),
                unit(percent(argument(2)?)? / 100.0),
            )
        },
        _ => return None,
    };
    let alpha = argument(3).and_then(|alpha| match alpha.trim().strip_suffix('%') {
        Some(percent) => percent.trim().parse::<f32>().ok().map(|p| p / 100.0),
        None => alpha.trim().parse::<f32>().ok(),
    });
    Some(rgb.with_alpha(alpha.unwrap_or(1.0)))
}

fn hsl(hue: f32, saturation: f32, lightness: f32) -> Rgb {
    let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
    let sector = (hue.rem_euclid(360.0)) / 60.0;
    let second = chroma * (1.0 - (sector % 2.0 - 1.0).abs());
    let (red, green, blue) = match sector as u32 {
        0 => (chroma, second, 0.0),
        1 => (second, chroma, 0.0),
        2 => (0.0, chroma, second),
        3 => (0.0, second, chroma),
        4 => (second, 0.0, chroma),
        _ => (chroma, 0.0, second),
    };
    let base = lightness - chroma / 2.0;
    Rgb::new(red + base, green + base, blue + base)
}

fn named(value: &str) -> Option<Rgb> {
    if value == "transparent" {
        return Some(Rgb::TRANSPARENT);
    }
    parse_hex(super::tables::color(value)?)
}

#[cfg(test)]
mod tests {
    use super::{Rgb, parse_css, parse_hex};

    #[test]
    fn named_colors_read_their_css_values() {
        for (name, hex) in [
            ("White", "ffffff"),
            ("aliceblue", "f0f8ff"),
            ("darkslategrey", "2f4f4f"),
            ("darkslategray", "2f4f4f"),
            ("charcoal", "36454f"),
            ("lightyellow !important", "ffffe0"),
        ] {
            assert_eq!(parse_css(name), parse_hex(hex), "{name}");
        }
        assert_eq!(parse_css("transparent"), Some(Rgb::WHITE.with_alpha(0.0)));
        assert_eq!(parse_css("notacolor"), None);
        assert_eq!(parse_css("whites"), None);
    }

    #[test]
    fn each_hex_and_function_form_reads_one_color() {
        let bytes = |red, green, blue| Rgb::from_bytes(red, green, blue);
        let teal = bytes(0x11, 0x22, 0x33);
        for (hex, color) in [
            ("123", Some(teal)),
            ("#112233", Some(teal)),
            ("80112233", Some(teal.with_alpha(128.0 / 255.0))),
            ("12", None),
            ("12g", None),
        ] {
            assert_eq!(parse_hex(hex), color, "{hex}");
        }
        let red = Rgb::new(1.0, 0.0, 0.0);
        for (value, color) in [
            ("#123", Some(teal)),
            ("#1238", Some(teal.with_alpha(136.0 / 255.0))),
            ("#11223380", Some(teal.with_alpha(128.0 / 255.0))),
            ("rgb(255, 0, 0)", Some(red)),
            ("rgba(100%,0%,0%,0.25)", Some(red.with_alpha(0.25))),
            ("rgb(255 0 0 / 50%)", Some(red.with_alpha(0.5))),
            ("hsl(0deg, 100%, 50%)", Some(red)),
            ("hsla(0 100% 50% / 0.5)", Some(red.with_alpha(0.5))),
            ("rgb(255, 0)", None),
            ("rgb(var(--x))", None),
            ("rgb (255, 0, 0)", None),
            ("lab(50% 40 59)", None),
            ("#12345", None),
        ] {
            assert_eq!(parse_css(value), color, "{value}");
        }
    }
}
