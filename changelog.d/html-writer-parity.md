### Fixed

- The HTML writer numbers headings at any depth. It stops with an error if a section number exceeds the output limit.
- The HTML writer can break a line at a single space in an attribute name.
- The HTML writer reports warnings about heading text before warnings about heading attributes. For figures, it reports warnings about attributes first.
- The HTML writer reports warnings about the content of a table cell or a div with `wrapper="1"` before warnings about its attributes.
- When the HTML writer wraps the start tag of a table cell, it excludes the text of code blocks without attributes from the line length.
- With `--email-obfuscation=javascript`, the HTML writer handles the identifier, classes and other attributes of an email link as Pandoc does.
- A div with `wrapper="1"` passes its attributes to each inline element of a plain block and to each notes section inside the div. The notes follow the div.
- With `--reference-location=block`, the HTML writer treats a block inside a div with `wrapper="1"` as a block at the same level as the div. If the div also has the class `section`, notes follow each block in a block quote, list, table or figure inside the div.
- If a standalone HTML template uses `pagetitle` and the document has no usable title, the HTML writer logs `NoTitleElement`. It uses the base name of the first source file as the title. If no source file is available, it uses `Untitled`. This also applies to `pandoc.write` in Lua.
