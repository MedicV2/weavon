//! The Pandoc oracle gave each expected text with `SOURCE_DATE_EPOCH` set, or
//! from the clock of one run for the fractions.

use weavon_ast::{Block, Inline};
use weavon_core::{Context, Host, Text, Timestamp};

use super::read;

#[derive(Default)]
struct Clock {
    now: Timestamp,
    epoch: Option<&'static str>,
}

impl Host for Clock {
    fn current_time(&mut self) -> Timestamp {
        self.now
    }

    fn environment_variable(&mut self, name: &str) -> Option<Text> {
        self.epoch
            .filter(|_| name == "SOURCE_DATE_EPOCH")
            .map(Text::from)
    }
}

fn text(inlines: &[Inline]) -> String {
    inlines
        .iter()
        .map(|inline| match inline {
            Inline::Str(text) => text.to_string(),
            Inline::Space => " ".to_owned(),
            Inline::SoftBreak => "\n".to_owned(),
            Inline::Span(span) => text(&span.1),
            other => panic!("unexpected inline {other:?}"),
        })
        .collect()
}

fn dates(patterns: &[&str], clock: Clock) -> Vec<String> {
    let mut input = String::new();
    for (n, pattern) in patterns.iter().enumerate() {
        input += &format!(".. |s{n}| date:: {pattern}\n");
    }
    for n in 0..patterns.len() {
        input += &format!("\n{n} [|s{n}|]\n");
    }
    let doc = read(&input, &mut Context::new(Box::new(clock))).expect("read");
    doc.blocks
        .iter()
        .enumerate()
        .map(|(n, block)| {
            let Block::Para(inlines) = block else {
                panic!("unexpected block {block:?}");
            };
            let all = text(inlines);
            let inner = all
                .strip_prefix(&format!("{n} ["))
                .and_then(|rest| rest.strip_suffix(']'));
            inner.expect("bracketed date").to_owned()
        })
        .collect()
}

fn fixed(epoch: &'static str) -> Clock {
    Clock {
        epoch: Some(epoch),
        ..Clock::default()
    }
}

#[test]
fn the_date_directive_formats_the_epoch_as_pandoc_does() {
    let cases: &[(&str, [&str; 3])] = &[
        ("%a", ["Thu", "Tue", "Thu"]),
        ("%A", ["Thursday", "Tuesday", "Thursday"]),
        ("%b", ["Jan", "Nov", "Feb"]),
        ("%B", ["January", "November", "February"]),
        ("%h", ["Jan", "Nov", "Feb"]),
        (
            "%c",
            [
                "Thu Jan 1 00:00:00 UTC 1970",
                "Tue Nov 14 22:13:20 UTC 2023",
                "Thu Feb 15 14:13:20 UTC -1199",
            ],
        ),
        ("%C", ["19", "20", "-12"]),
        ("%y", ["70", "23", "01"]),
        ("%Y", ["1970", "2023", "-1199"]),
        ("%d", ["01", "14", "15"]),
        ("%e", [" 1", "14", "15"]),
        ("%j", ["001", "318", "046"]),
        ("%D", ["01/01/70", "11/14/23", "02/15/01"]),
        ("%F", ["1970-01-01", "2023-11-14", "-1199-02-15"]),
        ("%x", ["01/01/70", "11/14/23", "02/15/01"]),
        ("%f", ["19", "20", "-12"]),
        ("%g", ["70", "23", "01"]),
        ("%G", ["1970", "2023", "-1199"]),
        ("%V", ["01", "46", "07"]),
        ("%u", ["4", "2", "4"]),
        ("%H", ["00", "22", "14"]),
        ("%I", ["12", "10", "02"]),
        ("%k", [" 0", "22", "14"]),
        ("%l", ["12", "10", " 2"]),
        ("%M", ["00", "13", "13"]),
        ("%S", ["00", "20", "20"]),
        ("%p", ["AM", "PM", "PM"]),
        ("%P", ["am", "pm", "pm"]),
        ("%R", ["00:00", "22:13", "14:13"]),
        ("%T", ["00:00:00", "22:13:20", "14:13:20"]),
        ("%X", ["00:00:00", "22:13:20", "14:13:20"]),
        ("%r", ["12:00:00 AM", "10:13:20 PM", "02:13:20 PM"]),
        ("%s", ["0", "1700000000", "-100000000000"]),
        ("%U", ["00", "46", "06"]),
        ("%W", ["00", "46", "07"]),
        ("%w", ["4", "2", "4"]),
        ("%z", ["+0000", "+0000", "+0000"]),
        ("%Ez", ["+00:00", "+00:00", "+00:00"]),
        ("%Z", ["UTC", "UTC", "UTC"]),
        ("%EZ", ["UTC", "UTC", "UTC"]),
        ("%%", ["%", "%", "%"]),
        ("%t", [" ", " ", " "]),
        ("%q", ["000000000000", "000000000000", "000000000000"]),
        ("%Q", ["", "", ""]),
        ("%-d", ["1", "14", "15"]),
        ("%_m", [" 1", "11", " 2"]),
        ("%0e", ["01", "14", "15"]),
        ("%^B", ["JANUARY", "NOVEMBER", "FEBRUARY"]),
        ("%#A", ["thursday", "tuesday", "thursday"]),
        ("%5d", ["00001", "00014", "00015"]),
        ("%_5Y", [" 1970", " 2023", "- 1199"]),
        ("%-5Y", [" 1970", " 2023", "- 1199"]),
        ("%05a", ["00Thu", "00Tue", "00Thu"]),
        ("%12Ez", ["+000000000:00", "+000000000:00", "+000000000:00"]),
        ("%-z", ["+0", "+0", "+0"]),
        ("%_Ez", ["+ 0:00", "+ 0:00", "+ 0:00"]),
        (
            "%030c",
            [
                "00Thu Jan 1 00:00:00 UTC 1970",
                "00Tue Nov 14 22:13:20 UTC 2023",
                "0Thu Feb 15 14:13:20 UTC -1199",
            ],
        ),
        (
            "%^c",
            [
                "THU JAN 1 00:00:00 UTC 1970",
                "TUE NOV 14 22:13:20 UTC 2023",
                "THU FEB 15 14:13:20 UTC -1199",
            ],
        ),
        ("%#Z", ["utc", "utc", "utc"]),
        ("%3Q", [".000", ".000", ".000"]),
        ("%_Q", [". ", ". ", ". "]),
        ("%-3Q", [". ", ". ", ". "]),
        ("%-q", ["", "", ""]),
        ("%5q", ["00000", "00000", "00000"]),
        ("%1j", ["001", "318", "046"]),
        ("%0Y", ["1970", "2023", "-1199"]),
        ("%3C", ["019", "020", "-012"]),
        ("%12s", ["000000000000", "001700000000", "-100000000000"]),
        ("%_12s", [" 0", " 1700000000", "-100000000000"]),
        ("%i", ["", "", ""]),
        ("%Oa", ["a", "a", "a"]),
        ("%^#a", ["a", "a", "a"]),
        ("%E5a", ["a", "a", "a"]),
        ("%E", ["%E", "%E", "%E"]),
        ("%05E", ["%05E", "%05E", "%05E"]),
        ("a%", ["a%", "a%", "a%"]),
        ("%%%", ["%%", "%%", "%%"]),
        ("%-0d", ["1", "14", "15"]),
        ("%0-d", ["d", "d", "d"]),
        ("%5E%", [" %", " %", " %"]),
        ("%::z", [":z", ":z", ":z"]),
        ("%#p", ["am", "pm", "pm"]),
        ("%^P", ["AM", "PM", "PM"]),
        ("%05p", ["000AM", "000PM", "000PM"]),
        ("%5Z", [" UTC", " UTC", " UTC"]),
        ("%_5f", [" 19", " 20", "- 12"]),
        ("%3y", ["070", "023", "001"]),
        ("%2u", ["04", "02", "04"]),
    ];
    let patterns: Vec<&str> = cases.iter().map(|(pattern, _)| *pattern).collect();
    for (column, epoch) in ["0", "1700000000", "-100000000000"].into_iter().enumerate() {
        let expected: Vec<&str> = cases.iter().map(|(_, texts)| texts[column]).collect();
        assert_eq!(dates(&patterns, fixed(epoch)), expected, "epoch {epoch}");
    }
}

