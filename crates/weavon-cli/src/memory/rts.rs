//! The run time system options of Pandoc in compat mode, which come from
//! `+RTS ... -RTS` on the command line and from the `GHCRTS` variable.
//!
//! Pandoc reads these options before its own options.

use weavon::ast::slicing::SliceExt as _;
use weavon::memory::MemoryLimit;

const OPTION_EXIT_CODE: i32 = 1;

/// The smallest heap limit that Pandoc accepts, in bytes. Pandoc rounds a
/// limit down to a multiple of this size.
const MIN_HEAP: u64 = 4096;

/// The allocation area of Pandoc when `-A` does not set it. Under this size
/// a heap limit gives a warning.
const ALLOCATION_AREA: f64 = (8_u64 << 20) as f64;

/// The largest value of a size option that the oracle reads as a signed
/// number.
const SIGNED_MAX: u64 = i64::MAX as u64;

#[derive(Debug, PartialEq)]
struct Options {
    args: Vec<String>,
    max_heap: Option<u64>,
    warnings: String,
    /// `--info` stops the program with exit 0 after the options.
    info: bool,
}

enum Effect {
    Ignored,
    MaxHeap(u64),
    AllocationArea(f64),
    Info,
    Warning(String),
    /// The oracle reads the other options of the same source, then stops
    /// with exit 1 and the usage text of its run time system.
    Error(String),
    /// The oracle stops at once with exit 1.
    Stop(String),
}

/// An error in `GHCRTS` comes before `--version`.
pub(crate) fn no_options(mode: weavon::CompatMode) -> bool {
    mode.is_native() || std::env::var_os("GHCRTS").is_none()
}

pub(crate) fn apply(program: &str, args: &mut Vec<String>) -> Option<i32> {
    let variable = std::env::var(crate::native::COMPAT_VARIABLE).ok();
    let rest = args.get(1..).unwrap_or_default();
    let (mode, ..) =
        crate::native::resolve_mode_with_origin(rest, variable.as_deref(), program).ok()?;
    if mode.is_native() {
        return None;
    }
    let ghcrts = std::env::var("GHCRTS").ok();
    let options = match read(program, rest, ghcrts.as_deref()) {
        Ok(options) => options,
        Err(message) => {
            let _ = crate::stderr::text(&message);
            return Some(OPTION_EXIT_CODE);
        }
    };
    if !super::child::in_child() {
        let _ = crate::stderr::text(&options.warnings);
    }
    if options.info {
        return Some(0);
    }
    args.truncate(1);
    args.extend(options.args);
    let bytes = options.max_heap?;
    let report = heap_message(program, bytes);
    match super::child::limit(MemoryLimit::from_bytes(bytes), report) {
        Ok(code) => code,
        Err(error) => {
            let _ = crate::stderr::text(&weavon::ast::join_text!(program, ": ", error, "\n"));
            Some(OPTION_EXIT_CODE)
        }
    }
}

/// Returns the message of Pandoc when the heap limit `bytes` stops it.
fn heap_message(program: &str, bytes: u64) -> String {
    format!(
        "{program}: Heap exhausted;\n{program}: Current maximum heap size is {bytes} bytes ({} MB).\n{program}: Use `+RTS -M<size>' to increase it.\n",
        bytes >> 20
    )
}

/// The options of one run of the program. The oracle reads `GHCRTS` first
/// and the command line next, and a later option replaces an earlier one.
struct Reading<'a> {
    program: &'a str,
    messages: String,
    failed: bool,
    max_heap: Option<u64>,
    allocation_area: f64,
    info: bool,
}

impl Reading<'_> {
    fn take(&mut self, option: &str) -> Result<(), String> {
        match effect(self.program, option) {
            Effect::Ignored => {}
            Effect::MaxHeap(bytes) => self.max_heap = Some(bytes),
            Effect::AllocationArea(bytes) => self.allocation_area = bytes,
            Effect::Info => self.info = true,
            Effect::Warning(message) => self.messages.push_str(&message),
            Effect::Error(message) => {
                self.messages.push_str(&message);
                self.failed = true;
            }
            Effect::Stop(message) => {
                self.messages.push_str(&message);
                return Err(std::mem::take(&mut self.messages));
            }
        }
        Ok(())
    }

    /// The oracle stops after the source of an error, so an error in
    /// `GHCRTS` comes before each option of the command line.
    fn end_of_source(&mut self) -> Result<(), String> {
        if self.failed {
            Err(std::mem::take(&mut self.messages))
        } else {
            Ok(())
        }
    }
}

