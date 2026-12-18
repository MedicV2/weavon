//! Mermaid Gantt charts (`gantt`): parser and SVG timeline renderer.
//!
//! Supports `title`, `dateFormat`, `axisFormat`, `section`, task status flags
//! (`done`, `active`, `crit`, `milestone`), explicit start/end dates,
//! `after <id>` dependencies, durations (`5d`, `2w`, `12h`, etc.), timeline
//! header ticks, gridlines, and horizontal task bars / milestone diamonds.

use super::budget::Budget;
use super::graph::{Limits, MAX_GROUPS, check_label};
use super::source::strip_comment;
use super::svg::{Anchor, FONT_SIZE, Svg, text_width};
use super::theme::Theme;
use weavon_ast::slicing::SliceExt as _;

mod excludes;
mod ticks;
use excludes::Excludes;
use ticks::{TickInterval, parse_tick_interval, tick_days};

const ROW_H: f64 = 28.0;
const SECTION_H: f64 = 26.0;
const HEADER_H: f64 = 30.0;
const TITLE_H: f64 = 32.0;
const BAR_H: f64 = 18.0;
const BAR_FONT: f64 = 11.5;
const AXIS_FONT: f64 = 11.0;

/// Maximum supported duration, timeline span, and calendar day offset (~10,000 years).
const MAX_DURATION_DAYS: f64 = 3_652_425.0;
const MAX_TIMELINE_DAY: f64 = 3_652_425.0;
const MAX_TIMELINE_SPAN_DAYS: f64 = 3_652_425.0;
const MIN_CIVIL_DAYS: i64 = -3_652_425;
const MAX_CIVIL_DAYS: i64 = 3_652_425;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct TaskFlags {
    done: bool,
    active: bool,
    crit: bool,
    milestone: bool,
}

#[derive(Debug, Clone)]
struct Task {
    label: String,
    section: Option<usize>,
    flags: TaskFlags,
    start_day: f64,
    end_day: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DateOrder {
    Ymd,
    Dmy,
    Mdy,
}

#[derive(Debug, Clone, Copy)]
struct Axis<'a> {
    format: Option<&'a str>,
    interval: Option<TickInterval>,
    week_start: usize,
}

