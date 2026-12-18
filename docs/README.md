# Documentation index

This file lists the documentation of Weavon and explains how the repository is
laid out. For an overview of the project, read the [project README](../README.md)
first.

## Start here

| Document | Purpose |
| --- | --- |
| [Project README](../README.md) | Project overview, status, installation, and differences from Pandoc |
| [Native features guide](NATIVE_FEATURES.md) | User manual and examples for `x_charts`, `x_include`, `x_criticmarkup`, CSS Paged Media, Notion and Confluence importers, `weavon.yaml`, and native subcommands |
| [Citations](CITATIONS.md) | Built-in citation data, style and locale selection, and optional upstream CSL files |
| [HTTP and CGI server](SERVER.md) | `weavon server` and `pandoc-server` routes, limits, and production panic profiles |
| [MCP tools](MCP.md) | How to check a document and edit a block by address |
| [Integrations](INTEGRATIONS.md) | How to use Weavon with GitHub Actions, Homebrew, Scoop, Docker, pre-commit, editors, Quarto, Python, and Node.js |
| [Recipes](recipes/README.md) | Tested ways to do one job with `weavon`: a hot folder, device profiles, code tangle, an RSS digest, a finance workbook, writing tools, clipboard and calendar tools, printed sheets, and redacted disclosures |
| [Changelog](../CHANGELOG.md) | Changes by release |
| [Security policy](../SECURITY.md) | Vulnerability reporting, response times, and security boundaries |
| [Governance](../GOVERNANCE.md) | Roles, decisions, and maintainer rules |
| [`../AGENTS.md`](../AGENTS.md) | Rules, setup, checks, and repository map for AI coding tools and new contributors |

## Architecture and design

| Document | Purpose |
| --- | --- |
| [Architecture](ARCHITECTURE.md) | Conversion pipeline, all <!-- fact:crates -->68<!-- /fact --> workspace crates, shared interfaces, and reader and writer rules |
| [`ADR.md`](ADR.md) | Architecture decision records through ADR 41 |
| [`adr/`](adr/README.md) | Decision records for commands, locators, output stability, seams, planes, crate layers, layout input, storage modes, scope, the CSS licence, and errors |
| [`ISSUES.md`](ISSUES.md) | Known divergences from Pandoc, deliberate safety limits, and open findings |

## Verification, testing, and benchmarks

| Document | Purpose |
| --- | --- |
| [`CONTRIBUTING.md`](CONTRIBUTING.md) | Provenance and licence rules, AI contribution policy, engineering standards, merge gate requirements, finding severity levels, reuse rules, and verification commands |
| [`../conformance/README.md`](../conformance/README.md) | Differential conformance case format, file and ZIP snapshots, and harness commands |
| [`PANDOC_TESTSUITE.md`](PANDOC_TESTSUITE.md) | Running the external Pandoc test suite against Weavon |
| [`CORPUS.md`](CORPUS.md) | Real-world open-licence document corpus (`tools/corpus/`) |
| [`BENCHMARKS.md`](BENCHMARKS.md) | CPU and memory benchmarks against Pandoc (`tools/bench/`) |
| [`../tools/measure/suites/README.md`](../tools/measure/suites/README.md) | Adding and running pluggable measurement suites (`tools/measure/`) |
| [`../tools/casegen/README.md`](../tools/casegen/README.md) | Deterministic differential case generator (`tools/casegen/`) |
| [`../tools/pivot/README.md`](../tools/pivot/README.md) | 400-tree writer pivot set and writer measurement (`tools/pivot/`) |

## Licensing and provenance

| Document | Purpose |
| --- | --- |
| [`../THIRD_PARTY_NOTICES.md`](../THIRD_PARTY_NOTICES.md) | Attribution for reused code, dependencies, and data |
| [`PRIOR_ART.md`](PRIOR_ART.md) | Reuse policy, active open-source ports and dependencies, and audited candidates |
| [`PROVENANCE.md`](PROVENANCE.md) | Provenance FAQ for compliance and legal reviewers |
| [`DATA_FILES_LICENCES.md`](DATA_FILES_LICENCES.md) | Licence audit of every <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> data file (decisions D1 to D4) |

## Repository navigation

### Root files

