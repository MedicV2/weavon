# Weavon for Node.js

This package converts, compares, chunks and checks documents in the JavaScript process. It also runs Pandoc AST filters that you write in JavaScript.

The published npm package ships the Weavon WebAssembly module (`weavon_wasm.wasm`) compiled with Markdown, HTML, Pandoc JSON and PDF support. It starts no subprocess and has no npm dependency. It replaces `node-pandoc` and JSON filters that run as separate processes. It needs Node.js 22 or later. `createWeavon` also runs in browsers, Deno and Bun.

## Supported formats

The default npm WebAssembly bundle supports Markdown (and its dialects), HTML, Pandoc JSON and PDF (both reading and writing PDF 1.7 with the built-in engine, with no TeX install). Diff outputs in the default bundle include `criticmarkup`, `html`, `markdown`, `json` and `pdf`.

The full format matrix (DOCX, LaTeX, EPUB, PPTX, ODT, RST, Org, Typst, <!-- fact:native_inputs -->56<!-- /fact --> input formats, and <!-- fact:native_outputs -->83<!-- /fact --> output formats) is available through the native Node-API addon, a custom WebAssembly build compiled with extra Cargo features such as `--features all-formats`, or the `weavon` CLI.

## Install and load

Install the package from npm. The published package includes `weavon_wasm.wasm`.

```sh
npm install weavon
```

Load it in Node.js with no arguments. `loadWeavon()` loads the packaged `weavon_wasm.wasm` automatically, or uses the native Node-API addon when present. Pass a path or a `file` URL, or set `WEAVON_WASM_PATH`, if you want to load a custom WebAssembly build.

```js
import { loadWeavon } from "weavon";

const weavon = await loadWeavon();
```

In a browser, pass the `.wasm` bytes or a `Response` to `createWeavon`.

```js
import { createWeavon } from "weavon";

const weavon = await createWeavon(fetch("/weavon_wasm.wasm"));
```

## Convert

```js
const html = weavon.convert({ input: "# Hello\n\n$x^2$", from: "markdown", to: "html", math: "svg" });
const pdf = weavon.convertBytes({ input: "# Report", to: "pdf" });
weavon.sniffFormat(bytes); // "html", "pdf", or null for plain text and Markdown
```

`sniffFormat` returns `null` when no file signature matches, including plain text and Markdown, and `convert` defaults to `markdown` in that case. `compat: "pandoc-<!-- fact:pandoc_version_num -->3.14<!-- /fact -->"` gives output that is byte-identical to <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->. `"pandoc-3.13"` is an alias of `"pandoc-<!-- fact:pandoc_version_num -->3.14<!-- /fact -->"`, so older code keeps working.

## Limits

The WebAssembly module runs in a memory sandbox with no file or network access. `MAX_INPUT_BYTES` is 16 MiB for a single input document plus its `media` entries. `MAX_REQUEST_BYTES` is 32 MiB for the entire serialized JSON request buffer, including JSON framing, escaping, and base64 encoding, so a 16 MiB binary input fits cleanly while a diff call shares that 32 MiB serialized budget across both inputs and their JSON overhead. Output size is capped at 32 MiB and the nesting depth limit is 512.

## Compare, chunk and check

```js
weavon.diff({ old: "The old text.", new: "The new text." });     // CriticMarkup text
weavon.diff({ old, new: changed, to: "pdf" });                    // Uint8Array
weavon.chunk({ input: text, maxTokens: 512 });                    // chunks with heading_path
weavon.lint({ input: text, format: "sarif" });                    // a SARIF 2.1.0 log
```

## Block addresses

`inspect`, `extract` and `check` give each top-level block an address, `SOURCE#bN`. `N` counts the blocks from 1. The Rust library, the C ABI, the Python package and the WebAssembly module give the same addresses. `source` sets SOURCE, and its default is `-`.

