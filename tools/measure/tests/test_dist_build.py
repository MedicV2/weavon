import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[3]
sys.path[:0] = [str(ROOT / "tools/measure"), str(ROOT / "scripts")]
import dist_build
import workflow_yaml

LEDGER = ROOT / "tools/measure/size_ledger.py"
CALL = '$(python -B tools/measure/dist_build.py rustflags "$TARGET")'
OUTLINER = "-Cllvm-args=-enable-machine-outliner"
SIZE_FLAG = re.compile(r"-C(?:llvm-args|force-frame-pointers)=\S+")
BUILD_STEPS = {
    ".github/workflows/release.yml": "Build the stripped binary",
    ".github/workflows/benchmarks.yml": "Build stripped Weavon dist binary",
}


def to_bash_path(path: Path) -> str:
    text = path.as_posix()
    if os.name == "nt" and len(text) >= 2 and text[1] == ":":
        return f"/{text[0].lower()}{text[2:]}"
    return text


def stub(folder: Path, name: str, body: str) -> None:
    path = folder / name
    path.write_text("#!/bin/sh\n" + body, encoding="utf-8")
    path.chmod(0o755)


def write_fake_cargo(folder: Path, with_bytes: int, without_bytes: int) -> None:
    script = folder / "fake_cargo.py"
    script.write_text(
        "import os, sys\n"
        "from pathlib import Path\n"
        "args = sys.argv[1:]\n"
        "target = args[args.index('--target') + 1]\n"
        "out = Path(os.environ['CARGO_TARGET_DIR']) / target / 'dist'\n"
        "out.mkdir(parents=True, exist_ok=True)\n"
        f"n = {with_bytes} if {OUTLINER!r} in os.environ.get('RUSTFLAGS', '').split() else {without_bytes}\n"
        "(out / 'weavon').write_bytes(b'\\0' * n)\n",
        encoding="utf-8",
    )
    if os.name == "nt":
        (folder / "cargo.cmd").write_text(
            f'@"{sys.executable}" -B "{script}" %*\r\n',
            encoding="utf-8",
        )
    else:
        stub(folder, "cargo", f'exec "{sys.executable}" -B "{script}" "$@"\n')


def build_step(rel: str) -> tuple[str, list[str]]:
    """The `run:` script of the dist build step of `rel` and the targets of its matrix."""
    data = workflow_yaml.loads((ROOT / rel).read_text(encoding="utf-8"))
    for job in data["jobs"].values():
        for step in job.get("steps") or []:
            if step.get("name") == BUILD_STEPS[rel]:
                include = job["strategy"]["matrix"]["include"]
                return step["run"], [entry["target"] for entry in include]
    raise AssertionError(f"{rel} has no step {BUILD_STEPS[rel]!r}")


def measured_flags(target: str) -> list[str]:
    return SIZE_FLAG.findall(dist_build.build_env(ROOT, target, {})["RUSTFLAGS"])


