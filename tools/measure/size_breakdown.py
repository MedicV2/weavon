#!/usr/bin/env python3
"""The bytes of each section of a weavon executable, and of each crate in its code.

    size_breakdown.py FILE [--map MAP] [--json]

FILE is a 64-bit Mach-O, ELF or PE executable, or a release archive (.tar.gz
or .zip) that holds one weavon or weavon.exe. The report puts each byte of the
file in one category. overhead is the headers and the alignment padding.

MAP is the linker map of the same build. The tool reads the maps of ld64 and
ld64.lld (-Wl,-map,MAP), and of GNU ld and ld.lld (-Wl,-Map=MAP). With MAP,
the report also gives the bytes of the code section for each crate. The crate
of a symbol is the crate in its mangled name. In a v0 name, it is the first
crate that is not core, alloc or std. So `core::ptr::drop_in_place::<T>`
counts for the crate of `T`, and a generic function of another crate counts
for that crate. A symbol with no crate in its name gets the
library of its object file. other is code with neither. unattributed is the
alignment padding between symbols, and bytes that have no symbol in the map.
When the code size in the map is not the code size of the executable, the map
is of a different build and the tool stops.

With an ld64 map, the report also gives the crates of each code, constant
and data section, and the largest symbols. Fat LTO puts the code of all
crates in one object file, so an anonymous constant or a function of the
machine outliner has no crate in its name or its object file. In an arm64
program, it gets the crate of most of the symbols that refer to it. These
are the code that branches to it or computes its address, and the pointers
of the chained fixups.

The tool reads the file headers itself, so it measures each release target
on any host. Exit code 2 is an input that the tool cannot read, or a map that
does not match the executable.
"""

from __future__ import annotations

import argparse
import bisect
import hashlib
import json
import re
import struct
import sys
import tarfile
import zipfile
from collections import Counter, defaultdict
from collections.abc import Callable, Iterator
from dataclasses import dataclass
from pathlib import Path
from typing import NamedTuple

CATEGORIES = ("text", "rodata", "data", "unwind", "linkedit", "debug", "overhead")
EXECUTABLES = ("weavon", "weavon.exe")
MAX_BYTES = 512 * 1024 * 1024
CODE_SECTION = {"mach-o": "__TEXT,__text", "elf": ".text", "pe": ".text"}
SYMBOL_ROWS = 50


class BreakdownError(ValueError):
    pass


@dataclass(frozen=True)
class Section:
    name: str
    category: str
    offset: int
    size: int


@dataclass(frozen=True)
class Executable:
    format: str
    arch: str
    sections: tuple[Section, ...]


@dataclass
class Piece:
    size: int
    symbol: str
    source: str
    section: str
    address: int = 0


@dataclass(frozen=True)
class LinkerMap:
    format: str
    code_bytes: int
    pieces: tuple[Piece, ...]
    sections: tuple[tuple[str, int, int], ...] = ()


def _unpack(layout: str, data: bytes, offset: int) -> tuple:
    try:
        return struct.unpack_from(layout, data, offset)
    except struct.error:
        raise BreakdownError(f"the file ends inside a header at byte {offset:,}") from None


def _name(raw: bytes) -> str:
    return raw.split(b"\0", 1)[0].decode("latin-1")


MACHO_ARCH = {0x0100000C: "arm64", 0x01000007: "x86_64"}
MACHO_ZEROFILL = {0x01, 0x0C, 0x12}
MACHO_CODE = 0x80000000 | 0x00000400
MACHO_UNWIND = {"__unwind_info", "__eh_frame", "__gcc_except_tab"}
LC_SEGMENT_64 = 0x19
LC_SYMTAB = 0x02
LC_DYSYMTAB = 0x0B
LC_DYLD_INFO = {0x22, 0x80000022}
DYLD_INFO_PARTS = ("rebase", "bind", "weak_bind", "lazy_bind", "exports")
LINKEDIT_DATA = {
    0x1D: "code_signature",
    0x1E: "segment_split_info",
    0x26: "function_starts",
    0x29: "data_in_code",
    0x2B: "dylib_code_sign_drs",
    0x2E: "linker_optimization_hint",
    0x80000033: "exports_trie",
    0x80000034: "chained_fixups",
}


