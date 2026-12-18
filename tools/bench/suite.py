#!/usr/bin/env python3
"""Runs the Weavon benchmark suite and writes one self-contained JSON result file.

Reuses the process timing and rusage helpers from `tools/bench/run.py` and the
PDF engine helpers from `tools/bench/pdf_engines.py`.

Usage:
    python3 tools/bench/suite.py --out benchmarks/results/<commit>-<platform>.json
"""

from __future__ import annotations

import argparse
import ctypes
import dataclasses
import datetime
import gzip
import hashlib
import json
import math
import os
import pathlib
import platform
import shutil
import statistics
import subprocess
import sys
import tarfile
import tempfile
import time
import tomllib
import urllib.error
import urllib.request
import zipfile

BENCH_DIR = pathlib.Path(__file__).resolve().parent
ROOT = BENCH_DIR.parents[1]
if str(BENCH_DIR) not in sys.path:
    sys.path.insert(0, str(BENCH_DIR))

import pdf_engines  # noqa: E402

if str(ROOT / "tools") not in sys.path:
    sys.path.insert(0, str(ROOT / "tools"))
import paths as repo_paths  # noqa: E402
import run as bench_run  # noqa: E402

SCHEMA_VERSION = 2
RESULT_KIND = "weavon-benchmark-result"

ALL_SUITES = ("cold-start", "conversion", "pdf", "release-assets", "wasm")

# 11 conversion workloads from docs/BENCHMARKS.md (plus cold-start = 12 Weavon vs Pandoc workloads).
CONVERSION_WORKLOADS: tuple[dict, ...] = (
    {
        "id": "cm-json",
        "label": "CommonMark to JSON",
        "args": ("-f", "commonmark", "-t", "json"),
        "input": "benchmarks/inputs/suite-1m.md",
    },
    {
        "id": "html-json",
        "label": "HTML to JSON",
        "args": ("-f", "html", "-t", "json"),
        "input": "benchmarks/inputs/suite-1m.html",
    },
    {
        "id": "json-json",
        "label": "JSON to JSON",
        "args": ("-f", "json", "-t", "json"),
        "input": "benchmarks/inputs/suite-1m.json",
    },
    {
        "id": "json-html",
        "label": "JSON to HTML",
        "args": ("-f", "json", "-t", "html"),
        "input": "benchmarks/inputs/suite-1m.json",
    },
    {
        "id": "json-html-nohl",
        "label": "JSON to HTML, no highlighting",
        "args": ("-f", "json", "-t", "html", "--syntax-highlighting=none"),
        "input": "benchmarks/inputs/suite-1m.json",
    },
    {
        "id": "json-latex",
        "label": "JSON to LaTeX",
        "args": ("-f", "json", "-t", "latex"),
        "input": "benchmarks/inputs/suite-1m.json",
    },
    {
        "id": "json-latex-nohl",
        "label": "JSON to LaTeX, no highlighting",
        "args": ("-f", "json", "-t", "latex", "--syntax-highlighting=none"),
        "input": "benchmarks/inputs/suite-1m.json",
    },
    {
        "id": "md-html",
        "label": "Markdown to HTML",
        "args": ("-f", "markdown", "-t", "html"),
        "input": "benchmarks/inputs/suite-1m.md",
    },
    {
        "id": "md-html-nohl",
        "label": "Markdown to HTML, no highlighting",
        "args": ("-f", "markdown", "-t", "html", "--syntax-highlighting=none"),
        "input": "benchmarks/inputs/suite-1m.md",
    },
    {
        "id": "latex-json",
        "label": "LaTeX to JSON",
        "args": ("-f", "latex", "-t", "json"),
        "input": "benchmarks/inputs/suite-1m.tex",
    },
    {
        "id": "docx-json",
        "label": "DOCX (106 KB) to JSON",
        "args": ("-f", "docx", "-t", "json"),
        "input": "benchmarks/inputs/suite-106k.docx",
    },
)

PDF_WORKLOADS: tuple[dict, ...] = (
    {
        "id": "pdf-cold-start",
        "label": "PDF engines cold start (--version)",
        "kind": "cold",
        "inputs": None,
    },
    {
        "id": "pdf-short-note",
        "label": "Short note (1 page)",
        "kind": "doc",
        "inputs": {
            "markdown": "benchmarks/inputs/pdf/short-note.md",
            "typst": "benchmarks/inputs/pdf/short-note.typ",
            "latex": "benchmarks/inputs/pdf/short-note.tex",
        },
    },
    {
        "id": "pdf-tech-report",
        "label": "Technical report (8 sections, tables, code, math)",
        "kind": "doc",
        "inputs": {
            "markdown": "benchmarks/inputs/pdf/tech-report.md",
            "typst": "benchmarks/inputs/pdf/tech-report.typ",
            "latex": "benchmarks/inputs/pdf/tech-report.tex",
        },
    },
)

WASM_INPUT_REL = "benchmarks/inputs/doc-x100.md"

RELEASE_TARGETS: tuple[dict, ...] = (
    {
        "platform": "macOS ARM64",
        "target": "aarch64-apple-darwin",
        "binary_name": "weavon",
        "archive_ext": ".tar.gz",
    },
    {
        "platform": "macOS x86_64",
        "target": "x86_64-apple-darwin",
        "binary_name": "weavon",
        "archive_ext": ".tar.gz",
    },
    {
        "platform": "Linux ARM64 (glibc)",
        "target": "aarch64-unknown-linux-gnu",
        "binary_name": "weavon",
        "archive_ext": ".tar.gz",
    },
    {
        "platform": "Linux ARM64 (static musl)",
        "target": "aarch64-unknown-linux-musl",
        "binary_name": "weavon",
        "archive_ext": ".tar.gz",
    },
    {
        "platform": "Linux x86_64 (glibc)",
        "target": "x86_64-unknown-linux-gnu",
        "binary_name": "weavon",
        "archive_ext": ".tar.gz",
    },
    {
        "platform": "Linux x86_64 (static musl)",
        "target": "x86_64-unknown-linux-musl",
        "binary_name": "weavon",
        "archive_ext": ".tar.gz",
    },
    {
        "platform": "Windows x86_64",
        "target": "x86_64-pc-windows-msvc",
        "binary_name": "weavon.exe",
        "archive_ext": ".zip",
    },
)

WASM_NODE_SCRIPT = r"""
import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
import { performance } from "node:perf_hooks";
import { pathToFileURL } from "node:url";

const config = JSON.parse(process.argv[1]);
const { createWeavon } = await import(pathToFileURL(config.loaderPath).href);
const inputText = await readFile(config.inputPath, "utf8");

const bundles = [];
for (const spec of config.bundles) {
  const bytes = await readFile(spec.path);
  bundles.push({ ...spec, bytes });
}

// 1. Interleaved instantiate benchmark.
const instSamples = Object.fromEntries(bundles.map((b) => [b.key, []]));
const instRss = Object.fromEntries(bundles.map((b) => [b.key, []]));
const instances = {};

for (let i = 0; i < config.warmup; i += 1) {
  const order = i % 2 === 0 ? bundles : [...bundles].reverse();
  for (const b of order) {
    instances[b.key] = await createWeavon(b.bytes);
  }
}
for (let i = 0; i < config.runs; i += 1) {
  const order = i % 2 === 0 ? bundles : [...bundles].reverse();
  for (const b of order) {
    const t0 = performance.now();
    instances[b.key] = await createWeavon(b.bytes);
    const dt = performance.now() - t0;
    instSamples[b.key].push(Number(dt.toFixed(4)));
    instRss[b.key].push(process.memoryUsage().rss);
  }
}

const versionInfo = instances[bundles[0].key].version();

// 2. Interleaved Markdown -> HTML and CommonMark -> HTML conversion benchmarks.
function benchConvert(fromFmt) {
  const samples = Object.fromEntries(bundles.map((b) => [b.key, []]));
  const rss = Object.fromEntries(bundles.map((b) => [b.key, []]));
  const outputs = {};

  for (const b of bundles) {
    const out = instances[b.key].convert({ input: inputText, from: fromFmt, to: "html" });
    const buf = Buffer.from(out, "utf8");
    if (buf.length === 0) {
      throw new Error(`empty WASM output for ${b.key} (${fromFmt})`);
    }
    outputs[b.key] = {
      output_bytes: buf.length,
      output_sha256: createHash("sha256").update(buf).digest("hex"),
    };
  }

  for (let i = 0; i < config.warmup; i += 1) {
    const order = i % 2 === 0 ? bundles : [...bundles].reverse();
    for (const b of order) {
      instances[b.key].convert({ input: inputText, from: fromFmt, to: "html" });
    }
  }

  for (let i = 0; i < config.runs; i += 1) {
    const order = i % 2 === 0 ? bundles : [...bundles].reverse();
    for (const b of order) {
      const t0 = performance.now();
      const out = instances[b.key].convert({ input: inputText, from: fromFmt, to: "html" });
      const dt = performance.now() - t0;
      if (out.length === 0) {
        throw new Error(`empty WASM output during timed run for ${b.key}`);
      }
      samples[b.key].push(Number(dt.toFixed(4)));
      rss[b.key].push(process.memoryUsage().rss);
    }
  }

  return { samples, rss, outputs };
}

const mdResult = benchConvert("markdown");
const cmResult = benchConvert("commonmark");

process.stdout.write(
  JSON.stringify({
    node_version: process.version,
    wasm_version: versionInfo.version,
    instantiate: { samples: instSamples, rss: instRss },
    md_html: mdResult,
    cm_html: cmResult,
  })
);
"""


