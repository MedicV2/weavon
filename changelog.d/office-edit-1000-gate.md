### Added

- `weavon_docx::edit::insert_docx` adds one paragraph after an anchor paragraph, or one row to a table of the main document part. A new paragraph copies the paragraph properties of its anchor and the run properties of the first run of the anchor, and gets a free `w14:paraId`. A new row copies the row before it without the header mark and without a vertical merge.
- `XlsxEdit::ReplaceText` replaces text in the shared and inline strings of the cells of a range. A match can cross the runs of a rich text. A changed shared string becomes a new item, so other cells that show the old string keep their text.
- `weavon_office::charts::embed_xlsx_range_chart` adds a chart of the cells of a range of a sheet. The chart formulas name the cells, and the edit changes no cell.
- `PptxEdit::InsertSlide` adds a slide with a title and body lines. The slide takes the layout of the slide before it and fills the title and body placeholders of the layout, or text boxes when the layout has no such placeholders.

### Changed

- An XLSX row insert now moves each reference to a moved row in the formulas of the workbook, and sets `fullCalcOnLoad`. Before, a row edit in a workbook with a formula was refused. A row insert still refuses shared and data-table formulas, and a row delete still refuses each formula.
