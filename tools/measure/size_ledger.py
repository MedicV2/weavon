#!/usr/bin/env python3
"""Binary size ledger and size limits of the Weavon dist build.

Measures the size of the dist program file, and the bytes of each section
from the headers of the Mach-O, ELF or PE file. With --map or --attribute,
it gives the bytes of each crate (see size_breakdown.py).
`spec/size-budgets.json` holds the limits of each target.

    size_ledger.py BINARY                                  measure only
    size_ledger.py BINARY --target T [--features next] [--base-binary BASE]
                                                           check the limits of T, and the growth over BASE
    size_ledger.py --attribute DIR [--target T] [--features next]
                                                           build the program and its linker map into DIR, and measure it
    size_ledger.py --probe STEP [--target T]               build with and without a code generation step
    size_ledger.py --probe NAME --measurements DIR [--probes FILE] [--write]
                                                           bytes that a change adds on each target
    size_ledger.py --check [--probes FILE]                 probes with no number, and the path to each goal
                                                           from the release sizes of measured_record

tools/measure/size_compare.py writes DIR/TARGET.json, one record for each target.
--probes FILE reads more probes from a file outside the repository. It has the
keys "about" and "probes", in the form of spec/size-budgets.json.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tomllib
from collections.abc import Collection
from dataclasses import dataclass, replace
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / "tools/measure"), str(ROOT / "tools")]
import dist_build  # noqa: E402
import paths as repo_paths  # noqa: E402
import size_breakdown  # noqa: E402

BUDGETS = Path("spec/size-budgets.json")
FEATURE_SETS = ("default", "next")
PROBE_KINDS = ("step", "core", "outside")


class BudgetError(ValueError):
    pass


Version = tuple[int, ...]


@dataclass(frozen=True)
class Target:
    budget: dict[str, int]
    goal: int
    reference: int


@dataclass(frozen=True)
class Probe:
    kind: str
    about: str
    bytes: dict[str, int]


@dataclass(frozen=True)
class Budgets:
    growth_limit: int
    goal_from: Version
    reference_from: Version
    measured_record: Path
    targets: dict[str, Target]
    probes: dict[str, Probe]


@dataclass(frozen=True)
class Release:
    tag: str
    bytes: dict[str, int]


@dataclass(frozen=True)
class ProbeFile:
    path: Path
    raw: dict


@dataclass(frozen=True)
class Measurement:
    target: str
    base: int
    candidate: int


@dataclass(frozen=True)
class Verdict:
    ok: bool
    text: str


def parse_version(text: str) -> Version:
    if not re.fullmatch(r"\d+(?:\.\d+)*", text):
        raise BudgetError(f"{text!r} is not a version")
    return tuple(int(part) for part in text.split("."))


def _int(value: object, where: str) -> int:
    if not isinstance(value, int) or isinstance(value, bool) or value < 0:
        raise BudgetError(f"{where} must be a whole number of bytes, not {value!r}")
    return value


def parse_budgets(raw: dict) -> Budgets:
    try:
        targets = {}
        for name, entry in raw["targets"].items():
            extra = set(entry) - {"budget", "goal", "reference", "issue"}
            if extra:
                raise BudgetError(f"targets.{name} has unknown keys: {', '.join(sorted(extra))}")
            if sorted(entry["budget"]) != sorted(FEATURE_SETS):
                raise BudgetError(f"targets.{name}.budget must have the feature sets {', '.join(FEATURE_SETS)}")
            targets[name] = Target(
                budget={f: _int(entry["budget"][f], f"targets.{name}.budget.{f}") for f in FEATURE_SETS},
                goal=_int(entry["goal"], f"targets.{name}.goal"),
                reference=_int(entry["reference"], f"targets.{name}.reference"),
            )
        return Budgets(
            growth_limit=_int(raw["growth_limit"], "growth_limit"),
            goal_from=parse_version(raw["goal_from"]),
            reference_from=parse_version(raw["reference_from"]),
            measured_record=Path(raw["measured_record"]),
            targets=targets,
            probes=parse_probes(raw["probes"], targets),
        )
    except KeyError as missing:
        raise BudgetError(f"missing key {missing}") from None
    except (AttributeError, TypeError) as error:
        raise BudgetError(f"unexpected value: {error}") from None


def parse_probes(entries: dict, targets: Collection[str]) -> dict[str, Probe]:
    probes = {}
    for name, entry in entries.items():
        if entry["kind"] not in PROBE_KINDS:
            raise BudgetError(f"probes.{name}.kind must be one of {', '.join(PROBE_KINDS)}")
        stray = sorted(set(entry["bytes"]) - set(targets))
        if stray:
            raise BudgetError(f"probes.{name}.bytes names targets with no limits: {', '.join(stray)}")
        for target, value in entry["bytes"].items():
            if not isinstance(value, int) or isinstance(value, bool):
                raise BudgetError(f"probes.{name}.bytes.{target} must be a whole number, not {value!r}")
        probes[name] = Probe(kind=entry["kind"], about=str(entry["about"]), bytes=dict(entry["bytes"]))
    return probes


def read_probe_file(path: Path, budgets: Budgets) -> tuple[ProbeFile, dict[str, Probe]]:
    raw = json.loads(path.read_text(encoding="utf-8"))
    try:
        extra = sorted(set(raw) - {"about", "probes"})
        if extra:
            raise BudgetError(f"unknown keys: {', '.join(extra)}")
        probes = parse_probes(raw["probes"], budgets.targets)
    except KeyError as missing:
        raise BudgetError(f"missing key {missing}") from None
    except (AttributeError, TypeError) as error:
        raise BudgetError(f"unexpected value: {error}") from None
    again = sorted(set(probes) & set(budgets.probes))
    if again:
        raise BudgetError(f"repeats probes of {BUDGETS.as_posix()}: {', '.join(again)}")
    return ProbeFile(path, raw), probes


def read_release(path: Path) -> Release:
    raw = json.loads(path.read_text(encoding="utf-8"))
    try:
        assets = raw["release_assets"]
        return Release(
            tag=str(assets["tag"]),
            bytes={str(a["target"]): _int(a["binary_bytes"], f"{a['target']}.binary_bytes") for a in assets["targets"]},
        )
    except KeyError as missing:
        raise BudgetError(f"missing key {missing}") from None
    except TypeError as error:
        raise BudgetError(f"unexpected value: {error}") from None


def read_measurement(path: Path) -> Measurement:
    raw = json.loads(path.read_text(encoding="utf-8"))
    try:
        return Measurement(
            target=str(raw["target"]),
            base=_int(raw["base"]["bytes"], "base.bytes"),
            candidate=_int(raw["candidate"]["bytes"], "candidate.bytes"),
        )
    except KeyError as missing:
        raise BudgetError(f"missing key {missing}") from None
    except TypeError as error:
        raise BudgetError(f"unexpected value: {error}") from None


def declares_feature(source: Path, features: str) -> bool:
    if features == "default":
        return True
    manifest = tomllib.loads((source / "crates/weavon-cli/Cargo.toml").read_text(encoding="utf-8"))
    return features in manifest.get("features", {})


def dump_budgets(raw: dict) -> str:
    lines = ["{"]
    keys = list(raw)
    for i, key in enumerate(keys):
        comma = "," if i < len(keys) - 1 else ""
        value = raw[key]
        if key in ("targets", "probes"):
            lines.append(f"  {json.dumps(key)}: {{")
            names = list(value)
            for j, name in enumerate(names):
                inner = "," if j < len(names) - 1 else ""
                lines.append(f"    {json.dumps(name)}: {json.dumps(value[name])}{inner}")
            lines.append(f"  }}{comma}")
        else:
            text = json.dumps(value, indent=2).replace("\n", "\n  ")
            lines.append(f"  {json.dumps(key)}: {text}{comma}")
    lines.append("}")
    return "\n".join(lines) + "\n"


def workspace_version(root: Path) -> Version:
    cargo = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))
    return parse_version(cargo["workspace"]["package"]["version"])


def size_verdicts(
    budgets: Budgets,
    target: str,
    features: str,
    version: Version,
    size: int,
    base_size: int | None = None,
) -> list[Verdict]:
    limits = budgets.targets[target]
    budget = limits.budget[features]
    where = f"{target} ({features})"
    verdicts = [Verdict(size <= budget, f"stripped size {size:,} B, budget {budget:,} B of {where} ({budget - size:+,} B)")]
    if version >= budgets.goal_from:
        verdicts.append(Verdict(size < limits.goal, f"stripped size {size:,} B, goal under {limits.goal:,} B for {target}"))
    if version >= budgets.reference_from:
        verdicts.append(Verdict(size < limits.reference, f"stripped size {size:,} B, reference under {limits.reference:,} B for {target}"))
    if base_size is not None:
        growth = size - base_size
        verdicts.append(Verdict(
            growth <= budgets.growth_limit,
            f"growth {growth:+,} B over the base ({base_size:,} B), limit +{budgets.growth_limit:,} B",
        ))
        if -growth > budgets.growth_limit:
            lowest = size + budgets.growth_limit
            verdicts.append(Verdict(
                budget <= lowest,
                f"a saving of {-growth:,} B must lower the budget. Set targets.{target}.budget.{features} "
                f"in {BUDGETS.as_posix()} to {lowest:,} B or less (now {budget:,} B)",
            ))
    return verdicts


def record_probe(raw: dict, name: str, deltas: dict[str, int], targets: Collection[str]) -> None:
    merged = {**raw["probes"][name]["bytes"], **deltas}
    raw["probes"][name]["bytes"] = {t: merged[t] for t in targets if t in merged}


def missing_numbers(budgets: Budgets) -> dict[str, list[str]]:
    return {
        name: missing
        for name, probe in budgets.probes.items()
        if (missing := [t for t in budgets.targets if t not in probe.bytes])
    }


def goal_path(budgets: Budgets, release: Release) -> list[str]:
    absent = [t for t in budgets.targets if t not in release.bytes]
    if absent:
        raise BudgetError(f"has no release asset of {', '.join(absent)}")
    lines = []
    for target, limits in budgets.targets.items():
        measured = release.bytes[target]
        steps = sum(p.bytes.get(target, 0) for p in budgets.probes.values() if p.kind == "step")
        core = sum(p.bytes.get(target, 0) for p in budgets.probes.values() if p.kind == "core")
        after = measured + steps + core
        lines.append(
            f"{target}: {release.tag} {measured:,} B, steps {steps:+,} B, core {core:+,} B, "
            f"after {after:,} B, goal under {limits.goal:,} B ({after - limits.goal:+,} B)"
        )
    return lines


def probe(step: str, target: str | None, as_json: bool) -> int:
    """Builds the dist binary without and with `step`. Exit 1 when the step saves no byte."""
    triple = target or dist_build.host_triple() or ""
    if step not in {s.name for s in dist_build.steps_for(triple)}:
        print(f"error: the size step {step} does not apply to {triple or 'an unknown host'}", file=sys.stderr)
        return 2
    binary = repo_paths.cargo_target_dir(root=ROOT) / (target or "") / "dist" / "weavon"
    sizes: dict[str, int] = {}
    for variant, without in (("without", step), ("with", None)):
        env = {**os.environ, **dist_build.build_env(ROOT, triple, os.environ, without=without)}
        if subprocess.run(dist_build.cargo_command(target), cwd=ROOT, env=env).returncode != 0:
            print(f"error: the dist build {variant} {step} failed", file=sys.stderr)
            return 2
        sizes[variant] = binary.stat().st_size
    saved = sizes["without"] - sizes["with"]
    if as_json:
        print(json.dumps({"probe": step, "target": triple, "without_bytes": sizes["without"],
                          "with_bytes": sizes["with"], "saved_bytes": saved}, indent=2, sort_keys=True))
    else:
        print(f"probe {step} on {triple}: {sizes['without']:,} B without, {sizes['with']:,} B with, "
              f"{saved:,} B saved ({saved / sizes['without']:.2%})")
    return 0 if saved > 0 else 1


def attribute(root: Path, folder: Path, target: str | None, features: str) -> tuple[Path, Path] | None:
    triple = target or dist_build.host_triple() or ""
    if "-windows-" in triple:
        print(f"error: size_breakdown.py reads no linker map of {triple}", file=sys.stderr)
        return None
    folder.mkdir(parents=True, exist_ok=True)
    env = {**os.environ, **dist_build.build_env(root, triple, os.environ)}
    linker_map = folder.absolute() / "weavon.map"
    command = dist_build.cargo_command(triple, features, linker_map)
    if subprocess.run(command, cwd=root, env=env).returncode != 0:
        print("error: the dist build with a linker map failed", file=sys.stderr)
        return None
    binary = folder / "weavon"
    shutil.copy2(repo_paths.cargo_target_dir(root=root) / triple / "dist" / "weavon", binary)
    return binary, linker_map


def run_probe(args: argparse.Namespace, files: list[ProbeFile], budgets: Budgets) -> int:
    name = args.probe
    owner = next((f for f in files if name in f.raw["probes"]), None)
    if owner is None:
        print(f"error: no probe {name!r} in {', '.join(f.path.as_posix() for f in files)}. Add it to probes first.", file=sys.stderr)
        return 1
    deltas: dict[str, int] = {}
    missing = []
    for target in budgets.targets:
        record = args.measurements / f"{target}.json"
        if not record.is_file():
            missing.append(target)
            print(f"{name} {target}: not measured (no {record})")
            continue
        try:
            measured = read_measurement(record)
        except (OSError, json.JSONDecodeError, BudgetError) as error:
            print(f"error: {record}: {error}", file=sys.stderr)
            return 2
        if measured.target != target:
            print(f"error: {record} is the record of {measured.target}", file=sys.stderr)
            return 2
        deltas[target] = measured.candidate - measured.base
        print(f"{name} {target}: base {measured.base:,} B, candidate {measured.candidate:,} B, {deltas[target]:+,} B")
    if args.write and deltas:
        record_probe(owner.raw, name, deltas, budgets.targets)
        owner.path.write_text(dump_budgets(owner.raw), encoding="utf-8")
        print(f"wrote probe {name} for {len(deltas)} of {len(budgets.targets)} targets to {owner.path.as_posix()}")
    if missing:
        print(f"FAIL: probe {name} has no number for {len(missing)} of {len(budgets.targets)} targets", file=sys.stderr)
        return 1
    return 0


def run_check(budgets: Budgets, root: Path) -> int:
    record = root / budgets.measured_record
    try:
        path = goal_path(budgets, read_release(record))
    except (OSError, json.JSONDecodeError, BudgetError) as error:
        print(f"error: measured_record {record}: {error}", file=sys.stderr)
        return 2
    missing = missing_numbers(budgets)
    for name, targets in missing.items():
        probe = budgets.probes[name]
        print(f"{name} ({probe.kind}): no number for {', '.join(targets)}")
    for line in path:
        print(line)
    if missing:
        print(f"FAIL: {len(missing)} of {len(budgets.probes)} probes have a target with no measured number", file=sys.stderr)
        return 1
    print(f"PASS: each of {len(budgets.probes)} probes has a measured number on each target")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("binary", type=Path, nargs="?", help="Path to the built weavon binary")
    parser.add_argument("--root", type=Path, default=ROOT, help="Checkout with Cargo.toml and spec/size-budgets.json")
    parser.add_argument("--target", help="Check the limits of TARGET in spec/size-budgets.json")
    parser.add_argument("--features", choices=FEATURE_SETS, default="default", help="Feature set of the binary")
    parser.add_argument("--base-binary", type=Path, help="Binary of the base revision. Fail when the growth is above the limit.")
    parser.add_argument("--probe", metavar="NAME", help="Measure a build step or read probe NAME from --measurements")
    parser.add_argument("--measurements", type=Path, metavar="DIR", help="Folder of the TARGET.json records of size_compare.py")
    parser.add_argument("--probes", type=Path, metavar="FILE", help="More probes, from a file outside the repository")
    parser.add_argument("--write", action="store_true", help="Record the numbers of --probe in the file that holds the probe")
    parser.add_argument("--check", action="store_true", help="List the probes with no number and the path to each goal")
    parser.add_argument("--map", type=Path, help="Linker map of the binary, in a format that size_breakdown.py reads")
    parser.add_argument("--attribute", type=Path, metavar="DIR", help="Build the dist program with its linker map into DIR")
    parser.add_argument("--json", action="store_true", help="Emit JSON output")
    parser.add_argument("--tsv", type=Path, help="Write per-crate TSV ledger when --map is given")
    args = parser.parse_args(argv)

    modes = sum((args.binary is not None, args.attribute is not None, args.probe is not None, args.check))
    if modes != 1:
        parser.error("give one of BINARY, --attribute DIR, --probe NAME or --check")
    if args.attribute is not None and args.map is not None:
        parser.error("--attribute writes its own map, so give no --map")
    if args.probe and args.measurements is None:
        if args.probe not in {step.name for step in dist_build.SIZE_STEPS} or args.write or args.probes:
            parser.error("--probe needs --measurements DIR")
        return probe(args.probe, args.target, args.json)
    if args.base_binary is not None and args.target is None:
        parser.error("--base-binary needs --target")

    try:
        raw = json.loads((args.root / BUDGETS).read_text(encoding="utf-8"))
        budgets = parse_budgets(raw)
    except (OSError, json.JSONDecodeError, BudgetError) as error:
        print(f"error: {args.root / BUDGETS}: {error}", file=sys.stderr)
        return 2
    files = [ProbeFile(args.root / BUDGETS, raw)]
    if args.probes is not None:
        try:
            private, probes = read_probe_file(args.probes, budgets)
        except (OSError, json.JSONDecodeError, BudgetError) as error:
            print(f"error: {args.probes}: {error}", file=sys.stderr)
            return 2
        files.append(private)
        budgets = replace(budgets, probes={**budgets.probes, **probes})
    if args.check:
        return run_check(budgets, args.root)
    if args.probe:
        return run_probe(args, files, budgets)

    if args.target is not None and args.target not in budgets.targets:
        print(f"error: {BUDGETS.as_posix()} has no limits for {args.target}", file=sys.stderr)
        return 2
    if args.attribute is not None:
        built = attribute(args.root, args.attribute, args.target, args.features)
        if built is None:
            return 2
        args.binary, args.map = built
    for binary in (args.binary, args.base_binary):
        if binary is not None and not binary.is_file():
            print(f"error: binary not found: {binary}", file=sys.stderr)
            return 2

    try:
        data = args.binary.read_bytes()
        map_text = args.map.read_text(encoding="utf-8", errors="replace") if args.map else None
        attribution = size_breakdown.build_report(args.binary.name, data, map_text)["map"] if map_text is not None else {}
    except (OSError, size_breakdown.BreakdownError) as error:
        print(f"error: {args.binary}: {error}", file=sys.stderr)
        return 2
    try:
        sections = {s.name: s.size for s in size_breakdown.parse_executable(data).sections}
    except size_breakdown.BreakdownError:
        sections = {}
    stripped_bytes = len(data)
    crates = attribution.get("crates", {})

    if args.tsv and crates:
        lines = ["crate\tbytes"] + [f"{k}\t{v}" for k, v in crates.items()]
        args.tsv.write_text("\n".join(lines) + "\n")

    verdicts: list[Verdict] = []
    if args.target is not None:
        base_bytes = args.base_binary.stat().st_size if args.base_binary else None
        verdicts = size_verdicts(budgets, args.target, args.features, workspace_version(args.root), stripped_bytes, base_bytes)

    report = {
        "binary": str(args.binary),
        "stripped_bytes": stripped_bytes,
        "stripped_mb": round(stripped_bytes / 1_000_000, 3),
        "stripped_mib": round(stripped_bytes / (1024 * 1024), 3),
        "sections": sections,
        "map": attribution,
        "limits": [{"ok": v.ok, "text": v.text} for v in verdicts],
    }

    if args.json:
        print(json.dumps(report, indent=2, sort_keys=True))
    else:
        print(f"Binary:          {args.binary}")
        print(
            f"Stripped size:   {stripped_bytes:,} B "
            f"({stripped_bytes / 1_000_000:.3f} MB / {stripped_bytes / (1024 * 1024):.3f} MiB)"
        )
        for key in ("__TEXT,__text", "__TEXT,__const", "__TEXT,__cstring", "__DATA_CONST,__const", "__DATA,__data"):
            if key in sections:
                print(f"  {key:22s} {sections[key]:>10,} B")
        if "sections" in attribution:
            print("", *size_breakdown.render_sections(attribution), sep="\n")
        elif crates:
            print("\nTop crates from linker map:")
            for k, v in list(crates.items())[:20]:
                print(f"  {k:28s} {v:>10,} B")
        for verdict in verdicts:
            print(f"{'PASS' if verdict.ok else 'FAIL'}: {verdict.text}", file=sys.stdout if verdict.ok else sys.stderr)

    return 0 if all(v.ok for v in verdicts) else 1


if __name__ == "__main__":
    raise SystemExit(main())
