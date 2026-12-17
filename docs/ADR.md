# Decision records

A decision record (ADR, architecture decision record) says in a few lines
what was decided and why. Write one before you reuse open-source material
(see [`PRIOR_ART.md`](PRIOR_ART.md)) and for each decision that changes a
shared contract.

The short records are in this file, newest last. The records about module
borders and the promises of public output are in [`adr/`](adr/README.md),
one file each. Give each record the next
number. Use this form:

- **Context.** The need, in one or two sentences.
- **Decision.** What Weavon does, with the exact upstream name and version.
- **Why.** The reason for this choice, and the choices that were rejected.
- **Licence.** The licence of the material and where its text is kept.
- **Consequences.** What Weavon must maintain, test or watch.

Records 2 to 7 describe reuse that happened before the rule of 2026-11-10.
They were written afterwards from the merge records of that time (now in the Git history).

## ADR 1: Reuse open source before writing new code (2026-11-10)

- **Context.** Early work wrote almost each part from zero or ported
  it by hand. The project adopted a new rule: much of what Weavon needs exists in
  open source, so study it and build on it where that is faster or more
  reliable.
- **Decision.** Each new crate or feature starts with a search for prior art and
  records the result in `PRIOR_ART.md`. Reuse needs a row there, a record
  here, a licence check and attribution in `THIRD_PARTY_NOTICES.md`. A pinned
  dependency is better than a copy. A fork or a vendored copy is permitted
  only when Weavon must change the code; the changes stay small, documented
  and tested. Reused code passes the same merge gate as new code.
- **Why.** Less code to write and to review, and code that many users have
  already tested. The licence check is necessary because the repository is
  public.
- **Licence.** Not applicable.
- **Consequences.** The library and the program can get run-time
  dependencies. Each one needs a pinned version, a check of its behaviour on
  untrusted input, and a check that the WebAssembly build still works.
  Pandoc itself and `texmath` stay excluded (GPL).

## ADR 2: The document model follows `pandoc-types` 1.23.1.2

- **Context.** Filters and the JSON format need the same tree as Pandoc.
- **Decision.** `weavon-ast` defines the types of `pandoc-types` 1.23.1.2
  with the same names and the same JSON form. The code is new Rust code.
- **Why.** The JSON form is a documented interface, and byte-identical JSON
  needs the same type shapes. No Rust crate gives this exact model and JSON
  text.
- **Licence.** BSD-3-Clause; `third_party/licences/`.
- **Consequences.** A new Pandoc version can change the model version
  (`[1,23,1,2]`).

## ADR 3: The layout engine is a port of `doclayout` 0.6

- **Context.** Each text writer of Pandoc wraps and indents its output with
  `doclayout`. Byte-identical output needs the same line-break decisions.
- **Decision.** `weavon-layout` is a port of `doclayout` 0.6 to Rust.
- **Why.** The break rules are many and small. A port keeps each rule; a
  new design from black-box tests would need far more tests to reach the
  same result. Rust crates for pretty printing have other rules.
- **Licence.** BSD-3-Clause; `third_party/licences/`.
- **Consequences.** Weavon maintains the port. The crate has its own oracle
  tests through the template interface.

## ADR 4: The template engine is a port of `doctemplates` 0.11.1

- **Context.** Pandoc templates have their own language, with error texts
  that come from the parser library `parsec`.
- **Decision.** `weavon-templates` is a port of `doctemplates` 0.11.1. A
  small module ports the error-merge rules of `parsec` 3.1.17.0, so that the
  error texts are equal.
- **Why.** The language has no other implementation. The error texts depend
  on the internal rules of `parsec`, which black-box tests cannot find in a
  reasonable time.
- **Licence.** BSD-3-Clause (`doctemplates`), BSD-2-Clause (`parsec`);
  `third_party/licences/`.
- **Consequences.** The renderer differs from upstream on purpose: it works
  on views, because the upstream design copies data and Weavon must stay
  linear on untrusted input.

## ADR 5: The default templates of Pandoc are data files in `weavon-data`

- **Context.** Standalone output (`-s`) needs the default template of each
  format, byte for byte.
- **Decision.** `weavon-data` holds the 62 files of `data/templates` and the
  dzslides template of Pandoc 3.13, unchanged. <!-- history -->
- **Why.** The `COPYRIGHT` file of Pandoc gives these files a BSD-3-Clause
  option. New templates could not be byte-identical.
- **Licence.** BSD-3-Clause (templates), WTFPL (dzslides);
  `crates/weavon-data/data/templates/LICENSE`, `third_party/licences/`.
- **Consequences.** The other data files of Pandoc have no permissive
  option and stay outside (decisions D1 to D4 in `docs/DATA_FILES_LICENCES.md`).

## ADR 6: Number formatting follows GHC 9.12.2

- **Context.** The JSON form and the native format print `Double` values
  and strings with the `show` function of Haskell.
- **Decision.** `weavon-ast-core` (`crates/weavon-ast-core/src/json/haskell.rs`,
  originally in `weavon-ast` before the ADR 36 hot/cold split) ports the digit
  generation and the `show` forms of GHC 9.12.2.
- **Why.** The shortest-digit rule of GHC differs from the Rust rule for
  some values. A port gives the same digits for each value.
- **Licence.** BSD-3-Clause (the GHC licence); `third_party/licences/`.
- **Consequences.** None after the merge; the functions are small and have
  replay tests.

## ADR 7: Character data comes from the upstream tables, not from crates

- **Context.** Identifiers, entities, emoji and normalization need tables.
- **Decision.** `weavon_core::shared` holds generated tables: the entity
  table of `commonmark` 0.3.1, the emoji tables of `emojis` 0.1.5, and
  tables from the Unicode Character Database 15.1.0, 16.0.0 and 18.0.0.
  `weavon-index` holds the NFKC_Casefold table of 18.0.0 for search, the
  version of the NFC tables that it applies after the mapping.
  `weavon-pdf` holds the compatibility decompositions of 18.0.0 for the
  NFKC of PDF passwords, for the same reason.
- **Why.** The oracle uses different Unicode versions for different rules
  (15.1 for letter classes, 18.0 for normalization). A Rust crate has one
  Unicode version, so its results differ for new characters.
- **Licence.** BSD-3-Clause, MIT (gemoji data), Unicode-3.0;
  `third_party/licences/`.
- **Consequences.** A tool script makes each table again. If a later check
  shows that a pinned crate gives the same results, replace the table by the
  dependency (ADR 1).

## ADR 8: TeX math conversion is written from oracle output (2026-11-10)

- **Context.** Writers without math support convert TeX math to an inline
  list or to MathML. Pandoc does this with `texmath`.
- **Decision.** Weavon writes the crate `weavon-math` from
  black-box oracle output. It can use parsers and symbol tables with a
  permissive licence as a base (`PRIOR_ART.md`, "TeX math"), after a licence
  check.
- **Why.** `texmath` has the licence GPL-2.0-or-later, so a port is not
  permitted in a repository with the licence `MIT OR Apache-2.0`.
- **Licence.** Not applicable until a base is chosen.
- **Consequences.** More oracle probes than a port would need.

## ADR 9: ZIP containers use the crate `zip` 9.5.0 (2026-11-10)

In v0.2.0, `weavon-archive` reads and writes ZIP containers for conversion.
The conformance harness still uses the `zip` crate. This entry records the
previous conversion backend.

- **Status.** Superseded for conversion. Commit `de8e5c3` (v0.2.0) removed
  `zip` from `weavon-archive`. Only `crates/weavon-harness` still depends on `zip`.
- **Context.** Weavon must read and write the containers of `docx`, `odt`,
  `epub` and `pptx`. The input is untrusted. The harness unpacks each
  archive into a map from entry name to contents. It skips directories and
  ignores the entry order and the compression method
  (`crates/weavon-harness/src/compare.rs`). The oracle writes `mimetype`
  as the first entry of an `epub`, with the method Stored.
- **Decision.** Use `zip` 9.5.0, pinned as `=9.5.0`, with
  `default-features = false` and `features = ["deflate-flate2-zlib-rs"]`.
  The reader applies these rules:
  1. It checks the size of the archive before it calls `ZipArchive::new`.
  2. It rejects an archive with more entries than
     `Limits::max_archive_entries`.
  3. It rejects an archive for which `ZipArchive::has_duplicate_names()`
     is true.
  4. It finds a part with `ZipArchive::index_for_name_raw` and then reads
     it with `ZipArchive::by_index`.
  5. It reads each entry through `Read::take(limit + 1)`.
  6. It adds the bytes of each entry to one total, which must not exceed
     `Limits::max_archive_size`.

  The writer sets `last_modified_time` of each entry to
  `DateTime::default()` (1980-01-01 00:00:00).
- **Why.** Source of 9.5.0 and oracle probes:
  - `ZipWriter` writes the entries in the order of the calls to
    `start_file`. `SimpleFileOptions` sets the compression method and the
    time of each entry. The default time depends on the feature `time`
    (`src/datetime.rs`), and Cargo unifies features, so the writer sets
    the time itself.
  - `ZipArchive::new` reads the full central directory and has no option
    to stop earlier (`src/read/config.rs`). Its loop reads at least 46
    input bytes for each record (`read_central_header` in
    `src/read/zip_archive.rs`), so rule 1 bounds this step.
  - The crate keeps one record for each name, the last one. The oracle
    uses the first of two `word/document.xml` entries. So Weavon rejects
    duplicate names (rule 3).
  - `by_name` falls back to a search of the decoded names when the bytes
    do not match. `index_for_name_raw` compares only bytes, and `by_index`
    decompresses (`src/read/zip_archive.rs`). The oracle compares names
    literally: the entries `/word/document.xml` and
    `word/../word/document.xml` give `DocxError` (exit code 63).

  A `cargo check` for `wasm32-unknown-unknown` and `wasm32-wasip1` passes
  with this feature list. Rejected: `rc-zip` 5.4.1 (a reader only);
  `async_zip` 0.0.19 (asynchronous, a 0.0 version); a port of
  `zip-archive` 0.5 (the harness compares the contents after it unpacks
  them).
- **Licence.** MIT (`LICENSE` of the crate 9.5.0). Each crate in the
  dependency tree of the selected features has a licence or an `OR` option
  in the list of "The rule". Keep the licence text in
  `third_party/licences/`.
- **Consequences.** `Limits` has no size limit for an archive file yet;
  rule 1 needs one (ADR 18 adds `max_input_size`). On `wasm32` the crate
  depends on `getrandom` 0.4 with `wasm_js`; only encryption and
  `staging_path` call it. The root `Cargo.toml` (line 50) has
  `zip = { version = "9", default-features = false, features = ["deflate"] }`;
  the maintainers decide the pin. Record the duplicate-name difference
  in `docs/ISSUES.md`.

  To verify with oracle tests:
  - Unicode Path fields. The crate replaces the header name with the name
    of a valid Info-ZIP Unicode Path field (`src/extra_fields/extra_field.rs`),
    so `index_for_name_raw` sees the replaced name. Open question: which
    name the oracle uses for each such entry, and whether Weavon must
    reject the archive or recover the header name.
  - CP437 names. Open question: how the oracle matches a name without the
    UTF-8 flag that has bytes above 127.
  - Media names of `--extract-media`. Probes gave these output paths:
    `media/rId9.png` for the entry `word/media/rId9.png` of a `docx`;
    `media/sub/pic.png` for `word/media/sub/pic.png`; `pic2.png` for the
    target `media/../pic2.png`; `media/pic3.png` for the target
    `/word/media/pic3.png`; the SHA-1 name
    `4a5eb7171b58e08a6881721e3b43d5a44419a2be.png` for the target
    `media/../../../../evil1.png`; `media/file0.png` for the entry
    `EPUB/media/file0.png` of an `epub`. Open question: the general rule,
    for each input format and each name form. Each path that Weavon writes
    must stay inside the output folder, with a check that is the same on
    each host system.
  - Tests: a ZIP bomb, 100,000 entries, many records with one name, `../`
    names, a wrong declared size, and a fuzz target.

## ADR 10: XML reading uses `quick-xml` 0.42.0 (2026-11-10)

In v0.2.0, the XML parser in `weavon-archive` replaces `quick-xml`.
This entry records the previous parser.

- **Status.** Superseded: the dependency was removed. Commit `3ae6562`
  (v0.2.0) removed `quick-xml` from `weavon-archive` and `weavon-citeproc`, and
  `Cargo.lock` no longer has it.
- **Context.** Weavon reads XML for `docx`, `odt`, `epub`, `jats`,
  `docbook`, `opml`, `fb2` and `endnotexml`. The input is untrusted. The
  oracle expands the entities of an internal DTD subset in text and in
  attribute values; a replacement text with `<emphasis>em</emphasis>` gives
  `Emph [ Str "em" ]`. It knows `&eacute;` without a DTD. It does not load
  a `SYSTEM` entity (`Unresolved entity &x;`, exit code 44).