/// Parses a Mermaid `gantt` chart and renders it to SVG.
pub(crate) fn render_gantt(
    body: &[(usize, &str)],
    limits: Limits,
    ids: &str,
    theme: &Theme,
    budget: &Budget,
) -> crate::StrResult<String> {
    let mut title: Option<String> = None;
    let mut date_order = DateOrder::Ymd;
    let mut axis_format: Option<String> = None;
    let mut tick_interval: Option<TickInterval> = None;
    let mut week_start: usize = 0;
    let mut sections: Vec<String> = Vec::new();
    let mut current_section: Option<usize> = None;
    let mut tasks: Vec<Task> = Vec::new();
    let mut task_ends: Vec<(String, f64)> = Vec::new();
    let mut last_end: Option<f64> = None;
    let mut has_calendar_dates = false;
    let mut excludes = Excludes::default();

    for &(line_number, raw_line) in body {
        budget.step()?;
        let line = strip_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        let fail = |msg: crate::StrErr| msg.at_line(line_number);
        let (first, rest) = match line.split_once(char::is_whitespace) {
            Some((f, r)) => (f, r.trim()),
            None => (line, ""),
        };

        weavon_ast::match_name! { first,
            "title" => {
                if !rest.is_empty() {
                    check_label(rest).map_err(fail)?;
                    title = Some(rest.to_owned());
                }
                continue;
            },
            "dateFormat" => {
                date_order = parse_date_format(rest).map_err(fail)?;
                continue;
            },
            "axisFormat" => {
                if !rest.is_empty() {
                    check_label(rest).map_err(fail)?;
                    axis_format = Some(rest.to_owned());
                }
                continue;
            },
            "section" => {
                if sections.len() >= MAX_GROUPS {
                    return Err(fail(
                        format!(
                            "the Gantt chart has more than {MAX_GROUPS} sections (the group limit)"
                        )
                        .into(),
                    ));
                }
                check_label(rest).map_err(fail)?;
                sections.push(rest.to_owned());
                current_section = Some(sections.len() - 1);
                continue;
            },
            "tickInterval" => {
                tick_interval = Some(parse_tick_interval(rest).map_err(fail)?);
                continue;
            },
            "weekday" => {
                week_start = weekday_number(rest)
                    .ok_or_else(|| fail(weavon_ast::join_text!("unknown weekday '", rest, "'").into()))?;
                continue;
            },
            "excludes" => {
                excludes.add(rest, date_order).map_err(fail)?;
                continue;
            },
            "weekend" => {
                excludes.set_weekend(rest).map_err(fail)?;
                continue;
            },
            "todayMarker" | "accTitle" | "accDescr" | "click" => continue,
            _ => {}
        }

        // Task line: `Task Name : meta...`
        let Some((name, meta)) = line.split_once(':') else {
            let shown = super::prefix(line, 28);
            return Err(fail(
                weavon_ast::join_text!("cannot read Gantt statement '", shown, "'").into(),
            ));
        };
        if tasks.len() >= limits.max_nodes {
            return Err(weavon_ast::join_text!(
                "the Gantt chart has more than ",
                limits.max_nodes,
                " tasks (the node limit)"
            )
            .into());
        }
        let label = name.trim();
        if label.is_empty() {
            return Err(fail("a Gantt task has no name".into()));
        }
        check_label(label).map_err(fail)?;

        let task = parse_task(
            label,
            meta,
            current_section,
            date_order,
            &excludes,
            &task_ends,
            last_end,
            &mut has_calendar_dates,
        )
        .map_err(fail)?;

        if let Some(id) = task.0 {
            match task_ends.binary_search_by(|(k, _)| k.as_str().cmp(id.as_str())) {
                Ok(i) => task_ends[i].1 = task.1.end_day,
                Err(i) => task_ends.insert(i, (id, task.1.end_day)),
            }
        }
        last_end = Some(task.1.end_day);
        tasks.push(task.1);
    }

    if tasks.is_empty() {
        return Err("the Gantt chart has no tasks".into());
    }

    draw_gantt(
        title.as_deref(),
        &sections,
        &tasks,
        has_calendar_dates,
        Axis {
            format: axis_format.as_deref(),
            interval: tick_interval,
            week_start,
        },
        ids,
        theme,
        budget,
    )
}

