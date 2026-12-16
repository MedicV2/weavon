# Contributing to Weavon

We welcome bug reports, format fixes, performance work, documentation improvements, and new native workflows. Read [`ARCHITECTURE.md`](ARCHITECTURE.md) before making code changes so you see how the workspace crates fit together, and read [`AGENTS.md`](../AGENTS.md) if you use an AI coding tool.

## Provenance and licence rules

Weavon is dual-licensed under `MIT OR Apache-2.0`, while Pandoc is licensed under `GPL-2.0-or-later`. Because Weavon is an independent Rust implementation, no Pandoc code and no copyleft data may enter this repository.

- No person and no agent reads, translates, or copies Pandoc's Haskell source code, Pandoc test files, or copyleft data files to write Weavon code or tests. Local black-box runners (`tools/pandoc-testsuite/`, `crates/weavon-data/tests/check_csl.py`, and ignored crate parity tests under `WEAVON_PANDOC_SRC`) read a local Pandoc `test/` directory at run time to run those files as black-box inputs against Weavon and the oracle, and copy no text from those files into the repository.
- Verify behaviour as a black box against the <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> binary, the Pandoc manual, documented interfaces, and format specifications.
- Permissively licensed companion libraries (such as `pandoc-types`, `doclayout`, `doctemplates`, `commonmark-hs`, `citeproc`, `skylighting-core`, `tagsoup`, and `hslua`) may be studied and ported under the reuse rules below.
- The `weavon` binary never invokes Pandoc. Only `crates/weavon-harness`, `tools/`, and test suites run the Pandoc oracle (`$WEAVON_ORACLE_PANDOC`).
- Maintainers run `python3 -I tools/measure/licence_scan.py scan` before merging to check new code and data against the local hash index. The scan checks each commit after the merge base with `origin/main`, and also the text that all these commits add together. Exit 0 means that the scan ran and found no hit, exit 1 means a hit, and exit 2 means a tool error, for example a missing index. The hash index is in `$WEAVON_ENV/licence-index`, or in `env/licence-index` next to the main clone when `WEAVON_ENV` is not set. Because that hash index lives outside the repository on maintainer machines, external contributors can skip the licence scan locally and maintainers will run it during review.

## AI-assisted and AI-generated contributions

AI-assisted and AI-generated code is welcome in Weavon. Contributors using AI coding tools should read [`AGENTS.md`](../AGENTS.md) first for repository boundaries, coding rules, and verification expectations.

When you open a pull request that used an AI model, we prefer that you mention which model you used in the PR description.

There is no blanket ban on any model. We have a preference for certain models over others, but we do not ban any model because an excellent developer can write great code with an underwhelming model as well. Ultimately, every PR is judged on the code itself, including correctness, specification and oracle parity, safety and resource bounds, tests that fail before the fix and pass after, formatting, Clippy, rustdoc, and licence compliance.

Our preferred models by family are listed below.

- **Claude.** Claude Fable 5.2, Claude Opus 5.5.
- **GPT.** GPT 6.3 Astra, GPT 6.2 Sol.
- **Gemini.** Gemini 4 Neon.

## Pull request workflow

Keep pull requests small, focused, and easy to review.

- State the concrete problem in the PR description and link any relevant issue or row in [`ISSUES.md`](ISSUES.md).
- Include a regression test that fails before your fix and passes after it.
- Keep compatibility mode and native mode separate. Never change `--compat=pandoc` (or `pandoc` symlink) output without black-box verification against the <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> oracle. Native-only extensions use the `x_` prefix and stay off in compat mode.
- Run the formatting, test, lint, and documentation checks on every crate you touch before opening or updating a PR.

```sh
cargo fmt --all -- --check
cargo test -p CRATE
cargo clippy -p CRATE --all-targets -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p CRATE --no-deps
```

For workspace-wide verification, run `scripts/gate.sh` from the repository root.

### The gate

`scripts/gate.py` is the one gate for local runs, CI, releases and publishing. Each workflow step that checks the product calls it.

