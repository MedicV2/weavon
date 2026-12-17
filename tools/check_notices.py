#!/usr/bin/env python3
"""Verify crate NOTICE.md packages, linked dependency licence expressions in THIRD_PARTY_NOTICES.md,
and a notice for each font file."""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tomllib
from pathlib import Path, PurePosixPath

from tool_missing import EXIT_TOOL_MISSING

ROOT = Path(__file__).resolve().parents[1]
LINKED_DEPS_ROW_MATERIAL = "Other Rust dependencies linked by the program"

SKIP_DIR_PARTS = {"target", "fuzz", "tests", "tools"}
FONT_SUFFIXES = {".ttf", ".otf", ".ttc", ".woff", ".woff2"}
FONT_SKIP_DIRS = {"target", "node_modules"}
SOURCE_SUFFIXES = {".rs", ".c", ".h", ".lua", ".txt", ".tsv"}

# Case-insensitive markers for ported, translated, reimplemented, or derived upstream code/data.
PORT_MARKER_RE = re.compile(
    r"(?:^|\n)[ \t]*(?://!?|--|#)[ \t]*(?:ported|derived|adapted|copied|translated|reimplemented)\s+from\b|"
    r"\b(?:ported|adapted|translated|reimplemented)\s+from\b|"
    r"\ba\s+port\s+of\b|"
    r"\bdata\s+from\s+(?:`|github\b)|"
    r"third_party/licences/|"
    r"see\s+`notice\.md`|"
    r"text\.pandoc\.builder|"
    r"ghc\.internal\.float|"
    r"skylighting-core\s+0\.15|"
    r"doclayout`?\s+0\.6|"
    r"commonmark-extensions`?\s+0\.2\.7\.3|"
    r"commonmark/extensions/",
    re.IGNORECASE,
)

OUTSIDE_LINK_RE = re.compile(r"\]\(\.\./(?:\.\./third_party/|weavon-)")

# Three distinctive body phrases per licence family: (opening line, last condition, disclaimer).
LICENCE_BODY_RULES: dict[str, tuple[str, str, str]] = {
    "BSD-3-Clause": (
        "redistribution and use in source and binary forms",
        "endorse or promote products derived from this software",
        "in no event shall",
    ),
    "BSD-2-Clause": (
        "redistribution and use in source and binary forms",
        "redistributions in binary form must reproduce",
        "in no event shall",
    ),
    "MIT": (
        "permission is hereby granted, free of charge",
        "the above copyright notice and this permission notice shall be included",
        "without warranty of any kind",
    ),
    "Apache-2.0": (
        "terms and conditions for use, reproduction, and distribution",
        "you may reproduce and distribute copies of the work",
        "disclaimer of warranty",
    ),
    "Unicode": (
        "permission is hereby granted, free of charge, to any person obtaining a copy of data files",
        "this copyright and permission notice appear with all copies",
        'the data files and software are provided "as is"',
    ),
    "NCSA": (
        "permission is hereby granted, free of charge, to any person obtaining a copy",
        "endorse or promote products derived from this software",
        "without warranty of any kind",
    ),
    "WTFPL": (
        "do what the fuck you want to public license",
        "changing it is allowed as long as the name is changed",
        "you just do what the fuck you want to",
    ),
    "W3C": (
        "copyright 1998 - 2011 w3c",
        "you are granted a license to use, reproduce",
        "create derivative works of this document",
    ),
}

# Patterns for licences with body rules.
SUPPORTED_LICENCE_PATTERNS: list[tuple[str, re.Pattern[str]]] = [
    ("BSD-3-Clause", re.compile(r"\bBSD-3-Clause\b", re.IGNORECASE)),
    ("BSD-2-Clause", re.compile(r"\bBSD-2-Clause\b", re.IGNORECASE)),
    ("Apache-2.0", re.compile(r"\bApache-2\.0\b|Apache License,?\s+Version 2\.0", re.IGNORECASE)),
    ("Unicode", re.compile(r"\bUnicode(?:-3\.0|\s+License\s+v3)\b", re.IGNORECASE)),
    ("W3C", re.compile(r"\bW3C\b", re.IGNORECASE)),
    ("WTFPL", re.compile(r"\bWTFPL\b", re.IGNORECASE)),
    ("NCSA", re.compile(r"\bNCSA\b", re.IGNORECASE)),
    ("MIT", re.compile(r"\bMIT\b")),
]

