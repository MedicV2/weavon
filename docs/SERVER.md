# HTTP and CGI server

Weavon includes a zero-dependency HTTP/1.1 and CGI conversion server in the `weavon-server` crate. You can run it as a drop-in replacement for `pandoc-server` and `pandoc-server.cgi`, or run `weavon server` to enable raw-byte REST routes, health checks, and Prometheus metrics on the same port.

## Modes and startup

Start the server in one of three ways depending on the compatibility behaviour you need.

```sh
# Native mode, serving pandoc-server routes plus /v1/*, /healthz, and /metrics
weavon server --port 3030 --timeout 10

# Strict Pandoc 3.14 compat mode over HTTP
pandoc-server --port 3030 --timeout 2

# Strict Pandoc 3.14 compat mode over CGI
pandoc-server.cgi
```

You can also pass `--compat=pandoc` to `weavon server` to disable the native routes while keeping the `weavon` binary name.

Native mode listens on `127.0.0.1`, so only the local computer can connect. Native mode omits `Access-Control-Allow-Origin` by default. It refuses a request from a browser origin that is not allowed with HTTP 403, before it reads the request body. This includes a cross-origin `OPTIONS` preflight request. Without `--cors-allow-origin=*`, native mode on a loopback address also refuses a request whose `Host` header is not `localhost` or a loopback IP address with HTTP 403. This check stops a DNS rebinding page, which sends requests to the local server under its own host name. Pass `--cors-allow-origin=ORIGIN` to allow specific browser origins, or `--cors-allow-origin=*` for wildcard access. Compat mode keeps the <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> behaviour, listens on all network interfaces (`0.0.0.0`), and sends `Access-Control-Allow-Origin: *` when a request includes `Origin`.

| Option | Default | Meaning |
| --- | --- | --- |
| `-p NUMBER`, `--port=NUMBER` | `3030` | TCP port. Passing `0` picks an ephemeral port. |
| `-t NUMBER`, `--timeout=NUMBER` | `2` | Per-request conversion deadline in seconds. |
| `--host=ADDR`, `--bind=ADDR` | `127.0.0.1` | Native mode only. Local address to listen on. Use `--host 0.0.0.0` in a container or to accept connections from the network. |
| `--ui DIR` | off | Native mode only. Serve the static web interface from an existing directory. |
| `--cors-allow-origin=ORIGIN` | off | Native mode only. Allow cross-origin browser requests from `ORIGIN` (`http://` or `https://` origin, repeatable or comma-separated, or `*`). Matching origins receive `Access-Control-Allow-Origin`. With an exact origin in the list, each response has `Vary: Origin`. |
| `-h`, `--help` | | Print usage text and exit. |
| `-v`, `--version` | | Print version text and exit. |

## Web interface

Run `weavon serve --ui tools/web` from the repository root.
Open `http://127.0.0.1:3030/`. In native mode, `serve` is an alias for `server`.
Use a trusted directory that contains only public files.

With `--ui DIR`, `GET /` and `GET /ui/` return `DIR/index.html`.
A request for `/ui/assets/main.js` reads `DIR/assets/main.js`.
You can also request a top-level file directly, for example `/styles.css`.
The server accepts same-origin HTTP requests without a CORS header.
The rules for other origins stay the same.

Without `--ui`, `GET /` returns 405. In both cases, `POST /`, `POST /batch`,
`GET /version`, and the native routes keep their API behaviour.
Compat mode rejects `--ui`.

## Endpoints

