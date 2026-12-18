from __future__ import annotations

import os
import subprocess
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import workflow_yaml  # noqa: E402

ROOT = Path(__file__).resolve().parent.parent
SCRIPT = ROOT / "scripts/fuzz.sh"
TABLE = ROOT / "scripts/fuzz-max-len.tsv"
WORKFLOW = ROOT / ".github/workflows/fuzz.yml"

FAKE_CARGO = '#!/bin/sh\necho "cargo $*" >> "$FUZZ_TEST_LOG"\n'
FAKE_RUSTC = '#!/bin/sh\necho "rustc $*" >> "$FUZZ_TEST_LOG"\necho "host: test-triple"\n'
FAKE_TARGET = """#!/bin/sh
echo "target $*" >> "$FUZZ_TEST_LOG"
case "$*" in
  *-merge=1*)
    merge_dest=""
    for arg in "$@"; do
      case "$arg" in
        -*) ;;
        *)
          merge_dest="$arg"
          break
          ;;
      esac
    done
    if [ -n "$merge_dest" ]; then
      printf 'merged' > "$merge_dest/minimized.bin"
    fi
    exit "${FUZZ_MERGE_EXIT:-0}"
    ;;
esac
exit "${FUZZ_TEST_EXIT:-0}"
"""


def read_table() -> dict[str, int]:
    rows = [line.split("\t") for line in TABLE.read_text(encoding="utf-8").splitlines() if line]
    return {target: int(length) for target, length in rows}


def largest_seed(crate_dir: str, target: str) -> int:
    seeds = (ROOT / crate_dir / "fuzz/seeds" / target).iterdir()
    return max(seed.stat().st_size for seed in seeds if not seed.name.startswith("._"))


def expected_max_len(seed_size: int) -> int:
    length = 4096
    while length < 4 * seed_size:
        length *= 2
    return length


def workflow_matrix() -> list[dict[str, str]]:
    document = workflow_yaml.loads(WORKFLOW.read_text(encoding="utf-8"))
    return document["jobs"]["fuzz"]["strategy"]["matrix"]["include"]