# Licences that have no body rule in LICENCE_BODY_RULES and must fail if named as active.
UNSUPPORTED_LICENCE_RE = re.compile(
    r"\b(?:"
    r"A?L?GPL(?:-[0-9.]+(?:-or-later|-only)?)?|"
    r"MPL(?:-[0-9.]+)?|"
    r"LPPL(?:-[0-9.a-z]+)?|"
    r"OFL(?:-[0-9.]+)?|"
    r"CC-BY(?:-SA)?-[0-9.]+|"
    r"CDLA-[A-Za-z0-9.-]+|"
    r"Artistic(?:-[0-9.]+(?:-Perl)?)?|"
    r"EPL-[0-9.]+|"
    r"EUPL-[0-9.]+|"
    r"ISC|"
    r"Zlib(?!-compressed)"
    r")\b",
    re.IGNORECASE,
)

FENCED_BLOCK_RE = re.compile(r"```.*?```", re.DOTALL)
WEAVON_DUAL_LICENCE_RE = re.compile(r"MIT\s+OR\s+Apache-2\.0", re.IGNORECASE)
DUAL_ELECTED_NOTE_RE = re.compile(
    r"\((?:dual-licensed[^)]*Weavon uses[^)]*|elected from[^)]*)\)",
    re.IGNORECASE,
)
NEGATED_SENTENCE_RE = re.compile(
    r"\b(?:contains no material from|was not read|not used|does not contain|not included)\b",
    re.IGNORECASE,
)


def extract_prose_licences(text: str) -> tuple[set[str], set[str]]:
    """Extract (supported_families, unsupported_licences) named as active in prose."""
    supported: set[str] = set()
    unsupported: set[str] = set()

    # Join wrapped lines within each paragraph (keep table/bullet rows distinct) so
    # multi-line negative disclaimers like "... are GPL and are\nnot used." stay intact.
    blocks: list[str] = []
    buf: list[str] = []
    for raw_line in text.splitlines():
        stripped = raw_line.strip()
        if not stripped:
            if buf:
                blocks.append(" ".join(buf))
                buf = []
        elif stripped.startswith(("|", "- ", "* ", "#")):
            if buf:
                blocks.append(" ".join(buf))
                buf = []
            buf.append(stripped)
        else:
            buf.append(stripped)
    if buf:
        blocks.append(" ".join(buf))

    for block in blocks:
        for sentence in re.split(r"(?<=[.!?])\s+", block):
            if NEGATED_SENTENCE_RE.search(sentence):
                continue
            cleaned = WEAVON_DUAL_LICENCE_RE.sub("", sentence)
            cleaned = DUAL_ELECTED_NOTE_RE.sub("", cleaned)
            for family, pattern in SUPPORTED_LICENCE_PATTERNS:
                if pattern.search(cleaned):
                    supported.add(family)
            for match in UNSUPPORTED_LICENCE_RE.finditer(cleaned):
                unsupported.add(match.group(0))

    return supported, unsupported


def is_publishable(crate_dir: Path) -> bool:
    manifest = crate_dir / "Cargo.toml"
    if not manifest.is_file():
        return False
    data = tomllib.loads(manifest.read_text(encoding="utf-8"))
    publish = data.get("package", {}).get("publish", True)
    return publish is not False and publish != []


# A dependency row names each package as `name` X.Y.Z. A backticked word without a version is prose.
DEP_PACKAGE_RE = re.compile(r"`([A-Za-z0-9_-]+)`\s+(\d+\.\d+\.\d+(?:[+-][0-9A-Za-z.-]+)?)")


def load_cargo_lock_packages(root: Path) -> dict[str, set[str]] | None:
    """Return {package_name: {versions}} from Cargo.lock, or None when Cargo.lock is absent."""
    lock_path = root / "Cargo.lock"
    if not lock_path.is_file():
        return None
    data = tomllib.loads(lock_path.read_text(encoding="utf-8"))
    packages: dict[str, set[str]] = {}
    for entry in data.get("package", []):
        name = entry.get("name")
        version = entry.get("version")
        if isinstance(name, str) and isinstance(version, str):
            packages.setdefault(name, set()).add(version)
    return packages


