//! Compat mode accepts the run time system options of Pandoc, from
//! `+RTS ... -RTS` blocks and from `GHCRTS`, as the oracle does.

#![allow(
    clippy::unwrap_used,
    reason = "a failed step stops the test with a panic"
)]

mod child_stdin;

use std::process::{Command, Output, Stdio};

mod eol;

const HTML: &str = "<h1 id=\"hi\">Hi</h1>\n";

fn run(mode: &str, args: &[&str], ghcrts: Option<&str>) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_weavon"));
    command
        .args(args)
        .env("WEAVON_COMPAT", mode)
        .env_remove("GHCRTS")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(ghcrts) = ghcrts {
        command.env("GHCRTS", ghcrts);
    }
    let mut child = command.spawn().unwrap();
    child_stdin::write(child.stdin.take().unwrap(), b"# Hi\n".as_slice());
    child.wait_with_output().unwrap()
}

fn compat(args: &[&str], ghcrts: Option<&str>) -> Output {
    run("pandoc", args, ghcrts)
}

#[test]
fn rts_blocks_are_removed_where_the_oracle_removes_them() {
    for args in [
        &["+RTS", "-K512m", "-RTS", "-t", "html"][..],
        &["-t", "html", "+RTS", "-K512m"],
        &["-t", "html", "+RTS"],
        &[
            "+RTS", "-K512m", "-RTS", "+RTS", "-A64m", "-RTS", "-t", "html",
        ],
        &["-t", "+RTS", "-K512m", "-RTS", "html"],
        &["+RTS", "-RTS", "-t", "html"],
        &["+RTS", "+RTS", "-RTS", "-t", "html"],
        &["--RTS", "-t", "html"],
        &["+RTS", "-K512m", "--RTS", "-t", "html"],
        &["-RTS", "-t", "html"],
        &["+RTS", "-M3g", "-N2", "-Z", "-RTS", "-t", "html"],
    ] {
        let output = compat(args, None);
        assert_eq!(output.status.code(), Some(0), "{args:?} {output:?}");
        assert_eq!(output.stdout, eol::native(HTML).as_bytes(), "{args:?}");
        assert!(output.stderr.is_empty(), "{args:?} {output:?}");
    }
}

#[test]
fn ghcrts_options_are_read_as_the_oracle_reads_them() {
    for ghcrts in ["-K512m", "-M3g -A64m", ""] {
        let output = compat(&["-t", "html"], Some(ghcrts));
        assert_eq!(output.status.code(), Some(0), "{ghcrts:?} {output:?}");
        assert_eq!(output.stdout, eol::native(HTML).as_bytes(), "{ghcrts:?}");
    }
}

#[test]
fn bad_rts_options_give_the_errors_of_the_oracle() {
    for (args, ghcrts, error) in [
        (
            &["+RTS", "-K512m", "-t", "html"][..],
            None,
            "weavon: unexpected RTS argument: html\n",
        ),
        (
            &["+RTS", "foo", "-RTS", "-t", "html"],
            None,
            "weavon: unexpected RTS argument: foo\n",
        ),
        (
            &["+RTS", "-Rfoo", "-RTS", "-t", "html"],
            None,
            "weavon: the flag -Rfoo requires the program to be built with -prof\n",
        ),
        (
            &["-t", "html"],
            Some("foo -K1m"),
            "weavon: unexpected RTS argument: foo\n",
        ),
        (
            &["-t", "html"],
            Some("--RTS"),
            "weavon: unknown RTS option: --RTS\n",
        ),
        (
            &["-t", "html"],
            Some("+RTS -K1m -RTS"),
            "weavon: unexpected RTS argument: +RTS\nweavon: the flag -RTS requires the program to be built with -prof\n",
        ),
        (
            &["--version"],
            Some("foo"),
            "weavon: unexpected RTS argument: foo\n",
        ),
    ] {
        let output = compat(args, ghcrts);
        assert_eq!(output.status.code(), Some(1), "{args:?} {ghcrts:?}");
        assert_eq!(String::from_utf8_lossy(&output.stderr), error);
        assert!(output.stdout.is_empty(), "{args:?} {ghcrts:?}");
    }
}

