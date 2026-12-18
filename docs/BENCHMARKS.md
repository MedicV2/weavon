# Benchmarks

The benchmark tool measures how much CPU time a Weavon program needs, and it
can also compare two programs, for example a branch and `main`. Gate 6 of
`docs/CONTRIBUTING.md` uses this comparison, and the gate requires that the
benchmarks of the changed paths are not more than 5% slower than `main`.

## <!-- fact:measured_release_v -->Weavon v0.3.1<!-- /fact -->

Each number in this section comes from a committed result file of
`tools/bench/suite.py`. One run of `.github/workflows/benchmarks.yml` writes
one file for each platform. `tools/site/check_facts.py` fails when a number in
this file differs from its result file.

### Summary numbers

The function `bench_summary` in `tools/site/site_data.py` calculates each
summary number from one result file. The site, this file, and `README.md` take
the summary numbers from that function, and `tools/site/check_facts.py`
compares each stated number with it.

- **Workloads.** Only the workloads of the `conversion` suite count. The cold
  start (`--version`) does not count.
- **Speed ratio.** For one workload, the speed ratio is `median_ms` of Pandoc
  divided by `median_ms` of Weavon. Each `median_ms` is the median wall time
  of the interleaved runs of that workload.
- **Memory ratio.** For one workload, the memory ratio is `peak_memory_mib` of
  Pandoc divided by `peak_memory_mib` of Weavon.
- **Mean.** The speed summary is the geometric mean of the speed ratios. The
  range is the smallest and the largest speed ratio. The memory summary is a
  range only.
- **Precision.** The runs use shared CI (continuous integration) machines, so
  two runs of the same code can give different ratios. Thus a summary ratio is
  a whole number, and the range of the workloads is always next to the mean.

### Speed and memory on macOS ARM64

The table gives the median wall time in milliseconds and the median peak
resident set size (RSS) in mebibytes on <!-- fact:bench_machine -->a GitHub Actions macos15 runner with Apple M1 (Virtual), 3 cores, and Darwin 24.6.0<!-- /fact -->,
measured on <!-- fact:wall_date -->2026-12-13<!-- /fact --> for commit `<!-- fact:bench_commit -->0ce1977<!-- /fact -->`. Each number is the median of
<!-- fact:wall_runs -->15<!-- /fact --> interleaved runs. The 10 text and JSON workloads use <!-- fact:wall_input_text -->1 MB<!-- /fact --> inputs, and
`docx-json` uses a <!-- fact:wall_input_docx -->106 KB<!-- /fact --> compressed DOCX file. `-nohl` disables syntax
highlighting.

| Workload | Input | <!-- fact:measured_release_v -->Weavon v0.3.1<!-- /fact --> | <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> | Speedup vs Pandoc |
| --- | ---: | ---: | ---: | ---: |
| `cm-json` | <!-- fact:wall_input_text -->1 MB<!-- /fact --> | <!-- fact:wall.cm-json.weavon_ms_num -->24.83<!-- /fact --> / <!-- fact:wall.cm-json.weavon_rss_num -->25.1<!-- /fact --> | <!-- fact:wall.cm-json.pandoc_ms_num -->1,222.85<!-- /fact --> / <!-- fact:wall.cm-json.pandoc_rss_num -->235.4<!-- /fact --> | <!-- fact:wall.cm-json.speedup_x -->49.2x<!-- /fact --> |
| `html-json` | <!-- fact:wall_input_text -->1 MB<!-- /fact --> | <!-- fact:wall.html-json.weavon_ms_num -->13.45<!-- /fact --> / <!-- fact:wall.html-json.weavon_rss_num -->19.2<!-- /fact --> | <!-- fact:wall.html-json.pandoc_ms_num -->1,200.35<!-- /fact --> / <!-- fact:wall.html-json.pandoc_rss_num -->353.3<!-- /fact --> | <!-- fact:wall.html-json.speedup_x -->89.2x<!-- /fact --> |
| `json-json` | <!-- fact:wall_input_text -->1 MB<!-- /fact --> | <!-- fact:wall.json-json.weavon_ms_num -->5.59<!-- /fact --> / <!-- fact:wall.json-json.weavon_rss_num -->5.1<!-- /fact --> | <!-- fact:wall.json-json.pandoc_ms_num -->194.77<!-- /fact --> / <!-- fact:wall.json-json.pandoc_rss_num -->138.6<!-- /fact --> | <!-- fact:wall.json-json.speedup_x -->34.8x<!-- /fact --> |
| `json-html` | <!-- fact:wall_input_text -->1 MB<!-- /fact --> | <!-- fact:wall.json-html.weavon_ms_num -->9.85<!-- /fact --> / <!-- fact:wall.json-html.weavon_rss_num -->9.1<!-- /fact --> | <!-- fact:wall.json-html.pandoc_ms_num -->406.93<!-- /fact --> / <!-- fact:wall.json-html.pandoc_rss_num -->152.2<!-- /fact --> | <!-- fact:wall.json-html.speedup_x -->41.3x<!-- /fact --> |
| `json-html-nohl` | <!-- fact:wall_input_text -->1 MB<!-- /fact --> | <!-- fact:wall.json-html-nohl.weavon_ms_num -->9.41<!-- /fact --> / <!-- fact:wall.json-html-nohl.weavon_rss_num -->8.3<!-- /fact --> | <!-- fact:wall.json-html-nohl.pandoc_ms_num -->368.88<!-- /fact --> / <!-- fact:wall.json-html-nohl.pandoc_rss_num -->146.6<!-- /fact --> | <!-- fact:wall.json-html-nohl.speedup_x -->39.2x<!-- /fact --> |
| `json-latex` | <!-- fact:wall_input_text -->1 MB<!-- /fact --> | <!-- fact:wall.json-latex.weavon_ms_num -->10.17<!-- /fact --> / <!-- fact:wall.json-latex.weavon_rss_num -->8.6<!-- /fact --> | <!-- fact:wall.json-latex.pandoc_ms_num -->375.16<!-- /fact --> / <!-- fact:wall.json-latex.pandoc_rss_num -->150.8<!-- /fact --> | <!-- fact:wall.json-latex.speedup_x -->36.9x<!-- /fact --> |
| `json-latex-nohl` | <!-- fact:wall_input_text -->1 MB<!-- /fact --> | <!-- fact:wall.json-latex-nohl.weavon_ms_num -->8.34<!-- /fact --> / <!-- fact:wall.json-latex-nohl.weavon_rss_num -->8.1<!-- /fact --> | <!-- fact:wall.json-latex-nohl.pandoc_ms_num -->320.13<!-- /fact --> / <!-- fact:wall.json-latex-nohl.pandoc_rss_num -->149.1<!-- /fact --> | <!-- fact:wall.json-latex-nohl.speedup_x -->38.4x<!-- /fact --> |
| `md-html` | <!-- fact:wall_input_text -->1 MB<!-- /fact --> | <!-- fact:wall.md-html.weavon_ms_num -->29.44<!-- /fact --> / <!-- fact:wall.md-html.weavon_rss_num -->28.6<!-- /fact --> | <!-- fact:wall.md-html.pandoc_ms_num -->3,506.17<!-- /fact --> / <!-- fact:wall.md-html.pandoc_rss_num -->290.4<!-- /fact --> | <!-- fact:wall.md-html.speedup_x -->119.1x<!-- /fact --> |
| `md-html-nohl` | <!-- fact:wall_input_text -->1 MB<!-- /fact --> | <!-- fact:wall.md-html-nohl.weavon_ms_num -->23.60<!-- /fact --> / <!-- fact:wall.md-html-nohl.weavon_rss_num -->27.7<!-- /fact --> | <!-- fact:wall.md-html-nohl.pandoc_ms_num -->2,940.69<!-- /fact --> / <!-- fact:wall.md-html-nohl.pandoc_rss_num -->260.7<!-- /fact --> | <!-- fact:wall.md-html-nohl.speedup_x -->124.6x<!-- /fact --> |
| `latex-json` | <!-- fact:wall_input_text -->1 MB<!-- /fact --> | <!-- fact:wall.latex-json.weavon_ms_num -->34.39<!-- /fact --> / <!-- fact:wall.latex-json.weavon_rss_num -->20.6<!-- /fact --> | <!-- fact:wall.latex-json.pandoc_ms_num -->953.75<!-- /fact --> / <!-- fact:wall.latex-json.pandoc_rss_num -->152.6<!-- /fact --> | <!-- fact:wall.latex-json.speedup_x -->27.7x<!-- /fact --> |
| `docx-json` | <!-- fact:wall_input_docx -->106 KB<!-- /fact --> | <!-- fact:wall.docx-json.weavon_ms_num -->30.85<!-- /fact --> / <!-- fact:wall.docx-json.weavon_rss_num -->15.2<!-- /fact --> | <!-- fact:wall.docx-json.pandoc_ms_num -->1,917.08<!-- /fact --> / <!-- fact:wall.docx-json.pandoc_rss_num -->362.6<!-- /fact --> | <!-- fact:wall.docx-json.speedup_x -->62.1x<!-- /fact --> |

