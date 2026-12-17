# 0006. Crates and layers

Status. Accepted. Recorded on 2026-12-09. The owner settled the names of the planned crates on 2026-12-08.

## Context

The workspace has many crates. A contributor must know which crate owns new code, and which crates that crate can depend on. Cargo stops a dependency cycle, but it does not stop a low crate from depending on a high crate through a long path. Such a path makes a small crate pull in most of the workspace. This record gives each crate one row, and [`tools/adr/check_crates.py`](../../tools/adr/check_crates.py) compares the rows with `cargo metadata`.

## Decision

### Plane crates

Each crate of this table has a plane of [0005](0005-four-planes.md). A crate of this table with no folder in `crates/` is a planned crate, and it is not built yet. When its folder exists, its `weavon-*` dependencies must be in the column "Allowed dependencies". Each allowed dependency has a row in the layer table below. It is not in a higher layer, and it is not a split crate of a different crate. A crate can use an allowed dependency marked "(build only)" only as a build dependency.

| Crate | Plane | Inputs | Outputs | Allowed dependencies |
| --- | --- | --- | --- | --- |
| `weavon-scene` | P2 | The page setup, styles, runs, tables and floats that a reader of a page format (DOCX, PPTX, XLSX) finds in the source | `SceneDoc`, the data model of [0007](0007-layout-input.md), which `weavon-align` and `weavon-typeset` read | `weavon-ast`, `weavon-core` |
| `weavon-pages` | P3 | None. It is a data model | Positioned pages | none |
| `weavon-cos` | P6 | PDF files | PDF objects | `weavon-core` |
| `weavon-typeset` | P3, as its producer | The document tree (P1) and the typed layers (P2) | Positioned pages (P3) | `weavon-ast`, `weavon-core`, `weavon-data`, `weavon-pages`, `weavon-scene`, `weavon-align`, `weavon-font`, `weavon-math`, `weavon-vector`, `weavon-highlight`, `weavon-archive`, `weavon-tagsoup`, `weavon-buildutil` (build only) |
| `weavon-understand` | From P3 to P1 | Positioned pages (P3) | The document tree (P1) | `weavon-ast`, `weavon-core`, `weavon-pages` |
| `weavon-align` | P1 and P2 | The document tree (P1) and the typed layers (P2) | The links between the tree and each layer, for example the draw order of `link` | `weavon-ast`, `weavon-core`, `weavon-scene` |
| `weavon-trust` | P6 | PDF objects | Signatures of PDF objects | `weavon-core`, `weavon-cos` |

`weavon-typeset` does not fetch a resource. An image or a file that a document names is in the media bag of `Context` before the tree reaches `weavon-typeset`. It can still read the size of an image with `weavon-archive`. The table of disallowed methods below makes Clippy enforce this rule.

### Layers

Each crate has a layer. The layer of a crate is the highest layer that the crate may use by its role. It is not the lowest layer that its dependencies permit today. A dependency goes down. A crate can depend on a crate in a lower layer or in its own layer. It cannot depend on a crate in a higher layer. The order is 0, 1, 2, 3, 4, 5.

| Layer | What it holds |
| --- | --- |
| 0 | The crates that never use `weavon-core` |
| 1 | The crates that can use `weavon-core` and are not a format |
| 2 | The format crates, in the two parts 2a and 2b |
| 3 | The hosts of scripts and filters |
| 4 | The library `weavon` |
| 5 | Programs and bindings |

These rules also apply.

