# OCR accuracy and runtime benchmark

`bench_ocr.py` measures the character error rate (CER) and the runtime of `weavon-ocr` for `en`, `zh-Hans`, `zh-Hant`, `ja`, and `ko`. It uses the Python 3.11 standard library only.

## Run the benchmark

Build `weavon-ocr`, then run the reference backend on the generated pages:

```sh
python3 tools/bench/ocr/bench_ocr.py run --bin PATH/weavon-ocr --out report.json
```

The command writes one clean page and one degraded page for each language to a new temporary folder. It gives each page 3 times to each backend. Then it prints a table and writes the full JSON report to `report.json`.

- To keep the generated pages in a known folder, add `--work DIR`.
- To write the pages without a run, use `python3 tools/bench/ocr/bench_ocr.py generate --work DIR`. The same command always writes the same bytes.
- To compare a different backend, add `--backend NAME=COMMAND`, for example `--backend onnx="PATH/weavon-ocr --runtime onnx --pack DIR --lang ja"`. Each backend reads one page on standard input and writes one Pandoc JSON document on standard output.
- To change the run count, add `--runs N`. A run that takes longer than `--timeout` seconds (default 300) fails.

## Use real scans

Put the pages in one folder and run with `--fixtures DIR`. The folder holds:

- `manifest.json`, for example `{"scan-1": {"lang": "ja", "condition": "clean"}}`. The condition is `clean` or `degraded`.
- One image for each page in the manifest: `NAME.png`, `NAME.pgm`, `NAME.ppm`, `NAME.jpg`, `NAME.jpeg`, or `NAME.pdf`.
- `NAME.txt` with the ground truth of each page.
- `dict.txt`, only for `--bin`. The reference backend reads this dictionary.

## Gates

The CER of a page is the Levenshtein edit distance between the output text and the ground truth. The benchmark divides it by the length of the ground truth. The benchmark counts Unicode code points after NFC normalization, and folds each run of white space to one space.

| Condition | Gate |
| --- | --- |
| `clean` | CER below 0.01 for each language, and for all clean pages together |
| `degraded` | CER below 0.03 for each language, and for all degraded pages together |

A run fails when it exits with a code other than 0, times out, or writes no valid Pandoc JSON. A failed run gives CER 1.0 for its page and fails the gate. When a page has more than one run, the worst run counts.

The command exits with 0 when each backend passes each gate, 1 when a gate fails, and 2 for a usage or input error. The report names the backends that pass and, of these, the backend with the lowest median page time. The time of a page is the wall time of the child process. The peak memory is the maximum resident set size of the child in bytes.

## Generated pages

The generator draws the reference code glyphs that the reference backend of `weavon-ocr` reads. [`plugins/ocr/README.md`](../../../plugins/ocr/README.md) defines the glyphs and the dictionary format. `corpus.json` holds the sample text of each language. Each page has 2 or 3 paragraphs and 300 or more characters, so one wrong character adds about 0.003 to the CER.

A degraded page gets these changes, in this order, from a fixed seed for each page:

1. A rotation between 0.5 and 3.0 degrees, with bilinear sampling and white fill.
2. A Gaussian blur with sigma 1.0 px.
3. A contrast drop to ink 70 and paper 190.
4. Gaussian noise with sigma 12.
5. Salt and pepper on 2 of each 1000 pixels.

## Tests

```sh
python3 -B -m unittest discover -s tools/bench/ocr -p 'test_*.py' -v
```

The tests use small pages and fake backends, and need no Rust binary.
