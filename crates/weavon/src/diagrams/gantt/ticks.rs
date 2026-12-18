use std::num::NonZeroU32;

use super::{MAX_CIVIL_DAYS, civil_from_days, days_from_civil, weekday_of};

const MAX_TICKS: usize = 32;

const MAX_TICK_MONTHS: u32 = 12 * 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TickInterval {
    Days(NonZeroU32),
    Weeks(NonZeroU32),
    Months(NonZeroU32),
}

pub(super) fn parse_tick_interval(text: &str) -> crate::StrResult<TickInterval> {
    let unsupported = || {
        weavon_ast::join_text!(
            "the tickInterval '",
            text,
            "' is not N day, N week or N month of up to 10,000 years"
        )
        .into()
    };
    let text = text.trim();
    let split = text
        .find(|c: char| !c.is_ascii_digit())
        .ok_or_else(unsupported)?;
    let (count, unit) = text.split_at(split);
    let unit = unit.trim().to_ascii_lowercase();
    let (interval, max): (fn(NonZeroU32) -> TickInterval, u32) = weavon_ast::match_name! { unit.strip_suffix('s').unwrap_or(&unit),
        "day" => (TickInterval::Days, MAX_CIVIL_DAYS as u32),
        "week" => (TickInterval::Weeks, MAX_CIVIL_DAYS as u32 / 7),
        "month" => (TickInterval::Months, MAX_TICK_MONTHS),
        _ => return Err(unsupported()),
    };
    match count.parse::<NonZeroU32>() {
        Ok(count) if count.get() <= max => Ok(interval(count)),
        _ => Err(unsupported()),
    }
}

pub(super) fn tick_days(
    min_day: f64,
    max_day: f64,
    span: f64,
    interval: Option<TickInterval>,
    week_start: usize,
) -> Vec<i64> {
    let first = min_day.ceil() as i64;
    let last = (max_day + 1e-6).floor() as i64;
    let days = |start: i64, step: u32| -> Vec<i64> {
        (start..=last)
            .step_by(step as usize)
            .take(MAX_TICKS)
            .collect()
    };
    match interval {
        None => {
            let step = pick_tick_step(span);
            days(((min_day / step).ceil() * step) as i64, step as u32)
        }
        Some(TickInterval::Days(count)) => days(first, count.get()),
        Some(TickInterval::Weeks(count)) => {
            let offset = (week_start as i64 - weekday_of(first) as i64).rem_euclid(7);
            days(first + offset, 7 * count.get())
        }
        Some(TickInterval::Months(count)) => {
            let (year, month, day) = civil_from_days(first);
            let (last_year, last_month, _) = civil_from_days(last);
            let months = year * 12 + i64::from(month) - 1 + i64::from(day > 1)
                ..=last_year * 12 + i64::from(last_month) - 1;
            months
                .step_by(count.get() as usize)
                .take(MAX_TICKS)
                .map(|index| {
                    days_from_civil(index.div_euclid(12), (index.rem_euclid(12) + 1) as u32, 1)
                })
                .collect()
        }
    }
}

fn pick_tick_step(span: f64) -> f64 {
    const STEPS: &[f64] = &[
        1.0, 2.0, 3.0, 5.0, 7.0, 14.0, 30.0, 60.0, 90.0, 180.0, 365.0,
    ];
    if !span.is_finite() || span <= 0.0 {
        return 1.0;
    }
    let target = (span / 6.0).max(1.0);
    for &s in STEPS {
        if s >= target {
            return s;
        }
    }
    ((target / 365.0).ceil() * 365.0).max(365.0)
}
