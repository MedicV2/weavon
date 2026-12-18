# Offline OCR program

`weavon-ocr` reads the text of a scanned page with no network. It is the program of the OCR pack, a signed pack of kind `executable` ([ADR 0013](../../docs/adr/0013-pack-signatures.md)). The `weavon` program does not link it, so the OCR pack adds no bytes to `weavon`.

This folder is its own Cargo workspace. The root `Cargo.toml` and its `Cargo.lock` do not build it.

## Read a scanned PDF file

```sh
weavon extract scan.pdf --ocr "weavon-ocr --pack PACK_DIR" -o scan.md
```

Weavon sends each selected scan to `weavon-ocr` as a one-page PDF. For two or more scans, Weavon tries one `--batch` command. If the batch fails, Weavon sends each scan separately. The program writes one Pandoc JSON document per page. [`docs/NATIVE_FEATURES.md`](../../docs/NATIVE_FEATURES.md) tells how `weavon extract --ocr` works.

## Command line

```text
weavon-ocr --pack DIR [--lang TAG] [--device auto|cpu|metal|coreml] [--batch] < PAGE
weavon-ocr --runtime reference --dict FILE [--batch] < PAGE
weavon-ocr pack-check DIR
weavon-ocr pack-check FILE.wvpk --root-key HEX --index FILE --index-sig FILE
weavon-ocr self-test
```

- `PAGE` is a PDF file, a PNG image, a JPEG image, or a binary PNM image (`P4`, `P5`, or `P6`). The program finds the format from the first bytes.
- In a PDF file with more than one page, `WEAVON_OCR_PAGE` selects the page. The first page is 1. A one-page PDF file always gives its page, because Weavon sends one page with the number of the page in the original file.
- `--batch` reads all pages of a scanned PDF in order. It ignores `WEAVON_OCR_PAGE`. You can also give a sequence of separate pages. Before each page, write its byte count as a little-endian unsigned 32-bit integer. The same input size limit applies to a batch and a single page.
- `--lang` selects the recognizer of the pack for a language tag, for example `ja`. With no `--lang`, the first recognizer of `ocr.json` reads the page.
- `--device` overrides `WEAVON_OCR_DEVICE`. Both apply only to `--pack`. The default is `auto`.
- `--runtime reference` reads the reference glyphs with no model. The tests and the benchmark use it.
- `self-test` reads a page of reference glyphs in 5 scripts through all the steps of the program.

| Exit code | Meaning |
| --- | --- |
| 0 | Success |
| 2 | The command line, a dictionary file, or `WEAVON_OCR_PAGE` is not correct. |
| 3 | The input is not a page that the program can read. |
| 4 | The input is larger than a limit of the program. |
| 5 | The pack does not pass a check. |
| 6 | The ONNX runner failed or gave output of the wrong shape. |

On failure, a batch can have output for earlier pages. A failed single page has no output. Diagnostics start with `weavon-ocr:` on standard error.

## Select a device

On a Mac with Apple silicon, `auto` uses the first accelerator that the pack lists in `ocr.json`. Other machines and packs without that list use the CPU.

| Device | ONNX Runtime execution provider |
| --- | --- |
| `cpu` | CPU only |
| `metal` | WebGPU on Metal |
| `coreml` | Core ML. The system selects the compute units. |

For example, use this command to read a scan on the CPU.

```sh
weavon-ocr --pack PACK_DIR --device cpu < scan.png > scan.json
```

If you request an unavailable device, the program reports the change to CPU. If the accelerator fails, the program retries the same input once on the CPU. It also retries an invalid frame, shape or probability. The CPU then runs the remaining model calls. A CPU failure gives exit code 6. Pack errors still give exit code 5.

## Output

The output is one Pandoc JSON document per page. A batch writes one document per line.

```sh
weavon-ocr --pack PACK_DIR --batch < scan.pdf > pages.jsonl
```

The program checks the pack once per command. The blocks are in reading order. Columns read one after the other, and a ruled table keeps its place in the page.

Each block has the class `ocr` and two attributes.

- `confidence` is the mean confidence of the characters of the block, from `0.000` to `1.000`.
- `bbox` is the bounding box `x0 y0 x1 y1` of the block, in pixels of the deskewed page image.

A heading is a `Header`. A paragraph is a `Para` in a `Div`, because a `Para` has no attributes. A ruled table is a `Table`, and its first row is the header row.

## Steps

