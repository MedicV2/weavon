### Added

- `weavon-pdf` adds `stream_pdf_pages`. It reads the positioned pages of a PDF file from a `ByteSource`, such as a `FileByteSource`, and reads only the parts of the file that the next page needs. The reader does not hold the file or all of its pages in memory. It keeps one page at a time and drops its object cache between pages. When the cross-reference data of a file is broken, the reader holds the full file in memory one time to find its objects.
- `PdfPages::select` chooses the pages to read and their order. Each page keeps its number in the file, so page 500 of a selection is still page 500.

### Changed

- `extract_pdf_pages` reads the attributes of each page when it gives the page, and not all of them when it opens the file. A file with many pages opens with less memory.