def crates_from_root_notices(root: Path) -> tuple[dict[str, set[str]], list[str]]:
    """Return {crate_name: required_licence_families} from THIRD_PARTY_NOTICES.md and errors."""
    notices_path = root / "THIRD_PARTY_NOTICES.md"
    if not notices_path.is_file():
        return {}, ["THIRD_PARTY_NOTICES.md:1: file is missing"]

    covered: dict[str, set[str]] = {}
    referenced_licences: set[str] = set()
    errors: list[str] = []
    lock_packages = load_cargo_lock_packages(root)

    for lineno, line in enumerate(notices_path.read_text(encoding="utf-8").splitlines(), 1):
        if not line.startswith("|"):
            continue
        cols = [c.strip() for c in line.strip("|").split("|")]
        if len(cols) < 5 or cols[0] == "Material" or set(cols[0]) <= {"-", " "}:
            continue
        material, source, licence_name, where, licence_col = cols[:5]

        lic_files = set(re.findall(r"third_party/licences/([A-Za-z0-9._-]+\.txt)", licence_col))
        referenced_licences.update(lic_files)
        for lic_file in sorted(lic_files):
            if not (root / "third_party/licences" / lic_file).is_file():
                errors.append(
                    f"THIRD_PARTY_NOTICES.md:{lineno}: missing licence file third_party/licences/{lic_file}"
                )

        # Verify explicit Cargo dependency rows match Cargo.lock.
        if re.search(r"\(dependenc(?:y|ies)", material, re.IGNORECASE):
            if lock_packages is not None:
                dep_matches = DEP_PACKAGE_RE.findall(source)
                if not dep_matches:
                    errors.append(
                        f"THIRD_PARTY_NOTICES.md:{lineno}: dependency row does not name a Cargo package"
                    )
                for pkg_name, pkg_ver in dep_matches:
                    versions = lock_packages.get(pkg_name)
                    if not versions:
                        errors.append(
                            f"THIRD_PARTY_NOTICES.md:{lineno}: dependency `{pkg_name}` is not in Cargo.lock"
                        )
                    elif pkg_ver not in versions:
                        found = ", ".join(sorted(versions))
                        errors.append(
                            f"THIRD_PARTY_NOTICES.md:{lineno}: dependency `{pkg_name}` {pkg_ver} "
                            f"does not match Cargo.lock ({found})"
                        )
            continue

        if not lic_files:
            continue

        # Verify explicit paths in the Where column exist.
        for token in re.findall(r"`([^`]+)`", where):
            if "/" in token and not token.startswith("http"):
                target = root / token
                if not target.exists():
                    errors.append(f"THIRD_PARTY_NOTICES.md:{lineno}: path does not exist: {token}")

        families, _ = extract_prose_licences(licence_name)

        crate_matches = list(re.finditer(r"crates/([a-z0-9_-]+)(?:/[^\s`,)]*)?", where))
        for match in crate_matches:
            crate_name = match.group(1)
            suffix = where[match.end() : match.end() + 64]
            if "(re-export)" in suffix or "URLs and digests only" in suffix:
                continue
            crate_dir = root / "crates" / crate_name
            if not crate_dir.is_dir():
                errors.append(f"THIRD_PARTY_NOTICES.md:{lineno}: unknown crate {crate_name}")
                continue
            if is_publishable(crate_dir):
                covered.setdefault(crate_name, set()).update(families)

    # Every licence file in third_party/licences/ must be referenced in THIRD_PARTY_NOTICES.md.
    licences_dir = root / "third_party/licences"
    if licences_dir.is_dir():
        for lic_path in sorted(licences_dir.iterdir()):
            if not lic_path.is_file() or lic_path.name.startswith("._"):
                continue
            if lic_path.name not in referenced_licences:
                errors.append(
                    f"third_party/licences/{lic_path.name}:1: licence file is not referenced in THIRD_PARTY_NOTICES.md"
                )

    return covered, errors


