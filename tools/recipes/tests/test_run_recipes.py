from __future__ import annotations

import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from support import RECIPES, write_launcher

import run_recipes

PASSING = "import unittest\nclass T(unittest.TestCase):\n    def test_ok(self):\n        pass\n"
FAILING = "import unittest\nclass T(unittest.TestCase):\n    def test_bad(self):\n        self.fail('planted failure')\n"
SKIPPING = "import unittest\nclass T(unittest.TestCase):\n    @unittest." + "skip('no program')\n    def test_live(self):\n        pass\n"
VERSION = "import sys\nprint('weavon 9.9.9 (stub)')\n"


class RunRecipesTests(unittest.TestCase):
    def test_each_recipe_page_has_a_test_module(self) -> None:
        self.assertEqual(len(run_recipes.recipes()), 9)
        index = (run_recipes.PAGES / "README.md").read_text(encoding="utf-8")
        for recipe in run_recipes.recipes():
            self.assertIn(f"]({recipe}.md)", index)
            self.assertTrue((RECIPES / "tests" / f"{run_recipes.test_module(recipe)}.py").is_file(), recipe)

    def test_planted_failure_skip_and_missing_test_each_fail_the_run(self) -> None:
        with tempfile.TemporaryDirectory(prefix="weavon-run-recipes-") as tmp:
            root = Path(tmp)
            (root / "docs/recipes").mkdir(parents=True)
            (root / "tools/recipes/tests").mkdir(parents=True)
            shutil.copy(RECIPES / "run_recipes.py", root / "tools/recipes/run_recipes.py")
            for name, source in {"good": PASSING, "broken": FAILING, "skipped": SKIPPING, "untested": None}.items():
                (root / f"docs/recipes/{name}.md").write_text(f"# {name}\n", encoding="utf-8")
                if source:
                    (root / f"tools/recipes/tests/test_{name}.py").write_text(source, encoding="utf-8")
            (root / "docs/recipes/README.md").write_text("# Index\n", encoding="utf-8")
            stub = write_launcher(root, "weavon", VERSION)
            result = subprocess.run(
                [sys.executable, "-B", str(root / "tools/recipes/run_recipes.py"), "--weavon", str(stub)],
                capture_output=True, text=True, timeout=120,
            )
        self.assertEqual(result.returncode, 1)
        self.assertEqual(
            result.stdout.splitlines()[1:],
            [
                "broken: fail (1 tests, 1 failed)",
                "good: pass (1 tests)",
                "skipped: fail (1 tests, 1 skipped)",
                "untested: fail (no tools/recipes/tests/test_untested.py)",
                "run_recipes: 1 of 4 recipes pass",
            ],
        )
        self.assertIn("planted failure", result.stderr)

    def test_no_program_is_an_error(self) -> None:
        result = subprocess.run(
            [sys.executable, "-B", str(RECIPES / "run_recipes.py"), "--weavon", "/no/such/weavon"],
            capture_output=True, text=True, timeout=60,
        )
        self.assertEqual(result.returncode, 2)
        self.assertIn("give a weavon program", result.stderr)


if __name__ == "__main__":
    unittest.main()
