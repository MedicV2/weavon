### Fixed

- The Typst writer puts blank lines between list items only when an item starts with a block that is not text and not a list without blank lines, as Pandoc does.
- The Typst writer keeps the blank line of an empty last paragraph in a table cell or a figure, and it ends a cell after a section div as its last block ends.
- The Typst writer escapes a list marker such as `3.` or `-` only at the start of a line or at the start of the text of a mark such as `#emph`. It also escapes `(` at the start of a table cell.
- The size of a YAML metadata document for the alias limit is now the size that Pandoc counts.
- A template with a `$^$` on each line now compiles for up to 1000 lines. Before, 128 such lines gave the error "the template is nested too deeply".

### Changed

- A hexadecimal or octal number in YAML now converts in about `n^1.6` steps for `n` digits, not `n^2`.
