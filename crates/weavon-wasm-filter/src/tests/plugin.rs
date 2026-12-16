use std::io;
use std::sync::atomic::{AtomicU64, Ordering};

use weavon_core::ConversionLimits;
use weavon_core::byte_source::{ByteSource, SliceSource};

use super::*;

const RETURN: u8 = 0x0F;
const I32_NE: u8 = 0x47;
const I32_LT_S: u8 = 0x48;
const I64_NE: u8 = 0x52;
const I64_ADD: u8 = 0x7C;
const I64_SUB: u8 = 0x7D;
const I64_SHR_U: u8 = 0x88;

const INPUT_SIZE: u8 = 0;
const READ_AT: u8 = 1;
const WRITE: u8 = 2;

const INVALID: i32 = PluginErrorCode::InvalidArgument.code();
const READ_LIMIT: i32 = PluginErrorCode::ReadLimit.code();
const BOUNDS: i32 = PluginErrorCode::MemoryBounds.code();
const IO: i32 = PluginErrorCode::Io.code();
const OUTPUT_LIMIT: i32 = PluginErrorCode::OutputLimit.code();

fn imports() -> Builder {
    let mut b = Builder::default();
    let indices = [
        b.import("weavon", "input_size", &[], &[I64]),
        b.import("weavon", "read_at", &[I64, I32, I32], &[I32]),
        b.import("weavon", "write", &[I32, I32], &[I32]),
    ];
    assert_eq!(indices, [INPUT_SIZE, READ_AT, WRITE].map(u32::from));
    b
}

fn plugin(body: &[u8], locals: &[(u32, u8)]) -> Vec<u8> {
    let mut b = imports();
    b.memory(1, None);
    let run = b.func(&[], &[I32], locals, body);
    b.export("weavon_plugin_run", 0, run);
    b.build()
}

#[derive(Clone, Copy)]
enum Call {
    Read(i64, i32, i32),
    Write(i32, i32),
}

fn checks(calls: &[(Call, i32)]) -> Vec<u8> {
    let mut body = Vec::new();
    for (index, &(call, expected)) in calls.iter().enumerate() {
        body.extend(match call {
            Call::Read(offset, ptr, len) => {
                asm![i64c(offset), i32c(ptr), i32c(len), [CALL, READ_AT]]
            }
            Call::Write(ptr, len) => asm![i32c(ptr), i32c(len), [CALL, WRITE]],
        });
        let number = i32::try_from(index + 1).unwrap();
        body.extend(asm![
            i32c(expected),
            [I32_NE, IF, VOID],
            i32c(number),
            [RETURN, END]
        ]);
    }
    body.extend(i32c(0));
    plugin(&body, &[])
}

fn run_checks(
    calls: &[(Call, i32)],
    source: &dyn ByteSource,
    limits: &PluginLimits,
) -> (PluginStats, Vec<u8>) {
    let mut out = Vec::new();
    match run_plugin_to_writer(&checks(calls), source, &mut out, limits) {
        Ok(stats) => (stats, out),
        Err(error) => panic!("{error}"),
    }
}

struct Pattern {
    len: u64,
    given: AtomicU64,
}

impl Pattern {
    fn new(len: u64) -> Self {
        Pattern {
            len,
            given: AtomicU64::new(0),
        }
    }

    fn given(&self) -> u64 {
        self.given.load(Ordering::Relaxed)
    }

    fn bytes(&self, offset: u64, len: u64) -> Vec<u8> {
        (offset..offset + len).map(pattern_byte).collect()
    }
}

fn pattern_byte(offset: u64) -> u8 {
    (offset.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 56) as u8
}

impl ByteSource for Pattern {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let rest = self.len.saturating_sub(offset);
        let count = usize::try_from(rest).map_or(buf.len(), |rest| rest.min(buf.len()));
        for (at, byte) in (offset..).zip(&mut buf[..count]) {
            *byte = pattern_byte(at);
        }
        self.given.fetch_add(count as u64, Ordering::Relaxed);
        Ok(count)
    }
}

