//! The peak memory of the LaTeX reader for a long run of open constructs.
//!
//! Each test file is a separate program, so the peak of the children of
//! this program is the peak of the one child that the test starts.
#![cfg(unix)]
#![allow(clippy::expect_used, reason = "test fixtures panic on broken setup")]

mod child_stdin;

use std::process::{Command, Stdio};

use nix::sys::resource::{UsageWho, getrusage};

/// Reads INPUT as LaTeX and returns the exit code and the peak resident
/// memory of the child in bytes.
fn peak_memory(input: Vec<u8>) -> (Option<i32>, u64) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_weavon"))
        .args(["-f", "latex", "-t", "native"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start weavon");
    let stdin = child.stdin.take().expect("stdin of weavon");
    let writer = std::thread::spawn(move || child_stdin::write(stdin, input.as_slice()));
    let status = child.wait().expect("wait for weavon");
    writer.join().expect("writer thread");
    let usage = getrusage(UsageWho::RUSAGE_CHILDREN).expect("usage of the children");
    let max_rss = u64::try_from(usage.max_rss()).unwrap_or(0);
    let bytes = if cfg!(target_vendor = "apple") {
        max_rss
    } else {
        max_rss * 1024
    };
    (status.code(), bytes)
}

/// Each "``" opens a quotation that is not closed. An open quotation must
/// not keep a large buffer: 1,000,000 of them used 889 MiB.
#[test]
fn open_quotations_use_memory_in_proportion_to_the_input() {
    let mut input = "``".repeat(1_000_000).into_bytes();
    input.push(b'\n');
    let (code, peak) = peak_memory(input);
    assert_eq!(code, Some(0));
    let limit = 256 << 20;
    assert!(
        peak < limit,
        "peak memory {peak} bytes, limit {limit} bytes"
    );
}
