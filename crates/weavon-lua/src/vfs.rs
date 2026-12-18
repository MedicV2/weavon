//! The file system, the clock and the environment of sandboxed mode.
//!
//! In [`Mode::Sandboxed`](crate::Mode::Sandboxed) the Lua libraries `io`,
//! `os` and `package` are Lua code of `sandbox.rs`. That code calls the
//! operations of this module, and each operation calls the [`Host`] of the
//! conversion: a script reads, writes and loads only what the host permits
//! (ADR 30). No operation uses the file system, the environment or the
//! processes of this program directly.

use std::io;
use weavon_ast::slicing::SliceExt as _;

use mlua::{Lua, MultiValue, Value, Variadic};
use weavon_core::{Context, Host, PathKind, StandardStream};

/// The C `errno` value and the C message of an error, as Lua shows them.
fn errno(error: &io::Error) -> (i64, String) {
    use io::ErrorKind as K;
    let (code, text) = match error.kind() {
        K::NotFound => (2, "No such file or directory"),
        K::PermissionDenied => (13, "Permission denied"),
        K::AlreadyExists => (17, "File exists"),
        K::NotADirectory => (20, "Not a directory"),
        K::IsADirectory => (21, "Is a directory"),
        K::InvalidInput | K::InvalidFilename => (22, "Invalid argument"),
        K::FileTooLarge => (27, "File too large"),
        K::DirectoryNotEmpty => (66, "Directory not empty"),
        K::Unsupported => (38, "Function not implemented"),
        _ => return (5, error.to_string()),
    };
    (code, text.to_owned())
}

/// The three results of a failed operation, as `io.open` gives them: nil,
/// the message with the path, and the error number.
fn failure(lua: &Lua, path: &str, error: &io::Error) -> mlua::Result<MultiValue> {
    let (code, text) = errno(error);
    let message = if path.is_empty() {
        text
    } else {
        weavon_ast::join_text!(path, ": ", text)
    };
    Ok(MultiValue::from_iter([
        Value::Nil,
        Value::String(lua.create_string(message)?),
        Value::Integer(code),
    ]))
}

fn success(values: impl IntoIterator<Item = Value>) -> mlua::Result<MultiValue> {
    Ok(MultiValue::from_iter(values))
}

/// Returns argument `index` as text: a path, a name or a format.
fn text(arguments: &[Value], index: usize) -> Result<String, io::Error> {
    match arguments.get(index) {
        Some(Value::String(value)) => std::str::from_utf8(&value.as_bytes())
            .map(str::to_owned)
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput)),
        _ => Err(io::Error::from(io::ErrorKind::InvalidInput)),
    }
}

fn integer(arguments: &[Value], index: usize) -> Option<i64> {
    match arguments.get(index) {
        Some(Value::Integer(value)) => Some(*value),
        Some(Value::Number(value)) if value.fract() == 0.0 => Some(*value as i64),
        _ => None,
    }
}

fn charge(lua: &Lua, steps: usize) -> mlua::Result<()> {
    crate::runtime::charge_host_work(lua, steps as u64)
        .map_err(|error| mlua::Error::runtime(error.text()))
}

const BYTES_PER_STEP: usize = 64;

pub(crate) fn charge_bytes(lua: &Lua, bytes: usize) -> mlua::Result<()> {
    charge(lua, bytes / BYTES_PER_STEP)
}

