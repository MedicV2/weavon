//! Math styles, atom types, the TeX spaces between atoms, and fonts.

use super::super::boxes::{Family, Font};
use super::super::metrics::MathFont;
use crate::render;
use crate::tree::{Alphabet, Class, Exp};

/// The height of the math axis above the baseline at scale 1. Fractions,
/// large operators, tables and delimiters are centred on it.
const AXIS: f64 = 0.25;
/// The smallest font scale. Script styles stop at 0.5.
const MIN_SCALE: f64 = 0.35;

/// The TeX math style.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Level {
    Display,
    Text,
    Script,
    ScriptScript,
}

impl Level {
    pub(super) fn scale(self) -> f64 {
        match self {
            Level::Display | Level::Text => 1.0,
            Level::Script => 0.7,
            Level::ScriptScript => 0.5,
        }
    }

    pub(super) fn script(self) -> Self {
        match self {
            Level::Display | Level::Text => Level::Script,
            Level::Script | Level::ScriptScript => Level::ScriptScript,
        }
    }

    pub(super) fn fraction(self) -> Self {
        match self {
            Level::Display => Level::Text,
            Level::Text => Level::Script,
            Level::Script | Level::ScriptScript => Level::ScriptScript,
        }
    }
}

/// The state that a subtree inherits.
#[derive(Clone, Copy, Debug)]
pub(super) struct Ctx {
    pub(super) level: Level,
    pub(super) alphabet: Option<&'static Alphabet>,
    pub(super) depth: usize,
}

impl Ctx {
    pub(super) fn s(self) -> f64 {
        self.level.scale().max(MIN_SCALE)
    }

    pub(super) fn at(self, level: Level) -> Self {
        Ctx { level, ..self }
    }

    pub(super) fn axis(self) -> f64 {
        AXIS * self.s()
    }
}

/// The TeX atom type, which selects the space between two neighbours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Atom {
    Ord,
    Op,
    Bin,
    Rel,
    Open,
    Close,
    Punct,
    Inner,
}

/// The TeX table of spaces between atoms: 1 thin, 2 medium, 3 thick. A
/// value above 10 applies only outside script styles.
const SPACING: [[u8; 8]; 8] = [
    [0, 1, 12, 13, 0, 0, 0, 11],
    [1, 1, 0, 13, 0, 0, 0, 11],
    [12, 12, 0, 0, 12, 0, 0, 12],
    [13, 13, 0, 0, 13, 0, 0, 13],
    [0, 0, 0, 0, 0, 0, 0, 0],
    [0, 1, 12, 13, 0, 0, 0, 11],
    [11, 11, 0, 11, 11, 11, 11, 11],
    [11, 1, 12, 13, 11, 0, 11, 11],
];

pub(super) fn gap(left: Atom, right: Atom, ctx: Ctx) -> f64 {
    let code = SPACING
        .get(left as usize)
        .and_then(|row| row.get(right as usize))
        .copied()
        .unwrap_or(0);
    let script = matches!(ctx.level, Level::Script | Level::ScriptScript);
    let code = match code {
        11..=13 if script => 0,
        11..=13 => code - 10,
        code => code,
    };
    let mu = match code {
        1 => 3.0,
        2 => 4.0,
        3 => 5.0,
        _ => 0.0,
    };
    mu / 18.0 * ctx.s()
}

fn atom_of(class: Class) -> Atom {
    match class {
        Class::Ident | Class::IdentUpright | Class::Ord | Class::Text => Atom::Ord,
        Class::Bin => Atom::Bin,
        Class::Rel => Atom::Rel,
        Class::Punct => Atom::Punct,
        Class::Op | Class::Func | Class::FuncLimits => Atom::Op,
        Class::Open => Atom::Open,
        Class::Close => Atom::Close,
    }
}

fn is_op_script_base(mut exp: &Exp) -> bool {
    loop {
        match exp {
            Exp::Scripts { base, .. } => exp = base,
            Exp::Group(items) if items.len() == 1 => exp = &items[0],
            Exp::Limits(_) => return true,
            other => return atom_of(render::class_of(other)) == Atom::Op,
        }
    }
}

/// The atom type of an item with its class after the rule for binary
/// operators. `None`: a space command, which takes no automatic space.
pub(super) fn atom(exp: &Exp, class: Class) -> Option<Atom> {
    Some(match exp {
        Exp::Space(_) => return None,
        Exp::Middle(_) => Atom::Rel,
        Exp::Fenced { .. } | Exp::Frac { .. } => Atom::Inner,
        Exp::Display(_, body) if matches!(**body, Exp::Frac { .. }) => Atom::Inner,
        Exp::Limits(_) => Atom::Op,
        Exp::Scripts { base, .. } if is_op_script_base(base) => Atom::Op,
        _ => atom_of(class),
    })
}

/// The width of a space command such as `0.167em`, in em.
pub(super) fn space_width(width: &str) -> f64 {
    width
        .trim_end_matches("em")
        .parse::<f64>()
        .ok()
        .filter(|w| w.is_finite())
        .unwrap_or(0.0)
}

/// The font, public [`MathFont`], and character map of a `mathvariant` value.
pub(super) fn variant_font(variant: &str) -> (Font, MathFont, &'static [(char, char)]) {
    let font = |italic, bold, family| Font {
        italic,
        bold,
        family,
    };
    weavon_ast::match_name! { variant,
        "italic" => (font(true, false, Family::Serif), MathFont::Italic, &[]),
        "bold" => (font(false, true, Family::Serif), MathFont::Bold, &[]),
        "bold-italic" => (font(true, true, Family::Serif), MathFont::BoldItalic, &[]),
        "sans-serif" => (font(false, false, Family::Sans), MathFont::Sans, &[]),
        "sans-serif-italic" => (font(true, false, Family::Sans), MathFont::Sans, &[]),
        "bold-sans-serif" => (font(false, true, Family::Sans), MathFont::Sans, &[]),
        "sans-serif-bold-italic" => (font(true, true, Family::Sans), MathFont::Sans, &[]),
        "monospace" => (font(false, false, Family::Mono), MathFont::Mono, &[]),
        "double-struck" => (
            Font::default(),
            MathFont::DoubleStruck,
            render::variant_chars(variant),
        ),
        "script" | "bold-script" => (
            Font::default(),
            MathFont::Script,
            render::variant_chars(variant),
        ),
        "fraktur" | "bold-fraktur" => (
            Font::default(),
            MathFont::Fraktur,
            render::variant_chars(variant),
        ),
        _ => (Font::default(), MathFont::Roman, &[]),
    }
}

/// Reports whether `text` is one letter, which a math font shows in italic.
pub(super) fn single_letter(text: &str) -> bool {
    let mut chars = text.chars();
    matches!((chars.next(), chars.next()), (Some(c), None) if c.is_alphabetic())
}
