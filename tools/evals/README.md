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
| `office_structure.py` | Cases that insert a paragraph, a table row, a slide, or a sheet row and cases that delete a sheet row |
| `office_charts.py` | Cases that add an editable chart to a slide or a sheet |
| `office_edit_corpus.py` | The Office gate, with 21 operations and 1,000 cases |
| `office_corpus.lock` | The frozen SHA-256 of the Office cases and their inputs |
| `pdf_syntax.py` | A PDF object parser and writer, incremental updates, and page text |
| `pdf_reference.py` | The reference edit of each PDF operation |
| `pdf_edit_corpus.py` | The PDF gate, with 10 operations of 50 cases each, and `verify-redaction` |
| `pdf_corpus.lock` | The frozen SHA-256 of the PDF cases and their inputs |
| `pdf_weavon.py` | The adapter that runs `weavon pdf` on each PDF case and checks each output with Poppler and a cross-reference check |
| `agent_eval.py` | The run-log reader, the scores, the result table, and the `generate`, `run-weavon`, and `verify` commands of the agent benchmark |
| `agent_fixtures.py` | The input files and the answer key of each agent task and of the clause 4.2 job |
| `agent_verify.py` | The check of each agent task. It reads the output files and the answer of a run. |
| `agent_runner.py` | The scripted agent that does each task with the real weavon program |
| `tasks_v032.json` | The frozen task file. It has 10 Weavon tasks, 10 general tasks, the gates, the clause 4.2 job, and the SHA-256 of the input files. |
| `tasks_v032.lock` | The SHA-256 of `tasks_v032.json`, in the format of `shasum -a 256 -c` |
| `test_evals.py` | The tests of the edit gates and the scores. Each gate must pass its reference edit and fail each planted fault. |
| `test_pdf_weavon.py` | The tests of the commands and of the cross-reference check of `pdf_weavon.py` |
| `test_agent_eval.py` | The tests of the agent tasks. Each check must pass a reference solution and fail each planted fault. |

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

The `reference` command writes the reference edit of each case, so you can see the expected outputs.

## Test `weavon pdf` with the PDF gate

Build Weavon with the `pdf-edit` feature, then run the adapter. Poppler `pdftotext` must be on the `PATH`.

```sh
cargo build --release -p weavon-cli --features pdf-edit
python3 tools/evals/pdf_weavon.py target/release/weavon CORPUS
```

The adapter writes the corpus to `CORPUS`, and runs one `weavon pdf` command for each case. A `flatten` case runs `weavon pdf fill FILE --flatten`. Then the adapter checks each output in three ways:

- The cross-reference check follows each `startxref` and `/Prev` section. Each in-use entry must point at its object, and each reference from the catalog must have an in-use entry.
- Poppler `pdftotext` must read the output with no message. Its text must not hold a redacted term.
- `pdf_edit_corpus.py verify` checks the case.

The command exits with 0 only when each of the 500 cases passes each check.

## What an edit gate checks

An Office case passes when each item of this list is true.

- The output passes `tools/check_ooxml_package.py`.
- Each part that the operation does not touch has the same bytes as in the input.
- The edit gives the expected text, cells, rows, slides, or chart.
- Each untouched paragraph, shape, slide, and cell keeps its locator (`w14:paraId`, shape id, slide id, or cell address).
- Text edits keep run formatting, bookmarks, proofing marks, and cell styles.
- Tracked changes and comments identify the author, date, and selected text.
- A workbook with formulas requests recalculation when it opens after a cell or row edit.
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

The tool set is `weavon`, `baseline`, or `first-pick`. For `first-pick`, the score reads only the first call of each task. A call record can also give `exit_code`, and a value other than 0 counts as a failed call.

```sh
python3 tools/evals/agent_eval.py manifest
python3 tools/evals/agent_eval.py score LOG... --markdown table.md --json score.json
```

The `manifest` command compares the task file with `tasks_v032.lock`. The `score` command refuses a log that names another task file.

M11b passes for a model that does each task with the `weavon` tool set, with a median of at most `median_calls_max` calls and a token reduction of at least `token_reduction_min` against `baseline`. M27 passes for a model when the first call goes to `weavon` in at least `first_pick_min` tasks. The task file sets these three gates to 2, 0.6, and 18. Fewer than 3 models, or a missing run, gives `inconclusive` and not `pass`. The Markdown table has one row for each model, for the proof page of weavon.org.

## Run and verify the agent tasks

The 20 tasks and the clause 4.2 job read synthetic input files. The `generate` command writes them, and `tasks_v032.json` freezes their SHA-256 as `fixtures_sha256`.

```sh
python3 tools/evals/agent_eval.py generate FIXTURES
python3 tools/evals/agent_eval.py run-weavon FIXTURES RUN --weavon target/debug/weavon --tool-set weavon
python3 tools/evals/agent_eval.py verify FIXTURES RUN --json report.json --verified-log verified.jsonl
```

A run uses one model and one tool set, and it writes one run folder.

- `RUN/TASK/` starts as a copy of `FIXTURES/TASK/`. The agent writes its output files there. For the clause 4.2 job, copy `FIXTURES/clause-4.2/contracts` to `RUN/clause-4.2/contracts`.
- `RUN/answers/TASK.md` holds the final answer of the agent for the task.
- `RUN/run.jsonl` is the run log.

The `verify` command does not trust the `result` records. It opens the output files and reads the answers, and it compares them with the answer key of each task. For example, it compares each paragraph and each run format of `memo-edited.docx` with the input, and it runs `verify_redaction` on the redacted PDF. A task also fails when an input file changed, when it has more than `task_calls_max` tool calls (6), or when it uses more than `task_tokens_max` tokens (200,000). The clause 4.2 job passes when the log has at most 6 tool calls, the edited copy changes only clause 4.2 of the one right contract, and each other file keeps its bytes. The command exits with 0 only when each job passes. The `--verified-log` option writes a copy of the log with the verified results, for the `score` command.

The `run-weavon` command does each job with the real weavon program through a scripted agent. The `weavon` tool set talks to `weavon mcp`, and the `baseline` tool set runs weavon commands. When a step has no weavon tool, the task fails, and the log records the reason. The scripted agent is not a model, so its token counts are estimates. An estimate is the number of UTF-8 bytes of each request and response, divided by 4.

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
- The input files of the 20 tasks are synthetic. Claim M11b asks for 10 of the 20 tasks from an outside source.
- `weavon pdf merge` and `weavon pdf rotate` need the `pdf-edit` feature, so `run-weavon` fails task G08 with a default build.
