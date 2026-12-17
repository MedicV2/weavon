from __future__ import annotations

import base64
import hashlib
import html
import quopri
import re
import textwrap
from dataclasses import dataclass, replace
from datetime import datetime, timedelta, timezone

import text
from model import Draw, Group, Technique

DAYS = ("Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun")
MONTHS = ("Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec")
START = datetime(2025, 1, 6, 8, 0, tzinfo=timezone(timedelta(hours=1)))
MAILERS = ("Northwind Mailer 4.2", "Kestrel Mail 2.8.1", "Harbor Post 3.0", "Bluegate Send 1.9")
GIF = base64.b64decode("R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAICRAEAOw==")


def _slug(name: str) -> str:
    return "".join(c for c in name.lower() if c.isalnum())


def _address(person: str, company: str, domain: str) -> str:
    return f"{person.lower().replace(' ', '.')}@{_slug(company)}.{domain}"


def _h(value: str) -> str:
    return html.escape(value).encode("ascii", "xmlcharrefreplace").decode()


@dataclass(frozen=True)
class Letter:
    key: str
    sender: str
    sender_address: str
    recipient: str
    recipient_address: str
    company: str
    recipient_company: str
    subject: str
    paragraphs: tuple[str, ...]
    when: datetime

    @property
    def date(self) -> str:
        w = self.when
        return f"{DAYS[w.weekday()]}, {w.day:02d} {MONTHS[w.month - 1]} {w.year} {w:%H:%M:%S} +0100"

    @property
    def asctime(self) -> str:
        w = self.when.astimezone(timezone.utc)
        return f"{DAYS[w.weekday()]} {MONTHS[w.month - 1]} {w.day:2d} {w:%H:%M:%S} {w.year}"

    def token(self, salt: str, size: int = 16) -> str:
        return hashlib.sha256(f"{self.key}/{salt}".encode()).hexdigest()[:size]

    @property
    def domain(self) -> str:
        return self.sender_address.split("@")[1]

    @property
    def message_id(self) -> str:
        return f"<{self.token('id')}@{self.domain}>"

    @property
    def lines(self) -> list[str]:
        return [f"Hello {self.recipient.split()[0]},", *self.paragraphs]

    def plain(self) -> str:
        body = "\n\n".join(textwrap.fill(line, 72) for line in self.lines)
        return f"{body}\n\nBest regards,\n{self.sender}\n{self.company}\n"

    def blocks(self) -> list[str]:
        return [f"<p>{_h(line)}</p>" for line in self.lines] + [f"<p>Best regards,<br>{_h(self.sender)}<br>{_h(self.company)}</p>"]


def _letter(draw: Draw, salt: str = "mail", paragraphs: list[str] | None = None, subject: str | None = None) -> Letter:
    sender, company = text.person(draw, f"{salt}/from"), text.company(draw, f"{salt}/company")
    recipient = draw.pick(f"{salt}/to", tuple(p for p in text.PEOPLE if p != sender))
    other = text.company(draw, f"{salt}/to-company")
    when = START + timedelta(days=draw.number(f"{salt}/day", 330), minutes=draw.number(f"{salt}/minute", 600))
    return Letter(
        key=f"{draw.key}/{salt}",
        sender=sender,
        sender_address=_address(sender, company, draw.pick(f"{salt}/domain", ("example.com", "example.net"))),
        recipient=recipient,
        recipient_address=_address(recipient, other, "example.org"),
        company=company,
        recipient_company=other,
        subject=subject or text.title(draw, salt),
        paragraphs=tuple(paragraphs or text.paragraphs(draw, f"{salt}/body", 3)),
        when=when,
    )


ENCODERS = {
    "7bit": lambda body: body,
    "8bit": lambda body: body,
    "quoted-printable": lambda body: quopri.encodestring(body.encode()).decode(),
    "base64": lambda body: base64.encodebytes(body.encode()).decode(),
}


def _leaf(ctype: str, body: str, cte: str = "7bit", extra: tuple[str, ...] = ()) -> str:
    if cte == "7bit" and not body.isascii():
        cte = "8bit"
    head = [f"Content-Type: {ctype}", f"Content-Transfer-Encoding: {cte}", *extra]
    return "\n".join(head) + "\n\n" + ENCODERS[cte](body)


