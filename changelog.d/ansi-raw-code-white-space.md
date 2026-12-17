### Fixed

- The ANSI writer leaves out raw `ansi` blocks and inlines in compat mode, as Pandoc does. Native mode still writes them.
- The ANSI writer keeps the first and last empty lines of a code block, also at the end of the document and in a note.
- The ANSI writer ends the output with a line break when a last paragraph or line of only spaces follows text.
