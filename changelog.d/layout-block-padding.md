### Fixed

- Pad the lines of a layout block only when the document renders, so `pandoc.layout.rblock` with a very large width uses little memory.
- Give `pandoc.layout.update_column` the wrapped column of a Haskell `Int`, as Pandoc does, and accept any block width in the Lua layout functions.
- Keep the sign, width, and hexadecimal flags of the caller in the `Debug` text of a `weavon_layout::Doc`.
