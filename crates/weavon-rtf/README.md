# RTF conversion

The native reader decodes hexadecimal escapes using the Windows code page in
the RTF header. To regenerate the single-byte Windows lookup tables, run
`python3 crates/weavon-rtf/tools/gen_code_pages.py` from the workspace root.
Pandoc compatibility mode keeps the oracle's handling of unsupported code pages.
