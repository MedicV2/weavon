# Architecture decision records

Each record in this folder answers where code goes or what a public output promises. Each record states a decision, its reasons, and the options that the project rejected. The older short records are in [`docs/ADR.md`](../ADR.md).

| Record | Question that it answers |
| --- | --- |
| [0001. Commands](0001-commands.md) | Which commands are on the first help screen, and what happens to the old names? |
| [0002. Locators](0002-locators.md) | How does a user or a program name one part of a document, and which fields does a chunk have? |
| [0003. Stability of structured output](0003-stability.md) | What can change in JSON output, boxes and MCP schemas between versions? |
| [0004. Seams](0004-seams.md) | Which four homes can code have, and which licence and size rules apply? |
| [0005. Four planes](0005-four-planes.md) | Which document models exist, and how do they connect? |
| [0006. Crates and layers](0006-crates.md) | Which crate owns what, and which crate can depend on which crate? |
| [0007. Layout input](0007-layout-input.md) | Where does the layout of a Word, PowerPoint or Excel source stay, and how does it find its block after a filter? |
| [0008. Storage modes](0008-storage-modes.md) | How does a command hold a document in memory? |
| [0009. Scope guard](0009-scope-guard.md) | Which products does Weavon not build? |
| [0010. CSS crates under MPL-2.0](0010-css-licence.md) | Under which rules can Weavon use `cssparser` and `lightningcss`? |
| [0011. Errors and diagnostics](0011-errors.md) | Which fields tell a program the code, the place and the fix of a problem? |
| [0012. Revisions and anchors](0012-revisions-and-anchors.md) | How does an edit find its target after the file changes, and what does it report? |
| [0013. Pack signatures and the plugin interface](0013-pack-signatures.md) | How does Weavon check a pack before it uses it, and how does a plugin read a large input? |
| [0014. Text measurement](0014-text-measurement.md) | How does Weavon measure the text of a diagram when the font of the viewer is unknown? |
| [0015. The theme of diagram output](0015-theme-model.md) | Where do the colors of a diagram come from, and how does a later user theme replace them? |
| [0016. Edges that name a group](0016-group-endpoints.md) | How does an edge that names a `subgraph` reach the group, and how is the group placed? |

[`review-sheet.md`](review-sheet.md) has example locators and placement questions. A reviewer answers it from the records only.

## Status

The line under the title of each record starts with `Status.` and one of two values.

- **Proposed.** The record states the decision, but the owner must accept it before it binds. A record that holds a public name, an output promise or a licence rule starts as proposed.
- **Accepted.** The decision binds. A change to the decision needs a new record or a change of this record.

An accepted record that uses a name or a rule of a proposed record says so in its status line.

## Checks

Two scripts check that the records and the workspace agree. Each script needs no compile.

- `python3 tools/check_adrs.py` checks the records. It fails in these cases.
  - This index is missing or has no record table. A record has no row in the table of this index.
  - A file of this folder links to a file that does not exist. The check reads the file part of each relative link, also of a link out of this folder.
  - A file in this folder has a name that is not a record name, `README.md` or `review-sheet.md`.
  - The first line of a record is not a `# ` title. The first line with text under the title is not `Status. Proposed.` or `Status. Accepted.`, with more text after it when necessary.
  - A record has no `## Context`, `## Decision`, `## Reasons` or `## Rejected options` section.
  - [0008](0008-storage-modes.md) or [0002](0002-locators.md) is missing. 0008 has no section for one of the three storage modes.
  - A row of the test vectors of 0002 does not have 4 cells, has no result or two results, or has the same input as a different row.
  - A vector input with no `#` does not have the input as its path, or it has a part or an error.
  - A vector holds a raw control character, and not the form `\uXXXX`.
- `python3 tools/adr/check_crates.py` compares the tables of [0006](0006-crates.md) and [0005](0005-four-planes.md) with `cargo metadata --format-version 1 --no-deps`. It fails in these cases.
  - A crate has no row, or a planned crate has no row in the layer table.
  - A dependency goes up a layer. Normal, build and dev dependencies all count.
  - A link between formats is not in the fixed list, or it has more than one hop.
  - An allowlist entry names a dependency that no longer exists.
  - A split crate has a different layer from its parent, or an allowed dependency of a planned crate has no row or is a split crate of a different crate.
  - A crate uses a build-only dependency as a normal or dev dependency.
  - A crate in layers 0, 1 or 2 reaches the model crates of two planes, and it owns no arrow between them. A pair of planes has more than one arrow owner.
  - A crate of the table "Disallowed methods" of 0006 has no `clippy.toml` entry for a method, does not repeat a key of the root `clippy.toml`, or does not deny `clippy::disallowed_methods`.
  - A table that the check reads is missing, or has two rows for one key. A row has the wrong count of cells, a crate cell does not name one crate, a layer is unknown, or a model row does not name one plane. Each of these is an input error, with the exit code 2.

The tests of both scripts are in `tools/adr/`. Run them with `python3 -m unittest discover -s tools/adr`.

## Add a record

1. Use the sections `Context`, `Decision`, `Reasons` and `Rejected options` of an existing record.
2. Add `Not decided` when a part of the question stays open, and name who decides it.
3. Add `Later records` when a later record must decide a related question. Say in one sentence what that record decides.
4. Give the file the next free number, for example `0011-name.md`.
5. Add a row for the file to the table of this index.
6. Run `python3 tools/check_adrs.py`.
