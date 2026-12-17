"""A MarkItDown replacement. ``WeavonMarkItDown`` converts a file or a stream
to Markdown with the ``convert`` and ``convert_stream`` calls of MarkItDown.
The result also has the block addresses and the findings of ``check``.
"""

from __future__ import annotations

from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, BinaryIO, Dict, List, Optional, Union

import weavon
from weavon.adapters._records import AddressedDocument, Source, read
from weavon.compat import _EXTENSION_FORMATS

__all__ = ["WeavonConversionResult", "WeavonMarkItDown"]


@dataclass
class WeavonConversionResult:
    """The Markdown of a document, its title, the metadata of the adapters
    and the findings of ``weavon.check``."""

    text_content: str
    title: Optional[str] = None
    metadata: Dict[str, Any] = field(default_factory=dict)
    diagnostics: List[Dict[str, Any]] = field(default_factory=list)

    @property
    def markdown(self) -> str:
        return self.text_content


class WeavonMarkItDown:
    """Converts documents to Markdown. It reads local files and streams. It
    does not fetch URLs."""

    def __init__(self, *, to_format: str = "gfm", main_content: bool = False, clean: bool = False) -> None:
        self.to_format = to_format
        self.options: Dict[str, Any] = {"main_content": main_content, "clean": clean}

    def convert(
        self,
        source: Union[Source, BinaryIO],
        *,
        from_format: Optional[str] = None,
        source_name: Optional[str] = None,
        **kwargs: Any,
    ) -> WeavonConversionResult:
        """Converts a path, bytes or a binary stream."""
        if hasattr(source, "read"):
            return self.convert_stream(source, from_format=from_format, source_name=source_name, **kwargs)
        if isinstance(source, str) and "://" in source:
            raise weavon.WeavonInvalidArgError(
                f"WeavonMarkItDown reads local files and streams. It does not fetch {source}.", 1
            )
        data, name = read(source, source_name)
        return self._convert(data, name, from_format)

    convert_local = convert

    def convert_stream(
        self,
        stream: BinaryIO,
        *,
        stream_info: Any = None,
        file_extension: Optional[str] = None,
        from_format: Optional[str] = None,
        source_name: Optional[str] = None,
        **kwargs: Any,
    ) -> WeavonConversionResult:
        """Converts a binary stream. ``stream_info.filename``,
        ``stream_info.extension`` or ``file_extension`` give the format."""
        name = source_name or getattr(stream_info, "filename", None) or "-"
        extension = file_extension or getattr(stream_info, "extension", None) or Path(name).suffix
        if from_format is None and extension:
            from_format = _EXTENSION_FORMATS.get(extension.lower())
        return self._convert(stream.read(), name, from_format)

    def _convert(self, data: bytes, name: str, from_format: Optional[str]) -> WeavonConversionResult:
        document = AddressedDocument(data, name, from_format=from_format, **self.options)
        parsed = weavon.parse(data, document.format, **self.options)
        title = parsed.meta.get("title")
        return WeavonConversionResult(
            text_content=weavon.render(parsed, self.to_format),
            title=None if title is None else weavon.stringify(title),
            metadata=document.metadata(),
            diagnostics=weavon.check(data, document.format, source_name=name, **self.options)["findings"],
        )