| Path | Content |
| --- | --- |
| [`Cargo.toml`](../Cargo.toml) | Workspace manifest for the [<!-- fact:crates -->68<!-- /fact --> crates](ARCHITECTURE.md#workspace-crates) |
| [`install.sh`](../install.sh), [`install.ps1`](../install.ps1) | One-line installers for macOS and Linux, and for Windows. They download a GitHub Release and check its SHA-256 checksum. |
| [`init.sh`](../init.sh) | Installs the commit-msg hook, builds the workspace, and runs the tests and the baseline |
| [`action.yml`](../action.yml) | The GitHub Action that installs `weavon` on a Linux, macOS, or Windows runner and can also put a `pandoc` command on the PATH that runs Weavon |
| [`.pre-commit-hooks.yaml`](../.pre-commit-hooks.yaml) | Three pre-commit hooks that run `weavon lint`, `weavon fmt --check`, and `weavon fmt --write` with the `weavon` program on the PATH |
| [`deny.toml`](../deny.toml) | Dependency licence allow-list for `cargo-deny`. The release workflow checks licences with `cargo-about`. |
| [`LICENSE-MIT`](../LICENSE-MIT), [`LICENSE-APACHE`](../LICENSE-APACHE) | Dual licence (`MIT OR Apache-2.0`) |

### Top-level directories

| Directory | Content |
| --- | --- |
| [`crates/`](../crates/) | Weavon library, format support, command-line program, and test harness. [Architecture](ARCHITECTURE.md) lists each crate by family. |
| [`conformance/`](../conformance/README.md) | Differential test cases (`cases/`), oracle results (`expected/`), and test input files (`fixtures/`) |
| [`spec/`](../spec/) | <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> feature inventory and oracle SHA-256 (`inventory/`), the no-regression list `baseline.json`, `capabilities.json`, `corpus.json`, the size limits of the release binaries `size-budgets.json`, and the harness settings `normalizations.toml`, `unstable.json`, and `not-applicable.json`. `pandoc-testsuite.json`, `pandoc-testsuite-baseline.json`, and `commonmark-spec.json` are records of runs against <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->. |
| [`scripts/`](../scripts/) | `gate.py` (unified verification gate), `workflow_audit.py` and `workflow_yaml.py` (the audit of the workflows), `linux_packages.py` (the reader of the `.deb` and `.rpm` packages), `gate.sh`, the tests, `fuzz.sh`, `gen_inventory.py`, and the git `hooks/commit-msg` |
| [`bindings/`](../bindings/) | The Python package (`python/`) and the Node.js package (`node/`) |
| [`site/`](../site/) | The source and generated pages of [weavon.org](https://weavon.org/). `tools/site/build_site.py` writes the generated files. |
| [`assets/`](../assets/) | Logo and wordmark images |
| [`.claude/skills/verify/`](../.claude/skills/verify/SKILL.md) | End-to-end verification driver (`.claude/skills/verify/scripts/verify-weavon`) for the command line, the servers, the C ABI, and the bindings |
| [`plugins/`](../plugins/) | Editor plugins that run the `weavon` program. The next table lists them. |
| [`packaging/`](../packaging/) | Package manager manifests and the script that updates them. The table after the plugins lists them. |
| [`benchmarks/`](../benchmarks/) | Benchmark definitions, inputs, and recorded results |
| [`third_party/licences/`](../third_party/licences/) | Full upstream licence texts for all third-party material |
| [`tools/`](../tools/) | Measurement, verification, and data preparation tools for the whole workspace. The tools table below lists them. A tool for one crate is in `crates/CRATE/tools/`. |

### Editor plugins

| Plugin | Purpose |
| --- | --- |
| [`plugins/vscode/`](../plugins/vscode/README.md) | VS Code extension that converts the open document, exports a PDF with no TeX, shows lint findings in the Problems panel, formats Markdown, and writes a redline |
| [`plugins/weavon.nvim/`](../plugins/weavon.nvim/README.md) | Neovim plugin that converts the buffer, writes a PDF with no TeX, shows lint findings as native diagnostics, formats Markdown, and writes a redline |
| [`plugins/vim-weavon/`](../plugins/vim-weavon/README.md) | Vim plugin in traditional Vimscript that converts the buffer, writes a PDF with no TeX, shows lint findings as signs and quickfix entries, formats Markdown, and writes a redline |

### Packaging

| Path | Purpose |
| --- | --- |
| [`docker/`](../docker/sandbox/README.md) | Agent sandbox and GitHub Actions runner Dockerfiles |
| [`devcontainer-feature/`](../devcontainer-feature/weavon/README.md) | Install Weavon in a Linux development container |
| [`packaging/mcp/`](../packaging/mcp/README.md) | MCP Registry and Docker MCP Catalog manifests |
| [`skills/`](../skills/weavon/SKILL.md) | How an agent uses the CLI and MCP tools |
| [`packaging/homebrew/weavon.rb`](../packaging/homebrew/weavon.rb) | Homebrew formula for the `weavon/homebrew-tap` repository, with macOS and Linux archives for Arm and Intel |
| [`packaging/homebrew-core/weavon.rb`](../packaging/homebrew-core/weavon.rb) | Source-build Homebrew formula for submission to `homebrew-core` |
| [`packaging/scoop/weavon.json`](../packaging/scoop/weavon.json) | Scoop manifest for the 64-bit Windows archive |
| [`packaging/winget/`](../packaging/winget/) | WinGet manifests (`Weavon.Weavon`) for the 64-bit Windows archive |
| [`packaging/aur/PKGBUILD`](../packaging/aur/PKGBUILD) | Arch User Repository (AUR) package for the static musl binaries |
| [`packaging/linux/install-check.sh`](../packaging/linux/install-check.sh) | Installs a `.deb` package with `apt` or an `.rpm` package with `dnf` on a clean Debian, Ubuntu or Fedora system, then checks the package, `weavon --version` and one conversion |
| [`packaging/update_manifests.py`](../packaging/update_manifests.py) | Updates the Homebrew tap, Scoop, WinGet and AUR manifests. Use `--source-sha256` to update Homebrew core. |

### Tools

| Tool | Purpose |
| --- | --- |
| `tools/measure/` | Measurement runner (`measure.py`), measurement gate wrapper (`gate.py`, delegating to `scripts/gate.py`), copyleft shingle scanner (`licence_scan.py`), binary size ledger, limits, and size steps (`size_ledger.py`), the bytes of each section and crate of an executable or release archive (`size_breakdown.py`), dist build settings (`dist_build.py`), the size of two commits on one release target (`size_compare.py`, which `.github/workflows/size.yml` runs on each target), duplicated blob and static asset finder (`dup_blobs.py`), installer tests (`test_installers.py`), `bin/limit-run`, `metrics.toml`, `metrics.d/`, `suites/`, and tests |
| `tools/casegen/` | Seeded deterministic differential case generator (`ext-matrix`, `json-roundtrip`, `options-cli`) |
| `tools/pivot/` | 400-tree writer pivot set generator and writer compatibility runner |
| `tools/readers/` | Reader compatibility suite across all <!-- fact:compat_inputs -->52<!-- /fact --> Pandoc input formats |
| `tools/errors/` | Exit code and conversion log verification suite |
| `tools/ast/` | JSON and `native` AST round-trip verification suite |
| `tools/roundtrip/` | Round-trip scores of DOCX, ODT, EPUB, HTML, LaTeX, and Markdown through Markdown, against `benchmarks/roundtrip/baseline.json` |
| `tools/custom-writers/` | Lua custom writer probe suite (10 probes for each of the 400 pivot trees) |
| `tools/server/` | `pandoc-server` HTTP and CGI compatibility suite |
| `tools/compat/` | HTTP shims that answer the APIs of Gotenberg, the Apache Tika server, docling-serve, and the Unstructured API with Weavon, and their contract suites ([`README.md`](../tools/compat/README.md)) |
| `tools/extension-caps/` | Extension capability probes across all 1,719 `(direction, format, extension)` pairs |
| `tools/pandoc-testsuite/` | Runner for the external Pandoc test suite (`$WEAVON_PANDOC_SRC/test`) |
| `tools/corpus/` | Open-licence real-document corpus runner (`$WEAVON_CORPUS`) |
| `tools/commonmark-spec/` | External CommonMark 0.31.2 specification runner |
| `tools/bench/` | Performance benchmark runner that compares Weavon with Pandoc |
| `tools/validate/` | Converts the corpus of `inputs.txt` (`corpus.py`), runs veraPDF and EPUBCheck on the outputs (`verapdf_check.py`), and checks the rendered PDF pages for missing glyphs and changed pages (`visual_gate.py`). The `Validate` workflow runs it. |
| `tools/nix/` | Nix definition that runs `cargo test --workspace` in a Linux Nix build sandbox, which has no `/usr/bin`. The `nix-sandbox-tests` gate check and `.github/workflows/nix.yml` run it. |
| `tools/fonts/` | Advance-width comparison of each Office font with its open font ([`README.md`](../tools/fonts/README.md)) |
| `tools/harness-verdicts/` | Determinism checker that compares parallel harness runs |
| `tools/commonmark-cases/` | Generators for the CommonMark rule cases, the delimiter run matrix, and the oracle matrices, and a random differential run |
| `tools/asciidoc-grid/` | Judge of the inline marks of the native AsciiDoc writer, with Asciidoctor 2.0.26 as the judge (CI runs it) |
| `tools/math-parity/` | Writers of the golden files for the math parity tests |
| `tools/recipes/` | The scripts, Lua filters, and defaults files of the [recipes](recipes/README.md), the tests of each recipe (`tests/`), and the runner `run_recipes.py` that the `recipes` gate profile and `.github/workflows/recipes.yml` run |
| `tools/evals/` | The Office edit gate, the PDF edit gate, and the agent benchmark, which measure an editor and an agent ([`README.md`](../tools/evals/README.md)) |
| `tools/grounding/` | Citation previews, labelled PDFs, review queues, and chunk and table exports ([`README.md`](../tools/grounding/README.md)) |
| `tools/same_behaviour/` | The kit that `scripts/same-behaviour.sh` runs to prove that a commit keeps the behaviour of Weavon ([`README.md`](../tools/same_behaviour/README.md)) |
| `tools/mime-table/` | Writes the MIME table of `weavon-archive` (`crates/weavon-archive/data/mime.tsv`) from runs of the Pandoc oracle |
| `tools/web/` | [Local document toolkit](../tools/web/README.md) for the HTTP server and WebAssembly |
| `tools/site/` | Site generator (`build_site.py`, with `--check` for CI), the dashboard data check (`check_dashboard.py`), and the IndexNow notifier |
| `tools/fetch-csl-locales.sh` | Installs the optional upstream CSL style and locale files into a data directory |
| `tools/icc_gen.py` | Writes the small sRGB ICC profile that the PDF writer embeds |
| `tools/changelog/join.py` | Joins the fragments of `changelog.d/` into the `[Unreleased]` text of `CHANGELOG.md` (`--check` prints the text, `--release VERSION` writes the version section) |
| `tools/issues_tidy.py` | Moves closed rows of `ISSUES.md` to the closed table and sorts each table (`--check` only reports) |
| `tools/check_adrs.py` | Checks the index and the required sections of the decision records in `docs/adr/` |
| `tools/adr/check_crates.py` | Compares the crate rows and layers of `docs/adr/0006-crates.md` with `cargo metadata` |

### Commands

<!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> is only the test oracle, which means the tests compare the output
of Weavon with the output of Pandoc. Weavon itself never calls Pandoc.

```sh
# Unified local gate (all checks in scripts/gate.py --profile local)
scripts/gate.sh

# Measurement gate (delegates shared checks to scripts/gate.py and records oracle-backed metrics)
python3 tools/measure/gate.py --quick

# Run the differential conformance harness
cargo run -q -p weavon-harness -- run --baseline spec/baseline.json
cargo run -q -p weavon-harness -- show 'json/roundtrip/numbers#write:json'

# Run one measurement suite (harness, pandoc, corpus, readers, writers,
# defaults, errors, files, ast_roundtrip, lua, custom, server, extension_caps).
# A suite is a file in tools/measure/suites. The suite ast_roundtrip is `ast_roundtrip.py`.
python3 tools/measure/measure.py --suite harness
python3 tools/measure/measure.py --suite readers --filter html
```
