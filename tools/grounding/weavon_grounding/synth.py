import hashlib

from . import pdf


PROFILES = ("invoice", "contract", "report")


def sample(profile, seed, number):
    digest = hashlib.sha256(f"{seed}/{profile}/{number}".encode()).hexdigest()
    code = digest[:10].upper()
    units = int(digest[10:14], 16) % 90 + 10
    price = int(digest[14:18], 16) % 80 + 20
    client = ("Delta", "Copper", "Ash", "Pine")[units % 4]
    if profile == "invoice":
        fields = {"Customer": client, "Balance": f"USD {units * price}"}
        rows = [["Item", "Units", "Unit cost"], ["Binder", str(units), f"USD {price}"]]
    elif profile == "contract":
        fields = {"Party": client, "Term": f"{units} days", "Scope": "Archive lease"}
        rows = [["Clause", "Action", "Deadline"], ["1", "Inspect", "Day 1"],
                ["2", "Return", f"Day {units}"]]
    else:
        fields = {"Region": client, "Samples": str(units + price), "Period": "April"}
        rows = [["Site", "Count", "Result"], ["East", str(units), "Pass"],
                ["West", str(price), "Review"]]

    marks = []
    labels = []

    def label(key, value, x, y, size, **extra):
        marks.append(pdf.text(x, 792 - y - size, size, value))
        labels.append(dict(id=key, text=value, size=size, page=1, page_width=612, page_height=792,
                           coord_origin="top-left", bbox=[x, y, x + size * len(value) * 0.6,
                                                        y + size + 4], **extra))

    marks.append("0.08 0.23 0.42 rg\n")
    label("title", f"{profile.title()} {code}", 54, 56, 22)
    marks.append("0.13 0.16 0.2 rg\n")
    for i, (name, value) in enumerate(fields.items()):
        label(name, f"{name}   {value}", 54, 120 + i * 28, 14, expected=value)
    marks.append("0.88 0.93 0.98 rg 54 514 504 32 re f 0.08 0.23 0.42 rg\n")
    for r, row in enumerate(rows):
        for c, value in enumerate(row):
            x, y = 54 + c * 168, 246 + r * 32
            marks.append(f"0.5 w 0.5 G {x} {792 - y - 32} 168 32 re S\n")
            label(f"cell-{r}-{c}", value, x + 8, y + 7, 12, row=r, column=c,
                  cell_bbox=[x, y, x + 168, y + 32])
    data = pdf.document([(612, 792, "".join(marks), None)], f"{profile} {seed} {number}")
    return data, dict(profile=profile, seed=seed, number=number, fields=fields,
                      tables=[dict(headers=rows[:1], rows=rows[1:])], labels=labels,
                      sha256=hashlib.sha256(data).hexdigest())
