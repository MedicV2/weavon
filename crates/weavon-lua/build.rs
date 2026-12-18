//! Compiles Lua 5.4.8 with the configuration of the oracle build.
//!
//! The Haskell package `lua` 2.3.4 compiles the same 32 C files with one
//! platform define and without `LUA_COMPAT_5_3` (ADR 11). The crate
//! `mlua-sys` has the feature `external`, so it links nothing. The same
//! library holds the 6 C files of LPeg 1.1.0 without `LPEG_DEBUG`, as the
//! reference has them (ADR 19).
//!
//! The build also compresses the Lua sources of the crate with zlib. The
//! crate decompresses each source once, when a Lua state first needs it.

use std::path::{Path, PathBuf};

#[path = "build/lpeg.rs"]
mod lpeg;
#[path = "build/lua.rs"]
mod lua;

/// The Lua sources that the crate embeds compressed in one solid zlib stream.
const LUA_SOURCES: [&str; 7] = [
    "src/prelude.lua",
    "src/docs.lua",
    "src/cli.lua",
    "lpeg-1.1.0/re.lua",
    "src/sandbox.lua",
    "src/restrict.lua",
    "src/state_index.lua",
];

/// Strips single-line comments and leading indentation from Lua source while
/// preserving strings (`'...'`, `"..."`, `[=[...]=]`), long comments, and exact
/// line numbers (`\n` count) so tracebacks stay identical.
fn minify_lua(source: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(source.len());
    let mut i = 0;
    let n = source.len();
    let mut line_start = true;
    while i < n {
        if line_start {
            while i < n && matches!(source[i], b' ' | b'\t') {
                i += 1;
            }
            line_start = false;
            if i >= n {
                break;
            }
        }
        let b = source[i];
        // Short string literal: `'...'` or `"..."`
        if b == b'"' || b == b'\'' {
            let quote = b;
            out.push(b);
            i += 1;
            while i < n {
                let c = source[i];
                out.push(c);
                i += 1;
                if c == b'\\' && i < n {
                    out.push(source[i]);
                    i += 1;
                } else if c == quote {
                    break;
                }
            }
            continue;
        }
        // Long bracket string `[=[...]=]`
        if b == b'['
            && let Some((eqs, after_open)) = long_bracket_open(source, i)
        {
            let start = i;
            i = after_open;
            let end = find_long_bracket_close(source, i, eqs).unwrap_or(n);
            out.extend_from_slice(&source[start..end]);
            i = end;
            continue;
        }
        // Comment `--...` or `--[=[...]=]`
        if b == b'-' && i + 1 < n && source[i + 1] == b'-' {
            if let Some((eqs, after_open)) = long_bracket_open(source, i + 2) {
                let end = find_long_bracket_close(source, after_open, eqs).unwrap_or(n);
                for &c in &source[i..end] {
                    if c == b'\n' {
                        out.push(b'\n');
                    }
                }
                i = end;
            } else {
                // Single-line comment: drop up to (but not including) `\n`.
                while i < n && source[i] != b'\n' {
                    i += 1;
                }
            }
            continue;
        }
        if b == b'\n' {
            while out.last().is_some_and(|&c| matches!(c, b' ' | b'\t')) {
                out.pop();
            }
            out.push(b'\n');
            line_start = true;
            i += 1;
            continue;
        }
        // Collapse horizontal whitespace outside strings/comments: drop it completely
        // unless both neighbors are word/digit/dot/minus characters where merging could
        // fuse identifiers, numbers, `..`, or `--` comments.
        if b == b' ' || b == b'\t' {
            while i < n && matches!(source[i], b' ' | b'\t') {
                i += 1;
            }
            let prev = out.last().copied();
            let next = source.get(i).copied();
            let need_space = match (prev, next) {
                (Some(p), Some(q)) if q != b'\n' => {
                    let is_word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
                    (is_word(p) && is_word(q))
                        || (p == b'-' && q == b'-')
                        || (p == b'.' && (q == b'.' || q.is_ascii_digit()))
                        || (p.is_ascii_digit() && q == b'.')
                        || (p == b'[' && (q == b'[' || q == b'='))
                        || (p == b']' && (q == b']' || q == b'='))
                }
                _ => false,
            };
            if need_space {
                out.push(b' ');
            }
            continue;
        }
        out.push(b);
        i += 1;
    }
    out
}

