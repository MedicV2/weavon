//! The text of the `date` directive. It formats a time in UTC as the Haskell
//! function `formatTime` does with the default locale.

use weavon_ast::slicing::SliceExt as _;
use weavon_core::Context;
use weavon_core::shared::{civil_date, str_from, str_to};

pub(super) struct Time {
    unix_seconds: i64,
    picoseconds: u64,
}

impl Time {
    pub(super) fn now(context: &mut Context) -> Self {
        let epoch = context.source_date_epoch().or_else(|| {
            let compat = context.compat_mode().is_compat();
            let variable = compat.then(|| context.host().environment_variable("SOURCE_DATE_EPOCH"));
            variable.flatten().and_then(|text| read_integer(&text))
        });
        if let Some(unix_seconds) = epoch {
            return Time {
                unix_seconds,
                picoseconds: 0,
            };
        }
        let now = context.host().current_time();
        Time {
            unix_seconds: now.unix_seconds,
            picoseconds: u64::from(now.nanoseconds) * 1000,
        }
    }
}

/// Reads an integer as the Haskell function `read` does. The number can have
/// parentheses and white space around it, a `-` sign, and a `0x` or `0o`
/// prefix.
fn read_integer(text: &str) -> Option<i64> {
    let mut text = text.trim();
    while let Some(inner) = text
        .strip_prefix('(')
        .and_then(|text| text.strip_suffix(')'))
    {
        text = inner.trim();
    }
    let (negative, number) = match text.strip_prefix('-') {
        Some(number) => (true, number.trim_start()),
        None => (false, text),
    };
    let (radix, digits) = match number.split_at_checked(2) {
        Some(("0x" | "0X", digits)) => (16, digits),
        Some(("0o" | "0O", digits)) => (8, digits),
        _ => (10, number),
    };
    if digits.is_empty() || !digits.chars().all(|ch| ch.is_digit(radix)) {
        return None;
    }
    let magnitude = u64::from_str_radix(digits, radix).ok()?;
    if negative {
        0_i64.checked_sub_unsigned(magnitude)
    } else {
        i64::try_from(magnitude).ok()
    }
}

