#!/usr/bin/env python3
"""Check the M1b claims of the container image, the release manifests and a traced conversion.

usage: verify_scratch.py [--dockerfile FILE] [--binary FILE]
       verify_scratch.py --trace-cmd COMMAND...

Without --trace-cmd, the script checks the final stage of the Dockerfile and
the package manifests. The final stage must start FROM scratch, run no
program, copy only to the paths of weavon, its data, /tmp, the CA
certificates and the user files, run as a user other than root, and start
weavon. Each package manager manifest must belong to a channel, and
update_manifests.py must write a new release into it. --binary also checks
that an ELF program has no dynamic loader, so FROM scratch can run it.

--trace-cmd runs COMMAND under strace -f and fails when the command makes a
spawn call or a network call. A spawn call is fork, vfork, clone or clone3
without CLONE_THREAD, or execve or execveat after the first. A network call is
an AF_INET or AF_INET6 socket or connect. strace runs only on Linux. On macOS,
run the check in a Linux container that allows ptrace.

Exit code: 0 when each check passes, 1 when one fails, 2 when a check is
inconclusive.
"""

from __future__ import annotations

import argparse
import json
import re
import shlex
import shutil
import struct
import subprocess
import sys
import tempfile
from dataclasses import dataclass, field
from pathlib import Path, PurePosixPath

import update_manifests

PACKAGING = Path(__file__).resolve().parent
ROOT = PACKAGING.parent
RELEASE_WORKFLOW = ROOT / ".github/workflows/release.yml"

FORBIDDEN = {
    "RUN": "runs a program",
    "SHELL": "sets a shell",
    "ADD": "can download a file",
    "ONBUILD": "adds a step to a later build",
}
ALLOWED_DIRS = ("/usr/local/bin", "/usr/share/doc/weavon", "/data", "/tmp", "/etc/ssl/certs")
ALLOWED_FILES = ("/etc/passwd", "/etc/group")
ROOT_USERS = ("root", "0")


@dataclass(frozen=True)
class Instruction:
    keyword: str
    value: str
    line: int


def instructions(text: str) -> list[Instruction]:
    found: list[Instruction] = []
    pending, start = "", 0
    for number, raw in enumerate(text.splitlines(), 1):
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        if not pending:
            start = number
        if line.endswith("\\"):
            pending += line[:-1] + " "
            continue
        keyword, _, value = (pending + line).partition(" ")
        found.append(Instruction(keyword.upper(), value.strip(), start))
        pending = ""
    return found


def final_stage(steps: list[Instruction]) -> list[Instruction]:
    starts = [index for index, step in enumerate(steps) if step.keyword == "FROM"]
    return steps[starts[-1]:] if starts else []


def allowed(path: str) -> bool:
    plain = path.rstrip("/") or "/"
    return plain in ALLOWED_FILES or any(plain == folder or plain.startswith(folder + "/") for folder in ALLOWED_DIRS)


def exec_form(value: str) -> list[str] | None:
    try:
        parsed = json.loads(value)
    except ValueError:
        return None
    return parsed if isinstance(parsed, list) and all(isinstance(part, str) for part in parsed) else None


def copy_targets(words: list[str], workdir: str) -> list[str]:
    *sources, destination = [word for word in words if not word.startswith("--")]
    target = destination if destination.startswith("/") else str(PurePosixPath(workdir, destination))
    if "--parents" not in words:
        return [target]
    return [str(PurePosixPath(target, source.split("/./", 1)[-1].lstrip("/"))) for source in sources]


