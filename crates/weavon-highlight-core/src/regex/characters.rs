use weavon_ast::ucd::{GeneralCategory, general_category};

/// A character predicate. Literal characters are code points, because an
/// escape such as `\x{D800}` can name a surrogate, which matches nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CharPred {
    /// Equal to the code point.
    Is(u32),
    /// Equal to the code point after lower-case mapping of both sides.
    IsFold(u32),
    /// In the inclusive code point range.
    Range(u32, u32),
    /// One of the code points (`\Q...\E` in a bracket class), sorted.
    AnyOf(Vec<u32>),
    /// A named class.
    Class(CharClass),
    /// The inverse of the predicate.
    Not(Box<CharPred>),
    /// A bracket class: one of the items matches. With `fold`, an item can
    /// also match the lower-case or upper-case form of the character.
    Set {
        /// The items of the class.
        items: Vec<CharPred>,
        /// True for a case-insensitive class.
        fold: bool,
    },
}

/// A named character class, with the semantics of the Haskell `Data.Char`
/// predicates that skylighting uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CharClass {
    /// ASCII digits (`isDigit`).
    Digit,
    /// `isSpace`: ASCII white space, U+00A0 and category Zs.
    Space,
    /// PCRE `\h`.
    HorizSpace,
    /// Code points below 128.
    Ascii,
    /// `[:blank:]`: `isSpace` without `\n`, `\r`, `\f` and `\v`.
    Blank,
    /// `[:graph:]`: printable and not white space.
    Graph,
    /// ASCII hexadecimal digits.
    HexDigit,
    /// A set of Unicode general categories.
    Categories(CategorySet),
}

/// A set of Unicode general categories. Bit `i` is the category with index
/// `i` in the order `Lu Ll Lt Lm Lo Mn Mc Me Nd Nl No Pc Pd Ps Pe Pi Pf Po Sm
/// Sc Sk So Zs Zl Zp Cc Cf Cs Co Cn`, which is the Haskell
/// `GeneralCategory` order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CategorySet(pub u32);

pub const LU: u32 = 0;
pub const LL: u32 = 1;
pub const LT: u32 = 2;
pub const PC: u32 = 11;
pub const ZS: u32 = 22;
const ZL: u32 = 23;
const ZP: u32 = 24;
pub const CC: u32 = 25;
const CF: u32 = 26;
const CS: u32 = 27;
const CO: u32 = 28;
const CN: u32 = 29;

pub const fn bit(cat: u32) -> u32 {
    1 << cat
}

pub const LETTER: u32 = 0b1_1111;
const MARK: u32 = 0b111 << 5;
pub const NUMBER: u32 = 0b111 << 8;
pub const PUNCTUATION: u32 = 0b111_1111 << 11;
pub const SYMBOL: u32 = 0b1111 << 18;
const SEPARATOR: u32 = 0b111 << 22;
const OTHER: u32 = 0b1_1111 << 25;
pub const NOT_PRINT: u32 = bit(ZL) | bit(ZP) | bit(CC) | bit(CF) | bit(CS) | bit(CO) | bit(CN);
pub const WORD: u32 = LETTER | NUMBER | bit(PC);

impl CategorySet {
    fn contains(self, c: char) -> bool {
        self.0 & bit(category(c)) != 0
    }
}

/// Returns the Unicode 16.0 category index.
pub fn category(c: char) -> u32 {
    match ASCII_CATEGORIES.get(c as usize) {
        Some(&category) => u32::from(category),
        None => category_by_search(c),
    }
}

/// Returns the category index from the shared Unicode table.
pub fn category_by_search(c: char) -> u32 {
    general_category(c) as u32
}