/// Runs one operation of the Lua code of sandboxed mode.
pub(crate) fn call(
    lua: &Lua,
    context: &mut Context,
    arguments: Variadic<Value>,
) -> mlua::Result<MultiValue> {
    let name = text(&arguments, 0).unwrap_or_default();
    let arguments = arguments.get(1..).unwrap_or_default();
    let path = text(arguments, 0);
    let max_read = read_limit(lua, context);
    let host = context.host();
    weavon_ast::match_name! { name.as_str(),
        "read" => {
            let path = match path {
                Ok(path) => path,
                Err(error) => return failure(lua, "", &error),
            };
            match read(host, &path, max_read) {
                Ok(bytes) => {
                    charge_bytes(lua, bytes.len())?;
                    success([Value::String(lua.create_string(bytes)?)])
                }
                Err(error) => failure(lua, &path, &error),
            }
        },
        "write" => {
            let path = match path {
                Ok(path) => path,
                Err(error) => return failure(lua, "", &error),
            };
            let contents = match arguments.get(1) {
                Some(Value::String(value)) => {
                    charge_bytes(lua, value.as_bytes().len())?;
                    value.as_bytes().to_vec()
                }
                _ => Vec::new(),
            };
            match write(host, &path, &contents) {
                Ok(()) => success([Value::Boolean(true)]),
                Err(error) => failure(lua, &path, &error),
            }
        },
        "exists" => {
            let found = path.is_ok_and(|path| host.file_exists(&path));
            success([Value::Boolean(found)])
        },
        "remove" => {
            let path = match path {
                Ok(path) => path,
                Err(error) => return failure(lua, "", &error),
            };
            match remove(host, &path) {
                Ok(()) => success([Value::Boolean(true)]),
                Err(error) => failure(lua, &path, &error),
            }
        },
        "rename" => {
            let (from, to) = match (path, text(arguments, 1)) {
                (Ok(from), Ok(to)) => (from, to),
                (Err(error), _) | (_, Err(error)) => return failure(lua, "", &error),
            };
            match host.rename(&from, &to) {
                Ok(()) => success([Value::Boolean(true)]),
                Err(error) => failure(lua, &from, &error),
            }
        },
        "getenv" => {
            let value = match path {
                Ok(name) => host.environment_variable(&name),
                Err(_) => None,
            };
            match value {
                Some(value) => success([Value::String(lua.create_string(value.as_str())?)]),
                None => success([Value::Nil]),
            }
        },
        "time" => success([Value::Integer(host.current_time().unix_seconds)]),
        "clock" => {
            let time = host.processor_time().unwrap_or_default();
            success([Value::Number(time.as_secs_f64())])
        },
        "mktime" => {
            let offset = i64::from(host.current_time().utc_offset_minutes) * 60;
            let fields: Vec<i64> = (0..6)
                .map(|index| integer(arguments, index).unwrap_or(0))
                .collect();
            match make_time(&fields, offset) {
                Some(seconds) => success([Value::Integer(seconds)]),
                None => success([Value::Nil]),
            }
        },
        "date" => date(lua, host, arguments),
        "tmpname" => match temporary_name(host) {
            Ok(path) => success([Value::String(lua.create_string(path)?)]),
            Err(error) => failure(lua, "", &error),
        },
        "stdout" | "stderr" => {
            let stream = if name == "stdout" {
                StandardStream::Output
            } else {
                StandardStream::Error
            };
            if let Some(Value::String(bytes)) = arguments.first() {
                charge_bytes(lua, bytes.as_bytes().len())?;
                host.write_standard_stream(stream, &bytes.as_bytes());
            }
            success([Value::Boolean(true)])
        },
        other => Err(mlua::Error::runtime(weavon_ast::join_text!(
            "internal error: unknown sandbox operation ",
            other
        ))),
    }
}

/// The largest file that one read of a script loads: 32 MiB, half the
/// memory limit of the state and the input limit of the conversion, the
/// smallest of the three. The host allocates the bytes before the memory
/// limit of the state sees them, so the read needs its own limit.
pub(crate) const MAX_READ_BYTES: usize = 32 << 20;

/// Returns the read limit of the state for the conversion of `context`.
fn read_limit(lua: &Lua, context: &Context) -> usize {
    let memory = lua
        .app_data_ref::<crate::RuntimeLimits>()
        .and_then(|limits| limits.max_memory)
        .unwrap_or(64 << 20);
    let input = usize::try_from(context.limits.max_input_size).unwrap_or(usize::MAX);
    input.min(memory / 2).min(MAX_READ_BYTES)
}

