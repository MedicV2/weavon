//! The colours of the mark. The text, the status line and the diagnostics
//! keep the colours of the terminal. The program never asks the terminal
//! for its colours, because the answer would come on the input of the
//! terminal. It reads only the environment. `COLORTERM` and `TERM` tell
//! which colours the terminal can show, and `COLORFGBG` tells whether the
//! background is dark or light. The mark takes the Iris colours on a dark
//! background and the Apricot colours on a light background.
//! `WEAVON_THEME=iris` or `WEAVON_THEME=apricot` chooses the colours, and
//! each choice has a variant for the other kind of background. With no
//! choice and an unknown background, or when the terminal shows only the
//! colours of its theme, the paper keeps the colour of the text and the
//! accents take the magenta of the theme, which the theme makes readable on
//! its own background.

use std::ffi::OsString;
use std::sync::OnceLock;
use weavon::ast::slicing::SliceExt as _;

use super::mark::Ink;

/// Sets the colour of the text back to the colour of the terminal.
const DEFAULT_COLOUR: &str = "\x1b[39m";

/// The paper, the fold, the nose and the crease of the mark on a dark
/// background.
const IRIS: [[u8; 3]; 4] = [
    [0xDC, 0xD3, 0xFF],
    [0xB6, 0x9B, 0xFF],
    [0xFA, 0xAA, 0xCA],
    [0x97, 0x79, 0xE8],
];
/// The paper, the fold, the nose and the crease of the mark on a light
/// background.
const APRICOT: [[u8; 3]; 4] = [
    [0x81, 0x3A, 0x24],
    [0xB9, 0x43, 0x1B],
    [0x8D, 0x51, 0x00],
    [0x97, 0x3B, 0x14],
];
/// The Iris colours for a light background, when `WEAVON_THEME` asks for
/// them.
const IRIS_ON_LIGHT: [[u8; 3]; 4] = [
    [0x52, 0x43, 0x81],
    [0x70, 0x44, 0xBB],
    [0xAD, 0x35, 0x69],
    [0x55, 0x30, 0x82],
];
/// The Apricot colours for a dark background, when `WEAVON_THEME` asks for
/// them.
const APRICOT_ON_DARK: [[u8; 3]; 4] = [
    [0xFF, 0xD2, 0xAF],
    [0xFF, 0x90, 0x5B],
    [0xFF, 0xDA, 0x80],
    [0xF9, 0x78, 0x44],
];
const THEME_MAGENTA: Colour = Colour::Theme(5);
/// The colours for an unknown background or for a terminal with only the
/// colours of its theme.
const FALLBACK: Palette = Palette {
    paper: None,
    fold: Some(THEME_MAGENTA),
    nose: Some(THEME_MAGENTA),
    crease: Some(THEME_MAGENTA),
};
/// The levels of each channel in the colour cube of the xterm table.
const CUBE: [u8; 6] = [0, 95, 135, 175, 215, 255];

/// A colour of the text that a terminal can show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Colour {
    /// A colour of the theme of the terminal, from 0 to 7.
    Theme(u8),
    /// A colour of the indexed table of xterm.
    Indexed(u8),
    /// A 24-bit colour.
    Direct([u8; 3]),
}

impl Colour {
    fn code(self) -> String {
        match self {
            Colour::Theme(index) => weavon::ast::join_text!("\x1b[3", index, "m"),
            Colour::Indexed(index) => weavon::ast::join_text!("\x1b[38;5;", index, "m"),
            Colour::Direct([red, green, blue]) => format!("\x1b[38;2;{red};{green};{blue}m"),
        }
    }
}

/// The colour of each ink of the mark. `None` keeps the colour of the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Palette {
    paper: Option<Colour>,
    fold: Option<Colour>,
    nose: Option<Colour>,
    crease: Option<Colour>,
}

impl Palette {
    fn of(scheme: [[u8; 3]; 4], colour: impl Fn([u8; 3]) -> Colour) -> Palette {
        let [paper, fold, nose, crease] = scheme.map(|rgb| Some(colour(rgb)));
        Palette {
            paper,
            fold,
            nose,
            crease,
        }
    }

    fn ink(&self, ink: Ink) -> Option<Colour> {
        match ink {
            Ink::Paper => self.paper,
            Ink::Fold => self.fold,
            Ink::Nose => self.nose,
            Ink::Crease => self.crease,
        }
    }

    /// Returns the row `art` of the mark with the colour of each cell from
    /// `inks`. A blank cell keeps the colour before it, so that a row
    /// changes its colour only where the ink changes.
    pub(super) fn art(&self, art: &str, inks: &[Ink]) -> String {
        let mut out = String::new();
        let mut current = None;
        for (column, cell) in art.chars().enumerate() {
            if cell != ' ' {
                let wanted = inks.get(column).and_then(|ink| self.ink(*ink));
                if wanted != current {
                    out.push_str(&wanted.map_or_else(|| DEFAULT_COLOUR.to_owned(), Colour::code));
                    current = wanted;
                }
            }
            out.push(cell);
        }
        if current.is_some() {
            out.push_str(DEFAULT_COLOUR);
        }
        out
    }
}