#[test]
fn a_plugin_with_64_kib_of_memory_reads_the_end_middle_and_start_of_16_mib() {
    let size: u64 = 16 << 20;
    let source = Pattern::new(size);
    let copy = |offset: Vec<u8>| {
        asm![
            offset,
            i32c(0),
            i32c(4096),
            [CALL, READ_AT],
            i32c(4096),
            [I32_NE, IF, VOID],
            i32c(1),
            [RETURN, END],
            i32c(0),
            i32c(4096),
            [CALL, WRITE, IF, VOID],
            i32c(2),
            [RETURN, END],
        ]
    };
    let body = asm![
        [CALL, INPUT_SIZE, LOCAL_SET, 0],
        copy(asm![[LOCAL_GET, 0], i64c(4096), [I64_SUB]]),
        copy(asm![[LOCAL_GET, 0], i64c(1), [I64_SHR_U]]),
        copy(i64c(0)),
        [LOCAL_GET, 0],
        i32c(0),
        i32c(4096),
        [CALL, READ_AT, IF, VOID],
        i32c(3),
        [RETURN, END],
        i32c(0),
    ];
    let limits = PluginLimits {
        max_memory_bytes: 64 << 10,
        ..PluginLimits::default()
    };
    let mut out = Vec::new();
    let stats =
        run_plugin_to_writer(&plugin(&body, &[(1, I64)]), &source, &mut out, &limits).unwrap();
    let expected = [
        source.bytes(size - 4096, 4096),
        source.bytes(size / 2, 4096),
        source.bytes(0, 4096),
    ]
    .concat();
    assert_eq!(out, expected);
    assert_eq!(stats.bytes_read, 3 * 4096);
    assert_eq!(stats.bytes_written, 3 * 4096);
    assert_eq!(source.given(), 3 * 4096);
    let copies = 3 * 4096 + 3 * (4096 / 64);
    assert!((copies..copies + 100).contains(&stats.fuel_used));
}

#[test]
fn a_plugin_copies_its_whole_input_in_pieces() {
    let input: Vec<u8> = (0..10_000u32).map(|n| (n % 251) as u8).collect();
    let body = asm![
        [BLOCK, VOID, LOOP, VOID],
        [LOCAL_GET, 0],
        i32c(0),
        i32c(4096),
        [CALL, READ_AT, LOCAL_TEE, 1, I32_EQZ, BR_IF, 1],
        [LOCAL_GET, 1],
        i32c(0),
        [I32_LT_S, IF, VOID, LOCAL_GET, 1, RETURN, END],
        i32c(0),
        [LOCAL_GET, 1, CALL, WRITE, IF, VOID],
        i32c(-100),
        [RETURN, END],
        [
            LOCAL_GET,
            0,
            LOCAL_GET,
            1,
            I64_EXTEND_I32_U,
            I64_ADD,
            LOCAL_SET,
            0
        ],
        [BR, 0, END, END],
        i32c(0),
    ];
    let wasm = plugin(&body, &[(1, I64), (1, I32)]);
    let output = run_plugin(&wasm, &SliceSource(&input[..]), &PluginLimits::default()).unwrap();
    assert_eq!(output, input);
}

#[test]
fn a_read_above_the_read_limit_gives_an_error_code_and_reads_nothing() {
    let limits = PluginLimits {
        max_read_chunk: 16,
        ..PluginLimits::default()
    };
    let source = SliceSource(vec![b'x'; 64]);
    let (stats, out) = run_checks(
        &[
            (Call::Read(0, 0, 17), READ_LIMIT),
            (Call::Read(0, 0, i32::MAX), READ_LIMIT),
            (Call::Write(0, 17), 0),
            (Call::Read(0, 0, 16), 16),
            (Call::Write(0, 16), 0),
        ],
        &source,
        &limits,
    );
    assert_eq!(out, [vec![0; 17], vec![b'x'; 16]].concat());
    assert_eq!(stats.bytes_read, 16);
}

