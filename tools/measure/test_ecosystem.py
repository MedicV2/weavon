"""Tests of the ecosystem files of Weavon.

The Unix steps of action.yml run end to end against a fake release on a local
HTTP server. The hooks and the editor plugins run against the real weavon
program when WEAVON_BIN names it or target/debug/weavon exists. The YAML files
are read with PyYAML or, when it is missing, with the YAML library of Ruby.

Run: python3 -B -m unittest tools/measure/test_ecosystem.py
"""

from __future__ import annotations

import copy
import hashlib
import importlib.util
import io
import json
import os
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import tomllib
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools" / "measure"))
sys.path.insert(0, str(ROOT / "tools" / "site"))

import published_release  # noqa: E402
from test_installers import Release  # noqa: E402

ACTION = ROOT / "action.yml"
HOOKS = ROOT / ".pre-commit-hooks.yaml"
DOCKERFILE = ROOT / "Dockerfile"
DOCKERIGNORE = ROOT / ".dockerignore"
DOCKER_WORKFLOW = ROOT / ".github" / "workflows" / "docker.yml"
RELEASE_WORKFLOW = ROOT / ".github" / "workflows" / "release.yml"
PUBLISH_WORKFLOW = ROOT / ".github" / "workflows" / "publish.yml"
CI_WORKFLOW = ROOT / ".github" / "workflows" / "ci.yml"
INSTALL_PS1 = ROOT / "install.ps1"
FORMULA = ROOT / "packaging" / "homebrew" / "weavon.rb"
SCOOP = ROOT / "packaging" / "scoop" / "weavon.json"
UPDATE_SCRIPT = ROOT / "packaging" / "update_manifests.py"
PACKAGING_DIR = ROOT / "packaging"
CLI_MANIFEST = ROOT / "crates" / "weavon-cli" / "Cargo.toml"
LINUX_PACKAGE_STEP = "Package the Debian and RPM packages"
CI_LINUX_PACKAGE_STEP = "Build the Debian and RPM packages"
VSCODE = ROOT / "plugins" / "vscode"
NVIM = ROOT / "plugins" / "weavon.nvim"
VIM = ROOT / "plugins" / "vim-weavon"
GUIDE = ROOT / "docs" / "INTEGRATIONS.md"
TAG = "v0.3.1"
NEXT_RELEASE = "8.2.0"
LINUX_TARGET = "x86_64-unknown-linux-gnu"
EXPRESSION = re.compile(r"\$\{\{\s*(.*?)\s*\}\}")


def load_yaml(path: Path):
    """Reads a YAML file with PyYAML, or with Ruby when PyYAML is missing."""
    try:
        import yaml  # type: ignore[import-not-found]
    except ImportError:
        ruby = shutil.which("ruby")
        if ruby is None:
            raise unittest.SkipTest("reading YAML needs PyYAML or Ruby")
        script = "require 'date'; require 'yaml'; require 'json'; puts JSON.generate(YAML.safe_load(File.read(ARGV[0]), permitted_classes: [Date]))"
        result = subprocess.run([ruby, "-e", script, str(path)], capture_output=True, text=True, check=True)
        return json.loads(result.stdout)
    with path.open(encoding="utf-8") as handle:
        return yaml.safe_load(handle)


def workflow_triggers(workflow: dict) -> dict:
    # YAML 1.1 reads the key `on` as the boolean true.
    return workflow.get("on", workflow.get(True, workflow.get("true")))


def weavon_program():
    """Returns the real weavon program, or None."""
    env = os.environ.get("WEAVON_BIN")
    if env:
        return env
    tools_dir = str(ROOT / "tools")
    if tools_dir not in sys.path:
        sys.path.insert(0, tools_dir)
    import paths as repo_paths
    built = repo_paths.cargo_binary("weavon", "debug", root=ROOT)
    return str(built) if built.is_file() else None


def source_version() -> str:
    return tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]["package"]["version"]


def release_targets() -> list[str]:
    return re.findall(r"^\s*- target: (\S+)$", RELEASE_WORKFLOW.read_text(encoding="utf-8"), re.M)


def bash_syntax_error(script: str):
    result = subprocess.run(["bash", "-n"], input=script, capture_output=True, text=True, check=False)
    return result.stderr if result.returncode else None


class ActionStructureTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.action = load_yaml(ACTION)
        cls.steps = cls.action["runs"]["steps"]

    def test_inputs_and_outputs(self):
        inputs = self.action["inputs"]
        self.assertEqual(set(inputs), {"version", "as-pandoc"})
        self.assertEqual(inputs["version"]["default"], TAG)
        self.assertEqual(inputs["as-pandoc"]["default"], "false")
        outputs = self.action["outputs"]
        self.assertEqual(set(outputs), {"version", "path"})
        self.assertEqual(outputs["version"]["value"], "${{ steps.check.outputs.version }}")
        self.assertEqual(outputs["path"]["value"], "${{ steps.check.outputs.path }}")

    def test_composite_action_with_no_other_action(self):
        self.assertEqual(self.action["runs"]["using"], "composite")
        for step in self.steps:
            self.assertNotIn("uses", step, step["name"])
            self.assertIn(step["shell"], ("bash", "pwsh"), step["name"])

    def test_inputs_reach_scripts_only_through_the_environment(self):
        for step in self.steps:
            self.assertNotRegex(step["run"], r"\$\{\{", f"{step['name']} has an expression in its script")

    def test_bash_scripts_parse(self):
        for step in self.steps:
            if step["shell"] == "bash":
                self.assertIsNone(bash_syntax_error(step["run"]), step["name"])

    def test_platform_steps(self):
        unix = [s for s in self.steps if s.get("if") == "runner.os != 'Windows'"]
        windows = [s for s in self.steps if s.get("if") == "runner.os == 'Windows'"]
        self.assertEqual(len(unix), 1)
        self.assertEqual(len(windows), 1)
        self.assertEqual(unix[0]["shell"], "bash")
        self.assertEqual(unix[0]["env"]["WEAVON_INSTALLER"], "${{ github.action_path }}/install.sh")
        self.assertIn('"$GITHUB_PATH"', unix[0]["run"])
        self.assertEqual(windows[0]["shell"], "pwsh")
        self.assertEqual(windows[0]["env"]["WEAVON_INSTALLER"], "${{ github.action_path }}\\install.ps1")
        self.assertIn("$env:GITHUB_PATH", windows[0]["run"])

    def test_windows_step_uses_the_parameters_of_install_ps1(self):
        script = next(s["run"] for s in self.steps if s["shell"] == "pwsh")
        used = set(re.findall(r"\b(Version|InstallDir|AsPandoc)\b\s*=", script)) | set(
            re.findall(r"\$arguments\.(\w+)", script)
        )
        self.assertEqual(used, {"Version", "InstallDir", "AsPandoc"})
        params = INSTALL_PS1.read_text(encoding="utf-8").split("function", 1)[0]
        for name in used:
            self.assertRegex(params, rf"\$({name})\b")

    @unittest.skipUnless(shutil.which("pwsh"), "the PowerShell parser needs pwsh")
    def test_pwsh_script_parses(self):
        script = next(s["run"] for s in self.steps if s["shell"] == "pwsh")
        check = (
            "$errors = $null; [void][System.Management.Automation.Language.Parser]::ParseInput("
            "[Console]::In.ReadToEnd(), [ref]$null, [ref]$errors); if ($errors) { $errors; exit 1 }"
        )
        with tempfile.TemporaryDirectory(prefix="weavon-pwsh-") as home:
            env = dict(os.environ, POWERSHELL_TELEMETRY_OPTOUT="1", POWERSHELL_UPDATECHECK="Off")
            if os.name != "nt":
                env.update(HOME=home, XDG_CACHE_HOME=home, XDG_CONFIG_HOME=home, XDG_DATA_HOME=home)
            result = subprocess.run(["pwsh", "-NoProfile", "-Command", check], input=script, env=env,
                                    capture_output=True, text=True, check=False)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)


