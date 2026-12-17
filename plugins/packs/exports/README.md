# The exports plugin

The `exports` plugin reads the exports of three services. These are Evernote export files (ENEX), Slack workspace exports, and Discord data packages. The plugin writes Pandoc JSON through the plugin interface `weavon-plugin-1`. The module is `exports.wasm`, and a signed pack (ADR 0013) holds it with `plugin.json`. The `weavon` program does not contain the plugin.

## Build and test

Run these commands from the repository root.

```sh
cargo build --manifest-path plugins/packs/Cargo.toml --target wasm32-unknown-unknown --release -p weavon-plugin-exports
cargo test --manifest-path plugins/packs/Cargo.toml -p weavon-plugin-exports
```

The module is `plugins/packs/target/wasm32-unknown-unknown/release/exports.wasm`. The tests in `tests/wasm.rs` build the release module and run it in `weavon_wasm_filter` with `PluginLimits::restricted()`. The other tests run the plugin on the host through `weavon_plugin_sdk::run_on_bytes`. Each input in `tests/fixtures/mod.rs` follows the public description of its format.

## Formats

The interface gives no format name to the module, so the module finds the format from the input. The Rust function `exports::convert` also takes a format name of `plugin.json`, and then reads the input only as that format.

| Format | Extensions | Recognised by |
| --- | --- | --- |
| `enex` | `enex` | the root `en-export` in the first `SNIFF_BYTES` |
| `slack` | none | a ZIP archive with `channels.json`, `groups.json`, `mpims.json`, `dms.json`, or `users.json` |
| `discord` | none | a ZIP archive with `messages/index.json` |

The descriptor claims no extension for `slack` and `discord`, because both exports are ZIP archives. Select these formats by name.

## Evernote

The plugin reads the export from start to end and keeps one note at a time. Each note gives a level 1 header with its title and the identifier `note-N`. A definition list of the creation time, the update time, the tags, the author, and the source URL follows. Then the content of the note follows, with each heading one level deeper. A note with resources ends with the level 2 header `Attachments` and a bullet list. Each item gives the file name, the MIME type, and the size in bytes of one resource.

In the content, a checkbox (`en-todo`) is ☐ or ☒. A media element (`en-media`) is an image when its resource has an `image/` MIME type. For other types, the element is a link to the file name of the resource. An encrypted part (`en-crypt`) shows `[encrypted]`.

A media element names its resource by the MD5 digest of the resource bytes. When the plugin copies a note, it decodes the base64 text of each `data` element and keeps only the digest and the size. So the memory of a note does not grow with its attachments.

## Slack

Each conversation of `channels.json`, `groups.json`, `mpims.json`, and `dms.json` gives a level 1 header. A channel shows its topic or its purpose below the header. The messages of the day files in the folder of the conversation, such as `general/2026-11-01.json`, follow in the order of the file names. Each day gives a level 2 header.

Each message is a division with the class `message` and the attribute `time`. The division holds the author and the time, the text, and a link for each file. A reply in a thread also has the class `reply`. The names of the users come from `users.json`. The text gives bold (`*`), italic (`_`), strikethrough (`~`), code, code blocks, quoted lines, links, and mentions of users and channels. Times are in UTC.

## Discord

Each channel of `messages/index.json` with a `messages.json` file gives a level 1 header with the identifier `channel-ID`. The messages are in time order, with a level 2 header for each day. A message is a division, as in a Slack export. The author of each message is the owner of the package, from `account/user.json`. The text gives bold, italic, underline, strikethrough, code, and code blocks. The text also gives spoilers (a span with the class `spoiler`), quotations (`>` and `>>>`), mentions, custom emoji, and times (`<t:…>`, in UTC).

## Statuses

| Status | Cause |
| --- | --- |
| `UnknownFormat` | The input is in no row of the format table, or not in the format that the caller names. |
| `Malformed` | A note has no end tag, the XML or the JSON is not well-formed, or the ZIP archive is broken. |
| `Limit` | The input passes a cap of the next section. |
| `Encrypted` | An entry of the ZIP archive is encrypted. |

## Caps

| Cap | Constant | Result |
| --- | --- | --- |
| One note, without the bytes of its attachments | `MAX_XML_BYTES` in `weavon-plugin-kit/src/xml.rs` | `Limit` |
| Element nesting of a note and of its content | `MAX_DEPTH` in `weavon-plugin-kit/src/xml.rs` | `Limit` |
| Inlines and blocks of one top-level block of a note | `MAX_NODES` in `weavon-plugin-kit/src/markup.rs` | `Limit` |
| Start tag of a `data` element | `MAX_TAG_BYTES` in `src/lib.rs` | `Limit` |
| One JSON file of a chat export | `MAX_JSON_BYTES` in `src/lib.rs` | `Limit` |
| JSON values of one file | `MAX_JSON_VALUES` in `src/lib.rs` | `Limit` |
| JSON nesting | the depth limit of `JsonTape::parse_with_max_values` in `weavon-ast` | `Limit` |
| Entries, central directory, decompressed size, and compression ratio of the ZIP archive | `ZIP` in `src/lib.rs` | `Limit` |
| Text of one message | `MAX_TEXT_BYTES` in `src/lib.rs` | The text stops with an ellipsis (`…`). |
| Nesting of styles in one message | `MAX_STYLE_DEPTH` in `src/chat.rs` | The inner delimiters stay text. |

## Fuel

The fuel of a run grows in proportion to the input. This table gives the fuel of the release module for the inputs of `tests/fixtures/mod.rs`. The last two columns give the approximate number of units that uses all of the fuel. Each number is the same in each run.

| Input | Unit | Fuel for each unit | Units with `PluginLimits::restricted()` | Units with the default limits |
| --- | --- | --- | --- | --- |
| Slack messages with markup (`slack_message(SLACK_MARKUP)`) | message | approximately 118,000 | approximately 210 | approximately 420 |
| Discord messages with markup (`discord_message(DISCORD_MARKUP)`) | message | approximately 105,000 | approximately 230 | approximately 470 |
| Text of one message (`slack_message`) | word | approximately 1,200 | approximately 20,000 | approximately 41,000 |
| Text of one note (`enex_long_note`) | byte | approximately 180 | approximately 136,000 | approximately 274,000 |
| Attachment of one note (`enex_resource`) | decoded byte | approximately 210 | approximately 113,000 | approximately 233,000 |

A run that uses all of its fuel ends with `PluginError::OutOfFuel` from the host. So with the restricted or the default limits, the fuel ends before a note reaches `MAX_XML_BYTES` and before a file reaches `MAX_JSON_VALUES`. The host tests check those caps. An Evernote export with a large image, or a chat export with many messages, needs more fuel than the default limits give.

## Not read

- Notion exports and the Confluence storage format. The `weavon` program reads both formats in native mode (`-f notion` and `-f confluence`).
- The tasks and reminders of Evernote, and the `recognition` and `alternate-data` elements of a resource.
- The `blocks` and `attachments` of a Slack message, its reactions, and its edits. The plugin reads the `text` of the message.
- The CSV message files of older Discord packages, and the exports of other Discord tools. A Discord package holds only the identifiers of mentioned users, so a mention shows the identifier.
- A URL outside `<` and `>` in a message is text, not a link.