def macho_category(segment: str, section: str, flags: int) -> str:
    if segment == "__DWARF":
        return "debug"
    if section in MACHO_UNWIND:
        return "unwind"
    if flags & MACHO_CODE:
        return "text"
    return "rodata" if segment == "__TEXT" else "data"


def parse_macho(data: bytes) -> Executable:
    _, cputype, _, _, ncmds, _, _, _ = _unpack("<8I", data, 0)
    sections: list[Section] = []

    def linkedit(part: str, offset: int, size: int) -> None:
        sections.append(Section(f"__LINKEDIT,{part}", "linkedit", offset, size))

    offset = 32
    for _ in range(ncmds):
        cmd, cmdsize = _unpack("<2I", data, offset)
        if cmdsize < 8:
            raise BreakdownError(f"a load command at byte {offset:,} has the size {cmdsize}")
        if cmd == LC_SEGMENT_64:
            (nsects,) = _unpack("<I", data, offset + 64)
            for index in range(nsects):
                at = offset + 72 + 80 * index
                sectname, segname, _, size, fileoff, _, _, _, flags = _unpack("<16s16sQQIIIII", data, at)
                if flags & 0xFF not in MACHO_ZEROFILL:
                    segment, section = _name(segname), _name(sectname)
                    sections.append(Section(f"{segment},{section}", macho_category(segment, section, flags), fileoff, size))
        elif cmd == LC_SYMTAB:
            symoff, nsyms, stroff, strsize = _unpack("<4I", data, offset + 8)
            linkedit("symbol_table", symoff, nsyms * 16)
            linkedit("string_table", stroff, strsize)
        elif cmd == LC_DYSYMTAB:
            indirectsymoff, nindirectsyms = _unpack("<2I", data, offset + 56)
            linkedit("indirect_symbols", indirectsymoff, nindirectsyms * 4)
        elif cmd in LC_DYLD_INFO:
            values = _unpack("<10I", data, offset + 8)
            for index, part in enumerate(DYLD_INFO_PARTS):
                linkedit(part, values[2 * index], values[2 * index + 1])
        elif cmd in LINKEDIT_DATA:
            dataoff, datasize = _unpack("<2I", data, offset + 8)
            linkedit(LINKEDIT_DATA[cmd], dataoff, datasize)
        offset += cmdsize
    return Executable("mach-o", MACHO_ARCH.get(cputype, f"cpu {cputype:#x}"), tuple(sections))


ELF_ARCH = {0x3E: "x86_64", 0xB7: "aarch64"}
SHT_NULL, SHT_NOBITS = 0, 8
ELF_LINK_TYPES = {2, 3, 4, 5, 6, 7, 9, 11, 19, 0x6FFFFFF6, 0x6FFFFFFD, 0x6FFFFFFE, 0x6FFFFFFF}
ELF_UNWIND = {".eh_frame", ".eh_frame_hdr", ".gcc_except_table"}
SHF_WRITE, SHF_ALLOC, SHF_EXECINSTR = 0x1, 0x2, 0x4


def elf_category(name: str, kind: int, flags: int) -> str:
    if name.startswith((".debug", ".zdebug")):
        return "debug"
    if name in ELF_UNWIND:
        return "unwind"
    if flags & SHF_EXECINSTR:
        return "text"
    if kind in ELF_LINK_TYPES or name == ".interp" or not flags & SHF_ALLOC:
        return "linkedit"
    return "data" if flags & SHF_WRITE else "rodata"


def parse_elf(data: bytes) -> Executable:
    if data[4:6] != b"\x02\x01":
        raise BreakdownError("only 64-bit little-endian ELF files are supported")
    (machine,) = _unpack("<H", data, 18)
    (shoff,) = _unpack("<Q", data, 0x28)
    shentsize, shnum, shstrndx = _unpack("<3H", data, 0x3A)
    if shnum == 0 or shstrndx >= shnum:
        raise BreakdownError("the ELF file has no section header table")
    headers = [_unpack("<IIQQQQIIQQ", data, shoff + i * shentsize) for i in range(shnum)]
    names_at = headers[shstrndx][4]
    sections = []
    for name_at, kind, flags, _, offset, size, *_ in headers:
        if kind in (SHT_NULL, SHT_NOBITS):
            continue
        name = _name(data[names_at + name_at : names_at + name_at + 256])
        sections.append(Section(name, elf_category(name, kind, flags), offset, size))
    return Executable("elf", ELF_ARCH.get(machine, f"machine {machine:#x}"), tuple(sections))


