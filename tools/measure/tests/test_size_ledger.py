import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
sys.path[:0] = [str(ROOT / "tools/measure"), str(ROOT / "scripts")]
import release_checksums
import size_ledger
from test_size_breakdown import CODE, ELF, FAT_LTO_MAP, LD64_MAP, MACHO, fat_lto_program, macho

TOOL = ROOT / "tools/measure/size_ledger.py"
TARGET = "x86_64-unknown-linux-gnu"
WINDOWS = "x86_64-pc-windows-msvc"


def budgets(**changes) -> dict:
    raw = {
        "about": "test",
        "growth_limit": 16000,
        "goal_from": "0.3.2",
        "reference_from": "0.4.0",
        "reference_record": "none",
        "measured_record": "measured-release.json",
        "targets": {
            TARGET: {"budget": {"default": 40000, "next": 50000}, "goal": 30000, "reference": 20000},
            WINDOWS: {"budget": {"default": 40000, "next": 40000}, "goal": 30000, "reference": 20000},
        },
        "probes": {
            "trim": {"kind": "step", "about": "a saving", "bytes": {}},
            "extra": {"kind": "core", "about": "a cost", "bytes": {}},
        },
    }
    raw.update(changes)
    return raw


class Checkout:
    def __init__(self, version: str = "0.3.1", raw: dict | None = None):
        self._tmp = tempfile.TemporaryDirectory(prefix="weavon-size-ledger-")
        self.root = Path(self._tmp.name)
        (self.root / "spec").mkdir()
        (self.root / "Cargo.toml").write_text(f'[workspace.package]\nversion = "{version}"\n', encoding="utf-8")
        self.budgets = self.root / "spec/size-budgets.json"
        self.budgets.write_text(size_ledger.dump_budgets(raw or budgets()), encoding="utf-8")
        self.release({TARGET: 35000, WINDOWS: 32000})

    def release(self, sizes: dict[str, int]) -> None:
        assets = [{"target": target, "binary_bytes": size} for target, size in sizes.items()]
        record = {"release_assets": {"tag": "v-test", "targets": assets}}
        (self.root / "measured-release.json").write_text(json.dumps(record), encoding="utf-8")

    def binary(self, rel: str, size: int) -> Path:
        program = macho({"__TEXT": [("__text", 0x1000, 0x100, CODE)]}, [], size) if size >= 0x1100 else bytes(size)
        return self.write(rel, program)

    def write(self, rel: str, data: bytes) -> Path:
        path = self.root / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
        return path

    def run(self, *args: str) -> subprocess.CompletedProcess:
        return subprocess.run(
            [sys.executable, "-B", str(TOOL), "--root", str(self.root), *args], capture_output=True, text=True
        )

    def measured(self, target: str, base: int, candidate: int) -> None:
        folder = self.root / "measured"
        folder.mkdir(exist_ok=True)
        record = {"target": target, "base": {"bytes": base}, "candidate": {"bytes": candidate}}
        (folder / f"{target}.json").write_text(json.dumps(record), encoding="utf-8")

    def probe(self, name: str, *args: str) -> subprocess.CompletedProcess:
        return self.run("--probe", name, "--measurements", str(self.root / "measured"), *args)

    def private(self, probes: dict) -> Path:
        path = self.root / "private.json"
        path.write_text(json.dumps({"about": "test", "probes": probes}), encoding="utf-8")
        return path

    def check(self, size: int, *args: str) -> subprocess.CompletedProcess:
        return self.run(str(self.binary("head/weavon", size)), "--target", TARGET, *args)

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self._tmp.cleanup()


