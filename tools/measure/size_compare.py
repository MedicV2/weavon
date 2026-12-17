#!/usr/bin/env python3
"""Measure the dist binary of a base commit and a candidate commit for one target.

Each commit builds with the steps of its own release workflow, so each number is
the size that a release of that commit gives. The tool checks out each commit in
ROOT one after the other, so run it in a clean checkout. The build of the
candidate comes last, and the checkout then goes back to where it started.

    size_compare.py --target T --base REF --candidate REF [--features next] --out DIR

The record DIR/T.json gives the stripped bytes of each commit.
size_ledger.py --probe NAME --measurements DIR reads the records.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools"))
sys.path.insert(0, str(ROOT / "scripts"))
import paths  # noqa: E402
import size_ledger  # noqa: E402
import workflow_yaml  # noqa: E402

RELEASE_WORKFLOW = ".github/workflows/release.yml"
RELEASE_JOB = "build"
RELEASE_STEPS = ("Install the Rust toolchain and target", "Build the stripped binary")
DIST_BUILD = re.compile(r"^\s*cargo build .*--profile dist(\s|$)")
MATRIX_TARGET = "${{ matrix.target }}"


class CompareError(RuntimeError):
    pass


def release_build(workflow: str, target: str, features: str) -> tuple[dict[str, str], str]:
    try:
        job = workflow_yaml.loads(workflow)["jobs"][RELEASE_JOB]
    except (workflow_yaml.WorkflowYamlError, KeyError, TypeError) as error:
        raise CompareError(f"{RELEASE_WORKFLOW} has no job {RELEASE_JOB!r} ({error})") from None
    env = dict(job.get("env") or {})
    scripts = []
    for name in RELEASE_STEPS:
        step = next((s for s in job.get("steps") or [] if s.get("name") == name), None)
        if step is None or "run" not in step:
            raise CompareError(f"{RELEASE_WORKFLOW} job {RELEASE_JOB!r} has no run step {name!r}")
        if "if" in step:
            raise CompareError(f"{RELEASE_WORKFLOW} step {name!r} has a condition that this tool cannot evaluate")
        env.update(step.get("env") or {})
        scripts.append(step["run"].rstrip("\n"))
    lines = "\n".join(scripts).splitlines()
    if features != "default":
        builds = [i for i, line in enumerate(lines) if DIST_BUILD.match(line)]
        if len(builds) != 1:
            raise CompareError(f"{RELEASE_WORKFLOW} has {len(builds)} dist builds, not 1, so --features has no place")
        lines[builds[0]] += f" --features {features}"
    script = "\n".join(lines) + "\n"
    resolved = {}
    for key, value in env.items():
        value = value.replace(MATRIX_TARGET, target)
        if "${{" in value:
            raise CompareError(f"{RELEASE_WORKFLOW} env {key} has an expression that this tool cannot evaluate")
        resolved[key] = value
    return resolved, script


def git(root: Path, *args: str) -> str:
    proc = subprocess.run(["git", *args], cwd=root, capture_output=True, text=True)
    if proc.returncode != 0:
        raise CompareError(f"git {' '.join(args)}: {proc.stderr.strip()}")
    return proc.stdout.strip()


def commit_of(root: Path, ref: str) -> str:
    for name in (ref, f"origin/{ref}"):
        proc = subprocess.run(["git", "rev-parse", "--verify", "--quiet", f"{name}^{{commit}}"], cwd=root, capture_output=True, text=True)
        if proc.returncode == 0:
            return proc.stdout.strip()
    raise CompareError(f"no commit {ref!r}")


def build(root: Path, ref: str, commit: str, target: str, features: str) -> dict:
    git(root, "checkout", "--quiet", "--detach", commit)
    built = features if size_ledger.declares_feature(root, features) else "default"
    env, script = release_build((root / RELEASE_WORKFLOW).read_text(encoding="utf-8"), target, built)
    bash = shutil.which("bash")
    if bash is None:
        raise CompareError("bash is not on PATH")
    proc = subprocess.run([bash, "--noprofile", "--norc", "-eo", "pipefail", "-c", script], cwd=root, env={**os.environ, **env})
    if proc.returncode != 0:
        raise CompareError(f"the release build of {ref} ({commit[:12]}) for {target} failed with exit code {proc.returncode}")
    binary = paths.cargo_target_dir(root=root) / target / "dist" / ("weavon.exe" if "-windows-" in target else "weavon")
    if not binary.is_file():
        raise CompareError(f"the release build of {ref} wrote no {binary}")
    return {"ref": ref, "commit": commit, "features": built, "bytes": binary.stat().st_size}


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--root", type=Path, default=ROOT, help="Checkout to build in")
    parser.add_argument("--target", required=True, help="Target triple of the build")
    parser.add_argument("--base", required=True, metavar="REF", help="Base commit, branch or tag")
    parser.add_argument("--candidate", required=True, metavar="REF", help="Candidate commit, branch or tag")
    parser.add_argument("--features", choices=size_ledger.FEATURE_SETS, default="default", help="Feature set of both builds")
    parser.add_argument("--out", type=Path, required=True, metavar="DIR", help="Folder of the TARGET.json record")
    args = parser.parse_args(argv)

    root = args.root.resolve()
    try:
        if git(root, "status", "--porcelain", "--untracked-files=no"):
            raise CompareError(f"{root} has changes that a checkout would lose")
        start = git(root, "rev-parse", "--abbrev-ref", "HEAD")
        start = git(root, "rev-parse", "HEAD") if start == "HEAD" else start
        commits = {"base": (args.base, commit_of(root, args.base)), "candidate": (args.candidate, commit_of(root, args.candidate))}
        sides = {}
        try:
            for side, (ref, commit) in commits.items():
                sides[side] = build(root, ref, commit, args.target, args.features)
        finally:
            git(root, "checkout", "--quiet", start)
    except (CompareError, OSError) as error:
        print(f"error: {error}", file=sys.stderr)
        return 2
    record = {"target": args.target, **sides}
    args.out.mkdir(parents=True, exist_ok=True)
    (args.out / f"{args.target}.json").write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8")
    base, candidate = sides["base"]["bytes"], sides["candidate"]["bytes"]
    print(f"{args.target}: base {base:,} B, candidate {candidate:,} B, {candidate - base:+,} B")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
