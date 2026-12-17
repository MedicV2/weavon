# Weavon for Python

This package converts, compares, chunks and checks documents in the Python process. It also gives a typed Pandoc AST for filters that you write in Python.

The package uses the Weavon C library (`libweavon_c`) through `ctypes`. It starts no subprocess and needs no Python package outside the standard library. It replaces `pypandoc` and JSON filters that run as separate processes.

## Install

Install the prebuilt wheel from PyPI. Wheels bundle `libweavon_c` for macOS, Linux, and Windows, so no Rust toolchain or `WEAVON_LIB_PATH` is needed.

```sh
pip install weavon
```

The Linux wheels are `manylinux_2_28` wheels. They work on glibc 2.28 or newer, including Debian 10+, Ubuntu 20.04+, and RHEL 8+ / AlmaLinux 8+. On other Linux systems (such as Alpine/musl) or unsupported platforms, PyPI also provides a source distribution (`sdist`) that pairs with a locally built `libweavon_c` library as the next section shows.

### Build from source

1. Build the C library with the `dist-lib` profile (which keeps `panic = "unwind"` for safe C ABI error boundaries).

   ```sh
   cargo build -p weavon-c --profile dist-lib
   ```

2. Install the local package.

   ```sh
   pip install ./bindings/python
   ```

3. Tell the package where the library is. Set `WEAVON_LIB_PATH` to the library file or to its directory.

   ```sh
   export WEAVON_LIB_PATH="$PWD/target/dist-lib/libweavon_c.dylib"
   ```

The package looks for the library in this order.

1. The `lib_path` argument of `WeavonClient`.
2. The `WEAVON_LIB_PATH` environment variable.
3. The `weavon` package directory.
4. The search path of the system linker.

The library file is `libweavon_c.dylib` on macOS, `libweavon_c.so` on Linux and `weavon_c.dll` on Windows. If the package cannot find the library, it raises `WeavonLibraryNotFoundError`.

## Convert

```python
import weavon

html = weavon.convert("# Hello\n\nSome *text*.", "html", "markdown")

# Binary formats give bytes. The built-in engine makes PDF 1.7.
pdf = weavon.convert_bytes("# Report", "pdf", "markdown")

# Keep only the main article of a web page, and make the links absolute.
text = weavon.convert(page, "markdown", "html",
                      main_content=True, clean=True, base_url="https://example.com/")
```

With no input format, Weavon finds the format from the input. `CompatMode.PANDOC_3_14` gives output that is byte-identical to <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->. `CompatMode.PANDOC_3_13` is an alias of `CompatMode.PANDOC_3_14`, so older code keeps working.

```python
from weavon import CompatMode

weavon.convert("*x*", "html", "markdown", mode=CompatMode.PANDOC_3_14)
```

### Time limits and cancellation

Give `timeout_ms` to stop a long conversion. A conversion that passes the time limit raises `WeavonTimeoutError`. The value 0, which is the default, means no time limit. The maximum supported value is `3_153_600_000_000` (100 years); larger values raise `WeavonInvalidArgError`.

```python
from weavon import WeavonTimeoutError

try:
    html = weavon.convert(big_text, "html", "markdown", timeout_ms=2000)
except WeavonTimeoutError:
    html = None
```

To cancel a conversion from another thread, pass a `weavon.CancelToken` as `cancel_token` and call its `cancel()` method. A cancelled conversion raises `WeavonCancelledError`. Both the PyO3 backend and the `ctypes` backend release the GIL during conversion and check the token mid-flight.

`chunk`, `diff`, `inspect`, `extract` and `check` also take `cancel_token`. `inspect`, `extract` and `check` also take `timeout_ms`.

The time limit and the cancellation are cooperative. Weavon checks them between the steps of a conversion and at checkpoints inside the readers and writers, so a conversion can run a short time after the limit before it stops. `inspect`, `extract` and `check` see a cancel while they read the document. Their source span pass and the checks of `check` run to their end before the call stops.

## Compare

```python
weavon.diff("The old text.", "The new text.")              # CriticMarkup text
weavon.diff(old, new, "html", author="Ann")                 # HTML text
docx = weavon.diff(old, new, "docx", author="Ann")          # bytes with tracked changes
pdf = weavon.diff(old, new, "pdf")                          # bytes, changes in color
```

## Chunk for retrieval

```python
for chunk in weavon.chunk(text, "markdown", max_tokens=512, overlap_tokens=64):
    print(chunk["heading_path"], chunk["markdown"])
```

## Check

```python
findings = weavon.lint(text, "markdown")                    # a list of findings
sarif = weavon.lint(text, "markdown", format="sarif")       # a SARIF 2.1.0 log
report = weavon.lint(text, "markdown", format="human")      # text
```

## Block addresses

`inspect`, `extract` and `check` give each top-level block an address, `SOURCE#bN`. `N` counts the blocks from 1. The Rust library, the C ABI, the Node.js package and the WebAssembly module give the same addresses. `source_name` sets SOURCE, and its default is `-`.

```python
outline = weavon.inspect(text, "markdown", source_name="notes.md")
outline["parts"][1]       # {"kind": "Para", "address": "notes.md#b2"}
block = weavon.extract(text, "markdown", address="b2", source_name="notes.md")
block["text"]             # the source text of block 2
findings = weavon.check(text, "markdown", source_name="notes.md")["findings"]
```

Each result has `revision`, with the source, the SHA-256 of the input and the analysis id. `extract` gives at most `tokens` tokens of text, 4000 by default. With `envelope=True`, the text is in an untrusted-content envelope. PDF, PPTX and XLSX documents have no addresses. The `block_start` of a chunk counts from 0, so the address of its first block is `b{block_start + 1}`.

