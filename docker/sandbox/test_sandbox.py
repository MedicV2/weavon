import re
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
BASES = {
    "e2b": "python:3.12-slim-bookworm",
    "daytona": "ubuntu:24.04",
    "openhands": "python:3.12-bookworm",
    "modal": "python:3.12-slim-bookworm",
    "actions-runner-images": "ghcr.io/actions/actions-runner:latest",
}


class SandboxTests(unittest.TestCase):
    def test_images_and_documented_targets(self):
        files = {path.name.removeprefix("Dockerfile.") for path in HERE.glob("Dockerfile.*")}
        self.assertEqual(files, set(BASES))
        guide = (HERE / "README.md").read_text()
        for target in BASES:
            self.assertIn(f"`{target}`", guide)

    def test_builds_use_the_verified_installer_and_check_the_installed_program(self):
        script = "devcontainer-feature/weavon/install.sh"
        self.assertTrue((ROOT / script).is_file())
        ignore = (ROOT / ".dockerignore").read_text().splitlines()
        self.assertNotIn("devcontainer-feature/", ignore)
        for name, base in BASES.items():
            with self.subTest(image=name):
                text = (HERE / f"Dockerfile.{name}").read_text()
                self.assertEqual(re.findall(r"^FROM (.+)$", text, re.M), [base])
                self.assertNotRegex(text, r"\b(?:curl|wget|ADD)\b")
                lines = text.replace("\\\n", "").splitlines()
                commands = [" ".join(line.split()) for line in lines]
                copy = commands.index(f"COPY {script} /tmp/install-weavon.sh")
                self.assertIn("ARG WEAVON_VERSION", commands[:copy])
                self.assertIn("ARG WEAVON_SHA256", commands[:copy])
                self.assertEqual(commands[copy + 1], 'RUN VERSION="$WEAVON_VERSION" sh /tmp/install-weavon.sh '
                                 '&& rm /tmp/install-weavon.sh && weavon --version')
                if name == "actions-runner-images":
                    self.assertEqual(commands[-1], "USER runner")