class AppleLinker(unittest.TestCase):
    def test_fold_identical_functions_only_with_a_compatible_sdk(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            ld = Path(tmp) / "ld64.lld"
            ld.touch()
            sdk = Path(tmp) / "MacOSX26.5.sdk"
            sdk.mkdir()
            bad = subprocess.CompletedProcess([], 1)
            good = subprocess.CompletedProcess([], 0)
            with mock.patch.object(subprocess, "run", side_effect=[bad, good]) as run:
                flags = dist_build.apple_link_flags(ld, [sdk])
            self.assertEqual(flags, (
                f"-Clink-arg=-fuse-ld={ld}", "-Clink-arg=-Wl,--icf=all,-fixup_chains",
                "-Clink-arg=-isysroot", f"-Clink-arg={sdk}",
            ))
            self.assertNotIn("-isysroot", run.call_args_list[0].args[0])
            self.assertIn(str(sdk), run.call_args_list[1].args[0])
            with mock.patch.object(subprocess, "run", return_value=good):
                self.assertEqual(dist_build.apple_link_flags(ld, [sdk]), flags[:2])
            with mock.patch.object(subprocess, "run", return_value=bad):
                self.assertEqual(dist_build.apple_link_flags(ld, []), ())

    def test_apple_link_flags_apply_only_to_apple_silicon(self) -> None:
        target = "aarch64-apple-darwin"
        with (
            mock.patch.object(sys, "platform", "darwin"),
            mock.patch.object(shutil, "which", return_value="/usr/bin/cc"),
            mock.patch.object(dist_build, "host_triple", return_value=target),
            mock.patch.object(dist_build, "bundled_linkers", return_value=Path("/rust/bin")),
            mock.patch.object(dist_build, "apple_link_flags", return_value=("fold",)) as link,
            mock.patch.dict(os.environ, SDKROOT="/selected/sdk"),
        ):
            self.assertIn("fold", dist_build.rustflags(target))
            self.assertNotIn("fold", dist_build.rustflags(target, without="apple-silicon-icf"))
            for other in ("x86_64-apple-darwin", "aarch64-unknown-linux-gnu", "x86_64-pc-windows-msvc"):
                self.assertNotIn("fold", dist_build.rustflags(other))
            link.assert_called_once_with(Path("/rust/bin/ld64.lld"), [])


class PublishedBuildFlags(unittest.TestCase):
    """The release and benchmark builds pass the size flags of the build that CI measures."""

    def published_flags(self, run: str, target: str) -> list[str]:
        return self.published(run, target)[0]

    def published(self, run: str, target: str) -> tuple[list[str], str, str]:
        bash = shutil.which("bash")
        self.assertIsNotNone(bash, "bash must be available to run workflow build steps")
        assert bash is not None
        with tempfile.TemporaryDirectory(prefix="weavon-dist-flags-") as tmp:
            folder = Path(tmp)
            bin_dir = folder / "bin"
            bin_dir.mkdir()
            gcc_ld = folder / "sysroot/lib/rustlib/x86_64-unknown-linux-gnu/bin/gcc-ld"
            gcc_ld.mkdir(parents=True)
            stub(gcc_ld, "ld.lld", "exit 0\n")
            sysroot_posix = to_bash_path(folder / "sysroot")
            rustflags_posix = to_bash_path(folder / "rustflags")
            deployment_posix = to_bash_path(folder / "deployment")
            codesign_posix = to_bash_path(folder / "codesign")
            python_posix = to_bash_path(Path(sys.executable))
            stub(bin_dir, "rustc", f'[ "$1" = -vV ] && echo "host: x86_64-unknown-linux-gnu" || echo "{sysroot_posix}"\n')
            stub(bin_dir, "cargo", (
                f'printf "%s" "$RUSTFLAGS" > "{rustflags_posix}"\n'
                f'printf "%s" "${{MACOSX_DEPLOYMENT_TARGET:-}}" > "{deployment_posix}"\n'
                'mkdir -p "target/$TARGET/dist" && printf "#!/bin/sh\\n" > "target/$TARGET/dist/weavon"\n'
                'chmod +x "target/$TARGET/dist/weavon"\n'
            ))
            stub(bin_dir, "python", f'exec "{python_posix}" "$@"\n')
            stub(bin_dir, "codesign", f'printf "%s\\n" "$*" >> "{codesign_posix}"\n')
            work_measure = folder / "work/tools/measure"
            work_measure.mkdir(parents=True)
            for tool in ("dist_build.py", "sign_arm64.sh"):
                shutil.copy2(ROOT / "tools/measure" / tool, work_measure / tool)
            path_val = f"{to_bash_path(bin_dir)}:/usr/bin:/bin"
            env = {
                "PATH": path_val,
                "HOME": to_bash_path(folder),
                "TARGET": target,
                "EXE_EXT": "",
                "MSYS_NO_PATHCONV": "1",
            }
            if os.name == "nt":
                for key in ("SYSTEMROOT", "WINDIR", "TEMP", "TMP"):
                    if key in os.environ:
                        env[key] = os.environ[key]
            done = subprocess.run([bash, "-eo", "pipefail", "-c", run], cwd=folder / "work", env=env, capture_output=True, text=True)
            self.assertEqual(done.returncode, 0, done.stderr)
            flags = SIZE_FLAG.findall((folder / "rustflags").read_text(encoding="utf-8"))
            codesign = folder / "codesign"
            calls = codesign.read_text(encoding="utf-8") if codesign.exists() else ""
            return flags, (folder / "deployment").read_text(encoding="utf-8"), calls

    def test_each_published_target_gets_the_measured_size_flags(self) -> None:
        for rel in BUILD_STEPS:
            run, targets = build_step(rel)
            for target in targets:
                with self.subTest(workflow=rel, target=target):
                    self.assertEqual(self.published_flags(run, target), measured_flags(target))

    def test_each_published_target_gets_the_measured_deployment_target(self) -> None:
        for rel in BUILD_STEPS:
            run, targets = build_step(rel)
            for target in targets:
                with self.subTest(workflow=rel, target=target):
                    measured = dist_build.build_env(ROOT, target, {}).get("MACOSX_DEPLOYMENT_TARGET", "")
                    self.assertEqual(self.published(run, target)[1], measured)

    def test_only_the_apple_silicon_program_is_resigned_with_16_kib_pages(self) -> None:
        program = "target/aarch64-apple-darwin/dist/weavon"
        resign = f"--force --sign - --timestamp=none --pagesize 16384 {program}\n--verify --strict {program}\n"
        for rel in BUILD_STEPS:
            run, targets = build_step(rel)
            for target in targets:
                with self.subTest(workflow=rel, target=target):
                    expected = resign if target == "aarch64-apple-darwin" else ""
                    self.assertEqual(self.published(run, target)[2], expected)

    def test_merge_functions_only_on_measured_targets(self) -> None:
        flag = "-Cllvm-args=-enable-global-merge-func"
        for target in ("aarch64-apple-darwin", "x86_64-unknown-linux-gnu"):
            with self.subTest(target=target):
                self.assertIn(flag, measured_flags(target))
                self.assertNotIn(flag, dist_build.rustflags(target, without="merge-functions"))
        for target in ("x86_64-apple-darwin", "aarch64-unknown-linux-gnu", "x86_64-unknown-linux-musl",
                       "x86_64-pc-windows-msvc"):
            with self.subTest(target=target):
                self.assertNotIn(flag, measured_flags(target))

    def test_apple_silicon_keeps_two_inline_stores_per_copy(self) -> None:
        target = "aarch64-apple-darwin"
        flag = "-Cllvm-args=-max-store-memcpy=2"
        self.assertIn(flag, measured_flags(target))
        self.assertNotIn(flag, dist_build.rustflags(target, without="apple-silicon-copies"))
        self.assertNotIn(flag, measured_flags("aarch64-unknown-linux-gnu"))

    def test_linux_x86_64_gnu_keeps_short_sequences_inline_with_frame_pointers(self) -> None:
        flags = ("-Cforce-frame-pointers=yes", "-Cllvm-args=-outliner-benefit-threshold=12")
        _, targets = build_step(".github/workflows/release.yml")
        for target in targets:
            measured = measured_flags(target)
            without = dist_build.rustflags(target, without="linux-frame-pointers")
            for flag in flags:
                with self.subTest(target=target, flag=flag):
                    self.assertEqual(flag in measured, target == "x86_64-unknown-linux-gnu")
                    self.assertNotIn(flag, without)

    def test_the_x86_64_linux_release_turns_on_the_machine_outliner(self) -> None:
        run, _ = build_step(".github/workflows/release.yml")
        for target in ("x86_64-unknown-linux-gnu", "x86_64-unknown-linux-musl"):
            with self.subTest(target=target):
                self.assertIn(OUTLINER, self.published_flags(run, target))
                self.assertIn(OUTLINER, measured_flags(target))

    def test_planted_fault_release_build_without_the_size_flags(self) -> None:
        run, _ = build_step(".github/workflows/release.yml")
        self.assertIn(CALL, run)
        self.assertEqual(self.published_flags(run.replace(CALL, ""), "x86_64-unknown-linux-gnu"), [])


class Probe(unittest.TestCase):
    """`size_ledger.py --probe STEP` builds without and with STEP and reports the saving."""

    def probe(self, with_bytes: int, without_bytes: int, *args: str) -> subprocess.CompletedProcess:
        with tempfile.TemporaryDirectory(prefix="weavon-probe-") as tmp:
            folder = Path(tmp)
            bin_dir = folder / "bin"
            bin_dir.mkdir()
            write_fake_cargo(bin_dir, with_bytes, without_bytes)
            env = {**os.environ, "PATH": f"{bin_dir}{os.pathsep}{os.environ['PATH']}", "CARGO_TARGET_DIR": str(folder / "target")}
            return subprocess.run([sys.executable, "-B", str(LEDGER), *args], env=env, capture_output=True, text=True)

    def test_the_probe_prints_the_bytes_that_the_step_saves(self) -> None:
        done = self.probe(900, 1000, "--probe", "x86-64-linux-outliner", "--target", "x86_64-unknown-linux-gnu", "--json")
        self.assertEqual(done.returncode, 0, done.stderr)
        report = json.loads(done.stdout)
        self.assertEqual((report["without_bytes"], report["with_bytes"], report["saved_bytes"]), (1000, 900, 100))

    def test_planted_fault_a_step_that_saves_nothing_fails(self) -> None:
        done = self.probe(1000, 1000, "--probe", "x86-64-linux-outliner", "--target", "x86_64-unknown-linux-gnu", "--json")
        self.assertEqual(done.returncode, 1, done.stdout + done.stderr)
        self.assertEqual(json.loads(done.stdout)["saved_bytes"], 0)

    def test_a_step_of_another_target_is_refused(self) -> None:
        done = self.probe(900, 1000, "--probe", "aarch64-outliner", "--target", "x86_64-unknown-linux-gnu")
        self.assertEqual(done.returncode, 2)
        self.assertIn("does not apply to x86_64-unknown-linux-gnu", done.stderr)


if __name__ == "__main__":
    unittest.main()
