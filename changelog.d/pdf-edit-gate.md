### Added

- `weavon pdf verify-redaction` accepts `--rect PAGE:LEFT,BOTTOM,RIGHT,TOP`. It reports each glyph, image, shading and annotation that the area overlaps, also a glyph that a clip hides. `weavon pdf redact` checks each `--rect` area the same way before it writes the file.
- `tools/evals/pdf_weavon.py` runs `weavon pdf` on each case of the PDF edit gate, and checks each output with Poppler `pdftotext` and with a check of the cross-reference data.

### Changed

- `verify_redaction` of `weavon-cos` takes the same `RedactTarget` list as `redact_pdf`, and `RedactionLeak` names the index of its target. `TextStamp` takes a `StampFont`, which is a standard font or an `EmbeddedFont`.
- `weavon pdf` reports a failure as a sentence with exit code 4. A file that cannot be opened gives its name and the cause, a bad page list is an option error, and a failed write is an I/O error that names the output file.

### Fixed

- `weavon pdf reorder` appends an incremental update, so the source bytes stay as they are.
- `weavon pdf fill --flatten` flattens a form with no new value.
- `fill_form` of `weavon-cos` refuses a value for a read-only field, also for a field that inherits the read-only flag.
- A stamp is an `/Artifact` marked-content sequence, and `weavon pdf stamp` embeds a subset of Arimo with the glyphs of the text. A stamped PDF/UA file stays valid, and text past WinAnsi works. A character that Arimo does not have stops the stamp, and the message names the character.
- `weavon-cos` refuses a PDF when the trailer of any revision names `/Encrypt`, also after a repair scan.
