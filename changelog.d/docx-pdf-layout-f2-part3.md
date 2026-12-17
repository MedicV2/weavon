### Fixed

- In a PDF from a Word document in native mode, a list paragraph that gets its numbering from its paragraph style takes the indent of the style, and a paragraph with its own numbering takes the indent of the list level. The numbering of a style applies before the style, as ECMA-376 17.7.2 tells.
- In a PDF from a Word document in native mode, a list level with legal numbering (`w:isLgl`) writes each number of its label in decimal, for example `2.1` and not `II.i`. A level with the number format `none` stays empty.
- In a PDF from a Word document in native mode, a heading with borders or shading draws its fill and its borders at its indent.
- In a PDF from a Word document in native mode, each paragraph of a table cell keeps its space before, its space after, its alignment, its font size, and its line height. The cell fill and the row height include this space.
- In a PDF from a Word document in native mode, a paragraph with `w:keepLines` goes whole to the next page when it does not fit. A chain of paragraphs with `w:keepNext` goes to the next page together with the first lines of the paragraph after the chain.

### Added

- The DOCX reader gives the document scene each paragraph of a table cell, attached to its block of the cell.
