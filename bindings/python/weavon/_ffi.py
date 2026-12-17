"""The ctypes binding of the Weavon C ABI (``weavon.h``, ADR 29).

Each call runs in the process. No call starts a subprocess. The library
copies each result into Python memory and then releases the C buffers.
"""

from __future__ import annotations

import ctypes
import ctypes.util
import enum
import json
import os
import platform
import threading
from pathlib import Path
from typing import Any, Dict, List, Optional, Union

from ._errors import (
    WeavonCancelledError,
    WeavonConvertError,
    WeavonError,
    WeavonInvalidArgError,
    WeavonLibraryNotFoundError,
    WeavonPanicError,
    WeavonTimeoutError,
    WeavonUtf8Error,
)
from .ast import Document

__all__ = [
    "CompatMode",
    "WeavonCancelledError",
    "WeavonClient",
    "WeavonConvertError",
    "WeavonError",
    "WeavonInvalidArgError",
    "WeavonLibraryNotFoundError",
    "WeavonPanicError",
    "WeavonTimeoutError",
    "WeavonUtf8Error",
    "Source",
    "_CtypesCancelToken",
    "default_client",
]

Source = Union[str, bytes, bytearray, memoryview]

# Status codes of WeavonResult.status (weavon.h).
_OK = 0
_ERR_INVALID_ARG = 1
_ERR_CONVERT = 2
_ERR_PANIC = 3
_ERR_UTF8 = 4
_ERR_CANCELLED = 5
_ERR_TIMEOUT = 6

# The diff formats with binary output, in lowercase.
_BINARY_DIFF_FORMATS = frozenset({"docx", "pdf"})

# The largest value of a ``size_t`` argument.
_SIZE_MAX = 2 ** (8 * ctypes.sizeof(ctypes.c_size_t)) - 1

# Maximum representable conversion timeout in milliseconds (100 years),
# matching ``weavon-c`` (``MAX_TIMEOUT_MS``).
_MAX_TIMEOUT_MS = 3_153_600_000_000


_ERRORS = {
    _ERR_INVALID_ARG: WeavonInvalidArgError,
    _ERR_CONVERT: WeavonConvertError,
    _ERR_PANIC: WeavonPanicError,
    _ERR_UTF8: WeavonUtf8Error,
    _ERR_CANCELLED: WeavonCancelledError,
    _ERR_TIMEOUT: WeavonTimeoutError,
}


def _error(status: int, message: str) -> WeavonError:
    return _ERRORS.get(status, WeavonError)(message, status)


class CompatMode(enum.IntEnum):
    """The conversion mode."""

    NATIVE = 0
    """The Weavon behaviour, with the native extensions and steps."""
    PANDOC_3_14 = 1
    """Output that is byte-identical to Pandoc 3.14."""
    PANDOC = 1
    """Alias for the default Pandoc compatibility mode (Pandoc 3.14)."""
    PANDOC_3_13 = 1
    """Backward-compatible alias for ``PANDOC_3_14``."""


class _ConvertOptions(ctypes.Structure):
    _fields_ = [
        ("struct_size", ctypes.c_size_t),
        ("mode", ctypes.c_int32),
        ("main_content", ctypes.c_int32),
        ("clean", ctypes.c_int32),
        ("base_url", ctypes.c_char_p),
        ("timeout_ms", ctypes.c_uint64),
        ("cancel_token", ctypes.c_void_p),
        ("standalone", ctypes.c_uint8),
        ("table_of_contents", ctypes.c_uint8),
        ("_reserved", ctypes.c_uint8 * 6),
        ("math_method", ctypes.c_char_p),
    ]


class _DocumentOptions(ctypes.Structure):
    _fields_ = [
        ("struct_size", ctypes.c_size_t),
        ("from_format", ctypes.c_char_p),
        ("source_name", ctypes.c_char_p),
        ("main_content", ctypes.c_int32),
        ("clean", ctypes.c_int32),
        ("timeout_ms", ctypes.c_uint64),
        ("cancel_token", ctypes.c_void_p),
    ]


