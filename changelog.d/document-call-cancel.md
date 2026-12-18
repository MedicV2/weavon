### Fixed

- Stop `inspect`, `extract`, and `check` soon after a cancel or a `timeout_ms` deadline in the C ABI, Python, and Node.js. The match of source spans after a read, the lint rules, and the token estimate of `extract` now check the cancel token and the deadline. A Markdown read without `x_crossref` or `clean` no longer copies the document tree and matches its spans again. Before, a cancel during the read of a large Markdown file could take several hundred milliseconds to stop the call.
- Add `weavon::lint::try_lint_document`, which returns the cancel or timeout error when the lint stops. `lint_document` keeps its signature.