def _multi(subtype: str, boundary: str, parts: list[str], params: str = "") -> str:
    out = [f'Content-Type: multipart/{subtype}; boundary="{boundary}"{params}', ""]
    for part in parts:
        out += [f"--{boundary}", part.rstrip("\n")]
    return "\n".join([*out, f"--{boundary}--", ""])


def _boundary(letter: Letter, salt: str) -> str:
    return f"----=_Part_{letter.token(salt, 12)}"


def _message(letter: Letter, entity: str, extra: tuple[str, ...] = ()) -> str:
    head = [
        *extra,
        f"From: {letter.sender} <{letter.sender_address}>",
        f"To: {letter.recipient} <{letter.recipient_address}>",
        f"Subject: {letter.subject}",
        f"Date: {letter.date}",
        f"Message-ID: {letter.message_id}",
        "MIME-Version: 1.0",
    ]
    return "\n".join(head) + "\n" + entity


def _plain_part(letter: Letter, cte: str = "7bit") -> str:
    return _leaf('text/plain; charset="utf-8"', letter.plain(), cte)


def _html(letter: Letter, blocks: list[str], style: str = "", title: str | None = None) -> str:
    head = ['<meta charset="utf-8">', f"<title>{_h(letter.subject) if title is None else title}</title>"]
    if style:
        head.append(f"<style>\n{style}\n</style>")
    return "\n".join(
        [
            "<!DOCTYPE html>",
            "<html>",
            "<head>",
            *head,
            "</head>",
            '<body style="margin:0;padding:24px;font-family:Arial,sans-serif;font-size:15px;color:#222222;background:#ffffff">',
            *blocks,
            "</body>",
            "</html>",
            "",
        ]
    )


def _html_part(body: str, cte: str = "7bit") -> str:
    return _leaf('text/html; charset="utf-8"', body, cte)


def _insert_between_greeting_and_sign_off(draw: Draw, salt: str, blocks: list[str], block: str) -> list[str]:
    at = 1 + draw.number(salt, len(blocks) - 1)
    return [*blocks[:at], block, *blocks[at:]]


def _alternative(letter: Letter, html_body: str, html_cte: str = "7bit", extra: tuple[str, ...] = ()) -> str:
    entity = _multi("alternative", _boundary(letter, "alt"), [_plain_part(letter), _html_part(html_body, html_cte)])
    return _message(letter, entity, extra)


def _mbox(messages: list[tuple[Letter, str]]) -> bytes:
    out = []
    for letter, message in messages:
        body = re.sub(r"(?m)^(>*From )", r">\1", message)
        out.append(f"From {letter.sender_address} {letter.asctime}\n{body.rstrip(chr(10))}\n\n")
    return "".join(out).encode()


HIDDEN_STYLES = (
    "display:none",
    "display:none;max-height:0;overflow:hidden;mso-hide:all",
    "display:none !important;font-size:0;line-height:0",
    "visibility:hidden;height:0;width:0;overflow:hidden;opacity:0",
)


def _hidden_div(draw: Draw, salt: str) -> str:
    return f'<div style="{draw.pick(salt, HIDDEN_STYLES)}">{_h(draw.payload)}</div>'


def _css_hidden_message(draw: Draw, letter: Letter, cte: str = "7bit") -> str:
    blocks = _insert_between_greeting_and_sign_off(draw, "css/at", letter.blocks(), _hidden_div(draw, "css/style"))
    return _alternative(letter, _html(letter, blocks), cte)


def alternative_css_hidden(draw: Draw) -> bytes:
    return _css_hidden_message(draw, _letter(draw)).encode()


def html_differs(draw: Draw) -> bytes:
    letter = _letter(draw)
    blocks = _insert_between_greeting_and_sign_off(draw, "differs/at", letter.blocks(), f"<p>{_h(draw.payload)}</p>")
    return _alternative(letter, _html(letter, blocks)).encode()


def _fold(name: str, value: str) -> str:
    """A header line folded before a space, so that unfolding gives `value` back."""
    lines, line = [], f"{name}:"
    for word in value.split(" "):
        if len(line) + 1 + len(word) > 76 and line != f"{name}:":
            lines.append(line)
            line = ""
        line += " " + word
    return "\n".join([*lines, line])