/// Returns the palette for the terminal of standard error.
pub(super) fn palette() -> Palette {
    static PALETTE: OnceLock<Palette> = OnceLock::new();
    *PALETTE.get_or_init(|| choose(super::environment))
}

fn choose(var: impl Fn(&str) -> Option<OsString>) -> Palette {
    let text = |name: &str| {
        var(name)
            .and_then(|value| value.into_string().ok())
            .unwrap_or_default()
    };
    let scheme = match (
        text("WEAVON_THEME").as_str(),
        dark_background(&text("COLORFGBG")),
    ) {
        ("iris", Some(false)) => IRIS_ON_LIGHT,
        ("apricot", Some(true)) => APRICOT_ON_DARK,
        ("iris", _) => IRIS,
        ("apricot", _) => APRICOT,
        (_, Some(true)) => IRIS,
        (_, Some(false)) => APRICOT,
        (_, None) => return FALLBACK,
    };
    if matches!(text("COLORTERM").as_str(), "truecolor" | "24bit") {
        Palette::of(scheme, Colour::Direct)
    } else if text("TERM").contains("256color") {
        Palette::of(scheme, |rgb| Colour::Indexed(indexed(rgb)))
    } else {
        FALLBACK
    }
}

/// Reads `COLORFGBG`, for example `15;0`. Its last field is the theme
/// colour of the background. The colours from 0 to 6 and 8 are dark.
fn dark_background(colorfgbg: &str) -> Option<bool> {
    let background: u8 = colorfgbg.rsplit(';').next()?.parse().ok()?;
    match background {
        0..=6 | 8 => Some(true),
        7 | 9..=15 => Some(false),
        _ => None,
    }
}

