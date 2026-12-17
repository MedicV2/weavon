from __future__ import annotations

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import check_facts  # noqa: E402

ORACLE = "3.14"
OLD = "3.13"
OTHER = "3.10"


def allowlist(*pairs: tuple[str, str]) -> dict[tuple[str, str], check_facts.AllowlistEntry]:
    entries = [check_facts.AllowlistEntry("docs/DEMO.md", text, reason, "record") for text, reason in pairs]
    return {(entry.path, entry.text): entry for entry in entries}


class AllowlistOracleVersionTests(unittest.TestCase):
    def test_a_reason_that_names_an_old_oracle_version_fails(self) -> None:
        old = allowlist(("| `hs/Demo` | 62 | the tests call internal Haskell functions |", f"upstream Pandoc {OLD} Haskell-only test group count"))
        findings = check_facts.check_allowlist_oracle_versions(old, ORACLE)
        self.assertEqual([(f.fact, f.status) for f in findings], [("allowlist_oracle_version", "stale")])
        self.assertIn(f"Pandoc {OLD}", findings[0].found)

    def test_the_oracle_version_and_a_version_that_the_text_names_pass(self) -> None:
        entries = allowlist(
            ("| `hs/Demo` | 62 | the tests call internal Haskell functions |", f"upstream Pandoc {ORACLE} Haskell-only test group count"),
            (f'`"pandoc-{OLD}"` is an alias of `"pandoc-{ORACLE}"`', f"backward-compatible --compat=pandoc-{OLD} alias string"),
            (f"If you compare output with Pandoc {OTHER} or older, add", f"historical Pandoc {OTHER} legacy math flag example"),
        )
        self.assertEqual(check_facts.check_allowlist_oracle_versions(entries, ORACLE), [])


if __name__ == "__main__":
    unittest.main()
