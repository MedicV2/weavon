# WebAssembly plugin packs

This folder is a Cargo workspace for the plugin modules of ADR 0013 ([`docs/adr/0013-pack-signatures.md`](../../docs/adr/0013-pack-signatures.md)). Each module targets `wasm32-unknown-unknown` and uses the plugin interface `weavon-plugin-1`. The root `Cargo.toml` excludes this workspace, so the plugins and the `Cargo.lock` of this folder do not change the build of the `weavon` program.

| Path | Content |
| --- | --- |
| `weavon-plugin-sdk/` | Safe wrappers of the plugin interface, and a runner for host tests |
| `mail/` | The mail plugin, its `plugin.json` descriptor, and its tests |
| `deny.toml` | The licence policy of the plugin dependencies |

## Build and test

Install the target once with `rustup target add wasm32-unknown-unknown`. Then run these commands from the repository root.

```sh
cargo build --manifest-path plugins/packs/Cargo.toml --target wasm32-unknown-unknown --release -p weavon-plugin-mail
cargo test --manifest-path plugins/packs/Cargo.toml
```

The module is `plugins/packs/target/wasm32-unknown-unknown/release/mail.wasm`, the file that `plugin.json` names. The tests in `mail/tests/wasm.rs` build the release module and run it in `weavon_wasm_filter` with `PluginLimits::restricted()`. The other tests run the plugin on the host through `weavon_plugin_sdk::run_on_bytes`.

## Write a plugin

1. Make a `cdylib` crate with `#![forbid(unsafe_code)]`.
2. Write an entry function of type `weavon_plugin_sdk::Entry`. It reads the input through `Input` and writes Pandoc JSON through `Output`.
3. Export the entry with `weavon_plugin_sdk::export_plugin!(entry)`.

Only `weavon-plugin-sdk/src/abi.rs` has unsafe code. It declares the three host functions and is compiled only for WebAssembly. The status of `weavon_plugin_run` is 0 for success, or the status of the `Failure` of the entry.

| `Failure` | Status | Meaning |
| --- | --- | --- |
| `UnknownFormat` | 1 | The input is in no format of the plugin. |
| `Malformed` | 2 | The input breaks a rule of its format. |
| `Limit` | 3 | The input passes a cap of the plugin. |
| `Input` | 4 | The host refused a read. |
| `Output` | 5 | The host refused a write. |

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