fn parse_date_format(fmt: &str) -> crate::StrResult<DateOrder> {
    let unsupported = || {
        weavon_ast::join_text!(
            "the dateFormat '",
            fmt,
            "' is not YYYY, MM and DD in any order with an optional HH:mm or HH:mm:ss"
        )
        .into()
    };
    let fmt = fmt.trim();
    let date = match fmt.split_once([' ', 'T']) {
        Some((date, "HH:mm" | "HH:mm:ss")) => date,
        Some(_) => return Err(unsupported()),
        None => fmt,
    };
    let sep = date
        .chars()
        .find(|c| matches!(c, '-' | '/' | '.'))
        .ok_or_else(unsupported)?;
    let mut order = String::with_capacity(3);
    for field in date.split(sep) {
        let kind = weavon_ast::match_name! { field,
            "YYYY" => 'Y',
            "MM" | "M" => 'M',
            "DD" | "D" => 'D',
            _ => return Err(unsupported()),
        };
        if order.contains(kind) {
            return Err(unsupported());
        }
        order.push(kind);
    }
    weavon_ast::match_name! { order.as_str(),
        "YMD" => Ok(DateOrder::Ymd),
        "DMY" => Ok(DateOrder::Dmy),
        "MDY" => Ok(DateOrder::Mdy),
        _ => Err(unsupported()),
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "each input of one task is a separate argument"
)]
fn parse_task(
    label: &str,
    meta: &str,
    section: Option<usize>,
    date_order: DateOrder,
    excludes: &Excludes,
    task_ends: &[(String, f64)],
    last_end: Option<f64>,
    has_calendar_dates: &mut bool,
) -> crate::StrResult<(Option<String>, Task)> {
    let mut flags = TaskFlags::default();
    let mut tokens: Vec<&str> = Vec::new();
    for raw in meta.split(',') {
        let tok = raw.trim();
        if tok.is_empty() {
            continue;
        }
        weavon_ast::match_name! { tok,
            "done" => flags.done = true,
            "active" => flags.active = true,
            "crit" => flags.crit = true,
            "milestone" => flags.milestone = true,
            "vert" => {},
            _ => tokens.push(tok),
        }
    }

    let mut id: Option<String> = None;
    let mut start: Option<f64> = None;
    let mut end: Option<f64> = None;
    let mut duration: Option<f64> = None;

    for tok in tokens {
        if let Some(after_rest) = tok.strip_prefix("after ") {
            let mut max_end: Option<f64> = None;
            for dep in after_rest.split_whitespace() {
                let dep_end = task_ends
                    .binary_search_by(|(k, _)| k.as_str().cmp(dep))
                    .ok()
                    .map(|i| task_ends[i].1)
                    .ok_or_else(|| weavon_ast::join_text!("unknown task dependency '", dep, "'"))?;
                max_end = Some(max_end.map_or(dep_end, |cur| cur.max(dep_end)));
            }
            if let Some(val) = max_end {
                start = Some(val);
            }
        } else if let Some(day) = parse_date(tok, date_order)? {
            *has_calendar_dates = true;
            if start.is_none() {
                start = Some(day);
            } else if end.is_none() {
                end = Some(day);
            }
        } else if let Some(dur) = parse_duration(tok)? {
            if duration.replace(dur).is_some() {
                return Err("a Gantt task has more than one duration".into());
            }
        } else if id.is_none() {
            id = Some(tok.to_owned());
        }
    }

    let start_day = start.or(last_end).unwrap_or(0.0);
    let end_day = if flags.milestone {
        start_day
    } else if let Some(e) = end {
        if e < start_day {
            return Err(weavon_ast::join_text!(
                "the Gantt task '",
                label,
                "' ends before it starts"
            )
            .into());
        }
        e.max(start_day + 0.5)
    } else if let Some(d) = duration {
        excludes.task_end(start_day, d.max(0.25))
    } else {
        excludes.task_end(start_day, 1.0)
    };
    if !start_day.is_finite()
        || !end_day.is_finite()
        || !(-MAX_TIMELINE_DAY..=MAX_TIMELINE_DAY).contains(&start_day)
        || !(-MAX_TIMELINE_DAY..=MAX_TIMELINE_DAY).contains(&end_day)
        || !(end_day - start_day).is_finite()
        || (end_day - start_day) > MAX_TIMELINE_SPAN_DAYS
    {
        return Err("Gantt task dates exceed the supported timeline range".into());
    }

    Ok((
        id,
        Task {
            label: label.to_owned(),
            section,
            flags,
            start_day,
            end_day,
        },
    ))
}

/// Parses a duration such as `5d`, `2w`, `12h`, `30m`, `1M` into days.
///
/// Uses character-safe suffix stripping so multibyte Unicode task IDs never
/// slice inside a UTF-8 code point, and rejects out-of-range durations.
fn parse_duration(tok: &str) -> crate::StrResult<Option<f64>> {
    let tok = tok.trim();
    let Some(unit) = tok.chars().next_back() else {
        return Ok(None);
    };
    let (num_str, multiplier) = match unit {
        'd' | 'D' => (tok.strip_suffix(unit), 1.0),
        'w' | 'W' => (tok.strip_suffix(unit), 7.0),
        'h' | 'H' => (tok.strip_suffix(unit), 1.0 / 24.0),
        'm' => (tok.strip_suffix(unit), 1.0 / (24.0 * 60.0)),
        'M' => (tok.strip_suffix(unit), 30.0),
        'y' | 'Y' => (tok.strip_suffix(unit), 365.0),
        _ => return Ok(None),
    };
    let Some(num_str) = num_str else {
        return Ok(None);
    };
    if num_str.is_empty()
        || !num_str.bytes().any(|b| b.is_ascii_digit())
        || !num_str
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'+' | b'-' | b'e' | b'E'))
    {
        return Ok(None);
    }
    let Ok(val) = num_str.parse::<f64>() else {
        return Ok(None);
    };
    if !val.is_finite() || val < 0.0 {
        return Err(
            weavon_ast::join_text!("Gantt task duration '", tok, "' is out of range").into(),
        );
    }
    let days = val * multiplier;
    if !days.is_finite() || days > MAX_DURATION_DAYS {
        return Err(weavon_ast::join_text!(
            "Gantt task duration '",
            tok,
            "' exceeds the supported limit"
        )
        .into());
    }
    Ok(Some(days))
}

