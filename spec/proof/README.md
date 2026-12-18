# Proof receipts

Each JSON file in this folder is the receipt of one check on weavon.org/proof. For each gate, the proof page reads `spec/proof/<gate>.json`. A gate without a file shows "Pending". [`site/data/proof.schema.json`](../../site/data/proof.schema.json) is the schema of a receipt.

## Receipt fields

| Field | Content |
| --- | --- |
| `schema` | The schema version. It is always 1. |
| `gate` | The name of the gate. It is the same as the file name without `.json`. |
| `command` | The command that ran the check |
| `commit` | The Weavon commit that the check measured, as 7 to 40 hexadecimal digits |
| `measured_utc` | The time of the run in UTC, for example `2026-12-17T10:00:00Z` |
| `tool` | The tool that ran the check. For an edit gate or for `eval-agents`, it also names the SHA-256 of the corpus or of the task file. |
| `passed` | The number of cases that pass |
| `total` | The number of cases |
| `threshold` | Optional. The lowest score that passes, when the check has a score. |

## Make receipts

[`tools/site/collect_proof.py`](../../tools/site/collect_proof.py) makes receipts from the JSON reports of runs. Each report gives the receipts in this table.

| Report | Receipts |
| --- | --- |
| `python3 -B tools/compat/server.py --selftest --weavon PATH --report FILE` | `compat-gotenberg`, `compat-tika`, `compat-docling`, `compat-unstructured` |
| `python3 tools/evals/office_edit_corpus.py verify CORPUS OUTPUTS --report FILE` | `eval-office-edits` |
| `python3 tools/evals/pdf_edit_corpus.py verify CORPUS OUTPUTS --report FILE` | `eval-pdf-edits` |
| `python3 tools/evals/agent_eval.py score LOG... --json FILE` | `eval-agents` |
| `python3 -B tools/evals/shield/runner.py --weavon PATH --json FILE` | `eval-shield` |

1. Run the checks and keep their reports.
2. Write the receipts to `spec/proof/`.

	```sh
	python3 -B tools/site/collect_proof.py --write selftest.json office.json pdf.json score.json shield.json \
		--commit COMMIT --measured-utc 2026-12-17T10:00:00Z
	```

3. Run `python3 -B tools/site/build_site.py` so the proof page shows the new receipts.

The compat report records the commit and the time of the run. The eval reports do not record them, so give them with `--commit` and `--measured-utc`.

The collector refuses a report that proves nothing about Weavon:

- a compat report from the mock backend, because the mock backend is not the `weavon` program
- an edit gate report with an input fault, because the run changed an input file
- an edit gate report from a corpus other than the corpus of `tools/evals/office_corpus.lock` or `tools/evals/pdf_corpus.lock`
- an agent score that is inconclusive, because it has too few models or a missing run
- a shield scorecard from `tools/evals/shield/reference.py`, because the reference detector knows the payloads
- a shield scorecard whose cases all pass when the runner still fails the gate, because the evidence check failed

When one report or one receipt fails, `--write` writes no file. Two runs with the same reports write the same bytes.

For `eval-agents`, `total` counts the tasks of each model. `passed` counts the tasks that a model does with the `weavon` tool set, for each model whose median call count and token reduction are within the limits of `tools/evals/tasks_v032.json`.

## Check receipts

```sh
python3 -B tools/site/collect_proof.py --check
python3 -B tools/site/collect_proof.py --check selftest.json pdf.json --commit COMMIT --measured-utc 2026-12-17T10:00:00Z
```

`--check` reads each JSON file in `spec/proof/`. A receipt fails in these cases:

- The file is not JSON, or it does not match the schema.
- The `gate` field and the file name name different gates.
- `passed` is larger than `total`.
- The receipt is stale. A compat receipt counts a different number of checks than the suite has now. An edit gate receipt names a different corpus or case count than the lock file. An agent receipt names a different task file than `tools/evals/tasks_v032.lock`. A shield receipt counts a different number of cases than `tools/evals/shield/corpus.lock`.

With reports, `--check` also fails when the receipt of a report is missing, or when the file differs from the receipt that the report gives.

The exit code is 0 when each receipt passes, 1 when a receipt fails, and 2 when a report cannot be read.

The gates `word-ssim`, `w3c-i18n`, `verapdf`, `visual`, `eval-omnidoc` and `eval-ocr` have no report in the repository yet. `--check` checks their receipt files against the schema only.

## Test the collector

```sh
python3 -B -m unittest discover -s tools/site -p 'test_collect_proof.py'
```

The tests make real reports with the compat selftest, the edit gates, the agent score and the shield runner. They plant missing, corrupt and stale receipts, and each planted fault must fail the check.