FAKE_WEAVON = b"""#!/bin/sh
case "$(basename "$0")" in
  pandoc) echo 'pandoc 3.14' ;;
  *) echo 'weavon 0.3.1' ;;
esac
"""


@unittest.skipUnless(shutil.which("bash") and shutil.which("curl") and shutil.which("tar"),
                     "the Unix steps need bash, curl and tar")
class ActionRunTest(unittest.TestCase):
    """Runs the Unix steps of action.yml as the runner does, against a fake release."""

    @classmethod
    def setUpClass(cls):
        cls.steps = load_yaml(ACTION)["runs"]["steps"]

    def setUp(self):
        self.temp = Path(tempfile.mkdtemp(prefix="weavon-action-"))
        self.runner_temp = self.temp / "runner"
        self.runner_temp.mkdir()
        release = self.temp / "release" / TAG
        release.mkdir(parents=True)
        name = f"weavon-{TAG}-{LINUX_TARGET}"
        buffer = io.BytesIO()
        with tarfile.open(fileobj=buffer, mode="w:gz") as tar:
            member = tarfile.TarInfo(f"{name}/weavon")
            member.size = len(FAKE_WEAVON)
            member.mode = 0o755
            tar.addfile(member, io.BytesIO(FAKE_WEAVON))
        data = buffer.getvalue()
        (release / f"{name}.tar.gz").write_bytes(data)
        (release / f"{name}.tar.gz.sha256").write_text(f"{hashlib.sha256(data).hexdigest()}  {name}.tar.gz\n")
        self.server = Release(self.temp / "release")

    def tearDown(self):
        self.server.close()
        shutil.rmtree(self.temp, ignore_errors=True)

    def run_action(self, version, as_pandoc):
        """Runs each step for Linux. Returns the step outputs, the PATH lines and the last result."""
        outputs: dict[str, dict[str, str]] = {}
        github_path = self.temp / "github_path"
        github_path.write_text("")
        context = {
            "runner.temp": str(self.runner_temp),
            "github.action_path": str(ROOT),
            "inputs.version": version,
            "inputs.as-pandoc": as_pandoc,
        }
        result = None
        for step in self.steps:
            if step.get("if") == "runner.os == 'Windows'":
                continue
            self.assertIn(step.get("if"), (None, "runner.os != 'Windows'"))
            output_file = self.temp / f"output-{step['id'] if 'id' in step else len(outputs)}"
            output_file.write_text("")

            def value(match):
                name = match[1]
                if name.startswith("steps."):
                    _, step_id, _, key = name.split(".")
                    return outputs.get(step_id, {}).get(key, "")
                self.assertIn(name, context)
                return context[name]

            env = {
                "PATH": os.environ.get("PATH", "/usr/bin:/bin"),
                "HOME": str(self.temp),
                "RUNNER_OS": "Linux",
                "RUNNER_TEMP": str(self.runner_temp),
                "GITHUB_OUTPUT": str(output_file),
                "GITHUB_PATH": str(github_path),
                "WEAVON_RELEASE_BASE_URL": self.server.url,
                "WEAVON_TARGET": LINUX_TARGET,
            }
            env.update({key: EXPRESSION.sub(value, str(raw)) for key, raw in step.get("env", {}).items()})
            script = self.temp / "step.sh"
            script.write_text(step["run"])
            result = subprocess.run(["bash", "--noprofile", "--norc", "-eo", "pipefail", str(script)],
                                    env=env, capture_output=True, text=True, check=False, timeout=60)
            if result.returncode != 0:
                return outputs, github_path.read_text().splitlines(), result
            if "id" in step:
                lines = output_file.read_text().splitlines()
                outputs[step["id"]] = dict(line.split("=", 1) for line in lines if "=" in line)
        return outputs, github_path.read_text().splitlines(), result

    def test_install_without_pandoc(self):
        outputs, paths, result = self.run_action(TAG, "false")
        self.assertEqual(result.returncode, 0, result.stderr)
        bin_dir = self.runner_temp / "weavon-bin"
        self.assertEqual(outputs["resolve"]["tag"], TAG)
        self.assertEqual(outputs["check"], {"version": "0.3.1", "path": str(bin_dir / "weavon")})
        self.assertEqual(paths, [str(bin_dir)])
        self.assertFalse((bin_dir / "pandoc").exists())

    def test_install_as_pandoc_and_a_version_without_v(self):
        outputs, paths, result = self.run_action("0.3.1", "true")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(outputs["resolve"]["tag"], TAG)
        pandoc = self.runner_temp / "weavon-bin" / "pandoc"
        self.assertTrue(pandoc.is_symlink())
        self.assertEqual(os.readlink(pandoc), "weavon")
        self.assertIn("pandoc 3.14", result.stdout)

    def test_a_bad_version_stops_before_the_install(self):
        _, paths, result = self.run_action("v1; touch pwned", "false")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("version must be latest or a tag", result.stdout)
        self.assertEqual(paths, [])
        self.assertFalse((self.temp / "pwned").exists())
        self.assertFalse((self.runner_temp / "weavon-bin").exists())

    def test_a_bad_as_pandoc_value_stops(self):
        _, _, result = self.run_action(TAG, "yes")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("as-pandoc must be true or false", result.stdout)


class PreCommitTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.hooks = {hook["id"]: hook for hook in load_yaml(HOOKS)}

    def test_hooks(self):
        self.assertEqual(set(self.hooks), {"weavon-lint", "weavon-fmt", "weavon-fmt-write"})
        for hook in self.hooks.values():
            self.assertEqual(hook["language"], "system")
            self.assertEqual(hook["types"], ["text"])
        self.assertEqual(self.hooks["weavon-lint"]["entry"], "weavon lint")
        self.assertEqual(self.hooks["weavon-fmt"]["entry"], "weavon fmt --check")
        self.assertEqual(self.hooks["weavon-fmt-write"]["entry"], "weavon fmt --write")

    def test_file_patterns(self):
        lint = re.compile(self.hooks["weavon-lint"]["files"])
        fmt = re.compile(self.hooks["weavon-fmt"]["files"])
        for name in ("a.md", "docs/b.markdown", "c.rst", "d.org", "e.html", "f.htm", "g.tex", "h.latex"):
            self.assertTrue(lint.search(name), name)
        for name in ("a.py", "md", "notes.mdx", "x.docx"):
            self.assertFalse(lint.search(name), name)
        self.assertTrue(fmt.search("a.md") and fmt.search("b.markdown"))
        self.assertFalse(fmt.search("c.rst"))

    @unittest.skipUnless(weavon_program(), "needs the weavon program")
    def test_hooks_run_with_the_real_program(self):
        program = weavon_program()
        with tempfile.TemporaryDirectory() as temp:
            bad = Path(temp, "bad.md")
            bad.write_text("# A\n\n### C\n\n#   D\n")
            good = Path(temp, "good.md")
            good.write_text("# A\n\nText.\n")

            def run(hook, *files):
                args = self.hooks[hook]["entry"].split()[1:]
                return subprocess.run([program, *args, *map(str, files)], capture_output=True, text=True)

            self.assertEqual(run("weavon-lint", good).returncode, 0)
            self.assertEqual(run("weavon-lint", bad).returncode, 1)
            self.assertEqual(run("weavon-fmt", good).returncode, 0)
            self.assertEqual(run("weavon-fmt", bad).returncode, 1)
            self.assertEqual(run("weavon-fmt-write", bad).returncode, 0)
            self.assertEqual(run("weavon-fmt", bad).returncode, 0)


class ContainerTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.dockerfile = DOCKERFILE.read_text(encoding="utf-8")
        cls.workflow = load_yaml(DOCKER_WORKFLOW)

    def arg(self, name):
        return re.search(rf"^ARG {name}=(\S+)$", self.dockerfile, re.M)[1]

    def test_versions_match_the_repository(self):
        self.assertEqual(self.arg("WEAVON_VERSION"), TAG)
        toolchain = (ROOT / "rust-toolchain.toml").read_text(encoding="utf-8")
        self.assertEqual(self.arg("RUST_VERSION"), re.search(r'channel = "([^"]+)"', toolchain)[1])

    def test_both_platforms_use_the_static_musl_program(self):
        targets = release_targets()
        for arch, target in (("amd64", "x86_64-unknown-linux-musl"), ("arm64", "aarch64-unknown-linux-musl")):
            self.assertEqual(self.dockerfile.count(f"{arch}) target={target} ;;"), 2)
            self.assertIn(target, targets)
        self.assertIn('cargo build --locked --profile dist-lib --target "$target"', self.dockerfile)
        self.assertIn('cp "target/$target/dist-lib/weavon" /out/bin/weavon', self.dockerfile)
        self.assertIn('name="weavon-$WEAVON_VERSION-$target"', self.dockerfile)
        self.assertIn('sha256sum -c "$name.tar.gz.sha256"', self.dockerfile)
        self.assertIn("FROM --platform=$BUILDPLATFORM", self.dockerfile)

    def test_runtime_image(self):
        check = subprocess.run([sys.executable, "-B", str(PACKAGING_DIR / "verify_scratch.py"), "--dockerfile", str(DOCKERFILE)],
                               capture_output=True, text=True)
        self.assertIn("ok dockerfile\n", check.stdout)
        final = self.dockerfile.rsplit("\nFROM ", 1)[1]
        self.assertTrue(final.startswith("scratch\n"))
        self.assertEqual(self.dockerfile.count("chmod 1777 /out/tmp"), 2)
        self.assertIn("COPY --from=binary --parents /out/./tmp /", final)
        self.assertIn('ENTRYPOINT ["weavon"]', final)
        self.assertIn("WORKDIR /data", final)
        self.assertRegex(final, r"\nUSER 65532:65532\n")
        self.assertNotIn("RUN ", final)
        self.assertEqual(self.dockerfile.count("ln -s weavon /out/bin/pandoc"), 2)
        self.assertIn("FROM binary-${WEAVON_SOURCE} AS binary", self.dockerfile)
        self.assertEqual(self.arg("WEAVON_SOURCE"), "release")

    def test_dockerignore_keeps_what_the_source_build_needs(self):
        patterns = [line.strip().rstrip("/") for line in DOCKERIGNORE.read_text().splitlines()
                    if line.strip() and not line.startswith("#")]
        for name in ("target", ".git", "site", "env", "bindings", "plugins", "docs"):
            self.assertIn(name, patterns)
        for needed in ("crates", "Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "spec", "conformance",
                       "third_party", "LICENSE-MIT", "LICENSE-APACHE", "THIRD_PARTY_NOTICES.md"):
            self.assertTrue((ROOT / needed).exists(), needed)
            self.assertNotIn(needed, patterns)

    def test_image_waits_for_each_musl_archive_and_checksum(self):
        steps = self.workflow["jobs"]["image"]["steps"]
        wait = next(step["run"] for step in steps if step.get("name") == "Wait for the Linux release archives")
        assets = [f"weavon-{TAG}-{target}.tar.gz{suffix}"
                  for target in release_targets() if target.endswith("-musl")
                  for suffix in ("", ".sha256")]
        stub = 'gh() { echo "$ASSETS"; }\nsleep() { exit 42; }\n'
        for missing in [*assets, None]:
            with self.subTest(missing=missing):
                names = "\n".join(name for name in assets if name != missing)
                result = subprocess.run(["bash", "-c", stub + wait], capture_output=True, text=True,
                                        env=dict(os.environ, TAG=TAG, ASSETS=names, GITHUB_REPOSITORY="weavon/weavon"))
                self.assertEqual(result.returncode, 42 if missing else 0, result.stdout + result.stderr)

    def test_workflow(self):
        triggers = workflow_triggers(self.workflow)
        self.assertEqual(triggers["push"], {"tags": ["v*"]})
        self.assertIn("tag", triggers["workflow_dispatch"]["inputs"])
        job = self.workflow["jobs"]["image"]
        self.assertEqual(job["permissions"], {"contents": "read", "packages": "write"})
        uses = [step["uses"] for step in job["steps"] if "uses" in step]
        self.assertEqual(len(uses), 1)
        self.assertRegex(uses[0], r"^actions/checkout@[0-9a-f]{40}$")
        text = DOCKER_WORKFLOW.read_text(encoding="utf-8")
        self.assertNotIn("secrets.", text)
        self.assertIn("--platform linux/amd64,linux/arm64", text)
        self.assertIn('echo "image=ghcr.io/${GITHUB_REPOSITORY,,}"', text)
        for step in job["steps"]:
            if "run" in step:
                self.assertIsNone(bash_syntax_error(step["run"]), step["name"])
                self.assertNotRegex(step["run"], r"\$\{\{", step["name"])