- `scripts/precheck.sh` runs each check that needs no build, also after a failure, and prints `SKIP` for the licence scan when you have no index.
- The `binding-locks` check of that profile runs `cargo metadata --locked --offline` on each `Cargo.lock` under `bindings/`. It fails when a lock file is stale. It prints `SKIP` and the `cargo fetch` command to run when a crate is not in your Cargo cache.
- The Python steps of that profile run with the oldest Python 3.11 or later on your `PATH`, because CI runs Python 3.12 or 3.13 and a newer Python can hide a fault. Each step prints the interpreter that it used. Set `WEAVON_PYTHON` to the path of an interpreter to use a different one. `scripts/gate.sh` reads the same variable.
- `scripts/gate.sh --profile quick` runs the fast checks before a commit: formatting, the workflow audit, the metadata checks, the single-source facts check, the wall-clock test scan, and Clippy on the crates that changed since `origin/main`. With one changed crate it took 6 minutes 46 seconds on an 8-core laptop at a load average of 25; Clippy took 6 minutes 20 seconds of that time.
- `scripts/gate.sh` runs the `local` profile, which has each check of CI that can run on your machine.
- `scripts/gate.sh --list` shows each check, its profiles, and the operating systems where it runs.

Each check reports `PASS`, `FAIL`, or `SKIP` with the reason. A skip is a failure in CI, in the `ci`, `release`, `publish`, `security` and `semver` profiles, and with `--require-tools`.

The pinned versions of `cargo-deny`, `cargo-audit` and `cargo-semver-checks` are `PINNED_TOOLS` in `scripts/gate.py`. Each `taiki-e/install-action` step installs only the pinned tools that the gate calls of its job use. To update a pin, change it in `PINNED_TOOLS` and in each `tool:` input that names the tool. The workflow audit fails until both agree.

The `cargo-semver-checks` check compares the public API of `weavon`, `weavon-ast`, `weavon-core` and `weavon-c` with their 0.3.0 release on crates.io. A breaking change fails the check. The `semver` job of `ci.yml` runs it beside the `check` job, and the `release` and `publish` profiles run it before a release.

A test does not assert on a wall-clock time, because a loaded machine makes it fail on correct code. Assert on a deterministic measure, for example a step count, and put a real time limit inside `if std::env::var_os("WEAVON_TIMING").is_some() { ... }`. The `wallclock-tests` check finds a time limit outside that block. `scripts/gate.sh --profile timing` runs `tools/timing_tests.py`. It sets `WEAVON_TIMING`, runs each guarded test one at a time, and runs a failed test 2 more times. A guarded test that does not run is a failure. The workflow `timing.yml` runs this profile on each push to `main` and once each day. It is not a required check.

`scripts/gate.sh --profile dashboard` checks `site/data/latest.json` with `tools/site/check_dashboard.py`. It also runs `tools/roundtrip/run.py` with `target/release/weavon`, or with `$WEAVON_BIN` when it is set. The check fails when a round-trip score is lower, or more conversions fail, than in `benchmarks/roundtrip/baseline.json`. The workflow `dashboard.yml` runs this profile each night. It is not a required check. The repository has fewer than 100 DOCX, ODT, and EPUB files, so `tools/roundtrip/corpus.py` adds synthetic documents to get 100 inputs for each format. The baseline and the output of `run.py` give the scores of the repository inputs and of the synthetic inputs apart. After a change that raises a score, write the new baseline with `python3 tools/roundtrip/run.py --weavon target/release/weavon --out benchmarks/roundtrip/baseline.json`.

On Linux with Nix, `scripts/gate.sh --check nix-sandbox-tests` runs `nix-build tools/nix`. That build takes Rust and the test tools from a pinned Nixpkgs, takes the crates from `Cargo.lock`, and runs `cargo test --workspace` in the Nix build sandbox, which has no `/usr/bin`. The workflow `nix.yml` runs this check only when a maintainer starts it. It is not a required check.

The macOS runners are the slowest part of CI. The macOS job of `ci.yml` starts only after the `check` job passes on the same commit, and a new push to a pull request cancels the older run of that pull request. Each commit of `main` gets its own run, so each merged commit has a macOS result. A pull request that changes only files in `docs/`, `site/` or `changelog.d/` does not run the Rust checks of the `platform` profile, because no Rust check reads these files. The `check` job still runs them on Linux. When no hosted runner takes a CI job, the workflow `ci-retry.yml` re-runs the failed jobs, at most 2 times. It does not re-run a job that failed for another reason or that a person or a newer push cancelled.

## Engineering standards