def crates_from_source_markers(root: Path) -> dict[str, tuple[str, int]]:
    """Find publishable crates whose packaged source files declare ported or derived material.

    Returns {crate_name: (repo_relative_path, lineno)} for the first marker in each crate.
    """
    found: dict[str, tuple[str, int]] = {}
    crates_dir = root / "crates"
    if not crates_dir.is_dir():
        return found

    for crate_dir in sorted(crates_dir.iterdir()):
        if not crate_dir.is_dir() or not is_publishable(crate_dir):
            continue
        for path in sorted(crate_dir.rglob("*")):
            if not path.is_file() or path.name.startswith("._") or path.name == "NOTICE.md":
                continue
            rel = path.relative_to(crate_dir)
            if any(part in SKIP_DIR_PARTS for part in rel.parts):
                continue
            if path.suffix not in SOURCE_SUFFIXES:
                continue
            for lineno, line in enumerate(
                path.read_text(encoding="utf-8", errors="ignore").splitlines(), 1
            ):
                if PORT_MARKER_RE.search(line):
                    found[crate_dir.name] = (path.relative_to(root).as_posix(), lineno)
                    break
            if crate_dir.name in found:
                break
    return found


def cargo_package_list(root: Path, crate_name: str) -> list[str]:
    proc = subprocess.run(
        ["cargo", "package", "--list", "-p", crate_name, "--allow-dirty"],
        cwd=root,
        capture_output=True,
        text=True,
    )
    if proc.returncode != 0:
        raise RuntimeError(
            f"cargo package --list -p {crate_name} failed ({proc.returncode}): {proc.stderr.strip()}"
        )
    return [line.strip() for line in proc.stdout.splitlines() if line.strip()]


def has_complete_licence_body(normalized_text: str, family: str) -> bool:
    phrases = LICENCE_BODY_RULES[family]
    return all(phrase in normalized_text for phrase in phrases)


def check_notice_contents(
    crate_name: str,
    notice_path: Path,
    required_licences: set[str] | None = None,
) -> list[str]:
    errors: list[str] = []
    if not notice_path.is_file():
        return [f"{crate_name}: missing {notice_path.name}"]
    text = notice_path.read_text(encoding="utf-8")
    if OUTSIDE_LINK_RE.search(text):
        errors.append(
            f"{crate_name}: NOTICE.md links outside the crate package; embed the licence text directly"
        )

    prose = FENCED_BLOCK_RE.sub("", text)
    prose_supported, prose_unsupported = extract_prose_licences(prose)
    for unknown_lic in sorted(prose_unsupported):
        errors.append(
            f"{crate_name}: NOTICE.md names licence {unknown_lic} which has no body check rule"
        )

    expected_families = set(required_licences or set()) | prose_supported
    normalized = re.sub(r"\s+", " ", text).lower()

    if expected_families:
        for family in sorted(expected_families):
            if not has_complete_licence_body(normalized, family):
                errors.append(
                    f"{crate_name}: NOTICE.md names {family} but omits required {family} licence clauses/disclaimer"
                )
    else:
        if not any(
            has_complete_licence_body(normalized, family)
            for family in LICENCE_BODY_RULES
        ):
            errors.append(f"{crate_name}: NOTICE.md lacks a complete upstream licence body")

    return errors


def cargo_metadata_json(
    root: Path,
    manifest_rel: str = "crates/weavon-cli/Cargo.toml",
) -> dict:
    proc = subprocess.run(
        [
            "cargo",
            "metadata",
            "--format-version=1",
            "--locked",
            "--manifest-path",
            str(root / manifest_rel),
        ],
        cwd=root,
        capture_output=True,
        text=True,
    )
    if proc.returncode != 0:
        raise RuntimeError(
            f"cargo metadata failed ({proc.returncode}): {proc.stderr.strip()}"
        )
    return json.loads(proc.stdout)