fn read(program: &str, args: &[String], ghcrts: Option<&str>) -> Result<Options, String> {
    let mut reading = Reading {
        program,
        messages: String::new(),
        failed: false,
        max_heap: None,
        allocation_area: ALLOCATION_AREA,
        info: false,
    };
    for option in ghcrts.unwrap_or_default().split_whitespace() {
        reading.take(option)?;
    }
    reading.end_of_source()?;
    let mut rest = Vec::with_capacity(args.len());
    let mut in_rts = false;
    let mut words = args.iter();
    while let Some(word) = words.next() {
        match word.as_str() {
            // Both end the options of the run time system, and `--` stays
            // for the program.
            "--RTS" => {
                rest.extend(words.cloned());
                break;
            }
            "--" => {
                rest.push(word.clone());
                rest.extend(words.cloned());
                break;
            }
            "+RTS" => in_rts = true,
            "-RTS" => in_rts = false,
            option if in_rts => reading.take(option)?,
            _ => rest.push(word.clone()),
        }
    }
    reading.end_of_source()?;
    let mut warnings = reading.messages;
    if reading
        .max_heap
        .is_some_and(|bytes| (bytes as f64) < reading.allocation_area)
    {
        warnings.push_str(&weavon::ast::join_text!(
            program,
            ": maximum heap size (-M) is smaller than minimum alloc area size (-A)\n"
        ));
    }
    Ok(Options {
        args: rest,
        max_heap: reading.max_heap,
        warnings,
        info: reading.info,
    })
}