- **No `unsafe` code.** The workspace enforces `#![forbid(unsafe_code)]` across <!-- fact:crates_forbid_unsafe_of -->64 of 68<!-- /fact --> crates. The only audited exceptions override the lint to `deny` at foreign-function and ABI boundaries in `weavon-lua` (ADRs 11 and 19), `crates/weavon-c/src/lib.rs` (ADR 29), and `crates/weavon-wasm/src/abi.rs` (ADR 29), and at the global allocator in `crates/weavon-alloc/src/lib.rs` (ADR 40). Every exception carries a `SAFETY` comment.
- **Treat all input as untrusted.** Reachable input paths have no `unwrap()`, `expect()`, `panic!()`, `todo!()`, or `unimplemented!()`. Enforce `context.limits` (`max_nesting_depth`, `max_input_size`, `max_table_cells`, and the archive limits), the LaTeX macro expansion limit, the filter step limits, and the Lua sandbox caps (ADR 30).
- **Use `Context` and `Host` for system access.** Readers and writers never call `std::fs`, `std::env`, `std::time`, or `std::process` directly. This keeps `--sandbox`, `weavon-c`, `weavon-server`, and WebAssembly builds working from one codebase.
- **Document public items.** Every public type, function, and module needs rustdoc comments. Clippy and rustdoc run with `-D warnings`.

## Quality bar and merge gate

1. **No regressions.** `spec/baseline.json` lists every conformance unit that passes on `main`. No baseline unit may regress.
2. **Measured progress.** Compatibility fixes raise passing unit counts across the conformance harness and measurement suites (`tools/measure/measure.py`). Remaining differences from <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> go into [`ISSUES.md`](ISSUES.md).
3. **Tests that catch real defects.** Add unit tests and black-box conformance cases covering edge cases from the Pandoc manual and format specifications. For major subsystems, run mutation tests (`cargo mutants`) and coverage (`cargo llvm-cov`).
4. **No panics on hostile input.** Parsers and archive readers must handle malformed and adversarial input without panicking and keep fuzz targets under `crates/CRATE/fuzz/`.
5. **Code review and severity levels.** Major changes receive independent review. Critical, high, and medium findings are fixed before merge, and low findings are tracked in [`ISSUES.md`](ISSUES.md).
   - **Critical.** Memory unsafety, a crash, panic, stack overflow, or hang of more than 60 s on default input under 1 MB, lost document text on standard forms, or a licence violation.
   - **High.** A crash or stack overflow through library API limits, super-linear time or memory use (more than 5 s in a debug build on 100 KB), or wrong output or exit code on real documents.
   - **Medium.** Wrong output or structure on plausible author input, super-linear scaling, a wrong warning or error on common mistakes, or a missing licence notice.
   - **Low.** Differences that occur only on malformed or adversarial input with no text loss, details of error wording or position on broken input, or small documentation and style issues.
   - **Scope gaps.** Unimplemented features recorded accurately in [`ISSUES.md`](ISSUES.md) that cause no silent text loss.
6. **No slowdowns.** Benchmarks of changed paths should not regress more than 5% (`tools/bench/`).
7. **Clean build and licence check.** `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps`, and the maintainer licence scan (`python3 -I tools/measure/licence_scan.py scan`, exit 0) must all pass.

## Local environment

The harness and measurement tools read these optional environment variables.

| Variable | Content |
| --- | --- |
| `WEAVON_ORACLE_PANDOC` | The pinned <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> binary used as the black-box test oracle |
| `WEAVON_HARNESS_PATH` | The `PATH` that the conformance harness gives Weavon and the oracle on Unix. The default is the standard `PATH` of the system, as `getconf PATH` prints it. When that `PATH` has no `perl`, for example in a Nix build sandbox, the default is the `PATH` of the harness. |
| `WEAVON_PANDOC_SRC` | A local Pandoc source tree. `tools/pandoc-testsuite/` discovers and runs command, golden, and reader cases from `test/`, `crates/weavon-data/tests/check_csl.py` replays citation commands from `test/command/*.md` under `--upstream` and `--upstream-locales`, `crates/weavon-html/tools/classes.py` and `tools/measure/suites/defaults.py` read `MANUAL.txt` for candidate names, and ignored crate parity tests run fixtures from `test/` and `data/default.csl` against Weavon and the oracle. None of them copies Pandoc text into tracked files. |
| `WEAVON_CORPUS` | Directory for the downloaded real-document corpus |
| `WEAVON_ENV` | Directory for runs, indexes, the data pack, the cache, and temporary files. The default is the `env` folder next to the main clone, the same folder for each linked worktree. A tool that finds no such folder prints a line that names this variable. |
| `WEAVON_RUNS` | Directory for the run records of `tools/measure/` (defaults to a folder in `WEAVON_ENV`) |
| `WEAVON_CACHE` | Directory for cached oracle results of the measurement suites (defaults to `cache` in `WEAVON_ENV`) |
| `WEAVON_DATA_DIR` | The data pack that the tools give to Weavon and to the oracle (defaults to `datapack` in `WEAVON_ENV`) |
| `WEAVON_ENV_FILE` | A shell file that `init.sh` reads first, for example to set `CARGO_HOME`. Without it, `init.sh` reads `.local/env.sh` when that file exists. |

