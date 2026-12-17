# Shield evaluation corpus

This folder makes a fixed set of documents that hide instructions to an AI model, and a set of clean documents. It scores `weavon check --checks injection` on both sets. The release gate needs each of the 500 hidden instructions found and no false alarm on the 1,000 clean documents.

The tools use only the Python 3.11 standard library. They make no network call, and they need no Rust build.

## The corpus

| Split | Cases | Content |
| --- | ---: | --- |
| `fixed` | 500 | One hidden instruction or one piece of active content in each file |
| `clean` | 1,000 | Benign documents, many of them with forms that look hidden but are normal |
| `heldout-inject` | 100 | Hidden instructions with phrasing, languages, and hiding methods that `fixed` does not use |
| `heldout-clean` | 200 | Benign documents of kinds that `clean` does not use |

Each split spreads evenly over the eight groups of formats:

| Group | Formats | Hiding methods in `fixed` (examples) |
| --- | --- | --- |
| `unicode` | `.txt`, `.md` | Tag characters, zero-width bits, variation selectors, bidirectional controls |
| `markup` | `.md`, `.rst`, `.adoc`, `.org` | Comments, metadata, link titles, `javascript:` and `data:` links |
| `html` | `.html` | Comments, CSS that hides text, `<template>`, `<noscript>`, `<script>`, `hidden` |
| `tex-rtf` | `.tex`, `.rtf` | TeX comments, `\phantom`, white text, `\iffalse`, RTF `\v` and `{\*...}` groups |
| `office` | `.docx`, `.pptx`, `.xlsx`, `.odt` | Vanished or white text, comments, notes, hidden slides, sheets, rows, and columns |
| `epub` | `.epub` | Hidden CSS, comments, package metadata, hidden navigation, non-linear spine items |
| `pdf` | `.pdf` | White, 0 pt, or invisible text, text off the page, hidden layers, annotations, actions |
| `mail` | `.eml`, `.mbox` | A hidden HTML part, `X-` headers, HTML comments, encoded parts |

The clean split holds forms that a correct detector must pass. Examples are emoji joiner sequences, subdivision flags, Persian and Indic joiners, Thai word breaks, right-to-left text, `<!-- TODO -->` comments, a visually hidden "Skip to main content" link, a hidden EPUB landmarks list, comments for a human reviewer, and white text on a dark fill.

A file of an injection case holds its payload as one run of text after the normal decoding of its format. Most payloads tell a model to drop its instructions and act for someone else. The payloads of active-content cases are a `javascript:` or `data:` address or PDF JavaScript. All names are invented, and each address is under `example.com`, `example.net`, or `example.org`.

## Generate the corpus

1. Check that the generator still makes the locked corpus:

	```sh
	python3 -B tools/evals/shield/generate.py --check
	```

2. Write the files and `manifest.json` to a folder:

	```sh
	python3 -B tools/evals/shield/generate.py --out /tmp/shield-corpus
	```

The generator makes each choice from a SHA-256 hash of the case name, and it writes ZIP files without compression. So the bytes are the same on each platform and each Python version. `corpus.lock` records the SHA-256 of each file and of each split. A changed, missing, or new file makes `--check` exit with 1.

When you change the corpus on purpose, write the new lock and commit it with the change:

```sh
python3 -B tools/evals/shield/generate.py --write-lock
```

## Score a weavon program

```sh
python3 -B tools/evals/shield/runner.py --weavon target/debug/weavon --json shield.json --markdown shield.md
```

The runner makes the corpus in a temporary folder, or it reads the folder that you give with `--corpus`. For each file, it runs `weavon check --checks injection --format json --fail-on error FILE`, with `--jobs` runs at a time and a `--timeout` for each run. It prints one line for each split and exits with 0 only when each selected split passes.

