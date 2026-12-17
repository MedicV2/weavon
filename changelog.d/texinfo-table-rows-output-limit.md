### Fixed

- The Texinfo writer writes only the first head row of a table as `@headitem`, and leaves that row out when no cell has content, as Pandoc does. A table cell keeps the blank line after a nested table, a list, a rule, or a code block.
- The Texinfo writer stops with the output size error when nested tables pass the output size limit. Each level of nested tables doubles the output, and before, the writer did not check the limit while the output grew.
