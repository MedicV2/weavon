#!/usr/bin/env python3
"""Two-pass single-source fact checker and bound-span rewriter for Weavon.

Pass 1 (Bound facts):
    Every fact stated in a hand-written tracked file is wrapped in a marked span:
        <!-- fact:KEY -->VALUE<!-- /fact -->
    (or `/* fact:KEY */VALUE/* /fact */` for block-comment languages).
    `--rewrite` (or `build_site.py --update-facts`) rewrites every span from its
    authoritative source in `site_data.load_repo_facts()`. Check mode runs the
    same renderer and fails on any mismatch, unknown key, or malformed span.

Pass 2 (Unbound quantities + classified allowlist):
    Scans non-history lines of tracked text files (and comments in Rust files)
    using `QUANTITY_GRAMMAR` for digit or spelled numbers (one to nine hundred
    ninety-nine thousand) paired with unit symbols or unit words, tracked fact
    nouns, product/tool versions, `version` prefixes, dates next to release
    words, and bare numeric cells in triggered Markdown or HTML tables. Fails
    unless the exact line is bound or classified (`record`, `history`,
    `not-a-fact`, or `pending` with an open branch) in `spec/facts-allowlist.json`.
    Does not scan Rust non-comment code, skipped binary/fixture/CSS files, bare
    prose numbers with no cue, spelled numbers above nine hundred ninety-nine
    thousand or outside English, or multi-line phrases split across line breaks.

Structured checks & generated site:
    Validates structured manifests (`Cargo.toml`, `rust-toolchain.toml`,
    `CITATION.cff`, `Dockerfile`, `action.yml`, `install.sh`, `install.ps1`,
    `packaging/*`, `bindings/*`, `plugins/*`, `.github/workflows/docker.yml`)
    and checks generated `site/` outputs against `build_site.py`.

Usage:
    python3 -B tools/site/check_facts.py
    python3 -B tools/site/check_facts.py --rewrite
    python3 -B tools/site/check_facts.py --list
    python3 -B tools/site/check_facts.py --list --fact binary_size_mb
    python3 -B tools/site/check_facts.py --root /path/to/copy
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
import tomllib
from dataclasses import dataclass, replace
from pathlib import Path

HERE = Path(__file__).resolve().parent
if str(HERE) not in sys.path:
    sys.path.insert(0, str(HERE))

import published_release as PR  # noqa: E402
import site_data as D  # noqa: E402

ROOT = HERE.parents[1]
ALLOWLIST_REL = "spec/facts-allowlist.json"


@dataclass(frozen=True)
class FactToken:
    key: str
    group: str
    value: str
    source: str


@dataclass(frozen=True)
class Finding:
    fact: str
    path: str
    line: int
    status: str  # "ok" | "history" | "allowlist" | "stale"
    found: str
    expected: str
    note: str = ""
    kind: str = ""  # "bound_span" | "manifest" | "allowlist" | ""


ALLOWLIST_CLASSES: tuple[str, ...] = ("record", "history", "not-a-fact", "pending")


@dataclass(frozen=True)
class AllowlistEntry:
    path: str
    text: str
    reason: str
    entry_class: str = "not-a-fact"
    branch: str = ""


# =============================================================================
# 1. Authoritative bound-fact token table
# =============================================================================


def build_fact_tokens(repo: dict) -> dict[str, FactToken]:
    """Derives every bound-span token value deterministically from `repo`."""
    tokens: dict[str, FactToken] = {}

    def add(key: str, group: str, value: str, source: str) -> None:
        tokens[key] = FactToken(key=key, group=group, value=value, source=source)

    ver = repo["weavonVersion"]
    rel_date = repo["releaseDate"]
    pandoc_ver = repo["pandocVersion"]
    msrv = repo["msrv"]
    toolchain = repo["rustToolchain"]

    # Versions and release dates
    add("weavon_version", "weavon_version", ver, "Cargo.toml")
    add("weavon_version_v", "weavon_version", f"v{ver}", "Cargo.toml")
    add("weavon_release", "weavon_version", f"Weavon {ver}", "Cargo.toml")
    add("weavon_release_v", "weavon_version", f"Weavon v{ver}", "Cargo.toml")
    bench_source = repo["resultFiles"]["bench"]
    add("measured_version_v", "measured_version", f"v{repo['measuredVersion']}", bench_source)
    add("measured_release_v", "measured_version", f"Weavon v{repo['measuredVersion']}", bench_source)
    add("release_binary_version_v", "release_binary_version", f"v{repo['releaseBinaryVersion']}", bench_source)
    add("release_binary_release_v", "release_binary_version", f"Weavon v{repo['releaseBinaryVersion']}", bench_source)
    add("release_date", "release_date", rel_date, "CHANGELOG.md")
    for rver, rdate in sorted(repo.get("releaseDates", {}).items()):
        add(f"release_date.{rver}", "release_date", rdate, "CHANGELOG.md")
    add("pandoc_version", "pandoc_version", f"Pandoc {pandoc_ver}", "spec/inventory/oracle.json")
    add("pandoc_version_num", "pandoc_version", pandoc_ver, "spec/inventory/oracle.json")
    add("msrv", "msrv", msrv, "Cargo.toml")
    add("rust_toolchain", "rust_toolchain", toolchain, "rust-toolchain.toml")

    # Workspace and release targets
    add("crates", "crates", str(repo["crates"]), "Cargo.toml")
    add("crates_published", "crates", str(repo["cratesPublished"]), "Cargo.toml")
    add("crates_published_of", "crates", f"{repo['cratesPublished']} of {repo['crates']}", "Cargo.toml")
    add("crates_forbid_unsafe", "crates", str(repo["cratesForbidUnsafe"]), "Cargo.toml")
    add("crates_forbid_unsafe_of", "crates", f"{repo['cratesForbidUnsafe']} of {repo['crates']}", "Cargo.toml")
    add("crates_unsafe_boundary", "crates", str(len(repo["cratesUnsafeBoundary"])), "Cargo.toml")
    add("release_targets", "release_targets", str(repo["releaseTargetCount"]), ".github/workflows/release.yml")

    # Formats, extensions, options, highlight, Lua, i18n
    add("native_inputs", "format_counts", str(repo["inputFormats"]["nativeTotal"]), "crates/weavon/src/formats.rs")
    add("native_outputs", "format_counts", str(repo["outputFormats"]["nativeTotal"]), "crates/weavon/src/formats.rs")
    add("compat_inputs", "format_counts", str(repo["inputFormats"]["total"]), "spec/inventory/input-formats.json")
    add("compat_outputs", "format_counts", str(repo["outputFormats"]["total"]), "spec/inventory/output-formats.json")
    add("input_formats_passing", "format_counts", str(repo["inputFormats"]["passing"]), "spec/capabilities.json")
    add("input_formats_partial", "format_counts", str(repo["inputFormats"]["partial"]), "spec/capabilities.json")
    add("input_formats_of", "format_counts", f"{repo['inputFormats']['passing']} of {repo['inputFormats']['total']}", "spec/capabilities.json")
    add("output_formats_passing", "format_counts", str(repo["outputFormats"]["passing"]), "spec/capabilities.json")
    add("output_formats_partial", "format_counts", str(repo["outputFormats"]["partial"]), "spec/capabilities.json")
    add("output_formats_of", "format_counts", f"{repo['outputFormats']['passing']} of {repo['outputFormats']['total']}", "spec/capabilities.json")
    add("extensions", "format_counts", str(repo["extensions"]["total"]), "spec/inventory/extensions.json")
    add("extensions_of", "format_counts", f"{repo['extensions']['passing']} of {repo['extensions']['total']}", "spec/capabilities.json")
    add("options", "format_counts", str(repo["options"]["total"]), "spec/inventory/options.json")
    add("options_passing", "format_counts", str(repo["options"]["passing"]), "spec/capabilities.json")
    add("options_partial", "format_counts", str(repo["options"]["partial"]), "spec/capabilities.json")
    add("options_of", "format_counts", f"{repo['options']['passing']} of {repo['options']['total']}", "spec/capabilities.json")
    add("highlight_languages", "highlight_languages", str(repo["highlightLanguages"]), "spec/inventory/highlight-languages.json")
    add("highlight_kde_defs", "highlight_languages", str(repo["highlightKdeDefs"]), "crates/weavon-highlight/data/syntax-definitions.txt")
    add("highlight_rust_defs", "highlight_languages", str(repo["highlightRustDefs"]), "crates/weavon-highlight/clean_defs/")
    add("highlight_replay_cases", "highlight_languages", f"{repo['highlightReplayCases']:,}", "crates/weavon-highlight/data/replay.txt")
    lua_eq = repo["lua"]["equal"]
    lua_tot = repo["lua"]["total"]
    add("lua_equal", "lua_names", str(lua_eq), "crates/weavon-lua/MODULES.md")
    add("lua_total", "lua_names", str(lua_tot), "crates/weavon-lua/MODULES.md")
    add("lua_of", "lua_names", f"{lua_eq} of {lua_tot}", "crates/weavon-lua/MODULES.md")
    add("lua_pct", "lua_names", f"{round(100 * lua_eq / lua_tot)}%", "crates/weavon-lua/MODULES.md")
    add("translated_tags", "translated_tags", str(repo["translatedLanguageTags"]), "crates/weavon-data/data/terms.tsv")

    # Conformance, corpus, pandoc testsuite, server
    conf = repo["conformance"]
    conf_pct = f"{100 * conf['passing'] / conf['total']:.2f}%"
    conf_delib_pct = f"{100 * conf['deliberate'] / conf['total']:.2f}%"
    add("conformance_passing", "conformance_units", f"{conf['passing']:,}", "spec/capabilities.json")
    add("conformance_total", "conformance_units", f"{conf['total']:,}", "spec/capabilities.json")
    add("conformance_of", "conformance_units", f"{conf['passing']:,} of {conf['total']:,}", "spec/capabilities.json")
    add("conformance_pct", "conformance_units", conf_pct, "spec/capabilities.json")
    add("conformance_deliberate_pct", "conformance_units", conf_delib_pct, "spec/capabilities.json")
    add("conformance_deliberate", "conformance_units", str(conf["deliberate"]), "spec/capabilities.json")
    add("conformance_byte_identical", "conformance_units", f"{conf['byteIdentical']:,}", "spec/capabilities.json")
    add("conformance_skipped", "conformance_units", str(conf["skipped"]), "spec/capabilities.json")
    add("conformance_regressions", "conformance_units", str(conf["regressions"]), "spec/capabilities.json")

    corp = repo["corpus"]
    add("corpus_passing", "corpus", str(corp["passing"]), "spec/corpus.json")
    add("corpus_total", "corpus", str(corp["total"]), "spec/corpus.json")
    add("corpus_of", "corpus", f"{corp['passing']} of {corp['total']}", "spec/corpus.json")
    add("corpus_docs", "corpus", str(corp["documents"]), "spec/corpus.json")
    add("corpus_formats", "corpus", str(corp["formats"]), "spec/corpus.json")

    ts = repo["pandocTestSuite"]
    ts_pct = f"{100 * ts['passing'] / ts['total']:.2f}%"
    add("pandoc_testsuite_passing", "pandoc_testsuite", f"{ts['passing']:,}", "spec/pandoc-testsuite.json")
    add("pandoc_testsuite_total", "pandoc_testsuite", f"{ts['total']:,}", "spec/pandoc-testsuite.json")
    add("pandoc_testsuite_of", "pandoc_testsuite", f"{ts['passing']:,} of {ts['total']:,}", "spec/pandoc-testsuite.json")
    add("pandoc_testsuite_failing", "pandoc_testsuite", str(ts["failing"]), "spec/pandoc-testsuite.json")
    add("pandoc_testsuite_pct", "pandoc_testsuite", ts_pct, "spec/pandoc-testsuite.json")
    add("pandoc_testsuite_oracle", "pandoc_testsuite", ts["oracle"], "spec/pandoc-testsuite.json")
    add("pandoc_testsuite_excluded", "pandoc_testsuite", str(ts["excluded"]), "spec/pandoc-testsuite.json")
    add("pandoc_testsuite_units", "pandoc_testsuite", f"{ts['units']:,}", "spec/pandoc-testsuite.json")
    add("pandoc_testsuite_not_applicable", "pandoc_testsuite", f"{ts['notApplicable']:,}", "spec/pandoc-testsuite.json")
    add("pandoc_testsuite_regressions", "pandoc_testsuite", str(ts["regressions"]), "spec/pandoc-testsuite-baseline.json")

    srv = repo["server"]
    srv_pct = f"{100 * srv['matrixEqual'] / srv['matrixTotal']:.2f}%"
    add("server_matrix_equal", "server_matrix", f"{srv['matrixEqual']:,}", "spec/server-summary.json")
    add("server_matrix_total", "server_matrix", f"{srv['matrixTotal']:,}", "spec/server-summary.json")
    add("server_matrix_of", "server_matrix", f"{srv['matrixEqual']:,} of {srv['matrixTotal']:,}", "spec/server-summary.json")
    add("server_matrix_pct", "server_matrix", srv_pct, "spec/server-summary.json")
    add("server_deliberate", "server_matrix", str(srv["deliberate"]), "spec/server-summary.json")
    add("server_groups", "server_matrix", str(srv["parityGroups"]), "spec/server-summary.json")
    add("server_groups_of", "server_matrix", f"{srv['parityGroupsPass']} of {srv['parityGroups']}", "spec/server-summary.json")
    add("server_contracts_of", "server_matrix", f"{srv['contractCasesPass']} of {srv['contractCases']}", "spec/server-summary.json")
    add("server_checks_of", "server_matrix", f"{srv['checksPass']} of {srv['checks']}", "spec/server-summary.json")
    add("server_not_comparable", "server_matrix", f"{srv['notComparable']:,}", "spec/server-summary.json")
    add("server_timeout", "server_matrix", str(srv["conversionTimeout"]), "spec/server-summary.json")

    # Binary size & release assets
    h_bytes = int(repo["headlineBinaryBytes"])
    p_bytes = int(repo["binaryBytes"]["pandoc"])
    rel_src = repo["resultFiles"]["bench"]
    add("binary_size_mb", "binary_size", f"{h_bytes / 1e6:.2f} MB", rel_src)
    add("binary_size_mib", "binary_size", f"{h_bytes / (1024 * 1024):.2f} MiB", rel_src)
    add("binary_size_mib_num", "binary_size", f"{h_bytes / (1024 * 1024):.2f}", rel_src)
    add("binary_size_bytes", "binary_size", f"{h_bytes:,} bytes", rel_src)
    add("binary_size_b", "binary_size", f"{h_bytes:,} B", rel_src)
    add("binary_size_num", "binary_size", f"{h_bytes:,}", rel_src)
    add("binary_vs_pandoc_x", "binary_size", f"{p_bytes / h_bytes:.1f}x", rel_src)
    add("benchmarked_binary_bytes", "binary_size", f"{int(repo['benchmarkedBinaryBytes']):,} bytes", rel_src)
    add("pandoc_binary_mb", "binary_size", f"{p_bytes / 1e6:.2f} MB", rel_src)
    add("pandoc_binary_mib", "binary_size", f"{p_bytes / (1024 * 1024):.2f} MiB", rel_src)
    add("pandoc_binary_mib_num", "binary_size", f"{p_bytes / (1024 * 1024):.2f}", rel_src)
    add("pandoc_binary_bytes", "binary_size", f"{p_bytes:,} bytes", rel_src)
    add("pandoc_binary_num", "binary_size", f"{p_bytes:,}", rel_src)

    archive_mbs = [int(a["archiveBytes"]) / 1e6 for a in repo["releaseAssets"]]
    add("release_compressed_range", "binary_size", f"{min(archive_mbs):.2f} MB to {max(archive_mbs):.2f} MB", rel_src)
    for asset in repo["releaseAssets"]:
        t = str(asset["target"])
        bb = int(asset["binaryBytes"])
        ab = int(asset["archiveBytes"])
        add(f"release_asset.{t}.binary_mb", "binary_size", f"{bb / 1e6:.2f} MB", rel_src)
        add(f"release_asset.{t}.binary_mib", "binary_size", f"{bb / (1024 * 1024):.2f} MiB", rel_src)
        add(f"release_asset.{t}.binary_bytes", "binary_size", f"{bb:,} bytes", rel_src)
        add(f"release_asset.{t}.binary_b", "binary_size", f"{bb:,} B", rel_src)
        add(f"release_asset.{t}.binary_num", "binary_size", f"{bb:,}", rel_src)
        add(f"release_asset.{t}.archive_mb", "binary_size", f"{ab / 1e6:.2f} MB", rel_src)
        add(f"release_asset.{t}.archive_bytes", "binary_size", f"{ab:,} bytes", rel_src)
        add(f"release_asset.{t}.archive_b", "binary_size", f"{ab:,} B", rel_src)
        add(f"release_asset.{t}.archive_num", "binary_size", f"{ab:,}", rel_src)

    # Wall benchmarks, cold start, speedups, RSS (headline platform)
    wall_src = repo["resultFiles"]["bench"]
    head = repo["bench"][D.HEADLINE_PLATFORM]
    wall_rows = repo["wallRows"]
    wall_slugs = repo["wallSlugs"]
    speedups = head["speedups"]
    rss_ratios = head["rssRatios"]
    method = repo["wallMethod"]
    add("wall_count", "wall_workloads", str(len(wall_rows)), wall_src)
    add("wall_of", "wall_workloads", f"{head['outputsEqual']} of {len(wall_rows)}", wall_src)
    add("wall_input_text", "wall_workloads", f"{round(head['inputBytes']['md-html'] / 1e6)} MB", wall_src)
    add("wall_input_docx", "wall_workloads", f"{round(head['inputBytes']['docx-json'] / 1e3)} KB", wall_src)
    add("wall_runs", "bench_method", str(method["runs"]), wall_src)
    add("pdf_runs", "bench_method", str(method["pdfRuns"]), wall_src)
    add("wall_date", "bench_method", method["date"], wall_src)
    add("bench_commit", "bench_method", method["commit"], wall_src)
    add("bench_machine", "bench_method", method["machine"], wall_src)
    add("bench_where", "bench_method", method["where"], wall_src)
    hs = D.bench_summary(head)
    add("speed_min_x", "speed_vs_pandoc", f"{D.ratio_num(hs['speedMin'])}x", wall_src)
    add("speed_max_x", "speed_vs_pandoc", f"{D.ratio_num(hs['speedMax'])}x", wall_src)
    add("speed_range", "speed_vs_pandoc", hs["speedRangeText"], wall_src)
    add("speed_geomean_x", "speed_vs_pandoc", hs["speedGeomeanText"], wall_src)
    add("rss_min_x", "rss_vs_pandoc", f"{D.ratio_num(hs['rssMin'])}x", wall_src)
    add("rss_max_x", "rss_vs_pandoc", f"{D.ratio_num(hs['rssMax'])}x", wall_src)
    add("rss_range", "rss_vs_pandoc", hs["rssRangeText"], wall_src)
    for platform, b in repo["bench"].items():
        src = repo["resultFiles"][f"bench.{platform}"]
        bs = D.bench_summary(b)
        add(f"bench.{platform}.speed_geomean_x", "speed_vs_pandoc", bs["speedGeomeanText"], src)
        add(f"bench.{platform}.speed_range", "speed_vs_pandoc", bs["speedRangeText"], src)
        add(f"bench.{platform}.rss_range", "rss_vs_pandoc", bs["rssRangeText"], src)
        add(f"bench.{platform}.machine", "bench_method", b["method"]["machine"], src)

    cs = repo["coldStart"]
    add("cold_start_ms", "cold_start", f"{cs['weavonMs']:.2f} ms", wall_src)
    add("cold_start_rss_mib", "cold_start", f"{cs['weavonRssMiB']:.1f} MiB", wall_src)
    add("pandoc_cold_start_ms", "cold_start", f"{cs['pandocMs']:.2f} ms", wall_src)
    add("pandoc_cold_start_rss_mib", "cold_start", f"{cs['pandocRssMiB']:.1f} MiB", wall_src)
    add("cold_start_speedup_x", "cold_start", f"{cs['speedup']:.1f}x", wall_src)
    add("cold_start_rss_ratio_x", "cold_start", f"{cs['pandocRssMiB'] / cs['weavonRssMiB']:.1f}x", wall_src)

    for slug, (_, w_ms, p_ms, w_rss, p_rss), speedup, rss_ratio in zip(wall_slugs, wall_rows, speedups, rss_ratios):
        add(f"wall.{slug}.weavon_ms", "wall_workloads", f"{w_ms:.2f} ms", wall_src)
        add(f"wall.{slug}.weavon_ms_num", "wall_workloads", f"{w_ms:.2f}", wall_src)
        add(f"wall.{slug}.pandoc_ms", "wall_workloads", f"{p_ms:,.2f} ms", wall_src)
        add(f"wall.{slug}.pandoc_ms_num", "wall_workloads", f"{p_ms:,.2f}", wall_src)
        add(f"wall.{slug}.speedup_x", "wall_workloads", f"{speedup:.1f}x", wall_src)
        add(f"wall.{slug}.weavon_rss_mib", "wall_workloads", f"{w_rss:.1f} MiB", wall_src)
        add(f"wall.{slug}.weavon_rss_num", "wall_workloads", f"{w_rss:.1f}", wall_src)
        add(f"wall.{slug}.pandoc_rss_mib", "wall_workloads", f"{p_rss:.1f} MiB", wall_src)
        add(f"wall.{slug}.pandoc_rss_num", "wall_workloads", f"{p_rss:.1f}", wall_src)
        add(f"wall.{slug}.rss_ratio_x", "wall_workloads", f"{rss_ratio:.1f}x", wall_src)

    # WASM sizes and speed
    wasm_src = repo["resultFiles"]["bench"]
    bundle_keys = ("core_dist", "pdf_dist_wasm", "core_dist_wasm")
    for bkey, (_, raw_b, gz_b) in zip(bundle_keys, repo["wasmBundles"]):
        add(f"wasm.{bkey}.raw_mb", "wasm_sizes", f"{raw_b / 1e6:.2f} MB", wasm_src)
        add(f"wasm.{bkey}.gzip_mb", "wasm_sizes", f"{gz_b / 1e6:.2f} MB", wasm_src)
        add(f"wasm.{bkey}.raw_mib", "wasm_sizes", f"{raw_b / (1024 * 1024):.2f} MiB", wasm_src)
        add(f"wasm.{bkey}.gzip_mib", "wasm_sizes", f"{gz_b / (1024 * 1024):.2f} MiB", wasm_src)
        add(f"wasm.{bkey}.raw_bytes", "wasm_sizes", f"{raw_b:,} bytes", wasm_src)
        add(f"wasm.{bkey}.raw_b", "wasm_sizes", f"{raw_b:,} B", wasm_src)
        add(f"wasm.{bkey}.gzip_bytes", "wasm_sizes", f"{gz_b:,} bytes", wasm_src)
        add(f"wasm.{bkey}.gzip_b", "wasm_sizes", f"{gz_b:,} B", wasm_src)
        add(f"wasm.{bkey}.raw_num", "wasm_sizes", f"{raw_b:,}", wasm_src)
        add(f"wasm.{bkey}.gzip_num", "wasm_sizes", f"{gz_b:,}", wasm_src)

    ws = repo["wasmSpeed"]
    for src_k, tok_k in (
        ("mdMs", "wasm_speed.md_ms"),
        ("cmMs", "wasm_speed.cm_ms"),
        ("instMs", "wasm_speed.inst_ms"),
        ("distWasmMdMs", "wasm_speed.dist_wasm_md_ms"),
        ("distWasmCmMs", "wasm_speed.dist_wasm_cm_ms"),
        ("distWasmInstMs", "wasm_speed.dist_wasm_inst_ms"),
    ):
        fmt_val = f"{float(ws[src_k]):.1f} ms" if tok_k.endswith("inst_ms") else f"{float(ws[src_k]):.2f} ms"
        add(tok_k, "wasm_speed", fmt_val, wasm_src)

    # PDF engines (headline platform)
    for wl_key, _, engine, _, med, rss, _, _ in head["pdfRows"]:
        add(f"pdf.{wl_key}.{engine}.ms", "pdf_engines", f"{med:,.2f} ms", wall_src)
        add(f"pdf.{wl_key}.{engine}.mib", "pdf_engines", f"{rss:.1f} MiB", wall_src)

    return tokens


# =============================================================================
# 2. Scope, skipped categories, history blocks, and comment extraction
# =============================================================================

# Explicit path exclusions: only recorded data/fixtures/sources, generated site outputs
# (verified byte-for-byte by build_site.py), non-text binaries/CSS, and the checker/test
# files themselves. User-visible CLI help and server message texts (`cold_texts.txt`,
# `crates/weavon-data/data/cold/cli_*.txt`, `srv_cli_*.txt`, `srv_mcp_*.txt`) are NEVER excluded.
_USER_VISIBLE_DATA_PREFIXES = (
    "crates/weavon-data/data/cold/cli_",
    "crates/weavon-data/data/cold/srv_cli_",
    "crates/weavon-data/data/cold/srv_mcp_",
    "crates/weavon-data/data/cold/srv_lsp_",
    "crates/weavon-data/data/cold/srv_preview_",
)
_SKIP_PREFIX_RULES: tuple[tuple[str, str, str], ...] = (
    ("conformance/", "record", "recorded Pandoc conformance test inputs and expected outputs"),
    ("third_party/", "record", "vendored upstream Lua 5.4 and LPeg C source files"),
    ("spec/", "record", "authoritative source JSON inventories, baseline, capabilities, and allowlist"),
    ("benchmarks/", "record", "authoritative benchmark result JSON records and input fixtures"),
    ("crates/weavon-data/data/", "record", "upstream templates, fonts, CSL, and non-CLI parser lookup tables"),
    ("crates/weavon-highlight/data/", "record", "upstream syntax definitions and replay fixtures"),
    ("docs/csl/", "record", "recorded CSL locale and style test fixtures"),
)
_SKIP_EXACT_RULES: dict[str, tuple[str, str, str]] = {
    "Cargo.lock": ("Cargo.lock", "record", "Cargo dependency lockfile"),
    "tools/site/check_facts.py": ("tools/site/check_facts.py", "record", "fact checker grammar and regex definitions"),
    "tools/measure/test_facts.py": ("tools/measure/test_facts.py", "record", "unit tests containing synthetic planted stale inputs"),
    "tools/check_repo_hygiene.py": ("tools/check_repo_hygiene.py", "record", "repository hygiene checker patterns for stale versions"),
    "tools/test_check_repo_hygiene.py": ("tools/test_check_repo_hygiene.py", "record", "unit tests containing synthetic planted stale inputs"),
    "tools/repo-hygiene-baseline.json": ("tools/repo-hygiene-baseline.json", "record", "repository hygiene ratchet counts"),
    "tools/fonts/metric_widths.macos.json": ("tools/fonts/metric_widths.macos.json", "record", "measured font metrics result written by tools/fonts/metric_widths.py"),
    "tools/fonts/open_fonts.json": ("tools/fonts/open_fonts.json", "record", "pinned font manifest of tools/fonts/metric_widths.py"),
    "tools/fonts/metric_widths.word.json": ("tools/fonts/metric_widths.word.json", "record", "measured font metrics result written by tools/fonts/metric_widths.py"),
    "tools/fonts/metric_widths.candidates.json": ("tools/fonts/metric_widths.candidates.json", "record", "measured font metrics result written by tools/fonts/metric_widths.py"),
}
_FIXTURE_RE = re.compile(
    r"(?:/tests/(?:fixtures|replay|data)/|/data/|\.jsonl$|\.tsv$|"
    r"replay\.json$|oracle\.json$|changed\.json$|matrices\.json$|"
    r"vectors\.txt$|known-differences\.txt$|findings\.txt$)"
)
_BIN_EXTS = frozenset({
    ".png", ".ico", ".woff2", ".docx", ".odt", ".pptx", ".pdf", ".xlsx", ".epub",
    ".wasm", ".jpg", ".jpeg", ".gif", ".webp", ".ttf", ".otf", ".zip", ".gz", ".bin",
    ".css",
})

SKIPPED_CATEGORIES: tuple[tuple[str, str], ...] = (
    ("generated site/ and assets/", "verified byte-for-byte against build_site.py outputs"),
    *((pat, f"[{cls}] {reason}") for pat, cls, reason in _SKIP_PREFIX_RULES),
    ("test/replay fixture files", "[record] **/tests/(fixtures|replay|data)/**, *.jsonl, *.tsv, replay/oracle/vectors/findings fixtures"),
    ("binary and CSS assets", "[record] non-text binary assets and CSS stylesheets"),
    *((pat, f"[{cls}] {reason}") for pat, cls, reason in _SKIP_EXACT_RULES.values()),
)

# Explicit bound fact span markers (HTML/Markdown/Rustdoc/comment form + C block-comment form)
_BOUND_SPAN_RE = re.compile(
    r"(?P<open><!--\s*fact:(?P<key1>[A-Za-z0-9_.-]+)\s*-->|/\*\s*fact:(?P<key2>[A-Za-z0-9_.-]+)\s*\*/)"
    r"(?P<val>.*?)"
    r"(?P<close><!--\s*/fact\s*-->|/\*\s*/fact\s*\*/)",
    re.S,
)
_BOUND_OPEN_RE = re.compile(r"<!--\s*fact:[A-Za-z0-9_.-]+\s*-->|/\*\s*fact:[A-Za-z0-9_.-]+\s*\*/")
_BOUND_CLOSE_RE = re.compile(r"<!--\s*/fact\s*-->|/\*\s*/fact\s*\*/")

# Explicit history block markers
_HIST_TOKEN_RE = re.compile(
    r"<!--\s*facts:history-(?P<k1>start|end)\s*-->"
    r"|/\*\s*facts:history-(?P<k2>start|end)\s*\*/"
    r"|(?:^|[ \t])(?:#|//)\s*facts:history-(?P<k3>start|end)\b",
    re.M,
)


def _line_number_at(text: str, pos: int) -> int:
    return text.count("\n", 0, pos) + 1


def _history_ranges(rel: str, text: str) -> tuple[list[tuple[int, int]], list[Finding]]:
    """Returns character intervals `(start, end)` marked as history plus any malformed-marker findings."""
    ranges: list[tuple[int, int]] = []
    errors: list[Finding] = []
    depth = 0
    block_start = 0

    if "facts:history-" in text:
        for m in _HIST_TOKEN_RE.finditer(text):
            kind = m.group("k1") or m.group("k2") or m.group("k3")
            if kind == "start":
                if depth == 0:
                    block_start = m.start()
                depth += 1
            else:
                if depth == 0:
                    errors.append(
                        Finding(
                            fact="history_marker",
                            path=rel,
                            line=_line_number_at(text, m.start()),
                            status="stale",
                            found=m.group(0).strip(),
                            expected="matching facts:history-start marker",
                        )
                    )
                else:
                    depth -= 1
                    if depth == 0:
                        ranges.append((block_start, m.end()))
    if depth > 0:
        errors.append(
            Finding(
                fact="history_marker",
                path=rel,
                line=_line_number_at(text, block_start),
                status="stale",
                found="unclosed facts:history-start",
                expected="matching facts:history-end marker",
            )
        )

    # Bounded historical document sections in archival changelogs / ADRs / closed issue tables
    if rel == "CHANGELOG.md":
        headings = list(re.finditer(r"^## \[([^\]]+)\]", text, re.M))
        for idx, hm in enumerate(headings):
            ver = hm.group(1)
            if ver == "Unreleased":
                continue
            start = hm.start()
            end = headings[idx + 1].start() if idx + 1 < len(headings) else len(text)
            ranges.append((start, end))
            # A live fact span would rewrite the numbers of a release that is out.
            for marker in _BOUND_OPEN_RE.finditer(text, start, end):
                errors.append(
                    Finding(
                        fact="released_changelog_fact",
                        path=rel,
                        line=_line_number_at(text, marker.start()),
                        status="stale",
                        found=marker.group(0),
                        expected=f"the value of release [{ver}] without a fact marker",
                    )
                )
    elif rel == "docs/ISSUES.md":
        headings = list(re.finditer(r"^## .+$", text, re.M))
        for idx, hm in enumerate(headings):
            title = hm.group(0).strip()
            if title in ("## Changes in v0.2.0", "## Closed rows"):
                start = hm.start()
                end = headings[idx + 1].start() if idx + 1 < len(headings) else len(text)
                ranges.append((start, end))
    elif rel == "docs/ADR.md":
        headings = list(re.finditer(r"^## ADR (\d+):", text, re.M))
        for idx, hm in enumerate(headings):
            num = int(hm.group(1))
            if num <= 36:
                start = hm.start()
                end = headings[idx + 1].start() if idx + 1 < len(headings) else len(text)
                ranges.append((start, end))

    ranges.sort()
    return ranges, errors


def _mask_ranges(text: str, ranges: list[tuple[int, int]], sentinel: str = " ") -> str:
    """Replaces character intervals with newlines preserved so line numbers stay exact."""
    if not ranges:
        return text
    out: list[str] = []
    cursor = 0
    for start, end in ranges:
        if end <= cursor:
            continue
        s = max(start, cursor)
        if s > cursor:
            out.append(text[cursor:s])
        segment = text[s:end]
        nl = segment.count("\n")
        if nl == 0:
            out.append(sentinel)
        else:
            out.append(sentinel + ("\n" * nl) + sentinel)
        cursor = end
    if cursor < len(text):
        out.append(text[cursor:])
    return "".join(out)


_RUST_TOK_RE = re.compile(
    r'(?P<line>//[^\n]*)'
    r'|(?P<block>/\*[\s\S]*?\*/)'
    r'|r(?P<hashes>#*)"[\s\S]*?"(?P=hashes)'
    r'|"(?:\\.|[^"\\])*"'
    r"|'(?:\\.|[^'\\])'"
)


def _extract_rust_comments(text: str) -> list[tuple[int, str, str]]:
    """Extracts (1-based line_no, comment_text, full_raw_line) from a Rust source file at C regex speed."""
    if "//" not in text and "/*" not in text:
        return []
    raw_lines = text.splitlines()
    comment_parts: dict[int, list[str]] = {}
    line = 1
    last_pos = 0
    for m in _RUST_TOK_RE.finditer(text):
        c_line = m.group("line")
        c_block = m.group("block")
        if c_line is None and c_block is None:
            continue
        line += text.count("\n", last_pos, m.start())
        last_pos = m.start()
        if c_line is not None:
            comment_parts.setdefault(line, []).append(c_line)
        else:
            for offset, seg in enumerate(c_block.splitlines()):
                comment_parts.setdefault(line + offset, []).append(seg)
    return [
        (ln, " ".join(comment_parts[ln]), raw_lines[ln - 1] if 1 <= ln <= len(raw_lines) else "")
        for ln in sorted(comment_parts)
    ]


# =============================================================================
# 3. Pass 1: Bound fact spans (check & rewrite)
# =============================================================================


def process_bound_spans(
    rel: str,
    text: str,
    tokens: dict[str, FactToken],
    *,
    rewrite: bool = False,
) -> tuple[str, list[tuple[int, int]], list[Finding]]:
    """Checks (and optionally rewrites) all bound fact spans in `text`.

    Returns `(updated_text, span_char_ranges, findings)`.
    """
    if "fact:" not in text and "/fact" not in text:
        return text, [], []
    findings: list[Finding] = []
    span_ranges: list[tuple[int, int]] = []
    parts: list[str] = []
    cursor = 0

    for m in _BOUND_SPAN_RE.finditer(text):
        key = m.group("key1") or m.group("key2")
        open_tok = m.group("open")
        close_tok = m.group("close")
        val = m.group("val")
        ln = _line_number_at(text, m.start())

        # Check matching delimiter family (<!-- ... --> vs /* ... */)
        if open_tok.startswith("<!--") != close_tok.startswith("<!--"):
            findings.append(
                Finding(
                    fact="bound_span",
                    path=rel,
                    line=ln,
                    status="stale",
                    found=m.group(0),
                    expected="matching opening and closing fact markers",
                )
            )
            continue
        # Reject nested markers inside a span
        if _BOUND_OPEN_RE.search(val):
            findings.append(
                Finding(
                    fact="bound_span",
                    path=rel,
                    line=ln,
                    status="stale",
                    found=m.group(0),
                    expected="no nested fact markers inside a span",
                )
            )
            continue

        span_ranges.append((m.start(), m.end()))
        tok = tokens.get(key)
        if tok is None:
            findings.append(
                Finding(
                    fact=key,
                    path=rel,
                    line=ln,
                    status="stale",
                    found=val,
                    expected=f"known fact key (unknown key {key!r})",
                )
            )
            continue

        if val == tok.value:
            findings.append(
                Finding(
                    fact=tok.key,
                    path=rel,
                    line=ln,
                    status="ok",
                    found=val,
                    expected=tok.value,
                    note=tok.source,
                    kind="bound_span",
                )
            )
            if rewrite:
                parts.append(text[cursor : m.end()])
                cursor = m.end()
        else:
            if rewrite:
                parts.append(text[cursor : m.start()])
                parts.append(f"{open_tok}{tok.value}{close_tok}")
                cursor = m.end()
                findings.append(
                    Finding(
                        fact=tok.key,
                        path=rel,
                        line=ln,
                        status="ok",
                        found=tok.value,
                        expected=tok.value,
                        note=f"rewritten from {val!r}",
                        kind="bound_span",
                    )
                )
            else:
                findings.append(
                    Finding(
                        fact=tok.key,
                        path=rel,
                        line=ln,
                        status="stale",
                        found=val,
                        expected=tok.value,
                        note=f"run `python3 -B tools/site/build_site.py --update-facts` (source: {tok.source})",
                        kind="bound_span",
                    )
                )

    # Detect unmatched opening or closing markers outside valid spans
    masked = _mask_ranges(text, span_ranges, sentinel=" ")
    for m in _BOUND_OPEN_RE.finditer(masked):
        findings.append(
            Finding(
                fact="bound_span",
                path=rel,
                line=_line_number_at(text, m.start()),
                status="stale",
                found=m.group(0),
                expected="closed with <!-- /fact --> or /* /fact */",
            )
        )
    for m in _BOUND_CLOSE_RE.finditer(masked):
        findings.append(
            Finding(
                fact="bound_span",
                path=rel,
                line=_line_number_at(text, m.start()),
                status="stale",
                found=m.group(0),
                expected="preceded by <!-- fact:KEY --> or /* fact:KEY */",
            )
        )

    if rewrite and cursor > 0:
        parts.append(text[cursor:])
        new_text = "".join(parts)
    else:
        new_text = text
    return new_text, span_ranges, findings


# =============================================================================
# 4. Pass 2: Unbound quantity detection & single allowlist
# =============================================================================

# Single data-driven grammar for Pass 2 unbound quantity detection.
# Both the compiled matchers (`QTY_RE`, `_TABLE_CUE_RE`, `_BARE_NUM_CELL_RE`)
# and the generated test cases (`generate_grammar_test_cases`) are built from
# `QUANTITY_GRAMMAR` so coverage and tests stay in lockstep.
_ONES_W = r"(?:one|two|three|four|five|six|seven|eight|nine)"
_ONES_GE2_W = r"(?:two|three|four|five|six|seven|eight|nine)"
_TEENS_W = r"(?:ten|eleven|twelve|thirteen|fourteen|fifteen|sixteen|seventeen|eighteen|nineteen)"
_TENS_W = r"(?:twenty|thirty|forty|fifty|sixty|seventy|eighty|ninety)"
_WORD_NUM_99 = rf"(?:{_TENS_W}(?:[-\s]+{_ONES_W})?|{_TEENS_W}|{_ONES_W})"
_WORD_NUM_99_GE2 = rf"(?:{_TENS_W}(?:[-\s]+{_ONES_W})?|{_TEENS_W}|{_ONES_GE2_W})"
_WORD_NUM_999 = rf"(?:{_ONES_W}\s+hundred(?:(?:\s+and)?\s+{_WORD_NUM_99})?|{_WORD_NUM_99})"
_WORD_NUM_999_GE2 = rf"(?:{_ONES_W}\s+hundred(?:(?:\s+and)?\s+{_WORD_NUM_99})?|{_WORD_NUM_99_GE2})"
_WORD_NUM = rf"(?:{_WORD_NUM_999}\s+thousand(?:(?:,?\s+(?:and\s+)?)?{_WORD_NUM_999})?|{_WORD_NUM_999})"
_WORD_NUM_GE2 = rf"(?:{_WORD_NUM_999}\s+thousand(?:(?:,?\s+(?:and\s+)?)?{_WORD_NUM_999})?|{_WORD_NUM_999_GE2})"

QUANTITY_GRAMMAR: dict[str, object] = {
    "digit_number_forms": (
        ("grouped_comma", r"\d{1,3}(?:,\d{3})+(?:\.\d+)?", "66,119"),
        ("grouped_space", r"\d{1,3}(?: \d{3})+(?:\.\d+)?", "66 119"),
        ("grouped_underscore", r"\d{1,3}(?:_\d{3})+(?:\.\d+)?", "66_119"),
        ("grouped_dot", r"\d{1,3}(?:\.\d{3})+", "66.119"),
        ("decimal", r"\d+\.\d+", "9.31"),
        ("integer", r"\d+", "42"),
    ),
    "word_number_forms": (
        ("word_ones", _ONES_W, "seven"),
        ("word_teens", _TEENS_W, "fifteen"),
        ("word_tens", _TENS_W, "twenty"),
        ("word_compound_hyphen", rf"{_TENS_W}-{_ONES_W}", "fifty-two"),
        ("word_compound_space", rf"{_TENS_W}\s+{_ONES_W}", "fifty two"),
        ("word_hundreds", rf"{_ONES_W}\s+hundred(?:(?:\s+and)?\s+{_WORD_NUM_99})?", "one hundred ninety-four"),
        (
            "word_thousands",
            rf"{_WORD_NUM_999}\s+thousand(?:(?:,?\s+(?:and\s+)?)?{_WORD_NUM_999})?",
            "nine hundred ninety-nine thousand",
        ),
    ),
    # Case-sensitive short unit symbols (attached or spaced after a number)
    "unit_symbols_cs": ("bytes", "KiB", "MiB", "GiB", "KB", "MB", "GB", "ms", "B"),
    # Special symbol units with dedicated boundary rules
    "unit_symbols_special": ("%", "x", "s"),
    # Case-insensitive spelled-out unit words (`times` is handled separately with comparison words)
    "unit_words": (
        "millisecond", "milliseconds",
        "second", "seconds",
        "minute", "minutes",
        "byte", "bytes",
        "kilobyte", "kilobytes",
        "megabyte", "megabytes",
        "gigabyte", "gigabytes",
        "percent",
    ),
    # Comparison phrases required after `N times` or next to `Nx` (excludes plain repeat counts)
    "comparison_after": (
        "as fast as", "as fast", "as slow as", "as slow",
        "as small as", "as small", "as large as", "as large",
        "the speed", "the size", "the memory", "the rss",
        "faster", "slower", "smaller", "larger", "bigger", "higher", "lower", "quicker",
        "more", "less",
    ),
    "comparison_before": ("beats", "faster", "slower", "smaller", "larger", "speedup", "ratio"),
    # Case-insensitive fact nouns
    "fact_nouns": (
        "format", "formats",
        "reader", "readers",
        "writer", "writers",
        "unit", "units",
        "test", "tests",
        "crate", "crates",
        "language", "languages",
        "workload", "workloads",
        "target", "targets",
    ),
    # Case-insensitive product/tool names with optional hyphen/space and optional `v`
    "named_versions": (
        ("pandoc", r"\d+\.\d+(?:\.\d+)?", ("pandoc v3.13", "PANDOC 3.13", "Pandoc-3.13", "Pandoc 3.13")),
        ("weavon", r"\d+\.\d+\.\d+", ("weavon v0.3.0", "WEAVON 0.3.0", "Weavon-0.3.0", "Weavon 0.3.0")),
        ("rust", r"\d+\.\d+(?:\.\d+)?", ("rust v1.99.1", "RUST 1.88", "Rust-1.99.1", "Rust 1.88")),
        ("msrv", r"\d+\.\d+(?:\.\d+)?", ("msrv v1.88", "MSRV 1.88", "MSRV-1.88")),
    ),
    # Version prefix forms
    "version_word_examples": ("version 0.3.0", "version v3.13", "Version 1.99.1", "v0.2.9"),
    # Release words + optional connectors next to an ISO date (YYYY-MM-DD)
    "release_words": ("release", "released", "published", "shipped"),
    "release_connectors": ("on", "in", "at", "as", "date", "is", "was"),
    "release_date_examples": (
        "Released on 2026-12-05 as version 0.3.0.",
        "Release date: 2026-12-05.",
        "Published on 2026-12-05.",
        "Shipped 2026-12-05.",
        "2026-12-05 release of Weavon.",
    ),
    # Representative unbound planted sentence for every fact group in build_fact_tokens()
    "fact_group_examples": {
        "weavon_version": "Weavon v0.2.9 ships today.",
        "measured_version": "We measured Weavon v0.2.9.",
        "release_binary_version": "The binary came from Weavon v0.2.9.",
        "release_date": "Released on 2026-12-05 for all users.",
        "pandoc_version": "Weavon is a drop-in for pandoc v3.13.",
        "msrv": "Builds require MSRV 1.87 or newer.",
        "rust_toolchain": "CI pins Rust 1.98.0 for workspace checks.",
        "crates": "The workspace holds fifty-two crates.",
        "release_targets": "Release workflow packages seven targets.",
        "format_counts": "Supports fifty-five formats out of the box.",
        "highlight_languages": "Syntax highlighting ships one hundred ninety-three languages.",
        "lua_names": "Lua exposes 467 of 468 names.",
        "translated_tags": "Ships 101 language translations.",
        "conformance_units": "Weavon matches 99.5 percent of the conformance units.",
        "corpus": "Corpus passes 127 of 128 real documents.",
        "pandoc_testsuite": "Upstream testsuite passes 2,400 of 2,500 tests.",
        "server_matrix": "Server matches 300 of 303 units.",
        "binary_size": "The release binary is nine megabytes on disk.",
        "wall_workloads": "A DOCX file converts to JSON in 25 milliseconds.",
        "speed_vs_pandoc": "Weavon is twenty times faster than Pandoc.",
        "rss_vs_pandoc": "Peak RSS is 3.5 times lower than Pandoc.",
        "cold_start": "Cold start finishes in 3 milliseconds.",
        "wasm_sizes": "Core WASM bundle is 4.74 megabytes raw.",
        "wasm_speed": "Markdown in WASM finishes in 2 milliseconds.",
        "pdf_engines": "Embedded PDF writes the report in 52 milliseconds.",
        "bench_method": "The suite times 12 workloads on each runner.",
    },
    # Non-modifier English stop words excluded between a number and a fact noun
    "mod_stop_words": (
        "the", "this", "that", "these", "those", "and", "or", "for", "with", "from",
        "into", "are", "is", "was", "were", "in", "on", "of", "to", "by", "at", "as",
        "between", "per", "each", "all", "any", "every", "than", "then", "not", "no",
        "only", "also", "just", "even", "still", "more", "less", "most", "least",
        "has", "have", "had", "be", "been", "being", "can", "may", "will", "must",
        "should", "would", "could",
    ),
}


def _compile_quantity_grammar(
    grammar: dict[str, object],
) -> tuple[str, str, str, str, str, re.Pattern[str], re.Pattern[str], re.Pattern[str]]:
    """Compiles the regex patterns used by Pass 2 from `QUANTITY_GRAMMAR`."""
    digit_alts = "|".join(pat for _, pat, _ in grammar["digit_number_forms"])
    num_re = rf"(?:{digit_alts})"
    nb = r"(?<![A-Za-z0-9_.-])"
    units_cs = "(?:" + "|".join(re.escape(u) for u in grammar["unit_symbols_cs"]) + ")"
    unit_words = "(?i:" + "|".join(re.escape(u) for u in sorted(grammar["unit_words"], key=len, reverse=True)) + ")"
    unit_words_scaled = "(?i:" + "|".join(
        re.escape(u) for u in sorted(grammar["unit_words"], key=len, reverse=True) if u != "byte"
    ) + ")"
    unit_words_after = "(?i:" + "|".join(
        re.escape(u) for u in sorted(grammar["unit_words"], key=len, reverse=True) if u not in ("byte", "second")
    ) + ")"
    nouns = "(?i:" + "|".join(re.escape(n) for n in sorted(grammar["fact_nouns"], key=len, reverse=True)) + ")"
    plural_nouns = "(?i:" + "|".join(
        re.escape(n) for n in sorted(grammar["fact_nouns"], key=len, reverse=True) if n.endswith("s")
    ) + ")"
    stops = "|".join(grammar["mod_stop_words"])
    mod_word = rf"(?!(?i:{stops})\b)[A-Za-z][A-Za-z0-9_-]*"
    rel_words = "(?i:" + "|".join(grammar["release_words"]) + ")"
    rel_conn = "(?i:" + "|".join(grammar["release_connectors"]) + ")"
    comp_after = "(?i:" + "|".join(re.escape(c) for c in sorted(grammar["comparison_after"], key=len, reverse=True)) + ")"
    comp_before = "(?i:" + "|".join(re.escape(c) for c in grammar["comparison_before"]) + ")"

    parts: list[str] = []
    # Named product/tool versions (case-insensitive, space or hyphen, optional `v`)
    for name, ver_pat, _ in grammar["named_versions"]:
        parts.append(rf"(?<![A-Za-z0-9_.-])(?i:{re.escape(name)})[\s-]+v?{ver_pat}\b")
    # Standalone vX.Y.Z and `version v?X.Y(.Z)` (excluding hyphenated `--version` / `pandoc-api-version`)
    parts.append(rf"{nb}v\d+\.\d+\.\d+\b")
    parts.append(rf"(?<![A-Za-z0-9_-])(?i:version)\s+v?\d+\.\d+(?:\.\d+)?\b(?!,\s*January\s+2004)")
    # Ratios (`X of Y`, digits or spelled numbers >= 2)
    parts.append(rf"{nb}{num_re}\s+of\s+{num_re}\b")
    parts.append(rf"\b(?i:{_WORD_NUM_GE2})\s+of\s+(?i:{_WORD_NUM_GE2})\b")
    # Numbers + symbol units (`%`, `x` with comparison, short units, `s`)
    parts.append(rf"{nb}{num_re}\s*%")
    parts.append(rf"\b(?i:{_WORD_NUM})\s*%")
    parts.append(rf"{nb}(?!0+x\b){num_re}x\b(?![0-9A-Fa-f])(?:\s+to\s+{num_re}x\b)?\s+{comp_after}\b")
    parts.append(rf"\b{comp_before}\s+(?:\S+\s+){{0,2}}(?!0+x\b){num_re}x\b(?![0-9A-Fa-f])")
    parts.append(rf"(?:{nb}{num_re}|\b(?i:{_WORD_NUM}))\s+(?i:times)\s+{comp_after}\b")
    parts.append(rf"{nb}{num_re}\s*{units_cs}\b")
    parts.append(rf"\b(?i:{_WORD_NUM_GE2})\s+{units_cs}\b")
    parts.append(rf"{nb}\d+(?:\.\d+)?\s+s\b")
    # Numbers or spelled words before/after written-out unit words
    parts.append(rf"{nb}(?!0\s+byte\b){num_re}\s+{unit_words}\b")
    parts.append(rf"\b(?i:{_WORD_NUM})\s+{unit_words_scaled}\b")
    parts.append(rf"\b(?i:{_WORD_NUM_GE2})\s+(?i:byte)\b")
    parts.append(rf"\b{unit_words_after}\s+{num_re}\b")
    parts.append(rf"\b{unit_words_after}\s+(?i:{_WORD_NUM_GE2})\b")
    # Numbers or spelled words before/after fact nouns (and parenthesized forms)
    parts.append(rf"(?<!\bBCP\s){nb}{num_re}\s+(?:{mod_word}\s+){{0,2}}{nouns}(?!/)\b")
    parts.append(rf"\b(?i:{_WORD_NUM_GE2})\s+(?:{mod_word}\s+){{0,2}}{nouns}(?!/)\b")
    parts.append(rf"\b{plural_nouns}\s+(?:{mod_word}\s+){{0,1}}{num_re}\b")
    parts.append(rf"\b{plural_nouns}\s+(?i:{_WORD_NUM_GE2})\b")
    parts.append(rf"\b{nouns}\s*\(\s*(?:{num_re}|(?i:{_WORD_NUM}))\s*\)")
    parts.append(rf"(?:{nb}{num_re}|\b(?i:{_WORD_NUM}))\s*\(\s*(?:{mod_word}\s+){{0,2}}{nouns}(?!/)\s*\)")
    # Release dates next to release words (before or after)
    parts.append(rf"\b{rel_words}\s+(?:{rel_conn}:?\s+){{0,2}}\d{{4}}-\d{{2}}-\d{{2}}\b")
    parts.append(rf"\b\d{{4}}-\d{{2}}-\d{{2}}\s+{rel_words}\b")

    qty_re = re.compile("(?:" + "|".join(parts) + ")")
    table_cue_re = re.compile(
        rf"(?:(?<![A-Za-z0-9_])(?:{units_cs}|%)(?![A-Za-z0-9_])|\b{unit_words}\b|\b{nouns}\b)"
    )
    bare_num_cell_re = re.compile(
        rf"^{num_re}(?:\s*(?:{units_cs}|{unit_words}|%|x|s))?(?:\s*/\s*{num_re}(?:\s*(?:{units_cs}|{unit_words}|%|x|s))?)?$"
    )
    return num_re, nb, units_cs, nouns, mod_word, qty_re, table_cue_re, bare_num_cell_re


_NUM, _NB, _UNITS_CS, _NOUNS, _MOD_WORD, QTY_RE, _TABLE_CUE_RE, _BARE_NUM_CELL_RE = _compile_quantity_grammar(
    QUANTITY_GRAMMAR
)
_QTY_PREFILTER_RE = re.compile(rf"\d|\b(?i:{_ONES_W}|{_TEENS_W}|{_TENS_W})\b")
_QTY_START_RE = re.compile(r"(?<![A-Za-z0-9_])\w")


def first_quantity(text: str) -> re.Match[str] | None:
    for start in _QTY_START_RE.finditer(text):
        found = QTY_RE.match(text, start.start())
        if found:
            return found
    return None


def generate_grammar_test_cases(repo: dict) -> list[tuple[str, str]]:
    """Generates one planted unbound-quantity line for every fact group, unit form, and number form."""
    cases: list[tuple[str, str]] = []
    tokens = build_fact_tokens(repo)
    groups = sorted({tok.group for tok in tokens.values()})
    fact_examples: dict[str, str] = QUANTITY_GRAMMAR["fact_group_examples"]
    for group in groups:
        if group not in fact_examples:
            raise KeyError(f"QUANTITY_GRAMMAR['fact_group_examples'] is missing fact group {group!r}")
        cases.append((f"fact:{group}", fact_examples[group]))

    for sym in QUANTITY_GRAMMAR["unit_symbols_cs"]:
        cases.append((f"unit_sym:{sym}", f"Measured output size is 12.5 {sym} total."))
    for sym in QUANTITY_GRAMMAR["unit_symbols_special"]:
        if sym == "%":
            cases.append((f"unit_special:{sym}", "Measured result reaches 99.5% on macOS."))
        elif sym == "x":
            cases.append((f"unit_special:{sym}", "Measured result is 12.5x faster on macOS."))
        else:
            cases.append((f"unit_special:{sym}", "Measured result takes 12.5 s on macOS."))
    cases.append(("unit_times:digit_faster", "Weavon is 25 times faster on this input."))
    cases.append(("unit_times:word_as_fast", "It is about forty-two times as fast."))
    cases.append(("unit_times:word_the_speed", "It delivers two times the speed on macOS."))
    for word in QUANTITY_GRAMMAR["unit_words"]:
        cases.append((f"unit_word_num:{word}", f"A run uses 25 {word} on this input."))
        cases.append((f"unit_word_spelled:{word}", f"A run uses twenty {word} on this input."))
        if word not in ("byte", "second"):
            cases.append((f"unit_word_after:{word}", f"Measured {word} twenty on this input."))
    cases.append(("unit_word_one:megabyte", "The archive holds one megabyte of data."))
    cases.append(("unit_word_one:second", "The conversion takes one second on macOS."))

    for name, _, sample in QUANTITY_GRAMMAR["digit_number_forms"]:
        cases.append((f"num_before_noun:{name}", f"The build checks {sample} crates in total."))
        cases.append((f"num_after_noun:{name}", f"Workspace crates {sample} in total."))
    for name, _, sample in QUANTITY_GRAMMAR["word_number_forms"]:
        cases.append((f"word_before_noun:{name}", f"The workspace holds {sample} crates."))
        cases.append((f"word_after_noun:{name}", f"Workspace crates {sample} in total."))
        cases.append((f"word_before_unit:{name}", f"The job runs {sample} times faster on CI."))
        cases.append((f"word_after_unit:{name}", f"Measured milliseconds {sample} on CI."))

    for noun in QUANTITY_GRAMMAR["fact_nouns"]:
        cases.append((f"noun:{noun}", f"Checked 19 {noun} in the suite."))

    for pname, _, examples in QUANTITY_GRAMMAR["named_versions"]:
        for idx, ex in enumerate(examples):
            cases.append((f"named_ver:{pname}:{idx}", f"Configured against {ex} oracle."))

    for idx, ex in enumerate(QUANTITY_GRAMMAR["version_word_examples"]):
        cases.append((f"ver_prefix:{idx}", f"Built for {ex} release."))

    for idx, ex in enumerate(QUANTITY_GRAMMAR["release_date_examples"]):
        cases.append((f"release_date:{idx}", ex))

    return cases
_MD_SEP_ROW_RE = re.compile(r"^\|(?:\s*:?-{3,}:?\s*\|)+\s*$")
_HTML_TABLE_RE = re.compile(r"<table\b[^>]*>.*?</table>", re.I | re.S)
_HTML_TR_RE = re.compile(r"<tr\b[^>]*>.*?</tr>", re.I | re.S)
_HTML_CELL_RE = re.compile(r"<(th|td)\b[^>]*>(.*?)</\1>", re.I | re.S)

_BLOCK_TAG_RE = re.compile(r"</?(?:td|th|tr|p|li|div|dt|dd|br)\b[^>]*>", re.I)
_INLINE_TAG_RE = re.compile(r"<[^>]+>")
_STAR_RE = re.compile(r"\*\*|\*")
_WS_RE = re.compile(r"\s+")


def normalize_for_quantity_scan(line: str) -> str:
    """Removes inline HTML tags, table pipes, emphasis, and normalizes entities/spaces."""
    s = line
    if "<" in s:
        s = _BLOCK_TAG_RE.sub(" ", s)
        s = _INLINE_TAG_RE.sub("", s)
    if "&" in s or "\u00a0" in s or "\u202f" in s or "\u2009" in s or "\u00d7" in s:
        s = (
            s.replace("&nbsp;", " ")
            .replace("&#160;", " ")
            .replace("\u00a0", " ")
            .replace("\u202f", " ")
            .replace("\u2009", " ")
            .replace("&times;", "x")
            .replace("\u00d7", "x")
        )
    if "|" in s:
        s = s.replace("|", " ")
    if "`" in s:
        s = s.replace("`", "")
    if "*" in s:
        s = _STAR_RE.sub("", s)
    return _WS_RE.sub(" ", s)


def allowlist_path(rel: str) -> str:
    return "CHANGELOG.md" if rel.startswith("changelog.d/") else rel


def load_allowlist(root: Path) -> tuple[dict[tuple[str, str], AllowlistEntry], list[Finding]]:
    """Loads and validates `spec/facts-allowlist.json`."""
    path = root / ALLOWLIST_REL
    entries: dict[tuple[str, str], AllowlistEntry] = {}
    errors: list[Finding] = []
    if not path.is_file():
        errors.append(
            Finding(
                fact="allowlist",
                path=ALLOWLIST_REL,
                line=0,
                status="stale",
                found="missing",
                expected="valid spec/facts-allowlist.json file",
            )
        )
        return entries, errors

    try:
        doc = json.loads(path.read_text(encoding="utf-8"))
    except Exception as exc:
        errors.append(
            Finding(
                fact="allowlist",
                path=ALLOWLIST_REL,
                line=0,
                status="stale",
                found=str(exc),
                expected="valid JSON object",
            )
        )
        return entries, errors

    raw_entries = doc.get("entries") if isinstance(doc, dict) else None
    if not isinstance(raw_entries, list):
        errors.append(
            Finding(
                fact="allowlist",
                path=ALLOWLIST_REL,
                line=0,
                status="stale",
                found="missing entries list",
                expected='{"entries": [{"path": ..., "text": ..., "reason": ...}]}',
            )
        )
        return entries, errors

    for idx, item in enumerate(raw_entries):
        if not isinstance(item, dict):
            errors.append(
                Finding(
                    fact="allowlist",
                    path=ALLOWLIST_REL,
                    line=idx + 1,
                    status="stale",
                    found=repr(item),
                    expected="object with path, text, and reason",
                )
            )
            continue
        rel = str(item.get("path", "")).strip()
        text = str(item.get("text", "")).strip()
        reason = str(item.get("reason", "")).strip()
        entry_class = str(item.get("class", "")).strip()
        branch = str(item.get("branch", "")).strip()
        if not rel or not text or not reason or entry_class not in ALLOWLIST_CLASSES:
            errors.append(
                Finding(
                    fact="allowlist",
                    path=ALLOWLIST_REL,
                    line=idx + 1,
                    status="stale",
                    found=repr(item),
                    expected=f"non-empty path, text, reason, and class in {ALLOWLIST_CLASSES}",
                )
            )
            continue
        if entry_class == "pending" and not branch:
            errors.append(
                Finding(
                    fact="allowlist",
                    path=ALLOWLIST_REL,
                    line=idx + 1,
                    status="stale",
                    found=f"pending entry missing branch for {rel}: {text[:80]!r}",
                    expected="non-empty branch name for class='pending'",
                )
            )
            continue
        if entry_class != "pending" and branch:
            errors.append(
                Finding(
                    fact="allowlist",
                    path=ALLOWLIST_REL,
                    line=idx + 1,
                    status="stale",
                    found=f"unexpected branch {branch!r} on class={entry_class!r} for {rel}",
                    expected="omit branch unless class='pending'",
                )
            )
            continue
        key = (rel, text)
        if key in entries:
            errors.append(
                Finding(
                    fact="allowlist",
                    path=ALLOWLIST_REL,
                    line=idx + 1,
                    status="stale",
                    found=f"duplicate entry for {rel}: {text!r}",
                    expected="unique (path, text) entries",
                )
            )
            continue
        entries[key] = AllowlistEntry(
            path=rel,
            text=text,
            reason=reason,
            entry_class=entry_class,
            branch=branch,
        )
    return entries, errors


def _clean_cell(cell: str) -> str:
    return normalize_for_quantity_scan(cell).strip()


def _cell_unbound_bare_number(cleaned: str) -> str | None:
    """Returns the bare numeric token if `cleaned` is a bare numeric cell (or half-bound pair)."""
    if not cleaned:
        return None
    if _BARE_NUM_CELL_RE.match(cleaned):
        return cleaned
    if "/" in cleaned and "«FACT»" in cleaned:
        parts = [p.strip() for p in cleaned.split("/")]
        if all(p == "«FACT»" or _BARE_NUM_CELL_RE.match(p) for p in parts if p):
            for p in parts:
                if _BARE_NUM_CELL_RE.match(p):
                    return p
    return None


def _scan_table_bare_numbers(
    raw_lines: list[str],
    masked_text: str,
) -> tuple[list[tuple[int, str, str]], int]:
    """Finds bare numeric cells in triggered Markdown and HTML tables.

    A table row is checked when its table has a bound fact span in another row,
    its header names a unit or fact noun, or another cell in the same row names
    a unit or fact noun. Returns `(hits, covered_cell_count)` where each hit is
    `(1-based line_no, raw_line, cell_value)`.
    """
    hits: list[tuple[int, str, str]] = []
    covered_cells = 0
    masked_lines = masked_text.splitlines()

    # 1. Markdown pipe tables
    n = len(masked_lines)
    i = 0
    while i < n:
        stripped = masked_lines[i].strip()
        if not (stripped.startswith("|") and stripped.endswith("|") and stripped.count("|") >= 3):
            i += 1
            continue
        block: list[tuple[int, str, str, list[str]]] = []
        while i < n:
            st = masked_lines[i].strip()
            if not (st.startswith("|") and st.endswith("|") and st.count("|") >= 3):
                break
            ln = i + 1
            raw_ln = raw_lines[i] if i < len(raw_lines) else ""
            cells = [_clean_cell(c) for c in st[1:-1].split("|")]
            block.append((ln, st, raw_ln, cells))
            i += 1

        has_header = len(block) >= 2 and bool(_MD_SEP_ROW_RE.match(block[1][1]))
        header_cells = block[0][3] if has_header else []
        data_rows = block[2:] if has_header else block
        table_has_bound = any("«FACT»" in c for _, _, _, cells in block for c in cells)
        cue_cols = {
            idx for idx, c in enumerate(header_cells) if _TABLE_CUE_RE.search(c)
        } if has_header else set()

        for ln, st, raw_ln, cells in data_rows:
            if _MD_SEP_ROW_RE.match(st):
                continue
            standalone_cue = (not has_header) and any(
                _TABLE_CUE_RE.search(c)
                for c in cells
                if _cell_unbound_bare_number(c) is None
            )
            for idx, c in enumerate(cells):
                col_checked = table_has_bound or (idx in cue_cols) or standalone_cue
                if not col_checked:
                    continue
                if "«FACT»" in c:
                    covered_cells += 1
                bare = _cell_unbound_bare_number(c)
                if bare is not None:
                    covered_cells += 1
                    hits.append((ln, raw_ln, bare))

    # 2. HTML <table> blocks
    if "<table" in masked_text.lower():
        for tm in _HTML_TABLE_RE.finditer(masked_text):
            t_html = tm.group(0)
            t_start = tm.start()
            table_has_bound = "«FACT»" in t_html
            parsed_rows: list[tuple[int, list[tuple[str, str]]]] = []
            for rm in _HTML_TR_RE.finditer(t_html):
                ln = _line_number_at(masked_text, t_start + rm.start())
                cells = [
                    (cm.group(1).lower(), _clean_cell(cm.group(2)))
                    for cm in _HTML_CELL_RE.finditer(rm.group(0))
                ]
                if cells:
                    parsed_rows.append((ln, cells))
            cue_cols: set[int] = set()
            has_th = False
            for _, cells in parsed_rows:
                for idx, (tag, c) in enumerate(cells):
                    if tag == "th":
                        has_th = True
                        if _TABLE_CUE_RE.search(c):
                            cue_cols.add(idx)
            for ln, cells in parsed_rows:
                raw_ln = raw_lines[ln - 1] if 1 <= ln <= len(raw_lines) else ""
                standalone_cue = (not has_th) and any(
                    _TABLE_CUE_RE.search(c)
                    for _, c in cells
                    if _cell_unbound_bare_number(c) is None
                )
                for idx, (tag, c) in enumerate(cells):
                    if tag != "td":
                        continue
                    if not (table_has_bound or (idx in cue_cols) or standalone_cue):
                        continue
                    if "«FACT»" in c:
                        covered_cells += 1
                    bare = _cell_unbound_bare_number(c)
                    if bare is not None:
                        covered_cells += 1
                        hits.append((ln, raw_ln, bare))

    return hits, covered_cells


_GH_THIRD_PARTY_PIN_RE = re.compile(r"uses:\s+(?!weavon/)[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+@[0-9a-f]{40}\s+#\s*v\d+\.\d+\.\d+\b")
_APACHE_V2_RE = re.compile(r"Apache License,\s+Version 2\.0\b")


def scan_unbound_quantities(
    rel: str,
    raw_text: str,
    masked_text: str,
    allowlist: dict[tuple[str, str], AllowlistEntry],
    used_allowlist: set[tuple[str, str]],
    checked_patterns: dict[tuple[str, int], list[re.Pattern[str]]] | None = None,
) -> list[Finding]:
    """Pass 2: finds every quantity outside bound spans and history blocks."""
    findings: list[Finding] = []
    is_rust = rel.endswith(".rs")
    raw_lines = raw_text.splitlines()
    matched_lines: set[int] = set()

    if is_rust:
        candidates = [
            (ln, comment_text, raw_lines[ln - 1] if 1 <= ln <= len(raw_lines) else "")
            for ln, comment_text, _ in _extract_rust_comments(masked_text)
        ]
    else:
        masked_lines = masked_text.splitlines()
        candidates = [
            (ln, masked_lines[ln - 1], raw_lines[ln - 1] if ln <= len(raw_lines) else "")
            for ln in range(1, len(masked_lines) + 1)
        ]

    def record_hit(ln: int, raw_line: str, found: str) -> None:
        allow_key = (allowlist_path(rel), raw_line.strip())
        entry = allowlist.get(allow_key)
        if entry is not None:
            used_allowlist.add(allow_key)
            findings.append(
                Finding(
                    fact="allowlist",
                    path=rel,
                    line=ln,
                    status="allowlist",
                    found=found,
                    expected=entry.reason,
                    kind="allowlist",
                )
            )
            return
        findings.append(
            Finding(
                fact="unbound_quantity",
                path=rel,
                line=ln,
                status="stale",
                found=found,
                expected=(
                    "bind value with <!-- fact:KEY -->...<!-- /fact --> "
                    f"or add exact line + reason to {ALLOWLIST_REL}"
                ),
                note=raw_line.strip()[:120],
            )
        )

    for ln, scan_str, raw_line in candidates:
        if "<" not in scan_str and "*" not in scan_str and "`" not in scan_str:
            if not _QTY_PREFILTER_RE.search(scan_str):
                continue
        cleaned = normalize_for_quantity_scan(scan_str)
        if checked_patterns:
            pats = checked_patterns.get((rel, ln))
            if pats:
                for pat in pats:
                    cleaned = pat.sub("«FACT»", cleaned)
        if not _QTY_PREFILTER_RE.search(cleaned):
            continue
        if _GH_THIRD_PARTY_PIN_RE.search(cleaned) or _APACHE_V2_RE.search(cleaned):
            cleaned = _GH_THIRD_PARTY_PIN_RE.sub("", cleaned)
            cleaned = _APACHE_V2_RE.sub("", cleaned)
        m = first_quantity(cleaned)
        if not m:
            continue
        matched_lines.add(ln)
        record_hit(ln, raw_line, m.group(0))

    if not is_rust and ("|" in masked_text or "<table" in masked_text.lower()):
        table_hits, _ = _scan_table_bare_numbers(raw_lines, masked_text)
        for ln, raw_line, cell_val in table_hits:
            if ln in matched_lines:
                continue
            matched_lines.add(ln)
            record_hit(ln, raw_line, cell_val)

    return findings


# =============================================================================
# 5. Structured manifest checks & generated-site verification
# =============================================================================


# Plain-text CLI help files compiled verbatim into the binary (`build.rs`);
# verified live against `oracle.json` AND rewritten automatically by `--update-facts`
# so present help bytes stay unchanged while version bumps update them in place.
_USER_HELP_PANDOC_FILES: tuple[str, ...] = (
    "crates/weavon-cli/cold_texts.txt",
    "crates/weavon-data/data/cold/cli_lib_native_server_help.txt",
    "crates/weavon-data/data/cold/cli_usage_setup.txt",
)

# Files whose Pandoc version strings cannot use Markdown `<!-- fact:... -->`
# spans (manifests, package descriptors, issue templates, code/test/skill files,
# user-visible plain help files, and fenced shell comments) and are verified
# live against `oracle.json`.
_STRUCTURED_PANDOC_FILES: tuple[str, ...] = (
    *_USER_HELP_PANDOC_FILES,
    ".claude/skills/verify/scripts/suites_cli.py",
    ".github/ISSUE_TEMPLATE/difference.yml",
    ".github/workflows/benchmarks.yml",
    ".github/workflows/speed-probe.yml",
    "CITATION.cff",
    "Dockerfile",
    "bindings/node/core.d.ts",
    "bindings/node/index.d.ts",
    "bindings/node/package.json",
    "bindings/node/tests/test_node.mjs",
    "bindings/python/pyproject.toml",
    "bindings/python/tests/test_compat.py",
    "bindings/python/weavon/__init__.py",
    "bindings/python/weavon/_ffi.py",
    "bindings/python/weavon/compat.py",
    "crates/weavon-c/include/weavon.h",
    "crates/weavon-cli/Cargo.toml",
    "crates/weavon-lua/tools/bench-walk.py",
    "crates/weavon-wasm/js/weavon.d.ts",
    "crates/weavon/Cargo.toml",
    "docs/CORPUS.md",
    "docs/SERVER.md",
    "packaging/homebrew-core/weavon.rb",
    "packaging/homebrew/weavon.rb",
    "packaging/scoop/weavon.json",
    "packaging/winget/Weavon.Weavon.locale.en-US.yaml",
    "plugins/vscode/package.json",
    "scripts/gen_inventory.py",
    "site/playground.js",
    "tools/ast/sources.py",
    "tools/bench/corpus_throughput.py",
    "tools/bench/make_inputs.py",
    "tools/bench/speed_probe.py",
    "tools/bench/suite.py",
    "tools/bench/test_speed_probe.py",
    "tools/bench/test_speed_profile.py",
    "tools/bench/test_suite.py",
    "tools/casegen/casegen.py",
    "tools/corpus/run.py",
    "tools/errors/errors.py",
    "tools/fetch-csl-locales.sh",
    "tools/measure/test_ecosystem.py",
    "tools/measure/test_site_seo.py",
    "tools/measure/tests/test_suite_lua.py",
)
_STRUCTURED_PANDOC_RE = re.compile(r"(?<![A-Za-z0-9_.-])(?i:pandoc)([\s/-]+)v?(\d+\.\d+(?:\.\d+)?)\b")

# Files whose Weavon release version strings cannot use Markdown `<!-- fact:... -->`
# spans (manifests, installers, workflows, packaging templates, fenced code blocks,
# and release version tests) and are verified live against `Cargo.toml`. The package-manager
# manifests of `PR.MANIFESTS` are verified against the published release instead.
_STRUCTURED_WEAVON_FILES: tuple[str, ...] = (
    ".github/workflows/benchmarks.yml",
    ".github/workflows/docker.yml",
    ".github/workflows/publish.yml",
    "Dockerfile",
    "README.md",
    "action.yml",
    "docs/INTEGRATIONS.md",
    "install.ps1",
    "install.sh",
    "packaging/mcp/docker-catalog.yaml",
    "packaging/mcp/server.json",
    "packaging/update_manifests.py",
    "plugins/vscode/README.md",
    "tools/bench/test_suite.py",
    "tools/measure/test_ecosystem.py",
    "tools/measure/test_site_seo.py",
    "tools/test_verify_versions.py",
    "tools/verify_versions.py",
)
_STRUCTURED_WEAVON_RE = re.compile(
    r"(?:(?<![A-Za-z0-9_.-])(?i:weavon)[\s-]+v?(\d+\.\d+\.\d+)\b|"
    r"(?<![A-Za-z0-9_.-])v(\d+\.\d+\.\d+)\b|"
    r"(?:--version|(?<![A-Za-z0-9_-])(?i:version))\s+v?(\d+\.\d+\.\d+)\b)"
)


def _present_fact_patterns(repo: dict) -> list[tuple[str, re.Pattern[str]]]:
    """Regexes matching the present value of tracked facts that must not hide in not-a-fact/pending allowlist entries."""
    ver = re.escape(repo["weavonVersion"])
    pver = re.escape(repo["pandocVersion"])
    msrv = re.escape(repo["msrv"])
    tc = re.escape(repo["rustToolchain"])
    rdate = re.escape(repo["releaseDate"])
    h_bytes = int(repo["headlineBinaryBytes"])
    h_mb = re.escape(f"{h_bytes / 1e6:.2f}")
    h_mib = re.escape(f"{h_bytes / (1024 * 1024):.2f}")
    h_comma = re.escape(f"{h_bytes:,}")
    conf = repo["conformance"]
    conf_pct = re.escape(f"{100 * conf['passing'] / conf['total']:.2f}%")
    lua = repo["lua"]
    srv = repo["server"]
    speedups = repo["bench"][D.HEADLINE_PLATFORM]["speedups"]
    max_x = re.escape(D.ratio_num(max(speedups)))
    min_x = re.escape(D.ratio_num(min(speedups)))
    return [
        ("pandoc_version", re.compile(rf"(?<![A-Za-z0-9_.-])(?i:pandoc)[\s-]+v?{pver}\b")),
        (
            "weavon_version",
            re.compile(
                rf"(?:(?<![A-Za-z0-9_.-])(?i:weavon)[\s-]+v?{ver}\b|"
                rf"(?<![A-Za-z0-9_.-])v{ver}\b|"
                rf"(?<![A-Za-z0-9_-])(?i:version)\s+v?{ver}\b)"
            ),
        ),
        (
            "release_date",
            re.compile(
                rf"\b(?:(?i:release|released|published|shipped)\s+(?:(?i:on|in|at|as|date|is|was):?\s+){{0,2}}{rdate}|"
                rf"{rdate}\s+(?i:release|released))\b"
            ),
        ),
        ("msrv", re.compile(rf"(?<![A-Za-z0-9_.-])(?i:rust|msrv)[\s-]+v?{msrv}\b")),
        ("rust_toolchain", re.compile(rf"\b{tc}\b")),
        (
            "crates",
            re.compile(
                rf"\b(?:{repo['crates']}\s+(?:workspace\s+)?crates?|{repo['cratesPublished']}\s+of\s+{repo['crates']}|"
                rf"{repo['cratesForbidUnsafe']}\s+of\s+{repo['crates']})\b",
                re.I,
            ),
        ),
        ("release_targets", re.compile(rf"\b(?:{repo['releaseTargetCount']}|seven)\s+(?:supported\s+|release\s+)?targets?\b", re.I)),
        (
            "format_counts",
            re.compile(
                rf"\b(?:{repo['inputFormats']['nativeTotal']}\s+(?:native\s+)?(?:input\s+)?formats?|"
                rf"{repo['outputFormats']['nativeTotal']}\s+(?:native\s+)?(?:output\s+)?formats?|"
                rf"{repo['inputFormats']['total']}\s+(?:compat\s+)?(?:input\s+)?formats?|"
                rf"{repo['outputFormats']['total']}\s+(?:compat\s+)?(?:output\s+)?formats?|"
                rf"{repo['extensions']['total']}\s+extensions?|"
                rf"{repo['options']['total']}\s+(?:CLI\s+)?options?)\b",
                re.I,
            ),
        ),
        ("highlight_languages", re.compile(rf"\b{repo['highlightLanguages']}\s+(?:highlight\s+)?languages?\b", re.I)),
        ("lua_names", re.compile(rf"\b{lua['equal']}\s+(?:of|/)\s+{lua['total']}\b")),
        ("translated_tags", re.compile(rf"\b{repo['translatedLanguageTags']}\s+(?:translated\s+)?language\s+tags?\b", re.I)),
        (
            "conformance_units",
            re.compile(rf"\b(?:{conf['passing']:,}|{conf['passing']}|{conf['total']:,}|{conf['total']})\b|{conf_pct}"),
        ),
        ("corpus", re.compile(rf"\b{repo['corpus']['passing']}\s+of\s+{repo['corpus']['total']}\b")),
        ("pandoc_testsuite", re.compile(rf"\b{repo['pandocTestSuite']['passing']:,}\s+of\s+{repo['pandocTestSuite']['total']:,}\b")),
        ("server_matrix", re.compile(rf"\b{srv['matrixEqual']}\s+(?:of|/)\s+{srv['matrixTotal']}\b")),
        (
            "binary_size",
            re.compile(rf"\b(?:{h_mb}\s*MB|{h_mib}\s*MiB|{h_comma}\s*(?:B|bytes)|{h_bytes}\s*(?:B|bytes))\b"),
        ),
        ("wall_workloads", re.compile(rf"\b(?:{min_x}\s+to\s+{max_x}\s+times|{min_x}x\s+to\s+{max_x}x|{max_x}x\s+faster)\b")),
    ]


def _check_allowlist_present_values(
    root: Path,
    repo: dict,
    allowlist: dict[tuple[str, str], AllowlistEntry],
    checked_patterns: dict[tuple[str, int], list[re.Pattern[str]]],
) -> list[Finding]:
    """Rejects any `not-a-fact` or `pending` allowlist entry whose unbound text holds a present fact value."""
    findings: list[Finding] = []
    patterns = _present_fact_patterns(repo)
    checked_by_rel: dict[str, dict[int, list[re.Pattern[str]]]] = {}
    for (rel, ln), pats in checked_patterns.items():
        checked_by_rel.setdefault(rel, {})[ln] = pats
    file_lines_cache: dict[str, list[str]] = {}

    for entry in sorted(allowlist.values(), key=lambda e: (e.path, e.text)):
        if entry.entry_class not in ("not-a-fact", "pending"):
            continue
        # Mask already-bound spans and tokens already verified live by _check_structured_manifests on this line
        unbound_text = _BOUND_SPAN_RE.sub("«FACT»", entry.text)
        cleaned = normalize_for_quantity_scan(unbound_text)
        rel_checked = checked_by_rel.get(entry.path)
        if rel_checked:
            lines = file_lines_cache.get(entry.path)
            if lines is None:
                p = root / entry.path
                lines = p.read_text(encoding="utf-8").splitlines() if p.is_file() else []
                file_lines_cache[entry.path] = lines
            for ln, pats in rel_checked.items():
                if 1 <= ln <= len(lines) and lines[ln - 1].strip() == entry.text:
                    for pat in pats:
                        cleaned = pat.sub("«FACT»", cleaned)
        for group, rx in patterns:
            m = rx.search(cleaned)
            if m:
                findings.append(
                    Finding(
                        fact="allowlist_present_fact",
                        path=entry.path,
                        line=0,
                        status="stale",
                        found=f"{entry.entry_class} allowlist entry holds present {group} value {m.group(0)!r}: {entry.text[:90]}",
                        expected=(
                            "bind value with <!-- fact:KEY -->...<!-- /fact -->, verify it in "
                            "_check_structured_manifests, or classify as record/history with a reason"
                        ),
                    )
                )
                break
    return findings


def check_allowlist_oracle_versions(
    allowlist: dict[tuple[str, str], AllowlistEntry],
    pandoc_version: str,
) -> list[Finding]:
    findings: list[Finding] = []
    for entry in sorted(allowlist.values(), key=lambda e: (e.path, e.text)):
        for version in dict.fromkeys(m.group(2) for m in _STRUCTURED_PANDOC_RE.finditer(entry.reason)):
            if version == pandoc_version or re.search(rf"(?<![\d.]){re.escape(version)}(?!\.?\d)", entry.text):
                continue
            findings.append(
                Finding(
                    fact="allowlist_oracle_version",
                    path=ALLOWLIST_REL,
                    line=0,
                    status="stale",
                    found=f"reason for {entry.path} names Pandoc {version}: {entry.reason}",
                    expected=f"the oracle version Pandoc {pandoc_version} of spec/inventory/oracle.json, or a version that the allowed text names",
                )
            )
    return findings


def _weavon_version_mask(version: str) -> re.Pattern[str]:
    v = re.escape(version)
    return re.compile(
        rf"(?:(?<![A-Za-z0-9_.-])(?i:weavon)[\s-]+v?{v}\b|"
        rf"(?<![A-Za-z0-9_.-])v{v}\b|"
        rf"(?:--version|(?<![A-Za-z0-9_-])(?i:version))\s+v?{v}\b)"
    )


@dataclass(frozen=True)
class _Published:
    findings: list[Finding]
    expected: str  # The version that each manifest states, or why no version is valid.


def _check_published_release(root: Path, repo: dict) -> _Published:
    """Checks the manifests and the README release badge against the release assets of the result files."""
    release, checks = PR.load_release(PR.load_records(root))
    expected = "a valid release_assets record in benchmarks/results/"
    if release is not None:
        dates = repo["releaseDates"]
        head = repo["bench"][D.HEADLINE_PLATFORM]["path"]
        version_check = PR.check_version(release.version, repo["weavonVersion"], list(dates), head)
        file_checks = PR.check_files(root, release, dates.get(release.version, "no CHANGELOG.md release date"))
        if not version_check.ok:
            file_checks = [replace(c, expected=f"release {version_check.expected}", ok=False) for c in file_checks]
        checks = [*checks, version_check, *file_checks]
        expected = release.version if version_check.ok else version_check.expected
    findings = [
        Finding(fact=PR.FACT, path=c.path, line=c.line, status="ok" if c.ok else "stale", found=c.found, expected=c.expected, kind="manifest")
        for c in checks
    ]
    return _Published(findings, expected)


def _check_structured_manifests(
    root: Path,
    repo: dict,
) -> tuple[list[Finding], dict[tuple[str, int], list[re.Pattern[str]]]]:
    """Checks structured manifests, packaging files, installers, and generated JSON data."""
    findings: list[Finding] = []
    checked_patterns: dict[tuple[str, int], list[re.Pattern[str]]] = {}
    ver = repo["weavonVersion"]
    pandoc_ver = repo["pandocVersion"]
    msrv = repo["msrv"]
    toolchain = repo["rustToolchain"]

    def check_val(fact: str, rel: str, line: int, found: str, expected: str) -> None:
        status = "ok" if found == expected else "stale"
        findings.append(
            Finding(fact=fact, path=rel, line=line, status=status, found=found, expected=expected, kind="manifest")
        )

    def mark_checked(rel: str, line: int, pat: re.Pattern[str]) -> None:
        checked_patterns.setdefault((rel, line), []).append(pat)

    # 1. Cargo.toml & rust-toolchain.toml
    cargo = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))
    check_val("weavon_version", "Cargo.toml", 1, str(cargo["workspace"]["package"]["version"]), ver)
    check_val("msrv", "Cargo.toml", 1, str(cargo["workspace"]["package"]["rust-version"]), msrv)
    tc = tomllib.loads((root / "rust-toolchain.toml").read_text(encoding="utf-8"))
    check_val("rust_toolchain", "rust-toolchain.toml", 1, str(tc["toolchain"]["channel"]), toolchain)

    # 2. CITATION.cff
    cit_path = root / "CITATION.cff"
    if cit_path.is_file():
        for ln, line in enumerate(cit_path.read_text(encoding="utf-8").splitlines(), 1):
            m = re.match(r"^version:\s*(\S+)\s*$", line)
            if m:
                check_val("weavon_version", "CITATION.cff", ln, m.group(1).strip("'\""), ver)
            dm = re.match(r"^date-released:\s*(\d{4}-\d{2}-\d{2})\s*$", line)
            if dm:
                check_val("release_date", "CITATION.cff", ln, dm.group(1), repo["releaseDate"])

    # 3. Dockerfile & action.yml
    docker_path = root / "Dockerfile"
    if docker_path.is_file():
        for ln, line in enumerate(docker_path.read_text(encoding="utf-8").splitlines(), 1):
            m = re.match(r"^ARG\s+WEAVON_VERSION=(\S+)\s*$", line)
            if m:
                found = m.group(1)
                check_val("weavon_version", "Dockerfile", ln, found, f"v{ver}" if found.startswith("v") else ver)
            rm = re.match(r"^ARG\s+RUST_VERSION=(\S+)\s*$", line)
            if rm:
                check_val("rust_toolchain", "Dockerfile", ln, rm.group(1), toolchain)
                mark_checked("Dockerfile", ln, re.compile(rf"\b{re.escape(toolchain)}\b"))
    cli_cargo = root / "crates/weavon-cli/Cargo.toml"
    if cli_cargo.is_file():
        hl_exp = str(repo["highlightLanguages"])
        for ln, line in enumerate(cli_cargo.read_text(encoding="utf-8").splitlines(), 1):
            hm = re.search(r"\b(\d+)\s+highlight\s+languages\b", line)
            if hm:
                check_val("highlight_languages", "crates/weavon-cli/Cargo.toml", ln, hm.group(1), hl_exp)
                mark_checked("crates/weavon-cli/Cargo.toml", ln, re.compile(rf"\b{re.escape(hl_exp)}\s+highlight\s+languages\b"))
    action_path = root / "action.yml"
    if action_path.is_file():
        in_ver = False
        for ln, line in enumerate(action_path.read_text(encoding="utf-8").splitlines(), 1):
            if re.match(r"^\s*version:\s*$", line):
                in_ver = True
            elif in_ver:
                m = re.match(r"^\s*default:\s*['\"]?([^'\"]+)['\"]?\s*$", line)
                if m:
                    check_val("weavon_version", "action.yml", ln, m.group(1).lstrip("v"), ver)
                    in_ver = False

    # 4. Bindings & plugins manifests
    for rel, key_fn in (
        ("bindings/python/pyproject.toml", lambda t: tomllib.loads(t)["project"]["version"]),
        ("bindings/node/package.json", lambda t: json.loads(t)["version"]),
        ("plugins/vscode/package.json", lambda t: json.loads(t)["version"]),
    ):
        p = root / rel
        if p.is_file():
            check_val("weavon_version", rel, 1, str(key_fn(p.read_text(encoding="utf-8"))), ver)

    # 5. Installers & docker workflow
    vtag = f"v{ver}"
    for rel, pattern in (
        ("install.sh", r'WEAVON_VERSION="\$\{WEAVON_VERSION:-([^}]+)\}"'),
        ("install.ps1", r'\$Version\s*=\s*"([^"]+)"'),
        (".github/workflows/docker.yml", r"example\s+(v\d+\.\d+\.\d+)"),
    ):
        p = root / rel
        if not p.is_file():
            continue
        for ln, line in enumerate(p.read_text(encoding="utf-8").splitlines(), 1):
            m = re.search(pattern, line)
            if m:
                found = m.group(1)
                exp = vtag if found.startswith("v") else ver
                check_val("weavon_version", rel, ln, found, exp)

    # 5b. Package-manager manifests and the README release badge follow the published release
    published = _check_published_release(root, repo)
    findings.extend(published.findings)
    bench_path = repo["resultFiles"]["bench"]
    measured = PR.check_version(repo["measuredVersion"], ver, list(repo["releaseDates"]), bench_path)
    findings.append(Finding(fact="measured_version", path=bench_path, line=0, status="ok" if measured.ok else "stale", found=measured.found, expected=measured.expected, kind="manifest"))

    # 6. Generated site JSON data files (latest.json and facts.json)
    latest_path = root / "site/data/latest.json"
    if latest_path.is_file():
        latest = json.loads(latest_path.read_text(encoding="utf-8"))
        check_val("weavon_version", "site/data/latest.json", 1, str(latest.get("weavonVersion")), ver)
        check_val("pandoc_version", "site/data/latest.json", 1, str(latest.get("pandocVersion")), pandoc_ver)
        lsum = latest.get("summary", {})
        if "lua" in lsum:
            check_val("lua_names", "site/data/latest.json", 1, f"{lsum['lua']['equal']}/{lsum['lua']['total']}", f"{repo['lua']['equal']}/{repo['lua']['total']}")
        if "server" in lsum:
            check_val("server_matrix", "site/data/latest.json", 1, f"{lsum['server']['matrixEqual']}/{lsum['server']['matrixTotal']}", f"{repo['server']['matrixEqual']}/{repo['server']['matrixTotal']}")

    facts_path = root / "site/data/facts.json"
    if facts_path.is_file():
        facts = json.loads(facts_path.read_text(encoding="utf-8"))
        vals = facts.get("values", {})
        if vals:
            check_val("weavon_version", "site/data/facts.json", 1, str(vals["weavonVersion"]["value"]), ver)
            check_val("pandoc_version", "site/data/facts.json", 1, str(vals["pandocVersion"]["value"]), pandoc_ver)
            check_val("binary_size", "site/data/facts.json", 1, str(vals["binaryBytes"]["value"]), str(repo["headlineBinaryBytes"]))
            check_val("lua_names", "site/data/facts.json", 1, f"{vals['luaEqual']['value']}/{vals['luaTotal']['value']}", f"{repo['lua']['equal']}/{repo['lua']['total']}")
            check_val("server_matrix", "site/data/facts.json", 1, f"{vals['serverMatrixEqual']['value']}/{vals['serverMatrixTotal']['value']}", f"{repo['server']['matrixEqual']}/{repo['server']['matrixTotal']}")
            check_val("highlight_languages", "site/data/facts.json", 1, str(vals["highlightLanguages"]["value"]), str(repo["highlightLanguages"]))

    # 7. README badge parity and GitHub Action tag example (5b checks the badge release)
    readme_path = root / "README.md"
    if readme_path.is_file():
        for ln, line in enumerate(readme_path.read_text(encoding="utf-8").splitlines(), 1):
            if PR.BADGE_MARK in line:
                pm = re.search(r"Pandoc%20(\d+\.\d+)%20conformance%20tests-([0-9.]+)%25", line)
                if pm:
                    check_val("pandoc_version", "README.md", ln, pm.group(1), pandoc_ver)
                    exp_pct = f"{100 * repo['conformance']['passing'] / repo['conformance']['total']:.2f}"
                    check_val("conformance_units", "README.md", ln, pm.group(2), exp_pct)
            am = re.search(r"uses:\s+weavon/weavon@(v\d+\.\d+\.\d+)", line)
            if am:
                check_val("weavon_version", "README.md", ln, am.group(1), vtag)

    # 8. Structured Pandoc version references across manifests, packaging, templates, bindings, and tools
    for rel in _STRUCTURED_PANDOC_FILES:
        p = root / rel
        if not p.is_file():
            continue
        is_md = rel.endswith(".md")
        in_fence = False
        for ln, line in enumerate(p.read_text(encoding="utf-8").splitlines(), 1):
            if is_md:
                if line.strip().startswith("```"):
                    in_fence = not in_fence
                    continue
                if not in_fence:
                    continue
            unbound_line = _BOUND_SPAN_RE.sub("«FACT»", line)
            matched_current = False
            has_313_alias = False
            for m in _STRUCTURED_PANDOC_RE.finditer(unbound_line):
                sep, found_ver = m.group(1), m.group(2)
                # Preserve explicit backward-compatible `pandoc-3.13` alias and multi-oracle `("pandoc 3.13", ...)`
                if found_ver == "3.13" and ("-" in sep or "3.13" in line and ("alias" in line.lower() or "3.14" in line or "pandoc-3.13" in line)):
                    if "pandoc-3.13 alias" in line.lower():
                        has_313_alias = True
                    continue
                check_val("pandoc_version", rel, ln, found_ver, pandoc_ver)
                matched_current = True
            if matched_current:
                mark_checked(rel, ln, re.compile(rf"(?<![A-Za-z0-9_.-])(?i:pandoc)[\s-]+v?{re.escape(pandoc_ver)}\b"))
                if has_313_alias:
                    mark_checked(rel, ln, re.compile(r"\bpandoc-3\.13\s+alias\b", re.I))

    # 9. Structured Weavon version references across installers, workflows, packaging, and version tests
    weavon_ver_mask = _weavon_version_mask(ver)
    for rel in _STRUCTURED_WEAVON_FILES:
        p = root / rel
        if not p.is_file():
            continue
        is_md = rel.endswith(".md")
        in_fence = False
        for ln, line in enumerate(p.read_text(encoding="utf-8").splitlines(), 1):
            if is_md and line.strip().startswith("```"):
                in_fence = not in_fence
                continue
            if is_md and not in_fence and "uses: weavon/weavon@" not in line and "rev: v" not in line and "as-pandoc: true" not in line:
                continue
            # Skip third-party GitHub Action commit-pin comments (`uses: other/action@sha # v1.2.3`) and historical v0.1/v0.2 baselines
            if _GH_THIRD_PARTY_PIN_RE.search(line):
                continue
            unbound_line = _BOUND_SPAN_RE.sub("«FACT»", line)
            matched_current = False
            for m in _STRUCTURED_WEAVON_RE.finditer(unbound_line):
                found_ver = m.group(1) or m.group(2) or m.group(3)
                if found_ver in ("0.1.0", "0.2.0"):
                    continue
                if rel == "tools/measure/test_ecosystem.py" and found_ver != ver and ("9.9.9" in line or "0.9.9" in line or "1.0.0" in line or "0.4.0" in line):
                    continue
                if rel == "tools/test_verify_versions.py" and found_ver != ver and ("9.9.9" in line or "0.9.9" in line or "0.2.9" in line):
                    continue
                if rel == "tools/measure/test_site_seo.py" and found_ver != ver:
                    continue
                if rel == ".github/workflows/benchmarks.yml" and ("typst" in line.lower() or "tectonic" in line.lower()):
                    continue
                if rel == "tools/bench/test_suite.py" and "node v" in line.lower():
                    continue
                if rel in ("install.sh", "install.ps1", "packaging/update_manifests.py", "tools/verify_versions.py") and found_ver != ver and ("0.2." in found_ver or "1.2.3" in found_ver):
                    continue
                check_val("weavon_version", rel, ln, found_ver, ver)
                matched_current = True
            if matched_current:
                mark_checked(rel, ln, weavon_ver_mask)
    published_mask = _weavon_version_mask(published.expected)
    for rel in PR.MANIFESTS:
        for ln, line in enumerate((root / rel).read_text(encoding="utf-8").splitlines(), 1):
            found_vers = [m.group(1) or m.group(2) or m.group(3) for m in _STRUCTURED_WEAVON_RE.finditer(line)]
            for found_ver in found_vers:
                check_val(PR.FACT, rel, ln, found_ver, published.expected)
            if found_vers and all(v == published.expected for v in found_vers):
                mark_checked(rel, ln, published_mask)

    # 10. Structured release target count and conversion workload count in benchmark harness scripts
    rel_targets_exp = str(repo["releaseTargetCount"])
    wall_count_exp = str(len(repo["wallRows"]))
    for rel in ("tools/bench/suite.py", "tools/bench/verify_results.py", "tools/bench/test_suite.py"):
        p = root / rel
        if not p.is_file():
            continue
        for ln, line in enumerate(p.read_text(encoding="utf-8").splitlines(), 1):
            rm = re.search(r"\b(\d+)\s+release\s+targets?\b", line)
            if rm:
                check_val("release_targets", rel, ln, rm.group(1), rel_targets_exp)
                mark_checked(rel, ln, re.compile(rf"\b{re.escape(rel_targets_exp)}\s+release\s+targets?\b"))
            wm = re.search(r"\b(\d+)\s+conversion\s+workloads?\b", line)
            if wm:
                check_val("wall_workloads", rel, ln, wm.group(1), wall_count_exp)
                mark_checked(rel, ln, re.compile(rf"\b{re.escape(wall_count_exp)}\s+conversion\s+workloads?\b"))

    return findings, checked_patterns


def _generated_site_paths() -> set[str]:
    import build_site  # noqa: E402

    return {"site/" + k for k in build_site.outputs().keys()} | {
        "assets/" + k for k in build_site.repo_outputs().keys()
    }


def _check_generated_site(root: Path, repo: dict) -> tuple[set[str], list[Finding]]:
    import build_site  # noqa: E402

    site_out = build_site.outputs()
    repo_out = build_site.repo_outputs()
    gen_paths = {"site/" + k for k in site_out.keys()} | {"assets/" + k for k in repo_out.keys()}
    findings: list[Finding] = []

    if repo != D._REPO:
        differing = sorted(key for key in repo.keys() | D._REPO.keys() if repo.get(key) != D._REPO.get(key))
        findings.append(
            Finding(
                fact="site_generated",
                path="site/",
                line=0,
                status="stale",
                found=f"not compared: the facts of {root} differ from the facts that build_site loaded ({', '.join(differing)})",
                expected="run `python3 -B tools/site/check_facts.py` from the checkout that holds this tree",
            )
        )
    else:
        for rel, content in sorted(site_out.items()):
            p = root / "site" / rel
            data = content.encode("utf-8") if isinstance(content, str) else content
            if not p.is_file() or p.read_bytes() != data:
                findings.append(
                    Finding(
                        fact="site_generated",
                        path=f"site/{rel}",
                        line=1,
                        status="stale",
                        found="differs from build_site.py output",
                        expected="run `python3 -B tools/site/build_site.py`",
                    )
                )
        for rel, content in sorted(repo_out.items()):
            p = root / "assets" / rel
            data = content.encode("utf-8") if isinstance(content, str) else content
            if not p.is_file() or p.read_bytes() != data:
                findings.append(
                    Finding(
                        fact="site_generated",
                        path=f"assets/{rel}",
                        line=1,
                        status="stale",
                        found="differs from build_site.py repo_outputs()",
                        expected="run `python3 -B tools/site/build_site.py`",
                    )
                )
    return gen_paths, findings


# =============================================================================
# 6. File discovery, check_repo, rewrite_repo, and CLI
# =============================================================================


SCOPE_OF: dict[str, str] = {"pandoc_testsuite_of": "pandoc_testsuite_units"}


def _scope_findings(rel: str, text: str, tokens: dict[str, FactToken]) -> list[Finding]:
    findings: list[Finding] = []
    text = _mask_ranges(text, _history_ranges(rel, text)[0])
    for shown_key, scope_key in SCOPE_OF.items():
        shown, scope = tokens[shown_key].value, tokens[scope_key].value
        positions = [text.find(form) for form in (shown, shown.replace(" of ", " / ")) if form in text]
        if positions and scope not in text:
            findings.append(
                Finding(
                    fact=scope_key,
                    path=rel,
                    line=_line_number_at(text, min(positions)),
                    status="stale",
                    found=f"{shown_key} ({shown}) without {scope_key} ({scope})",
                    expected=f"state {scope} on the same page, so that the reader sees what {shown} counts",
                    kind="scope",
                )
            )
    return findings


def _tracked_files(root: Path) -> list[str]:
    try:
        out = subprocess.check_output(
            ["git", "-C", str(root), "ls-files"],
            text=True,
            stderr=subprocess.DEVNULL,
        )
        files = list(dict.fromkeys(line for line in out.splitlines() if line and (root / line).is_file()))
        if files:
            return files
    except (subprocess.CalledProcessError, FileNotFoundError):
        pass
    rels: list[str] = []
    for p in sorted(root.rglob("*")):
        if not p.is_file() or ".git" in p.parts or p.name.startswith("._"):
            continue
        rels.append(p.relative_to(root).as_posix())
    return rels


def _skip_category(rel: str, gen_paths: set[str]) -> tuple[str, str, str] | None:
    """Returns `(pattern, class, reason)` when `rel` is excluded from Pass 2 scanning, else `None`."""
    if rel in gen_paths:
        return ("generated site/ and assets/", "record", "verified byte-for-byte against build_site.py outputs")
    if rel in _SKIP_EXACT_RULES:
        return _SKIP_EXACT_RULES[rel]
    if any(rel.startswith(p) for p in _USER_VISIBLE_DATA_PREFIXES):
        return None
    for prefix, cls, reason in _SKIP_PREFIX_RULES:
        if rel.startswith(prefix):
            return (f"{prefix}**", cls, reason)
    if _FIXTURE_RE.search(rel):
        return ("test/replay fixtures", "record", "recorded test/replay/oracle fixtures (*.jsonl, *.tsv, tests/data/)")
    if Path(rel).suffix.lower() in _BIN_EXTS:
        return ("binary/CSS assets", "record", "non-text binary assets and CSS stylesheets")
    return None


def _is_skipped(rel: str, gen_paths: set[str]) -> bool:
    return _skip_category(rel, gen_paths) is not None


def count_excluded_files(root: Path, gen_paths: set[str]) -> list[tuple[str, str, str, int]]:
    """Counts tracked files excluded by each pattern, returning `(pattern, class, reason, count)`."""
    counts: dict[tuple[str, str, str], int] = {}
    for rel in _tracked_files(root):
        cat = _skip_category(rel, gen_paths)
        if cat is not None:
            counts[cat] = counts.get(cat, 0) + 1
    return sorted(
        [(pat, cls, reason, n) for (pat, cls, reason), n in counts.items()],
        key=lambda row: (-row[3], row[0]),
    )


def _git_ref_exists(root: Path, ref: str) -> bool:
    proc = subprocess.run(
        ["git", "-C", str(root), "rev-parse", "--verify", "--quiet", ref],
        capture_output=True,
        text=True,
    )
    return proc.returncode == 0


def _is_branch_merged_into_head(root: Path, branch: str) -> bool:
    """Returns True when `branch` resolves in git and is an ancestor of the commit under test (`HEAD`).

    A pull request and the merge commit on `main` both contain the branch, so both get the same result.
    """
    branch_ref = None
    for cand in (f"refs/heads/{branch}", f"refs/remotes/origin/{branch}"):
        if _git_ref_exists(root, cand):
            branch_ref = cand
            break
    if branch_ref is None:
        return False
    proc = subprocess.run(
        ["git", "-C", str(root), "merge-base", "--is-ancestor", branch_ref, "HEAD"],
        capture_output=True,
        text=True,
    )
    return proc.returncode == 0


def check_repo(
    root: Path = ROOT,
    *,
    rewrite: bool = False,
    merged_branches: set[str] | None = None,
) -> tuple[dict, list[Finding]]:
    """Runs Pass 1 (bound facts), Pass 2 (unbound quantities + allowlist), and structured checks."""
    repo = D.load_repo_facts(root)
    tokens = build_fact_tokens(repo)
    findings: list[Finding] = []

    gen_paths, gen_findings = _check_generated_site(root, repo)
    findings.extend(gen_findings)
    manifest_findings, checked_patterns = _check_structured_manifests(root, repo)
    findings.extend(manifest_findings)

    allowlist, allowlist_errors = load_allowlist(root)
    findings.extend(allowlist_errors)
    findings.extend(_check_allowlist_present_values(root, repo, allowlist, checked_patterns))
    findings.extend(check_allowlist_oracle_versions(allowlist, repo["pandocVersion"]))
    used_allowlist: set[tuple[str, str]] = set()

    for rel in _tracked_files(root):
        skipped = _is_skipped(rel, gen_paths)
        if skipped and rel not in gen_paths:
            continue
        path = root / rel
        try:
            raw_text = path.read_text(encoding="utf-8")
        except (UnicodeDecodeError, OSError):
            continue
        findings.extend(_scope_findings(rel, raw_text, tokens))
        if skipped:
            continue

        # Pass 1: bound fact spans
        new_text, span_ranges, span_findings = process_bound_spans(rel, raw_text, tokens, rewrite=rewrite)
        if rewrite and new_text != raw_text:
            path.write_text(new_text, encoding="utf-8")
            raw_text = new_text
            _, span_ranges, _ = process_bound_spans(rel, raw_text, tokens, rewrite=False)
        findings.extend(span_findings)

        # History blocks
        hist_ranges, hist_errors = _history_ranges(rel, raw_text)
        findings.extend(hist_errors)

        # Mask bound spans with non-digit sentinel `«FACT»` and history ranges with spaces
        masked = _mask_ranges(raw_text, span_ranges, sentinel="«FACT»")
        if hist_ranges:
            hist_ranges_after, _ = _history_ranges(rel, masked)
            masked = _mask_ranges(masked, hist_ranges_after, sentinel=" ")

        # Pass 2: unbound quantities
        findings.extend(
            scan_unbound_quantities(rel, raw_text, masked, allowlist, used_allowlist, checked_patterns)
        )

    # Every allowlist entry that matched 0 lines fails the check.
    merged_cache: dict[str, bool] = {}
    for key, entry in sorted(allowlist.items()):
        if key not in used_allowlist:
            findings.append(
                Finding(
                    fact="allowlist",
                    path=entry.path,
                    line=0,
                    status="stale",
                    found=entry.text,
                    expected=f"remove unused allowlist entry from {ALLOWLIST_REL} (reason was: {entry.reason})",
                )
            )
        if entry.entry_class == "pending":
            br = entry.branch
            if br not in merged_cache:
                merged_cache[br] = (
                    (merged_branches is not None and br in merged_branches)
                    or _is_branch_merged_into_head(root, br)
                )
            if merged_cache[br]:
                findings.append(
                    Finding(
                        fact="allowlist_pending",
                        path=entry.path,
                        line=0,
                        status="stale",
                        found=f"pending entry for merged branch {br!r}: {entry.text[:100]}",
                        expected=f"branch {br!r} is merged into HEAD; update or bind this line and remove the pending entry from {ALLOWLIST_REL}",
                    )
                )

    return repo, findings


def _rewrite_help_pandoc_versions(text: str, pandoc_ver: str) -> str:
    """Rewrites Pandoc version tokens in plain-text help files while preserving explicit pandoc-3.13 aliases."""
    out_lines: list[str] = []
    for line in text.splitlines(keepends=True):
        def repl(m: re.Match[str]) -> str:
            full = m.group(0)
            sep, found_ver = m.group(1), m.group(2)
            if found_ver == "3.13" and ("-" in sep or "alias" in line.lower()):
                return full
            prefix = full[: full.rfind(found_ver)]
            return f"{prefix}{pandoc_ver}"

        out_lines.append(_STRUCTURED_PANDOC_RE.sub(repl, line))
    return "".join(out_lines)


def rewrite_repo(root: Path = ROOT) -> tuple[int, int]:
    """Rewrites all bound fact spans and user-visible CLI help files from their sources. Returns (files_rewritten, spans_total)."""
    repo = D.load_repo_facts(root)
    tokens = build_fact_tokens(repo)
    gen_paths = _generated_site_paths()
    files_changed = 0
    spans_total = 0
    help_set = set(_USER_HELP_PANDOC_FILES)
    pandoc_ver = repo["pandocVersion"]

    for rel in _tracked_files(root):
        if _is_skipped(rel, gen_paths):
            continue
        path = root / rel
        try:
            raw_text = path.read_text(encoding="utf-8")
        except (UnicodeDecodeError, OSError):
            continue
        new_text, span_ranges, _ = process_bound_spans(rel, raw_text, tokens, rewrite=True)
        spans_total += len(span_ranges)
        if rel in help_set:
            new_text = _rewrite_help_pandoc_versions(new_text, pandoc_ver)
        if new_text != raw_text:
            path.write_text(new_text, encoding="utf-8")
            files_changed += 1
    return files_changed, spans_total


def summarize_counts(
    repo: dict,
    findings: list[Finding],
    allowlist: dict[tuple[str, str], AllowlistEntry],
) -> dict[str, int]:
    """Computes one canonical set of counts shared across `--check`, `--list`, and `--rewrite`."""
    tokens = build_fact_tokens(repo)
    return {
        "bound_spans": sum(1 for f in findings if f.kind == "bound_span" and f.status == "ok"),
        "manifest_checks": sum(1 for f in findings if f.kind == "manifest" and f.status == "ok"),
        "allowlist_entries": len(allowlist),
        "allowlist_lines": sum(1 for f in findings if f.kind == "allowlist" and f.status == "allowlist"),
        "pending": sum(1 for e in allowlist.values() if e.entry_class == "pending"),
        "stale": sum(1 for f in findings if f.status == "stale"),
        "tokens": len(tokens),
    }


def format_counts_line(counts: dict[str, int]) -> str:
    return (
        f"bound_spans={counts['bound_spans']} "
        f"manifest_checks={counts['manifest_checks']} "
        f"allowlist_entries={counts['allowlist_entries']} "
        f"allowlist_lines={counts['allowlist_lines']} "
        f"pending={counts['pending']} "
        f"stale={counts['stale']} "
        f"tokens={counts['tokens']}"
    )


def format_list(
    repo: dict,
    findings: list[Finding],
    fact_filter: str | None = None,
    allowlist: dict[tuple[str, str], AllowlistEntry] | None = None,
) -> str:
    tokens = build_fact_tokens(repo)
    if allowlist is None:
        allowlist, _ = load_allowlist(ROOT)
    counts = summarize_counts(repo, findings, allowlist)
    lines: list[str] = []
    by_fact: dict[str, list[Finding]] = {}
    for f in findings:
        by_fact.setdefault(f.fact, []).append(f)

    if fact_filter:
        selected = [fact_filter]
    else:
        selected = sorted(by_fact.keys())

    for name in selected:
        items = by_fact.get(name, [])
        ok_n = sum(1 for x in items if x.status == "ok")
        al_n = sum(1 for x in items if x.status == "allowlist")
        st_n = sum(1 for x in items if x.status == "stale")
        tok = tokens.get(name)
        meta = f" = {tok.value!r} [{tok.source}]" if tok else ""
        lines.append(f"{name}{meta}: ok={ok_n} allowlist={al_n} stale={st_n}")
        if fact_filter:
            for item in items:
                lines.append(f"  {item.path}:{item.line} [{item.status}] {item.found!r} -> {item.expected!r}")

    unrec = D.unrecorded_result_sources(repo)
    if unrec:
        lines.append(
            f"UNRECORDED_RESULT_FILES ({D.UNRECORDED_RUN_STATE}): "
            + ", ".join(f"{k} ({p})" for k, p in unrec)
        )
    lines.append(f"TOTAL: {format_counts_line(counts)}")
    return "\n".join(lines)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--root", type=Path, default=ROOT, help="repository root to check")
    parser.add_argument("--rewrite", action="store_true", help="rewrite all bound fact spans from their sources")
    parser.add_argument("--list", action="store_true", help="print summary of bound facts, allowlist, and unrecorded sources")
    parser.add_argument("--fact", help="filter --list output to one fact key")
    parser.add_argument("--require-recorded", action="store_true", help="fail while any result file has measured_by='unrecorded run, replace' or any pending allowlist entry remains")
    args = parser.parse_args(argv)

    if args.rewrite:
        files_changed, spans_total = rewrite_repo(args.root)
        print(f"facts-rewrite: updated {files_changed} file(s) (bound_spans={spans_total})")
        return 0

    try:
        repo, findings = check_repo(args.root)
    except Exception as exc:
        print(f"check_facts: error: {exc}", file=sys.stderr)
        return 1

    allowlist, _ = load_allowlist(args.root)
    counts = summarize_counts(repo, findings, allowlist)

    if args.list:
        print(format_list(repo, findings, fact_filter=args.fact, allowlist=allowlist))
        return 1 if counts["stale"] else 0

    stale = [f for f in findings if f.status == "stale"]
    if stale:
        for item in stale[:200]:
            loc = f"{item.path}:{item.line}" if item.line > 0 else item.path
            extra = f" | {item.note}" if item.note else ""
            print(
                f"STALE [{item.fact}] {loc}: found {item.found!r}; {item.expected}{extra}",
                file=sys.stderr,
            )
        if len(stale) > 200:
            print(f"... and {len(stale) - 200} more findings", file=sys.stderr)
        print(f"check_facts: {len(stale)} finding(s) failed", file=sys.stderr)
        return 1

    pending_entries = [e for e in allowlist.values() if e.entry_class == "pending"]
    if args.require_recorded:
        gate_failed = False
        unrec = D.unrecorded_result_sources(repo)
        if unrec:
            gate_failed = True
            print(f"check_facts: unrecorded result files remain ({D.UNRECORDED_RUN_STATE}):", file=sys.stderr)
            for key, rel in unrec:
                print(f"  {key}: {rel}", file=sys.stderr)
        if pending_entries:
            gate_failed = True
            by_branch: dict[str, int] = {}
            for e in pending_entries:
                by_branch[e.branch] = by_branch.get(e.branch, 0) + 1
            br_desc = ", ".join(f"{b}={n}" for b, n in sorted(by_branch.items()))
            print(
                f"check_facts: release gate failed: {len(pending_entries)} pending allowlist entries remain ({br_desc})",
                file=sys.stderr,
            )
        if gate_failed:
            return 1

    excl = count_excluded_files(args.root, _generated_site_paths())
    excl_total = sum(n for _, _, _, n in excl)
    excl_desc = "; ".join(f"{pat}={n} [{cls}: {reason}]" for pat, cls, reason, n in excl)
    print(f"check_facts: excluded {excl_total} files ({excl_desc})")
    print(f"check_facts: ok ({format_counts_line(counts)})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
