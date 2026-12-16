//! The peak memory of the parent process of `weavon mcp` for one large tool
//! call. The call is larger than the memory limit, so no child converts it,
//! and the peak of the children of this program is the peak of the parent.
//!
//! The test sends one call to a session and a call of two times that size to
//! a second session. The difference of the two peaks is the memory that the
//! parent keeps for each byte of a call. The size of the idle process and of
//! the allocator does not change with the call, so it is not in the
//! difference.
//!
//! Each test file is a separate program, so the peak of the children of this
//! program is the peak of the sessions that the test waited for.
#![cfg(unix)]
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "a failed program start stops the test"
)]

mod child_stdin;

use std::io::Read;
use std::process::{Child, ChildStdin, Command, Stdio};

use nix::sys::resource::{UsageWho, getrusage};

const MIB: u64 = 1 << 20;
const INPUT: u64 = 64 * MIB;

fn peak_of_children() -> u64 {
    let usage = getrusage(UsageWho::RUSAGE_CHILDREN).expect("usage of the children");
    let max_rss = u64::try_from(usage.max_rss()).unwrap_or(0);
    if cfg!(target_vendor = "apple") {
        max_rss
    } else {
        max_rss * 1024
    }
}

fn session() -> Child {
    Command::new(env!("CARGO_BIN_EXE_weavon"))
        .args(["mcp", "--max-memory", "16"])
        .env_remove("WEAVON_COMPAT")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

/// Writes one `convert` call with an input of `size` bytes in small pieces,
/// so this program does not keep the call in memory. The `\n` escape makes
/// the parent keep a decoded copy of the input next to the message.
fn write_call(stdin: ChildStdin, size: u64) {
    let head = br#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"convert","arguments":{"to":"html","input":"\n"#;
    let text = std::io::repeat(b'a').take(size);
    child_stdin::write(stdin, head.chain(text).chain(b"\"}}}\n".as_slice()));
}

/// Sends a call of `size` bytes, waits for the session to end and returns the
/// peak of the children of this program.
fn peak_after_call(mut child: Child, size: u64) -> u64 {
    let stdin = child.stdin.take().unwrap();
    let writer = std::thread::spawn(move || write_call(stdin, size));
    let output = child.wait_with_output().unwrap();
    writer.join().unwrap();
    let reply = String::from_utf8_lossy(&output.stdout);
    assert!(
        reply.contains("The conversion needs more than 16 MiB of memory."),
        "{reply}"
    );
    peak_of_children()
}

/// On Linux a child gets the peak memory of this test at its start as its own
/// peak, so the test starts both sessions before it sends a call.
#[test]
fn the_parent_keeps_at_most_two_copies_of_a_call_above_the_memory_limit() {
    let small = session();
    let large = session();
    let small_peak = peak_after_call(small, INPUT);
    let large_peak = peak_after_call(large, 2 * INPUT);
    let per_call = large_peak.saturating_sub(small_peak);
    println!(
        "peak of the parent: {} MiB for {} MiB, {} MiB for {} MiB",
        small_peak / MIB,
        INPUT / MIB,
        large_peak / MIB,
        2 * INPUT / MIB
    );
    assert!(
        2 * per_call < 5 * INPUT,
        "the parent keeps {per_call} bytes more for {INPUT} more bytes of a call"
    );
}
