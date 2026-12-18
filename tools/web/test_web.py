from html.parser import HTMLParser
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import queue
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import unittest

WEB = Path(__file__).resolve().parent
ROOT = WEB.parents[1]
sys.path.insert(0, str(WEB.parent))
from paths import cargo_binary, cargo_target_dir

NODE = shutil.which("node")
CSP = ("default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; "
       "img-src 'self' blob: data:; object-src 'none'; base-uri 'none'; frame-ancestors 'none'")
FILES = {
    "index.html": "text/html",
    "styles.css": "text/css",
    "bridge.js": "text/javascript",
    "app.js": "text/javascript",
    "motion.js": "text/javascript",
    "weavon-mark.svg": "image/svg+xml",
    "weave-field-light.svg": "image/svg+xml",
    "instrument-sans-latin.woff2": "font/woff2",
}


def artifact(variable, paths):
    if variable in os.environ:
        return Path(os.environ[variable]).resolve()
    return next((path for path in paths if path.is_file()), None)


BIN = artifact("WEAVON_BIN", [cargo_binary(profile=profile) for profile in ("debug", "dist", "release")])
WASM = artifact("WEAVON_WASM_PATH", [cargo_target_dir() / "wasm32-unknown-unknown/dist/weavon_wasm.wasm"])


class Page(HTMLParser):
    def __init__(self, case):
        super().__init__()
        self.case = case
        self.assets = set()
        self.ids = set()

    def handle_starttag(self, tag, attrs):
        attributes = dict(attrs)
        self.case.assertNotEqual(tag, "style")
        if tag == "script":
            self.case.assertIn("src", attributes)
            self.case.assertIn("defer", attributes)
        for key, value in attrs:
            self.case.assertFalse(key.startswith("on") or key == "style", key)
            if key in {"href", "src"}:
                self.assets.add(value)
            if key == "id":
                self.case.assertNotIn(value, self.ids)
                self.ids.add(value)


class Toolkit(unittest.TestCase):
    def test_local_assets_and_policy(self):
        page = Page(self)
        page.feed((WEB / "index.html").read_text(encoding="utf-8"))
        css = (WEB / "styles.css").read_text(encoding="utf-8")
        self.assertIn("prefers-reduced-motion: reduce", css)
        self.assertNotIn("@import", css)
        page.assets.update(re.findall(r'url\("([^"]+)"\)', css))
        self.assertEqual(page.assets, FILES.keys() - {"index.html"})
        for name in page.assets:
            self.assertTrue((WEB / name).is_file(), name)
        for name in ("app.js", "motion.js", "bridge.js", "styles.css", "index.html"):
            source = (WEB / name).read_text(encoding="utf-8")
            self.assertNotRegex(source, r"https?://|\.style\.|setAttribute\(.style")
            for key in re.findall(r'(?:byId|getElementById)\("([^"]+)"\)', source):
                self.assertIn(key, page.ids)
        self.assertIn("weavon serve --ui tools/web", (WEB / "README.md").read_text(encoding="utf-8"))

    def test_brand_assets(self):
        for name in ("weavon-mark.svg", "weave-field-light.svg", "instrument-sans-latin.woff2"):
            site = ROOT / "site/assets"
            if name.endswith(".woff2"):
                site /= "fonts"
            self.assertEqual((WEB / name).read_bytes(), (site / name).read_bytes())

    def test_offline_directory(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp) / "web"
            wasm = WASM or Path(tmp) / "sample.wasm"
            if not WASM:
                wasm.write_bytes(b"\0asm\1\0\0\0")
            subprocess.run([sys.executable, "-B", WEB / "stage.py", wasm, folder], check=True)
            page = Page(self)
            page.feed((folder / "index.html").read_text(encoding="utf-8"))
            self.assertIn("weavon.local.js", page.assets)
            self.assertEqual({p.name for p in folder.iterdir()}, set(FILES) | {"weavon.local.js", "instrument-sans-ofl.txt"})
            if NODE:
                subprocess.run([NODE, "--check", folder / "weavon.local.js"], check=True)
                if WASM:
                    subprocess.run([NODE, WEB / "test_bridge.cjs", "wasm", folder / "weavon.local.js"], check=True)

    if NODE:
        def test_javascript(self):
            for script in WEB.glob("*.js"):
                subprocess.run([NODE, "--check", script], check=True)
            subprocess.run([NODE, WEB / "test_bridge.cjs"], check=True)

    if BIN:
        def test_options(self):
            for args in (["serve", "--ui", WEB / "index.html"], ["serve", "--ui", WEB / "missing"],
                         ["--compat=pandoc", "server", "--ui", WEB]):
                proc = subprocess.run([BIN, *args], capture_output=True, timeout=15)
                self.assertEqual(proc.returncode, 6, proc.stderr)
                self.assertIn(b"--ui", proc.stderr)

        def test_live_server(self):
            with subprocess.Popen([BIN, "serve", "--port=0", "--ui", WEB],
                                  stderr=subprocess.PIPE, text=True) as process:
                try:
                    lines = queue.Queue()
                    threading.Thread(target=lambda: lines.put(process.stderr.readline()), daemon=True).start()
                    line = lines.get(timeout=30)
                    match = re.search(r"Starting server on 127\.0\.0\.1:(\d+)", line)
                    self.assertIsNotNone(match, line)
                    self.check_http(int(match[1]))
                finally:
                    process.terminate()

    def check_http(self, port):
        base = f"http://127.0.0.1:{port}"

        def send(path, body=None, origin=None):
            conn = HTTPConnection("127.0.0.1", port, timeout=15)
            try:
                headers = {"Origin": origin} if origin else {}
                conn.request("GET" if body is None else "POST", path, body, headers)
                reply = conn.getresponse()
                self.assertIsNone(reply.getheader("Access-Control-Allow-Origin"))
                return reply.status, reply.headers, reply.read()
            finally:
                conn.close()

        for path, name in [("/", "index.html"), *(("/ui/" + name, name) for name in FILES),
                           ("/bridge.js", "bridge.js"), ("/styles.css", "styles.css")]:
            status, headers, data = send(path)
            self.assertEqual(status, 200, path)
            self.assertEqual(data, (WEB / name).read_bytes())
            self.assertEqual(headers.get_content_type(), FILES[name])
            self.assertEqual(headers["X-Content-Type-Options"], "nosniff")
            self.assertEqual(headers["Referrer-Policy"], "no-referrer")
            self.assertEqual(headers["Content-Security-Policy"], CSP)
        for path in ("/ui/../styles.css", "/ui/%2e%2e%2fstyles.css", "/ui/..%5capp.js",
                     "/ui/..\\bridge.js", "/ui/%00app.js", "/ui/%2findex.html"):
            status, _, data = send(path)
            self.assertIn(status, (403, 404), path)
            self.assertEqual(data, b"")
        route = "/v1/convert?from=markdown&to=html"
        status, _, data = send(route, b"*blue*", base)
        self.assertEqual(status, 200, data)
        self.assertEqual(data.strip(), b"<p><em>blue</em></p>")
        self.assertEqual(send(route, b"hello", "https://other.invalid")[0], 403)
        self.assertEqual(json.loads(send("/healthz")[2])["mode"], "native")
        if NODE:
            subprocess.run([NODE, WEB / "test_bridge.cjs", "server", base], check=True, timeout=30)
