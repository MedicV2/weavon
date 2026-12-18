### Added

- `weavon check --checks injection` and its alias `weavon scan` now read LaTeX and RTF files. The check finds an instruction to an AI model in a LaTeX comment, in an `\iffalse` block, and in LaTeX text that the output hides, such as `\phantom` text or white text. In an RTF file, it finds an instruction in hidden text, in text with the color of its background, and in very small text. Each finding has the code `W_SHIELD_INJECTION`. A clean LaTeX or RTF file gives no `W_SHIELD_INCOMPLETE` error, and the command exits with 0.