#[test]
fn hostile_read_at_arguments_give_error_codes_and_copy_nothing() {
    let source = SliceSource(&b"0123456789"[..]);
    let (stats, out) = run_checks(
        &[
            (Call::Read(0, 65_535, 2), BOUNDS),
            (Call::Write(65_535, 1), 0),
            (Call::Read(0, -1, 1), BOUNDS),
            (Call::Read(0, i32::MAX, 1), BOUNDS),
            (Call::Read(0, -16, 32), BOUNDS),
            (Call::Read(0, 0, -1), INVALID),
            (Call::Read(-1, 0, 1), INVALID),
            (Call::Read(i64::MIN, 0, 1), INVALID),
            (Call::Read(i64::MAX, 0, 1), 0),
            (Call::Read(10, 0, 4), 0),
            (Call::Read(0, 0, 0), 0),
            (Call::Read(0, 65_534, 2), 2),
            (Call::Read(8, 0, 4), 2),
            (Call::Write(65_534, 2), 0),
            (Call::Write(0, 2), 0),
        ],
        &source,
        &PluginLimits::default(),
    );
    assert_eq!(out, b"\x000189");
    assert_eq!(stats.bytes_read, 4);
}

#[test]
fn hostile_write_arguments_give_error_codes_and_write_nothing() {
    let (stats, out) = run_checks(
        &[
            (Call::Write(-1, 1), BOUNDS),
            (Call::Write(i32::MAX, 1), BOUNDS),
            (Call::Write(-16, 32), BOUNDS),
            (Call::Write(65_535, 2), BOUNDS),
            (Call::Write(0, 65_537), BOUNDS),
            (Call::Write(0, -1), INVALID),
            (Call::Write(i32::MIN, i32::MIN), INVALID),
            (Call::Write(65_536, 0), 0),
            (Call::Write(0, 3), 0),
        ],
        &Pattern::new(0),
        &PluginLimits::default(),
    );
    assert_eq!(out, [0, 0, 0]);
    assert_eq!(stats.bytes_written, 3);
}

#[test]
fn a_write_above_the_output_limit_gives_an_error_code_and_writes_nothing() {
    let limits = PluginLimits {
        max_output_bytes: 10,
        ..PluginLimits::default()
    };
    let (stats, out) = run_checks(
        &[
            (Call::Write(0, 8), 0),
            (Call::Write(0, 8), OUTPUT_LIMIT),
            (Call::Write(0, 2), 0),
            (Call::Write(0, 1), OUTPUT_LIMIT),
            (Call::Write(0, 0), 0),
        ],
        &Pattern::new(0),
        &limits,
    );
    assert_eq!(out.len(), 10);
    assert_eq!(stats.bytes_written, 10);
}

#[test]
fn fuel_for_each_read_byte_stops_a_plugin_that_reads_in_a_loop() {
    let body = asm![
        [LOOP, VOID],
        i64c(0),
        i32c(0),
        i32c(4096),
        [CALL, READ_AT, DROP, BR, 0, END],
        i32c(0),
    ];
    let wasm = plugin(&body, &[]);
    for fuel_per_read_byte in [1, 10] {
        let source = Pattern::new(1 << 20);
        let limits = PluginLimits {
            max_fuel: 1_000_000,
            fuel_per_read_byte,
            ..PluginLimits::default()
        };
        let result = run_plugin(&wasm, &source, &limits);
        assert!(matches!(result, Err(PluginError::OutOfFuel)), "{result:?}");
        assert!(source.given() > 0);
        assert!(source.given() <= limits.max_fuel / fuel_per_read_byte);
    }
}

