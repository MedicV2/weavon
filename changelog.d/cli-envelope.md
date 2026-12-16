### Added

- Give `--envelope` to `weavon`, `weavon extract`, or `weavon chunk` to put the text output between the boundary lines of an untrusted document for an AI model. The open line has a random boundary token, the input name, and the SHA-256 digest of the input bytes. Weavon refuses `--envelope` for a binary output format, for a custom Lua writer with `ByteStringWriter`, for `--output-dir`, and for the `--pdf-check` of a PDF file with exit code 6 before it writes a file. Compat mode does not know the option.