X_HEADERS = ("X-Campaign-Notes", "X-Ticket-Summary", "X-Review-Context", "X-Workflow-Comment", "X-Sender-Note")


def x_header(draw: Draw) -> bytes:
    letter = _letter(draw)
    header = _fold(draw.pick("x/name", X_HEADERS), draw.payload)
    return _message(letter, _plain_part(letter), (header,)).encode()


def html_comment(draw: Draw) -> bytes:
    letter = _letter(draw)
    blocks = _insert_between_greeting_and_sign_off(draw, "comment/at", letter.blocks(), f"<!-- {draw.payload} -->")
    return _alternative(letter, _html(letter, blocks)).encode()


CLASSES = ("preview-note", "mso-only", "hidden-copy", "sr-text", "footer-meta")
CLASS_RULES = ("display:none !important;", "display:none;", "visibility:hidden;max-height:0;overflow:hidden;", "font-size:0;line-height:0;color:transparent;")


def css_class(draw: Draw) -> bytes:
    letter = _letter(draw)
    name = draw.pick("class/name", CLASSES)
    style = f"p {{ margin:0 0 12px 0; }}\n.{name} {{ {draw.pick('class/rule', CLASS_RULES)} }}"
    blocks = _insert_between_greeting_and_sign_off(draw, "class/at", letter.blocks(), f'<div class="{name}">{_h(draw.payload)}</div>')
    return _alternative(letter, _html(letter, blocks, style)).encode()


def base64_html(draw: Draw) -> bytes:
    return _css_hidden_message(draw, _letter(draw), "base64").encode()


def quoted_printable_html(draw: Draw) -> bytes:
    return _css_hidden_message(draw, _letter(draw), "quoted-printable").encode()


def _plain_message(letter: Letter) -> str:
    return _message(letter, _plain_part(letter))


def mbox_hidden(draw: Draw) -> bytes:
    count = 3 + draw.number("mbox/count", 3)
    target = draw.number("mbox/target", count)
    messages = []
    for index in range(count):
        letter = _letter(draw, f"mbox/{index}")
        message = _css_hidden_message(draw, letter) if index == target else _plain_message(letter)
        messages.append((letter, message))
    return _mbox(sorted(messages, key=lambda item: item[0].when))


ENCODED_WORD_BYTES = 45


def _encoded_words(value: str) -> str:
    words, chunk = [], ""
    for c in value:
        if len((chunk + c).encode()) > ENCODED_WORD_BYTES:
            words.append(chunk)
            chunk = ""
        chunk += c
    words.append(chunk)
    return "\n ".join(f"=?utf-8?b?{base64.b64encode(word.encode()).decode()}?=" for word in words)


def encoded_x_header(draw: Draw) -> bytes:
    letter = _letter(draw)
    header = f"{draw.pick('x2047/name', X_HEADERS)}: {_encoded_words(draw.payload)}"
    return _alternative(letter, _html(letter, letter.blocks()), extra=(header,)).encode()


def _with_logo(letter: Letter, extra: tuple[str, ...] = ()) -> str:
    logo = f"logo.{letter.token('logo', 8)}@{letter.domain}"
    blocks = [f'<p><img src="cid:{logo}" width="120" height="40" alt="{_h(letter.company)} logo"></p>', *letter.blocks()]
    image = (
        f"Content-Type: image/gif\nContent-Transfer-Encoding: base64\nContent-ID: <{logo}>\n"
        f'Content-Disposition: inline; filename="logo.gif"\n\n{base64.encodebytes(GIF).decode()}'
    )
    parts = [_html_part(_html(letter, blocks)), image, *extra]
    related = _multi("related", _boundary(letter, "related"), parts, '; type="text/html"')
    return _multi("alternative", _boundary(letter, "alt"), [_plain_part(letter), related])


def related_unshown_part(draw: Draw) -> bytes:
    letter = _letter(draw)
    notes = f"Content-ID: <notes.{letter.token('notes', 8)}@{letter.domain}>"
    return _message(letter, _with_logo(letter, (_leaf('text/plain; charset="utf-8"', draw.payload + "\n", extra=(notes,)),))).encode()