- **Decision.** Use `quick-xml` 0.42.0, pinned as `=0.42.0`, with
  `default-features = false`. The reader applies these rules:
  1. It decodes the input to UTF-8 before the XML reader.
  2. It reads events with `Reader::from_str` or `NsReader::from_str`.
  3. It keeps its own element stack with the Weavon limit
     `Limits::max_nesting_depth`.
  4. It reads the internal `ENTITY` declarations from the `DocType`
     event, with a Weavon limit for their number.
  5. It expands each `Event::GeneralRef` itself, and it reads a
     replacement text that contains markup with a nested
     `Reader::from_str` on the same element stack.
  6. It expands an attribute value with
     `Attribute::normalized_value_with(version, depth, resolver)`. The
     closure `resolver` returns the four entities `lt`, `gt`, `quot` and
     `apos`, the declared entities, and each entity of the named-entity
     table. It counts the bytes that it returns. Rule 5 uses the same
     table: in an oracle probe with no DTD, `role="&eacute;"` gives `é`.
  7. One byte budget and one nesting limit apply to each document, for
     text, nested markup and attribute values.
  8. It converts each byte offset of `quick-xml` to a character offset.

  Weavon writes XML with `weavon-layout` (ADR 3).
- **Why.** Source of 0.42.0 and oracle probes:
  - Without the feature `encoding`, the decoder is always UTF-8
    (`src/encoding.rs`). For an ISO-8859-1 file the oracle prints
    `is not UTF-8 encoded: falling back to latin1.` and ignores the
    encoding declaration.
  - Events of `Reader<&[u8]>` borrow from the input
    (`src/reader/slice_reader.rs`), so one token needs no copy. The
    `BufRead` reader copies each token into a growing buffer
    (`src/reader/buffered_reader.rs`).
  - In an attribute, `Attribute::value` holds the raw value
    (`src/events/attributes.rs`). `normalized_value_with` handles `&#N;`
    and `&amp;` itself and calls the closure for each other name
    (`src/escape.rs`). It stops at `depth` nested references and has no
    byte limit.
  - `buffer_position()` and `error_position()` give byte offsets. The
    oracle counts characters: `</x>` at byte offset 120 after three `é`
    gives `1:118 (117)`.

  A `cargo check` for `wasm32-unknown-unknown` and `wasm32-wasip1` passes.
  Rejected: `roxmltree` 0.21.2 resolves entities itself, gives the error
  `UnknownEntityReference` for `&eacute;` without a declaration, fixes the
  entity depth at 10 and has no depth option. `xmlparser` 0.13.6 has had
  no release since 2023-09-30. `xml-rs` 1.0.0 forwards to `xml` 1.0.0,
  which has its own entity and size limits; it is not compared in detail.
- **Licence.** MIT (`LICENSE-MIT.md` of the crate 0.42.0). The only
  non-optional dependency is `memchr` (Unlicense OR MIT). Keep the licence
  text in `third_party/licences/`.
- **Consequences.** Weavon maintains the entity expansion, the named-entity
  table and the mapping to oracle error texts. A file that Weavon reads
  needs a size limit in `Limits` (ADR 18 adds `max_input_size`). Do not
  read Pandoc's `xml-light` (GPL).

  To verify with oracle tests:
  - The decoding of a part of an archive that is not UTF-8.
  - The oracle result for an entity whose replacement text has `<` in an
    attribute value.
  - Tests: a billion-laughs input in text and in an attribute, 100,000
    nested elements, large literal text, a large attribute, a large DTD,
    a bare `&`, a wrong end tag, a missing end tag, and a fuzz target.

## ADR 11: Lua 5.4 uses `mlua` 0.12.2 and Lua 5.4.8 built by Weavon (2026-11-10)

- **Context.** Pandoc 3.13 embeds Lua 5.4.8 for filters, custom readers <!-- history -->
  and writers, and `pandoc lua`. The Haskell package `lua` 2.3.4 compiles
  it with `-DLUA_USE_MACOSX` on macOS, `-DLUA_USE_LINUX` and `-Wl,-E` on
  Linux, and `-DLUA_USE_POSIX` and `-Wl,-E` on FreeBSD (`lua.cabal`). It
  does not define `LUA_COMPAT_5_3`. In the oracle `math.pow` is `nil`. The
  oracle gives each filter `io`, `os`, `debug` and `package` with
  `package.loadlib` and 5 searchers, also under `--sandbox`.
- **Decision.** Use `mlua` 0.12.2 (`=0.12.2`) with
  `default-features = false` and `features = ["lua54"]`, and `mlua-sys`
  0.13.0 (`=0.13.0`) with `features = ["lua54", "external"]`. A Weavon
  build script compiles Lua 5.4.8 with `cc` and the defines of `lua`
  2.3.4, without `LUA_COMPAT_5_3`.
  The sources are a copy, an approved exception to rule 5 of
  `docs/PRIOR_ART.md`. Weavon must change the compile-time configuration
  of Lua, and no released crate offers that configuration. The change
  lives in the build script. The 59 files stay byte-identical to the
  folder `src` of `lua-5.4.8.tar.gz` of lua.org (SHA-256
  `4f18ddae154e793e46eeab727c59ef1c0c0c2b744e7b94219710d76f530629ae`),
  without `lua.c`, `luac.c`, `Makefile` and `lua.hpp`.
  Put Lua behind a Cargo feature `lua`; a WebAssembly build turns it off.
  1. Full mode, the default, also under `--sandbox`:
     `unsafe { Lua::unsafe_new_with(StdLib::ALL, LuaOptions::default()) }`.
     Weavon adds the fifth searcher of the oracle.
  2. Restricted mode, for a server: `Lua::new_with` without `StdLib::IO`,
     `StdLib::OS`, `StdLib::PACKAGE` and `StdLib::DEBUG`. Weavon sets `dofile`, `loadfile` and
     `string.dump` to `nil`, and it replaces `load` with a function that
     calls the original with the mode `"t"`.

  Both modes set a memory limit with `Lua::set_memory_limit` and a limit
  for Lua VM instructions with `Lua::set_global_hook` and
  `every_nth_instruction(1000)`. When the budget is spent, the callback
  calls `lua.current_thread().set_hook(...)` with
  `every_nth_instruction(1)` and a callback that always returns an error,
  and it returns the error itself.
- **Why.** Source and probes on `aarch64-apple-darwin`:
  - The feature `vendored` builds Lua from the crate `lua-src`. Its
    releases 551.0.1 and 551.0.2 always define `LUA_COMPAT_5_3` for
    Lua 5.4 (`src/lib.rs`). With `vendored`, `mlua-sys` 0.13.0 needs
    `lua-src` 551.0.2 or later. An earlier probe, built with `mlua` 0.12.1
    and `lua-src` 551.0.1, has `math.pow`, and `a <= b` with only `__lt`
    succeeds through the `__lt` fallback. A probe built by a Weavon build script
    gives the oracle results for each compile-time property that was
    probed, among them the C stack limit (196 nested parentheses load,
    197 fail).
  - The 59 files of lua.org and of `lua` 2.3.4 are the same.
  - With `external`, `mlua-sys` compiles and links nothing
    (`build/main_inner.rs`). Then the `mlua-sys` 0.13.0 requirement
    `lua-src >=551.0.2` (Lua 5.4.9) does not apply, because `lua-src` is
    optional. The Lua 5.4 binding files of `mlua-sys` 0.12.0 and 0.13.0 are
    the same. The changelog of `mlua` 0.12.2 lists fixes in callback error
    handling and hook restoration.
  - `Lua::new_with` refuses `StdLib::DEBUG` and replaces the C searchers
    (`src/state.rs`), so only `unsafe_new_with` gives the oracle
    libraries. The base library with `load` (mode `"bt"`), `dofile` and
    `loadfile` is always loaded.
  - `Lua::set_interrupt` exists only with `luau`. With the mechanism of
    the decision, a probe stopped a loop that does its work inside
    `pcall`, in the main thread and in a coroutine that was created before
    the budget was spent. With a count of 1000 and no switch, the `pcall`
    loop ran to its end.
  - In a probe, a C module (`require`, `luaL_checkinteger`) loaded and ran
    in a debug build on macOS with no extra linker option.
  - `set_memory_limit` stops an allocation above the limit with
    `memory error: not enough memory`.

  Rejected: `piccolo` 0.3.3 (not the reference Lua; last release
  2024-06-16); `rlua` 0.20.1 (a wrapper of `mlua` 0.9).
- **Licence.** MIT for `mlua` 0.12.2 (`LICENSE` of the crate) and
  `mlua-sys` 0.13.0 (`license = "MIT"`; the crate has no licence file).
  MIT for Lua 5.4.8 (the notice at the end of `lua.h`, which stays
  unchanged). The duties: the MIT licence text of Lua in
  `third_party/licences/`, a `NOTICE.md` in the crate that holds the
  sources, a row in `THIRD_PARTY_NOTICES.md`, and a test that compares the
  SHA-256 of each copied file with a list. The build dependencies of
  `mlua-sys` are `cc`, `cfg-if` and `pkg-config` (MIT OR Apache-2.0).
- **Consequences.** Full mode needs an exception to the workspace rule that
  forbids `unsafe`, for one `unsafe` call. Full mode is not a
  security boundary, as in the oracle: a filter can read each file and
  start each program that the user can. A hook of `debug.sethook` runs
  after the hook of the program, so the instruction limit stays (ADR 41).
  The instruction limit also counts the steps of the long loops of the C
  functions of `string`, `table`, `lpeg` and `re`, and the work inside one
  instruction, for example a compare, a hash or a copy of a long string.
  The deadline and the cancel token stop these loops at the same checks.
  Restricted mode refuses a `string` pattern that can exceed the work
  limit. In a probe, `string.find` with the pattern
  `("a?"):rep(24) .. ("a"):rep(24) .. "b"` stopped at once in restricted
  mode. In full mode it ran for 15.3 s, below the instruction limit of
  that mode.
  The removal of Lua libraries does not restrict a host function, which
  is Rust code that Lua calls. In an oracle probe, `pandoc.pipe` started
  a process after `io`, `os`, `package` and `debug` were set to `nil`.
  So in restricted mode, each host function of the `pandoc` module that
  reads or writes a file, starts a process or uses the network must go
  through the restricted `Context` of `weavon-core`. A host function with
  no restricted form is not registered in restricted mode. This rule is
  separate from full mode, which keeps the access of the oracle.

  To verify with oracle tests:
  - A test in restricted mode for each host function with file, network
    or process access (`pandoc.pipe`, the modules `pandoc.system` and
    `pandoc.mediabag`, `pandoc.read` and `pandoc.write` with files, a
    template or a data file read): the call fails or goes through the
    restricted `Context`.
  - The link of C modules in full mode. Open question: which linker
    options export the Lua symbols in a release build on macOS, on Linux
    (the oracle build uses `-Wl,-E`; the `mlua` FAQ names `-rdynamic`) and
    on Windows. On this Mac the oracle cannot load
    an unsigned module (library validation), so the oracle behaviour is
    not probed here.
  - The instruction limit with more coroutine cases: a coroutine that
    yields across `pcall`, and a coroutine created by Rust code.
  - The fifth searcher of the oracle.
  - A build on Linux and Windows, and the WebAssembly targets.
  - Tests: the library set of full mode against the oracle; the removals
    of restricted mode; a binary chunk; a loop inside `pcall`.

## ADR 12: The CommonMark reader ports the rules of `commonmark-hs` (2026-11-10)
- **Context.** Pandoc 3.13 reads `commonmark`, `gfm` and `commonmark_x` with <!-- history -->
  the libraries `commonmark` 0.3.1, `commonmark-extensions` 0.2.7.3 and
  `commonmark-pandoc` 0.3.0.2. The first version of `weavon-commonmark` came
  from black-box tests. Five review rounds found new differences each time.
  One example: the result for `a****b***c` comes from the place of the last
  closer that found no opener. A fit to test results did not find that rule.
- **Decision.** For each rule where the reader differs from the oracle, the
  reader ports the upstream rule from the release archive of the version
  above. The first ports are: delimiter run matching (`processEm`), the path
  rule of `rebase_relative_paths` with its URI scheme list, the footnote
  definition that leaves the block tree, the start of a definition, and the
  block of attribute lines. The structure of the reader (a block tree and a
  list of inline nodes) stays.
- **Why.** The oracle result is the result of these libraries, so a port of
  a rule gives the same result for each input, not only for the inputs of a
  test matrix. A dependency is not possible: the libraries are Haskell. No
  Rust crate gives the same tree for each extension.
- **Licence.** BSD-3-Clause for each of the three packages (the `LICENSE`
  file of each release archive; the three files are equal). The text is in
  `third_party/licences/commonmark-hs.txt` and in
  `crates/weavon-commonmark/NOTICE.md`. The test files of the packages hold
  the CommonMark specification (CC-BY-SA-4.0) and are not in the repository.
- **Consequences.** Weavon maintains the ported rules and follows a new
  version of the libraries when Pandoc changes its version. Each port has
  oracle cases (`conformance/cases/commonmark/runs.toml`, `rules/r5-*`,
  `rebase/r5-*`). The rules that are not compared yet stay as they were.

