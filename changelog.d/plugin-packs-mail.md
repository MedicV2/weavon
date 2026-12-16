### Added

- `plugins/packs` is a separate Cargo workspace for WebAssembly plugin packs of the interface `weavon-plugin-1`. Its `weavon-plugin-sdk` crate gives a plugin bounded input reads, a buffered output writer, the `export_plugin!` macro, and a runner for host tests.
- The `mail` plugin reads Outlook `.msg` files, TNEF `winmail.dat` files, RFC 5322 messages, mbox files, and Maildir folders in a tar archive. It writes Pandoc JSON with the subject, the sender, the recipients, the date, the body, and a table of the attachments.
