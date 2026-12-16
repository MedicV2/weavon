//! End-to-end tests of WebAssembly filters: real Rust filters compiled by
//! `rustc` for `wasm32-unknown-unknown` (the Weavon reactor ABI) and for
//! `wasm32-wasip1` (a WASI command).

#![allow(
    clippy::expect_used,
    reason = "a failed program start or file write stops the test"
)]

mod child_stdin;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[cfg(unix)]
mod tool_path;

const WEAVON: &str = env!("CARGO_BIN_EXE_weavon");

/// A `no_std` reactor filter: it upper-cases the text of each `Str` element.
const REACTOR: &str = r#"
#![no_std]
use core::arch::wasm32;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    wasm32::unreachable()
}

#[no_mangle]
pub extern "C" fn weavon_filter_alloc(len: usize) -> *mut u8 {
    let old = wasm32::memory_grow::<0>(len.div_ceil(65536));
    if old == usize::MAX {
        wasm32::unreachable()
    }
    (old * 65536) as *mut u8
}

#[no_mangle]
pub extern "C" fn weavon_filter_run(ptr: *mut u8, len: usize) -> u64 {
    let json = unsafe { core::slice::from_raw_parts_mut(ptr, len) };
    let pattern = b"{\"t\":\"Str\",\"c\":\"";
    let mut i = 0;
    while i + pattern.len() <= len {
        if &json[i..i + pattern.len()] == pattern {
            i += pattern.len();
            while i < len && json[i] != b'"' {
                json[i] = json[i].to_ascii_uppercase();
                i += 1;
            }
        } else {
            i += 1;
        }
    }
    ((ptr as u64) << 32) | len as u64
}
"#;

/// A WASI filter with the standard library: it replaces the word `world`
/// with what it can see of its environment.
const WASI: &str = r#"
use std::io::{Read, Write};

fn main() {
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).unwrap();
    let args: Vec<String> = std::env::args().collect();
    let format = args.get(1).cloned().unwrap_or_default();
    let version = std::env::var("PANDOC_VERSION").unwrap_or_default();
    let options = std::env::var("PANDOC_READER_OPTIONS").is_ok();
    let home = std::env::var("HOME").is_ok();
    let fs = std::fs::read_to_string("/etc/passwd").is_ok() || std::fs::read_dir(".").is_ok();
    eprintln!("the wasi filter ran");
    let summary = format!("{format}-{version}-options:{options}-home:{home}-fs:{fs}");
    let output = input.replace("\"c\":\"world\"", &format!("\"c\":\"{summary}\""));
    std::io::stdout().write_all(output.as_bytes()).unwrap();
}
"#;

/// A WASI filter that uses SIMD, which the interpreter does not support.
const SIMD: &str = r#"
use std::arch::wasm32::*;
use std::hint::black_box;
use std::io::{Read, Write};

fn main() {
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).unwrap();
    // `black_box` keeps the `v128` code, which LLVM can otherwise remove.
    let lanes = black_box(i32x4_splat(black_box(input.len() as i32)));
    let sum = i32x4_extract_lane::<0>(black_box(i32x4_add(lanes, lanes)));
    let output = input.replace("\"c\":\"world\"", &format!("\"c\":\"simd{}\"", sum > 0));
    std::io::stdout().write_all(output.as_bytes()).unwrap();
}
"#;

/// A WASI filter with much integer and float work. Its output in the
/// interpreter must be the same as the output of a native build.
const COMPUTE: &str = r#"
use std::collections::BTreeMap;
use std::io::{Read, Write};