#[test]
fn a_limit_on_the_last_fuel_unit_is_not_out_of_fuel() {
    let mut b = imports();
    b.memory(1, None);
    let helper = b.func(&[], &[I32], &[], &i32c(0));
    let run = b.func(&[], &[I32], &[], &[CALL, helper as u8]);
    b.export("weavon_plugin_run", 0, run);
    let limits = PluginLimits {
        max_fuel: 1,
        max_call_depth: 1,
        ..PluginLimits::default()
    };
    let result = run_plugin(&b.build(), &Pattern::new(0), &limits);
    assert!(
        matches!(&result, Err(PluginError::Limit(m)) if m.contains("call depth")),
        "{result:?}"
    );

    let wasm = plugin(&i32c(0), &[]);
    let limits = PluginLimits {
        max_fuel: 0,
        max_value_stack: 0,
        ..PluginLimits::default()
    };
    let result = run_plugin(&wasm, &Pattern::new(0), &limits);
    assert!(
        matches!(&result, Err(PluginError::Limit(m)) if m.contains("value stack")),
        "{result:?}"
    );
    let limits = PluginLimits {
        max_value_stack: 1,
        ..limits
    };
    let result = run_plugin(&wasm, &Pattern::new(0), &limits);
    assert!(matches!(result, Err(PluginError::OutOfFuel)), "{result:?}");
}

#[test]
fn a_failed_source_read_gives_an_error_code_and_its_fuel_back() {
    struct Failing;
    impl ByteSource for Failing {
        fn len(&self) -> u64 {
            100
        }

        fn read_at(&self, _: u64, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("bad sector"))
        }
    }
    let limits = PluginLimits {
        fuel_per_read_byte: 1000,
        ..PluginLimits::default()
    };
    let (stats, _) = run_checks(&[(Call::Read(0, 0, 4), IO)], &Failing, &limits);
    assert_eq!(stats.bytes_read, 0);
    assert!(stats.fuel_used < 1000, "{}", stats.fuel_used);
}

struct Interrupting {
    interruptions: u64,
    calls: AtomicU64,
    source: Pattern,
}

impl Interrupting {
    fn new(interruptions: u64) -> Self {
        Interrupting {
            interruptions,
            calls: AtomicU64::new(0),
            source: Pattern::new(64),
        }
    }
}

impl ByteSource for Interrupting {
    fn len(&self) -> u64 {
        self.source.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        if self.calls.fetch_add(1, Ordering::Relaxed) < self.interruptions {
            return Err(io::ErrorKind::Interrupted.into());
        }
        self.source.read_at(offset, buf)
    }
}

#[test]
fn an_interrupted_source_read_is_tried_again() {
    let source = Interrupting::new(2);
    let (stats, out) = run_checks(
        &[(Call::Read(8, 0, 16), 16), (Call::Write(0, 16), 0)],
        &source,
        &PluginLimits::default(),
    );
    assert_eq!(out, source.source.bytes(8, 16));
    assert_eq!(stats.bytes_read, 16);
}

#[test]
fn a_source_that_is_always_interrupted_uses_all_fuel() {
    let limits = PluginLimits {
        max_fuel: 1000,
        ..PluginLimits::default()
    };
    let wasm = checks(&[(Call::Read(0, 0, 16), 16)]);
    let result = run_plugin(&wasm, &Interrupting::new(u64::MAX), &limits);
    assert!(matches!(result, Err(PluginError::OutOfFuel)), "{result:?}");
}