fn long_bracket_open(src: &[u8], pos: usize) -> Option<(usize, usize)> {
    if src.get(pos) != Some(&b'[') {
        return None;
    }
    let mut j = pos + 1;
    while src.get(j) == Some(&b'=') {
        j += 1;
    }
    if src.get(j) == Some(&b'[') {
        Some((j - (pos + 1), j + 1))
    } else {
        None
    }
}

fn find_long_bracket_close(src: &[u8], mut pos: usize, eqs: usize) -> Option<usize> {
    let n = src.len();
    while pos < n {
        if src[pos] == b']' {
            let mut j = pos + 1;
            let mut count = 0;
            while j < n && src[j] == b'=' && count < eqs {
                j += 1;
                count += 1;
            }
            if count == eqs && j < n && src[j] == b']' {
                return Some(j + 1);
            }
        }
        pos += 1;
    }
    None
}

/// Normalizes CRLF (`\r\n`) and lone CR (`\r`) line endings to LF (`\n`) so
/// bundled Lua scripts and `meta_tables.txt` are byte-identical on Windows
/// checkouts with `core.autocrlf=true`.
fn normalize_line_endings(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\r' {
            out.push(b'\n');
            if bytes.get(i + 1) == Some(&b'\n') {
                i += 2;
            } else {
                i += 1;
            }
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    out
}

/// Writes `$OUT_DIR/chunks.bwt` with all Lua sources concatenated after u32 lengths.
fn compress_lua_sources() -> std::io::Result<()> {
    let out =
        PathBuf::from(std::env::var_os("OUT_DIR").ok_or_else(|| io_other("OUT_DIR is missing"))?);
    let mut bundle = Vec::new();
    for path in LUA_SOURCES {
        println!("cargo:rerun-if-changed={path}");
        let raw = normalize_line_endings(&std::fs::read(path)?);
        // `re.lua` is loaded without a chunk name, so Lua's error prefix quotes its
        // first line (`[string "--..."]`); keep line 1 intact when a file starts with `--`.
        let mut source = minify_lua(&raw);
        if raw.starts_with(b"--") && source.starts_with(b"\n") {
            let mut patched = Vec::with_capacity(source.len() + 2);
            patched.extend_from_slice(b"--");
            patched.extend_from_slice(&source);
            source = patched;
        }
        let len = u32::try_from(source.len()).map_err(std::io::Error::other)?;
        bundle.extend_from_slice(&len.to_le_bytes());
        bundle.extend_from_slice(&source);
    }
    for path in [
        "src/meta_tables.txt",
        "src/pool_control.lua",
        "src/guard_wrappers.lua",
    ] {
        println!("cargo:rerun-if-changed={path}");
        let raw = normalize_line_endings(&std::fs::read(path)?);
        let len = u32::try_from(raw.len()).map_err(std::io::Error::other)?;
        bundle.extend_from_slice(&len.to_le_bytes());
        bundle.extend_from_slice(&raw);
    }
    std::fs::write(
        out.join("chunks.bwt"),
        weavon_buildutil::bwt_compress(&bundle)?,
    )?;
    Ok(())
}

fn io_other(msg: &str) -> std::io::Error {
    std::io::Error::other(msg)
}

/// Replaces `needle` with `replacement` in `src`, failing the build unless
/// `needle` appears exactly once so upstream C anchors never drift silently.
fn patch_once(src: &str, file: &str, needle: &str, replacement: &str) -> std::io::Result<String> {
    let count = src.matches(needle).count();
    if count != 1 {
        return Err(io_other(&format!(
            "instrumentation anchor in {file} matched {count} times (expected 1): {needle:?}"
        )));
    }
    Ok(src.replacen(needle, replacement, 1))
}

fn read_utf8_lf(path: &Path) -> std::io::Result<String> {
    let raw = normalize_line_endings(&std::fs::read(path)?);
    String::from_utf8(raw).map_err(std::io::Error::other)
}

