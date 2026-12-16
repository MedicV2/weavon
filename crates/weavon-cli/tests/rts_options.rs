//! The run time system options of compat mode apply before each command of
//! the program, as they do in Pandoc.

#![allow(
    clippy::unwrap_used,
    reason = "a failed step stops the test with a panic"
)]

mod child_stdin;

use std::process::{Command, Output, Stdio};

mod eol;

const SIZE_ERROR: &str =
    "weavon: error in RTS option -M1k: size outside allowed range (4096 - 18446744073709551615)\n";

fn compat(args: &[&str], ghcrts: Option<&str>, stdin: &[u8]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_weavon"));
    command
        .args(args)
        .env("WEAVON_COMPAT", "pandoc")
        .env_remove("GHCRTS")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(ghcrts) = ghcrts {
        command.env("GHCRTS", ghcrts);
    }
    let mut child = command.spawn().unwrap();
    child_stdin::write(child.stdin.take().unwrap(), stdin);
    child.wait_with_output().unwrap()
}

#[test]
fn a_ghcrts_error_comes_before_the_version() {
    for flag in ["--version", "-v"] {
        let output = compat(&[flag], Some("-M1k"), b"");
        assert_eq!(output.status.code(), Some(1), "{flag}");
        assert_eq!(String::from_utf8_lossy(&output.stderr), SIZE_ERROR);
        assert!(output.stdout.is_empty());
    }
}

#[test]
fn a_program_file_named_pandoc_exe_gives_the_rts_errors_of_pandoc() {
    let dir = std::env::temp_dir().join(format!("weavon-rts-name-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let program = dir.join("pandoc.exe");
    if std::fs::hard_link(env!("CARGO_BIN_EXE_weavon"), &program).is_err() {
        std::fs::copy(env!("CARGO_BIN_EXE_weavon"), &program).unwrap();
    }
    let output = Command::new(&program)
        .args(["+RTS", "-M1k", "-RTS"])
        .env("WEAVON_COMPAT", "pandoc-3.14")
        .env_remove("GHCRTS")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        SIZE_ERROR.replacen("weavon", "pandoc", 1)
    );
}

#[cfg(feature = "server")]
#[test]
fn the_server_command_reads_the_rts_options() {
    let output = compat(&["server", "+RTS", "-M1k", "-RTS", "--version"], None, b"");
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&output.stderr), SIZE_ERROR);
    let output = compat(&["server", "+RTS", "-M512m", "-RTS", "--help"], None, b"");
    assert!(output.status.success(), "{output:?}");
}

#[cfg(feature = "lua")]
#[test]
fn the_lua_command_reads_the_rts_options() {
    let output = compat(
        &["lua", "+RTS", "-M512m", "-RTS", "-e", "print(1)"],
        None,
        b"",
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, eol::native("1\n").as_bytes());
    let output = compat(
        &["lua", "+RTS", "-M1k", "-RTS", "-e", "print(1)"],
        None,
        b"",
    );
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&output.stderr), SIZE_ERROR);
}

#[test]
fn a_heap_limit_under_the_allocation_area_gives_the_warning_of_the_oracle() {
    let output = compat(&["+RTS", "-M5m", "-RTS", "-t", "html"], None, b"# Hi\n");
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        output.stdout,
        eol::native("<h1 id=\"hi\">Hi</h1>\n").as_bytes()
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "weavon: maximum heap size (-M) is smaller than minimum alloc area size (-A)\n"
    );
}

#[test]
fn the_allocation_area_sets_the_size_of_the_heap_warning() {
    let output = compat(
        &["+RTS", "-A1m", "-M4m", "-RTS", "-t", "html"],
        None,
        b"# Hi\n",
    );
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    let output = compat(
        &["+RTS", "-M12m", "-A16m", "-RTS", "-t", "html"],
        None,
        b"# Hi\n",
    );
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "weavon: maximum heap size (-M) is smaller than minimum alloc area size (-A)\n"
    );
}

#[test]
fn the_heap_message_rounds_the_limit_down_to_a_page() {
    let input = "Some *emphasis* and a [link](https://example.com) here.\n\n".repeat(60_000);
    let output = compat(
        &["+RTS", "-M10000000", "-RTS", "-t", "html"],
        None,
        input.as_bytes(),
    );
    assert_eq!(output.status.code(), Some(251), "{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "weavon: Heap exhausted;\nweavon: Current maximum heap size is 9998336 bytes (9 MB).\nweavon: Use `+RTS -M<size>' to increase it.\n"
    );
}
