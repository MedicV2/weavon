#!/usr/bin/env python3
"""Write the citation fixture of weavon-index.

The adjacency list below is written by hand. The script renders 50 papers
from it, in numbered or author and year style, and writes the edges and
the unresolved references that the citation graph must find. Run it from
the repository root with `python3 -I crates/weavon-index/tools/make_citation_fixture.py`.
"""

from __future__ import annotations

import random
from pathlib import Path
from typing import NamedTuple

OUT = Path(__file__).resolve().parent.parent / "tests" / "fixtures" / "citations"

ADJACENCY = """
p02 p01:doi
p03 p01:title p02:doi
p04 p02:doi p03:arxiv
p05 p01:doi p04:arxiv
p06 p03:arxiv p05:title
p07 p02:title p05:doi p06:arxiv
p08 p04:doi p07:doi
p09 p06:arxiv p08:arxiv p01:doi
p10 p03:arxiv p07:title
p11 p10:doi p08:title
p12 p09:arxiv p11:doi p02:doi
p13 p12:arxiv p05:doi
p14 p13:doi p10:title p04:title
p15 p12:arxiv p14:doi
p16 p15:arxiv p11:doi
p17 p16:doi p09:title
p18 p17:doi p16:arxiv p01:title
p19 p18:arxiv p13:doi
p20 p11:title p19:doi
p21 p10:title p20:arxiv
p22 p21:arxiv p18:arxiv
p23 p22:doi p07:doi p03:title
p24 p23:doi p20:doi
p25 p24:arxiv p12:arxiv
p26 p25:doi p21:arxiv
p27 p26:doi p19:title
p28 p27:arxiv p22:doi
p29 p28:doi p24:title
p30 p29:doi p15:arxiv
p31 p30:arxiv p26:doi
p32 p28:arxiv p31:doi
p33 p32:doi p29:doi p25:title
p35 p34:doi p33:arxiv
p36 p35:doi p30:title
p37 p12:arxiv p36:arxiv
p38 p37:doi p33:title
p39 p38:doi p27:arxiv
p40 p39:arxiv p35:doi
p41 p40:doi p14:doi
p42 p41:doi p39:title
p43 p42:arxiv p17:doi
p44 p43:doi p40:arxiv
p45 p44:doi p23:title
p46 p45:arxiv p41:doi
p47 p46:doi p11:title p10:doi
p48 p47:doi p44:arxiv
p49 p48:arxiv p38:doi
p50 p49:doi p46:doi p02:title
"""

AUTHOR_YEAR = {"p33", "p42", "p50"}
INLINE = {"p34": ("p08", "doi")}

SURNAMES = """Lima Okafor Chen Diaz Park Novak Haddad Ivanova Mensah Kowalski
Tanaka Moreau Silva Bauer Rossi Nakamura Adeyemi Larsen Petrov Quispe
Fischer Kaur Duarte Varga Hughes Sato Jensen Ortiz Wright Sokolova Abebe
Lindqvist Romero Kim Farouk Brennan Castillo Yilmaz Nilsen Asante Weber
Morales Ishikawa Dubois Herrera Kovac Ferreira Olsen Gupta Murphy Vasquez
Holm Achebe Torres Ward Becker""".split()
METHODS = """Sparse Attention|Contrastive Pretraining|Bayesian Calibration|Federated Averaging
|Spectral Clustering|Causal Discovery|Active Learning|Neural Ranking|Topic Modeling
|Variational Inference|Curriculum Learning|Knowledge Distillation|Gradient Boosting
|Meta Learning|Graph Partitioning|Dense Retrieval|Speech Enhancement""".replace("\n", "").split("|")
DOMAINS = """Clinical Notes|Satellite Imagery|Legal Contracts|Protein Folding|Traffic Forecasting
|Code Search|Crop Yield Estimation|Power Grid Planning|Retail Demand|Seismic Signals
|Molecular Property Prediction|Machine Translation|Credit Risk|Wildlife Acoustics""".replace("\n", "").split("|")
VENUES = ["Journal of Applied Learning", "Proceedings of the Data Systems Workshop",
          "Transactions on Computing Research", "Annals of Statistical Methods"]