PE_ARCH = {0x8664: "x86_64", 0xAA64: "arm64"}
PE_UNWIND = {".pdata", ".xdata"}
SCN_CODE, SCN_EXECUTE, SCN_WRITE = 0x20, 0x20000000, 0x80000000
CERTIFICATE_DIRECTORY = 4


def pe_category(name: str, characteristics: int) -> str:
    if name.startswith(".debug"):
        return "debug"
    if name in PE_UNWIND:
        return "unwind"
    if name == ".reloc":
        return "linkedit"
    if characteristics & (SCN_CODE | SCN_EXECUTE):
        return "text"
    return "data" if characteristics & SCN_WRITE else "rodata"


def parse_pe(data: bytes) -> Executable:
    (pe_at,) = _unpack("<I", data, 0x3C)
    if data[pe_at : pe_at + 4] != b"PE\0\0":
        raise BreakdownError("the MZ file has no PE signature")
    machine, nsections, _, _, _, optional_size, _ = _unpack("<HHIIIHH", data, pe_at + 4)
    optional = pe_at + 24
    (magic,) = _unpack("<H", data, optional)
    count_at, directories = (optional + 108, optional + 112) if magic == 0x20B else (optional + 92, optional + 96)
    sections = []
    for index in range(nsections):
        raw, virtual, _, raw_size, raw_at, *_, characteristics = _unpack("<8sIIIIIIHHI", data, optional + optional_size + 40 * index)
        size = min(virtual, raw_size) if virtual else raw_size
        name = _name(raw)
        sections.append(Section(name, pe_category(name, characteristics), raw_at, size))
    (count,) = _unpack("<I", data, count_at)
    if count > CERTIFICATE_DIRECTORY:
        at, size = _unpack("<2I", data, directories + 8 * CERTIFICATE_DIRECTORY)
        sections.append(Section("certificate", "linkedit", at, size))
    return Executable("pe", PE_ARCH.get(machine, f"machine {machine:#x}"), tuple(sections))


def parse_executable(data: bytes) -> Executable:
    if data[:4] == b"\xcf\xfa\xed\xfe":
        executable = parse_macho(data)
    elif data[:4] in (b"\xca\xfe\xba\xbe", b"\xca\xfe\xba\xbf"):
        raise BreakdownError("a universal Mach-O file holds more than one architecture. Extract one with lipo -thin ARCH")
    elif data[:4] == b"\x7fELF":
        executable = parse_elf(data)
    elif data[:2] == b"MZ":
        executable = parse_pe(data)
    else:
        raise BreakdownError("the file is not a 64-bit Mach-O, ELF or PE executable")
    placed = sorted((s for s in executable.sections if s.size), key=lambda s: (s.offset, s.name))
    end, previous = 0, None
    for section in placed:
        if section.offset + section.size > len(data):
            raise BreakdownError(f"{section.name} ends at byte {section.offset + section.size:,}, after the end of the file ({len(data):,} B)")
        if previous is not None and section.offset < end:
            raise BreakdownError(f"{section.name} overlaps {previous.name}")
        end, previous = section.offset + section.size, section
    return Executable(executable.format, executable.arch, tuple(placed))


def category_bytes(executable: Executable, file_bytes: int) -> dict[str, int]:
    totals = dict.fromkeys(CATEGORIES, 0)
    for section in executable.sections:
        totals[section.category] += section.size
    totals["overhead"] = file_bytes - sum(totals.values())
    return totals


def _one(found: list[str], archive: Path) -> str:
    if len(found) != 1:
        raise BreakdownError(f"{archive.name} holds {len(found)} files named {' or '.join(EXECUTABLES)}, not 1")
    return found[0]


def _capped(data: bytes, label: str) -> bytes:
    if len(data) > MAX_BYTES:
        raise BreakdownError(f"{label} is larger than {MAX_BYTES:,} B")
    return data