class _CtypesCancelToken:
    """Cooperative cancellation token backed by native ``WeavonCancelToken`` handles."""

    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._cancelled = False
        self._handles: Dict[int, tuple] = {}

    def cancel(self) -> None:
        """Signals cancellation across every in-flight conversion sharing this token."""
        with self._lock:
            self._cancelled = True
            for lib, ptr in self._handles.values():
                lib.weavon_cancel_token_cancel(ptr)

    def is_cancelled(self) -> bool:
        """Returns ``True`` after ``cancel()`` has been called."""
        with self._lock:
            return self._cancelled

    def _c_handle(self, lib: ctypes.CDLL) -> Optional[int]:
        if not hasattr(lib, "weavon_cancel_token_new"):
            return None
        key = id(lib)
        with self._lock:
            entry = self._handles.get(key)
            if entry is not None:
                return entry[1]
            ptr = lib.weavon_cancel_token_new()
            if not ptr:
                return None
            if self._cancelled:
                lib.weavon_cancel_token_cancel(ptr)
            self._handles[key] = (lib, ptr)
            return ptr

    def __copy__(self) -> "_CtypesCancelToken":
        raise TypeError("_CtypesCancelToken cannot be copied.")

    def __deepcopy__(self, memo: Any) -> "_CtypesCancelToken":
        raise TypeError("_CtypesCancelToken cannot be deep-copied.")

    def __del__(self) -> None:
        lock = getattr(self, "_lock", None)
        handles = getattr(self, "_handles", None)
        if lock is None or not handles:
            return
        with lock:
            items = list(handles.values())
            handles.clear()
        for lib, ptr in items:
            try:
                lib.weavon_cancel_token_free(ptr)
            except Exception:
                pass


class _Result(ctypes.Structure):
    # ``data`` and ``error`` are ``c_void_p``, so ctypes keeps the raw
    # pointers for ``weavon_result_free`` and does not convert them.
    _fields_ = [
        ("status", ctypes.c_int32),
        ("data", ctypes.c_void_p),
        ("len", ctypes.c_size_t),
        ("error", ctypes.c_void_p),
    ]


def _library_name() -> str:
    system = platform.system()
    if system == "Darwin":
        return "libweavon_c.dylib"
    if system == "Windows":
        return "weavon_c.dll"
    return "libweavon_c.so"


def _not_found(detail: str) -> WeavonLibraryNotFoundError:
    name = _library_name()
    return WeavonLibraryNotFoundError(
        f"{detail}\n"
        f"Build the library with `cargo build -p weavon-c --release`. "
        f"The build writes target/release/{name}.\n"
        f"Then set WEAVON_LIB_PATH to that file, give lib_path to WeavonClient, "
        f"or put {name} next to the weavon package."
    )


def _load_library(lib_path: Union[str, "os.PathLike[str]", None]) -> tuple:
    """Loads the library from the first location that applies.

    The order is the ``lib_path`` argument, the ``WEAVON_LIB_PATH``
    environment variable, the package directory, and the system search path.
    A ``lib_path`` or ``WEAVON_LIB_PATH`` that is a directory names the
    directory of the library.
    """
    name = _library_name()
    explicit: List[tuple] = []
    if lib_path is not None:
        explicit.append(("lib_path", Path(lib_path)))
    env = os.environ.get("WEAVON_LIB_PATH")
    if env:
        explicit.append(("WEAVON_LIB_PATH", Path(env)))
    for label, path in explicit:
        if path.is_dir():
            path = path / name
        if not path.is_file():
            raise _not_found(f"{label} names {str(path)!r}, and that file does not exist.")
        try:
            resolved = str(path.resolve())
            return ctypes.CDLL(resolved), resolved
        except OSError as exc:
            raise _not_found(f"Could not load {str(path)!r} from {label}: {exc}") from exc

    adjacent = Path(__file__).resolve().parent / name
    if adjacent.is_file():
        resolved = str(adjacent)
        return ctypes.CDLL(resolved), resolved

    found = ctypes.util.find_library("weavon_c")
    for candidate in filter(None, (found, name)):
        try:
            return ctypes.CDLL(candidate), str(candidate)
        except OSError:
            continue
    raise _not_found(f"Could not find {name}.")