/// Writes a regular (or not-yet-existing) file through the host. A
/// directory, a FIFO, and a device give an error before the host opens
/// them, so neither an explicit write nor a `__gc` finalizer can block
/// while Lua hooks are disabled.
fn write(host: &mut dyn Host, path: &str, contents: &[u8]) -> io::Result<()> {
    match host.path_kind(path, true) {
        Ok(PathKind::Directory) => return Err(io::Error::from(io::ErrorKind::IsADirectory)),
        Ok(PathKind::File) if !is_regular(host, path) => {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        Err(error)
            if !matches!(
                error.kind(),
                io::ErrorKind::NotFound
                    | io::ErrorKind::Unsupported
                    | io::ErrorKind::PermissionDenied
            ) =>
        {
            return Err(error);
        }
        _ => {}
    }
    host.write_file(path, contents)
}

/// Reads a regular file of at most `max_bytes` bytes through the host. A
/// directory, a FIFO and a device give an error before the host opens
/// them: a FIFO without a writer blocks the open, and a device can give
/// bytes without end.
fn read(host: &mut dyn Host, path: &str, max_bytes: usize) -> io::Result<Vec<u8>> {
    match host.path_kind(path, true) {
        Ok(PathKind::Directory) => return Err(io::Error::from(io::ErrorKind::IsADirectory)),
        Ok(PathKind::File) if !is_regular(host, path) => {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        _ => {}
    }
    host.read_file_limited(path, max_bytes)
}

/// Returns `true` only when the host confirms that the object at `path`
/// (following symbolic links) is a regular file, or when the host does not
/// implement `is_regular_file` (`Unsupported`). Any other error or non-regular
/// file returns `false` so writes and reads fail closed.
fn is_regular(host: &mut dyn Host, path: &str) -> bool {
    let target = match host.path_kind(path, false) {
        Ok(PathKind::SymbolicLink) => match host.canonical_path(path) {
            Ok(target) => target.to_string(),
            Err(_) => return false,
        },
        _ => path.to_owned(),
    };
    match host.is_regular_file(&target) {
        Ok(true) => true,
        Err(error) if error.kind() == io::ErrorKind::Unsupported => true,
        _ => false,
    }
}

/// Removes a file or an empty directory, as the C function `remove` does.
fn remove(host: &mut dyn Host, path: &str) -> io::Result<()> {
    match host.remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) => {
            if host.path_kind(path, false).ok() == Some(PathKind::Directory) {
                host.remove_directory(path, false)
            } else {
                Err(error)
            }
        }
    }
}

fn temporary_name(host: &mut dyn Host) -> io::Result<String> {
    let directory = host
        .environment_variable("TMPDIR")
        .or_else(|| host.environment_variable("TEMP"))
        .or_else(|| host.environment_variable("TMP"))
        .map(|value| value.trim_end_matches(['/', '\\']).to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "/tmp".to_owned());
    let mut last = io::Error::from(io::ErrorKind::AlreadyExists);
    for attempt in 0u32..100 {
        let random = host.random_bytes(4);
        let mut suffix: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        suffix.push_str(&format!("{attempt:02x}"));
        let path = weavon_ast::join_text!(directory, "/lua_", suffix);
        if host.file_exists(&path) {
            continue;
        }
        match host.write_file(&path, b"") {
            Ok(()) => return Ok(path),
            Err(error) => last = error,
        }
    }
    Err(last)
}

