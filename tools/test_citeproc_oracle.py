import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
CRATE = ROOT / "crates/weavon-citeproc"
DECLARATION = Path("spec/inventory/oracle.json")


class CitationOracleTests(unittest.TestCase):
    def test_recorders_reject_another_program_before_writing(self):
        for script, args in [
            ("document_cases.py", [sys.executable]),
            ("wave10_engine.py", []),
            ("record_parse_errors.py", ["case.txt"]),
        ]:
            with self.subTest(script=script), tempfile.TemporaryDirectory() as tmp:
                replay = Path(tmp) / "tests/replay"
                replay.mkdir(parents=True)
                case = Path(tmp) / "case.txt"
                original = "id\t0\t<bad/>\tok\n"
                case.write_text(original, encoding="utf-8")
                result = subprocess.run(
                    [sys.executable, "-B", CRATE / "tools" / script, *args],
                    cwd=tmp, capture_output=True, text=True,
                    env={**os.environ, "WEAVON_ORACLE_PANDOC": sys.executable, "TMPDIR": tmp},
                )
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(str(DECLARATION), result.stderr)
                self.assertEqual(list(replay.iterdir()), [])
                self.assertEqual(case.read_text(encoding="utf-8"), original)

    def test_replays_name_the_declared_oracle(self):
        version = json.loads((ROOT / DECLARATION).read_text(encoding="utf-8"))["version"]
        for name in ("document.txt", "wave10-engine.txt", "parse-errors.txt"):
            with self.subTest(name=name):
                lines = (CRATE / "tests/replay" / name).read_text(encoding="utf-8").splitlines()
                self.assertEqual([line for line in lines if line.startswith("# Oracle:")],
                                 [f"# Oracle: {version}"])
