"""Prepare a directory for offline use with a local Weavon WebAssembly build."""

import argparse
import base64
import shutil
from pathlib import Path

WEB = Path(__file__).resolve().parent
MODULE = WEB.parents[1] / "crates/weavon-wasm/js/weavon.mjs"


def stage(wasm: Path, dest: Path) -> None:
    payload = base64.b64encode(wasm.read_bytes()).decode("ascii")
    wrapper = MODULE.read_text(encoding="utf-8").replace("\nexport ", "\n")
    dest.mkdir(parents=True, exist_ok=True)
    for name in ("app.js", "motion.js", "bridge.js", "styles.css", "weavon-mark.svg", "weave-field-light.svg",
                 "instrument-sans-latin.woff2"):
        shutil.copyfile(WEB / name, dest / name)
    shutil.copyfile(WEB.parents[1] / "third_party/licences/instrument-sans-ofl.txt", dest / "instrument-sans-ofl.txt")
    (dest / "weavon.local.js").write_text(
        '"use strict";\nglobalThis.loadWeavon = async () => {\n'
        + wrapper
        + f'\nreturn createWeavon(Uint8Array.from(atob("{payload}"), c => c.charCodeAt(0)));\n}};\n',
        encoding="utf-8",
    )
    html = (WEB / "index.html").read_text(encoding="utf-8")
    (dest / "index.html").write_text(
        html.replace('<script defer src="app.js">', '<script defer src="weavon.local.js"></script>\n  <script defer src="app.js">'),
        encoding="utf-8",
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("wasm", type=Path)
    parser.add_argument("dest", type=Path)
    args = parser.parse_args()
    stage(args.wasm, args.dest)
