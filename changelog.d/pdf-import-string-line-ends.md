### Fixed

- The embedded PDF engine reads each line end in a literal string of an imported PDF page as one line feed, as the PDF format requires. Before, it kept a carriage return in the copied string.
