import io
import json
import struct
import subprocess
import sys
import tarfile
import tempfile
import unittest
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
TOOL = ROOT / "tools/measure/size_breakdown.py"

CODE = 0x80000400
ZEROFILL = 0x1


def macho(segments: dict, commands: list[bytes], size: int, cpu: int = 0x0100000C) -> bytes:
    body = b""
    for segment, sections in segments.items():
        table = b"".join(
            struct.pack("<16s16sQQIIIIIIII", name.encode(), segment.encode(), 0, length, offset, 0, 0, 0, flags, 0, 0, 0)
            for name, offset, length, flags in sections
        )
        body += struct.pack("<II16sQQQQiiII", 0x19, 72 + len(table), segment.encode(), 0, 0, 0, 0, 7, 5, len(sections), 0) + table
    body += b"".join(commands)
    head = struct.pack("<8I", 0xFEEDFACF, cpu, 0, 2, len(segments) + len(commands), len(body), 0, 0) + body
    return head + bytes(size - len(head))


def symtab(symoff: int, nsyms: int, stroff: int, strsize: int) -> bytes:
    return struct.pack("<6I", 0x2, 24, symoff, nsyms, stroff, strsize)


def linkedit(cmd: int, offset: int, size: int) -> bytes:
    return struct.pack("<4I", cmd, 16, offset, size)


MACHO = macho(
    {
        "__TEXT": [("__text", 0x1000, 1000, CODE), ("__const", 0x2000, 300, 0), ("__unwind_info", 0x2200, 50, 0)],
        "__DATA": [("__data", 0x3000, 200, 0), ("__bss", 0, 999, ZEROFILL)],
    },
    [symtab(0x3800, 4, 0x3840, 40), linkedit(0x1D, 0x4000, 256)],
    0x4100,
)


def elf(sections: list[tuple[str, int, int, int]], machine: int = 0xB7) -> bytes:
    names = b"\0" + b"".join(name.encode() + b"\0" for name, *_ in sections) + b".shstrtab\0"
    data = bytearray(0x100)
    headers = [bytes(64)]
    name_at = 1
    for name, kind, flags, size in sections:
        offset = len(data)
        data += bytes(size if kind != 8 else 0) + bytes(-(len(data) + size) % 16 if kind != 8 else 0)
        headers.append(struct.pack("<IIQQQQIIQQ", name_at, kind, flags, 0, offset, size, 0, 0, 16, 0))
        name_at += len(name) + 1
    headers.append(struct.pack("<IIQQQQIIQQ", name_at, 3, 0, 0, len(data), len(names), 0, 0, 1, 0))
    data += names
    shoff = len(data)
    data += b"".join(headers)
    ident = b"\x7fELF\x02\x01\x01" + bytes(9)
    data[:64] = ident + struct.pack("<HHIQQQIHHHHHH", 3, machine, 1, 0, 0, shoff, 0, 64, 56, 0, 64, len(headers), len(headers) - 1)
    return bytes(data)


ELF = elf([
    (".text", 1, 0x6, 1000),
    (".rodata", 1, 0x2, 300),
    (".eh_frame", 1, 0x2, 50),
    (".dynsym", 11, 0x2, 48),
    (".data", 1, 0x3, 200),
    (".bss", 8, 0x3, 999),
    (".symtab", 2, 0, 64),
    (".strtab", 3, 0, 40),
    (".debug_info", 1, 0, 500),
])


def pe(sections: list[tuple[str, int, int, int]], certificate: tuple[int, int] = (0, 0)) -> bytes:
    raw_at, raw = 0x400, b""
    table = b""
    for name, virtual, raw_size, characteristics in sections:
        table += struct.pack("<8sIIIIIIHHI", name.encode(), virtual, 0x1000, raw_size, raw_at + len(raw), 0, 0, 0, 0, characteristics)
        raw += bytes(raw_size)
    optional = bytearray(240)
    optional[0:2] = struct.pack("<H", 0x20B)
    optional[108:112] = struct.pack("<I", 16)
    optional[112 + 8 * 4 : 112 + 8 * 5] = struct.pack("<II", *certificate)
    head = bytearray(0x40)
    head[0:2] = b"MZ"
    head[0x3C:0x40] = struct.pack("<I", 0x40)
    head += b"PE\0\0" + struct.pack("<HHIIIHH", 0x8664, len(sections), 0, 0, 0, len(optional), 0x22) + optional + table
    data = bytes(head) + bytes(raw_at - len(head)) + raw
    return data + bytes(certificate[1])