SENTENCES = [
    "This line of work measured the effect on held-out data {cite}.",
    "A related method reached similar accuracy with fewer labels {cite}.",
    "Earlier results {cite} motivated the design of our model.",
    "We follow the evaluation protocol of {cite}.",
]
EXTERNAL_TITLES = [
    "Robust Estimators under Heavy Tails",
    "Streaming Algorithms for Sketching Graphs",
    "Fairness Audits of Hiring Systems",
    "Low Precision Arithmetic for Training",
    "Benchmarks for Tabular Reasoning",
]


def edges() -> dict[str, list[tuple[str, str]]]:
    out: dict[str, list[tuple[str, str]]] = {}
    for line in ADJACENCY.strip().splitlines():
        source, *targets = line.split()
        out[source] = [tuple(target.split(":")) for target in targets]
    return out


def paper_ids() -> list[str]:
    return [f"p{index:02d}" for index in range(1, 51)]


def number(paper: str) -> int:
    return int(paper[1:])


def has_doi(paper: str) -> bool:
    return number(paper) % 3 != 0


def has_arxiv(paper: str) -> bool:
    return number(paper) % 4 == 0 or number(paper) % 3 == 0


def doi(paper: str) -> str:
    return f"10.5555/wv.{year(paper)}.{number(paper):04d}"


def arxiv(paper: str) -> str:
    return f"{year(paper) % 100:02d}{1 + number(paper) % 12:02d}.{10000 + number(paper) * 37:05d}"


def year(paper: str) -> int:
    return 2010 + number(paper) // 4


def titles() -> dict[str, str]:
    out = {}
    pairs = [(method, domain) for domain in DOMAINS for method in METHODS]
    random.Random(7).shuffle(pairs)
    for paper, (method, domain) in zip(paper_ids(), pairs):
        out[paper] = f"{method} Models for {domain}"
    out["p10"] = "Graph Neural Networks for Molecules"
    out["p11"] = "Graph Neural Networks for Molecules at Scale"
    texts = list(out.values())
    for a in texts:
        for b in texts:
            if a != b and a in b and {a, b} != {out["p10"], out["p11"]}:
                raise SystemExit(f"title {a!r} is inside {b!r}")
    return out


def authors(paper: str) -> list[str]:
    index = number(paper) - 1
    return [SURNAMES[index], SURNAMES[(index + 17) % 50], SURNAMES[(index + 31) % 50]][: 2 + index % 2]


def numbered_entry(rank: int, paper: str, by: str, title: str) -> str:
    names = ", ".join(f"{name[0]}. {name}" for name in authors(paper))
    text = f"[{rank}] {names}. {title}. {VENUES[number(paper) % 4]}, {year(paper)}."
    if by == "doi":
        text += f" doi:{doi(paper)}" if number(paper) % 2 else f" https://doi.org/{doi(paper)}"
    elif by == "arxiv":
        text += f" arXiv:{arxiv(paper)}" + ("v3" if number(paper) % 2 == 0 else "")
    return text


def apa_entry(paper: str, by: str, title: str) -> str:
    names = authors(paper)
    written = [f"{name}, {name[0]}." for name in names]
    head = ", ".join(written[:-1]) + f", & {written[-1]}"
    text = f"{head} ({year(paper)}). {title}. {VENUES[number(paper) % 4]}."
    if by == "doi":
        text += f" https://doi.org/{doi(paper)}"
    elif by == "arxiv":
        text += f" arXiv:{arxiv(paper)}"
    return text


def apa_cite(paper: str, narrative: bool) -> str:
    names = authors(paper)
    group = f"{names[0]} et al." if len(names) > 2 else f"{names[0]} and {names[1]}"
    return f"{group} ({year(paper)})" if narrative else f"({group}, {year(paper)})"


