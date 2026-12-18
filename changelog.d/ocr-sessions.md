### Added

- Read a scanned PDF with `weavon-ocr --batch`. Compatible packs load both OCR models once for all pages.
- `weavon extract` sends scanned pages to `weavon-ocr` in one batch. Older versions still receive one page per command.
