from __future__ import annotations

import hashlib
import os
import sys
import threading
import time
import unittest
from pathlib import Path
from typing import Any, Callable

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import weavon  # noqa: E402
from weavon import (  # noqa: E402
    WeavonCancelledError,
    WeavonClient,
    WeavonInvalidArgError,
    WeavonTimeoutError,
)

DOC = "# Title\n\nSome text.\n\n- item\n"
DOC_SHA256 = hashlib.sha256(DOC.encode()).hexdigest()
CANCEL_DELAY_S = 0.005


def revision(source: str, sha256: str = DOC_SHA256) -> dict:
    return {
        "source": source,
        "source_sha256": sha256,
        "analysis_id": f"weavon-{weavon.version()}/blocks",
    }


def markdown_sections(size: int) -> str:
    parts = []
    total = 0
    index = 0
    while total < size:
        part = (
            f"# Section {index}\n\nParagraph {index} has *emphasis*, **strong text** and `code`.\n\n"
            f"- item with *emphasis*\n- item with `code`\n  - nested item {index}\n\n"
            f"> A quote with **strong** text in section {index}.\n\n"
            f"| Name | Value |\n|------|------:|\n| a | {index} |\n\n"
        )
        parts.append(part)
        total += len(part)
        index += 1
    return "".join(parts)


def paragraphs(count: int) -> str:
    parts = []
    for index in range(count):
        if index % 10 == 0:
            parts.append(f"## Part {index}\n\n")
        parts.append(
            "".join(
                f"Paragraph {index} sentence {sentence} has *emphasis*, **strong text**, "
                f"`code {sentence}` and a [link](https://example.com/{index}). "
                for sentence in range(3)
            )
            + "\n\n"
        )
    return "".join(parts)


LARGE = markdown_sections(2_000_000)
OLD = paragraphs(1000)
NEW = OLD.replace("sentence 1", "line 1")


class InspectTest(unittest.TestCase):
    def test_inspect_gives_each_top_level_block_an_address(self) -> None:
        self.assertEqual(
            weavon.inspect(DOC, "markdown", source_name="notes.md"),
            {
                "format": "markdown",
                "blocks": 3,
                "metadata": [],
                "outline": [{"level": 1, "id": "title", "text": "Title", "address": "notes.md#b1"}],
                "revision": revision("notes.md"),
                "parts": [
                    {"kind": "Header", "address": "notes.md#b1"},
                    {"kind": "Para", "address": "notes.md#b2"},
                    {"kind": "BulletList", "address": "notes.md#b3"},
                ],
            },
        )

    def test_a_document_with_no_source_name_has_the_source_dash(self) -> None:
        inspected = weavon.inspect(DOC, "markdown")
        self.assertEqual(inspected["revision"]["source"], "-")
        self.assertEqual(inspected["parts"][1]["address"], "-#b2")

    def test_the_source_name_gives_the_format(self) -> None:
        self.assertEqual(weavon.inspect(DOC, source_name="notes.md")["format"], "markdown")

    def test_the_client_gives_the_result_of_the_module(self) -> None:
        client = WeavonClient(os.environ.get("WEAVON_LIB_PATH"))
        self.assertEqual(
            client.inspect(DOC, "markdown", source_name="notes.md"),
            weavon.inspect(DOC, "markdown", source_name="notes.md"),
        )


class ExtractTest(unittest.TestCase):
    def test_extract_gives_the_source_text_of_the_whole_document(self) -> None:
        extracted = weavon.extract(DOC, "markdown", source_name="notes.md")
        self.assertEqual(extracted["text"], DOC)
        self.assertEqual(extracted["address"], "notes.md")
        self.assertEqual(extracted["revision"], revision("notes.md"))
        self.assertFalse(extracted["truncated"])

    def test_extract_gives_one_block(self) -> None:
        for address in ("b2", "notes.md#b2"):
            extracted = weavon.extract(DOC, "markdown", address=address, source_name="notes.md")
            self.assertEqual(extracted["text"], "Some text.")
            self.assertEqual(extracted["address"], "notes.md#b2")

    def test_extract_cuts_the_text_at_the_token_limit(self) -> None:
        text = " ".join(f"word{i}" for i in range(400))
        extracted = weavon.extract(text, "markdown", tokens=10)
        self.assertTrue(extracted["truncated"])
        self.assertLessEqual(extracted["tokens"], 10)
        self.assertTrue(text.startswith(extracted["text"]))

    def test_extract_with_a_cap_of_0_tokens_gives_an_empty_text(self) -> None:
        extracted = weavon.extract(DOC, "markdown", tokens=0)
        self.assertEqual((extracted["text"], extracted["tokens"]), ("", 0))
        self.assertTrue(extracted["truncated"])

    def test_extract_puts_the_text_in_an_envelope(self) -> None:
        text = weavon.extract(
            DOC, "markdown", address="b2", envelope=True, source_name="notes.md"
        )["text"]
        self.assertTrue(text.startswith("<<<"), text)
        self.assertIn(' source="notes.md"', text.splitlines()[0])
        self.assertIn(DOC_SHA256, text.splitlines()[0])
        self.assertEqual(text.splitlines()[1], "Some text.")

    def test_extract_gives_the_address_errors_of_the_mcp_server(self) -> None:
        cases = {
            "b9": "the document has no block b9; its blocks are b1 to b3",
            "other.md#b1": "the address `other.md#b1` names another file",
        }
        for address, message in cases.items():
            with self.assertRaises(WeavonInvalidArgError) as ctx:
                weavon.extract(DOC, "markdown", address=address, source_name="notes.md")
            self.assertEqual(str(ctx.exception), message)


