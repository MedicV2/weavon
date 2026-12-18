from __future__ import annotations

import contextlib
import io
import os
import shutil
import struct
import subprocess
import tempfile
import textwrap
import tomllib
import unittest
from pathlib import Path
from unittest import mock

import verify_scratch as V

PACKAGING = Path(__file__).resolve().parent

SCRATCH = textwrap.dedent("""\
    # syntax=docker/dockerfile:1
    FROM rust:1 AS build
    RUN cargo build --release \\
     && cp target/release/weavon /weavon
    FROM scratch
    COPY --from=build /weavon /usr/local/bin/weavon
    COPY --from=build /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/
    COPY --from=build --chown=65532:65532 /out/data/ /data/
    COPY ["passwd", "/etc/passwd"]
    WORKDIR /data
    USER 65532:65532
    ENTRYPOINT ["weavon"]
    CMD ["--help"]
    """)


def dockerfile(*changes: tuple[str, str]) -> str:
    text = SCRATCH
    for old, new in changes:
        assert old in text, old
        text = text.replace(old, new)
    return text


def elf(interpreter: bytes | None, wide: bool = True, order: str = "<") -> bytes:
    header_size, entry_size = (64, 56) if wide else (52, 32)
    segments = [(1, 0, 0)]
    tail = b""
    if interpreter is not None:
        tail = interpreter + b"\0"
        segments.append((3, header_size + entry_size * 2, len(tail)))
    ident = b"\x7fELF" + bytes([2 if wide else 1, 1 if order == "<" else 2, 1]) + bytes(9)
    if wide:
        header = struct.pack(order + "HHIQQQIHHHHHH", 2, 183, 1, 0, header_size, 0, 0, header_size, entry_size, len(segments), 0, 0, 0)
        table = b"".join(struct.pack(order + "IIQQQQQQ", kind, 0, offset, 0, 0, size, size, 0) for kind, offset, size in segments)
    else:
        header = struct.pack(order + "HHIIIIIHHHHHH", 2, 40, 1, 0, header_size, 0, 0, header_size, entry_size, len(segments), 0, 0, 0)
        table = b"".join(struct.pack(order + "IIIIIIII", kind, offset, 0, 0, size, size, 0, 0) for kind, offset, size in segments)
    padding = bytes(entry_size * (2 - len(segments)))
    return ident + header + table + padding + tail


CLEAN_TRACE = """\
4100 execve("/usr/local/bin/weavon", ["weavon", "in.md", "-o", "out.html"], 0xffffd0a8 /* 9 vars */) = 0
4100 clone3({flags=CLONE_VM|CLONE_FS|CLONE_FILES|CLONE_SIGHAND|CLONE_THREAD|CLONE_SYSVSEM|CLONE_SETTLS|CLONE_PARENT_SETTID|CLONE_CHILD_CLEARTID, child_tid=0xffff8f7ff270, parent_tid=0xffff8f7ff270, exit_signal=0, stack=0xffff8f5ff000, stack_size=0x1ff2c0, tls=0xffff8f7ff8e0} => {parent_tid=[4101]}, 88) = 4101
4101 socket(AF_UNIX, SOCK_STREAM|SOCK_CLOEXEC|SOCK_NONBLOCK, 0) = 3
4101 connect(3, {sa_family=AF_UNIX, sun_path="/var/run/nscd/socket"}, 110) = -1 ENOENT (No such file or directory)
4101 +++ exited with 0 +++
4100 exit_group(0)                     = ?
4100 +++ exited with 0 +++
"""

POSIX_SPAWN = """\
4100 clone3({flags=CLONE_VM|CLONE_VFORK|CLONE_CLEAR_SIGHAND, exit_signal=SIGCHLD, stack=0xffff95e05000, stack_size=0x9000}, 88 <unfinished ...>
4102 execve("/bin/sh", ["sh", "-c", "true"], 0xffffd0a8 /* 9 vars */) = 0
4100 <... clone3 resumed>)             = 4102
"""


def strace_stub(folder: Path, log: str, exit_code: int) -> None:
    (folder / "trace.txt").write_text(log, encoding="utf-8")
    stub = folder / "strace"
    stub.write_text(textwrap.dedent(f"""\
        #!/bin/sh
        while [ "$1" != "-o" ]; do shift; done
        /bin/cp "{folder / 'trace.txt'}" "$2"
        exit {exit_code}
        """), encoding="utf-8")
    stub.chmod(0o755)


def run(*args: str) -> tuple[int, str]:
    out = io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
        code = V.main(list(args))
    return code, out.getvalue()