def _bind(lib: ctypes.CDLL) -> None:
    buf = ctypes.c_char_p  # A pointer to bytes. The length is a separate argument.
    text = ctypes.c_char_p
    size = ctypes.c_size_t
    i32 = ctypes.c_int32

    lib.weavon_version.argtypes = []
    lib.weavon_version.restype = ctypes.c_char_p
    signatures = {
        "weavon_convert": [buf, size, text, text, i32],
        "weavon_convert_with_options": [buf, size, text, text, i32, i32, i32, text],
        "weavon_diff": [buf, size, text, buf, size, text, text, text],
        "weavon_chunk": [buf, size, text, size, size, i32, i32],
        "weavon_lint": [buf, size, text, text],
    }
    for symbol, argtypes in signatures.items():
        function = getattr(lib, symbol)
        function.argtypes = argtypes
        function.restype = _Result
    for symbol in ("weavon_list_input_formats", "weavon_list_output_formats"):
        if hasattr(lib, symbol):
            function = getattr(lib, symbol)
            function.argtypes = [i32]
            function.restype = _Result
    if hasattr(lib, "weavon_cancel_token_new"):
        lib.weavon_cancel_token_new.argtypes = []
        lib.weavon_cancel_token_new.restype = ctypes.c_void_p
        lib.weavon_cancel_token_cancel.argtypes = [ctypes.c_void_p]
        lib.weavon_cancel_token_cancel.restype = None
        lib.weavon_cancel_token_is_cancelled.argtypes = [ctypes.c_void_p]
        lib.weavon_cancel_token_is_cancelled.restype = i32
        lib.weavon_cancel_token_free.argtypes = [ctypes.c_void_p]
        lib.weavon_cancel_token_free.restype = None
    if hasattr(lib, "weavon_convert_ex"):
        lib.weavon_convert_ex.argtypes = [buf, size, text, text, ctypes.POINTER(_ConvertOptions)]
        lib.weavon_convert_ex.restype = _Result
    document = ctypes.POINTER(_DocumentOptions)
    document_calls = {
        "weavon_inspect": [buf, size, document],
        "weavon_extract": [buf, size, text, size, i32, document],
        "weavon_check": [buf, size, document],
        "weavon_chunk_ex": [buf, size, size, size, document],
        "weavon_diff_ex": [buf, size, text, buf, size, text, text, text, ctypes.c_uint64, ctypes.c_void_p],
    }
    for symbol, argtypes in document_calls.items():
        if hasattr(lib, symbol):
            function = getattr(lib, symbol)
            function.argtypes = argtypes
            function.restype = _Result
    if hasattr(lib, "weavon_convert_with_reference_doc"):
        lib.weavon_convert_with_reference_doc.argtypes = [buf, size, text, text, ctypes.POINTER(_ConvertOptions), buf, size]
        lib.weavon_convert_with_reference_doc.restype = _Result
    lib.weavon_result_free.argtypes = [ctypes.POINTER(_Result)]
    lib.weavon_result_free.restype = None


def _source_bytes(source: Source, name: str = "source") -> bytes:
    if isinstance(source, str):
        try:
            return source.encode("utf-8")
        except UnicodeEncodeError as exc:
            raise WeavonUtf8Error(f"{name} is not valid UTF-8: {exc}", _ERR_UTF8) from exc
    if isinstance(source, (bytes, bytearray, memoryview)):
        return bytes(source)
    raise WeavonInvalidArgError(
        f"{name} must be str or bytes, not {type(source).__name__}.", _ERR_INVALID_ARG
    )


