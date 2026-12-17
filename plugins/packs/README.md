# WebAssembly plugin packs

This folder is a Cargo workspace for the plugin modules of ADR 0013 ([`docs/adr/0013-pack-signatures.md`](../../docs/adr/0013-pack-signatures.md)). Each module targets `wasm32-unknown-unknown` and uses the plugin interface `weavon-plugin-1`. The root `Cargo.toml` excludes this workspace, so the plugins and the `Cargo.lock` of this folder do not change the build of the `weavon` program.

| Path | Content |
| --- | --- |
| `weavon-plugin-sdk/` | Safe wrappers of the plugin interface, and a runner for host tests |
| `weavon-plugin-kit/` | The output, XML, ZIP, and markup parts that the plugins share, and the helpers of their tests |
| `mail/` | The mail plugin, its `plugin.json` descriptor, and its tests |
| `iwork/` | The iWork plugin, its `plugin.json` descriptor, and its tests |
| `ebooks/` | The ebooks plugin, its `plugin.json` descriptor, and its tests |
| `exports/` | The exports plugin, its `plugin.json` descriptor, and its tests |
| `xml/` | The xml plugin, its `plugin.json` descriptor, and its tests |
| `deny.toml` | The licence policy of the plugin dependencies |

## Build and test

Install the target once with `rustup target add wasm32-unknown-unknown`. Then run these commands from the repository root.

```sh
cargo build --manifest-path plugins/packs/Cargo.toml --target wasm32-unknown-unknown --release -p weavon-plugin-mail
cargo build --manifest-path plugins/packs/Cargo.toml --target wasm32-unknown-unknown --release -p weavon-plugin-iwork
cargo build --manifest-path plugins/packs/Cargo.toml --target wasm32-unknown-unknown --release -p weavon-plugin-ebooks
cargo build --manifest-path plugins/packs/Cargo.toml --target wasm32-unknown-unknown --release -p weavon-plugin-exports
cargo build --manifest-path plugins/packs/Cargo.toml --target wasm32-unknown-unknown --release -p weavon-plugin-xml
cargo test --manifest-path plugins/packs/Cargo.toml
```

The `plugin-packs` job of CI runs `python3 -B scripts/gate.py --profile plugin-packs`. It checks the format, builds each module for `wasm32-unknown-unknown`, and runs clippy on the host and on `wasm32-unknown-unknown`, rustdoc, and the tests. The `cargo-deny` check of the gate also reads `deny.toml` of this folder.

The modules are `mail.wasm`, `iwork.wasm`, `ebooks.wasm`, `exports.wasm`, and `xml.wasm` in `plugins/packs/target/wasm32-unknown-unknown/release/`, the files that the `plugin.json` descriptors name. The tests in `tests/wasm.rs` of each plugin build the release module and run it in `weavon_wasm_filter` with `PluginLimits::restricted()`. The other tests run the plugin on the host through `weavon_plugin_sdk::run_on_bytes`.

## Write a plugin

1. Make a `cdylib` crate with `#![forbid(unsafe_code)]`.
2. Write an entry function of type `weavon_plugin_sdk::Entry`. It reads the input through `Input` and writes Pandoc JSON through `Output`.
3. Export the entry with `weavon_plugin_sdk::export_plugin!(entry)`.

The crate `weavon-plugin-kit` has a Pandoc JSON writer, bounded XML and ZIP readers, and a converter from XML elements to Pandoc blocks. Its feature `testing` adds the helpers that run a release module in `weavon_wasm_filter`.

Only `weavon-plugin-sdk/src/abi.rs` has unsafe code. It declares the three host functions and is compiled only for WebAssembly. The status of `weavon_plugin_run` is 0 for success, or the status of the `Failure` of the entry.

| `Failure` | Status | Meaning |
| --- | --- | --- |
| `UnknownFormat` | 1 | The input is in no format of the plugin. |
| `Malformed` | 2 | The input breaks a rule of its format. |
| `Limit` | 3 | The input passes a cap of the plugin. |
| `Input` | 4 | The host refused a read. |
| `Output` | 5 | The host refused a write. |
| `Encrypted` | 6 | The input is encrypted, for example a book with DRM, and the plugin has no key. |

## The mail plugin

The plugin finds the format from the first bytes of the input.

| Input | Output |
| --- | --- |
| Outlook `.msg` (MS-CFB, MS-OXMSG) | One message |
| TNEF `winmail.dat` (MS-OXTNEF) | One message |
| RFC 5322 message, such as `.eml` or one Maildir file | One message |
| mbox (RFC 4155, mboxrd quoting) | Each message under a level 1 heading |
| Maildir folders in a tar archive | Each file in a `cur` or `new` folder, under a level 1 heading |

One message gives the metadata `title`, `author`, `date`, and `message-id`. The body has a definition list of the header fields, the text of the message, and a table of the attachments. An HTML body becomes plain text. Lines that start with `>` become block quotes.

The descriptor does not claim the extension `dat`, because many other files use it. Select the format `tnef` by name for a `winmail.dat` file.

### Caps

An input that passes a cap ends with the failure `Limit`. The constants are in `mail/src/lib.rs` unless the table names a different file.