## AI framework adapters

The adapters give Weavon documents to LangChain, LlamaIndex and code that uses MarkItDown. Each adapter works without its framework. When the framework is installed, the adapters give its `Document` class.

```python
from weavon.adapters.langchain import WeavonLoader
from weavon.adapters.llamaindex import WeavonReader
from weavon.adapters.markitdown import WeavonMarkItDown

docs = WeavonLoader("notes.md").load()                 # Document(page_content, metadata)
documents = WeavonReader().load_data("notes.md")       # Document(text, metadata, doc_id)
result = WeavonMarkItDown().convert("report.docx")     # text_content, title, diagnostics
```

The loader and the reader give one document for each chunk. With `mode="document"`, they give one document for the whole file. `max_tokens` and `overlap_tokens` set the chunks, 512 and 64 by default. `WeavonReader` also works as a `file_extractor` of `SimpleDirectoryReader`.

The metadata of a chunk has these members.

| Member | Value |
|---|---|
| `source` | The path, or `-` for bytes. `source_name` changes it. |
| `address`, `addresses` | The address of the first block, and of each block of the chunk |
| `revision` | The source, the SHA-256 of the input and the analysis id |
| `heading_path` | The headings above the chunk |
| `chunk_index`, `block_start`, `block_end`, `token_estimate` | The position and the size of the chunk |
| `document_metadata` | The metadata of the document, for example `title` |
| `untrusted_envelope` | The `open` and `close` lines of the untrusted-content envelope of the document |

To give a chunk to a language model as untrusted data, put it between the two envelope lines. A document of the whole file has `outline` in place of `heading_path`. Weavon keeps no page numbers, so the metadata has none.

`WeavonMarkItDown` converts a path, bytes or a binary stream to GitHub Markdown. `convert_stream` takes the format from `stream_info` or `file_extension`. `diagnostics` holds the findings of `check`. The adapter reads local data only and does not fetch URLs.

## In-process filters

`parse` reads a document into a typed `Document`. `walk` applies your callbacks to the nodes. `render` writes the result. All three steps run in process.

```python
import weavon
from weavon import ast as A

doc = weavon.parse("# Hello\n\nVisit *world*.", "markdown")

def shift_headers(node):
    if node.t == "Header":
        node.level += 1
        return node
    return None

def strong_emphasis(node):
    if node.t == "Emph":
        return A.Strong(node.content)
    return None

doc = weavon.walk(doc, block=shift_headers, inline=strong_emphasis)
print(weavon.render(doc, "html"))
```

A callback returns one of these values.

- `None` keeps the node.
- A node replaces the node.
- A list of nodes puts the nodes in the place of the node. An empty list deletes the node.

The walk is bottom-up. A callback gets a node with filtered children. The walk reaches nodes in metadata, notes, table cells, captions, lists and quotes. The `meta` callback gets the metadata dict and can return a new dict. The walk does not change the input document.

Each node keeps the exact Pandoc JSON structure in `node.t` and `node.c`. A node type that the package does not know keeps its content, so `Document.from_json(raw).to_json()` gives the same JSON. Typed accessors give access to common fields, for example `node.text`, `node.content`, `node.attr`, `node.level` and `node.target`. The `weavon.ast` module has a constructor for each common node, for example `Str`, `Para`, `Header`, `Link`, `Div` and `Table`.

## Move from pypandoc

Change one import line, and your pypandoc calls run in process with no `pandoc` program.

```python
from weavon import compat as pypandoc

html = pypandoc.convert_text("# Hello", "html", format="md")
pypandoc.convert_file("report.md", "pdf", outputfile="report.pdf")
```

`convert_text`, `convert_file`, `get_pandoc_formats`, `get_pandoc_path`, and `get_pandoc_version` take the same arguments as in pypandoc, and the output matches <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->. A PDF comes from the built-in engine, so it needs no TeX. `extra_args` accepts `-s`, `--standalone`, `--toc`, `--table-of-contents`, `--mathml`, `--mathjax`, `--katex`, `--math-svg`, `--reference-doc=FILE` for DOCX, ODT, or PPTX, and `--pdf-engine=embedded`. Any other CLI-only option raises `weavon.compat.CompatError`, which is a `RuntimeError` like the errors of pypandoc. When `convert_file` writes DOCX, PDF, or other packaged outputs, local images referenced from the input file are embedded from the input directory automatically.

## Errors

Each error is a `WeavonError` with a `status` attribute.

| Class | Status | Cause |
|---|---|---|
| `WeavonInvalidArgError` | 1 | An argument is not valid. A string argument with a NUL character is an example. |
| `WeavonConvertError` | 2 | The conversion failed. An unknown format is an example. |
| `WeavonPanicError` | 3 | Weavon stopped on an internal error. |
| `WeavonUtf8Error` | 4 | A text input or a string argument is not valid UTF-8. |
| `WeavonCancelledError` | 5 | The `cancel_token` was cancelled. |
| `WeavonTimeoutError` | 6 | The conversion passed its `timeout_ms` limit. |

`WeavonCancelledError` and `WeavonTimeoutError` are subclasses of `WeavonConvertError`, so code that catches `WeavonConvertError` also catches them. Both backends, `ctypes` and PyO3, raise the same classes.

## Run the tests

```sh
WEAVON_LIB_PATH=/path/to/libweavon_c.dylib python3 -m unittest discover -s bindings/python/tests -v
```

## License

MIT OR Apache-2.0