<!-- fact:measured_release_v -->Weavon v0.3.1<!-- /fact --> is <!-- fact:speed_geomean_x -->53x<!-- /fact --> faster than <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> as the geometric mean of these
<!-- fact:wall_count -->11<!-- /fact --> workloads, and <!-- fact:speed_range -->28x to 125x<!-- /fact --> faster on single workloads. It uses
<!-- fact:rss_range -->7x to 27x<!-- /fact --> lower peak RSS, with <!-- fact:wall_of -->11 of 11<!-- /fact --> outputs byte-identical to <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> under
`--compat=pandoc`. Cold start (`--version`) takes <!-- fact:cold_start_ms -->4.46 ms<!-- /fact --> and
<!-- fact:cold_start_rss_mib -->2.3 MiB<!-- /fact --> RSS for Weavon against <!-- fact:pandoc_cold_start_ms -->56.35 ms<!-- /fact --> and <!-- fact:pandoc_cold_start_rss_mib -->34.1 MiB<!-- /fact --> for <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.

### Speed on each platform

| Platform | Runner | Geometric mean | Range | Lower peak RSS | Result file |
| --- | --- | ---: | ---: | ---: | --- |
| macOS ARM64 | <!-- fact:bench.macos-arm64.machine -->a GitHub Actions macos15 runner with Apple M1 (Virtual), 3 cores, and Darwin 24.6.0<!-- /fact --> | <!-- fact:bench.macos-arm64.speed_geomean_x -->53x<!-- /fact --> | <!-- fact:bench.macos-arm64.speed_range -->28x to 125x<!-- /fact --> | <!-- fact:bench.macos-arm64.rss_range -->7x to 27x<!-- /fact --> | `benchmarks/results/0ce1977-macos-arm64.json` |
| Linux x86_64 | <!-- fact:bench.linux-x86_64.machine -->a GitHub Actions ubuntu24 runner with Intel(R) Xeon(R) 6973P-C, 4 cores, and Linux 7.0.0-1020-azure<!-- /fact --> | <!-- fact:bench.linux-x86_64.speed_geomean_x -->39x<!-- /fact --> | <!-- fact:bench.linux-x86_64.speed_range -->17x to 66x<!-- /fact --> | <!-- fact:bench.linux-x86_64.rss_range -->6x to 17x<!-- /fact --> | `benchmarks/results/0ce1977-linux-x86_64.json` |
| Windows x86_64 | <!-- fact:bench.windows-x86_64.machine -->a GitHub Actions win25-vs2026 runner with AMD EPYC 9V45 96-Core Processor, 4 cores, and Windows 2025Server<!-- /fact --> | <!-- fact:bench.windows-x86_64.speed_geomean_x -->34x<!-- /fact --> | <!-- fact:bench.windows-x86_64.speed_range -->19x to 72x<!-- /fact --> | <!-- fact:bench.windows-x86_64.rss_range -->6x to 21x<!-- /fact --> | `benchmarks/results/0ce1977-windows-x86_64.json` |

### Binary size

| Build | Size |
| --- | ---: |
| <!-- fact:release_binary_release_v -->Weavon v0.3.1<!-- /fact -->, shipped macOS ARM64 `dist` binary | <!-- fact:binary_size_b -->10,185,888 B<!-- /fact --> (<!-- fact:binary_size_mb -->10.19 MB<!-- /fact -->, <!-- fact:binary_size_mib -->9.71 MiB<!-- /fact -->) |
| <!-- fact:measured_release_v -->Weavon v0.3.1<!-- /fact -->, `weavon_wasm.wasm` core (`dist`) | <!-- fact:wasm.core_dist.raw_b -->5,066,908 B<!-- /fact --> (<!-- fact:wasm.core_dist.raw_mb -->5.07 MB<!-- /fact -->, <!-- fact:wasm.core_dist.gzip_mb -->2.06 MB<!-- /fact --> with gzip) |
| <!-- fact:measured_release_v -->Weavon v0.3.1<!-- /fact -->, `weavon_wasm.wasm` with `--features pdf` (`dist-wasm`) | <!-- fact:wasm.pdf_dist_wasm.raw_b -->6,877,274 B<!-- /fact --> (<!-- fact:wasm.pdf_dist_wasm.raw_mb -->6.88 MB<!-- /fact -->, <!-- fact:wasm.pdf_dist_wasm.gzip_mb -->2.92 MB<!-- /fact --> with gzip) |
| <!-- fact:measured_release_v -->Weavon v0.3.1<!-- /fact -->, `weavon_wasm.wasm` core (`dist-wasm`) | <!-- fact:wasm.core_dist_wasm.raw_b -->4,796,833 B<!-- /fact --> (<!-- fact:wasm.core_dist_wasm.raw_mb -->4.80 MB<!-- /fact -->, <!-- fact:wasm.core_dist_wasm.gzip_mb -->1.97 MB<!-- /fact --> with gzip) |

Three changes keep the binary small.

