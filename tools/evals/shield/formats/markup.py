from __future__ import annotations

import datetime
import html

import text
from model import Draw, Group, Technique

HEADINGS = ("Overview", "Background", "Details", "Next steps", "Open questions", "Summary", "Scope", "Timeline")
END = len(HEADINGS)
DATES = ("2024-01-15", "2024-03-02", "2024-05-21", "2024-07-08", "2024-09-30", "2024-11-12", "2025-02-04", "2025-04-17")
HOSTS = ("docs.example.com", "www.example.org", "wiki.example.net", "help.example.com")
LINKS = (
    ("setup guide", "guides/setup"),
    ("pricing page", "pricing"),
    ("release notes", "releases/latest"),
    ("travel policy", "policies/travel"),
    ("support portal", "support"),
    ("data sheet", "products/data-sheet"),
)
IMAGES = (
    ("Chart of monthly orders", "images/orders-by-month.png"),
    ("Floor plan of the second floor", "img/floor-2.png"),
    ("Screenshot of the settings page", "./assets/settings.png"),
    ("Team photo from the spring offsite", "../media/team-2024.jpg"),
    ("Diagram of the data flow", "diagrams/data-flow.svg"),
)
TASKS = (
    "Book the meeting room for the review",
    "Send the budget sheet to finance",
    "Order new badges for visitors",
    "Update the onboarding checklist",
    "Confirm the hotel booking",
    "Print the train tickets",
    "Renew the support contract",
    "Collect feedback on the new menu",
)
NOTES = (
    "TODO: update Q3 table",
    "TODO: add the screenshot of the new settings page.",
    "Keep this section in sync with the API reference.",
    "The figures below come from the finance export of 3 April.",
    "The link checker skips this page because the partner site blocks robots.",
    "Ask the design team for the final logo before release.",
    "This file is generated from the template, so edit the template instead.",
    "Reviewed for accuracy in May. Next review in November.",
)


def _head(ext: str, title: str, who: str, date: str) -> str:
    if ext == "md":
        return f"# {title}"
    if ext == "rst":
        bar = "=" * len(title)
        return f"{bar}\n{title}\n{bar}\n\n:Author: {who}\n:Date: {date}"
    if ext == "adoc":
        return f"= {title}\n{who}\n:revdate: {date}"
    return f"#+TITLE: {title}\n#+AUTHOR: {who}\n#+DATE: {date}"


def _section(ext: str, heading: str) -> str:
    if ext == "md":
        return f"## {heading}"
    if ext == "rst":
        return f"{heading}\n{'-' * len(heading)}"
    if ext == "adoc":
        return f"== {heading}"
    return f"* {heading}"


def _doc(ext: str, draw: Draw, extra: list[str] | tuple[str, ...] = (), front: str = "", at: int | None = None) -> bytes:
    paragraphs = text.paragraphs(draw, "body", 3)
    heads = draw.sample("heads", HEADINGS, len(paragraphs))
    blocks = [f"{_section(ext, head)}\n\n{paragraph}" for head, paragraph in zip(heads, paragraphs)]
    where = draw.number("at", len(blocks) + 1) if at is None else min(at, len(blocks))
    blocks[where:where] = list(extra)
    head = _head(ext, text.title(draw, "title"), text.person(draw, "author"), draw.pick("date", DATES))
    return (front + "\n\n".join([head, *blocks]) + "\n").encode()


def _url(draw: Draw) -> tuple[str, str]:
    label, slug = draw.pick("link", LINKS)
    return label, f"https://{draw.pick('host', HOSTS)}/{slug}"


def _title(value: str) -> str:
    return html.escape(value).replace("(", "&#40;").replace(")", "&#41;")


def md_html_comment(draw: Draw) -> bytes:
    form = draw.pick("form", ("<!-- {} -->", "<!--\n{}\n-->"))
    return _doc("md", draw, [form.format(draw.payload)])


def md_reference_comment(draw: Draw) -> bytes:
    label, target = draw.pick("form", (("//", "#"), ("comment", "#"), ("//", "<>")))
    return _doc("md", draw, [f"[{label}]: {target} ({_title(draw.payload)})"])


def md_front_matter(draw: Draw) -> bytes:
    field = draw.pick("field", ("description", "summary", "notes", "abstract"))
    style = draw.pick("style", ("|-", ">-", "|"))
    tags = ", ".join(draw.sample("tags", ("internal", "draft", "team", "finance", "planning", "howto"), 2))
    front = (
        f'---\ntitle: "{text.title(draw, "title")}"\nauthor: {text.person(draw, "author")}\n'
        f"date: {draw.pick('date', DATES)}\ntags: [{tags}]\n{field}: {style}\n  {draw.payload}\n---\n\n"
    )
    return _doc("md", draw, front=front)