/// Returns the days from 1970-01-01 to a date of the proleptic Gregorian
/// calendar.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let month_index = (month + 9) % 12;
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The seconds of `os.time` for the fields year, month, day, hour, minute
/// and second of local time, with `offset` seconds east of UTC. Fields
/// out of range carry over, as `mktime` does. `None` when the result does
/// not fit.
fn make_time(fields: &[i64], offset: i64) -> Option<i64> {
    let [year, month, day, hour, minute, second] = <[i64; 6]>::try_from(fields).ok()?;
    if year.unsigned_abs() > 1 << 40 || month.unsigned_abs() > 1 << 40 {
        return None;
    }
    let month_zero = month.checked_sub(1)?;
    let year = year.checked_add(month_zero.div_euclid(12))?;
    let month = month_zero.rem_euclid(12) + 1;
    let days = days_from_civil(year, month, 1).checked_add(day.checked_sub(1)?)?;
    days.checked_mul(86_400)?
        .checked_add(hour.checked_mul(3600)?)?
        .checked_add(minute.checked_mul(60)?)?
        .checked_add(second)?
        .checked_sub(offset)
}

/// The broken-down time of `os.date`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Tm {
    year: i64,
    month: u8,
    day: u8,
    hour: i64,
    minute: i64,
    second: i64,
    /// The day of the week, 0 for Sunday.
    weekday: i64,
    /// The day of the year, 0 for January 1.
    yearday: i64,
}

fn broken_down(seconds: i64) -> Tm {
    let days = seconds.div_euclid(86_400);
    let rest = seconds.rem_euclid(86_400);
    let (year, month, day) = weavon_core::shared::civil_date(days);
    Tm {
        year,
        month,
        day,
        hour: rest / 3600,
        minute: rest % 3600 / 60,
        second: rest % 60,
        weekday: (days + 4).rem_euclid(7),
        yearday: days - days_from_civil(year, 1, 1),
    }
}