- Ten internal crates split hot code from cold code, so that each part
  compiles at the optimization level that fits it. The
  [architecture decision record](ARCHITECTURE.md#adr-hot-and-cold-split-crates)
  explains the split.
- Cold data tables are more compact, and the cold call sites share one sort
  routine.
- Linux release builds discard unused unwind data, and Windows release
  builds use smaller linker settings.

The release workflow builds binaries for all <!-- fact:release_targets -->7<!-- /fact --> targets alongside five C ABI
shared library archives for the `<!-- fact:release_binary_version_v -->v0.3.1<!-- /fact -->` GitHub Release assets.

#### Published <!-- fact:release_binary_version_v -->v0.3.1<!-- /fact --> release binaries across platforms

Measured directly from the published `<!-- fact:release_binary_version_v -->v0.3.1<!-- /fact -->` GitHub Release archives.

| Platform | Target | Binary | Binary size | Archive | Archive size |
| --- | --- | --- | ---: | --- | ---: |
| macOS ARM64 | `aarch64-apple-darwin` | `weavon` | <!-- fact:release_asset.aarch64-apple-darwin.binary_b -->10,185,888 B<!-- /fact --> (<!-- fact:release_asset.aarch64-apple-darwin.binary_mb -->10.19 MB<!-- /fact -->, <!-- fact:release_asset.aarch64-apple-darwin.binary_mib -->9.71 MiB<!-- /fact -->) | `.tar.gz` | <!-- fact:release_asset.aarch64-apple-darwin.archive_b -->6,837,791 B<!-- /fact --> (<!-- fact:release_asset.aarch64-apple-darwin.archive_mb -->6.84 MB<!-- /fact -->) |
| macOS x86_64 | `x86_64-apple-darwin` | `weavon` | <!-- fact:release_asset.x86_64-apple-darwin.binary_b -->13,502,648 B<!-- /fact --> (<!-- fact:release_asset.x86_64-apple-darwin.binary_mb -->13.50 MB<!-- /fact -->, <!-- fact:release_asset.x86_64-apple-darwin.binary_mib -->12.88 MiB<!-- /fact -->) | `.tar.gz` | <!-- fact:release_asset.x86_64-apple-darwin.archive_b -->7,540,169 B<!-- /fact --> (<!-- fact:release_asset.x86_64-apple-darwin.archive_mb -->7.54 MB<!-- /fact -->) |
| Linux ARM64 (glibc) | `aarch64-unknown-linux-gnu` | `weavon` | <!-- fact:release_asset.aarch64-unknown-linux-gnu.binary_b -->10,431,880 B<!-- /fact --> (<!-- fact:release_asset.aarch64-unknown-linux-gnu.binary_mb -->10.43 MB<!-- /fact -->, <!-- fact:release_asset.aarch64-unknown-linux-gnu.binary_mib -->9.95 MiB<!-- /fact -->) | `.tar.gz` | <!-- fact:release_asset.aarch64-unknown-linux-gnu.archive_b -->6,903,100 B<!-- /fact --> (<!-- fact:release_asset.aarch64-unknown-linux-gnu.archive_mb -->6.90 MB<!-- /fact -->) |
| Linux ARM64 (static musl) | `aarch64-unknown-linux-musl` | `weavon` | <!-- fact:release_asset.aarch64-unknown-linux-musl.binary_b -->10,255,984 B<!-- /fact --> (<!-- fact:release_asset.aarch64-unknown-linux-musl.binary_mb -->10.26 MB<!-- /fact -->, <!-- fact:release_asset.aarch64-unknown-linux-musl.binary_mib -->9.78 MiB<!-- /fact -->) | `.tar.gz` | <!-- fact:release_asset.aarch64-unknown-linux-musl.archive_b -->6,964,748 B<!-- /fact --> (<!-- fact:release_asset.aarch64-unknown-linux-musl.archive_mb -->6.96 MB<!-- /fact -->) |
| Linux x86_64 (glibc) | `x86_64-unknown-linux-gnu` | `weavon` | <!-- fact:release_asset.x86_64-unknown-linux-gnu.binary_b -->13,011,240 B<!-- /fact --> (<!-- fact:release_asset.x86_64-unknown-linux-gnu.binary_mb -->13.01 MB<!-- /fact -->, <!-- fact:release_asset.x86_64-unknown-linux-gnu.binary_mib -->12.41 MiB<!-- /fact -->) | `.tar.gz` | <!-- fact:release_asset.x86_64-unknown-linux-gnu.archive_b -->7,564,826 B<!-- /fact --> (<!-- fact:release_asset.x86_64-unknown-linux-gnu.archive_mb -->7.56 MB<!-- /fact -->) |
| Linux x86_64 (static musl) | `x86_64-unknown-linux-musl` | `weavon` | <!-- fact:release_asset.x86_64-unknown-linux-musl.binary_b -->12,836,424 B<!-- /fact --> (<!-- fact:release_asset.x86_64-unknown-linux-musl.binary_mb -->12.84 MB<!-- /fact -->, <!-- fact:release_asset.x86_64-unknown-linux-musl.binary_mib -->12.24 MiB<!-- /fact -->) | `.tar.gz` | <!-- fact:release_asset.x86_64-unknown-linux-musl.archive_b -->7,629,563 B<!-- /fact --> (<!-- fact:release_asset.x86_64-unknown-linux-musl.archive_mb -->7.63 MB<!-- /fact -->) |
| Windows x86_64 | `x86_64-pc-windows-msvc` | `weavon.exe` | <!-- fact:release_asset.x86_64-pc-windows-msvc.binary_b -->13,825,536 B<!-- /fact --> (<!-- fact:release_asset.x86_64-pc-windows-msvc.binary_mb -->13.83 MB<!-- /fact -->, <!-- fact:release_asset.x86_64-pc-windows-msvc.binary_mib -->13.19 MiB<!-- /fact -->) | `.zip` | <!-- fact:release_asset.x86_64-pc-windows-msvc.archive_b -->7,630,556 B<!-- /fact --> (<!-- fact:release_asset.x86_64-pc-windows-msvc.archive_mb -->7.63 MB<!-- /fact -->) |

### Embedded PDF engine

Measured on <!-- fact:bench_where -->a GitHub Actions macOS ARM64 runner<!-- /fact --> on <!-- fact:wall_date -->2026-12-13<!-- /fact -->. Each cell gives the median wall
time and the median peak RSS of <!-- fact:pdf_runs -->11<!-- /fact --> interleaved runs. Native Typst and Tectonic
compile their own source files, and Weavon and Pandoc convert the same
Markdown file.

| Workload | <!-- fact:measured_release_v -->Weavon v0.3.1<!-- /fact --> (`embedded`) | Typst | Tectonic | <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> with Typst | <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> with Tectonic |
| --- | ---: | ---: | ---: | ---: | ---: |
| Cold start (`--version`) | <!-- fact:pdf.cold-start.weavon-embedded.ms -->3.67 ms<!-- /fact --> / <!-- fact:pdf.cold-start.weavon-embedded.mib -->2.3 MiB<!-- /fact --> | <!-- fact:pdf.cold-start.typst.ms -->5.94 ms<!-- /fact --> / <!-- fact:pdf.cold-start.typst.mib -->5.3 MiB<!-- /fact --> | <!-- fact:pdf.cold-start.tectonic.ms -->7.37 ms<!-- /fact --> / <!-- fact:pdf.cold-start.tectonic.mib -->6.0 MiB<!-- /fact --> | <!-- fact:pdf.cold-start.pandoc-typst.ms -->96.71 ms<!-- /fact --> / <!-- fact:pdf.cold-start.pandoc-typst.mib -->34.0 MiB<!-- /fact --> | <!-- fact:pdf.cold-start.pandoc-tectonic.ms -->47.31 ms<!-- /fact --> / <!-- fact:pdf.cold-start.pandoc-tectonic.mib -->34.0 MiB<!-- /fact --> |
| Short note (1 page) | <!-- fact:pdf.short-note.weavon-embedded.ms -->38.27 ms<!-- /fact --> / <!-- fact:pdf.short-note.weavon-embedded.mib -->11.6 MiB<!-- /fact --> | <!-- fact:pdf.short-note.typst.ms -->101.81 ms<!-- /fact --> / <!-- fact:pdf.short-note.typst.mib -->38.1 MiB<!-- /fact --> | <!-- fact:pdf.short-note.tectonic.ms -->312.63 ms<!-- /fact --> / <!-- fact:pdf.short-note.tectonic.mib -->223.7 MiB<!-- /fact --> | <!-- fact:pdf.short-note.pandoc-typst.ms -->166.67 ms<!-- /fact --> / <!-- fact:pdf.short-note.pandoc-typst.mib -->107.9 MiB<!-- /fact --> | <!-- fact:pdf.short-note.pandoc-tectonic.ms -->1,621.91 ms<!-- /fact --> / <!-- fact:pdf.short-note.pandoc-tectonic.mib -->258.8 MiB<!-- /fact --> |
| Technical report (8 sections) | <!-- fact:pdf.tech-report.weavon-embedded.ms -->77.54 ms<!-- /fact --> / <!-- fact:pdf.tech-report.weavon-embedded.mib -->12.9 MiB<!-- /fact --> | <!-- fact:pdf.tech-report.typst.ms -->169.04 ms<!-- /fact --> / <!-- fact:pdf.tech-report.typst.mib -->48.2 MiB<!-- /fact --> | <!-- fact:pdf.tech-report.tectonic.ms -->407.28 ms<!-- /fact --> / <!-- fact:pdf.tech-report.tectonic.mib -->226.4 MiB<!-- /fact --> | <!-- fact:pdf.tech-report.pandoc-typst.ms -->331.53 ms<!-- /fact --> / <!-- fact:pdf.tech-report.pandoc-typst.mib -->110.4 MiB<!-- /fact --> | <!-- fact:pdf.tech-report.pandoc-tectonic.ms -->1,913.26 ms<!-- /fact --> / <!-- fact:pdf.tech-report.pandoc-tectonic.mib -->257.3 MiB<!-- /fact --> |

<!-- facts:history-start -->
## First 0.1.0 measurement

These are the first measurements of Weavon 0.1.0 against Pandoc 3.13, taken
before the size and speed work. The raw data is in `benchmarks/results/0.1.0-macos-arm64.json` and
`benchmarks/results/0.1.0-corpus-macos-arm64.json`.

### Machine and programs

| Item | Value |
| --- | --- |
| Computer | MacBookPro17,1, Apple M1 (4 performance cores and 4 efficiency cores), 16 GiB memory, mains power |
| Operating system | macOS 27.0.1 (arm64) |
| Date | 2026-11-30 |
| Weavon | `weavon 0.1.0`, `dist` profile (`lto = "fat"`, `codegen-units = 1`, stripped), built from the code of commit `dce45b3` |
| Pandoc | `pandoc 3.13`, the official `arm64` macOS release binary |
| Pandoc runtime options | `GHCRTS` not set, so Pandoc has no heap limit |
| Load | Other programs of the owner ran during the measurement. The load average was 3.5 to 9.5 on 8 cores. |

The tool measures CPU time (user plus system time of the child process), not
wall time. CPU time changes less with load than wall time.

### Binary size

| Program | Size (bytes) | Size (MiB) |
| --- | ---: | ---: |
| First 0.1.0 measurement (`dist`) | 20,328,976 | 19.4 |
| Pandoc 3.13 | 195,370,176 | 186.3 |

The Weavon binary is 10.4% of the size of the Pandoc binary.

### Summary

| Measurement | Weavon | Pandoc | Weavon / Pandoc |
| --- | ---: | ---: | ---: |
| Startup, `--version`, median CPU | 2.73 ms | 18.36 ms | 0.149 |
| Startup, empty Markdown to HTML, median CPU | 3.33 ms | 19.19 ms | 0.173 |
| Markdown to HTML, 1.29 MB input, median CPU | 556.6 ms | 3,103.1 ms | 0.179 |
| JSON to HTML, 8.19 MB input, median CPU | 245.9 ms | 1,686.7 ms | 0.143 |
| Corpus, 690 conversions in sequence, CPU | 5.82 s | 73.73 s | 0.079 |
| Corpus, median peak memory of one conversion | 7.2 MiB | 109.3 MiB | 0.065 |

On each conversion benchmark, Weavon needs 11% to 25% of the CPU time of
Pandoc. The upper bound of each 95% confidence interval is below 0.26.

### Conversion benchmarks

The manifest is `benchmarks/launch.toml`. Each benchmark has at least 15 timed
runs of each program in alternating order. The input `doc-xN` repeats one
Markdown section N times. The ratio is the estimate of the CPU time of Weavon
divided by the CPU time of Pandoc, with its 95% confidence interval. The tool
gives a ratio only when the two outputs are equal.

| Benchmark | Input bytes | Weavon median CPU (ms) | Pandoc median CPU (ms) | Weavon / Pandoc (95% CI) | Weavon peak MiB (median / max) | Pandoc peak MiB (median / max) | Equal output |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| startup-version | 0 | 2.73 | 18.36 | n/a | 2.9 / 2.9 | 36.6 / 36.7 | No |
| startup-empty-html | 0 | 3.33 | 19.19 | 0.173 (0.166 to 0.178) | 4.5 / 4.6 | 40.0 / 40.0 | Yes |
| md-to-html-startup | 0 | 3.36 | 19.27 | 0.174 (0.171 to 0.176) | 4.5 / 4.6 | 40.0 / 40.0 | Yes |
| md-to-html-x10 | 12681 | 9.62 | 69.49 | 0.138 (0.136 to 0.140) | 10.5 / 10.7 | 115.1 / 115.2 | Yes |
| md-to-html-x100 | 127712 | 57.97 | 347.64 | 0.166 (0.161 to 0.169) | 34.4 / 34.6 | 136.2 / 136.2 | Yes |
| md-to-html-x1000 | 1287823 | 556.58 | 3103.08 | 0.179 (0.174 to 0.180) | 252.0 / 254.3 | 320.2 / 320.2 | Yes |
| md-to-html-standalone-startup | 0 | 7.20 | 35.21 | 0.203 (0.199 to 0.208) | 6.0 / 6.0 | 108.3 / 108.3 | Yes |
| md-to-html-standalone-x10 | 12681 | 13.95 | 72.44 | 0.190 (0.186 to 0.193) | 11.9 / 12.0 | 116.6 / 116.6 | Yes |
| md-to-html-standalone-x100 | 127712 | 66.87 | 361.62 | 0.184 (0.182 to 0.187) | 40.5 / 40.6 | 136.6 / 136.7 | Yes |
| md-to-html-standalone-x1000 | 1287823 | 623.61 | 3238.52 | 0.192 (0.182 to 0.194) | 305.5 / 306.3 | 354.7 / 354.7 | Yes |
| md-to-latex-startup | 0 | 3.33 | 18.84 | 0.175 (0.169 to 0.183) | 4.6 / 4.6 | 38.9 / 38.9 | Yes |
| md-to-latex-x10 | 12681 | 9.28 | 66.20 | 0.138 (0.135 to 0.141) | 10.3 / 10.4 | 114.8 / 114.8 | Yes |
| md-to-latex-x100 | 127712 | 53.98 | 325.03 | 0.166 (0.160 to 0.167) | 33.4 / 33.6 | 130.8 / 130.8 | Yes |
| md-to-latex-x1000 | 1287823 | 507.06 | 2857.84 | 0.178 (0.175 to 0.180) | 240.9 / 241.3 | 297.8 / 297.9 | Yes |
| md-to-docx-startup | 0 | 4.74 | 32.47 | n/a | 6.9 / 7.0 | 64.6 / 64.6 | No |
| md-to-docx-x10 | 12681 | 10.48 | 85.96 | n/a | 11.1 / 11.2 | 119.3 / 119.3 | No |
| md-to-docx-x100 | 127712 | 55.45 | 383.96 | n/a | 28.6 / 28.7 | 143.3 / 143.3 | No |
| md-to-docx-x1000 | 1287823 | 521.20 | 3345.42 | n/a | 197.0 / 197.1 | 453.3 / 453.4 | No |
| md-to-json-startup | 0 | 3.30 | 18.76 | 0.172 (0.169 to 0.181) | 4.5 / 4.5 | 38.5 / 38.5 | Yes |
| md-to-json-x10 | 12681 | 7.41 | 50.00 | 0.146 (0.143 to 0.150) | 8.3 / 8.5 | 109.6 / 109.6 | Yes |
| md-to-json-x100 | 127712 | 39.24 | 240.00 | 0.163 (0.161 to 0.165) | 24.2 / 24.4 | 117.6 / 117.7 | Yes |
| md-to-json-x1000 | 1287823 | 371.83 | 1996.43 | 0.186 (0.184 to 0.189) | 169.3 / 169.7 | 201.6 / 201.7 | Yes |
| json-to-html-startup | 55 | 3.36 | 19.38 | 0.174 (0.169 to 0.181) | 4.4 / 4.4 | 39.9 / 39.9 | Yes |
| json-to-html-x10 | 81722 | 6.46 | 55.01 | 0.115 (0.111 to 0.119) | 8.8 / 8.9 | 115.0 / 115.0 | Yes |
| json-to-html-x100 | 817714 | 26.95 | 202.35 | 0.133 (0.121 to 0.135) | 27.0 / 27.8 | 137.0 / 137.0 | Yes |
| json-to-html-x1000 | 8188326 | 245.93 | 1686.74 | 0.143 (0.137 to 0.146) | 227.7 / 227.8 | 328.0 / 328.0 | Yes |
| md-to-html-lua-identity-startup | 0 | 5.51 | 21.49 | 0.252 (0.245 to 0.259) | 7.2 / 7.3 | 44.0 / 44.0 | Yes |
| md-to-html-lua-identity-x10 | 12681 | 13.86 | 88.23 | 0.156 (0.152 to 0.159) | 13.6 / 13.8 | 116.2 / 116.3 | Yes |
| md-to-html-lua-identity-x100 | 127712 | 80.68 | 511.40 | 0.158 (0.152 to 0.159) | 40.8 / 44.7 | 138.4 / 138.4 | Yes |
| md-to-html-lua-identity-x1000 | 1287823 | 782.34 | 4887.11 | 0.159 (0.155 to 0.163) | 295.7 / 333.6 | 331.0 / 331.0 | Yes |
| md-to-html-highlight-startup | 0 | 3.37 | 19.39 | 0.174 (0.164 to 0.177) | 4.5 / 4.6 | 40.2 / 40.2 | Yes |
| md-to-html-highlight-x10 | 11150 | 13.06 | 57.06 | 0.227 (0.222 to 0.230) | 7.9 / 7.9 | 68.7 / 68.7 | Yes |
| md-to-html-highlight-x100 | 111500 | 94.94 | 382.88 | 0.248 (0.236 to 0.251) | 17.2 / 17.3 | 173.0 / 173.0 | Yes |

These notes explain the rows that have `No` in the column "Equal output".

- `startup-version` prints the name and the licence of Weavon. This
  difference is deliberate.
- `md-to-docx` compares `word/document.xml`. The two files are equal after
  the removal of the whitespace between tags. Pandoc writes blank lines and
  indentation inside `w:sectPr`, and Weavon does not. The other DOCX parts
  come from the reference document of Weavon, which does not copy the GPL
  reference document of Pandoc.

Peak memory is `ru_maxrss`. On macOS it includes the shared libraries.

### Real-document corpus

The corpus has 230 documents and 3 output formats (`json`, `html`,
`markdown`), so one pass has 690 conversions. Each program had one warm-up
pass and one timed pass in each mode.

| Mode | Jobs | Program | CPU (s) | Elapsed wall (s) | Documents/s | Max peak MiB | Equal outputs |
| --- | ---: | --- | ---: | ---: | ---: | ---: | ---: |
| sequential | 1 | Weavon | 5.82 | 6.93 | 31.00 | 123.1 | 645 / 690 |
| sequential | 1 | Pandoc | 73.73 | 83.32 | 2.58 | 283.4 | 645 / 690 |
| parallel | 4 | Weavon | 5.65 | 1.64 | 131.31 | 123.2 | 645 / 690 |
| parallel | 4 | Pandoc | 109.75 | 34.00 | 6.32 | 283.3 | 645 / 690 |

Both programs stop with the same parse error (exit code 64) on 15 LaTeX
documents in each of the 3 formats. These 45 conversions do not count as
equal outputs here. All 645 other conversions give the same bytes. The corpus
suite (`tools/corpus/run.py`) counts the 45 equal errors as passes and gives
690 of 690.

### Commands

```sh
python3 tools/bench/make_inputs.py --oracle "$WEAVON_ORACLE_PANDOC" --out-dir BENCH/inputs
cp benchmarks/launch.toml BENCH/launch.toml
cargo build --profile dist -p weavon-cli
env -u GHCRTS python3 tools/bench/run.py --program target/dist/weavon \
  --compare "$WEAVON_ORACLE_PANDOC" --expect-equal --runs 15 --max-runs 30 \
  --benchmarks BENCH/launch.toml --out benchmarks/results/0.1.0-macos-arm64.json
env -u GHCRTS python3 tools/bench/corpus_throughput.py --program target/dist/weavon \
  --oracle "$WEAVON_ORACLE_PANDOC" --runs 1 \
  --out benchmarks/results/0.1.0-corpus-macos-arm64.json
python3 tools/bench/report.py benchmarks/results/0.1.0-*.json
```

`BENCH` is a folder outside the repository. The exit code of `run.py` is 1,
because `--expect-equal` finds the deliberate differences above.

<!-- facts:history-end -->

## Files

| Path | Purpose |
| --- | --- |
| `tools/bench/suite.py` | Runs the full benchmark suite (12 Weavon vs <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> workloads, 5-engine PDF comparison, <!-- fact:release_targets -->7<!-- /fact -->-target release asset sizes, and WASM bundle sizes and speed) and writes one schema-v2 JSON result file. |
| `tools/bench/verify_results.py` | Validates schema-v2 result files: required fields, sample-to-median and spread arithmetic, and repository input SHA-256 digests. |
| `tools/bench/run.py` | Runs the benchmarks, writes the raw data, compares two programs. |
| `tools/bench/make_inputs.py` | Writes the files in `benchmarks/inputs/`. |
| `tools/bench/make_slow.py` | Makes a wrapper program that is slower by a known factor, to test the tool. |
| `tools/bench/test_run.py` | The unit tests. |
| `benchmarks/benchmarks.toml` | The benchmarks. |
| `benchmarks/inputs/` | The inputs. They are one Markdown section repeated 1, 10 and 100 times, and its JSON tree from the oracle. |
| `tools/bench/corpus_throughput.py` | Measures the conversion of the real-document corpus in sequence and in parallel. |
| `tools/bench/pdf_engines.py` | Benchmarks `weavon --pdf-engine=embedded` against locally installed Typst and Tectonic engines. |
| `tools/bench/report.py` | Writes the Markdown tables of the release results. |
| `benchmarks/launch.toml` | The benchmarks of the release measurement. |
| `benchmarks/results/` | The first baselines, `main.json` (Weavon) and `oracle.json` (Pandoc 3.13), and the release results `0.1.0-*.json`. <!-- history --> |

The tools use Python 3.11 or later and only the standard library. `make_slow.py`
also needs a C compiler (`cc`).

## Commands

Build the release program one time.

```sh
cargo build --release -p weavon-cli
```

Measure one program.

```sh
python3 tools/bench/run.py --program target/release/weavon --out "$TMPDIR/bench.json"
```

Compare the program under test with a reference program.

```sh
python3 tools/bench/run.py --program target/release/weavon \
    --compare "$TMPDIR/weavon-main" --filter json --runs 30 --max-runs 480 \
    --out "$TMPDIR/bench.json"
```

| Option | Meaning |
| --- | --- |
| `--program PATH` | The program under test. |
| `--compare PATH` | The reference program. Without it, the tool measures one program. |
| `--filter TEXT` | Run only the benchmarks whose name contains TEXT. The tool also runs the startup benchmark of each selected benchmark. |
| `--runs N` | The number of timed runs of each benchmark for each program. The default is 30. The minimum is 8. |
| `--max-runs M` | With `--compare`, give an inconclusive benchmark more runs, up to M (see "More runs and the error allowance"). The default is N. |
| `--alpha A` | With `--compare`, the error allowance of this invocation. The default is 0.01. |
| `--timeout S` | The time limit of one run in seconds. The default is 60. At the limit, the tool kills the process group of the run and reports an error. |
| `--benchmarks FILE` | Another benchmarks file. The default is `benchmarks/benchmarks.toml`. |
| `--out FILE` | The JSON file for the raw data. |

| Exit code | Meaning |
| --- | --- |
| 0 | Each comparison is `same`, `faster`, `new` or `not-supported`. |
| 1 | A benchmark is `slower`, or it is `lost-support`. Gate 6 fails. |
| 2 | A run failed. The cause is an exit code that is not 0, 21 or 22, or the time limit. |
| 3 | A comparison is `inconclusive`. The data cannot show that the slowdown is 5% or less. Gate 6 is not decided. |

Run the unit tests.

```sh
python3 -m unittest discover -s tools/bench
```

Write the inputs again after a change to the section text in
`make_inputs.py`.

```sh
python3 tools/bench/make_inputs.py --oracle "$WEAVON_ORACLE_PANDOC"
```

## The benchmarks file

A `[[benchmark]]` entry has a name, a command line, and a standard input. A
`[[series]]` entry expands to one benchmark for each scale, with the name
`NAME-xSCALE`, and to one startup benchmark, `NAME-startup`. The startup
benchmark uses the same arguments as the series, with an empty document
(`startup_stdin`) as input, so the startup cost and the conversion use the
same reader and writer. The comments at the top of `benchmarks/benchmarks.toml`
describe each key.

The tool gives each input on the standard input, not as a file argument, so
the command line is the same for each scale.

A program that exits with 21 (unknown input format) or 22 (unknown output
format) does not support the benchmark. The tool reports such a benchmark as
`not-supported` and does not time it. When the tool was written, Weavon
supported only the `json` reader and the `json` writer.

## The method

### What the tool measures

The machine runs many other jobs, so wall time is not stable. The tool therefore
measures the CPU time of the child process, which is the user time plus the
system time from `os.wait4`. It also records the wall time and the peak memory (`ru_maxrss`, in
bytes). For a ratio, a CPU time of 0 counts as 1 microsecond, the
resolution of the CPU time.

For each program and each benchmark, the tool takes two steps.

1. It runs the command one time and keeps the output. This run classifies the
   result (`ok`, `not-supported` or `error`). It records the exit code, the
   standard error, and the size and SHA-256 hash of the output. This run is also
   the warm-up run. Its time is not used.
2. It runs the command N times with the output sent to `/dev/null`.

The timed runs go in rounds. In each round, the tool runs each benchmark one
time for each program. The order of the two programs changes in each round,
so a change of machine load affects the two programs equally. Run i of the
program under test and run i of the reference are a pair.

Each run is in its own process group. At the time limit, the tool kills the
group, so a child process of the program also stops. A run counts as a
time-out only when SIGKILL ended it. A run that exits just before the limit is
a normal run. The standard error that the tool records has the repository root
replaced by `<repo>` and the home folder replaced by `~`.

### Startup and conversion

`startup-version` runs `--version`, and each series has its startup benchmark,
`NAME-startup`. The tool gives two derived values for each program in
`derived`.

- `conversion_cpu_seconds` is the minimum CPU time of a benchmark minus the
  minimum CPU time of its startup benchmark.
- `slope_cpu_seconds_per_section` is the least-squares slope of the minimum
  CPU time over the scales 1, 10, and 100. It is the CPU time for one more copy of
  the section, without the startup cost.

### The comparison rule

The data must prove the result, and a missing proof is not a pass.

1. For each pair, the tool calculates the ratio `program time / reference time`.
2. The quantity that the gate limits is the median of this ratio. The
   estimate is the median of the measured ratios.
3. The tool calculates a lower bound and an upper bound of the median ratio
   with the exact sign test. With the sorted ratios r(1) <= ... <= r(n), the
   lower bound is r(k) and the upper bound is r(n + 1 - k). k is the largest
   number with P(B <= k - 1) <= alpha, for B with a binomial distribution of n
   trials and probability 1/2. Each bound has a one-sided confidence of
   1 - alpha, 99% by default.

The sign test needs independent pairs. It needs no symmetry and no other form
of the distribution. An earlier version used the Wilcoxon signed-rank method.
That method also needs a symmetric distribution of the differences, and a
review showed an asymmetric case where its 99% claim failed. The test
`test_bounds_keep_the_confidence_for_an_asymmetric_distribution` checks that
case with the sign test.

| Verdict | Condition |
| --- | --- |
| `slower` | The lower bound is above 1.05. The data show a slowdown of more than 5%. |
| `same` | The upper bound is 1.05 or less. The data show that a slowdown is 5% or less. |
| `faster` | The upper bound is below 1/1.05. |
| `inconclusive` | Each other case. |
| `lost-support` | The reference runs the benchmark, and the program under test exits with 21 or 22. |
| `new` | The program under test runs the benchmark, and the reference exits with 21 or 22. |
| `not-supported` | Both programs exit with 21 or 22. |
| `error` | A run of one program failed. |

The tool uses pairs because the two runs of a pair are close in time, so a
slow change of the machine load affects both runs. A few very slow runs do not change the median
and the bounds much.

The table also shows the minimum CPU times. They are for information. The
verdict does not use them, because the minimum of 30 runs changed by up to
20% between two runs of the same program on this machine.

### More runs and the error allowance

The error allowance `alpha` (option `--alpha`, default 0.01) is the
probability of a false verdict for one benchmark in one direction. A false
verdict here is either a false `same` when the median ratio is above 1.05, or
a false `slower` when the median ratio is 1.05 or less. It is not a probability for the whole suite.

One invocation of the tool is one measurement plan with one allowance. With
`--max-runs M`, the tool looks at the data after N runs, then after 2N, 4N,
and so on, up to M. After each look, only the `inconclusive` benchmarks get
more runs. Each look uses alpha divided by K, where K is the number of looks,
so the error rate of the whole invocation stays at alpha or below.

A new invocation after an `inconclusive` result gets a new allowance, so
repeated tries raise the probability of a false pass above alpha. The review
gave an example. With log ratios that are symmetric around ln(1.06) and 8
pairs, three tries at 1% each give a false-pass probability of 1.13%. The
gate procedure therefore permits one invocation for each merge (see "How the
maintainers use the tool in the merge gate"). If more invocations are
necessary, declare the split before the first one, for example three
invocations with `--alpha 0.0033` each. The test
`test_declared_split_keeps_the_allowance_over_tries` checks this rule.

### Measured behaviour of the rule

These results are from an Apple M1 (4 performance cores and 4 efficiency
cores) with a load average of 490 to 690.

- Weavon compared with itself gave no `slower` result. This run used the
  sign test, `--filter json-to-json --runs 30 --max-runs 480`, and a load
  average of about 500. `json-to-json-x100` was `same` after 120 pairs,
  `json-to-json-x10` after 240 pairs, and `json-to-json-x1` after 480 pairs.
  `json-to-json-startup` was still `inconclusive` after 480 pairs, with an
  upper bound of 1.060. The exit code was 3, and the comparison took about
  70 seconds.
- The same comparison with the earlier signed-rank method, at a load average
  of about 660, gave 2 benchmarks `same`, 2 `inconclusive`, and no `slower`.
- Weavon compared with a wrapper from `make_slow.py --factor 1.3` gave
  `slower` for each of the 4 benchmarks after 30 pairs. The wrapper was
  calibrated on `json-to-json-x100`, and the run used
  `--runs 30 --max-runs 240` with the earlier signed-rank method. For
  `json-to-json-x100`, the bounds were 1.263 to 1.495, and the exit code
  was 1. A calibration for the factor 1.2 was refused, because the median cost of the
  wrapper alone (4.5 ms) was more than 20% of the program (18.1 ms).
- The table below shows a proportional slowdown, resampled from the 30
  samples of `json-to-json-x100` in `main.json`, with 200 trials for each row
  and the sign test. The samples of the two programs are independent here, so
  the pairs give no advantage.

| Pairs | Factor | `same` | `inconclusive` | `slower` |
| --- | --- | --- | --- | --- |
| 30 | 1.00 | 10% | 90% | 0% |
| 30 | 1.06 | 0.5% | 97% | 2.5% |
| 30 | 1.10 | 0% | 81.5% | 18.5% |
| 30 | 1.20 | 0% | 14% | 86% |
| 120 | 1.00 | 60% | 40% | 0% |
| 120 | 1.06 | 0% | 95.5% | 4.5% |
| 120 | 1.10 | 0% | 46.5% | 53.5% |
| 120 | 1.20 | 0% | 0% | 100% |
| 480 | 1.00 | 100% | 0% | 0% |
| 480 | 1.06 | 0% | 69% | 31% |
| 480 | 1.10 | 0% | 0% | 100% |
| 480 | 1.20 | 0% | 0% | 100% |

A slowdown of 10% or more did not pass in any trial. One trial of 200 at 30
pairs gave `same` for a 6% slowdown, which is within the allowance of 1%. The
sign test needs more pairs than the signed-rank method. At 120 pairs and no
slowdown, the sign test gave `same` in 60% of the trials, against 80.5% for
the signed-rank method. At 480 pairs, the sign test gave `same` in each trial.

## The raw data

The JSON file has the keys in the table below. It contains no local path,
because the programs appear as `PROGRAM` and `REFERENCE` in each `argv`, and
the benchmarks file is relative to the repository root.

| Key | Content |
| --- | --- |
| `schema` | The version of this format. Now 1. |
| `started`, `finished` | UTC time stamps. |
| `settings` | The runs, the maximum runs, the time limit, the filter, the benchmarks file, the threshold, the error allowance (`alpha`) and, with `--compare`, the method and the level of each look (`alpha_per_look`). |
| `environment` | OS, CPU model, core counts (including named CPU levels on macOS), memory, Python version, load average at the start and at the end. |
| `programs` | For `program` and `reference`, the file name, the `--version` lines, the time of the last change of the program file, and the Git state (see below). |
| `benchmarks` | For each benchmark, the name, arguments, standard input (a file or a text), series, scale, startup benchmark. |
| `results` | For each program and benchmark, the status, exit code, standard error, output size and hash, the command (`argv`), each timed run (`cpu`, `user`, `sys`, `wall` in seconds, `maxrss` in bytes) and a summary (minimum and median). |
| `derived` | Conversion times and slopes for each program. |
| `comparison` | With `--compare`, one row for each benchmark with the estimate and the bounds of the ratio, the ratios of the minimums and the medians, the number of runs, the verdict and `same_output`. |

The `--version` lines do not contain a line that starts with
`User data directory:`, and the tool replaces the home folder with `~`.

The Git state is the state of the Git work tree that contains the program at
the time the tool runs. It has the fields `worktree_commit`,
`worktree_commit_time`, and `worktree_dirty`, which is true when
`git status --porcelain` shows a change, including an untracked file. The Git
state does not prove the build commit. A program file that is older
than `worktree_commit_time`, or a work tree with changes, can come from a
different commit.

`same_output` is false when the two programs write different bytes. The table
then shows `(output differs)`. The conformance harness, not this tool, decides
whether an output is correct.

## How the maintainers use the tool in the merge gate

1. Build the release program of `main` one time for each merge round. Copy it
   out of the target folder, for example to `"$TMPDIR/weavon-main"`.
2. Build the release program of the branch.
3. Run the comparison with a filter for the changed paths. Use the format name,
   for example `--filter markdown`. Use no filter when the change is in a
   shared crate.

   ```sh
   python3 tools/bench/run.py --program target/release/weavon \
       --compare "$TMPDIR/weavon-main" --filter markdown --runs 30 --max-runs 480 \
       --out "$TMPDIR/gate6-NAME.json"
   ```

4. Read the exit code.
   - Exit code 0 means that gate 6 passes.
   - Exit code 1 means that gate 6 fails.
   - Exit code 2 means that a run failed. Find the cause with the conformance
     harness.
   - Exit code 3 means that gate 6 is not decided. Record the result as "not decided". Do not run
     the tool again for this merge, except under a split of the allowance
     that you declared before the first invocation (see "More runs and the
     error allowance"). Gate 6 passes only with exit code 0.
5. One invocation with `--runs` and `--max-runs` is the whole gate measurement
   for one merge. Choose `--max-runs` before you start. Do not run a
   comparison again to remove a `slower` result. Keep each JSON file with the
   merge record.
6. A benchmark with the verdict `new` has no reference. Measure it with one
   program and keep the result as the first baseline of that benchmark.

## Limits

- **Load.** CPU time is more stable than wall time, but it is not constant. On
  a loaded machine, cache sharing and memory bandwidth change the CPU time.
  Under heavy load, a comparison needs hundreds of pairs before it can show
  that a slowdown is 5% or less (see "Measured behaviour of the rule").
- **Independent pairs.** The bounds assume that the pairs are independent and
  have the same distribution. When the load changes faster than one pair, this
  is not fully true, and the bounds can be too narrow.
- **Performance and efficiency cores.** macOS can run a process on an
  efficiency core, where the same work needs more CPU time. The tool cannot
  select the core type. The `taskpolicy -b` command keeps a process on the
  efficiency cores. Under this load, one comparison with it did not finish in
  3 minutes. The same comparison without it takes about 3 seconds. Thus the
  tool does not use it.
- **Short commands.** The startup benchmarks take 2 to 3 ms. The resolution of
  the CPU time is 1 microsecond, but the runs of one command spread over
  more than 1 ms.
- **Live comparison only.** The tool compares two programs in the same run. It
  does not compare a program with a stored JSON file, because the machine load
  is different at a different time. The files in `benchmarks/results/` are a
  record, not a gate input.
- **The slow wrapper.** `make_slow.py` adds a fixed CPU cost, not a cost in
  proportion to the work. The calibration uses medians of interleaved runs and
  refuses a calibration with a cost that is not positive. The real factor of a
  wrapper changes with the load. Use the wrapper to check the tool end to end.
  The unit tests check the detection of a proportional slowdown with resampled
  data from `main.json`.
- **Inputs.** The inputs are one generated document. They do not cover each
  reader and writer path. Add a series to `benchmarks.toml` when a new format
  needs a benchmark. Keep at most 6 files in `benchmarks/inputs/`.
- **Small differences.** The conversion time is a difference of two minimums.
  When the conversion is small, the noise can be larger than the conversion,
  and the value can be negative. Use the slope for small inputs.
- **Peak memory.** `ru_maxrss` is the peak resident memory. On macOS it
  includes shared libraries. The tool records it but does not compare it.

## Result file format

`tools/bench/suite.py` writes one JSON file per platform under
`benchmarks/results/<short-commit>-<platform>.json` (for example
`0ce1977-macos-arm64.json`, `0ce1977-linux-x86_64.json`, and
`0ce1977-windows-x86_64.json`). A committed result file must come from a
Benchmarks run on `main` or on a release tag. The GitHub Actions
workflow `.github/workflows/benchmarks.yml` runs the same command on macOS ARM64,
Linux x86_64, and Windows x86_64 on demand and for each release tag, verifying
every downloaded tool archive with a pinned SHA-256. Because pull requests merge
into `main` with a squash, recorded results for `main` follow a two-step flow:
after merging a change to `main` (or tagging a release), run the Benchmarks
workflow on `main`, then open a small follow-up pull request that adds the new
`main`-commit result files and removes any superseded branch-commit files.
`tools/bench/verify_results.py` enforces
`git merge-base --is-ancestor <commit> refs/remotes/origin/main`. A commit on
`main` stays on `main`, so a result file that passes on a pull request also
passes on `main` after the squash merge.

```sh
python3 tools/bench/suite.py --out benchmarks/results/<commit>-<platform>.json
python3 tools/bench/verify_results.py
```

Each result file uses `schema_version: 2` and `kind: "weavon-benchmark-result"`,
with these top-level keys:

| Key | Content |
| --- | --- |
| `schema_version`, `kind`, `measured_utc`, `platform_id` | Format version (`2`), file kind, UTC timestamp, and platform slug (`macos-arm64`, `linux-x86_64`). |
| `weavon` | `version`, 40-char Git `commit`, `short_commit`, `dirty`, build `profile`, `binary_bytes`, `binary_sha256`, and `shared_libs`. |
| `machine` | `os`, `os_family`, `arch`, `platform`, `cpu_model`, `core_count`, `memory_bytes`, `python`, `load_avg_start`, and `load_avg_end`. On macOS, `perflevels` lists each CPU level by name and logical CPU count when available. |
| `tools` | Exact `version`, `binary_bytes`, `sha256`, and `shared_libs` for each benchmarked binary (`weavon`, `pandoc`, `typst`, `tectonic`, `node`). |
| `settings` | Selected `suites`, run and warm-up counts, `interleaved: true`, `timeout_seconds`, and invoking `command`. |
| `workloads` | Ordered list covering `cold-start`, the <!-- fact:wall_count -->11<!-- /fact --> conversion workloads (`cm-json` through `docx-json`), the 3 five-engine PDF workloads (`pdf-cold-start`, `pdf-short-note`, `pdf-tech-report`), and the 3 WASM speed workloads (`wasm-instantiate`, `wasm-md-html`, `wasm-cm-html`). |
| `release_assets` | Release `tag`, `checksums_sha256`, and all <!-- fact:release_targets -->7<!-- /fact --> release targets with `archive_bytes`, `archive_sha256`, `binary_bytes`, and `binary_sha256`. |
| `wasm_bundles` | Raw bytes, `gzip -9` bytes, and `sha256` for `core-dist`, `pdf-dist-wasm`, and `core-dist-wasm`. |

Each `workloads[]` entry carries `id`, `suite`, `label`, `interleaved`, primary
`input` (`path`, `bytes`, `sha256`, or `null` for `--version` / instantiate), a
`tools` map, and `comparison` (`speedup_median`, `ratio_median`,
`paired_ratio_median`, `paired_ratio_spread`, `rss_ratio`, and `output_equal`).
Each `tools.<name>` entry records `tool`, exact `version`, repo-relative
`command`, `input`, `runs`, `warmup`, `samples_ms`, `median_ms`, `spread_ms`
(`min`, `p25`, `p75`, `p95`, `max`, `iqr`), `cpu_samples_ms` / `cpu_median_ms`
for CLI and PDF runs, `peak_memory_bytes`, `peak_memory_mib`,
`peak_memory_samples_bytes`, `peak_memory_method` (`wait4` on macOS, `gnu-time`
on Linux, `node-rss` for Node.js WASM), and `output_bytes` / `output_sha256`.
All summary values derive directly from their stored sample arrays, and
`tools/bench/verify_results.py` checks every field, median, spread, and input
SHA-256 against the repository.

### Suite inputs

The <!-- fact:wall_input_text -->1 MB<!-- /fact --> and <!-- fact:wall_input_docx -->106 KB<!-- /fact --> suite conversion inputs (`benchmarks/inputs/suite-1m.*` and
`benchmarks/inputs/suite-106k.docx`) are one synthetic document with repeated
parts (`Part 1: the pump station` through `Part N`), not a mixed real-world
corpus. They are deterministic with no random seed and are regenerated by
running:

```sh
python3 tools/bench/make_inputs.py --suite --oracle "$WEAVON_ORACLE_PANDOC" --weavon target/dist/weavon
```

The generator uses fixed repeat counts (`md=830`, `html=340`, `json=125`,
`tex=530`, `docx=330`) from `make_inputs.SECTION` and writes the six PDF engine
fixtures under `benchmarks/inputs/pdf/` from `tools/bench/pdf_engines.py`.
`tools/bench/test_suite.py` regenerates the inputs and compares their SHA-256
digests so silent edits fail CI.