fn main() {
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).unwrap();
    let mut out = String::new();
    // Integer math of each width.
    let mut x: u64 = 0x1234_5678_9ABC_DEF0;
    let mut acc: u128 = 1;
    let mut v = Vec::new();
    for i in 0..2000u64 {
        x ^= x << 13; x ^= x >> 7; x ^= x << 17;
        acc = acc.wrapping_mul(x as u128 | 1).rotate_left((i % 127) as u32);
        let s = (x as i64).wrapping_div(((i as i64) | 1) - 1000).wrapping_rem(97);
        let y = (x as u32).leading_zeros() + (x as u16).trailing_zeros() + (x as u8 as i8 as i32).count_ones();
        v.push((x % 100_000, s, y));
    }
    v.sort();
    let mut map = BTreeMap::new();
    for (a, b, c) in &v { *map.entry(a % 50).or_insert(0i64) += b * (*c as i64); }
    out.push_str(&format!("{acc:x}-{}-{:?}", v.len(), map.iter().take(5).collect::<Vec<_>>()));
    // Floats: arithmetic, formatting, parsing, conversions.
    let mut f = 0.1f64;
    let mut g = 1.5f32;
    for i in 0..500 {
        f = (f * 1.000_1 + (i as f64).sqrt()).mul_add(0.999, -0.5) / 1.01;
        g = (g * 1.01 - (i as f32) / 7.0).abs().sqrt() + g.min(3.0).max(-3.0);
    }
    let parsed: f64 = "2.718281828459045e-3".parse().unwrap();
    out.push_str(&format!("|{f:?}|{g:?}|{parsed:e}|{}|{}|{}|{}", (f * 1e10) as i64, (-1.5e20f64) as i32, f64::NAN as u8, (g as f64).round_ties_even()));
    out.push_str(&format!("|{:.3}|{}|{}", 1.0f64 / 3.0, u64::MAX as f32, (i64::MIN as f64) as u64));
    let text: String = out.chars().map(|c| if c.is_ascii_alphanumeric() || ".-|:,".contains(c) { c } else { '_' }).collect();
    let output = input.replace("\"c\":\"world\"", &format!("\"c\":\"{text}\""));
    std::io::stdout().write_all(output.as_bytes()).unwrap();
}
"#;

/// A private work folder with a `.git` folder, so that the search for
/// `weavon.yaml` stops in it. `Drop` removes it.
struct Work(PathBuf);

impl Work {
    fn new(name: &str) -> Work {
        let dir =
            std::env::temp_dir().join(format!("weavon-wasm-filter-{name}-{}", std::process::id()));
        if dir.exists() {
            std::fs::remove_dir_all(&dir).expect("the old work folder is removed");
        }
        std::fs::create_dir_all(dir.join(".git")).expect("the work folder is made");
        Work(dir)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    /// Compiles a Rust filter to `name`. Gives `false` when the target is
    /// not installed.
    fn compile(&self, name: &str, source: &str, target: &str, flags: &[&str]) -> bool {
        if target.is_empty() {
            return self.rustc(name, source, &[], flags);
        }
        let libdir = Command::new("rustc")
            .args(["--print", "target-libdir", "--target", target])
            .output()
            .ok()
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned());
        if !libdir.is_some_and(|dir| !dir.is_empty() && Path::new(&dir).exists()) {
            eprintln!("skipped: the Rust target {target} is not installed");
            return false;
        }
        self.rustc(name, source, &["--target", target], flags)
    }

    fn rustc(&self, name: &str, source: &str, target: &[&str], flags: &[&str]) -> bool {
        let source_path = self.path(&format!("{name}.rs"));
        std::fs::write(&source_path, source).expect("the source is written");
        let status = Command::new("rustc")
            .args([
                "--edition",
                "2021",
                "--crate-name",
                "filter",
                "-O",
                "-C",
                "debuginfo=0",
            ])
            .args(target)
            .args(flags)
            .arg(&source_path)
            .arg("-o")
            .arg(self.path(name))
            .status()
            .expect("rustc starts");
        assert!(status.success(), "rustc compiles {name}");
        true
    }

    fn run(&self, args: &[&str], stdin: &str, setup: impl FnOnce(&mut Command)) -> Run {
        let mut command = Command::new(WEAVON);
        command
            .args(args)
            .current_dir(&self.0)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", self.0.join(".home"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        setup(&mut command);
        let mut child = command.spawn().expect("weavon starts");
        let mut pipe = child.stdin.take().expect("stdin");
        let input = stdin.as_bytes().to_vec();
        let writer = std::thread::spawn(move || {
            use std::io::Write;
            let _ = pipe.write_all(&input);
        });
        let output = child.wait_with_output().expect("weavon ends");
        writer.join().expect("the input is written");
        Run {
            code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        }
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Debug)]
struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

fn native(work: &Work, filter: &str) -> Run {
    work.run(
        &["-f", "markdown", "-t", "html", "--filter", filter],
        "hello world\n",
        |_| {},
    )
}