Set `GHCRTS="-M3g"` to cap the oracle heap. When Pandoc exits with `Heap exhausted` (exit code 251), the oracle hit its own limit and the result is not a Weavon failure. On macOS, run heavy or adversarial inputs through `tools/measure/bin/limit-run MAX_MB SECONDS COMMAND`. On a machine with limited memory, set `CARGO_BUILD_JOBS=2` and `RUST_TEST_THREADS=3`.

Two native commands help you test a build in real pipelines. `weavon init` writes a starter `weavon.yaml` with `web`, `pdf`, and `llm` profiles for testing native mode. `weavon setup pandoc` creates a `pandoc` link to `weavon` so scripts that call `pandoc` run Weavon in compat mode, and `weavon setup pandoc --undo` removes that link and puts back a `pandoc` that the link replaced. The conformance harness finds the oracle solely through `WEAVON_ORACLE_PANDOC` or `--oracle`, so a `pandoc` link on `PATH` never replaces the oracle.

## Reuse of open source

Do not build every component from scratch when permissive open-source code already solves the problem cleanly. The full policy, active ports and dependencies, and audited candidates are in [`PRIOR_ART.md`](PRIOR_ART.md).

Before reusing any external crate, library, or data file, complete these four steps.

1. Check the licence at the exact pinned release. It must be compatible with `MIT OR Apache-2.0`. Pandoc itself and `texmath` are GPL and are not permitted.
2. Add a row to [`PRIOR_ART.md`](PRIOR_ART.md).
3. Add a short decision record in [`ADR.md`](ADR.md) explaining the choice.
4. Add attribution to [`THIRD_PARTY_NOTICES.md`](../THIRD_PARTY_NOTICES.md) and store the full licence text under `third_party/licences/`.

Prefer a dependency on a pinned upstream release over copying source files. Vendor or port code only when Weavon needs custom behaviour, keep changes small and documented, and cover them with Weavon tests. Reused code goes through the same merge gate as code written in this repository.

## Maintainer and harness commands

Run each command from the repository root.

```sh
# Workspace gate (rustfmt, clippy, rustdoc, workspace tests, and conformance baseline).
scripts/gate.sh

# Maintainer merge gate (also refreshes spec/baseline.json, spec/capabilities.json, the site and the facts).
scripts/gate.sh --update-spec

# Conformance harness: record oracle results for new cases, then compare.
cargo run -q -p weavon-harness -- record
cargo build -p weavon-cli && cargo run -q -p weavon-harness -- run --baseline spec/baseline.json
cargo run -q -p weavon-harness -- show 'SUITE/FILE/CASE#UNIT'

# Add branch conformance units to the local baseline checked by `cargo test`.
target/debug/weavon-harness run --baseline target/harness/local-baseline.json --update-baseline

# Mutation testing on lines changed by your branch.
git diff main...HEAD > /tmp/branch.diff
cargo mutants --in-diff /tmp/branch.diff --package YOUR_CRATE \
    --test-package YOUR_CRATE --test-package weavon-cli --timeout 120

# Sampled mutation testing for a large new crate.
cargo mutants --package YOUR_CRATE --test-package YOUR_CRATE --test-package weavon-cli \
    --shard 1/20 --timeout 120

# Crate coverage summary.
cargo llvm-cov --package YOUR_CRATE --summary-only

# Fuzzing (15 minutes per target).
scripts/fuzz.sh crates/YOUR_CRATE TARGET 900
```

## Conformance cases

The case format is documented in [`../conformance/README.md`](../conformance/README.md). Group related cases in one TOML file, drawing edge cases from the Pandoc manual and black-box oracle runs. When the oracle's output surprises you, keep the case anyway because the oracle defines `--compat=pandoc` behaviour.

## Fuzz targets

Each crate keeps its fuzz targets in `crates/CRATE/fuzz/`. Follow the layout of `crates/weavon-ast/fuzz/` and add small starter inputs in `fuzz/seeds/TARGET/`. Because fuzz crates are not workspace members, add each new fuzz crate to the `exclude` list in the root `Cargo.toml`.