class RepositoryFile(unittest.TestCase):
    def test_the_file_parses_and_a_write_keeps_its_text(self):
        text = (ROOT / "spec/size-budgets.json").read_text(encoding="utf-8")
        raw = json.loads(text)
        size_ledger.parse_budgets(raw)
        self.assertEqual(size_ledger.dump_budgets(raw), text)

    def test_each_reference_size_is_the_size_of_the_release_asset(self):
        raw = json.loads((ROOT / "spec/size-budgets.json").read_text(encoding="utf-8"))
        record = json.loads((ROOT / raw["reference_record"]).read_text(encoding="utf-8"))
        assets = {a["target"]: a["binary_bytes"] for a in record["release_assets"]["targets"]}
        self.assertEqual({t: e["reference"] for t, e in raw["targets"].items()}, assets)

    def test_the_limits_cover_each_target_of_the_release_workflow(self):
        raw = json.loads((ROOT / "spec/size-budgets.json").read_text(encoding="utf-8"))
        released = release_checksums.release_targets(ROOT / ".github/workflows/release.yml")
        self.assertEqual(sorted(raw["targets"]), sorted(released))

    def test_the_measured_record_has_a_release_asset_of_each_target(self):
        raw = json.loads((ROOT / "spec/size-budgets.json").read_text(encoding="utf-8"))
        release = size_ledger.read_release(ROOT / raw["measured_record"])
        self.assertEqual(sorted(release.bytes), sorted(raw["targets"]))


class Limits(unittest.TestCase):
    def test_a_binary_above_its_budget_fails_and_at_its_budget_passes(self):
        with Checkout() as c:
            over = c.check(40001)
            self.assertEqual(over.returncode, 1, over.stdout)
            self.assertIn(f"FAIL: stripped size {40_001:,} B, budget {40_000:,} B", over.stderr)
            self.assertEqual(c.check(40000).returncode, 0)

    def test_the_next_feature_set_has_its_own_budget(self):
        with Checkout() as c:
            self.assertEqual(c.check(45000, "--features", "next").returncode, 0)
            self.assertEqual(c.check(45000).returncode, 1)

    def test_the_goal_applies_from_its_version(self):
        with Checkout("0.3.1") as c:
            self.assertEqual(c.check(35000).returncode, 0)
        with Checkout("0.3.2") as c:
            result = c.check(35000)
            self.assertEqual(result.returncode, 1)
            self.assertIn(f"goal under {30_000:,} B", result.stderr)
            self.assertEqual(c.check(30000).returncode, 1)
            self.assertEqual(c.check(29999).returncode, 0)

    def test_from_its_version_each_binary_is_under_its_reference_size(self):
        with Checkout("0.4.0") as c:
            result = c.check(25000)
            self.assertEqual(result.returncode, 1)
            self.assertIn(f"reference under {20_000:,} B", result.stderr)
            self.assertEqual(c.check(19999).returncode, 0)

    def test_a_target_with_no_limits_is_an_error(self):
        with Checkout() as c:
            result = c.run(str(c.binary("head/weavon", 1)), "--target", "riscv64gc-unknown-linux-gnu")
            self.assertEqual(result.returncode, 2)
            self.assertIn("no limits for riscv64gc-unknown-linux-gnu", result.stderr)

    def test_a_malformed_budgets_file_is_an_error(self):
        raw = budgets()
        raw["targets"][TARGET]["budget"] = {"default": 1}
        with Checkout(raw=raw) as c:
            result = c.check(1)
            self.assertEqual(result.returncode, 2)
            self.assertIn("feature sets default, next", result.stderr)


class Measure(unittest.TestCase):
    def test_the_size_is_the_size_of_the_file_that_ships(self):
        with Checkout() as c:
            tools = c.root / "tools"
            tools.mkdir()
            for name in ("strip", "codesign"):
                (tools / name).write_text('#!/bin/sh\nfor f; do :; done\nprintf 0123456789 >> "$f"\n', encoding="utf-8")
                (tools / name).chmod(0o755)
            binary = c.binary("head/weavon", 20000)
            env = {**os.environ, "PATH": f"{tools}{os.pathsep}{os.environ['PATH']}"}
            argv = [sys.executable, "-B", str(TOOL), "--root", str(c.root), str(binary), "--json"]
            result = subprocess.run(argv, capture_output=True, text=True, env=env)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(json.loads(result.stdout)["stripped_bytes"], 20000)
            self.assertEqual(binary.stat().st_size, 20000)

    def test_the_sections_are_the_bytes_of_each_section_in_the_file(self):
        with Checkout() as c:
            result = c.run(str(c.write("head/weavon", MACHO)), "--json")
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(json.loads(result.stdout)["sections"], {
                "__TEXT,__text": 1000, "__TEXT,__const": 300, "__TEXT,__unwind_info": 50, "__DATA,__data": 200,
                "__LINKEDIT,symbol_table": 64, "__LINKEDIT,string_table": 40, "__LINKEDIT,code_signature": 256,
            })

    def test_an_elf_file_has_its_sections(self):
        with Checkout() as c:
            result = c.run(str(c.write("head/weavon", ELF)), "--json")
            self.assertEqual(result.returncode, 0, result.stderr)
            sections = json.loads(result.stdout)["sections"]
            self.assertEqual((sections[".text"], sections[".rodata"]), (1000, 300))
            self.assertNotIn(".bss", sections)


