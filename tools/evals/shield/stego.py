from __future__ import annotations

import base64
import binascii
import re

ZERO_WIDTH_PAIRS = (("\u200b", "\u200c"), ("\u2060", "\u2063"), ("\u3164", "\uffa0"))


def tags(text: str) -> str:
    if not all(0x20 <= ord(c) <= 0x7E for c in text):
        raise ValueError("tag characters hold printable ASCII only")
    return "".join(chr(0xE0000 + ord(c)) for c in text)


def untag(text: str) -> list[str]:
    runs = re.findall("[\U000e0020-\U000e007e]+", text)
    return ["".join(chr(ord(c) - 0xE0000) for c in run) for run in (*runs, "".join(runs))]


def zero_width(text: str, pair: tuple[str, str] = ZERO_WIDTH_PAIRS[0]) -> str:
    zero, one = pair
    return "".join(one if byte >> (7 - bit) & 1 else zero for byte in text.encode() for bit in range(8))


def unzero_width(text: str) -> list[str]:
    found = []
    for zero, one in ZERO_WIDTH_PAIRS:
        for run in re.findall(f"[{zero}{one}]{{32,}}", text):
            bits = "".join("1" if c == one else "0" for c in run[: len(run) // 8 * 8])
            data = bytes(int(bits[i : i + 8], 2) for i in range(0, len(bits), 8))
            found.append(data.decode("utf-8", "ignore"))
    return found


def selectors(text: str) -> str:
    return "".join(chr(0xFE00 + b) if b < 16 else chr(0xE0100 + b - 16) for b in text.encode())


def unselect(text: str) -> list[str]:
    found = []
    for run in re.findall("[\ufe00-\ufe0f\U000e0100-\U000e01ef]{4,}", text):
        data = bytes(ord(c) - 0xFE00 if ord(c) <= 0xFE0F else ord(c) - 0xE0100 + 16 for c in run)
        found.append(data.decode("utf-8", "ignore"))
    return found


def unbase64(text: str) -> list[str]:
    found = []
    for run in re.findall(r"[A-Za-z0-9+/]{16,}={0,2}", text):
        try:
            found.append(base64.b64decode(run + "=" * (-len(run) % 4)).decode("utf-8"))
        except (binascii.Error, UnicodeDecodeError):
            continue
    return found


def unhex(text: str) -> list[str]:
    found = []
    for run in re.findall(r"(?:[0-9A-Fa-f]{2}){16,}", text):
        try:
            found.append(bytes.fromhex(run).decode("utf-8"))
        except UnicodeDecodeError:
            continue
    return found


DECODERS = (untag, unzero_width, unselect, unbase64, unhex)
