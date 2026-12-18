use super::{DateOrder, parse_date, weekday_number, weekday_of};
use weavon_ast::slicing::EditExt as _;
use weavon_ast::slicing::SliceExt as _;

const MAX_RANGES: usize = 256;

const STEPS_PER_RANGE: usize = 2 * 7 + 1;

const MAX_STEPS: usize = STEPS_PER_RANGE * (MAX_RANGES + 1);

#[derive(Debug, Clone, Copy, Default)]
enum Weekend {
    Friday,
    #[default]
    Saturday,
}

impl Weekend {
    fn days(self) -> [usize; 2] {
        match self {
            Weekend::Friday => [5, 6],
            Weekend::Saturday => [6, 0],
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct Excludes {
    weekdays: [bool; 7],
    weekends: bool,
    weekend: Weekend,
    ranges: Vec<(i64, i64)>,
}

impl Excludes {
    pub(super) fn add(&mut self, text: &str, order: DateOrder) -> crate::StrResult<()> {
        for item in text.split(',').map(str::trim) {
            if item.eq_ignore_ascii_case("weekends") {
                self.weekends = true;
            } else if let Some(weekday) = weekday_number(item) {
                self.weekdays[weekday] = true;
            } else if let Some((first, last)) = item.split_once(" to ") {
                if let (Some(first), Some(last)) =
                    (parse_date(first, order)?, parse_date(last, order)?)
                {
                    if last < first {
                        return Err(weavon_ast::join_text!(
                            "the excluded range '",
                            item,
                            "' ends before it starts"
                        )
                        .into());
                    }
                    self.exclude(first, last)?;
                }
            } else if let Some(day) = parse_date(item, order)? {
                self.exclude(day, day)?;
            }
        }
        Ok(())
    }

    pub(super) fn set_weekend(&mut self, text: &str) -> crate::StrResult<()> {
        self.weekend = if text.eq_ignore_ascii_case("friday") {
            Weekend::Friday
        } else if text.eq_ignore_ascii_case("saturday") {
            Weekend::Saturday
        } else {
            return Err(weavon_ast::join_text!(
                "the weekend '",
                text,
                "' is not friday or saturday"
            )
            .into());
        };
        Ok(())
    }

    fn exclude(&mut self, first: f64, last: f64) -> crate::StrResult<()> {
        let (first, last) = (first.floor() as i64, last.floor() as i64);
        let start = self.ranges.partition_point(|&(_, end)| end + 1 < first);
        let touching = self.ranges[start..].partition_point(|&(begin, _)| begin <= last + 1);
        if touching == 0 && self.ranges.len() >= MAX_RANGES {
            return Err(weavon_ast::join_text!(
                "the Gantt chart excludes more than ",
                MAX_RANGES,
                " separate dates and date ranges"
            )
            .into());
        }
        let merged = self
            .ranges
            .drain(start..start + touching)
            .fold((first, last), |(first, last), (begin, end)| {
                (first.min(begin), last.max(end))
            });
        self.ranges.insert_at(start, merged);
        Ok(())
    }

    fn skips_weekday(&self, weekday: usize) -> bool {
        self.weekdays.copy_at(weekday) || (self.weekends && self.weekend.days().contains(&weekday))
    }

    pub(super) fn task_end(&self, start: f64, duration: f64) -> f64 {
        let working_days = (0..7).filter(|&day| !self.skips_weekday(day)).count();
        if working_days == 0 || (working_days == 7 && self.ranges.is_empty()) {
            return start + duration;
        }
        let week = working_days as f64;
        let (mut time, mut left) = (start, duration);
        for _ in 0..MAX_STEPS {
            let day = time.floor() as i64;
            let next = self
                .ranges
                .get(self.ranges.partition_point(|&(_, end)| end < day))
                .copied();
            let rest_of_day = (day + 1) as f64 - time;
            if let Some((first, last)) = next
                && first <= day
            {
                time = (last + 1) as f64;
            } else if self.skips_weekday(weekday_of(day)) {
                time = (day + 1) as f64;
            } else if left <= rest_of_day {
                return time + left;
            } else {
                left -= rest_of_day;
                let free_weeks = next.map_or(i64::MAX, |(first, _)| (first - day - 1) / 7);
                let weeks = free_weeks.min((left / week).ceil() as i64 - 1);
                time = (day + 1 + 7 * weeks) as f64;
                left -= week * weeks as f64;
            }
        }
        time + left
    }
}