class DockerfileTest(unittest.TestCase):
    def test_source_stage_builds_and_stages_both_musl_targets(self):
        steps = V.instructions((V.ROOT / "Dockerfile").read_text(encoding="utf-8"))
        start = next(i for i, step in enumerate(steps) if step.keyword == "FROM" and step.value.endswith(" AS binary-source"))
        end = next(i for i in range(start + 1, len(steps)) if steps[i].keyword == "FROM")
        stage = steps[start:end]
        self.assertEqual([s.keyword for s in stage], ["FROM", "ARG", "RUN", "WORKDIR", "COPY", "RUN"])
        self.assertEqual(stage[0].value, "rust:${RUST_VERSION}-bookworm AS binary-source")
        self.assertEqual(stage[1].value, "TARGETARCH")
        self.assertIn("musl-tools", stage[2].value)
        subprocess.run(["sh", "-n", "-c", stage[2].value], check=True)
        self.assertEqual(stage[3].value, "/src")
        self.assertEqual(stage[4].value, ". .")
        self.assertEqual(steps[end].value, "binary-${WEAVON_SOURCE} AS binary")
        stub = """
            rustup() { test "$*" = "target add $EXPECTED"; }
            cargo() {
                test "$TARGET_CC" = musl-gcc
                printf '%s\\n' "$@" > args
                mkdir -p "target/$EXPECTED/dist-lib"
                touch "target/$EXPECTED/dist-lib/weavon"
            }
        """
        for arch, cpu in (("amd64", "x86_64"), ("arm64", "aarch64")):
            with self.subTest(arch=arch), tempfile.TemporaryDirectory() as work:
                target = f"{cpu}-unknown-linux-musl"
                root = Path(work)
                for name in ("LICENSE-MIT", "LICENSE-APACHE", "THIRD_PARTY_NOTICES.md", "third_party/licences"):
                    (root / name).parent.mkdir(exist_ok=True)
                    (root / name).symlink_to(V.ROOT / name)
                subprocess.run(["sh", "-c", stub + stage[-1].value.replace("/out/", "./out/")], cwd=root,
                               env=dict(os.environ, TARGETARCH=arch, EXPECTED=target), check=True)
                args = (root / "args").read_text().splitlines()
                self.assertEqual(args[:10], ["build", "--locked", "--profile", "dist-lib", "--target", target,
                                             "-p", "weavon-cli", "--bin", "weavon"])
                self.assertEqual(args[10::2], ["--config", "--config"])
                config = tomllib.loads("\n".join(args[11::2]))["target"][target]
                self.assertEqual(config["linker"], "musl-gcc")
                self.assertIn("link-arg=-Wl,--no-dynamic-linker", config["rustflags"])
                self.assertTrue((root / "out/bin/pandoc").samefile(root / "out/bin/weavon"))
                self.assertTrue((root / "out/doc/licences").is_dir())
                self.assertTrue((root / "out/data").is_dir())
                self.assertEqual((root / "out/tmp").stat().st_mode & 0o7777, 0o1777)

    def test_a_scratch_image_with_only_weavon_certs_and_a_user_passes(self):
        self.assertEqual(V.dockerfile_problems(SCRATCH), [])

    def test_each_planted_fault_fails(self):
        cases = (
            (("FROM scratch", "FROM gcr.io/distroless/cc-debian12:nonroot"),
             "the final stage starts FROM gcr.io/distroless/cc-debian12:nonroot, not FROM scratch"),
            (("WORKDIR /data\n", "WORKDIR /data\nRUN [\"/busybox\", \"true\"]\n"), "line 11: RUN runs a program"),
            (("WORKDIR /data\n", "WORKDIR /data\nSHELL [\"/bin/sh\", \"-c\"]\n"), "line 11: SHELL sets a shell"),
            (("WORKDIR /data\n", "WORKDIR /data\nADD https://example.org/tool /usr/local/bin/tool\n"), "line 11: ADD can download a file"),
            (("COPY --from=build /weavon /usr/local/bin/weavon", "COPY --from=busybox /bin/sh /bin/sh"),
             "line 6: COPY writes /bin/sh, which is not an allowed path"),
            (("COPY [\"passwd\", \"/etc/passwd\"]", "COPY [\"apt\", \"/usr/bin/\"]"), "line 9: COPY writes /usr/bin/, which is not an allowed path"),
            (("ENTRYPOINT [\"weavon\"]", "ENTRYPOINT weavon"), "line 12: ENTRYPOINT weavon starts a shell"),
            (("ENTRYPOINT [\"weavon\"]", "ENTRYPOINT [\"/bin/sh\", \"-c\", \"weavon\"]"), "line 12: ENTRYPOINT starts /bin/sh, not weavon"),
            (("ENTRYPOINT [\"weavon\"]\n", ""), "the final stage has no ENTRYPOINT"),
            (("USER 65532:65532\n", ""), "the final stage runs as root, because it has no USER"),
            (("USER 65532:65532", "USER 0:0"), "line 11: USER 0:0 is root"),
            (("USER 65532:65532", "USER root"), "line 11: USER root is root"),
        )
        for change, problem in cases:
            with self.subTest(problem):
                self.assertIn(problem, V.dockerfile_problems(dockerfile(change)))

    def test_a_relative_copy_resolves_against_workdir(self):
        moved = dockerfile(("WORKDIR /data\n", ""), ("COPY [\"passwd\", \"/etc/passwd\"]", "WORKDIR /\nCOPY notes.txt ."))
        self.assertIn("line 10: COPY writes /, which is not an allowed path", V.dockerfile_problems(moved))
        kept = dockerfile(("COPY [\"passwd\", \"/etc/passwd\"]", "WORKDIR /data\nCOPY notes.txt ."))
        self.assertEqual(V.dockerfile_problems(kept), [])

    def test_a_copy_with_parents_writes_each_source_path_after_the_pivot(self):
        kept = dockerfile(("COPY [\"passwd\", \"/etc/passwd\"]", "COPY --from=build --parents /out/./tmp /"))
        self.assertEqual(V.dockerfile_problems(kept), [])
        cases = (
            ("COPY --from=build --parents /out/tmp /", "line 9: COPY writes /out/tmp, which is not an allowed path"),
            ("COPY --from=build --parents /out/./tmp /stage/./bin/sh /", "line 9: COPY writes /bin/sh, which is not an allowed path"),
        )
        for copy, problem in cases:
            with self.subTest(copy):
                self.assertIn(problem, V.dockerfile_problems(dockerfile(("COPY [\"passwd\", \"/etc/passwd\"]", copy))))

    def test_only_the_final_stage_counts(self):
        self.assertNotIn("RUN", " ".join(V.dockerfile_problems(SCRATCH)))


