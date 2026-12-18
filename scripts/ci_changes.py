"""Select the Rust jobs for a pull request. Unknown inputs require all jobs."""

import os
import subprocess
from pathlib import PurePosixPath

SAFE_FOLDERS = (
    "docs/", "site/", "changelog.d/", "tools/", "packaging/", "recipes/",
    ".claude/skills/", "skills/", "devcontainer-feature/", "spec/proof/",
)
SAFE_FILES = {
    "README.md", "CHANGELOG.md", "AGENTS.md", "Dockerfile",
    ".github/workflows/docker.yml",
    "scripts/ci_retry.py", "scripts/test_ci_retry.py", "scripts/gen_inventory.py",
    "spec/facts-allowlist.json", "spec/commonmark-spec.json",
    "spec/pandoc-testsuite.json", "spec/pandoc-testsuite-baseline.json",
}


def needs_rust(paths: list[str]) -> bool:
    if not paths:
        return True
    for path in paths:
        file = PurePosixPath(path)
        if file.name in {"Cargo.toml", "Cargo.lock", "rust-toolchain", "rust-toolchain.toml"}:
            return True
        if path.endswith((".rs", ".c", ".h", ".cpp", ".hpp")) or ".cargo" in file.parts:
            return True
        if path.startswith(("tools/measure/", "packaging/linux/")) or path in {"site/install.ps1", "site/install.sh"}:
            return True
        if path not in SAFE_FILES and not path.startswith(SAFE_FOLDERS):
            return True
    return False


def run_rust_jobs(event: str, base: str, head: str) -> bool:
    if event != "pull_request" or not base or not head:
        return True
    diff = subprocess.run(
        ["git", "diff", "--no-renames", "--name-only", "-z", f"{base}...{head}", "--"],
        stdout=subprocess.PIPE,
    )
    if diff.returncode:
        return True
    return needs_rust(os.fsdecode(diff.stdout).rstrip("\0").split("\0"))


if __name__ == "__main__":
    rust = run_rust_jobs(os.environ["GITHUB_EVENT_NAME"], os.environ["BASE"], os.environ["HEAD_SHA"])
    print(f"rust={str(rust).lower()}")
