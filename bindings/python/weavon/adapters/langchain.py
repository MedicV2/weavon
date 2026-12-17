"""A LangChain document loader. ``WeavonLoader`` gives one ``Document`` for
each chunk, or one for the whole document. It uses ``langchain_core`` when it
is installed. Without it, ``Document`` is a dataclass with the same fields.
"""

from __future__ import annotations

from dataclasses import dataclass, field
from typing import Any, Dict, Iterator, List, Optional

from weavon.adapters._records import Source, records

try:
    from langchain_core.document_loaders import BaseLoader
    from langchain_core.documents import Document
except ImportError:
    BaseLoader = object  # type: ignore[misc,assignment]

    @dataclass
    class Document:  # type: ignore[no-redef]
        """The ``page_content`` and the ``metadata`` of a LangChain document."""

        page_content: str
        metadata: Dict[str, Any] = field(default_factory=dict)


__all__ = ["Document", "WeavonLoader"]


class WeavonLoader(BaseLoader):  # type: ignore[misc,valid-type]
    """Loads a file or bytes. The metadata of each document has the source,
    the block addresses, the revision, the heading path and the lines of the
    untrusted-content envelope. ``mode="document"`` gives one document."""

    def __init__(
        self,
        file_path: Source,
        *,
        source_name: Optional[str] = None,
        from_format: Optional[str] = None,
        mode: str = "chunks",
        max_tokens: int = 512,
        overlap_tokens: int = 64,
        main_content: bool = False,
        clean: bool = False,
        cancel_token: Any = None,
    ) -> None:
        self.file_path = file_path
        self.options: Dict[str, Any] = {
            "source_name": source_name,
            "from_format": from_format,
            "mode": mode,
            "max_tokens": max_tokens,
            "overlap_tokens": overlap_tokens,
            "main_content": main_content,
            "clean": clean,
            "cancel_token": cancel_token,
        }

    def lazy_load(self) -> Iterator[Document]:
        for record in records(self.file_path, **self.options):
            yield Document(page_content=record.text, metadata=record.metadata)

    def load(self) -> List[Document]:
        return list(self.lazy_load())
