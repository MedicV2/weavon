import argparse
from pathlib import Path
import subprocess

from . import columns, helpers, synth, visual
from .records import bind, dumps, enrich, normalize, read, review, write


def parser():
    root = argparse.ArgumentParser(prog="weavon-grounding")
    commands = root.add_subparsers(dest="command", required=True)
    generate = commands.add_parser("synth", help="Create labelled PDFs.")
    generate.add_argument("--profile", choices=synth.PROFILES, required=True)
    generate.add_argument("--seed", type=int, required=True)
    generate.add_argument("--n", type=int, default=1)
    generate.add_argument("--out", type=Path, required=True, metavar="DIR")
    locate = commands.add_parser("locate", help="Show a locator or crop a citation.")
    overlay = commands.add_parser("overlay", help="Mark citations in a PDF or HTML report.")
    for cmd in (locate, overlay):
        select = cmd.add_mutually_exclusive_group(required=cmd is locate)
        select.add_argument("--id")
        select.add_argument("--locator")
        cmd.add_argument("--expect-sha256", help="Required with a positional address.")
    locate.add_argument("--render", choices=["png"])
    locate.add_argument("--margin", type=float, default=6, help="Margin in points.")
    locate.add_argument("--page", type=int, help="Select a page of a long citation.")
    export = commands.add_parser("export", help="Write enriched chunks or tables.")
    export.add_argument("--mode", choices=["chunks", "tables", "sheets", "slides", "images",
                                          "figures", "thread"], default="chunks")
    export.add_argument("--document", type=Path, help="Full UTF-8 text for exact offsets.")
    export.add_argument("--embed", metavar="COMMAND", help="Read vectors from this command.")
    queue = commands.add_parser("queue", help="Write a JSONL and HTML review queue.")
    queue.add_argument("--threshold", type=float, default=0.8)
    for cmd in (locate, overlay, export, queue):
        cmd.add_argument("input", type=Path)
        cmd.add_argument("--source", type=Path, required=cmd in (locate, overlay))
        cmd.add_argument("--out", "-o", type=Path, required=cmd is not locate)
    return root


def lines(rows):
    return "".join(dumps(row) + "\n" for row in rows)


def execute(args):
    out = args.out
    if args.command == "synth":
        if args.n < 1:
            raise ValueError("Use a positive document count.")
        for i in range(1, args.n + 1):
            data, truth = synth.sample(args.profile, args.seed, i)
            path = out / f"{args.profile}-{i:04}.pdf"
            write(path, data)
            labels = normalize(dict(label, address=f"{path.name}#p1") for label in truth["labels"])
            bind(labels, path)
            write(path.with_suffix(".json"), dumps(truth) + "\n")
            write(path.with_suffix(".jsonl"), lines(labels))
        return

    inputs = (args.input, args.source, getattr(args, "document", None))
    outputs = (out, out.with_suffix(".html")) if args.command == "queue" else (out,)
    if {p.resolve() for p in outputs if p} & {p.resolve() for p in inputs if p}:
        raise ValueError("Choose output paths different from the input and source.")
    suffix = out.suffix.lower() if out else ""
    if args.command == "export":
        rows = helpers.records(args.input, args.mode)
        source = args.source or (args.input if args.mode in ("slides", "thread") else None)
        if source:
            bind(rows, source.resolve())
        document = args.document.read_bytes().decode() if args.document else None
        _, rows = enrich(rows, document, args.embed)
        if suffix == ".jsonl":
            data = lines(rows)
        else:
            data = columns.encode(rows, suffix)
            if columns.decode(data) != rows:
                raise ValueError("Column export did not preserve every record.")
        write(out, data)
        return

    rows = normalize(read(args.input))
    if args.command == "queue":
        if suffix != ".jsonl":
            raise ValueError("Choose a .jsonl path. The HTML report uses the same name.")
        if args.source:
            bind(rows, args.source.resolve())
        records, html = review(rows, args.threshold)
        write(out, lines(records))
        write(out.with_suffix(".html"), html)
        return

    items = visual.previews(rows, args.source, args.id, args.locator, args.expect_sha256)
    if args.command == "overlay":
        if suffix not in (".html", ".pdf"):
            raise ValueError("Use a .pdf or .html output path.")
        write(out, visual.overlay(items, suffix))
        return

    if bool(args.render) != bool(out):
        raise ValueError("Use --render png and --out together.")
    for row, area, image in items:
        if args.page is None or args.page == area.page:
            if args.render:
                write(out, area.crop(image, args.margin).png())
            print(dumps(visual.metadata(row, area)))
            return
    raise ValueError("No citation on the requested page.")


def main():
    root = parser()
    args = root.parse_args()
    try:
        execute(args)
    except (ValueError, OSError, KeyError, TypeError, OverflowError,
            subprocess.SubprocessError) as error:
        root.error(str(error))