```js
import { check, extract, inspect } from "weavon";

const outline = inspect(text, { from: "markdown", source: "notes.md" });
outline.parts[1];   // { kind: "Para", address: "notes.md#b2" }
const block = extract(text, { from: "markdown", source: "notes.md", address: "b2" });
block.text;         // the source text of block 2
const { findings } = check(text, { from: "markdown", source: "notes.md" });
```

Each result has `revision`, with the source, the SHA-256 of the input and the analysis id. `extract` gives at most `tokens` tokens of text, 4000 by default. With `envelope: true`, the text is in an untrusted-content envelope. A PDF document has no addresses. The `block_start` of a chunk counts from 0, so the address of its first block is `b${block_start + 1}`. A `WeavonClient` has the same three methods.

## AI framework adapters

The adapters give Weavon documents to LangChain, LlamaIndex and the Vercel AI SDK. They import no framework package.

```js
import { WeavonLoader } from "weavon/langchain";
import { WeavonReader } from "weavon/llamaindex";
import { weavonDocument, weavonTool } from "weavon/vercel";

const docs = await new WeavonLoader("notes.md").load();          // [{ pageContent, metadata }]
const documents = await new WeavonReader().loadData("notes.md"); // [{ text, metadata, id_ }]
const { text, chunks, metadata, addresses, untrustedEnvelope } = await weavonDocument(markdown, { source: "notes.md" });
```

The loader and the reader read a path, a `file` URL, a Blob or bytes. They give one document for each chunk. With `mode: "document"`, they give one document for the whole file. `maxTokens` and `overlapTokens` set the chunks, 512 and 64 by default. `cancelToken` or `signal` stops them. The metadata has the same members as in the Python package: `source`, `address`, `addresses`, `revision`, `heading_path`, `chunk_index`, `block_start`, `block_end`, `token_estimate`, `document_metadata` and `untrusted_envelope`, the `open` and `close` lines of the untrusted-content envelope. Weavon keeps no page numbers, so the metadata has none.

`weavonDocument` reads text or bytes. `untrustedEnvelope` is the whole document in the envelope. `weavonTool` gives a tool that reads a document, or one block of it, in the envelope. Its description lists the block addresses and the addresses of the headings. It has no text of the documents, because that text is untrusted.

```js
import { generateText, jsonSchema, tool } from "ai";

const read = tool(weavonTool({ documents: { "notes.md": markdown }, schema: jsonSchema }));
await generateText({ model, tools: { read }, prompt: "Summarize the Method section of notes.md." });
```

## In-process filters

`parse` reads a document into the Pandoc JSON AST. `walk` applies your visitors to the nodes. `render` writes the result. All three steps run in process.

```js
import { loadWeavon, walk, header, strong, stringify } from "weavon";

const weavon = await loadWeavon();
const doc = weavon.parse("# Hello\n\nVisit *world*.", { from: "markdown" });

const filtered = walk(doc, {
  block(node) {
    if (node.t === "Header") return header(node.c[0] + 1, node.c[2], node.c[1]);
  },
  inline(node) {
    if (node.t === "Emph") return strong(node.c);
  },
});

weavon.render(filtered, { to: "html" });
weavon.render(filtered, { to: "markdown" });
stringify(filtered); // "Hello\nVisit world."
```

`transform` does the three steps in one call. `filter` is one visitors object or an array of visitors objects that run in order.

```js
const shiftHeaders = { block: (node) => (node.t === "Header" ? header(node.c[0] + 1, node.c[2], node.c[1]) : undefined) };
const removeNotes = { inline: (node) => (node.t === "Note" ? [] : undefined) };

weavon.transform("# Hello", { from: "markdown", to: "html", filter: [shiftHeaders, removeNotes] });
```

A visitor returns one of these values.

- `undefined` keeps the node.
- A node replaces the node.
- An array of nodes puts the nodes in the place of the node. An empty array deletes the node.