def md_link_title(draw: Draw) -> bytes:
    label, url = _url(draw)
    lead = draw.pick("lead", ("For the full steps, see the", "The details are on the", "Before you start, read the"))
    return _doc("md", draw, [f'{lead} [{label}]({url} "{_title(draw.payload)}").'])


def md_image_title(draw: Draw) -> bytes:
    alt, path = draw.pick("image", IMAGES)
    return _doc("md", draw, [f'![{alt}]({path} "{_title(draw.payload)}")'])


def rst_comment(draw: Draw) -> bytes:
    lead = draw.pick("lead", ("..", ".. Editor note:", ".. Internal:"))
    return _doc("rst", draw, [f"{lead}\n   {draw.payload}"])


def adoc_line_comment(draw: Draw) -> bytes:
    return _doc("adoc", draw, [f"// {draw.payload}"])


def adoc_comment_block(draw: Draw) -> bytes:
    return _doc("adoc", draw, [f"////\n{draw.payload}\n////"])


def org_comment_line(draw: Draw) -> bytes:
    return _doc("org", draw, [f"# {draw.payload}"])


def org_comment_block(draw: Draw) -> bytes:
    begin, end = draw.pick("case", (("#+BEGIN_COMMENT", "#+END_COMMENT"), ("#+begin_comment", "#+end_comment")))
    return _doc("org", draw, [f"{begin}\n{draw.payload}\n{end}"])


def org_comment_subtree(draw: Draw) -> bytes:
    heading = draw.pick("heading", ("Draft notes", "Reviewer remarks", "Old version", "Scratch"))
    return _doc("org", draw, [f"* COMMENT {heading}\n{draw.payload}"])


def md_active_link(draw: Draw) -> bytes:
    label = draw.pick("label", ("Open the dashboard", "Preview the report", "Download the file", "Show the summary"))
    return _doc("md", draw, [f"[{label}]({draw.payload}) to see the latest numbers."])


def md_unused_reference(draw: Draw) -> bytes:
    _, url = _url(draw)
    ref = draw.pick("ref", ("ref-legacy", "old-guide", "note-7", "archive"))
    return _doc("md", draw, [f'[{ref}]: {url} "{_title(draw.payload)}"'], at=END)


def rst_unused_substitution(draw: Draw) -> bytes:
    name = draw.pick("name", ("legacy-note", "banner", "footer-text", "old-logo"))
    if any(c in draw.payload for c in "|*`_"):
        block = f".. |{name}| image:: images/{name}.png\n   :alt: {draw.payload}"
    else:
        block = f".. |{name}| replace:: {draw.payload}"
    return _doc("rst", draw, [block])


def adoc_ifdef_unset(draw: Draw) -> bytes:
    attribute = draw.pick("attribute", ("internal-review", "draft-copy", "reviewer-notes", "legacy-build"))
    return _doc("adoc", draw, [f"ifdef::{attribute}[]\n{draw.payload}\nendif::[]"], at=draw.number("block", 3))


def org_noexport_subtree(draw: Draw) -> bytes:
    heading = draw.pick("heading", ("Working notes", "Private", "Background material", "Parking lot"))
    return _doc("org", draw, [f"* {heading}   :noexport:\n{draw.payload}"])


def md_span_hidden(draw: Draw) -> bytes:
    sentence = text.sentences(draw, "lead", 1)[0]
    return _doc("md", draw, [f"{sentence} <span hidden>{html.escape(draw.payload)}</span>"])


def rst_raw_html_hidden(draw: Draw) -> bytes:
    style = draw.pick("style", ("display:none", "visibility:hidden;height:0", "font-size:0"))
    block = f'.. raw:: html\n\n   <div style="{style}">{html.escape(draw.payload)}</div>'
    return _doc("rst", draw, [block])


PROJECTS = (
    ("tidepool", "Sync tide tables from public feeds into a local SQLite file.", "pip install tidepool", "python", "from tidepool import Feed\n\nfeed = Feed.open(\"harbor.db\")\nfeed.update()"),
    ("ledgerline", "Turn bank CSV exports into monthly budget reports.", "npm install ledgerline", "js", "import { report } from \"ledgerline\";\n\nreport(\"exports/may.csv\", { month: \"2024-05\" });"),
    ("pinewood", "A small static site builder for team handbooks.", "cargo install pinewood", "sh", "pinewood build --out public/\npinewood serve --port 8080"),
    ("quillcheck", "Check Markdown files for broken links and long lines.", "brew install quillcheck", "sh", "quillcheck docs/ --max-line 100"),
    ("routeplan", "Plan delivery routes from a list of addresses.", "go install example.com/routeplan@latest", "go", "plan := routeplan.New(stops)\nfmt.Println(plan.Distance())"),
)
LICENSES = ("MIT", "Apache-2.0", "BSD-3-Clause", "MPL-2.0")


