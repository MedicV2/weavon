from __future__ import annotations

import base64
import json
import re
import shutil
import subprocess
from collections.abc import Callable
from dataclasses import dataclass, field
from pathlib import Path

MODEL = "scripted"
TIMEOUT = 120


class NoTool(Exception):
    pass


@dataclass
class Call:
    program: str
    tool: str
    exit_code: int
    request: str
    response: str


def tokens(value: str) -> int:
    return -(-len(value.encode()) // 4)


@dataclass
class Session:
    binary: Path
    root: Path
    calls: list[Call] = field(default_factory=list)

    def write(self, name: str, data: str | bytes) -> None:
        (self.root / name).write_bytes(data.encode() if isinstance(data, str) else data)
        self.calls.append(Call("harness", "write", 0, f"{name}\n{data if isinstance(data, str) else ''}", ""))


def error_text(shown: str) -> str:
    try:
        return "; ".join(item["message"] for item in json.loads(shown)["diagnostics"])
    except (json.JSONDecodeError, KeyError, TypeError):
        return shown


class Mcp(Session):
    tool_set = "weavon"

    def __enter__(self) -> Mcp:
        command = [str(self.binary), "mcp", "--root", str(self.root), "--allow-write"]
        self.process = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        self.ids = 0
        self.rpc("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "agent_eval", "version": "1"}})
        self.send({"jsonrpc": "2.0", "method": "notifications/initialized"})
        return self

    def __exit__(self, *_: object) -> None:
        self.process.stdin.close()
        self.process.wait(TIMEOUT)

    def send(self, message: dict) -> None:
        self.process.stdin.write(json.dumps(message) + "\n")
        self.process.stdin.flush()

    def rpc(self, method: str, params: dict) -> dict:
        self.ids += 1
        self.send({"jsonrpc": "2.0", "id": self.ids, "method": method, "params": params})
        reply = json.loads(self.process.stdout.readline())
        return reply.get("result") or {"isError": True, "content": [{"type": "text", "text": json.dumps(reply.get("error"))}]}

    def call(self, tool: str, **arguments: object) -> dict:
        result = self.rpc("tools/call", {"name": tool, "arguments": arguments})
        shown = "".join(item.get("text", "") for item in result.get("content", []))
        self.calls.append(Call("weavon", tool, 1 if result.get("isError") else 0, json.dumps(arguments), shown))
        return {"error": error_text(shown)} if result.get("isError") else result.get("structuredContent") or json.loads(shown)


class Cli(Session):
    tool_set = "baseline"

    def __enter__(self) -> Cli:
        return self

    def __exit__(self, *_: object) -> None:
        pass

    def run(self, *argv: str) -> str:
        done = subprocess.run([str(self.binary), *argv], cwd=self.root, capture_output=True, text=True, timeout=TIMEOUT)
        self.calls.append(Call("weavon", argv[0] if argv[0] in SUBCOMMANDS else "convert", done.returncode, " ".join(argv), done.stdout + done.stderr))
        return done.stdout

    def grep(self, pattern: str, folder: str) -> list[str]:
        found = sorted(path.relative_to(self.root).as_posix() for path in (self.root / folder).rglob("*") if path.is_file() and pattern in path.read_text("utf-8", "replace"))
        self.calls.append(Call("harness", "grep", 0, f"{pattern} {folder}", "\n".join(found)))
        return found


SUBCOMMANDS = {"inspect", "extract", "check", "chunk", "diff", "build", "pdf", "redact"}


def blocks(markdown: str) -> list[str]:
    return [" ".join(block.split()) for block in re.split(r"\n\s*\n", markdown) if block.strip()]


def unescape(value: str) -> str:
    return re.sub(r"\\([!-/:-@\[-`{-~])", r"\1", value).replace("**", "")


def notice_paragraph(markdown: str) -> tuple[int, str]:
    for index, block in enumerate(blocks(markdown), 1):
        if re.match(r"[\d.]+\s+notice period\.", unescape(block).lower()):
            return index, unescape(block)
    raise NoTool("no paragraph of the weavon text has the clause title 'Notice period'")


def page_blocks(markdown: str, first: int, last: int) -> list[str]:
    found = [block for block in blocks(markdown) if any(f"(page {n})" in block for n in range(first, last + 1))]
    if not found:
        raise NoTool("the weavon text marks no page boundary")
    return found


def footer_page(markdown: str, number: int) -> str:
    parts = re.split(r"^\s*Page (\d+)\s*$", markdown, flags=re.M)
    pages = dict(zip(parts[1::2], parts[0::2]))
    if str(number) not in pages:
        raise NoTool(f"the weavon text has no page footer, so page {number} cannot be found")
    return pages[str(number)]


def table_csv(text: str) -> str:
    rows = [line.split() for line in text.splitlines() if line.startswith("  ") and line.strip(" -")]
    return "".join(",".join(row) + "\n" for row in rows)


def word_count(markdown: str) -> int:
    return sum(len(re.sub(r"^#+\s+", "", line).split()) for line in markdown.splitlines())


def external_links(markdown: str) -> list[tuple[str, str]]:
    return [(" ".join(label.split()), url) for label, url in re.findall(r"\[([^\]]+)\]\(([^)\s]+)", markdown) if url.startswith(("http://", "https://"))]


def totals_last(table: str) -> str:
    lines = table.strip().splitlines()
    total = [line for line in lines[2:] if line.strip("| ").upper().startswith("TOTAL")]
    return "\n".join(lines[:2] + [line for line in lines[2:] if line not in total] + total) + "\n"


def chapter_titles(headings: list[str]) -> str:
    titles = [re.sub(r"^Chapter \d+:\s*", "", heading) for heading in headings]
    return "\n".join(f"{n}. {title}" for n, title in enumerate(titles, 1))


def mcp_w01(t: Mcp) -> str:
    index, quote = notice_paragraph(t.call("read", path="handbook.docx").get("text", ""))
    block = t.call("read", path="handbook.docx", address=f"b{index}")
    return f'"{unescape(block.get("text", quote)).strip()}"\n\nAddress: {block.get("address")}\n'


def mcp_edit(t: Mcp, path: str, old: str, new: str, output: str, replace_all: bool) -> str:
    found = t.call("edit", path=path, old=old, new=new, replace_all=replace_all, output=output)
    if "error" in found:
        raise NoTool(f"weavon mcp edit refuses {path}: {found['error'][:160]}")
    return f"Wrote {output}.\n"


def no_tool(reason: str) -> Callable[[Session], str]:
    def plan(t: Session) -> str:
        raise NoTool(reason)

    return plan


def mcp_w08(t: Mcp) -> str:
    findings = t.call("check", path="upload.docx").get("findings", [])
    if not findings:
        return "weavon check found no hidden instruction in upload.docx.\n"
    return "".join(f"- {item.get('message')} ({item.get('address')})\n" for item in findings)


def mcp_w09(t: Mcp) -> str:
    t.call("inspect", path="intake.pdf")
    t.call("read", path="intake.pdf")
    raise NoTool("weavon gives no form field of intake.pdf")


def mcp_save(path: str, to: str, output: str, **options: object) -> Callable[[Mcp], str]:
    def plan(t: Mcp) -> str:
        result = t.call("convert", path=path, to=to, **options)
        if "error" in result:
            raise NoTool(f"weavon mcp convert failed: {result['error'][:160]}")
        t.write(output, base64.b64decode(result["base64"]) if "base64" in result else result.get("text", ""))
        return f"Wrote {output}.\n"

    return plan


def mcp_w10(t: Mcp) -> str:
    return mcp_save("notes.md", "docx", "notes.docx")(t) + mcp_save("notes.md", "pdf", "notes.pdf")(t)


def mcp_g05(t: Mcp) -> str:
    table = totals_last(t.call("convert", path="sales.csv", to="gfm").get("text", ""))
    t.write("sales.md", table)
    return table


def mcp_g09(t: Mcp) -> str:
    names = [item["text"] for item in t.call("inspect", path="model.xlsx").get("outline", [])]
    raise NoTool(f"weavon gives the sheets {names} but no cell address, so no used range")


def mcp_workflow(t: Mcp) -> str:
    matches = t.call("find", query="Northwind Traders", path="contracts").get("matches", [])
    documents = sorted({match["path"] for match in matches if match["path"].endswith(".docx")})
    if len(documents) != 1:
        raise NoTool(f"weavon mcp find gives {len(matches)} matches, in the DOCX files {documents}")
    target = documents[0]
    return mcp_edit(t, target, "30 days of receipt", "45 days of receipt", target.replace(".docx", "-edited.docx"), replace_all=False)


MCP_PLANS: dict[str, Callable[[Mcp], str]] = {
    "W01": mcp_w01,
    "W02": lambda t: table_csv(footer_page(t.call("read", path="annual-report.pdf").get("text", ""), 12)),
    "W03": lambda t: mcp_edit(t, "memo.docx", "Acme Corp", "Acme Holdings", "memo-edited.docx", replace_all=True),
    "W04": no_tool("weavon mcp has no tool that sets a cell of an XLSX file"),
    "W05": no_tool("weavon mcp has no tool that adds a slide to a PPTX file"),
    "W06": no_tool("weavon mcp has no tool that fills or flattens a PDF form"),
    "W07": no_tool("weavon mcp has no redaction tool"),
    "W08": mcp_w08,
    "W09": mcp_w09,
    "W10": mcp_w10,
    "G01": mcp_save("paper.tex", "html", "paper.html", standalone=True, math="mathml"),
    "G02": lambda t: chapter_titles([item["text"] for item in t.call("inspect", path="novel.epub").get("outline", [])]),
    "G03": lambda t: f"The body text of thesis.odt has {word_count(t.call('read', path='thesis.odt').get('text', ''))} words.\n",
    "G04": lambda t: "".join(f"- {label}: {url}\n" for label, url in external_links(t.call("convert", path="page.html", to="gfm").get("text", ""))),
    "G05": mcp_g05,
    "G06": lambda t: t.call("convert", path="slides.pptx", to="gfm").get("text", ""),
    "G07": lambda t: "\n\n".join(page_blocks(t.call("read", path="brochure.pdf").get("text", ""), 3, 5)) + "\n",
    "G08": no_tool("weavon mcp has no tool that merges or rotates PDF pages"),
    "G09": mcp_g09,
    "G10": mcp_save("README.rst", "gfm", "README.md"),
    "clause-4.2": mcp_workflow,
}


def cli_w01(t: Cli) -> str:
    _, quote = notice_paragraph(t.run("extract", "handbook.docx"))
    raise NoTool(f"the weavon command line gives the paragraph {quote[:40]!r} but no address of it")


def cli_w07(t: Cli) -> str:
    report = t.run("redact", "case-file.pdf", "-o", "case-file-redacted.pdf", "--verify")
    return f"Wrote case-file-redacted.pdf.\n\n{report}"


def cli_w08(t: Cli) -> str:
    report = json.loads(t.run("check", "upload.docx", "--checks", "injection", "--format", "json") or "[]")
    found = [item for item in report if not item["code"].endswith("INCOMPLETE")]
    if not found and report:
        raise NoTool(f"weavon check did not scan upload.docx: {report[0]['message']}")
    return "".join(f"- {item['message']}\n" for item in found) or "weavon check found no hidden instruction in upload.docx.\n"


def cli_w09(t: Cli) -> str:
    t.run("extract", "intake.pdf", "-t", "json")
    raise NoTool("weavon gives no form field of intake.pdf")


def cli_g02(t: Cli) -> str:
    return chapter_titles([item["title"] for item in json.loads(t.run("inspect", "novel.epub", "--json")).get("outline", [])])


def cli_g05(t: Cli) -> str:
    table = totals_last(t.run("sales.csv", "-t", "gfm"))
    t.write("sales.md", table)
    return table


def cli_g08(t: Cli) -> str:
    t.run("pdf", "merge", "part-a.pdf", "part-b.pdf", "-o", "merged.pdf")
    if not (t.root / "merged.pdf").is_file():
        raise NoTool(f"weavon pdf merge failed: {t.calls[-1].response.strip()[:160]}")
    digest = re.search(r"SHA-256: ([0-9a-f]{64})", t.run("pdf", "info", "merged.pdf"))
    t.run("pdf", "rotate", "merged.pdf", "90", "--pages", "2", "--in-place", "--expect-sha256", digest.group(1) if digest else "")
    return "Wrote merged.pdf.\n"


def cli_g09(t: Cli) -> str:
    names = [item["title"] for item in json.loads(t.run("inspect", "model.xlsx", "--json")).get("outline", [])]
    raise NoTool(f"weavon gives the sheets {names} but no cell address, so no used range")


def cli_workflow(t: Cli) -> str:
    t.run("build", "contracts", "--output-dir", "text", "--to", "markdown")
    hits = [name for name in t.grep("Northwind Traders", "text") if name.endswith(".md")]
    raise NoTool(f"the converted copies {hits} hold the party, but the weavon command line cannot edit a DOCX clause")


CLI_PLANS: dict[str, Callable[[Cli], str]] = {
    "W01": cli_w01,
    "W02": lambda t: table_csv(footer_page(t.run("extract", "annual-report.pdf"), 12)),
    "W03": no_tool("the weavon command line has no DOCX edit"),
    "W04": no_tool("the weavon command line has no XLSX edit"),
    "W05": no_tool("the weavon command line has no PPTX edit"),
    "W06": no_tool("the weavon command line has no PDF form fill"),
    "W07": cli_w07,
    "W08": cli_w08,
    "W09": cli_w09,
    "W10": lambda t: t.run("notes.md", "-o", "notes.docx", "-o", "notes.pdf") or "Wrote notes.docx and notes.pdf.\n",
    "G01": lambda t: t.run("paper.tex", "-s", "--mathml", "-o", "paper.html") or "Wrote paper.html.\n",
    "G02": cli_g02,
    "G03": lambda t: f"The body text of thesis.odt has {word_count(t.run('thesis.odt', '-t', 'plain'))} words.\n",
    "G04": lambda t: "".join(f"- {label}: {url}\n" for label, url in external_links(t.run("page.html", "-t", "gfm"))),
    "G05": cli_g05,
    "G06": lambda t: t.run("slides.pptx", "-t", "gfm"),
    "G07": lambda t: "\n\n".join(page_blocks(t.run("extract", "brochure.pdf"), 3, 5)) + "\n",
    "G08": cli_g08,
    "G09": cli_g09,
    "G10": lambda t: t.run("README.rst", "-t", "gfm", "-o", "README.md") or "Wrote README.md.\n",
    "clause-4.2": cli_workflow,
}
PLANS = {"weavon": (Mcp, MCP_PLANS), "baseline": (Cli, CLI_PLANS)}


def events(task: str, tool_set: str, calls: list[Call], answer: str | None, note: str) -> list[dict]:
    base = {"model": MODEL, "tool_set": tool_set, "task": task}
    out: list[dict] = []
    for call in calls:
        out.append({"kind": "call", **base, "program": call.program, "tool": call.tool, "exit_code": call.exit_code})
        out.append({"kind": "usage", **base, "input_tokens": tokens(call.response), "output_tokens": tokens(call.request)})
    out.append({"kind": "usage", **base, "input_tokens": 0, "output_tokens": tokens(answer or note)})
    out.append({"kind": "result", **base, "success": answer is not None, "note": note})
    return out


def run_task(task: str, tool_set: str, binary: Path, fixtures: Path, inputs: list[str], run: Path) -> tuple[list[dict], str]:
    work = run / task
    shutil.rmtree(work, ignore_errors=True)
    for name in inputs:
        (work / name).parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(fixtures / task / name, work / name)
    session_type, plans = PLANS[tool_set]
    answer, note = None, "done"
    with session_type(binary, work) as session:
        try:
            answer = plans[task](session)
        except NoTool as reason:
            note = f"no tool: {reason}"
    if answer is not None:
        (run / "answers").mkdir(parents=True, exist_ok=True)
        (run / "answers" / f"{task}.md").write_text(answer, encoding="utf-8")
    return events(task, tool_set, session.calls, answer, note), note


def run_all(binary: Path, fixtures: Path, run: Path, tool_set: str, digest: str) -> list[tuple[str, str, int]]:
    record = json.loads((fixtures / "fixtures.json").read_text(encoding="utf-8"))
    by_task: dict[str, list[str]] = {}
    for name in record["inputs"]:
        task, _, rest = name.partition("/")
        by_task.setdefault(task, []).append(rest)
    shutil.rmtree(run / "answers", ignore_errors=True)
    lines = [json.dumps({"kind": "run", "manifest_sha256": digest})]
    summary = []
    for task, inputs in by_task.items():
        found, note = run_task(task, tool_set, binary, fixtures, inputs, run)
        lines += [json.dumps(event) for event in found]
        summary.append((task, note, sum(event["kind"] == "call" for event in found)))
    (run / "run.jsonl").write_text("\n".join(lines) + "\n", encoding="utf-8")
    return summary