1. Decode the page image. The program reads the largest image of the PDF page and applies `/Rotate`. [Limits](#limits) lists the image filters that it reads.
2. Convert to gray, and find the skew from the projection profile of the ink. Rotate the page so that the lines are level.
3. Threshold the page with the Sauvola method. Remove specks, scan borders, ruling lines, and the grids of tables. Crop the page to its content.
4. Get the text probability map from the backend, and find the text boxes.
5. Scale each box to a line tensor of height 48. Get the class probabilities from the backend, and decode them with greedy CTC decoding.
6. Put the text in reading order with recursive XY cuts. Join lines into paragraphs. A line that is much taller than the body text becomes a heading.

## The pack

An OCR pack folder holds the files of the pack, `manifest.json`, and `ocr.json`. `manifest.json` is the WVPK manifest of ADR 0013. It gives the path, the size, the SHA-256, the licence, and the notice of each file. `ocr.json` names the parts of the pack.

```json
{
  "runtime": "bin/onnx.cjs",
  "session": true,
  "accelerators": ["metal"],
  "detector": "models/det.onnx",
  "recognizers": [
    {"languages": ["en", "zh-Hans", "zh-Hant", "ja"], "model": "models/rec.onnx", "dictionary": "dicts/ppocrv5.txt"},
    {"languages": ["ko"], "model": "models/rec-ko.onnx", "dictionary": "dicts/korean.txt"}
  ]
}
```

`weavon-ocr pack-check DIR` checks a pack folder. `weavon-ocr pack-check FILE.wvpk` checks a signed pack file against a signed index and a root key, with the rules of `weavon-core`. Each check also applies these rules.

- The kind of the pack is `executable`, and the pack has a version, a key identifier, and a target triple.
- Each file has its size and its SHA-256. A file in a folder is a regular file and not a symbolic link.
- Each licence expression uses only the licences that data packs permit, for example `Apache-2.0` for the PP-OCRv5 weights and `MIT` for ONNX Runtime.
- The runner and each model have a notice.
- Each model starts as an ONNX model, and each dictionary passes the dictionary rules.
- No language has two recognizers.
- The runner is executable.
- Set `session` to `true` for a runner that supports `--session`. If you omit it, the program starts the runner for each model call.
- Set `width_buckets` to `true` in a recognizer only after you verify that narrower padding preserves its output. Some models use the padding to predict characters. The default pads each line to the longest line on the page.
- The optional `accelerators` array lists `metal` or `coreml` in preference order. Each name can occur once.

Before a run, `--pack DIR` does the folder check again. A run also needs a pack target that agrees with the machine. On Apple silicon, the program uses `/usr/bin/openssl` to check the SHA-256 of large files. If the system tool fails, the Rust implementation checks the entire file.

## The ONNX runner

The runner is a program in the pack, built against ONNX Runtime. `weavon-ocr` never loads ONNX Runtime into its own process. For a pack without sessions, it starts the runner as `RUNNER MODEL.onnx`, and writes one tensor frame to the standard input of the runner. The runner writes one tensor frame to standard output and exits with 0. When it fails, it exits with another code and writes a message to standard error.

In session mode, the command is `RUNNER --session DETECTOR.onnx RECOGNIZER.onnx`. The runner loads both models once. Each request starts with one byte, 0 for detection or 1 for recognition. One input tensor follows. The runner writes one output tensor per request. It exits at the end of input. If the accelerator fails, the program replaces the session and retries the failed request on the CPU.

The runner gets `WEAVON_OCR_DEVICE` with a value of `cpu`, `metal` or `coreml`. The command and tensor format stay the same for CPU packs.

### Build an Apple silicon pack

The [pack runner](runner/onnx.cjs) uses the native Node.js binding of ONNX Runtime. The Rust build does not install Node.js, the binding or the models. The runner needs a local `node` on `PATH`. It makes no network requests.

1. Copy `runner/onnx.cjs` into `bin/` in the pack. Give the file execute permission.
2. Put `onnxruntime_binding.node` and `libonnxruntime.1.dylib` in the same folder. Use the matching macOS arm64 binaries from `onnxruntime-node` 1.31.1. The runner uses the native interface of that version.
3. Set `runtime`, `session` and `accelerators` as in the example. Include each file, its SHA-256 and the necessary licence notices in the manifest.
4. Run `weavon-ocr pack-check PACK_DIR`. Compare each language and accelerator with the CPU before you sign the pack.

Core ML can change text and bounding boxes with some models. Include a device only when the comparison passes for all models in the pack. A valid tensor shape alone cannot establish equal accuracy. Repeat the comparison when you change a model or the runtime.

```sh
python3 plugins/ocr/runner/bench.py --bin PATH/weavon-ocr --pack PACK_DIR --device metal --lang en page1.png page2.png
```

The comparison uses the same pack for both devices. It requires text on each page. It checks the provider in both ONNX Runtime profiles during warmup. It then alternates the devices for five runs per page. It reports the median and range for the complete command. It rejects a fallback, a difference in text or layout, or a block confidence difference above 0.001. Use `--baseline PATH` to run the CPU comparison with an earlier binary.

### Tensor frames

A tensor frame has these parts, in this order.

1. The magic bytes `WOTR`.
2. The version byte `1`.
3. One byte with the dimension count `n`.
4. `n` dimensions, each a little-endian `u32`.
5. The values, each a little-endian `f32`, in row-major order.

| Model | Input | Output |
| --- | --- | --- |
| Detection | `[1, 3, H, W]`. The page is scaled so that its longest side is 960 at most, and each side is a multiple of 32. The values are normalized with the ImageNet mean and standard deviation. | `[1, 1, H', W']`, the text probability of each pixel |
| Recognition | `[N, 3, 48, W]`, the text lines of one width group. Each value is `(gray / 255 - 0.5) / 0.5`. A shorter line is padded with paper. | `[N, T, C]`, the class probabilities of each time step. `C` is the class count of the dictionary. |

With `width_buckets`, the program divides the width range into four equal parts. It pads each line to the longest line in its group and restores the original line order after recognition. Without this option, all lines form one group.

The Metal runner processes a dynamic batch in sets of up to eight lines. It writes the rows in their original order in one frame.

The detection step uses the pixel threshold 0.3, the box threshold 0.6, and the unclip ratio 1.5.

## Dictionaries

A dictionary file is UTF-8 with no byte order mark. It has one character on each line and a line feed after each line. It has no blank line, no space, no control character, and no duplicate character. Class 0 is the CTC blank. Classes 1 to N are the lines of the file, in order. Class N + 1 is the space.

## Reference glyphs

The reference runtime reads a synthetic script with no model. The tests and the benchmark draw pages in this script, so the full program runs offline and gives the same output on each machine.

- Each character is one cell of 6 columns and 12 rows. One square of this grid is one unit. Ink is 0 and paper is 255.
- Unit column 0 is a bar of the full height.
- Data bit `b` fills unit column `1 + b / 5` and unit rows `1 + 2 (b % 5)` to `3 + 2 (b % 5)`. The division is integer division.
- Unit column 5 is empty.
- Bits 0 to 15 are the 0-based line of the character in the dictionary, with bit 0 as the lowest bit. Bits 16 to 19 are the check nibble `(p ^ (p >> 4) ^ (p >> 8) ^ (p >> 12) ^ 0xA) & 0xF`, where `p` is the line.
- A space is one empty cell.

## Limits

- The PDF decoder reads images with no filter, and images with these filters, alone or in a chain:
  - `FlateDecode`, with or without PNG predictors.
  - `ASCIIHexDecode`.
  - `DCTDecode` (JPEG).
  - `CCITTFaxDecode` with a negative `/K` (Group 4). The decoder reads `/Columns`, `/Rows`, `/BlackIs1`, and `/EncodedByteAlign`.
- A page image with `JBIG2Decode`, `JPXDecode`, or Group 3 `CCITTFaxDecode` (`/K` 0 or more) gives exit code 3.
- The JPEG decoder reads the baseline, extended sequential, and progressive processes with Huffman coding and 8-bit samples. A lossless, hierarchical, arithmetic-coded, or 12-bit JPEG image gives exit code 3. A JPEG image with no end marker also gives exit code 3.
- An image with more than 100,000,000 pixels gives exit code 4. A JPEG image that needs more memory to decode than `MAX_DECODE_BYTES` in `src/decode/mod.rs` also gives exit code 4.
- The PNG decoder does not read interlaced images.
- A table must have ruling lines. The program reads a table with no ruling lines as paragraphs.

## Build and test

Run these commands from the repository root.

```sh
cargo build --release --manifest-path plugins/ocr/Cargo.toml
cargo test --manifest-path plugins/ocr/Cargo.toml
cargo clippy --manifest-path plugins/ocr/Cargo.toml --all-targets -- -D warnings
```

The tests `weavon_extract_reads_a_scanned_pdf_through_this_program` and `weavon_extract_reads_jpeg_and_ccitt_scans_through_this_program` run the real `weavon extract --ocr` when `WEAVON_BIN` gives the path of the `weavon` program. Without `WEAVON_BIN`, these tests do nothing.

`tests/fixtures/make.sh` writes the JPEG and CCITT Group 4 fixtures of the tests with `cjpeg`, `ppm2tiff`, `tiffcp`, and `tiff2pdf`. Run it from the repository root.

[`tools/bench/ocr/`](../../tools/bench/ocr/README.md) measures the character error rate of each language on clean and degraded pages.