// ASCII category checks use this table in the regex hot path.
// The regex tests compare each entry with the shared Unicode table.
const ASCII_CATEGORIES: [u8; 128] = [
    25, 25, 25, 25, 25, 25, 25, 25, 25, 25, 25, 25, 25, 25, 25, 25, 25, 25, 25, 25, 25, 25, 25, 25,
    25, 25, 25, 25, 25, 25, 25, 25, 22, 17, 17, 17, 19, 17, 17, 17, 13, 14, 17, 18, 17, 12, 17, 17,
    8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 17, 17, 18, 18, 18, 17, 17, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 13, 17, 14, 20, 11, 20, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 13, 18, 14, 18, 25,
];

pub fn in_categories(c: char, mask: u32) -> bool {
    CategorySet(mask).contains(c)
}

/// True for a word character: a letter, a number or connector punctuation
/// (general categories L, N and Pc), as skylighting's `isWordChar`.
pub fn is_word_char(c: char) -> bool {
    if c.is_ascii() {
        return c.is_ascii_alphanumeric() || c == '_';
    }
    in_categories(c, WORD)
}

/// Haskell `isAlphaNum`: general categories L and N.
pub fn is_alpha_num(c: char) -> bool {
    if c.is_ascii() {
        return c.is_ascii_alphanumeric();
    }
    in_categories(c, LETTER | NUMBER)
}

/// Haskell `isSpace`.
pub fn is_space(c: char) -> bool {
    let cp = c as u32;
    if cp <= 0x377 {
        cp == 0x20 || (0x09..=0x0d).contains(&cp) || cp == 0xa0
    } else {
        category(c) == ZS
    }
}

/// PCRE `\h`.
fn is_horiz_space(c: char) -> bool {
    matches!(
        c,
        '\t' | ' ' | '\u{a0}' | '\u{1680}' | '\u{180e}' | '\u{2000}'
            ..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}'
    )
}

/// Haskell `toLower`: the simple (one character) lower-case mapping.
pub fn simple_lower(c: char) -> char {
    let mut it = c.to_lowercase();
    match (it.next(), it.next()) {
        (Some(l), None) => l,
        // U+0130 is the only character with a longer full mapping.
        _ if c == '\u{130}' => 'i',
        _ => c,
    }
}

/// Haskell `toUpper`: the simple (one character) upper-case mapping.
fn simple_upper(c: char) -> char {
    let mut it = c.to_uppercase();
    match (it.next(), it.next()) {
        (Some(u), None) => u,
        _ => {
            // Of the characters with a longer full mapping, only these Greek
            // letters with ypogegrammeni have a simple mapping.
            let cp = c as u32;
            let mapped = match cp {
                0x1f80..=0x1f87 | 0x1f90..=0x1f97 | 0x1fa0..=0x1fa7 => cp + 8,
                0x1fb3 | 0x1fc3 | 0x1ff3 => cp + 9,
                _ => cp,
            };
            char::from_u32(mapped).unwrap_or(c)
        }
    }
}

fn lower_code_point(cp: u32) -> u32 {
    char::from_u32(cp).map_or(cp, |c| simple_lower(c) as u32)
}

/// The bit of the code point `cp` in an ASCII bitmap; 0 for `cp >= 128`.
const fn ascii_bit(cp: u32) -> u128 {
    if cp < 128 { 1 << cp } else { 0 }
}

/// The bits of an ASCII range.
const fn ascii_range(lo: u8, hi: u8) -> u128 {
    (u128::MAX >> (127 - hi)) & (u128::MAX << lo)
}

const UPPER_ASCII: u128 = ascii_range(b'A', b'Z');
const LOWER_ASCII: u128 = ascii_range(b'a', b'z');
const DIGIT_ASCII: u128 = ascii_range(b'0', b'9');
const TAB_SPACE_ASCII: u128 = ascii_bit(0x09) | ascii_bit(0x20);