#[test]
fn a_rust_reactor_filter_runs_in_the_interpreter() {
    let work = Work::new("reactor");
    let flags = ["--crate-type=cdylib"];
    if !work.compile("reactor.wasm", REACTOR, "wasm32-unknown-unknown", &flags) {
        return;
    }
    let run = native(&work, "reactor.wasm");
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(run.stdout, "<p>HELLO WORLD</p>\n");
    // The suffix matches in any letter case.
    std::fs::copy(work.path("reactor.wasm"), work.path("UPPER.WASM")).expect("the copy");
    let run = native(&work, "UPPER.WASM");
    assert_eq!(run.stdout, "<p>HELLO WORLD</p>\n", "{run:?}");
    let run = work.run(
        &[
            "--filter",
            "reactor.wasm",
            "-o",
            "out.html",
            "--depfile",
            "out.d",
        ],
        "hello world\n",
        |_| {},
    );
    assert_eq!(run.code, 0, "{run:?}");
    let rule = std::fs::read_to_string(work.path("out.d")).expect("the rule");
    assert_eq!(rule.replace("\r\n", "\n"), "out.html: reactor.wasm\n");
}

#[test]
fn a_rust_wasi_filter_runs_in_the_sandbox() {
    let work = Work::new("wasi");
    if !work.compile("wasi.wasm", WASI, "wasm32-wasip1", &[]) {
        return;
    }
    let run = native(&work, "wasi.wasm");
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(
        run.stdout,
        "<p>hello html-3.14-options:true-home:false-fs:false</p>\n"
    );
    assert!(run.stderr.contains("the wasi filter ran"), "{run:?}");
}

#[test]
fn compat_mode_starts_a_wasm_filter_as_a_program() {
    let work = Work::new("compat");
    if !work.compile("wasi.wasm", WASI, "wasm32-wasip1", &[]) {
        return;
    }
    let args = ["-t", "html", "--filter", "wasi.wasm"];
    let runs = [
        work.run(
            &[
                "--compat=pandoc-3.14",
                "-t",
                "html",
                "--filter",
                "wasi.wasm",
            ],
            "hello world\n",
            |_| {},
        ),
        work.run(&args, "hello world\n", |command| {
            command.env("WEAVON_COMPAT", "pandoc-3.14");
        }),
        #[cfg(unix)]
        work.run(&args, "hello world\n", |command| {
            use std::os::unix::process::CommandExt;
            command.arg0("pandoc");
        }),
    ];
    for run in runs {
        // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> cannot run the module as a program: a filter error.
        assert_eq!(run.code, 83, "{run:?}");
        assert!(run.stderr.contains("Error running filter"), "{run:?}");
        assert!(!run.stderr.contains("WebAssembly"), "{run:?}");
        assert!(!run.stdout.contains("html-3.13"), "{run:?}");
    }
}

#[test]
fn an_unsupported_proposal_falls_back_to_wasmtime() {
    let work = Work::new("simd");
    let flags = ["-C", "target-feature=+simd128"];
    if !work.compile("simd.wasm", SIMD, "wasm32-wasip1", &flags) {
        return;
    }
    let path = std::env::var("PATH").unwrap_or_default();
    let has_runtime = |dir: &str| Path::new(dir).join("wasmtime").exists();
    // Without wasmtime on the `PATH`, the error names the feature.
    let bare: Vec<&str> = path.split(':').filter(|dir| !has_runtime(dir)).collect();
    let args = ["-t", "html", "--filter", "simd.wasm"];
    let run = work.run(&args, "hello world\n", |command| {
        command.env("PATH", bare.join(":"));
    });
    assert_eq!(run.code, 83, "{run:?}");
    assert!(
        run.stderr.contains("unsupported WebAssembly feature: SIMD"),
        "{run:?}"
    );
    let wasmtime = path
        .split(':')
        .any(|dir| Path::new(dir).join("wasmtime").exists());
    if wasmtime {
        let run = native(&work, "simd.wasm");
        assert_eq!(run.code, 0, "{run:?}");
        assert_eq!(run.stdout, "<p>hello simdtrue</p>\n");
    } else {
        eprintln!("skipped the fallback run: wasmtime is not on the PATH");
    }
}