pub(super) fn format(pattern: &str, time: &Time, limit: usize) -> Option<String> {
    let fields = Fields::new(time);
    let mut out = String::new();
    let mut rest = pattern;
    loop {
        let Some((text, directive)) = rest.split_once('%') else {
            out.push_str(rest);
            return Some(out);
        };
        out.push_str(text);
        let Some((flags, letter, after)) = Flags::parse(directive) else {
            out.push('%');
            out.push_str(directive);
            return Some(out);
        };
        if flags.width.is_some_and(|width| width > limit) {
            return None;
        }
        fields.write(&mut out, &flags, letter);
        if out.len() > limit {
            return None;
        }
        rest = after;
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Modifier {
    None,
    NoPad,
    Pad(char),
    Upper,
    Lower,
}

struct Flags {
    modifier: Modifier,
    width: Option<usize>,
    zone_colon: bool,
}

const NO_FLAGS: Flags = Flags {
    modifier: Modifier::None,
    width: None,
    zone_colon: false,
};

impl Flags {
    fn parse(text: &str) -> Option<(Flags, char, &str)> {
        let mut rest = text;
        let modifier = match take_if(&mut rest, |ch| matches!(ch, '-' | '_' | '0' | '^' | '#')) {
            Some('-') => Modifier::NoPad,
            Some('_') => Modifier::Pad(' '),
            Some('0') => Modifier::Pad('0'),
            Some('^') => Modifier::Upper,
            Some(_) => Modifier::Lower,
            None => Modifier::None,
        };
        let mut width = None;
        while let Some(digit) = take_if(&mut rest, |ch| ch.is_ascii_digit()) {
            let value = width.unwrap_or(0_usize).saturating_mul(10);
            width = Some(value.saturating_add(digit.to_digit(10).unwrap_or(0) as usize));
        }
        let zone_colon = take_if(&mut rest, |ch| ch == 'E').is_some();
        let letter = take_if(&mut rest, |_| true)?;
        let flags = Flags {
            modifier,
            width,
            zone_colon,
        };
        Some((flags, letter, rest))
    }

    /// As in `formatTime`, a width less than the default width gives the
    /// default width, except with the `-` flag.
    fn number(&self, out: &mut String, number: Numeric) {
        let Numeric {
            value,
            default_width: width,
            fill,
        } = number;
        let (pad, least) = match (self.modifier, fill) {
            (Modifier::NoPad, _) => (' ', 0),
            (Modifier::Pad(pad), _) => (pad, width),
            (_, Fill::Spaces) => (' ', width),
            (_, Fill::Zeros) => ('0', width),
            (_, Fill::Unpadded) => ('0', if self.width.is_some() { width } else { 0 }),
        };
        let width = self.width.map_or(least, |width| width.max(least));
        if value < 0 {
            out.push('-');
        }
        let digits = crate::u64_str(value.unsigned_abs());
        out.extend(std::iter::repeat_n(pad, width.saturating_sub(digits.len())));
        out.push_str(&digits);
    }

    fn text(&self, out: &mut String, text: &str) {
        let pad = if self.modifier == Modifier::Pad('0') {
            '0'
        } else {
            ' '
        };
        let width = self.width.unwrap_or(0);
        out.extend(std::iter::repeat_n(pad, width.saturating_sub(text.len())));
        match self.modifier {
            Modifier::Upper => out.push_str(&text.to_ascii_uppercase()),
            Modifier::Lower => out.push_str(&text.to_ascii_lowercase()),
            _ => out.push_str(text),
        }
    }

    /// As in `formatTime`, the width cuts or pads the digits on the right.
    fn fraction(&self, out: &mut String, picoseconds: u64, point: bool) {
        let all = crate::u64_str(picoseconds % 1_000_000_000_000 + 1_000_000_000_000);
        let digits = str_from(&all, 1).trim_end_matches('0');
        let (pad, width) = match self.modifier {
            Modifier::NoPad => (' ', self.width),
            Modifier::Pad(pad) => (pad, Some(self.width.unwrap_or(12))),
            _ => ('0', self.width.or((!point).then_some(12))),
        };
        let digits = width.map_or(digits, |width| str_to(digits, width.min(digits.len())));
        let padding = width.unwrap_or(0).saturating_sub(digits.len());
        if point && digits.len() + padding > 0 {
            out.push('.');
        }
        out.push_str(digits);
        out.extend(std::iter::repeat_n(pad, padding));
    }
}

fn take_if(rest: &mut &str, accept: impl Fn(char) -> bool) -> Option<char> {
    let ch = rest.chars().next().filter(|&ch| accept(ch))?;
    *rest = str_from(rest, ch.len_utf8());
    Some(ch)
}

#[derive(Clone, Copy)]
enum Fill {
    Zeros,
    Spaces,
    Unpadded,
}

struct Numeric {
    value: i64,
    default_width: usize,
    fill: Fill,
}

impl Numeric {
    fn zero(default_width: usize) -> Self {
        Numeric {
            value: 0,
            default_width,
            fill: Fill::Zeros,
        }
    }
}

const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

const EPOCH_WEEK_DAY: usize = 4;

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

const MONTH_STARTS: [i64; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];

struct Fields {
    unix_seconds: i64,
    picoseconds: u64,
    year: i64,
    month: usize,
    day: i64,
    year_day: i64,
    week_day: usize,
    day_seconds: i64,
    iso_year: i64,
    iso_week: i64,
}

impl Fields {
    fn new(time: &Time) -> Self {
        let days = time.unix_seconds.div_euclid(86_400);
        let (year, month, day) = civil_date(days);
        let month = usize::from(month).clamp(1, 12);
        let day = i64::from(day);
        let leap_day = i64::from(month > 2 && is_leap(year));
        let year_day = MONTH_STARTS[month - 1] + day + leap_day;
        let week_day = (days.rem_euclid(7) as usize + EPOCH_WEEK_DAY) % 7;
        let iso_day = (week_day + 6) % 7 + 1;
        let week = (year_day - iso_day as i64 + 10) / 7;
        let (iso_year, iso_week) = if week < 1 {
            (year - 1, iso_weeks(year - 1))
        } else if week > iso_weeks(year) {
            (year + 1, 1)
        } else {
            (year, week)
        };
        Fields {
            unix_seconds: time.unix_seconds,
            picoseconds: time.picoseconds,
            year,
            month,
            day,
            year_day,
            week_day,
            day_seconds: time.unix_seconds.rem_euclid(86_400),
            iso_year,
            iso_week,
        }
    }

    fn write(&self, out: &mut String, flags: &Flags, letter: char) {
        let composite = match letter {
            'c' => "%a %b %e %H:%M:%S %Z %Y",
            'D' | 'x' => "%m/%d/%y",
            'F' => "%Y-%m-%d",
            'r' => "%I:%M:%S %p",
            'R' => "%H:%M",
            'T' | 'X' => "%H:%M:%S",
            _ => return self.write_field(out, flags, letter),
        };
        let mut text = String::new();
        let mut rest = composite;
        while let Some((part, after)) = rest.split_once('%') {
            text.push_str(part);
            let letter = after.chars().next().unwrap_or('%');
            self.write_field(&mut text, &NO_FLAGS, letter);
            rest = str_from(after, 1);
        }
        text.push_str(rest);
        flags.text(out, &text);
    }

    fn write_field(&self, out: &mut String, flags: &Flags, letter: char) {
        let hour = self.day_seconds / 3600;
        let pm = hour >= 12;
        let text = match letter {
            'a' => str_to(DAYS.copy_at(self.week_day), 3),
            'A' => DAYS.copy_at(self.week_day),
            'b' | 'h' => str_to(MONTHS.copy_at(self.month - 1), 3),
            'B' => MONTHS.copy_at(self.month - 1),
            'p' => ["AM", "PM"][usize::from(pm)],
            'P' => ["am", "pm"][usize::from(pm)],
            'Z' => "UTC",
            '%' => "%",
            't' => "\t",
            'n' => "\n",
            'q' | 'Q' => return flags.fraction(out, self.picoseconds, letter == 'Q'),
            'z' => return self.write_zone(out, flags),
            _ => {
                if let Some(number) = self.number(letter) {
                    flags.number(out, number);
                }
                return;
            }
        };
        flags.text(out, text);
    }

    fn write_zone(&self, out: &mut String, flags: &Flags) {
        out.push('+');
        if flags.zone_colon {
            let hours = Flags {
                width: flags.width.map(|width| width.saturating_sub(3)),
                ..*flags
            };
            hours.number(out, Numeric::zero(2));
            out.push_str(":00");
        } else {
            flags.number(out, Numeric::zero(4));
        }
    }

    fn number(&self, letter: char) -> Option<Numeric> {
        let hour = self.day_seconds / 3600;
        let hour12 = (hour + 11) % 12 + 1;
        let week_day = self.week_day as i64;
        let monday_week_day = (week_day + 6) % 7;
        let (value, default_width, fill) = match letter {
            'C' => (self.year.div_euclid(100), 2, Fill::Unpadded),
            'd' => (self.day, 2, Fill::Zeros),
            'e' => (self.day, 2, Fill::Spaces),
            'f' => (self.iso_year.div_euclid(100), 2, Fill::Unpadded),
            'g' => (self.iso_year.rem_euclid(100), 2, Fill::Zeros),
            'G' => (self.iso_year, 4, Fill::Unpadded),
            'H' => (hour, 2, Fill::Zeros),
            'I' => (hour12, 2, Fill::Zeros),
            'j' => (self.year_day, 3, Fill::Zeros),
            'k' => (hour, 2, Fill::Spaces),
            'l' => (hour12, 2, Fill::Spaces),
            'm' => (self.month as i64, 2, Fill::Zeros),
            'M' => (self.day_seconds / 60 % 60, 2, Fill::Zeros),
            's' => (self.unix_seconds, 1, Fill::Unpadded),
            'S' => (self.day_seconds % 60, 2, Fill::Zeros),
            'u' => (monday_week_day + 1, 1, Fill::Zeros),
            'U' => ((self.year_day + 6 - week_day) / 7, 2, Fill::Zeros),
            'V' => (self.iso_week, 2, Fill::Zeros),
            'w' => (week_day, 1, Fill::Zeros),
            'W' => ((self.year_day + 6 - monday_week_day) / 7, 2, Fill::Zeros),
            'y' => (self.year.rem_euclid(100), 2, Fill::Zeros),
            'Y' => (self.year, 4, Fill::Unpadded),
            _ => return None,
        };
        Some(Numeric {
            value,
            default_width,
            fill,
        })
    }
}

fn is_leap(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

fn iso_weeks(year: i64) -> i64 {
    let jan_1 = |year: i64| {
        let before = year - 1;
        (before + before.div_euclid(4) - before.div_euclid(100) + before.div_euclid(400) + 1)
            .rem_euclid(7)
    };
    let starts_on_thursday = jan_1(year) == 4;
    let leap_on_wednesday = is_leap(year) && jan_1(year) == 3;
    52 + i64::from(starts_on_thursday || leap_on_wednesday)
}
