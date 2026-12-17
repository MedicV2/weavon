"""A LlamaIndex reader. ``WeavonReader.load_data`` gives one ``Document``
for each chunk, or one for the whole document. It uses ``llama_index.core``
when it is installed. Without it, ``Document`` is a dataclass with the same
fields.
"""

from __future__ import annotations

import os
from dataclasses import dataclass, field
from typing import Any, Dict, List, Optional

from weavon.adapters._records import Source, records

try:
    from llama_index.core import Document
    from llama_index.core.readers.base import BaseReader
except ImportError:
    BaseReader = object  # type: ignore[misc,assignment]

    @dataclass
    class Document:  # type: ignore[no-redef]
        """The fields of a LlamaIndex document that the reader sets."""

        text: str
        metadata: Dict[str, Any] = field(default_factory=dict)
        doc_id: Optional[str] = None
        excluded_embed_metadata_keys: List[str] = field(default_factory=list)
        excluded_llm_metadata_keys: List[str] = field(default_factory=list)


__all__ = ["Document", "WeavonReader"]

_EXCLUDED_LLM_METADATA_KEYS = [
    "format",
    "addresses",
    "revision",
    "outline",
    "chunk_index",
    "block_start",
    "block_end",
    "token_estimate",
    "document_metadata",
    "untrusted_envelope",
]
_EXCLUDED_EMBED_METADATA_KEYS = ["address", *_EXCLUDED_LLM_METADATA_KEYS]


class WeavonReader(BaseReader):  # type: ignore[misc,valid-type]
    """Reads files for LlamaIndex, also as a ``file_extractor`` of
    ``SimpleDirectoryReader``. The metadata of each document has the source,
    the block addresses, the revision, the heading path and the lines of the
    untrusted-content envelope. ``mode="document"`` gives one document."""

    def __init__(
        self,
        *,
        from_format: Optional[str] = None,
        mode: str = "chunks",
        max_tokens: int = 512,
        overlap_tokens: int = 64,
        main_content: bool = False,
        clean: bool = False,
    ) -> None:
        self.options: Dict[str, Any] = {
            "from_format": from_format,
            "mode": mode,
            "max_tokens": max_tokens,
            "overlap_tokens": overlap_tokens,
            "main_content": main_content,
            "clean": clean,
        }

    def load_data(
        self,
        file: Source,
        extra_info: Optional[Dict[str, Any]] = None,
        *,
        fs: Any = None,
        source_name: Optional[str] = None,
        cancel_token: Any = None,
    ) -> List[Document]:
        """Returns the documents of ``file``. ``extra_info`` adds metadata. An
        ``fs`` file system with an ``open`` method reads the file."""
        if fs is not None:
            with fs.open(os.fspath(file), "rb") as stream:
                source_name = source_name or os.fspath(file)
                file = stream.read()
        found = records(file, source_name=source_name, cancel_token=cancel_token, **self.options)
        return [
            Document(
                text=record.text,
                metadata={**(extra_info or {}), **record.metadata},
                doc_id=record.id,
                excluded_embed_metadata_keys=list(_EXCLUDED_EMBED_METADATA_KEYS),
                excluded_llm_metadata_keys=list(_EXCLUDED_LLM_METADATA_KEYS),
            )
            for record in found
        ]