/// Returns what the oracle does with `option`, one word of `GHCRTS` or of
/// a `+RTS` block. The rules come from runs of the oracle with each form.
fn effect(program: &str, option: &str) -> Effect {
    let error = |text: String| Effect::Error(weavon::ast::join_text!(program, ": ", text, "\n"));
    let Some(body) = option.strip_prefix('-') else {
        return error(weavon::ast::join_text!("unexpected RTS argument: ", option));
    };
    if let Some(name) = body.strip_prefix('-') {
        return long_effect(program, option, name);
    }
    let unknown = || error(weavon::ast::join_text!("unknown RTS option: ", option));
    let mut chars = body.chars();
    let Some(letter) = chars.next() else {
        return unknown();
    };
    let value = chars.as_str();
    let flag = option.at(..option.len() - value.len());
    let built = |way: &str| {
        error(weavon::ast::join_text!(
            "the flag ",
            option,
            " requires the program to be built with -",
            way
        ))
    };
    let size = |text: &str, min: u64, max: u64| {
        sized(text, min, max).ok_or_else(|| {
            Effect::Stop(format!(
                "{program}: error in RTS option {option}: size outside allowed range ({min} - {max})\n"
            ))
        })
    };
    let checked = |text: &str, min: u64, max: u64| {
        size(text, min, max).map_or_else(|stop| stop, |_| Effect::Ignored)
    };
    match letter {
        'M' => heap_size(value).map_or_else(|| checked(value, MIN_HEAP, u64::MAX), Effect::MaxHeap),
        'A' => match value.strip_prefix('L') {
            Some(large) => checked(large, 8192, SIGNED_MAX),
            None => size(value, 8192, SIGNED_MAX).map_or_else(|stop| stop, Effect::AllocationArea),
        },
        'n' => checked(value, 8192, SIGNED_MAX),
        'k' => checked(
            value.strip_prefix(['b', 'c', 'i']).unwrap_or(value),
            8,
            u64::MAX,
        ),
        'H' if !value.is_empty() => checked(value, MIN_HEAP, u64::MAX),
        'O' => checked(value, MIN_HEAP, u64::MAX),
        'G' => checked(value, 1, SIGNED_MAX),
        'B' | 'T' | 'Z' | 'w' if !value.is_empty() => error(weavon::ast::join_text!(
            "flag ",
            flag,
            " given an argument when none was expected: ",
            option
        )),
        'C' | 'V' | 'i' if !value.is_empty() && value.trim_start().parse::<f64>().is_err() => {
            error(weavon::ast::join_text!("bad value for ", flag))
        }
        'e' if !value.is_empty() && c_integer(value).is_none() => {
            error(weavon::ast::join_text!("bad value for ", flag))
        }
        'N' if !value.is_empty() && c_integer(value).is_none_or(|count| count < 1) => {
            error(weavon::ast::join_text!("bad value for ", flag))
        }
        'm' if !(starts_with_number(value) && (0.0..=100.0).contains(&c_number(value))) => {
            Effect::Stop(weavon::ast::join_text!(
                program,
                ": bad RTS option: ",
                option,
                "\n"
            ))
        }
        'B' | 'C' | 'F' | 'H' | 'I' | 'K' | 'N' | 'S' | 'T' | 'V' | 'Z' | 'c' | 'e' | 'i' | 'l'
        | 'm' | 's' | 't' | 'w' => Effect::Ignored,
        'g' if value == "1" => Effect::Ignored,
        'h' if value.is_empty() => Effect::Warning(weavon::ast::join_text!(
            program,
            ": -h is deprecated, use -hT instead.\n"
        )),
        'h' if value.starts_with('T') => Effect::Ignored,
        'L' | 'P' | 'R' | 'h' | 'p' => built("prof"),
        'r' => built("ticky"),
        'D' | 'v' => built("debug"),
        'o' => match value.strip_prefix('l') {
            Some("") => error("-ol expects filename".to_owned()),
            Some(_) => Effect::Ignored,
            None => Effect::Stop(format!(
                "{program}: Unknown output flag -o{}\n{program}: Internal error in the RTS options parser\n",
                value.chars().next().unwrap_or('\0')
            )),
        },
        'q' => match value.as_bytes().first() {
            None => error(weavon::ast::join_text!("incomplete RTS option: ", option)),
            Some(b'n') if c_integer(value.at(1..)).is_none_or(|count| count < 1) => {
                error("-qn must be 1 or greater".to_owned())
            }
            Some(b'a' | b'b' | b'g' | b'i' | b'm' | b'n' | b'w') => Effect::Ignored,
            Some(_) => unknown(),
        },
        'x' => match value.as_bytes().first() {
            None => error(weavon::ast::join_text!("incomplete RTS option: ", option)),
            Some(b'b') if value.len() == 1 => error("-xb: requires argument".to_owned()),
            Some(b'b' | b'n') => Effect::Ignored,
            Some(b'c') => {
                let mut message = weavon::ast::join_text!(
                    program,
                    ": the flag ",
                    option,
                    " requires the program to be built with -prof\n"
                );
                if value.len() > 1 {
                    message.push_str(&weavon::ast::join_text!(
                        program,
                        ": flag -x given an argument when none was expected: ",
                        option,
                        "\n"
                    ));
                }
                Effect::Error(message)
            }
            Some(b'q') => checked(value.at(1..), MIN_HEAP, SIGNED_MAX),
            Some(b'r') => checked(value.at(1..), 1 << 20, u64::MAX),
            Some(b't') => error("The -xt option has been removed (#16795)".to_owned()),
            Some(_) => unknown(),
        },
        // The oracle writes only its usage text.
        '?' => Effect::Error(String::new()),
        _ => unknown(),
    }
}