#[test]
fn a_directive_takes_one_flag_and_no_less_than_its_default_width() {
    let patterns = [
        "%1Y", "%1C", "%-1Y", "%_1Y", "%-1d", "%-^d", "%^-d", "%_^5Ed", "%^5a",
    ];
    assert_eq!(
        dates(&patterns, fixed("-60000000000")),
        ["0068", "00", "68", " 68", "3", "d", "d", "5Ed", " MON"]
    );
}

#[test]
fn iso_weeks_cross_the_years_as_in_pandoc() {
    let patterns = ["%G %V %u %U %W %j %f %g"];
    let week = |epoch| dates(&patterns, fixed(epoch));
    assert_eq!(week("1609459200"), ["2020 53 5 00 00 001 20 20"]);
    assert_eq!(week("1704067199"), ["2023 52 7 53 52 365 20 23"]);
    assert_eq!(week("951782400"), ["2000 09 2 09 09 060 20 00"]);
}

#[test]
fn the_epoch_is_read_as_a_haskell_integer() {
    let seconds = |epoch| dates(&["%s"], fixed(epoch)).remove(0);
    for (epoch, expected) in [
        (" 5\n", "5"),
        ("( ( -7 ) )", "-7"),
        ("(- 5)", "-5"),
        ("- 5", "-5"),
        ("0X1f", "31"),
        ("-0o17", "-15"),
        ("08", "8"),
        ("+5", "0"),
        ("-(5)", "0"),
        ("--5", "0"),
        ("0b11", "0"),
        ("1_000", "0"),
        ("5.0", "0"),
        ("0x", "0"),
        ("", "0"),
    ] {
        assert_eq!(seconds(epoch), expected, "SOURCE_DATE_EPOCH={epoch:?}");
    }
}

#[test]
fn without_an_epoch_the_clock_gives_the_fraction_of_the_second() {
    let clock = Clock {
        now: Timestamp {
            unix_seconds: 1_797_515_303,
            nanoseconds: 757_943_000,
            utc_offset_minutes: 330,
        },
        epoch: None,
    };
    let patterns = [
        "%s,%q,%3q,%5q,%7q,%15q,%-q,%_q,%0q,%Q,%3Q,%5Q,%7Q,%15Q,%-Q,%_Q,%0Q,%-3q,%_3Q,%-15Q,%_15q,%S %H",
    ];
    assert_eq!(
        dates(&patterns, clock),
        [
            "1797515303,757943000000,757,75794,7579430,757943000000000,757943,757943 ,\
             757943000000,.757943,.757,.75794,.7579430,.757943000000000,.757943,.757943 ,\
             .757943000000,757,.757,.757943 ,757943 ,23 13"
        ]
    );
}
