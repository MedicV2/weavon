//! The `\hspace` command. The oracle reads the width as an exact decimal
//! number with a unit of length. It shows the nearest `f64` in em in MathML,
//! and it selects the space characters of the inline list from the exact
//! value. It counts the em quads of the inline list in a 64-bit integer
//! that wraps.

use super::Parser;
use super::failure::{Expect, Follow, Parsed, WidthPart};
use crate::tree::{Exp, Space};
use weavon_ast::slicing::SliceExt as _;

/// The most em quads in the inline text of one space. The inline list
/// cannot show a wider space, so its formula is a difference from the
/// oracle.
const MAX_QUADS: u64 = 1000;

/// A unit of `\hspace`: its name, and its width in em as the fraction
/// `numerator / denominator`.
struct Unit {
    name: &'static str,
    numerator: u32,
    denominator: u32,
}

const fn unit(name: &'static str, numerator: u32, denominator: u32) -> Unit {
    Unit {
        name,
        numerator,
        denominator,
    }
}

/// One em is 12 points, a sixth of an inch and 0.42 centimetres.
static UNITS: [Unit; 4] = [
    unit("em", 1, 1),
    unit("pt", 1, 12),
    unit("in", 6, 1),
    unit("cm", 50, 21),
];

/// The width of `\hspace`: an exact decimal number in a unit.
struct Width {
    negative: bool,
    /// The decimal digits of the magnitude without the decimal point, most
    /// significant first.
    digits: Vec<u8>,
    /// How many of `digits` come after the decimal point.
    scale: usize,
    unit: &'static Unit,
}

impl Parser {
    /// `\hspace{WIDTH}`.
    pub(super) fn hspace_command(&mut self, _name: &str) -> Parsed<Option<Exp>> {
        self.skip_space()?;
        if self.peek() != Some('{') {
            return self.fail_expect(
                "unexpected control sequence \\hspace",
                Expect::Follow {
                    letter: false,
                    next: Follow::Brace,
                },
            );
        }
        self.pos += 1;
        let start = self.pos;
        self.skip_plain_space();
        let spaced = self.pos > start;
        let negative = self.peek() == Some('-');
        if negative {
            self.pos += 1;
        }
        let mut digits = self.digits();
        let mut part = if negative || !digits.is_empty() {
            WidthPart::Number
        } else {
            WidthPart::Start { spaced }
        };
        let mut scale = 0;
        if self.peek() == Some('.') {
            self.pos += 1;
            let fraction = self.digits();
            if fraction.is_empty() {
                return self.fail_at_cursor(Expect::Width(WidthPart::Dot));
            }
            scale = fraction.len();
            digits.extend(fraction);
            part = WidthPart::Fraction;
        }
        let first = self.peek();
        let Some(unit) = UNITS.iter().find(|unit| unit.name.chars().next() == first) else {
            return self.fail_at_cursor(Expect::Width(part));
        };
        // The oracle names the character after the first letter of the unit,
        // and reports the place of that letter.
        if self.peek_at(1) != unit.name.chars().nth(1) {
            self.pos += 1;
            let found = self.found();
            self.pos -= 1;
            return self.fail_expect(&found, Expect::Width(WidthPart::Unit(unit.name)));
        }
        self.pos += 2;
        self.skip_space()?;
        self.skip_plain_space();
        if self.peek() != Some('}') {
            return self.fail_at_cursor(Expect::Width(WidthPart::Close));
        }
        self.pos += 1;
        let width = Width {
            // The oracle has no negative zero.
            negative: negative && digits.iter().any(|&d| d != 0),
            digits,
            scale,
            unit,
        };
        Ok(Some(Exp::Space(Space {
            width: width.mathml().into(),
            text: width.inline().map(Into::into),
        })))
    }

    fn digits(&mut self) -> Vec<u8> {
        let mut digits = Vec::new();
        while let Some(digit) = self.peek().and_then(|c| c.to_digit(10)) {
            digits.push(digit as u8);
            self.pos += 1;
        }
        digits
    }
}