| Cap | Constant |
| --- | --- |
| Size of a `.msg` file | `MAX_MSG_BYTES` |
| Directory entries of a `.msg` file | `MAX_ENTRIES` in `mail/src/msg.rs` |
| One `.msg` stream or TNEF value | `MAX_VALUE_BYTES` |
| One RFC 5322 message | `MAX_MESSAGE_BYTES` |
| Messages in an mbox file or a tar archive | `MAX_MESSAGES` |
| Attachments of one message | `MAX_ATTACHMENTS` |
| Recipients of one message | `MAX_RECIPIENTS` |
| TNEF attribute records | `MAX_RECORDS` in `mail/src/tnef.rs` |

### Fuel

The host gives each run a fuel budget. `PluginLimits::restricted()` gives a smaller budget than the default. A run that uses all of its fuel ends with `PluginError::OutOfFuel`.

- A `.msg` file uses fuel that grows with its directory entries and its stream bytes. `CfbArchive::read_stream` finds each stream through an index of the names in the directory.
- The other formats use fuel in proportion to the input size. For a text body, most of the fuel writes the Pandoc JSON. The plugin parses a message with `AttachmentBodies::Skip`, so `weavon_archive::message` counts the decoded bytes of an attachment and does not keep them. A base64 attachment still uses fuel for each input byte, so a message with a large attachment can use more fuel than `PluginLimits::restricted()` gives.

### Not read

- A compressed RTF body (`PidTagRtfCompressed`) is not read. The plugin reads the plain text body or the HTML body.
- An attached message is a row of the attachment table. Its contents are not shown.
- 8-bit strings in a code page other than UTF-8 are read as Windows-1252.

## The iwork plugin

The plugin reads one Apple iWork package. The package is a ZIP archive with its parts at the top, or in one document folder such as `Report.pages/`. Other files next to the folder, such as `README.txt` or `__MACOSX/`, do not change the output. An archive with two document folders ends with the failure `Malformed`. The parts tell the plugin which program made the package.

| Package | Recognised by | Output |
| --- | --- | --- |
| Keynote `.key` | `Index/Slide*.iwa` or `Index/MasterSlide*.iwa` | Each slide under a level 1 heading, with its text, its tables, and a `notes` division |
| Numbers `.numbers` | A sheet in `Index/Document.iwa` | Each sheet under a level 1 heading, with its tables |
| Pages `.pages` | Each other package with `.iwa` files | The body text with its headings and tables |
| iWork '09 | `index.xml` or `index.apxl` | The paragraphs |

An `.iwa` file is a sequence of Snappy chunks that hold Protocol Buffers messages. The plugin has its own Snappy decoder and its own Protocol Buffers reader. A paragraph is a heading when its style, or a parent style, has the name `Title`, `Heading`, or `Heading N`. A table cell gives its text, number, date, duration, or Boolean value.

The XML of an iWork '09 package is UTF-8, or UTF-16 with a byte order mark.

A package with a preview image and no text that the plugin can read gives a notice. The metadata `iwork-preview` names the image.

### Caps

An input that passes a cap ends with the failure `Limit`. The constants are in `iwork/src/lib.rs`. The plugin reads the central directory of the archive and each part that it needs at their offsets, so its memory does not depend on the size of the package.

| Cap | Constant |
| --- | --- |
| Size of the package | `MAX_INPUT_BYTES` |
| Entries of the package | `MAX_ENTRIES` |
| Central directory of the package | `MAX_DIRECTORY_BYTES` |
| One entry, before and after decompression | `MAX_ENTRY_BYTES` |
| All entries after decompression | `MAX_INFLATED_BYTES` |
| Compression ratio of one entry | `MAX_RATIO` |
| Snappy chunks of one `.iwa` file | `MAX_CHUNKS` |
| One Snappy chunk after decompression | `MAX_CHUNK_BYTES` |
| One `.iwa` file after decompression | `MAX_IWA_BYTES` |
| All `.iwa` files after decompression | `MAX_TOTAL_IWA_BYTES` |
| Objects of the package | `MAX_OBJECTS` |
| The XML of an iWork '09 package | `MAX_XML_BYTES` |
| Cells of one table | `MAX_TABLE_CELLS` |
| Words and spaces of one table cell, table name, slide title, or sheet name | `MAX_INLINES` |

A paragraph with more than `MAX_INLINES` words and spaces does not end with `Limit`. The plugin continues its text in a new paragraph.

### Fuel

The fuel of a run grows in proportion to the object count of the package and the word count of the document. The `.iwa` files keep each style, text, shape, and table as an object. With `PluginLimits::restricted()`, approximately 8,000 objects or 15,000 words use all of the fuel. The default limits permit approximately two times those counts.

### Not read

- Bold, italic, links, lists, footnotes, headers, and footers are not read. Each paragraph is plain text.
- A table has no header row.
- Heading detection knows only the English style names.
- A table cell in a record format other than version 5 is empty.
- An `Index.zip` file inside a document bundle and an `index.xml.gz` file are not read.
- An iWork '09 package gives only its paragraphs. A Keynote '09 package also gives the text of its master slides.

## The ebooks plugin

The plugin reads Kindle books (MOBI, KF8 or AZW3, and PalmDOC), comic book archives (CBZ), XPS and OpenXPS documents, and Final Draft screenplays (FDX). [`ebooks/README.md`](ebooks/README.md) gives its formats, caps, and fuel.

## The exports plugin

The plugin reads Evernote exports (ENEX), Slack workspace exports, and Discord data packages. [`exports/README.md`](exports/README.md) gives its formats, caps, and fuel.

## The xml plugin

The plugin reads DITA, S1000D, Akoma Ntoso, XBRL, and Inline XBRL documents. [`xml/README.md`](xml/README.md) gives its formats, caps, and fuel.