def read_executable(path: Path) -> tuple[str, bytes]:
    if path.name.endswith((".tar.gz", ".tgz")):
        with tarfile.open(path, "r:gz") as archive:
            members = {m.name: m for m in archive.getmembers() if m.isfile() and Path(m.name).name in EXECUTABLES}
            name = _one(sorted(members), path)
            label = f"{path.name}!{name}"
            return label, _capped(archive.extractfile(members[name]).read(MAX_BYTES + 1), label)
    if path.name.endswith(".zip"):
        with zipfile.ZipFile(path) as archive:
            names = [i.filename for i in archive.infolist() if not i.is_dir() and Path(i.filename).name in EXECUTABLES]
            name = _one(sorted(names), path)
            label = f"{path.name}!{name}"
            with archive.open(name) as member:
                return label, _capped(member.read(MAX_BYTES + 1), label)
    if path.stat().st_size > MAX_BYTES:
        raise BreakdownError(f"{path.name} is larger than {MAX_BYTES:,} B")
    return path.name, path.read_bytes()


MANGLED_IN_SECTION = re.compile(r"(_ZN|_R)\S*$")


def _section_symbol(section: str) -> str:
    found = MANGLED_IN_SECTION.search(section)
    return found.group(0) if found else ""


LD64_PARTS = {"# Object files:": "objects", "# Sections:": "sections", "# Symbols:": "symbols", "# Dead Stripped Symbols:": "dead"}
LD64_OBJECT = re.compile(r"^\[\s*(\d+)\]\s+(.*)$")
LD64_SECTION = re.compile(r"^0x([0-9A-Fa-f]+)\s+0x([0-9A-Fa-f]+)\s+(\S+)\s+(\S+)$")
LD64_SYMBOL = re.compile(r"^0x([0-9A-Fa-f]+)\s+0x([0-9A-Fa-f]+)\s+\[\s*(\d+)\]\s+(.*)$")


def parse_ld64_map(lines: list[str]) -> LinkerMap:
    part, objects, sections, seen, pieces = "", {}, [], set(), []
    for line in lines:
        if line in LD64_PARTS:
            part = LD64_PARTS[line]
        elif part == "objects" and (found := LD64_OBJECT.match(line)):
            objects[found.group(1)] = found.group(2)
        elif part == "sections" and (found := LD64_SECTION.match(line)):
            sections.append((f"{found.group(3)},{found.group(4)}", int(found.group(1), 16), int(found.group(2), 16)))
        elif part == "symbols" and (found := LD64_SYMBOL.match(line)):
            address, size = int(found.group(1), 16), int(found.group(2), 16)
            section = next((name for name, start, length in sections if start <= address < start + length), None)
            if section and size and address not in seen:
                seen.add(address)
                pieces.append(Piece(size, found.group(4), objects.get(found.group(3), ""), section, address))
    code = next((length for name, _, length in sections if name == CODE_SECTION["mach-o"]), None)
    if code is None:
        raise BreakdownError("the linker map has no __TEXT,__text section")
    return LinkerMap("ld64", code, tuple(pieces), tuple(sections))


LLD_INPUT = re.compile(r"^(.*):\((.*)\)$")


def parse_lld_map(lines: list[str], header: int) -> LinkerMap:
    columns = lines[header].split()
    numbers, size_at = columns.index("Out"), columns.index("Size")
    in_at, symbol_at = lines[header].index(" In ") + 1, lines[header].index("Symbol")
    output, code, current, pieces = "", None, None, []
    for line in lines[header + 1 :]:
        fields = line.split(maxsplit=numbers)
        if len(fields) <= numbers:
            continue
        try:
            size = int(fields[size_at], 16)
        except ValueError:
            continue
        name = fields[numbers]
        at = len(line) - len(name)
        if at < in_at:
            output, current = name, None
            if name == ".text":
                code = size
        elif at < symbol_at:
            current = None
            if output == ".text":
                found = LLD_INPUT.match(name)
                source, section = (found.group(1), found.group(2)) if found else (name, "")
                current = Piece(size, _section_symbol(section), source, ".text")
                pieces.append(current)
        elif current is not None and not current.symbol:
            current.symbol = name
    if code is None:
        raise BreakdownError("the linker map has no .text output section")
    return LinkerMap("lld", code, tuple(pieces))


