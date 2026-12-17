### Added

- Use `weavon pdf info FILE` to show the PDF header version, page count, file size and SHA-256 digest.
- Build with `--features pdf-edit` to rotate, crop, extract, reorder, merge and repair PDF pages or set document information. Edits create a copy by default. Use `--in-place` with `--expect-sha256` to save an undo copy and replace the source. A second in-place edit of the same file stops while the first one runs.

### Fixed

- Keep the structure tree, the reading order and the language of each source when `weavon-cos` extracts, reorders or merges tagged PDF pages.
