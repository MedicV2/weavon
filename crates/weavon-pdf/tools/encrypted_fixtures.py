#!/usr/bin/env python3
"""Writes and checks the encrypted PDF files of the PDF decryption tests.

The files use the standard security handler of ISO 32000-2, 7.6.4.
Revisions 2 and 3 use RC4 with 40 and 128 bit keys, revision 4 uses
AES-128, and revisions 5 and 6 use AES-256.

The script takes MD5 and SHA-2 from hashlib, NFKC from unicodedata, and AES
from the openssl command, so it shares no code with the Rust reader. A
fixed seed for each file makes the output the same on each run.

`write` writes the files to tests/fixtures/encrypted. `check` opens each
file with Poppler (pdfinfo and pdftotext) and compares the text with the
text that the tests expect.

Poppler 26.08 does not decrypt a stream with a `/Crypt` filter that names
a crypt filter (ISO 32000-1, 7.4.10). It reads such a stream as clear
data. So for each of these streams, `check` writes a control file with
the same encrypted bytes and no `/Crypt` filter, where `/StmF` selects the
crypt filter. Poppler reads the control file, so it shows that the key of
the stream is the key of its crypt filter.

Poppler 26.08 does not apply SASLprep to a password of revisions 5 and 6,
so `check` gives it the SASLprep form. Poppler also cuts a password to 32
bytes, so it does not open a file of revision 6 with a longer password.
`check` reports each such password as a skip. Poppler does not check
/Perms, so it opens aes-256-r6-bad-perms.pdf, which shows that only /Perms
is not valid in that file.

Usage:
    python3 crates/weavon-pdf/tools/encrypted_fixtures.py write
    python3 crates/weavon-pdf/tools/encrypted_fixtures.py check
"""

import hashlib
import pathlib
import random
import subprocess
import sys
import tempfile
import unicodedata
import zlib
from collections import namedtuple

OUT = pathlib.Path(__file__).resolve().parent.parent / "tests" / "fixtures" / "encrypted"
PAD = bytes.fromhex("28bf4e5e4e758a4164004e56fffa01082e2e00b6d0683e802f0ca9fe6453697a")
FILE_ID = bytes.fromhex("5765617669f6e2c4a1b3d5e7f9081a2b")
PRINT = 1 << 2
COPY = 1 << 4
ALL = -4
RESTRICTED = ALL & ~(PRINT | COPY)
POPPLER_PASSWORD_LIMIT = 32


def openssl(args, data):
    return subprocess.run(
        ["openssl", "enc", *args], input=data, capture_output=True, check=True
    ).stdout


def aes_cbc(key, iv, data, pad=True):
    args = [f"-aes-{len(key) * 8}-cbc", "-K", key.hex(), "-iv", iv.hex(), "-nosalt"]
    return openssl(args if pad else [*args, "-nopad"], data)


def aes_ecb(key, data):
    return openssl([f"-aes-{len(key) * 8}-ecb", "-K", key.hex(), "-nopad"], data)


def rc4(key, data):
    state = list(range(256))
    j = 0
    for i in range(256):
        j = (j + state[i] + key[i % len(key)]) % 256
        state[i], state[j] = state[j], state[i]
    i = j = 0
    out = bytearray()
    for byte in data:
        i = (i + 1) % 256
        j = (j + state[i]) % 256
        state[i], state[j] = state[j], state[i]
        out.append(byte ^ state[(state[i] + state[j]) % 256])
    return bytes(out)


def md5(*parts):
    return hashlib.md5(b"".join(parts)).digest()


def padded(password):
    return (password + PAD)[:32]


def xor(key, value):
    return bytes(byte ^ value for byte in key)


