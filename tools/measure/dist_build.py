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
import os
import shutil
import subprocess
import sys
import tempfile
from dataclasses import dataclass
from pathlib import Path
from typing import Callable, Mapping


@dataclass(frozen=True)
class SizeStep:
    """Code generation flags that make the program smaller on each target that starts with `prefix`."""

    name: str
    prefix: str
    flags: tuple[str, ...] | Callable[[], tuple[str, ...]]


def bundled_linkers(host: str) -> Path:
    sysroot = subprocess.check_output(["rustc", "--print", "sysroot"], text=True).strip()
    return Path(sysroot) / "lib/rustlib" / host / "bin/gcc-ld"


def apple_link_flags(ld: Path, sdks: list[Path]) -> tuple[str, ...]:
    """Use the first SDK that the Rust linker can read, starting with the selected SDK."""
    if not ld.is_file() or " " in str(ld):
        return ()
    link = [f"-fuse-ld={ld}", "-Wl,--icf=all,-fixup_chains"]
    minimum = DEPLOYMENT_TARGETS["aarch64-apple-darwin"]
    with tempfile.TemporaryDirectory() as tmp:
        for sdk in [None, *sdks]:
            args = link if sdk is None else [*link, "-isysroot", str(sdk)]
            command = [
                "cc", "-arch", "arm64", f"-mmacosx-version-min={minimum}", *args,
                "-x", "c", "-", "-o", str(Path(tmp) / "probe"),
            ]
            probe = subprocess.run(command, input=b"int main(void) { return 0; }\n", capture_output=True)
            if probe.returncode == 0:
                return tuple(f"-Clink-arg={arg}" for arg in args)
    return ()


def apple_icf() -> tuple[str, ...]:
    """Fold identical functions when the bundled linker supports the macOS SDK."""
    if sys.platform != "darwin" or not shutil.which("cc"):
        return ()
    host = host_triple()
    if not host:
        return ()
    linker = bundled_linkers(host) / "ld64.lld"
    sdks = Path("/Library/Developer/CommandLineTools/SDKs")
    alternatives = [] if os.environ.get("SDKROOT") else sorted(sdks.glob("MacOSX*.*.sdk"), reverse=True)
    return apple_link_flags(linker, alternatives)


MERGE_FUNCTIONS = ("-Cllvm-args=-enable-global-merge-func",)

SIZE_STEPS = (
    SizeStep("merge-functions", "aarch64-apple-darwin", MERGE_FUNCTIONS),
    SizeStep("merge-functions", "x86_64-unknown-linux-gnu", MERGE_FUNCTIONS),
    SizeStep("apple-silicon-icf", "aarch64-apple-darwin", apple_icf),
    SizeStep("aarch64-outliner", "aarch64-", ("-Cllvm-args=-homogeneous-prolog-epilog", "-Cllvm-args=-machine-outliner-reruns=1")),
    SizeStep("apple-silicon-copies", "aarch64-apple-darwin", ("-Cllvm-args=-max-store-memcpy=2",)),
    SizeStep(
        "linux-frame-pointers",
        "x86_64-unknown-linux-gnu",
        ("-Cforce-frame-pointers=yes", "-Cllvm-args=-outliner-benefit-threshold=12"),
    ),
    SizeStep("x86-64-linux-outliner", "x86_64-unknown-linux-", ("-Cllvm-args=-enable-machine-outliner",)),
)


DEPLOYMENT_TARGETS = {"aarch64-apple-darwin": "12.0", "x86_64-apple-darwin": "13.0"}


def steps_for(target: str) -> list[SizeStep]:
    return [step for step in SIZE_STEPS if target.startswith(step.prefix)]


def rustflags(target: str, without: str | None = None) -> list[str]:
    """The flags of the size steps of `target`, less the flags of the step named `without`."""
    flags = []
    for step in steps_for(target):
        if step.name != without:
            flags.extend(step.flags() if callable(step.flags) else step.flags)
    return flags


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
        gcc_ld = bundled_linkers(host)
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
    triple = target or host_triple() or ""
    command = ["cargo", "build", *build]
    if link_map is not None:
        flag = f"-Wl,-map,{link_map}" if "-apple-" in triple else f"-Wl,-Map={link_map}"
        command = ["cargo", "rustc", *build, "--", "-C", f"link-arg={flag}"]
    if triple == "aarch64-apple-darwin":
        program = Path(target or "") / "dist" / "weavon"
        return ["bash", str(Path(__file__).with_name("sign_arm64.sh")), str(program), *command]
    return command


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