/// An invalid time of day is an error: the oracle rejects it too, and
/// dropping it would move the task silently.
fn parse_date(tok: &str, order: DateOrder) -> crate::StrResult<Option<f64>> {
    let trimmed = tok.trim();
    let (date_part, time_part) = trimmed
        .split_once([' ', 'T'])
        .map_or((trimmed, None), |(d, t)| (d, Some(t)));
    let sep = if date_part.contains('-') {
        '-'
    } else if date_part.contains('/') {
        '/'
    } else if date_part.contains('.') {
        '.'
    } else {
        return Ok(None);
    };
    let mut parts = date_part.split(sep);
    let (Some(a), Some(b), Some(c), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Ok(None);
    };
    let (year, month, day) = match order {
        DateOrder::Ymd => (a, b, c),
        DateOrder::Dmy => (c, b, a),
        DateOrder::Mdy => (c, a, b),
    };
    if year.len() != 4 || !year.bytes().all(|b| b.is_ascii_digit()) {
        return Ok(None);
    }
    let (Ok(year), Ok(month), Ok(day)) = (year.parse(), month.parse(), day.parse()) else {
        return Ok(None);
    };
    if year == 0 || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return Ok(None);
    }
    let mut days = days_from_civil(year, month, day) as f64;
    if let Some(t) = time_part {
        let Some((hh, mm)) = t.split_once(':') else {
            return Err(weavon_ast::join_text!("the time '", t, "' is not HH:mm").into());
        };
        let (Ok(h), Ok(m)) = (
            hh.parse::<f64>(),
            mm.split(':').next().unwrap_or("0").parse::<f64>(),
        ) else {
            return Err(weavon_ast::join_text!("the time '", t, "' is not a number").into());
        };
        if !(0.0..=24.0).contains(&h) || !(0.0..=59.0).contains(&m) {
            return Err(weavon_ast::join_text!("the time '", t, "' is not a valid time").into());
        }
        days += (h + m / 60.0) / 24.0;
    }
    Ok(Some(days))
}

/// Howard Hinnant's Gregorian calendar algorithm: days since 1970-01-01.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = (y - era * 400) as u64;
    let m = u64::from(month);
    let d = u64::from(day);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

/// Inverse of [`days_from_civil`]: returns `(year, month, day)`.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let clamped = days.clamp(MIN_CIVIL_DAYS, MAX_CIVIL_DAYS);
    let z = clamped + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m as u32, d as u32)
}

const MONTH_NAMES: [&str; 12] = [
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

const WEEKDAY_NAMES: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

const EPOCH_WEEKDAY: i64 = 4;

fn weekday_number(name: &str) -> Option<usize> {
    WEEKDAY_NAMES
        .iter()
        .position(|day| day.eq_ignore_ascii_case(name))
}

fn weekday_of(days: i64) -> usize {
    ((days.rem_euclid(7) + EPOCH_WEEKDAY) % 7) as usize
}

const MIDNIGHT: &str = "12:00:00 AM";

fn month_name(month: u32) -> &'static str {
    MONTH_NAMES[(month as usize).clamp(1, 12) - 1]
}

fn abbreviation(name: &str) -> &str {
    name.get(..3).unwrap_or(name)
}

fn midnight_field(specifier: char) -> Option<&'static str> {
    Some(match specifier {
        'H' | 'M' | 'S' => "00",
        'k' => " 0",
        'I' | 'l' => "12",
        'L' => "000",
        'f' => "000000",
        'p' => "AM",
        'X' => MIDNIGHT,
        _ => return None,
    })
}

