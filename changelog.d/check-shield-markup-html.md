### Added

- `weavon check --checks injection` and its alias `weavon scan` now read reStructuredText, AsciiDoc, and Org files. The check finds an instruction to an AI model in a reStructuredText comment, an AsciiDoc line or block comment, and an Org comment line, comment block, or `COMMENT` subtree. Each finding has the code `W_SHIELD_INJECTION` and the rule `SHIELD-MARKUP-COMMENT`. A link that runs a script gives `W_SHIELD_ACTIVE_CONTENT`. A clean file in these formats gives no `W_SHIELD_INCOMPLETE` error, and the command exits with 0.
