import csv
from email import policy
from email.parser import BytesParser
import io
import json
import re

from .records import escaped_path, normalize, read, weavon


def tables(record, mode):
    for i, table in enumerate(record["tables"], 1):
        grid = table.get("headers", []) + table["rows"]
        stream = io.StringIO()
        csv.writer(stream, delimiter="\t", lineterminator="\n").writerows(grid)
        text = stream.getvalue().removesuffix("\n")
        if mode == "sheets":
            headings = record.get("headings", [])
            name = headings[i - 1]["text"] if i <= len(headings) else str(i)
            yield dict(id=f"sheet-{i}", kind="sheet", sheet=table.get("sheet", name), text=text)
        else:
            yield dict(table, id=f"table-{i}", kind="table", text=text)


def slides(source):
    tree = json.loads(weavon("--sandbox", source.resolve(), "-t", "json"))
    blocks = tree["blocks"]
    starts = [i for i, block in enumerate(blocks)
              if block["t"] == "Header" and re.fullmatch(r"slide-\d+", block["c"][1][0])]
    if not starts:
        raise ValueError("The document has no slide headings.")
    for page, (a, b) in enumerate(zip(starts, starts[1:] + [len(blocks)]), 1):
        payload = json.dumps(dict(tree, blocks=blocks[a:b])).encode()
        text = weavon("--sandbox", "-f", "json", "-t", "plain", data=payload).decode().strip()
        yield dict(id=f"slide-{page}", kind="slide", page=page,
                   address=f"{escaped_path(source)}#p{page}/b1", text=text)


def figures(rows, mode):
    for row in rows:
        for i, match in enumerate(re.finditer(r'!\[([^\]]*)\]\(([^\s)]+)(?:\s+"([^"]*)")?\)', row["text"])):
            alt, url, caption = match.groups()
            yield dict(id=f"{row['id']}-{i}", address=row["address"], kind=mode[:-1],
                       parent=row["id"], uri=url, alt=alt, caption=caption or "",
                       text=(caption if mode == "figures" else alt) or alt or caption or url)


def messages(source):
    message = BytesParser(policy=policy.default).parsebytes(source.read_bytes())
    part = message.get_body(preferencelist=("plain", "html"))
    if part is None:
        raise ValueError("The email has no body.")
    thread = (message.get("References") or message.get("In-Reply-To")
              or message.get("Message-ID") or source.name).split()[0]
    body = re.split(r"(?m)^On .+ wrote:\s*$|^---+ Original Message ---+\s*$", part.get_content())
    for i, text in enumerate(body):
        text = re.sub(r"(?m)^>+ ?", "", text).strip()
        if text:
            yield dict(id=f"message-{i}", kind="message", text=text, thread=thread,
                       subject=str(message.get("Subject", "")), message_id=message.get("Message-ID", ""))


def records(path, mode):
    if mode == "slides":
        data = slides(path)
    elif mode == "thread":
        data = messages(path)
    elif mode in ("tables", "sheets"):
        record, = read(path)
        data = tables(record, mode)
    else:
        rows = normalize(read(path))
        if mode == "chunks":
            return rows
        data = figures(rows, mode)
    rows = normalize(data)
    if not rows:
        raise ValueError(f"No records for {mode}.")
    return rows
