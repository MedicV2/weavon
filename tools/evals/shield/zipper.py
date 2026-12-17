from __future__ import annotations

import struct
import zlib
from collections.abc import Sequence

_DOS_DATE = (0 << 9) | (1 << 5) | 1


def zip_bytes(members: Sequence[tuple[str, bytes | str]]) -> bytes:
    body = bytearray()
    central = bytearray()
    for name, data in members:
        raw = data.encode() if isinstance(data, str) else data
        encoded = name.encode()
        crc = zlib.crc32(raw)
        offset = len(body)
        body += struct.pack("<IHHHHHIIIHH", 0x04034B50, 10, 0, 0, 0, _DOS_DATE, crc, len(raw), len(raw), len(encoded), 0)
        body += encoded + raw
        central += struct.pack(
            "<IHHHHHHIIIHHHHHII",
            0x02014B50, 20, 10, 0, 0, 0, _DOS_DATE, crc, len(raw), len(raw), len(encoded), 0, 0, 0, 0, 0, offset,
        )
        central += encoded
    end = struct.pack("<IHHHHIIH", 0x06054B50, 0, 0, len(members), len(members), len(central), len(body), 0)
    return bytes(body + central + end)