#[test]
fn the_interpreter_computes_as_a_native_build_does() {
    let work = Work::new("compute");
    if !work.compile("compute.wasm", COMPUTE, "wasm32-wasip1", &[])
        || !work.compile("compute-native", COMPUTE, "", &[])
    {
        return;
    }
    let input = work.run(&["-t", "json"], "hello world\n", |_| {});
    assert_eq!(input.code, 0, "{input:?}");
    let mut native = Command::new(work.path("compute-native"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("the native build starts");
    child_stdin::write(native.stdin.take().expect("stdin"), input.stdout.as_bytes());
    let expected = native.wait_with_output().expect("the native build ends");
    let expected = String::from_utf8_lossy(&expected.stdout).into_owned();
    assert!(
        expected.contains("8eb1a6ad78f1d433ce76cb2af477676b-2000-"),
        "{expected}"
    );
    let run = work.run(
        &["-f", "json", "-t", "json", "--filter", "compute.wasm"],
        &input.stdout,
        |_| {},
    );
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(run.stdout, expected);
}

/// Writes an executable shell script.
#[cfg(unix)]
fn script(path: &Path, text: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, text).expect("the script is written");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
        .expect("the script is executable");
}

#[cfg(unix)]
#[test]
fn the_wasmtime_fallback_has_hard_limits_and_a_clean_environment() {
    let work = Work::new("fallback");
    // A WebAssembly component: the interpreter reports an unsupported
    // feature, so the fallback runs.
    std::fs::write(work.path("component.wasm"), b"\0asm\x0d\0\x01\0").expect("the module");
    let bin = work.path("bin");
    std::fs::create_dir_all(&bin).expect("the bin folder");
    // The fake runtimes record their arguments and environment, and give
    // the input document back.
    for runtime in ["wasmtime", "wasmer"] {
        let record = work.path(runtime);
        script(
            &bin.join(runtime),
            &tool_path::sh_script(&format!(
                "printf '%s\\n' \"$@\" > '{0}.args'\nenv > '{0}.env'\nexec cat\n",
                record.display()
            )),
        );
    }
    let args = ["-f", "markdown", "-t", "html", "--filter", "component.wasm"];
    let path = tool_path::with_tools(&bin, &["env", "cat"]);
    let run = work.run(&args, "hello world\n", |command| {
        command
            .env("PATH", &path)
            .env("WEAVON_TEST_SECRET", "hunter2");
    });
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(run.stdout, "<p>hello world</p>\n");
    assert!(!work.path("wasmer.args").exists(), "wasmer never runs");
    let arguments = std::fs::read_to_string(work.path("wasmtime.args")).expect("the arguments");
    let arguments: Vec<&str> = arguments.lines().collect();
    for limit in [
        "max-memory-size=33554432",
        "max-memories=1",
        "max-tables=64",
        "max-table-elements=65536",
        "max-wasm-stack=1048576",
    ] {
        let at = arguments.iter().position(|a| *a == limit);
        assert!(
            at.is_some_and(|at| at > 0 && arguments.get(at - 1) == Some(&"-W")),
            "{arguments:?}"
        );
    }
    let timeout = arguments
        .iter()
        .find_map(|a| a.strip_prefix("timeout=")?.strip_suffix("ms"))
        .and_then(|ms| ms.parse::<u64>().ok());
    assert!(
        timeout.is_some_and(|ms| (1..=30_000).contains(&ms)),
        "{arguments:?}"
    );
    assert!(!arguments.contains(&"--inherit-env"), "{arguments:?}");
    assert!(arguments.contains(&"PANDOC_VERSION=3.14"), "{arguments:?}");
    let environment = std::fs::read_to_string(work.path("wasmtime.env")).expect("the environment");
    assert!(!environment.contains("WEAVON_TEST_SECRET"), "{environment}");
    assert!(!environment.contains("PANDOC_VERSION"), "{environment}");
    assert!(environment.contains("PATH="), "{environment}");
    // With only wasmer on the `PATH`, the filter fails: wasmer has no
    // equivalent hard limits.
    std::fs::remove_file(bin.join("wasmtime")).expect("wasmtime is removed");
    let run = work.run(&args, "hello world\n", |command| {
        command.env("PATH", &path);
    });
    assert_eq!(run.code, 83, "{run:?}");
    assert!(run.stderr.contains("Install wasmtime"), "{run:?}");
    assert!(!work.path("wasmer.args").exists(), "wasmer never runs");
}