## ADR 13: The HTML reader ports the `tagsoup` tokenizer (2026-11-10)

The tokenizer and tag renderer now live in [`weavon-tagsoup`](../crates/weavon-tagsoup/).

- **Context.** Pandoc reads HTML in two layers: the library `tagsoup`
  splits the input into tags, text and comments, and the reader of Pandoc
  builds the tree from that token list. The tree depends on the exact
  tokens for broken markup (an unquoted attribute, a comment that does not
  end, a character reference without `;`).
- **Decision.** `weavon-html-reader` ports the tokenizer, the tag renderer
  and the function `canonicalizeTags` of `tagsoup` 0.14.8, the version of
  the Stackage snapshot `lts-24.51` that Pandoc 3.13 builds with. It ports <!-- history -->
  two small parts of `Text.Pandoc.Builder` of `pandoc-types` 1.23.1: the
  join rules of an inline list and the grid rules of a table. The tree
  rules above the tokens are new code from oracle probes, because the
  reader of Pandoc is GPL.
- **Why.** A Rust HTML5 parser (`html5ever`) builds the tree of the HTML
  standard, which differs from the token list of `tagsoup` for each form
  of broken markup, so it cannot give the tree of Pandoc. No Rust crate
  ports `tagsoup`. The tokenizer is small (about 500 lines of Haskell), so
  a port is faster than a search for its rules with probes.
- **Licence.** BSD-3-Clause for both. The licence file of `tagsoup`
  0.14.8 was checked in the release archive from Hackage (SHA-256
  `ba7e5500d853d29f0675b90655b7fdd032a4a7eee82a56e7ee3ef9949fe93ad5`).
  The texts are in `crates/weavon-html-reader/NOTICE.md` and in
  `third_party/licences/`.
- **Consequences.** The port joins the two upstream passes into one pass,
  so that memory is linear in the number of tokens. Upstream warnings are
  not kept, because Pandoc does not show them. The character classes
  (`isAlpha`, `isAlphaNum`) use the Unicode tables of Rust, which can
  differ from GHC for a few characters. The port has a fuzz target and
  oracle-derived tests.

## ADR 14: TeX math probes take candidate command names from KaTeX 0.16.11 (2026-11-11)

- **Context.** `weavon-math` must write the exact MathML text and inline
  list of Pandoc (ADR 8). The oracle accepts many TeX commands. A
  hand-written list of command names finds only a part of them.
- **Decision.** `crates/weavon-math/tools/probe.py` reads 1,013 candidate
  command names from KaTeX 0.16.11 (`crates/weavon-math/tools/katex-names.txt`) and records
  the oracle result for each name. The tables of `src/symbols.rs` hold
  these oracle results. The parser and the two writers are our own code.
  No crate is a dependency, and no KaTeX code or symbol data is copied.
- **Why.** The output must be equal to `texmath` byte for byte. The
  permissive converters (KaTeX, Temml, `pulldown-latex`, `latex2mathml`)
  follow their own MathML rules, so their trees do not give the oracle
  text. A list of names is a larger candidate space than a hand-written
  list, and the oracle stays the judge for each name. The `unicode-math`
  table (LPPL) is not used.
- **Licence.** MIT. The text is in `third_party/licences/KaTeX.txt` and in
  `crates/weavon-math/NOTICE.md`; the row is in `THIRD_PARTY_NOTICES.md`.
- **Consequences.** A new KaTeX release needs `probe.py generate` and
  `probe.py table` again. A command that KaTeX does not know and that the
  oracle accepts is found only by a hand-written probe.

## ADR 15: Number not used

No record has the number 15. The next record after ADR 14 is ADR 16.

## ADR 16: The Lua document types are a port of `pandoc-lua-marshal` 0.3.2.1 without its GPL files (2026-11-11)

- **Context.** `pandoc-lua-marshal` 0.3.2.1 defines the Pandoc document
  types in Lua for Pandoc 3.13. The `LICENSE` file of the package is MIT. <!-- history -->
  Three of its files have the header "License: GNU GPL, version 2 or
  above": `src/Text/Pandoc/Lua/Walk.hs`, `SpliceList.hs` and `Topdown.hs`.
  They hold the tree walk of a filter. An AI coding agent printed them
  before it saw the header.
- **Decision.** `weavon-lua` ports the files of the package whose header
  is MIT or that have no header: the peekers, pushers, properties and
  constructors of `Marshal/*.hs`, among them `Marshal/Filter.hs` (the
  filter names, the field `traverse`, the lookup of a function by
  constructor name and then by type name) and `Marshal/Shared.hs` (the
  four passes of a typewise walk and the topdown dispatch). The three GPL
  files are not used. A maintainer removed the earlier `walk.rs` with
  `git rm`, unread, on 2026-11-11. The new `crates/weavon-lua/src/walk.rs`
  comes from `doc/lua-filters.md`, the two MIT files above and the oracle
  matrix, which also gives the node order,
  `crates/weavon-lua/tests/replay/walk.txt` (82 filters, 164 runs; the tool
  `crates/weavon-lua/tools/walk-matrix.py` writes it).
- **Why.** The walk is a small part of the package, and the oracle shows
  each detail of it: the order of the calls, the splice of a list, the
  effect of `false` in a topdown walk. A rewrite from observation keeps the
  crate free of GPL material.
- **Also ported (MIT, by the `LICENSE` file of each release):**
  `hslua-objectorientation` 2.5.0, `hslua-marshalling` 2.3.2,
  `hslua-core` 2.3.2.1 and `hslua-list` 1.1.4. The licence texts are in
  `third_party/licences/hslua.txt` and `crates/weavon-lua/NOTICE.md`.
- **Extension (unit 2, 2026-11-11).** `pandoc.path` is a port of
  `hslua-module-path` 1.2.0 (MIT) and of the POSIX rules of
  `System.FilePath` in `filepath` 1.5.4.0 (BSD-3-Clause). `pandoc.text` is
  a port of `hslua-module-text` 1.2.0 (MIT); `subscript`, `superscript` and
  the functions of `pandoc.utils` come from the oracle matrix
  `crates/weavon-lua/tests/replay/modules.txt` (the tool
  `crates/weavon-lua/tools/module-matrix.py` writes it). The merge of two
  inline lists and the table normalization are ports of
  `Text.Pandoc.Builder` of `pandoc-types` 1.23.1 (BSD-3-Clause), and
  `Pandoc:normalize` follows `Marshal/Pandoc.hs` (MIT). Each upstream release
  archive was verified by SHA-256 before porting. Each file header was read
  before its code. The code of Pandoc for these modules (GPL) was not
  opened.
- **Extension (2026-12-09).** `pandoc.path` also uses the Windows rules of
  `System.FilePath` in `filepath` 1.5.4.0 (BSD-3-Clause). The rules are in
  `crates/weavon-lua/src/path/rules.rs`, and the `Platform` value of
  `weavon_core::search_path` selects them. The Windows source of `filepath`
  was read. The Windows oracle table is in
  `crates/weavon-lua/tests/data/path-windows.tsv`. The code of Pandoc was not
  opened.

## ADR 17: The CSL processor is a port of `citeproc` 0.14.1.1 (2026-11-11)