GNU_OUTPUT = re.compile(r"^(\.\S+)(?:\s+0x([0-9a-fA-F]+)\s+0x([0-9a-fA-F]+))?")
GNU_INPUT = re.compile(r"^ (\.\S+)(?:\s+0x([0-9a-fA-F]+)\s+0x([0-9a-fA-F]+)\s+(.*))?$")
GNU_PLACED = re.compile(r"^\s+0x([0-9a-fA-F]+)\s+0x([0-9a-fA-F]+)(?:\s+(.*))?$")
GNU_SYMBOL = re.compile(r"^\s+0x[0-9a-fA-F]+\s+(\S.*)$")


def parse_gnu_map(lines: list[str], start: int) -> LinkerMap:
    output, code, current, pending, pieces = "", None, None, None, []

    def place(kind: str, name: str, size: int, source: str) -> None:
        nonlocal code, current
        if kind == "output":
            if name == ".text":
                code = size
        elif output == ".text":
            current = Piece(size, _section_symbol(name), source.strip(), ".text")
            pieces.append(current)

    for line in lines[start:]:
        if pending and (found := GNU_PLACED.match(line)):
            place(*pending, int(found.group(2), 16), found.group(3) or "")
            pending = None
        elif found := GNU_OUTPUT.match(line):
            output, current, pending = found.group(1), None, None
            if found.group(3):
                place("output", output, int(found.group(3), 16), "")
            else:
                pending = ("output", output)
        elif found := GNU_INPUT.match(line):
            current = None
            if found.group(3):
                place("input", found.group(1), int(found.group(3), 16), found.group(4))
            else:
                pending = ("input", found.group(1))
        elif current is not None and not current.symbol and (found := GNU_SYMBOL.match(line)):
            current.symbol = found.group(1).strip()
    if code is None:
        raise BreakdownError("the linker map has no .text output section")
    return LinkerMap("gnu-ld", code, tuple(pieces))


def parse_map(text: str) -> LinkerMap:
    lines = [line.rstrip() for line in text.splitlines()]
    if lines and lines[0].startswith("# Path:"):
        return parse_ld64_map(lines)
    for index, line in enumerate(lines):
        if line.split()[:1] in (["VMA"], ["Address"]) and "Out" in line.split():
            return parse_lld_map(lines, index)
        if line.startswith("Linker script and memory map"):
            return parse_gnu_map(lines, index + 1)
    raise BreakdownError("the linker map is not an ld64, ld.lld or GNU ld map")


LEGACY_ROOT = re.compile(r"ZN(\d+)")
V0_SYMBOL = re.compile(r"R\d*[CNMXYIB]")
V0_ROOT = re.compile(r"C(?:s[0-9A-Za-z]*_)?(\d+)")
STANDARD_CRATES = frozenset({"core", "alloc", "std"})
GENERIC_PATH = re.compile(r"([a-z_][a-z0-9_]*)\.\.")
DEMANGLED_PATH = re.compile(r"([A-Za-z_][A-Za-z0-9_]*)::")
RLIB = re.compile(r"lib([A-Za-z0-9_]+)-[0-9a-f]+\.rlib")
BUILD_OUT = re.compile(r"[/\\]build[/\\]([A-Za-z0-9_-]+?)-[0-9a-f]{16}[/\\]out[/\\]")
STATIC_LIB = re.compile(r"lib([A-Za-z0-9_-]+)\.a\(")


def rust_crate(symbol: str) -> str:
    name = symbol.lstrip("_")
    if found := LEGACY_ROOT.match(name):
        root = name[found.end() : found.end() + int(found.group(1))]
        if "$LT$" in root:
            inner = GENERIC_PATH.search(root)
            return inner.group(1) if inner else ""
        return root
    if V0_SYMBOL.match(name):
        crates = []
        for found in V0_ROOT.finditer(name):
            start = found.end() + name.startswith("_", found.end())
            crates.append(name[start : start + int(found.group(1))])
        return next((crate for crate in crates if crate not in STANDARD_CRATES), crates[0] if crates else "")
    if found := DEMANGLED_PATH.search(symbol):
        return found.group(1)
    return ""