def load_update_script():
    spec = importlib.util.spec_from_file_location("update_manifests", UPDATE_SCRIPT)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class PackagingTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.update = load_update_script()

    def setUp(self):
        self.temp = Path(tempfile.mkdtemp(prefix="weavon-packaging-"))
        shutil.copytree(ROOT / "packaging", self.temp / "packaging",
                        ignore=shutil.ignore_patterns("__pycache__", "._*"))
        self.packaging = self.temp / "packaging"

    def tearDown(self):
        shutil.rmtree(self.temp, ignore_errors=True)

    def sums(self, tag, skip=()):
        lines = []
        for target in release_targets():
            name = self.update.archive_name(tag, target)
            if name not in skip:
                lines.append(f"{hashlib.sha256(name.encode()).hexdigest()}  {name}")
        lines.append(f"{'f' * 64}  weavon-{tag}-source.tar.gz")
        return "\n".join(lines) + "\n"

    def manifests(self):
        return {name: (self.packaging / name).read_bytes() for name in self.update.MANIFESTS}

    def pkgbuild(self, *expressions):
        script = 'source "$0"; printf "%s\\n" ' + " ".join(f'"{e}"' for e in expressions)
        result = subprocess.run(["bash", "-c", script, str(self.packaging / "aur" / "PKGBUILD")],
                                capture_output=True, text=True, check=True)
        return result.stdout.splitlines()

    def test_targets_match_the_release_workflow(self):
        self.assertEqual(set(self.update.TARGETS), set(release_targets()))

    @unittest.skipUnless(shutil.which("ruby"), "needs ruby")
    def test_formula_is_valid_ruby(self):
        result = subprocess.run(["ruby", "-c", str(FORMULA)], capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_formula_blocks_pick_the_right_archive(self):
        text = FORMULA.read_text(encoding="utf-8")
        tag = "v" + re.search(r'^  version "([^"]+)"$', text, re.M).group(1)
        blocks = re.findall(r"on_(macos|linux) do\n(.*?)\n  end\n", text, re.S)
        found = {}
        for system, body in blocks:
            for cpu, url in re.findall(r'on_(arm|intel) do\n\s*url "([^"]+)"', body):
                found[(system, cpu)] = url.rsplit("/", 1)[1]
        self.assertEqual(found, {
            ("macos", "arm"): f"weavon-{tag}-aarch64-apple-darwin.tar.gz",
            ("macos", "intel"): f"weavon-{tag}-x86_64-apple-darwin.tar.gz",
            ("linux", "arm"): f"weavon-{tag}-aarch64-unknown-linux-gnu.tar.gz",
            ("linux", "intel"): f"weavon-{tag}-x86_64-unknown-linux-gnu.tar.gz",
        })
        self.assertIn('generate_completions_from_executable(bin/"weavon", "completions")', text)
        self.assertIn('license any_of: ["MIT", "Apache-2.0"]', text)
        test_block = text.split("test do", 1)[1]
        self.assertIn('assert_match "weavon #{version}", shell_output("#{bin}/weavon --version")', test_block)
        self.assertIn('<h1 id="hello">Hello</h1>', test_block)

    def formula_release_failures(self, root):
        release, checks = published_release.load_release(published_release.load_records(root))
        self.assertIsNotNone(release)
        return [c for c in [*checks, *published_release.check_homebrew(root, release)] if not c.ok]

    def test_formula_names_the_published_release(self):
        self.assertEqual(self.formula_release_failures(ROOT), [])

    def test_formula_follows_new_release_assets(self):
        tag = f"v{NEXT_RELEASE}"
        for rel in published_release.load_records(ROOT):
            record = json.loads((ROOT / rel).read_text(encoding="utf-8"))
            record["release_assets"]["tag"] = tag
            for entry in record["release_assets"]["targets"]:
                entry["archive_name"] = self.update.archive_name(tag, entry["target"])
                entry["archive_sha256"] = hashlib.sha256(entry["archive_name"].encode()).hexdigest()
            (self.temp / rel).parent.mkdir(parents=True, exist_ok=True)
            (self.temp / rel).write_text(json.dumps(record), encoding="utf-8")
        self.assertTrue(self.formula_release_failures(self.temp))
        self.update.update(tag, self.sums(tag), self.packaging)
        self.assertEqual(self.formula_release_failures(self.temp), [])

    @unittest.skipUnless(weavon_program(), "needs the weavon program")
    def test_formula_steps_work_with_the_real_program(self):
        self.check_program(weavon_program())

    def check_program(self, *program):
        banner = subprocess.run([*program, "--version"], capture_output=True, text=True, check=True).stdout
        self.assertEqual(banner.split()[:2], ["weavon", source_version()])
        for shell in ("bash", "zsh", "fish"):
            result = subprocess.run([*program, "completions", shell], capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, shell)
            self.assertIn("weavon", result.stdout)
        with tempfile.TemporaryDirectory() as temp:
            Path(temp, "hello.md").write_text("# Hello\n\nSome *text*.\n")
            subprocess.run([*program, "hello.md", "-o", "hello.html"], cwd=temp, check=True)
            html = Path(temp, "hello.html").read_text()
            self.assertIn('<h1 id="hello">Hello</h1>', html)
            self.assertIn("<em>text</em>", html)

    def test_program_check_needs_the_source_version(self):
        version = source_version()
        for banner in (version, f"{version}1", f"{version}.0", "0.0.0"):
            with self.subTest(banner=banner):
                stand_in = self.temp / "weavon.py"
                stand_in.write_text(
                    "import sys\n"
                    "command = sys.argv[1:]\n"
                    "if command[0] == '--version':\n"
                    f"    print('weavon {banner} (stand-in)')\n"
                    "elif command[0] == 'completions':\n"
                    "    print('complete weavon', command[1])\n"
                    "else:\n"
                    """    open(command[2], 'w').write('<h1 id="hello">Hello</h1>\\n<p>Some <em>text</em>.</p>\\n')\n"""
                )
                if banner == version:
                    self.check_program(sys.executable, str(stand_in))
                else:
                    with self.assertRaisesRegex(AssertionError, re.escape(f"'{banner}'")):
                        self.check_program(sys.executable, str(stand_in))

    def test_scoop_manifest(self):
        manifest = json.loads(SCOOP.read_text(encoding="utf-8"))
        arch = manifest["architecture"]["64bit"]
        auto = manifest["autoupdate"]["architecture"]["64bit"]
        self.assertEqual(manifest["bin"], ["weavon.exe"])
        self.assertEqual(manifest["checkver"], {"github": "https://github.com/weavon/weavon"})
        version = manifest["version"]
        self.assertEqual(auto["url"].replace("$version", version), arch["url"])
        self.assertEqual(auto["extract_dir"].replace("$version", version), arch["extract_dir"])
        self.assertTrue(auto["url"].endswith("weavon-v$version-x86_64-pc-windows-msvc.zip"))
        self.assertEqual(auto["hash"], {"url": "$url.sha256"})

    def test_update_writes_every_hash_and_the_version(self):
        tag = "v0.4.0"
        formula_path = self.packaging / "homebrew" / "weavon.rb"
        old_version = re.search(r'version "([^"]+)"', formula_path.read_text()).group(1)
        self.assertNotEqual(old_version, "0.4.0")
        sums = self.sums(tag)
        paths = self.update.update(tag, sums, self.packaging, source_sha256="A" * 64, date="2027-01-02")
        self.assertEqual(sorted(paths), sorted(self.packaging / name for name in self.update.MANIFESTS))
        formula = formula_path.read_text()
        self.assertIn('version "0.4.0"', formula)
        self.assertNotIn(f"v{old_version}", formula)
        for target in self.update.HOMEBREW_TARGETS:
            name = self.update.archive_name(tag, target)
            digest = hashlib.sha256(name.encode()).hexdigest()
            self.assertIn(f'url "https://github.com/weavon/weavon/releases/download/{tag}/{name}"\n'
                          f'      sha256 "{digest}"', formula)
        scoop = json.loads((self.packaging / "scoop" / "weavon.json").read_text())
        name = f"weavon-{tag}-x86_64-pc-windows-msvc.zip"
        self.assertEqual(scoop["version"], "0.4.0")
        self.assertEqual(scoop["architecture"]["64bit"]["hash"], hashlib.sha256(name.encode()).hexdigest())
        self.assertEqual(scoop["architecture"]["64bit"]["extract_dir"], name[:-4])
        if shutil.which("ruby"):
            for formula in ("homebrew", "homebrew-core"):
                check = subprocess.run(["ruby", "-c", str(self.packaging / formula / "weavon.rb")],
                                       capture_output=True, text=True)
                self.assertEqual(check.returncode, 0, check.stderr)

        core = (self.packaging / "homebrew-core" / "weavon.rb").read_text()
        self.assertIn(f'url "https://github.com/weavon/weavon/archive/refs/tags/{tag}.tar.gz"\n'
                      f'  sha256 "{"a" * 64}"', core)
        self.assertIn('head "https://github.com/weavon/weavon.git", branch: "main"', core)

        windows = f"weavon-{tag}-x86_64-pc-windows-msvc.zip"
        winget = {kind: load_yaml(self.packaging / "winget" / f"Weavon.Weavon{kind}.yaml")
                  for kind in ("", ".installer", ".locale.en-US")}
        self.assertEqual({kind: manifest["PackageVersion"] for kind, manifest in winget.items()},
                         dict.fromkeys(winget, "0.4.0"))
        installer = winget[".installer"]
        self.assertEqual(str(installer["ReleaseDate"]), "2027-01-02")
        self.assertEqual(installer["NestedInstallerFiles"][0]["RelativeFilePath"], f"{windows[:-4]}\\weavon.exe")
        self.assertEqual(installer["Installers"], [{
            "Architecture": "x64",
            "InstallerUrl": f"https://github.com/weavon/weavon/releases/download/{tag}/{windows}",
            "InstallerSha256": hashlib.sha256(windows.encode()).hexdigest().upper(),
        }])
        self.assertEqual(winget[".locale.en-US"]["ReleaseNotesUrl"], f"https://github.com/weavon/weavon/releases/tag/{tag}")

        musl = {arch: f"weavon-{tag}-{arch}-unknown-linux-musl.tar.gz" for arch in ("x86_64", "aarch64")}
        self.assertEqual(self.pkgbuild("$pkgver", "$pkgrel", "${source_x86_64[@]}", "${sha256sums_x86_64[@]}",
                                       "${source_aarch64[@]}", "${sha256sums_aarch64[@]}"), [
            "0.4.0", "1",
            f"https://github.com/weavon/weavon/releases/download/{tag}/{musl['x86_64']}",
            hashlib.sha256(musl["x86_64"].encode()).hexdigest(),
            f"https://github.com/weavon/weavon/releases/download/{tag}/{musl['aarch64']}",
            hashlib.sha256(musl["aarch64"].encode()).hexdigest(),
        ])

    def test_the_aur_package_installs_the_static_program_under_its_licence(self):
        self.assertEqual(self.pkgbuild("$pkgname", "${arch[*]}", "${license[*]}", "${provides[*]}", "${conflicts[*]}"),
                         ["weavon-bin", "x86_64 aarch64", "MIT OR Apache-2.0", "weavon", "weavon"])
        self.assertEqual(set(self.update.AUR_TARGETS.values()), {t for t in release_targets() if t.endswith("-musl")})
        self.assertIsNone(bash_syntax_error((self.packaging / "aur" / "PKGBUILD").read_text()))

    def test_a_new_pkgrel_starts_at_1_and_the_same_release_keeps_it(self):
        pkgbuild = self.packaging / "aur" / "PKGBUILD"
        pkgbuild.write_text(pkgbuild.read_text().replace("pkgrel=1", "pkgrel=3"))
        self.update.update(TAG, self.sums(TAG), self.packaging, date="2026-12-12")
        self.assertEqual(self.pkgbuild("$pkgrel"), ["3"])
        self.update.update(f"v{NEXT_RELEASE}", self.sums(f"v{NEXT_RELEASE}"), self.packaging, date="2026-12-12")
        self.assertEqual(self.pkgbuild("$pkgver", "$pkgrel"), [NEXT_RELEASE, "1"])

    def test_homebrew_core_keeps_the_old_release_without_the_source_hash(self):
        before = (self.packaging / "homebrew-core" / "weavon.rb").read_bytes()
        paths = self.update.update(f"v{NEXT_RELEASE}", self.sums(f"v{NEXT_RELEASE}"), self.packaging, date="2027-01-02")
        self.assertNotIn(self.packaging / "homebrew-core" / "weavon.rb", paths)
        self.assertEqual((self.packaging / "homebrew-core" / "weavon.rb").read_bytes(), before)

    def test_update_is_idempotent(self):
        sums = self.sums(f"v{NEXT_RELEASE}")
        self.update.update(f"v{NEXT_RELEASE}", sums, self.packaging, source_sha256="b" * 64, date="2027-01-02")
        first = self.manifests()
        self.assertEqual(self.update.update(f"v{NEXT_RELEASE}", sums, self.packaging, source_sha256="b" * 64, date="2027-01-02"), [])
        self.assertEqual(first, self.manifests())

    def test_a_missing_hash_changes_no_file(self):
        before = self.manifests()
        for missing in (f"weavon-{TAG}-x86_64-pc-windows-msvc.zip", f"weavon-{TAG}-aarch64-unknown-linux-musl.tar.gz"):
            with self.subTest(missing):
                sums_file = self.temp / "SHA256SUMS.txt"
                sums_file.write_text(self.sums(TAG, skip=(missing,)))
                result = subprocess.run([sys.executable, "-B", str(UPDATE_SCRIPT), TAG, str(sums_file),
                                         "--packaging-dir", str(self.packaging)], capture_output=True, text=True)
                self.assertEqual(result.returncode, 1)
                self.assertIn(missing, result.stderr)
                self.assertEqual(before, self.manifests())

    def test_bad_inputs_are_errors_and_change_no_file(self):
        before = self.manifests()
        cases = (
            (("0.1.0", self.sums(TAG)), {}, "tag"),
            ((TAG, "not a checksum line\n"), {}, "line 1"),
            ((TAG, self.sums(TAG)), {"source_sha256": "abc"}, "--source-sha256"),
            ((TAG, self.sums(TAG)), {"date": "12/12/2026"}, "--release-date"),
            ((f"v{NEXT_RELEASE}-rc.1", self.sums(f"v{NEXT_RELEASE}-rc.1")), {}, "pkgver allows no hyphen"),
        )
        for args, options, message in cases:
            with self.subTest(message), self.assertRaisesRegex(self.update.ManifestError, message):
                self.update.update(*args, self.packaging, **options)
        self.assertEqual(before, self.manifests())

    def test_command_line(self):
        sums_file = self.temp / "SHA256SUMS.txt"
        sums_file.write_text(self.sums(f"v{NEXT_RELEASE}"))
        command = [sys.executable, "-B", str(UPDATE_SCRIPT), f"v{NEXT_RELEASE}", str(sums_file), "--packaging-dir", str(self.packaging)]
        result = subprocess.run(command, capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.count("updated "), len(self.update.MANIFESTS) - 1)
        self.assertIn(f"kept {self.packaging / 'homebrew-core' / 'weavon.rb'}. Give --source-sha256 to update it.", result.stdout)
        result = subprocess.run([*command, "--source-sha256", "c" * 64], capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.splitlines(), [f"updated {self.packaging / 'homebrew-core' / 'weavon.rb'}"])

    def test_the_manifests_hold_the_published_release_hashes(self):
        record = next(iter(published_release.load_records(ROOT).values()))
        sums = "".join(f"{entry['archive_sha256']}  {entry['archive_name']}\n" for entry in record["targets"])
        installer = load_yaml(self.packaging / "winget" / "Weavon.Weavon.installer.yaml")
        core = re.search(r'^  sha256 "([0-9a-f]{64})"$', (self.packaging / "homebrew-core" / "weavon.rb").read_text(), re.M)[1]
        self.assertEqual(self.update.update(record["tag"], sums, self.packaging, source_sha256=core,
                                            date=str(installer["ReleaseDate"])), [])


def release_version(text: str) -> tuple[int, ...]:
    return tuple(int(part) for part in re.match(r"\d+\.\d+\.\d+", text)[0].split("."))


class LinuxPackageTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.workspace = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]["package"]
        manifest = tomllib.loads(CLI_MANIFEST.read_text(encoding="utf-8"))
        cls.crate = manifest["package"]
        (cls.program,) = [binary["name"] for binary in manifest["bin"]]
        cls.deb = cls.crate["metadata"]["deb"]
        cls.rpm = cls.crate["metadata"]["generate-rpm"]
        jobs = load_yaml(RELEASE_WORKFLOW)["jobs"]
        cls.build_steps = jobs["build"]["steps"]
        cls.release_steps = jobs["release"]["steps"]
        names = [step.get("name") for step in cls.build_steps]
        cls.package_index = names.index(LINUX_PACKAGE_STEP)
        cls.package_step = cls.build_steps[cls.package_index]

    def deb_assets_from_root(self) -> list[tuple[str, str, str]]:
        assets = []
        for source, dest, mode in self.deb["assets"]:
            if not source.startswith("target/release/"):
                source = (CLI_MANIFEST.parent / source).resolve().relative_to(ROOT).as_posix()
            if dest.endswith("/"):
                dest += source.rsplit("/", 1)[-1]
            assets.append((source, "/" + dest, mode))
        return assets

    def rpm_assets(self) -> list[tuple[str, str, str]]:
        assets = []
        for asset in self.rpm["assets"]:
            dest = asset["dest"]
            if dest.endswith("/"):
                dest += asset["source"].rsplit("/", 1)[-1]
            assets.append((asset["source"], dest, asset["mode"]))
        return assets

    def all_assets(self):
        return [("deb", *asset) for asset in self.deb_assets_from_root()] + [("rpm", *asset) for asset in self.rpm_assets()]

    def test_package_name_licence_and_version(self):
        self.assertEqual(self.deb["name"], "weavon")
        self.assertEqual(self.rpm["name"], "weavon")
        self.assertEqual(self.crate["license"], {"workspace": True})
        self.assertEqual(self.workspace["license"], "MIT OR Apache-2.0")
        self.assertEqual(self.rpm["license"], "MIT OR Apache-2.0")
        self.assertEqual(self.crate["version"], {"workspace": True})
        self.assertNotIn("version", self.deb)
        self.assertNotIn("version", self.rpm)

    def test_the_program_installs_as_usr_bin_weavon(self):
        for kind, source, dest, mode in self.all_assets():
            if dest == "/usr/bin/weavon":
                with self.subTest(package=kind):
                    self.assertEqual((source, mode), (f"target/release/{self.program}", "755"))
        installed = {(kind, dest) for kind, _, dest, _ in self.all_assets()}
        self.assertIn(("deb", "/usr/bin/weavon"), installed)
        self.assertIn(("rpm", "/usr/bin/weavon"), installed)

    def test_both_packages_hold_the_same_files(self):
        self.assertEqual(sorted(source for source, _, _ in self.deb_assets_from_root()),
                         sorted(source for source, _, _ in self.rpm_assets()))
        sources = {source for source, _, _ in self.deb_assets_from_root()}
        for required in ("README.md", "LICENSE-MIT", "LICENSE-APACHE", "THIRD_PARTY_NOTICES.md",
                         "target/release/THIRD_PARTY_LICENSES.html", "third_party/licences/*",
                         "target/release/completions/weavon.bash", "target/release/completions/_weavon",
                         "target/release/completions/weavon.fish"):
            self.assertIn(required, sources)

    def test_each_source_is_in_the_repository_or_made_by_the_release_job(self):
        made = {"weavon"} | set(re.findall(r'"\$dist/([^"]+)"', self.package_step["run"]))
        for kind, source, _, mode in self.all_assets():
            with self.subTest(package=kind, source=source):
                self.assertIn(mode, ("644", "755"))
                if source.startswith("target/release/"):
                    self.assertIn(source.removeprefix("target/release/"), made)
                else:
                    self.assertTrue([path for path in ROOT.glob(source) if path.is_file()])

    def test_release_job_builds_both_packages_for_each_linux_gnu_target(self):
        gnu = [target for target in release_targets() if target.endswith("-unknown-linux-gnu")]
        self.assertEqual(sorted(gnu), ["aarch64-unknown-linux-gnu", "x86_64-unknown-linux-gnu"])
        self.assertEqual(self.package_step["if"], "endsWith(matrix.target, '-unknown-linux-gnu')")
        build = next(step["run"] for step in self.build_steps if step.get("name") == "Build the stripped binary")
        self.assertIn('--profile dist --target "$TARGET" -p weavon-cli --bin weavon', build)
        names = [step.get("name") for step in self.build_steps]
        self.assertLess(names.index("Generate dependency notices"), self.package_index)
        upload = self.build_steps[self.package_index + 1]
        self.assertTrue(upload["uses"].startswith("actions/upload-artifact@"))
        self.assertEqual(upload["with"]["path"], "artifacts/*")

    def test_tools_have_exact_versions(self):
        run = self.package_step["run"]
        for tool in ("cargo-deb", "cargo-generate-rpm"):
            with self.subTest(tool=tool):
                self.assertRegex(run, rf"cargo install {tool} --version \d+\.\d+\.\d+ --locked\n")
        self.assertIn('cargo deb -p weavon-cli --target "$TARGET" --profile dist --no-build --no-strip', run)
        self.assertIn('cargo generate-rpm -p crates/weavon-cli --target "$TARGET" --profile dist', run)

    def test_ci_builds_both_packages_like_the_release_job(self):
        steps = load_yaml(CI_WORKFLOW)["jobs"]["dist-check"]["steps"]
        names = [step.get("name") for step in steps]
        ci = steps[names.index(CI_LINUX_PACKAGE_STEP)]
        gate = next(index for index, step in enumerate(steps) if "--profile dist" in step.get("run", ""))
        self.assertLess(gate, names.index(CI_LINUX_PACKAGE_STEP))
        release = self.package_step["run"]
        install = r"cargo install \S+ --version \S+ --locked"
        self.assertEqual(len(re.findall(install, release)), 2)
        self.assertEqual(re.findall(install, ci["run"]), re.findall(install, release))
        self.assertEqual(set(re.findall(r'"\$dist/([^"]+)"', ci["run"])) - {"weavon"},
                         set(re.findall(r'"\$dist/([^"]+)"', release)) - {"weavon"})
        self.assertIn('cargo deb -p weavon-cli --profile dist --no-build --no-strip --output "$out/weavon.deb"', ci["run"])
        self.assertIn('cargo generate-rpm -p crates/weavon-cli --profile dist --output "$out/weavon.rpm"', ci["run"])

    def test_ci_gates_the_packages_that_dist_check_built(self):
        jobs = load_yaml(CI_WORKFLOW)["jobs"]
        steps = jobs["dist-check"]["steps"]
        names = [step.get("name") for step in steps]
        upload = steps[names.index(CI_LINUX_PACKAGE_STEP) + 1]
        self.assertTrue(upload["uses"].startswith("actions/upload-artifact@"))
        self.assertEqual(upload["if"], steps[names.index(CI_LINUX_PACKAGE_STEP)]["if"])
        self.assertIn("matrix.features == 'default'", upload["if"])
        self.assertEqual(jobs["dist-check"]["strategy"]["matrix"]["features"].count("default"), 1)
        uploads = [step for job in jobs.values() for step in job.get("steps", [])
                   if str(step.get("uses", "")).startswith("actions/upload-artifact@")
                   and step.get("with", {}).get("name") == upload["with"]["name"]]
        self.assertEqual(uploads, [upload], "one step of one matrix leg uploads the packages")
        self.assertEqual(upload["with"]["path"], "target/linux-packages/weavon.*")
        job = jobs["linux-packages"]
        self.assertEqual(job["needs"], "dist-check")
        self.assertNotIn("if", job)
        self.assertFalse([step for step in job["steps"] if "cargo" in step.get("run", "")], "the job reuses the packages of dist-check")
        (download,) = [step for step in job["steps"] if str(step.get("uses", "")).startswith("actions/download-artifact@")]
        self.assertEqual(download["with"]["name"], upload["with"]["name"])
        gate = job["steps"][-1]["run"]
        self.assertIn("--profile linux-packages", gate)
        self.assertIn(f'--assets {download["with"]["path"]}', gate)

    def test_packages_are_checksummed_and_published(self):
        run = self.package_step["run"]
        for extension in ("deb", "rpm"):
            with self.subTest(extension=extension):
                self.assertIn(f'--output "artifacts/$name.{extension}"', run)
                self.assertIn(f'sha256sum "$name.{extension}" > "$name.{extension}.sha256"', run)
        self.assertIn('name="weavon-${GITHUB_REF_NAME}-$TARGET"', run)
        combine = next(step["run"] for step in self.release_steps if step.get("name") == "Combine the checksums")
        self.assertIn("cat ./*.sha256", combine)
        publish = next(step["run"] for step in self.release_steps if step.get("name") == "Publish the GitHub Release")
        self.assertIn('gh release create "$GITHUB_REF_NAME" artifacts/*', publish)
        self.assertIn('gh release upload "$GITHUB_REF_NAME" artifacts/*', publish)

    def test_recipes_name_one_version_that_is_not_newer_than_the_workspace(self):
        found = {}
        licences = []
        for path in sorted(PACKAGING_DIR.rglob("*")):
            if path.suffix in (".rb", ".json", ".yaml") and not path.name.startswith("._"):
                text = path.read_text(encoding="utf-8")
                versions = set(re.findall(r'(?:version "|"version": "|PackageVersion: |/v|weavon-v|ghcr.io/weavon/weavon:v)(\d+\.\d+\.\d+)', text))
                with self.subTest(recipe=path.name):
                    self.assertEqual(len(versions), 1, versions)
                if path.parent == PACKAGING_DIR / "mcp":
                    self.assertEqual(versions, {self.workspace["version"]})
                else:
                    found[path.relative_to(ROOT).as_posix()] = versions
                licences += re.findall(r'^\s*"?license"?\b.*$', text, re.I | re.M)
        self.assertTrue(found)
        self.assertTrue(licences)
        for line in licences:
            with self.subTest(licence=line):
                self.assertRegex(line, r"MIT.*Apache-2\.0")
        versions = set().union(*found.values())
        self.assertEqual(len(versions), 1, found)
        self.assertLessEqual(release_version(versions.pop()), release_version(self.workspace["version"]))


class VSCodeTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.manifest = json.loads((VSCODE / "package.json").read_text(encoding="utf-8"))
        cls.source = (VSCODE / "extension.js").read_text(encoding="utf-8")

    def test_commands_and_settings(self):
        declared = {c["command"] for c in self.manifest["contributes"]["commands"]}
        registered = set(re.findall(r'registerCommand\(\s*"([^"]+)"', self.source))
        self.assertEqual(declared, registered)
        self.assertEqual(declared, {"weavon.convert", "weavon.exportPdf", "weavon.lint", "weavon.format",
                                    "weavon.diff", "weavon.checkInjection", "weavon.build", "weavon.openAddress"})
        settings = self.manifest["contributes"]["configuration"]["properties"]
        self.assertEqual(settings["weavon.binaryPath"]["default"], "weavon")
        self.assertIs(settings["weavon.lintOnSave"]["default"], True)
        self.assertEqual(self.manifest["dependencies"], {})
        self.assertEqual(self.manifest["main"], "./extension.js")

    def test_no_shell(self):
        self.assertIn("execFile(", self.source)
        self.assertNotRegex(self.source, r"\b(exec|execSync|spawnSync)\(|shell:\s*true")
        self.assertIn("createDiagnosticCollection", self.source)
        self.assertIn("registerDocumentFormattingEditProvider", self.source)
        self.assertIn("onDidSaveTextDocument", self.source)

    def test_readme_links_work_in_the_package(self):
        """vsce turns a relative link into a repository link below plugins/vscode, so a link out of the folder breaks."""
        blob = self.manifest["repository"]["url"].removesuffix(".git") + "/blob/main/"
        readme = (VSCODE / "README.md").read_text(encoding="utf-8")
        for link in re.findall(r"\]\(([^)\s]+)\)", readme):
            with self.subTest(link=link):
                if link.startswith(blob):
                    self.assertTrue((ROOT / link.removeprefix(blob).split("#")[0]).is_file())
                elif not link.startswith(("https://", "#")):
                    path = (VSCODE / link.split("#")[0]).resolve()
                    self.assertTrue(path.is_relative_to(VSCODE) and path.is_file())

    @unittest.skipUnless(shutil.which("node"), "needs node")
    def test_extension_runs(self):
        check = subprocess.run(["node", "--check", str(VSCODE / "extension.js")], capture_output=True, text=True)
        self.assertEqual(check.returncode, 0, check.stderr)
        env = dict(os.environ)
        program = weavon_program()
        if program:
            env["WEAVON_BIN"] = program
        result = subprocess.run(["node", "--test", str(VSCODE / "test" / "extension.test.js")],
                                env=env, capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)