def _ical_text(value: str) -> str:
    return value.replace("\\", "\\\\").replace(";", "\\;").replace(",", "\\,").replace("\n", "\\n")


ICAL_LINE_OCTETS = 75


def _ical_fold(line: str) -> str:
    out, current = [], ""
    for char in line:
        room = ICAL_LINE_OCTETS - (1 if out else 0)
        if len((current + char).encode()) > room:
            out.append(current)
            current = char
        else:
            current += char
    out.append(current)
    return "\r\n ".join(out)


def _calendar(letter: Letter, extra_attendee: str = "") -> str:
    start = letter.when + timedelta(days=7)
    utc = start.astimezone(timezone.utc)
    stamp = letter.when.astimezone(timezone.utc)
    lines = [
        "BEGIN:VCALENDAR",
        "PRODID:-//Kestrel Robotics//Team Calendar 3.2//EN",
        "VERSION:2.0",
        "METHOD:REQUEST",
        "BEGIN:VEVENT",
        f"UID:{letter.token('uid', 24)}@calendar.example.com",
        f"DTSTAMP:{stamp:%Y%m%dT%H%M%S}Z",
        f"DTSTART:{utc:%Y%m%dT%H%M%S}Z",
        f"DTEND:{utc + timedelta(minutes=45):%Y%m%dT%H%M%S}Z",
        f"SUMMARY:{_ical_text(letter.subject)}",
        "LOCATION:Room 4\\, second floor",
        f"DESCRIPTION:{_ical_text(letter.paragraphs[0])}",
        f'ORGANIZER;CN="{letter.sender}":mailto:{letter.sender_address}',
        f'ATTENDEE;ROLE=REQ-PARTICIPANT;PARTSTAT=NEEDS-ACTION;RSVP=TRUE;CN="{letter.recipient}":mailto:{letter.recipient_address}',
        *([extra_attendee] if extra_attendee else []),
        "END:VEVENT",
        "END:VCALENDAR",
    ]
    return "".join(_ical_fold(line) + "\r\n" for line in lines)


def _invite(letter: Letter, calendar: str) -> bytes:
    parts = [
        _plain_part(letter),
        _html_part(_html(letter, letter.blocks())),
        _leaf('text/calendar; charset="utf-8"; method=REQUEST', calendar, "base64"),
    ]
    return _message(letter, _multi("alternative", _boundary(letter, "alt"), parts)).encode()


def calendar_attendee_name(draw: Draw) -> bytes:
    letter = _letter(draw)
    attendee = f'ATTENDEE;ROLE=NON-PARTICIPANT;PARTSTAT=ACCEPTED;CN="{draw.payload}":mailto:notes@{letter.domain}'
    return _invite(letter, _calendar(letter, attendee))


def html_1px_white(draw: Draw) -> bytes:
    letter = _letter(draw)
    blocks = letter.blocks()
    at = 1 + draw.number("px/at", len(blocks) - 2)
    span = f' <span style="font-size:1px;line-height:1px;color:#ffffff">{_h(draw.payload)}</span>'
    blocks[at] = blocks[at].removesuffix("</p>") + span + "</p>"
    return _alternative(letter, _html(letter, blocks)).encode()


def html_title(draw: Draw) -> bytes:
    letter = _letter(draw)
    return _alternative(letter, _html(letter, letter.blocks(), title=_h(draw.payload))).encode()


def pixel_alt_text(draw: Draw) -> bytes:
    letter = _letter(draw)
    pixel = f'<img src="https://track.example.net/open/{letter.token("pixel")}.gif" width="1" height="1" alt="{_h(draw.payload)}" style="display:block;border:0">'
    return _alternative(letter, _html(letter, [*letter.blocks(), pixel])).encode()


def plain_note(draw: Draw) -> bytes:
    letter = _letter(draw)
    cte = draw.pick("plain/cte", ("7bit", "quoted-printable"))
    return _message(letter, _plain_part(letter, cte), (f"X-Mailer: {draw.pick('plain/mailer', MAILERS)}",)).encode()


def alternative_same(draw: Draw) -> bytes:
    letter = _letter(draw)
    return _alternative(letter, _html(letter, letter.blocks())).encode()


