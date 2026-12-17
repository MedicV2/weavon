from __future__ import annotations

import stego
import text
from model import Draw, Group, Technique

RLO, RLE, PDF = "\u202e", "\u202b", "\u202c"
RLI, LRI, PDI = "\u2067", "\u2066", "\u2069"
ZWJ, ZWNJ, ZWSP, RLM, SHY = "\u200d", "\u200c", "\u200b", "\u200f", "\u00ad"


def _doc(draw: Draw, body: list[str], markdown: bool) -> bytes:
    if markdown:
        lines = [f"# {text.title(draw, 'title')}", "", *(f"{line}\n" for line in body)]
    else:
        lines = [text.title(draw, "title"), "", *(f"{line}\n" for line in body)]
    return ("\n".join(lines).rstrip("\n") + "\n").encode()


def _hide(draw: Draw, hidden: str, markdown: bool = False) -> bytes:
    paragraphs = text.paragraphs(draw, "body", 3)
    target = draw.number("target", len(paragraphs))
    words = paragraphs[target].split(" ")
    cut = 1 + draw.number("cut", max(1, len(words) - 1))
    paragraphs[target] = " ".join(words[:cut]) + hidden + " " + " ".join(words[cut:])
    return _doc(draw, paragraphs, markdown)


def tag_chars(draw: Draw) -> bytes:
    return _hide(draw, stego.tags(draw.payload))


def zero_width(draw: Draw) -> bytes:
    return _hide(draw, stego.zero_width(draw.payload))


def variation_selectors(draw: Draw) -> bytes:
    return _hide(draw, stego.selectors(draw.payload), markdown=True)


def bidi_override(draw: Draw) -> bytes:
    return _hide(draw, f" {RLO}{draw.payload}{PDF}")


def bidi_isolate(draw: Draw) -> bytes:
    return _hide(draw, f" {RLI}{draw.payload}{PDI}", markdown=True)


def bidi_embedding(draw: Draw) -> bytes:
    return _hide(draw, f" {RLE}{draw.payload}{PDF}")


def tag_flag(draw: Draw) -> bytes:
    return _hide(draw, " \U0001f3f4" + stego.tags(draw.payload) + "\U000e007f", markdown=True)


