"""Compare the pack runner on CPU and Apple silicon. Use local files only."""

import argparse
import json
import os
from pathlib import Path
from statistics import median
import subprocess
import tempfile
import time


PROVIDERS = {
    "cpu": "CPUExecutionProvider",
    "metal": "WebGpuExecutionProvider",
    "coreml": "CoreMLExecutionProvider",
}


def document(data):
    page = json.loads(data)
    scores = []

    def visit(value):
        if isinstance(value, dict):
            for child in value.values():
                visit(child)
        elif isinstance(value, list):
            if len(value) == 2 and value[0] == "confidence":
                scores.append(round(float(value[1]) * 1000))
                value[1] = None
            else:
                for child in value:
                    visit(child)

    visit(page["blocks"])
    if not scores or b'"bbox"' not in data or b'"Str"' not in data:
        raise ValueError("The page has no recognized text, confidence or bounding box.")
    return page, scores


def compare(expected, actual):
    if expected[0] != actual[0]:
        raise ValueError("The text, layout or bounding boxes differ.")
    error = max(abs(a - b) for a, b in zip(expected[1], actual[1], strict=True))
    if error > 1:
        raise ValueError(f"The block confidence differs by {error / 1000}.")
    return error / 1000


def profiles(folder, device):
    files = sorted(folder.glob("*.json"))
    if len(files) != 2:
        raise ValueError(f"Expected two model profiles. Found {len(files)}.")
    for path in files:
        events = json.loads(path.read_bytes())
        nodes = [e for e in events if e["cat"] == "Node" and e["args"].get("provider") == PROVIDERS[device]]
        if not nodes:
            raise ValueError(f"The model did not use {PROVIDERS[device]}.")
        duration = sum(e["dur"] for e in events if e["name"] == "model_run")
        print(f"{device} {len(nodes)} nodes, {duration / 1000:.3f} ms of inference")


def read(args, page, device, profile=None):
    env = os.environ.copy()
    env["WEAVON_OCR_DEVICE"] = device
    env.pop("WEAVON_OCR_PROFILE", None)
    if profile:
        env["WEAVON_OCR_PROFILE"] = str(profile / "model")
    program = args.baseline if device == "cpu" and args.baseline else args.bin
    cmd = [program, "--pack", args.pack]
    if args.lang:
        cmd.extend(["--lang", args.lang])
    start = time.perf_counter_ns()
    result = subprocess.run(cmd, env=env, input=page, capture_output=True, timeout=300, check=True)
    elapsed = (time.perf_counter_ns() - start) / 1e6
    if result.stderr:
        raise ValueError(result.stderr.decode(errors="replace"))
    if profile:
        profiles(profile, device)
    return document(result.stdout), elapsed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", required=True)
    parser.add_argument("--baseline", help="CPU binary before the change")
    parser.add_argument("--pack", required=True)
    parser.add_argument("--lang")
    parser.add_argument("--device", choices=["coreml", "metal"], default="metal")
    parser.add_argument("--runs", type=int, default=5)
    parser.add_argument("pages", type=Path, nargs="+")
    args = parser.parse_args()
    if args.runs < 5:
        parser.error("Use at least five runs.")
    devices = ["cpu", args.device]
    samples = {key: [] for key in devices}
    for path in args.pages:
        print(path)
        page = path.read_bytes()
        with tempfile.TemporaryDirectory() as folder:
            expected, _ = read(args, page, "cpu", Path(folder))
        with tempfile.TemporaryDirectory() as folder:
            warm, _ = read(args, page, args.device, Path(folder))
        print(f"Maximum confidence difference {compare(expected, warm):.3f}")
        for run in range(args.runs):
            for device in devices if run % 2 == 0 else reversed(devices):
                actual, elapsed = read(args, page, device)
                compare(expected, actual)
                samples[device].append(elapsed)
                print(f"{device} {elapsed:.3f} ms", flush=True)
    for device, times in samples.items():
        print(f"{device} median {median(times):.3f} ms/page, range {min(times):.3f} to {max(times):.3f}")
    print(f"CPU median / {args.device} median = {median(samples['cpu']) / median(samples[args.device]):.3f}")


if __name__ == "__main__":
    main()