def _round4(value: float) -> float:
    return round(float(value), 4)


def compute_spread(samples: list[float]) -> dict[str, float]:
    """Compute spread statistics directly from `samples`."""
    if not samples:
        raise ValueError("samples must not be empty")
    p25 = pdf_engines.percentile(samples, 25.0)
    p75 = pdf_engines.percentile(samples, 75.0)
    p95 = pdf_engines.percentile(samples, 95.0)
    return {
        "min": _round4(min(samples)),
        "p25": _round4(p25),
        "p75": _round4(p75),
        "p95": _round4(p95),
        "max": _round4(max(samples)),
        "iqr": _round4(p75 - p25),
    }


def compute_median(samples: list[float]) -> float:
    """Compute median rounded to 4 decimals directly from `samples`."""
    if not samples:
        raise ValueError("samples must not be empty")
    return _round4(statistics.median(samples))


def compute_int_median(samples: list[int]) -> int:
    """Compute integer median directly from integer `samples`."""
    if not samples:
        raise ValueError("samples must not be empty")
    return int(round(statistics.median(samples)))


def build_tool_metrics(
    *,
    tool: str,
    version: str,
    command: list[str],
    input_record: dict | None,
    warmup: int,
    samples_ms: list[float],
    peak_memory_samples_bytes: list[int],
    cpu_samples_ms: list[float] | None = None,
    output_bytes: int | None = None,
    output_sha256: str | None = None,
    extra: dict | None = None,
) -> dict:
    """Build one normalized workload tool entry whose summaries derive strictly from samples."""
    rounded_wall = [_round4(x) for x in samples_ms]
    rss_ints = [int(x) for x in peak_memory_samples_bytes]
    peak_med = compute_int_median(rss_ints)
    entry: dict = {
        "tool": tool,
        "version": version,
        "command": list(command),
        "input": input_record,
        "runs": len(rounded_wall),
        "warmup": int(warmup),
        "samples_ms": rounded_wall,
        "median_ms": compute_median(rounded_wall),
        "spread_ms": compute_spread(rounded_wall),
        "peak_memory_bytes": peak_med,
        "peak_memory_mib": round(peak_med / (1024.0 * 1024.0), 2),
        "peak_memory_max_bytes": max(rss_ints),
        "peak_memory_samples_bytes": rss_ints,
    }
    if cpu_samples_ms is not None:
        rounded_cpu = [_round4(x) for x in cpu_samples_ms]
        entry["cpu_samples_ms"] = rounded_cpu
        entry["cpu_median_ms"] = compute_median(rounded_cpu)
        entry["cpu_spread_ms"] = compute_spread(rounded_cpu)
    if output_bytes is not None:
        entry["output_bytes"] = int(output_bytes)
    if output_sha256 is not None:
        entry["output_sha256"] = output_sha256
    if extra:
        entry.update(extra)
    return entry


def compute_pair_comparison(
    candidate: dict,
    baseline: dict,
    *,
    candidate_key: str,
    baseline_key: str,
    check_output_equal: bool,
) -> dict:
    """Compute speedup, median ratio, paired ratio spread, and RSS ratio from sample records."""
    cand_med = candidate["median_ms"]
    base_med = baseline["median_ms"]
    eps = 1e-6
    paired = [
        _round4(max(c, eps) / max(b, eps))
        for c, b in zip(candidate["samples_ms"], baseline["samples_ms"])
    ]
    cand_rss = candidate["peak_memory_bytes"]
    base_rss = baseline["peak_memory_bytes"]
    comp: dict = {
        "baseline_tool": baseline_key,
        "candidate_tool": candidate_key,
        "speedup_median": round(max(base_med, eps) / max(cand_med, eps), 3),
        "ratio_median": round(max(cand_med, eps) / max(base_med, eps), 5),
        "paired_ratio_median": compute_median(paired),
        "paired_ratio_spread": compute_spread(paired),
        "rss_ratio": round(base_rss / cand_rss, 3) if cand_rss > 0 else None,
    }
    if check_output_equal:
        comp["output_equal"] = (
            candidate.get("output_sha256") is not None
            and candidate.get("output_sha256") == baseline.get("output_sha256")
        )
    else:
        comp["output_equal"] = None
    return comp


def input_metadata(rel_path: str, root: pathlib.Path = ROOT) -> dict:
    """Return path, byte size, and SHA-256 of a repository input file."""
    full = root / rel_path
    if not full.is_file():
        raise FileNotFoundError(f"Missing benchmark input file: {rel_path}")
    return {
        "path": rel_path,
        "bytes": full.stat().st_size,
        "sha256": bench_run.file_sha256(full),
    }


def normalized_platform_id() -> tuple[str, str, str]:
    """Return (platform_id, os_family, arch) such as ('macos-arm64', 'macos', 'arm64')."""
    sys_name = platform.system().lower()
    if sys_name == "darwin":
        os_family = "macos"
    elif sys_name == "linux":
        os_family = "linux"
    elif sys_name == "windows":
        os_family = "windows"
    else:
        os_family = sys_name

    raw_arch = platform.machine().lower()
    if raw_arch in ("arm64", "aarch64"):
        arch = "arm64"
    elif raw_arch in ("x86_64", "amd64"):
        arch = "x86_64"
    else:
        arch = raw_arch
    return f"{os_family}-{arch}", os_family, arch


def _windows_machine_details() -> tuple[str | None, int | None]:
    """Return (cpu_model, memory_bytes) on Windows using stdlib winreg and ctypes."""
    cpu_model = None
    try:
        import winreg  # type: ignore[import-not-found]

        with winreg.OpenKey(
            winreg.HKEY_LOCAL_MACHINE,
            r"HARDWARE\DESCRIPTION\System\CentralProcessor\0",
        ) as key:
            cpu_model, _ = winreg.QueryValueEx(key, "ProcessorNameString")
            cpu_model = str(cpu_model).strip() or None
    except OSError:
        cpu_model = None

    memory_bytes = None
    try:
        class _MEMORYSTATUSEX(ctypes.Structure):
            _fields_ = [
                ("dwLength", ctypes.c_ulong),
                ("dwMemoryLoad", ctypes.c_ulong),
                ("ullTotalPhys", ctypes.c_ulonglong),
                ("ullAvailPhys", ctypes.c_ulonglong),
                ("ullTotalPageFile", ctypes.c_ulonglong),
                ("ullAvailPageFile", ctypes.c_ulonglong),
                ("ullTotalVirtual", ctypes.c_ulonglong),
                ("ullAvailVirtual", ctypes.c_ulonglong),
                ("ullAvailExtendedVirtual", ctypes.c_ulonglong),
            ]

        stat = _MEMORYSTATUSEX()
        stat.dwLength = ctypes.sizeof(stat)
        if ctypes.windll.kernel32.GlobalMemoryStatusEx(ctypes.byref(stat)):  # type: ignore[attr-defined]
            memory_bytes = int(stat.ullTotalPhys)
    except (AttributeError, OSError):
        memory_bytes = None
    return cpu_model, memory_bytes


