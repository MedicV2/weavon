### Added

- `weavon edit replace-text` on a DOCX file takes `--track-changes --author NAME [--date DATE]`. Each match becomes a `w:del` deletion, and the new text a `w:ins` insertion after it. A reader that accepts each change reads the text of the plain replacement, and a reader that rejects each change reads the source text. `edit_docx_text` of `weavon-docx` does the same with `TextEdit::with_tracked_changes`.
- `weavon edit comment` adds a Word comment to a DOCX file. With `--find TEXT`, the comment marks the one match of the text. With `--at bN` or `--para-id ID` and no `--find`, it marks the paragraph. A file with no comments part gets a new part, its relationship, and its content type. `comment_docx` of `weavon-docx` does the same.
- A new revision or comment gets a `w:id` that no element of a text part of the file has. A match across runs splits each end run, and each new run copies the run properties. The edit copies every other ZIP entry byte for byte. Without `--date`, the date is `SOURCE_DATE_EPOCH` or the current time.

### Changed

- The DOCX edit errors for a missing or repeated match now say "the text to find" in place of "the text to replace".
