"""The structural audit of the GitHub workflows for the unified gate.

The audit reads each workflow with `workflow_yaml` and checks its structure:

- each required gate call (for example `--profile ci` in ci.yml) is a step that
  runs only `python -B scripts/gate.py ...`;
- required gates reject conditions except for the CI path filter on Rust jobs
  and reject `continue-on-error:`;
- a workflow with a pull_request trigger has the exact concurrency setting
  below, so a push to main never shares a group with a different push.
"""

from __future__ import annotations

import re
from dataclasses import dataclass
from pathlib import Path
from typing import Callable

import workflow_yaml

# One plain gate call: arguments and "$VARIABLE" values, no shell operator that
# could change the exit code (`|| true`, `;`, `&`, a pipe, a redirect, `$(...)`).
# actions/checkout writes `+<commit>:refs/tags/<tag>` for an annotated tag, so the
# local tag is lightweight. A job that checks release notes from the tag must fetch
# the tag object again in a step with this name before the gate step.
RESTORE_TAG_STEP = "Fetch the annotated release tag"
TAG_NOTE_CALLS = ("--profile release", "--profile publish")

GATE_CALL = re.compile(r"""^python3? -B scripts/gate\.py(?:\s+(?:[\w./=:+-]+|"\$\{?\w+\}?"))*$""")

# Each push gets its own group (its commit), so GitHub never drops a pending
# run of main. A new push to a pull request cancels the older run of that pull request.
CONCURRENCY_GROUP = (
    "${{ github.workflow }}-${{ github.event_name == 'pull_request' "
    "&& format('pr-{0}', github.event.pull_request.number) || github.sha }}"
)
CONCURRENCY_CANCEL = "${{ github.event_name == 'pull_request' }}"


# The `run:` steps that are not checks, keyed by (workflow, job, step name), with
# the reason. Each other `run:` step must be a gate call, so the local gate and
# CI run the same checks. A step here may stop on a build error, but it decides
# no verdict about the product.
CI = ".github/workflows/ci.yml"
RELEASE = ".github/workflows/release.yml"
PUBLISH = ".github/workflows/publish.yml"
PAGES = ".github/workflows/pages.yml"
DOCKER = ".github/workflows/docker.yml"
BENCH = ".github/workflows/benchmarks.yml"
TIMING = ".github/workflows/timing.yml"
IGNORED = ".github/workflows/ignored-tests.yml"
NIX = ".github/workflows/nix.yml"
FUZZ = ".github/workflows/fuzz.yml"
VALIDATE = ".github/workflows/validate.yml"
RECIPES = ".github/workflows/recipes.yml"
DASHBOARD = ".github/workflows/dashboard.yml"
SPEED = ".github/workflows/speed-probe.yml"
SIZE = ".github/workflows/size.yml"
CI_RETRY = ".github/workflows/ci-retry.yml"
_RUST = "setup: installs the Rust toolchain of rust-toolchain.toml"
RUST_JOBS = {"platform", "musl", "plugin-packs", "dist-check", "msrv", "semver", "bindings"}


def rust_filter(rel: str, job_id: str, job: dict) -> bool:
    check = "needs.check.result == 'success' && " if job_id == "platform" else ""
    condition = "${{ !cancelled() && " + check + "(needs.changes.result != 'success' || needs.changes.outputs.rust != 'false') }}"
    return (
        rel == CI and job_id in RUST_JOBS
        and job.get("needs") == (["changes", "check"] if job_id == "platform" else "changes")
        and job.get("if") == condition
    )