def collect_machine_info() -> dict:
    """Collect OS, CPU model, core count, memory, and load metadata."""
    _, os_family, arch = normalized_platform_id()
    if os.name == "nt":
        win_cpu, win_mem = _windows_machine_details()
        env = {
            "os": platform.platform(),
            "python": platform.python_version(),
            "cpu_count": os.cpu_count(),
            "cpu_model": win_cpu,
            "memory_bytes": win_mem,
            "load_average": [],
        }
    else:
        env = bench_run.environment()
    cpu_model = env.get("cpu_model")
    if not cpu_model and os_family == "linux" and shutil.which("lscpu"):
        out = subprocess.run(["lscpu"], capture_output=True, text=True, check=False).stdout
        for line in out.splitlines():
            if line.lower().startswith("model name:"):
                cpu_model = line.split(":", 1)[1].strip()
                break
    if not cpu_model:
        cpu_model = platform.processor() or platform.machine() or "unknown"

    info: dict = {
        "os": f"{platform.system()} {platform.release()}",
        "os_family": os_family,
        "arch": arch,
        "platform": env["os"],
        "cpu_model": cpu_model,
        "core_count": int(env["cpu_count"] or os.cpu_count() or 1),
        "memory_bytes": int(env["memory_bytes"]) if env.get("memory_bytes") else None,
        "python": env["python"],
        "load_avg_start": [round(x, 3) for x in env.get("load_average", [])],
    }
    if env.get("model"):
        info["hardware_model"] = env["model"]
    if levels := env.get("perflevels"):
        info["perflevels"] = levels
        for level in levels:
            if level["name"] == "Performance":
                info["perf_cores"] = level["cores"]
            elif level["name"] == "Efficiency":
                info["efficiency_cores"] = level["cores"]
    runner_os = os.environ.get("ImageOS") or os.environ.get("RUNNER_NAME")
    if runner_os:
        info["ci_runner"] = runner_os
    return info


def git_info(root: pathlib.Path = ROOT) -> dict:
    """Return commit SHA, short commit, and dirty flag for the repository."""
    commit = subprocess.run(
        ["git", "-C", str(root), "rev-parse", "HEAD"],
        capture_output=True,
        text=True,
        check=True,
    ).stdout.strip()
    dirty = bool(
        subprocess.run(
            ["git", "-C", str(root), "status", "--porcelain"],
            capture_output=True,
            text=True,
            check=True,
        ).stdout.strip()
    )
    return {
        "commit": commit,
        "short_commit": commit[:7],
        "dirty": dirty,
    }


def workspace_version(root: pathlib.Path = ROOT) -> str:
    cargo = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))
    return str(cargo["workspace"]["package"]["version"])


def binary_tool_record(name: str, binary: pathlib.Path) -> dict:
    """Return normalized metadata for one executable binary."""
    raw_version = pdf_engines.version_text(binary)
    version_lines = bench_run.public_version(raw_version) if raw_version else ["unknown"]
    version_first = version_lines[0] if version_lines else "unknown"
    return {
        "name": name,
        "version": version_first,
        "version_lines": version_lines,
        "binary_bytes": binary.stat().st_size,
        "sha256": bench_run.file_sha256(binary),
        "shared_libs": pdf_engines.dynamic_libs(binary),
    }


def clean_env(extra_dirs: list[pathlib.Path] | None = None) -> dict[str, str]:
    """Build a child process environment with GHCRTS unset and tool dirs on PATH."""
    env = dict(os.environ)
    env.pop("GHCRTS", None)
    if extra_dirs:
        dirs = [str(d) for d in dict.fromkeys(extra_dirs)]
        env["PATH"] = os.pathsep.join([*dirs, env.get("PATH", "")])
    return env


def infer_profile(weavon_path: pathlib.Path) -> str:
    parts = weavon_path.parts
    for candidate in ("dist", "dist-lib", "release", "debug"):
        if candidate in parts:
            return candidate
    return "unknown"


def _measure_linux_rss_bytes(argv: list[str], env: dict[str, str], timeout: float) -> int | None:
    """Measure child peak RSS in bytes via `/usr/bin/time` on Linux.

    Linux `fork`/`posix_spawn` from a ~30 MiB Python interpreter inherits the
    parent's `hiwater_rss` into `wait4` `ru_maxrss`, clamping smaller workloads
    to ~30 MiB. Spawning via `/usr/bin/time` (a ~1.5 MiB C binary) removes that
    floor while leaving timed wall/CPU runs free of wrapper overhead.
    """
    time_bin = pathlib.Path("/usr/bin/time")
    if platform.system() != "Linux" or not time_bin.is_file():
        return None
    time_env = dict(env)
    time_env["LC_ALL"] = "C"
    time_cmd = [str(time_bin), "-f", "WEAVON_MAXRSS_KB=%M", *argv]
    code, stderr = pdf_engines._run_in_process_group(time_cmd, time_env, int(math.ceil(timeout)))
    text = stderr.decode("utf-8", errors="replace")
    if code != 0:
        raise RuntimeError(f"/usr/bin/time failed (exit {code}): {' '.join(argv)}\n{text[:1000]}")
    mib = pdf_engines.parse_rss_mib(text, system="Linux")
    if mib is None:
        return None
    return int(round(mib * 1024.0 * 1024.0))


def _use_linux_time_rss() -> bool:
    return platform.system() == "Linux" and pathlib.Path("/usr/bin/time").is_file()


def _run_once_windows(
    argv: list[str],
    *,
    env: dict[str, str],
    stdout_path: str | pathlib.Path = os.devnull,
    stderr_path: str | pathlib.Path = os.devnull,
    timeout: float = 120.0,
) -> tuple[int, bench_run.Sample]:
    """Run one child process on Windows and read CPU time and peak working set via Win32."""
    class _FILETIME(ctypes.Structure):
        _fields_ = [("dwLowDateTime", ctypes.c_ulong), ("dwHighDateTime", ctypes.c_ulong)]

    class _PROCESS_MEMORY_COUNTERS(ctypes.Structure):
        _fields_ = [
            ("cb", ctypes.c_ulong),
            ("PageFaultCount", ctypes.c_ulong),
            ("PeakWorkingSetSize", ctypes.c_size_t),
            ("WorkingSetSize", ctypes.c_size_t),
            ("QuotaPeakPagedPoolUsage", ctypes.c_size_t),
            ("QuotaPagedPoolUsage", ctypes.c_size_t),
            ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t),
            ("QuotaNonPagedPoolUsage", ctypes.c_size_t),
            ("PagefileUsage", ctypes.c_size_t),
            ("PeakPagefileUsage", ctypes.c_size_t),
        ]

    with open(os.devnull, "rb") as fin, open(stdout_path, "wb") as fout, open(stderr_path, "wb") as ferr:
        start = time.perf_counter()
        proc = subprocess.Popen(argv, stdin=fin, stdout=fout, stderr=ferr, env=env)
        try:
            code = proc.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            subprocess.run(
                ["taskkill", "/F", "/T", "/PID", str(proc.pid)],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                check=False,
            )
            proc.kill()
            proc.wait()
            raise
        wall = time.perf_counter() - start

        user_s = 0.0
        sys_s = 0.0
        maxrss = 0
        handle = int(proc._handle)  # type: ignore[attr-defined]
        kernel32 = ctypes.windll.kernel32  # type: ignore[attr-defined]
        creation, exit_t, kernel_t, user_t = _FILETIME(), _FILETIME(), _FILETIME(), _FILETIME()
        if kernel32.GetProcessTimes(
            handle,
            ctypes.byref(creation),
            ctypes.byref(exit_t),
            ctypes.byref(kernel_t),
            ctypes.byref(user_t),
        ):
            user_s = ((user_t.dwHighDateTime << 32) | user_t.dwLowDateTime) / 1e7
            sys_s = ((kernel_t.dwHighDateTime << 32) | kernel_t.dwLowDateTime) / 1e7
        counters = _PROCESS_MEMORY_COUNTERS()
        counters.cb = ctypes.sizeof(counters)
        if kernel32.K32GetProcessMemoryInfo(handle, ctypes.byref(counters), counters.cb):
            maxrss = int(counters.PeakWorkingSetSize)

    return code, bench_run.Sample(
        cpu=user_s + sys_s,
        user=user_s,
        sys=sys_s,
        wall=wall,
        maxrss=maxrss,
    )


