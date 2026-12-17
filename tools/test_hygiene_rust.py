from __future__ import annotations

import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tools"))
import hygiene_rust  # noqa: E402

ZIP_WALK = """pub fn read_paths(children: Vec<String>) -> Vec<String> {
    children.into_iter().filter(|child| !child.starts_with("._")).collect()
}
"""


def hits(files: dict[str, str]) -> list[tuple[str, str]]:
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder)
        for rel, text in files.items():
            (root / rel).parent.mkdir(parents=True, exist_ok=True)
            (root / rel).write_text(text, encoding="utf-8")
        found = hygiene_rust.collect_findings(root, ["apple-double"], sorted(files))["apple-double"]
    assert found is not None
    return found


class AppleDoubleTests(unittest.TestCase):
    def test_a_name_filter_in_product_code_fails_the_empty_baseline(self) -> None:
        found = hits({"crates/weavon-demo/src/zip.rs": ZIP_WALK})
        self.assertEqual(
            found,
            [("weavon-demo", "crates/weavon-demo/src/zip.rs:2: a filter on names that start with ._ (AppleDouble files), in fn read_paths")],
        )
        errors, _ = hygiene_rust.evaluate_counts({"apple-double": found}, {"counts": {}}, "baseline.json")
        self.assertIn("[apple-double] baseline.json:1: count for 'weavon-demo' is 1, baseline is 0", errors)

    def test_byte_and_raw_literals_count(self) -> None:
        found = hits(
            {
                "crates/weavon-demo/src/lib.rs": 'pub fn a(n: &[u8]) -> bool { n.starts_with(b"._") }\n'
                'pub fn b(n: &str) -> bool { n.starts_with(r"._") }\n'
            }
        )
        self.assertEqual([text.split(": ", 1)[0] for _, text in found], ["crates/weavon-demo/src/lib.rs:1", "crates/weavon-demo/src/lib.rs:2"])

    def test_test_code_other_folders_and_longer_literals_do_not_count(self) -> None:
        found = hits(
            {
                "crates/weavon-demo/src/lib.rs": 'pub fn chars(c: char) -> bool { "._%+-".contains(c) }\n'
                '// a comment that names "._"\n'
                '#[cfg(test)]\nmod tests {\n    fn skip(n: &str) -> bool { n.starts_with("._") }\n}\n',
                "crates/weavon-demo/tests/replay.rs": ZIP_WALK,
                "crates/weavon-demo/examples/list.rs": ZIP_WALK,
                "crates/weavon-demo/build.rs": ZIP_WALK,
            }
        )
        self.assertEqual(found, [])

    def test_an_allowed_function_passes_and_a_stale_entry_fails(self) -> None:
        rel = "crates/weavon-harness/src/cases.rs"
        self.assertIn((rel, "is_sidecar"), hygiene_rust.APPLE_DOUBLE_ALLOW)
        allowed = 'fn is_sidecar(name: &str) -> bool {\n    name.starts_with("._")\n}\n'
        self.assertEqual(hits({rel: allowed}), [])
        self.assertEqual(
            hits({rel: "fn is_sidecar(name: &str) -> bool {\n    false\n}\n"}),
            [("weavon-harness", f"{rel}: APPLE_DOUBLE_ALLOW names fn is_sidecar, which has no filter on ._ names")],
        )


if __name__ == "__main__":
    unittest.main()