class FuzzScriptTests(unittest.TestCase):
    def run_script(
        self,
        target: str,
        toolchain: str | None = None,
        exit_code: int = 0,
        extra_args: list[str] | None = None,
        extra_env: dict[str, str] | None = None,
        use_cargo_target_dir: bool = False,
    ) -> tuple[subprocess.CompletedProcess, list[str], Path | None]:
        with tempfile.TemporaryDirectory(prefix="weavon-fuzz-test-") as tmp:
            base = Path(tmp)
            bin_dir = base / "bin"
            crate = base / "crate"
            if use_cargo_target_dir:
                target_root = base / "custom-target"
                binary = target_root / "test-triple/release" / target
            else:
                target_root = None
                binary = crate / "fuzz/target/test-triple/release" / target
            seeds = crate / "fuzz/seeds" / target
            for folder in (bin_dir, binary.parent, seeds):
                folder.mkdir(parents=True)
            (seeds / "a.bin").write_bytes(b"a")
            for path, text in ((bin_dir / "cargo", FAKE_CARGO), (bin_dir / "rustc", FAKE_RUSTC), (binary, FAKE_TARGET)):
                path.write_text(text, encoding="utf-8")
                path.chmod(0o755)
            log = base / "log"
            stripped = {
                "FUZZ_TOOLCHAIN",
                "CARGO_TARGET_DIR",
                "WEAVON_FUZZ_CORPUS_DIR",
                "WEAVON_FUZZ_ARTIFACT_DIR",
                "WEAVON_FUZZ_RSS_LIMIT_MB",
            }
            env = {key: value for key, value in os.environ.items() if key not in stripped}
            env.update(PATH=f"{bin_dir}{os.pathsep}{env['PATH']}", FUZZ_TEST_LOG=str(log), FUZZ_TEST_EXIT=str(exit_code))
            if toolchain is not None:
                env["FUZZ_TOOLCHAIN"] = toolchain
            if target_root is not None:
                env["CARGO_TARGET_DIR"] = str(target_root)
            if extra_env:
                env.update(extra_env)
            argv = ["sh", str(SCRIPT), *(extra_args or []), str(crate), target, "5"]
            run = subprocess.run(argv, env=env, capture_output=True, text=True)
            calls = log.read_text(encoding="utf-8").splitlines() if log.exists() else []
            corpus_has_merged = None
            if extra_args and "--corpus-dir" in extra_args:
                idx = extra_args.index("--corpus-dir")
                corpus_path = Path(extra_args[idx + 1])
                corpus_has_merged = corpus_path / "minimized.bin" if (corpus_path / "minimized.bin").is_file() else None
            elif extra_env and "WEAVON_FUZZ_CORPUS_DIR" in extra_env:
                corpus_path = Path(extra_env["WEAVON_FUZZ_CORPUS_DIR"])
                corpus_has_merged = corpus_path / "minimized.bin" if (corpus_path / "minimized.bin").is_file() else None
        return run, calls, corpus_has_merged

    def test_the_named_toolchain_builds_and_reports_the_host(self) -> None:
        run, calls, _ = self.run_script("pdf_read", toolchain="nightly-2026-11-08")
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertIn("cargo +nightly-2026-11-08 fuzz build pdf_read", calls)
        self.assertIn("rustc +nightly-2026-11-08 -vV", calls)

    def test_the_default_toolchain_is_nightly(self) -> None:
        run, calls, _ = self.run_script("pdf_read")
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertIn("cargo +nightly fuzz build pdf_read", calls)

    def test_a_crash_of_the_target_is_the_exit_code_of_the_script(self) -> None:
        run, _, _ = self.run_script("pdf_read", exit_code=77)
        self.assertEqual(run.returncode, 77)

    def test_the_length_limit_comes_from_the_table(self) -> None:
        _, calls, _ = self.run_script("docx_read")
        target_call = next(call for call in calls if call.startswith("target "))
        self.assertIn(f"-max_len={read_table()['docx_read']} ", target_call + " ")

    def test_a_target_without_a_row_gets_no_length_limit(self) -> None:
        _, calls, _ = self.run_script("json_read")
        target_call = next(call for call in calls if call.startswith("target "))
        self.assertNotIn("-max_len", target_call)

    def test_respects_cargo_target_dir(self) -> None:
        run, calls, _ = self.run_script("pdf_read", use_cargo_target_dir=True)
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertTrue(any(call.startswith("target ") for call in calls))

    def test_corpus_dir_flag_runs_merge_and_persists_minimized_corpus(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-corpus-flag-") as corpus_tmp:
            corpus = Path(corpus_tmp) / "pdf_read"
            run, calls, merged = self.run_script("pdf_read", extra_args=["--corpus-dir", str(corpus)])
            self.assertEqual(run.returncode, 0, run.stderr)
            target_calls = [call for call in calls if call.startswith("target ")]
            self.assertEqual(len(target_calls), 2, calls)
            self.assertIn("-max_total_time=5", target_calls[0])
            self.assertIn(str(corpus), target_calls[0])
            self.assertNotIn("-seed_inputs=", target_calls[0])
            self.assertIn("-merge=1", target_calls[1])
            self.assertIn(str(corpus), target_calls[1])
            self.assertIsNotNone(merged)
            self.assertTrue((corpus / "minimized.bin").is_file())
            self.assertEqual(list(Path(corpus_tmp).iterdir()), [corpus])

    def test_corpus_dir_env_var_runs_merge(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-corpus-env-") as corpus_tmp:
            corpus = Path(corpus_tmp) / "cos_parse"
            run, calls, merged = self.run_script("cos_parse", extra_env={"WEAVON_FUZZ_CORPUS_DIR": str(corpus)})
            self.assertEqual(run.returncode, 0, run.stderr)
            target_calls = [call for call in calls if call.startswith("target ")]
            self.assertEqual(len(target_calls), 2, calls)
            self.assertIn("-merge=1", target_calls[1])
            self.assertIsNotNone(merged)

    def test_crash_with_corpus_dir_skips_merge_and_preserves_existing_corpus(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-corpus-crash-") as corpus_tmp:
            corpus = Path(corpus_tmp) / "pdf_read"
            corpus.mkdir()
            existing = corpus / "keep.bin"
            existing.write_bytes(b"kept")
            run, calls, _ = self.run_script(
                "pdf_read",
                exit_code=77,
                extra_args=["--corpus-dir", str(corpus)],
            )
            self.assertEqual(run.returncode, 77)
            target_calls = [call for call in calls if call.startswith("target ")]
            self.assertEqual(len(target_calls), 1, calls)
            self.assertNotIn("-merge=1", target_calls[0])
            self.assertEqual(existing.read_bytes(), b"kept")
            self.assertEqual(list(Path(corpus_tmp).iterdir()), [corpus])


class FuzzWorkflowTests(unittest.TestCase):
    def test_the_workflow_runs_the_script_with_the_pinned_toolchain(self) -> None:
        document = workflow_yaml.loads(WORKFLOW.read_text(encoding="utf-8"))
        self.assertRegex(document["env"]["FUZZ_TOOLCHAIN"], r"^nightly-\d{4}-\d{2}-\d{2}$")
        steps = document["jobs"]["fuzz"]["steps"]
        fuzz = next(step for step in steps if step.get("name", "").startswith("Fuzz "))
        self.assertIn("scripts/fuzz.sh", fuzz["run"])
        self.assertNotIn("fuzz run", fuzz["run"])

    def test_each_target_of_the_matrix_has_one_row_in_the_table_and_the_table_has_no_other_row(self) -> None:
        targets = [entry["target"] for entry in workflow_matrix()]
        self.assertEqual(sorted(targets), sorted(read_table()))
        self.assertEqual(len(targets), len(set(targets)))

    def test_each_limit_is_four_times_the_largest_seed_rounded_up_to_a_power_of_two(self) -> None:
        table = read_table()
        for entry in workflow_matrix():
            target = entry["target"]
            size = largest_seed(entry["dir"], target)
            self.assertGreaterEqual(table[target], size, f"{target} has a seed that the limit cuts")
            self.assertEqual(
                table[target],
                expected_max_len(size),
                f"scripts/fuzz-max-len.tsv gives {table[target]} for {target}, and its largest seed has {size} bytes",
            )

    def test_each_matrix_target_is_declared_in_its_fuzz_manifest(self) -> None:
        for entry in workflow_matrix():
            manifest = ROOT / entry["dir"] / "fuzz/Cargo.toml"
            self.assertTrue(manifest.is_file(), f"missing {manifest}")
            data = tomllib.loads(manifest.read_text(encoding="utf-8"))
            bins = {item["name"] for item in data.get("bin", [])}
            self.assertIn(entry["target"], bins, f"{manifest} does not declare [[bin]] {entry['target']}")


if __name__ == "__main__":
    unittest.main()