def render(paper: str, cites: list[tuple[str, str]], title_of: dict[str, str]) -> tuple[str, list[tuple[str, str]]]:
    rng = random.Random(number(paper))
    unresolved: list[tuple[str, str]] = []
    lines = [title_of[paper], "", ", ".join(authors(paper)), ""]
    if has_doi(paper):
        lines += [f"DOI: {doi(paper)}", ""]
    if has_arxiv(paper):
        lines += [f"arXiv:{arxiv(paper)}", ""]
    lines += ["# Abstract", "", f"We study {title_of[paper].lower()} and report results on three datasets.", ""]
    references = [(target, by, title_of[target]) for target, by in cites]
    external = 1 + number(paper) % 2
    for slot in range(external):
        name = EXTERNAL_TITLES[(number(paper) + slot) % len(EXTERNAL_TITLES)]
        references.append((None, f"10.9999/ext.{number(paper)}.{slot}", name))
    if paper == "p30":
        references.append((None, None, title_of["p05"].replace("Models", "Model")))
    if paper == "p31":
        references.append((None, "10.9999/ext.copy", title_of["p08"]))
    if paper == "p36":
        references.append(("self", "arxiv", title_of[paper]))
    apa = paper in AUTHOR_YEAR
    lines += ["# 1. Introduction", ""]
    body = []
    for rank, (target, by, title) in enumerate(references, start=1):
        if apa:
            cite_paper = target if target not in (None, "self") else None
            if cite_paper is None:
                continue
            cite = apa_cite(cite_paper, narrative=rank % 2 == 0)
            sentence = " ".join(SENTENCES[rank % len(SENTENCES)].replace("{cite}", "").split()).rstrip(" .")
            body.append(f"{cite} showed that {sentence[0].lower()}{sentence[1:]}." if rank % 2 == 0 else f"{sentence} {cite}.")
        else:
            body.append(SENTENCES[rank % len(SENTENCES)].replace("{cite}", f"[{rank}]"))
    if paper == "p35":
        body.append("A later survey [9] lists open problems.")
        unresolved.append(("marker", "[9]"))
    rng.shuffle(body)
    lines += [" ".join(body) if body else "We describe the setting.", "", "Section 3 describes the method and Section 4 the results.", ""]
    lines += ["# 2. Related Work", "", "Our setting differs in the size of the label set.", ""]
    lines += ["# 3. Method", "", "We train with a fixed budget of steps.", ""]
    lines += ["# 4. Results", "", "Table 1 gives the scores of each model.", ""]
    lines += ["# References", ""]
    for rank, (target, by, title) in enumerate(references, start=1):
        if target is None:
            names = f"Q. {SURNAMES[50 + rank % 6]}"
            text = f"[{rank}] {names}. {title}. Preprint, 2020."
            if apa:
                text = f"{SURNAMES[50 + rank % 6]}, Q. (2020). {title}. Preprint."
            if by is not None:
                text += f" doi:{by}"
            unresolved.append(("entry", text))
        else:
            cited = paper if target == "self" else target
            text = apa_entry(cited, by, title) if apa else numbered_entry(rank, cited, by, title)
        lines.append(text)
    return "\n".join(lines) + "\n", unresolved


def render_inline(paper: str, title_of: dict[str, str]) -> str:
    target, _ = INLINE[paper]
    return "\n".join([
        title_of[paper], "", ", ".join(authors(paper)), "", f"DOI: {doi(paper)}", "",
        "# Abstract", "", "A short note on a reproduction study.", "",
        "# 1. Note", "", f"We repeat the experiment of doi:{doi(target)} with a new seed.", "",
    ]) + "\n"


CONTRACTS = {
    "msa": """Master Services Agreement

# Article I. Definitions

Capitalized terms have the meanings in this Article I and in Exhibit A.

# Article II. Services

Provider shall perform the Services under Section 2.1 and Section 2.3(a).

# 2.1 Scope

Each statement of work describes the Services.

# 2.3 Acceptance

Client shall accept or reject each deliverable within ten days, as Article IV states.

# Article III. Fees

Fees are due under Section 3.2. Late fees are as in Section 9.9.

# 3.2 Invoices

Provider shall invoice monthly.

# Exhibit A. Definitions List

"Services" means the work under a statement of work.
""",
    "sow": """Statement of Work No. 4

This Statement of Work is issued under the Master Services Agreement between the parties.

# 1. Deliverables

The deliverables are listed in Schedule 1. Acceptance follows Section 2.3 of the Master Services Agreement.

# Schedule 1. Deliverables List

A data pipeline and a dashboard.
""",
}
CONTRACT_EDGES = [("contracts/sow.txt", "contracts/msa.txt", "title")]