def _run_checked(
    argv: list[str],
    *,
    env: dict[str, str],
    stdout_path: str | pathlib.Path = os.devnull,
    stderr_path: str | pathlib.Path = os.devnull,
    timeout: float = 120.0,
) -> bench_run.Sample:
    if os.name == "nt":
        code, sample = _run_once_windows(
            argv, env=env, stdout_path=stdout_path, stderr_path=stderr_path, timeout=timeout
        )
    else:
        code, sample = bench_run.run_once(
            argv,
            os.devnull,
            stdout_path=str(stdout_path),
            stderr_path=str(stderr_path),
            timeout=timeout,
            env=env,
        )
    if code != 0:
        err_text = ""
        if str(stderr_path) != os.devnull and pathlib.Path(stderr_path).is_file():
            err_text = pathlib.Path(stderr_path).read_text(encoding="utf-8", errors="replace")[:1000]
        raise RuntimeError(f"command failed (exit {code}): {' '.join(argv)}\n{err_text}")
    return sample


def run_cold_start_suite(
    weavon: pathlib.Path,
    pandoc: pathlib.Path,
    weavon_info: dict,
    pandoc_info: dict,
    *,
    runs: int,
    warmup: int,
    timeout: float,
    env: dict[str, str],
) -> dict:
    """Measure interleaved `--version` cold start for Weavon vs Pandoc 3.14."""
    tools_spec = [
        ("weavon", [str(weavon), "--version"], ["weavon", "--version"], weavon_info["version"]),
        ("pandoc", [str(pandoc), "--version"], ["pandoc", "--version"], pandoc_info["version"]),
    ]
    probe_meta: dict[str, tuple[int, str]] = {}
    rss_b: dict[str, list[int]] = {k: [] for k, _, _, _ in tools_spec}
    use_linux_time = _use_linux_time_rss()
    rss_method = "gnu-time" if use_linux_time else ("win32-working-set" if os.name == "nt" else "wait4")
    with tempfile.TemporaryDirectory(prefix="weavon-cold-") as tmp_str:
        tmp = pathlib.Path(tmp_str)
        for key, argv, _, _ in tools_spec:
            out_file = tmp / f"{key}.out"
            err_file = tmp / f"{key}.err"
            _run_checked(argv, env=env, stdout_path=out_file, stderr_path=err_file, timeout=timeout)
            probe_meta[key] = (out_file.stat().st_size, bench_run.file_sha256(out_file))

        # Warm-up rounds
        for r in range(warmup):
            order = tools_spec if r % 2 == 0 else list(reversed(tools_spec))
            for _, argv, _, _ in order:
                _run_checked(argv, env=env, timeout=timeout)

        # Interleaved timed rounds
        wall_ms: dict[str, list[float]] = {k: [] for k, _, _, _ in tools_spec}
        cpu_ms: dict[str, list[float]] = {k: [] for k, _, _, _ in tools_spec}
        for r in range(runs):
            order = tools_spec if r % 2 == 0 else list(reversed(tools_spec))
            for key, argv, _, _ in order:
                sample = _run_checked(argv, env=env, timeout=timeout)
                wall_ms[key].append(sample.wall * 1000.0)
                cpu_ms[key].append(sample.cpu * 1000.0)
                if not use_linux_time:
                    rss_b[key].append(sample.maxrss)

        if use_linux_time:
            for r in range(min(runs, 3)):
                order = tools_spec if r % 2 == 0 else list(reversed(tools_spec))
                for key, argv, _, _ in order:
                    measured = _measure_linux_rss_bytes(argv, env, timeout)
                    if measured is not None:
                        rss_b[key].append(measured)

    tool_entries = {}
    for key, _, display_cmd, ver in tools_spec:
        out_bytes, out_sha = probe_meta[key]
        tool_entries[key] = build_tool_metrics(
            tool=key,
            version=ver,
            command=display_cmd,
            input_record=None,
            warmup=warmup,
            samples_ms=wall_ms[key],
            cpu_samples_ms=cpu_ms[key],
            peak_memory_samples_bytes=rss_b[key],
            output_bytes=out_bytes,
            output_sha256=out_sha,
            extra={"peak_memory_method": rss_method},
        )

    return {
        "id": "cold-start",
        "suite": "cold-start",
        "label": "Cold start (--version)",
        "interleaved": True,
        "input": None,
        "tools": tool_entries,
        "comparison": compute_pair_comparison(
            tool_entries["weavon"],
            tool_entries["pandoc"],
            candidate_key="weavon",
            baseline_key="pandoc",
            check_output_equal=False,
        ),
    }


def run_conversion_suite(
    weavon: pathlib.Path,
    pandoc: pathlib.Path,
    weavon_info: dict,
    pandoc_info: dict,
    *,
    runs: int,
    warmup: int,
    timeout: float,
    env: dict[str, str],
    expect_equal: bool,
    root: pathlib.Path = ROOT,
    progress=None,
) -> list[dict]:
    """Run all 11 conversion workloads interleaved (Weavon --compat=pandoc-3.14 vs Pandoc 3.14)."""
    workloads_out: list[dict] = []
    with tempfile.TemporaryDirectory(prefix="weavon-conv-") as tmp_str:
        tmp = pathlib.Path(tmp_str)
        for spec in CONVERSION_WORKLOADS:
            wl_id = spec["id"]
            if progress:
                progress(f"conversion: {wl_id}")
            inp_rel = spec["input"]
            inp_meta = input_metadata(inp_rel, root)
            inp_abs = str(root / inp_rel)

            weavon_argv = [str(weavon), "--compat=pandoc-3.14", *spec["args"], inp_abs]
            pandoc_argv = [str(pandoc), *spec["args"], inp_abs]
            weavon_display = ["weavon", "--compat=pandoc-3.14", *spec["args"], inp_rel]
            pandoc_display = ["pandoc", *spec["args"], inp_rel]

            tools_spec = [
                ("weavon", weavon_argv, weavon_display, weavon_info["version"]),
                ("pandoc", pandoc_argv, pandoc_display, pandoc_info["version"]),
            ]

            probe_meta: dict[str, tuple[int, str]] = {}
            for key, argv, _, _ in tools_spec:
                out_file = tmp / f"{wl_id}-{key}.out"
                err_file = tmp / f"{wl_id}-{key}.err"
                _run_checked(argv, env=env, stdout_path=out_file, stderr_path=err_file, timeout=timeout)
                probe_meta[key] = (out_file.stat().st_size, bench_run.file_sha256(out_file))

            if expect_equal and probe_meta["weavon"][1] != probe_meta["pandoc"][1]:
                raise RuntimeError(
                    f"Output mismatch on {wl_id}: "
                    f"weavon={probe_meta['weavon'][0]} B ({probe_meta['weavon'][1][:12]}) vs "
                    f"pandoc={probe_meta['pandoc'][0]} B ({probe_meta['pandoc'][1][:12]})"
                )

            # Warm-up rounds (primes OS page cache for input file and binaries)
            for r in range(warmup):
                order = tools_spec if r % 2 == 0 else list(reversed(tools_spec))
                for _, argv, _, _ in order:
                    _run_checked(argv, env=env, timeout=timeout)

            wall_ms: dict[str, list[float]] = {"weavon": [], "pandoc": []}
            cpu_ms: dict[str, list[float]] = {"weavon": [], "pandoc": []}
            rss_b: dict[str, list[int]] = {"weavon": [], "pandoc": []}
            use_linux_time = _use_linux_time_rss()
            rss_method = "gnu-time" if use_linux_time else ("win32-working-set" if os.name == "nt" else "wait4")
            for r in range(runs):
                order = tools_spec if r % 2 == 0 else list(reversed(tools_spec))
                for key, argv, _, _ in order:
                    sample = _run_checked(argv, env=env, timeout=timeout)
                    wall_ms[key].append(sample.wall * 1000.0)
                    cpu_ms[key].append(sample.cpu * 1000.0)
                    if not use_linux_time:
                        rss_b[key].append(sample.maxrss)

            if use_linux_time:
                for r in range(min(runs, 3)):
                    order = tools_spec if r % 2 == 0 else list(reversed(tools_spec))
                    for key, argv, _, _ in order:
                        measured = _measure_linux_rss_bytes(argv, env, timeout)
                        if measured is not None:
                            rss_b[key].append(measured)

            tool_entries = {}
            for key, _, display_cmd, ver in tools_spec:
                out_bytes, out_sha = probe_meta[key]
                tool_entries[key] = build_tool_metrics(
                    tool=key,
                    version=ver,
                    command=display_cmd,
                    input_record=dict(inp_meta),
                    warmup=warmup,
                    samples_ms=wall_ms[key],
                    cpu_samples_ms=cpu_ms[key],
                    peak_memory_samples_bytes=rss_b[key],
                    output_bytes=out_bytes,
                    output_sha256=out_sha,
                    extra={"peak_memory_method": rss_method},
                )

            workloads_out.append(
                {
                    "id": wl_id,
                    "suite": "conversion",
                    "label": spec["label"],
                    "interleaved": True,
                    "input": dict(inp_meta),
                    "tools": tool_entries,
                    "comparison": compute_pair_comparison(
                        tool_entries["weavon"],
                        tool_entries["pandoc"],
                        candidate_key="weavon",
                        baseline_key="pandoc",
                        check_output_equal=True,
                    ),
                }
            )
    return workloads_out


