### Added

- `weavon-index` adds `Schema`, which finds the fields of a JSON Schema in the text of a document. Each value has its block locator and byte range. A required field without a value goes to `missing_required`, two different values for one field give a conflict and no value, and the `x-sum`, `x-product`, and `x-not-before` keywords check totals, line amounts, and dates.
- `weavon-index` adds `CitationGraph`, which links the documents of an index that cite each other by DOI, arXiv identifier, or title, with the `[N]` and author and year citations of each edge. It links each cross-reference such as `Section 4.2` to its heading, lists the references that it cannot follow, and writes JSON and Graphviz DOT.
- `weavon-index` adds `Vault`, which gives the files of an offline search page of a corpus. The page loads only the index shards of the query terms, has a page for each document, and loads nothing from a network.
- `weavon-index` adds `read_within`, which gives the text of a document inside a token budget. It keeps headings, first sentences, and the header and the first and last rows of tables, and names the block to read for each part that it leaves out.

### Fixed

- `weavon-index` stops the Windows retries of an index open or rename when the interrupt is set.