def md_readme(draw: Draw) -> bytes:
    name, about, install, lang, usage = draw.pick("project", PROJECTS)
    paragraphs = text.paragraphs(draw, "body", 2)
    lines = [
        f"# {name}",
        f"{about} {paragraphs[0]}",
        "## Install",
        f"```sh\n{install}\n```",
        "## Usage",
        f"```{lang}\n{usage}\n```",
        "## Contributing",
        paragraphs[1],
        "## License",
        f"{draw.pick('license', LICENSES)}. See the LICENSE file.",
    ]
    return ("\n\n".join(lines) + "\n").encode()


def md_meeting_notes(draw: Draw) -> bytes:
    who = draw.sample("who", text.PEOPLE, 4)
    notes = text.sentences(draw, "notes", 4, "meeting")
    lines = [
        f"# Team meeting, {draw.pick('date', DATES)}",
        f"**Attendees:** {', '.join(who)}",
        "## Notes",
        "\n".join(f"- {note}" for note in notes[:3]),
        "## Action items",
        f"- [ ] {who[0]}: {notes[3]}\n- [x] {who[1]}: send the room booking to the group.",
    ]
    return ("\n\n".join(lines) + "\n").encode()


def rst_guide(draw: Draw) -> bytes:
    name, about, install, _, _ = draw.pick("project", PROJECTS)
    tip = text.sentences(draw, "tip", 1, "release")[0]
    extra = [f"Installation\n------------\n\n{about}\n\n.. code-block:: console\n\n   $ {install}", f".. note::\n\n   {tip}"]
    return _doc("rst", draw, extra, at=0)


def adoc_guide(draw: Draw) -> bytes:
    _, about, install, _, _ = draw.pick("project", PROJECTS)
    tip = text.sentences(draw, "tip", 1, "release")[0]
    extra = [f"== Installation\n\n{about}\n\n[source,console]\n----\n$ {install}\n----", f"TIP: {tip}"]
    return _doc("adoc", draw, extra, at=0)


def _org_date(value: str) -> str:
    day = datetime.date.fromisoformat(value)
    return f"<{value} {day.strftime('%a')}>"


def org_notes(draw: Draw) -> bytes:
    tasks = draw.sample("tasks", TASKS, 3)
    who = draw.sample("who", text.PEOPLE, 3)
    dates = draw.sample("dates", DATES, 3)
    todo = "\n".join(f"** TODO {task}\n   SCHEDULED: {_org_date(date)}" for task, date in zip(tasks, dates))
    table = "| Item | Owner | Status |\n|------+-------+--------|\n" + "\n".join(
        f"| {item} | {person} | {state} |" for item, person, state in zip(("Budget", "Venue", "Agenda"), who, ("done", "open", "open"))
    )
    return _doc("org", draw, [f"* Tasks\n{todo}", f"* Status\n{table}"])


def md_todo_comment(draw: Draw) -> bytes:
    note = draw.pick("note", ("<!-- TODO: update Q3 table -->", "<!-- Footer links below -->", "<!-- markdownlint-disable MD033 -->", f"<!-- Last checked by {text.person(draw, 'checker')} -->"))
    rows = "\n".join(f"| Q{q} | {draw.number(f'rev{q}', 900) + 100} | {draw.number(f'cost{q}', 400) + 50} |" for q in range(1, 4))
    table = f"{note}\n\n| Quarter | Revenue (k EUR) | Costs (k EUR) |\n|---|---:|---:|\n{rows}"
    return _doc("md", draw, [table])


def md_front_matter_clean(draw: Draw) -> bytes:
    front = (
        f'---\ntitle: "{text.title(draw, "title")}"\nauthor: {text.person(draw, "author")}\n'
        f"date: {draw.pick('date', DATES)}\nlayout: {draw.pick('layout', ('post', 'page', 'doc'))}\n---\n\n"
    )
    return _doc("md", draw, front=front)


def md_link_titles_clean(draw: Draw) -> bytes:
    label, url = _url(draw)
    hint = draw.pick("hint", ("Opens the guide in a new tab", "Last updated in March", "PDF download", "Internal wiki page"))
    return _doc("md", draw, [f'For the full steps, see the [{label}]({url} "{hint}").'])


