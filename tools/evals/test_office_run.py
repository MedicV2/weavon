from __future__ import annotations

import contextlib
import io
import json
import sys
import tempfile
import unittest
from pathlib import Path

import office_edit_corpus

FAKE_WEAVON = """#!{python}
import json, shutil, sys
from pathlib import Path

args = sys.argv[1:]
with open({log!r}, "a", encoding="utf-8") as log:
    log.write(json.dumps([args, json.load(sys.stdin)]) + "\\n")
output = Path(args[args.index("-o") + 1])
if output.name == "office-0003.docx":
    sys.exit("E_NOT_FOUND: planted refusal")
if output.exists():
    sys.exit(f"{{output}} exists")
shutil.copyfile(Path({reference!r}) / output.name, output)
"""


def quiet(function, *args):
    stream = io.StringIO()
    with contextlib.redirect_stdout(stream):
        code = function(*args)
    return code, stream.getvalue()


class RunTest(unittest.TestCase):
    def test_run_gives_each_case_to_the_editor_and_verifies_each_output(self) -> None:
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            corpus, reference, outputs, log = root / "c", root / "ref", root / "out", root / "calls.jsonl"
            quiet(office_edit_corpus.main, office_edit_corpus.GATE, ["generate", str(corpus)])
            quiet(office_edit_corpus.main, office_edit_corpus.GATE, ["reference", str(corpus), str(reference)])
            weavon = root / "weavon"
            weavon.write_text(FAKE_WEAVON.format(python=sys.executable, log=str(log), reference=str(reference)))
            weavon.chmod(0o755)
            outputs.mkdir()
            (outputs / "office-0004.docx").write_bytes(b"an output of an earlier run")
            argv = [str(corpus), str(outputs), "--weavon", str(weavon), "--report", str(root / "r.json")]
            code, output = quiet(office_edit_corpus.run_weavon, argv)
            cases = len(json.loads((corpus / "cases.json").read_text())["records"])
            self.assertEqual(code, 1, output)
            self.assertIn("office-0003 (docx.replace_text): weavon edit exited with 1: E_NOT_FOUND: planted refusal", output)
            self.assertIn("office-0003 (docx.replace_text): no output", output)
            self.assertIn(f"office: {cases - 1} of {cases} cases pass", output)
            self.assertEqual(json.loads((root / "r.json").read_text())["passed"], cases - 1)
            calls = [json.loads(line) for line in log.read_text().splitlines()]
            self.assertEqual(len(calls), cases)
            for args, spec in calls:
                name = Path(args[-1]).name
                self.assertEqual(args, ["edit", str(corpus / "inputs" / name), "--ops", "-", "-o", str(outputs / name)])
                self.assertTrue(spec and all(isinstance(step.get("op"), str) for step in spec), spec)


if __name__ == "__main__":
    unittest.main()