def source_crate(source: str) -> str:
    for pattern in (RLIB, BUILD_OUT, STATIC_LIB):
        if found := pattern.search(source):
            return found.group(1).replace("-", "_")
    return ""


def _signed(value: int, bits: int) -> int:
    return value - (1 << bits) if value >> (bits - 1) else value


ADRP = (0x9F000000, 0x90000000)
ADR = (0x9F000000, 0x10000000)
BRANCH = (0x7C000000, 0x14000000)
LOAD_LITERAL = (0x3B000000, 0x18000000)
ADD_IMMEDIATE = (0xFF800000, 0x91000000)
LOAD_STORE = (0x3B000000, 0x39000000)
LOAD_STORE_PAIR = (0x3B800000, 0x29000000)


def _is(word: int, form: tuple[int, int]) -> bool:
    return word & form[0] == form[1]


def referenced_addresses(code: bytes, code_address: int) -> Iterator[int]:
    """ADRP puts the address of a page in a register, and a later ADD, LDR, STR, LDP or STP
    with that register adds its offset. ADR, a literal LDR, B and BL give the address directly.
    """
    pages: dict[int, int] = {}
    for index, (word,) in enumerate(struct.iter_unpack("<I", code[: len(code) & ~3])):
        pc = code_address + 4 * index
        if _is(word, ADRP):
            pages[word & 31] = (pc & ~0xFFF) + (_signed(word >> 29 & 3 | word >> 3 & 0x1FFFFC, 21) << 12)
            continue
        if _is(word, ADR):
            yield pc + _signed(word >> 29 & 3 | word >> 3 & 0x1FFFFC, 21)
        elif _is(word, BRANCH):
            yield pc + 4 * _signed(word & 0x3FFFFFF, 26)
        elif _is(word, LOAD_LITERAL):
            yield pc + 4 * _signed(word >> 5 & 0x7FFFF, 19)
        elif (page := pages.get(word >> 5 & 31)) is not None:
            if _is(word, ADD_IMMEDIATE):
                yield page + ((word >> 10 & 0xFFF) << (12 if word >> 22 & 1 else 0))
            elif _is(word, LOAD_STORE):
                yield page + ((word >> 10 & 0xFFF) << (4 if word >> 26 & 1 and word >> 23 & 1 else word >> 30))
            elif _is(word, LOAD_STORE_PAIR):
                yield page + (_signed(word >> 15 & 0x7F, 7) << (2 + (word >> 30 if word >> 26 & 1 else word >> 31)))
        pages.pop(word & 31, None)


CHAINED_POINTER_FORMATS = {2: False, 6: True}


class Pointer(NamedTuple):
    place: int
    target: int


def chained_pointers(executable: Executable, data: bytes, base: int, file_offset: Callable[[int], int | None]) -> Iterator[Pointer]:
    fixups = next((s for s in executable.sections if s.name == "__LINKEDIT,chained_fixups"), None)
    if fixups is None:
        return
    (starts,) = _unpack("<I", data, fixups.offset + 4)
    image = fixups.offset + starts
    (count,) = _unpack("<I", data, image)
    for index in range(count):
        (at,) = _unpack("<I", data, image + 4 + 4 * index)
        if not at:
            continue
        _, page_size, pointer_format, segment, _, pages = _unpack("<IHHQIH", data, image + at)
        if pointer_format not in CHAINED_POINTER_FORMATS:
            continue
        for page in range(pages):
            (start,) = _unpack("<H", data, image + at + 22 + 2 * page)
            place = base + segment + page * page_size + start
            while start != 0xFFFF and (offset := file_offset(place)) is not None:
                (value,) = _unpack("<Q", data, offset)
                if not value >> 63:
                    yield Pointer(place, (value & 0xFFFFFFFFF) + (base if CHAINED_POINTER_FORMATS[pointer_format] else 0))
                if not value >> 51 & 0xFFF:
                    break
                place += 4 * (value >> 51 & 0xFFF)