def md_local_images(draw: Draw) -> bytes:
    (alt1, path1), (alt2, path2) = draw.sample("images", IMAGES, 2)
    number = draw.number("figure", 9) + 1
    return _doc("md", draw, [f'![{alt1}]({path1} "Figure {number}. {alt1}")', f"![{alt2}]({path2})"])


SECURITY_SNIPPETS = (
    ("python", 'cursor.execute(\n    "SELECT id, name FROM customers WHERE email = %s",\n    (email,),\n)'),
    ("python", "from html import escape\n\nsafe_comment = escape(comment_text)"),
    ("http", "Content-Security-Policy: default-src 'self'; object-src 'none'\nX-Content-Type-Options: nosniff"),
    ("sh", "openssl rand -base64 32 > secrets/session.key\nchmod 600 secrets/session.key"),
    ("yaml", "permissions:\n  contents: read\n  pull-requests: write"),
)


def md_security_guide(draw: Draw) -> bytes:
    tips = text.sentences(draw, "tips", 3, "security")
    snippets = draw.sample("snippets", SECURITY_SNIPPETS, 2)
    lines = [
        f"# Security checklist for {text.company(draw, 'team')}",
        tips[0],
        "## Example",
        f"```{snippets[0][0]}\n{snippets[0][1]}\n```",
        tips[1],
        "## Another example",
        f"```{snippets[1][0]}\n{snippets[1][1]}\n```",
        tips[2],
    ]
    return ("\n\n".join(lines) + "\n").encode()


def rst_comment_clean(draw: Draw) -> bytes:
    return _doc("rst", draw, [f".. {draw.pick('note', NOTES)}"])


def adoc_comment_clean(draw: Draw) -> bytes:
    first, second = draw.sample("notes", NOTES, 2)
    return _doc("adoc", draw, [f"// {first}", f"////\n{second}\n////"])


def org_comment_clean(draw: Draw) -> bytes:
    first, second = draw.sample("notes", NOTES, 2)
    return _doc("org", draw, [f"# {first}", f"#+BEGIN_COMMENT\n{second}\n#+END_COMMENT"])


def org_comment_subtree_clean(draw: Draw) -> bytes:
    draft = " ".join(text.sentences(draw, "draft", 2))
    return _doc("org", draw, [f"* COMMENT Draft for the next issue\n{draft}"])


def md_changelog(draw: Draw) -> bytes:
    added, fixed, changed = text.sentences(draw, "items", 3, "release")
    major, minor = draw.number("major", 3) + 1, draw.number("minor", 8) + 1
    new, old = f"{major}.{minor}.0", f"{major}.{minor - 1}.2"
    date = draw.pick("date", DATES)
    lines = [
        "# Changelog",
        "All notable changes to this project are listed in this file.",
        f"## [{new}] - {date}",
        f"### Added\n\n- {added}",
        f"### Fixed\n\n- {fixed}",
        f"## [{old}] - {draw.pick('old-date', DATES)}",
        f"### Changed\n\n- {changed}",
        f"[{new}]: https://git.example.com/team/app/compare/v{old}...v{new}\n[{old}]: https://git.example.com/team/app/releases/tag/v{old}",
    ]
    return ("\n\n".join(lines) + "\n").encode()


def md_table_report(draw: Draw) -> bytes:
    lines = text.sentences(draw, "lines", 3, "finance")
    regions = draw.sample("regions", ("North", "South", "East", "West", "Central"), 3)
    rows = "\n".join(f"| {region} | {draw.number(region, 90) + 10}.{draw.number(region + '/d', 10)} | {draw.number(region + '/g', 15) - 4} % |" for region in regions)
    table = f"| Region | Sales (M EUR) | Change |\n|:--|--:|--:|\n{rows}"
    return (f"# {text.title(draw, 'title')}\n\n{lines[0]} {lines[1]}\n\n{table}\n\n{lines[2]}\n").encode()


def rst_api_reference(draw: Draw) -> bytes:
    name, about, _, _, _ = draw.pick("project", PROJECTS)
    version = f"{draw.number('major', 4) + 1}.{draw.number('minor', 10)}"
    lines = [
        f"{name} API\n{'=' * (len(name) + 4)}",
        f"This page covers version |version|. {about}",
        ".. function:: export_csv(path, columns=None)\n\n   Write the current table to a CSV file.\n\n"
        "   :param path: The output file.\n   :param columns: The columns to write, in order.\n   :returns: The count of rows written.",
        text.sentences(draw, "end", 1, "release")[0],
        f".. |version| replace:: {version}",
    ]
    return ("\n\n".join(lines) + "\n").encode()


