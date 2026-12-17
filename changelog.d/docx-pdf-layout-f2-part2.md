### Fixed

- In a PDF from a Word document in native mode, a paragraph with borders or shading draws its fill and its top, bottom, left, and right borders. Each border keeps its colour, its width, and its space from the text. When the paragraph continues on the next page, the top border stays on the first page and the bottom border goes to the last page.
- In a PDF from a Word document in native mode, a list paragraph shows the label of its list level, for example `1.`, `a.`, `iv.`, or a bullet, at the indent of that level. The text starts after the tab, the space, or nothing that follows the label in Word. The numbers count on through the paragraphs of one list, and each level starts at its start value.
- In a PDF from a Word document in native mode, a table cell keeps all four cell margins of its table. A cell with a vertical alignment of center or bottom puts its lines in the center or at the bottom of its row.

### Added

- The DOCX reader gives each paragraph of the document scene its borders, its shading, and its list label. The scene gets the lists of the numbering part, with the start, the number format, the label pattern, and the suffix of each level.