/// The C files of the Lua library: each `.c` file of the folder `src` of
/// `lua-5.4.8.tar.gz`, without `lua.c` and `luac.c`.
const SOURCES: [&str; 32] = [
    "lapi.c",
    "lauxlib.c",
    "lbaselib.c",
    "lcode.c",
    "lcorolib.c",
    "lctype.c",
    "ldblib.c",
    "ldebug.c",
    "ldo.c",
    "ldump.c",
    "lfunc.c",
    "lgc.c",
    "linit.c",
    "liolib.c",
    "llex.c",
    "lmathlib.c",
    "lmem.c",
    "loadlib.c",
    "lobject.c",
    "lopcodes.c",
    "loslib.c",
    "lparser.c",
    "lstate.c",
    "lstring.c",
    "lstrlib.c",
    "ltable.c",
    "ltablib.c",
    "ltm.c",
    "lundump.c",
    "lutf8lib.c",
    "lvm.c",
    "lzio.c",
];

/// Compiles the C code of an optimized build for size and without unwind
/// tables.
///
/// Lua and LPeg report errors with `setjmp` and `longjmp`, not with C++
/// exceptions, and `mlua` stops each Rust panic before it reaches a C
/// frame. So no unwinder walks the C frames, and the tables (about 51 KB of
/// `__compact_unwind` on macOS) are not necessary. A debug build keeps the
/// flags of `cc`.
fn optimize_for_size(build: &mut cc::Build) {
    let optimized = std::env::var("OPT_LEVEL").is_ok_and(|level| level != "0");
    if !optimized {
        return;
    }
    let compiler = build.get_compiler();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if compiler.is_like_msvc() {
        build.flag_if_supported("/O1");
        if target_env == "msvc" {
            build.flag_if_supported("/Gw");
        }
        return;
    }
    // A later `-O` flag replaces the `-O` flag of `cc`.
    if compiler.is_like_clang() {
        build.flag_if_supported("-Oz");
        if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("aarch64") {
            build.flag("-mllvm").flag("-machine-outliner-reruns=3");
            build.flag("-mllvm").flag("-homogeneous-prolog-epilog");
        }
    } else {
        build.flag_if_supported("-Os");
    }
    build.flag_if_supported("-ffunction-sections");
    build.flag_if_supported("-fdata-sections");
    build.flag_if_supported("-fmerge-all-constants");
    build.flag_if_supported("-fvisibility=hidden");
    build.flag_if_supported("-fno-math-errno");
    build.flag_if_supported("-fno-asynchronous-unwind-tables");
    build.flag_if_supported("-fno-unwind-tables");
    build.flag_if_supported("-fomit-frame-pointer");
    build.define("LUA_USE_JUMPTABLE", Some("0"));
}