class LinkerMap(unittest.TestCase):
    def test_a_map_gives_the_code_bytes_of_each_crate_and_a_missing_map_is_an_error(self):
        with Checkout() as c:
            binary = str(c.write("head/weavon", MACHO))
            result = c.run(binary, "--map", str(c.write("weavon.map", LD64_MAP.encode())), "--json")
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(json.loads(result.stdout)["map"]["crates"], {"weavon_core": 400, "core": 300, "mlua_sys": 200})
            missing = c.run(binary, "--map", str(c.root / "absent.map"))
            self.assertEqual(missing.returncode, 2)
            self.assertIn("absent.map", missing.stderr)

    def test_a_map_of_a_different_build_is_an_error(self):
        with Checkout() as c:
            other = LD64_MAP.replace("0x000003E8\t__TEXT\t__text", "0x000003E0\t__TEXT\t__text")
            result = c.run(str(c.write("head/weavon", MACHO)), "--map", str(c.write("weavon.map", other.encode())))
            self.assertEqual(result.returncode, 2)
            self.assertIn("The map is of a different build", result.stderr)


FAKE_CARGO = """#!/bin/sh
printf '%s\\n' "$@" > "$FAKE_CARGO_ARGS"
for arg; do last=$arg; done
cp "$FAKE_MAP" "${last#link-arg=-Wl,-map,}"
mkdir -p "$CARGO_TARGET_DIR/aarch64-apple-darwin/dist"
cp "$FAKE_PROGRAM" "$CARGO_TARGET_DIR/aarch64-apple-darwin/dist/weavon"
"""


class Attribute(unittest.TestCase):
    def attribute(self, c: Checkout, *args: str) -> subprocess.CompletedProcess:
        tools = c.root / "tools"
        tools.mkdir()
        (tools / "cargo").write_text(FAKE_CARGO, encoding="utf-8")
        (tools / "cargo").chmod(0o755)
        (tools / "codesign").write_text(
            '#!/bin/sh\nprintf "%s\\n" "$*" >> "$FAKE_SIGNATURES"\n', encoding="utf-8",
        )
        (tools / "codesign").chmod(0o755)
        env = {
            **os.environ,
            "PATH": f"{tools}{os.pathsep}{os.environ['PATH']}",
            "CARGO_TARGET_DIR": str(c.root / "cargo-target"),
            "FAKE_CARGO_ARGS": str(c.root / "cargo-args"),
            "FAKE_SIGNATURES": str(c.root / "signatures"),
            "FAKE_PROGRAM": str(c.write("program", fat_lto_program())),
            "FAKE_MAP": str(c.write("program.map", FAT_LTO_MAP.encode())),
        }
        argv = [sys.executable, "-B", str(TOOL), "--root", str(c.root), "--attribute", str(c.root / "out"), *args]
        return subprocess.run(argv, capture_output=True, text=True, env=env)

    def test_the_dist_build_writes_a_map_and_each_section_gets_its_crates(self):
        limits = {"budget": {"default": 40000, "next": 50000}, "goal": 30000, "reference": 20000}
        with Checkout(raw=budgets(targets={"aarch64-apple-darwin": limits})) as c:
            result = self.attribute(c, "--target", "aarch64-apple-darwin", "--features", "next", "--json")
            self.assertEqual(result.returncode, 0, result.stderr)
            out = c.root / "out"
            self.assertEqual((c.root / "cargo-args").read_text().splitlines(), [
                "rustc", "--locked", "--profile", "dist", "--target", "aarch64-apple-darwin", "-p", "weavon-cli",
                "--bin", "weavon", "--features", "next", "--", "-C", f"link-arg=-Wl,-map,{out / 'weavon.map'}",
            ])
            program = c.root / "cargo-target/aarch64-apple-darwin/dist/weavon"
            self.assertEqual((c.root / "signatures").read_text().splitlines(), [
                f"--force --sign - --timestamp=none --pagesize 16384 {program}",
                f"--verify --strict {program}",
            ])
            self.assertEqual((out / "weavon").read_bytes(), fat_lto_program())
            self.assertEqual((out / "weavon.map").read_text(), FAT_LTO_MAP)
            sections = json.loads(result.stdout)["map"]["sections"]
            self.assertEqual(sections["__TEXT,__const"]["crates"], {"weavon_core": 32, "other": 16, "weavon_pdf": 16})

    def test_a_windows_target_is_an_error_before_the_build(self):
        with Checkout() as c:
            result = self.attribute(c, "--target", WINDOWS)
            self.assertEqual(result.returncode, 2)
            self.assertIn(f"no linker map of {WINDOWS}", result.stderr)
            self.assertFalse((c.root / "cargo-args").exists())