class NeovimTest(unittest.TestCase):
    def test_no_shell(self):
        source = (NVIM / "lua" / "weavon" / "init.lua").read_text(encoding="utf-8")
        self.assertIn("vim.system", source)
        self.assertNotRegex(source, r"os\.execute|io\.popen|vim\.fn\.system|jobstart")
        for name in ("WeavonConvert", "WeavonPdf", "WeavonLint", "WeavonFmt", "WeavonDiff"):
            self.assertIn(f'command("{name}"', source)

    @unittest.skipUnless(shutil.which("luajit"), "needs luajit")
    def test_plugin_runs(self):
        result = subprocess.run(["luajit", str(NVIM / "tests" / "test_weavon.lua")], capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertNotIn("not ok", result.stdout)


class VimTest(unittest.TestCase):
    def test_no_shell(self):
        source = (VIM / "autoload" / "weavon.vim").read_text(encoding="utf-8")
        self.assertIn("job_start", source)
        self.assertNotRegex(source, r"\bsystem\s*\(|\bjobstart\s*\(|\bshellescape\s*\(")
        for name in ("WeavonConvert", "WeavonPdf", "WeavonLint", "WeavonFmt", "WeavonDiff"):
            self.assertIn(name, source)

    @unittest.skipUnless(shutil.which("vim"), "needs vim")
    def test_plugin_runs(self):
        with tempfile.TemporaryDirectory() as temp:
            log = Path(temp) / "test.log"
            env = dict(os.environ)
            env["WEAVON_VIM_TEST_LOG"] = str(log)
            result = subprocess.run(
                ["vim", "-Nu", "NONE", "-es", "-S", str(VIM / "tests" / "test_weavon.vim")],
                env=env, capture_output=True, text=True, errors="replace",
            )
            output = log.read_text(encoding="utf-8") if log.exists() else result.stdout + result.stderr
            self.assertEqual(result.returncode, 0, output)
            self.assertNotIn("not ok", output)
            self.assertIn("ok ", output)


PROSE_FILES = (GUIDE, VSCODE / "README.md", NVIM / "README.md", VIM / "README.md")
_FACT_MARKER_RE = re.compile(r"<!--\s*(?:fact:[A-Za-z0-9_.-]+|/fact)\s*-->")


def prose_lines(path: Path):
    """Yields the prose lines of a Markdown file, without code, fact markers, URLs and table labels."""
    fenced = False
    for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), start=1):
        if line.lstrip().startswith("```"):
            fenced = not fenced
            continue
        if fenced or re.fullmatch(r"\|[\s|:-]+\|", line):
            continue
        text = re.sub(r"`[^`]*`", "", line)
        text = _FACT_MARKER_RE.sub("", text)
        text = re.sub(r"\]\([^)]*\)", "]", text)
        yield number, text


