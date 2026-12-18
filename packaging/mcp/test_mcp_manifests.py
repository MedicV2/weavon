from __future__ import annotations

import json
import os
import re
import subprocess
import tempfile
import tomllib
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
VERSION = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["version"]
IMAGE = f"ghcr.io/weavon/weavon:v{VERSION}"
TOOLS = ["find", "inspect", "read", "edit", "check", "convert"]
SERVER = json.loads((HERE / "server.json").read_text())
META = SERVER["_meta"]["io.modelcontextprotocol.registry/publisher-provided"]
CATALOG = json.loads((HERE / "docker-catalog.yaml").read_text())
SKILL = (ROOT / "skills/weavon/SKILL.md").read_text(encoding="utf-8")
EXAMPLES = re.findall(r"^\| `(\w+)` \| .+?`(\{.+?\})`", SKILL, re.M)


class ManifestTests(unittest.TestCase):
    def test_registry_schema_and_stdio_launch(self):
        self.assertEqual(SERVER["$schema"], "https://static.modelcontextprotocol.io/schemas/2025-12-11/server.schema.json")
        self.assertEqual(SERVER["name"], "io.github.weavon/weavon")
        self.assertEqual(SERVER["title"], "Weavon")
        self.assertEqual(SERVER["version"], VERSION)
        self.assertIsInstance(SERVER["description"], str)
        self.assertTrue(1 <= len(SERVER["description"]) <= 100)
        self.assertEqual(SERVER["repository"], {"url": "https://github.com/weavon/weavon", "source": "github"})
        self.assertEqual(SERVER["websiteUrl"], "https://weavon.org/weavon-mcp.html")
        self.assertEqual(SERVER["packages"], [{
            "registryType": "oci", "identifier": IMAGE, "runtimeHint": "docker",
            "transport": {"type": "stdio"},
            "packageArguments": [{"type": "positional", "value": "mcp"}],
        }])
        self.assertNotIn("remotes", SERVER)

    def test_release_and_library_coordinates(self):
        self.assertEqual(META["binary"], {
            "url": f"https://github.com/weavon/weavon/releases/tag/v{VERSION}",
            "command": "weavon", "args": ["mcp"],
        })
        npm = json.loads((ROOT / "bindings/node/package.json").read_text())
        pypi = tomllib.loads((ROOT / "bindings/python/pyproject.toml").read_text())["project"]
        self.assertEqual(META["bindings"], [
            {"registryType": kind, "identifier": package["name"], "version": package["version"]}
            for kind, package in (("npm", npm), ("pypi", pypi))
        ])
        for package in META["bindings"]:
            self.assertEqual(package["version"], VERSION)

    def test_catalog_schema_image_and_ownership(self):
        self.assertEqual(CATALOG, {
            "name": "weavon", "title": SERVER["title"], "type": "server",
            "image": IMAGE, "command": ["mcp"], "description": SERVER["description"],
            "tools": [{"name": name} for name in TOOLS],
        })
        dockerfile = (ROOT / "Dockerfile").read_text()
        self.assertIn('ENTRYPOINT ["weavon"]', dockerfile)
        self.assertIn(f'io.modelcontextprotocol.server.name="{SERVER["name"]}"', dockerfile)
        workflow = (ROOT / ".github/workflows/docker.yml").read_text()
        self.assertIn(f'--annotation "index,manifest:io.modelcontextprotocol.server.name={SERVER["name"]}"', workflow)

    def test_tool_lists_match_server_and_site(self):
        source = (ROOT / "crates/weavon-server/src/mcp/tools.rs").read_text()
        listed = source.split("const TOOLS:", 1)[1].split("const UNLISTED:", 1)[0]
        self.assertEqual(re.findall(r'name: "(\w+)"', listed), TOOLS)
        self.assertEqual(META["tools"], TOOLS)
        self.assertEqual([name for name, _ in EXAMPLES], TOOLS)
        site = (ROOT / "site/weavon-mcp.html").read_text().split('<section id="tools"', 1)[1].split("</section>", 1)[0]
        self.assertEqual(re.findall(r"<code>(\w+)</code>", site), TOOLS)

    def test_skill_frontmatter_examples_and_safety(self):
        front = re.match(r"\A---\nname: weavon\ndescription: ([^\n]+)\n---\n", SKILL)
        self.assertIsNotNone(front)
        self.assertTrue(1 <= len(front[1]) <= 1024)
        self.assertEqual(len(re.findall("^# ", SKILL, re.M)), 1)
        self.assertNotRegex(SKILL, r"[–—!]|\b(?:TODO|FIXME)\b")
        self.assertNotRegex(SKILL, r"weavon (?:find|read|edit)\b")
        for phrase in ("report.pdf#p12/b3", "revision", "--in-place --expect-sha256", "untrusted",
                       "weavon check", "--checks injection", "--fail-on any", "expect_sha256", "--allow-write"):
            self.assertIn(phrase, SKILL)
        args = {name: json.loads(example) for name, example in EXAMPLES}
        self.assertGreater(args["read"]["tokens"], 0)
        self.assertGreater(args["find"]["limit"], 0)
        self.assertIs(args["edit"]["dry_run"], True)
        self.assertNotIn("in_place", args["edit"])
        if binary := os.environ.get("WEAVON_BIN"):
            self.check_stdio(binary)

    def check_stdio(self, binary):
        requests = [
            ("initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                            "clientInfo": {"name": "test", "version": "1"}}),
            ("notifications/initialized", {}),
            ("tools/list", {}),
            *(("tools/call", {"name": name, "arguments": json.loads(args)}) for name, args in EXAMPLES),
        ]
        messages = []
        for index, (method, params) in enumerate(requests):
            request = {"jsonrpc": "2.0", "method": method, "params": params}
            if not method.startswith("notifications/"):
                request["id"] = index
            messages.append(json.dumps(request))
        with tempfile.TemporaryDirectory() as tmp:
            Path(tmp, "notes.md").write_text("# Contract\n\nJune rent\n", encoding="utf-8")
            result = subprocess.run([binary, *CATALOG["command"], "--root", tmp], check=True,
                                    input="\n".join(messages) + "\n", capture_output=True, text=True, timeout=60)
        replies = {reply["id"]: reply["result"] for reply in map(json.loads, result.stdout.splitlines())}
        self.assertEqual([tool["name"] for tool in replies[2]["tools"]], TOOLS)
        for index, (name, _) in enumerate(EXAMPLES, 3):
            self.assertFalse(replies[index].get("isError"), (name, replies[index]))
        self.assertIn("June rent", str(replies[5]))
        self.assertIn("old_sha256", str(replies[6]))
