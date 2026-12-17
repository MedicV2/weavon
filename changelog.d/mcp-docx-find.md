### Added

- The `find` tool of `weavon mcp` searches DOCX files. It searches the plain text of each block, also when the text crosses runs with different formatting. Each match gives the address of the block, the same address that `read` and `inspect` give. A match in a DOCX file has no `line`.