class Legacy:
    """Revisions 2 to 4 (ISO 32000-1, Algorithm 1 in 7.6.2, and Algorithms 2
    to 5 in 7.6.3.3 and 7.6.3.4)."""

    def __init__(self, revision, length, user, owner, permissions, encrypt_metadata=True):
        self.revision = revision
        p = permissions.to_bytes(4, "little", signed=True)
        digest = md5(padded(owner or user))
        if revision >= 3:
            for _ in range(50):
                digest = md5(digest)
        owner_key = digest[:length]
        o = rc4(owner_key, padded(user))
        if revision >= 3:
            for value in range(1, 20):
                o = rc4(xor(owner_key, value), o)
        marker = b"\xff\xff\xff\xff" if revision >= 4 and not encrypt_metadata else b""
        digest = md5(padded(user), o, p, FILE_ID, marker)
        if revision >= 3:
            for _ in range(50):
                digest = md5(digest[:length])
        self.key = digest[:length]
        if revision == 2:
            u = rc4(self.key, PAD)
        else:
            u = rc4(self.key, md5(PAD, FILE_ID))
            for value in range(1, 20):
                u = rc4(xor(self.key, value), u)
            u += bytes(16)
        self.o, self.u = o, u

    def object_key(self, number, aes):
        salt = b"sAlT" if aes else b""
        digest = md5(self.key, number.to_bytes(4, "little")[:3], b"\x00\x00", salt)
        return digest[: min(len(self.key) + 5, 16)]


# RFC 3454, B.1 and C.1.2. B.1 and C.1.2 both hold the zero width space, and
# SPACES omits it.
NOTHING = set("\u00ad\u034f\u1806\u180b\u180c\u180d\u200b\u200c\u200d\u2060\ufeff") | {
    chr(code) for code in range(0xFE00, 0xFE10)
}
SPACES = set("\u00a0\u1680\u202f\u205f\u3000") | {chr(code) for code in range(0x2000, 0x200B)}


def map_and_normalize(text):
    """Returns the password bytes of revisions 5 and 6 (ISO 32000-2,
    7.6.4.3.3, Algorithm 2.A)."""
    mapped = "".join(" " if c in SPACES else c for c in text if c not in NOTHING)
    return unicodedata.normalize("NFKC", mapped).encode()[:127].decode(errors="ignore").encode()


def hash_2b(password, salt, data, revision):
    """Returns the hash of revision 5 (SHA-256) or of revision 6 (ISO 32000-2,
    7.6.4.3.4, Algorithm 2.B)."""
    k = hashlib.sha256(password + salt + data).digest()
    if revision == 5:
        return k, False
    rounds = 0
    while True:
        e = aes_cbc(k[:16], k[16:32], (password + k + data) * 64, pad=False)
        k = (hashlib.sha256, hashlib.sha384, hashlib.sha512)[int.from_bytes(e[:16], "big") % 3](e).digest()
        rounds += 1
        if rounds >= 64 and e[-1] <= rounds - 32:
            return k[:32], e[-1] == rounds - 32


class Modern:
    """Revisions 5 and 6 (ISO 32000-2, 7.6.4.4, Algorithms 8 to 10)."""

    def __init__(self, revision, user, owner, permissions, rng, encrypt_metadata=True, last_byte_at_limit=False, perms_encrypt_metadata=None):
        self.revision = revision
        self.encrypt_metadata = encrypt_metadata
        self.key = rng.randbytes(32)
        while True:
            user_salt = rng.randbytes(8)
            check, at_limit = hash_2b(user, user_salt, b"", revision)
            if at_limit or not last_byte_at_limit:
                break
        key_salt = rng.randbytes(8)
        self.u = check + user_salt + key_salt
        self.ue = aes_cbc(hash_2b(user, key_salt, b"", revision)[0], bytes(16), self.key, pad=False)
        owner_salt, owner_key_salt = rng.randbytes(8), rng.randbytes(8)
        self.o = hash_2b(owner, owner_salt, self.u, revision)[0] + owner_salt + owner_key_salt
        self.oe = aes_cbc(hash_2b(owner, owner_key_salt, self.u, revision)[0], bytes(16), self.key, pad=False)
        metadata = encrypt_metadata if perms_encrypt_metadata is None else perms_encrypt_metadata
        perms = permissions.to_bytes(4, "little", signed=True) + b"\xff" * 4 + (b"T" if metadata else b"F") + b"adb"
        self.perms = aes_ecb(self.key, perms + rng.randbytes(4))

    def object_key(self, number, aes):
        return self.key


def hexstring(data):
    return b"<" + data.hex().encode() + b">"


