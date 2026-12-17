### Fixed

- Write the source of an image without alt text, less its file extension, as the alt text in AsciiDoc, as Pandoc does. An image `x/y.png` with no alt text becomes `image:x/y.png[x/y]`.
- Write an empty AsciiDoc note as `[multiblock footnote omitted]` and an empty code block with no blank line between its delimiters, as Pandoc does.
- Put `{empty}` before an AsciiDoc paragraph that starts with `[` and ends with `]`, so Asciidoctor does not read the paragraph as a block attribute line.
- Write a blank line before an AsciiDoc rule at the start of a quote, a definition, a div, or a table cell, as Pandoc does.
