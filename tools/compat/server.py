#!/usr/bin/env python3
"""Run the Weavon compatibility shims, or their contract suites.

Usage:
  server.py --mode gotenberg|tika|docling|unstructured|all --weavon PATH [--host HOST] [--port PORT]
  server.py --selftest [--mode NAME|all] [--weavon PATH] [--report FILE]
  server.py --selftest --mode NAME --url URL

Without --port, each shim listens on the default port of the service that it
replaces. With --port P and --mode all, the shims listen on P, P+1, P+2 and P+3.
Port 0 gives each shim a free port. --selftest starts each shim on 127.0.0.1
with a free port and runs its contract suite over HTTP. Without --weavon the
suites use the offline mock backend. With --url the suite runs against a shim
that already runs. Exit code: 0 when each check passes, else 1.
"""

from __future__ import annotations

import argparse
import datetime
import json
import shlex
import subprocess
import sys
import threading
from contextlib import ExitStack
from pathlib import Path

import docling_serve
import gotenberg
import tika
import unstructured
from backend import Backend, CliBackend, MockBackend
from core import MAX_BODY, Running, SuiteResult, run_suite, running

ROOT = Path(__file__).resolve().parents[2]
SERVICES = {service.name: service for service in
            (gotenberg.SERVICE, tika.SERVICE, docling_serve.SERVICE, unstructured.SERVICE)}


def start(names: list[str], backend: Backend, host: str, port: int | None, limit: int, stack: ExitStack) -> list[Running]:
    servers = []
    for index, name in enumerate(names):
        service = SERVICES[name]
        chosen = service.default_port if port is None else (port + index if port else 0)
        servers.append(stack.enter_context(running(service, backend, host, chosen, limit)))
    return servers


def _commit() -> str | None:
    done = subprocess.run(["git", "-C", str(ROOT), "rev-parse", "HEAD"], capture_output=True, text=True, check=False)
    return done.stdout.strip() if done.returncode == 0 else None


def selftest(names: list[str], backend: Backend, url: str | None, report: Path | None, argv: list[str]) -> int:
    if url:
        results = [run_suite(SERVICES[names[0]], url)]
    else:
        results = []
        for name in names:
            with running(SERVICES[name], backend) as server:
                results.append(run_suite(SERVICES[name], server.url))
    for result in results:
        print(f"{result.service}: {len(result.passed)}/{result.total} checks passed")
        for check, reason in result.failed:
            print(f"  FAIL {check}: {reason}")
    passed = sum(len(result.passed) for result in results)
    total = sum(result.total for result in results)
    label = url or f"the {backend.version()} backend"
    print(f"selftest: {passed}/{total} checks passed against {label}")
    if report:
        report.write_text(json.dumps(_report(results, backend, url, argv), indent=2) + "\n", encoding="utf-8")
    return 0 if passed == total else 1


def _report(results: list[SuiteResult], backend: Backend, url: str | None, argv: list[str]) -> dict[str, object]:
    return {
        "schema": 1,
        "command": shlex.join(["python3", "-B", "tools/compat/server.py", *argv]),
        "commit": _commit(),
        "measured_utc": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "backend": url or backend.version(),
        "suites": {result.service: result.as_json() for result in results},
    }


def main(argv: list[str] | None = None) -> int:
    argv = sys.argv[1:] if argv is None else argv
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--mode", choices=[*SERVICES, "all"], default="all")
    parser.add_argument("--weavon", help="the weavon program that converts the documents")
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--port", type=int)
    parser.add_argument("--max-body-bytes", type=int, default=MAX_BODY)
    parser.add_argument("--timeout", type=float, default=120.0, help="seconds for one weavon run")
    parser.add_argument("--selftest", action="store_true")
    parser.add_argument("--url", help="with --selftest, the base URL of a shim that already runs")
    parser.add_argument("--report", type=Path, help="with --selftest, write the results as JSON to this file")
    args = parser.parse_args(argv)
    names = list(SERVICES) if args.mode == "all" else [args.mode]
    if args.url and len(names) != 1:
        parser.error("--url needs one --mode")
    backend: Backend = CliBackend(args.weavon, args.timeout) if args.weavon else MockBackend()
    if args.selftest:
        return selftest(names, backend, args.url, args.report, argv)
    if not args.weavon:
        parser.error("--weavon is required to serve")
    with ExitStack() as stack:
        for server in start(names, backend, args.host, args.port, args.max_body_bytes, stack):
            print(f"{server.service.name} {server.url}", flush=True)
        try:
            threading.Event().wait()
        except KeyboardInterrupt:
            return 0
    return 0


if __name__ == "__main__":
    sys.exit(main())