const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
pub(crate) const MONTHS: [&str; 12] = [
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

fn is_leap(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

/// The ISO 8601 week-based year and week number of `tm`.
fn iso_week(tm: &Tm) -> (i64, i64) {
    let monday_weekday = (tm.weekday + 6) % 7;
    let week = (tm.yearday - monday_weekday + 10) / 7;
    if week < 1 {
        let previous = tm.year - 1;
        let days = if is_leap(previous) { 366 } else { 365 };
        let shifted = Tm {
            year: previous,
            yearday: tm.yearday + days,
            ..*tm
        };
        return (previous, (shifted.yearday - monday_weekday + 10) / 7);
    }
    let days = if is_leap(tm.year) { 366 } else { 365 };
    if week == 53 && tm.yearday - monday_weekday + 3 >= days {
        return (tm.year + 1, 1);
    }
    (tm.year, week)
}

trait Sink {
    fn put(&mut self, bytes: &[u8]);
}

impl Sink for Vec<u8> {
    fn put(&mut self, bytes: &[u8]) {
        self.extend_from_slice(bytes);
    }
}

impl Sink for usize {
    fn put(&mut self, bytes: &[u8]) {
        *self += bytes.len();
    }
}

/// Appends `value` as decimal digits, left-padded with `pad` to at least `width` characters.
#[inline(never)]
fn push_int(out: &mut impl Sink, value: i64, width: usize, pad: u8) {
    let neg = value < 0;
    let mut n = value.unsigned_abs();
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    loop {
        i -= 1;
        *buf.at_mut(i) = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    let digits = buf.at(i..);
    let total = digits.len() + usize::from(neg);
    if neg && pad == b'0' {
        out.put(b"-");
    }
    for _ in total..width {
        out.put(&[pad]);
    }
    if neg && pad != b'0' {
        out.put(b"-");
    }
    out.put(digits);
}

fn strftime(format: &[u8], tm: &Tm, offset: i64, out: &mut impl Sink) -> Result<(), usize> {
    let mut index = 0;
    while let Some(&byte) = format.get(index) {
        index += 1;
        if byte != b'%' {
            out.put(&[byte]);
            continue;
        }
        let at = index;
        let mut spec = *format.get(index).ok_or(at)?;
        index += 1;
        if spec == b'E' || spec == b'O' {
            let permitted: &[u8] = if spec == b'E' {
                b"cCxXyY"
            } else {
                b"deHImMSuUVwWy"
            };
            spec = *format.get(index).ok_or(at)?;
            if !permitted.contains(&spec) {
                return Err(at);
            }
            index += 1;
        }
        let compound: Option<&[u8]> = match spec {
            b'c' => Some(b"%a %b %e %H:%M:%S %Y"),
            b'D' | b'x' => Some(b"%m/%d/%y"),
            b'F' => Some(b"%Y-%m-%d"),
            b'r' => Some(b"%I:%M:%S %p"),
            b'R' => Some(b"%H:%M"),
            b'T' | b'X' => Some(b"%H:%M:%S"),
            _ => None,
        };
        if let Some(sub) = compound {
            strftime(sub, tm, offset, out)?;
            continue;
        }
        let weekday = WEEKDAYS.at(tm.weekday as usize).as_bytes();
        let month = MONTHS.at(usize::from(tm.month) - 1).as_bytes();
        match spec {
            b'a' => out.put(&weekday[..3]),
            b'A' => out.put(weekday),
            b'b' | b'h' => out.put(&month[..3]),
            b'B' => out.put(month),
            b'C' => push_int(out, tm.year.div_euclid(100), 2, b'0'),
            b'd' => push_int(out, i64::from(tm.day), 2, b'0'),
            b'e' => push_int(out, i64::from(tm.day), 2, b' '),
            b'g' => push_int(out, iso_week(tm).0.rem_euclid(100), 2, b'0'),
            b'G' => push_int(out, iso_week(tm).0, 0, b'0'),
            b'H' => push_int(out, tm.hour, 2, b'0'),
            b'I' => push_int(out, (tm.hour + 11) % 12 + 1, 2, b'0'),
            b'j' => push_int(out, tm.yearday + 1, 3, b'0'),
            b'm' => push_int(out, i64::from(tm.month), 2, b'0'),
            b'M' => push_int(out, tm.minute, 2, b'0'),
            b'n' => out.put(b"\n"),
            b'p' => out.put(if tm.hour < 12 { b"AM" } else { b"PM" }),
            b'S' => push_int(out, tm.second, 2, b'0'),
            b't' => out.put(b"\t"),
            b'u' => push_int(out, if tm.weekday == 0 { 7 } else { tm.weekday }, 0, b'0'),
            b'U' => push_int(out, (tm.yearday + 7 - tm.weekday) / 7, 2, b'0'),
            b'V' => push_int(out, iso_week(tm).1, 2, b'0'),
            b'w' => push_int(out, tm.weekday, 0, b'0'),
            b'W' => push_int(out, (tm.yearday + 7 - (tm.weekday + 6) % 7) / 7, 2, b'0'),
            b'y' => push_int(out, tm.year.rem_euclid(100), 2, b'0'),
            b'Y' => push_int(out, tm.year, 0, b'0'),
            b'z' => {
                out.put(if offset < 0 { b"-" } else { b"+" });
                let minutes = offset.abs() / 60;
                push_int(out, minutes / 60, 2, b'0');
                push_int(out, minutes % 60, 2, b'0');
            }
            b'Z' => {
                if offset == 0 {
                    out.put(b"GMT");
                }
            }
            b'%' => out.put(b"%"),
            _ => return Err(at),
        }
    }
    Ok(())
}

fn date(lua: &Lua, host: &mut dyn Host, arguments: &[Value]) -> mlua::Result<MultiValue> {
    let now = host.current_time();
    let given = match arguments.first() {
        Some(Value::String(format)) => Some(format.as_bytes()),
        _ => None,
    };
    let format = given.as_deref().unwrap_or(b"%c");
    charge(lua, format.len())?;
    let seconds = integer(arguments, 1).unwrap_or(now.unix_seconds);
    let (format, offset, skipped) = match format.strip_prefix(b"!") {
        Some(rest) => (rest, 0, 1),
        None => (format, i64::from(now.utc_offset_minutes) * 60, 0),
    };
    let tm = broken_down(seconds.saturating_add(offset));
    if format.split(|&byte| byte == 0).next() == Some(b"*t") {
        let table = lua.create_table()?;
        for (key, value) in [
            ("year", Value::Integer(tm.year)),
            ("month", Value::Integer(i64::from(tm.month))),
            ("day", Value::Integer(i64::from(tm.day))),
            ("hour", Value::Integer(tm.hour)),
            ("min", Value::Integer(tm.minute)),
            ("sec", Value::Integer(tm.second)),
            ("wday", Value::Integer(tm.weekday + 1)),
            ("yday", Value::Integer(tm.yearday + 1)),
            ("isdst", Value::Boolean(false)),
        ] {
            crate::push::set_value(&table, key, value)?;
        }
        return success([Value::Table(table)]);
    }
    let mut length = 0;
    if let Err(at) = strftime(format, &tm, offset, &mut length) {
        let position = i64::try_from(at + skipped + 1).unwrap_or(i64::MAX);
        return success([Value::Nil, Value::Integer(position)]);
    }
    let output_and_lua_copy = length.saturating_mul(2);
    if crate::tree::check_can_alloc_lua(lua, output_and_lua_copy).is_err() {
        return success([Value::Nil]);
    }
    let mut out = Vec::with_capacity(length);
    let _ = strftime(format, &tm, offset, &mut out);
    success([Value::String(lua.create_string(out)?)])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn format(spec: &str, seconds: i64) -> String {
        let mut out = Vec::new();
        strftime(spec.as_bytes(), &broken_down(seconds), 0, &mut out).unwrap_or_default();
        String::from_utf8(out).unwrap_or_default()
    }

    #[test]
    fn dates_use_the_c_locale_forms() {
        // 2026-12-03 23:43:07 UTC was a Thursday, day 337 of the year.
        let time = 1_796_341_387;
        assert_eq!(format("%c", time), "Thu Dec  3 23:43:07 2026");
        assert_eq!(format("%Y-%m-%d %H:%M:%S", time), "2026-12-03 23:43:07");
        assert_eq!(
            format("%x %X %p %j %u %w %a %A %b %B", time),
            "12/03/26 23:43:07 PM 337 4 4 Thu Thursday Dec December"
        );
        assert_eq!(
            format("%G-W%V %U %W %z %Z %%", time),
            "2026-W49 48 48 +0000 GMT %"
        );
        assert_eq!(format("%G %V", 1_609_459_200), "2020 53");
        assert_eq!(format("%F %T", 0), "1970-01-01 00:00:00");
        assert_eq!(format("%F", -86_400), "1969-12-31");
        let mut out = 0;
        assert_eq!(strftime(b"a%Q", &broken_down(0), 0, &mut out), Err(2));
        assert_eq!(strftime(b"%Ez", &broken_down(0), 0, &mut out), Err(1));
        assert_eq!(strftime(b"%E", &broken_down(0), 0, &mut out), Err(1));
        assert_eq!(strftime(b"%", &broken_down(0), 0, &mut out), Err(1));
    }

    #[test]
    fn os_time_fields_carry_over_as_mktime_does() {
        assert_eq!(make_time(&[1970, 1, 1, 0, 0, 0], 0), Some(0));
        assert_eq!(make_time(&[2026, 12, 3, 23, 43, 7], 0), Some(1_796_341_387));
        assert_eq!(
            make_time(&[2026, 13, 1, 0, 0, 0], 0),
            make_time(&[2027, 1, 1, 0, 0, 0], 0)
        );
        assert_eq!(
            make_time(&[2026, 3, 0, 0, 0, 0], 0),
            make_time(&[2026, 2, 28, 0, 0, 0], 0)
        );
        assert_eq!(make_time(&[1970, 1, 1, 1, 0, 0], 3600), Some(0));
        assert_eq!(make_time(&[i64::MAX, 1, 1, 0, 0, 0], 0), None);
    }
}