def parse_linked_dep_licences(root: Path) -> tuple[set[str] | None, int | None, list[str]]:
    """Read the listed SPDX licence expressions from the linked-dependencies row."""
    notices_path = root / "THIRD_PARTY_NOTICES.md"
    if not notices_path.is_file():
        return None, None, ["THIRD_PARTY_NOTICES.md is missing"]

    for lineno, line in enumerate(notices_path.read_text(encoding="utf-8").splitlines(), 1):
        if not line.startswith("|"):
            continue
        cols = [c.strip() for c in line.strip("|").split("|")]
        if len(cols) < 5 or cols[0] == "Material" or set(cols[0]) <= {"-", " "}:
            continue
        if cols[0].casefold() == LINKED_DEPS_ROW_MATERIAL.casefold():
            expressions = {
                part.strip().strip("`")
                for part in cols[2].split(",")
                if part.strip().strip("`")
            }
            return expressions, lineno, []

    return (
        None,
        None,
        [f"THIRD_PARTY_NOTICES.md: missing row '{LINKED_DEPS_ROW_MATERIAL}'"],
    )


def _active_optional_dep_keys(pkg: dict, enabled_features: set[str]) -> set[str]:
    """Return optional dependency names/renames activated by enabled_features (ignoring weak `dep?/feat`)."""
    active: set[str] = set()
    features = pkg.get("features", {})
    for feat in enabled_features:
        for item in features.get(feat, []):
            if item.startswith("dep:"):
                active.add(item[4:])
            elif "/" in item:
                head = item.split("/", 1)[0]
                if not head.endswith("?"):
                    active.add(head)
            elif item not in features:
                active.add(item)
    return active


def normal_dep_licences(
    meta: dict,
    root_package: str = "weavon-cli",
) -> tuple[dict[str, list[str]], list[str]]:
    """Walk normal dependencies of root_package and group external crates by SPDX licence expression."""
    pkgs = {pkg["id"]: pkg for pkg in meta.get("packages", [])}
    resolve = meta.get("resolve") or {}
    nodes = {node["id"]: node for node in resolve.get("nodes", [])}
    workspace_members = set(meta.get("workspace_members", []))

    root_id = resolve.get("root")
    if not root_id or root_id not in pkgs or pkgs[root_id].get("name") != root_package:
        matches = [
            pid for pid in workspace_members if pid in pkgs and pkgs[pid].get("name") == root_package
        ]
        if not matches:
            matches = [pid for pid, pkg in pkgs.items() if pkg.get("name") == root_package]
        if not matches:
            raise RuntimeError(f"package '{root_package}' not found in cargo metadata")
        root_id = matches[0]

    visited: set[str] = set()
    stack = [root_id]
    while stack:
        nid = stack.pop()
        if nid in visited:
            continue
        visited.add(nid)
        pkg = pkgs[nid]
        node = nodes.get(nid, {})
        active_opt = _active_optional_dep_keys(pkg, set(node.get("features", [])))

        active_pairs: set[tuple[str, str | None]] = set()
        for mdep in pkg.get("dependencies", []):
            if mdep.get("kind") is not None or mdep.get("target") == "cfg(any())":
                continue
            dep_key = mdep.get("rename") or mdep["name"]
            if not mdep.get("optional") or dep_key in active_opt:
                active_pairs.add((mdep["name"], mdep.get("target")))

        for dep in node.get("deps", []):
            dep_pkg_id = dep["pkg"]
            dep_pkg_name = pkgs[dep_pkg_id]["name"]
            for dep_kind in dep.get("dep_kinds", []):
                if dep_kind.get("kind") is None and dep_kind.get("target") != "cfg(any())":
                    if (dep_pkg_name, dep_kind.get("target")) in active_pairs:
                        stack.append(dep_pkg_id)
                        break

    by_licence: dict[str, list[str]] = {}
    errors: list[str] = []
    for pid in sorted(visited):
        if pid in workspace_members:
            continue
        pkg = pkgs[pid]
        label = f"{pkg['name']} {pkg['version']}"
        expr = (pkg.get("license") or "").strip()
        if not expr:
            errors.append(
                f"linked dependency {label} has no SPDX license expression in cargo metadata"
            )
            continue
        by_licence.setdefault(expr, []).append(label)

    for crates in by_licence.values():
        crates.sort()
    return by_licence, errors


