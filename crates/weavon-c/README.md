# weavon-c

Sandboxed in-memory C ABI for Weavon. Every call runs in memory without
reading host files, accessing the network, or spawning external processes.

- Header: [`include/weavon.h`](include/weavon.h)
- Prebuilt archives: [GitHub Releases](https://github.com/weavon/weavon/releases)
- License: MIT or Apache-2.0

## Quick start

Save this program as `main.c`:

```c
#include "weavon.h"
#include <stdio.h>
#include <string.h>

int main(void) {
    const char *src = "# Hello\n";
    WeavonResult r = weavon_convert(
        (const uint8_t *)src, strlen(src), "markdown", "html", WEAVON_MODE_NATIVE);
    if (r.status != WEAVON_OK) {
        fprintf(stderr, "error: %s\n", r.error ? r.error : "unknown");
        weavon_result_free(&r);
        return 1;
    }
    fwrite(r.data, 1, r.len, stdout);
    weavon_result_free(&r);
    return 0;
}
```

Compile and run against an unpacked `weavon-c` release archive:

```sh
cc -std=c99 main.c -Iinclude -Llib -lweavon_c -Wl,-rpath,lib -o convert
./convert
```

For standalone templates, table of contents, HTML math methods, timeouts, or
cooperative cancellation, initialize `WeavonConvertOptions` with
`weavon_convert_options_default()` and call `weavon_convert_ex()`.

## Document calls

These calls return JSON with the same block addresses as the Rust library
and the MCP server. An address is `SOURCE#bN`, for example `report.md#b2`,
where `N` counts the top-level blocks from 1.

| Call | Result |
| --- | --- |
| `weavon_inspect` | The format, the outline and the address of each block |
| `weavon_extract` | The text of the document or of one block, with an optional untrusted-content envelope |
| `weavon_check` | Each finding of the checks, with its block address |
| `weavon_chunk_ex` | The chunks of `weavon_chunk` |
| `weavon_diff_ex` | The comparison of `weavon_diff` |

Initialize `WeavonDocumentOptions` with `weavon_document_options_default()`.
Set `source` to give the addresses a source name, and set `cancel_token` or
`timeout_ms` to stop a long call.

## Build from source

```sh
cargo build --release -p weavon-c
```

The build writes `libweavon_c.dylib` (macOS), `libweavon_c.so` (Linux), or
`weavon_c.dll` (Windows) alongside `libweavon_c.a` in `target/release/`.