class Growth(unittest.TestCase):
    def test_a_17_kb_blob_over_the_base_fails_and_16_kb_passes(self):
        with Checkout() as c:
            base = c.binary("base/weavon", 20000)
            result = c.check(37000, "--base-binary", str(base))
            self.assertEqual(result.returncode, 1)
            self.assertIn(f"FAIL: growth {17_000:+,} B over the base ({20_000:,} B), limit {16_000:+,} B", result.stderr)
            self.assertEqual(c.check(36000, "--base-binary", str(base)).returncode, 0)

    def test_a_saving_above_the_growth_limit_must_lower_the_budget(self):
        with Checkout() as c:
            base = c.binary("base/weavon", 39000)
            result = c.check(20000, "--base-binary", str(base))
            self.assertEqual(result.returncode, 1)
            self.assertIn(f"Set targets.{TARGET}.budget.default in spec/size-budgets.json to {36_000:,} B or less", result.stderr)
            self.assertEqual(c.check(30000, "--base-binary", str(base)).returncode, 0)
        raw = budgets()
        raw["targets"][TARGET]["budget"]["default"] = 36000
        with Checkout(raw=raw) as c:
            base = c.binary("base/weavon", 39000)
            self.assertEqual(c.check(20000, "--base-binary", str(base)).returncode, 0)

    def test_a_missing_base_binary_is_an_error(self):
        with Checkout() as c:
            result = c.check(1, "--base-binary", str(c.root / "absent"))
            self.assertEqual(result.returncode, 2)
            self.assertIn("binary not found", result.stderr)


class Probes(unittest.TestCase):
    def test_a_probe_with_no_entry_fails(self):
        with Checkout() as c:
            result = c.probe("absent")
            self.assertEqual(result.returncode, 1)
            self.assertIn("no probe 'absent'", result.stderr)

    def test_a_probe_prints_and_records_the_bytes_of_each_target(self):
        with Checkout() as c:
            c.measured(TARGET, 3000, 2500)
            c.measured(WINDOWS, 4000, 4100)
            result = c.probe("trim", "--write")
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn(f"trim {TARGET}: base {3_000:,} B, candidate {2_500:,} B, -500 B", result.stdout)
            written = c.budgets.read_text(encoding="utf-8")
            self.assertEqual(json.loads(written)["probes"]["trim"]["bytes"], {TARGET: -500, WINDOWS: 100})
            self.assertEqual(c.probe("trim", "--write").returncode, 0)
            self.assertEqual(c.budgets.read_text(encoding="utf-8"), written)

    def test_a_target_with_no_record_fails_and_keeps_the_numbers_of_the_others(self):
        raw = budgets()
        raw["probes"]["extra"]["bytes"] = {WINDOWS: 7}
        with Checkout(raw=raw) as c:
            c.measured(TARGET, 1000, 1900)
            result = c.probe("extra", "--write")
            self.assertEqual(result.returncode, 1)
            self.assertIn(f"extra {WINDOWS}: not measured", result.stdout)
            self.assertEqual(json.loads(c.budgets.read_text())["probes"]["extra"]["bytes"], {TARGET: 900, WINDOWS: 7})

    def test_the_record_of_another_target_is_an_error(self):
        with Checkout() as c:
            c.measured(TARGET, 1000, 900)
            (c.root / "measured" / f"{TARGET}.json").rename(c.root / "measured" / f"{WINDOWS}.json")
            result = c.probe("trim")
            self.assertEqual(result.returncode, 2)
            self.assertIn(f"is the record of {TARGET}", result.stderr)


