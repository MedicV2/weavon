"""Check benchmark machine records and parallel job counts."""

import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))

import corpus_throughput
import report
import run
import suite


class TopologyTests(unittest.TestCase):
    def mac(self, *levels):
        values = {"machdep.cpu.brand_string": "Apple CPU"}
        for index, (name, count) in enumerate(levels):
            values[f"hw.perflevel{index}.name"] = name
            values[f"hw.perflevel{index}.logicalcpu"] = str(count)
            values[f"hw.perflevel{index}.physicalcpu"] = str(count)
        with patch.object(sys, "platform", "darwin"), patch.object(
            run, "_command_output", side_effect=lambda argv: values.get(argv[-1])
        ):
            env = run.environment()
        with patch.object(suite.os, "name", "posix"), patch.object(run, "environment", return_value=env):
            return env, suite.collect_machine_info()

    def test_m5_max(self):
        env, machine = self.mac(("Super", 6), ("Performance", 12))
        self.assertNotIn("efficiency_cores", machine)
        self.assertEqual(machine["perf_cores"], 12)
        self.assertEqual(env["perflevel0_cores"], 6)
        self.assertEqual(env["perflevel1_cores"], 12)
        levels = [{"name": "Super", "cores": 6}, {"name": "Performance", "cores": 12}]
        self.assertEqual(env["perflevels"], levels)
        self.assertEqual(machine["perflevels"], levels)
        self.assertEqual(corpus_throughput.default_jobs(env), 18)

    def test_classic_mac(self):
        env, machine = self.mac(("Performance", 8), ("Efficiency", 4))
        self.assertEqual(machine["perf_cores"], 8)
        self.assertEqual(machine["efficiency_cores"], 4)
        self.assertEqual(corpus_throughput.default_jobs(env), 8)

    def test_three_levels(self):
        env, machine = self.mac(("Super", 2), ("Performance", 8), ("Efficiency", 4))
        self.assertEqual(machine["perf_cores"], 8)
        self.assertEqual(machine["efficiency_cores"], 4)
        self.assertEqual(machine["perflevels"][2], {"name": "Efficiency", "cores": 4})
        self.assertEqual(corpus_throughput.default_jobs(env), 10)

    def test_mac_without_levels(self):
        env, machine = self.mac()
        self.assertNotIn("perflevels", machine)
        self.assertNotIn("perflevels", env)

    def test_linux_affinity(self):
        with (
            patch.object(sys, "platform", "linux"),
            patch.object(os, "sched_getaffinity", return_value={1, 2}, create=True),
        ):
            env = run.environment()
            self.assertNotIn("perflevels", env)
            self.assertEqual(corpus_throughput.default_jobs(env), 2)

    def test_windows_cpu_count(self):
        with (
            patch.object(sys, "platform", "win32"),
            patch.object(run, "os", spec=["cpu_count", "environ"]) as windows,
            patch.object(corpus_throughput, "os", windows),
        ):
            windows.cpu_count.return_value = 7
            env = run.environment()
            self.assertEqual(env["load_average"], [])
            self.assertEqual(corpus_throughput.default_jobs(env), 7)
            self.assertEqual(corpus_throughput.default_jobs({"cpu_count": None}), 1)

    def test_report(self):
        env, _ = self.mac(("Super", 6), ("Performance", 12))
        data = {
            "kind": "corpus-throughput",
            "environment": env,
            "modes": {},
            "programs": {"program": {}},
            "started": "2026-12-18",
        }
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "result.json"
            path.write_text(json.dumps(data), encoding="utf-8")
            self.assertIn("Apple CPU (6 Super + 12 Performance)", report.report([path]))
            del env["perflevels"]
            path.write_text(json.dumps(data), encoding="utf-8")
            self.assertIn("Apple CPU, ", report.report([path]))
