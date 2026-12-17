### Added

- With the `pdf-edit` feature, `weavon pdf forms FILE` lists each form field with its name, type, value, options, and the read-only and required flags. `--format json` gives the same list as JSON. `weavon_cos::FormField` adds `read_only` and `required`, and each entry of `options` is now a `FieldOption` with the value and the display text of a choice option.
- `weavon pdf fill FILE` sets field values from `--set NAME=VALUE` and from a JSON object in `--data FILE`. `--flatten` draws the values into the pages and removes the fields. A flatten of a signed form is refused, and the file stays unchanged.
- `weavon pdf stamp FILE --text TEXT` draws a text on each page of `--pages`, at the center, on the diagonal, in the header, in the footer or at a point, with `--opacity` and `--size`. The pages keep their content and the structure tree stays.
- `weavon pdf optimize FILE` writes a copy with only the objects that the file uses, one copy of equal objects, and compressed streams. The pages and their content stay the same. An optimize of a signed file is refused.
- `weavon pdf redact FILE` removes each `--term` in any case and each `--rect PAGE:LEFT,BOTTOM,RIGHT,TOP` area. Before it writes the result, it checks the result with `verify_redaction`. It writes nothing when a term remains or when a stream or an object cannot be checked. The message names each place by page, offset or object, and names each term by its number, not by its text.
- `weavon pdf verify-redaction FILE --term TEXT` exits with 0 only when no term remains and each object of the file was checked.
- Each new edit takes `-o OUT` or `--in-place --expect-sha256 HASH`, keeps an undo copy, and checks its result before it writes the file, like the other `weavon pdf` edits. After `redact --in-place`, a note says that the undo copy keeps the removed text.

### Fixed

- A merge of tagged PDFs no longer gives an element of one source the role of a `/RoleMap` entry of another source. A role map key that another source uses with no mapping gets a new name in either order of the sources.
- A merge of tagged PDFs no longer gives an element of one source the style of a `/ClassMap` entry of another source, in either order of the sources.
- The merged `/StructTreeRoot /Namespaces` now lists each namespace that the `/RoleMapNS` of a kept namespace reaches.