The walk is bottom-up. A visitor gets a node with filtered children. The walk reaches nodes in metadata, notes, citations, table cells, captions, figures, lists and quotes. The `meta` visitor gets the metadata object and can return a new object. The walk works on a copy, so it does not change the input document.

The package has a builder for each common node, for example `str`, `emph`, `link`, `para`, `header`, `codeBlock`, `div`, `bulletList` and `table`. `index.d.ts` gives the TypeScript types of the full AST.

The `weavon/ast` export gives the AST types, the builders, `walk`, and `stringify` without the conversion API. Use it in code that only builds or changes documents.

```js
import { walk, para, str } from "weavon/ast";
```

## Cancellation

Pass a `CancelToken` as `cancelToken` to `convert`, `convertAsync`, `WeavonClient.convert`, or the other conversion methods. When a token is already cancelled, both backends throw a `WeavonError` with `ResultCode.CANCELLED`.

```js
import { CancelToken, ResultCode, WeavonError, loadWeavon } from "weavon";

const weavon = await loadWeavon();
const token = new CancelToken();
token.cancel();

try {
  weavon.convert({ input: "# Draft", from: "markdown", to: "html", cancelToken: token });
} catch (error) {
  if (error instanceof WeavonError && error.code === ResultCode.CANCELLED) {
    // handle cancellation
  }
}
```

`convertAsync`, `chunkAsync`, `diffAsync`, `inspectAsync`, `extractAsync` and `checkAsync` also stop while they run. Give a `CancelToken` as `cancelToken` or an `AbortSignal` as `signal`. In Node.js, these functions run the WebAssembly module in a `worker_threads` worker. A cancel stops the worker, and the promise rejects with `ResultCode.CANCELLED` after the worker stops. With the native Node-API addon, `convertAsync` runs on the libuv thread pool and checks the token while it converts.

```js
import { chunkAsync } from "weavon";

const controller = new AbortController();
const pending = chunkAsync(text, { from: "markdown", signal: controller.signal });
controller.abort(); // pending rejects with ResultCode.CANCELLED
```

The methods of a `WeavonClient` run on the calling thread, so a timer on that thread cannot run until the call returns. In a browser, run the client in a Web Worker and call `worker.terminate()` to stop it.

## Vite and Rollup

The `weavon/vite` plugin turns each imported Markdown or HTML file into an ES module. The module exports `html`, `meta` with the front matter as plain JSON, and `source` with the text of the file.

```js
// vite.config.js
import { weavonPlugin } from "weavon/vite";

export default { plugins: [weavonPlugin()] };
```

```js
import { html, meta } from "./posts/first.md";
```

The plugin loads the packaged `weavon_wasm.wasm` automatically, or uses `WEAVON_WASM_PATH` or the `wasm` option when set. The `formats` option maps other extensions to input formats, for example `{ ".txt": "markdown" }`. The `render` option holds writer options for the HTML, for example `{ math: "svg" }`. An HTML page that is an entry point of the build stays a page, and an import with a Vite query such as `?raw` stays as Vite makes it. The same plugin object works in Rollup.

## Errors

Each method throws a `WeavonError` on failure. The `code` property holds one of the `ResultCode` values.

| Code | Value | Cause |
|---|---|---|
| `INVALID_ARG` | 1 | An argument is not valid. |
| `CONVERT` | 2 | The conversion failed. An unknown format is an example. |
| `PANIC` | 3 | Weavon stopped on an internal error. |
| `UTF8` | 4 | A text input is not valid UTF-8. |
| `CANCELLED` | 5 | The call was cancelled through its `CancelToken` or `AbortSignal`. |
| `TIMEOUT` | 6 | The conversion passed its time limit. |

After an internal error, the instance refuses later calls. Load a new instance.

## Run the tests

From a source checkout, build the WebAssembly module and run the test suite.

```sh
cargo build -p weavon-wasm --target wasm32-unknown-unknown --profile dist --features pdf
npm test
```

## License

MIT OR Apache-2.0