fn long_effect(program: &str, option: &str, name: &str) -> Effect {
    match name {
        "info" => Effect::Info,
        "copying-gc"
        | "disable-delayed-os-memory-return"
        | "generate-crash-dumps"
        | "generate-stack-traces=no"
        | "generate-stack-traces=yes"
        | "install-signal-handlers=no"
        | "install-signal-handlers=yes"
        | "internal-counters"
        | "machine-readable"
        | "no-automatic-heap-samples"
        | "nonmoving-gc"
        | "null-eventlog-writer" => Effect::Ignored,
        _ if name.starts_with("long-gc-sync=") => Effect::Ignored,
        _ if name == "numa" || name.starts_with("numa=") => Effect::Stop(format!(
            "{program}: {option}: This GHC build was compiled without NUMA support.\n{program}: Internal error in the RTS options parser\n"
        )),
        _ => match name.strip_prefix("eventlog-flush-interval=") {
            Some(seconds) if seconds.trim_start().parse::<f64>().is_ok() => Effect::Ignored,
            Some(_) => Effect::Error(weavon::ast::join_text!(
                program,
                ": bad value for --eventlog-flush-interval\n"
            )),
            None => Effect::Error(weavon::ast::join_text!(
                program,
                ": unknown RTS option: ",
                option,
                "\n"
            )),
        },
    }
}

/// Reads the size of a size option. The number is read as the C function
/// `strtod` reads it. A last character `k`, `m`, `g` or `t` (either case)
/// gives the unit, `w` gives a word of 8 bytes, and each other last
/// character leaves the number in bytes. Returns `None` for a size outside
/// `min` to `max`. A size above `u64::MAX` is in range when `max` is
/// `u64::MAX`.
fn sized(text: &str, min: u64, max: u64) -> Option<f64> {
    let scale = match text.bytes().last().map(|byte| byte.to_ascii_lowercase()) {
        Some(b'k') => 1024.0,
        Some(b'm') => 1_048_576.0,
        Some(b'g') => 1_073_741_824.0,
        Some(b't') => 1_099_511_627_776.0,
        Some(b'w') => 8.0,
        _ => 1.0,
    };
    let bytes = c_number(text) * scale;
    let in_range = bytes >= min as f64 && (max == u64::MAX || bytes < max as f64);
    in_range.then_some(bytes)
}

fn heap_size(text: &str) -> Option<u64> {
    // The cast gives `u64::MAX` for a larger number.
    let bytes = sized(text, MIN_HEAP, u64::MAX)? as u64;
    Some(bytes - bytes % MIN_HEAP)
}

/// Reads the integer at the start of `text` as the C function `strtol`
/// does. Returns `None` when no digit comes after the spaces and the sign.
fn c_integer(text: &str) -> Option<i64> {
    let text = text.trim_start();
    let (negative, digits) = match text.as_bytes().first() {
        Some(b'-') => (true, text.at(1..)),
        Some(b'+') => (false, text.at(1..)),
        _ => (false, text),
    };
    let count = digits.bytes().take_while(u8::is_ascii_digit).count();
    if count == 0 {
        return None;
    }
    let value = digits.at(..count).parse::<i64>().unwrap_or(i64::MAX);
    Some(if negative { -value } else { value })
}

fn starts_with_number(text: &str) -> bool {
    let text = text.trim_start();
    let body = text.strip_prefix(['+', '-']).unwrap_or(text);
    let body = body.strip_prefix('.').unwrap_or(body);
    body.starts_with(|c: char| c.is_ascii_digit())
}

/// Reads the number at the start of `text` as `strtod` does. The number is
/// a decimal number with an optional exponent, a hexadecimal number with an
/// optional binary exponent, `inf` or `nan`. Returns 0 when no number starts
/// `text`.
fn c_number(text: &str) -> f64 {
    let text = text.trim_start();
    let (sign, body) = match text.as_bytes().first() {
        Some(b'-') => (-1.0, text.at(1..)),
        Some(b'+') => (1.0, text.at(1..)),
        _ => (1.0, text),
    };
    let lower = body.get(..8).unwrap_or(body).to_ascii_lowercase();
    let magnitude = if lower.starts_with("inf") {
        f64::INFINITY
    } else if lower.starts_with("nan") {
        f64::NAN
    } else if let Some(hex) = body.strip_prefix("0x").or_else(|| body.strip_prefix("0X")) {
        hex_number(hex)
    } else {
        decimal_number(body)
    };
    sign * magnitude
}