class WritingTest(unittest.TestCase):
    """The guides use plain punctuation, so a reader can follow each sentence out loud."""

    def test_no_colons_semicolons_dashes_or_word_slashes(self):
        for path in PROSE_FILES:
            for number, text in prose_lines(path):
                with self.subTest(file=path.name, line=number):
                    self.assertNotRegex(text, r"[:;–—]|\s--?\s")
                    self.assertNotRegex(text, r"\b[A-Za-z]+/[A-Za-z]+\b")

    def test_colon_between_fact_markers_still_fails(self):
        open_a = "<!-- " + "fact:alpha -->"
        open_b = "<!-- " + "fact:beta -->"
        close = "<!-- " + "/fact -->"
        with tempfile.TemporaryDirectory() as tmp:
            sample = Path(tmp) / "sample.md"
            sample.write_text(
                f"Matches {open_a}first{close}: {open_b}second{close}.\n",
                encoding="utf-8",
            )
            lines = list(prose_lines(sample))
            self.assertEqual(len(lines), 1)
            _, text = lines[0]
            self.assertEqual(text, "Matches first: second.")
            self.assertRegex(text, r"[:;–—]|\s--?\s")


DEPRECATED_FORM_PATTERNS = (
    re.compile(r"""(?:--compat(?:\s*=|\s+)|WEAVON_COMPAT\s*=\s*)['"]?pandoc-3\."""),
    re.compile(r"(?i)(?:^|[\s`\"'(])-AsPandoc(?:\b|:)"),
    re.compile(r"""--pdf-(?:standard|check)(?:\s*=|\s+)['"]?(?:a-2[bu]|ua-1)\b"""),
    re.compile(r"weavon setup --(?:as-pandoc|unlink)\b"),
)
HISTORY_EXEMPT_DOCS = {
    "CHANGELOG.md",
    "PROGRESS.md",
    "docs/ADR.md",
    "docs/BENCHMARKS.md",
    "docs/VISION.md",
    "docs/LAUNCH_SEO.md",
}