impl Width {
    /// The magnitude in em as the nearest `f64`.
    fn em(&self) -> f64 {
        // The exact quotient has a period, so 40 more digits than the input
        // decide the nearest `f64`.
        const MORE_DIGITS: usize = 40;
        let product = times(&self.digits, self.unit.numerator);
        let point = product.len() - self.scale;
        let mut decimal = String::with_capacity(product.len() + MORE_DIGITS + 2);
        decimal.push('0');
        let mut rest = 0;
        for i in 0..product.len() + MORE_DIGITS {
            if i == point {
                decimal.push('.');
            }
            let value = rest * 10 + u32::from(product.get(i).copied().unwrap_or(0));
            decimal.push(char::from(b'0' + (value / self.unit.denominator) as u8));
            rest = value % self.unit.denominator;
        }
        decimal.parse().unwrap_or(0.0)
    }

    /// The MathML width: the shortest decimal digits of the `f64` value
    /// rounded to three decimals, with a tie to the even digit.
    fn mathml(&self) -> String {
        let sign = if self.negative { "-" } else { "" };
        let em = self.em();
        if em.is_infinite() {
            return weavon_ast::join_text!(sign, "Infinityem");
        }
        let shortest = em.to_string();
        let (whole, fraction) = shortest.split_once('.').unwrap_or((shortest.as_str(), ""));
        let mut digits: Vec<u8> = whole.bytes().map(|b| b - b'0').collect();
        digits.extend((0..3).map(|i| fraction.as_bytes().get(i).map_or(0, |b| b - b'0')));
        let rest = fraction.as_bytes().get(3..).unwrap_or_default();
        let odd = digits.last().is_some_and(|d| d % 2 == 1);
        let up = match rest {
            [b'5'] => odd,
            [first, ..] => *first >= b'5',
            [] => false,
        };
        if up {
            for digit in digits.iter_mut().rev() {
                *digit = (*digit + 1) % 10;
                if *digit != 0 {
                    break;
                }
            }
            if digits.iter().all(|&d| d == 0) {
                digits.insert(0, 1);
            }
        }
        let point = digits.len() - 3;
        let decimals = digits
            .at(point..)
            .iter()
            .rposition(|&d| d != 0)
            .map_or(1, |last| last + 1);
        let digit = |&d: &u8| char::from(b'0' + d);
        let mut out = String::with_capacity(digits.len() + 4);
        out.push_str(sign);
        out.extend(digits[..point].iter().map(digit));
        out.push('.');
        out.extend(digits.at(point..point + decimals).iter().map(digit));
        out.push_str("em");
        out
    }

    /// The text of the inline list. `None`: the space has more than
    /// `MAX_QUADS` em quads.
    fn inline(&self) -> Option<String> {
        // The magnitude in eighteenths of an em: the whole part, and whether
        // the value is whole.
        let product = times(&self.digits, 18 * self.unit.numerator);
        let (whole, fraction) = product.split_at(product.len() - self.scale);
        let denominator = u64::from(self.unit.denominator);
        let divisor = 18 * denominator;
        let (mut quads, mut remainder) = (0u64, 0u64);
        for &digit in whole {
            let value = remainder * 10 + u64::from(digit);
            quads = quads.wrapping_mul(10).wrapping_add(value / divisor);
            remainder = value % divisor;
        }
        let quads = if self.negative {
            quads.wrapping_neg()
        } else {
            quads
        };
        if quads.cast_signed() < 0 {
            return Some("\u{200b}".to_string());
        }
        if quads > MAX_QUADS {
            return None;
        }
        let exact = fraction.iter().all(|&d| d == 0) && remainder % denominator == 0;
        // A negative width gives the narrowest space before its quads.
        let mut rest = if self.negative {
            0
        } else {
            remainder / denominator
        };
        let mut text = String::new();
        if rest > 9 || (rest == 9 && !exact) {
            text.push('\u{2000}');
            rest -= 9;
        }
        let at_most = |limit| rest < limit || (rest == limit && exact);
        text.push(if at_most(2) {
            '\u{200a}'
        } else if at_most(3) {
            '\u{2006}'
        } else if at_most(4) {
            '\u{a0}'
        } else if at_most(5) {
            '\u{2005}'
        } else if at_most(7) {
            '\u{2004}'
        } else {
            '\u{2000}'
        });
        text.extend(std::iter::repeat_n('\u{2001}', quads as usize));
        Some(text)
    }
}

/// The decimal `digits` times `factor`, most significant digit first.
fn times(digits: &[u8], factor: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(digits.len() + 4);
    let mut carry = 0;
    for &digit in digits.iter().rev() {
        let value = u32::from(digit) * factor + carry;
        out.push((value % 10) as u8);
        carry = value / 10;
    }
    while carry > 0 {
        out.push((carry % 10) as u8);
        carry /= 10;
    }
    out.reverse();
    out
}