NON_CHECK_STEPS: dict[tuple[str, str, str], str] = {
    (CI, "changes", "Select Rust jobs"): "setup: select the jobs for the changed paths",
    (FUZZ, "fuzz", "Install the pinned nightly toolchain"): "setup: installs the nightly toolchain that cargo-fuzz needs",
    (FUZZ, "fuzz", "Install cargo-fuzz"): "setup: installs the pinned cargo-fuzz",
    (FUZZ, "fuzz", "Fuzz ${{ matrix.target }}"): "build: builds and runs one fuzz target; a crash fails the job and keeps its input",
    (TIMING, "timing", "Install the Rust toolchain from rust-toolchain.toml"): _RUST,
    (RECIPES, "recipes", "Install the Rust toolchain from rust-toolchain.toml"): _RUST + " for the weavon program of the recipe tests",
    (DASHBOARD, "dashboard", "Install the Rust toolchain from rust-toolchain.toml"): _RUST,
    (DASHBOARD, "dashboard", "Build the release binary"): "build: the binary that the roundtrip check converts with",
    (TIMING, "timing", "Install open CJK fonts for embedded PDF tests"): "setup: installs Noto CJK fonts for the timing-tests check",
    (CI, "musl", "Install musl toolchain"): "setup: installs musl-gcc for the musl-binary check",
    (CI, "musl", "Install the Rust toolchain and musl target"): _RUST + " and the musl target",
    (BENCH, "benchmark", "Preserve LF line endings on Windows checkout"): "setup: sets core.autocrlf before the checkout",
    (BENCH, "benchmark", "Install Rust toolchain and wasm32 target"): _RUST + " and the wasm32 target",
    (BENCH, "benchmark", "Install Pandoc 3.14, Typst 0.15.1, and Tectonic 0.17.0 with SHA-256 checks"): "setup: installs the compared programs",
    (BENCH, "benchmark", "Build stripped Weavon dist binary"): "build: the measured binary",
    (BENCH, "benchmark", "Build WebAssembly bundles (core dist, core dist-wasm, pdf dist-wasm)"): "build: the measured WebAssembly bundles",
    (BENCH, "benchmark", "Run full benchmark suite"): "build: writes the result file that the bench-results gate step verifies",
    (SPEED, "probe", "Preserve LF line endings on Windows checkout"): "setup: sets core.autocrlf before the checkout",
    (SPEED, "probe", "Check out the measured main commit"): "setup: adds a worktree of the commit to measure and refuses a commit that is not on main",
    (SPEED, "probe", "Install the Rust toolchain and target"): _RUST + " of the measured commit and the target",
    (SPEED, "probe", "Install the pinned tools with a SHA-256 check"): "setup: installs the compared program, the timer and the profiler",
    (SPEED, "probe", "Build the empty C program"): "build: the program that the start time is measured above",
    (SPEED, "probe", "Build the measured Weavon dist binary"): "build: the measured binary of the chosen candidate",
    (SPEED, "probe", "Build the Weavon binary with symbols for the profiles"): "build: the binary that samply records",
    (SPEED, "probe", "Run the speed probe"): "build: writes the result file that the bench-results gate step verifies",
    (SPEED, "probe", "Allow perf events for samply on Linux"): "setup: lets samply record on Linux, only when the run asks for it",
    (SPEED, "probe", "Record the samply profiles"): "build: writes the profile file, which is not a timing result",
    (CI, "check", "Install the Rust toolchain from rust-toolchain.toml and wasm32 target"): _RUST + " and the wasm32 target",
    (CI, "plugin-packs", "Install the Rust toolchain from rust-toolchain.toml and wasm32 target"): _RUST + " and the wasm32 target",
    (CI, "check", "Install LuaJIT, Vim and Poppler for the editor and PDF tests"): "setup: installs LuaJIT and Vim for editor tests and pdftotext for Shield tests",
    (CI, "check", "Install Asciidoctor 2.0.26 with a SHA-256 check"): "setup: installs Asciidoctor for the asciidoc-grid check",
    (CI, "check", "Install open CJK fonts for embedded PDF tests"): "setup: installs Noto CJK fonts for the rust-tests check",
    (CI, "check", "Install the Pandoc 3.14 oracle with a SHA-256 check"): "setup: installs the oracle for the data-file units of the rust-tests check",
    (CI, "platform", "Install open CJK fonts for embedded PDF tests"): "setup: installs Noto CJK fonts for the rust-tests check on Linux",
    (CI, "platform", "Install the Rust toolchain from rust-toolchain.toml"): _RUST,
    (CI, "dist-check", "Install the Rust toolchain from rust-toolchain.toml"): _RUST,
    (CI, "dist-check", "Build the Debian and RPM packages"): "package: builds the .deb and .rpm files of the release step from the dist binary for the linux-packages gate; the notices file stands in for THIRD_PARTY_LICENSES.html",
    (CI, "bindings", "Install the Rust toolchain from rust-toolchain.toml"): _RUST,
    (CI, "semver", "Install the Rust toolchain from rust-toolchain.toml"): _RUST,
    (RELEASE, "verify-version", "Install the Rust toolchain from rust-toolchain.toml"): _RUST,
    (RELEASE, "verify-version", "Fetch the annotated release tag"): "setup: restores the annotated tag that actions/checkout replaces",
    (RELEASE, "build", "Install musl toolchain"): "setup: installs musl-gcc for the musl targets",
    (RELEASE, "build", "Install the Rust toolchain and target"): _RUST + " and the target",
    (RELEASE, "build", "Build the stripped binary"): "build: the release-build gate checks the binary",
    (RELEASE, "build", "Build the C ABI shared library"): "build: the release-build gate checks the library",
    (RELEASE, "build", "Generate dependency notices"): "build: writes THIRD_PARTY_LICENSES.html; cargo-deny in the release gate checks the licences",
    (RELEASE, "build", "Package the binary and licences"): "package: archives and checksums",
    (RELEASE, "build", "Package the C ABI shared library"): "package: archives and checksums",
    (RELEASE, "build", "Package the Debian and RPM packages"): "package: .deb and .rpm files and checksums",
    (SIZE, "measure", "Install musl toolchain"): "setup: installs musl-gcc for the musl targets",
    (SIZE, "measure", "Build and measure the base and the candidate"): "build: the release build of two commits, and a size record that size_ledger.py reads",
    (RELEASE, "release", "Combine the checksums"): "package: joins the checksum files of the archives",
    (RELEASE, "release", "Publish the GitHub Release"): "publish: uploads the archives and the checked notes",
    (PUBLISH, "verify-version", "Install the Rust toolchain from rust-toolchain.toml"): _RUST,
    (PUBLISH, "verify-version", "Choose the tag and the commit"): "setup: chooses the tag that the publish gate checks",
    (PUBLISH, "verify-version", "Fetch the annotated release tag"): "setup: restores the annotated tag that actions/checkout replaces",
    (PUBLISH, "build-python-wheels", "Install the Rust toolchain and target"): _RUST + " and the target",
    (PUBLISH, "build-python-wheels", "Build libweavon_c with unwind support"): "build: the wheel gate checks the library",
    (PUBLISH, "build-python-wheels", "Build the platform wheel"): "build: the wheel gate checks the wheel",
    (PUBLISH, "build-python-wheels-linux", "Configure Python 3.12 and install the Rust toolchain"): "setup: Python and Rust in the manylinux container",
    (PUBLISH, "build-python-wheels-linux", "Build libweavon_c with unwind support"): "build: the wheel gate checks the library",
    (PUBLISH, "build-python-wheels-linux", "Build the manylinux_2_28 wheel"): "build: the wheel gate checks the wheel",
    (PUBLISH, "publish-pypi", "Build the source distribution"): "build: the PyPI gate checks the upload set",
    (PUBLISH, "publish-npm", "Install the Rust toolchain and the WebAssembly target"): _RUST + " and the wasm32 target",
    (PUBLISH, "publish-npm", "Build the WebAssembly module"): "build: the npm gate checks the package",
    (PUBLISH, "publish-npm", "Add the module and licence files to the package"): "package: lists the files of the npm package",
    (PUBLISH, "publish-npm", "Install npm 11"): "setup: Trusted Publishing needs npm 11.5.1 or later",
    (PUBLISH, "publish-npm", "Publish to npm with provenance"): "publish: uploads the checked package",
    (PUBLISH, "publish-crates", "Install the Rust toolchain from rust-toolchain.toml"): _RUST,
    (PUBLISH, "publish-crates", "Publish the crates in dependency order"): "publish: uploads the crates",
    (PUBLISH, "publish-vscode", "Install the Rust toolchain from rust-toolchain.toml"): _RUST + " for the weavon program of the tests",
    (PUBLISH, "publish-vscode", "Package the extension"): "package: writes weavon.vsix",
    (PUBLISH, "publish-vscode", "Publish to the VS Code Marketplace"): "publish: uploads weavon.vsix",
    (IGNORED, "ignored", "Install the Rust toolchain from rust-toolchain.toml"): _RUST,
    (IGNORED, "ignored", "Install open CJK fonts for embedded PDF tests"): "setup: installs Noto CJK fonts for the ignored-tests check",
    (IGNORED, "ignored", "Install the Pandoc 3.14 oracle with a SHA-256 check"): "setup: installs the oracle for the ignored-tests check",
    (NIX, "nix", "Install Nix 2.36.0 with a SHA-256 check"): "setup: installs Nix for the nix-sandbox-tests check",
    (PAGES, "build", "Install the Rust toolchain from rust-toolchain.toml and the wasm32 target"): _RUST + " and the wasm32 target",
    (PAGES, "build", "Build the WebAssembly module with the PDF feature"): "build: the pages gate checks the module",
    (PAGES, "build", "Copy the module into the site"): "build: puts the module into site/",
    (PAGES, "deploy", "Verify live site matches deployed commit"): "publish: reads the deployed site at weavon.org after the deploy, not the repository",
    (PAGES, "notify-indexnow", "Notify IndexNow for weavon.org"): "publish: tells IndexNow about the deployed site",
    (DOCKER, "image", "Choose the tag and the image name"): "setup: chooses the tag and the image name",
    (DOCKER, "image", "Wait for the Linux release archives"): "setup: waits for the release archives that the image uses",
    (DOCKER, "image", "Log in to the GitHub Container Registry"): "setup: registry login",
    (DOCKER, "image", "Build and push the image"): "publish: the container gate checks the pushed image",
    (VALIDATE, "validate", "Install the Rust toolchain from rust-toolchain.toml"): _RUST,
    (VALIDATE, "validate", "Install fonts and Poppler for the validation corpus"): "setup: installs the Noto fonts and pdftoppm and pdftotext for the visual-gate check",
    (VALIDATE, "validate", "Install veraPDF 1.30.4 and EPUBCheck 5.4.0 with SHA-256 checks"): "setup: installs the checkers of the pdf-epub-compliance check",
    (VALIDATE, "validate", "Build the weavon binary"): "build: the program that converts the validation corpus",
    (VALIDATE, "validate", "Convert the validation corpus"): "build: writes the outputs and the manifest that the validate gate checks; a failed conversion is a record of the manifest",
    (CI_RETRY, "retry", "Re-run the jobs that no hosted runner took"): "retry: re-runs a CI run whose only failures are jobs that no hosted runner took; the CI run decides the verdict",
}