def run_pdf_suite(
    weavon: pathlib.Path,
    pandoc: pathlib.Path,
    typst: pathlib.Path | None,
    tectonic: pathlib.Path | None,
    *,
    runs: int,
    warmup: int,
    timeout: float,
    env: dict[str, str],
    allow_missing: bool = False,
    root: pathlib.Path = ROOT,
    progress=None,
) -> tuple[list[dict], dict[str, dict]]:
    """Run the 5-engine PDF comparison (Weavon embedded, Typst, Tectonic, Pandoc+Typst, Pandoc+Tectonic)."""
    if not allow_missing:
        missing = []
        if typst is None:
            missing.append("typst")
        if tectonic is None:
            missing.append("tectonic")
        if missing:
            raise RuntimeError(
                f"Missing required PDF engines: {', '.join(missing)}. "
                "Install them or pass --allow-missing-pdf-engines."
            )

    engines: list[dict] = []
    engine_records: dict[str, dict] = {}

    weavon_rec = binary_tool_record("weavon", weavon)
    pandoc_rec = binary_tool_record("pandoc", pandoc)

    engines.append(
        {
            "key": "weavon-embedded",
            "label": "Weavon embedded PDF",
            "input_kind": "markdown",
            "version": weavon_rec["version"],
            "cold_argv": [str(weavon), "--version"],
            "cold_display": ["weavon", "--version"],
            "cmd_fn": lambda src, out, _outdir: [str(weavon), str(src), "--pdf-engine=embedded", "-o", str(out)],
            "display_fn": lambda rel: ["weavon", rel, "--pdf-engine=embedded", "-o", "<out.pdf>"],
        }
    )
    engine_records["weavon-embedded"] = {
        **weavon_rec,
        "name": "weavon-embedded",
        "input_kind": "markdown",
        "external_engines": 0,
    }

    if typst is not None:
        typst_rec = binary_tool_record("typst", typst)
        engines.append(
            {
                "key": "typst",
                "label": "Typst native",
                "input_kind": "typst",
                "version": typst_rec["version"],
                "cold_argv": [str(typst), "--version"],
                "cold_display": ["typst", "--version"],
                "cmd_fn": lambda src, out, _outdir: [str(typst), "compile", str(src), str(out)],
                "display_fn": lambda rel: ["typst", "compile", rel, "<out.pdf>"],
            }
        )
        engine_records["typst"] = {**typst_rec, "input_kind": "typst", "external_engines": 0}

        engines.append(
            {
                "key": "pandoc-typst",
                "label": "Pandoc with Typst",
                "input_kind": "markdown",
                "version": f"{pandoc_rec['version']} + {typst_rec['version']}",
                "cold_argv": [str(pandoc), "--version"],
                "cold_display": ["pandoc", "--version"],
                "cmd_fn": lambda src, out, _outdir: [str(pandoc), str(src), f"--pdf-engine={typst}", "-o", str(out)],
                "display_fn": lambda rel: ["pandoc", rel, "--pdf-engine=typst", "-o", "<out.pdf>"],
            }
        )
        engine_records["pandoc-typst"] = {
            "name": "pandoc-typst",
            "version": f"{pandoc_rec['version']} + {typst_rec['version']}",
            "version_lines": [pandoc_rec["version"], typst_rec["version"]],
            "binary_bytes": pandoc_rec["binary_bytes"] + typst_rec["binary_bytes"],
            "sha256": pandoc_rec["sha256"],
            "engine_sha256": typst_rec["sha256"],
            "shared_libs": sorted(set(pandoc_rec["shared_libs"] + typst_rec["shared_libs"])),
            "input_kind": "markdown",
            "external_engines": 1,
        }

    if tectonic is not None:
        tec_rec = binary_tool_record("tectonic", tectonic)
        engines.append(
            {
                "key": "tectonic",
                "label": "Tectonic native",
                "input_kind": "latex",
                "version": tec_rec["version"],
                "cold_argv": [str(tectonic), "--version"],
                "cold_display": ["tectonic", "--version"],
                "cmd_fn": lambda src, _out, outdir: [str(tectonic), "-o", str(outdir), str(src)],
                "out_name_fn": lambda src: src.with_suffix(".pdf").name,
                "display_fn": lambda rel: ["tectonic", "-o", "<outdir>", rel],
            }
        )
        engine_records["tectonic"] = {**tec_rec, "input_kind": "latex", "external_engines": 1}

        engines.append(
            {
                "key": "pandoc-tectonic",
                "label": "Pandoc with Tectonic",
                "input_kind": "markdown",
                "version": f"{pandoc_rec['version']} + {tec_rec['version']}",
                "cold_argv": [str(pandoc), "--version"],
                "cold_display": ["pandoc", "--version"],
                "cmd_fn": lambda src, out, _outdir: [str(pandoc), str(src), f"--pdf-engine={tectonic}", "-o", str(out)],
                "display_fn": lambda rel: ["pandoc", rel, "--pdf-engine=tectonic", "-o", "<out.pdf>"],
            }
        )
        engine_records["pandoc-tectonic"] = {
            "name": "pandoc-tectonic",
            "version": f"{pandoc_rec['version']} + {tec_rec['version']}",
            "version_lines": [pandoc_rec["version"], tec_rec["version"]],
            "binary_bytes": pandoc_rec["binary_bytes"] + tec_rec["binary_bytes"],
            "sha256": pandoc_rec["sha256"],
            "engine_sha256": tec_rec["sha256"],
            "shared_libs": sorted(set(pandoc_rec["shared_libs"] + tec_rec["shared_libs"])),
            "input_kind": "markdown",
            "external_engines": 2,
        }

    warmup_timeout = max(timeout, 300.0)
    workloads_out: list[dict] = []

    with tempfile.TemporaryDirectory(prefix="weavon-pdf-") as tmp_str:
        tmp = pathlib.Path(tmp_str)
        for wl in PDF_WORKLOADS:
            wl_id = wl["id"]
            if progress:
                progress(f"pdf: {wl_id}")

            input_metas: dict[str, dict] = {}
            if wl["inputs"] is not None:
                for fmt, rel in wl["inputs"].items():
                    input_metas[fmt] = input_metadata(rel, root)

            def prepare_call(eng: dict) -> tuple[list[str], list[str], dict | None, pathlib.Path | None]:
                if wl["kind"] == "cold":
                    return eng["cold_argv"], eng["cold_display"], None, None
                kind = eng["input_kind"]
                rel = wl["inputs"][kind]
                src = root / rel
                outdir = tmp / wl_id / eng["key"]
                outdir.mkdir(parents=True, exist_ok=True)
                out_name = eng["out_name_fn"](src) if "out_name_fn" in eng else f"{wl_id}.pdf"
                out_path = outdir / out_name
                return eng["cmd_fn"](src, out_path, outdir), eng["display_fn"](rel), dict(input_metas[kind]), out_path

            pdf_meta: dict[str, dict] = {}

            def verify_pdf(eng_key: str, out_path: pathlib.Path | None) -> None:
                if out_path is None:
                    return
                if not out_path.is_file():
                    raise RuntimeError(f"{eng_key} did not produce {out_path}")
                raw = out_path.read_bytes()
                if not raw.startswith(b"%PDF-"):
                    raise RuntimeError(f"{eng_key} output is not a valid PDF: {out_path}")
                if eng_key not in pdf_meta:
                    pdf_meta[eng_key] = {
                        "output_bytes": len(raw),
                        "output_sha256": hashlib.sha256(raw).hexdigest(),
                        "pdf_bytes": len(raw),
                        "pdf_pages": pdf_engines.count_pdf_pages(raw),
                    }

            # Warm-up rounds (primes Tectonic TeX bundle cache and filesystem cache)
            for r in range(warmup):
                order = engines[r % len(engines) :] + engines[: r % len(engines)]
                for eng in order:
                    argv, _, _, out_path = prepare_call(eng)
                    if out_path and out_path.exists():
                        out_path.unlink()
                    err_file = tmp / f"{wl_id}-{eng['key']}-warm.err"
                    _run_checked(argv, env=env, stderr_path=err_file, timeout=warmup_timeout)
                    verify_pdf(eng["key"], out_path)

            wall_ms: dict[str, list[float]] = {eng["key"]: [] for eng in engines}
            cpu_ms: dict[str, list[float]] = {eng["key"]: [] for eng in engines}
            rss_b: dict[str, list[int]] = {eng["key"]: [] for eng in engines}
            use_linux_time = _use_linux_time_rss()
            rss_method = "gnu-time" if use_linux_time else ("win32-working-set" if os.name == "nt" else "wait4")

            for r in range(runs):
                order = engines[r % len(engines) :] + engines[: r % len(engines)]
                for eng in order:
                    argv, _, _, out_path = prepare_call(eng)
                    if out_path and out_path.exists():
                        out_path.unlink()
                    err_file = tmp / f"{wl_id}-{eng['key']}.err"
                    sample = _run_checked(argv, env=env, stderr_path=err_file, timeout=timeout)
                    verify_pdf(eng["key"], out_path)
                    wall_ms[eng["key"]].append(sample.wall * 1000.0)
                    cpu_ms[eng["key"]].append(sample.cpu * 1000.0)
                    if not use_linux_time:
                        rss_b[eng["key"]].append(sample.maxrss)

            if use_linux_time:
                for r in range(min(runs, 3)):
                    order = engines[r % len(engines) :] + engines[: r % len(engines)]
                    for eng in order:
                        argv, _, _, out_path = prepare_call(eng)
                        if out_path and out_path.exists():
                            out_path.unlink()
                        measured = _measure_linux_rss_bytes(argv, env, timeout)
                        verify_pdf(eng["key"], out_path)
                        if measured is not None:
                            rss_b[eng["key"]].append(measured)

            tool_entries: dict[str, dict] = {}
            for eng in engines:
                ekey = eng["key"]
                _, display_cmd, inp_rec, _ = prepare_call(eng)
                extra: dict = {"peak_memory_method": rss_method}
                out_bytes = None
                out_sha = None
                if ekey in pdf_meta:
                    out_bytes = pdf_meta[ekey]["output_bytes"]
                    out_sha = pdf_meta[ekey]["output_sha256"]
                    extra["pdf_bytes"] = pdf_meta[ekey]["pdf_bytes"]
                    extra["pdf_pages"] = pdf_meta[ekey]["pdf_pages"]
                tool_entries[ekey] = build_tool_metrics(
                    tool=ekey,
                    version=eng["version"],
                    command=display_cmd,
                    input_record=inp_rec,
                    warmup=warmup,
                    samples_ms=wall_ms[ekey],
                    cpu_samples_ms=cpu_ms[ekey],
                    peak_memory_samples_bytes=rss_b[ekey],
                    output_bytes=out_bytes,
                    output_sha256=out_sha,
                    extra=extra,
                )

            vs_map = {}
            for eng in engines:
                ekey = eng["key"]
                if ekey == "weavon-embedded":
                    continue
                vs_map[ekey] = compute_pair_comparison(
                    tool_entries["weavon-embedded"],
                    tool_entries[ekey],
                    candidate_key="weavon-embedded",
                    baseline_key=ekey,
                    check_output_equal=False,
                )

            workloads_out.append(
                {
                    "id": wl_id,
                    "suite": "pdf",
                    "label": wl["label"],
                    "interleaved": True,
                    "input": dict(input_metas["markdown"]) if "markdown" in input_metas else None,
                    "tools": tool_entries,
                    "comparison": {
                        "candidate_tool": "weavon-embedded",
                        "vs": vs_map,
                    },
                }
            )

    return workloads_out, engine_records


