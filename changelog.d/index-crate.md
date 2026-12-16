### Added

- Add the `weavon-index` crate, a persistent search index of a document corpus. It ranks text queries with BM25F and a phrase boost, finds defined terms, parties, dates, amounts and cross references, and updates only the documents that changed. `IndexStore` locks the index folder and writes each change to a new file that replaces the old one. The CLI does not use the crate yet.
