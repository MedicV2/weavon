# Prior art and reuse

Weavon does not have to build each part from zero. Much of what Weavon needs
exists in open source. This file is the record of that material: what Weavon
uses now, and what a contributor can study or use next.

## The rule

The project adopted this rule on 2026-11-10. It applies to each change.

1. **Study first.** Before you write a subsystem, look for open-source code
   that does the same work. Build on it where that is faster or more reliable.
2. **Record before reuse.** Before you reuse anything, add a row to this file
   and write a short decision record in [`ADR.md`](ADR.md) that says why you
   chose it.
3. **Check the licence.** The repository is public, and its licence is
   `MIT OR Apache-2.0`. The licence of the material must be compatible with
   that. Keep the attribution in [`THIRD_PARTY_NOTICES.md`](../THIRD_PARTY_NOTICES.md)
   and the full licence text in `third_party/licences/`.
4. **Depend, do not copy.** Prefer a dependency on a pinned upstream release
   (an exact version in `Cargo.toml` and `Cargo.lock`) to a copy of the code.
5. **Fork or vendor only for a change.** Copy code into the repository only
   when Weavon must change it. Keep the changes small, describe them in the
   decision record and in the `NOTICE.md` of the crate, and cover them with
   Weavon tests.
6. **Same quality bar.** Reused code must pass the same merge gate as new
   code; see [`CONTRIBUTING.md`](CONTRIBUTING.md#quality-bar-and-merge-gate).

Licences that are compatible: MIT, Apache-2.0, BSD-2-Clause, BSD-3-Clause,
ISC, Zlib, Unicode-3.0, CC0-1.0, Unlicense. Check each other licence with
`docs/DATA_FILES_LICENCES.md` and record the result here.

Material that Weavon cannot reuse:

- **Pandoc itself** (GPL-2.0-or-later): its Haskell source, its tests and its
  data files without a permissive option. Pandoc stays the oracle: a
  black box that only tests run. Weavon never calls it.
- **`texmath`** (GPL-2), the TeX math library of Pandoc.
- **`pandoc-lua-engine`, `pandoc-server`, `skylighting`** (the package with
  all syntax definitions; GPL-2.0-or-later). `skylighting-core` is
  BSD-3-Clause and is permitted.
- **`pandoc-lua-marshal` 0.3.2.1: the files `src/Text/Pandoc/Lua/Walk.hs`,
  `SpliceList.hs` and `Topdown.hs`.** Each one has the header "License: GNU
  GPL, version 2 or above", although the `LICENSE` file of the package is
  MIT. The other files of the package have an MIT header or no header and
  are permitted (ADR 16).
- Each file with a copyleft licence or with no licence grant
  (`docs/DATA_FILES_LICENCES.md`, decisions D1 to D4).
- **Document tools whose code and tables Weavon never copies.** These are
  MuPDF and PyMuPDF (AGPL-3.0), Ghostscript (AGPL-3.0, "GPL Ghostscript"),
  LibreOffice (MPL-2.0, with GPL-3.0 on its repository), Calibre (GPL-3.0),
  `hwp2md` (`hephaex/hwp2md`, GPL-3.0), Ultralytics YOLO (AGPL-3.0), MinerU
  (Apache-2.0 with extra commercial terms) and Marker (code Apache-2.0, model
  weights under a changed OpenRAIL-M licence), with their licences on
  2026-12-11. The gate check `clean-spec`
  (`python3 -I tools/measure/licence_scan.py clean-spec`) fails on a file with
  the licence header of one of these projects or with a copyleft licence
  header. A copy without its header needs the content scan of a maintainer.

One fact makes reuse harder than in most projects: the output of Weavon must
be byte-identical to the output of Pandoc. A general-purpose library for the
same format (for example another CommonMark parser) gives a different tree
for edge cases. So the best sources are the libraries that Pandoc itself is
built from, where their licence permits a port, and Rust crates for the
infrastructure below the format rules (archives, XML, compression, Unicode
data, Lua, network).

## Material in use

"Port" means that Weavon translated the upstream code to Rust. "Data"
means tables or files. "Observed" means that no upstream code or data is in
the repository; the behaviour was found with the oracle.

| Material | Upstream and version | Licence | Use | Where | Decision |
| --- | --- | --- | --- | --- | --- |
| Document model: type names and JSON form | `pandoc-types` 1.23.1.2 | BSD-3-Clause | Reimplemented from its documented interface | `crates/weavon-ast`, `crates/weavon-ast-core` | ADR 2 |
| Layout engine | `doclayout` 0.6 | BSD-3-Clause | Port | `crates/weavon-layout`, `crates/weavon-layout-core` | ADR 3 |
| Template language | `doctemplates` 0.11.1 | BSD-3-Clause | Port | `crates/weavon-templates` | ADR 4 |
| Error texts of the template parser | `parsec` 3.1.17.0 | BSD-2-Clause | Port of the error-merge rules | `crates/weavon-templates/src/parsec.rs` | ADR 4 |
| Default templates and the dzslides template | Pandoc 3.13 `data/templates`, `data/dzslides` <!-- history --> | BSD-3-Clause option; WTFPL | Data, unchanged | `crates/weavon-data` | ADR 5 |
| Number formatting of `show` for `Double`, `Char`, `String` | GHC 9.12.2 (`GHC.Internal.Float`) | BSD-3-Clause (GHC licence) | Port | `crates/weavon-ast-core/src/json/haskell.rs` | ADR 6 |
| DocBook XML entity mappings | [W3C combined XML entity set](https://www.w3.org/2003/entities/2007/w3centities-f.ent) | W3C permissive derivative-work grant | Data | `crates/weavon-xmlformats/src/entities.rs` | ADR 22 |
| Typst symbol and emoji mappings (2,457 entries) | [`typst/codex` v0.1.1](https://github.com/typst/codex/tree/v0.1.1) | [Apache-2.0](https://github.com/typst/codex/blob/v0.1.1/LICENSE) | Data | `crates/weavon-typst/src/reader/symbols.rs` | ADR 23 |
| HTML entity table | `commonmark` 0.3.1 of `commonmark-hs` | BSD-3-Clause | Data | `crates/weavon-core/src/shared/tables.rs` | ADR 7 |
| ASCII table of CommonMark identifiers | `commonmark-extensions` 0.2.7.3 | BSD-3-Clause | Data | same file | ADR 7 |
| Emoji tables | `emojis` 0.1.5; GitHub `gemoji` data | BSD-3-Clause; MIT | Data | same file; `crates/weavon-layout-core/src/tables.rs` | ADR 7 |
| Character classes, decompositions, NFC tables, NFKC_Casefold table, compatibility decompositions | Unicode Character Database 15.1.0, 16.0.0, 18.0.0 | Unicode-3.0 | Generated tables | `crates/weavon-core/src/shared/`, `crates/weavon-ast/src/json/categories.rs`, `crates/weavon-ast-core/src/ucd.rs`, `crates/weavon-ast-core/src/case_fold.rs`, `crates/weavon-index/src/fold_table.rs`, `crates/weavon-pdf/src/reader/decrypt/compat.bin` | ADR 7 |
| JSON error texts | `aeson` 2.2 | BSD-3-Clause | Observed | `crates/weavon-ast/src/json/` | none (no reuse) |
| Layout rules of the native writer | `pretty-show` 1.10, `pretty` 1.1.3 | MIT; BSD-3-Clause | Observed | `crates/weavon-native` | none (no reuse) |
| Default abbreviation list | none: 76 entries found with 3,926,072 oracle probes | not applicable | Observed | `crates/weavon-core/src/shared/` | none (no reuse) |
| HTML tag tokenizer and tag renderer | `tagsoup` 0.14.8 (the version of the Stackage snapshot `lts-24.51` that Pandoc 3.13 builds with) <!-- history --> | BSD-3-Clause | Port | `crates/weavon-tagsoup/src/tokens.rs`, `crates/weavon-tagsoup-core/src/lib.rs`, `crates/weavon-tagsoup-core/src/lexer.rs`, `crates/weavon-tagsoup-core/src/lexer/attributes.rs` | ADR 13 |
| Join rules of an inline list, grid rules of a table | `pandoc-types` 1.23.1 (`Text.Pandoc.Builder`) | BSD-3-Clause | Port | `crates/weavon-html-reader/src/text.rs`, `crates/weavon-html-reader-cold/src/table.rs`, `crates/weavon-markdown/src/yaml.rs` | ADR 13 |
| Tree rules of the HTML reader | none: found with oracle probes | not applicable | Observed | `crates/weavon-html-reader/src/parse.rs`, `src/table.rs` | ADR 13 |
| Rules of the HTML writer (elements, attributes, sections, notes, tables) | none: found with oracle probes | not applicable | Observed | `crates/weavon-html/src/` | none (no reuse) |
| Syntax highlighting engine | `skylighting-core` 0.15, `skylighting-format-blaze-html` 0.1.2.2, `skylighting-format-latex` 0.1 | BSD-3-Clause | Port | `crates/weavon-highlight/src/`, `crates/weavon-highlight-core/src/` | ADR 20 |
| 63 permissive KDE syntax XML files (62 language definitions plus the shared Alerts helper) | `skylighting-core` 0.15 `xml/` (from KDE syntax-highlighting) | MIT, BSD-3-Clause, NCSA, WTFPL (per file) | Data | `crates/weavon-highlight/data/syntax-definitions.txt` | ADR 20 |
| Skip offset for regular expression rules | KSyntaxHighlighting 6.8.0 (`src/lib/abstracthighlighter.cpp`, `src/lib/rule.cpp`) | MIT (SPDX header of both files) | Studied, not used | none | ADR 20 |
| CFF and `CFF2` subsetting (`subsetter` 0.2.6, `allsorts` 0.17.0, `skrifa` 0.42.1, `write-fonts` 0.48.1) | crates.io releases | MIT OR Apache-2.0 (`LICENSE-MIT` and `LICENSE-APACHE` of each release, except `allsorts`); Apache-2.0 (`LICENSE` of `allsorts` 0.17.0) | Studied, not used: own code is smaller (binary sizes in ADR 38) | `crates/weavon-font/src/cff/` (own code) | ADR 38 |
| Test fonts for the CFF subsetter: renamed subsets of Noto Sans CJK SC, Noto Sans CJK SC VF and STIX Two Text | `notofonts/noto-cjk`, `stipub/stixfonts` | OFL-1.1 | Data, tests only | `conformance/fixtures/fonts/` | ADR 38 |
| Document labels and LaTeX language aliases | Linguistic knowledge, standard captions, and Babel and Polyglossia documentation | MIT OR Apache-2.0 | Weavon-written data | [`terms.tsv`](../crates/weavon-data/data/terms.tsv), [`babel_aliases.tsv`](../crates/weavon-data/data/babel_aliases.tsv) | ADR 24 |
| Original Rust syntax definitions (132 Rust definitions, covering all 194 <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> highlight languages alongside the 62 KDE language definitions and shared Alerts helper) | Public language references and black-box Pandoc output | MIT OR Apache-2.0 | Rules in a Rust definition language. No KDE or skylighting XML file was read. | [`crates/weavon-highlight/clean_defs/`](../crates/weavon-highlight/clean_defs/) | ADR 25 |
| HTTP/1.1 transport, framing, and CGI mode | `std::net` and black-box Pandoc output | MIT OR Apache-2.0 | Weavon-written HTTP and CGI layer with no external HTTP library | [`weavon-server`](../crates/weavon-server/) | ADR 26 |
| Built-in CSL locale tables and Weavon Author-Date style | CSL 1.0.2 specification, linguistic knowledge, bibliographic conventions, and black-box Pandoc output | MIT OR Apache-2.0 | Weavon-written data | [`crates/weavon-data/data/csl/`](../crates/weavon-data/data/csl/) | ADR 27 |
| Unicode Common Locale Data Repository (CLDR) | Unicode CLDR | Unicode-3.0 | Eligible CSL reference. The current tables use linguistic and observed values. | [Unicode licence](../third_party/licences/Unicode.txt) | ADR 27 |
| MediaWiki syntax-highlight language names | Black-box Pandoc output; candidate names from `pandoc --list-highlight-languages`, a fixed seed list, and optionally Pygments lexer aliases (names only, BSD-2-Clause) | MIT OR Apache-2.0 | Observed language list (542 names) | [`wiki_highlight_languages.txt`](../crates/weavon-data/data/cold/wiki_highlight_languages.txt), [`probe_mediawiki_languages.py`](../crates/weavon-wiki/tools/probe_mediawiki_languages.py) | none (no reuse) |
| mdoc `.St` standard-name expansions | Black-box Pandoc output | MIT OR Apache-2.0 | Observed (45 standard titles) | [`crates/weavon-roff/src/mdoc.rs`](../crates/weavon-roff/src/mdoc.rs) | none (no reuse) |
| CommonMark specification examples | `commonmark-spec` 0.31.2 | CC-BY-SA-4.0 | Not in the repository: `tools/commonmark-spec/run.py` downloads the file and stores only numbers | `tools/commonmark-spec/` | none (no reuse) |
| Open fonts with the advance widths of Office fonts and their candidates: Carlito, Caladea, Liberation, Arimo, Tinos, Cousine, Gelasio, Selawik, the compatifont CF fonts, Intos, the open-metric-fonts fonts, Inter, and Open Sans, in the versions of `tools/fonts/open_fonts.json` | Pinned URLs and SHA-256 in `tools/fonts/open_fonts.json` | OFL-1.1, Apache-2.0 (Caladea 1.002) | Not in the repository: `tools/fonts/metric_widths.py` downloads each file and stores only widths and counts | `tools/fonts/` | none (no reuse) |
| The office font pack of `weavon setup --fonts office`: Carlito 1.104, Caladea 1.002, Liberation Sans, Serif and Mono 2.1.5, Gelasio 1.008, Selawik 1.01 | Pinned URLs and SHA-256 in `crates/weavon-data/src/fonts/office.rs` | OFL-1.1, Apache-2.0 (Caladea 1.002) | Not in the repository or the binary: `weavon setup --fonts office` downloads each file, and the embedded PDF engine embeds subsets in PDF files | `crates/weavon-data/src/fonts/office.rs` | ADR 43 |
| Quote substitution rules of Asciidoctor (`QUOTE_SUBS` in `lib/asciidoctor.rb`, `rx.rb`): constrained and unconstrained marks, their order, the role attribute before a mark | Asciidoctor 2.0.26 (RubyGems, SHA-256 `16e3accf1fc206bbd6335848649d7fd65f31d2daa60d85af13d47a8ee4b071c1`) | MIT | Studied, not copied: the native AsciiDoc writer selects its marks by these rules, and `tools/asciidoc-grid/grid.py` runs Asciidoctor as the judge | `crates/weavon-asciidoc/src/writer/marks.rs`, `tools/asciidoc-grid/` | none (no reuse) |
| CSL processor: types, style parser, locale parser, locale merge, evaluation, output | `citeproc` 0.14.1.1 (Hackage, SHA-256 `e5a353f975c32169979b4c9e158d3edb9e57a5f653fab8ff0505a2067e2b1b4b`) | BSD-2-Clause | Port | `crates/weavon-citeproc/` | ADR 17 |
| BCP 47 language tag (`Lang`, `parseLang`, `renderLang`) | `unicode-collation` 0.1.3.7 `src/Text/Collate/Lang.hs` (code only; no data file) | BSD-2-Clause | Port | `crates/weavon-citeproc/` | ADR 17 |
| Candidate command names for the TeX math probes (names only, 1,013 names) | KaTeX 0.16.11, `dist/katex.js` of the npm package | MIT | Data: `crates/weavon-math/tools/katex-names.txt`; the tables of `src/symbols.rs` hold oracle results for these names | `crates/weavon-math/` | ADR 14 |
| CommonMark and GFM reader: delimiter run matching, the path rule of `rebase_relative_paths` with its URI scheme list, the footnote, definition list and attribute block rules | `commonmark` 0.3.1, `commonmark-extensions` 0.2.7.3, `commonmark-pandoc` 0.3.0.2 (Hackage release archives; the versions of the `stack.yaml` of Pandoc 3.13) <!-- history --> | BSD-3-Clause | Port of rules and one data table; the list is in `crates/weavon-commonmark/NOTICE.md` and `crates/weavon-commonmark-cold/NOTICE.md` | `crates/weavon-commonmark/`, `crates/weavon-commonmark-cold/` | ADR 12 |

The versions below come from [`Cargo.lock`](../Cargo.lock).

| Crate | Version | Licence | Use | Used by |
| --- | --- | --- | --- | --- |
| `mlua`, `mlua-sys` | 0.12.2, 0.13.0 | MIT | Run time on native targets | `weavon-lua` (ADR 11) |
| `zip` | 9.5.0 | MIT | Test tool | `weavon-harness` (ADR 9) |
| `flate2` | 1.1.11 | MIT OR Apache-2.0 | Run time | `weavon-embed` for gzip decoding, `weavon-index` for the CRC-32 of the index file, and through `zip` (ADR 9) |
| `zlib-rs` | 0.6.8 | Zlib | Run time | Through `flate2` (ADR 9) |
| `nix` | 0.31.3 | MIT | Run time and tests on Unix | `weavon-core` (features `fs`, `mount`, `signal`, `time` and `user`). Tests in `weavon-native`, `weavon-citeproc`, and `weavon-org`. |
| `serde` | 1.0.230 | MIT OR Apache-2.0 | Run time and test tool | `weavon-cli`, `weavon-highlight`, `weavon-ipynb`, `weavon-server`, and `weavon-harness` |
| `serde_json` | 1.0.154 | MIT OR Apache-2.0 | Run time, test tool, and tests | `weavon-cli`, `weavon-docx`, `weavon-highlight`, `weavon-ipynb`, `weavon-server`, `weavon-harness`, and tests in 26 crates |
| `toml` | 1.2.1+spec-1.1.0 | MIT OR Apache-2.0 | Test tool and tests | `weavon-harness`. Tests in `weavon-commonmark`, `weavon-html-reader`, `weavon-latex`, `weavon-markdown`, `weavon-markdown-writer`, and `weavon-native`. |
| `cc` | 1.11.1 | MIT OR Apache-2.0 | Build | `weavon-lua` builds Lua 5.4.8 and LPeg 1.1.0. |
| `compact_str` | 0.10.0 | MIT | Run time | `weavon-ast-core` (`Text` small-string storage; ADR 35) |
| `ttf-parser` | 0.25.1 | MIT OR Apache-2.0 | Tests | `weavon-font` (independent outline reader for the CFF subset tests; ADR 38) |
| `exacl`, `uuid` | 0.13.0, see `Cargo.lock` | MIT; Apache-2.0 OR MIT | Run time on macOS | `weavon-core` reads the ACL of each entry of the path of a trusted program (ADR 39) |
| `cpu-time`, `winapi` | 1.0.0, 0.3.9 | MIT OR Apache-2.0 | Run time on Windows | `weavon-core` reads the processor time of the process with `GetProcessTimes` (ADR 18) |
| `getrandom` | 0.4.3 | MIT OR Apache-2.0 | Run time | `weavon-cli` fills the boundary token of `--envelope` from the random number generator of the operating system (ADR 44). `NativeHost::random_bytes` of `weavon-core` reads the same generator on Unix and Windows (ADR 45). |
| `rustix`, `linux-raw-sys` | 1.1.6, 0.12 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | Run time on Linux, and `rustix` on Unix | `weavon-core` reads the extended attribute `system.posix_acl_access` of each entry of the path of a trusted program (ADR 39). `weavon-cli` reads the size of the terminal with `termios::tcgetwinsize` (ADR 42). |

## Candidates to study

Weavon does not use these, unless a note says otherwise. A licence review
checked each row on 2026-11-10: it read the licence file of the named release (the URL in the
row). A row with the words "not checked" gives the reason. Before you reuse a
candidate, read the licence file again if you use a different version, then
move its row to a table above. Compatible means compatible with
`MIT OR Apache-2.0` under the list of licences in "The rule".

Libraries that Pandoc is built from (a port keeps the behaviour of the
oracle). The version is the version in `stack.yaml` of Pandoc 3.13 or in its <!-- history -->
snapshot `lts-24.51`, inside the bounds of `pandoc.cabal`:

| Need | Candidate and checked release | Licence (licence file) | Compatible | Note |
| --- | --- | --- | --- | --- |
| Sort order for citations | `unicode-collation` 0.1.3.7 | Code BSD-2-Clause; data files under other terms (https://hackage.haskell.org/package/unicode-collation-0.1.3.7/src/LICENSE) | Code yes; part of the data no | `data/tailorings/*.txt` and `data/cjk/*.txt` come from the Perl module `Unicode::Collate` "under the same terms as Perl" (Artistic-1.0-Perl OR GPL-1.0-or-later). Do not copy them. `data/allkeys.txt` (UCA 13.0.0) and `UnicodeData.txt` (13.0.0) are Unicode data: take them from unicode.org. Status: the code is ported in `crates/weavon-citeproc/src/collate/` (ADR 21); `ducet.bin` comes from the unicode.org files (same SHA-256 as the archive copies); Spanish (`es`), Swedish (`sv`), Danish (`da`), Norwegian Bokmål (`nb`), and Norwegian Nynorsk (`nn`) tailorings are implemented, while other language-specific tailorings use root order. |
| Djot reader and writer | `djot` 0.1.4.3 (`djoths`) | MIT (https://hackage.haskell.org/package/djot-0.1.4.3/src/LICENSE) | Yes | |
| Typst reader | `typst` 0.12 (`typst-hs`) | BSD-3-Clause (https://hackage.haskell.org/package/typst-0.12/src/LICENSE) | Yes | |
| Grid tables | `gridtables` 0.1.1.1 | MIT (https://hackage.haskell.org/package/gridtables-0.1.1.1/src/LICENSE) | Yes | |
| Jira reader and writer | `jira-wiki-markup` 1.5.1 | MIT (https://hackage.haskell.org/package/jira-wiki-markup-1.5.1/src/LICENSE) | Yes | |
| Jupyter notebooks | `ipynb` 0.2 | BSD-3-Clause, with a second BSD-3-Clause notice of the Jupyter Development Team (https://hackage.haskell.org/package/ipynb-0.2/src/LICENSE) | Yes | |
| Containers of `docx`, `odt`, `epub` | `zip-archive` 0.5 | BSD-3-Clause (https://hackage.haskell.org/package/zip-archive-0.5/src/LICENSE) | Yes | For the byte layout of the archives that the oracle writes. The `.cabal` file says `BSD3`; the third clause of the text is "The names of its contributors may not be used to endorse". |
| Lua interface | `hslua` 2.5.0, `hslua-core` 2.3.2.1, `hslua-marshalling` 2.3.2, `hslua-objectorientation` 2.5.0, `hslua-packaging` 2.4.1, `hslua-typing` 0.2.0, `hslua-module-doclayout` 1.2.1.1, `-path` 1.2.0, `-system` 1.3.0, `-text` 1.2.0, `-version` 1.2.0.1, `-zip` 1.2.1, `lua` 2.3.4 | MIT (https://hackage.haskell.org/package/hslua-2.5.0/src/LICENSE and the same path for each package) | Yes | The Lua API of Pandoc itself is in GPL code: implement that part from the manual and from oracle behaviour. `lua` 2.3.4 bundles Lua 5.4.8 (`cbits/lua-5.4.8`, MIT, notice in `lua.h`), the same patch version as the oracle (ADR 11). |
| Lua `pandoc.path`, inline merge and table normalization | `filepath` 1.5.4.0 (POSIX and Windows rules of `System.FilePath`), `pandoc-types` 1.23.1 (`Text.Pandoc.Builder`) | BSD-3-Clause (https://hackage.haskell.org/package/filepath-1.5.4.0/src/LICENSE, https://hackage.haskell.org/package/pandoc-types-1.23.1/src/LICENSE) | Yes | Ported in `weavon-lua` (`path.rs`, `path/rules.rs`, `utils.rs`, `normalize.rs`); ADR 16. |

Rust crates for infrastructure (pin the exact version). "Dependencies"
names each direct dependency of the release whose licence is outside the
list; the source is the `license` field of the dependency release that the
requirement selects:

| Need | Candidate and checked release | Licence (licence file) | Compatible | Note |
| --- | --- | --- | --- | --- |
| ZIP containers (rejected) | `rc-zip` 5.4.1; `async_zip` 0.0.19 | MIT OR Apache-2.0 (https://github.com/bearcove/rc-zip/blob/rc-zip-v5.4.1/LICENSE-MIT; the crate has no licence file); MIT (https://docs.rs/crate/async_zip/0.0.19/source/LICENSE) | Yes | Rejected in ADR 9. |
| XML reading (`docx`, `odt`, `epub`, `jats`, `docbook`, `opml`, `fb2`, `endnotexml`) | `quick-xml` 0.42.0 | MIT (https://docs.rs/crate/quick-xml/0.42.0/source/LICENSE-MIT.md) | Yes | Chosen in ADR 10, then removed in v0.2.0 (commit `3ae6562`). Dependencies: all compatible (`encoding_rs` is optional and has `(Apache-2.0 OR MIT) AND BSD-3-Clause`). |
| XML reading (rejected) | `roxmltree` 0.21.2; `xmlparser` 0.13.6 (released 2023-09-30); `xml-rs` 1.0.0, which only forwards to `xml` 1.0.0 (released 2025-08-25) | MIT OR Apache-2.0 (https://docs.rs/crate/roxmltree/0.21.2/source/LICENSE-MIT; https://docs.rs/crate/xmlparser/0.13.6/source/LICENSE-MIT); MIT (https://github.com/kornelski/xml-rs/blob/1.0.0/LICENSE, the crate `xml-rs` has no licence file; https://docs.rs/crate/xml/1.0.0/source/LICENSE) | Yes | Rejected in ADR 10. `xml` 1.0.0 has its own entity and size limits and stays a candidate. |
| Lua 5.4 for filters and custom readers and writers | `mlua` 0.12.2 without `vendored`, with `mlua-sys` 0.13.0 (feature `external`) and Lua 5.4.8 (`lua-5.4.8.tar.gz` of lua.org) | MIT (`LICENSE` in https://static.crates.io/crates/mlua/mlua-0.12.2.crate; `mlua-sys` 0.13.0 has no licence file and gives `license = "MIT"` in https://static.crates.io/crates/mlua-sys/mlua-sys-0.13.0.crate; Lua: the notice at the end of `src/lua.h` in https://www.lua.org/ftp/lua-5.4.8.tar.gz) | Yes | Chosen in ADR 11. A Weavon build script compiles Lua 5.4.8 without `LUA_COMPAT_5_3`. The feature `vendored` is not used, because `lua-src` always defines `LUA_COMPAT_5_3`. The copy of the Lua sources is an approved exception to rule 5 (ADR 11). |
| Lua modules `lpeg` and `re` | LPeg 1.1.0 (https://www.inf.puc-rio.br/~roberto/lpeg/lpeg-1.1.0.tar.gz, SHA-256 `4b155d67d2246c1ffa7ad7bc466c1ea899bbc40fef0257cc9c03cecbaed4352a`), the version that `lpeg.version` of the reference gives | MIT (section "License" of `lpeg.html` in the archive; the source files point to it) | Yes | Copied unchanged; `build.rs` compiles the 6 C files with Lua 5.4.8 (ADR 19). |
| Lua (rejected) | `piccolo` 0.3.3 (released 2024-06-16); `rlua` 0.20.1 | MIT OR CC0-1.0 (https://docs.rs/crate/piccolo/0.3.3/source/LICENSE-MIT); MIT (https://docs.rs/crate/rlua/0.20.1/source/LICENSE) | Yes | Rejected in ADR 11. `rlua` 0.20.1 is a wrapper of `mlua` 0.9. |
| HTTP for `--embed-resources` and remote input | `ureq` 3.5.1 | MIT OR Apache-2.0 (https://docs.rs/crate/ureq/3.5.1/source/LICENSE-MIT) | Yes, with a condition | Only through the `Context` of `weavon-core`, so that `--sandbox` holds. The dependencies `webpki-roots` 1.0.11 and `webpki-root-certs` 1.0.11 have `CDLA-Permissive-2.0`, which is not in the list. The default features are `rustls` and `gzip`, and `rustls` turns on `webpki-roots`. So turn off the default features. Two feature lists have no bundled roots: `rustls-no-provider` with `platform-verifier`, or `native-tls-no-default`. The `ureq` README calls both unstable, and the agent must set the roots and the crypto provider itself. On `wasm32`, `rustls-platform-verifier` 0.7.1 depends on `webpki-root-certs`, so HTTP stays off for WebAssembly. Check that `cargo tree -i webpki-roots` and `cargo tree -i webpki-root-certs` find nothing. The other way is a decision for CDLA-Permissive-2.0 in `docs/DATA_FILES_LICENCES.md`. |
| Hashes and encodings | `sha1` 0.11.0, `sha2` 0.11.1, `base64` 0.23.1, `percent-encoding` 2.3.2 | MIT OR Apache-2.0 (https://docs.rs/crate/sha1/0.11.0/source/LICENSE-MIT, https://docs.rs/crate/sha2/0.11.1/source/LICENSE-MIT, https://docs.rs/crate/base64/0.23.1/source/LICENSE-MIT, https://docs.rs/crate/percent-encoding/2.3.2/source/LICENSE-MIT) | Yes | |
| CSV reader | `csv` 1.4.0 | MIT OR Unlicense (https://docs.rs/crate/csv/1.4.0/source/COPYING) | Yes | Rejected. <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> rejects an empty quoted record followed by a newline and expects the input to end after a blank line. It reports the line and column of the error. TSV keeps quotes as text. Weavon uses an independent Rust scanner for these rules. |
| Image size (`docx`, `odt`, HTML dimensions) | `imagesize` 0.15.0 | MIT (https://docs.rs/crate/imagesize/0.15.0/source/LICENSE) | Yes | Pandoc has its own rules; compare with the oracle. |
| BibTeX and BibLaTeX input | `biblatex` 0.12.0 | MIT OR Apache-2.0 (https://docs.rs/crate/biblatex/0.12.0/source/LICENSE-MIT) | Yes | |
| CSL processing | `hayagriva` 0.10.1, `citationberg` 0.7.0 | MIT OR Apache-2.0 (https://docs.rs/crate/hayagriva/0.10.1/source/LICENSE-MIT, https://docs.rs/crate/citationberg/0.7.0/source/LICENSE-MIT) | Code yes; bundled styles no | Output must be equal to the output of `citeproc`; study before a port of `citeproc`. The `NOTICE` file of `hayagriva` says that the CSL styles and locales in `archive/` are CC-BY-SA-3.0, and the default feature `archive` builds them in. Turn off the default features. |
| Typst syntax | `typst-syntax` 0.15.1 | Apache-2.0 (https://github.com/typst/typst/blob/v0.15.1/LICENSE; the crate has no licence file) | Yes | |
| Djot parser | `jotdown` 0.10.0 | MIT (https://docs.rs/crate/jotdown/0.10.0/source/COPYING) | Yes | Weavon uses an original Rust Djot parser. Black-box tests check its behavior against <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->. |
| Unicode normalization | `unicode-normalization` 0.1.26 | (MIT OR Apache-2.0) AND Unicode-3.0 (https://docs.rs/crate/unicode-normalization/0.1.26/source/LICENSE-MIT, https://docs.rs/crate/unicode-normalization/0.1.26/source/LICENSE-UNICODE) | Yes | The oracle normalizes with Unicode 18.0 data. Release 0.1.26 has `UNICODE_VERSION = (18, 0, 0)`, so ADR 7 permits a test that compares it with the shared tables, and then the replacement of those tables. |

TeX math (`weavon-math`; `texmath` is not permitted):

| Need | Candidate and checked release | Licence (licence file) | Compatible | Note |
| --- | --- | --- | --- | --- |
| Parser structure and symbol tables for TeX math | KaTeX 0.19.1, Temml 0.14.0 | MIT (https://github.com/KaTeX/KaTeX/blob/v0.19.1/LICENSE; for Temml the tag `v0.14.0` holds only `dist/` and `contrib/`, so the file is `package/LICENSE` of https://registry.npmjs.org/temml/-/temml-0.14.0.tgz) | Yes | JavaScript; a source for command lists and Unicode mappings. |
| TeX math to MathML in Rust | `pulldown-latex` 0.8.0, `latex2mathml` 0.2.3 (released 2020-04-27) | MIT (https://docs.rs/crate/pulldown-latex/0.8.0/source/LICENSE, https://docs.rs/crate/latex2mathml/0.2.3/source/LICENSE) | Yes | The MathML text must be equal to the oracle text, so use these as a base for the parser and check each rule with the oracle. |
| Symbol names | `unicode-math` 0.8r, file `unicode-math-table.tex` | LPPL-1.3c or later (https://github.com/latex3/unicode-math/blob/v0.8r/LICENSE and `COPYRIGHT`) | No, by project policy | Policy: the repository holds no table made from this file under `MIT OR Apache-2.0`. A different decision needs the maintainers. Reasons: LPPL covers each Derived Work, which it defines as a work that is derived from the Work under applicable law. Clause 10a permits a different licence only if that licence honours clause 6. The section "Derived Works That Are Not Replacements" says that clauses 6b and 6d do not apply to a work that does not replace the Work. Whether a generated table is a Derived Work depends on the extraction, and nobody assessed that. Prefer the Temml or KaTeX tables (MIT), or Unicode data (Unicode-3.0). |

LaTeX reader (`weavon-latex-reader`; checked 2026-11-11; the Pandoc
LaTeX reader is GPL and is not permitted):

| Need | Candidate and checked release | Licence (licence file) | Compatible | Note |
| --- | --- | --- | --- | --- |
| LaTeX tokenizer and node walker | `pylatexenc` 2.10 (Python) | MIT (https://raw.githubusercontent.com/phfaist/pylatexenc/v2.10/LICENSE.txt) | Yes | Not used. Its node tree is not the tree of the oracle, and its token rules (catcodes, comments, paragraph breaks) are simple. The reader has its own tokenizer of about 300 lines. |
| LaTeX parse tree | `TexSoup` (Python, branch `master`) | BSD-2-Clause (https://raw.githubusercontent.com/alvinwan/TexSoup/master/LICENSE) | Yes | Not used. Same reason; no tagged release. |
| LaTeX syntax tree in Rust | `texlab` 5.21.0, crate `syntax` | GPL-3.0 (https://raw.githubusercontent.com/latex-lsp/texlab/v5.21.0/LICENSE) | No | Not opened. |
| TeX engine in Rust | `tectonic` 0.15.0 | MIT (https://raw.githubusercontent.com/tectonic-typesetting/tectonic/tectonic%400.15.0/LICENSE) | Yes | Not used. A full TeX engine typesets; the reader needs the token level and the rules of the oracle. |
| TeX math | `pulldown-latex` 0.8.0 (see the table above) | MIT | Yes | Not used. The reader keeps math as TeX source, as the oracle does. |
| Join rules of an inline list | `pandoc-types` 1.23.1 (`Text.Pandoc.Builder`, the `Inlines` monoid) | BSD-3-Clause (https://hackage.haskell.org/package/pandoc-types-1.23.1/src/LICENSE) | Yes | Ported in `crates/weavon-latex-reader-core/src/inlines.rs` (the same port as ADR 13 makes for the HTML reader); notices in `crates/weavon-latex-reader-core/NOTICE.md` and `crates/weavon-latex-reader/NOTICE.md`. |

Parsers that are useful for differential tests and for study, but whose
trees differ from the oracle: `pulldown-cmark` (MIT), `comrak`
(BSD-2-Clause), `markdown-rs` (MIT), `html5ever` (MIT OR Apache-2.0),
`orgize` (MIT), `syntect` (MIT; it reads Sublime definitions, not KDE
definitions).

Test suites: the CommonMark and GFM specifications (CC-BY-SA-4.0) and the
Pandoc tests (GPL) stay outside the repository; a tool downloads them and
stores only numbers (`tools/pandoc-testsuite`, `tools/commonmark-spec`). A test suite with a permissive licence can go into the repository
with its row in this file.