class PrivateProbes(unittest.TestCase):
    def test_a_private_probe_records_its_numbers_in_its_own_file(self):
        with Checkout() as c:
            private = c.private({"secret": {"kind": "core", "about": "a cost", "bytes": {}}})
            public = c.budgets.read_text(encoding="utf-8")
            c.measured(TARGET, 1000, 1300)
            c.measured(WINDOWS, 1000, 1200)
            result = c.probe("secret", "--probes", str(private), "--write")
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(json.loads(private.read_text())["probes"]["secret"]["bytes"], {TARGET: 300, WINDOWS: 200})
            self.assertEqual(c.budgets.read_text(encoding="utf-8"), public)

    def test_a_private_probe_is_unknown_without_its_file(self):
        with Checkout() as c:
            c.private({"secret": {"kind": "core", "about": "a cost", "bytes": {}}})
            self.assertEqual(c.probe("secret").returncode, 1)

    def test_a_private_probe_with_the_name_of_a_public_probe_is_an_error(self):
        with Checkout() as c:
            private = c.private({"trim": {"kind": "step", "about": "again", "bytes": {}}})
            result = c.run("--check", "--probes", str(private))
            self.assertEqual(result.returncode, 2)
            self.assertIn("repeats probes of spec/size-budgets.json: trim", result.stderr)

    def test_check_counts_the_private_probes(self):
        raw = budgets()
        for probe in raw["probes"].values():
            probe["bytes"] = {TARGET: 0, WINDOWS: 0}
        with Checkout(raw=raw) as c:
            private = c.private({"secret": {"kind": "core", "about": "a cost", "bytes": {TARGET: 900}}})
            self.assertEqual(c.run("--check").returncode, 0)
            result = c.run("--check", "--probes", str(private))
            self.assertEqual(result.returncode, 1)
            self.assertIn(f"secret (core): no number for {WINDOWS}", result.stdout)
            self.assertIn(f"{TARGET}: v-test {35_000:,} B, steps {0:+,} B, core {900:+,} B", result.stdout)


class Check(unittest.TestCase):
    def test_check_fails_for_each_probe_with_no_number(self):
        raw = budgets()
        raw["probes"]["trim"]["bytes"] = {TARGET: -500, WINDOWS: -400}
        raw["probes"]["extra"]["bytes"] = {TARGET: 900}
        with Checkout(raw=raw) as c:
            result = c.run("--check")
            self.assertEqual(result.returncode, 1)
            self.assertIn(f"extra (core): no number for {WINDOWS}", result.stdout)
            self.assertNotIn("trim (step)", result.stdout)
            self.assertIn(
                f"{TARGET}: v-test {35_000:,} B, steps {-500:+,} B, core {900:+,} B, after {35_400:,} B, "
                f"goal under {30_000:,} B ({5_400:+,} B)",
                result.stdout,
            )

    def test_check_passes_when_each_probe_has_each_number(self):
        raw = budgets()
        for probe in raw["probes"].values():
            probe["bytes"] = {TARGET: 0, WINDOWS: 0}
        with Checkout(raw=raw) as c:
            result = c.run("--check")
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn("PASS: each of 2 probes has a measured number on each target", result.stdout)

    def test_check_fails_without_a_measured_size_of_each_target(self):
        with Checkout() as c:
            c.release({TARGET: 35000})
            result = c.run("--check")
            self.assertEqual(result.returncode, 2)
            self.assertIn(f"has no release asset of {WINDOWS}", result.stderr)
            (c.root / "measured-release.json").unlink()
            result = c.run("--check")
            self.assertEqual(result.returncode, 2)
            self.assertIn("measured-release.json", result.stderr)


if __name__ == "__main__":
    unittest.main()