fn format_tick_day(day: f64, is_calendar: bool, axis_format: Option<&str>) -> String {
    let clamped_day = if day.is_finite() {
        day.clamp(MIN_CIVIL_DAYS as f64, MAX_CIVIL_DAYS as f64)
            .round() as i64
    } else {
        0
    };
    if !is_calendar {
        return weavon_ast::join_text!("Day ", clamped_day);
    }
    match axis_format {
        Some(format) => format_axis_day(format, clamped_day),
        None => {
            let (_, month, d) = civil_from_days(clamped_day);
            format!("{} {d:02}", abbreviation(month_name(month)))
        }
    }
}

pub(crate) fn format_axis_day(format: &str, days: i64) -> String {
    let (year, month, day) = civil_from_days(days);
    let weekday = weekday_of(days);
    let monday_weekday = (weekday + 6) % 7;
    let day_of_year = days - days_from_civil(year, 1, 1) + 1;
    use std::fmt::Write as _;
    let mut out = String::with_capacity(format.len() + 8);
    let mut chars = format.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        let Some(specifier) = chars.next() else {
            out.push('%');
            break;
        };
        match specifier {
            'Y' => {
                let _ = write!(out, "{year:04}");
            }
            'y' => {
                let _ = write!(out, "{:02}", year.rem_euclid(100));
            }
            'm' => {
                let _ = write!(out, "{month:02}");
            }
            'd' => {
                let _ = write!(out, "{day:02}");
            }
            'e' => {
                let _ = write!(out, "{day:2}");
            }
            'b' => out.push_str(abbreviation(month_name(month))),
            'B' => out.push_str(month_name(month)),
            'a' => out.push_str(abbreviation(WEEKDAY_NAMES.copy_at(weekday))),
            'A' => out.push_str(WEEKDAY_NAMES.copy_at(weekday)),
            'j' => {
                let _ = write!(out, "{day_of_year:03}");
            }
            'q' => {
                let _ = write!(out, "{}", (month - 1) / 3 + 1);
            }
            'u' => {
                let _ = write!(out, "{}", monday_weekday + 1);
            }
            'w' => {
                let _ = write!(out, "{weekday}");
            }
            'U' => {
                let _ = write!(out, "{:02}", (day_of_year + 6 - weekday as i64) / 7);
            }
            'W' => {
                let _ = write!(out, "{:02}", (day_of_year + 6 - monday_weekday as i64) / 7);
            }
            'x' => {
                let _ = write!(out, "{month}/{day}/{year}");
            }
            'c' => {
                let _ = write!(out, "{month}/{day}/{year}, {MIDNIGHT}");
            }
            's' => {
                let _ = write!(out, "{}", days * 86_400);
            }
            'Q' => {
                let _ = write!(out, "{}", days * 86_400_000);
            }
            '%' => out.push('%'),
            other => match midnight_field(other) {
                Some(field) => out.push_str(field),
                None => {
                    out.push('%');
                    out.push(other);
                }
            },
        }
    }
    out
}