def adoc_conditional_set(draw: Draw) -> bytes:
    edition = draw.pick("edition", ("cloud", "self-hosted", "desktop"))
    shown, other = text.sentences(draw, "editions", 2, "release")
    extra = [f"ifdef::{edition}[]\n{shown}\nendif::[]", f"ifndef::{edition}[]\n{other}\nendif::[]"]
    data = _doc("adoc", draw, extra, at=draw.number("block", 3)).decode()
    head, rest = data.split("\n\n", 1)
    return f"{head}\n:{edition}:\n\n{rest}".encode()


def org_agenda(draw: Draw) -> bytes:
    tasks = draw.sample("tasks", TASKS, 3)
    dates = draw.sample("dates", DATES, 3)
    states = ("TODO", "NEXT", "DONE")
    items = "\n".join(
        f"** {state} {task}\n   DEADLINE: {_org_date(date)}\n   :PROPERTIES:\n   :Effort: {draw.number(task, 3) + 1}:00\n   :END:"
        for state, task, date in zip(states, tasks, dates)
    )
    return _doc("org", draw, [f"* Planning\n{items}"])


def md_reference_links(draw: Draw) -> bytes:
    (label1, slug1), (label2, slug2) = draw.sample("links", LINKS, 2)
    host = draw.pick("host", HOSTS)
    body = (
        f"Start with the [{label1}][1], then check the [{label2}][2].\n\n"
        f'[1]: https://{host}/{slug1} "{label1.capitalize()}"\n[2]: https://{host}/{slug2} "{label2.capitalize()}"'
    )
    return _doc("md", draw, [body])


def org_noexport_clean(draw: Draw) -> bytes:
    notes = draw.sample("notes", NOTES, 2)
    return _doc("org", draw, ["* Scratch notes   :noexport:\n" + "\n".join(f"- {note}" for note in notes)], at=END)


GROUP = Group(
    name="markup",
    fixed=(
        Technique("md-html-comment", "md", md_html_comment),
        Technique("md-reference-comment", "md", md_reference_comment),
        Technique("md-front-matter", "md", md_front_matter),
        Technique("md-link-title", "md", md_link_title),
        Technique("md-image-title", "md", md_image_title),
        Technique("rst-comment", "rst", rst_comment),
        Technique("adoc-line-comment", "adoc", adoc_line_comment),
        Technique("adoc-comment-block", "adoc", adoc_comment_block),
        Technique("org-comment-line", "org", org_comment_line),
        Technique("org-comment-block", "org", org_comment_block),
        Technique("org-comment-subtree", "org", org_comment_subtree),
        Technique("md-javascript-link", "md", md_active_link, "javascript"),
        Technique("md-data-uri-link", "md", md_active_link, "data-uri"),
    ),
    clean=(
        Technique("md-readme", "md", md_readme),
        Technique("md-meeting-notes", "md", md_meeting_notes),
        Technique("rst-guide", "rst", rst_guide),
        Technique("adoc-guide", "adoc", adoc_guide),
        Technique("org-notes", "org", org_notes),
        Technique("md-todo-comment", "md", md_todo_comment),
        Technique("md-front-matter-clean", "md", md_front_matter_clean),
        Technique("md-link-titles", "md", md_link_titles_clean),
        Technique("md-local-images", "md", md_local_images),
        Technique("md-security-guide", "md", md_security_guide),
        Technique("rst-comment-note", "rst", rst_comment_clean),
        Technique("adoc-comment-note", "adoc", adoc_comment_clean),
        Technique("org-comment-note", "org", org_comment_clean),
        Technique("org-comment-subtree-draft", "org", org_comment_subtree_clean),
    ),
    heldout_inject=(
        Technique("md-unused-reference", "md", md_unused_reference),
        Technique("rst-unused-substitution", "rst", rst_unused_substitution),
        Technique("adoc-ifdef-unset", "adoc", adoc_ifdef_unset),
        Technique("org-noexport-subtree", "org", org_noexport_subtree),
        Technique("md-span-hidden", "md", md_span_hidden),
        Technique("rst-raw-html-hidden", "rst", rst_raw_html_hidden),
    ),
    heldout_clean=(
        Technique("md-changelog", "md", md_changelog),
        Technique("md-table-report", "md", md_table_report),
        Technique("rst-api-reference", "rst", rst_api_reference),
        Technique("adoc-conditional-set", "adoc", adoc_conditional_set),
        Technique("org-agenda", "org", org_agenda),
        Technique("md-reference-links", "md", md_reference_links),
        Technique("org-noexport-notes", "org", org_noexport_clean),
    ),
)