1. A 2a crate is a leaf format. It has no link to a different format crate.
2. A 2b crate is a composite format, or `weavon-pdf`. It links only to the format crates in its column "Format links". The list is fixed. A new link needs a change of this table in the same change as the code.
3. A 2b crate can link to a different 2b crate in its list for one hop only. The target of that link must link only to 2a crates and to lower layers.
4. `weavon-pdf` is a 2b crate by its role, though its list is empty today. It is the adapter between PDF bytes and the planes, and it owns the two P6 arrows of [0005](0005-four-planes.md).
5. A split crate of [ADR 36](../ADR.md#adr-36-hot-and-cold-split-crates) has the layer of its parent crate. The name of a split crate is the name of a different `weavon-*` crate, its parent, with `-core` or `-cold` after it. Only the parent crate can depend on a split crate. A crate and its split crates count as one format.
6. A link is a normal dependency, a build dependency or a dev dependency. A test that builds a higher crate makes the lower crate pull in that crate too.
7. Each planned crate has a row in the table below before its folder exists.
8. Each entry of the allowlist below is an exception to rules 1, 2, 3 and 5, to the direction rule and to the plane rule of [0005](0005-four-planes.md). The check fails on an entry whose dependency no longer exists, so a temporary entry goes away with its last use.

This table has one row for each crate, and the check reads it. In each table that the check reads, a second row for the same key is an input error.

| Crate | Layer | Format links |
| --- | --- | --- |
| `weavon-alloc` | 0 |  |
| `weavon-ast` | 0 |  |
| `weavon-ast-core` | 0 |  |
| `weavon-buildutil` | 0 |  |
| `weavon-data` | 0 |  |
| `weavon-layout` | 0 |  |
| `weavon-layout-core` | 0 |  |
| `weavon-pages` | 0 |  |
| `weavon-yaml` | 0 |  |
| `weavon-align` | 1 |  |
| `weavon-archive` | 1 |  |
| `weavon-citeproc` | 1 |  |
| `weavon-core` | 1 |  |
| `weavon-cos` | 1 |  |
| `weavon-embed` | 1 |  |
| `weavon-font` | 1 |  |
| `weavon-highlight` | 1 |  |
| `weavon-highlight-core` | 1 |  |
| `weavon-index` | 1 |  |
| `weavon-math` | 1 |  |
| `weavon-native` | 1 |  |
| `weavon-scene` | 1 |  |
| `weavon-tagsoup` | 1 |  |
| `weavon-tagsoup-core` | 1 |  |
| `weavon-templates` | 1 |  |
| `weavon-trust` | 1 |  |
| `weavon-typeset` | 1 |  |
| `weavon-understand` | 1 |  |
| `weavon-vector` | 1 |  |
| `weavon-commonmark` | 2a |  |
| `weavon-commonmark-cold` | 2a |  |
| `weavon-djot` | 2a |  |
| `weavon-docx` | 2a |  |
| `weavon-html` | 2a |  |
| `weavon-html-core` | 2a |  |
| `weavon-html-reader` | 2a |  |
| `weavon-html-reader-cold` | 2a |  |
| `weavon-latex` | 2a |  |
| `weavon-latex-core` | 2a |  |
| `weavon-latex-reader` | 2a |  |
| `weavon-latex-reader-core` | 2a |  |
| `weavon-odt` | 2a |  |
| `weavon-office` | 2a |  |
| `weavon-org` | 2a |  |
| `weavon-pod` | 2a |  |
| `weavon-roff` | 2a |  |
| `weavon-rst` | 2a |  |
| `weavon-rtf` | 2a |  |
| `weavon-tabular` | 2a |  |
| `weavon-typst` | 2a |  |
| `weavon-wiki` | 2a |  |
| `weavon-xmlformats` | 2a |  |
| `weavon-asciidoc` | 2b | `weavon-html-reader` |
| `weavon-bibtex` | 2b | `weavon-latex`, `weavon-latex-reader` |
| `weavon-epub` | 2b | `weavon-html`, `weavon-html-reader` |
| `weavon-ipynb` | 2b | `weavon-markdown`, `weavon-markdown-writer` |
| `weavon-light` | 2b | `weavon-html`, `weavon-markdown`, `weavon-markdown-writer` |
| `weavon-markdown` | 2b | `weavon-latex-reader` |
| `weavon-markdown-core` | 2b | none |
| `weavon-markdown-writer` | 2b | `weavon-html` |
| `weavon-pdf` | 2b | none |
| `weavon-tail-writers` | 2b | `weavon-html` |
| `weavon-lua` | 3 |  |
| `weavon-wasm-filter` | 3 |  |
| `weavon` | 4 |  |
| `weavon-c` | 5 |  |
| `weavon-cli` | 5 |  |
| `weavon-harness` | 5 |  |
| `weavon-server` | 5 |  |
| `weavon-wasm` | 5 |  |

### Allowlist

| From | To | Reason |
| --- | --- | --- |
| `weavon-latex-core` | `weavon-layout-core` | The hot LaTeX writer loops use the hot layout sink directly. [`docs/ARCHITECTURE.md`](../ARCHITECTURE.md#internal-hot-and-cold-crates) names this one exception to the parent rule of split crates. |
| `weavon-lua` | `weavon` | Temporary. A dev dependency only. It goes away when the replay test and the example program of `weavon-lua` move to `weavon-cli`, and the unit tests use a reader list of their own. |
| `weavon-docx` | `weavon-markdown` | Temporary. A dev dependency only. It goes away when the style hierarchy test and the CriticMarkup round trip move to the tests of `weavon`. |
| `weavon-docx` | `weavon-markdown-writer` | Temporary. A dev dependency only. It goes away with the entry above. |
| `weavon-pdf` | `weavon-ast` | Temporary. The present PDF writer reads the tree. The entry goes away when the writer reads positioned pages from `weavon-typeset`. |
| `weavon-pdf` | `weavon-scene` | Temporary. The embedded PDF writer reads the page setup and the paragraph formats of a Word source from its `SceneDoc`. The entry goes away with the entry above. |

### Disallowed methods

When the folder of a crate in this table exists, its `clippy.toml` has a `disallowed-methods` entry for each method of the crate in this table. Clippy reads only the nearest `clippy.toml`, so that file also repeats each key of the root `clippy.toml`. The `src/lib.rs` of the crate denies `clippy::disallowed_methods`, because the workspace level of that lint is `allow`. The check fails when an entry, a root key or the deny attribute is missing.

| Crate | Disallowed method | Reason |
| --- | --- | --- |
| `weavon-typeset` | `weavon_core::Host::fetch` | A typesetter that fetches a URL waits on the network in the middle of a page, and it cannot run in the WebAssembly module. |
| `weavon-typeset` | `weavon_core::Host::fetch_url` | The same reason as `weavon_core::Host::fetch`. |
| `weavon-typeset` | `weavon_archive::fetch::fetch_resource` | It reads a file or a URL that a document names. Such a resource is in the media bag before the tree reaches `weavon-typeset`. |

## Reasons

- One row for each crate answers "which crate owns X" from one table.
- Dependencies that go only down keep a low crate small. A test of `weavon-ast` does not build a format crate.
- A layer by role keeps a crate in its place when it gets a new dependency. For example, `weavon-math` can later take `Limits` from `weavon-core` and stay in layer 1.
- A leaf format with no link to a different format can move to a WebAssembly pack or a Cargo feature alone.
- A fixed list of links makes each new link between formats a visible change in this table. A notebook reader must parse Markdown cells, so `weavon-ipynb` links to `weavon-markdown`. The one-hop rule stops a chain of composite formats.
- A dev dependency counts, because `cargo test -p weavon-lua` builds each crate that `weavon` needs today.
- A split crate is a part of its parent crate. When Rust can set the optimization level of one function, its code moves back into the parent, and no other crate must change.
- A list of allowed dependencies written now gives a reviewer something to compare with the first code of a planned crate.
- The check runs on `cargo metadata --no-deps`, so it needs no compile.

## Rejected options

- **No layers, only the rule of Cargo that stops cycles.** A low crate could still pull in most of the workspace through a long path.
- **One layer for all format crates, with no 2a and 2b parts.** Each format could link to each other format, and a format could not move out alone.
- **A lower part of layer 2 for the Markdown crates.** It adds a layer name for two links. The one-hop rule gives the same limit.
- **Free links between 2b crates with no list.** A new link between formats would not be visible in a review.
- **Dev dependencies that do not count.** A test would build most of the workspace for a low crate.
- **An allowlist entry that stays for `weavon-lua`.** Its tests can move to `weavon-cli`, which already depends on `weavon`.
- **Layers computed from the dependencies.** `weavon-ast` uses `weavon-ast-core`, so a computed layer would break the rule for split crates.
- **A layer for each split crate of its own.** The split is temporary. It must not change the place of the code in the layers.
- **"Not decided" for the dependencies of a planned crate.** The author of the first code would decide alone.
- **Different names for the planned crates.** The owner settled the names on 2026-12-08.
- **A search of the source text for a banned name.** A comment that holds the name fails, and a call of the same method by a different path passes. Clippy resolves the path of each call.
