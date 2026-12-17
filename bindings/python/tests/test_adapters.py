from __future__ import annotations

import ast
import importlib
import io
import json
import re
import sys
import types
import unittest
from pathlib import Path
from typing import Any, Dict
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import weavon  # noqa: E402
from weavon.adapters import _records  # noqa: E402
from weavon.adapters.langchain import WeavonLoader  # noqa: E402
from weavon.adapters.llamaindex import WeavonReader  # noqa: E402
from weavon.adapters.markitdown import WeavonMarkItDown  # noqa: E402

PARITY = Path(__file__).resolve().parents[3] / "crates" / "weavon-c" / "tests" / "parity"
NOTES = PARITY / "notes.md"
OPEN = "<<<WEAVON_UNTRUSTED_DOCUMENT_"
CLOSE = "<<<END_WEAVON_UNTRUSTED_DOCUMENT_"


def stand_in(name: str, **members: Any) -> types.ModuleType:
    module = types.ModuleType(name)
    module.__dict__.update(members)
    return module


class StandInDocument:
    def __init__(self, **fields: Any) -> None:
        self.fields = fields


class StandInBase:
    pass


def import_with(modules: Dict[str, types.ModuleType], name: str) -> types.ModuleType:
    with mock.patch.dict(sys.modules, modules):
        sys.modules.pop(name, None)
        return importlib.import_module(name)


