//! A command-line conversion with a memory limit runs in a child process of
//! the `weavon` program, so that the parent gives the named error also when
//! the allocator refuses an allocation above two times the limit.

#![allow(
    clippy::unwrap_used,
    reason = "a failed step stops the test with a panic"
)]

mod child_stdin;

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use weavon::memory::MEMORY_EXIT_CODE;

mod eol;
#[cfg(unix)]
mod process;

const HEAP_MESSAGE: &str = "weavon: Heap exhausted;\nweavon: Current maximum heap size is 33554432 bytes (32 MB).\nweavon: Use `+RTS -M<size>' to increase it.\n";

fn folder(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("weavon-memory-child-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn weavon(dir: &Path, args: &[&str], stdin: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_weavon"))
        .args(args)
        .current_dir(dir)
        .env_remove("WEAVON_COMPAT")
        .env_remove("GHCRTS")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child_stdin::write(child.stdin.take().unwrap(), stdin);
    child.wait_with_output().unwrap()
}

#[test]
fn an_allocation_above_the_ceiling_gives_the_heap_message_and_251() {
    let dir = folder("ceiling");
    std::fs::write(dir.join("big.md"), "*a* ".repeat(1_000_000)).unwrap();
    let output = weavon(
        &dir,
        &[
            "--compat=pandoc",
            "+RTS",
            "-M32m",
            "-RTS",
            "big.md",
            "-o",
            "out.html",
        ],
        b"",
    );
    assert_eq!(output.status.code(), Some(MEMORY_EXIT_CODE), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stderr), HEAP_MESSAGE);
    assert!(output.stdout.is_empty());
    assert!(!dir.join("out.html").exists(), "a partial output file");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_child_reads_the_standard_input_and_writes_the_standard_output() {
    let dir = folder("streams");
    for args in [
        &["--max-memory=256", "-f", "markdown", "-t", "html"][..],
        &[
            "--compat=pandoc",
            "+RTS",
            "-M256m",
            "-RTS",
            "-f",
            "markdown",
            "-t",
            "html",
        ],
    ] {
        let output = weavon(&dir, args, b"# Hi\n\nText.\n");
        assert!(output.status.success(), "{args:?}: {output:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            eol::native("<h1 id=\"hi\">Hi</h1>\n<p>Text.</p>\n"),
            "{args:?}"
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_exit_code_and_the_errors_of_the_child_pass_through() {
    let dir = folder("codes");
    for (limited, plain) in [
        (&["--max-memory=256", "missing.md"][..], &["missing.md"][..]),
        (
            &[
                "--compat=pandoc",
                "+RTS",
                "-M256m",
                "-RTS",
                "-t",
                "nosuchformat",
            ],
            &["--compat=pandoc", "-t", "nosuchformat"],
        ),
    ] {
        let limited = weavon(&dir, limited, b"");
        let plain = weavon(&dir, plain, b"");
        assert_ne!(plain.status.code(), Some(0));
        assert_eq!(limited.status.code(), plain.status.code());
        assert_eq!(limited.stderr, plain.stderr);
        assert_eq!(limited.stdout, plain.stdout);
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[test]
fn the_child_ends_with_its_parent() {
    use std::time::Duration;

    const POLL: Duration = Duration::from_millis(20);

    let mut parent = Command::new(env!("CARGO_BIN_EXE_weavon"))
        .args(["--max-memory=256", "-f", "markdown", "-t", "html"])
        .env_remove("WEAVON_COMPAT")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let child = (0..500)
        .find_map(|_| {
            let found = process::children(parent.id()).first().copied();
            if found.is_none() {
                std::thread::sleep(POLL);
            }
            found
        })
        .unwrap_or_else(|| panic!("no child"));
    parent.kill().unwrap();
    parent.wait().unwrap();
    let ended = (0..250).any(|_| {
        let ended = process::reapable(child);
        if !ended {
            std::thread::sleep(POLL);
        }
        ended
    });
    assert!(ended, "the child runs on");
}

#[test]
fn a_memory_stop_leaves_no_output_file_and_no_media_folder() {
    let dir = folder("outputs");
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
    let text = format!("![dot](data:image/png;base64,{png})\n\n")
        + &"Some *emphasis*, a [link](https://example.com) and `code` in a paragraph.\n\n"
            .repeat(20_000);
    std::fs::write(dir.join("in.md"), text).unwrap();
    let output = weavon(
        &dir,
        &[
            "in.md",
            "--extract-media=media/new",
            "-t",
            "native",
            "-o",
            "out/new/doc.native",
            "--max-memory",
            "8",
        ],
        b"",
    );
    assert_eq!(
        output.status.code(),
        Some(MEMORY_EXIT_CODE),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!dir.join("media").exists(), "a media folder stays");
    assert!(!dir.join("out").exists(), "an output folder stays");
    assert!(dir.join("in.md").exists());
}

#[test]
fn a_memory_stop_keeps_the_files_that_were_there_before() {
    let dir = folder("kept-outputs");
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
    std::fs::write(
        dir.join("small.md"),
        format!("![dot](data:image/png;base64,{png})\n"),
    )
    .unwrap();
    let first = weavon(
        &dir,
        &["small.md", "--extract-media=media", "-t", "html"],
        b"",
    );
    assert!(first.status.success(), "{first:?}");
    let media: Vec<PathBuf> = std::fs::read_dir(dir.join("media"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(media.len(), 1, "{media:?}");
    let image = std::fs::read(&media[0]).unwrap();
    std::fs::write(dir.join("run.log"), "the log of an earlier run").unwrap();

    let text = format!("![dot](data:image/png;base64,{png})\n\n")
        + &"Some *emphasis*, a [link](https://example.com) and `code` in a paragraph.\n\n"
            .repeat(20_000);
    std::fs::write(dir.join("in.md"), text).unwrap();
    let output = weavon(
        &dir,
        &[
            "in.md",
            "--extract-media=media",
            "--log=run.log",
            "-t",
            "native",
            "-o",
            "doc.native",
            "--max-memory",
            "8",
        ],
        b"",
    );
    assert_eq!(
        output.status.code(),
        Some(MEMORY_EXIT_CODE),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(std::fs::read(&media[0]).ok(), Some(image), "the media file");
    assert_eq!(
        std::fs::read_to_string(dir.join("run.log")).ok().as_deref(),
        Some("the log of an earlier run")
    );
    assert!(!dir.join("doc.native").exists(), "a partial output file");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_writer_that_exits_with_251_keeps_its_exit_and_its_files() {
    let dir = folder("filter-exit");
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
    std::fs::write(
        dir.join("in.md"),
        format!("![dot](data:image/png;base64,{png})\n"),
    )
    .unwrap();
    std::fs::write(
        dir.join("exit.lua"),
        "function Writer()\n  io.stderr:write('the writer stops here\\n')\n  os.exit(251)\nend\n",
    )
    .unwrap();
    let run = |limit: &[&str], media: &str| {
        let mut args = vec!["in.md", "-t", "exit.lua", "-o", "out.txt"];
        let extract = format!("--extract-media={media}");
        args.push(&extract);
        args.extend_from_slice(limit);
        weavon(&dir, &args, b"")
    };
    let plain = run(&[], "plain");
    let limited = run(&["--max-memory=256"], "limited");
    assert_eq!(plain.status.code(), Some(MEMORY_EXIT_CODE), "{plain:?}");
    assert_eq!(limited.status.code(), plain.status.code(), "{limited:?}");
    assert_eq!(
        String::from_utf8_lossy(&limited.stderr),
        String::from_utf8_lossy(&plain.stderr)
    );
    assert!(dir.join("plain").is_dir(), "{plain:?}");
    assert!(
        dir.join("limited").is_dir(),
        "the media folder of the limited run"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_file_named_like_a_child_marker_converts_as_a_file() {
    let dir = folder("marker-files");
    for name in ["__weavon-worker", "__weavon-limited"] {
        std::fs::write(dir.join(name), "# Hi\n").unwrap();
        let output = weavon(&dir, &[name, "-t", "html"], b"");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            eol::native("<h1 id=\"hi\">Hi</h1>\n"),
            "{name}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.status.success(), "{name}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_settings_file_above_the_limit_gives_the_memory_error() {
    let dir = folder("defaults");
    let line = format!("    {}\n", "b".repeat(1000));
    let defaults = String::from("metadata:\n  big: |\n") + &line.repeat(30_000);
    std::fs::write(dir.join("big.yaml"), defaults).unwrap();
    std::fs::write(dir.join("in.md"), "# Hi\n").unwrap();
    let output = weavon(
        &dir,
        &[
            "--max-memory",
            "8",
            "-d",
            "big.yaml",
            "in.md",
            "-t",
            "html",
            "-o",
            "out.html",
        ],
        b"",
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(MEMORY_EXIT_CODE), "{stderr}");
    assert!(
        stderr.contains("needs more than 8 MiB of memory"),
        "{stderr}"
    );
    assert!(!dir.join("out.html").exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_stop_while_the_conversion_writes_to_a_slow_standard_error_gives_the_memory_error() {
    use std::io::Read;
    let dir = folder("slow-stderr");
    std::fs::write(
        dir.join("grow.lua"),
        "local kept = {}\nfor i = 1, 100000000 do\n  io.stderr:write(string.rep('x', 200) .. '\\n')\n  kept[i] = string.rep('y', 4096) .. i\nend\n",
    )
    .unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_weavon"))
        .args(["--max-memory=8", "-f", "markdown", "-t", "html"])
        .args(["--lua-filter", "grow.lua"])
        .current_dir(&dir)
        .env_remove("WEAVON_COMPAT")
        .env_remove("GHCRTS")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let reader = std::thread::spawn(move || {
        let mut text = Vec::new();
        let mut chunk = [0_u8; 256];
        while let Ok(read @ 1..) = stderr.read(&mut chunk) {
            text.extend_from_slice(&chunk[..read]);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        text
    });
    let status = child.wait().unwrap();
    let text = reader.join().unwrap();
    let end = String::from_utf8_lossy(&text[text.len().saturating_sub(300)..]).into_owned();
    assert_eq!(status.code(), Some(MEMORY_EXIT_CODE), "{end}");
    assert!(
        end.ends_with("needs more than 8 MiB of memory. Raise the limit with --max-memory.\n"),
        "{end}"
    );
    let _ = std::fs::remove_dir_all(dir);
}
