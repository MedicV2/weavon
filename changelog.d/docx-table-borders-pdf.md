### Added

- A PDF from a Word document in native mode keeps the borders, the cell fills, and the column widths of each top-level table. A cell border replaces the table border, and a `nil` or `none` border draws no line. The column widths come from `w:tblGrid` and become narrower when the table is wider than the text area. A table with no borders and no fills keeps the default grid.
- The DOCX reader gives the document scene the table grid, the header rows, the merged cells, the table and cell borders, the cell fills, and the widths of each top-level table, with the table style and the styles that it is based on.