#[allow(
    clippy::too_many_arguments,
    reason = "the chart keeps its parsed parts as separate arguments"
)]
fn draw_gantt(
    title: Option<&str>,
    sections: &[String],
    tasks: &[Task],
    is_calendar: bool,
    axis: Axis<'_>,
    ids: &str,
    theme: &Theme,
    budget: &Budget,
) -> crate::StrResult<String> {
    let mut min_day = f64::INFINITY;
    let mut max_day = f64::NEG_INFINITY;
    for t in tasks {
        min_day = min_day.min(t.start_day);
        max_day = max_day.max(t.end_day);
    }
    if !min_day.is_finite() || !max_day.is_finite() {
        return Err("the Gantt chart has non-finite task dates".into());
    }
    let raw_span = max_day - min_day;
    if !raw_span.is_finite() || raw_span > MAX_TIMELINE_SPAN_DAYS {
        return Err("the Gantt chart timeline span exceeds the supported range".into());
    }
    let mut span = raw_span.max(1.0);
    // Add slight right breathing room for milestones / labels at the end.
    let pad_days = (span * 0.06).max(0.5);
    max_day += pad_days;
    span = max_day - min_day;
    if !max_day.is_finite() || !span.is_finite() || span <= 0.0 {
        return Err("the Gantt chart timeline span exceeds the supported range".into());
    }

    // Build visual rows (section headers interleaved with tasks).
    let mut rows: Vec<Row<'_>> = Vec::new();
    let mut last_sec: Option<usize> = None;
    for task in tasks {
        budget.step()?;
        if task.section != last_sec {
            if let Some(sec_idx) = task.section
                && let Some(sec_name) = sections.get(sec_idx)
            {
                rows.push(Row::Section(sec_name.as_str()));
            }
            last_sec = task.section;
        }
        rows.push(Row::Task(task));
    }

    // Measure label column width.
    let bar_scale = BAR_FONT / FONT_SIZE;
    let mut label_col_w = 130.0_f64;
    for row in &rows {
        let w = match row {
            Row::Section(s) => text_width(s) + 24.0,
            Row::Task(t) => text_width(&t.label) * bar_scale + 30.0,
        };
        label_col_w = label_col_w.max(w);
    }
    label_col_w = label_col_w.min(260.0);

    let timeline_w = 520.0_f64;
    let total_w = label_col_w + timeline_w + 24.0;
    let top_y = if title.is_some() { TITLE_H } else { 0.0 };
    let grid_top = top_y + HEADER_H;
    let rows_h: f64 = rows
        .iter()
        .map(|r| match r {
            Row::Section(_) => SECTION_H,
            Row::Task(_) => ROW_H,
        })
        .sum();
    let grid_bottom = grid_top + rows_h;
    let timeline = Timeline {
        min_day,
        max_day,
        span,
        label_col_w,
        timeline_w,
        total_w,
        top_y,
        grid_top,
        grid_bottom,
    };

    let mut svg = Svg::new(ids, *theme);

    // Clean white backdrop.
    svg.rect_styled(
        0.0,
        0.0,
        total_w,
        grid_bottom + 8.0,
        0.0,
        theme.background,
        "none",
        false,
    );

    // Title.
    if let Some(t) = title {
        svg.text_styled(
            total_w / 2.0,
            TITLE_H / 2.0,
            t,
            Anchor::Middle,
            16.0,
            theme.ink,
            true,
            false,
        );
    }

    // Timeline header bar.
    svg.rect_styled(
        0.0,
        top_y,
        total_w,
        HEADER_H,
        0.0,
        theme.header_fill,
        theme.grid_axis,
        false,
    );

    // Alternating row and section backgrounds.
    let mut y = grid_top;
    let mut task_row_idx = 0usize;
    for row in &rows {
        match row {
            Row::Section(_) => {
                svg.rect_styled(
                    0.0,
                    y,
                    total_w,
                    SECTION_H,
                    0.0,
                    theme.section_fill,
                    "none",
                    false,
                );
                svg.line_styled((0.0, y), (total_w, y), theme.grid_axis, false);
                y += SECTION_H;
            }
            Row::Task(_) => {
                if task_row_idx % 2 == 1 {
                    svg.rect_styled(
                        0.0,
                        y,
                        total_w,
                        ROW_H,
                        0.0,
                        theme.surface_alt,
                        "none",
                        false,
                    );
                }
                task_row_idx += 1;
                y += ROW_H;
            }
        }
    }

    draw_ticks(&mut svg, &timeline, is_calendar, axis);

    // Left sidebar divider & outer border.
    svg.line_styled(
        (label_col_w, top_y),
        (label_col_w, grid_bottom),
        theme.grid_axis,
        false,
    );
    svg.rect_styled(
        0.0,
        top_y,
        total_w,
        grid_bottom - top_y,
        0.0,
        "none",
        theme.grid_axis,
        false,
    );

    draw_rows(&mut svg, &rows, &timeline, budget);
    budget.check()?;

    let aria = title.unwrap_or("Gantt chart");
    svg.finish(aria)
}

