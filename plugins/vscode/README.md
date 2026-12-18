# Weavon for VS Code

This extension brings Weavon into the editor. You can convert the open document to more than 10 formats, export a PDF with no TeX installed, see lint findings as squiggles in the Problems panel, format Markdown, and write a redline of two versions of a document.

You can also find text that tells an AI model what to do, build a project, and open a Weavon address.

The extension runs the `weavon` program that you already have. It has no npm dependencies, and it passes each file name to `weavon` as one argument with no shell in between, so a file name can never run as a command.

## Install

Install the `weavon` program first. The [integrations guide](https://github.com/weavon/weavon/blob/main/docs/INTEGRATIONS.md) shows each way to get it. Then build the extension package and install it.

```sh
cd plugins/vscode
npx @vscode/vsce package
code --install-extension weavon-0.3.1.vsix
```

## Commands

Open the Command Palette and type Weavon to see the commands.

| Command | What it does |
| --- | --- |
| `Weavon: Convert Current Document...` | Asks for an output format and a file name, then converts the document. |
| `Weavon: Export PDF Without TeX` | Writes a PDF next to the document with the built-in PDF engine. |
| `Weavon: Lint Current Document` | Checks the document and shows each finding in the Problems panel. |
| `Weavon: Format Markdown` | Rewrites the Markdown document in the canonical Weavon form. |
| `Weavon: Semantic Diff Against File...` | Compares an older file with the open document and writes an HTML, Word, PDF or CriticMarkup redline. |
| `Weavon: Check for Prompt Injection` | Runs `weavon check --checks injection` and shows each finding in the Problems panel, with its code, its rule and its place. |
| `Weavon: Build Project` | Runs `weavon build` in the workspace folder, which builds each target of `weavon.yaml`. The Cancel button of its notification stops the build. |
| `Weavon: Open Address...` | Opens the file of an address such as `notes.md#b12`, `report.pdf#p3` or `book.xlsx#Sales/A1:F40`. For a text file, the cursor moves to the start of the block. If the server gives no location, the cursor moves to the start of the file. |

Weavon is also a Markdown formatter. Pick it with Format Document With, or set it as the default formatter for Markdown.

```json
"[markdown]": { "editor.defaultFormatter": "weavon.weavon" }
```

A document with unsaved changes works too. The extension sends the text in the editor to `weavon`, so you see the result of what is on the screen.

An address can have the SHA-256 of its file after it, as `weavon mcp` gives it in `revision.source_sha256`. Then Open Address opens the file only when the file has that SHA-256, and else shows `E_ADDRESS_STALE`.

```text
notes.md#b12 6c8ca125ebcf84778f03a39e971a53df3f886adf2a6c1759f64107f8347d51a7
```

## Settings

| Setting | Default | What it does |
| --- | --- | --- |
| `weavon.binaryPath` | `weavon` | The program to run. A plain name is looked up on the PATH. |
| `weavon.lintOnSave` | `true` | Checks Markdown, reStructuredText, Org, LaTeX and HTML documents each time you save them. |

## Develop

The tests run the extension against the real `weavon` program with a small stand-in for the VS Code API.

```sh
WEAVON_BIN="$(command -v weavon)" node --test plugins/vscode/test/extension.test.js
```
