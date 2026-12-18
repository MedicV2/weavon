### Added

- `weavon check --checks injection` and its alias `weavon scan` now read the parts that each DOCX, EPUB, PPTX, ODF, and XLSX package can hold. The check finds an instruction to an AI model in the document properties and in a custom XML part, and it finds macros, embedded objects, and links to outside addresses. The text of the document still needs the stage of its format, so the `W_SHIELD_INCOMPLETE` error now names that stage, for example `office-docx-epub`, and no longer names the `office` stage.
