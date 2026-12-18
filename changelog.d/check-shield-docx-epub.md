### Added

- `weavon check --checks injection` and its alias `weavon scan` now read the text of DOCX and EPUB files. The check finds an instruction to an AI model in hidden text, in text with the color of its background, in very small text, in comments, in tracked deletions, and in the alternative text of a drawing. It also reads headers, footers, and the EPUB pages outside the reading order as package parts, because a reader of the converted document does not see them. A clean DOCX or EPUB file gives no `W_SHIELD_INCOMPLETE` error, and the command exits with 0.
