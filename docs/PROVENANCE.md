# Provenance FAQ

This page is for compliance and legal reviewers who evaluate the
`MIT OR Apache-2.0` licence of Weavon. Each answer names the file or the check
that you can inspect. It is an engineering record, not legal advice.

## How is Weavon developed?

Weavon is an independent Rust implementation of the behaviour of
<!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->. Contributors write code from the Pandoc manual, documented
interfaces, public format specifications, and the output of the Pandoc
binary. The Pandoc binary is a black-box test oracle. The tests compare its
output with the output of Weavon.

- The repository contains no Pandoc Haskell source code and no Pandoc test
  files.
- The project rules in [`AGENTS.md`](../AGENTS.md) and
  [`CONTRIBUTING.md`](CONTRIBUTING.md#provenance-and-licence-rules) forbid
  any person or agent to read, translate, or copy Pandoc's Haskell source,
  Pandoc test files, or copyleft data to write Weavon code or tests.
- The `weavon` program never starts Pandoc. Only `crates/weavon-harness`,
  `tools/`, and test suites run the oracle. The stored oracle results in
  `conformance/expected/` let the tests run without Pandoc.
- Some optional tools read a local Pandoc checkout that `WEAVON_PANDOC_SRC`
  names, and use its files only as black-box input or as the manual. None of
  them copies Pandoc text into tracked files.
  - `tools/pandoc-testsuite/` runs the cases of `test/` against Weavon and
    the oracle.
  - `crates/weavon-data/tests/check_csl.py` replays the citation commands of
    `test/command/*.md`.
  - Ignored parity tests in 20 test files of 19 crates run fixtures of
    `test/` and `data/default.csl` against Weavon and the oracle. The weekly
    workflow `.github/workflows/ignored-tests.yml` runs them with the `test`
    and `data` folders of the `jgm/pandoc` tag `3.14`.
  - `crates/weavon-html/tools/classes.py` and
    `tools/measure/suites/defaults.py` read `MANUAL.txt`, the Pandoc manual.

## Which reused material is permissively licensed?

Weavon ports or uses code and data from companion libraries with permissive
licences. Examples are `pandoc-types`, `doclayout`, `doctemplates`,
`commonmark-hs`, `citeproc`, `skylighting-core`, `tagsoup`, `hslua`, and the
Pandoc default templates. The licences are BSD-2-Clause, BSD-3-Clause, MIT,
Apache-2.0, Unicode-3.0, Zlib, NCSA (`llvm.xml`), the W3C licence, OFL-1.1,
WTFPL, and the all-permissive Kuiken and Knuth notice of the `en-us`
hyphenation patterns of `tex-hyphen`.

- [`PRIOR_ART.md`](PRIOR_ART.md) records each reused work, its licence, and
  its decision record.
- [`THIRD_PARTY_NOTICES.md`](../THIRD_PARTY_NOTICES.md) gives the
  attribution. `third_party/licences/` holds each full licence text. Each
  crate that holds third-party material has a `NOTICE.md` file that names
  that material, and `notices-check` verifies these files.
  `git ls-files 'crates/*/NOTICE.md'` lists them.
- `cargo-deny` checks the licence of each Rust dependency against the
  allow list in `deny.toml`. Each release archive includes
  `THIRD_PARTY_LICENSES.html`, which `cargo-about` generates.

Two permissive packages contain files that Weavon excludes. Three files of
`pandoc-lua-marshal` (`Walk.hs`, `SpliceList.hs`, and `Topdown.hs`) have a GPL
header, and Weavon does not use them. The tailoring and CJK data of
`unicode-collation` is under the terms of Perl, and Weavon does not copy it.

## Which Pandoc files does Weavon exclude?

Weavon does not ship Pandoc data that has a copyleft licence or no licence
grant. [`DATA_FILES_LICENCES.md`](DATA_FILES_LICENCES.md) has the audit of
each file and the replacement for it. [`ISSUES.md`](ISSUES.md) records each
output difference that a replacement causes.

| Excluded material | Licence | What Weavon ships |
| --- | --- | --- |
| `reference.docx`, `reference.odt`, `reference.pptx` | GPL-2.0-or-later | Original reference documents under `MIT OR Apache-2.0` |
| `epub.css` | GPL-2.0-or-later | Original style sheets under `MIT OR Apache-2.0` (compat mode) and MIT (native mode) |
| `translations/*.yaml` | GPL-2.0-or-later | Original document labels |
| `default.csl` | CC BY-SA 3.0 | An original Author-Date style |
| Copyleft and unlicensed KDE syntax definitions | LGPL, GPL, FDL, or none | Original Rust syntax definitions |
| Shell completion scripts | GPL-2.0-or-later | Scripts generated from the option table of Weavon |
| `texmath` | GPL-2 | `weavon-math` |
| `abbreviations` | GPL-2.0-or-later | A list from black-box tests of the oracle |
| `docbook-entities.txt` | GPL-2.0-or-later | The W3C combined XML entity set |
| `init.lua`, `creole.lua` | GPL-2.0-or-later | No replacement |
| `biblatex-localization` strings | GPL-2.0-or-later | A built-in table of terms |

A user who needs the Pandoc files can load a copy that the user has at run
time with `--data-dir`, `--reference-doc`, `--css`, `--csl`,
`--abbreviations`, or `--syntax-definition`. Weavon does not distribute these files.

## Which automated checks protect the boundary?

The gate profiles of `scripts/gate.py` run the checks below in local runs,
CI, and releases. `scripts/gate.sh` runs the local profile, and
`scripts/precheck.sh` runs the checks that need no build.

- **`licence-scan`** runs `python3 -I tools/measure/licence_scan.py scan` in
  the `local`, `maintainer`, `measure`, and `precheck` profiles. GitHub Actions
  does not run it, because the hash index is only on maintainer machines. It
  splits each changed file into runs of 8 words and compares an 8-byte
  BLAKE2b hash of each run with a local index of copyleft reference text.
  The index holds only hashes, and it is not in the repository. The scan
  checks each new commit, and also the text that all new commits add together. A reviewed
  exception in `tools/measure/licence-allow.tsv` applies to one file content
  only, because it holds the SHA-256 of that content.
- **`clean-spec`** fails on a file that starts with a copyleft licence header,
  or with the header of a project whose code Weavon never copies.
- **`no-oracle-call`** fails when Rust code in `crates/` refers to the Pandoc
  oracle. It skips `weavon-harness` and the `tests`, `fuzz`, and `benches`
  folders.
- **`record-labels`** and **`oracle-stamps`** check that each stored oracle
  result names the Pandoc version that `spec/inventory/oracle.json` declares.
  The `oracle-sha256` step of `tools/measure/gate.py` fails when the SHA-256
  of the oracle binary differs from the value in that file.
- **`cargo-deny`**, **`notices-check`**, and **`licence-packs`** check the
  licences of dependencies, crate notices, and downloadable packs.
- **`repo-hygiene`** (`tools/check_repo_hygiene.py`) fails on stale Pandoc
  versions, local machine paths, and notice gaps.

## Is Weavon a clean-room implementation?

Weavon does not claim a traditional clean-room process. In that process, one
team reads the original code and writes a specification, and a second team
that never saw the code writes the new implementation. Weavon is written with
much help from AI coding tools. The training data of these tools can include
public GPL repositories, Pandoc among them. Nobody can prove what a model saw
during training.

Weavon documents boundaries that a reviewer can audit in the repository. They
are the rules on this page, the absence of Pandoc source and test files, the
licence records, and the automated checks. An organization that adopts
Weavon should do its own legal review.