PE = pe(
    [
        (".text", 1000, 1024, 0x60000020),
        (".rdata", 300, 512, 0x40000040),
        (".data", 200, 512, 0xC0000040),
        (".pdata", 50, 512, 0x40000040),
        (".reloc", 20, 512, 0x42000040),
    ],
    certificate=(0x400 + 1024 + 4 * 512, 64),
)


def legacy(*parts: str) -> str:
    return "_ZN" + "".join(f"{len(p)}{p}" for p in parts) + "17h0123456789abcdefE"


LD64_MAP = f"""# Path: weavon
# Arch: arm64
# Object files:
[  0] linker synthesized
[  1] /t/weavon.weavon.0-cgu.0.rcgu.o
[  2] /t/dist/build/mlua-sys-0123456789abcdef/out/lua-build/liblua5.4.a(lapi.o)
# Sections:
# Address\tSize    \tSegment\tSection
0x100001000\t0x000003E8\t__TEXT\t__text
0x1000013E8\t0x00000100\t__TEXT\t__const
# Symbols:
# Address\tSize    \tFile  Name
0x100001000\t0x00000190\t[  1] _{legacy("weavon_core", "parse")}
0x100001000\t0x00000190\t[  1] _{legacy("weavon_core", "alias")}
0x100001190\t0x0000012C\t[  1] __RNvNtCs1234_4core3fmt5write
0x1000012BC\t0x000000C8\t[  2] _lua_pushnil
0x1000013E8\t0x00000100\t[  1] _{legacy("weavon", "TABLE")}
# Dead Stripped Symbols:
<<dead>> \t0x00000020\t[  1] _{legacy("core", "dead")}
"""


def lld_row(address: int, size: int, level: int, name: str) -> str:
    return f"{address:16x} {address:16x} {size:8x} {16:5x} " + " " * (8 * level) + name


def lld_map(text_bytes: int) -> str:
    walk = legacy("weavon_ast", "walk")
    return "\n".join([
        f"{'VMA':>16} {'LMA':>16} {'Size':>8} {'Align':>5} Out     In      Symbol",
        lld_row(0x200000, 0x100, 0, ".rodata"),
        lld_row(0x200000, 0x100, 1, "/t/x.o:(.rodata)"),
        lld_row(0x201000, text_bytes, 0, ".text"),
        lld_row(0x201000, 400, 1, f"/t/weavon.weavon.0-cgu.0.rcgu.o:(.text.{walk})"),
        lld_row(0x201000, 0, 2, walk),
        lld_row(0x201190, 300, 1, "/t/libstd-0123abcd.rlib(std.o):(.text.unlikely.)"),
        lld_row(0x201190, 0, 2, "rust_begin_unwind"),
        lld_row(0x2012BC, 200, 1, "/t/build/mlua-sys-0123456789abcdef/out/liblua.a(lapi.o):(.text)"),
        lld_row(0x2012BC, 0, 2, "lua_pushnil"),
        lld_row(0x202000, 0x10, 0, ".data"),
        lld_row(0x202000, 0x10, 1, "/t/x.o:(.data)"),
    ]) + "\n"


GNU_MAP = f"""Archive member included to satisfy reference by file (symbol)

Linker script and memory map

LOAD /t/crt1.o
                0x0000000000400000                PROVIDE (__executable_start = SEGMENT_START ("text-segment", 0x400000))

.rodata         0x0000000000400800      0x100
 *(.rodata .rodata.*)
 .rodata        0x0000000000400800      0x100 /t/x.o

.text           0x0000000000401000      0x3e8
 *(.text.unlikely .text.*_unlikely .text.unlikely.*)
 .text.{legacy("weavon_layout", "run")}
                0x0000000000401000      0x190 /t/weavon.o
                0x0000000000401000                {legacy("weavon_layout", "run")}
 .text          0x0000000000401190      0x12c /t/liballoc-0123abcd.rlib(alloc.o)
                0x0000000000401190                __rust_alloc
 .text          0x00000000004012bc       0xc8 /t/build/mlua-sys-0123456789abcdef/out/liblua.a(lapi.o)
                0x00000000004012bc                lua_pushnil
 *fill*         0x0000000000401384       0x64

.data           0x0000000000402000       0x10
"""


