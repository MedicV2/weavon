### Fixed

- A PDF from a Word document in native mode gives each line of a paragraph the height that Word gives it. The Latin font of the paragraph sets the height of a single line, for example 1.22 times the font size for Calibri. Auto line spacing multiplies that height.
- In a PDF from a Word document in native mode, an empty paragraph keeps the height of its line. A paragraph with only a page break starts a new page.
- In a PDF from a Word document in native mode, an indented paragraph keeps its left indent and gets no quote bar. A hanging first line starts to the left of the paragraph indent.
- In a PDF from a Word document in native mode, the text of a table keeps the body text size and single lines. The cell margins of the table pad the text, and no gap comes after the table. A table with no cell margins gets the margins of the Normal Table style of Word, 108 twips at the start and the end.
- In a PDF from a Word document in native mode, each page shows the text of the default header and footer of the first section. The text of the first paragraph goes at the left, the centre, or the right of the page, as its alignment and its tabs set. A `PAGE` field shows the page number, and a `NUMPAGES` field shows the page count. The `header_left`, `header_right`, `footer_left`, and `footer_right` fields of `EmbeddedPdfOptions`, the `pagestyle` variable, and a CSS margin box replace this text.

### Added

- The DOCX reader gives each run of the document scene its Latin font. The font comes from the `w:rFonts` of the run, of its styles, or of the document defaults, or from the major or minor font of the theme.