class CrossReference(NamedTuple):
    path: str
    key: str
    text: str
    source: str
    target: str


CONTRACT_CROSS_REFERENCES = [
    CrossReference("contracts/msa.txt", "article 1", "Article I", "b2", "b1"),
    CrossReference("contracts/msa.txt", "exhibit a", "Exhibit A", "b2", "b13"),
    CrossReference("contracts/msa.txt", "section 2.1", "Section 2.1", "b4", "b5"),
    CrossReference("contracts/msa.txt", "section 2.3", "Section 2.3(a)", "b4", "b7"),
    CrossReference("contracts/msa.txt", "section 3.2", "Section 3.2", "b10", "b11"),
    CrossReference("contracts/sow.txt", "schedule 1", "Schedule 1", "b3", "b4"),
]
CONTRACT_UNRESOLVED = [
    ("contracts/msa.txt", "cross-reference", "Article IV"),
    ("contracts/msa.txt", "cross-reference", "Section 9.9"),
    ("contracts/sow.txt", "cross-reference", "Section 2.3"),
]


def plain_text_blocks(text: str) -> list[str]:
    body = text.split("\n", 1)[1] if "\n" in text else ""
    return [part.strip() for part in body.split("\n\n") if part.strip()]


def locator(text: str, needle: str) -> str:
    for index, block in enumerate(plain_text_blocks(text), start=1):
        if needle in block:
            return f"b{index}"
    raise SystemExit(f"no block holds {needle!r}")


def main() -> None:
    title_of = titles()
    graph = edges()
    papers = OUT / "papers"
    papers.mkdir(parents=True, exist_ok=True)
    edge_rows = []
    unresolved_rows = []
    for paper in paper_ids():
        if paper in INLINE:
            text = render_inline(paper, title_of)
            target, by = INLINE[paper]
            edge_rows.append((paper, target, by))
        else:
            cites = graph.get(paper, [])
            text, unresolved = render(paper, cites, title_of)
            edge_rows += [(paper, target, by) for target, by in cites]
            unresolved_rows += [(paper, kind, item) for kind, item in unresolved]
        (papers / f"{paper}.txt").write_text(text, encoding="utf-8")
    cross_rows = []
    for paper in paper_ids():
        text = (papers / f"{paper}.txt").read_text(encoding="utf-8")
        if "Section 3 describes" not in text:
            continue
        path = f"papers/{paper}.txt"
        source = locator(text, "Section 3 describes")
        cross_rows.append(
            CrossReference(path, "section 3", "Section 3", source, locator(text, "3. Method"))
        )
        cross_rows.append(
            CrossReference(path, "section 4", "Section 4", source, locator(text, "4. Results"))
        )
    contracts = OUT / "contracts"
    contracts.mkdir(parents=True, exist_ok=True)
    for name, text in CONTRACTS.items():
        (contracts / f"{name}.txt").write_text(text, encoding="utf-8")
    with (OUT / "edges.tsv").open("w", encoding="utf-8") as out:
        out.write("from\tto\tby\n")
        rows = [(f"papers/{a}.txt", f"papers/{b}.txt", by) for a, b, by in edge_rows] + CONTRACT_EDGES
        for row in sorted(rows):
            out.write("\t".join(row) + "\n")
    with (OUT / "unresolved.tsv").open("w", encoding="utf-8") as out:
        out.write("path\tkind\ttext\n")
        rows = [(f"papers/{a}.txt", kind, item) for a, kind, item in unresolved_rows] + CONTRACT_UNRESOLVED
        for row in sorted(rows):
            out.write("\t".join(row) + "\n")
    with (OUT / "cross_references.tsv").open("w", encoding="utf-8") as out:
        out.write("path\tkey\ttext\tfrom\tto\n")
        for row in sorted(cross_rows + CONTRACT_CROSS_REFERENCES):
            out.write("\t".join(row) + "\n")


if __name__ == "__main__":
    main()