@dataclass(frozen=True)
class Step:
    workflow: str
    job: str
    index: int
    data: dict

    @property
    def label(self) -> str:
        name = self.data.get("name") or self.data.get("uses") or f"step {self.index + 1}"
        return f"{self.workflow} job {self.job!r} step {name!r}"


def run_commands(run: str) -> list[str]:
    """The command lines of a `run:` script: continuations joined, blank and comment lines removed."""
    joined = re.sub(r"\\\n\s*", " ", run)
    return [line.strip() for line in joined.splitlines() if line.strip() and not line.strip().startswith("#")]


def is_gate_step(step: Step) -> bool:
    run = step.data.get("run")
    return isinstance(run, str) and "scripts/gate.py" in run


def load(path: Path, rel: str, problems: list[str]) -> dict | None:
    try:
        data = workflow_yaml.loads(path.read_text(encoding="utf-8"))
    except (OSError, workflow_yaml.WorkflowYamlError) as error:
        problems.append(f"{rel}: cannot read the workflow: {error}")
        return None
    if not isinstance(data, dict) or not isinstance(data.get("jobs"), dict):
        problems.append(f"{rel}: the workflow has no jobs mapping")
        return None
    return data


def steps_of(rel: str, data: dict, problems: list[str]) -> list[Step]:
    steps: list[Step] = []
    for job_id, job in data["jobs"].items():
        if not isinstance(job, dict):
            problems.append(f"{rel}: job {job_id!r} is not a mapping")
            continue
        for index, step in enumerate(job.get("steps") or []):
            if not isinstance(step, dict):
                problems.append(f"{rel}: job {job_id!r} step {index + 1} is not a mapping")
                continue
            steps.append(Step(rel, job_id, index, step))
    return steps


