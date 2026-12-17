#!/bin/sh
set -eu
out=plugins/ocr/tests/fixtures
pages=$(mktemp -d)
trap 'rm -rf "$pages"' EXIT
cargo run --manifest-path plugins/ocr/Cargo.toml --example write_fixture_pages -- "$pages"
cjpeg -quality 75 "$pages/layout.pgm" > "$out/layout.jpg"
cjpeg -quality 90 -sample 2x2 -progressive -restart 5B "$pages/line.ppm" > "$out/line.jpg"
for page in layout runs; do
	ppm2tiff -r 100000 "$pages/$page.pbm" "$pages/$page-raw.tif"
	tiffcp -c g4 -r 100000 "$pages/$page-raw.tif" "$pages/$page.tif"
done
tiff2pdf -o "$out/layout-g4.pdf" "$pages/layout.tif"
python3 -I - "$pages/runs.tif" "$out/runs.g4" <<'PY'
import struct, sys
data = open(sys.argv[1], "rb").read()
order = "<" if data[:2] == b"II" else ">"
(ifd,) = struct.unpack(order + "I", data[4:8])
(count,) = struct.unpack(order + "H", data[ifd:ifd + 2])
tags = {}
for entry in range(ifd + 2, ifd + 2 + 12 * count, 12):
    tag, kind = struct.unpack(order + "HH", data[entry:entry + 4])
    value_format = order + ("H" if kind == 3 else "I")
    tags[tag] = struct.unpack_from(value_format, data, entry + 8)[0]
open(sys.argv[2], "wb").write(data[tags[273]:tags[273] + tags[279]])
PY
