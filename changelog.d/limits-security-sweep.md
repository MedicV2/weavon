### Fixed

- On Windows, the regular-file open of `weavon-core` opens a final reparse point itself and refuses it, so it never follows a link that replaces the file after a check.
- Each `W_CHART_UNSUPPORTED` warning points at its own chart block, also when an earlier chart block starts with the same line.
- In compat mode, the AsciiDoc reader reads a `[[id]]` line that ends in a space as text, and continues a paragraph or a list item over heading, `[[id]]`, block title, and block macro lines, as Pandoc does.
- In native mode, a POD link to a section of the document points at the heading with the same text, also when that heading identifier has a suffix such as `setup-1`.
- In native mode, the JATS reader shows the image of an `inline-formula` that has a `graphic` in `alternatives`, and an image with no alt text takes the `alt-text` of its `inline-formula`.