def triggers(data: dict) -> set[str]:
    on = data.get("on")
    if isinstance(on, str):
        return {on}
    if isinstance(on, list):
        return {str(item) for item in on}
    if isinstance(on, dict):
        return set(on)
    return set()


def audit_concurrency(rel: str, data: dict, problems: list[str]) -> None:
    if not triggers(data) & {"pull_request", "pull_request_target"}:
        return
    concurrency = data.get("concurrency")
    if not isinstance(concurrency, dict):
        problems.append(f"{rel}: a pull_request workflow must define a concurrency mapping")
        return
    if concurrency.get("group") != CONCURRENCY_GROUP:
        problems.append(
            f"{rel}: the concurrency group must be exactly {CONCURRENCY_GROUP!r}, got {concurrency.get('group')!r}"
        )
    if concurrency.get("cancel-in-progress") != CONCURRENCY_CANCEL:
        problems.append(
            f"{rel}: cancel-in-progress must be exactly {CONCURRENCY_CANCEL!r}, got {concurrency.get('cancel-in-progress')!r}"
        )


def audit_gate_steps(
    rel: str,
    data: dict,
    steps: list[Step],
    required: dict[str, bool],
    problems: list[str],
) -> None:
    found: set[str] = set()
    for step in steps:
        if not is_gate_step(step):
            continue
        commands = run_commands(step.data["run"])
        if len(commands) != 1 or not GATE_CALL.match(commands[0]):
            problems.append(f"{step.label}: a gate step must run only `python -B scripts/gate.py ...`, got {commands!r}")
            continue
        for key in ("if", "continue-on-error"):
            if key in step.data:
                problems.append(f"{step.label}: a gate step must not have `{key}:`")
        job = data["jobs"][step.job]
        if "continue-on-error" in job:
            problems.append(f"{step.label}: the job of a gate step must not have `continue-on-error:`")
        call = f" {commands[0]} "
        if any(f" {token} " in call for token in TAG_NOTE_CALLS):
            earlier = [s.data.get("name") for s in steps if s.job == step.job and s.index < step.index]
            if RESTORE_TAG_STEP not in earlier:
                problems.append(f"{step.label}: the job must run the step {RESTORE_TAG_STEP!r} before the gate step")
        for token, unconditional in required.items():
            if f" {token} " in call:
                found.add(token)
                if unconditional and "if" in job and not rust_filter(rel, step.job, job):
                    problems.append(f"{step.label}: the job of the required gate call {token!r} must not have `if:`")
    for token in required:
        if token not in found:
            problems.append(f"{rel}: missing required gate call {token!r}")


