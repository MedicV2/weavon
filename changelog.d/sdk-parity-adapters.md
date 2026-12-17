### Added

- The C ABI, the WebAssembly module, the Python package and the Node.js package add `inspect`, `extract` and `check`. They give the block addresses (`SOURCE#bN`), the outline, the revision and the findings of the MCP tools `inspect`, `read` and `check`, with the same JSON.
- The C ABI adds `weavon_inspect`, `weavon_extract`, `weavon_check`, `weavon_chunk_ex`, `weavon_diff_ex` and `WeavonDocumentOptions`. Chunk, diff and the document calls take a `WeavonCancelToken` and a time limit.
- The Python package gives `cancel_token` to `chunk`, `diff`, `inspect`, `extract` and `check`.
- The Node.js package adds `chunkAsync`, `diffAsync`, `inspectAsync`, `extractAsync` and `checkAsync`. With a `CancelToken` or an `AbortSignal`, each async call runs the WebAssembly module in a worker thread, and a cancel stops the worker.
- Python adds `weavon.adapters.langchain.WeavonLoader`, `weavon.adapters.llamaindex.WeavonReader` and `weavon.adapters.markitdown.WeavonMarkItDown`. They work with and without their frameworks.
- Node.js adds `weavon/langchain` (`WeavonLoader`), `weavon/llamaindex` (`WeavonReader`) and `weavon/vercel` (`weavonDocument` and `weavonTool`). The metadata of each adapter has the source, the block addresses, the revision, the heading path and the lines of the untrusted-content envelope.
- Parity tests give four files to the C ABI, the WebAssembly module, the Python package and the Node.js package, and compare the results with the results of the Rust program.

### Changed

- The module `weavon::document_tools` of the Rust library reads a document with its block addresses. The MCP server, the C ABI and the WebAssembly module use it, so the four give the same results.