def _download_file(url: str, dest: pathlib.Path) -> None:
    headers = {"User-Agent": "weavon-bench-suite"}
    token = os.environ.get("GITHUB_TOKEN") or os.environ.get("GH_TOKEN")
    if token:
        headers["Authorization"] = f"Bearer {token}"
    req = urllib.request.Request(url, headers=headers)
    with urllib.request.urlopen(req, timeout=120) as resp, dest.open("wb") as out:
        shutil.copyfileobj(resp, out)


def _parse_sha256sums(text: str) -> dict[str, str]:
    sums: dict[str, str] = {}
    for line in text.splitlines():
        stripped = line.strip()
        if not stripped:
            continue
        parts = stripped.split()
        if len(parts) < 2:
            continue
        digest = parts[0].lower()
        name = parts[1].lstrip("*")
        sums[name] = digest
    return sums


def _inspect_archive_binary(archive_path: pathlib.Path, binary_name: str, archive_ext: str) -> tuple[int, str]:
    if archive_ext == ".tar.gz":
        with tarfile.open(archive_path, "r:gz") as tf:
            for member in tf.getmembers():
                if not member.isfile():
                    continue
                if pathlib.PurePosixPath(member.name).name == binary_name:
                    extracted = tf.extractfile(member)
                    if extracted is None:
                        continue
                    h = hashlib.sha256()
                    size = 0
                    while chunk := extracted.read(65536):
                        h.update(chunk)
                        size += len(chunk)
                    return size, h.hexdigest()
    elif archive_ext == ".zip":
        with zipfile.ZipFile(archive_path, "r") as zf:
            for info in zf.infolist():
                if info.is_dir():
                    continue
                if pathlib.PurePosixPath(info.filename).name == binary_name:
                    with zf.open(info, "r") as extracted:
                        h = hashlib.sha256()
                        size = 0
                        while chunk := extracted.read(65536):
                            h.update(chunk)
                            size += len(chunk)
                        return size, h.hexdigest()
    raise RuntimeError(f"Binary {binary_name!r} not found inside {archive_path.name}")


def collect_release_assets(
    *,
    tag: str,
    repo: str,
    local_dir: pathlib.Path | None = None,
    progress=None,
) -> dict:
    """Inspect all 7 release target archives, verifying SHA-256 against SHA256SUMS.txt."""
    base_url = f"https://github.com/{repo}/releases/download/{tag}"

    with tempfile.TemporaryDirectory(prefix="weavon-release-assets-") as tmp_str:
        tmp = pathlib.Path(tmp_str)
        if local_dir is not None:
            sums_path = local_dir / "SHA256SUMS.txt"
            if not sums_path.is_file():
                raise FileNotFoundError(f"Missing {sums_path}")
            source = "local-dir"
        else:
            sums_path = tmp / "SHA256SUMS.txt"
            if progress:
                progress(f"release-assets: fetching {tag}/SHA256SUMS.txt")
            _download_file(f"{base_url}/SHA256SUMS.txt", sums_path)
            source = "github-release"

        checksums_sha256 = bench_run.file_sha256(sums_path)
        expected_sums = _parse_sha256sums(sums_path.read_text(encoding="utf-8"))

        targets_out: list[dict] = []
        for spec in RELEASE_TARGETS:
            archive_name = f"weavon-{tag}-{spec['target']}{spec['archive_ext']}"
            if archive_name not in expected_sums:
                raise RuntimeError(f"{archive_name} missing from {tag}/SHA256SUMS.txt")
            expected_sha = expected_sums[archive_name]

            if local_dir is not None:
                archive_path = local_dir / archive_name
                if not archive_path.is_file():
                    raise FileNotFoundError(f"Missing release asset: {archive_path}")
            else:
                archive_path = tmp / archive_name
                if progress:
                    progress(f"release-assets: downloading {archive_name}")
                _download_file(f"{base_url}/{archive_name}", archive_path)

            actual_sha = bench_run.file_sha256(archive_path)
            if actual_sha != expected_sha:
                raise RuntimeError(
                    f"SHA-256 mismatch for {archive_name}: expected {expected_sha}, got {actual_sha}"
                )

            archive_bytes = archive_path.stat().st_size
            binary_bytes, binary_sha256 = _inspect_archive_binary(
                archive_path, spec["binary_name"], spec["archive_ext"]
            )
            targets_out.append(
                {
                    "platform": spec["platform"],
                    "target": spec["target"],
                    "archive_name": archive_name,
                    "archive_ext": spec["archive_ext"],
                    "archive_bytes": archive_bytes,
                    "archive_sha256": actual_sha,
                    "binary_name": spec["binary_name"],
                    "binary_bytes": binary_bytes,
                    "binary_sha256": binary_sha256,
                }
            )

    return {
        "tag": tag,
        "repo": repo,
        "source": source,
        "checksums_sha256": checksums_sha256,
        "targets": targets_out,
    }


