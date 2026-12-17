### Fixed

- Format the RST `date` directive with the `strftime` specifiers, flags, and widths of Pandoc, and read `SOURCE_DATE_EPOCH` as Pandoc does.
- End RST emphasis at the first closing marker, and join adjacent emphasis of one kind, as Pandoc does.
- Link the RST `RFC` and `PEP` roles for any value, as Pandoc does.
- Write a `..` comment between a block and two block quotes, and keep the blank line before an empty block, in RST output as Pandoc does.
- Widen a grid table column in RST output to its unwrapped text with `--wrap=none`, as Pandoc does.
- Trim inline code and keep the text of a role in RST output, as Pandoc does.
- Write the text of a link or an image in RST output with its escapes, code, and math, and quote a reference name that has a colon, as Pandoc does.
- Write a bare URL in RST output only when the label is the URL and the URL is a URI with a known scheme. A relative link such as `a.html` keeps its target.