fn decimal_number(text: &str) -> f64 {
    let bytes = text.as_bytes();
    let digits = |from: usize| {
        bytes
            .get(from..)
            .unwrap_or_default()
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count()
    };
    let whole = digits(0);
    let mut end = whole;
    if bytes.get(end) == Some(&b'.') {
        end += 1 + digits(end + 1);
    }
    // A number needs a digit before or after the point.
    if whole == 0 && end <= 1 {
        return 0.0;
    }
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(bytes.get(end + 1), Some(b'+' | b'-')));
        let exponent = digits(end + 1 + sign);
        if exponent > 0 {
            end += 1 + sign + exponent;
        }
    }
    text.get(..end)
        .and_then(|number| number.parse().ok())
        .unwrap_or(0.0)
}

fn hex_number(text: &str) -> f64 {
    let mut value = 0.0;
    let mut scale = 1.0;
    let mut fraction = false;
    let mut digits = 0;
    let mut rest = text;
    while let Some(byte) = rest.as_bytes().first() {
        if *byte == b'.' && !fraction {
            fraction = true;
        } else if let Some(digit) = char::from(*byte).to_digit(16) {
            digits += 1;
            if fraction {
                scale /= 16.0;
                value += f64::from(digit) * scale;
            } else {
                value = value * 16.0 + f64::from(digit);
            }
        } else {
            break;
        }
        rest = rest.at(1..);
    }
    if digits == 0 {
        return 0.0;
    }
    if let Some(exponent) = rest.strip_prefix(['p', 'P']) {
        let (sign, digits) = match exponent.as_bytes().first() {
            Some(b'-') => (-1, exponent.at(1..)),
            Some(b'+') => (1, exponent.at(1..)),
            _ => (1, exponent),
        };
        let count = digits.bytes().take_while(u8::is_ascii_digit).count();
        if count > 0 {
            let power: i32 = digits.at(..count).parse().unwrap_or(i32::MAX);
            value *= 2f64.powi(sign * power);
        }
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    fn rest(words: &[&str], ghcrts: Option<&str>) -> (Vec<String>, Option<u64>) {
        let options = read("pandoc", &args(words), ghcrts).unwrap();
        (options.args, options.max_heap)
    }

    #[test]
    fn rts_blocks_are_removed_where_the_oracle_removes_them() {
        let input = ["-f", "markdown", "in.md"];
        for words in [
            &["+RTS", "-N2", "-RTS", "-f", "markdown", "in.md"][..],
            &["-f", "+RTS", "-N2", "-RTS", "markdown", "in.md"],
            &["-f", "markdown", "in.md", "+RTS", "-N2"],
            &[
                "+RTS", "-RTS", "-f", "markdown", "in.md", "+RTS", "-s", "-RTS",
            ],
            &[
                "+RTS", "-Z", "-A64m", "-K100m", "-RTS", "-f", "markdown", "in.md",
            ],
            &["--RTS", "-f", "markdown", "in.md"],
        ] {
            assert_eq!(rest(words, None), (args(&input), None), "{words:?}");
        }
        assert_eq!(
            rest(&["-f", "--RTS", "+RTS", "in.md"], None).0,
            args(&["-f", "+RTS", "in.md"])
        );
    }

    #[test]
    fn heap_sizes_have_the_units_and_the_rounding_of_the_oracle() {
        let max = u64::MAX - (MIN_HEAP - 1);
        for (text, bytes) in [
            ("3g", 3 << 30),
            ("100m", 100 << 20),
            ("100M", 100 << 20),
            ("200000k", 200_000 << 10),
            ("200000000", 199_999_488),
            ("1G", 1 << 30),
            ("1.5g", 3 << 29),
            ("4096", 4096),
            ("5000b", 4096),
            ("100000000B", 99_999_744),
            ("100000000p", 99_999_744),
            ("1t", 1 << 40),
            ("1T", 1 << 40),
            ("1250000w", 9_998_336),
            ("10000000.9", 9_998_336),
            ("1e7", 9_998_336),
            ("0x989680", 9_998_336),
            ("0x1p20", 1 << 20),
            (" 100m", 100 << 20),
            ("+5m", 5 << 20),
            ("5 m", 5 << 20),
            (".5g", 1 << 29),
            ("5.g", 5 << 30),
            ("18446744073709551616", max),
            ("99999999999999999999999g", max),
            ("inf", max),
        ] {
            assert_eq!(heap_size(text), Some(bytes), "{text}");
        }
        for text in [
            "1k", "0", "", "abc", "4095", "12x", "-5m", ".", "1.5", "nan", "-inf", "5e-3k", "0.5k",
            "m5", "5mb", "1t1",
        ] {
            assert_eq!(heap_size(text), None, "{text}");
        }
    }

    #[test]
    fn rts_options_end_where_the_oracle_ends_them() {
        let html = ["-f", "markdown", "-t", "html"];
        assert_eq!(
            rest(&["+RTS", "--RTS", "-f", "markdown", "-t", "html"], None).0,
            args(&html)
        );
        assert_eq!(
            rest(&["-RTS", "-f", "markdown", "-t", "html"], None).0,
            args(&html)
        );
        assert_eq!(
            rest(
                &["+RTS", "+RTS", "-RTS", "-f", "markdown", "-t", "html"],
                None
            )
            .0,
            args(&html)
        );
        let after = ["-f", "markdown", "--", "+RTS", "-M1k", "-RTS"];
        assert_eq!(rest(&after, None), (args(&after), None));
        assert_eq!(
            rest(&["+RTS", "--", "-RTS", "-t"], None).0,
            args(&["--", "-RTS", "-t"])
        );
    }

    #[test]
    fn ghcrts_gives_the_errors_of_the_oracle() {
        let error = |ghcrts| read("pandoc", &args(&["in.md"]), Some(ghcrts)).unwrap_err();
        assert_eq!(
            error("foo -M100m"),
            "pandoc: unexpected RTS argument: foo\n"
        );
        assert_eq!(
            error("+RTS -M100m -RTS"),
            "pandoc: unexpected RTS argument: +RTS\npandoc: the flag -RTS requires the program to be built with -prof\n"
        );
        assert_eq!(error("--RTS"), "pandoc: unknown RTS option: --RTS\n");
        assert_eq!(
            read("pandoc", &args(&["+RTS", "-Rfoo", "-RTS"]), None).unwrap_err(),
            "pandoc: the flag -Rfoo requires the program to be built with -prof\n"
        );
    }

    #[test]
    fn a_bad_limit_and_a_stray_argument_give_the_errors_of_the_oracle() {
        assert_eq!(
            read("pandoc", &args(&["+RTS", "-M1k", "-RTS", "in.md"]), None),
            Err("pandoc: error in RTS option -M1k: size outside allowed range (4096 - 18446744073709551615)\n".to_owned())
        );
        assert_eq!(
            read("pandoc", &args(&["+RTS", "-f", "markdown", "in.md"]), None),
            Err("pandoc: unknown RTS option: -f\npandoc: unexpected RTS argument: markdown\npandoc: unexpected RTS argument: in.md\n".to_owned())
        );
    }

    #[test]
    fn the_command_line_limit_comes_after_ghcrts() {
        assert_eq!(rest(&["in.md"], Some("-N2 -M100m")).1, Some(100 << 20));
        assert_eq!(rest(&["in.md"], Some("-Z")).1, None);
        assert_eq!(
            read("pandoc", &args(&["in.md"]), Some("-Mbad -M1g")),
            Err("pandoc: error in RTS option -Mbad: size outside allowed range (4096 - 18446744073709551615)\n".to_owned())
        );
        assert_eq!(
            rest(&["+RTS", "-M200m", "-RTS", "in.md"], Some("-M100m")).1,
            Some(200 << 20)
        );
    }

    #[test]
    fn the_heap_message_names_the_limit_as_the_oracle_does() {
        assert_eq!(
            heap_message("pandoc", 100 << 20),
            "pandoc: Heap exhausted;\npandoc: Current maximum heap size is 104857600 bytes (100 MB).\npandoc: Use `+RTS -M<size>' to increase it.\n"
        );
    }
}
