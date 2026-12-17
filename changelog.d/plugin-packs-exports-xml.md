### Added

- The `exports` plugin reads Evernote exports (ENEX), Slack workspace exports, and Discord data packages. It writes each note with its metadata and its attachments, and each conversation with its messages by day.
- The `xml` plugin reads DITA topics and maps, S1000D data modules, Akoma Ntoso documents, and XBRL and Inline XBRL reports. A report gives tables of its contexts, its units, and its facts.
- The new crate `weavon-plugin-kit` of `plugins/packs` has a Pandoc JSON writer and bounded XML and ZIP readers. The crate also has helpers that test a release module in the plugin host, and the plugins share the crate.