#[test]
fn a_failed_output_writer_stops_the_plugin() {
    struct Broken;
    impl io::Write for Broken {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::other("disk full"))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let wasm = checks(&[(Call::Write(0, 1), 0)]);
    let result = run_plugin_to_writer(
        &wasm,
        &Pattern::new(0),
        &mut Broken,
        &PluginLimits::default(),
    );
    match result {
        Err(PluginError::Io(error)) => assert_eq!(error.to_string(), "disk full"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn input_size_gives_sizes_up_to_i64_max_and_refuses_larger_inputs() {
    let largest = Pattern::new(i64::MAX as u64);
    let body = asm![[CALL, INPUT_SIZE], i64c(i64::MAX), [I64_NE]];
    run_plugin(&plugin(&body, &[]), &largest, &PluginLimits::default()).unwrap();
    let (stats, _) = run_checks(
        &[(Call::Read(i64::MAX - 2, 0, 4), 2)],
        &largest,
        &PluginLimits::default(),
    );
    assert_eq!(stats.bytes_read, 2);
    for len in [i64::MAX as u64 + 1, u64::MAX] {
        let result = run_plugin(
            &plugin(&i32c(0), &[]),
            &Pattern::new(len),
            &PluginLimits::default(),
        );
        assert!(matches!(result, Err(PluginError::InputTooLarge(size)) if size == len));
    }
}

fn rejected(wasm: &[u8]) -> WasmError {
    let source = Pattern::new(16);
    let mut out = Vec::new();
    match run_plugin_to_writer(wasm, &source, &mut out, &PluginLimits::default()) {
        Err(PluginError::InvalidModule(error)) => {
            assert!(out.is_empty());
            assert_eq!(source.given(), 0);
            error
        }
        other => panic!("{other:?}"),
    }
}

fn finish(mut b: Builder) -> Vec<u8> {
    b.memory(1, None);
    let run = b.func(&[], &[I32], &[], &i32c(0));
    b.export("weavon_plugin_run", 0, run);
    b.build()
}

#[test]
fn a_plugin_has_only_the_weavon_imports_and_needs_its_two_exports() {
    let mut b = imports();
    b.wasi("fd_write", &[I32; 4]);
    assert!(matches!(
        rejected(&finish(b)),
        WasmError::Link(m) if m.contains("wasi_snapshot_preview1::fd_write")
    ));
    let mut b = Builder::default();
    b.import("weavon", "read_at", &[I32, I32, I32], &[I32]);
    assert_eq!(
        rejected(&finish(b)),
        WasmError::Link("wrong type for weavon::read_at".into())
    );
    let mut b = Builder::default();
    b.import("weavon", "open", &[I32], &[I32]);
    assert_eq!(
        rejected(&finish(b)),
        WasmError::Link("unknown import weavon::open".into())
    );

    let mut b = imports();
    let run = b.func(&[], &[I32], &[], &i32c(0));
    b.export("weavon_plugin_run", 0, run);
    assert!(matches!(rejected(&b.build()), WasmError::Abi(m) if m.contains("memory")));
    let mut b = imports();
    b.memory(1, None);
    assert!(matches!(rejected(&b.build()), WasmError::Abi(m) if m.contains("weavon_plugin_run")));
    let mut b = imports();
    b.memory(1, None);
    let run = b.func(&[I32], &[I32], &[], &[LOCAL_GET, 0]);
    b.export("weavon_plugin_run", 0, run);
    assert!(matches!(rejected(&b.build()), WasmError::Abi(m) if m.contains("[] -> [i32]")));

    let limits = PluginLimits {
        max_module_bytes: 8,
        ..PluginLimits::default()
    };
    let result = run_plugin(&finish(imports()), &Pattern::new(0), &limits);
    assert!(matches!(result, Err(PluginError::Limit(_))), "{result:?}");
}

#[test]
fn an_invalid_module_is_rejected_before_its_initial_memory_is_checked() {
    let oversized = |mut b: Builder, body: &[u8]| {
        b.memory(1000, None);
        let run = b.func(&[], &[I32], &[], body);
        b.export("weavon_plugin_run", 0, run);
        b.build()
    };
    let mut b = imports();
    b.wasi("fd_write", &[I32; 4]);
    assert!(matches!(
        rejected(&oversized(b, &i32c(0))),
        WasmError::Link(m) if m.contains("wasi_snapshot_preview1::fd_write")
    ));
    assert!(matches!(
        rejected(&oversized(imports(), &[I32_ADD])),
        WasmError::Invalid(_)
    ));
    let result = run_plugin(
        &oversized(imports(), &i32c(0)),
        &Pattern::new(0),
        &PluginLimits::default(),
    );
    assert!(
        matches!(result, Err(PluginError::MemoryLimit)),
        "{result:?}"
    );
}

#[test]
fn a_filter_still_cannot_import_the_plugin_functions() {
    let mut b = imports();
    let start = b.func(&[], &[], &[], &[]);
    b.export("_start", 0, start);
    assert_eq!(
        run(&b.build()).status,
        Err(WasmError::Link("unknown import weavon::input_size".into()))
    );
}

#[test]
fn a_status_other_than_0_and_a_trap_are_errors() {
    let source = Pattern::new(0);
    let limits = PluginLimits::default();
    let result = run_plugin(&plugin(&i32c(42), &[]), &source, &limits);
    assert!(matches!(result, Err(PluginError::PluginReturned(42))));
    let result = run_plugin(&plugin(&i32c(-1), &[]), &source, &limits);
    assert!(matches!(result, Err(PluginError::PluginReturned(-1))));

    let body = asm![i32c(0), i32c(4), [CALL, WRITE, DROP, UNREACHABLE]];
    let mut out = Vec::new();
    let result = run_plugin_to_writer(&plugin(&body, &[]), &source, &mut out, &limits);
    assert!(matches!(result, Err(PluginError::Trap(m)) if m == "unreachable"));
    assert_eq!(out, [0; 4]);
}

#[test]
fn the_memory_limit_applies_to_the_initial_memory_and_to_memory_grow() {
    let limits = PluginLimits {
        max_memory_bytes: 64 << 10,
        ..PluginLimits::default()
    };
    let mut b = imports();
    b.memory(2, None);
    let run = b.func(&[], &[I32], &[], &i32c(0));
    b.export("weavon_plugin_run", 0, run);
    let result = run_plugin(&b.build(), &Pattern::new(0), &limits);
    assert!(
        matches!(result, Err(PluginError::MemoryLimit)),
        "{result:?}"
    );

    let mut b = imports();
    b.memory(1, None);
    let body = asm![
        i32c(1),
        [MEMORY_GROW, 0],
        i32c(-1),
        [I32_EQ, IF, VOID, UNREACHABLE, END],
        i32c(0),
    ];
    let run = b.func(&[], &[I32], &[], &body);
    b.export("weavon_plugin_run", 0, run);
    let wasm = b.build();
    let result = run_plugin(&wasm, &Pattern::new(0), &limits);
    assert!(
        matches!(result, Err(PluginError::MemoryLimit)),
        "{result:?}"
    );
    let two_pages = PluginLimits {
        max_memory_bytes: 128 << 10,
        ..limits
    };
    run_plugin(&wasm, &Pattern::new(0), &two_pages).unwrap();
}

#[test]
fn a_trap_after_a_failed_memory_grow_stays_a_trap() {
    let limits = PluginLimits {
        max_memory_bytes: 128 << 10,
        ..PluginLimits::default()
    };
    let run = |body: &[u8]| run_plugin(&plugin(body, &[]), &Pattern::new(0), &limits);
    let failed_grow = asm![i32c(2), [MEMORY_GROW, 0, DROP]];
    let result = run(&asm![failed_grow, i32c(1), i32c(0), [I32_DIV_S]]);
    assert!(
        matches!(&result, Err(PluginError::Trap(m)) if m == "integer divide by zero"),
        "{result:?}"
    );
    let result = run(&asm![
        failed_grow,
        i32c(1),
        [MEMORY_GROW, 0, DROP, UNREACHABLE]
    ]);
    assert!(
        matches!(&result, Err(PluginError::Trap(m)) if m == "unreachable"),
        "{result:?}"
    );
    let result = run(&asm![failed_grow, [UNREACHABLE]]);
    assert!(
        matches!(result, Err(PluginError::MemoryLimit)),
        "{result:?}"
    );
}

#[test]
fn the_limits_of_a_conversion_lower_the_output_limit() {
    let local = PluginLimits::from(ConversionLimits::local_server(1 << 20));
    assert_eq!(local.max_output_bytes, 2 << 20);
    let defaults = PluginLimits::default();
    assert_eq!(
        PluginLimits {
            max_output_bytes: defaults.max_output_bytes,
            ..local
        },
        defaults
    );
    assert_eq!(PluginLimits::from(ConversionLimits::default()), defaults);
}

#[test]
fn a_start_function_runs_under_the_plugin_limits() {
    let with_start = |body: &[u8]| {
        let mut b = imports();
        b.memory(1, None);
        let start = b.func(&[], &[], &[], body);
        b.start = Some(start);
        let run = b.func(&[], &[I32], &[], &asm![i32c(0), [I32_LOAD, 2, 0]]);
        b.export("weavon_plugin_run", 0, run);
        b.build()
    };
    let source = Pattern::new(0);
    let write = with_start(&asm![
        i32c(0),
        i32c(0),
        i32c(8),
        [CALL, WRITE, I32_STORE, 2, 0]
    ]);
    let mut out = Vec::new();
    run_plugin_to_writer(&write, &source, &mut out, &PluginLimits::default()).unwrap();
    assert_eq!(out, [0; 8]);
    let limits = PluginLimits {
        max_output_bytes: 4,
        ..PluginLimits::default()
    };
    let mut out = Vec::new();
    let result = run_plugin_to_writer(&write, &source, &mut out, &limits);
    assert!(
        matches!(result, Err(PluginError::PluginReturned(OUTPUT_LIMIT))),
        "{result:?}"
    );
    assert!(out.is_empty());

    let limits = PluginLimits {
        max_fuel: 1000,
        ..PluginLimits::default()
    };
    let result = run_plugin(&with_start(&[LOOP, VOID, BR, 0, END]), &source, &limits);
    assert!(matches!(result, Err(PluginError::OutOfFuel)), "{result:?}");
}

fn read_then_loop() -> Vec<u8> {
    plugin(
        &asm![
            i64c(0),
            i32c(0),
            i32c(16),
            [CALL, READ_AT, DROP],
            [LOOP, VOID, BR, 0, END],
            i32c(0),
        ],
        &[],
    )
}

struct Cancelling {
    token: CancelToken,
    interrupted: bool,
    source: Pattern,
}

impl ByteSource for Cancelling {
    fn len(&self) -> u64 {
        self.source.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        self.token.cancel();
        if self.interrupted {
            return Err(io::ErrorKind::Interrupted.into());
        }
        self.source.read_at(offset, buf)
    }
}

#[test]
fn a_cancelled_or_expired_context_stops_a_plugin_before_it_reads() {
    let wasm = read_then_loop();
    let token = CancelToken::new();
    token.cancel();
    let mut cancelled = context();
    cancelled.set_cancel_token(Some(token));
    let mut expired = context();
    expired.set_deadline(Some(Instant::now()));
    for (context, expected) in [
        (cancelled, weavon_core::Error::Cancelled),
        (expired, weavon_core::Error::Timeout),
    ] {
        let source = Pattern::new(64);
        let result = run_plugin_with_context(&wasm, &source, &PluginLimits::default(), &context);
        assert!(
            matches!(&result, Err(PluginError::Interrupted(error)) if *error == expected),
            "{result:?}"
        );
        assert_eq!(source.given(), 0);
    }
}

#[test]
fn a_cancel_during_the_run_stops_a_loop_and_a_read_at_that_retries() {
    let wasm = read_then_loop();
    for interrupted in [false, true] {
        let token = CancelToken::new();
        let mut context = context();
        context.set_cancel_token(Some(token.clone()));
        let source = Cancelling {
            token,
            interrupted,
            source: Pattern::new(64),
        };
        let mut out = Vec::new();
        let result = run_plugin_to_writer_with_context(
            &wasm,
            &source,
            &mut out,
            &PluginLimits::default(),
            &context,
        );
        assert!(
            matches!(
                result,
                Err(PluginError::Interrupted(weavon_core::Error::Cancelled))
            ),
            "{interrupted}: {result:?}"
        );
        assert_eq!(source.source.given(), if interrupted { 0 } else { 16 });
    }
    let result = run_plugin(&wasm, &Pattern::new(64), &PluginLimits::default());
    assert!(matches!(result, Err(PluginError::OutOfFuel)), "{result:?}");
}

#[test]
fn a_deadline_that_passes_during_the_run_stops_the_plugin() {
    struct WaitPast(Instant);
    impl ByteSource for WaitPast {
        fn len(&self) -> u64 {
            64
        }

        fn read_at(&self, _: u64, _: &mut [u8]) -> io::Result<usize> {
            while Instant::now() < self.0 {
                std::thread::sleep(self.0.saturating_duration_since(Instant::now()));
            }
            Ok(0)
        }
    }
    let deadline = Instant::now() + Duration::from_millis(20);
    let mut context = context();
    context.set_deadline(Some(deadline));
    let result = run_plugin_with_context(
        &read_then_loop(),
        &WaitPast(deadline),
        &PluginLimits::default(),
        &context,
    );
    assert!(
        matches!(
            result,
            Err(PluginError::Interrupted(weavon_core::Error::Timeout))
        ),
        "{result:?}"
    );
}

#[test]
fn restricted_plugin_limits_stop_what_the_defaults_permit() {
    let normal = PluginLimits::default();
    let strict = PluginLimits::restricted();
    assert!(strict.max_module_bytes < normal.max_module_bytes);
    assert!(strict.max_fuel < normal.max_fuel);
    assert!(strict.max_memory_bytes < normal.max_memory_bytes);
    assert!(strict.max_read_chunk < normal.max_read_chunk);
    assert!(strict.max_output_bytes < normal.max_output_bytes);
    let source = Pattern::new(1 << 20);

    let large = vec![0; strict.max_module_bytes + 1];
    let result = run_plugin(&large, &source, &strict);
    assert!(
        matches!(&result, Err(PluginError::Limit(m)) if m.contains("module size")),
        "{result:?}"
    );
    let result = run_plugin(&large, &source, &normal);
    assert!(
        matches!(result, Err(PluginError::InvalidModule(_))),
        "{result:?}"
    );

    let pages = u32::try_from(strict.max_memory_bytes / 65_536 + 1).unwrap();
    let mut b = imports();
    b.memory(pages, None);
    let read = i32::try_from(strict.max_read_chunk + 1).unwrap();
    let body = asm![i64c(0), i32c(0), i32c(read), [CALL, READ_AT]];
    let run = b.func(&[], &[I32], &[], &body);
    b.export("weavon_plugin_run", 0, run);
    let wasm = b.build();
    let result = run_plugin(&wasm, &source, &strict);
    assert!(
        matches!(result, Err(PluginError::MemoryLimit)),
        "{result:?}"
    );
    let result = run_plugin(&wasm, &source, &normal);
    assert!(
        matches!(result, Err(PluginError::PluginReturned(count)) if count == read),
        "{result:?}"
    );
    let roomy = PluginLimits {
        max_memory_bytes: normal.max_memory_bytes,
        ..strict
    };
    let result = run_plugin(&wasm, &source, &roomy);
    assert!(
        matches!(result, Err(PluginError::PluginReturned(READ_LIMIT))),
        "{result:?}"
    );
}

#[test]
fn a_sandboxed_or_restricted_context_gets_the_restricted_plugin_limits() {
    let mut context = context();
    assert_eq!(PluginLimits::for_context(&context), PluginLimits::default());
    context.set_conversion_limits(ConversionLimits::restricted());
    assert_eq!(
        PluginLimits::for_context(&context),
        PluginLimits::restricted()
    );
    context.limits.max_output_size = 1000;
    assert_eq!(
        PluginLimits::for_context(&context),
        PluginLimits {
            max_output_bytes: 1000,
            ..PluginLimits::restricted()
        }
    );
    let sandboxed = Context::new(Box::new(PureHost::sandboxed()));
    assert_eq!(
        PluginLimits::for_context(&sandboxed),
        PluginLimits::restricted()
    );
}