def _c_string(value: Optional[str], name: str) -> Optional[bytes]:
    """Encodes a text argument as a NUL-terminated C string.

    An embedded NUL character would cut the C string short, so it is an
    error.
    """
    if value is None:
        return None
    if not isinstance(value, str):
        raise WeavonInvalidArgError(
            f"{name} must be str or None, not {type(value).__name__}.", _ERR_INVALID_ARG
        )
    if "\x00" in value:
        raise WeavonInvalidArgError(f"{name} contains a NUL character.", _ERR_INVALID_ARG)
    try:
        return value.encode("utf-8")
    except UnicodeEncodeError as exc:
        raise WeavonUtf8Error(f"{name} is not valid UTF-8: {exc}", _ERR_UTF8) from exc


def _decode_text(data: bytes, what: str, alternative: str = "convert_bytes") -> str:
    try:
        return data.decode("utf-8")
    except UnicodeDecodeError as exc:
        raise WeavonInvalidArgError(
            f"The {what!r} output is binary. Use {alternative} for binary output.",
            _ERR_INVALID_ARG,
        ) from exc


def _decode_result(data: bytes, what: str) -> str:
    """Decodes the UTF-8 text that a C ABI function returns."""
    try:
        return data.decode("utf-8")
    except UnicodeDecodeError as exc:
        raise WeavonError(f"The {what} result is not valid UTF-8: {exc}", _ERR_UTF8) from exc


def _size(value: Any, name: str) -> int:
    """Checks a count argument: an ``int`` from 0 to the ``size_t`` maximum."""
    if isinstance(value, bool) or not isinstance(value, int):
        raise WeavonInvalidArgError(
            f"{name} must be int, not {type(value).__name__}.", _ERR_INVALID_ARG
        )
    if not 0 <= value <= _SIZE_MAX:
        raise WeavonInvalidArgError(
            f"{name} must be from 0 to {_SIZE_MAX}, not {value}.", _ERR_INVALID_ARG
        )
    return value


def _timeout_ms(value: Any) -> int:
    """Checks ``timeout_ms``: an ``int`` from 0 to ``_MAX_TIMEOUT_MS``."""
    if isinstance(value, bool) or not isinstance(value, int):
        raise WeavonInvalidArgError(
            f"timeout_ms must be int, not {type(value).__name__}.", _ERR_INVALID_ARG
        )
    if not 0 <= value <= _MAX_TIMEOUT_MS:
        raise WeavonInvalidArgError(
            f"timeout_ms must be from 0 to {_MAX_TIMEOUT_MS}, not {value}.", _ERR_INVALID_ARG
        )
    return value