class Files:
    def __init__(self):
        self._tmp = tempfile.TemporaryDirectory(prefix="weavon-size-breakdown-")
        self.root = Path(self._tmp.name)

    def write(self, name: str, data: bytes | str) -> Path:
        path = self.root / name
        path.write_bytes(data.encode() if isinstance(data, str) else data)
        return path

    def tar(self, name: str, members: dict[str, bytes]) -> Path:
        path = self.root / name
        with tarfile.open(path, "w:gz") as archive:
            for member, data in members.items():
                info = tarfile.TarInfo(member)
                info.size = len(data)
                archive.addfile(info, io.BytesIO(data))
        return path

    def zip(self, name: str, members: dict[str, bytes]) -> Path:
        path = self.root / name
        with zipfile.ZipFile(path, "w") as archive:
            for member, data in members.items():
                archive.writestr(member, data)
        return path

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self._tmp.cleanup()


def run(*args: str | Path) -> subprocess.CompletedProcess:
    return subprocess.run([sys.executable, "-B", str(TOOL), *map(str, args)], capture_output=True, text=True)


def report(*args: str | Path) -> dict:
    result = run(*args, "--json")
    if result.returncode != 0:
        raise AssertionError(result.stderr)
    return json.loads(result.stdout)


class Sections(unittest.TestCase):
    def test_a_mach_o_file_has_each_byte_in_one_category(self):
        with Files() as f:
            result = report(f.write("weavon", MACHO))
        self.assertEqual((result["format"], result["arch"]), ("mach-o", "arm64"))
        self.assertEqual(result["categories"], {
            "text": 1000, "rodata": 300, "data": 200, "unwind": 50, "linkedit": 64 + 40 + 256, "debug": 0,
            "overhead": 0x4100 - 1000 - 300 - 200 - 50 - 360,
        })
        self.assertEqual([s["name"] for s in result["sections"]], [
            "__TEXT,__text", "__TEXT,__const", "__TEXT,__unwind_info", "__DATA,__data",
            "__LINKEDIT,symbol_table", "__LINKEDIT,string_table", "__LINKEDIT,code_signature",
        ])

    def test_an_elf_file_has_each_byte_in_one_category(self):
        with Files() as f:
            result = report(f.write("weavon", ELF))
        self.assertEqual((result["format"], result["arch"]), ("elf", "aarch64"))
        categories = result["categories"]
        self.assertEqual(
            {k: categories[k] for k in ("text", "rodata", "data", "unwind", "debug")},
            {"text": 1000, "rodata": 300, "data": 200, "unwind": 50, "debug": 500},
        )
        self.assertEqual(categories["linkedit"], 48 + 64 + 40 + len(b"\0.text\0.rodata\0.eh_frame\0.dynsym\0.data\0.bss\0.symtab\0.strtab\0.debug_info\0.shstrtab\0"))
        self.assertEqual(sum(categories.values()), len(ELF))
        self.assertNotIn(".bss", [s["name"] for s in result["sections"]])

    def test_a_pe_file_counts_the_content_of_each_section_and_its_certificate(self):
        with Files() as f:
            result = report(f.write("weavon.exe", PE))
        self.assertEqual((result["format"], result["arch"]), ("pe", "x86_64"))
        self.assertEqual(result["categories"], {
            "text": 1000, "rodata": 300, "data": 200, "unwind": 50, "linkedit": 20 + 64, "debug": 0,
            "overhead": len(PE) - 1000 - 300 - 200 - 50 - 84,
        })

    def test_the_report_is_the_same_on_each_run(self):
        with Files() as f:
            path = f.write("weavon", MACHO)
            first, second = run(path, "--json"), run(path, "--json")
            table = run(path)
        self.assertEqual(first.stdout, second.stdout)
        self.assertIn(f"mach-o arm64, {len(MACHO):,} B", table.stdout)
        self.assertRegex(table.stdout, r"__TEXT,__text\s+text\s+1,000")


