#!/usr/bin/env python3
"""Unit tests for tools/check_notices.py."""

from __future__ import annotations

import shutil
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import check_notices  # noqa: E402


def make_fixture(
    base: Path,
    linked_licences: str = "MIT, Apache-2.0",
) -> Path:
    (base / "Cargo.lock").write_text(
        'version = 4\n\n[[package]]\nname = "dep-ok"\nversion = "1.2.3"\n',
        encoding="utf-8",
    )
    (base / "third_party/licences").mkdir(parents=True)
    (base / "third_party/licences/example.txt").write_text(
        "Copyright 2024 Example Author.\nRedistribution and use in source and binary forms.\n",
        encoding="utf-8",
    )
    (base / "third_party/licences/dep-ok.txt").write_text(
        "Copyright 2024 Dep Author.\nMIT License.\n",
        encoding="utf-8",
    )
    (base / "THIRD_PARTY_NOTICES.md").write_text(
        "# Third-party notices\n\n"
        "| Material | Source | Licence | Where | Licence text |\n"
        "| --- | --- | --- | --- | --- |\n"
        "| Ported parser | `example` 1.0 | BSD-3-Clause | `crates/weavon-demo/src/lib.rs` | [`example`](third_party/licences/example.txt) |\n"
        "| Helper (dependency) | `dep-ok` 1.2.3 | MIT | `crates/weavon-demo` | [`dep-ok`](third_party/licences/dep-ok.txt) |\n"
        f"| Other Rust dependencies linked by the program | [`Cargo.lock`](Cargo.lock) | {linked_licences} | The `weavon` program | `THIRD_PARTY_LICENSES.html` |\n",
        encoding="utf-8",
    )
    crate = base / "crates/weavon-demo"
    (crate / "src").mkdir(parents=True)
    (crate / "Cargo.toml").write_text(
        '[package]\nname = "weavon-demo"\nversion = "0.3.0"\nedition = "2024"\n',
        encoding="utf-8",
    )
    (crate / "src/lib.rs").write_text(
        "// Ported from `example` 1.0 (BSD-3-Clause).\npub fn demo() {}\n",
        encoding="utf-8",
    )
    (crate / "NOTICE.md").write_text(
        "# Third-party notices for `weavon-demo`\n\n"
        "Copyright 2024 Example Author. All rights reserved.\n"
        "Redistribution and use in source and binary forms, with or without modification, are permitted.\n"
        "Redistributions in binary form must reproduce the above copyright notice.\n"
        "Neither the name of Example Author may be used to endorse or promote products derived from this software.\n"
        "THIS SOFTWARE IS PROVIDED AS IS. IN NO EVENT SHALL THE COPYRIGHT OWNER BE LIABLE.\n",
        encoding="utf-8",
    )
    return base