def audit_run_steps(rel: str, steps: list[Step], problems: list[str]) -> None:
    """Each `run:` step is a gate call or a listed non-check step (setup, build, package, publish, retry)."""
    for step in steps:
        if "run" not in step.data or is_gate_step(step):
            continue
        name = step.data.get("name")
        if not name:
            problems.append(f"{step.label}: a run step needs a name")
        elif (rel, step.job, name) not in NON_CHECK_STEPS:
            problems.append(
                f"{step.label}: a run step that is not a gate call must be a non-check step in "
                "NON_CHECK_STEPS of scripts/workflow_audit.py; move a check into scripts/gate.py"
            )


def stale_non_check_steps(root: Path) -> list[str]:
    """Entries of NON_CHECK_STEPS that name no step of a workflow."""
    present: set[tuple[str, str, str]] = set()
    for rel in sorted({key[0] for key in NON_CHECK_STEPS}):
        problems: list[str] = []
        data = load(root / rel, rel, problems)
        if data is None:
            continue
        present |= {(rel, step.job, step.data.get("name")) for step in steps_of(rel, data, problems) if "run" in step.data}
    return [f"{key[0]} job {key[1]!r} step {key[2]!r}: NON_CHECK_STEPS names a step that does not exist" for key in NON_CHECK_STEPS if key not in present]