fn main() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=build");
    compress_lua_sources()?;
    println!("cargo:rerun-if-changed=lua-5.4.8");
    println!("cargo:rerun-if-changed=lpeg-1.1.0");
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    if arch == "wasm32" {
        return Ok(());
    }
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let target_features = std::env::var("CARGO_CFG_TARGET_FEATURE").unwrap_or_default();
    let crt_static = target_features
        .split(',')
        .any(|feature| feature == "crt-static");
    let folder = Path::new("lua-5.4.8");
    let mut build = cc::Build::new();
    build.include(folder).warnings(false);
    match os.as_str() {
        "macos" => {
            build.define("LUA_USE_MACOSX", None);
        }
        "linux" => {
            if target_env == "musl" && crt_static {
                build.define("LUA_USE_POSIX", None);
            } else {
                build.define("LUA_USE_LINUX", None);
            }
        }
        "freebsd" | "netbsd" | "openbsd" | "dragonfly" => {
            build.define("LUA_USE_POSIX", None);
        }
        _ => {}
    }
    // Unity build of Lua 5.4.8 (following Lua's official `one.c` amalgamation)
    // enables cross-file inlining, constant merging, dead-code elimination, and
    // cross-file machine outlining across all 32 Lua C files.
    let out =
        PathBuf::from(std::env::var_os("OUT_DIR").ok_or_else(|| io_other("OUT_DIR is missing"))?);
    let lpeg = Path::new("lpeg-1.1.0");
    lua::generate(folder, &out)?;
    lpeg::generate(lpeg, &out)?;
    build.include(&out);
    let lua_one = out.join("lua_one.c");
    let lua_one_src = concat!(
        "#define MAKE_LIB\n",
        "#define LUA_CORE\n",
        "#define LUA_LIB\n",
        "#include \"lprefix.h\"\n",
        "#include <assert.h>\n",
        "#include <ctype.h>\n",
        "#include <errno.h>\n",
        "#include <float.h>\n",
        "#include <limits.h>\n",
        "#include <locale.h>\n",
        "#include <math.h>\n",
        "#include <setjmp.h>\n",
        "#include <signal.h>\n",
        "#include <stdarg.h>\n",
        "#include <stddef.h>\n",
        "#include <stdio.h>\n",
        "#include <stdlib.h>\n",
        "#include <string.h>\n",
        "#include <time.h>\n",
        "#include \"luaconf.h\"\n",
        "#undef LUAI_FUNC\n",
        "#undef LUAI_DDEC\n",
        "#undef LUAI_DDEF\n",
        "#define LUAI_FUNC static\n",
        "#define LUAI_DDEC(dec) static dec\n",
        "#define LUAI_DDEF static\n",
        "#include \"weavon_debt.c\"\n",
        "#include \"lzio_inst.c\"\n",
        "#include \"lctype.c\"\n",
        "#include \"lopcodes.c\"\n",
        "#include \"lmem.c\"\n",
        "#include \"lundump.c\"\n",
        "#include \"ldump.c\"\n",
        "#include \"lstate_inst.c\"\n",
        "#include \"lgc_inst.c\"\n",
        "#include \"llex_inst.c\"\n",
        "#include \"lcode.c\"\n",
        "#include \"lparser.c\"\n",
        "#include \"ldebug_inst.c\"\n",
        "#include \"lfunc_inst.c\"\n",
        "#include \"lobject_inst.c\"\n",
        "#include \"ltm_inst.c\"\n",
        "#include \"lstring_inst.c\"\n",
        "#include \"ltable.c\"\n",
        "#include \"ldo_inst.c\"\n",
        "#include \"lvm_inst.c\"\n",
        "#include \"lapi_inst.c\"\n",
        "#include \"lauxlib.c\"\n",
        "#include \"lbaselib_inst.c\"\n",
        "#include \"lcorolib_inst.c\"\n",
        "#include \"ldblib_inst.c\"\n",
        "#include \"liolib_inst.c\"\n",
        "#include \"lmathlib.c\"\n",
        "#include \"loadlib.c\"\n",
        "#include \"loslib_inst.c\"\n",
        "#include \"lstrlib_inst.c\"\n",
        "#include \"ltablib_inst.c\"\n",
        "#include \"lutf8lib_inst.c\"\n",
        "#include \"linit.c\"\n",
        "#include \"weavon_finalizer.c\"\n",
    );
    std::fs::write(&lua_one, lua_one_src)?;
    let _ = SOURCES;
    build.file(&lua_one);
    let lpeg_one = out.join("lpeg_one.c");
    let lpeg_one_src = concat!(
        "#include \"lpeg/lpcap.c\"\n",
        "#include \"lpeg/lpcode.c\"\n",
        "#include \"lpeg/lpcset.c\"\n",
        "#include \"lpeg/lpprint.c\"\n",
        "#include \"lpeg/lptree.c\"\n",
        "#define findopen lpvm_findopen\n",
        "#include \"lpeg/lpvm.c\"\n",
        "#undef findopen\n",
    );
    std::fs::write(&lpeg_one, lpeg_one_src)?;
    build.file(&lpeg_one);
    println!("cargo:rerun-if-changed=src/bridge.c");
    println!("cargo:rerun-if-changed=src/debug_guard.c");
    println!("cargo:rerun-if-changed=src/weavon_debt.c");
    println!("cargo:rerun-if-changed=src/weavon_finalizer.c");
    println!("cargo:rerun-if-changed=src/weavon_stack.c");
    build.file("src/bridge.c");
    build.file("src/weavon_stack.c");
    optimize_for_size(&mut build);
    // rustc puts the archive directly after the rlib of this crate, before
    // the rlib of `mlua-sys`. A single-pass linker such as GNU `ld` then
    // drops `linit.o` and the `l*lib.o` files, because only `mlua-sys` uses
    // them (issue #2). `+whole-archive` keeps each object of the archive, so
    // the order of the rlibs has no effect.
    build.link_lib_modifier("+whole-archive");
    build.compile("weavonlua54");
    Ok(())
}
