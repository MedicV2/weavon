# Same-behaviour kit

The kit proves that a commit keeps the behaviour of Weavon. Run it before you push a cleanup commit.

```sh
scripts/same-behaviour.sh BASE HEAD [--parts LIST] [--crates LIST]
```

`BASE` and `HEAD` are Git references. The kit builds each commit in a worktree of its own folder (see Disk use). It uses the tools of the checkout that holds the script, so `BASE` can be a commit that has no kit.

The last line is `same-behaviour: 0 differences` and the exit code is 0 when the two commits behave the same. Else the kit prints each difference and the exit code is 1. The exit code is 2 when a part cannot run, for example when a build fails.

## Disk use

The kit folder is `$SAME_BEHAVIOUR_DIR`, or `~/.cache/weavon-same-behaviour` when the variable is not set. It holds one worktree for each side and a lock. The target folder is `$SAME_BEHAVIOUR_TARGET`, or `$TMPDIR/same-behaviour-target`. It holds the build output that both sides share. A worktree has thousands of small files and the target folder has a few large files, so put the kit folder on a disk with a small block size. The next run uses both folders again, so a run after the first one rebuilds only what changed. The kit builds with `debug = 0` in the `dev` and `test` profiles to keep the output small.

Each run makes a folder `run-*` in the kit folder. The program copies, the reports and every temporary file go there. The kit deletes it when the run ends, also when the run fails. A run that something killed leaves its folder, and the next run deletes it. One kit run at a time uses the kit folder. A second run waits for the first.

At the start of a run, after it holds the lock, the kit measures the target folder. When it uses more than `TARGET_LIMIT_BYTES` in `sides.py` (20 GiB), the kit cannot tell which output the run needs, so it deletes the whole folder, prints one line that says so, and builds again. A run that waits for the lock deletes nothing. A full run on one commit leaves 9.25 GiB (measured on 2026-12-09). Two commits need at most twice that, so 20 GiB is above the size of one clean pair.

At the end the kit prints the space that each folder uses. Run `scripts/same-behaviour.sh --clean` to delete the worktrees and the target folder. It waits for a run that holds the lock, keeps the lock file, and prints the space that it freed.

## Parts

`--parts` takes a comma-separated list. The default is all parts.

| Part | What the kit compares | Build |
| --- | --- | --- |
| `tests` | The passed, failed and ignored counts of each test target. `cargo test --no-fail-fast` runs for `--workspace`, or for each crate of `--crates`. | debug |
| `conformance` | The result of each unit of `weavon-harness run`. | debug |
| `bytes` | The exit code, the standard error output and the output bytes of each conversion. The inputs are `conformance/fixtures/files` and the documents of `$WEAVON_CORPUS`. The targets are `json`, `html`, `markdown`, `docx`, `epub`, `odt` and `pdf`, with `SOURCE_DATE_EPOCH=1700000000`. No conversion reaches the network (see Network). | debug |
| `api` | The public items of each published library crate, from the rustdoc JSON that the pinned toolchain writes with `RUSTC_BOOTSTRAP=1`. The kit ignores item numbers and files, so a move into a private child module with a `pub use` is no difference. | `cargo doc` |
| `size` | The sum of the section sizes that `tools/measure/size_ledger.py` reads from the headers of the `dist` program. The size of the file is not enough, because the segments are padded to the page size. A growth above `TOLERANCE_BYTES` in `part_size.py` is a difference. A smaller program is not. When the ledger gives no section, the part uses the `stripped_bytes` of the ledger. | `dist` |
| `speed` | The verdict of `tools/bench/run.py` after 2 warm-up rounds and 10 paired rounds. A `slower`, `lost-support` or `error` verdict is a difference. An `inconclusive` verdict is not. | `dist` |

`--crates` limits `tests` and `api`. A `tests` run without `--crates` is a full workspace run, so take the full-run lock first.

## Network

A corpus document can name a remote image. The `docx`, `epub`, `odt` and `pdf` writers fetch it, and a slow server adds a warning line to the standard error output. The same commit then gives two results.

The `bytes` part sets `WEAVON_OFFLINE=1` for each conversion, so the program fetches nothing. The program fetches through `curl`. Each conversion has a `curl` first on the `PATH` that records its call and fails. When a program calls it, the offline block does not work. The kit then stops with exit code 2 and names the case, the program and the URL. It does not compare that case.

## Time limits and signals

Each child process of the kit runs as the leader of its own process group. A limit that ends, or a signal (`SIGTERM`, `SIGHUP` or `SIGINT`), makes the kit stop the whole group with `SIGKILL`, so no test binary or program stays behind. The kit then prints a message and exits with code 2. It never reports a match after a limit. The lock of the kit is a `flock`, so the system releases it when the kit ends. A `SIGKILL` of the kit itself cannot be caught, so stop the process group of the kit instead.

| Child process | Limit |
| --- | --- |
| One test binary of the `tests` part (`TEST_BINARY_SECONDS`) | 1800 s |
| `cargo` before the first test binary, and each other command that runs in a side (`COMMAND_SECONDS`) | 3600 s |
| One conversion of the `bytes` part (`TIMEOUT_SECONDS`) | 120 s |
| `size_ledger.py` (`LEDGER_SECONDS`) | 600 s |

The message of a test binary names the binary and each test that runs without a result. Rust prints `has been running for over 60 seconds` for such a test.

## Notes

- When `BASE` and `HEAD` name the same commit, the kit builds once and each part compares the commit with itself. This checks that the kit works. It proves nothing about a change.
- The kit compares two commits. It does not see changes that are not committed.
- The `size` and `speed` parts need two `dist` builds. Run them at the end of a step, not after each commit.

## Tests

```sh
python3 -m unittest discover tools/same_behaviour
```

Each test plants one fault and checks that the part reports it. The faults are a changed output byte, a removed `pub` item, a small growth of the program, a slow program, a failing test and a program that tries the network. Other tests plant a test binary, a conversion and a command that never end, and a signal. The `api` tests that use a real crate need `cargo` and skip without it.
