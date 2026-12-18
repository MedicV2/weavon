### Fixed

- Keep DOCX and PPTX text editable when a parent element sets the XML namespace.
- Keep DOCX run formatting when a comment or tracked change splits a run.
- Use distinct identifiers for DOCX comments and tracked changes.
- Request formula recalculation when text changes in an XLSX workbook.
- Accept `#` in XLSX sheet names and inline Boolean flags in `weavon edit`.
- Keep Unix access permissions on edited copies of Office and PDF files.
- Show `edit` in shell completions only when the build includes Office editing.