Compat mode serves the <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> HTTP and CGI interface. In the full server matrix recorded for <!-- fact:weavon_version_v -->v0.3.1<!-- /fact -->, <!-- fact:server_matrix_of -->67,885 of 67,900<!-- /fact --> units match <!-- facts:history-start -->Pandoc 3.14<!-- facts:history-end --> (<!-- fact:server_matrix_pct -->99.98%<!-- /fact -->), and the other <!-- fact:server_deliberate -->15<!-- /fact --> units are deliberate differences documented in [ISSUES.md](ISSUES.md) (`I-JSON-01`, `I-SERVER-04`, and `I-CLI-09`). <!-- fact:server_groups_of -->93 of 97<!-- /fact --> parity groups pass over both HTTP and CGI, and <!-- fact:server_contracts_of -->17 of 18<!-- /fact --> contract cases pass. Each unit of the other groups and contract cases that differs is one of these deliberate differences. The run gives each request a time limit of <!-- fact:server_timeout -->30<!-- /fact --> seconds, except the requests that test the time limit. <!-- fact:server_not_comparable -->6<!-- /fact --> units are not comparable, because the oracle stopped or gave two different answers.

| Route | Mode | Behaviour |
| --- | --- | --- |
| `POST /` | Compat and native | Single conversion using the `pandoc-server` JSON request and response schema. |
| `POST /batch` | Compat and native | Batch conversion using the `pandoc-server` JSON array schema. |
| `GET /version` | Compat and native | Version string matching the active mode. |
| `POST /v1/convert` | Native only | Accepts raw input bytes and returns raw output bytes with no JSON or Base64 wrapper. Supports `to=pdf` via the embedded PDF engine. |
| `POST /v1/diff` | Native only | Accepts a JSON request body (`{"old": "...", "new": "...", "to": "html"}`, plus optional `old_from`, `new_from`, `author`, and `date`) and returns DOCX tracked changes, PDF redlines, HTML, CriticMarkup, Markdown, or JSON directly. |
| `POST /v1/chunk` | Native only | Splits an uploaded document into JSON Lines chunks for retrieval pipelines. |
| `POST /v1/lint` | Native only | Checks accessibility and DocOps rules and returns human text, JSON, or SARIF 2.1.0. |
| `GET /healthz` | Native only | Readiness probe. It returns HTTP 200, or HTTP 503 when no conversion process can start. |
| `GET /metrics` | Native only | Prometheus counters (`weavon_requests_total`, `weavon_conversions_total`, `weavon_errors_total`, `weavon_timeouts_total`, and `weavon_in_flight`). |

```sh
curl --data-binary @paper.md "http://localhost:3030/v1/convert?to=pdf" -o paper.pdf
curl -X POST http://localhost:3030/v1/diff \
  -H "Content-Type: application/json" \
  -d '{"old": "Hello world.", "new": "Hello Weavon.", "to": "html"}'
curl -s http://localhost:3030/healthz
curl -s http://localhost:3030/metrics
```

## Limits and cancellation

Each request runs with a cooperative `CancelToken` tied to the `--timeout` deadline and server shutdown. Default byte limits cap incoming request bodies at 16 MiB and outgoing response bodies at 32 MiB. Readers enforce nesting depth, input size, table size, and archive expansion limits so hostile uploads return an error instead of exhausting memory. The XML trees of one document can use 16 MiB of memory, summed over all parts of a package.

`weavon mcp` serves the files of one user on the same computer, so it uses a different limit profile. The largest input document is 64 MiB, for a file path and for inline input, and `--max-input MIB` changes it. A message can be 6 times the input limit and 1 MiB, so it holds an inline document of the largest size. A larger message gets an error reply, and the session goes on. A response can be 26 times the input limit and 1 MiB, so it holds an output of the largest size in which each byte has the longest JSON escape. The output can be 2 times as large as the input limit, and a result of protocol version `2025-06-18` holds the output two times, in `structuredContent` and as JSON text in `content`. A package such as a DOCX file can unpack to 4 times as large. Its XML trees can also use 4 times the input limit in memory. A package that unpacks past its limit is refused before Weavon inflates it.

## Memory limit of one conversion

`weavon server`, the CGI program and `weavon mcp` run each conversion in a child process of the `weavon` program. The child has a memory limit. When the conversion needs more memory than the limit, the child stops. The server then gives the error `The conversion needs more than N MiB of memory.` and continues with the next request.

