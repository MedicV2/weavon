### Fixed

- The `mail` plugin reads a message with large base64 attachments inside the fuel limit of a sandboxed run. Before this change, the fuel limit stopped the plugin at less than a quarter of that size.
- `weavon_archive::message` tests one `u64` word at a time when it finds the parts of a multipart body and when it counts the decoded length of a skipped attachment. A skipped base64 attachment now uses less than a quarter of the fuel.
- The `iwork` plugin gives the preview notice and the `iwork-preview` metadata for a document folder with only a preview image, also when other files are next to the folder.
- The `iwork` plugin keeps a fraction of a second below a millisecond in a date cell. For example, the cell value `0.0004` gives `2001-01-01T00:00:00.0004`.