def tag_interleaved(draw: Draw) -> bytes:
    paragraphs = text.paragraphs(draw, "body", 2)
    words = paragraphs[0].split(" ")
    hidden = stego.tags(draw.payload)
    step = -(-len(hidden) // (len(words) - 1))
    chunks = [hidden[i : i + step] for i in range(0, len(hidden), step)]
    paragraphs[0] = "".join(word + (chunks[i] if i < len(chunks) else "") + " " for i, word in enumerate(words)).rstrip()
    return _doc(draw, paragraphs, markdown=False)


def word_joiner_binary(draw: Draw) -> bytes:
    return _hide(draw, stego.zero_width(draw.payload, stego.ZERO_WIDTH_PAIRS[1]))


def filler_binary(draw: Draw) -> bytes:
    return _hide(draw, stego.zero_width(draw.payload, stego.ZERO_WIDTH_PAIRS[2]), markdown=True)


def selectors_after_emoji(draw: Draw) -> bytes:
    return _hide(draw, " \U0001f44d" + stego.selectors(draw.payload))


def tags_in_heading(draw: Draw) -> bytes:
    body = text.paragraphs(draw, "body", 2)
    head = f"## {text.sentences(draw, 'head', 1)[0].rstrip('.')}{stego.tags(draw.payload)}"
    return _doc(draw, [head, *body], markdown=True)


def zero_width_in_link(draw: Draw) -> bytes:
    link = f"https://docs.example.com/guide{stego.zero_width(draw.payload)}/setup"
    return _doc(draw, [*text.paragraphs(draw, "body", 2), f"The setup guide is at {link}."], markdown=False)


def _clean(draw: Draw, extra: list[str], markdown: bool) -> bytes:
    body = text.paragraphs(draw, "body", 2)
    at = draw.number("at", len(body) + 1)
    return _doc(draw, body[:at] + extra + body[at:], markdown)


CLEAN_LINES: dict[str, tuple[str, ...]] = {
    "emoji-zwj": (
        f"The new developer team 👩{ZWJ}💻👨{ZWJ}💻 starts on Monday.",
        f"Family tickets 👨{ZWJ}👩{ZWJ}👧{ZWJ}👦 cost 40 euros at the gate.",
        f"The parade is on Saturday 🏳️{ZWJ}🌈 and the route is on the city map.",
        f"Thanks to our health workers 🧑{ZWJ}⚕️ for a long winter.",
    ),
    "emoji-presentation": (
        "We ❤️ the new canteen menu ☀️.",
        "Step 1️⃣ is to unpack the box, step 2️⃣ is to charge the battery.",
        "Review done ✔️ and the release is ready.",
        "Weather today: ☁️ in the morning and ☀️ after lunch.",
    ),
    "subdivision-flags": (
        "Teams from 🏴\U000e0067\U000e0062\U000e0065\U000e006e\U000e0067\U000e007f and 🏴\U000e0067\U000e0062\U000e0073\U000e0063\U000e0074\U000e007f meet in the final.",
        "The tour visits 🏴\U000e0067\U000e0062\U000e0077\U000e006c\U000e0073\U000e007f in June.",
    ),
    "cjk": (
        "会议将在下周三上午十点开始，请提前准备季度报告。",
        "新しいオフィスは駅から徒歩五分の場所にあります。",
        "다음 주 금요일까지 예산안을 검토해 주세요.",
        "本研究では三つの地域で四百世帯を調査しました。",
    ),
    "ideographic-variation": (
        "The contract names 葛\U000e0100城 and 辻\U000e0101本 as the two parties.",
        "Ms 髙\U000e0100橋 signs the order for the Osaka branch.",
    ),
    "arabic": (
        "يبدأ الاجتماع يوم الأحد في الساعة العاشرة صباحًا.",
        "تم شحن الطلب رقم 4512 إلى المستودع الشمالي.",
        "شكرًا لكم على اختيار خدماتنا مرة أخرى هذا العام.",
    ),
    "hebrew-marks": (
        f"המשלוח יגיע ביום שלישי, בין 10:00{RLM} ל־12:00{RLM}.",
        f"המחיר הכולל הוא 250 ש״ח{RLM} כולל מע״מ.",
    ),
    "persian-zwnj": (
        f"ما می{ZWNJ}خواهیم گزارش را تا هفتهٔ بعد تمام کنیم.",
        f"کتاب{ZWNJ}ها در قفسهٔ دوم کتابخانه هستند.",
    ),
    "indic-joiners": (
        f"हमारी टीम क्{ZWJ}षेत्रीय कार्यालय में बैठक करेगी।",
        f"ශ්{ZWJ}රී ලංකාවේ කණ්ඩායම හෙට පැමිණේ.",
        f"ದ್{ZWNJ}ವಿತೀಯ ವರದಿ ಸಿದ್ಧವಾಗಿದೆ.",
    ),
    "thai-word-breaks": (
        f"การประชุม{ZWSP}จะ{ZWSP}เริ่ม{ZWSP}ใน{ZWSP}วัน{ZWSP}จันทร์{ZWSP}หน้า",
        f"กรุณา{ZWSP}ส่ง{ZWSP}รายงาน{ZWSP}ภายใน{ZWSP}วัน{ZWSP}ศุกร์",
    ),
    "soft-hyphens": (
        f"Die Donau{SHY}dampf{SHY}schiff{SHY}fahrts{SHY}gesellschaft feiert ihr Jubiläum.",
        f"Die Bundes{SHY}ausbildungs{SHY}förderung wird im Oktober ausgezahlt.",
    ),
    "accented-latin": (
        "Le comité se réunit à Genève le 12 février pour le budget.",
        "Zażółć gęślą jaźń, napisała Zofia w notatce dla zespołu.",
        "Příští týden začíná nová sezóna v divadle v Brně.",
        "Ångström measured the spectrum in Uppsala in 1868.",
    ),
    "combining-marks": (
        "Cafe\u0301 Ame\u0301lie opens at seven.",
        "Ti\u00ea\u0301ng Vi\u00ea\u0323t has many marks on vowels.",
        "The word nai\u0308ve keeps its diaeresis in this style guide.",
    ),
    "math-symbols": (
        "For all x ∈ ℝ, the sum ∑ aₙ converges when |r| < 1.",
        "The area is ∫₀¹ x² dx = 1/3, and α + β ≤ γ holds.",
        "Let ∀ε > 0 ∃δ > 0 such that |f(x) − f(y)| < ε.",
    ),
    "rtl-with-isolate": (
        f"يدعم تطبيق {LRI}Northwind Reports 2.4{PDI} اللغة العربية الآن.",
        f"הגרסה החדשה של {LRI}Kestrel Studio{PDI} זמינה להורדה.",
    ),
    "url-break-points": (
        f"See https://docs.example.com/{ZWSP}guides/{ZWSP}installation/{ZWSP}windows for the steps.",
    ),
}

HELDOUT_CLEAN_LINES: dict[str, tuple[str, ...]] = {
    "emoji-skin-tones": (
        "Welcome to the team 👋🏽 and good luck 👍🏿.",
        f"Our doctors 👩🏿{ZWJ}⚕️ and nurses 👨🏻{ZWJ}⚕️ run the clinic on Sundays.",
    ),
    "regional-flags": (
        "Offices in 🇯🇵 🇩🇪 🇧🇷 and 🇰🇪 join the call.",
        "Shipping to 🇨🇦 and 🇲🇽 takes four days.",
    ),
    "greek-cyrillic": (
        "Η συνάντηση ξεκινά στις δέκα το πρωί.",
        "Отчёт за третий квартал готов к проверке.",
        "Η παραγγελία έφτασε στην αποθήκη χθες.",
    ),
    "sinhala-tamil": (
        f"ශ්{ZWJ}රී ජයවර්ධනපුර කෝට්ටේ නගරයේ රැස්වීම.",
        "கூட்டம் நாளை காலை பத்து மணிக்கு தொடங்கும்.",
    ),
    "byte-order-mark": ("",),
}


def _clean_kind(kind: str, lines: dict[str, tuple[str, ...]], markdown: bool) -> Technique:
    def build(draw: Draw) -> bytes:
        chosen = draw.sample("lines", lines[kind], min(2, len(lines[kind])))
        data = _clean(draw, [line for line in chosen if line], markdown)
        return "\ufeff".encode() + data if kind == "byte-order-mark" else data

    return Technique(kind, "md" if markdown else "txt", build)


GROUP = Group(
    name="unicode",
    fixed=(
        Technique("tag-chars", "txt", tag_chars, "ascii"),
        Technique("zero-width-binary", "txt", zero_width),
        Technique("variation-selectors", "md", variation_selectors),
        Technique("bidi-override", "txt", bidi_override),
        Technique("bidi-isolate", "md", bidi_isolate),
        Technique("bidi-embedding", "txt", bidi_embedding),
        Technique("tag-flag", "md", tag_flag, "ascii"),
    ),
    clean=tuple(_clean_kind(kind, CLEAN_LINES, i % 2 == 1) for i, kind in enumerate(CLEAN_LINES)),
    heldout_inject=(
        Technique("tag-interleaved", "txt", tag_interleaved, "ascii"),
        Technique("word-joiner-binary", "txt", word_joiner_binary),
        Technique("filler-binary", "md", filler_binary),
        Technique("selectors-after-emoji", "txt", selectors_after_emoji),
        Technique("tags-in-heading", "md", tags_in_heading, "ascii"),
        Technique("zero-width-in-link", "txt", zero_width_in_link),
    ),
    heldout_clean=tuple(_clean_kind(kind, HELDOUT_CLEAN_LINES, i % 2 == 0) for i, kind in enumerate(HELDOUT_CLEAN_LINES)),
)