def _gzip9_size(raw: bytes) -> int:
    return len(gzip.compress(raw, compresslevel=9, mtime=0))


def run_wasm_suite(
    *,
    node: pathlib.Path,
    core_dist: pathlib.Path,
    pdf_dist_wasm: pathlib.Path | None,
    core_dist_wasm: pathlib.Path | None,
    runs: int,
    warmup: int,
    timeout: float,
    root: pathlib.Path = ROOT,
    progress=None,
) -> tuple[list[dict], list[dict], dict]:
    """Measure WASM bundle raw/gzip sizes and interleaved Node.js instantiate + conversion speeds."""
    bundle_defs = [
        ("core-dist", "Core (Markdown and HTML, dist)", "dist", ["core-bundle"], core_dist),
        ("pdf-dist-wasm", "Core plus PDF (dist-wasm, --features pdf)", "dist-wasm", ["core-bundle", "pdf"], pdf_dist_wasm),
        ("core-dist-wasm", "Core (Markdown and HTML, dist-wasm)", "dist-wasm", ["core-bundle"], core_dist_wasm),
    ]
    wasm_bundles: list[dict] = []
    speed_bundles: list[dict] = []

    for bid, label, profile, features, path in bundle_defs:
        if path is None:
            continue
        if not path.is_file():
            raise FileNotFoundError(f"Missing WASM bundle {bid}: {path}")
        raw = path.read_bytes()
        wasm_bundles.append(
            {
                "id": bid,
                "label": label,
                "profile": profile,
                "features": features,
                "raw_bytes": len(raw),
                "gzip_bytes": _gzip9_size(raw),
                "sha256": hashlib.sha256(raw).hexdigest(),
            }
        )
        if bid in ("core-dist", "core-dist-wasm"):
            speed_bundles.append({"key": f"weavon-wasm-{profile}", "id": bid, "profile": profile, "path": str(path)})

    if not speed_bundles:
        raise RuntimeError("At least --wasm-core-dist is required for the WASM speed benchmark")

    inp_meta = input_metadata(WASM_INPUT_REL, root)
    loader_path = root / "crates" / "weavon-wasm" / "js" / "weavon.mjs"
    if not loader_path.is_file():
        raise FileNotFoundError(f"Missing WASM loader: {loader_path}")

    if progress:
        progress(f"wasm: running Node.js benchmarks ({runs} runs, {warmup} warmup)")

    config = {
        "loaderPath": str(loader_path),
        "inputPath": str(root / WASM_INPUT_REL),
        "runs": runs,
        "warmup": warmup,
        "bundles": speed_bundles,
    }
    proc = subprocess.run(
        [str(node), "--input-type=module", "-e", WASM_NODE_SCRIPT, json.dumps(config)],
        capture_output=True,
        text=True,
        timeout=timeout,
        check=False,
    )
    if proc.returncode != 0:
        raise RuntimeError(f"WASM Node benchmark failed (exit {proc.returncode}):\n{proc.stderr}")

    data = json.loads(proc.stdout)
    node_ver = data["node_version"]
    wasm_ver = data["wasm_version"]
    node_rec = binary_tool_record("node", node)

    interleaved = len(speed_bundles) > 1
    workloads_out: list[dict] = []

    # 1. wasm-instantiate
    inst_tools: dict[str, dict] = {}
    for b in speed_bundles:
        tkey = b["key"]
        inst_tools[tkey] = build_tool_metrics(
            tool=tkey,
            version=f"weavon-wasm {wasm_ver} (node {node_ver})",
            command=["node", "crates/weavon-wasm/js/weavon.mjs", "createWeavon", b["id"]],
            input_record=None,
            warmup=warmup,
            samples_ms=data["instantiate"]["samples"][tkey],
            peak_memory_samples_bytes=data["instantiate"]["rss"][tkey],
            extra={"peak_memory_method": "node-rss"},
        )
    inst_wl: dict = {
        "id": "wasm-instantiate",
        "suite": "wasm",
        "label": "WASM compile and instantiate",
        "interleaved": interleaved,
        "input": None,
        "tools": inst_tools,
    }
    if "weavon-wasm-dist" in inst_tools and "weavon-wasm-dist-wasm" in inst_tools:
        inst_wl["comparison"] = compute_pair_comparison(
            inst_tools["weavon-wasm-dist"],
            inst_tools["weavon-wasm-dist-wasm"],
            candidate_key="weavon-wasm-dist",
            baseline_key="weavon-wasm-dist-wasm",
            check_output_equal=False,
        )
    workloads_out.append(inst_wl)

    # 2. wasm-md-html and wasm-cm-html
    for wl_id, label, field_name, from_fmt in (
        ("wasm-md-html", "WASM Markdown to HTML (122 KB)", "md_html", "markdown"),
        ("wasm-cm-html", "WASM CommonMark to HTML (122 KB)", "cm_html", "commonmark"),
    ):
        block = data[field_name]
        tools_map: dict[str, dict] = {}
        for b in speed_bundles:
            tkey = b["key"]
            out_info = block["outputs"][tkey]
            tools_map[tkey] = build_tool_metrics(
                tool=tkey,
                version=f"weavon-wasm {wasm_ver} (node {node_ver})",
                command=[
                    "node",
                    "crates/weavon-wasm/js/weavon.mjs",
                    "convert",
                    b["id"],
                    f"--from={from_fmt}",
                    "--to=html",
                    WASM_INPUT_REL,
                ],
                input_record=dict(inp_meta),
                warmup=warmup,
                samples_ms=block["samples"][tkey],
                peak_memory_samples_bytes=block["rss"][tkey],
                output_bytes=out_info["output_bytes"],
                output_sha256=out_info["output_sha256"],
                extra={"peak_memory_method": "node-rss"},
            )
        wl_entry: dict = {
            "id": wl_id,
            "suite": "wasm",
            "label": label,
            "interleaved": interleaved,
            "input": dict(inp_meta),
            "tools": tools_map,
        }
        if "weavon-wasm-dist" in tools_map and "weavon-wasm-dist-wasm" in tools_map:
            wl_entry["comparison"] = compute_pair_comparison(
                tools_map["weavon-wasm-dist"],
                tools_map["weavon-wasm-dist-wasm"],
                candidate_key="weavon-wasm-dist",
                baseline_key="weavon-wasm-dist-wasm",
                check_output_equal=True,
            )
        workloads_out.append(wl_entry)

    return workloads_out, wasm_bundles, node_rec


