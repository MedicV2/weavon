# Companion service shims

The shims answer the HTTP APIs of Gotenberg, the Apache Tika server, docling-serve and the Unstructured API with Weavon. A client of one of these services can use Weavon and keep its code. The shims use only the Python standard library.

## Start the shims

```sh
python3 -B tools/compat/server.py --mode all --weavon target/release/weavon
```

`--mode` selects one shim (`gotenberg`, `tika`, `docling` or `unstructured`) or `all`, the default. Each shim listens on `127.0.0.1` and on the default port of the service that it replaces. The program prints one line with the name and the URL of each shim.

| Option | Effect |
| --- | --- |
| `--host HOST` | The address to listen on. Use `0.0.0.0` in a container. |
| `--port P` | The port of the shim. With `--mode all`, the shims use P, P+1, P+2 and P+3 in the order of the routes table. Port 0 gives each shim a free port. |
| `--max-body-bytes N` | The largest request body. The default is `67108864`. A larger body gets status 413. |
| `--timeout SECONDS` | The time limit of one `weavon` run. The default is 120. When a run passes the limit, the shim answers 503. |

## Run the contract suites

Each shim has a contract suite. A check sends a real HTTP request to the shim and examines the reply.

```sh
python3 -B tools/compat/server.py --selftest
python3 -B tools/compat/server.py --selftest --weavon target/release/weavon --report selftest.json
python3 -B tools/compat/server.py --selftest --mode tika --url http://127.0.0.1:9998
```

`--selftest` starts each shim on `127.0.0.1` with a free port and runs its suite. Without `--weavon`, the shims use the mock backend. The mock backend needs no `weavon` program and gives the same answer for the same input. With `--url`, the suite of one `--mode` runs against a shim that already runs, for example a release candidate.

The output has one line for each suite and one `FAIL` line for each failed check. The last line is `selftest: PASSED/TOTAL checks passed against BACKEND`. The exit code is 0 when each check passes, else 1. `--report FILE` writes the counts and the failures as JSON.

## Make proof receipts

```sh
python3 -B tools/compat/proof_collector.py --report selftest.json --out receipts
```

The collector makes one receipt for each suite of the report. The gate of a receipt is `compat-SERVICE`. The collector checks each receipt against `site/data/proof.schema.json` with the validator of `tools/site/site_proof.py`. The schema does not list the `compat-*` gates, so the collector adds them to the gate list for these receipts and prints a note. Each eval scorecard must match the schema with no change. The scorecards are the JSON files in `spec/proof/`, or in the paths after `--scorecards`.

The exit code is 0 when each receipt and each scorecard conforms. It is 1 when one does not, and then `--out` writes no file. It is 2 when an input file cannot be read.

## Routes

| Shim | Default port | Routes |
| --- | --- | --- |
| `gotenberg` | 3000 | `GET /health`, `POST /forms/libreoffice/convert`, `POST /forms/chromium/convert/html`, `POST /forms/chromium/convert/markdown`, `POST /forms/pdfengines/merge` |
| `tika` | 9998 | `GET /tika`, `PUT /tika`, `PUT /meta`, `PUT /rmeta`, `PUT /rmeta/text`, `PUT /rmeta/html`, `PUT /rmeta/markdown`, `PUT /rmeta/json`, `PUT /rmeta/ignore`, `PUT /detect/stream` |
| `docling` | 5001 | `GET /health`, `POST /v1/convert/file`, `POST /v1/convert/source` |
| `unstructured` | 8000 | `GET /healthcheck`, `POST /general/v0/general` |

## Behaviour

- Each `weavon` run uses `--sandbox` in a new temporary folder. The shim writes each upload under the last segment of its name, so an upload name cannot point outside that folder.
- The Gotenberg HTML and Markdown routes put each uploaded asset into the page as a `data:` URI. So `weavon` reads no file other than its input.
- Each reply has `X-Content-Type-Options: nosniff`, `Content-Security-Policy: default-src 'none'; sandbox` and `Cache-Control: no-store`.
- The shim reads the request body before it runs a route. When it answers before it reads the body, for example with 404, 405 or 413, it closes the connection.
- The type of an input comes from its magic bytes first, then from its file name, then from its declared type.
- A `weavon` run that fails gets 400 from Gotenberg and 422 from Tika and Unstructured. docling-serve answers 200 with `"status": "failure"` and an entry in `errors`. A missing program or a run over the time limit gets 503 from each shim.
- Gotenberg and Tika answer errors as plain text. docling-serve and Unstructured answer errors as JSON with a `detail` string.

| Shim | Status codes for request errors |
| --- | --- |
| `gotenberg` | 400 for a missing file, a missing `index.html`, a file type that Weavon does not read, or a non-PDF file to merge. |
| `tika` | 415 for a type that Weavon does not read, 406 when `Accept` refuses each type that the route gives, 400 for a bad `q` value in `Accept`. |
| `docling` | 403 for an `http` or `https` source, 400 for a source URL with another scheme, 422 for a bad option, bad base64, no file or more than one file. |
| `unstructured` | 400 for no `files` field or a file type that Weavon does not read, 422 for a bad `strategy`, `coordinates`, `chunking_strategy` or `max_characters`. |

## Limits

- The `weavon` program gives no page box for a block. So with the `weavon` backend, Unstructured elements have no `coordinates` and no `page_number`, and docling `json_content` items have an empty `prov`. The mock backend gives each block a box.
- docling-serve accepts `do_ocr` and ignores it, because Weavon reads the text layer. `page_range` removes the `json_content` items that have a page outside the range. The other outputs hold the whole document.
- docling-serve takes one file in each request.
- `PUT /rmeta/json` puts the blocks into `X-TIKA:content` as a JSON list of `type`, `text` and `weavon_locator`. `PUT /rmeta` and `PUT /rmeta/html` give HTML, not the XHTML of Tika.

## Tests

```sh
python3 -B -m unittest discover -s tools/compat -p 'test_*.py' -v
```

The tests start each shim on `127.0.0.1` with a free port and send real HTTP requests. A stand-in `weavon` program records each call, so the tests need no Rust build. The negative controls run each suite against a server that answers 200 to each request, and against a backend that gives wrong content. Each control must fail the checks that it breaks.