impl CharClass {
    /// See [`CharPred::ascii_bits`].
    pub fn ascii_bits(self) -> u128 {
        match self {
            CharClass::Digit => DIGIT_ASCII,
            CharClass::Space => ascii_range(0x09, 0x0d) | ascii_bit(0x20),
            CharClass::HorizSpace | CharClass::Blank => TAB_SPACE_ASCII,
            CharClass::Ascii => u128::MAX,
            CharClass::Graph => ascii_range(0x21, 0x7e),
            CharClass::HexDigit => DIGIT_ASCII | ascii_range(b'a', b'f') | ascii_range(b'A', b'F'),
            CharClass::Categories(set) => ASCII_CATEGORIES
                .iter()
                .enumerate()
                .filter(|(_, category)| set.0 & bit(u32::from(**category)) != 0)
                .fold(0, |bits, (b, _)| bits | 1 << b),
        }
    }

    pub fn matches(self, c: char) -> bool {
        match self {
            CharClass::Digit => c.is_ascii_digit(),
            CharClass::Space => is_space(c),
            CharClass::HorizSpace => is_horiz_space(c),
            CharClass::Ascii => c.is_ascii(),
            CharClass::Blank => is_space(c) && !matches!(c, '\n' | '\r' | '\x0c' | '\x0b'),
            CharClass::Graph => !in_categories(c, NOT_PRINT) && !is_space(c),
            CharClass::HexDigit => c.is_ascii_hexdigit(),
            CharClass::Categories(set) => set.contains(c),
        }
    }
}

impl CharPred {
    /// The predicate "equal to `c`".
    pub fn is(c: char) -> CharPred {
        CharPred::Is(c as u32)
    }

    /// The ASCII characters that the predicate matches: bit `b` is set
    /// when [`CharPred::matches`] accepts the character `b`. The result
    /// comes from the structure of the predicate, without a test of each
    /// character.
    pub fn ascii_bits(&self) -> u128 {
        match self {
            CharPred::Is(x) => ascii_bit(*x),
            // `simple_lower` maps an ASCII character to an ASCII character,
            // and its result is never an upper-case letter.
            CharPred::IsFold(x) => match lower_code_point(*x) {
                l @ 0x61..=0x7a => ascii_bit(l) | ascii_bit(l - 0x20),
                // No ASCII character has an upper-case lower-case form.
                0x41..=0x5a => 0,
                l => ascii_bit(l),
            },
            CharPred::Range(lo, hi) if lo <= hi && *lo < 128 => {
                (u128::MAX >> (127 - (*hi).min(127))) & (u128::MAX << lo)
            }
            CharPred::Range(..) => 0,
            CharPred::AnyOf(cs) => cs.iter().fold(0, |bits, c| bits | ascii_bit(*c)),
            CharPred::Class(class) => class.ascii_bits(),
            CharPred::Not(p) => !p.ascii_bits(),
            CharPred::Set { items, fold } => {
                let bits = items.iter().fold(0, |bits, p| bits | p.ascii_bits());
                // For an ASCII character, the case mappings are ASCII too.
                if *fold {
                    bits | (bits & UPPER_ASCII) << 0x20 | (bits & LOWER_ASCII) >> 0x20
                } else {
                    bits
                }
            }
        }
    }

    pub fn matches(&self, c: char) -> bool {
        match self {
            CharPred::Is(x) => c as u32 == *x,
            CharPred::IsFold(x) => simple_lower(c) as u32 == lower_code_point(*x),
            CharPred::Range(lo, hi) => (*lo..=*hi).contains(&(c as u32)),
            CharPred::AnyOf(cs) => cs.binary_search(&(c as u32)).is_ok(),
            CharPred::Class(class) => class.matches(c),
            CharPred::Not(p) => !p.matches(c),
            CharPred::Set { items, fold } => {
                let any = |d: char| items.iter().any(|p| p.matches(d));
                any(c) || (*fold && (any(simple_lower(c)) || any(simple_upper(c))))
            }
        }
    }
}

pub fn category_mask(name: &str) -> u32 {
    weavon_ast::match_name! { name,
        "L" => LETTER,
        "M" => MARK,
        "N" => NUMBER,
        "P" => PUNCTUATION,
        "S" => SYMBOL,
        "Z" => SEPARATOR,
        "C" => OTHER,
        _ => GeneralCategory::from_abbreviation(name).map_or(0, |category| bit(category as u32)),
    }
}
