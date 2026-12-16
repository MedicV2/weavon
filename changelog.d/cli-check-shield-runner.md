### Added

- `weavon check --checks injection` and its alias `weavon scan` read the document with the scan of `weavon::shield`. This release runs no scan stage. The command finds the format of the document and gives one `W_SHIELD_INCOMPLETE` error for each stage that the document needs, for example `unicode`, `markup-basic`, and `intent` for a Markdown file, or `pdf-structure` for a PDF file. Each error points at the part that the scan did not read. Binary data in an unknown format gives one `W_SHIELD_INCOMPLETE` error. With the default `--fail-on error`, the command exits with 1.