#[test]
fn each_kind_of_rts_option_gives_the_result_of_the_oracle() {
    let size = |option: &str, range: &str| {
        format!("weavon: error in RTS option {option}: size outside allowed range ({range})\n")
    };
    let prof = "weavon: the flag -xc1 requires the program to be built with -prof\nweavon: flag -x given an argument when none was expected: -xc1\n";
    for (option, code, error) in [
        ("--foo", 1, "weavon: unknown RTS option: --foo\n".to_owned()),
        ("-u2", 1, "weavon: unknown RTS option: -u2\n".to_owned()),
        ("-?", 1, String::new()),
        ("-p", 1, "weavon: the flag -p requires the program to be built with -prof\n".to_owned()),
        ("-Ds", 1, "weavon: the flag -Ds requires the program to be built with -debug\n".to_owned()),
        ("-r", 1, "weavon: the flag -r requires the program to be built with -ticky\n".to_owned()),
        ("-xc1", 1, prof.to_owned()),
        ("-q", 1, "weavon: incomplete RTS option: -q\n".to_owned()),
        ("-qn0", 1, "weavon: -qn must be 1 or greater\n".to_owned()),
        ("-Zfoo", 1, "weavon: flag -Z given an argument when none was expected: -Zfoo\n".to_owned()),
        ("-Nfoo", 1, "weavon: bad value for -N\n".to_owned()),
        ("-i1x", 1, "weavon: bad value for -i\n".to_owned()),
        ("-e.5", 1, "weavon: bad value for -e\n".to_owned()),
        ("-xt", 1, "weavon: The -xt option has been removed (#16795)\n".to_owned()),
        ("--eventlog-flush-interval=x", 1, "weavon: bad value for --eventlog-flush-interval\n".to_owned()),
        ("-m100.5", 1, "weavon: bad RTS option: -m100.5\n".to_owned()),
        ("-A8191", 1, size("-A8191", "8192 - 9223372036854775807")),
        ("-k7", 1, size("-k7", "8 - 18446744073709551615")),
        ("-xr1", 1, size("-xr1", "1048576 - 18446744073709551615")),
        ("-ofoo", 1, "weavon: Unknown output flag -of\nweavon: Internal error in the RTS options parser\n".to_owned()),
        ("--numa", 1, "weavon: --numa: This GHC build was compiled without NUMA support.\nweavon: Internal error in the RTS options parser\n".to_owned()),
        ("-h", 0, "weavon: -h is deprecated, use -hT instead.\n".to_owned()),
        ("-N1.5", 0, String::new()),
        ("-qg-1", 0, String::new()),
        ("-m5x", 0, String::new()),
        ("-AL1m", 0, String::new()),
        ("-kc1m", 0, String::new()),
        ("--long-gc-sync=1", 0, String::new()),
    ] {
        let output = compat(&["+RTS", option, "-RTS", "-t", "html"], None);
        assert_eq!(output.status.code(), Some(code), "{option} {output:?}");
        assert_eq!(String::from_utf8_lossy(&output.stderr), error, "{option}");
        let html = if code == 0 { eol::native(HTML) } else { String::new() };
        assert_eq!(output.stdout, html.as_bytes(), "{option}");
    }
}

#[test]
fn rts_errors_come_in_the_order_of_the_oracle() {
    let size = "weavon: error in RTS option -M1: size outside allowed range (4096 - 18446744073709551615)\n";
    let output = compat(&["+RTS", "--foo", "-M1", "-RTS", "-t", "html"], None);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        format!("weavon: unknown RTS option: --foo\n{size}")
    );
    let output = compat(&["+RTS", "-M1", "-RTS", "-t", "html"], Some("--foo"));
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "weavon: unknown RTS option: --foo\n"
    );
}

#[test]
fn rts_info_stops_the_program() {
    let output = compat(&["+RTS", "--info", "-RTS", "-t", "html"], None);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
}

#[test]
fn rts_options_end_at_the_end_of_the_options() {
    let output = compat(&["-t", "html", "--", "+RTS", "-K1m", "-RTS"], None);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "[WARNING] Could not deduce format from file extension  or  or \n  Defaulting to markdown\n+RTS: withBinaryFile: does not exist (No such file or directory)\n"
    );
}

#[test]
fn the_rts_options_apply_before_the_version() {
    let output = compat(&["+RTS", "-K512m", "-RTS", "--version"], None);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stdout.starts_with(b"weavon "), "{output:?}");
}

#[test]
fn native_mode_reads_no_rts_options() {
    let output = run("native", &["+RTS", "-K512m", "-RTS", "-t", "html"], None);
    assert_ne!(output.status.code(), Some(0), "{output:?}");
    let output = run("native", &["-t", "html"], Some("foo"));
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(output.stdout, eol::native(HTML).as_bytes());
}
