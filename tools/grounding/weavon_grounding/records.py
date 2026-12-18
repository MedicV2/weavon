import bisect
import hashlib
from html import escape
import json
import math
import os
from pathlib import Path
import re
import shlex
import subprocess
import tempfile
from typing import NamedTuple


def dumps(value):
    return json.dumps(value, ensure_ascii=False, allow_nan=False, separators=(",", ":"))


def write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=path.parent) as folder:
        temp = Path(folder) / "output"
        temp.write_bytes(data if isinstance(data, bytes) else data.encode())
        temp.replace(path)


def run(args, data=None):
    result = subprocess.run(args, input=data, capture_output=True, timeout=60)
    if result.returncode:
        raise ValueError(result.stderr.decode(errors="replace").strip() or f"{args[0]} failed.")
    return result.stdout


def weavon(*args, data=None):
    return run([os.environ.get("WEAVON_BIN", "weavon"), *args], data)


def read(path):
    content = path.read_text(encoding="utf-8")
    try:
        value = json.loads(content)
    except json.JSONDecodeError:
        value = [json.loads(line) for line in content.splitlines() if line.strip()]
    if isinstance(value, dict):
        value = [value]
    if not isinstance(value, list) or not value or not all(isinstance(r, dict) for r in value):
        raise ValueError("Expected a JSON object or one object per line.")
    return value


def normalize(records):
    seen = set()
    rows = []
    for i, row in enumerate(records):
        identifier = row.get("id", row.get("index", i))
        if type(identifier) not in (int, str):
            raise ValueError("Use a string or integer ID.")
        key = str(identifier)
        text = row.get("text", row.get("markdown"))
        if not isinstance(text, str) or not key or key in seen:
            raise ValueError("Each chunk needs text and a unique ID.")
        seen.add(key)
        values = {k: v for k, v in row.items() if k != "markdown"}
        values.setdefault("address", "")
        values.setdefault("kind", "chunk")
        if not isinstance(values.get("metadata", {}), dict):
            raise ValueError("Expected a metadata object.")
        if not isinstance(values["address"], str) or not isinstance(values["kind"], str):
            raise ValueError("The address and kind must be strings.")
        rows.append(dict(values, id=key, text=text))
    return rows


def escaped_path(path):
    return str(path).replace("%", "%25").replace("#", "%23")


def bind(rows, source):
    with source.open("rb") as file:
        revision = hashlib.file_digest(file, "sha256").hexdigest()
    for i, row in enumerate(rows):
        for key in ("sha256", "revision", "source_sha256"):
            if key in row and str(row[key]).removeprefix("sha256:") != revision:
                raise ValueError("The source revision has changed.")
        if not row["address"]:
            page = row.get("page")
            block = row.get("block_start", i)
            if type(block) is not int or block < 0:
                raise ValueError("Invalid block index.")
            part = f"b{block + 1}"
            if source.suffix.lower() in (".pdf", ".pptx"):
                part = f"p{page or 1}/{part}"
            row["address"] = escaped_path(source) + "#" + part
        identity = [row.get(k) for k in ("id", "address", "text", "page", "page_end", "bbox",
                                         "coord_origin", "page_width", "page_height",
                                         "segmentation_version", "analysis_id")]
        digest = hashlib.sha256(dumps(identity).encode()).hexdigest()
        locator = f"sha256:{revision}:{digest}"
        if row.get("locator", locator) != locator:
            raise ValueError("The chunk locator is stale.")
        row.update(locator=locator, source_sha256=revision)


def overlap(left, right):
    if left.get("block_end", 0) <= right.get("block_start", 0):
        return 0
    a, b = left["text"], right["text"]
    for match in re.finditer(r"(?<!\S)\S", a):
        size = len(a) - match.start()
        if size < len(b) and b[size].isspace() and b.startswith(a[match.start():]):
            return size
    return 0


class Enriched(NamedTuple):
    document: str
    rows: list[dict]


def enrich(rows, document=None, embed=None) -> Enriched:
    parts = []
    offsets = []
    end = 0
    for i, row in enumerate(rows):
        shared = overlap(rows[i - 1], row) if i else 0
        text = row["text"]
        if document is None:
            separator = "\n\n" if i and not shared else ""
            start = end + len(separator) - shared
            parts.extend([separator, text[shared:]])
        else:
            earliest = end - shared
            if i and "block_start" not in row:
                earliest = offsets[-1][0] + 1
            start = document.find(text, earliest)
            if start < 0:
                raise ValueError(f"Cannot align chunk {row['id']} with the document.")
        end = start + len(text)
        offsets.append((start, end))
    if document is None:
        document = "".join(parts)
    tokens = [m.span() for m in re.finditer(r"\w+|[^\w\s]", document)]
    starts = [a for a, _ in tokens]
    ends = [b for _, b in tokens]
    result = [
        dict(row, char_start=a, char_end=b, token_start=bisect.bisect_right(ends, a),
             token_end=bisect.bisect_left(starts, b))
        for row, (a, b) in zip(rows, offsets)
    ]
    if embed is not None:
        spans = [[r["token_start"], r["token_end"]] for r in result]
        if callable(embed):
            vectors = embed(document, spans)
        else:
            request = dumps(dict(document=document, tokens=tokens, spans=spans))
            command = shlex.split(embed)
            if not command:
                raise ValueError("Specify an embedding command.")
            vectors = json.loads(run(command, request.encode()))
        if not isinstance(vectors, list) or len(vectors) != len(result):
            raise ValueError("The hook must return one vector per chunk.")
        for row, vector in zip(result, vectors):
            if not isinstance(vector, list) or not vector or len(vector) != len(vectors[0]) or not all(
                    type(n) in (int, float) and math.isfinite(n) for n in vector):
                raise ValueError("Use finite vectors of the same length.")
            row["embedding"] = vector
    return Enriched(document, result)


def review(rows, threshold):
    if not 0 <= threshold <= 1:
        raise ValueError("Use a threshold between 0 and 1.")
    queue = []
    for row in rows:
        metadata = row.get("metadata", {})
        score = row.get("confidence", metadata.get("confidence"))
        reason = (row.get("reason") or metadata.get("reason")
                  or ("Missing confidence" if score is None else "Low confidence"))
        if score is None:
            score = 0
        if type(score) not in (float, int) or not 0 <= score <= 1:
            raise ValueError("Use a confidence between 0 and 1.")
        if score < threshold:
            queue.append(dict(row, confidence=score, reason=str(reason)))
    queue.sort(key=lambda r: (r["confidence"], r["reason"], r["id"]))
    fields = ("confidence", "reason", "id", "address", "text")
    header = "".join(f"<th>{key.title()}</th>" for key in fields)
    body = "".join("<tr>" + "".join(f"<td>{escape(str(r[k]))}</td>" for k in fields)
                   + "</tr>" for r in queue)
    return queue, (f'<!doctype html><html lang="en"><meta charset="utf-8"><title>Review</title>'
                   '<style>body{font:16px system-ui;margin:2rem}table{border-collapse:collapse}'
                   'th,td{vertical-align:top;text-align:left;padding:.7em;border-bottom:1px solid #bbb}'
                   'td:last-child{white-space:pre-wrap;overflow-wrap:anywhere}</style>'
                   f'<h1>Review queue</h1><table><thead><tr>{header}</tr></thead>'
                   f'<tbody>{body}</tbody></table></html>')