class AdapterTest(unittest.TestCase):
    def test_the_loader_gives_one_document_for_each_chunk(self) -> None:
        documents = WeavonLoader(NOTES, max_tokens=40, overlap_tokens=8).load()
        chunks = weavon.chunk(NOTES.read_bytes(), "markdown", max_tokens=40, overlap_tokens=8)
        self.assertEqual([d.page_content for d in documents], [c["markdown"] for c in chunks])
        first = documents[0].metadata
        source = str(NOTES)
        self.assertEqual(first["source"], source)
        self.assertEqual(first["format"], "markdown")
        self.assertEqual(first["address"], f"{source}#b1")
        self.assertEqual(first["addresses"], [f"{source}#b1", f"{source}#b2"])
        self.assertEqual(first["revision"]["source"], source)
        self.assertEqual(first["heading_path"], ["Field notes"])
        self.assertEqual((first["chunk_index"], first["block_start"], first["block_end"]), (0, 0, 2))
        self.assertEqual(first["document_metadata"], {"title": "Field notes"})
        envelope = first["untrusted_envelope"]
        self.assertTrue(envelope["open"].startswith(OPEN), envelope)
        token = envelope["open"][len(OPEN) :].split(" ", 1)[0]
        self.assertEqual(envelope["close"], f"{CLOSE}{token}>>>")

    def test_the_document_mode_gives_the_whole_document(self) -> None:
        [document] = WeavonLoader(NOTES, mode="document").load()
        self.assertEqual(document.page_content, NOTES.read_text("utf-8"))
        self.assertEqual(document.metadata["address"], str(NOTES))
        self.assertEqual(len(document.metadata["addresses"]), 9)
        self.assertEqual(document.metadata["outline"][0]["text"], "Field notes")
        self.assertNotIn("heading_path", document.metadata)

    def test_the_adapters_give_the_expected_records(self) -> None:
        expected = json.loads(
            (PARITY / "expected" / "records.json")
            .read_text("utf-8")
            .replace("weavon-VERSION/", f"weavon-{weavon.version()}/")
        )
        for fixture, modes in expected.items():
            data = (PARITY / fixture).read_bytes()
            for mode, records in modes.items():
                with self.subTest(fixture=fixture, mode=mode):
                    actual = _records.records(
                        data, source_name=fixture, mode=mode, max_tokens=40, overlap_tokens=8
                    )
                    self.assertEqual(
                        [vars(record) for record in actual],
                        records,
                        "after an intended change, run bindings/python/tools/record_adapter_records.py",
                    )

    def test_a_bytes_input_has_the_source_dash(self) -> None:
        [document] = WeavonLoader(b"# Title\n\nText.\n", mode="document").load()
        self.assertEqual(document.metadata["source"], "-")
        self.assertEqual(document.metadata["addresses"], ["-#b1", "-#b2"])

    def test_a_pdf_record_has_no_address(self) -> None:
        pdf = weavon.convert_bytes("# Title\n\nText.\n", "pdf", "markdown")
        [document] = WeavonLoader(pdf, source_name="a.pdf", max_tokens=40, overlap_tokens=8).load()
        self.assertEqual(document.metadata["format"], "pdf")
        self.assertEqual(document.metadata["addresses"], [])
        self.assertNotIn("address", document.metadata)

    def test_an_unknown_mode_is_an_error(self) -> None:
        with self.assertRaisesRegex(weavon.WeavonInvalidArgError, 'mode must be "chunks" or "document"'):
            WeavonLoader(NOTES, mode="pages").load()

    def test_a_cancelled_token_stops_the_loader(self) -> None:
        token = weavon.CancelToken()
        token.cancel()
        with self.assertRaises(weavon.WeavonCancelledError):
            WeavonLoader(NOTES, cancel_token=token).load()

    def test_the_loader_uses_langchain_core_when_it_is_installed(self) -> None:
        module = import_with(
            {
                "langchain_core": stand_in("langchain_core"),
                "langchain_core.documents": stand_in("langchain_core.documents", Document=StandInDocument),
                "langchain_core.document_loaders": stand_in(
                    "langchain_core.document_loaders", BaseLoader=StandInBase
                ),
            },
            "weavon.adapters.langchain",
        )
        loader = module.WeavonLoader(NOTES, mode="document")
        self.assertIsInstance(loader, StandInBase)
        [document] = loader.load()
        self.assertIsInstance(document, StandInDocument)
        self.assertEqual(sorted(document.fields), ["metadata", "page_content"])

    def test_the_reader_gives_text_metadata_and_doc_id(self) -> None:
        documents = WeavonReader(max_tokens=40, overlap_tokens=8).load_data(NOTES, extra_info={"team": "survey"})
        source = str(NOTES)
        self.assertEqual([d.doc_id for d in documents], [f"{source}:{i}" for i in range(len(documents))])
        self.assertEqual(documents[0].metadata["team"], "survey")
        self.assertEqual(documents[0].metadata["address"], f"{source}#b1")
        self.assertIn("untrusted_envelope", documents[0].excluded_embed_metadata_keys)
        self.assertNotIn("heading_path", documents[0].excluded_embed_metadata_keys)
        self.assertNotIn("address", documents[0].excluded_llm_metadata_keys)

    def test_the_reader_reads_through_a_file_system(self) -> None:
        class FileSystem:
            def open(self, path: str, mode: str) -> io.BytesIO:
                assert (path, mode) == ("bucket/notes.md", "rb")
                return io.BytesIO(NOTES.read_bytes())

        [document] = WeavonReader(mode="document").load_data("bucket/notes.md", fs=FileSystem())
        self.assertEqual(document.text, NOTES.read_text("utf-8"))
        self.assertEqual(document.doc_id, "bucket/notes.md")

    def test_the_reader_uses_llama_index_when_it_is_installed(self) -> None:
        module = import_with(
            {
                "llama_index": stand_in("llama_index"),
                "llama_index.core": stand_in("llama_index.core", Document=StandInDocument),
                "llama_index.core.readers": stand_in("llama_index.core.readers"),
                "llama_index.core.readers.base": stand_in("llama_index.core.readers.base", BaseReader=StandInBase),
            },
            "weavon.adapters.llamaindex",
        )
        reader = module.WeavonReader(mode="document")
        self.assertIsInstance(reader, StandInBase)
        [document] = reader.load_data(NOTES)
        self.assertIsInstance(document, StandInDocument)
        self.assertEqual(
            sorted(document.fields),
            ["doc_id", "excluded_embed_metadata_keys", "excluded_llm_metadata_keys", "metadata", "text"],
        )

    def test_markitdown_converts_a_path(self) -> None:
        result = WeavonMarkItDown().convert(NOTES)
        self.assertEqual(result.text_content, weavon.convert(NOTES.read_bytes(), "gfm", "markdown"))
        self.assertEqual(result.markdown, result.text_content)
        self.assertEqual(result.title, "Field notes")
        self.assertEqual(result.metadata["source"], str(NOTES))
        self.assertEqual(result.metadata["address"], str(NOTES))
        self.assertTrue(result.metadata["untrusted_envelope"]["open"].startswith(OPEN))
        self.assertEqual(
            result.diagnostics,
            weavon.check(NOTES.read_bytes(), "markdown", source_name=str(NOTES))["findings"],
        )
        self.assertNotEqual(result.diagnostics, [])

    def test_markitdown_converts_a_stream(self) -> None:
        html = (PARITY / "page.html").read_bytes()
        info = types.SimpleNamespace(extension=".html", filename=None)
        result = WeavonMarkItDown().convert_stream(io.BytesIO(html), stream_info=info)
        self.assertEqual(result.text_content, weavon.convert(html, "gfm", "html"))
        self.assertEqual(result.metadata["format"], "html")
        self.assertEqual(result.metadata["source"], "-")
        self.assertEqual(WeavonMarkItDown().convert(io.BytesIO(html), file_extension=".html").text_content, result.text_content)

    def test_markitdown_does_not_fetch_a_url(self) -> None:
        with self.assertRaisesRegex(weavon.WeavonInvalidArgError, "does not fetch"):
            WeavonMarkItDown().convert("https://example.com/a.html")


class PackagingTest(unittest.TestCase):
    def test_the_wheel_lists_each_package(self) -> None:
        root = Path(__file__).resolve().parent.parent
        pyproject = (root / "pyproject.toml").read_text("utf-8")
        listed = ast.literal_eval(re.search(r"^packages = (\[.*?\])", pyproject, re.M | re.S).group(1))
        found = [".".join(path.parent.relative_to(root).parts) for path in (root / "weavon").rglob("__init__.py")]
        self.assertEqual(sorted(listed), sorted(found))


if __name__ == "__main__":
    unittest.main()
