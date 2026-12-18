from __future__ import annotations

import hashlib
import io
import json
import os
import subprocess
import tarfile
import tempfile
import tomllib
import unittest
from pathlib import Path

FEATURE = Path(__file__).resolve().parent
ROOT = FEATURE.parents[1]
VERSION = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["version"]


class FeatureTests(unittest.TestCase):
    def test_feature_schema_and_version_option(self):
        data = json.loads((FEATURE / "devcontainer-feature.json").read_text())
        self.assertEqual(data["id"], FEATURE.name)
        self.assertRegex(data["id"], r"^[a-z][a-z0-9-]*$")
        self.assertRegex(data["version"], r"^\d+\.\d+\.\d+$")
        self.assertEqual(data["version"], VERSION)
        self.assertEqual(data["name"], "Weavon")
        self.assertEqual(set(data["options"]), {"version"})
        option = data["options"]["version"]
        self.assertEqual(option["type"], "string")
        self.assertEqual(option["default"], VERSION)
        for entry in (data, option):
            self.assertTrue(entry["description"].strip())
        self.assertTrue(os.access(FEATURE / "install.sh", os.X_OK))


class InstallTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.dest = self.root / "local bin"
        self.bin = self.dest / "weavon"
        self.env = {
            "PATH": f"{self.root}{os.pathsep}{os.environ['PATH']}",
            "WEAVON_INSTALL_DIR": str(self.dest),
            "WEAVON_RELEASE_DIR": str(self.root),
            "CPU": "x86_64", "GLIBC": "2.35",
        }
        for name, script in {
            "uname": 'case "$1" in -s) echo Linux;; -m) echo "$CPU";; esac',
            "getconf": '[ -n "$GLIBC" ] || exit 1\necho "glibc $GLIBC"',
            "curl": 'echo "unexpected network access" >&2\nexit 99',
        }.items():
            tool = self.root / name
            tool.write_text("#!/bin/sh\n" + script + "\n")
            tool.chmod(0o755)

    def release(self, arch="x86_64", libc="gnu", version=VERSION, reported=None):
        name = f"weavon-v{version}-{arch}-unknown-linux-{libc}"
        archive = self.root / f"v{version}" / f"{name}.tar.gz"
        archive.parent.mkdir(exist_ok=True)
        with tarfile.open(archive, "w:gz") as bundle:
            program = (f'#!/bin/sh\n[ "$1" = --version ] || exit 2\necho "weavon {reported or version} ({arch}-{libc})"\n'
                       'touch "$WEAVON_RELEASE_DIR/ran"\n').encode()
            info = tarfile.TarInfo(f"{name}/weavon")
            info.size = len(program)
            bundle.addfile(info, io.BytesIO(program))
        digest = hashlib.sha256(archive.read_bytes()).hexdigest()
        checksum = Path(f"{archive}.sha256")
        checksum.write_text(f"{digest}  {archive.name}\n")
        return archive, checksum, digest

    def install(self, success=True, **options):
        result = subprocess.run(["sh", str(FEATURE / "install.sh")], env=self.env | options,
                                capture_output=True, text=True, timeout=15)
        self.assertEqual(result.returncode == 0, success, result)
        self.assertFalse(list(self.dest.glob(".weavon.*")))
        if success:
            self.assertTrue(os.access(self.bin, os.X_OK))
            self.assertEqual(subprocess.check_output([self.bin, "--version"], env=self.env, text=True), result.stdout)
        else:
            self.assertNotIn("unexpected network access", result.stderr)
        return result

    def test_default_architectures_and_libc_selection(self):
        for cpu, arch, glibc, libc in [
            ("x86_64", "x86_64", "2.35", "gnu"), ("arm64", "aarch64", "2.39", "gnu"),
            ("aarch64", "aarch64", "", "musl"), ("amd64", "x86_64", "", "musl"),
            ("x86_64", "x86_64", "2.34", "musl"),
        ]:
            with self.subTest(cpu=cpu, glibc=glibc):
                self.release(arch, libc)
                output = self.install(CPU=cpu, GLIBC=glibc)
                self.assertIn(f"weavon {VERSION} ({arch}-{libc})", output.stdout)

    def test_version_override_and_offline_digest_pin(self):
        version = "1.2.3"
        _, checksum, digest = self.release(version=version)
        checksum.unlink()
        for tag in (version, f"v{version}"):
            self.assertIn(f"weavon {version}", self.install(VERSION=tag, WEAVON_SHA256=digest).stdout)

    def test_one_changed_byte_stops_before_execution_and_preserves_install(self):
        archive, _, _ = self.release()
        self.install()
        before = self.bin.read_bytes()
        (self.root / "ran").unlink()
        data = bytearray(archive.read_bytes())
        data[-1] ^= 1
        archive.write_bytes(data)
        self.assertIn("SHA-256", self.install(success=False).stderr)
        self.assertEqual(self.bin.read_bytes(), before)
        self.assertFalse((self.root / "ran").exists())

    def test_bad_pins_and_wrong_checksum_files_fail_closed(self):
        _, checksum, digest = self.release()
        self.install(success=False, WEAVON_SHA256="0" * 64)
        for malformed in ("", f"{digest}  other.tar.gz\n", "bad checksum\n"):
            checksum.write_text(malformed)
            self.install(success=False)
        checksum.unlink()
        self.install(success=False)
        self.assertFalse((self.root / "ran").exists())
        self.assertFalse(self.bin.exists())

    def test_wrong_version_is_not_installed(self):
        self.release(reported="9.8.7")
        self.assertIn("did not report", self.install(success=False).stderr)
        self.assertFalse(self.bin.exists())

    def test_rejects_unsupported_machine_and_invalid_tags(self):
        self.install(success=False, CPU="i686")
        for version in ("../current", "latest", "v", "1.2", "1.2.3\n4"):
            self.install(success=False, VERSION=version)
        self.assertFalse(self.bin.exists())
