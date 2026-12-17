#!/usr/bin/env python3
"""The build of the stripped `dist` weavon program for one target.

`scripts/gate.py` builds the program that CI measures with `build_env`, and
`size_ledger.py --probe STEP` builds it without and with one size step. The
release and benchmark workflows add the flags that `dist_build.py rustflags
TARGET` prints, so the published program and the measured program get the
same code generation.
"""

from __future__ import annotations

import argparse
import shutil
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import Mapping


@dataclass(frozen=True)
class SizeStep:
    """Code generation flags that make the program smaller on each target that starts with `prefix`."""

    name: str
    prefix: str
    flags: tuple[str, ...]


# The x86_64 step has a measured saving only for the Linux targets.
SIZE_STEPS = (
    SizeStep("aarch64-outliner", "aarch64-", ("-Cllvm-args=-homogeneous-prolog-epilog", "-Cllvm-args=-machine-outliner-reruns=1")),
    SizeStep("x86-64-linux-outliner", "x86_64-unknown-linux-", ("-Cllvm-args=-enable-machine-outliner",)),
)


DEPLOYMENT_TARGETS = {"aarch64-apple-darwin": "12.0", "x86_64-apple-darwin": "13.0"}


def steps_for(target: str) -> list[SizeStep]:
    return [step for step in SIZE_STEPS if target.startswith(step.prefix)]


def rustflags(target: str, without: str | None = None) -> list[str]:
    """The flags of the size steps of `target`, less the flags of the step named `without`."""
    return [flag for step in steps_for(target) if step.name != without for flag in step.flags]


def host_triple() -> str | None:
    if shutil.which("rustc") is None:
        return None
    proc = subprocess.run(["rustc", "-vV"], capture_output=True, text=True)
    if proc.returncode != 0:
        return None
    for line in proc.stdout.splitlines():
        if line.startswith("host: "):
            return line.split("host: ", 1)[1].strip()
    return None


def build_env(root: Path, target: str, environ: Mapping[str, str], without: str | None = None) -> dict[str, str]:
    """The variables of the dist build of `target` on this host, as release.yml sets them."""
    env = {"WEAVON_ZOPFLI": "1"}
    if target in DEPLOYMENT_TARGETS:
        env["MACOSX_DEPLOYMENT_TARGET"] = DEPLOYMENT_TARGETS[target]
    flags = [environ.get("RUSTFLAGS", "")]
    host = host_triple()
    if host and "-unknown-linux-" in target:
        env["WEAVON_DIST_LINK"] = "1"
        sysroot = subprocess.check_output(["rustc", "--print", "sysroot"], text=True).strip()
        gcc_ld = Path(sysroot) / "lib/rustlib" / host / "bin/gcc-ld"
        if (gcc_ld / "ld.lld").is_file():
            flags.append(f"-C link-arg=-B{gcc_ld} -C link-arg=-fuse-ld=lld")
    flags += rustflags(target, without)
    cargo_home = environ.get("CARGO_HOME") or str(Path.home() / ".cargo")
    flags.append(f"--remap-path-prefix={cargo_home}/registry/src/= --remap-path-prefix={root}=w")
    env["RUSTFLAGS"] = " ".join(flag for flag in flags if flag)
    return env


def cargo_command(target: str | None, features: str = "default", link_map: Path | None = None) -> list[str]:
    """The dist build of the weavon program; without `target`, for the host into target/dist.

    `cargo rustc` gives the linker map flag to the link of the weavon program
    only, so cargo does not rebuild the other crates.
    """
    selected = ["--target", target] if target else []
    chosen = [] if features == "default" else ["--features", features]
    build = ["--locked", "--profile", "dist", *selected, "-p", "weavon-cli", "--bin", "weavon", *chosen]
    if link_map is None:
        return ["cargo", "build", *build]
    flag = f"-Wl,-map,{link_map}" if "-apple-" in (target or host_triple() or "") else f"-Wl,-Map={link_map}"
    return ["cargo", "rustc", *build, "--", "-C", f"link-arg={flag}"]


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    flags = commands.add_parser("rustflags", help="Print the size step flags of TARGET")
    flags.add_argument("target")
    args = parser.parse_args()
    print(" ".join(rustflags(args.target)))
    return 0


if __name__ == "__main__":
    sys.exit(main())
