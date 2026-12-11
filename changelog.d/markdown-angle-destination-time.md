### Fixed

- The Markdown reader reads a line of links or images whose `<` destination
  has no `>` in time that grows with the line. Before, each link scanned the
  rest of the line again, so a long line of `![a](<` could hang.
