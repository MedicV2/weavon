# Verify citations with Weavon

Use `weavon-grounding` to find a chunk in its source, inspect a crop, and export the results. The package runs outside the Weavon binary.

## Install the command

Use Python 3.11 or later. Run this command at the repository root in a virtual environment.

``` sh
python3 -m pip install -e tools/grounding
```

Put `weavon` on your search path or set `WEAVON_BIN` to its absolute path. Install the Poppler commands `pdftoppm` and `pdftotext` for source page images. The toolkit calls these programs locally.

## Check a citation

Create a PDF and extract its chunks. The first chunk has index `0`.

``` sh
weavon-grounding synth --profile invoice --seed 42 --n 1 --out sample
cd sample
weavon chunk invoice-0001.pdf > chunks.jsonl
weavon-grounding locate chunks.jsonl --source invoice-0001.pdf --id 0 --render png --margin 6 -o crop.png
weavon-grounding overlay chunks.jsonl --source invoice-0001.pdf -o review.pdf
weavon-grounding overlay chunks.jsonl --source invoice-0001.pdf -o review.html
```

You can also use `weavon extract FILE -t chunks`. The toolkit reads `index` and `markdown` or `id` and `text`. Give each chunk a unique ID.

Save the `locator` string that `locate` prints. Use `--locator STRING` in place of `--id` to check the same citation again. The string contains the SHA-256 digest of the source and a digest of the chunk identity, text, address, and supplied coordinates. If either digest changes, the command fails. For a unique positional address, use `--locator ADDRESS --expect-sha256 HEX` with the saved `source_sha256`. An ID alone selects the current revision. Use `export --source FILE` to save the revision with each chunk.

For an exact crop, supply `page`, `page_width`, `page_height`, `coord_origin`, and `bbox` in the chunk. Pages start at 1. Use points for the dimensions, the margin, and the box `[x0,y0,x1,y1]`. Use `top-left` or `bottom-left` for the origin. The output uses the top left. Images have two pixels per point.

Without a box, the toolkit looks for the words in reading order. It uses the original PDF or a PDF that Weavon renders from the document. The report identifies each view. For a match across pages, `locate` shows the first page. Use `--page N` to select another page. Each overlay shows one citation per page or panel. Use `--id` to restrict an overlay.

A **Text context** preview shows the extracted text in a new layout when the words have no page match or the renderer is absent. This view does not establish source coordinates. Its bitmap font uses uppercase Latin letters, digits, and basic punctuation. Without Poppler, the **Synthetic layout** view checks the PDF bytes and draws the text at the recorded positions. Other documents with explicit boxes require Poppler.

## Generate labelled examples

Choose `invoice`, `contract`, or `report`. Each document gets a PDF, a JSON file with expected fields and tables, and a JSON Lines file with one box per label. Cell rows and columns start at zero. The same seed, profile, and document number give identical bytes. Use the labels directly to inspect a field.

``` sh
weavon-grounding locate invoice-0001.jsonl --source invoice-0001.pdf --id Balance --render png -o balance.png
```

## Export chunks and tables

Run these commands in the sample directory.

``` sh
weavon-grounding export chunks.jsonl --source invoice-0001.pdf -o chunks.arrow
weavon extract invoice-0001.pdf -t json > extract.json
weavon-grounding export extract.json --mode tables -o tables.parquet
weavon-grounding queue chunks.jsonl --threshold 0.8 -o queue.jsonl
```

Use `.jsonl`, `.arrow`, `.arrows`, or `.parquet`. The Arrow files are IPC streams. The binary formats store UTF-8 columns named `id`, `address`, `kind`, `text`, and `attributes`. Parse `attributes` as JSON to recover the remaining fields. The writer checks a full round trip. In Python, `weavon_grounding.decode(data)` checks the bytes and returns the original records for these exports.

The queue includes scores below the threshold. A missing score gets zero and the reason `Missing confidence`. The command sorts by confidence, reason, and ID. It also writes `queue.html` beside `queue.jsonl`.

| Mode | Input | Result |
|----|----|----|
| `chunks` | Chunk JSON Lines | One record per chunk |
| `tables` | Extraction JSON | One record per table with its headers and rows |
| `sheets` | Spreadsheet extraction JSON | One tab-separated representation per table |
| `slides` | PPTX file | One chunk per slide |
| `images`, `figures` | Chunks with inline Markdown images | Image addresses with alternative text or captions |
| `thread` | Email file in MIME format | Messages split at reply markers with a shared thread ID |

## Use full-document offsets

The half-open ranges `char_start` to `char_end` and `token_start` to `token_end` start at zero. A character is a Unicode code point. Each word or punctuation mark is a token. The toolkit joins chunk text with blank lines and removes shared text where block ranges overlap. Supply `--document FILE` to align the chunks against an exact UTF-8 text instead. Each chunk must occur in order in that text.

To embed the whole document before you pool the tokens for each chunk, pass a trusted command with `--embed COMMAND`. It receives one JSON object on standard input. The object contains `document`, character ranges in `tokens`, and token ranges in `spans`. Return a JSON array of equal-length numeric vectors on standard output, one per chunk. The command runs without a shell. In Python, call `weavon_grounding.enrich(rows, document=None, embed=callback)`. The callback receives the document and token spans. The function returns the document and enriched rows.

## Run the tests

At the repository root, run `python3 -m unittest discover -s tools/grounding`. The tests use the Python standard library. They exercise the module entry point in `weavon_grounding/__main__.py` and the installed command in `weavon_grounding/cli.py`. Set `WEAVON_BIN` or build the CLI in the Cargo target directory to include real conversions. The tests never start a build.
