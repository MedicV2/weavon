### Added

- `weavon-pdf` adds `extract_pdf_pages`. It reads a born-digital PDF file one page at a time and gives each page as a `weavon_pages::Page` in display space, for each `/Rotate` value, crop box and `/UserUnit`. A page holds its glyph runs with font, size, colour and glyph boxes, its stroked and filled paths, and its images, in paint order. The key of an image is the object reference of its data, for example `4 0 R`. A run of a vertical font goes down its column. An item that the clip path or the box of a form hides has `clipped_out` set, and the document summary does not count its text. A colour in a `/Separation` space goes through its tint transform to the alternate space. A colour in a Lab, Indexed, DeviceN or pattern colour space reads as black. A page takes the `/MediaBox`, `/CropBox` and `/Rotate` of the nearest node of the page tree. The items of one page use at most the output size limit. The pages stop at a cancel or a deadline, also in a long string, and `PdfPages::finish` gives the `DocumentSummary` of all pages.

### Fixed

- The PDF reader moves the text of a vertical font, for example a font with the `Identity-V` encoding, down the page and not across it.
- The PDF reader keeps the `/MediaBox`, `/CropBox`, `/Rotate` or `/Resources` of a node above the page when the page sets that entry to `null`.
- `weavon-pages` joins two runs of a repeated header without a space when no gap separates them, so a word that a PDF file splits into two strings stays one word.
