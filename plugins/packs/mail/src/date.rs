//! Dates of the message formats as ISO 8601 text.
//!
//! - A Windows FILETIME (`.msg`, TNEF properties) is UTC, as in `2024-03-05T14:30:00Z`.
//! - A TNEF date record has no time zone, as in `2024-03-05T14:30:00`.
//! - An RFC 5322 `Date` keeps its offset, as in `2024-03-05T14:30:00+01:00`. The
//!   offset `-0000` stays `-00:00`, which RFC 3339 also reads as UTC with
//!   an unknown local offset.

const FILETIME_UNIX_OFFSET: i64 = 11_644_473_600;
const DAYS_PER_400_YEARS: i64 = 146_097;
const DAYS_FROM_0000_03_01_TO_1970: i64 = 719_468;
const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DateTime {
    year: i64,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
}

impl DateTime {
    fn new(year: i64, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> Option<Self> {
        let valid = (1..=9999).contains(&year)
            && (1..=12).contains(&month)
            && (1..=days_in_month(year, month)).contains(&day)
            && hour < 24
            && minute < 60
            && second < 61;
        valid.then_some(DateTime {
            year,
            month,
            day,
            hour,
            minute,
            second: second.min(59),
        })
    }

    fn format(self, zone: &str) -> String {
        let DateTime {
            year,
            month,
            day,
            hour,
            minute,
            second,
        } = self;
        format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}{zone}")
    }
}

fn is_leap(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        2 if is_leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let shifted = days + DAYS_FROM_0000_03_01_TO_1970;
    let era = shifted.div_euclid(DAYS_PER_400_YEARS);
    let day_of_era = shifted.rem_euclid(DAYS_PER_400_YEARS);
    let year_of_era = (day_of_era - day_of_era / (4 * 365) + day_of_era / (100 * 365 + 24)
        - day_of_era / (DAYS_PER_400_YEARS - 1))
        / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_from_march = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_from_march + 2) / 5 + 1) as u32;
    let month = if month_from_march < 10 {
        month_from_march + 3
    } else {
        month_from_march - 9
    } as u32;
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// Returns a Windows FILETIME, a count of 100 ns from 1601-01-01 UTC, as
/// ISO 8601 text.
pub(crate) fn from_filetime(ticks: u64) -> Option<String> {
    if ticks == 0 {
        return None;
    }
    let seconds = i64::try_from(ticks / 10_000_000).ok()? - FILETIME_UNIX_OFFSET;
    let (year, month, day) = civil_from_days(seconds.div_euclid(86_400));
    let time = seconds.rem_euclid(86_400) as u32;
    DateTime::new(year, month, day, time / 3600, time / 60 % 60, time % 60)
        .map(|date| date.format("Z"))
}

pub(crate) fn from_record(fields: [u16; 6]) -> Option<String> {
    let [year, month, day, hour, minute, second] = fields.map(u32::from);
    DateTime::new(i64::from(year), month, day, hour, minute, second).map(|date| date.format(""))
}

/// Returns an RFC 5322 date, with the obsolete forms of section 4.3, as
/// ISO 8601 text.
pub(crate) fn from_rfc5322(text: &str) -> Option<String> {
    let text = text.split('(').next().unwrap_or_default();
    let mut tokens = text
        .split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|token| !token.is_empty())
        .peekable();
    if tokens
        .peek()
        .is_some_and(|token| token.starts_with(|c: char| c.is_ascii_alphabetic()))
    {
        tokens.next();
    }
    let day = number(tokens.next()?, 1, 2)?;
    let month_name = tokens.next()?.to_ascii_lowercase();
    let month = MONTHS.iter().position(|&name| name == month_name)? as u32 + 1;
    let year_token = tokens.next()?;
    let year = i64::from(number(year_token, 2, 4)?);
    let year = match year_token.len() {
        2 if year < 50 => year + 2000,
        2 | 3 => year + 1900,
        _ => year,
    };
    let mut clock = tokens.next()?.split(':');
    let hour = number(clock.next()?, 1, 2)?;
    let minute = number(clock.next()?, 2, 2)?;
    let second = clock
        .next()
        .map_or(Some(0), |second| number(second, 2, 2))?;
    if clock.next().is_some() {
        return None;
    }
    let zone = zone(tokens.next().unwrap_or("-0000"))?;
    DateTime::new(year, month, day, hour, minute, second).map(|date| date.format(&zone))
}