def arm64_piece_references(linker_map: LinkerMap, executable: Executable, data: bytes) -> dict[int, set[int]]:
    pieces = linker_map.pieces
    order = sorted(range(len(pieces)), key=lambda i: pieces[i].address)
    starts = [pieces[i].address for i in order]
    offsets = {s.name: s.offset for s in executable.sections}
    places = sorted((start, length, offsets[name]) for name, start, length in linker_map.sections if name in offsets)
    place_starts = [start for start, _, _ in places]

    def piece_at(address: int) -> int | None:
        found = bisect.bisect_right(starts, address) - 1
        if found >= 0 and address < starts[found] + pieces[order[found]].size:
            return order[found]
        return None

    def file_offset(address: int) -> int | None:
        found = bisect.bisect_right(place_starts, address) - 1
        if found >= 0 and address < places[found][0] + places[found][1]:
            return places[found][2] + address - places[found][0]
        return None

    edges: dict[int, set[int]] = defaultdict(set)

    def link(source: int | None, address: int) -> None:
        target = piece_at(address)
        if source is not None and target is not None and target != source:
            edges[source].add(target)

    code = CODE_SECTION["mach-o"]
    for index, piece in enumerate(pieces):
        if piece.section == code and (at := file_offset(piece.address)) is not None:
            for address in referenced_addresses(data[at : at + piece.size], piece.address):
                link(index, address)
    base = next(start for name, start, _ in linker_map.sections if name == code) - offsets[code]
    for place, address in chained_pointers(executable, data, base, file_offset):
        link(piece_at(place), address)
    return edges


class PieceCrates(NamedTuple):
    crates: list[str]
    via: list[int | None]


def piece_crates(linker_map: LinkerMap, executable: Executable, data: bytes) -> PieceCrates:
    crates = [rust_crate(p.symbol) or source_crate(p.source) for p in linker_map.pieces]
    via: list[int | None] = [None] * len(crates)
    if linker_map.format == "ld64" and executable.arch == "arm64":
        edges = arm64_piece_references(linker_map, executable, data)
        frontier = [index for index, crate in enumerate(crates) if crate]
        while frontier:
            votes: dict[int, Counter[str]] = defaultdict(Counter)
            voters: dict[tuple[int, str], int] = {}
            for source in frontier:
                for target in edges.get(source, ()):
                    if not crates[target]:
                        votes[target][crates[source]] += 1
                        voters.setdefault((target, crates[source]), source)
            frontier = []
            for target, count in votes.items():
                crates[target] = min(count, key=lambda crate: (-count[crate], crate))
                via[target] = voters[(target, crates[target])]
                frontier.append(target)
    return PieceCrates([crate or "other" for crate in crates], via)


def crate_bytes(linker_map: LinkerMap, crates: list[str], section: str) -> dict[str, int]:
    totals: dict[str, int] = defaultdict(int)
    for piece, crate in zip(linker_map.pieces, crates):
        if piece.section == section:
            totals[crate] += piece.size
    return dict(sorted(totals.items(), key=lambda item: (-item[1], item[0])))


def build_report(label: str, data: bytes, map_text: str | None = None) -> dict:
    executable = parse_executable(data)
    report = {
        "input": label,
        "sha256": hashlib.sha256(data).hexdigest(),
        "format": executable.format,
        "arch": executable.arch,
        "file_bytes": len(data),
        "categories": category_bytes(executable, len(data)),
        "sections": [{"name": s.name, "category": s.category, "bytes": s.size} for s in executable.sections],
    }
    if map_text is not None:
        linker_map = parse_map(map_text)
        code_name = CODE_SECTION[executable.format]
        code = sum(s.size for s in executable.sections if s.name == code_name)
        if linker_map.code_bytes != code:
            raise BreakdownError(
                f"the map gives {code_name} {linker_map.code_bytes:,} B and the executable has {code:,} B. "
                "The map is of a different build"
            )
        crates, via = piece_crates(linker_map, executable, data)
        code_crates = crate_bytes(linker_map, crates, code_name)
        report["map"] = {
            "format": linker_map.format,
            "code_bytes": code,
            "crates": code_crates,
            "unattributed": code - sum(code_crates.values()),
        }
        if linker_map.sections:
            report["map"] |= section_report(linker_map, executable, crates, via)
    return report