class BinaryTest(unittest.TestCase):
    def test_an_elf_without_an_interpreter_is_static(self):
        for wide, order in ((True, "<"), (False, ">")):
            with self.subTest(wide=wide, order=order):
                self.assertEqual(V.binary_problems(elf(None, wide, order)), [])

    def test_an_elf_with_an_interpreter_is_dynamic(self):
        for wide, order in ((True, "<"), (False, ">")):
            with self.subTest(wide=wide, order=order):
                self.assertEqual(V.binary_problems(elf(b"/lib/ld-linux-aarch64.so.1", wide, order)),
                                 ["the program needs the dynamic loader /lib/ld-linux-aarch64.so.1, so FROM scratch cannot run it"])

    def test_a_file_that_is_not_elf_fails(self):
        self.assertEqual(V.binary_problems(b"\xcf\xfa\xed\xfe" + bytes(60)), ["the file is not an ELF program, so a Linux image cannot run it"])


class ManifestTest(unittest.TestCase):
    def setUp(self) -> None:
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.packaging = Path(work.name) / "packaging"
        shutil.copytree(PACKAGING, self.packaging, ignore=shutil.ignore_patterns("__pycache__"))
        self.release = "cargo deb -p weavon-cli\ncargo generate-rpm -p crates/weavon-cli\n"

    def problems(self, *channels: V.Channel) -> list[str]:
        return V.manifest_problems(self.packaging, channels, self.release)

    def test_each_channel_of_the_repository_passes(self):
        self.assertEqual(V.manifest_problems(PACKAGING, V.CHANNELS, V.RELEASE_WORKFLOW.read_text(encoding="utf-8")), [])

    def test_manifests_that_update_manifests_rewrites_pass(self):
        tap = V.Channel("homebrew-tap", ("homebrew/weavon.rb",))
        scoop = V.Channel("scoop", ("scoop/weavon.json",))
        found = self.problems(tap, scoop)
        self.assertEqual([line for line in found if "homebrew/weavon.rb" in line or "scoop/weavon.json" in line], [])
        self.assertIn("packaging/winget/Weavon.Weavon.yaml belongs to no channel", found)

    def test_a_manifest_that_keeps_the_old_release_fails(self):
        (self.packaging / "planted").mkdir()
        (self.packaging / "planted/weavon.yaml").write_text("version: 0.3.1\n", encoding="utf-8")
        found = self.problems(V.Channel("planted", ("planted/weavon.yaml",)), *V.CHANNELS)
        self.assertIn("planted: update_manifests.py does not update packaging/planted/weavon.yaml", found)

    def test_a_file_in_no_channel_fails(self):
        (self.packaging / "planted").mkdir()
        (self.packaging / "planted/PKGBUILD").write_text("pkgver=0.3.1\n", encoding="utf-8")
        self.assertIn("packaging/planted/PKGBUILD belongs to no channel", self.problems(*V.CHANNELS))

    def test_a_channel_without_a_manifest_or_a_release_step_fails(self):
        found = V.manifest_problems(self.packaging, (V.Channel("aur"), V.Channel("deb", release_step="cargo deb")), "")
        self.assertIn("aur: packaging/ has no manifest and the release workflow builds no package", found)
        self.assertIn("deb: .github/workflows/release.yml has no step that runs cargo deb", found)

    def test_the_homebrew_core_formula_installs_with_brew_install_weavon(self):
        formula = self.packaging / "homebrew-core/weavon.rb"
        formula.write_text(formula.read_text(encoding="utf-8").replace("class Weavon < Formula", "class WeavonCli < Formula"), encoding="utf-8")
        self.assertIn("homebrew-core: packaging/homebrew-core/weavon.rb declares no class Weavon, so `brew install weavon` finds no formula",
                      self.problems(*V.CHANNELS))