class Builder:
    def __init__(self, handler, aes, rng):
        self.handler, self.aes, self.rng = handler, aes, rng
        self.objects = {}
        self.data = {}

    def encrypt(self, number, data, method=None):
        """Encrypts with the default method of the file, or with `method`,
        the /CFM value of a crypt filter that the object names."""
        aes = self.aes if method is None else method in (b"AESV2", b"AESV3")
        key = self.handler.object_key(number, aes)
        if not aes:
            return rc4(key, data)
        iv = self.rng.randbytes(16)
        return iv + aes_cbc(key, iv, data)

    def string(self, number, text):
        return hexstring(self.encrypt(number, text))

    def stream(self, number, entries, data, encrypt=True, method=None):
        if encrypt:
            data = self.encrypt(number, data, method)
        self.data[number] = data
        body = b"<< " + entries + b" /Length " + str(len(data)).encode() + b" >>\nstream\n"
        self.objects[number] = body + data + b"\nendstream"

    def dict(self, number, body):
        self.objects[number] = body

    def write(self, trailer):
        out = bytearray(b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n")
        offsets = {}
        for number in sorted(self.objects):
            offsets[number] = len(out)
            out += b"%d 0 obj\n" % number + self.objects[number] + b"\nendobj\n"
        size = max(self.objects) + 1
        start = len(out)
        out += b"xref\n0 %d\n0000000000 65535 f \n" % size
        for number in range(1, size):
            if number in offsets:
                out += b"%010d 00000 n \n" % offsets[number]
            else:
                out += b"0000000000 65535 f \n"
        out += b"trailer\n<< /Size %d " % size + trailer + b" >>\nstartxref\n%d\n%%%%EOF\n" % start
        return bytes(out)


def content(lines):
    out = b"BT /F1 12 Tf 72 720 Td 16 TL"
    for line in lines:
        out += b" (" + line.encode() + b") '"
    return out + b" ET"


def encrypt_dict(handler, version, length, permissions, method=None, encrypt_metadata=True, stated_length_bits=None):
    out = b"<< /Filter /Standard /V %d /R %d /P %d" % (version, handler.revision, permissions)
    if version in (2, 4, 5):
        out += b" /Length %d" % (stated_length_bits or length * 8)
    if method:
        out += b" /CF << /StdCF << /CFM /" + method + b" /AuthEvent /DocOpen /Length %d >> >>" % length
        out += b" /StmF /StdCF /StrF /StdCF"
    if not encrypt_metadata:
        out += b" /EncryptMetadata false"
    out += b" /O " + hexstring(handler.o) + b" /U " + hexstring(handler.u)
    if version == 5:
        out += b" /OE " + hexstring(handler.oe) + b" /UE " + hexstring(handler.ue)
        out += b" /Perms " + hexstring(handler.perms)
    return out + b" >>"


FONT = b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"


def with_xref_table(handler, version, length, permissions, method, title, lines, rng, stated_length_bits=None):
    aes = method in (b"AESV2", b"AESV3")
    pdf = Builder(handler, aes, rng)
    pdf.dict(1, b"<< /Type /Catalog /Pages 2 0 R >>")
    pdf.dict(2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>")
    pdf.dict(
        3,
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] "
        b"/Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>",
    )
    pdf.dict(4, FONT)
    pdf.stream(5, b"", content(lines))
    pdf.dict(6, b"<< /Title " + pdf.string(6, title.encode()) + b" /Producer " + pdf.string(6, b"Weavon fixture") + b" >>")
    pdf.dict(7, encrypt_dict(handler, version, length, permissions, method, stated_length_bits=stated_length_bits))
    ids = hexstring(FILE_ID) + hexstring(FILE_ID)
    return pdf.write(b"/Root 1 0 R /Info 6 0 R /Encrypt 7 0 R /ID [" + ids + b"]")


def one_page(pdf, contents):
    pdf.dict(1, b"<< /Type /Catalog /Pages 2 0 R >>")
    pdf.dict(2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>")
    refs = b" ".join(b"%d 0 R" % number for number in contents)
    pdf.dict(
        3,
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] "
        b"/Resources << /Font << /F1 4 0 R >> >> /Contents [" + refs + b"] >>",
    )
    pdf.dict(4, FONT)


def text_at(y, line):
    return f"BT /F1 12 Tf 72 {y} Td ({line}) Tj ET".encode()


CRYPT_FILTERS = b"/CF << /StdCF << /CFM /AESV2 /Length 16 >> /RC4CF << /CFM /V2 /Length 16 >> >>"
FILTER_NAMES = {b"AESV2": b"StdCF", b"V2": b"RC4CF"}

# The content streams of crypt-filters.pdf, in page order: the object, the
# stream entries, `True` for Flate data, the /CFM value of the crypt filter
# that the stream names (None for the default filter, b"" for clear data)
# and the line. Each stream with an indirect entry names a crypt filter
# that is not the default, so a reader that misses the entry fails.
CRYPT_STREAMS = [
    (5, b"", False, None, "Weavon reads the default AES stream."),
    (10, b"/Filter /Crypt /DecodeParms << /Name /Identity >>", False, b"", "The identity crypt filter keeps this text clear."),
    (18, b"/Filter /Crypt /DecodeParms 19 0 R", False, b"", "An indirect identity filter keeps this text clear."),
    (
        8,
        b"/Filter [/Crypt /FlateDecode] /DecodeParms [<< /Name /StdCF >> null]",
        True,
        b"AESV2",
        "The AES crypt filter runs before Flate.",
    ),
    (
        9,
        b"/Filter [/Crypt /FlateDecode] /DecodeParms [<< /Name /RC4CF >> null]",
        True,
        b"V2",
        "The RC4 crypt filter adds no salt to the key.",
    ),
    (11, b"/Filter 12 0 R /DecodeParms [13 0 R null]", True, b"V2", "An indirect filter list names the RC4 crypt filter."),
    (16, b"/Filter /Crypt /DecodeParms 17 0 R", False, b"AESV2", "Indirect parameters name the AES crypt filter."),
    (20, b"/Filter [15 0 R] /DecodeParms [<< /Name /RC4CF >>]", False, b"V2", "An indirect filter name selects the RC4 crypt filter."),
]
CRYPT_OBJECTS = {
    12: b"[/Crypt /FlateDecode]",
    13: b"<< /Name 14 0 R >>",
    14: b"/RC4CF",
    15: b"/Crypt",
    17: b"<< /Name /StdCF >>",
    19: b"<< /Name /Identity >>",
}


def crypt_filters_dict(handler, default):
    """Poppler refuses a file whose /StmF and /StrF differ."""
    return (
        b"<< /Filter /Standard /V 4 /R 4 /P %d /Length 128 " % ALL
        + CRYPT_FILTERS
        + b" /StmF /" + default + b" /StrF /" + default
        + b" /O " + hexstring(handler.o) + b" /U " + hexstring(handler.u) + b" >>"
    )


def crypt_filters(handler, rng):
    """Returns crypt-filters.pdf and its control files (see the module text).

    Poppler joins the content streams of a page, and the bytes of a stream
    that it does not decrypt hide the text after them. So the streams that
    name a crypt filter come last.
    """
    pdf = Builder(handler, True, rng)
    one_page(pdf, [number for number, *_ in CRYPT_STREAMS])
    for index, (number, entries, flate, method, line) in enumerate(CRYPT_STREAMS):
        data = text_at(700 - 20 * index, line)
        data = zlib.compress(data) if flate else data
        pdf.stream(number, entries, data, encrypt=method != b"", method=method)
    for number, body in CRYPT_OBJECTS.items():
        pdf.dict(number, body)
    pdf.dict(7, crypt_filters_dict(handler, b"StdCF"))
    trailer = b"/Root 1 0 R /Encrypt 7 0 R /ID [" + hexstring(FILE_ID) * 2 + b"]"
    controls = {}
    for number, _, flate, method, line in CRYPT_STREAMS:
        if method:
            control = Builder(handler, True, rng)
            one_page(control, [number])
            control.stream(number, b"/Filter /FlateDecode" if flate else b"", pdf.data[number], encrypt=False)
            control.dict(7, crypt_filters_dict(handler, FILTER_NAMES[method]))
            controls[line] = control.write(trailer)
    return pdf.write(trailer), controls


XMP = b'<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?><x:xmpmeta xmlns:x="adobe:ns:meta/"><dc:title>Clear metadata</dc:title></x:xmpmeta><?xpacket end="r"?>'


def with_object_stream(handler, permissions, title, line, rng, version=4, length=16, method=b"AESV2"):
    pdf = Builder(handler, True, rng)
    inner = {
        1: b"<< /Type /Catalog /Pages 2 0 R /Metadata 7 0 R >>",
        2: b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        3: b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] "
        b"/Resources << /Font << /F1 4 0 R >> >> /Contents [5 0 R 8 0 R 9 0 R] >>",
        4: FONT,
        6: b"<< /Title (" + title.encode() + b") /Producer (Weavon fixture) >>",
    }
    head = b""
    body = b""
    for number, text in inner.items():
        head += b"%d %d " % (number, len(body))
        body += text + b"\n"
    pdf.stream(10, b"/Type /ObjStm /N %d /First %d" % (len(inner), len(head)), head + body)
    pdf.stream(5, b"", content([line]))
    pdf.stream(7, b"/Type /Metadata /Subtype /XML", XMP, encrypt=False)
    identity = b"BT /F1 12 Tf 72 600 Td (The identity crypt filter keeps this text clear.) Tj ET"
    pdf.stream(8, b"/Filter /Crypt /DecodeParms << /Name /Identity >>", identity, encrypt=False)
    named = zlib.compress(b"BT /F1 12 Tf 72 560 Td (The named crypt filter runs before Flate.) Tj ET")
    pdf.stream(9, b"/Filter [/Crypt /FlateDecode] /DecodeParms [<< /Name /StdCF >> null]", named)
    pdf.dict(11, encrypt_dict(handler, version, length, permissions, method, encrypt_metadata=False))
    out = bytearray(b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n")
    offsets = {}
    for number in sorted(pdf.objects):
        offsets[number] = len(out)
        out += b"%d 0 obj\n" % number + pdf.objects[number] + b"\nendobj\n"
    xref = 12
    offsets[xref] = len(out)
    rows = b""
    for number in range(xref + 1):
        if number in inner:
            rows += b"\x02" + (10).to_bytes(4, "big") + list(inner).index(number).to_bytes(2, "big")
        elif number in offsets:
            rows += b"\x01" + offsets[number].to_bytes(4, "big") + b"\x00\x00"
        else:
            rows += b"\x00" + bytes(4) + b"\xff\xff"
    ids = hexstring(FILE_ID) + hexstring(FILE_ID)
    out += (
        b"%d 0 obj\n<< /Type /XRef /Size %d /W [1 4 2] /Root 1 0 R /Info 6 0 R /Encrypt 11 0 R /ID ["
        % (xref, xref + 1)
        + ids
        + b"] /Length %d >>\nstream\n" % len(rows)
        + rows
        + b"\nendstream\nendobj\n"
    )
    out += b"startxref\n%d\n%%%%EOF\n" % offsets[xref]
    return bytes(out)


def bad_padding(handler, permissions, rng):
    pdf = Builder(handler, True, rng)
    pdf.dict(1, b"<< /Type /Catalog /Pages 2 0 R >>")
    pdf.dict(2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>")
    pdf.dict(
        3,
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] "
        b"/Resources << /Font << /F1 4 0 R >> >> /Contents [5 0 R 8 0 R 9 0 R 10 0 R 12 0 R] >>",
    )
    pdf.dict(4, FONT)
    pdf.stream(5, b"", content(["The valid stream survives."]))

    def raw_block(number, plain):
        iv = rng.randbytes(16)
        return iv + aes_cbc(handler.object_key(number, True), iv, plain, pad=False)

    pdf.stream(8, b"", rng.randbytes(15), encrypt=False)
    pdf.stream(9, b"", rng.randbytes(16), encrypt=False)
    pdf.stream(10, b"", raw_block(10, b"BT ET % zero pa\x00"), encrypt=False)
    pdf.stream(12, b"", raw_block(12, b"BT ET % pad 3\x02\x03\x03"), encrypt=False)
    pdf.dict(6, b"<< /Title " + hexstring(raw_block(6, b"Bad title pad\x00\x00\x00")) + b" >>")
    pdf.dict(7, encrypt_dict(handler, 4, 16, permissions, b"AESV2"))
    ids = hexstring(FILE_ID) + hexstring(FILE_ID)
    return pdf.write(b"/Root 1 0 R /Info 6 0 R /Encrypt 7 0 R /ID [" + ids + b"]")


# `named` holds the lines of the streams that name a crypt filter, which
# Poppler does not decrypt.
Fixture = namedtuple("Fixture", "user owner lines algorithm named", defaults=[()])

FIXTURES = {
    "owner-only-rc4-128.pdf": Fixture("", "owner-secret", ["Weavon opens the owner only file."], "RC4"),
    "rc4-40.pdf": Fixture("user40", "owner40", ["Weavon reads the RC4 40 bit text."], "RC4"),
    "rc4-128.pdf": Fixture("user128", "owner128", ["Weavon reads the RC4 128 bit text."], "RC4"),
    # The user password is "€uro-pässwort" in PDFDocEncoding.
    "rc4-128-pdfdoc-password.pdf": Fixture(
        b"\xa0uro-p\xe4sswort", "owner-euro", ["A PDFDocEncoding password opens this file."], "RC4"
    ),
    "rc4-r2-length-128.pdf": Fixture("user-r2", "owner-r2", ["Revision 2 keeps a 40 bit key."], "RC4"),
    "aes-128-length-40.pdf": Fixture("aes-v4", "owner-v4", ["Version 4 keeps a 128 bit key."], "AES"),
    "aes-128.pdf": Fixture(
        "aes128",
        "owner-aes128",
        [
            "Weavon reads the AES-128 text in an object stream.",
            "The identity crypt filter keeps this text clear.",
            "The named crypt filter runs before Flate.",
        ],
        "AES",
        ("The named crypt filter runs before Flate.",),
    ),
    "crypt-filters.pdf": Fixture(
        "",
        "crypt",
        [line for *_, line in CRYPT_STREAMS],
        "AES",
        tuple(line for *_, method, line in CRYPT_STREAMS if method),
    ),
    "aes-128-bad-padding.pdf": Fixture("", "owner-bad", ["The valid stream survives."], "AES"),
    "aes-256-r5.pdf": Fixture("r5-user", "r5-owner", ["Weavon reads the AES-256 revision 5 text."], "AES-256"),
    "aes-256-r6.pdf": Fixture("r6-user", "r6-owner", ["Weavon reads the AES-256 revision 6 text."], "AES-256"),
    "aes-256-r6-objects.pdf": Fixture(
        "",
        "r6-owner-only",
        [
            "Weavon reads the AES-256 text in an object stream.",
            "The identity crypt filter keeps this text clear.",
            "The named crypt filter runs before Flate.",
        ],
        "AES-256",
        ("The named crypt filter runs before Flate.",),
    ),
    "aes-256-r6-saslprep.pdf": Fixture(
        "\ufb01\u00a0U\u0308ni\u0308code", "\u00f6" * 70, ["A SASLprep password opens this file."], "AES-256"
    ),
    "aes-256-r6-bad-perms.pdf": Fixture("perms-user", "perms-owner", ["The permissions do not match."], "AES-256"),
}


def build():
    def rng(name):
        return random.Random(name)

    def lines(name):
        return FIXTURES[name].lines

    files = {}
    name = "owner-only-rc4-128.pdf"
    handler = Legacy(3, 16, b"", b"owner-secret", RESTRICTED)
    files[name] = with_xref_table(handler, 2, 16, RESTRICTED, None, "Owner only", lines(name), rng(name))
    name = "rc4-40.pdf"
    handler = Legacy(2, 5, b"user40", b"owner40", ALL)
    files[name] = with_xref_table(handler, 1, 5, ALL, None, "RC4 40", lines(name), rng(name))
    name = "rc4-128.pdf"
    handler = Legacy(3, 16, b"user128", b"owner128", ALL)
    files[name] = with_xref_table(handler, 2, 16, ALL, None, "RC4 128", lines(name), rng(name))
    name = "rc4-128-pdfdoc-password.pdf"
    handler = Legacy(3, 16, FIXTURES[name].user, b"owner-euro", ALL)
    files[name] = with_xref_table(handler, 2, 16, ALL, None, "PDFDoc password", lines(name), rng(name))
    name = "rc4-r2-length-128.pdf"
    handler = Legacy(2, 5, b"user-r2", b"owner-r2", ALL)
    files[name] = with_xref_table(handler, 2, 5, ALL, None, "RC4 R2", lines(name), rng(name), stated_length_bits=128)
    name = "aes-128-length-40.pdf"
    handler = Legacy(4, 16, b"aes-v4", b"owner-v4", ALL)
    files[name] = with_xref_table(handler, 4, 16, ALL, b"AESV2", "AES V4", lines(name), rng(name), stated_length_bits=40)
    name = "aes-128.pdf"
    handler = Legacy(4, 16, b"aes128", b"owner-aes128", ALL, encrypt_metadata=False)
    files[name] = with_object_stream(handler, ALL, "AES 128", lines(name)[0], rng(name))
    name = "aes-128-bad-padding.pdf"
    handler = Legacy(4, 16, b"", b"owner-bad", ALL)
    files[name] = bad_padding(handler, ALL, rng(name))
    name = "crypt-filters.pdf"
    files[name], _ = crypt_filters(CRYPT_HANDLER, rng(name))
    for name, revision, title, options in [
        ("aes-256-r5.pdf", 5, "AES 256 R5", {}),
        ("aes-256-r6.pdf", 6, "AES 256 R6", {"last_byte_at_limit": True}),
        ("aes-256-r6-saslprep.pdf", 6, "AES 256 SASLprep", {}),
        ("aes-256-r6-bad-perms.pdf", 6, "Bad Perms", {"perms_encrypt_metadata": False}),
    ]:
        user, owner = (map_and_normalize(password) for password in FIXTURES[name][:2])
        seeded = rng(name)
        handler = Modern(revision, user, owner, ALL, seeded, **options)
        files[name] = with_xref_table(handler, 5, 32, ALL, b"AESV3", title, lines(name), seeded)
    name = "aes-256-r6-objects.pdf"
    seeded = rng(name)
    handler = Modern(6, b"", b"r6-owner-only", RESTRICTED, seeded, encrypt_metadata=False)
    files[name] = with_object_stream(
        handler, RESTRICTED, "AES 256 objects", lines(name)[0], seeded, version=5, length=32, method=b"AESV3"
    )
    return files


CRYPT_HANDLER = Legacy(4, 16, b"", b"crypt", ALL)


def words(text):
    return " ".join(text.split())


def poppler_text(path, flag="-upw", password=""):
    run = subprocess.run(["pdftotext", flag, password, str(path), "-"], capture_output=True, text=True)
    return run.returncode, words(run.stdout)


def check():
    """Returns the number of failures. A line in `named` is checked in its
    control file."""
    failures = 0
    _, controls = crypt_filters(CRYPT_HANDLER, random.Random("crypt-filters.pdf"))
    with tempfile.TemporaryDirectory() as folder:
        for line, data in controls.items():
            path = pathlib.Path(folder) / "control.pdf"
            path.write_bytes(data)
            code, text = poppler_text(path)
            ok = code == 0 and words(line) in text
            print(f"{'ok' if ok else 'FAIL'} control file of {line!r}")
            failures += not ok
    for name, (user, owner, lines, algorithm, named) in FIXTURES.items():
        lines = [line for line in lines if line not in named]
        if algorithm == "AES-256":
            user, owner = map_and_normalize(user), map_and_normalize(owner)
        path = OUT / name
        info = subprocess.run(["pdfinfo", "-upw", user, str(path)], capture_output=True, text=True)
        encrypted = next((line for line in info.stdout.splitlines() if line.startswith("Encrypted:")), "")
        ok = f"algorithm:{algorithm})" in encrypted
        for flag, password in (("-upw", user), ("-opw", owner)):
            if len(password) > POPPLER_PASSWORD_LIMIT:
                print(f"skip {name} {flag}: the password has more than {POPPLER_PASSWORD_LIMIT} bytes")
                continue
            code, text = poppler_text(path, flag, password)
            ok = ok and code == 0 and all(words(line) in text for line in lines)
        if user:
            bare = subprocess.run(["pdftotext", str(path), "-"], capture_output=True, text=True)
            ok = ok and bare.returncode != 0
        print(f"{'ok' if ok else 'FAIL'} {name}: {encrypted}")
        failures += not ok
    return failures


def main():
    if sys.argv[1:] == ["write"]:
        OUT.mkdir(parents=True, exist_ok=True)
        for name, data in build().items():
            (OUT / name).write_bytes(data)
            print(f"wrote {name} ({len(data)} bytes)")
        return 0
    if sys.argv[1:] == ["check"]:
        return 1 if check() else 0
    print(__doc__, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main())