def find_deprecated_form_hits(root: Path) -> list[str]:
    """Scans user-facing docs, site pages, CLI help texts, and skills for old flag forms."""
    candidates: list[Path] = []
    for pattern in (
        "README.md",
        "docs/*.md",
        "crates/*/README.md",
        "bindings/*/README.md",
        "plugins/*/README.md",
        "crates/weavon-data/data/cold/*.txt",
        "crates/weavon-cli/cold_texts.txt",
        "site/*.html",
        "site/*.txt",
        "site/*.xml",
        ".claude/skills/verify/**/*.md",
        ".claude/skills/verify/**/*.py",
    ):
        candidates.extend(sorted(root.glob(pattern)))
    hits: list[str] = []
    seen: set[Path] = set()
    for path in candidates:
        if not path.is_file() or path in seen:
            continue
        seen.add(path)
        rel = path.relative_to(root).as_posix()
        if rel in HISTORY_EXEMPT_DOCS:
            continue
        for lineno, line in enumerate(path.read_text(encoding="utf-8", errors="replace").splitlines(), start=1):
            for rx in DEPRECATED_FORM_PATTERNS:
                if rx.search(line):
                    hits.append(f"{rel}:{lineno}: {line.strip()}")
    return hits


C_ABI_BUILD = re.compile(r"^[ \t]*cargo build\b.* -p weavon-c\b.*$", re.M)
BUILD_VARIABLE = re.compile(r"(RUSTFLAGS|RUSTC\w*|CARGO_(?!TERM_)\w+|CC\w*|CFLAGS\w*|AR_\w+|MACOSX_DEPLOYMENT_TARGET|WEAVON_\w+)=")
SKIPPED_TARGETS = re.compile(r"^!endsWith\(matrix\.target, '([^']+)'\)$")


def c_abi_builds(workflow: dict) -> dict[str, list[tuple[str, dict, str]]]:
    """Each weavon-c build step of a workflow by target, as (job, variables, script)."""
    builds: dict[str, list[tuple[str, dict, str]]] = {}
    for name, job in workflow["jobs"].items():
        for step in job.get("steps", []):
            if not C_ABI_BUILD.search(step.get("run", "")):
                continue
            skipped = None
            if "if" in step:
                match = SKIPPED_TARGETS.match(step["if"])
                assert match, f"teach c_abi_builds the condition of {name}: {step['if']}"
                skipped = match.group(1)
            for entry in job["strategy"]["matrix"]["include"]:
                if skipped and entry["target"].endswith(skipped):
                    continue
                def expand(match: re.Match) -> str:
                    key = match.group(1).removeprefix("matrix.")
                    return str(entry[key]) if match.group(1).startswith("matrix.") else match.group(0)
                env = {**workflow.get("env", {}), **job.get("env", {}), **step.get("env", {})}
                env = {key: EXPRESSION.sub(expand, str(value)) for key, value in env.items()}
                builds.setdefault(entry["target"], []).append((name, env, step["run"]))
    return builds


def c_abi_build(env: dict, script: str) -> list[str]:
    """Runs a step up to its weavon-c build and returns the cargo arguments and the build variables."""
    stub = 'cargo() { printf "arg %s\\n" "$@"; env; }\n'
    script = stub + script[: C_ABI_BUILD.search(script).end()]
    fixed = {"PATH": os.environ["PATH"], "HOME": "/home/runner", "GITHUB_WORKSPACE": "/work"}
    result = subprocess.run(["bash", "-e", "-c", script], env={**fixed, **env}, cwd=ROOT, capture_output=True, text=True, check=True)
    lines = result.stdout.splitlines()
    return [line for line in lines if line.startswith("arg ")] + sorted(filter(BUILD_VARIABLE.match, lines))


def c_abi_differences(release: dict, publish: dict) -> list[str]:
    """Each wheel library of publish.yml that is not built as the release library of release.yml."""
    released, published = c_abi_builds(release), c_abi_builds(publish)
    problems = [] if published else ["publish.yml has no weavon-c build"]
    for target, builds in sorted(published.items()):
        if len(released.get(target, [])) != 1:
            problems.append(f"release.yml has {len(released.get(target, []))} weavon-c builds for {target}, not 1")
            continue
        expected = c_abi_build(*released[target][0][1:])
        for job, env, script in builds:
            actual = c_abi_build(env, script)
            if actual != expected:
                problems.append(f"{target}: publish.yml job {job} builds weavon-c with {actual}, release.yml with {expected}")
    return problems


class CAbiFlagsTest(unittest.TestCase):
    """The weavon-c library of each wheel gets the features, profile and flags of the release library."""

    @classmethod
    def setUpClass(cls):
        if shutil.which("bash") is None:
            raise unittest.SkipTest("the weavon-c build steps need bash")
        cls.release = load_yaml(RELEASE_WORKFLOW)
        cls.publish = load_yaml(PUBLISH_WORKFLOW)

    def test_each_wheel_library_is_built_as_the_release_library(self):
        self.assertEqual(c_abi_differences(self.release, self.publish), [])
        self.assertEqual(len(c_abi_builds(self.publish)), 5)

    def test_a_changed_wheel_build_is_a_difference(self):
        def without_zopfli(workflow):
            del workflow["env"]["WEAVON_ZOPFLI"]

        def edit_scripts(old, new):
            def edit(workflow):
                for job in workflow["jobs"].values():
                    for step in job.get("steps", []):
                        if C_ABI_BUILD.search(step.get("run", "")):
                            step["run"] = step["run"].replace(old, new)
            return edit

        changes = {
            "outliner flag": (edit_scripts(" -Cllvm-args=-machine-outliner-reruns=1", ""), "aarch64-apple-darwin"),
            "feature": (edit_scripts("-p weavon-c", "-p weavon-c --features x"), "x86_64-unknown-linux-gnu"),
            "profile": (edit_scripts("--profile dist-lib", "--profile dist"), "x86_64-pc-windows-msvc"),
            "static CRT": (edit_scripts("+crt-static", "-crt-static"), "x86_64-pc-windows-msvc"),
            "deployment target": (edit_scripts("TARGET=13.0", "TARGET=14.0"), "x86_64-apple-darwin"),
            "workflow variable": (without_zopfli, "aarch64-unknown-linux-gnu"),
        }
        for label, (change, target) in changes.items():
            with self.subTest(label):
                publish = copy.deepcopy(self.publish)
                change(publish)
                problems = c_abi_differences(self.release, publish)
                self.assertTrue(any(problem.startswith(f"{target}:") for problem in problems), problems)


class CanonicalFormsTest(unittest.TestCase):
    """User-facing docs and CLI help use canonical `--compat=pandoc` and `weavon setup pandoc`."""

    def test_no_old_compat_or_as_pandoc_forms_in_docs_and_help(self):
        hits = find_deprecated_form_hits(ROOT)
        self.assertEqual(hits, [], "Deprecated CLI/installer forms found:\n" + "\n".join(hits))

    def test_canonical_forms_checker_rejects_old_flags(self):
        samples = [
            "weavon --compat=pandoc-3.14 doc.md",
            "weavon --compat pandoc-3.14 doc.md",
            'weavon --compat "pandoc-3.13" doc.md',
            "WEAVON_COMPAT=pandoc-3.14 weavon doc.md",
            "install.ps1 -AsPandoc",
            "install.ps1 -aspandoc",
            "install.ps1 -AsPandoc:$true",
            "weavon --pdf-standard=a-2u doc.md -o doc.pdf",
            "weavon --pdf-standard ua-1 doc.md -o doc.pdf",
            "weavon --pdf-check a-2b doc.md -o doc.pdf",
            "weavon setup --as-pandoc",
            "weavon setup --unlink --dir ~/bin",
        ]
        with tempfile.TemporaryDirectory() as tmp:
            temp_root = Path(tmp)
            (temp_root / "docs").mkdir()
            (temp_root / "docs" / "SAMPLE.md").write_text(
                "\n".join(samples) + "\n",
                encoding="utf-8",
            )
            hits = find_deprecated_form_hits(temp_root)
            self.assertEqual(len(hits), len(samples), hits)


if __name__ == "__main__":
    unittest.main()