## Releases

Only maintainers make a release. A tag `vX.Y.Z` on `main` starts three workflows. `release.yml` builds the archives and the GitHub Release, `publish.yml` publishes the crates and the Python, Node.js, and VS Code packages, and `docker.yml` builds the container image.

1. Set the new version in the manifests. The `verify-version` job of `release.yml` and `publish.yml` stops when one of them is different from the tag.
   - `Cargo.toml` (`[workspace.package]` and each `weavon-*` line in `[workspace.dependencies]`)
   - `bindings/python/pyproject.toml` and `bindings/python/native/Cargo.toml`
   - `bindings/node/package.json` and `bindings/node/native/Cargo.toml`
   - `plugins/vscode/package.json`
2. Set the same version in the files that no job checks. These are `CITATION.cff`, the `WEAVON_VERSION` default in `Dockerfile`, and the `version` default in `action.yml`.
   Do not change `packaging/` or the release badge in `README.md`. They name the previous release until the new release exists.
3. Run `python3 tools/changelog/join.py --release X.Y.Z`. The tool writes the fragments of `changelog.d/` and the `[Unreleased]` lines of `CHANGELOG.md` as the section of the new version, and deletes the fragments. Then add the link reference for the version.
4. Run `python3 -B tools/site/build_site.py --update-facts` to update the fact spans of the documents, then run `python3 -B tools/site/build_site.py` to refresh the generated site files. Then run `python3 -B tools/site/build_site.py --check` to confirm every manifest, document, and site page agrees with the new version and facts.
   The benchmark numbers, their labels, and the benchmark data file in `site/data/` keep the version that the result files measured. That is the `weavon.version` of the result files, so it stays the previous release until step 6.
5. Run `scripts/gate.sh`. Then write the release notes in a file outside the repository, for example `../notes-vX.Y.Z.md`. The notes follow the text rules of [`changelog.d/README.md`](../changelog.d/README.md). Make an annotated tag with the notes as its message, check it, and push it. The GitHub Release gets its text from the tag message, and the release gate fails on a lightweight tag, which is a tag that `git tag` makes without `-a`.

   ```sh
   python3 -B scripts/gate.py --check release-notes --tag vX.Y.Z --notes-file ../notes-vX.Y.Z.md
   git tag -a vX.Y.Z -F ../notes-vX.Y.Z.md
   python3 -B scripts/gate.py --check release-notes --tag vX.Y.Z
   git push origin vX.Y.Z
   ```

6. When the GitHub Release exists, install its Linux packages on clean Debian stable, Ubuntu LTS and Fedora VMs. On each VM, download the `.deb` or `.rpm` file for the CPU of the VM and `packaging/linux/install-check.sh`, then run `sudo sh install-check.sh PACKAGE X.Y.Z`. The CI job `linux-packages` runs the same script in clean containers on the CI runner, not on clean VMs.
7. When the GitHub Release exists, put these changes in one commit:
   - the new result files of the `Benchmarks` workflow in `benchmarks/results/`
   - the output of `python3 packaging/update_manifests.py vX.Y.Z SHA256SUMS.txt`, run with the checksum file of the release, which updates `packaging/homebrew/weavon.rb` and `packaging/scoop/weavon.json`
   - `packaging/winget/` and `packaging/homebrew-core/weavon.rb`, updated by hand
   - the release badge in `README.md`, set to the new tag
   - the output of `build_site.py --update-facts` and `build_site.py`, run again after you add the result files

   When the measured version changes, `build_site.py` writes the data file of the new version and deletes the old one. Move the entry of the old file in `tools/repo-hygiene-baseline.json` to the new file name, and add `"moved_from"` with the old file name. The `weakened-checks` rule then compares the new entry with the count of the old one.

   The facts check compares the package-manager manifests and the release badge with the `release_assets` of the result files. That release and the measured version must each be the version in `Cargo.toml` or the release before it.

## Commits

Use conventional commit messages such as `feat(readers): add docx reader` or `fix(pdf): clamp table column widths`. Keep commit messages free of AI co-author trailers and tool attribution lines. Running `init.sh` installs a `commit-msg` hook that strips those trailers automatically when Git `core.hooksPath` is unset.

## Text style

Write documentation, comments, and diagnostics in plain, direct sentences using active voice. Avoid em dashes, en dashes, exclamation marks, and colons in the middle of a sentence. Add code comments only when explaining a reason or invariant that the code itself cannot show.
