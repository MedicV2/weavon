# Release evaluations

This folder holds the release checks that measure an editor and an agent, and not a converter. The checks use only the Python standard library (Python 3.11 or later), and they make the same files on each run.

- The Office edit gate has 1,000 cases (claims M11c, M11f, and M39).
- The PDF edit gate has 500 cases (claim M11c, and the tag rule of M14).
- The agent benchmark has 20 tasks and the clause 4.2 job (claims M11b and M27).

## Files

| File | Content |
| --- | --- |
| `corpus.py` | The case record, the command line, and the report that both edit gates share |
| `ooxml.py` | ZIP and XML helpers that read and write OOXML packages and compare their parts |
| `office_text.py` | Text cases that replace a phrase split across runs in DOCX, PPTX, and XLSX, and cases that set a cell |
| `office_structure.py` | Cases that insert a paragraph, a table row, a slide, or a sheet row |
| `office_charts.py` | Cases that add an editable chart to a slide or a sheet |
| `office_edit_corpus.py` | The Office gate, with 18 operations and 1,000 cases |
| `office_corpus.lock` | The frozen SHA-256 of the Office cases and their inputs |
| `pdf_syntax.py` | A PDF object parser and writer, incremental updates, and page text |
| `pdf_reference.py` | The reference edit of each PDF operation |
| `pdf_edit_corpus.py` | The PDF gate, with 10 operations of 50 cases each, and `verify-redaction` |
| `pdf_corpus.lock` | The frozen SHA-256 of the PDF cases and their inputs |
| `agent_eval.py` | The run-log reader, the scores, the result table, and the clause 4.2 job |
| `tasks_v032.json` | The frozen task file. It has 10 Weavon tasks, 10 general tasks, the gates, and the clause 4.2 job. |
| `tasks_v032.lock` | The SHA-256 of `tasks_v032.json`, in the format of `shasum -a 256 -c` |
| `test_evals.py` | The tests. Each gate must pass its reference edit and fail each planted fault. |

## Test an editor with an edit gate

1. Write the corpus.

	```sh
	python3 tools/evals/office_edit_corpus.py generate CORPUS
	```

2. Run the editor once for each record in `CORPUS/cases.json`. The record names the operation (`op`), its arguments (`params`), the input files, and the output file. A merge case has two inputs, `inputs/ID.pdf` and `inputs/ID-2.pdf`.
3. Write each edited file to `OUTPUTS/ID.EXT`.
4. Verify the outputs.

	```sh
	python3 tools/evals/office_edit_corpus.py verify CORPUS OUTPUTS --report report.json
	```

The command prints one line for each fault. The last line gives the number of cases that pass and the first 12 hex digits of the corpus SHA-256. It exits with 0 when each case passes and with 1 when a case fails or an input file changed. The JSON report counts the cases that pass for each tag value, for example each operation and each file type. It also lists each fault.

For the PDF gate, use `pdf_edit_corpus.py` with the same commands. To check one redacted file, run `pdf_edit_corpus.py verify-redaction FILE TERM...`.

Weavon has no `weavon edit` or `weavon pdf` command yet. So no adapter connects the gates to Weavon. The `reference` command writes the reference edit of each case, so you can see the expected outputs.

## What an edit gate checks

An Office case passes when each item of this list is true.

- The output passes `tools/check_ooxml_package.py`.
- Each part that the operation does not touch has the same bytes as in the input.
- The edit gives the expected text, cells, rows, slides, or chart.
- Each untouched paragraph, shape, slide, and cell keeps its locator (`w14:paraId`, shape id, slide id, or cell address).
- A chart takes its values from sheet cells through a formula, and the cells equal the cached values.

A PDF case passes when each item of this list is true.

- The output gives the expected pages, page boxes, rotation, text, and form values.
- Each kept page has the same content stream after decoding.
- A tagged input keeps its structure tree.
- An incremental edit keeps the input as a byte prefix and changes no object outside the address.
- An optimized file is smaller than its input.
- A redacted term is not in the file bytes, a decoded stream, a string of any revision, or the text that a page shows. A stream that the check cannot decode, or a font with no Unicode map, gives an inconclusive result and not a pass.

## Score an agent run

A run log is a JSON Lines file. Its first line gives the SHA-256 of the task file, as `tasks_v032.lock` records it.

```json
{"kind": "run", "manifest_sha256": "SHA256"}
{"kind": "call", "model": "M", "tool_set": "weavon", "task": "W01", "program": "weavon", "tool": "inspect"}
{"kind": "usage", "model": "M", "tool_set": "weavon", "task": "W01", "input_tokens": 812, "output_tokens": 64}
{"kind": "result", "model": "M", "tool_set": "weavon", "task": "W01", "success": true}
```

The tool set is `weavon`, `baseline`, or `first-pick`. For `first-pick`, the score reads only the first call of each task.

```sh
python3 tools/evals/agent_eval.py manifest
python3 tools/evals/agent_eval.py score LOG... --markdown table.md --json score.json
```

The `manifest` command compares the task file with `tasks_v032.lock`. The `score` command refuses a log that names another task file.

M11b passes for a model that does each task with the `weavon` tool set, with a median of at most `median_calls_max` calls and a token reduction of at least `token_reduction_min` against `baseline`. M27 passes for a model when the first call goes to `weavon` in at least `first_pick_min` tasks. The task file sets these three gates to 2, 0.6, and 18. Fewer than 3 models, or a missing run, gives `inconclusive` and not `pass`. The Markdown table has one row for each model, for the proof page of weavon.org.

## Run the clause 4.2 job

```sh
python3 tools/evals/agent_eval.py contracts CORPUS
python3 tools/evals/agent_eval.py workflow CORPUS AFTER LOG
```

The `contracts` command writes 300 contracts (200 DOCX and 100 PDF) and `workflow.json`. Copy `CORPUS/contracts` to `AFTER/contracts`, and let the agent work in `AFTER`. The job passes when the log has at most 6 tool calls, the edited copy changes only clause 4.2 of the one right contract, and each other file keeps its bytes.

## Change a gate

The lock files freeze the cases. A change to a generator changes the corpus SHA-256, and `lock` then fails.

```sh
python3 tools/evals/office_edit_corpus.py lock
python3 tools/evals/office_edit_corpus.py lock --write
python3 tools/evals/agent_eval.py manifest --write-lock
```

Do not change the task file after the first published run. Run the tests after each change.

```sh
python3 -B -m unittest discover -s tools/evals -p 'test_*.py'
```

## Limits

- No test opens an output in Microsoft Office, LibreOffice, `qpdf`, or veraPDF. The gates check the package and the PDF syntax, and not the result in those programs.
- The PDF inputs come from 10 synthetic producer styles. They are not files from real producers.
- The task file has no input files for the 20 tasks yet. Claim M11b asks for 10 of the 20 tasks from an outside source.