class Archives(unittest.TestCase):
    def test_a_tar_gz_release_archive_reports_its_weavon(self):
        with Files() as f:
            path = f.tar("weavon-v9-x.tar.gz", {"weavon-v9-x/README.md": b"text", "weavon-v9-x/weavon": MACHO})
            result = report(path)
        self.assertEqual(result["input"], "weavon-v9-x.tar.gz!weavon-v9-x/weavon")
        self.assertEqual(result["file_bytes"], len(MACHO))

    def test_a_zip_release_archive_reports_its_weavon_exe(self):
        with Files() as f:
            result = report(f.zip("weavon-v9-w.zip", {"weavon-v9-w/weavon.exe": PE}))
        self.assertEqual((result["format"], result["file_bytes"]), ("pe", len(PE)))

    def test_an_archive_without_exactly_one_executable_is_an_error(self):
        with Files() as f:
            none = run(f.tar("none.tar.gz", {"x/README.md": b"text"}))
            two = run(f.zip("two.zip", {"a/weavon.exe": PE, "b/weavon.exe": PE}))
        self.assertEqual(none.returncode, 2)
        self.assertIn("holds 0 files named weavon or weavon.exe", none.stderr)
        self.assertEqual(two.returncode, 2)
        self.assertIn("holds 2 files", two.stderr)


class BadInput(unittest.TestCase):
    def assertRejected(self, data: bytes, message: str):
        with Files() as f:
            result = run(f.write("weavon", data))
        self.assertEqual(result.returncode, 2, result.stdout)
        self.assertIn(message, result.stderr)
        self.assertEqual(result.stdout, "")

    def test_a_missing_file_is_an_error(self):
        result = run(ROOT / "absent-weavon")
        self.assertEqual(result.returncode, 2)
        self.assertIn("absent-weavon", result.stderr)

    def test_a_file_that_is_not_an_executable_is_an_error(self):
        self.assertRejected(b"#!/bin/sh\necho weavon\n", "not a 64-bit Mach-O, ELF or PE executable")

    def test_a_universal_mach_o_file_is_an_error(self):
        self.assertRejected(b"\xca\xfe\xba\xbe" + bytes(60), "lipo -thin")

    def test_a_truncated_header_is_an_error(self):
        self.assertRejected(MACHO[:100], "the file ends inside a header")
        self.assertRejected(ELF[:70], "the file ends inside a header")

    def test_a_section_after_the_end_of_the_file_is_an_error(self):
        self.assertRejected(MACHO[:0x3000], "__DATA,__data ends at byte")

    def test_overlapping_sections_are_an_error(self):
        planted = macho({"__TEXT": [("__text", 0x1000, 1000, CODE), ("__const", 0x1100, 300, 0)]}, [], 0x2000)
        self.assertRejected(planted, "__TEXT,__const overlaps __TEXT,__text")