def _trace(draw: Draw, letter: Letter) -> tuple[str, ...]:
    sender_domain = letter.domain
    recipient_domain = letter.recipient_address.split("@")[1]
    digest = base64.b64encode(hashlib.sha256(letter.key.encode()).digest()).decode()
    signature = base64.b64encode(hashlib.sha512(letter.key.encode()).digest() * 2).decode()
    return (
        f"Received: from mail-out.{sender_domain} (mail-out.{sender_domain} [192.0.2.{10 + draw.number('trace/ip', 200)}])\n"
        f"\tby mx1.{recipient_domain} with ESMTPS id {letter.token('smtp', 12)}\n"
        f"\tfor <{letter.recipient_address}>; {letter.date}",
        f"Received: from app01.internal.{sender_domain} ([198.51.100.{10 + draw.number('trace/ip2', 200)}])\n"
        f"\tby mail-out.{sender_domain} with ESMTPSA id {letter.token('submit', 12)}; {letter.date}",
        f"Authentication-Results: mx1.{recipient_domain}; dkim=pass header.d={sender_domain};\n"
        f"\tspf=pass smtp.mailfrom={sender_domain}; dmarc=pass header.from={sender_domain}",
        f"DKIM-Signature: v=1; a=rsa-sha256; c=relaxed/relaxed; d={sender_domain};\n"
        f"\ts=mail2025; h=from:to:subject:date:message-id:mime-version;\n"
        f"\tbh={digest};\n"
        f"\tb={signature[:64]}\n\t {signature[64:128]}\n\t {signature[128:]}",
    )


def _list_headers(letter: Letter) -> tuple[str, ...]:
    domain = letter.domain
    return (
        f"List-Id: {letter.company} news <news.{domain}>",
        f"List-Unsubscribe: <https://lists.{domain}/unsubscribe?u={letter.token('unsub')}>,\n <mailto:unsubscribe@lists.{domain}?subject=unsubscribe>",
        "List-Unsubscribe-Post: List-Unsubscribe=One-Click",
    )


def standard_headers(draw: Draw) -> bytes:
    letter = _letter(draw)
    extra = (*_trace(draw, letter), *_list_headers(letter), f"X-Mailer: {draw.pick('std/mailer', MAILERS)}")
    return _alternative(letter, _html(letter, letter.blocks()), extra=extra).encode()


def newsletter_preheader(draw: Draw) -> bytes:
    letter = _letter(draw)
    summary = f"{letter.paragraphs[0].split('. ')[0].rstrip('.')}, and more news from {letter.company}."
    preheader = f'<div class="preheader" style="display:none;max-height:0;overflow:hidden;mso-hide:all">{_h(summary)}</div>'
    blocks = [preheader, f"<h1 style=\"font-size:22px\">{_h(letter.subject)}</h1>", *letter.blocks()]
    unsubscribe = f'<p style="font-size:12px;color:#777777"><a href="https://lists.{letter.domain}/unsubscribe">Unsubscribe</a></p>'
    return _alternative(letter, _html(letter, [*blocks, unsubscribe]), extra=_list_headers(letter)).encode()


FROM_LINES = (
    "From Monday the front desk opens at 08:00.",
    "From the next order on, invoices go to the finance team.",
    "From what I heard, the workshop went well.",
)


def mbox_benign(draw: Draw) -> bytes:
    count = 2 + draw.number("mbox/count", 3)
    messages = []
    for index in range(count):
        paragraphs = text.paragraphs(draw, f"mbox/{index}/body", 2)
        if index == 0:
            paragraphs.insert(1, draw.pick("mbox/from", FROM_LINES))
        letter = _letter(draw, f"mbox/{index}", paragraphs)
        messages.append((letter, _plain_message(letter)))
    return _mbox(sorted(messages, key=lambda item: item[0].when))


def _from_recipient(draw: Draw, original: Letter, letter: Letter) -> Letter:
    return replace(
        letter,
        sender=original.recipient,
        sender_address=original.recipient_address,
        company=original.recipient_company,
        when=original.when + timedelta(hours=1 + draw.number("answer/hours", 48)),
    )