fn number(token: &str, min_len: usize, max_len: usize) -> Option<u32> {
    let valid = (min_len..=max_len).contains(&token.len())
        && token.bytes().all(|byte| byte.is_ascii_digit());
    valid.then(|| token.parse().ok()).flatten()
}

fn zone(token: &str) -> Option<String> {
    let named = match token.to_ascii_uppercase().as_str() {
        "UT" | "GMT" | "Z" => Some("+0000"),
        "EDT" => Some("-0400"),
        "EST" | "CDT" => Some("-0500"),
        "CST" | "MDT" => Some("-0600"),
        "MST" | "PDT" => Some("-0700"),
        "PST" => Some("-0800"),
        name if name.len() == 1 && name.bytes().all(|b| b.is_ascii_alphabetic()) => Some("-0000"),
        _ => None,
    };
    let token = named.unwrap_or(token);
    let (sign, digits) = token.split_at_checked(1)?;
    if !matches!(sign, "+" | "-") || digits.len() != 4 {
        return None;
    }
    let hours = number(digits.get(..2)?, 2, 2)?;
    let minutes = number(digits.get(2..)?, 2, 2)?;
    (hours < 24 && minutes < 60).then(|| format!("{sign}{hours:02}:{minutes:02}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filetimes_become_utc_dates() {
        assert_eq!(from_filetime(0), None);
        assert_eq!(
            from_filetime(116_444_736_000_000_000).as_deref(),
            Some("1970-01-01T00:00:00Z")
        );
        assert_eq!(
            from_filetime(133_541_226_000_000_000).as_deref(),
            Some("2024-03-05T14:30:00Z")
        );
        assert_eq!(from_filetime(1).as_deref(), Some("1601-01-01T00:00:00Z"));
        assert_eq!(from_filetime(u64::MAX), None);
    }

    #[test]
    fn records_are_checked_for_range() {
        assert_eq!(
            from_record([2024, 2, 29, 23, 59, 58]).as_deref(),
            Some("2024-02-29T23:59:58")
        );
        assert_eq!(from_record([2023, 2, 29, 0, 0, 0]), None);
        assert_eq!(from_record([2024, 13, 1, 0, 0, 0]), None);
        assert_eq!(from_record([0, 1, 1, 0, 0, 0]), None);
    }

    #[test]
    fn rfc5322_dates_keep_their_offset() {
        let cases = [
            (
                "Tue, 5 Mar 2024 14:30:00 +0100",
                "2024-03-05T14:30:00+01:00",
            ),
            ("5 Mar 2024 14:30 -0000", "2024-03-05T14:30:00-00:00"),
            (
                "Tue, 05 Mar 24 14:30:07 GMT (UTC)",
                "2024-03-05T14:30:07+00:00",
            ),
            ("Fri, 21 Nov 97 09:55:06 PST", "1997-11-21T09:55:06-08:00"),
            (
                "Thu,\r\n 13\r\n Feb\r\n 1969\r\n 23:32:54 -0330",
                "1969-02-13T23:32:54-03:30",
            ),
        ];
        for (text, iso) in cases {
            assert_eq!(from_rfc5322(text).as_deref(), Some(iso), "{text}");
        }
        for text in [
            "",
            "yesterday",
            "31 Feb 2024 10:00 +0000",
            "5 Mar 2024 25:00 +0000",
            "5 Mar 2024 10:00 +2400",
            "5 Mar 2024 10:00:00:00 +0000",
        ] {
            assert_eq!(from_rfc5322(text), None, "{text}");
        }
    }
}
