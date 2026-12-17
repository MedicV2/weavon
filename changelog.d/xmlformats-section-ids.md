### Fixed

- Escape only the identifier, and not the `--id-prefix` text, in the section ids of the JATS writers, as Pandoc does.
- Give a DocBook or TEI section id that does not start with a letter the prefix `id_`, as Pandoc does.
- Take the `unnumbered` role of a DocBook section and the `<label>` of a JATS section from the classes of the heading, and not from the classes of the section div.