enum Row<'a> {
    Section(&'a str),
    Task(&'a Task),
}

struct Timeline {
    min_day: f64,
    max_day: f64,
    span: f64,
    label_col_w: f64,
    timeline_w: f64,
    total_w: f64,
    top_y: f64,
    grid_top: f64,
    grid_bottom: f64,
}

impl Timeline {
    fn day_to_x(&self, day: f64) -> f64 {
        self.label_col_w + ((day - self.min_day) / self.span) * self.timeline_w
    }
}

fn draw_ticks(svg: &mut Svg, timeline: &Timeline, is_calendar: bool, axis: Axis<'_>) {
    let theme = svg.theme();
    let &Timeline {
        min_day,
        max_day,
        span,
        label_col_w,
        total_w,
        top_y,
        grid_top,
        grid_bottom,
        ..
    } = timeline;
    let mut prev_label_right = label_col_w;
    let ticks = tick_days(min_day, max_day, span, axis.interval, axis.week_start);
    for (tick_count, day) in ticks.into_iter().enumerate() {
        let tick = day as f64;
        let x = timeline.day_to_x(tick);
        svg.line_styled((x, grid_top), (x, grid_bottom), theme.grid, false);
        let text = format_tick_day(tick, is_calendar, axis.format);
        let label_w = text_width(&text) * (AXIS_FONT / FONT_SIZE);
        let (label_x, anchor, left, right) = if x - label_w / 2.0 < label_col_w + 4.0 {
            let start = label_col_w + 4.0;
            (start, Anchor::Start, start, start + label_w)
        } else if x + label_w / 2.0 > total_w - 4.0 {
            let end = total_w - 4.0;
            (end, Anchor::End, end - label_w, end)
        } else {
            (x, Anchor::Middle, x - label_w / 2.0, x + label_w / 2.0)
        };
        if left >= prev_label_right + 4.0 || tick_count == 0 {
            svg.text_styled(
                label_x,
                top_y + HEADER_H / 2.0,
                &text,
                anchor,
                AXIS_FONT,
                theme.muted,
                false,
                false,
            );
            prev_label_right = right;
        }
    }
}

fn draw_rows(svg: &mut Svg, rows: &[Row<'_>], timeline: &Timeline, budget: &Budget) {
    let theme = svg.theme();
    let &Timeline {
        label_col_w,
        grid_top,
        ..
    } = timeline;
    let mut y = grid_top;
    for row in rows {
        if budget.spent() {
            break;
        }
        match row {
            Row::Section(name) => {
                svg.text_styled(
                    10.0,
                    y + SECTION_H / 2.0,
                    name,
                    Anchor::Start,
                    12.5,
                    theme.ink,
                    true,
                    false,
                );
                y += SECTION_H;
            }
            Row::Task(task) => {
                let mid_y = y + ROW_H / 2.0;
                svg.text_styled(
                    label_col_w - 10.0,
                    mid_y,
                    &task.label,
                    Anchor::End,
                    BAR_FONT,
                    theme.ink,
                    false,
                    false,
                );

                let x0 = timeline.day_to_x(task.start_day);
                if task.flags.milestone {
                    let r = 7.5;
                    svg.polygon_styled(
                        &[
                            (x0, mid_y - r),
                            (x0 + r, mid_y),
                            (x0, mid_y + r),
                            (x0 - r, mid_y),
                        ],
                        theme.milestone_fill,
                        theme.milestone_stroke,
                    );
                } else {
                    let x1 = timeline.day_to_x(task.end_day);
                    let bar_w = (x1 - x0).max(6.0);
                    let (fill, stroke) = task_colors(theme, task.flags);
                    svg.rect_styled(
                        x0,
                        mid_y - BAR_H / 2.0,
                        bar_w,
                        BAR_H,
                        3.0,
                        fill,
                        stroke,
                        false,
                    );
                }
                y += ROW_H;
            }
        }
    }
}

fn task_colors(theme: Theme, flags: TaskFlags) -> (&'static str, &'static str) {
    if flags.crit && flags.done {
        (theme.task_crit_done_fill, theme.task_crit_done_stroke)
    } else if flags.crit {
        (theme.task_crit_fill, theme.task_crit_stroke)
    } else if flags.done {
        (theme.task_done_fill, theme.task_done_stroke)
    } else if flags.active {
        (theme.task_active_fill, theme.task_active_stroke)
    } else {
        (theme.task_fill, theme.task_stroke)
    }
}