def check_linked_dep_licences(
    root: Path,
    meta: dict | None = None,
    root_package: str = "weavon-cli",
) -> list[str]:
    """Verify every normal external dependency licence expression is listed in THIRD_PARTY_NOTICES.md."""
    listed, lineno, errors = parse_linked_dep_licences(root)
    if listed is None:
        return errors

    if meta is None:
        try:
            meta = cargo_metadata_json(root)
        except RuntimeError as err:
            return [str(err)]

    try:
        by_licence, walk_errors = normal_dep_licences(meta, root_package=root_package)
    except RuntimeError as err:
        return [str(err)]

    errors.extend(walk_errors)
    for expr, crates in sorted(by_licence.items()):
        if expr not in listed:
            errors.append(
                f"THIRD_PARTY_NOTICES.md:{lineno}: linked dependency licence expression "
                f"'{expr}' ({', '.join(crates)}) is not listed in '{LINKED_DEPS_ROW_MATERIAL}'"
            )
    return errors


def font_files(root: Path) -> list[PurePosixPath]:
    found = []
    for directory, folders, files in os.walk(root):
        folders[:] = sorted(f for f in folders if f not in FONT_SKIP_DIRS and not f.startswith("."))
        for name in sorted(files):
            if Path(name).suffix.lower() in FONT_SUFFIXES:
                found.append(PurePosixPath(Path(directory, name).relative_to(root).as_posix()))
    return found


def names_font(text: str, path: PurePosixPath) -> bool:
    return any(f"`{name}`" in text for name in (path, path.parent, f"{path.parent}/"))


def check_font_notices(root: Path) -> list[str]:
    notices_path = root / "THIRD_PARTY_NOTICES.md"
    notices = notices_path.read_text(encoding="utf-8") if notices_path.is_file() else ""
    errors = []
    for path in font_files(root):
        if not names_font(notices, path):
            errors.append(f"{path}: no row of THIRD_PARTY_NOTICES.md names this font file or its folder")
        if path.parts[0] == "crates" and len(path.parts) > 2:
            notice_path = root / "crates" / path.parts[1] / "NOTICE.md"
            notice = notice_path.read_text(encoding="utf-8") if notice_path.is_file() else ""
            if not names_font(notice, PurePosixPath(*path.parts[2:])):
                errors.append(f"{path}: crates/{path.parts[1]}/NOTICE.md does not name this font file or its folder")
    return errors


def check_notices(root: Path, run_cargo: bool = True) -> tuple[list[str], list[str]]:
    """Check all covered crates. Returns (checked_crates, errors)."""
    covered, errors = crates_from_root_notices(root)
    source_crates = crates_from_source_markers(root)
    for crate_name, (rel_path, lineno) in sorted(source_crates.items()):
        if crate_name not in covered:
            errors.append(
                f"{rel_path}:{lineno}: crate `{crate_name}` carries third-party material "
                "not listed in THIRD_PARTY_NOTICES.md"
            )
    all_crates = sorted(set(covered) | set(source_crates))

    for crate_name in all_crates:
        crate_dir = root / "crates" / crate_name
        notice_path = crate_dir / "NOTICE.md"
        crate_errors = check_notice_contents(
            crate_name,
            notice_path,
            required_licences=covered.get(crate_name, set()),
        )
        errors.extend(crate_errors)
        if crate_errors:
            continue

        if run_cargo:
            try:
                packaged = cargo_package_list(root, crate_name)
            except RuntimeError as err:
                errors.append(str(err))
                continue
            if "NOTICE.md" not in packaged:
                errors.append(f"{crate_name}: cargo package --list does not include NOTICE.md")

    if run_cargo:
        errors.extend(check_linked_dep_licences(root))
    errors.extend(check_font_notices(root))

    return all_crates, errors


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT, help="Workspace root directory")
    parser.add_argument(
        "--no-cargo",
        action="store_true",
        help="Skip invoking cargo (for synthetic unit tests)",
    )
    args = parser.parse_args(argv)

    if not args.no_cargo and shutil.which("cargo") is None:
        print("notice-check: cargo is not on PATH, so the crate packages were not checked", file=sys.stderr)
        return EXIT_TOOL_MISSING
    checked, errors = check_notices(args.root.resolve(), run_cargo=not args.no_cargo)
    if errors:
        for err in errors:
            print(f"notice-check: {err}", file=sys.stderr)
        return 1
    print(f"notice-check: ok ({len(checked)} crates verified)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