def tool_pins(root: Path, action: str, expected: Callable[[list[str]], str]) -> list[str]:
    """Each job installs with `action` exactly `expected(gate calls of the job)`, and no job lacks that step."""
    problems: list[str] = []
    for path in sorted((root / ".github/workflows").glob("*.yml")):
        if path.name.startswith("._"):
            continue
        rel = path.relative_to(root).as_posix()
        data = load(path, rel, problems)
        if data is None:
            continue
        steps = steps_of(rel, data, problems)
        for job in dict.fromkeys(step.job for step in steps):
            job_steps = [step for step in steps if step.job == job]
            calls = [call for step in job_steps if is_gate_step(step) for call in run_commands(step.data["run"])]
            tools = expected(calls)
            installs = [step for step in job_steps if str(step.data.get("uses", "")).startswith(action)]
            if tools and not installs:
                problems.append(f"{rel} job {job!r}: the gate calls need a {action} step with tool {tools!r} (PINNED_TOOLS in scripts/gate.py)")
            for step in installs:
                tool = (step.data.get("with") or {}).get("tool")
                if tool != tools:
                    problems.append(f"{step.label}: tool must be exactly {tools!r} (PINNED_TOOLS in scripts/gate.py), got {tool!r}")
    return problems


# The job that each macOS job of a workflow must wait for. The macOS queue is
# the slowest resource of CI, so a macOS job starts only after the fast Linux
# job passes on the same commit (docs/CONTRIBUTING.md).
MACOS_NEEDS = {".github/workflows/ci.yml": "check"}


def runs_on(job: dict, system: str) -> bool:
    labels = [str(job.get("runs-on", ""))]
    matrix = (job.get("strategy") or {}).get("matrix") or {}
    for value in matrix.values() if isinstance(matrix, dict) else ():
        labels += [str(item) for item in value] if isinstance(value, list) else [str(value)]
    return any(system in label for label in labels)


def audit_macos_needs(rel: str, data: dict, problems: list[str]) -> None:
    gate_job = MACOS_NEEDS.get(rel)
    if gate_job is None:
        return
    for job_id, job in data["jobs"].items():
        if job_id == gate_job or not isinstance(job, dict) or not runs_on(job, "macos"):
            continue
        needs = job.get("needs")
        needs = [needs] if isinstance(needs, str) else needs or []
        if gate_job not in needs:
            problems.append(f"{rel} job {job_id!r}: a macOS job must have `needs: [{gate_job}]`")
        if "if" in job and not rust_filter(rel, job_id, job):
            problems.append(f"{rel} job {job_id!r}: a macOS job must not have `if:` except for the CI path filter")


# A POSIX variable such as $TARGET or ${TARGET}. A `${{ }}` expression and a
# PowerShell `$env:NAME` do not match.
POSIX_VARIABLE = re.compile(r"\$(?:\{\w+\}|(?!env:)[A-Za-z_]\w*)")


def default_shell(mapping: dict) -> object:
    return ((mapping.get("defaults") or {}).get("run") or {}).get("shell")


def audit_windows_shell(data: dict, steps: list[Step], problems: list[str]) -> None:
    """PowerShell, the default shell of Windows, expands a POSIX variable to an empty string."""
    for step in steps:
        job = data["jobs"][step.job]
        run = step.data.get("run")
        if not isinstance(run, str) or not runs_on(job, "windows"):
            continue
        if step.data.get("shell") or default_shell(job) or default_shell(data):
            continue
        variable = POSIX_VARIABLE.search(run)
        if variable:
            problems.append(
                f"{step.label}: a run step of a job that can run on Windows must set `shell: bash` "
                f"to use {variable.group()}"
            )


# GitHub stops a hosted job after 360 minutes.
MAX_JOB_MINUTES = 360


def audit_job_timeouts(rel: str, data: dict, problems: list[str]) -> None:
    for job_id, job in data["jobs"].items():
        if not isinstance(job, dict) or "uses" in job:
            continue
        minutes = str(job.get("timeout-minutes", ""))
        if not minutes.isdigit() or not 0 < int(minutes) <= MAX_JOB_MINUTES:
            problems.append(
                f"{rel} job {job_id!r}: set `timeout-minutes` to about 2 times the usual job time "
                f"(a whole number from 1 to {MAX_JOB_MINUTES})"
            )


def audit_workflow(root: Path, rel: str, required: dict[str, bool]) -> list[str]:
    problems: list[str] = []
    data = load(root / rel, rel, problems)
    if data is None:
        return problems
    steps = steps_of(rel, data, problems)
    audit_concurrency(rel, data, problems)
    audit_macos_needs(rel, data, problems)
    audit_job_timeouts(rel, data, problems)
    audit_gate_steps(rel, data, steps, required, problems)
    audit_run_steps(rel, steps, problems)
    audit_windows_shell(data, steps, problems)
    return problems