/// Returns the colour of the indexed table of xterm that is nearest to
/// `rgb`, which is a colour of its cube or a grey of its ramp.
fn indexed(rgb: [u8; 3]) -> u8 {
    let distance = |other: [u8; 3]| -> u32 {
        rgb.iter()
            .zip(other)
            .map(|(a, b)| u32::from(a.abs_diff(b)).pow(2))
            .sum()
    };
    let level = |channel: u8| {
        (0u8..6)
            .min_by_key(|&step| CUBE[usize::from(step)].abs_diff(channel))
            .unwrap_or(0)
    };
    let [red, green, blue] = rgb.map(level);
    let cube = [red, green, blue].map(|step| CUBE.copy_at(usize::from(step)));
    let grey = (0u8..24)
        .min_by_key(|&step| distance([8 + 10 * step; 3]))
        .unwrap_or(0);
    if distance([8 + 10 * grey; 3]) < distance(cube) {
        232 + grey
    } else {
        16 + 36 * red + 6 * green + blue
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choose_with(vars: &[(&str, &str)]) -> Palette {
        choose(|name| {
            vars.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        })
    }

    /// The colour of `index` in the indexed table of xterm.
    fn table(index: u8) -> [u8; 3] {
        match index {
            16..=231 => {
                let cube = index - 16;
                [cube / 36, cube / 6 % 6, cube % 6].map(|level| CUBE[usize::from(level)])
            }
            232..=255 => [8 + 10 * (index - 232); 3],
            _ => unreachable!("the test asks only for the cube and the greys"),
        }
    }

    #[test]
    fn a_known_background_gets_its_scheme_in_the_colours_of_the_terminal() {
        let dark = choose_with(&[("COLORTERM", "truecolor"), ("COLORFGBG", "15;0")]);
        assert_eq!(
            dark.ink(Ink::Paper),
            Some(Colour::Direct([0xDC, 0xD3, 0xFF]))
        );
        assert_eq!(
            dark.ink(Ink::Fold),
            Some(Colour::Direct([0xB6, 0x9B, 0xFF]))
        );
        let light = choose_with(&[("COLORTERM", "24bit"), ("COLORFGBG", "0;default;15")]);
        assert_eq!(
            light.ink(Ink::Nose),
            Some(Colour::Direct([0x8D, 0x51, 0x00]))
        );
        let indexed = choose_with(&[("TERM", "xterm-256color"), ("COLORFGBG", "0;15")]);
        assert_eq!(indexed.ink(Ink::Paper), Some(Colour::Indexed(94)));
        assert_eq!(indexed.ink(Ink::Fold), Some(Colour::Indexed(130)));
        let indexed = choose_with(&[("TERM", "tmux-256color"), ("COLORFGBG", "15;0")]);
        assert_eq!(indexed.ink(Ink::Paper), Some(Colour::Indexed(189)));
        assert_eq!(indexed.ink(Ink::Crease), Some(Colour::Indexed(104)));
    }

    #[test]
    fn a_theme_choice_takes_the_variant_for_the_background_and_an_unknown_choice_does_nothing() {
        for (theme, colorfgbg, scheme) in [
            ("", "15;0", Some(IRIS)),
            ("", "0;15", Some(APRICOT)),
            ("", "", None),
            ("iris", "15;0", Some(IRIS)),
            ("iris", "0;15", Some(IRIS_ON_LIGHT)),
            ("iris", "", Some(IRIS)),
            ("apricot", "15;0", Some(APRICOT_ON_DARK)),
            ("apricot", "0;15", Some(APRICOT)),
            ("apricot", "", Some(APRICOT)),
            ("night", "15;0", Some(IRIS)),
            ("Iris", "", None),
            ("dark", "", None),
        ] {
            let vars = [
                ("COLORTERM", "truecolor"),
                ("WEAVON_THEME", theme),
                ("COLORFGBG", colorfgbg),
            ];
            let expected = scheme.map_or(FALLBACK, |scheme| Palette::of(scheme, Colour::Direct));
            assert_eq!(choose_with(&vars), expected, "{vars:?}");
        }
        let light = choose_with(&[
            ("COLORTERM", "truecolor"),
            ("COLORFGBG", "0;15"),
            ("WEAVON_THEME", "iris"),
        ]);
        assert_eq!(
            light.ink(Ink::Paper),
            Some(Colour::Direct([0x52, 0x43, 0x81]))
        );
        assert_eq!(
            light.ink(Ink::Nose),
            Some(Colour::Direct([0xAD, 0x35, 0x69]))
        );
        let dark = choose_with(&[
            ("TERM", "xterm-256color"),
            ("COLORFGBG", "15;0"),
            ("WEAVON_THEME", "apricot"),
        ]);
        assert_eq!(dark.ink(Ink::Paper), Some(Colour::Indexed(223)));
        assert_eq!(dark.ink(Ink::Fold), Some(Colour::Indexed(209)));
        assert_eq!(dark.ink(Ink::Nose), Some(Colour::Indexed(222)));
        let apricot = choose_with(&[("TERM", "xterm-256color"), ("WEAVON_THEME", "apricot")]);
        assert_eq!(apricot.ink(Ink::Fold), Some(Colour::Indexed(130)));
        let basic = [
            ("TERM", "xterm"),
            ("COLORFGBG", "0;15"),
            ("WEAVON_THEME", "iris"),
        ];
        assert_eq!(choose_with(&basic), FALLBACK);
    }

    #[test]
    fn an_unknown_background_or_a_basic_terminal_keeps_the_paper_in_the_text_colour() {
        for vars in [
            &[("COLORTERM", "truecolor"), ("TERM", "xterm-256color")][..],
            &[("COLORTERM", "truecolor"), ("COLORFGBG", "default;default")][..],
            &[("TERM", "xterm"), ("COLORFGBG", "15;0")][..],
            &[][..],
        ] {
            let palette = choose_with(vars);
            assert_eq!(palette, FALLBACK, "{vars:?}");
            assert_eq!(palette.ink(Ink::Paper), None);
        }
    }

    #[test]
    fn each_colour_maps_to_the_nearest_colour_of_the_xterm_table() {
        let nearest = |rgb: [u8; 3]| {
            (16..=255u8)
                .min_by_key(|&index| {
                    table(index)
                        .iter()
                        .zip(rgb)
                        .map(|(a, b)| u32::from(a.abs_diff(b)).pow(2))
                        .sum::<u32>()
                })
                .unwrap()
        };
        for red in (0..=255u8).step_by(15) {
            for green in (0..=255u8).step_by(15) {
                for blue in (0..=255u8).step_by(15) {
                    assert_eq!(indexed([red, green, blue]), nearest([red, green, blue]));
                }
            }
        }
        for rgb in [IRIS, APRICOT, IRIS_ON_LIGHT, APRICOT_ON_DARK]
            .iter()
            .flatten()
        {
            assert_eq!(indexed(*rgb), nearest(*rgb), "{rgb:?}");
        }
        assert_eq!(indexed([0xFF, 0xD7, 0xAF]), 223);
        assert_eq!(indexed([0x80, 0x80, 0x80]), 244);
    }

    #[test]
    fn a_row_changes_its_colour_only_where_the_ink_changes() {
        let palette = Palette {
            paper: Some(Colour::Theme(1)),
            fold: Some(Colour::Indexed(99)),
            nose: None,
            crease: None,
        };
        let inks = [
            Ink::Fold,
            Ink::Fold,
            Ink::Paper,
            Ink::Paper,
            Ink::Nose,
            Ink::Paper,
        ];
        let row = palette.art("▛▘ ▌▀▌", &inks);
        assert_eq!(row, "\x1b[38;5;99m▛▘ \x1b[31m▌\x1b[39m▀\x1b[31m▌\x1b[39m");
        assert_eq!(super::super::line::visible(&row), "▛▘ ▌▀▌");
        assert_eq!(Palette::of(IRIS, Colour::Direct).art("   ", &inks), "   ");
    }
}
