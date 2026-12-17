### Added

- `plugins/ocr` adds `weavon-ocr`, an offline OCR program for `weavon extract --ocr`. It reads a scanned page with the PP-OCRv5 models of an OCR pack, through an ONNX Runtime runner in the pack. It writes headings, paragraphs in column order, and ruled tables, each with a confidence and a bounding box. It runs in its own process, so the `weavon` program does not get larger.
- `weavon-ocr pack-check` checks an OCR pack folder, or a signed pack file against a signed index. It checks the size, the SHA-256, and the licence of each file, the models, and the dictionaries.
