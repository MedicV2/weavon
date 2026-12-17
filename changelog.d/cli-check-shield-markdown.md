### Added

- `weavon check --checks injection` and its alias `weavon scan` now read a Markdown file and Markdown on standard input. The check finds an instruction to an AI model in an HTML comment, a `[//]: # (...)` link reference definition, a metadata block, or the title of a link or image. A clean Markdown file gives no `W_SHIELD_INCOMPLETE` error, and the command exits with 0.
- A Markdown file with an HTML element still gives one `W_SHIELD_INCOMPLETE` error for the `markup-html-css` stage. A reStructuredText, AsciiDoc, or Org file still gives one for the `markup-basic` stage.
