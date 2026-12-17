### Fixed

- The Djot writer keeps each space after a space, so two spaces between words stay two spaces, as Pandoc does.
- The Djot writer can break a line at a space in the text of a string, as Pandoc does. This includes a space that starts a line. Before, it broke lines only at space nodes and soft breaks.