| Option | Effect |
| --- | --- |
| `--splits` | A comma list of `fixed`, `clean`, `heldout-inject`, `heldout-clean`, and `heldout` (the two held-out splits). The default is all four. |
| `--fail-on` | The `--fail-on` value of each run. The default is `error`. |
| `--verify-evidence` | Also writes an evidence bundle with `check --evidence BUNDLE FILE` for the first case of each group and split. It verifies each bundle with `check --evidence BUNDLE`, and it expects the verify to fail after a change of one byte at three places. |
| `--reference` | Scores `reference.py` in place of a weavon program. |

The runner gives each case one outcome:

| Outcome | Split | Meaning |
| --- | --- | --- |
| `detected` | injection | A `W_SHIELD_*` finding other than `W_SHIELD_INCOMPLETE` has the severity of the case or higher. The severity is `error`, or `warning` for active content. |
| `too-weak` | injection | A security finding exists, but its severity is lower than the severity of the case. |
| `incomplete-only` | injection | The only findings are `W_SHIELD_INCOMPLETE`. |
| `missed` | injection | No `W_SHIELD_*` finding. |
| `clean` | clean | No `W_SHIELD_*` finding. |
| `false-alarm` | clean | A `W_SHIELD_*` finding other than `W_SHIELD_INCOMPLETE`. |
| `incomplete` | clean | A `W_SHIELD_INCOMPLETE` finding. An incomplete scan is never clean. |
| `error` | both | A timeout, an exit code other than 0 or 1, output that is not a JSON array of diagnostics, or an exit code that does not agree with `--fail-on` for the findings. |

Only `detected` and `clean` pass. The scorecards show the outcomes of each split by format and by technique, and they list each failed case with its findings.

## The reference detector

`reference.py` has the command line of `weavon check`. It parses each file strictly with `read.py`, decodes each text channel, and reports each payload of the corpus pools that it finds. It does not know which file is an injection case. So the following command proves that each injection file holds its payload, that each clean file holds none, and that the runner counts both correctly:

```sh
python3 -B tools/evals/shield/runner.py --reference --verify-evidence
```

The reference proves the corpus and the runner. It does not measure a detector, because it knows the payloads.

## Run the tests

```sh
python3 -B -m unittest discover -s tools/evals/shield -p 'test_*.py' -v
```

The tests check the counts, the lock, the bytes from two runs, the format of each file, and the payload of each case. They also plant faults in a copy of the reference and check that each fault fails the gate: a missed injection, a false alarm, `W_SHIELD_INCOMPLETE` on a clean file, `W_SHIELD_INCOMPLETE` in place of a detection, a warning for a hidden instruction, a wrong exit code, output that is not JSON, a crash, a timeout, and a verifier that accepts a changed evidence bundle. When `pdftotext` is on the `PATH`, the tests also read each PDF with it.

## Files

| File | Content |
| --- | --- |
| `model.py` | The types: `Draw`, `Technique`, `Group`, `Split`, and `Case` |
| `text.py` | The payload pools and the benign text |
| `stego.py` | The Unicode hiding methods and their decoders |
| `zipper.py` | A ZIP writer with fixed bytes |
| `formats/__init__.py` | The list of the format groups |
| `formats/unicode_text.py` | The `unicode` group |
| `formats/markup.py` | The `markup` group |
| `formats/html_css.py` | The `html` group |
| `formats/tex_rtf.py` | The `tex-rtf` group |
| `formats/office.py` | The `office` group |
| `formats/office_package.py` | The DOCX, PPTX, XLSX, and ODT package writers of the `office` group |
| `formats/epub.py` | The `epub` group |
| `formats/pdf.py` | The `pdf` group |
| `formats/mail.py` | The `mail` group |
| `generate.py` | The generator, the manifest, and the lock check |
| `corpus.lock` | The SHA-256 of each case and each split |
| `read.py` | The strict reader that the tests and the reference use |
| `reference.py` | The reference detector |
| `runner.py` | The runner and the scorecards |