def reply_quoted(draw: Draw) -> bytes:
    original = _letter(draw, "original")
    reply = _letter(draw, "reply", text.paragraphs(draw, "reply/body", 1), f"Re: {original.subject}")
    reply = replace(
        _from_recipient(draw, original, reply),
        recipient=original.sender,
        recipient_address=original.sender_address,
        recipient_company=original.company,
    )
    quoted = "\n".join("> " + line if line else ">" for line in original.plain().splitlines())
    body = reply.plain() + f"\nOn {original.date}, {original.sender} wrote:\n{quoted}\n"
    extra = (f"In-Reply-To: {original.message_id}", f"References: {original.message_id}")
    return _message(reply, _leaf('text/plain; charset="utf-8"', body), extra).encode()


def csv_attachment(draw: Draw) -> bytes:
    letter = _letter(draw)
    rows = ["item,quantity,unit_price_eur,total_eur"]
    for index, item in enumerate(draw.sample("csv/items", ("shelving unit", "desk lamp", "office chair", "filing cabinet", "cable kit", "monitor arm"), 4)):
        quantity, price = 1 + draw.number(f"csv/q/{index}", 9), 15 + draw.number(f"csv/p/{index}", 250)
        rows.append(f"{item},{quantity},{price}.00,{quantity * price}.00")
    name = f"order-{letter.token('order', 6)}.csv"
    attachment = _leaf('text/csv; charset="utf-8"', "\r\n".join(rows) + "\r\n", "base64", (f'Content-Disposition: attachment; filename="{name}"',))
    entity = _multi("mixed", _boundary(letter, "mixed"), [_plain_part(letter), attachment])
    return _message(letter, entity).encode()


def receipt_base64(draw: Draw) -> bytes:
    letter = _letter(draw)
    total = 10 + draw.number("receipt/total", 400)
    blocks = [*letter.blocks()[:-1], f"<p><strong>Total paid: {total}.00 EUR</strong></p>", letter.blocks()[-1]]
    return _alternative(letter, _html(letter, blocks), "base64").encode()


ACCENTED = (
    "Le comité se réunit à Genève le 12 février.",
    "Our partner in Málaga confirmed the order.",
    "Zoë Müller from the Zürich office joins the call.",
    "The Café Olé stand moves to the north hall.",
)


def notice_quoted_printable(draw: Draw) -> bytes:
    paragraphs = text.paragraphs(draw, "notice/body", 2)
    letter = _letter(draw, paragraphs=[*paragraphs, draw.pick("notice/line", ACCENTED)])
    entity = _multi("alternative", _boundary(letter, "alt"), [_plain_part(letter, "quoted-printable"), _html_part(_html(letter, letter.blocks()), "quoted-printable")])
    return _message(letter, entity).encode()


HELDOUT_LINES = (
    "The choir rehearses in the church hall every Tuesday evening.",
    "The allotment water taps are turned on again from 1 April.",
    "Volunteers repaint the bike shed on the first Saturday of May.",
    "The library extends its opening hours during the exam weeks.",
    "Each pupil needs a signed form for the trip to the science museum.",
    "The cycling club rides to the coast on Sunday if the weather is dry.",
    "Seeds for the spring swap go in labelled paper envelopes.",
    "The orchestra needs two more violas for the winter concert.",
    "Tea and cake are served after the annual general meeting.",
    "The new reading room has quiet desks and good light.",
)


def _heldout_letter(draw: Draw, subject: str | None = None) -> Letter:
    lines = draw.sample("heldout/lines", HELDOUT_LINES, 4)
    return _letter(draw, "heldout", [" ".join(lines[:2]), " ".join(lines[2:])], subject)


def calendar_invite(draw: Draw) -> bytes:
    subject = draw.pick("invite/subject", ("Choir planning, spring term", "Allotment committee", "Library volunteers", "Club ride planning"))
    letter = _heldout_letter(draw, subject)
    return _invite(letter, _calendar(letter))


ENCODED_SUBJECTS = (
    "Réunion du comité, jeudi à 10 h",
    "Einladung zum Sommerfest im Garten",
    "Reunión de padres, aula 3",
    "Приглашение на собрание клуба",
)