class Crates(unittest.TestCase):
    def crates(self, binary: bytes, linker_map: str) -> dict:
        with Files() as f:
            return report(f.write("weavon", binary), "--map", f.write("weavon.map", linker_map))["map"]

    def test_an_ld64_map_gives_the_code_bytes_of_each_crate(self):
        code = {k: v for k, v in self.crates(MACHO, LD64_MAP).items() if k in ("format", "code_bytes", "crates", "unattributed")}
        self.assertEqual(code, {
            "format": "ld64", "code_bytes": 1000,
            "crates": {"weavon_core": 400, "core": 300, "mlua_sys": 200}, "unattributed": 100,
        })

    def test_an_lld_map_gives_the_code_bytes_of_each_crate(self):
        self.assertEqual(self.crates(ELF, lld_map(1000)), {
            "format": "lld", "code_bytes": 1000,
            "crates": {"weavon_ast": 400, "std": 300, "mlua_sys": 200}, "unattributed": 100,
        })

    def test_a_gnu_ld_map_gives_the_code_bytes_of_each_crate(self):
        self.assertEqual(self.crates(ELF, GNU_MAP), {
            "format": "gnu-ld", "code_bytes": 1000,
            "crates": {"weavon_layout": 400, "alloc": 300, "mlua_sys": 200}, "unattributed": 100,
        })

    def test_the_crate_of_a_trait_impl_is_the_crate_of_its_type(self):
        symbol = legacy("_$LT$weavon_ast..Node$u20$as$u20$core..fmt..Debug$GT$", "fmt")
        line = f"0x100001000\t0x000003E8\t[  1] _{symbol}\n"
        text = LD64_MAP.split("# Symbols:")[0] + "# Symbols:\n" + line
        self.assertEqual(self.crates(MACHO, text)["crates"], {"weavon_ast": 1000})

    def test_a_v0_crate_name_that_starts_with_an_underscore_keeps_its_name(self):
        line = "0x100001000\t0x000003E8\t[  1] __RNvCs5fGHjzWXRav_7___rustc12___rust_alloc\n"
        text = LD64_MAP.split("# Symbols:")[0] + "# Symbols:\n" + line
        self.assertEqual(self.crates(MACHO, text)["crates"], {"__rustc": 1000})

    def test_a_generic_function_counts_for_the_crate_of_its_type_arguments(self):
        line = "0x100001000\t0x000003E8\t[  1] __RINvNtCs1_4core3ptr9drop_glueNtCs2_10weavon_ast4NodeEB4_\n"
        text = LD64_MAP.split("# Symbols:")[0] + "# Symbols:\n" + line
        self.assertEqual(self.crates(MACHO, text)["crates"], {"weavon_ast": 1000})

    def test_a_demangled_symbol_gives_the_crate_of_its_path(self):
        text = "\n".join(lld_map(1000).splitlines()[:4] + [
            lld_row(0x201000, 1000, 1, "/t/lto.o:(.text)"),
            lld_row(0x201000, 0, 2, "<weavon_ast::Node as core::fmt::Debug>::fmt"),
        ])
        self.assertEqual(self.crates(ELF, text)["crates"], {"weavon_ast": 1000})

    def test_a_map_of_a_different_build_is_an_error(self):
        with Files() as f:
            result = run(f.write("weavon", ELF), "--map", f.write("weavon.map", lld_map(999)))
        self.assertEqual(result.returncode, 2)
        self.assertIn("The map is of a different build", result.stderr)

    def test_a_map_in_an_unknown_format_or_without_code_is_an_error(self):
        with Files() as f:
            binary = f.write("weavon", MACHO)
            unknown = run(binary, "--map", f.write("a.map", "Microsoft linker map\n"))
            no_code = run(binary, "--map", f.write("b.map", LD64_MAP.replace("\t__text", "\t__other")))
        self.assertEqual(unknown.returncode, 2)
        self.assertIn("not an ld64, ld.lld or GNU ld map", unknown.stderr)
        self.assertEqual(no_code.returncode, 2)
        self.assertIn("no __TEXT,__text section", no_code.stderr)


def adrp(rd: int, pc: int, target: int) -> int:
    pages = (target >> 12) - (pc >> 12)
    return 0x90000000 | (pages & 3) << 29 | (pages >> 2 & 0x7FFFF) << 5 | rd


def adr(rd: int, pc: int, target: int) -> int:
    delta = target - pc
    return 0x10000000 | (delta & 3) << 29 | (delta >> 2 & 0x7FFFF) << 5 | rd


def add(rd: int, rn: int, offset: int) -> int:
    return 0x91000000 | offset << 10 | rn << 5 | rd


def ldr(rt: int, rn: int, offset: int) -> int:
    return 0xF9400000 | offset // 8 << 10 | rn << 5 | rt


def bl(pc: int, target: int) -> int:
    return 0x94000000 | (target - pc) // 4 & 0x3FFFFFF


NOP, RET = 0xD503201F, 0xD65F03C0
BASE = 0x100000000
PDF, CORE, OUTLINED = BASE + 0x1000, BASE + 0x1010, BASE + 0x1030
UNUSED, PDF_TABLE, CORE_TEXT, CORE_LIST, CORE_POINTERS = BASE + 0x2000, BASE + 0x2010, BASE + 0x2020, BASE + 0x2030, BASE + 0x3000


