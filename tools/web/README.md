# Weavon document toolkit

## Run the local server

From the repository root, run `weavon serve --ui tools/web`.
Open [the toolkit](http://127.0.0.1:3030/). The **Server** engine sends
documents to the native API at the same address. No CDN or package install is necessary.
Serve only a directory of trusted public files. See the [server routes](../../docs/SERVER.md).

## Work offline

Build the WebAssembly module and prepare a directory. The following commands use
the default Cargo target directory. Set `CARGO_TARGET_DIR` if you use a different one.

```sh
rustup target add wasm32-unknown-unknown
cargo build --locked --profile dist -p weavon-wasm --target wasm32-unknown-unknown
python3 tools/web/stage.py "${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/dist/weavon_wasm.wasm" "${CARGO_TARGET_DIR:-target}/web"
```

Open `index.html` in the new directory. You can copy that directory to another
computer. The **WebAssembly** engine runs in your browser. The generated
`weavon.local.js` contains the Weavon JavaScript wrapper and the module bytes.
Add `--features pdf,all-formats` to the build for PDF and office documents.

To use a separate module over HTTP, put `crates/weavon-wasm/js/weavon.mjs`
and the built `weavon_wasm.wasm` beside `bridge.js`. Select **WebAssembly**
or open `/?offline`. If the bundle is missing, the toolkit shows a message.
It does not send the document to a different engine.

## Edit a document

- **Convert** uses the input and output formats you select. Open or drop a file,
  or type text. Use **Source** to see the full HTML. The preview shows text
  and basic formatting. It excludes scripts, active links, and remote resources.
  Download the result to keep the original output bytes.
- **Compare** uses the text of the original and the revision. The redline
  underlines additions and strikes out deletions.
- **Check** runs the lint rules. Select a source location to highlight the text.
- **Format** converts the input to Markdown.
- **Inspect** divides the document into chunks. Select a heading to read a chunk.
  Select **Tree** to view each block as Pandoc JSON.

Use the arrow keys to switch tools. Clear **Live** to pause automatic updates.
Press **Ctrl+Enter** or **Command+Enter** to run the selected tool.
Run binary conversions with **Convert**.

## Test the toolkit

Run `python3 -m unittest discover -s tools/web`. The tests use Node.js when
available. They also use the local Cargo builds if present.
Set `WEAVON_BIN` or `WEAVON_WASM_PATH` to test a specific build.

The local copy of Instrument Sans uses the [SIL Open Font License](../../third_party/licences/instrument-sans-ofl.txt).
