use std::fmt;

const CURRENCY: &[char] = &[
    '$', '\u{a2}', '\u{a3}', '\u{a5}', '\u{20a9}', '\u{20ac}', '\u{20b9}',
];
const GROUP_SPACES: &[char] = &[' ', '\u{a0}', '\u{202f}', '\''];
const MAX_DIGITS: usize = 30;
const TOTAL_LABELS: &[&str] = &[
    "grand total",
    "subtotal",
    "sub-total",
    "total",
    "sum",
    "合计",
    "总计",
    "小计",
    "合計",
    "総計",
    "小計",
    "합계",
    "총계",
    "소계",
];

/// An exact decimal number that the text of a table cell shows.
///
/// [`Amount::parse`] reads a printed number: a sign or parentheses for a
/// negative value, a currency sign, digits in groups of three, a decimal
/// point or a decimal comma, and a percent sign. Two amounts are equal when
/// their values are equal, so `1.50` equals `1.5`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Amount {
    units: i128,
    scale: u32,
}

impl Amount {
    /// Reads the number of `text`, or `None` when the text is not one
    /// number.
    ///
    /// `(1,234.50)` and `-$1,234.5` give -1234.5. `1.234,5` and `1 234,5`
    /// give 1234.5. One comma before exactly three digits groups the
    /// thousands, so `1,234` gives 1234, and `12,5` gives 12.5.
    ///
    /// ```
    /// use weavon_understand::Amount;
    ///
    /// let amount = Amount::parse("(1,234.50)").ok_or("not a number")?;
    /// assert_eq!(amount.to_string(), "-1234.5");
    /// assert_eq!(Amount::parse("\u{20ac}1.234,5"), Amount::parse("1234.50"));
    /// assert_eq!(Amount::parse("12 apples"), None);
    /// # Ok::<(), &str>(())
    /// ```
    pub fn parse(text: &str) -> Option<Self> {
        let mut rest = text.trim();
        let mut negative = false;
        if let Some(inner) = rest
            .strip_prefix('(')
            .and_then(|rest| rest.strip_suffix(')'))
        {
            negative = true;
            rest = inner.trim();
        }
        rest = rest.strip_suffix('%').unwrap_or(rest);
        rest = rest.trim_end_matches(CURRENCY).trim_end();
        let mut signed = false;
        loop {
            rest = rest.trim_start();
            let mut chars = rest.chars();
            match chars.next() {
                Some(c) if CURRENCY.contains(&c) => {}
                Some(sign @ ('-' | '\u{2212}' | '+')) if !signed => {
                    signed = true;
                    negative ^= sign != '+';
                }
                _ => break,
            }
            rest = chars.as_str();
        }
        let (units, scale) = digits(rest)?;
        Some(Self::new(if negative { -units } else { units }, scale))
    }

    fn new(mut units: i128, mut scale: u32) -> Self {
        while scale > 0 && units % 10 == 0 {
            units /= 10;
            scale -= 1;
        }
        Self { units, scale }
    }

    fn checked_add(self, other: Self) -> Option<Self> {
        let scale = self.scale.max(other.scale);
        let widen = |amount: Self| {
            10_i128
                .checked_pow(scale - amount.scale)
                .and_then(|factor| amount.units.checked_mul(factor))
        };
        Some(Self::new(widen(self)?.checked_add(widen(other)?)?, scale))
    }
}

impl fmt::Display for Amount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sign = if self.units < 0 { "-" } else { "" };
        let digits = self.units.unsigned_abs().to_string();
        let scale = self.scale as usize;
        if scale == 0 {
            return write!(f, "{sign}{digits}");
        }
        let padded = format!("{digits:0>width$}", width = scale + 1);
        let (whole, fraction) = padded.split_at(padded.len() - scale);
        write!(f, "{sign}{whole}.{fraction}")
    }
}

