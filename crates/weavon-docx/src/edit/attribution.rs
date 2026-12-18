use std::fmt;

use weavon_archive::xml::{escape_xml_attr, first_invalid_xml_char};
use weavon_core::shared::civil_date;

const SECONDS_PER_DAY: i64 = 86_400;

/// The author and the time of a tracked change or a comment, as the
/// `w:author` and `w:date` attributes of ECMA-376 Part 1 hold them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attribution {
    author: String,
    date: String,
}

/// An author or a date that an [`Attribution`] cannot hold.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum AttributionError {
    /// The author is empty.
    EmptyAuthor,
    /// The author has a character that XML 1.0 does not allow, at this byte
    /// offset.
    InvalidChar {
        /// The byte offset in the author.
        offset: usize,
    },
    /// The date is not an `xsd:dateTime` or a date from year 0001 to 9999.
    Date(String),
}

impl Attribution {
    /// Returns the attribution of `author` at `date`. The date is an
    /// `xsd:dateTime` such as `2026-12-17T09:30:00Z`, or a calendar date
    /// such as `2026-12-17`, which means midnight UTC.
    ///
    /// # Errors
    ///
    /// The author is empty or has a character that XML 1.0 does not allow,
    /// or the date has another form.
    pub fn new(author: impl Into<String>, date: &str) -> Result<Self, AttributionError> {
        let author = author.into();
        if author.is_empty() {
            return Err(AttributionError::EmptyAuthor);
        }
        if let Some((offset, _)) = first_invalid_xml_char(&author) {
            return Err(AttributionError::InvalidChar { offset });
        }
        let date = xsd_date_time(date).ok_or_else(|| AttributionError::Date(date.to_owned()))?;
        Ok(Attribution { author, date })
    }

    /// Returns the attribution of `author` at the UTC time `unix_seconds`.
    ///
    /// # Errors
    ///
    /// The author is not valid as for [`Attribution::new`], or the time is
    /// not in the years 0001 to 9999.
    pub fn at_unix_time(
        author: impl Into<String>,
        unix_seconds: i64,
    ) -> Result<Self, AttributionError> {
        let (year, month, day) = civil_date(unix_seconds.div_euclid(SECONDS_PER_DAY));
        let seconds = unix_seconds.rem_euclid(SECONDS_PER_DAY).unsigned_abs();
        let date = if (1..=9999).contains(&year) {
            weavon_data::iso_datetime(year, month, day, seconds)
        } else {
            unix_seconds.to_string()
        };
        Attribution::new(author, &date)
    }

    /// The author.
    pub fn author(&self) -> &str {
        &self.author
    }

    /// The date, an `xsd:dateTime`.
    pub fn date(&self) -> &str {
        &self.date
    }

    pub(super) fn push_attributes(
        &self,
        word: &super::scan::WordPrefix,
        id: u32,
        out: &mut String,
    ) {
        let prefix = &word.prefix;
        out.push_str(&word.declaration);
        out.push_str(&format!(" {prefix}id=\"{id}\" {prefix}author=\""));
        push_attribute_value(&self.author, out);
        out.push_str(&format!("\" {prefix}date=\"{}\"", self.date));
    }
}

/// Escapes an attribute value so that a parser reads each tab, line feed,
/// and carriage return back (XML 1.0 section 3.3.3).
fn push_attribute_value(value: &str, out: &mut String) {
    for ch in value.chars() {
        match ch {
            '\t' => out.push_str("&#9;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            _ => escape_xml_attr(ch.encode_utf8(&mut [0; 4]), out),
        }
    }
}

impl fmt::Display for AttributionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AttributionError::EmptyAuthor => f.write_str("the author is empty"),
            AttributionError::InvalidChar { offset } => write!(
                f,
                "the author has a character that XML 1.0 does not allow at byte {offset}"
            ),
            AttributionError::Date(date) => write!(
                f,
                "the date {date} is not an ISO 8601 date and time such as 2026-12-17T09:30:00Z"
            ),
        }
    }
}

impl std::error::Error for AttributionError {}

