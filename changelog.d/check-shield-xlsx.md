### Added

- `weavon check --checks injection` and its alias `weavon scan` now read the text of XLSX files. The check finds an instruction to an AI model on a hidden sheet, in a hidden row or column, in a cell whose format or font color hides it, in very small text, in comments and threaded comments, and in the text and the alternative text of a drawing. A clean XLSX file gives no `W_SHIELD_INCOMPLETE` error, and the command exits with 0.