fn digits(body: &str) -> Option<(i128, u32)> {
    let marks: Vec<(usize, char)> = body
        .char_indices()
        .filter(|&(_, c)| c == '.' || c == ',')
        .collect();
    let decimal = match marks.as_slice() {
        [] => None,
        [(index, mark)] => {
            let thousands = *mark == ',' && body.len() - index - 1 == 3;
            (!thousands).then_some(*index)
        }
        [.., (index, last)] if marks.iter().any(|(_, mark)| mark != last) => Some(*index),
        _ => None,
    };
    let (whole, fraction) = match decimal {
        Some(index) => (&body[..index], &body[index + 1..]),
        None => (body, ""),
    };
    let decimal_mark = decimal.and_then(|index| body[index..].chars().next());
    if decimal.is_some() && (fraction.is_empty() || !fraction.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    let mut separators = whole.chars().filter(|c| !c.is_ascii_digit());
    let separator = separators.next();
    if separator.is_some_and(|mark| {
        Some(mark) == decimal_mark
            || !(mark == '.' || mark == ',' || GROUP_SPACES.contains(&mark))
            || separators.any(|other| other != mark)
    }) {
        return None;
    }
    let groups: Vec<&str> = match separator {
        Some(mark) => whole.split(mark).collect(),
        None => vec![whole],
    };
    let grouped = groups.len() > 1;
    let valid = groups.iter().enumerate().all(|(index, group)| match index {
        0 if grouped => (1..=3).contains(&group.len()),
        0 => !group.is_empty() || decimal.is_some(),
        _ => group.len() == 3,
    });
    let number: String = groups.concat() + fraction;
    if !valid || number.is_empty() || number.len() > MAX_DIGITS {
        return None;
    }
    Some((number.parse().ok()?, u32::try_from(fraction.len()).ok()?))
}

/// The line of a table that a total cell sums.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SumAxis {
    /// The total is the sum of the cells above it in its column.
    Column,
    /// The total is the sum of the cells left of it in its row, after the
    /// first column, which holds the label of the row.
    Row,
}

/// The check of one total cell of a table.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SumCheck {
    /// The line that the total sums.
    pub axis: SumAxis,
    /// The row of the total cell, from 0, header rows included.
    pub row: usize,
    /// The column of the total cell, from 0.
    pub column: usize,
    /// The number that the total cell shows.
    pub stated: Amount,
    /// The sum of the cells that the total covers. A column total below an
    /// earlier total covers the rows since that total, or all the rows
    /// above that are not totals, so that a grand total below subtotals
    /// holds. It is the sum that equals [`Self::stated`] when one does.
    pub computed: Amount,
}

impl SumCheck {
    /// Whether the total cell shows the sum of the cells that it covers.
    pub fn holds(&self) -> bool {
        self.stated == self.computed
    }
}

pub(crate) fn sum_checks(rows: &[Vec<String>], header_rows: usize) -> Vec<SumCheck> {
    let total_rows: Vec<usize> = (header_rows..rows.len())
        .filter(|&row| {
            rows[row]
                .iter()
                .find(|text| !text.is_empty())
                .is_some_and(|text| is_total(text))
        })
        .collect();
    let mut checks = Vec::new();
    for (index, &row) in total_rows.iter().enumerate() {
        let section_start = index
            .checked_sub(1)
            .map_or(header_rows, |before| total_rows[before] + 1);
        for (column, total) in rows[row].iter().enumerate().skip(1) {
            let Some(stated) = Amount::parse(total) else {
                continue;
            };
            let column_sum = |from: usize| {
                sum((from..row)
                    .filter(|other| !total_rows.contains(other))
                    .map(|other| rows[other][column].as_str()))
            };
            let candidates = [column_sum(section_start), column_sum(header_rows)];
            let computed = candidates
                .iter()
                .flatten()
                .find(|&&candidate| candidate == stated)
                .or(candidates.iter().flatten().next());
            checks.extend(computed.map(|&computed| SumCheck {
                axis: SumAxis::Column,
                row,
                column,
                stated,
                computed,
            }));
        }
    }
    let total_column = header_rows
        .checked_sub(1)
        .and_then(|last| rows[last].iter().position(|text| is_total(text)))
        .filter(|&column| column > 1);
    if let Some(column) = total_column {
        for (row, cells) in rows.iter().enumerate().skip(header_rows) {
            let stated = Amount::parse(&cells[column]);
            let computed = sum(cells[1..column].iter().map(String::as_str));
            if let (Some(stated), Some(computed)) = (stated, computed) {
                checks.push(SumCheck {
                    axis: SumAxis::Row,
                    row,
                    column,
                    stated,
                    computed,
                });
            }
        }
    }
    checks
}

fn sum<'a>(cells: impl Iterator<Item = &'a str>) -> Option<Amount> {
    let mut total: Option<Amount> = None;
    for text in cells.filter(|text| text.chars().any(|c| c.is_ascii_digit())) {
        let amount = Amount::parse(text)?;
        total = Some(match total {
            Some(total) => total.checked_add(amount)?,
            None => amount,
        });
    }
    total
}

fn is_total(text: &str) -> bool {
    let label = text.trim().to_lowercase();
    TOTAL_LABELS.iter().any(|word| {
        label.strip_prefix(word).is_some_and(|rest| {
            !word.is_ascii() || !rest.starts_with(|c: char| c.is_alphanumeric())
        })
    })
}
