#!/usr/bin/env python3
import io
import pathlib
import struct
import tarfile

EML = (
    b"From: Alice <alice@example.com>\r\n"
    b"To: Bob <bob@example.org>\r\n"
    b"Subject: Quarterly report\r\n"
    b"Date: Tue, 5 Mar 2024 14:30:00 +0000\r\n"
    b"Message-ID: <q3@example.com>\r\n"
    b'Content-Type: multipart/mixed; boundary="b1"\r\n'
    b"\r\n"
    b"--b1\r\n"
    b"Content-Type: text/plain; charset=utf-8\r\n"
    b"\r\n"
    b"Hello Bob,\r\n\r\nThe report is attached.\r\n"
    b"--b1\r\n"
    b'Content-Type: text/csv; name="report.csv"\r\n'
    b'Content-Disposition: attachment; filename="report.csv"\r\n'
    b"\r\n"
    b"quarter,total\nQ3,1200\n"
    b"--b1--\r\n"
)

MBOX = (
    b"From alice@example.com Tue Mar  5 14:30:00 2024\n"
    b"From: Alice <alice@example.com>\n"
    b"Subject: First\n"
    b"\n"
    b"Body one.\n"
    b"\n"
    b"From bob@example.org Tue Mar  5 15:00:00 2024\n"
    b"From: Bob <bob@example.org>\n"
    b"Subject: Second\n"
    b"\n"
    b">From quoted line.\n"
)


def tnef_record(level, attr_id, payload):
    checksum = sum(payload) & 0xFFFF
    return struct.pack("<BII", level, attr_id, len(payload)) + payload + struct.pack("<H", checksum)


def make_tnef():
    out = bytearray(struct.pack("<IH", 0x223E9F78, 0x0001))
    out += tnef_record(1, 0x00018004, b"Quarterly report\x00")
    out += tnef_record(1, 0x0002800C, b"Hello from TNEF.\r\n\x00")
    out += tnef_record(2, 0x00069002, b"\x00" * 14)
    out += tnef_record(2, 0x00018010, b"note.txt\x00")
    out += tnef_record(2, 0x0006800F, b"attached bytes")
    return bytes(out)


def make_maildir_tar():
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w", format=tarfile.USTAR_FORMAT) as archive:
        info = tarfile.TarInfo("cur/1709649000.M1P1.host:2,S")
        info.size = len(EML)
        info.mtime = 0
        archive.addfile(info, io.BytesIO(EML))
    raw = buf.getvalue()
    return raw[:2048]


def main():
    out = pathlib.Path(__file__).resolve().parent / "seeds" / "mail_read"
    out.mkdir(parents=True, exist_ok=True)
    (out / "message.eml.bin").write_bytes(EML)
    (out / "archive.mbox").write_bytes(MBOX)
    (out / "winmail.dat").write_bytes(make_tnef())
    (out / "maildir.tar").write_bytes(make_maildir_tar())


if __name__ == "__main__":
    main()