/// XML Schema Part 2 section 3.2.7 sets the `xsd:dateTime` rules, for
/// example no year 0000 and a time zone from -14:00 to +14:00.
fn xsd_date_time(value: &str) -> Option<String> {
    let (date, time) = match value.split_once('T') {
        Some((date, time)) => (date, Some(time)),
        None => (value, None),
    };
    let [year, month, day] = fixed_width_numbers(date, '-', [4, 2, 2])?;
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        _ => return None,
    };
    if year == 0 || day == 0 || day > days_in_month {
        return None;
    }
    let Some(time) = time else {
        return Some(format!("{date}T00:00:00Z"));
    };
    let (clock, zone) = time.split_at(time.find(['Z', '+', '-']).unwrap_or(time.len()));
    let (clock, fraction) = clock.split_once('.').unwrap_or((clock, "0"));
    let [hours, minutes, seconds] = fixed_width_numbers(clock, ':', [2, 2, 2])?;
    let valid_zone = match zone.as_bytes() {
        [] | [b'Z'] => true,
        [b'+' | b'-', rest @ ..] => std::str::from_utf8(rest)
            .ok()
            .and_then(|rest| fixed_width_numbers(rest, ':', [2, 2]))
            .is_some_and(|[zone_hours, zone_minutes]| {
                zone_minutes < 60 && (zone_hours, zone_minutes) <= (14, 0)
            }),
        _ => false,
    };
    let valid = hours < 24
        && minutes < 60
        && seconds < 60
        && !fraction.is_empty()
        && fraction.bytes().all(|byte| byte.is_ascii_digit())
        && valid_zone;
    valid.then(|| value.to_owned())
}

fn fixed_width_numbers<const N: usize>(
    value: &str,
    separator: char,
    digits: [usize; N],
) -> Option<[u32; N]> {
    let mut parts = value.split(separator);
    let mut numbers = [0; N];
    for (number, width) in numbers.iter_mut().zip(digits) {
        let part = parts.next()?;
        if part.len() != width || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        *number = part.parse().ok()?;
    }
    parts.next().is_none().then_some(numbers)
}

#[cfg(test)]
mod tests {
    use super::{Attribution, AttributionError};

    #[test]
    fn a_date_is_an_xsd_date_time_or_a_calendar_date() {
        for (date, stored) in [
            ("2026-12-17T09:30:00Z", "2026-12-17T09:30:00Z"),
            (
                "2026-12-17T09:30:00.25+05:30",
                "2026-12-17T09:30:00.25+05:30",
            ),
            ("2026-12-17T09:30:00", "2026-12-17T09:30:00"),
            ("2024-02-29", "2024-02-29T00:00:00Z"),
        ] {
            assert_eq!(Attribution::new("Ada", date).unwrap().date(), stored);
        }
        for date in [
            "",
            "2026-12-17T25:00:00Z",
            "2026-13-01",
            "2023-02-29",
            "0000-01-01",
            "2026-12-17T09:30Z",
            "2026-12-17T09:30:00.Z",
            "2026-12-17T09:30:00+15:00",
            "2026-12-17 09:30:00",
        ] {
            assert_eq!(
                Attribution::new("Ada", date),
                Err(AttributionError::Date(date.to_owned())),
                "{date}"
            );
        }
    }

    #[test]
    fn a_unix_time_is_a_utc_date_time() {
        let at = Attribution::at_unix_time("Ada", 1_797_499_800).unwrap();
        assert_eq!(at.date(), "2026-12-17T09:30:00Z");
        assert!(Attribution::at_unix_time("Ada", i64::MIN).is_err());
    }

    #[test]
    fn an_author_is_not_empty_and_holds_only_xml_characters() {
        assert_eq!(
            Attribution::new("", "2026-12-17"),
            Err(AttributionError::EmptyAuthor)
        );
        assert_eq!(
            Attribution::new("A\u{1}", "2026-12-17"),
            Err(AttributionError::InvalidChar { offset: 1 })
        );
        let mut out = String::new();
        Attribution::new("A \"&\"\tB\nC", "2026-12-17")
            .unwrap()
            .push_attributes(
                &super::super::scan::WordPrefix {
                    prefix: "w:".into(),
                    declaration: String::new(),
                },
                7,
                &mut out,
            );
        assert_eq!(
            out,
            r#" w:id="7" w:author="A &quot;&amp;&quot;&#9;B&#10;C" w:date="2026-12-17T00:00:00Z""#
        );
    }
}