[ADR 27](#adr-27-original-csl-data) updates the data requirements in this record.
In v0.2.0, `weavon_core::shared::xml_scan` and `crates/weavon-citeproc/src/xml.rs`
replaced `quick-xml` (matching ADR 10).

- **Context.** `--citeproc` must give the bytes of Pandoc 3.13, which uses <!-- history -->
  the Haskell library `citeproc` 0.14.1.1. The CSL test suite has no
  licence grant. The 60 upstream CSL locale files and `default.csl`
  are CC BY-SA 3.0.
- **Decision.** The crate `weavon-citeproc` is a port of `citeproc`
  0.14.1.1 (BSD-2-Clause), module by module. The BCP 47 tag type is a port
  of `Text/Collate/Lang.hs` of `unicode-collation` 0.1.3.7 (BSD-2-Clause).
  XML comes from `quick-xml` 0.42.0 under the rules of ADR 10; the crate
  builds its own element tree with the nesting limit and maps each XML
  error to the text of `xml-conduit`, from an oracle matrix. The original
  implementation read styles and locales at run time through `Context`
  from the data directory:
  `DATADIR/csl/locales/locales-TAG.xml` and `DATADIR/default.csl`. No
  locale and no style is in the repository (decisions D1 and D2).
- **Why.** The output of `citeproc` depends on many small rules (term
  order, locale merge order, defaults of each attribute). A port keeps
  them. `hayagriva` and `citationberg` (MIT OR Apache-2.0) implement CSL,
  but their output is not the output of `citeproc`.
- **Licence.** BSD-2-Clause for both packages; `third_party/licences/citeproc.txt`,
  `third_party/licences/unicode-collation.txt`, and
  `crates/weavon-citeproc/NOTICE.md`. The data files `tailorings` and
  `cjk` of `unicode-collation` are not used.
- **Consequences.** The original implementation needed the data package
  to supply the `en-US` locale. The gate uses small styles and locales
  written for Weavon. Tests with upstream locales read the directory
  specified by `WEAVON_CSL_DATA`.

## ADR 18: Limits for table cells and input size, and Host methods for system access (2026-11-11)

- **Context.** Three groups of crates needed shared contracts. The HTML and
  CommonMark readers each had a constant of 200,000 for the table cells
  that a span or a short row asks for, without input text for them. The
  container readers need a size limit for one input before they open it
  (ADR 9, rule 1, and ADR 10). The Lua modules `pandoc.system`,
  `pandoc.path.exists` and `pandoc.pipe` need file system, environment and
  process access, and the rules of `docs/ARCHITECTURE.md` permit system
  access only through the `Host`.
- **Decision.** `Limits` gets `max_table_cells` (default 200,000,
  restricted 20,000) and `max_input_size` (default 4 GiB, restricted
  64 MiB). The two readers use the field and the constants are deleted.
  `Host` gets 15 methods: `list_directory`, `create_directory`,
  `remove_file`, `remove_directory`, `rename`, `copy_file`, `path_kind`,
  `path_times`, `working_directory`, `set_working_directory`,
  `environment`, `set_environment_variable`, `run_process`,
  `create_temporary_directory` and `processor_time`. Paths are `&str`, the
  results are `io::Result`, and the result types `PathKind`, `PathTimes`
  and `ProcessOutput` are small and plain. Each default body returns an
  error of the kind `Unsupported`. `NativeHost` uses `std`. `PureHost`
  answers from its file map and its environment map where it can.
- **Why.** One field is one place to change a limit, and a server can
  lower it with `Limits::restricted()`. A default body for each method
  keeps each existing host correct: a host that does not know the method
  refuses it. So the `--sandbox` host of the program refuses each new
  method until a decision for the command-line program changes this.
- **Consequences.** `NativeHost` does not change the process environment,
  because `std::env::set_var` is `unsafe` in Rust 2024 and the workspace
  forbids `unsafe`. It keeps the changes in a table of the program, and
  `environment_variable`, `environment` and `run_process` apply them; the C
  function `getenv` (for example `os.getenv` of Lua) does not see them.
  `processor_time` originally had no `NativeHost` body: `std` has no processor
  clock, and a body needs a dependency or `unsafe`. In v0.2.0, `NativeHost`
  implemented `processor_time` on Unix (Linux, Android, macOS, and BSD) via
  `nix::time::clock_gettime(ClockId::CLOCK_PROCESS_CPUTIME_ID)`. On
  Windows it reads `GetProcessTimes` through `cpu-time` 1.0.0, which has
  a safe interface, so Weavon has no `unsafe` code for the clock.
  `windows-sys` 0.61.2, a dependency of `zip`, gives `GetProcessTimes`
  only as an `unsafe` function. The C
  function `clock` of Windows gives the time since the start of the
  process, not the processor time, so it is not a fallback. Other systems
  return `Unsupported`. Pandoc 3.14 permits each of
  these Lua functions under `--sandbox` (probed); a refusal in Weavon is a
  difference that needs a decision for the command-line program.

## ADR 19: `lpeg` and `re` are the unchanged LPeg 1.1.0 release (2026-11-14)

- **Context.** Pandoc 3.13 gives each Lua state the C library LPeg and its <!-- history -->
  Lua module `re`: the globals `lpeg` and `re`, `package.loaded`, and a
  fifth entry of `package.searchers` that loads both again (probed;
  `lpeg.version` is `LPeg 1.1.0`). Filters of real use call both. No Rust
  crate gives the same results and error texts, and the registration of a
  C library needs `unsafe` (`mlua::Lua::create_c_function`).
- **Decision.** The project permits a second `unsafe` call. The 13 C
  files and `re.lua` of the upstream release `lpeg-1.1.0.tar.gz` are a
  copy in `crates/weavon-lua/lpeg-1.1.0/`, with a SHA-256 test of each
  file (`sources.rs`), as the Lua sources of ADR 11. `build.rs` compiles
  the 6 C files into the Lua library, without `LPEG_DEBUG` (the reference
  gives "function only implemented in debug mode" for `lpeg.pcode`).
  `src/lpeg.rs` holds the `unsafe extern` block, the one `unsafe` call
  with its safety argument, and the installation for both modes.
  Restricted mode gets the globals `lpeg` and `re` too, because LPeg has
  no file, network or process access; `re` gets a local `require` that
  gives `lpeg`. `re.lua` is loaded as a string chunk whose name is its
  text, so its error texts have the prefix `[string "--..."]` of Pandoc.
- **Why.** The release is the code that the reference runs, so each
  pattern, capture and error text agrees (matrix groups `lpeg-match` and
  `lpeg-re-generated`, 363 probes, all equal). A port to Rust would be
  large and would differ in error texts and limits.
- **Consequences.** The VM loop of LPeg counts its steps against the
  instruction limit, as the loops of `string.find` do (ADR 11). A match
  ends for each pattern, because LPeg refuses an empty loop and a
  left-recursive rule when it compiles them; its stacks are Lua
  userdata, so the memory limit stops a large match
  (`lpeg_errors_cross_the_c_boundary_as_lua_errors`). The backtrack limit
  of LPeg is the default 400 (`MAXBACK`), changeable with
  `lpeg.setmaxstack`. A WebAssembly build has no Lua and so no LPeg.
  `build/lpeg.rs` changes copies of the LPeg files in the build folder, and
  `NOTICE.md` of the crate lists each change. The Lua garbage collector
  owns the compiled code of a pattern (ADR 41).

## ADR 20: Highlight engine keeps the `skylighting-core` port with ordered search (2026-11-10)

- **Context.** KSyntaxHighlighting is the first implementation of the KDE
  definition format. Its engine has the MIT licence. It keeps a skip offset
  for each regular expression rule on a line. It runs an unanchored search
  from the offset on the full line and stores the start of the next match
  for each rule. It clears the store when the captures of a dynamic rule
  change. `skylighting-core` is the library that Pandoc uses, and
  `weavon-highlight` ports it. It matches each rule on the rest of the
  line: `^` is the current position, and a look-behind sees nothing before
  that position. Thus an unanchored search gives other results for
  patterns with `^`, look-behind or `\b`. Also, the measured cause of the
  slow lines was different: one call of the set search computed every
  match and scanned to the end of the line.
- **Decision.** KSyntaxHighlighting was studied and not used. The crate
  keeps the port of the `skylighting-core` engine. It adds an ordered
  search inside that engine, with an exact condition for when the ordered
  search applies (`ordered_search_applies` in
  `crates/weavon-highlight/src/regex.rs`). Tests run both searches on each
  regular expression call of the samples.
- **Why.** The skip offset changes the results for some patterns, and it
  does not remove the measured cause of the slow lines.
- **Licence.** Not applicable: no code of KSyntaxHighlighting is in the
  repository.
- **Consequences.** No code is ported, so no attribution is necessary. The
  results stay equal to the oracle by construction of the port.

## ADR 21: Citation sorting ports the code of `unicode-collation` 0.1.3.7 with the DUCET of unicode.org (2026-11-22)

- **Context.** `citeproc` sorts citations and bibliographies with the
  Unicode Collation Algorithm of `unicode-collation` 0.1.3.7, with the root
  table `allkeys.txt` 13.0.0, the canonical decompositions of
  `UnicodeData.txt` 13.0.0, and tailorings for 88 languages. The code of the
  library is BSD-2-Clause. The tailorings (`data/tailorings/*`,
  `data/cjk/*`) come from the Perl module `Unicode::Collate` under the terms
  of Perl (the `unicode-collation` row in `docs/PRIOR_ART.md`).
- **Decision.** `crates/weavon-citeproc/src/collate/mod.rs` ports the code
  of `Collation.hs`, `Collator.hs`, `Normalize.hs` and `Trie.hs`.
  `crates/weavon-citeproc/tools/collation_tables.py` writes `src/collate/ducet.bin` from
  `allkeys.txt` and `UnicodeData.txt` 13.0.0 of unicode.org (SHA-256 pinned
  in the tool). Spanish (`es`), Swedish (`sv`), Danish (`da`), Norwegian Bokmål
  (`nb`), and Norwegian Nynorsk (`nn`) tailorings are implemented (verified by
  `spanish_sorts_enye_after_n` and `nordic_sorts_match_pandoc_bibliographies`
  in `crates/weavon-citeproc/src/collate/mod.rs`). Weavon uses root order for
  the remaining language-specific tailorings and excludes CJK tailoring data.
  See I-CITE-17 in `docs/ISSUES.md`.
- **Why.** The oracle normalizes and collates with the Unicode 13.0.0 data.
  A crate such as `icu_collator` uses the CLDR root order and newer Unicode
  data, which differ from the oracle in some orders, and it is a large
  dependency.
- **Licence.** BSD-2-Clause for the code (`third_party/licences/unicode-collation.txt`)
  and the Unicode License for the data (`third_party/licences/Unicode.txt`),
  both in `THIRD_PARTY_NOTICES.md` and `crates/weavon-citeproc/NOTICE.md`.
- **Consequences.** The sort order equals the oracle for each language
  without a tailoring. A later unit can build tailorings from CLDR
  `common/collation/*.xml` (Unicode License) and test each against the
  oracle.

## ADR 22: Use W3C entity mappings for DocBook

The DocBook reader uses the W3C combined XML entity set for names that
the shared HTML entity table does not cover. The derived table contains
names and their Unicode values. The W3C grant permits use, reproduction,
and creation of derivative works. See the
[W3C entity set notice](../third_party/licences/w3centities-f.txt).

## ADR 23: Use Codex symbol and emoji mappings for Typst

The Typst reader uses 2,457 mappings from `typst/codex` v0.1.1. The table
maps Typst names to Unicode characters. Codex uses the Apache-2.0 licence.
See the [upstream licence](https://github.com/typst/codex/blob/v0.1.1/LICENSE)
and the [local licence](../third_party/licences/typst-codex.txt).

## ADR 24: Original document labels and LaTeX language aliases

- **Context.** Writers need localized document labels. Readers need to
  map LaTeX language names to language tags.
- **Decision.** Embed [`terms.tsv`](../crates/weavon-data/data/terms.tsv)
  and [`babel_aliases.tsv`](../crates/weavon-data/data/babel_aliases.tsv)
  in `weavon-data`. Use linguistic knowledge and standard caption
  conventions for the labels. Use the names in the Babel and Polyglossia
  documentation for the aliases.
- **Why.** An independent table supplies default labels and permits user
  overrides. A comparison of an earlier table found 540 equal labels
  among 855 comparable pairs (63.2%). This measurement covers the earlier
  table and its sample.
- **Licence.** `MIT OR Apache-2.0`. See the
  [label provenance](../crates/weavon-data/NOTICE.md#document-labels-and-language-aliases).
- **Consequences.** For labels, the command-line program first checks
  `translations/TAG.yaml` in the data directory, then the embedded
  tables. In each source it tries the full tag, the language and script
  when the tag includes a region, then the language alone. Alias lookups
  are case-insensitive.

## ADR 25: Original Rust highlighting definitions

- **Context.** The highlighter needs syntax rules that Weavon can
  distribute under its own licence.
- **Decision.** Write definitions in the Rust
  [syntax builder](../crates/weavon-highlight/src/clean/mod.rs) from
  public language references and black-box Pandoc output. Exclude KDE
  and Skylighting definition files from the source material.
- **Why.** The builder produces the same syntax model that the existing
  tokenizer accepts. This lets Weavon use the same tokenizer for these
  rules and for the permissively licensed definitions in the crate.
- **Licence.** `MIT OR Apache-2.0` for the original Rust definitions.
- **Consequences.** Check token output against the oracle. The crate has
  132 original Rust definitions embedded in `clean-syntaxes.zlib`. With the
  62 KDE language definitions (plus the shared Alerts helper), all 194 of 194
  Pandoc 3.14 built-in languages highlight, the registry has 0 unresolved
  embedded targets, and the replay has 0 differences across 13,986 cases. The
  local licence scan found zero reportable matches in the original definition
  files against the six available index parts. A separate check against KDE
  copyleft definitions requires an index of those files.

## ADR 26: HTTP/1.1 transport with no HTTP dependency

- **Context.** Weavon needs a conversion service with Pandoc-compatible
  requests and responses.
- **Decision.** Implement HTTP/1.1 framing and transport in
  [`weavon-server`](../crates/weavon-server/) with `std::net`. The same
  request handler serves one CGI request when the program name is
  `pandoc-server.cgi` or `weavon-server.cgi`. Use
  `serde` and `serde_json` for JSON. Use Weavon's library for document
  conversion.
- **Why.** The standard library supplies the TCP transport. Weavon
  controls request framing, time limits, and the number of concurrent
  requests.
- **Licence.** `MIT OR Apache-2.0` for the server. The dependency licences
  are in the [third-party notices](../THIRD_PARTY_NOTICES.md).
- **Consequences.** Separate worker pools handle connections and
  conversions. `ServerLimits` defaults to 16 MiB for the request body
  and 32 MiB for the response body. The conversion context has a
  deadline and uses an in-memory `PureHost` for request files. Consider
  network input untrusted. Treat generated HTML as active content. See
  the [security policy](../SECURITY.md).

## ADR 27: Original CSL data

- **Context.** `--citeproc` needs a default style and locale data when
  the user has no files in the data directory.
- **Decision.** Embed the
  [Weavon Author-Date style and locale tables](../crates/weavon-data/data/csl/)
  in `weavon-data`. The tables cover 60 tags, with full citation data
  for seven locales and page labels for all 60. Use the CSL 1.0.2
  specification for term names and syntax. Use linguistic knowledge and
  bibliographic conventions for locale data. Record observed values and
  style behaviour from synthetic Pandoc runs in the
  [probe log](csl/probe-log.tsv) and
  [author-date behaviour specification](csl/author-date-behaviour.md).
- **Why.** Embedded data lets the default citation processor work
  immediately. The data directory lets users supply their own style
  and locale files.
- **Licence.** `MIT OR Apache-2.0` for the embedded data. Unicode Common
  Locale Data Repository (CLDR) data is an eligible reference under
  Unicode-3.0. The current tables record linguistic and observed sources.
  Keep upstream CC BY-SA styles and locales outside the repository.
- **Consequences.** Keep the source field on each locale table row and
  record the probes for observed values. Maintain the precedence and
  installation steps in the [citation guide](CITATIONS.md).

## ADR 28: Dual conversion modes, compat and native

- **Status.** Implemented (v0.1.0 to v0.3.0; updated to Pandoc 3.14 in v0.3.0).
- **Context.** Strict Pandoc 3.14 byte-for-byte parity reproduces long-standing
  Pandoc limitations such as lossy DOCX round-trips, limited PPTX layout
  fidelity, and source positions restricted to CommonMark. Users want both
  zero-regression drop-in parity for existing pipelines and better fidelity on
  modern workflows.
- **Decision.** Introduce `--compat=pandoc-3.14` (keeping `--compat=pandoc-3.13`
  as a compatibility alias) for strict Pandoc 3.14 compatibility and make an
  improved native mode the default when invoked as `weavon`. Invoking the
  binary through a `pandoc` symlink or `argv[0] == "pandoc"` defaults to
  compatibility mode unless the caller passes `--compat=native`.
- **Why.** Separating strict compatibility from default native behaviour lets
  Weavon guarantee zero regressions for Makefiles, Quarto, and R Markdown while
  fixing DOCX styles, comments, tracked changes, merged table cells, PPTX slide
  writing, and universal source spans across every reader.
- **Consequences.** Conformance suites that compare against the Pandoc oracle
  run with `--compat=pandoc-3.14`. Native mode gains its own round-trip,
  source-span, and linting test suites.

## ADR 29: Typed AST and in-process native filter API

- **Status.** Accepted target architecture.
- **Context.** Existing Pandoc integrations either shell out to a GPL binary or
  serialize the entire document AST to JSON over standard input and output for
  every filter. String-in and string-out bindings remove subprocess startup but
  still force users into Lua or JSON serialization to transform documents.
- **Decision.** Expose a typed AST API and in-process native filter callbacks
  across Rust (`weavon-ast` and `weavon`), Python (PyO3), JavaScript and
  TypeScript (Node N-API and WASM), and C ABI, and add support for portable
  WASM filter modules.
- **Why.** Letting callers parse, inspect, transform, and render typed AST
  nodes directly in their host language eliminates JSON pipe serialization and
  delivers the primary functional advantage of an embeddable Rust converter.
- **Consequences.** Public AST node layouts and walker hooks must stay versioned
  and panic-free across foreign-language boundaries while keeping full support
  for Pandoc JSON filters and Lua filters.
  The C ABI crate `weavon-c` may use audited `unsafe` code only at the FFI
  (foreign function interface) pointer boundary in
  `crates/weavon-c/src/lib.rs`. All other `weavon-c` code stays safe Rust.
  The WebAssembly crate `weavon-wasm` follows the same rule. Its audited
  `unsafe` code is only at the linear-memory ABI boundary in
  `crates/weavon-wasm/src/abi.rs`. The API logic in `src/api.rs` and
  `src/base64.rs` has `#![forbid(unsafe_code)]`.
- **Status in v0.1.0.** The Python package (`bindings/python`) calls the C ABI
  through `ctypes`, not PyO3. The Node package (`bindings/node`) runs the
  WASM module, not N-API. So both packages use code that the C ABI and WASM
  tests already check, and neither needs a native build step of its own.
  Both run in the process with no subprocess. Both give a typed Pandoc AST
  and a bottom-up `walk` for filters in the host language. Each error is a
  `WeavonError`, also for an AST that nests too deeply. The Node package
  contains copies of `crates/weavon-wasm/js/weavon.mjs` and `weavon.d.ts`
  as `core.mjs` and `core.d.ts`, and a test checks that each copy is the
  same as its source.

- **Status in v0.2.0.** PyO3 and Node-API modules support in-process
  document conversion and filters. Their source builds have separate Cargo
  manifests. The PyPI workflow still bundles the C ABI library, and the npm
  workflow bundles the WebAssembly module. The native CLI runs
  `--filter FILE.wasm` through `weavon-wasm-filter`. The interpreter limits
  memory, instructions, and output, and blocks host filesystem and socket access.

## ADR 30: Sandboxed Lua virtual filesystem and multi-tenant resource caps

- **Status.** Accepted target architecture.
- **Context.** Multi-tenant HTTP services, edge workers, and browser WASM tabs
  convert untrusted documents and filters. Direct host OS calls from Lua break
  browser portability and create security risks, while unbounded LaTeX macro
  expansion and filter loops can hang workers and break linear-time guarantees.
  At the same time, Quarto and R Markdown rely heavily on `lpeg`, custom Lua
  readers and writers, `pandoc.layout`, and `PANDOC_API_VERSION`.
- **Decision.** Route Lua 5.4 and `lpeg` file, media, and environment access
  (`io.open`, `io.lines`, `os`, `package`, `mediabag`) through the `Host`
  virtual filesystem with default-deny host file and network access. Enforce
  configurable Lua CPU instruction budgets, allocator memory caps, and bounded
  step limits on LaTeX macro expansion and filters.
- **Why.** Emulating `io.open` and `mediabag` over `Host` preserves Quarto and
  R Markdown compatibility while keeping browser tabs, edge workers, and
  multi-tenant servers isolated and bounded in time and memory.
- **Consequences.** `weavon-lua` must install instruction count hooks and a
  bounded custom allocator, and `weavon-latex-reader` must enforce macro
  expansion step limits with clear diagnostics rather than silent truncation.
- **Status in v0.2.0.** The native CLI and opt-in native server Lua filters
  use host-mediated access and enforce instruction and memory limits. Host
  fetch policies can check each redirect when the host supports single-hop
  requests.
- **Known limits.**
  - After a stop by the Lua deadline or the cancel token (`set_interrupt`),
    each later instruction of that Lua state fails, so the state is not
    reusable.
  - `Limits::restricted()` keeps `max_macro_expansions` at 1,000,000, the same
    value as `Limits::default()`. So `weavon-server` compat output does not
    change.
  - For a host that follows redirects internally, its caller must enforce
    the host allow list on each redirect.

## ADR 31: AST-direct embedded PDF engine and built-in media rendering

- **Status.** Accepted target architecture.
- **Context.** Converting Markdown to PDF through Pandoc requires installing a
  multi-gigabyte TeX Live distribution and external helpers such as
  `rsvg-convert`, while HTML math frequently requires client-side MathJax.
  Bare Docker images and browser WASM environments have no system fonts.
- **Decision.** Build an AST-direct embedded PDF engine in `weavon-pdf` that
  renders math, CJK and right-to-left scripts, proper line breaking, and tagged
  PDF/UA and PDF/A output by default using bundled permissive Unicode and math
  fonts. Define an explicit boundary for supported raw LaTeX in Markdown, emit
  clear diagnostics on unsupported `\usepackage` preambles and custom macros,
  and support fallback to external `--pdf-engine` backends for diagrams such as
  TikZ. Add built-in SVG rasterization and convert-time MathML and SVG math
  rendering for HTML.
- **Why.** Users get fast, accessible PDF output and self-contained HTML math
  with zero TeX Live, `rsvg-convert`, or MathJax setup, and academic authors
  never see custom LaTeX macros silently dropped.
- **Consequences.** Every bundled font must have a verified permissive licence
  recorded in `THIRD_PARTY_NOTICES.md`, and font bundles must split into
  modular features and lazy WASM chunks per ADR 32.
- **Status in v0.1.0.** The embedded engine compresses its streams with Flate.
  It embeds JPEG images without change and decodes PNG images, with a
  `/SMask` soft mask for transparency. Each PDF has a tagged structure tree
  for PDF/UA. In native mode, `--math-svg` and `math=svg` convert TeX math
  to SVG during HTML conversion. The bundled TrueType fonts are not done
  yet, so the engine still writes WinAnsi text only.

- **Status in v0.2.0.** The embedded engine embeds Unicode font subsets,
  renders math and SVG, and writes tagged PDF. It declares PDF/A-2u and
  PDF/UA-1 by default. Use font packs or supplied fonts for glyphs without
  built-in coverage. For unsupported raw LaTeX, the engine reports
  diagnostics. Use an external LaTeX engine for documents that need those
  constructs.

## ADR 32: Modular packaging, WASM chunking, and shared batch state

- **Status.** Implemented for granular Cargo features, `weavon-wasm` builds,
  and shared batch state (v0.1.0 to v0.3.0); lazy-loaded WASM chunks remain
  future work.
- **Context.** Compiling all format families (56 input and 83 output formats in
  native mode; 52 and 77 in Pandoc compat mode), syntax definitions, CSL
  locales, Lua, and bundled Unicode and math fonts monolithically exceeds a
  4 MB core gzipped browser WASM budget. In CLI batch builds across thousands
  of Markdown files, re-parsing `.bib` files, CSL styles, and templates or
  bootstrapping Lua per file erases multi-core speedups.
- **Decision.** Split format families, bundled fonts, syntax groups, and CSL
  locales into granular Cargo features and lazy-loaded WASM chunks with a 4 MB
  core gzipped WASM budget. In parallel batch, book-project, and watch modes,
  share parsed `.bib` databases, CSL styles, compiled templates, and pre-warmed
  Lua states across worker threads with content-hash incremental caching.
- **Why.** Embedders and browser users pay only for the formats and assets they
  load, while multi-file builds achieve linear multi-core scaling and instant
  incremental rebuilds.
- **Consequences.** Shared batch state must be immutable or thread-safe behind
  `Arc`, and pre-warmed Lua states must reset mutable per-document state cleanly
  between conversions.
- **Status in v0.1.0 (historical).** The `weavon-wasm` crate built a modular
  browser module with an ESM wrapper (`crates/weavon-wasm/js/weavon.mjs`), with
  core (Markdown and HTML) at about 2.05 MB gzipped and `--features pdf` at
  about 2.24 MB gzipped.
- **Status in v0.3.0.** The `pdf` feature of `weavon-wasm` turns on the PDF
  writer and the PDF reader (`weavon/reader-pdf`). `reader-pdf` stays opt-in
  outside `all-formats` of `weavon`. Current measured WASM sizes are tracked in
  [`BENCHMARKS.md`](BENCHMARKS.md).

## ADR 33: Original MIT assets and normalized archive verification

- **Status.** Implemented (v0.2.0 to v0.3.0).
- **Context.** Pandoc's reference documents (`reference.docx`, `reference.pptx`,
  `reference.odt`), `default.csl`, and some support data carry GPL or CC BY-SA
  licences, which directly conflicts with distributing a standalone
  `MIT OR Apache-2.0` binary. Meanwhile, verifying DOCX, PPTX, ODT, and EPUB
  outputs by matching Haskell's exact compressed `zlib` byte streams creates
  fragile diffs with no semantic value.
- **Decision.** Author and bundle original MIT-licensed templates,
  `reference.docx`, `reference.pptx`, `reference.odt`, and audited CSL,
  highlighting, and font data for standalone builds. Shift DOCX, PPTX, ODT, and
  EPUB verification to normalized XML and archive-entry equivalence instead of
  raw compressed `zlib` byte identity. Keep runtime `--data-dir` override
  support so `--compat=pandoc-3.14` users can load upstream assets locally when
  they need exact legacy bytes.
- **Why.** Original MIT assets eliminate runtime data gaps on standalone `-s`
  and office builds while keeping the repository 100% permissive. Normalized
  archive comparison catches every real structural, style, and content bug
  without coupling to Haskell's `zlib` compressor framing.
- **Consequences.** `weavon-harness` and `tools/` archive checks compare sorted
  archive entry manifests, normalized XML trees, and exact binary media payloads
  rather than compressed ZIP container bytes.

## ADR 34: Developer wishlist native extensions, spanned diagnostics, LLM/RAG ingestion, and semantic diff

- **Status.** Implemented (v0.1.0 to v0.3.0; `CompatMode::Pandoc3_14` in v0.3.0).
- **Context.** Two wishlist reports of 2026-11-30 collect public developer,
  academic, AI, and DocOps feedback on Pandoc from 2024 to 2026. Users do not
  ask for more formats. They ask for less glue code around the current
  formats. They write shell loops for batch conversion, wrapper scripts for
  project settings, and third-party filters for includes, cross-references,
  diagrams, and DOI citations. They get errors with no source position, noisy
  Markdown output, and no PDF input. Each new feature must keep
  `--compat=pandoc-3.14` byte-identical with Pandoc 3.14.
- **Decision.** Build each wishlist feature in native mode on two shared
  parts, one pipeline with one mode value and one source-span side table.
  The parts and the features follow.
  1. **Shared pipeline and mode.** `weavon::Pipeline` is the one conversion
     path for the command line, the server, and the language bindings. It
     takes a `CompatMode` value, `CompatMode::Pandoc3_14` or
     `CompatMode::Native`. The command line resolves the value one time,
     before it reads a defaults file. `argv[0] == "pandoc"` and
     `--compat=pandoc-3.14` (with `--compat=pandoc-3.13` as an alias) select
     compat mode. `--compat=native` overrides
     the program name (ADR 28). Readers and writers get plain options and do
     not read the mode.
  2. **Native names.** Each native-only extension has the `x_` prefix, for
     example `x_include`, `x_callouts`, `x_alerts`, `x_embeds`,
     `x_block_refs`, `x_tags`, `x_crossref`, `x_diagrams`, `x_criticmarkup`,
     and `x_mdx_safe`. Pandoc has no extension with this prefix, so a future
     Pandoc extension cannot have the same name. Native options use names
     that Pandoc does not have. The native subcommands are `init`, `build`,
     `watch`, `chunk`, `diff`, `lint`, `fmt`, `inspect`, `doctor`, `setup`,
     `completions`, `mcp`, `lsp`, `preview`, `extract`, `redact`, `git-setup`,
     `merge`, `audit`, and `server`. In compat
     mode, an `x_` name, a native option, and a native subcommand word go to
     the existing unknown-extension, unknown-option, or input-file path. Thus
     the error text and the exit code stay equal to Pandoc.
  3. **`SpanTable` and `SourceMap`.** A reader records source spans in a
     side table, `SpanTable` (`weavon_ast::source::SourceMap`), only when the
     caller calls `Context::set_track_source_spans(true)`. `weavon lint` and
     `weavon lsp` do this. The key of a span is the `NodePath` of its node:
     one child index for each level from the document root. A
     `SourceSpan` holds byte offsets into the text that the reader parsed.
     A reader records `(kind, span)` pairs in a `SpanRecorder` while it
     parses. The recorder nests the records by span containment and matches
     them to the finished tree by node kind, so later reader steps (tight
     lists, implicit figures, dropped definitions) do not break the paths.
     The `weavon-ast` types, their `PartialEq` and the Pandoc JSON form do
     not change. `SourceMap` (in `weavon-core`) maps the byte offsets of
     each `Sources` entry to a file, a line, and a column, and records the
     origin of transcluded text. Without the call, the readers record
     nothing, so the output and the speed do not change.
  4. **Structured diagnostics.** A `Diagnostic` has a stable rule code, a
     severity, a message, a primary span, optional secondary spans, a help
     text, and an optional fix. `--diagnostics=human|json|sarif` selects the
     output form. The `sarif` form is SARIF 2.1.0. Unknown options, formats,
     extensions, profile names, and template variables get a "did you mean?"
     hint from the nearest known name by edit distance. In compat mode, the
     warning text and the `--log` JSON stay equal to Pandoc.
  5. **Zero-glue command line.** Native mode finds `weavon.yaml` in the input
     folder and in each parent folder up to the folder that holds `.git`. The
     schema is a superset of the Pandoc defaults-file schema, so each
     defaults file is also a valid single-target `weavon.yaml`. The file can
     hold named profiles (`--profile NAME`). `--print-config` prints the
     effective settings and the origin of each value. `x_include` transcludes
     files with line ranges, named snippet markers, heading shift, and
     metadata merge. It reads each file through `Host`, stops at a depth
     limit, and reports a cycle as an error with the spans of the chain. A
     glob argument or a folder with `--output-dir` starts a parallel batch.
     The batch mirrors the input tree, maps file extensions, continues after
     a failed file, and prints a summary. `weavon inspect` prints the AST with
     spans, the effective extensions, and the resolved options.
     `weavon doctor` checks the environment (PDF engines, data folder, fonts,
     Lua, and the network policy).
  6. **LLM and RAG ingestion.** `--clean` writes Markdown without attributes,
     raw HTML, or empty spans and divs. `--main-content` makes the HTML reader
     keep only the main article. It scores each subtree by its text density
     and removes navigation, footers, side bars, scripts, and styles before it
     builds the AST. `--base-url` resolves relative links and image paths.
     `--to=llm-markdown` is the output format with these settings.
     `weavon chunk` writes JSONL chunks from the AST. Each chunk has its
     heading breadcrumbs (`heading_path`), a token estimate, its source span,
     and the document metadata. A chunk does not split a table or a code
     block that is below the token limit. `--emit-llms-txt` writes
     `llms.txt` and `llms-full.txt` for a batch. In native mode, standard
     input with no `-f` gets a format from content sniffing. The opt-in Cargo
     feature `reader-pdf` adds a pure-Rust reader for born-digital PDF (text,
     reading order, headings, tables, and the tag tree of a tagged PDF). The
     `PdfPageFallback` trait is a hook for an external OCR or layout engine.
     An image-only page with no hook gives the diagnostic
     `ScannedPageNeedsOcr` with the page number.
  7. **Semantic document diff.** `weavon diff OLD NEW -o OUT` reads two
     documents in any input format. Stage 1 aligns blocks by content hash and
     longest common subsequence. Stage 2 compares words inside each changed
     block. The output formats are CriticMarkup, HTML, Markdown, and DOCX
     with native OOXML `<w:ins>` and `<w:del>` redlines. `--author` and
     `--date` set the change attributes.
  8. **Obsidian and static site dialects.** `-f obsidian` is a preset of the
     Markdown reader with `x_callouts`, `x_alerts`, `x_embeds`,
     `x_block_refs`, and `x_tags`. The canonical callout in the AST is a
     `Div` with the class `callout` and the attributes `kind`, `title`, and
     `collapse`. The Rust API gives a typed `Callout` view of that `Div`, so
     JSON filters and Lua filters see normal Pandoc nodes. Native writers emit
     the callout syntax, front matter, and math delimiters of Docusaurus MDX,
     MkDocs Material, Hugo, Astro Starlight, and MyST. `x_mdx_safe` escapes
     `{`, `}`, and a `<` that does not open a component, outside code and
     math.
  9. **Cross-references, lint, and format.** `x_crossref` numbers figures,
     tables, equations, listings, and sections. The pipeline runs it before
     `citeproc`. `weavon lint` checks each input format for heading order,
     image alt text, link text, table headers, duplicate identifiers, broken
     anchors and files, unresolved citations and cross-references, and YAML
     front matter hazards. It writes the diagnostics of item 4, including
     SARIF 2.1.0. `weavon fmt` formats Markdown with minimal changes.
     `weavon fmt --check` reports files that need a change. Before it writes,
     `weavon fmt` reads its own output again and compares the AST with the
     AST of the input. It refuses to write when the two trees are not
     equivalent.
  10. **Citation lockfiles.** Citation keys with the prefixes `doi:`,
      `arxiv:`, `pmid:`, and `isbn:` name published works.
      `--resolve-citations=off|lockfile|update` selects the resolver, and
      `off` is the default. Only `update` uses the network, through the
      network capability of `Host`. It writes sorted, normalized CSL JSON to
      `weavon-citations.lock.json`. `lockfile` reads only the lockfile, makes
      no network request, and reports a key that is not in the lockfile as an
      error with its span.
  11. **Diagram code blocks.** `x_diagrams` renders code blocks with the
      classes `mermaid`, `dot`/`graphviz`, and `d2` to SVG with pure-Rust
      renderers (`crates/weavon/src/diagrams.rs`). A cache keys each result by
      a content hash of the source, the renderer version, and the options.
      Unsupported diagram classes (including `pikchr`) and unsupported Mermaid
      diagram types emit `W_DIAGRAM_UNSUPPORTED` and leave the code block
      unchanged. An external renderer runs only when the user selects it.
  12. **Bidirectional DOCX collaboration.** `x_criticmarkup` reads and writes
      CriticMarkup insertions, deletions, substitutions, highlights, and
      comments. The DOCX writer maps them to `<w:ins>`, `<w:del>`, and comment
      ranges. A range normalizer splits the overlapping comments and
      insertions that Google Docs exports, so the output is valid OOXML. The
      DOCX writer applies named table styles from `--reference-doc`. A
      highlight with a comment (`{==text==}{>>note<<}`) becomes one Word
      comment with the highlighted text as its range. The Markdown writer
      writes a Word comment as CriticMarkup when no other comment overlaps
      it. In native mode, `--docx-live-fields` writes live Word fields: a
      Zotero citation field (`ADDIN ZOTERO_ITEM CSL_CITATION`) for each
      citation, with the locator, the label, the citation mode and the CSL
      JSON of the reference; a `SEQ` field in each figure and table
      caption; and a `REF` field with `\h` for a link to a numbered figure,
      a numbered table, or a heading with the same text. The native reader
      reads Zotero and Mendeley citation fields back into citations, and
      keeps `REF`, `PAGEREF` and `SEQ` fields as `word-field` spans that the
      writer writes again. Each citation item has a `uris` array: the
      Zotero URIs that the reader keeps in the reference, or a local URI.
      The bookmark of a caption label contains the label and its `SEQ`
      field, so that a `REF` field shows the label after Word updates it.
      In a tracked change, the whole field is in the change element. With
      `x_criticmarkup`, the Markdown writer escapes literal CriticMarkup
      marks, and the reader skips escaped closers and closers in code.
      Compat mode reads citation fields with the rules of Pandoc 3.14,
      also for integer `id` values larger than 2^53.
  13. **Embedding controls and determinism.** `CancelToken` is an atomic flag
      that the pipeline checks at each `Context::check_deadline()` point.
      `ProgressSink` gets stage events (read, filter, citeproc, write) and the
      file index of a batch. With `SOURCE_DATE_EPOCH` set, native mode writes
      the same bytes for each run of PDF, EPUB, DOCX, PPTX, ODT, and HTML
      output (fixed entry order, fixed timestamps, and stable identifiers).
      `--preserve-yaml-types` keeps the source text of a YAML scalar, so
      `3.10` stays `3.10`. It is the default in native mode.
- **Why.** Most features need the same two parts. Spans and diagnostics are
  the base of config errors, includes, lint, format, inspect, diff, and
  chunking. A side table gives spans without a change to the AST types, so
  JSON filters, Lua filters, and the conformance baseline do not change. One
  mode gate at the command-line boundary keeps each compat path equal to the
  path of today. The `x_` prefix makes a name clash with Pandoc impossible.
  The rejected design adds span fields to each AST node. It changes the
  JSON form, the Lua objects, and the memory use of compat mode.
- **Licence.** The design is original. The wishlist reports used manuals,
  issue titles, forums, and third-party tool documentation. They read no
  Pandoc source. Each new data set (for example a journal abbreviation table
  or diagram fonts) needs a licence check, a [`PRIOR_ART.md`](PRIOR_ART.md)
  row, and a [`THIRD_PARTY_NOTICES.md`](../THIRD_PARTY_NOTICES.md) row before
  it enters the repository.
- **Consequences.** Each feature adds one conformance test that runs its
  trigger input with `--compat=pandoc-3.14` and checks equality with the
  oracle, and native tests for its own behaviour. `spec/baseline.json` stays
  green. Compat mode reads no file and makes no network request that Pandoc
  does not.
- **Status of item 6 in v0.1.0.** `reader-pdf` reads born-digital PDF with
  `weavon_pdf::read_pdf`. `read_pdf_with_fallback` takes a `PdfPageFallback`
  hook for a page with images and no text. With no hook, the page gives
  `W_PDF_SCANNED_PAGE_NEEDS_OCR`. A tagged PDF gives its blocks from the
  structure tree, and an untagged page gives its blocks from the layout.
  The reader treats each file as hostile. Budgets for each document bound
  the memory and the CPU work, also on the surfaces that set no deadline. A
  used budget gives `W_PDF_PAGE_TRUNCATED`. In compat mode, `-f pdf`,
  `-f PDF`, and `-f pdf+smart` give the two-line Pandoc 3.14 error on each
  surface. `docs/ISSUES.md` gets a deliberate row for the native
  subcommand words, because in native mode an input file named `lint` needs
  the form `./lint`. The features land across releases, and
  [`CHANGELOG.md`](../CHANGELOG.md) records each landed item.

## ADR 35: Compact AST nodes and small-string `Text` with `compact_str` 0.10.0 (2026-12-01)

- **Context.** In `weavon-ast`, `Inline` was 152 bytes and `Block` was 144 bytes
  on 64-bit targets because six variants on each enum carried `Attr`, `Target`,
  `Caption`, `ListAttributes`, or two `Vec`/`Text` fields inline. Almost every
  node in a document is a small variant (`Inline::Str`, `Inline::Space`,
  `Block::Para`), so `Vec<Inline>` and `Vec<Block>` spent most of their memory
  on unused enum padding and cache misses. In addition, `Text` was `String`, so
  every `Inline::Str` word token made its own heap allocation even though almost
  all word tokens fit in 24 bytes.
- **Decision.**
  1. Pin `compact_str = "=0.10.0"` (`default-features = false, features = ["std"]`)
     in the workspace dependencies, re-export `CompactString` from `weavon-ast`,
     and define `pub type Text = CompactString`.
  2. Box the six large variants of `Inline` (`Cite`, `Code`, `RawInline`, `Link`,
     `Image`, `Span`) and the six large variants of `Block` (`CodeBlock`,
     `RawBlock`, `OrderedList`, `Header`, `Figure`, `Div`), matching the
     existing `Block::Table(Box<Table>)` representation. Provide ergonomic
     constructors (`Inline::link`, `Block::header`, and the other ten) while
     keeping `Attr`, `Target`, `Caption`, `Format`, `Citation`, and `Table`
     fields unchanged.
  3. Construct `Text` directly from `&str` (`Text::new` / `Text::from`) or build
     into a `Text` buffer on reader and JSON decoder hot paths, avoiding
     `String -> Text` conversions (`CompactString::from(String)` adopts the
     existing heap allocation even for short strings).
- **Why.** Boxing the six large variants shrinks `Inline` from 152 bytes to 32
  bytes and `Block` from 144 bytes to 32 bytes on 64-bit targets. `CompactString`
  is 24 bytes and stores strings up to 24 bytes inline without a heap
  allocation, keeping `Inline::Str(Text)` at 32 bytes and eliminating the vast
  majority of per-word heap allocations during parsing and JSON decoding.
  `compact_str` 0.10.0 is mature, widely audited, MIT-licensed, and requires no
  `unsafe` code in the Weavon workspace.
- **Licence.** MIT. The full upstream licence text is in
  [`third_party/licences/compact_str.txt`](../third_party/licences/compact_str.txt)
  and recorded in [`THIRD_PARTY_NOTICES.md`](../THIRD_PARTY_NOTICES.md) and
  [`crates/weavon-ast/NOTICE.md`](../crates/weavon-ast/NOTICE.md).
- **Consequences.** `weavon-ast/src/type_tests.rs` asserts the 64-bit sizes
  (`size_of::<Inline>() == 32`, `size_of::<Block>() == 32`,
  `size_of::<Text>() == 24`) and verifies inline storage for short strings. The
  Pandoc JSON wire format and public struct field layouts do not change. Because
  `Block` is now 32 bytes, `Callout::try_from_block` no longer triggers
  `clippy::result_large_err`, removing the target-dependent lint expectation.

## ADR 36: Hot and cold split crates

- **Status.** Accepted for v0.3.0 (2026-12-06, commit `79171ef`). The
  decision is temporary, and we plan to reverse it.
- **Context.** The `dist` profile compiles most crates at `opt-level = "z"`,
  which gives the smallest code. The conversion hot paths need
  `opt-level = "s"` or higher to stay fast. Stable Rust sets the optimization
  level for a whole crate. It cannot set it for one function, because the
  attributes `#[optimize(size)]` and `#[optimize(speed)]` are not stable yet.
  Some crates mix hot code and cold code. For example, `weavon-commonmark`
  holds the inline parser and also rarely used metadata and path code. At
  `"s"`, the cold code costs size. At `"z"`, the hot code costs speed.
- **Decision.** Move the hot code or the cold code of a mixed crate into a
  separate internal crate, and give each crate the level that fits its code.
  1. Eight `*-core` crates hold hot code and compile at `opt-level = "s"`.
     They are `weavon-ast-core`, `weavon-layout-core`,
     `weavon-highlight-core`, `weavon-html-core`, `weavon-latex-core`,
     `weavon-latex-reader-core`, `weavon-markdown-core`, and
     `weavon-tagsoup-core`.
  2. Two `*-cold` crates hold cold code and compile at `opt-level = "z"`.
     They are `weavon-commonmark-cold` and `weavon-html-reader-cold`. Their
     parent crates, `weavon-commonmark` and `weavon-html-reader`, stay at
     `opt-level = "s"`.
  3. The `[profile.dist.package.*]` tables of the root `Cargo.toml` set the
     levels.
  4. The workspace pins each split crate with an exact version requirement,
     for example `version = "=0.3.0"`. A parent crate and its split crate are
     always released together, so a crates.io install cannot mix versions.
  5. The crate descriptions say "internal crate of Weavon; no semver
     stability guarantee". Other projects must not depend on them.
- **Consequences.** The split saved about 710 KB of stripped binary size and
  kept the speed of the hot paths. Together with other size work, the
  stripped macOS ARM64 binary went from 9.26 MB in v0.2.0 to 9.00 MB. The
  workspace has 61 crates instead of 51, and a release publishes 10 more
  crates to crates.io. A function can need to move between a parent crate
  and its split crate when its use changes. Some items are `pub` only so
  that the parent crate can call them.
- **Plan to reverse.** When Rust stabilizes `#[optimize(size)]` and
  `#[optimize(speed)]`, move the code of each split crate back into its
  parent crate. Mark the hot functions with `#[optimize(speed)]` or the cold
  functions with `#[optimize(size)]`. Then remove the split crates from the
  workspace, from the root `Cargo.toml`, and from the `dist` profile tables.
  Measure the binary size and the benchmarks before and after the change.
  Keep the old crate names on crates.io unchanged, and stop publishing new
  versions of them.

## ADR 37: Fixed output script literals (decision D7)

- **Status.** Accepted before v0.1.0 as decision D7. This record replaces the
  entry in the removed file `PROGRESS.md`.
- **Context.** Byte-identical HTML output needs some fixed byte sequences. One
  example is the loader script that `--katex` writes. The oracle defines these
  bytes, so Weavon cannot use different text.
- **Decision.** The source can hold these sequences as documented literals.
  Stored conformance results check the sequences by digest and do not hold
  the script text.
- **Consequences.** `crates/weavon-html/src/digests.rs` names the one
  permitted place of a marker. Row I-HTML-36 of [`ISSUES.md`](ISSUES.md)
  records the scope.

## ADR 38: Own CFF subsetter in `weavon-font` (2026-12-08)

- **Context.** The embedded PDF engine embedded each font with CFF outlines
  whole, with the warning `W_PDF_FONT_NOT_SUBSET`. A short Chinese, Japanese
  or Korean document with Noto Sans CJK or Hiragino gave a PDF of 5 to 18 MB.
  The engine needs subsets of name-keyed CFF, CID-keyed CFF and `CFF2`
  fonts, also from `.ttc` and `.otc` collections.
- **Candidates studied.** Each crate has the licence file named in
  [`PRIOR_ART.md`](PRIOR_ART.md). The size is the growth of the stripped
  release binary (`cargo build --locked --profile dist -p weavon-cli --bin
  weavon`, then `tools/measure/size_ledger.py`) over `main` at `039c930`
  (9,014,784 bytes).

  | Option | Growth | Covers |
  | --- | --- | --- |
  | Own code (`crates/weavon-font/src/cff/`) | +16,416 B | CFF, CID-keyed CFF, `CFF2` at its default instance |
  | `subsetter` 0.2.6, no features | +32,896 B | CFF and CID-keyed CFF; no `CFF2` |
  | `subsetter` 0.2.6, feature `variable-fonts` | +279,312 B | `CFF2` becomes TrueType outlines through `skrifa` |
  | `allsorts` 0.17.0 | +476,160 B | CFF, CID-keyed CFF, `CFF2` to CFF |

  `skrifa` 0.42.1 reads and draws outlines but does not write fonts.
  `write-fonts` 0.48.1 has no CFF writer. `ttf-parser` 0.25.1 reads outlines
  only.
- **Decision.** Weavon has its own CFF subsetter. It reads CFF and `CFF2`,
  runs each kept charstring through a Type 2 interpreter, and writes one
  CID-keyed CFF table with the character collection `Adobe-Identity-0`:
  - Subroutines are flattened into each charstring. The output has no
    global or local subroutines.
  - A name-keyed font becomes CID-keyed with one Font DICT. A CID-keyed font
    keeps the Font DICTs of the kept glyphs, with a new FDSelect.
  - A `CFF2` font becomes a CFF font at its default instance. PDF readers do
    not read `CFF2` font programs, so the PDF needs CFF.
  - `seac` accented glyphs become one outline.
  - Each charstring states the `hmtx` advance, so the font program and the
    `/W` array of the PDF agree (PDF/A).
  - A font in an OpenType file without a `FontMatrix` has the scale
    1/unitsPerEm, but a bare CFF table without one has 1/1000. So the
    output Top DICT states [1/unitsPerEm 0 0 1/unitsPerEm 0 0] when
    unitsPerEm is not 1000, and each Font DICT then states its own matrix,
    as the two matrices multiply.
  The PDF embeds the table as `/FontFile3 /Subtype /CIDFontType0C`. Each
  used CFF face has one of three states:
  - The subset is correct: the PDF embeds the subset.
  - The subset is too large for the CFF format, and the face is valid: the
    PDF embeds the whole face, with `W_PDF_FONT_NOT_SUBSET`.
  - The subsetter refuses the used glyphs: the writer gives
    `W_PDF_FONT_DAMAGED` with the font and the cause, removes the face and
    lays out the document again, so the text uses the next face of its
    fallback chain. A damaged font never goes into the PDF.
- **Why.** The own code is the smallest option that covers `CFF2`, and it
  gives CFF output, which every PDF reader reads. The `subsetter` option
  for `CFF2` adds 17 times more bytes and changes the outline format.
  `allsorts` adds 29 times more bytes, as it also brings its shaping and
  WOFF code. The own code is 2,322 lines, with its unit tests.
- **Licence.** No code is copied. The design follows Adobe Technical Notes
  5176 (CFF) and 5177 (Type 2 charstrings) and the OpenType `CFF2`
  specification. The tests use `ttf-parser` 0.25.1 (MIT OR Apache-2.0) as an
  independent outline reader; it is a dev-dependency and is not in the
  binary. The test fonts are renamed subsets of Noto Sans CJK and STIX Two
  Text (OFL-1.1), with the licence in `conformance/fixtures/fonts/`.
- **Consequences.** The input is untrusted. The interpreter limits the
  subroutine depth to 10, the operand stack to 48 (CFF) or 513 (`CFF2`), the
  work for one glyph to 262,144 steps and one output charstring to 65,535
  bytes. It checks each INDEX size before it allocates. The fuzz target
  `cff_subset` covers the parser. A short CJK document now gives a PDF of 16
  to 22 KB.

## ADR 39: Who can change a trusted program (2026-12-10)

- **Context.** `weavon trust` records the hash of each JSON filter and
  `pdf-engine` program of a project, and Weavon checks the hash directly
  before each start. The system starts the program from its path, so a
  person who can write the program or a folder of its path can replace the
  program after that check.
- **Decision.** `weavon trust` and each start of a program with a recorded
  hash apply one rule to each entry that the system visits to open the
  program: each folder from the root, each symbolic link, and each entry of
  its target. The rule is a table of checks in
  `crates/weavon-cli/src/native/trust/rule.rs`, and the first check that
  fails names the entry and the cause.
  - Unix: the owner is the user, root, or a member of an administrator
    group (`admin` on macOS; `sudo`, `wheel`, `admin` on Linux). Other
    users cannot write the entry, except in a folder with the sticky bit. A
    group can write the entry only when it is an administrator group or the
    private group of the user, which the system proves from its local
    account files. An ACL gives write access only to these accounts. On
    Linux the check reads the POSIX ACL and the NFSv4 ACL
    (`system.nfs4_acl`). A macOS volume that ignores owners passes only
    when the Mac has no other login account and no directory binding. A
    network volume fails, because only the server knows its access rules:
    an SMB or CIFS mount on Linux, and each volume without the `MNT_LOCAL`
    flag on macOS.
  - Windows: the owner and each account with a right that can replace the
    entry is the user, `SYSTEM`, `Administrators`, or `TrustedInstaller`.
    On a folder, the rights to add a file or a folder do not count, because
    the root of a drive gives them to `Authenticated Users`. The folder
    that holds the program is the exception: Windows loads a library from
    it before the folders of the system, so the right to add a file counts
    there. The check walks the path one entry at a time and follows each
    symbolic link and junction, as on Unix. A link has the rights of a file
    and of a folder. An entry with a NULL DACL fails.
  The facts come through `Host::entry_access` and `Host::accounts`, so a
  sandboxed or embedded host refuses the check and no program starts.
- **Candidates studied.** For the ACL of a file: `exacl` 0.13.0 (MIT) reads
  macOS and Linux ACLs through the C library. On Linux it links `libacl`,
  which the musl build and the container image do not have. `nix` 0.31.3,
  already in the tree, has no extended attribute call. `rustix` 1.1.6 reads
  the extended attribute `system.posix_acl_access` through the system call,
  with no C library. The facts of the Windows ACL come from the .NET
  security classes in a Windows PowerShell session, which each Windows
  system has. The session calls no cmdlet of a module, so it loads no
  module for a path with no link. `GetAccessControl` reads the target of a
  link, so for a link the PowerShell session compiles a small C# class
  with `Add-Type` that opens the link itself with
  `FILE_FLAG_OPEN_REPARSE_POINT` and reads its security by the handle. The
  class compiles only when a path has a link. A direct call of the
  Win32 security functions from Rust needs `unsafe`. `windows-permissions` 0.2.4
  (MIT) has a safe interface for them, but it panics on some results of the
  system (`expect` in `Acl::len`, `Acl::get_ace` and `Acl::revision_level`),
  and its last release is from 2021.
- **Why.** `exacl` on macOS and `rustix` on Linux give each fact through a
  safe interface, so the workspace keeps `#![forbid(unsafe_code)]`. The
  Linux format of the extended attribute is small and stable (version 2,
  8-byte entries), and its parser has a unit test.
- **Licence.** `exacl` is MIT and brings `uuid` (Apache-2.0 OR MIT) on
  macOS. `rustix` and `linux-raw-sys` are Apache-2.0 WITH LLVM-exception OR
  Apache-2.0 OR MIT; Weavon uses them under MIT. No code is copied.
- **Consequences.** A program on the `PATH` that Weavon trusts by its name
  has no recorded hash, and the rule does not apply to it. A file system
  with no ACL support gives no ACL entries. On Windows, one PowerShell
  process serves each check of one run of Weavon. It reads one line of
  paths for each check, and it stops when Weavon closes its input. The
  check `trust-check-cost` of the Windows platform job prints the start
  time of PowerShell and the cost of one check.

## ADR 40: A memory limit for each conversion with a counting allocator (2026-12-10)

- **Context.** A small input can make a reader or a writer build a large
  document tree, so the input limits alone do not bound the memory of one
  conversion. `weavon mcp` and `weavon server` convert documents of other
  parties, so one request must not take the memory of the machine, and the
  server must keep running when one conversion stops.
- **Decision.**
  1. The crate `weavon-alloc` (`crates/weavon-alloc/src/lib.rs`) is the
     global allocator of the `weavon` program
     (`crates/weavon-cli/src/memory.rs`). It gives each request to the
     system allocator. Before the first limit it does one relaxed atomic
     load for each request and counts nothing. After the first limit it
     counts the bytes that were allocated and not released since that
     limit, with a compare-and-swap loop, and it refuses a request that
     takes the count above the ceiling. A child of a command-line
     conversion starts the count when it starts, so the heap from before
     the limit, for example a large settings file, also counts. A worker
     starts the count before it reads its settings and its first job.
  2. A conversion for a different party runs in a child process of the
     same program (`weavon __weavon-worker KIND LIMIT`,
     `crates/weavon-server/src/worker.rs`). Jobs and replies go on a
     loopback connection that the child opens with a one-time key from its
     parent. The child sends the version of the program after the key, and
     the parent refuses a child of a different version. The standard input
     and output of the child are empty, so a filter, a script or a library
     that writes to them cannot reach a reply.
  3. A watcher thread in the child reads the count during a job. Above
     the limit it writes a mark to standard error and ends the child with
     exit code 251, the code of a Pandoc heap stop. The parent reads exit
     code 251 as a memory stop only after the mark, so a filter that exits
     with 251 keeps its own exit code. The watcher does not allocate.
  4. The ceiling of the allocator is two times the limit. It refuses an
     allocation that is faster than the watcher, and the child aborts. The
     parent gives the same error for the mark and for the abort.
  5. The limit is 32 times the input limit, or the value of `--max-memory`.
- **Why.** A limit in the server process stops the whole process, because
  an allocation failure aborts a Rust program. The memory limits of the
  operating system do not work on macOS (`RLIMIT_AS`, `RLIMIT_DATA` and
  `RLIMIT_RSS` give `EINVAL`). A counting allocator needs
  `unsafe impl GlobalAlloc`. `weavon-alloc` keeps that code in one small
  file with a `SAFETY` comment on each `unsafe` block, and each method only
  gives its layout and pointer to the system allocator without a change.
- **Rejected option.** The crate `cap` 0.1.2 is a counting allocator, and
  the first version of this record used it. It counts each allocation with
  two atomic writes also when no limit is set, and when it refuses a
  request on one thread, an allocation on a second thread can pass its
  ceiling.
- **Licence.** `weavon-alloc` is code of this repository under MIT OR
  Apache-2.0. No code is copied.
- **Consequences.** The tests of `weavon-alloc` prove that threads that
  race for the last bytes never take the count above the ceiling.
  `crates/weavon-cli/tests/memory_bound.rs` proves the exit of the watcher
  for a growing `Vec`, the abort above the ceiling, and that no
  allocation passes the ceiling while a second thread is refused. The C
  ABI, the bindings and the WebAssembly module do not link `weavon-cli`.
  They keep the cooperative limits of `Limits`.
- **Cost.** With no limit, a `dist` build of `weavon` runs 0.5% to 4.4%
  more instructions than the same build with the system allocator, in 15
  pairs of 6 conversions on macOS. An allocator that only calls the system
  allocator costs −0.3% to 1.3%, and an allocator with the whole count
  inlined costs 0.5% to 3.8%. So the cost comes from the test of the limit
  at each allocation, and only a small part from the call. The link step
  of a `dist` build needs more memory with a custom allocator. The two
  such builds that finished needed 28 MB and 41 MB more.

## ADR 41: What Weavon promises about Lua code (2026-12-10)

- **Context.** Weavon runs Lua filters, readers and writers in three
  modes. A review found ways for a script to corrupt the memory of the
  process: through internal values of Weavon, through the compiled code of
  an LPeg pattern, and through a Lua state that the pool used again. Guards
  on the `debug` library of full mode stopped some of these ways and
  changed the results of Pandoc for each other script.
- **Decision.** Weavon has two levels for a Lua script.
  - `Mode::Sandboxed` and `Mode::Restricted` are the promise modes. They
    serve native `--sandbox`, `weavon server`, and a library caller that
    selects one of them. A script cannot leave the sandbox and cannot
    corrupt memory. These modes have no `debug` library, no
    `package.loadlib`, no binary chunk and no open metatable of a userdata.
    Each document gets a new Lua state.
  - In `Mode::Full` a script has the access of Weavon itself, as in Pandoc
    3.14. Full mode serves the command line, a `weavon.yaml` after
    `weavon trust`, the user data folder, and `--sandbox` in compat mode.
    Weavon makes no promise
    against a script in this mode. The `debug` library is that of Lua, with
    one change. `debug.setupvalue` on a C function gives a Lua error for an
    upvalue that exists (I-LUA-36). The hook of the program stays when a
    script sets a hook, so the limits hold under a debugger.
  - Corrections at the cause, in each mode:
    1. The Lua garbage collector owns the compiled code of an LPeg pattern.
       The code is a userdata in user value 2 of the pattern, with a private
       metatable. A pattern has no finalizer.
    2. An internal userdata of Weavon has a metatable with
       `__metatable = false`, and its finalizer works only when the garbage
       collector calls it.
    3. The hook chain reads its record again after each call into Lua.
    4. In the promise modes, the C code of Lua refuses a finalizer for a
       table. The file metatable of the sandbox is the one exception.
  - The pool of Lua states serves only full mode. Each document runs the
    script again. The reset after a document restores the default input
    and output, closes the files of the document, restores each category
    of the locale, gives a new random seed, restores the garbage collector
    settings, and removes the registry keys of the document. The pool drops
    the state in place of a reset when one of these events occurred:
    - a call of a `debug` function other than `traceback`, or of
      `getinfo` with the option `f`, because these functions reach values
      that the reset cannot see;
    - a change of the hook of the program;
    - a call of `os.setlocale` with a locale;
    - a locale that is not the locale of the start at the end of the
      reset, for example after a finalizer;
    - an error of the document.
- **Why.** A guard covers only the C objects that it names. One form of
  the LPeg fault needs no `debug` library, and other forms use a slot of a
  Lua frame or an upvalue of a Lua closure. Rejected options:
  - One more guard on `debug` for each fault. It leaves the faults that
    need no `debug` library.
  - A closed allow list for `debug`. It breaks the filter debugger that the
    Pandoc manual names, and each tool that reads upvalues. Full mode stays
    open through `package.loadlib` in any case.
  - A rule in the C code of Lua that hides C frames and internal objects.
    The set of internal objects is open, because the prelude and the pool
    keep tables in upvalues of Lua closures.
  - A child process for each script. It is too slow for `weavon build` and
    for nested filter calls.
  - A `__metatable` field on the pattern type as the only LPeg correction.
    A collected pattern can come back through a table with weak keys.
  - A pool in the promise modes. Its reset is a list of things to undo,
    and a new state for each document needs no list.
- **Consequences.** Tests: `crates/weavon-lua/src/tests/promise.rs` for
  the promise modes, `tests/lpeg.rs` and `tests/debug.rs` for each mode,
  and `tests/pool.rs` for the pool. A change to the C code of `weavon-lua`
  or to a patch of its `build.rs` needs a run of the crate tests with the
  C address sanitizer. On macOS, set
  `CFLAGS_aarch64_apple_darwin="-fsanitize=address"`, give `RUSTFLAGS` and
  `RUSTDOCFLAGS` the link arguments `-fsanitize=address`, the path of
  `libclang_rt.asan_osx_dynamic.dylib` and an rpath to its folder, set
  `RUST_MIN_STACK=67108864`, and run
  `cargo test --target aarch64-apple-darwin -p weavon-lua`. The `--target`
  option keeps the runtime out of build scripts and procedural macros.

## ADR 42: Art and progress on the terminal of the native program (2026-12-11)

- **Context.** The native program greets a person who runs `weavon` with
  no arguments, and it draws the progress of a long conversion, `build`,
  `watch` and `setup --fonts`. Pipes, files, scripts and compat mode must
  get the same bytes as before.
- **Decision.**
  - One module, `crates/weavon-cli/src/terminal.rs`, decides what each
    stream can show: plain bytes, styles, still art, or motion. A pipe,
    `NO_COLOR`, `TERM=dumb`, `CI`, `WEAVON_MOTION=off` and a locale without
    UTF-8 turn the art off. Compat mode never draws.
  - A drawing writes only printable text, carriage returns, line feeds,
    cursor up, line erase, erase below, bold, faint and the colours of the
    mark. It never reads input, never changes a terminal mode, never hides
    the cursor, never sets a background colour, and catches no signal. An
    interrupt leaves the last frame as ordinary text.
  - Only the mark has colours, and it takes them from the environment only.
    `COLORTERM` and `TERM` tell whether the terminal shows 24-bit, indexed
    or theme colours, and `COLORFGBG` tells whether the background is dark
    or light. A dark background gets the Iris colours and a light background
    gets the Apricot colours. `WEAVON_THEME=iris` or `WEAVON_THEME=apricot`
    chooses the colours, and another value has no effect. Iris on a light
    background and Apricot on a dark background take a variant of their
    colours for that background. With no choice and an unknown background,
    or with theme colours only, the paper keeps the colour of the text and
    the accents take the magenta of the theme. The program never asks the
    terminal for its colours, because the answer comes on the input of the
    terminal. The text, the spinner, the bar and the diagnostics keep the
    colours of the terminal.
  - `rustix` 1.1.6 gives the size of the terminal on Unix through the safe
    function `termios::tcgetwinsize`. The tree has no safe size call on
    Windows, so Windows Terminal gets still art and no motion, and an
    older console gets no art.
  - `weavon::set_stream_writer` sends the writes of `NativeHost` to the
    standard streams through the drawing, so that a warning or the standard
    error of a child process never breaks a frame. With no writer,
    `NativeHost` writes the same bytes as before.
  - A Lua script can write to the terminal itself, and a person can type
    the input of a conversion on the terminal. A conversion with a Lua
    script, or one that reads standard input from a terminal, draws
    nothing.
  - The child of `--max-memory` sends the stages of its conversion to the
    parent as marked lines only when the parent draws.
  - The first greeting makes the empty file `weavon/welcomed` in the state
    folder with an exclusive create. Later runs show a still greeting with
    no wait.
- **Why.** A wrapper of the `Host` trait in the program would have to
  forward each method. Most methods have a default body, so a missed
  method would fail with no error. A process-wide signal mask stays across
  `exec` in a child that `system` or `popen` starts, so a filter could
  ignore an interrupt.
- **Licence.** `rustix` as in ADR 39. No code is copied.
- **Consequences.** `crates/weavon-cli/tests/terminal_art.rs` runs the
  program on a pseudo terminal and replays its bytes on a screen model.
  A terminal that does not wrap a long row again after it gets narrower
  can show a damaged frame during a resize.

## ADR 43: Open fonts with the widths of the Office fonts (2026-12-11)

- **Context.** A Word file names fonts such as Calibri and Cambria. A
  machine without Office does not have them, so the PDF of the file uses
  other fonts and breaks its lines at other places than Word.
- **Decision.** `weavon setup --fonts office` installs open fonts whose
  projects state the widths of an Office font: Carlito (Calibri), Caladea
  1.002 (Cambria), Liberation Sans, Serif and Mono (Arial, Times New Roman,
  Courier New), Gelasio (Georgia) and Selawik (Segoe UI). Each file is
  pinned by URL and SHA-256. Liberation and Selawik exist only as release
  archives, so the installer reads one file from a `.tar.gz` or `.zip`
  archive, and follows one redirect from `github.com` to the release file
  host of GitHub. A Word to PDF conversion uses the Regular and Bold faces
  of the open font of the body font as `mainfont` when they are installed.
  A matching open font causes no warning. Other substitutions give
  `W_FONT_SUBSTITUTED`. If the page count differs from the value in
  `docProps/app.xml`, Weavon gives `W_PAGE_COUNT_DRIFT` as information.
  Aptos has no entry.
- **Rejected options.** The compatifont, Intos and open-metric-fonts
  projects have equal widths for more fonts, but two of them copy layout
  values from the Microsoft font files, so Weavon only measures them
  (`tools/fonts/README.md`). Caladea 1.001 has other widths than Cambria.
- **Consequences.** `tools/fonts/README.md` gives the measured widths of
  each pair. Only Liberation is equal to its Office font on each test
  string in each face.

## ADR 44: The boundary token of `--envelope` comes from `getrandom` (2026-12-15)

- **Context.** A document must not be able to guess the boundary token of
  `--envelope`. `NativeHost::random_bytes` reads `/dev/urandom` on Unix,
  but it uses the hash seed of the standard library when the read fails,
  and it always uses that seed on Windows. `Host::random_bytes` gives no
  error, so it cannot stop the command when the system has no random bytes.
- **Decision.** `weavon-cli` fills the token with `getrandom::fill` of
  `getrandom` 0.4.3, which reads the random number generator of the
  operating system on each platform. When `getrandom::fill` gives an
  error, the command stops with exit code 1 and writes no output.
  `weavon-core` and the `Host` trait do not change.
- **Why.** `Cargo.lock` already has `getrandom` 0.4.3 through `zip`.
  `getrandom::fill` is a safe function, so the token needs no `unsafe`
  code. A fallible method on `Host` would change a public trait, and a
  dependency of `weavon-core` would also reach the WebAssembly build.
- **Licence.** MIT OR Apache-2.0, used under MIT. No code is copied.
  `cargo-about` puts the licence text in `THIRD_PARTY_LICENSES.html` of
  each release archive.
- **Consequences.** A platform that `getrandom` does not support cannot
  build `weavon-cli`.

## ADR 45: `NativeHost::random_bytes` comes from `getrandom` (2026-12-16)

- **Context.** `weavon-server` makes the session ids of its MCP transport
  from `NativeHost::random_bytes`. On Windows, and on Unix when
  `/dev/urandom` does not open, the method used the hash seed of the
  standard library, which is not a random number generator for secrets.
- **Decision.** `NativeHost::random_bytes` fills its bytes with
  `getrandom::fill` of `getrandom` 0.4.3, the version of ADR 44. When
  `getrandom::fill` gives an error, the method panics, because
  `Host::random_bytes` has no error result. `weavon-core` depends on
  `getrandom` only on Unix and Windows. On `wasm32-unknown-unknown`,
  `getrandom` needs a JavaScript host, which a plugin module does not
  have, so there and on each other target the method panics for a
  request of one or more bytes. No WebAssembly build of Weavon calls the
  method. The `Host` trait does not change.
- **Why.** ADR 44 already ships `getrandom` in each release binary. A
  fallible method on `Host` would change a public trait. Weak bytes in
  place of an error would let a client guess a session id.
- **Licence.** MIT OR Apache-2.0, used under MIT, as in ADR 44. No code is
  copied.
- **Consequences.** `NativeHost::random_bytes` gives random bytes only on
  Unix and Windows.