def section_report(linker_map: LinkerMap, executable: Executable, crates: list[str], via: list[int | None]) -> dict:
    sizes = {s.name: s.size for s in executable.sections if s.category in ("text", "rodata", "data")}
    sections = {}
    for name, _, _ in linker_map.sections:
        if name in sizes:
            totals = crate_bytes(linker_map, crates, name)
            sections[name] = {"bytes": sizes[name], "crates": totals, "unattributed": sizes[name] - sum(totals.values())}
    pieces = linker_map.pieces
    largest = sorted((i for i, p in enumerate(pieces) if p.section in sections), key=lambda i: (-pieces[i].size, pieces[i].address))
    symbols = [
        {"symbol": pieces[i].symbol, "section": pieces[i].section, "bytes": pieces[i].size, "crate": crates[i],
         "via": "" if via[i] is None else pieces[via[i]].symbol}
        for i in largest[:SYMBOL_ROWS]
    ]
    return {"sections": sections, "symbols": symbols}


def share(part: int, whole: int) -> str:
    return f"{100 * part / whole if whole else 0:.2f}%"


def render(report: dict) -> str:
    total = report["file_bytes"]
    lines = [
        report["input"],
        f"{report['format']} {report['arch']}, {total:,} B, sha256 {report['sha256']}",
        "",
        f"{'category':<12}{'bytes':>14}{'share':>9}",
    ]
    for category, size in report["categories"].items():
        lines.append(f"{category:<12}{size:>14,}{share(size, total):>9}")
    lines += ["", f"{'section':<36}{'category':<10}{'bytes':>14}"]
    lines += [f"{s['name']:<36}{s['category']:<10}{s['bytes']:>14,}" for s in report["sections"]]
    if "map" in report and "sections" in report["map"]:
        lines += ["", *render_sections(report["map"])]
    elif "map" in report:
        code = report["map"]["code_bytes"]
        rows = [*report["map"]["crates"].items(), ("unattributed", report["map"]["unattributed"])]
        lines += ["", f"{'crate (' + report['map']['format'] + ' map)':<36}{'bytes':>14}{'of code':>9}"]
        lines += [f"{crate:<36}{size:>14,}{share(size, code):>9}" for crate, size in rows]
    return "\n".join(lines)


def render_sections(linker_map: dict) -> list[str]:
    sections = linker_map["sections"]
    totals: Counter[str] = Counter()
    for section in sections.values():
        totals.update(section["crates"])
        totals["unattributed"] += section["unattributed"]
    short = Counter(name.split(",")[1] for name in sections)
    headers = [name if short[name.split(",")[1]] > 1 else name.split(",")[1] for name in sections]
    widths = [max(14, len(header) + 2) for header in headers]
    lines = [f"{'crate (' + linker_map['format'] + ' map)':<36}" + "".join(f"{h:>{w}}" for h, w in zip(headers, widths)) + f"{'total':>14}"]
    for crate, total in sorted(totals.items(), key=lambda item: (-item[1], item[0])):
        cells = (s["unattributed"] if crate == "unattributed" else s["crates"].get(crate, 0) for s in sections.values())
        lines.append(f"{crate:<36}" + "".join(f"{cell:>{w},}" for cell, w in zip(cells, widths)) + f"{total:>14,}")
    lines += ["", f"{'bytes':>10}  {'section':<22}{'crate':<28}symbol"]
    lines += [f"{s['bytes']:>10,}  {s['section']:<22}{s['crate']:<28}{s['symbol']}" + (f" (via {s['via']})" if s["via"] else "")
              for s in linker_map["symbols"]]
    return lines


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("file", type=Path, help="Executable, or release archive that holds weavon or weavon.exe")
    parser.add_argument("--map", type=Path, help="Linker map of the same build")
    parser.add_argument("--json", action="store_true", help="Write JSON")
    args = parser.parse_args(argv)
    try:
        label, data = read_executable(args.file)
        map_text = args.map.read_text(encoding="utf-8", errors="replace") if args.map else None
        report = build_report(label, data, map_text)
    except (OSError, BreakdownError, tarfile.TarError, zipfile.BadZipFile) as error:
        print(f"error: {error}", file=sys.stderr)
        return 2
    print(json.dumps(report, indent=2) if args.json else render(report))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
