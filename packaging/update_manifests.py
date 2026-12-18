#!/usr/bin/env python3
"""Writes the version and the SHA-256 values of a release into the package manifests.

    python3 packaging/update_manifests.py v0.3.1 SHA256SUMS.txt --source-sha256 SHA256

Use SHA256SUMS.txt from the GitHub Release to replace the hashes. The file has
one "<sha256>  <archive name>" line for each archive. The script changes each
manifest of MANIFESTS. It changes no file when an archive of the release has no
checksum or when a manifest does not have the expected lines.

The homebrew-core formula builds the source archive of the tag, and
SHA256SUMS.txt does not list that archive. Give its SHA-256 with
--source-sha256. Without the option, the script keeps the formula of the old
release. --release-date sets the ReleaseDate of the winget installer manifest.
The default is the date of today in UTC.
"""

from __future__ import annotations

import argparse
import datetime
import json
import re
import sys
from collections.abc import Callable
from dataclasses import dataclass
from pathlib import Path

PACKAGING = Path(__file__).resolve().parent
RELEASES = "https://github.com/weavon/weavon/releases/download"
SOURCE_ARCHIVES = "https://github.com/weavon/weavon/archive/refs/tags"
RELEASE_PAGES = "https://github.com/weavon/weavon/releases/tag"
HOMEBREW_TARGETS = (
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
    "aarch64-unknown-linux-gnu",
    "x86_64-unknown-linux-gnu",
)
SCOOP_TARGET = "x86_64-pc-windows-msvc"
AUR_TARGETS = {"x86_64": "x86_64-unknown-linux-musl", "aarch64": "aarch64-unknown-linux-musl"}
TARGETS = (*HOMEBREW_TARGETS, SCOOP_TARGET, *AUR_TARGETS.values())
BREW_CORE = "homebrew-core/weavon.rb"
TAG = re.compile(r"v(\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?)")
HASH = re.compile(r"[0-9a-f]{64}")
DATE = re.compile(r"\d{4}-\d{2}-\d{2}")


class ManifestError(Exception):
    """An input or a manifest that the script cannot use."""


@dataclass(frozen=True)
class Release:
    tag: str
    hashes: dict[str, str]
    source_sha256: str | None
    date: str

    @property
    def version(self) -> str:
        return self.tag[1:]

    def url(self, target: str) -> str:
        return f"{RELEASES}/{self.tag}/{archive_name(self.tag, target)}"


def archive_name(tag: str, target: str) -> str:
    extension = "zip" if "windows" in target else "tar.gz"
    return f"weavon-{tag}-{target}.{extension}"


def read_sums(text: str) -> dict[str, str]:
    """Returns the hash of each archive name in a SHA256SUMS.txt text."""
    sums = {}
    for number, line in enumerate(text.splitlines(), start=1):
        if not line.strip():
            continue
        parts = line.split()
        if len(parts) != 2 or not HASH.fullmatch(parts[0].lower()):
            raise ManifestError(f"line {number} of the checksum file does not have the form '<sha256>  <name>'")
        sums[parts[1].lstrip("*")] = parts[0].lower()
    return sums


def wanted_hashes(tag: str, sums: dict[str, str]) -> dict[str, str]:
    """Returns the hash of each target, or raises with each missing archive."""
    missing = [archive_name(tag, t) for t in TARGETS if archive_name(tag, t) not in sums]
    if missing:
        raise ManifestError("the checksum file has no line for " + ", ".join(missing))
    return {t: sums[archive_name(tag, t)] for t in TARGETS}


def set_value(text: str, pattern: str, value: str, what: str) -> str:
    matches = list(re.finditer(pattern, text, re.M))
    if len(matches) != 1:
        raise ManifestError(f"{what} has {len(matches)} lines that match {pattern}, not 1")
    start, end = matches[0].span("value")
    return text[:start] + value + text[end:]


def update_formula(text: str, release: Release) -> str:
    text = set_value(text, r'^\s*version "(?P<value>[^"]*)"', release.version, "the Homebrew formula")
    for target in HOMEBREW_TARGETS:
        pattern = re.compile(
            r'^(\s*url ")[^"]*-' + re.escape(target) + r'\.tar\.gz(")\n(\s*sha256 ")[^"]*(")',
            re.M,
        )
        text, count = pattern.subn(
            lambda m: f"{m[1]}{release.url(target)}{m[2]}\n{m[3]}{release.hashes[target]}{m[4]}", text
        )
        if count != 1:
            raise ManifestError(f"the Homebrew formula has no url and sha256 lines for {target}")
    return text


def update_core_formula(text: str, release: Release) -> str:
    if release.source_sha256 is None:
        return text
    text = set_value(text, r'^\s*url "(?P<value>[^"]*)"', f"{SOURCE_ARCHIVES}/{release.tag}.tar.gz", "the homebrew-core formula")
    return set_value(text, r'^\s*sha256 "(?P<value>[^"]*)"', release.source_sha256, "the homebrew-core formula")


