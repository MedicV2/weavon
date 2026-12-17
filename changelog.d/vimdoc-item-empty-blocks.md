### Fixed

- In a Vimdoc list item, an empty plain block or div keeps the blank line that the block before it asks for, and a table without rows writes that blank line, as Pandoc does. Code or a line block at the end of a div ends like a plain block.