class TraceParserTest(unittest.TestCase):
    def test_threads_and_local_sockets_are_not_findings(self):
        trace = V.parse_trace(CLEAN_TRACE.splitlines())
        self.assertEqual((trace.execs, trace.spawns, trace.network), (1, [], []))

    def test_a_posix_spawn_shows_as_a_vfork_clone_and_an_execve(self):
        trace = V.parse_trace((CLEAN_TRACE + POSIX_SPAWN).splitlines())
        self.assertEqual(trace.spawns, POSIX_SPAWN.splitlines()[:2])

    def test_fork_and_vfork_are_spawns(self):
        planted = CLEAN_TRACE + "[pid  4100] fork() = 4103\n4100 vfork() = 4104\n"
        self.assertEqual(V.parse_trace(planted.splitlines()).spawns, planted.splitlines()[-2:])

    def test_internet_sockets_are_findings(self):
        planted = CLEAN_TRACE + textwrap.dedent("""\
            4100 socket(AF_INET, SOCK_STREAM|SOCK_CLOEXEC, IPPROTO_TCP) = 4
            4100 socket(AF_INET6, SOCK_DGRAM|SOCK_CLOEXEC, IPPROTO_IP) = 5
            [pid  4101] connect(6, {sa_family=AF_INET, sin_port=htons(443), sin_addr=inet_addr("192.0.2.1")}, 16) = -1 EINPROGRESS (Operation now in progress)
            """)
        self.assertEqual(V.parse_trace(planted.splitlines()).network, planted.splitlines()[-3:])

    def test_an_empty_trace_traced_no_program(self):
        self.assertEqual(V.parse_trace([]).execs, 0)


class TraceRunTest(unittest.TestCase):
    def setUp(self) -> None:
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.bin = Path(work.name)

    def trace(self, log: str, exit_code: int = 0) -> tuple[int, str]:
        strace_stub(self.bin, log, exit_code)
        with mock.patch.dict(os.environ, {"PATH": str(self.bin)}):
            return run("--trace-cmd", "weavon", "in.md", "-o", "out.html")

    def test_a_clean_run_passes(self):
        code, out = self.trace(CLEAN_TRACE)
        self.assertEqual(code, 0, out)
        self.assertIn("trace: 0 spawn calls and 0 network calls in weavon in.md -o out.html", out)

    def test_a_spawn_or_a_socket_fails(self):
        planted = CLEAN_TRACE + POSIX_SPAWN + "4100 socket(AF_INET6, SOCK_STREAM, IPPROTO_TCP) = 7\n"
        code, out = self.trace(planted)
        self.assertEqual(code, 1, out)
        self.assertIn("trace: 2 spawn calls and 1 network calls in weavon in.md -o out.html", out)

    def test_a_failed_command_fails(self):
        code, out = self.trace(CLEAN_TRACE, exit_code=3)
        self.assertEqual(code, 1, out)
        self.assertIn("the command exited with 3", out)

    def test_a_trace_without_the_program_is_inconclusive(self):
        code, out = self.trace("")
        self.assertEqual(code, 2, out)
        self.assertIn("inconclusive", out)

    def test_no_strace_is_inconclusive(self):
        with mock.patch.dict(os.environ, {"PATH": str(self.bin)}):
            code, out = run("--trace-cmd", "weavon", "--version")
        self.assertEqual(code, 2, out)
        self.assertIn("inconclusive: --trace-cmd needs strace", out)


class CommandTest(unittest.TestCase):
    def test_the_static_checks_report_each_check(self):
        with tempfile.TemporaryDirectory() as work:
            path = Path(work) / "Dockerfile"
            path.write_text(SCRATCH, encoding="utf-8")
            binary = Path(work) / "weavon"
            binary.write_bytes(elf(b"/lib64/ld-linux-x86-64.so.2"))
            code, out = run("--dockerfile", str(path), "--binary", str(binary))
        self.assertEqual(code, 1, out)
        self.assertIn("ok dockerfile", out)
        self.assertIn("fail binary: the program needs the dynamic loader /lib64/ld-linux-x86-64.so.2", out)


if __name__ == "__main__":
    unittest.main()