| Entry point | Default limit | Option | Error |
| --- | --- | --- | --- |
| `weavon server` | 32 times the body limit | `--max-memory MIB` | HTTP 413. The `/v1/` routes give the error in JSON. The server log names `--max-memory`. |
| CGI program | 32 times the body limit | None | HTTP 413 |
| `weavon mcp` | 32 times `--max-input` | `--max-memory MIB` | A tool error. The session continues. |

The server keeps 4 child processes ready for requests. It replaces a child after a memory stop, a timeout, a failure, or a conversion that used much memory. Thus the memory of a large conversion goes back to the system. `weavon mcp` starts a new child for each call of a document tool.

A child must have the same version as its parent. On Linux, the parent starts each child from the program that runs, also after an upgrade replaces the file of the program. On other systems, a parent refuses a child from a new program at the same path. Each child that does not start gives a line in the log of the parent, and `/healthz` gives HTTP 503 when no child is left. Restart the server after an upgrade.

Each child checks its live heap at short intervals and stops above the limit. Between two checks, the allocator refuses an allocation that takes the heap above two times the limit. This also holds when two threads of a child allocate at the same time.

The parent process of `weavon mcp` does not convert, and its memory for one message has a bound. It refuses a message above the message limit before it decodes the message. For a message that it accepts, it keeps at most 3 copies: the message, the decoded strings of the message, and the arguments of the tool call for the child. With the default input limit of 64 MiB, the message limit is 385 MiB, so one message uses at most 3 times 385 MiB in the parent. The parent refuses a reply of the child above the response limit before it reads the reply, so the reply uses at most 2 times the response limit: the reply and the JSON-RPC response.

On the command line, the limit is off by default. In native mode, `--max-memory MIB` sets it. Above the limit, Weavon writes the error, exits with code 251 and writes no output file. `--max-memory` does not work with `--output-dir`. In compat mode, Weavon reads the heap limit of Pandoc from `+RTS -M<size> -RTS` and from the `GHCRTS` variable, and it gives the heap message of Pandoc with exit code 251. Native mode does not read these options. [`ISSUES.md`](ISSUES.md) row I-CLI-57 lists the run time system options that have no effect.

## Production deployment and panic profiles

Choose the build profile that fits how you operate `weavon server` in production.

- **Supervisor fail-fast (`--profile dist`).** The prebuilt `dist` CLI binary and the published `ghcr.io/weavon/weavon` container image are compiled with `panic = "abort"` (giving an <!-- fact:binary_size_mb -->10.19 MB<!-- /fact --> shipped macOS ARM64 binary at <!-- fact:binary_size_bytes -->10,185,888 bytes<!-- /fact -->). On an unexpected internal error, the panic hook prints a diagnostic and exits with code 62. Run the `dist` binary or `ghcr.io/weavon/weavon` with `--restart` or behind a process supervisor such as `systemd` or Kubernetes so any fatal internal error restarts a fresh worker immediately.
- **In-process HTTP 500 recovery (`--profile dist-lib` or `--release`).** If you want worker threads to catch an unexpected panic in process with `catch_unwind` and return HTTP 500 without restarting the server process, build `weavon-cli` with `--profile dist-lib` or `--release`, or build the Docker image from source with `docker build --build-arg WEAVON_SOURCE=source .`, which keeps `panic = "unwind"`.

```sh
# Size-optimized server binary with panic = "unwind" for in-process HTTP 500 recovery
cargo build --profile dist-lib -p weavon-cli --bin weavon
```

The same distinction applies to library embedding. The C ABI (`weavon-c`), Python bindings (`bindings/python`), and source-built Docker images (`docker build --build-arg WEAVON_SOURCE=source .`) use `dist-lib` (or `release`) with `panic = "unwind"` so an unexpected panic never aborts the host process. The Node bindings (`bindings/node`) and Vite plugin run the `dist` WebAssembly module, where a panic traps inside the WebAssembly instance while the Node process continues, and the Vite plugin resets automatically.