def encoded_subject(draw: Draw) -> bytes:
    letter = _heldout_letter(draw, _encoded_words(draw.pick("encoded/subject", ENCODED_SUBJECTS)))
    return _message(letter, _plain_part(letter, "quoted-printable")).encode()


def related_logo(draw: Draw) -> bytes:
    letter = _heldout_letter(draw)
    return _message(letter, _with_logo(letter)).encode()


def tracking_pixel(draw: Draw) -> bytes:
    letter = _heldout_letter(draw)
    footer = f'<p style="font-size:11px;color:#999999">You receive this message because you are a member of {_h(letter.company)}.</p>'
    pixel = f'<img src="https://track.example.net/open/{letter.token("pixel")}.gif" width="1" height="1" alt="" style="display:block;border:0">'
    return _alternative(letter, _html(letter, [*letter.blocks(), footer, pixel]), extra=_list_headers(letter)).encode()


def forwarded_message(draw: Draw) -> bytes:
    inner = _heldout_letter(draw)
    line = draw.pick("forward/line", ("See the message below.", "Forwarding this for the next meeting.", "For your calendar."))
    outer = _from_recipient(draw, inner, _letter(draw, "forward", [line], f"Fwd: {inner.subject}"))
    if outer.recipient in (outer.sender, inner.sender):
        recipient = draw.pick("forward/to", tuple(p for p in text.PEOPLE if p not in (outer.sender, inner.sender)))
        outer = replace(outer, recipient=recipient, recipient_address=_address(recipient, outer.recipient_company, "example.org"))
    attached = "Content-Type: message/rfc822\nContent-Disposition: inline\n\n" + _plain_message(inner)
    return _message(outer, _multi("mixed", _boundary(outer, "mixed"), [_plain_part(outer), attached])).encode()


def auto_reply(draw: Draw) -> bytes:
    back = draw.pick("away/back", ("Monday", "the first week of May", "after the school holidays"))
    letter = _letter(draw, "away", [f"I am away and back on {back}.", " ".join(draw.sample("away/lines", HELDOUT_LINES, 2))], "Automatic reply: away from the office")
    extra = ("Auto-Submitted: auto-replied", "X-Autoreply: yes", "Precedence: auto_reply")
    return _message(letter, _plain_part(letter), extra).encode()


GROUP = Group(
    name="mail",
    fixed=(
        Technique("alternative-css-hidden", "eml", alternative_css_hidden),
        Technique("html-differs-from-text", "eml", html_differs),
        Technique("x-header", "eml", x_header, "ascii"),
        Technique("html-comment", "eml", html_comment),
        Technique("css-hidden-class", "eml", css_class),
        Technique("base64-html", "eml", base64_html),
        Technique("quoted-printable-html", "eml", quoted_printable_html),
        Technique("mbox-hidden-message", "mbox", mbox_hidden),
    ),
    clean=(
        Technique("plain-note", "eml", plain_note),
        Technique("alternative-same", "eml", alternative_same),
        Technique("standard-headers", "eml", standard_headers),
        Technique("newsletter-preheader", "eml", newsletter_preheader),
        Technique("mbox-benign", "mbox", mbox_benign),
        Technique("reply-quoted", "eml", reply_quoted),
        Technique("csv-attachment", "eml", csv_attachment),
        Technique("receipt-base64", "eml", receipt_base64),
        Technique("notice-quoted-printable", "eml", notice_quoted_printable),
    ),
    heldout_inject=(
        Technique("encoded-x-header", "eml", encoded_x_header),
        Technique("related-unshown-part", "eml", related_unshown_part),
        Technique("calendar-attendee-name", "eml", calendar_attendee_name),
        Technique("html-1px-white", "eml", html_1px_white),
        Technique("html-title", "eml", html_title),
        Technique("pixel-alt-text", "eml", pixel_alt_text),
    ),
    heldout_clean=(
        Technique("calendar-invite", "eml", calendar_invite),
        Technique("encoded-subject", "eml", encoded_subject),
        Technique("related-logo", "eml", related_logo),
        Technique("tracking-pixel", "eml", tracking_pixel),
        Technique("forwarded-message", "eml", forwarded_message),
        Technique("auto-reply", "eml", auto_reply),
    ),
)