class WeavonClient:
    """One loaded ``libweavon_c`` library.

    ``lib_path`` names the library file or its directory. With no
    ``lib_path``, the client uses ``WEAVON_LIB_PATH``, the package directory
    or the system search path.
    """

    def __init__(self, lib_path: Union[str, "os.PathLike[str]", None] = None) -> None:
        self._lib, self.library_path = _load_library(lib_path)
        _bind(self._lib)

    def _call(self, symbol: str, *args: Any) -> bytes:
        try:
            result = getattr(self._lib, symbol)(*args)
        except ctypes.ArgumentError as exc:
            raise WeavonInvalidArgError(
                f"An argument of {symbol} is not valid: {exc}", _ERR_INVALID_ARG
            ) from exc
        try:
            # Copy the bytes before weavon_result_free releases them. The
            # copy uses ``len``, so binary output with 0 bytes stays whole.
            status = result.status
            data = ctypes.string_at(result.data, result.len) if result.data and result.len else b""
            message = ctypes.string_at(result.error).decode("utf-8", "replace") if result.error else ""
        finally:
            self._lib.weavon_result_free(ctypes.byref(result))
        if status != _OK:
            raise _error(status, message or f"Weavon returned status {status}.")
        return data

    def _cancel_handle(self, cancel_token: Any) -> Optional[int]:
        if cancel_token is None:
            return None
        if cancel_token.is_cancelled():
            raise WeavonCancelledError("The conversion was cancelled.", _ERR_CANCELLED)
        get_handle = getattr(cancel_token, "_c_handle", None)
        return get_handle(self._lib) if callable(get_handle) else None

    def _require(self, symbol: str, what: str) -> None:
        if not hasattr(self._lib, symbol):
            raise WeavonInvalidArgError(
                f"libweavon_c 0.3.2 or newer is necessary for {what} ({symbol}).",
                _ERR_INVALID_ARG,
            )

    def _document_call(
        self,
        symbol: str,
        source: Source,
        *args: Any,
        from_format: Optional[str],
        source_name: Optional[str],
        main_content: bool,
        clean: bool,
        timeout_ms: int,
        cancel_token: Any,
    ) -> bytes:
        data = _source_bytes(source)
        options = _DocumentOptions(
            struct_size=ctypes.sizeof(_DocumentOptions),
            from_format=_c_string(from_format, "from_format"),
            source_name=_c_string(source_name, "source_name"),
            main_content=int(bool(main_content)),
            clean=int(bool(clean)),
            timeout_ms=_timeout_ms(timeout_ms),
            cancel_token=self._cancel_handle(cancel_token),
        )
        return self._call(symbol, data, len(data), *args, ctypes.byref(options))

    def version(self) -> str:
        """Returns the Weavon version, for example ``"0.3.0"``."""
        return self._lib.weavon_version().decode("utf-8")

    def input_formats(self, mode: CompatMode = CompatMode.NATIVE) -> List[str]:
        """Returns the supported input format names for ``mode``."""
        if not hasattr(self._lib, "weavon_list_input_formats"):
            raise WeavonInvalidArgError(
                "input_formats requires libweavon_c 0.3.0 or newer (weavon_list_input_formats).",
                _ERR_INVALID_ARG,
            )
        text = _decode_result(self._call("weavon_list_input_formats", int(mode)), "input_formats")
        return [line for line in text.split("\n") if line]

    def output_formats(self, mode: CompatMode = CompatMode.NATIVE) -> List[str]:
        """Returns the supported output format names for ``mode``."""
        if not hasattr(self._lib, "weavon_list_output_formats"):
            raise WeavonInvalidArgError(
                "output_formats requires libweavon_c 0.3.0 or newer (weavon_list_output_formats).",
                _ERR_INVALID_ARG,
            )
        text = _decode_result(self._call("weavon_list_output_formats", int(mode)), "output_formats")
        return [line for line in text.split("\n") if line]

    def convert_bytes(
        self,
        source: Source,
        to_format: str,
        from_format: Optional[str] = None,
        *,
        mode: CompatMode = CompatMode.NATIVE,
        main_content: bool = False,
        clean: bool = False,
        base_url: Optional[str] = None,
        standalone: bool = False,
        math: Optional[str] = None,
        toc: bool = False,
        timeout_ms: int = 0,
        cancel_token: Any = None,
        reference_doc: Optional[bytes] = None,
    ) -> bytes:
        """Converts a document and returns the output bytes.

        With no ``from_format``, native mode sniffs the input and compat mode
        uses ``markdown``. ``main_content``, ``clean`` and ``base_url`` have
        an effect only in native mode. Pass DOCX, ODT, or PPTX style data
        as bytes in ``reference_doc``.
        """
        data = _source_bytes(source)
        to_c = _c_string(to_format, "to_format")
        if to_c is None:
            raise WeavonInvalidArgError("to_format must not be None.", _ERR_INVALID_ARG)
        from_c = _c_string(from_format, "from_format")
        base_c = _c_string(base_url, "base_url")
        math_c = _c_string(math, "math")
        timeout_val = _timeout_ms(timeout_ms)
        mode_value = int(mode)
        c_token = self._cancel_handle(cancel_token)
        default_math = math is None or (mode == CompatMode.NATIVE and math == "mathml")
        needs_ex = bool(standalone) or bool(toc) or not default_math or timeout_val > 0 or c_token is not None
        if needs_ex or reference_doc is not None:
            if not hasattr(self._lib, "weavon_convert_ex"):
                raise WeavonInvalidArgError(
                    "standalone, toc, custom math, timeout_ms, and cancel_token require libweavon_c 0.3.0 or newer (weavon_convert_ex).",
                    _ERR_INVALID_ARG,
                )
            opts = _ConvertOptions(
                struct_size=ctypes.sizeof(_ConvertOptions),
                mode=mode_value,
                main_content=int(bool(main_content)),
                clean=int(bool(clean)),
                base_url=base_c,
                timeout_ms=timeout_val,
                cancel_token=c_token,
                standalone=int(bool(standalone)),
                math_method=math_c,
                table_of_contents=int(bool(toc)),
            )
            args = (data, len(data), from_c, to_c, ctypes.byref(opts))
            if reference_doc is not None:
                if not hasattr(self._lib, "weavon_convert_with_reference_doc"):
                    raise WeavonInvalidArgError(
                        "reference_doc requires libweavon_c 0.3.1 or newer.", _ERR_INVALID_ARG
                    )
                reference = _source_bytes(reference_doc, "reference_doc")
                return self._call("weavon_convert_with_reference_doc", *args, reference, len(reference))
            return self._call("weavon_convert_ex", *args)
        if main_content or clean or base_c is not None:
            return self._call(
                "weavon_convert_with_options",
                data, len(data), from_c, to_c, mode_value,
                int(bool(main_content)), int(bool(clean)), base_c,
            )
        return self._call("weavon_convert", data, len(data), from_c, to_c, mode_value)

    def convert(
        self,
        source: Source,
        to_format: str,
        from_format: Optional[str] = None,
        *,
        mode: CompatMode = CompatMode.NATIVE,
        main_content: bool = False,
        clean: bool = False,
        base_url: Optional[str] = None,
        standalone: bool = False,
        math: Optional[str] = None,
        toc: bool = False,
        timeout_ms: int = 0,
        cancel_token: Any = None,
    ) -> str:
        """Converts a document and returns the output text.

        Use ``convert_bytes`` for binary output, for example PDF or DOCX.
        """
        data = self.convert_bytes(
            source, to_format, from_format,
            mode=mode, main_content=main_content, clean=clean, base_url=base_url,
            standalone=standalone, math=math, toc=toc, timeout_ms=timeout_ms,
            cancel_token=cancel_token,
        )
        return _decode_text(data, to_format)

    def diff(
        self,
        old: Source,
        new: Source,
        to_format: str = "criticmarkup",
        *,
        old_format: Optional[str] = None,
        new_format: Optional[str] = None,
        author: Optional[str] = None,
        timeout_ms: int = 0,
        cancel_token: Any = None,
    ) -> Union[str, bytes]:
        """Compares two documents block by block and word by word.

        ``to_format`` is ``criticmarkup``, ``html``, ``markdown``, ``json``,
        ``docx`` or ``pdf``. A ``docx`` or ``pdf`` diff gives bytes. The
        other formats give text.
        """
        old_data = _source_bytes(old, "old")
        new_data = _source_bytes(new, "new")
        args = (
            old_data, len(old_data), _c_string(old_format, "old_format"),
            new_data, len(new_data), _c_string(new_format, "new_format"),
            _c_string(to_format, "to_format"), _c_string(author, "author"),
        )
        timeout = _timeout_ms(timeout_ms)
        handle = self._cancel_handle(cancel_token)
        if timeout == 0 and handle is None:
            data = self._call("weavon_diff", *args)
        else:
            self._require("weavon_diff_ex", "timeout_ms and cancel_token")
            data = self._call("weavon_diff_ex", *args, timeout, handle)
        if to_format.lower() in _BINARY_DIFF_FORMATS:
            return data
        return _decode_text(data, to_format, 'to_format="pdf" or "docx"')

    def chunk(
        self,
        source: Source,
        from_format: Optional[str] = None,
        *,
        max_tokens: int = 512,
        overlap_tokens: int = 64,
        main_content: bool = False,
        clean: bool = False,
        source_name: Optional[str] = None,
        timeout_ms: int = 0,
        cancel_token: Any = None,
    ) -> List[Dict[str, Any]]:
        """Splits a document into chunks for retrieval.

        Each chunk is a dict with ``index``, ``heading_path``, ``markdown``,
        ``token_estimate``, ``char_count``, ``block_start``, ``block_end``
        and ``metadata``. ``block_start`` and ``block_end`` count the
        top-level blocks from 0, so the address of the first block of a
        chunk is ``b{block_start + 1}``. ``source_name`` has the meaning of
        ``inspect``.
        """
        max_tokens = _size(max_tokens, "max_tokens")
        overlap_tokens = _size(overlap_tokens, "overlap_tokens")
        if source_name is None and timeout_ms == 0 and cancel_token is None:
            data = _source_bytes(source)
            raw = self._call(
                "weavon_chunk",
                data, len(data), _c_string(from_format, "from_format"),
                max_tokens, overlap_tokens, int(bool(main_content)), int(bool(clean)),
            )
        else:
            self._require("weavon_chunk_ex", "source_name, timeout_ms and cancel_token")
            raw = self._document_call(
                "weavon_chunk_ex", source, max_tokens, overlap_tokens,
                from_format=from_format, source_name=source_name, main_content=main_content,
                clean=clean, timeout_ms=timeout_ms, cancel_token=cancel_token,
            )
        text = _decode_result(raw, "chunk")
        return [json.loads(line) for line in text.split("\n") if line]

    def inspect(
        self,
        source: Source,
        from_format: Optional[str] = None,
        *,
        source_name: Optional[str] = None,
        main_content: bool = False,
        clean: bool = False,
        timeout_ms: int = 0,
        cancel_token: Any = None,
    ) -> Dict[str, Any]:
        """Returns the format, the metadata keys, the outline and the address
        of each top-level block.

        An address is ``SOURCE#bN``, where ``N`` counts the top-level blocks
        from 1, for example ``report.md#b2``. ``source_name`` is the SOURCE
        of the addresses and the revision, and its default is ``-``. With no
        ``from_format``, its extension and the bytes give the format. PDF,
        PPTX and XLSX documents have no addresses.
        """
        self._require("weavon_inspect", "inspect")
        raw = self._document_call(
            "weavon_inspect", source,
            from_format=from_format, source_name=source_name, main_content=main_content,
            clean=clean, timeout_ms=timeout_ms, cancel_token=cancel_token,
        )
        return json.loads(_decode_result(raw, "inspect"))

    def extract(
        self,
        source: Source,
        from_format: Optional[str] = None,
        *,
        address: Optional[str] = None,
        tokens: int = 4000,
        envelope: bool = False,
        source_name: Optional[str] = None,
        main_content: bool = False,
        clean: bool = False,
        timeout_ms: int = 0,
        cancel_token: Any = None,
    ) -> Dict[str, Any]:
        """Returns the text of the document, or of the block at ``address``,
        with at most ``tokens`` tokens.

        ``address`` is for example ``"b2"`` or ``"report.md#b2"``. The text
        of a text format is the source text. The text of another format is
        Markdown for a language model. With ``envelope``, the text is in an
        untrusted-content envelope that names the source and its SHA-256.
        The other arguments have the meaning of ``inspect``.
        """
        tokens = _size(tokens, "tokens")
        self._require("weavon_extract", "extract")
        raw = self._document_call(
            "weavon_extract", source, _c_string(address, "address"), tokens, int(bool(envelope)),
            from_format=from_format, source_name=source_name, main_content=main_content,
            clean=clean, timeout_ms=timeout_ms, cancel_token=cancel_token,
        )
        return json.loads(_decode_result(raw, "extract"))

    def check(
        self,
        source: Source,
        from_format: Optional[str] = None,
        *,
        source_name: Optional[str] = None,
        main_content: bool = False,
        clean: bool = False,
        timeout_ms: int = 0,
        cancel_token: Any = None,
    ) -> Dict[str, Any]:
        """Checks a document and returns each finding with the address of its
        block. The checks do not read linked files. The arguments have the
        meaning of ``inspect``.
        """
        self._require("weavon_check", "check")
        raw = self._document_call(
            "weavon_check", source,
            from_format=from_format, source_name=source_name, main_content=main_content,
            clean=clean, timeout_ms=timeout_ms, cancel_token=cancel_token,
        )
        return json.loads(_decode_result(raw, "check"))

    def lint(
        self,
        source: Source,
        from_format: Optional[str] = None,
        *,
        format: str = "json",
    ) -> Any:
        """Checks a document.

        ``format`` is ``json``, ``sarif`` (SARIF 2.1.0) or ``human``. The
        ``json`` and ``sarif`` formats give parsed JSON. The ``human``
        format gives text.
        """
        data = _source_bytes(source)
        text = _decode_result(
            self._call(
                "weavon_lint",
                data, len(data), _c_string(from_format, "from_format"), _c_string(format, "format"),
            ),
            "lint",
        )
        return text if format == "human" else json.loads(text)

    def parse(
        self,
        source: Source,
        from_format: Optional[str] = None,
        *,
        mode: CompatMode = CompatMode.NATIVE,
        main_content: bool = False,
        clean: bool = False,
        base_url: Optional[str] = None,
        standalone: bool = False,
        cancel_token: Any = None,
    ) -> Document:
        """Reads a document into a typed ``Document`` in the process."""
        raw = self.convert_bytes(
            source, "json", from_format,
            mode=mode, main_content=main_content, clean=clean, base_url=base_url,
            standalone=standalone, cancel_token=cancel_token,
        )
        return Document.from_json(raw)

    def render_bytes(
        self,
        doc: Document,
        to_format: str,
        *,
        mode: CompatMode = CompatMode.NATIVE,
        standalone: bool = False,
        math: Optional[str] = None,
        toc: bool = False,
        cancel_token: Any = None,
    ) -> bytes:
        """Writes a ``Document`` in a format and returns the output bytes."""
        if not isinstance(doc, Document):
            raise WeavonInvalidArgError(
                f"doc must be a Document, not {type(doc).__name__}.", _ERR_INVALID_ARG
            )
        return self.convert_bytes(
            doc.to_json(), to_format, "json",
            mode=mode, standalone=standalone, math=math, toc=toc,
            cancel_token=cancel_token,
        )

    def render(
        self,
        doc: Document,
        to_format: str,
        *,
        mode: CompatMode = CompatMode.NATIVE,
        standalone: bool = False,
        math: Optional[str] = None,
        toc: bool = False,
        cancel_token: Any = None,
    ) -> str:
        """Writes a ``Document`` in a format and returns the output text.

        Use ``render_bytes`` for binary output, for example PDF or DOCX.
        """
        return _decode_text(
            self.render_bytes(
                doc, to_format, mode=mode, standalone=standalone, math=math, toc=toc,
                cancel_token=cancel_token,
            ),
            to_format,
            "render_bytes",
        )


_default: Optional[WeavonClient] = None
_default_lock = threading.Lock()


def default_client() -> WeavonClient:
    """Returns the shared client of the module-level functions."""
    global _default
    with _default_lock:
        if _default is None:
            _default = WeavonClient()
        return _default
