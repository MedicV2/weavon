### Added

- `weavon-archive` adds `Message::parse_with`, `Message::parse_source_with`, the `AttachmentBodies` option, and the `Part::body_len` field. With `AttachmentBodies::Skip`, the parse counts the decoded bytes of each attachment and does not keep them. The mail plugin uses this option, so a base64 attachment uses approximately half of the fuel that it used before.

### Changed

- `CfbArchive::entry` and `CfbArchive::read_stream` find a name through an index of the directory. A lookup no longer compares the path with each entry of the directory, so the fuel of the mail plugin for a `.msg` file no longer grows with the square of its attachment count.

### Fixed

- The source line of a diagnostic shows a bidirectional formatting character, a zero-width character, or a Unicode tag character as its code point, such as `\u{202E}`. These characters can no longer reorder or hide the text of the line in a terminal, and the caret stays under the right text.
- `NativeHost::random_bytes` reads the random number generator of the operating system through `getrandom` on Unix and Windows (ADR 45). On Windows it used the hash seed of the standard library before. The session ids of `weavon mcp --http` come from this method.