def dockerfile_problems(text: str) -> list[str]:
    stage = final_stage(instructions(text))
    if not stage:
        return ["the Dockerfile has no FROM"]
    image = next(word for word in stage[0].value.split() if not word.startswith("--"))
    problems = [] if image == "scratch" else [f"the final stage starts FROM {image}, not FROM scratch"]
    workdir, user, entrypoint = "/", None, None
    for step in stage[1:]:
        where = f"line {step.line}: {step.keyword}"
        if step.keyword in FORBIDDEN:
            problems.append(f"{where} {FORBIDDEN[step.keyword]}")
        elif step.keyword == "WORKDIR":
            workdir = str(PurePosixPath(workdir, step.value))
        elif step.keyword == "COPY":
            problems += [f"{where} writes {target}, which is not an allowed path"
                         for target in copy_targets(exec_form(step.value) or step.value.split(), workdir) if not allowed(target)]
        elif step.keyword == "USER":
            user = step
        elif step.keyword == "ENTRYPOINT":
            entrypoint = step
    if user is None:
        problems.append("the final stage runs as root, because it has no USER")
    elif user.value.split(":")[0] in ROOT_USERS:
        problems.append(f"line {user.line}: USER {user.value} is root")
    if entrypoint is None:
        problems.append("the final stage has no ENTRYPOINT")
    elif (argv := exec_form(entrypoint.value)) is None:
        problems.append(f"line {entrypoint.line}: ENTRYPOINT {entrypoint.value} starts a shell")
    elif not argv or PurePosixPath(argv[0]).name != "weavon":
        problems.append(f"line {entrypoint.line}: ENTRYPOINT starts {argv[0] if argv else 'nothing'}, not weavon")
    return problems


PT_INTERP = 3
ELF_LAYOUT = {
    1: (0x1C, "I", 0x2A, "II8xI"),
    2: (0x20, "Q", 0x36, "I4xQ16xQ"),
}


def binary_problems(data: bytes) -> list[str]:
    if data[:4] != b"\x7fELF" or data[4] not in ELF_LAYOUT:
        return ["the file is not an ELF program, so a Linux image cannot run it"]
    order = "<" if data[5] == 1 else ">"
    table_at, table_kind, size_at, segment = ELF_LAYOUT[data[4]]
    (table,) = struct.unpack_from(order + table_kind, data, table_at)
    size, count = struct.unpack_from(order + "HH", data, size_at)
    for index in range(count):
        kind, offset, length = struct.unpack_from(order + segment, data, table + index * size)
        if kind == PT_INTERP:
            loader = data[offset:offset + length].rstrip(b"\0").decode("utf-8", "replace")
            return [f"the program needs the dynamic loader {loader}, so FROM scratch cannot run it"]
    return []


@dataclass(frozen=True)
class Channel:
    name: str
    manifests: tuple[str, ...] = ()
    release_step: str = ""


CHANNELS = (
    Channel("homebrew-tap", ("homebrew/weavon.rb",)),
    Channel("homebrew-core", ("homebrew-core/weavon.rb",)),
    Channel("scoop", ("scoop/weavon.json",)),
    Channel("winget", ("winget/Weavon.Weavon.yaml", "winget/Weavon.Weavon.installer.yaml", "winget/Weavon.Weavon.locale.en-US.yaml")),
    Channel("deb", release_step="cargo deb"),
    Channel("rpm", release_step="cargo generate-rpm"),
    Channel("aur", ("aur/PKGBUILD",)),
)
TOOLS = {"update_manifests.py", "verify_scratch.py", "test_verify_scratch.py", "linux/install-check.sh"}
MCP_FILES = {"mcp/README.md", "mcp/docker-catalog.yaml", "mcp/server.json", "mcp/test_mcp_manifests.py"}
BREW_CORE = "homebrew-core/weavon.rb"
NEXT_RELEASE = (99, 0, 0)


def rewritten(packaging: Path, names: set[str]) -> set[str]:
    version = ".".join(map(str, NEXT_RELEASE))
    sums = "".join(f"{index:064x}  {update_manifests.archive_name('v' + version, target)}\n" for index, target in enumerate(update_manifests.TARGETS))
    with tempfile.TemporaryDirectory() as work:
        copy = Path(work) / "packaging"
        shutil.copytree(packaging, copy, ignore=shutil.ignore_patterns("__pycache__"))
        update_manifests.update("v" + version, sums, copy, source_sha256="f" * 64, date="2099-01-01")
        return {name for name in names if (copy / name).is_file() and version in (copy / name).read_text(encoding="utf-8")}