class CheckTest(unittest.TestCase):
    def test_check_gives_each_finding_its_address(self) -> None:
        text = "# A\n\nSee [x](#nowhere).\n"
        checked = weavon.check(text, "markdown", source_name="a.md")
        self.assertEqual([f["code"] for f in checked["findings"]], ["W005"])
        self.assertEqual(checked["findings"][0]["address"], "a.md#b2")
        self.assertEqual(
            checked["revision"], revision("a.md", hashlib.sha256(text.encode()).hexdigest())
        )


def cancel_latency(call: Callable[[Any], Any], delay: float) -> float:
    while True:
        token = weavon.CancelToken()
        cancelled_at: list = []

        def cancel() -> None:
            time.sleep(delay)
            cancelled_at.append(time.perf_counter())
            token.cancel()

        canceller = threading.Thread(target=cancel)
        canceller.start()
        try:
            call(token)
        except WeavonCancelledError as error:
            returned_at = time.perf_counter()
            canceller.join()
            if not cancelled_at:
                raise AssertionError("the call stopped before the cancel") from error
            return returned_at - cancelled_at[0]
        canceller.join()
        if delay <= 0.001:
            raise AssertionError("the call ended before each cancel")
        delay /= 2


class CancelTest(unittest.TestCase):
    CALLS: dict = {
        "inspect": lambda token: weavon.inspect(LARGE, "markdown", cancel_token=token),
        "extract": lambda token: weavon.extract(LARGE, "markdown", cancel_token=token),
        "check": lambda token: weavon.check(LARGE, "markdown", cancel_token=token),
        "chunk": lambda token: weavon.chunk(LARGE, "markdown", cancel_token=token),
        "diff": lambda token: weavon.diff(
            OLD, NEW, old_format="markdown", new_format="markdown", cancel_token=token
        ),
    }

    def test_one_token_cancels_document_and_chunk_calls(self) -> None:
        token = weavon.CancelToken()
        client = WeavonClient()
        client.inspect(DOC, "markdown", cancel_token=token)
        handle = client._cancel_handle(token)
        self.assertIsNotNone(handle)
        self.assertFalse(client._lib.weavon_cancel_token_is_cancelled(handle))

        token.cancel()
        self.assertTrue(token.is_cancelled())
        self.assertTrue(client._lib.weavon_cancel_token_is_cancelled(handle))
        with self.assertRaises(WeavonCancelledError):
            client.inspect(DOC, "markdown", cancel_token=token)
        with self.assertRaises(WeavonCancelledError):
            weavon.chunk(DOC, "markdown", cancel_token=token)

    def test_a_cancelled_token_stops_each_call(self) -> None:
        token = weavon.CancelToken()
        token.cancel()
        for name, call in self.CALLS.items():
            with self.subTest(name):
                with self.assertRaises(WeavonCancelledError) as ctx:
                    call(token)
                self.assertEqual(ctx.exception.status, 5)

    def test_a_cancel_stops_each_call_while_it_runs(self) -> None:
        for name, call in self.CALLS.items():
            with self.subTest(name):
                cancel_latency(call, CANCEL_DELAY_S)

    def test_a_timeout_stops_inspect(self) -> None:
        with self.assertRaises(WeavonTimeoutError):
            weavon.inspect(LARGE, "markdown", timeout_ms=1)


if __name__ == "__main__":
    unittest.main()