def fat_lto_program() -> bytes:
    data = bytearray(macho(
        {"__TEXT": [("__text", 0x1000, 0x40, CODE), ("__const", 0x2000, 0x40, 0)], "__DATA_CONST": [("__const", 0x3000, 0x10, 0)]},
        [linkedit(0x80000034, 0x4000, 0x40)],
        0x4040,
    ))
    code = [
        adrp(8, PDF, PDF_TABLE), add(8, 8, PDF_TABLE & 0xFFF), bl(PDF + 8, OUTLINED), RET,
        adr(0, CORE, CORE_TEXT), adrp(9, CORE + 4, CORE_POINTERS), ldr(1, 9, 8), NOP, NOP, NOP, NOP, RET,
        NOP, NOP, NOP, RET,
    ]
    data[0x1000:0x1040] = struct.pack("<16I", *code)
    data[0x3008:0x3010] = struct.pack("<Q", CORE_LIST - BASE)
    data[0x4004:0x4008] = struct.pack("<I", 0x20)
    data[0x4020:0x402C] = struct.pack("<3I", 2, 0, 12)
    data[0x402C:0x4044 - 2] = struct.pack("<IHHQIHH", 24, 0x4000, 6, 0x3000, 0, 1, 8)
    return bytes(data)


FAT_LTO_MAP = f"""# Path: weavon
# Arch: arm64
# Object files:
[  0] linker synthesized
[  1] /t/weavon.weavon.0-cgu.0.rcgu.o
# Sections:
# Address\tSize    \tSegment\tSection
0x100001000\t0x00000040\t__TEXT\t__text
0x100002000\t0x00000040\t__TEXT\t__const
0x100003000\t0x00000010\t__DATA_CONST\t__const
# Symbols:
# Address\tSize    \tFile  Name
0x{PDF:X}\t0x00000010\t[  1] __RNvCs1_10weavon_pdf6render
0x{CORE:X}\t0x00000020\t[  1] __RNvCs2_11weavon_core5parse
0x{OUTLINED:X}\t0x00000010\t[  1] _OUTLINED_FUNCTION_0
0x{UNUSED:X}\t0x00000010\t[  1] l_anon.0
0x{PDF_TABLE:X}\t0x00000010\t[  1] l_anon.1
0x{CORE_TEXT:X}\t0x00000010\t[  1] l_anon.2
0x{CORE_LIST:X}\t0x00000010\t[  1] l_anon.3
0x{CORE_POINTERS:X}\t0x00000010\t[  1] l_anon.4
"""


class References(unittest.TestCase):
    def report(self) -> dict:
        with Files() as f:
            return report(f.write("weavon", fat_lto_program()), "--map", f.write("weavon.map", FAT_LTO_MAP))["map"]

    def test_code_and_pointers_give_the_crate_of_each_anonymous_piece(self):
        sections = self.report()["sections"]
        self.assertEqual({name: s["crates"] for name, s in sections.items()}, {
            "__TEXT,__text": {"weavon_core": 32, "weavon_pdf": 32},
            "__TEXT,__const": {"weavon_core": 32, "other": 16, "weavon_pdf": 16},
            "__DATA_CONST,__const": {"weavon_core": 16},
        })
        self.assertEqual([s["unattributed"] for s in sections.values()], [0, 0, 0])

    def test_each_large_symbol_names_the_symbol_that_gave_its_crate(self):
        via = {s["symbol"]: (s["crate"], s["via"]) for s in self.report()["symbols"]}
        self.assertEqual(via["_OUTLINED_FUNCTION_0"], ("weavon_pdf", "__RNvCs1_10weavon_pdf6render"))
        self.assertEqual(via["l_anon.3"], ("weavon_core", "l_anon.4"))
        self.assertEqual(via["l_anon.0"], ("other", ""))
        self.assertEqual(via["__RNvCs2_11weavon_core5parse"], ("weavon_core", ""))


if __name__ == "__main__":
    unittest.main()