def manifest_problems(packaging: Path, channels: tuple[Channel, ...], release: str) -> list[str]:
    named = {name for channel in channels for name in channel.manifests}
    present = {path.relative_to(packaging).as_posix() for path in packaging.rglob("*") if path.is_file() and "__pycache__" not in path.parts}
    updated = rewritten(packaging, named)
    problems = [f"packaging/{name} belongs to no channel" for name in sorted(present - named - TOOLS - MCP_FILES)]
    for channel in channels:
        if channel.release_step:
            if channel.release_step not in release:
                problems.append(f"{channel.name}: .github/workflows/release.yml has no step that runs {channel.release_step}")
        elif not channel.manifests:
            problems.append(f"{channel.name}: packaging/ has no manifest and the release workflow builds no package")
        problems += [f"{channel.name}: update_manifests.py does not update packaging/{name}" for name in channel.manifests if name not in updated]
    formula = packaging / BREW_CORE
    if formula.is_file() and not re.search(r"^class Weavon < Formula$", formula.read_text(encoding="utf-8"), re.M):
        problems.append(f"homebrew-core: packaging/{BREW_CORE} declares no class Weavon, so `brew install weavon` finds no formula")
    return problems


CALL = re.compile(r"^(?:\[pid\s+\d+\]\s*|\d+\s+)?(?P<name>\w+)\((?P<args>.*)$")
INET = ("AF_INET,", "AF_INET6,")


@dataclass
class Trace:
    execs: int = 0
    spawns: list[str] = field(default_factory=list)
    network: list[str] = field(default_factory=list)


def parse_trace(lines: list[str]) -> Trace:
    trace = Trace()
    for line in lines:
        call = CALL.match(line)
        if call is None:
            continue
        name, args = call["name"], call["args"]
        if name in ("execve", "execveat"):
            trace.execs += 1
            if trace.execs > 1:
                trace.spawns.append(line)
        elif name in ("fork", "vfork") or (name in ("clone", "clone3") and "CLONE_THREAD" not in args):
            trace.spawns.append(line)
        elif (name == "socket" and args.startswith(INET)) or (name == "connect" and "sa_family=AF_INET" in args):
            trace.network.append(line)
    return trace


def run_trace(command: list[str]) -> int:
    if shutil.which("strace") is None:
        print("inconclusive: --trace-cmd needs strace, which runs on Linux. On macOS, run the check in a Linux container that allows ptrace.")
        return 2
    with tempfile.TemporaryDirectory() as work:
        log = Path(work) / "strace.log"
        done = subprocess.run(["strace", "-f", "-qq", "-o", str(log), "-e", "trace=process,network", "--", *command])
        trace = parse_trace(log.read_text(encoding="utf-8", errors="replace").splitlines() if log.is_file() else [])
    if trace.execs == 0:
        print("inconclusive: the trace holds no execve, so strace did not trace the command")
        return 2
    for line in trace.spawns:
        print(f"spawn: {line[:200]}")
    for line in trace.network:
        print(f"network: {line[:200]}")
    if done.returncode != 0:
        print(f"fail: the command exited with {done.returncode}")
    print(f"trace: {len(trace.spawns)} spawn calls and {len(trace.network)} network calls in {shlex.join(command)}")
    return 1 if trace.spawns or trace.network or done.returncode != 0 else 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--dockerfile", type=Path, default=ROOT / "Dockerfile")
    parser.add_argument("--binary", type=Path, help="the Linux weavon program that the image copies")
    parser.add_argument("--trace-cmd", nargs=argparse.REMAINDER, metavar="COMMAND", help="trace COMMAND with strace -f")
    args = parser.parse_args(argv)
    if args.trace_cmd is not None:
        if not args.trace_cmd:
            parser.error("--trace-cmd needs a command")
        return run_trace(args.trace_cmd)
    checks = {
        "dockerfile": dockerfile_problems(args.dockerfile.read_text(encoding="utf-8")),
        "manifests": manifest_problems(PACKAGING, CHANNELS, RELEASE_WORKFLOW.read_text(encoding="utf-8")),
    }
    if args.binary:
        checks["binary"] = binary_problems(args.binary.read_bytes())
    for name, problems in checks.items():
        print(f"ok {name}" if not problems else "\n".join(f"fail {name}: {problem}" for problem in problems))
    return 1 if any(checks.values()) else 0


if __name__ == "__main__":
    sys.exit(main())