def parse_suites(raw: str) -> tuple[str, ...]:
    if raw.strip().lower() == "all":
        return ALL_SUITES
    chosen = tuple(part.strip().lower() for part in raw.split(",") if part.strip())
    unknown = set(chosen) - set(ALL_SUITES)
    if unknown:
        raise ValueError(f"Unknown suites: {', '.join(sorted(unknown))}. Valid: {', '.join(ALL_SUITES)}")
    return chosen


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--out", required=True, type=pathlib.Path, help="output JSON result file")
    parser.add_argument("--weavon", help="path to weavon binary (default: auto-discover dist/release)")
    parser.add_argument("--pandoc", help="path to upstream Pandoc 3.14 binary")
    parser.add_argument("--typst", help="path to typst binary")
    parser.add_argument("--tectonic", help="path to tectonic binary")
    parser.add_argument("--node", help="path to node binary")
    parser.add_argument("--wasm-core-dist", type=pathlib.Path, help="path to dist core weavon_wasm.wasm")
    parser.add_argument("--wasm-pdf-dist-wasm", type=pathlib.Path, help="path to dist-wasm pdf weavon_wasm.wasm")
    parser.add_argument("--wasm-core-dist-wasm", type=pathlib.Path, help="path to dist-wasm core weavon_wasm.wasm")
    parser.add_argument("--release-tag", help="GitHub release tag for release asset sizes (default: v<Cargo.toml version>)")
    parser.add_argument("--release-assets-dir", type=pathlib.Path, help="local directory with release archives and SHA256SUMS.txt")
    parser.add_argument("--repo", default="weavon/weavon", help="GitHub repository for release assets")
    parser.add_argument("--suites", default="all", help="comma-separated suites or 'all'")
    parser.add_argument("--conversion-runs", type=int, default=15, help="timed interleaved runs for cold-start and conversion")
    parser.add_argument("--conversion-warmup", type=int, default=2, help="warm-up runs for cold-start and conversion")
    parser.add_argument("--pdf-runs", type=int, default=11, help="timed interleaved runs for PDF engines")
    parser.add_argument("--pdf-warmup", type=int, default=2, help="warm-up runs for PDF engines")
    parser.add_argument("--wasm-runs", type=int, default=20, help="timed interleaved runs for WASM speed")
    parser.add_argument("--wasm-warmup", type=int, default=3, help="warm-up runs for WASM speed")
    parser.add_argument("--timeout", type=float, default=120.0, help="per-run timeout in seconds")
    parser.add_argument("--profile", help="Weavon build profile label (default: inferred from binary path)")
    parser.add_argument("--allow-diff", action="store_true", help="do not abort if a conversion output differs from Pandoc")
    parser.add_argument("--allow-missing-pdf-engines", action="store_true", help="allow running PDF suite with fewer than 5 engines")
    args = parser.parse_args(argv)

    try:
        selected_suites = parse_suites(args.suites)
    except ValueError as err:
        parser.error(str(err))

    for flag, val in (
        ("--conversion-runs", args.conversion_runs),
        ("--pdf-runs", args.pdf_runs),
        ("--wasm-runs", args.wasm_runs),
    ):
        if val < 1:
            parser.error(f"{flag} must be >= 1")

    def progress(msg: str) -> None:
        print(f"[suite] {msg}", file=sys.stderr, flush=True)

    weavon_path = pdf_engines.find_executable(
        args.weavon,
        [
            repo_paths.cargo_binary("weavon", "dist", root=ROOT),
            repo_paths.cargo_binary("weavon", "release", root=ROOT),
            "weavon",
        ],
        "weavon",
    )
    if weavon_path is None:
        parser.error("weavon binary not found; build target/dist/weavon or pass --weavon PATH")

    weavon_info = binary_tool_record("weavon", weavon_path)
    repo_git = git_info(ROOT)
    platform_id, _, _ = normalized_platform_id()
    machine = collect_machine_info()

    need_pandoc = bool(set(selected_suites) & {"cold-start", "conversion", "pdf"})
    pandoc_path = None
    pandoc_info = None
    if need_pandoc:
        pandoc_path, pandoc_reason = pdf_engines.find_upstream_pandoc(args.pandoc)
        if pandoc_path is None:
            parser.error(f"upstream Pandoc binary not found ({pandoc_reason}); pass --pandoc PATH or set WEAVON_ORACLE_PANDOC")
        pandoc_info = binary_tool_record("pandoc", pandoc_path)

    typst_path = pdf_engines.find_executable(args.typst, ["typst"], "typst") if "pdf" in selected_suites else None
    tectonic_path = pdf_engines.find_executable(args.tectonic, ["tectonic"], "tectonic") if "pdf" in selected_suites else None

    extra_dirs = [p.parent for p in (weavon_path, pandoc_path, typst_path, tectonic_path) if p is not None]
    env = clean_env(extra_dirs)

    tools_map: dict[str, dict] = {"weavon": weavon_info}
    if pandoc_info is not None:
        tools_map["pandoc"] = pandoc_info

    workloads: list[dict] = []

    if "cold-start" in selected_suites:
        progress("cold-start")
        assert pandoc_path is not None and pandoc_info is not None
        workloads.append(
            run_cold_start_suite(
                weavon_path,
                pandoc_path,
                weavon_info,
                pandoc_info,
                runs=args.conversion_runs,
                warmup=args.conversion_warmup,
                timeout=args.timeout,
                env=env,
            )
        )

    if "conversion" in selected_suites:
        assert pandoc_path is not None and pandoc_info is not None
        workloads.extend(
            run_conversion_suite(
                weavon_path,
                pandoc_path,
                weavon_info,
                pandoc_info,
                runs=args.conversion_runs,
                warmup=args.conversion_warmup,
                timeout=args.timeout,
                env=env,
                expect_equal=not args.allow_diff,
                root=ROOT,
                progress=progress,
            )
        )

    if "pdf" in selected_suites:
        assert pandoc_path is not None
        pdf_workloads, pdf_engine_recs = run_pdf_suite(
            weavon_path,
            pandoc_path,
            typst_path,
            tectonic_path,
            runs=args.pdf_runs,
            warmup=args.pdf_warmup,
            timeout=args.timeout,
            env=env,
            allow_missing=args.allow_missing_pdf_engines,
            root=ROOT,
            progress=progress,
        )
        workloads.extend(pdf_workloads)
        for k, rec in pdf_engine_recs.items():
            if k not in tools_map:
                tools_map[k] = rec

    release_assets = None
    if "release-assets" in selected_suites:
        tag = args.release_tag or f"v{workspace_version(ROOT)}"
        release_assets = collect_release_assets(
            tag=tag,
            repo=args.repo,
            local_dir=args.release_assets_dir,
            progress=progress,
        )

    wasm_bundles: list[dict] = []
    if "wasm" in selected_suites:
        node_path = pdf_engines.find_executable(args.node, ["node"], "node")
        if node_path is None:
            parser.error("node binary not found; install Node.js or pass --node PATH")
        core_dist = args.wasm_core_dist or (ROOT / "target" / "wasm32-unknown-unknown" / "dist" / "weavon_wasm.wasm")
        wasm_wls, wasm_bundles, node_rec = run_wasm_suite(
            node=node_path,
            core_dist=core_dist,
            pdf_dist_wasm=args.wasm_pdf_dist_wasm,
            core_dist_wasm=args.wasm_core_dist_wasm,
            runs=args.wasm_runs,
            warmup=args.wasm_warmup,
            timeout=args.timeout,
            root=ROOT,
            progress=progress,
        )
        workloads.extend(wasm_wls)
        tools_map["node"] = node_rec

    machine["load_avg_end"] = [round(x, 3) for x in os.getloadavg()] if hasattr(os, "getloadavg") else []

    record: dict = {
        "schema_version": SCHEMA_VERSION,
        "kind": RESULT_KIND,
        "measured_utc": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "platform_id": platform_id,
        "weavon": {
            "version": weavon_info["version"],
            "commit": repo_git["commit"],
            "short_commit": repo_git["short_commit"],
            "dirty": repo_git["dirty"],
            "profile": args.profile or infer_profile(weavon_path),
            "binary_bytes": weavon_info["binary_bytes"],
            "binary_sha256": weavon_info["sha256"],
            "shared_libs": weavon_info["shared_libs"],
        },
        "machine": machine,
        "tools": tools_map,
        "settings": {
            "suites": list(selected_suites),
            "conversion_runs": args.conversion_runs,
            "conversion_warmup": args.conversion_warmup,
            "pdf_runs": args.pdf_runs,
            "pdf_warmup": args.pdf_warmup,
            "wasm_runs": args.wasm_runs,
            "wasm_warmup": args.wasm_warmup,
            "interleaved": True,
            "timeout_seconds": args.timeout,
            "expect_equal": not args.allow_diff,
            "command": f"python3 tools/bench/suite.py --suites {','.join(selected_suites)}",
        },
        "workloads": workloads,
        "release_assets": release_assets,
        "wasm_bundles": wasm_bundles,
    }

    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8")
    progress(f"wrote {args.out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