def make_metadata(
    *,
    enable_optional_extra: bool = False,
    omit_linebreak_license: bool = False,
) -> dict:
    cli_id = "path+file:///repo/crates/weavon-cli#0.3.0"
    font_id = "path+file:///repo/crates/weavon-font#0.3.0"
    mit_id = "registry+https://example/mit-dep#1.0.0"
    apache_id = "registry+https://example/unicode-linebreak#0.1.5"
    build_id = "registry+https://example/build-only#0.1.0"
    dev_id = "registry+https://example/dev-only#0.1.0"
    cfg_any_id = "registry+https://example/never-linked#0.1.0"
    opt_id = "registry+https://example/opt-extra#0.2.0"

    cli_features = ["default", "extra"] if enable_optional_extra else ["default"]
    return {
        "workspace_members": [cli_id, font_id],
        "packages": [
            {
                "id": cli_id,
                "name": "weavon-cli",
                "version": "0.3.0",
                "license": "MIT OR Apache-2.0",
                "features": {
                    "default": ["opt-extra?/std"],
                    "extra": ["dep:opt-extra"],
                },
                "dependencies": [
                    {"name": "weavon-font", "kind": None, "optional": False, "target": None},
                    {"name": "mit-dep", "kind": None, "optional": False, "target": None},
                    {"name": "build-only", "kind": "build", "optional": False, "target": None},
                    {"name": "dev-only", "kind": "dev", "optional": False, "target": None},
                    {"name": "never-linked", "kind": None, "optional": False, "target": "cfg(any())"},
                    {"name": "opt-extra", "kind": None, "optional": True, "target": None},
                ],
            },
            {
                "id": font_id,
                "name": "weavon-font",
                "version": "0.3.0",
                "license": "MIT OR Apache-2.0",
                "features": {},
                "dependencies": [
                    {"name": "unicode-linebreak", "kind": None, "optional": False, "target": None},
                ],
            },
            {
                "id": mit_id,
                "name": "mit-dep",
                "version": "1.0.0",
                "license": "MIT",
                "features": {},
                "dependencies": [],
            },
            {
                "id": apache_id,
                "name": "unicode-linebreak",
                "version": "0.1.5",
                "license": None if omit_linebreak_license else "Apache-2.0",
                "features": {},
                "dependencies": [],
            },
            {
                "id": build_id,
                "name": "build-only",
                "version": "0.1.0",
                "license": "MPL-2.0",
                "features": {},
                "dependencies": [],
            },
            {
                "id": dev_id,
                "name": "dev-only",
                "version": "0.1.0",
                "license": "GPL-3.0-only",
                "features": {},
                "dependencies": [],
            },
            {
                "id": cfg_any_id,
                "name": "never-linked",
                "version": "0.1.0",
                "license": "BSD-3-Clause",
                "features": {},
                "dependencies": [],
            },
            {
                "id": opt_id,
                "name": "opt-extra",
                "version": "0.2.0",
                "license": "ISC",
                "features": {"std": []},
                "dependencies": [],
            },
        ],
        "resolve": {
            "root": cli_id,
            "nodes": [
                {
                    "id": cli_id,
                    "features": cli_features,
                    "deps": [
                        {"name": "weavon_font", "pkg": font_id, "dep_kinds": [{"kind": None, "target": None}]},
                        {"name": "mit_dep", "pkg": mit_id, "dep_kinds": [{"kind": None, "target": None}]},
                        {"name": "build_only", "pkg": build_id, "dep_kinds": [{"kind": "build", "target": None}]},
                        {"name": "dev_only", "pkg": dev_id, "dep_kinds": [{"kind": "dev", "target": None}]},
                        {"name": "never_linked", "pkg": cfg_any_id, "dep_kinds": [{"kind": None, "target": "cfg(any())"}]},
                        {"name": "opt_extra", "pkg": opt_id, "dep_kinds": [{"kind": None, "target": None}]},
                    ],
                },
                {
                    "id": font_id,
                    "features": [],
                    "deps": [
                        {"name": "unicode_linebreak", "pkg": apache_id, "dep_kinds": [{"kind": None, "target": None}]},
                    ],
                },
                {"id": mit_id, "features": [], "deps": []},
                {"id": apache_id, "features": [], "deps": []},
                {"id": build_id, "features": [], "deps": []},
                {"id": dev_id, "features": [], "deps": []},
                {"id": cfg_any_id, "features": [], "deps": []},
                {"id": opt_id, "features": [], "deps": []},
            ],
        },
    }


class CheckNoticesTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp(prefix="weavon-notices-"))
        self.addCleanup(shutil.rmtree, self.tmp, True)

    def test_missing_cargo_prints_one_line_and_exits_with_the_tool_missing_code(self) -> None:
        import io
        from contextlib import redirect_stderr

        err = io.StringIO()
        with mock.patch.object(check_notices.shutil, "which", return_value=None), redirect_stderr(err):
            code = check_notices.main(["--root", str(check_notices.ROOT)])
        self.assertEqual(code, check_notices.EXIT_TOOL_MISSING)
        self.assertEqual(err.getvalue(), "notice-check: cargo is not on PATH, so the crate packages were not checked\n")

    def test_valid_fixture_passes(self) -> None:
        root = make_fixture(self.tmp)
        with (
            mock.patch.object(check_notices, "cargo_package_list", return_value=["Cargo.toml", "NOTICE.md", "src/lib.rs"]),
            mock.patch.object(check_notices, "cargo_metadata_json", return_value=make_metadata()),
        ):
            checked, errors = check_notices.check_notices(root, run_cargo=True)
        self.assertEqual(checked, ["weavon-demo"])
        self.assertEqual(errors, [])

    def test_planted_missing_notice_fails(self) -> None:
        root = make_fixture(self.tmp)
        (root / "crates/weavon-demo/NOTICE.md").unlink()
        checked, errors = check_notices.check_notices(root, run_cargo=False)
        self.assertIn("weavon-demo", checked)
        self.assertTrue(any("missing NOTICE.md" in e for e in errors), errors)

    def test_planted_stub_bsd_notice_without_body_fails(self) -> None:
        root = make_fixture(self.tmp)
        (root / "crates/weavon-demo/NOTICE.md").write_text(
            "# Notice for `weavon-demo`\n\n"
            "Copyright (c) 2006-2023, John MacFarlane. All rights reserved. Licensed BSD-3-Clause.\n",
            encoding="utf-8",
        )
        _, errors = check_notices.check_notices(root, run_cargo=False)
        self.assertTrue(any("BSD-3-Clause" in e for e in errors), errors)

    def test_planted_unlisted_split_crate_with_derived_from_marker_fails(self) -> None:
        root = make_fixture(self.tmp)
        split = root / "crates/weavon-demo-core"
        (split / "src").mkdir(parents=True)
        (split / "Cargo.toml").write_text(
            '[package]\nname = "weavon-demo-core"\nversion = "0.3.0"\nedition = "2024"\n',
            encoding="utf-8",
        )
        (split / "src/lib.rs").write_text(
            "// derived from upstream 1.0\npub fn core() {}\n",
            encoding="utf-8",
        )
        checked, errors = check_notices.check_notices(root, run_cargo=False)
        self.assertIn("weavon-demo-core", checked)
        self.assertTrue(any("weavon-demo-core: missing NOTICE.md" in e for e in errors), errors)

    def test_planted_excluded_notice_in_package_list_fails(self) -> None:
        root = make_fixture(self.tmp)
        with (
            mock.patch.object(check_notices, "cargo_package_list", return_value=["Cargo.toml", "src/lib.rs"]),
            mock.patch.object(check_notices, "cargo_metadata_json", return_value=make_metadata()),
        ):
            _, errors = check_notices.check_notices(root, run_cargo=True)
        self.assertTrue(any("does not include NOTICE.md" in e for e in errors), errors)

    def test_planted_one_sentence_bsd_quote_fails(self) -> None:
        root = make_fixture(self.tmp)
        (root / "crates/weavon-demo/NOTICE.md").write_text(
            "# Notice for `weavon-demo`\n\n"
            "BSD-3-Clause: Redistribution and use in source and binary forms.\n",
            encoding="utf-8",
        )
        _, errors = check_notices.check_notices(root, run_cargo=False)
        self.assertTrue(any("BSD-3-Clause" in e for e in errors), errors)

    def test_planted_truncated_bsd3_without_clause3_and_disclaimer_fails(self) -> None:
        root = make_fixture(self.tmp)
        (root / "crates/weavon-demo/NOTICE.md").write_text(
            "# Notice for `weavon-demo`\n\n"
            "BSD-3-Clause\n\n"
            "```text\n"
            "Copyright 2024 Example Author.\n"
            "Redistribution and use in source and binary forms, with or without modification, are permitted:\n"
            "* Redistributions of source code must retain the above copyright notice.\n"
            "* Redistributions in binary form must reproduce the above copyright notice.\n"
            "```\n",
            encoding="utf-8",
        )
        _, errors = check_notices.check_notices(root, run_cargo=False)
        self.assertTrue(any("BSD-3-Clause" in e for e in errors), errors)

    def test_planted_translated_from_gpl_comment_without_notice_fails(self) -> None:
        root = make_fixture(self.tmp)
        crate = root / "crates/weavon-trans"
        (crate / "src").mkdir(parents=True)
        (crate / "Cargo.toml").write_text(
            '[package]\nname = "weavon-trans"\nversion = "0.3.0"\nedition = "2024"\n',
            encoding="utf-8",
        )
        (crate / "src/lib.rs").write_text(
            "// Translated from upstream (GPL-2.0-or-later)\npub fn f() {}\n",
            encoding="utf-8",
        )
        checked, errors = check_notices.check_notices(root, run_cargo=False)
        self.assertIn("weavon-trans", checked)
        self.assertTrue(any("weavon-trans: missing NOTICE.md" in e for e in errors), errors)

    def test_planted_lua_reimplemented_from_without_notice_fails(self) -> None:
        root = make_fixture(self.tmp)
        crate = root / "crates/weavon-reimpl"
        (crate / "src").mkdir(parents=True)
        (crate / "Cargo.toml").write_text(
            '[package]\nname = "weavon-reimpl"\nversion = "0.3.0"\nedition = "2024"\n',
            encoding="utf-8",
        )
        (crate / "src/helper.lua").write_text(
            "-- reimplemented from Text/Pandoc/Shared.hs\nreturn {}\n",
            encoding="utf-8",
        )
        checked, errors = check_notices.check_notices(root, run_cargo=False)
        self.assertIn("weavon-reimpl", checked)
        self.assertTrue(any("weavon-reimpl: missing NOTICE.md" in e for e in errors), errors)

    def test_planted_notice_naming_gpl_with_only_bsd_body_fails(self) -> None:
        root = make_fixture(self.tmp)
        (root / "crates/weavon-demo/NOTICE.md").write_text(
            "# Notice for `weavon-demo`\n\n"
            "- Ported code under GPL-2.0-or-later and BSD-3-Clause.\n\n"
            "```text\n"
            "Copyright 2024 Example Author.\n"
            "Redistribution and use in source and binary forms, with or without modification, are permitted.\n"
            "Redistributions in binary form must reproduce the above copyright notice.\n"
            "The names of the contributors may not be used to endorse or promote products derived from this software.\n"
            "THIS SOFTWARE IS PROVIDED AS IS. IN NO EVENT SHALL THE COPYRIGHT OWNER BE LIABLE.\n"
            "```\n",
            encoding="utf-8",
        )
        _, errors = check_notices.check_notices(root, run_cargo=False)
        self.assertTrue(any("GPL-2.0-or-later" in e for e in errors), errors)

    def test_planted_outside_link_in_notice_fails(self) -> None:
        root = make_fixture(self.tmp)
        (root / "crates/weavon-demo/NOTICE.md").write_text(
            "# Notice\n\nCopyright 2024 Example Author.\n"
            "Redistribution and use in source and binary forms.\n"
            "The names of the contributors may not be used to endorse or promote products derived from this software.\n"
            "IN NO EVENT SHALL THE COPYRIGHT OWNER BE LIABLE.\n"
            "See [licence](../../third_party/licences/example.txt).\n",
            encoding="utf-8",
        )
        _, errors = check_notices.check_notices(root, run_cargo=False)
        self.assertTrue(any("links outside the crate package" in e for e in errors), errors)

    def test_planted_removed_dependency_in_notices_fails(self) -> None:
        root = make_fixture(self.tmp)
        (root / "third_party/licences/quick-xml.txt").write_text("MIT\n", encoding="utf-8")
        notices = root / "THIRD_PARTY_NOTICES.md"
        notices.write_text(
            notices.read_text(encoding="utf-8")
            + "| XML reader (dependency) | `quick-xml` 0.42.0 | MIT | `crates/weavon-demo` | [`quick-xml`](third_party/licences/quick-xml.txt) |\n",
            encoding="utf-8",
        )
        _, errors = check_notices.check_notices(root, run_cargo=False)
        self.assertTrue(
            any("THIRD_PARTY_NOTICES.md:8:" in e and "quick-xml" in e for e in errors),
            errors,
        )

    def test_planted_dependency_version_mismatch_fails(self) -> None:
        root = make_fixture(self.tmp)
        notices = root / "THIRD_PARTY_NOTICES.md"
        notices.write_text(
            notices.read_text(encoding="utf-8").replace("`dep-ok` 1.2.3", "`dep-ok` 9.9.9"),
            encoding="utf-8",
        )
        _, errors = check_notices.check_notices(root, run_cargo=False)
        self.assertTrue(
            any("THIRD_PARTY_NOTICES.md:6:" in e and "9.9.9" in e for e in errors),
            errors,
        )

    def test_backticked_word_without_version_in_dependency_row_is_prose(self) -> None:
        root = make_fixture(self.tmp)
        notices = root / "THIRD_PARTY_NOTICES.md"
        notices.write_text(
            notices.read_text(encoding="utf-8").replace(
                "`dep-ok` 1.2.3 |", "`dep-ok` 1.2.3 (no upstream `NOTICE` file) |"
            ),
            encoding="utf-8",
        )
        _, errors = check_notices.check_notices(root, run_cargo=False)
        self.assertEqual(errors, [])

    def test_planted_dependency_row_without_version_fails(self) -> None:
        root = make_fixture(self.tmp)
        notices = root / "THIRD_PARTY_NOTICES.md"
        notices.write_text(
            notices.read_text(encoding="utf-8").replace("`dep-ok` 1.2.3", "`dep-ok`"),
            encoding="utf-8",
        )
        _, errors = check_notices.check_notices(root, run_cargo=False)
        self.assertTrue(
            any("THIRD_PARTY_NOTICES.md:6:" in e and "does not name a Cargo package" in e for e in errors),
            errors,
        )

    def test_planted_unreferenced_licence_file_fails(self) -> None:
        root = make_fixture(self.tmp)
        (root / "third_party/licences/orphan.txt").write_text("MIT\n", encoding="utf-8")
        _, errors = check_notices.check_notices(root, run_cargo=False)
        self.assertTrue(
            any("third_party/licences/orphan.txt:1:" in e for e in errors),
            errors,
        )

    def test_planted_ported_crate_unlisted_in_root_notices_fails(self) -> None:
        root = make_fixture(self.tmp)
        extra = root / "crates/weavon-extra"
        (extra / "src").mkdir(parents=True)
        (extra / "Cargo.toml").write_text(
            '[package]\nname = "weavon-extra"\nversion = "0.3.0"\nedition = "2024"\n',
            encoding="utf-8",
        )
        (extra / "src/lib.rs").write_text(
            "// Ported from `doclayout` 0.6 (BSD-3-Clause).\npub fn extra() {}\n",
            encoding="utf-8",
        )
        (extra / "NOTICE.md").write_text(
            "# Notice\n\nCopyright 2024 Author. Redistribution and use in source and binary forms permitted under BSD-3-Clause.\n",
            encoding="utf-8",
        )
        _, errors = check_notices.check_notices(root, run_cargo=False)
        self.assertTrue(
            any("crates/weavon-extra/src/lib.rs:1:" in e and "weavon-extra" in e for e in errors),
            errors,
        )

    def test_linked_dep_licences_ignore_build_dev_cfg_any_and_disabled_optional(self) -> None:
        root = make_fixture(self.tmp, linked_licences="MIT, Apache-2.0")
        errors = check_notices.check_linked_dep_licences(root, meta=make_metadata())
        self.assertEqual(errors, [])

    def test_planted_unlisted_linked_dep_licence_fails(self) -> None:
        root = make_fixture(self.tmp, linked_licences="MIT, MIT OR Apache-2.0")
        errors = check_notices.check_linked_dep_licences(root, meta=make_metadata())
        self.assertTrue(
            any("Apache-2.0" in e and "unicode-linebreak 0.1.5" in e for e in errors),
            errors,
        )

    def test_planted_enabled_optional_dep_licence_must_be_listed(self) -> None:
        root = make_fixture(self.tmp, linked_licences="MIT, Apache-2.0")
        errors = check_notices.check_linked_dep_licences(
            root, meta=make_metadata(enable_optional_extra=True)
        )
        self.assertTrue(any("ISC" in e and "opt-extra 0.2.0" in e for e in errors), errors)

    def test_planted_missing_linked_deps_row_fails(self) -> None:
        root = make_fixture(self.tmp)
        notices = root / "THIRD_PARTY_NOTICES.md"
        lines = [
            line
            for line in notices.read_text(encoding="utf-8").splitlines()
            if "Other Rust dependencies linked by the program" not in line
        ]
        notices.write_text("\n".join(lines) + "\n", encoding="utf-8")
        errors = check_notices.check_linked_dep_licences(root, meta=make_metadata())
        self.assertTrue(any("missing row" in e for e in errors), errors)

    def test_planted_dep_without_spdx_license_fails(self) -> None:
        root = make_fixture(self.tmp, linked_licences="MIT, Apache-2.0")
        errors = check_notices.check_linked_dep_licences(
            root, meta=make_metadata(omit_linebreak_license=True)
        )
        self.assertTrue(
            any("unicode-linebreak 0.1.5" in e and "no SPDX license" in e for e in errors),
            errors,
        )

    def test_planted_font_without_a_notice_row_fails(self) -> None:
        root = make_fixture(self.tmp)
        (root / "assets/fonts").mkdir(parents=True)
        (root / "assets/fonts/new.woff2").write_bytes(b"wOF2")
        _, errors = check_notices.check_notices(root, run_cargo=False)
        self.assertIn(
            "assets/fonts/new.woff2: no row of THIRD_PARTY_NOTICES.md names this font file or its folder",
            errors,
        )

    def test_planted_crate_font_without_a_crate_notice_row_fails(self) -> None:
        root = make_fixture(self.tmp)
        fonts = root / "crates/weavon-demo/data/fonts"
        fonts.mkdir(parents=True)
        (fonts / "new.ttf").write_bytes(b"\x00\x01\x00\x00")
        notices = root / "THIRD_PARTY_NOTICES.md"
        notices.write_text(
            notices.read_text(encoding="utf-8").replace("`crates/weavon-demo/src/lib.rs`", "`crates/weavon-demo/src/lib.rs`, `crates/weavon-demo/data/fonts/`"),
            encoding="utf-8",
        )
        _, errors = check_notices.check_notices(root, run_cargo=False)
        self.assertEqual(
            [e for e in errors if "font" in e],
            ["crates/weavon-demo/data/fonts/new.ttf: crates/weavon-demo/NOTICE.md does not name this font file or its folder"],
        )
        notice = root / "crates/weavon-demo/NOTICE.md"
        notice.write_text(notice.read_text(encoding="utf-8") + "\nThe font `data/fonts/new.ttf`.\n", encoding="utf-8")
        _, errors = check_notices.check_notices(root, run_cargo=False)
        self.assertEqual([e for e in errors if "font" in e], [])


if __name__ == "__main__":
    unittest.main()
