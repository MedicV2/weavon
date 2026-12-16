use super::{EntityKind, Found, Scan, digits_end, is_space, spaces_end};
use crate::error::IndexError;

const MONTHS: [(&str, u32); 24] = [
    ("january", 1),
    ("jan", 1),
    ("february", 2),
    ("feb", 2),
    ("march", 3),
    ("mar", 3),
    ("april", 4),
    ("apr", 4),
    ("may", 5),
    ("june", 6),
    ("jun", 6),
    ("july", 7),
    ("jul", 7),
    ("august", 8),
    ("aug", 8),
    ("september", 9),
    ("sept", 9),
    ("sep", 9),
    ("october", 10),
    ("oct", 10),
    ("november", 11),
    ("nov", 11),
    ("december", 12),
    ("dec", 12),
];

pub(super) fn dates(scan: &Scan<'_>, found: &mut Found<'_>) -> Result<(), IndexError> {
    iso_dates(scan, found)?;
    for (name, month) in MONTHS {
        for start in scan.words(name) {
            if scan.text[start..]
                .chars()
                .next()
                .is_some_and(char::is_uppercase)
            {
                written_date(scan, start, start + name.len(), month, found)?;
            }
        }
    }
    Ok(())
}

fn iso_dates(scan: &Scan<'_>, found: &mut Found<'_>) -> Result<(), IndexError> {
    let bytes = scan.text.as_bytes();
    for (dash, _) in scan.text.match_indices('-') {
        let Some(start) = dash.checked_sub(4) else {
            continue;
        };
        let end = start + 10;
        let shape = bytes.get(start..end).is_some_and(|date| {
            date.iter().enumerate().all(|(index, &b)| {
                if index == 4 || index == 7 {
                    b == b'-'
                } else {
                    b.is_ascii_digit()
                }
            })
        });
        if !shape || !scan.boundary_before(start) || !scan.boundary_after(end) {
            continue;
        }
        let number = |range: std::ops::Range<usize>| scan.text[range].parse::<u32>().ok();
        if let (Some(year), Some(month), Some(day)) = (
            number(start..start + 4),
            number(start + 5..start + 7),
            number(start + 8..end),
        ) && let Some(key) = date_key(year, month, day)
        {
            found.push(scan.entity(EntityKind::Date, key, start..end))?;
        }
    }
    Ok(())
}

fn written_date(
    scan: &Scan<'_>,
    start: usize,
    end: usize,
    month: u32,
    found: &mut Found<'_>,
) -> Result<(), IndexError> {
    let text = scan.text;
    let end = if text[end..].starts_with('.') {
        end + 1
    } else {
        end
    };
    let day_after = spaces_end(text, end);
    if day_after > end
        && let Some((day, day_end)) = day_number(scan, day_after)
        && let Some((year, year_end)) = year_after(scan, day_end)
        && let Some(key) = date_key(year, month, day)
    {
        return found.push(scan.entity(EntityKind::Date, key, start..year_end));
    }
    if let Some((day, day_start)) = day_before(scan, start)
        && let Some((year, year_end)) = year_after(scan, end)
        && let Some(key) = date_key(year, month, day)
    {
        found.push(scan.entity(EntityKind::Date, key, day_start..year_end))?;
    }
    Ok(())
}

fn day_number(scan: &Scan<'_>, at: usize) -> Option<(u32, usize)> {
    let end = digits_end(scan.text, at);
    if end == at || end - at > 2 {
        return None;
    }
    let day = scan.text[at..end].parse().ok()?;
    let end = ["st", "nd", "rd", "th"]
        .iter()
        .find(|suffix| scan.lower[end..].starts_with(*suffix))
        .map_or(end, |suffix| end + suffix.len());
    scan.boundary_after(end).then_some((day, end))
}

fn day_before(scan: &Scan<'_>, month_start: usize) -> Option<(u32, usize)> {
    let head = scan.lower[..month_start].trim_end_matches(is_space);
    if head.len() == month_start {
        return None;
    }
    let head = match head.strip_suffix("day of") {
        Some(rest) if rest.ends_with(is_space) => rest.trim_end_matches(is_space),
        _ => head,
    };
    let start = head.trim_end_matches(char::is_alphabetic);
    let start = start.len() - start.bytes().rev().take_while(u8::is_ascii_digit).count();
    let (day, end) = day_number(scan, start)?;
    (end == head.len() && scan.boundary_before(start)).then_some((day, start))
}

fn year_after(scan: &Scan<'_>, at: usize) -> Option<(u32, usize)> {
    let text = scan.text;
    let at = if text[at..].starts_with(',') {
        at + 1
    } else {
        at
    };
    let year_start = spaces_end(text, at);
    let year_end = digits_end(text, year_start);
    if year_start == at || year_end - year_start != 4 || !scan.boundary_after(year_end) {
        return None;
    }
    Some((text[year_start..year_end].parse().ok()?, year_end))
}

fn date_key(year: u32, month: u32, day: u32) -> Option<String> {
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        _ => return None,
    };
    (year >= 1000 && (1..=days).contains(&day)).then(|| format!("{year:04}-{month:02}-{day:02}"))
}
