from __future__ import annotations

import hashlib
import json
import re
import tempfile
import unittest
from pathlib import Path

from support import live, recipe, weavon


class DisclosureTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        self.source = root / "minutes.txt"
        self.source.write_bytes(b"Public vote\nContact ada@example.org about Orchid Lane or ORCHID LANE.\n")
        self.terms = root / "terms.txt"
        self.terms.write_text("Orchid Lane\n", encoding="utf-8")
        self.out = root / "public"

    def create(self, second="Library"):
        return recipe("foia_kit.py", "create", str(self.source), "--terms", str(self.terms),
                      "--recipient", "Press", "--recipient", second, "-o", str(self.out))

    def verify(self, pdf, *args):
        return recipe("foia_kit.py", "verify", str(pdf), *args)

    def test_unsafe_names_duplicate_recipients_and_empty_rules(self):
        for name in ("../secret", "press", "two words"):
            self.assertEqual(self.create(name).returncode, 2)
        self.terms.write_text(" \n", encoding="utf-8")
        self.assertEqual(self.create().returncode, 2)
        self.assertFalse(self.out.exists())

    @live
    def test_recipients_get_distinct_visible_copies_without_private_terms(self):
        result = self.create()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(b"no detected leaks", result.stdout)
        self.assertEqual({path.name for path in self.out.iterdir()}, {"Press.pdf", "Library.pdf"})
        canaries = set()
        digest = hashlib.sha256(self.source.read_bytes()).hexdigest().encode()
        for pdf in self.out.iterdir():
            data = pdf.read_bytes()
            self.assertIn(digest, data)
            verified = self.verify(pdf, "--source", str(self.source))
            self.assertEqual(verified.returncode, 0, verified.stderr)
            self.assertIn(digest, verified.stdout)
            text = weavon(str(pdf), "-t", "plain").stdout.decode()
            self.assertIn("Public vote", text)
            self.assertIn(f"Recipient {pdf.stem}", text)
            self.assertEqual(text.count("[REDACTED]"), 3)
            for secret in ("ada@example.org", "orchid lane"):
                self.assertNotIn(secret, text.lower())
                self.assertNotIn(secret.encode(), data.lower())
            canaries.add(re.search(r"Canary ([A-Z2-7]{16})", text)[1])
        self.assertEqual(len(canaries), 2)
        self.assertNotEqual(self.create().returncode, 0)

    @live
    def test_one_byte_change_in_pdf_record_or_source_fails(self):
        result = self.create()
        self.assertEqual(result.returncode, 0, result.stderr)
        pdf = self.out / "Press.pdf"
        original = pdf.read_bytes()
        self.assertEqual(self.verify(pdf).returncode, 0)
        source = self.source.read_bytes()
        digest = hashlib.sha256(source).hexdigest().encode()
        for offset in (0, len(original) // 2, original.index(digest), len(original) - 1):
            changed = bytearray(original)
            changed[offset] ^= 1
            pdf.write_bytes(changed)
            self.assertEqual(self.verify(pdf).returncode, 2, offset)
        pdf.write_bytes(original)
        self.source.write_bytes(b"p" + source[1:])
        self.assertEqual(self.verify(pdf, "--source", str(self.source)).returncode, 2)

    @live
    def test_verifier_detects_a_replacement_that_contains_the_secret(self):
        pdf = self.source.with_suffix(".pdf")
        result = weavon("redact", str(self.source), "-f", "markdown", "--term", "Orchid Lane",
                        "--replacement", "Orchid Lane", "--report", "json", "--verify", "-o", str(pdf), check=False)
        self.assertEqual(result.returncode, 1)
        self.assertTrue(json.loads(result.stdout)["verification"]["leaks"])
        self.assertFalse(pdf.exists())

    @live
    def test_no_partial_release_when_a_recipient_is_a_private_term(self):
        self.terms.write_text("Orchid Lane\nLibrary\n", encoding="utf-8")
        self.assertEqual(self.create().returncode, 2)
        self.assertFalse(self.out.exists())