def update_scoop(text: str, release: Release) -> str:
    manifest = json.loads(text)
    try:
        arch = manifest["architecture"]["64bit"]
    except (KeyError, TypeError):
        raise ManifestError("the Scoop manifest has no architecture.64bit object") from None
    name = archive_name(release.tag, SCOOP_TARGET)
    manifest["version"] = release.version
    arch["url"] = release.url(SCOOP_TARGET)
    arch["hash"] = release.hashes[SCOOP_TARGET]
    arch["extract_dir"] = name.removesuffix(".zip")
    return json.dumps(manifest, indent=4, ensure_ascii=False) + "\n"


def winget(**fields: Callable[[Release], str]) -> Callable[[str, Release], str]:
    def rewrite(text: str, release: Release) -> str:
        for key, value in fields.items():
            text = set_value(text, rf"^\s*(?:- )?{key}: (?P<value>.*)$", value(release), "the winget manifest")
        return text

    return rewrite


def update_pkgbuild(text: str, release: Release) -> str:
    if "-" in release.version:
        raise ManifestError(f"the AUR PKGBUILD cannot take {release.version}, because pkgver allows no hyphen")
    old = re.search(r"^pkgver=(\S*)$", text, re.M)
    text = set_value(text, r"^pkgver=(?P<value>\S*)$", release.version, "the AUR PKGBUILD")
    if old is None or old[1] != release.version:
        text = set_value(text, r"^pkgrel=(?P<value>\S*)$", "1", "the AUR PKGBUILD")
    for arch, target in AUR_TARGETS.items():
        text = set_value(text, rf"^sha256sums_{arch}=\('(?P<value>[^']*)'\)$", release.hashes[target], "the AUR PKGBUILD")
    return text


def package_version(release: Release) -> str:
    return release.version


MANIFESTS: dict[str, Callable[[str, Release], str]] = {
    "homebrew/weavon.rb": update_formula,
    BREW_CORE: update_core_formula,
    "scoop/weavon.json": update_scoop,
    "winget/Weavon.Weavon.yaml": winget(PackageVersion=package_version),
    "winget/Weavon.Weavon.installer.yaml": winget(
        PackageVersion=package_version,
        RelativeFilePath=lambda r: archive_name(r.tag, SCOOP_TARGET).removesuffix(".zip") + "\\weavon.exe",
        ReleaseDate=lambda r: r.date,
        InstallerUrl=lambda r: r.url(SCOOP_TARGET),
        InstallerSha256=lambda r: r.hashes[SCOOP_TARGET].upper(),
    ),
    "winget/Weavon.Weavon.locale.en-US.yaml": winget(
        PackageVersion=package_version,
        ReleaseNotesUrl=lambda r: f"{RELEASE_PAGES}/{r.tag}",
    ),
    "aur/PKGBUILD": update_pkgbuild,
}


def update(
    tag: str,
    sums_text: str,
    packaging: Path = PACKAGING,
    source_sha256: str | None = None,
    date: str | None = None,
) -> list[Path]:
    if not TAG.fullmatch(tag):
        raise ManifestError(f"Use a release tag such as v0.3.1. Received {tag!r}.")
    if source_sha256 is not None and not HASH.fullmatch(source_sha256.lower()):
        raise ManifestError(f"--source-sha256 needs 64 hexadecimal digits. Received {source_sha256!r}.")
    date = date or datetime.datetime.now(datetime.timezone.utc).date().isoformat()
    if not DATE.fullmatch(date):
        raise ManifestError(f"--release-date needs the form YYYY-MM-DD. Received {date!r}.")
    source = source_sha256.lower() if source_sha256 is not None else None
    release = Release(tag, wanted_hashes(tag, read_sums(sums_text)), source, date)
    texts = {}
    for name, rewrite in MANIFESTS.items():
        old = (packaging / name).read_text(encoding="utf-8")
        texts[packaging / name] = (old, rewrite(old, release))
    changed = [path for path, (old, new) in texts.items() if new != old]
    for path in changed:
        path.write_text(texts[path][1], encoding="utf-8")
    return changed


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Write the release hashes into the package manifests.")
    parser.add_argument("tag", help="the release tag, for example v0.3.1")
    parser.add_argument("sums", type=Path, help="the SHA256SUMS.txt file of the release")
    parser.add_argument("--source-sha256", help="the SHA-256 of the source archive of the tag, for the homebrew-core formula")
    parser.add_argument("--release-date", help="the ReleaseDate of the winget manifest, for example 2026-12-12")
    parser.add_argument("--packaging-dir", type=Path, default=PACKAGING, help=argparse.SUPPRESS)
    args = parser.parse_args(argv)
    try:
        sums_text = args.sums.read_text(encoding="utf-8")
        paths = update(args.tag, sums_text, args.packaging_dir, args.source_sha256, args.release_date)
    except (ManifestError, OSError, json.JSONDecodeError) as error:
        print(f"update_manifests: error: {error}", file=sys.stderr)
        return 1
    for path in paths:
        print(f"updated {path}")
    if args.source_sha256 is None:
        print(f"kept {args.packaging_dir / BREW_CORE}. Give --source-sha256 to update it.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
