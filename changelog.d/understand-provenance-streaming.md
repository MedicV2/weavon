### Added

- `weavon-understand` writes each analysed page as provenance records in NDJSON (newline-delimited JSON) with `NdjsonWriter`. Each record gives the position of the page in the stream, the original page number, the page label, the box of the block, the page size, a locator, the analysis identity and the analysis mode. The writer holds one record in memory at a time.
- A table block of `weavon-understand` comes with a `TableReport` that gives the box of each column, the row counts and whether the cells follow the columns of the page. A table that starts a page links to the table that ended the page before.
- `UnderstandOptions::check_table_sums` checks the totals of each table. `Amount` reads a printed number such as `(1,234.50)` or `1.234,5` as an exact decimal.
- `tools/bench/omnidoc/run.py` scores the NDJSON records of Weavon against an OmniDocBench ground-truth folder. It reports the edit distance of text, titles, tables and equations, the reading order, and the totals for English, Chinese, Japanese and Korean pages.

### Fixed

- `weavon-understand` keeps vertical text with slanted glyphs, keeps the numbers of list items past the nesting limit, removes a running title that touching runs show, and stops a page-number scan when the analysis is cancelled.
