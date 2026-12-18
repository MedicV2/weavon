### Added

- Add `weavon index`, `weavon grep`, and `weavon read` behind the `index` feature of `weavon-cli`. `weavon index DIR` keeps a search index of a folder and reads again only the files that changed. `weavon grep` prints the address of the best block of each document, such as `terms.md#b3`. `weavon read ADDRESS --max-tokens N` prints a document or one part of it in a token limit, with the address of each part that it leaves out.
- Add `weavon build DIR --to vault` for an offline search page, `weavon inspect DIR --citations --to json|dot` for the citation graph of a folder, and `weavon extract INPUT --schema SCHEMA` for the fields of a JSON Schema with their evidence. These modes also need the `index` feature.
