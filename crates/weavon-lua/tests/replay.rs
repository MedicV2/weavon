//! Replays the recorded results of <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> for a set of Lua filters.
//!
//! `tests/replay/cases.txt` holds the documents and the filters.
//! `tests/replay/expected.txt` holds the result of the oracle for each run;
//! `tools/record-replay.py` writes it. `tests/replay/walk.txt` and
//! `walk-expected.txt` are the oracle matrix of the tree walk, which
//! `tools/walk-matrix.py` writes. The test applies each filter to each
//! of its documents and compares the JSON output, or the error text and the
//! exit code, with the record.
#![cfg(not(target_arch = "wasm32"))]
// The helpers of the test stop the test with a panic.
#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "a failed step stops the test with a panic"
)]

mod support;

use std::collections::HashMap;
use std::sync::Arc;

use weavon_archive::zip::{Archive, ArchiveLimits};
use weavon_ast::{Block, Pandoc, json};
use weavon_core::{BinaryReader, Context, Error, Output, Reader, ReaderOptions, Source, Sources};
use weavon_lua::{FilterEnvironment, LuaFilter, Mode, RuntimeLimits, apply_filter};

const HEADER: &str = "@@@ ";

/// The runs that differ from the oracle for a reason that a row of
/// `docs/ISSUES.md` records. The test fails when one of them becomes equal,
/// so that the list stays exact.
const KNOWN: [(&str, &str, &str); 0] = [];

/// Splits a file into its sections: the words of each header line and the
/// text below it.
fn sections(text: &str) -> Vec<(Vec<&str>, String)> {
    let mut sections: Vec<(Vec<&str>, String)> = Vec::new();
    for line in text.split_inclusive('\n') {
        match line.strip_prefix(HEADER) {
            Some(header) => sections.push((header.split_whitespace().collect(), String::new())),
            None => {
                if let Some((_, body)) = sections.last_mut() {
                    body.push_str(line);
                }
            }
        }
    }
    sections
}

/// Applies one filter to one document. Returns the exit code and the text
/// that the program writes: the JSON form, or the error message.
fn run(
    filter_name: &str,
    source: &str,
    doc_name: &str,
    doc: &str,
    configure: fn(&mut FilterEnvironment),
) -> (i32, String) {
    let mut doc = json::from_json(doc).unwrap_or_else(|e| panic!("document {doc_name}: {e}"));
    let path = format!("{filter_name}.lua");
    let filter = LuaFilter {
        path: &path,
        source: source.as_bytes(),
    };
    let mut environment = FilterEnvironment::new("json");
    environment.input_files = vec![format!("{doc_name}.json").into()];
    environment.limits = RuntimeLimits {
        max_instructions: Some(2_000_000_000),
        max_memory: Some(64 << 20),
    };
    configure(&mut environment);
    match apply_filter(&mut doc, &filter, &environment, &mut Context::pure()) {
        Ok(()) => (0, format!("{}\n", json::to_json(&doc))),
        Err(error) => (error.exit_code(), format!("{error}\n")),
    }
}

#[test]
fn each_filter_gives_the_result_of_the_oracle() {
    replay(
        include_str!("replay/cases.txt"),
        include_str!("replay/expected.txt"),
        150,
        |_| {},
    );
}

#[test]
fn each_walk_of_the_matrix_gives_the_result_and_the_order_of_the_oracle() {
    replay(
        include_str!("replay/walk.txt"),
        include_str!("replay/walk-expected.txt"),
        80,
        |_| {},
    );
}

#[test]
fn each_probe_of_the_module_matrix_gives_the_result_of_the_oracle() {
    replay(
        include_str!("replay/modules.txt"),
        include_str!("replay/modules-expected.txt"),
        5,
        |_| {},
    );
}

#[test]
fn each_probe_of_the_structure_matrix_gives_the_result_of_the_oracle() {
    replay(
        include_str!("replay/structure.txt"),
        include_str!("replay/structure-expected.txt"),
        4,
        |_| {},
    );
}

#[test]
fn each_probe_of_the_mediabag_matrix_gives_the_result_of_the_oracle() {
    replay(
        include_str!("replay/mediabag.txt"),
        include_str!("replay/mediabag-expected.txt"),
        4,
        |environment| environment.sandbox = true,
    );
}

#[test]
fn each_probe_of_the_log_matrix_gives_the_result_of_the_oracle() {
    replay(
        include_str!("replay/log.txt"),
        include_str!("replay/log-expected.txt"),
        2,
        |_| {},
    );
}

#[test]
fn each_probe_of_the_layout_matrix_gives_the_result_of_the_oracle() {
    replay(
        include_str!("replay/layout.txt"),
        include_str!("replay/layout-expected.txt"),
        4,
        |_| {},
    );
}

#[test]
fn each_probe_of_the_zip_matrix_gives_the_result_of_the_oracle() {
    replay(
        include_str!("replay/zip.txt"),
        include_str!("replay/zip-expected.txt"),
        3,
        |environment| environment.sandbox = true,
    );
}

#[test]
fn each_probe_of_the_image_matrix_gives_the_result_of_the_oracle() {
    replay(
        include_str!("replay/image.txt"),
        include_str!("replay/image-expected.txt"),
        2,
        |_| {},
    );
}

#[test]
fn each_probe_of_the_simple_table_matrix_gives_the_result_of_the_oracle() {
    replay(
        include_str!("replay/simple-table.txt"),
        include_str!("replay/simple-table-expected.txt"),
        2,
        |_| {},
    );
}

#[test]
fn each_probe_of_the_run_filter_matrix_gives_the_result_of_the_oracle() {
    replay(
        include_str!("replay/run-filter.txt"),
        include_str!("replay/run-filter-expected.txt"),
        3,
        configure_nested_filters,
    );
}

// Use the host hooks directly so that the replay covers Lua argument conversion.
fn configure_nested_filters(environment: &mut FilterEnvironment) {
    environment.sandbox = true;
    environment.json_filter = Some(replay_json_filter);
    environment.references = Some(replay_references);
}

fn replay_json_filter(
    _: &mut Context,
    document: &Pandoc,
    program: &str,
    args: &[weavon_ast::Text],
    _: &FilterEnvironment,
) -> weavon_core::Result<Pandoc> {
    use weavon_core::Host;
    let error = |message: String| Error::Filter {
        filter: program.into(),
        message: message.into(),
    };
    let input = json::to_json(document);
    let output = weavon_core::NativeHost
        .run_process(program, args, input.as_bytes())
        .map_err(|err| error(err.to_string()))?;
    if output.exit_code != 0 {
        return Err(error(format!(
            "Filter returned error status {}",
            output.exit_code
        )));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    json::from_json(&stdout)
        .map_err(|_| error(format!("Unexpected {stdout:?}, expecting JSON value")))
}

fn replay_references(
    context: &mut Context,
    document: &Pandoc,
    environment: &FilterEnvironment,
) -> weavon_core::Result<
    Vec<weavon_citeproc::reference::Reference<Vec<weavon_citeproc::markup::Markup>>>,
> {
    use weavon_citeproc::filter::{Hooks, collect_references};
    let mut hooks = Hooks {
        find_resource: &mut |context, path| {
            environment.resource_path.iter().find_map(|dir| {
                let candidate = std::path::Path::new(dir)
                    .join(path)
                    .to_string_lossy()
                    .into_owned();
                context.host().file_exists(&candidate).then_some(candidate)
            })
        },
        yaml_references: &mut |_, _, _| Err(Error::Parse("Unexpected YAML fixture".into())),
        bib_references: None,
    };
    collect_references(context, document, &mut hooks)
}

#[test]
fn remaining_host_modules_observe_restricted_mode() {
    let mut document = Pandoc::default();
    let source = br#"
local P = pandoc
local function fails(f, expected, ...)
  local ok, err = pcall(f, ...)
  assert(not ok and tostring(err):find(expected, 1, true), tostring(err))
end
function Pandoc(doc)
  local Z, M, U = P.zip, P.mediabag, P.utils
  local archive = Z.Archive{Z.Entry('path', 'data', 0)}
  assert(Z.Archive(archive:bytestring()).entries[1]:contents() == 'data')
  fails(Z.read_entry, 'pandoc.zip.read_entry needs the system functions of full mode', 'path')
  fails(Z.zip, 'pandoc.zip.zip needs the system functions of full mode', {'path'})
  fails(archive.extract, 'needs the system functions of full mode', archive)
  fails(U.run_lua_filter, 'pandoc.utils.run_lua_filter needs the system functions of full mode', doc, 'path')
  fails(U.run_json_filter, 'pandoc.utils.run_json_filter needs the system functions of full mode', doc, 'path')
  fails(M.fetch, "File 'missing.png' not found in resource path", 'missing.png')
  local mime, bytes = M.fetch('data:text/plain,abc')
  assert(mime == 'text/plain' and bytes == 'abc')
  M.insert('resource.txt', nil, bytes)
  fails(M.write, 'needs the system functions of full mode', '.', 'resource.txt')
  local filled = M.fill(P.Pandoc{P.Para{
    P.Image('found', 'data:text/plain,xyz'), P.Image('lost', 'missing.png')}})
  local key = P.utils.sha1('xyz') .. '.txt'
  local _, found = M.lookup(key)
  assert(found == 'xyz', key)
  assert(filled.blocks[1].content[2].t == 'Span', filled.blocks[1].content[2].t)
  local logs = P.log.silence(function() P.log.warn('held') end)
  assert(#logs == 1 and logs[1].message:find('held'))
  assert(#U.references(doc) == 0)
end
"#;
    let mut environment = FilterEnvironment::new("json");
    configure_nested_filters(&mut environment);
    environment.mode = Mode::Restricted;
    let filter = LuaFilter {
        path: "restricted-modules.lua",
        source,
    };
    apply_filter(&mut document, &filter, &environment, &mut Context::pure()).unwrap();
}

#[test]
fn archive_extract_checks_all_paths_before_writing() {
    let mut document = Pandoc::default();
    let source = br#"
function Pandoc(doc)
  local Z = pandoc.zip
  local archive = Z.Archive{Z.Entry('allowed', 'data', 0), Z.Entry('../outside', 'bad', 0)}
  pandoc.system.with_temporary_directory('lua-zip-paths', function(dir)
    local ok, err = pcall(archive.extract, archive, {destination=dir})
    assert(not ok and tostring(err):find('UnsafePath "../outside"', 1, true), tostring(err))
    assert(io.open(dir..'/allowed', 'rb') == nil, 'extract wrote a file before it checked every path')
  end)
  return doc
end
"#;
    let filter = LuaFilter {
        path: "zip-unsafe-paths.lua",
        source,
    };
    let environment = FilterEnvironment::new("json");
    apply_filter(&mut document, &filter, &environment, &mut Context::native()).unwrap();
}

#[test]
fn each_probe_of_the_system_matrix_gives_the_result_of_the_oracle() {
    replay(
        include_str!("replay/system.txt"),
        include_str!("replay/system-expected.txt"),
        4,
        |_| {},
    );
}

// The oracle uses pandoc.zip. The replay uses the archive reader directly
// until the Lua archive constructor can read ZIP data.
struct OdtContentXml;

impl BinaryReader for OdtContentXml {
    fn read(
        &self,
        bytes: &[u8],
        _: &ReaderOptions,
        context: &mut Context,
    ) -> weavon_core::Result<Pandoc> {
        let mut archive = Archive::open(bytes, ArchiveLimits::from_limits(&context.limits))
            .map_err(|error| Error::Parse(error.to_string().into()))?;
        let bytes = archive
            .read("content.xml")
            .map_err(|error| Error::Parse(error.to_string().into()))?
            .ok_or_else(|| Error::Parse("Missing content.xml".into()))?;
        let content =
            String::from_utf8(bytes).map_err(|error| Error::Parse(error.to_string().into()))?;
        Ok(Pandoc {
            blocks: vec![Block::code_block(Default::default(), content.into())],
            ..Pandoc::default()
        })
    }
}

/// The lookups of the program, as the command line gives them.
fn with_registry(environment: &mut FilterEnvironment) {
    environment.readers = |name| {
        if name == "odtcontentxml" {
            Some(Reader::Binary(Arc::new(OdtContentXml)))
        } else {
            weavon::formats::reader(name)
        }
    };
    environment.writers = weavon::formats::writer;
}

#[test]
fn each_probe_of_the_convert_matrix_gives_the_result_of_the_oracle() {
    replay(
        include_str!("replay/convert.txt"),
        include_str!("replay/convert-expected.txt"),
        4,
        with_registry,
    );
}

/// Restricted mode (ADR 11) gives the same results: `pandoc.read` and
/// `pandoc.write` reach files only through the context of the conversion.
#[test]
fn restricted_mode_gives_the_results_of_the_convert_matrix() {
    replay(
        include_str!("replay/convert.txt"),
        include_str!("replay/convert-expected.txt"),
        4,
        |environment| {
            with_registry(environment);
            environment.mode = Mode::Restricted;
        },
    );
}

/// The matrix names each format that the registry of the program knows,
/// in the first lines of `convert.txt`, so that a new format of the
/// program is a failure until the matrix covers it.
#[test]
fn the_convert_matrix_has_each_registered_format() {
    let cases = include_str!("replay/convert.txt");
    let listed = |prefix: &str| -> Vec<&str> {
        cases
            .lines()
            .find_map(|line| line.strip_prefix(prefix))
            .unwrap_or_else(|| panic!("no line {prefix}"))
            .split_whitespace()
            .collect()
    };
    let mut environment = FilterEnvironment::new("json");
    with_registry(&mut environment);
    let source = b"function Pandoc(d) local r, w = {}, {} \
        for k in pairs(pandoc.readers) do r[#r + 1] = k end \
        for k in pairs(pandoc.writers) do w[#w + 1] = k end \
        table.sort(r) table.sort(w) \
        return pandoc.Pandoc{pandoc.Para(table.concat(r, ' ')), pandoc.Para(table.concat(w, ' '))} end";
    let filter = LuaFilter {
        path: "names.lua",
        source,
    };
    let mut doc = weavon_ast::Pandoc {
        meta: Default::default(),
        blocks: Vec::new(),
    };
    apply_filter(&mut doc, &filter, &environment, &mut Context::pure()).unwrap();
    let names: Vec<String> = doc
        .blocks
        .iter()
        .map(|block| {
            let weavon_ast::Block::Para(inlines) = block else {
                panic!("not a paragraph: {block:?}");
            };
            inlines
                .iter()
                .filter_map(|inline| match inline {
                    weavon_ast::Inline::Str(text) => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    assert_eq!(listed("# readers: ").join(" "), names[0], "readers");
    assert_eq!(listed("# writers: ").join(" "), names[1], "writers");
}

/// Runs each filter of `cases` and compares the results with `expected`.
/// `minimum` is the number of filters that the file must have.
fn replay(cases: &str, expected_text: &str, minimum: usize, configure: fn(&mut FilterEnvironment)) {
    let mut docs = HashMap::new();
    let mut filters = Vec::new();
    for (header, body) in sections(cases) {
        match header.as_slice() {
            ["doc", name] => {
                docs.insert(*name, body);
            }
            ["filter", name, doc_names @ ..] => filters.push((*name, doc_names.to_vec(), body)),
            other => panic!("bad header in cases.txt: {other:?}"),
        }
    }
    let mut expected = HashMap::new();
    for (header, body) in sections(expected_text) {
        match header.as_slice() {
            [filter, doc, exit] => {
                let exit: i32 = exit.parse().unwrap();
                expected.insert(
                    (filter.to_string(), doc.to_string()),
                    (exit, normalize_platform(&body)),
                );
            }
            other => panic!("bad header in expected.txt: {other:?}"),
        }
    }
    let known_probes = known_probes(cases);
    assert!(filters.len() >= minimum, "{} filters", filters.len());
    let mut runs = 0;
    let mut failures = Vec::new();
    for (name, doc_names, source) in &filters {
        assert!(
            doc_names.len() >= 2,
            "filter {name} has fewer than 2 documents"
        );
        for doc_name in doc_names {
            let doc = docs
                .get(doc_name)
                .unwrap_or_else(|| panic!("filter {name}: no document {doc_name}"));
            let record = expected
                .get(&(name.to_string(), doc_name.to_string()))
                .unwrap_or_else(|| panic!("{name} {doc_name}: no oracle result is recorded"));
            if *name == "system-processes" && !cat_starts_without_a_path() {
                eprintln!(
                    "I-SETUP-03: {name} {doc_name} skipped, cat does not start without a PATH"
                );
                continue;
            }
            let (exit, text) = run(name, source, doc_name, doc, configure);
            let result = (exit, normalize_platform(&text));
            runs += 1;
            let known = KNOWN
                .iter()
                .find(|(filter, document, _)| filter == name && document == doc_name);
            if let Some((_, _, issue)) = known {
                if result == *record {
                    failures.push(format!(
                        "{name} {doc_name}: equal now; remove {issue} from KNOWN"
                    ));
                }
                continue;
            }
            let known_here: Vec<&str> = known_probes
                .iter()
                .filter(|(filter, _)| filter == name)
                .map(|(_, label)| *label)
                .collect();
            let skip_on_windows: Vec<&str> = if cfg!(windows) {
                WINDOWS_POSIX_SYSTEM_PROBES
                    .iter()
                    .chain(WINDOWS_UNIX_RECORD_PROBES)
                    .filter(|(filter, _)| filter == name)
                    .map(|(_, label)| *label)
                    .collect()
            } else {
                Vec::new()
            };
            if !known_here.is_empty() || !skip_on_windows.is_empty() {
                failures.extend(
                    compare_probes_with_skipped(&result, record, &known_here, &skip_on_windows)
                        .into_iter()
                        .map(|failure| format!("{name} {doc_name}: {failure}")),
                );
                continue;
            }
            if result != *record {
                failures.push(format!(
                    "{name} {doc_name}\n  oracle: exit {} {}\n  weavon: exit {} {}",
                    record.0,
                    excerpt(&record.1, &result.1),
                    result.0,
                    excerpt(&result.1, &record.1),
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {runs} runs differ from the oracle:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// I-SETUP-03: true when a program without a `PATH` can start `cat`, as the
/// probe `command nil input opts` of `system-processes` expects. The system
/// then looks for `cat` in its default folders, and the Nix build sandbox
/// has no `cat` there.
fn cat_starts_without_a_path() -> bool {
    !cfg!(unix)
        || std::process::Command::new("cat")
            .env_clear()
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
}

/// LIM-283: the probes of `tests/replay/system.txt` that run POSIX shell text
/// through `os.execute`, `io.popen` or `sh -c`, read `HOME`, expect the status
/// of the signal 9, or expect `/` in a temporary path. Windows has none of
/// these, so the replay skips these probes there.
const WINDOWS_POSIX_SYSTEM_PROBES: &[(&str, &str)] = &[
    ("system-directories", "with_tmp"),
    ("system-environment", "with_env bad name after"),
    ("system-environment", "with_env popen"),
    ("system-environment", "with_env popen quote"),
    ("system-environment", "with_env execute"),
    ("system-environment", "with_env execute after"),
    ("system-processes", "command env"),
    ("system-processes", "command in folder"),
    ("system-processes", "command signal"),
];

/// The probes whose stored result is the result of the oracle on Unix and
/// differs from the result of the oracle on Windows. On Windows, `pandoc.path`
/// follows the Windows rules of `filepath` (the table `tests/data/path-windows.tsv`,
/// checked by the unit tests of `src/path`), and `pandoc.system.xdg` gives the
/// Windows folders (the table `tests/data/xdg-windows.tsv`). Weavon gives the
/// result of the official Windows release of the oracle for each of these probes,
/// so the replay skips them there.
const WINDOWS_UNIX_RECORD_PROBES: &[(&str, &str)] = &[
    ("path", "directory '//a'"),
    ("path", r#"directory 'C:\\x\\y.z'"#),
    ("path", "directory 'a:b'"),
    ("path", "filename '//a'"),
    ("path", r#"filename 'C:\\x\\y.z'"#),
    ("path", "filename 'a:b'"),
    ("path", "is_absolute '/'"),
    ("path", "is_absolute '/./a'"),
    ("path", "is_absolute '/a'"),
    ("path", "is_absolute '/a/./.'"),
    ("path", "is_absolute '/a/b/c'"),
    ("path", r#"is_absolute 'C:\\x\\y.z'"#),
    ("path", "is_relative '/'"),
    ("path", "is_relative '/./a'"),
    ("path", "is_relative '/a'"),
    ("path", "is_relative '/a/./.'"),
    ("path", "is_relative '/a/b/c'"),
    ("path", r#"is_relative 'C:\\x\\y.z'"#),
    ("path", "join {'/', 'a', 'b/', 'c'}"),
    ("path", "join {'a', 'b', '/c', 'd'}"),
    ("path", "join {'a', 'b'}"),
    ("path", "join {1, 2}"),
    ("path", "make_relative '/a/b', '/a/c/d', true"),
    ("path", "make_relative '/a/b', '/c', true"),
    ("path", "make_relative 'a', 'b', 'yes'"),
    ("path", "make_relative 'a/b', 'c', 1"),
    ("path", "normalize '../a'"),
    ("path", "normalize './'"),
    ("path", "normalize '/'"),
    ("path", "normalize '/./a'"),
    ("path", "normalize '//'"),
    ("path", "normalize '///'"),
    ("path", "normalize '//a'"),
    ("path", "normalize '/a'"),
    ("path", "normalize '/a/./.'"),
    ("path", "normalize '/a/b/c'"),
    ("path", "normalize 'a.d/b'"),
    ("path", "normalize 'a.d/b.e'"),
    ("path", "normalize 'a/'"),
    ("path", "normalize 'a/.'"),
    ("path", "normalize 'a/..'"),
    ("path", "normalize 'a/../b'"),
    ("path", "normalize 'a/./'"),
    ("path", "normalize 'a/./b'"),
    ("path", "normalize 'a/.bashrc'"),
    ("path", "normalize 'a//'"),
    ("path", "normalize 'a//b///c'"),
    ("path", "normalize 'a/b'"),
    ("path", "normalize 'a/b.'"),
    ("path", "normalize 'a/b/'"),
    ("path", "normalize 'a:b'"),
    ("path", "normalize 'x y/z.tar.gz'"),
    ("path", "normalize 'é/ü.md'"),
    ("path", "separators"),
    ("path", "split '//a'"),
    ("path", r#"split 'C:\\x\\y.z'"#),
    ("path", "split 'a:b'"),
    ("path", "split_search_path ''"),
    ("path", r#"split_search_path 'C:\\x\\y.z'"#),
    ("path", "split_search_path 'a:b'"),
    ("path", "treat strings"),
    ("system-environment", "xdg config"),
    ("system-environment", "xdg names"),
    ("system-environment", "xdg variables"),
];

/// Scrubs JSON-escaped Windows temp paths (`C:\\92\\92...\\92\\92lua-wave8b-<16 hex>`)
/// emitted by `mediabag.txt` probes (where Lua's `:gsub(dir, 'DIR')` misses
/// JSON-doubled backslashes) back to `DIR`, and updates the trailing Lua `gsub`
/// replacement count (`\" | integer:0` -> `\" | integer:<N>`) accordingly.
fn scrub_windows_mediabag_dir(text: &str) -> String {
    const MARKER: &str = r"\\92\\92lua-wave8b-";
    const ZERO_COUNT: &str = r#"\" | integer:0"#;
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut count = 0usize;
    while let Some(marker_pos) = rest.find(MARKER) {
        let hex_start = marker_pos + MARKER.len();
        let hex_end = hex_start + 16;
        let has_hex = rest
            .as_bytes()
            .get(hex_start..hex_end)
            .is_some_and(|slice| slice.iter().all(u8::is_ascii_hexdigit));
        let prefix = &rest[..marker_pos];
        let drive_start = prefix.rmatch_indices(r":\\92\\92").find_map(|(colon, _)| {
            let start = colon.checked_sub(1)?;
            if !prefix.as_bytes()[start].is_ascii_alphabetic() {
                return None;
            }
            let segment = &prefix[start..];
            (!segment.contains(['"', '\n', '\r']) && !segment.contains(r"\34")).then_some(start)
        });
        if let (true, Some(start)) = (has_hex, drive_start) {
            let before = &rest[..start];
            if count > 0
                && let Some(zero_at) = before.find(ZERO_COUNT)
            {
                out.push_str(&before[..zero_at]);
                out.push_str(&format!(r#"\" | integer:{count}"#));
                out.push_str(&before[zero_at + ZERO_COUNT.len()..]);
                count = 0;
            } else {
                out.push_str(before);
            }
            out.push_str("DIR");
            count += 1;
            rest = &rest[hex_end..];
            if let Some(after_sep) = rest.strip_prefix(r"\\92\\92") {
                out.push('/');
                rest = after_sep;
            }
        } else {
            out.push_str(&rest[..hex_start]);
            rest = &rest[hex_start..];
        }
    }
    if count > 0
        && let Some(zero_at) = rest.find(ZERO_COUNT)
    {
        out.push_str(&rest[..zero_at]);
        out.push_str(&format!(r#"\" | integer:{count}"#));
        out.push_str(&rest[zero_at + ZERO_COUNT.len()..]);
    } else {
        out.push_str(rest);
    }
    out
}

/// Normalizes Windows drive prefixes (`"C:"`) to Unix `"//"` on `zip-files`
/// probes that inspect `e.path:sub(1,2)` of an absolute temporary file path.
fn normalize_windows_zip_drive_prefix(text: &str) -> String {
    let mut out = text.to_owned();
    for probe in [r#"read entry => \""#, r#"read location => \""#] {
        let mut cursor = 0;
        while let Some(rel) = out[cursor..].find(probe) {
            let start = cursor + rel + probe.len();
            let bytes = out.as_bytes();
            if bytes
                .get(start..start + 4)
                .is_some_and(|b| b[0].is_ascii_alphabetic() && &b[1..4] == br#":\""#)
            {
                out.replace_range(start..start + 2, "//");
            }
            cursor = start;
        }
    }
    out
}

/// Replaces Windows MSVC `%p` pointer addresses (`Type: 00000228287E3F58`)
/// with `Type: ADDR` to match Unix `0x%x+` address scrubbing in the oracle.
fn normalize_msvc_pointers(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        if i + 18 <= bytes.len()
            && bytes[i] == b':'
            && bytes[i + 1] == b' '
            && bytes[i + 2..i + 18].iter().all(u8::is_ascii_hexdigit)
            && !bytes.get(i + 18).is_some_and(u8::is_ascii_hexdigit)
            && &bytes[i + 2..i + 18] != b"0000000000000000"
        {
            out.push_str(": ADDR");
            i += 18;
            continue;
        }
        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Removes the differences of the operating system and the file system
/// from a result, on the oracle side and on the program side.
///
/// - The C library prints a null pointer as `0x0` on macOS and as
///   `(nil)` on Linux, so `userdata: (nil)` becomes `userdata: 0x0`.
///   The `json` probe replaces `0x%x+` with `ADDR` in that text, so the
///   Linux result `userdata: (nil)" | integer:0` becomes the macOS result
///   `userdata: ADDR" | integer:1` before that replacement.
/// - `unlink` on a folder fails with `EISDIR` on Linux and with `EPERM`
///   on macOS, so the Linux message becomes the macOS message.
fn normalize_platform(text: &str) -> String {
    let text = text
        .replace(
            r#"userdata: (nil)\" | integer:0"#,
            r#"userdata: ADDR\" | integer:1"#,
        )
        .replace(
            r#"userdata: (nil)" | integer:0"#,
            r#"userdata: ADDR" | integer:1"#,
        )
        .replace(
            r#"userdata: 0000000000000000\" | integer:0"#,
            r#"userdata: ADDR\" | integer:1"#,
        )
        .replace(
            r#"userdata: 0000000000000000" | integer:0"#,
            r#"userdata: ADDR" | integer:1"#,
        )
        .replace("userdata: (nil)", "userdata: 0x0")
        .replace("userdata: 0000000000000000", "userdata: 0x0")
        .replace(
            "removeLink: inappropriate type (Is a directory)",
            "removeLink: permission denied (Operation not permitted)",
        )
        .replace(
            "removeLink: permission denied (Access is denied.)",
            "removeLink: permission denied (Operation not permitted)",
        );
    let text = if cfg!(windows) {
        let text = text.replace(r#"TMP\\92"#, "TMP/");
        let text = scrub_windows_mediabag_dir(&text);
        normalize_windows_zip_drive_prefix(&text)
    } else {
        text
    };
    normalize_msvc_pointers(&text)
}

#[test]
fn platform_differences_are_removed_on_both_sides() {
    assert_eq!(
        normalize_platform("integer:3=userdata userdata: (nil), x"),
        "integer:3=userdata userdata: 0x0, x"
    );
    assert_eq!(
        normalize_platform(r#"true | \"userdata: (nil)\" | integer:0\n"#),
        r#"true | \"userdata: ADDR\" | integer:1\n"#
    );
    assert_eq!(
        normalize_platform("b: removeLink: inappropriate type (Is a directory)"),
        "b: removeLink: permission denied (Operation not permitted)"
    );
    assert_eq!(
        normalize_platform("b: removeLink: permission denied (Access is denied.)"),
        "b: removeLink: permission denied (Operation not permitted)"
    );
    assert_eq!(
        normalize_platform("ListAttributes: 00000228287E3F58"),
        "ListAttributes: ADDR"
    );
    assert_eq!(
        normalize_platform("integer:3=userdata userdata: 0000000000000000, x"),
        "integer:3=userdata userdata: 0x0, x"
    );
    assert_eq!(
        scrub_windows_mediabag_dir(
            r#"loaded message => \"{\\34for\\34:\\34C:\\92\\92Users\\92\\92RUNNER~1\\92\\92AppData\\92\\92Local\\92\\92Temp\\92\\92lua-wave8b-8a363fd7c1dc7c23/loaded.txt\\34,\\34from\\34:\\34C:\\92\\92Users\\92\\92RUNNER~1\\92\\92AppData\\92\\92Local\\92\\92Temp\\92\\92lua-wave8b-8a363fd7c1dc7c23/loaded.txt\\34,\\34pretty\\34:\\34Loaded C:\\92\\92Users\\92\\92RUNNER~1\\92\\92AppData\\92\\92Local\\92\\92Temp\\92\\92lua-wave8b-8a363fd7c1dc7c23/loaded.txt from C:\\92\\92Users\\92\\92RUNNER~1\\92\\92AppData\\92\\92Local\\92\\92Temp\\92\\92lua-wave8b-8a363fd7c1dc7c23/loaded.txt\\34}\" | integer:0\nextract message => \"{\\34path\\34:\\34C:\\92\\92Users\\92\\92RUNNER~1\\92\\92AppData\\92\\92Local\\92\\92Temp\\92\\92lua-wave8b-8a363fd7c1dc7c23\\92\\92sub/a.txt\\34,\\34pretty\\34:\\34Extracting C:\\92\\92Users\\92\\92RUNNER~1\\92\\92AppData\\92\\92Local\\92\\92Temp\\92\\92lua-wave8b-8a363fd7c1dc7c23\\92\\92sub/a.txt...\\34}\" | integer:0"#
        ),
        r#"loaded message => \"{\\34for\\34:\\34DIR/loaded.txt\\34,\\34from\\34:\\34DIR/loaded.txt\\34,\\34pretty\\34:\\34Loaded DIR/loaded.txt from DIR/loaded.txt\\34}\" | integer:4\nextract message => \"{\\34path\\34:\\34DIR/sub/a.txt\\34,\\34pretty\\34:\\34Extracting DIR/sub/a.txt...\\34}\" | integer:2"#
    );
    assert_eq!(
        normalize_windows_zip_drive_prefix(
            r#"read entry => \"C:\" | \"/f\" | \"zip\"\nread location => \"D:\"\n"#
        ),
        r#"read entry => \"//\" | \"/f\" | \"zip\"\nread location => \"//\"\n"#
    );
}

/// The lines `# known ISSUE FILTER LABEL` of a matrix file: the probes
/// that differ from the oracle for the reason of the row `ISSUE`.
fn known_probes(cases: &str) -> Vec<(&str, &str)> {
    cases
        .lines()
        .filter_map(|line| line.strip_prefix("# known "))
        .map(|rest| {
            let mut words = rest.splitn(3, ' ');
            let (Some(_issue), Some(filter), Some(label)) =
                (words.next(), words.next(), words.next())
            else {
                panic!("bad known line: {rest}");
            };
            (filter, label)
        })
        .collect()
}

/// The probe lines of a matrix run (the code block that the filter
/// returns), by label.
fn probe_lines(output: &(i32, String)) -> Option<HashMap<String, String>> {
    if output.0 != 0 {
        return None;
    }
    let doc = json::from_json(&output.1).ok()?;
    let Some(weavon_ast::Block::CodeBlock(b)) = doc.blocks.first() else {
        return None;
    };
    let (_, text) = &**b;
    Some(
        text.lines()
            .filter_map(|line| {
                let at = [" => ", " !! "]
                    .iter()
                    .filter_map(|sep| line.find(sep))
                    .min()?;
                Some((line[..at].to_owned(), line[at..].to_owned()))
            })
            .collect(),
    )
}

/// Compares a run probe by probe: each label of `known` must differ from
/// the oracle, `skipped` probes are platform-inapplicable and ignored, and
/// each other probe must be equal.
fn compare_probes_with_skipped(
    result: &(i32, String),
    record: &(i32, String),
    known: &[&str],
    skipped: &[&str],
) -> Vec<String> {
    let (Some(mine), Some(oracle)) = (probe_lines(result), probe_lines(record)) else {
        return vec![format!(
            "no probe lines\n  oracle: exit {} {}\n  weavon: exit {} {}",
            record.0,
            excerpt(&record.1, &result.1),
            result.0,
            excerpt(&result.1, &record.1),
        )];
    };
    let mut failures = Vec::new();
    let mut labels: Vec<&String> = oracle.keys().chain(mine.keys()).collect();
    labels.sort();
    labels.dedup();
    for label in labels {
        if skipped.contains(&label.as_str()) {
            continue;
        }
        let equal = mine.get(label) == oracle.get(label);
        let is_known = known.contains(&label.as_str());
        if is_known && equal {
            failures.push(format!(
                "probe {label}: equal now; remove it from KNOWN of the tool"
            ));
        } else if !is_known && !equal {
            let empty = String::new();
            let (theirs, ours) = (
                oracle.get(label).unwrap_or(&empty),
                mine.get(label).unwrap_or(&empty),
            );
            failures.push(format!(
                "probe {label}\n  oracle: {}\n  weavon: {}",
                excerpt(theirs, ours),
                excerpt(ours, theirs)
            ));
        }
    }
    for label in known {
        if !oracle.contains_key(*label) {
            failures.push(format!("probe {label}: not in the matrix"));
        }
    }
    failures
}

fn floor_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn ceil_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx < s.len() && !s.is_char_boundary(idx) {
        idx += 1;
    }
    idx
}

/// Returns the part of `text` near its first difference from `other`, so
/// that a failure stays short.
fn excerpt(text: &str, other: &str) -> String {
    let start = text
        .char_indices()
        .zip(other.chars())
        .find(|((_, a), b)| a != b)
        .map_or(text.len().min(other.len()), |((index, _), _)| index);
    let from = floor_char_boundary(text, start.saturating_sub(80));
    let to = ceil_char_boundary(text, start + 160);
    format!("[at {start}] {}", text[from..to].trim_end())
}

/// The cases of the script entrances that differ from the oracle for a
/// reason that a row of `docs/ISSUES.md` records.
const KNOWN_SCRIPTS: [(&str, &str); 0] = [];

/// One case of `scripts.txt`: the name, the kind, the arguments, the
/// script and the input.
struct ScriptCase<'a> {
    name: &'a str,
    kind: &'a str,
    arguments: Vec<String>,
    script: String,
    input: String,
}

fn script_cases(text: &str) -> Vec<ScriptCase<'_>> {
    let mut cases = Vec::new();
    let mut part: Option<&mut String> = None;
    let mut parts: Vec<(&str, String, String)> = Vec::new();
    for line in text.split_inclusive('\n') {
        if let Some(header) = line.strip_prefix("@@@ case ") {
            parts.push((header.trim_end(), String::new(), String::new()));
            part = None;
        } else if line == "--- script\n" {
            part = parts.last_mut().map(|(_, script, _)| script);
        } else if line == "--- input\n" {
            part = parts.last_mut().map(|(_, _, input)| input);
        } else if let Some(text) = part.as_mut() {
            text.push_str(line);
        }
    }
    for (header, script, input) in parts {
        let mut words = header.split(' ');
        let name = words.next().unwrap();
        let kind = words.next().unwrap();
        cases.push(ScriptCase {
            name,
            kind,
            arguments: words.map(str::to_owned).collect(),
            script,
            input,
        });
    }
    cases
}

/// The environment that the program gives a script: the registry and the
/// option defaults of the command line.
fn script_environment() -> FilterEnvironment {
    let mut environment = FilterEnvironment::new("");
    with_registry(&mut environment);
    environment.input_files = vec!["in.txt".into()];
    environment.reader_options.columns = 72;
    environment.writer_options.columns = 72;
    environment
}

/// Runs one case as the program does and returns the exit code and the
/// output: the standard output (or the file of an interpreter case) for
/// the exit code 0, else the error text.
fn run_script_case(case: &ScriptCase, folder: &std::path::Path) -> (i32, String) {
    let script = LuaFilter {
        path: "s.lua",
        source: case.script.as_bytes(),
    };
    let mut context = Context::pure();
    let output = match case.kind {
        "reader" => weavon_lua::CustomScript::load(&script, script_environment(), &mut context)
            .and_then(|mut reader| {
                let options = script_environment().reader_options;
                let doc = match reader.reader_kind()? {
                    weavon_lua::ScriptKind::Text => {
                        let sources = Sources(vec![Source {
                            name: "in.txt".into(),
                            text: case.input.as_str().into(),
                        }]);
                        reader.read_text(&sources, &options, &[], &mut context)?
                    }
                    weavon_lua::ScriptKind::Binary => {
                        reader.read_binary(case.input.as_bytes(), &options, &[], &mut context)?
                    }
                };
                Ok(json::to_json(&doc) + "\n")
            }),
        "writer" => weavon_lua::CustomScript::load(&script, script_environment(), &mut context)
            .and_then(|mut writer| {
                let kind = writer.writer_kind()?;
                let Some(Reader::Text(native)) = weavon_native::reader("native") else {
                    panic!("no native reader");
                };
                let doc = native.read(
                    &Sources::from_text(&case.input),
                    &ReaderOptions::default(),
                    &mut context,
                )?;
                let options = script_environment().writer_options;
                let names: Vec<weavon_ast::Text> = Vec::new();
                match writer.write(kind, &doc, &options, &names, &mut context)? {
                    Output::Text(mut text) => {
                        if !text.ends_with('\n') {
                            text.push('\n');
                        }
                        Ok(text.into_string())
                    }
                    Output::Binary(bytes) => Ok(String::from_utf8(bytes).unwrap()),
                }
            }),
        "lua" => {
            let out = folder.join(format!("{}.txt", case.name));
            let mut arguments = vec![out.display().to_string()];
            arguments.extend(case.arguments.iter().cloned());
            let invocation = weavon_lua::Invocation {
                program: "pandoc lua",
                options: &[],
                script: Some("s.lua"),
                arguments: &arguments,
            };
            weavon_lua::run_script(&script, &invocation, &script_environment(), &mut context)
                .map(|()| std::fs::read_to_string(&out).unwrap().replace("\r\n", "\n"))
        }
        other => panic!("unknown kind {other}"),
    };
    match output {
        Ok(text) => (0, text),
        Err(error) => (error.exit_code(), format!("{error}\n")),
    }
}

#[test]
fn temporary_directories_are_independent_and_removed_on_panic() {
    let first = support::TempDir::new();
    let second = support::TempDir::new();
    let path = first.path().to_owned();
    std::fs::create_dir(path.join("nested")).unwrap();
    let result = std::panic::catch_unwind(move || {
        let _folder = first;
        panic!("script failed");
    });
    assert!(result.is_err());
    assert!(!path.try_exists().unwrap());
    assert!(second.path().is_dir());
    let other = second.path().to_owned();
    drop(second);
    assert!(!other.try_exists().unwrap());
}

/// The entrances for the command line give the output, the error texts
/// and the exit codes of `pandoc -f s.lua`, `pandoc -t s.lua` and
/// `pandoc lua s.lua` (`tools/script-matrix.py`).
#[test]
fn each_script_case_gives_the_result_of_the_oracle() {
    let cases = include_str!("replay/scripts.txt");
    let mut expected = HashMap::new();
    for (header, body) in sections(include_str!("replay/scripts-expected.txt")) {
        let [name, exit] = header.as_slice() else {
            panic!("bad header: {header:?}");
        };
        expected.insert(name.to_string(), (exit.parse::<i32>().unwrap(), body));
    }
    let folder = support::TempDir::new();
    let cases = script_cases(cases);
    assert!(cases.len() >= 30, "{} cases", cases.len());
    let mut failures = Vec::new();
    for case in &cases {
        let record = expected
            .get(case.name)
            .unwrap_or_else(|| panic!("{}: no oracle result", case.name));
        let result = run_script_case(case, folder.path());
        let known = KNOWN_SCRIPTS.iter().find(|(name, _)| *name == case.name);
        match (known, result == *record) {
            (Some((_, issue)), true) => {
                failures.push(format!(
                    "{}: equal now; remove {issue} from KNOWN_SCRIPTS",
                    case.name
                ));
            }
            (None, false) => failures.push(format!(
                "{}\n  oracle: exit {} {}\n  weavon: exit {} {}",
                case.name,
                record.0,
                excerpt(&record.1, &result.1),
                result.0,
                excerpt(&result.1, &record.1)
            )),
            _ => {}
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} cases differ:\n{}",
        failures.len(),
        cases.len(),
        failures.join("\n")
    );
}

/// Exact <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> compatibility cases: `xpcall` with `debug.traceback` has
/// no bottom `[C]: in ?` frame, `pandoc.template.compile` defaults the source
/// name to `"templates/default"`, `pandoc.template.apply` raises plain Lua
/// strings on argument and render errors, and `pandoc.system.command` spawn
/// failures print Pandoc's `pandoc: ` prefix and `HasCallStack backtrace:` block.
#[test]
fn pandoc_3_14_compat_cases_match_oracle_bytes() {
    let empty_doc = r#"{"pandoc-api-version":[1,23,1,2],"meta":{},"blocks":[]}"#;

    // 7a: xpcall(..., debug.traceback) omits any synthetic `[C]: in ?` wrapper frame.
    let tb_source = r#"
local ok, tb = xpcall(function() local x = nil; return x.y end, debug.traceback)
function Pandoc(doc)
  local ok2, tb2 = xpcall(function() error("in-cb") end, debug.traceback)
  return pandoc.Pandoc({pandoc.CodeBlock(tostring(ok) .. "\n" .. tb .. "\n---\n" .. tostring(ok2) .. "\n" .. tb2)})
end
"#;
    let (rc, out) = run("tb", tb_source, "empty", empty_doc, |_| {});
    assert_eq!(rc, 0, "{out}");
    let doc = json::from_json(out.trim()).unwrap();
    let Block::CodeBlock(cb) = &doc.blocks[0] else {
        panic!("expected CodeBlock, got {:?}", doc.blocks[0]);
    };
    let expected_tb = "false\ntb.lua:2: attempt to index a nil value (local 'x')\n\
stack traceback:\n\
\ttb.lua:2: in function <tb.lua:2>\n\
\t[C]: in function 'xpcall'\n\
\ttb.lua:2: in main chunk\n\
---\n\
false\ntb.lua:4: in-cb\n\
stack traceback:\n\
\t[C]: in function 'error'\n\
\ttb.lua:4: in function <tb.lua:4>\n\
\t[C]: in function 'xpcall'\n\
\ttb.lua:4: in function 'Pandoc'";
    assert_eq!(cb.1.as_str(), expected_tb);

    // 7b + Item 1: compile default name is `"templates/default"` (PandocError),
    // while apply raises plain Lua strings for argument, parse, and limit errors.
    let tpl_source = r#"
local ok_c, err_c = pcall(pandoc.template.compile, "$if(x)$")
local ok_a1, err_a1 = pcall(pandoc.template.apply, 5, {})
local ok_a2, err_a2 = pcall(pandoc.template.apply, "$if(x)$", {})
local ok_a3, err_a3 = pcall(pandoc.template.apply, pandoc.template.compile("$x$"), 5)
function Pandoc()
  return pandoc.Pandoc({pandoc.CodeBlock(table.concat({
    tostring(ok_c) .. "|" .. type(err_c) .. "|" .. pandoc.utils.type(err_c) .. "|" .. tostring(err_c),
    tostring(ok_a1) .. "|" .. type(err_a1) .. "|" .. tostring(err_a1),
    tostring(ok_a2) .. "|" .. type(err_a2) .. "|" .. tostring(err_a2),
    tostring(ok_a3) .. "|" .. type(err_a3) .. "|" .. tostring(err_a3),
  }, "\n===\n"))})
end
"#;
    let (rc, out) = run("tpl", tpl_source, "empty", empty_doc, |_| {});
    assert_eq!(rc, 0, "{out}");
    let doc = json::from_json(out.trim()).unwrap();
    let Block::CodeBlock(cb) = &doc.blocks[0] else {
        panic!("expected CodeBlock, got {:?}", doc.blocks[0]);
    };
    let parts: Vec<&str> = cb.1.as_str().split("\n===\n").collect();
    assert_eq!(parts.len(), 4);
    assert_eq!(
        parts[0],
        "false|userdata|PandocError|\"templates/default\" (line 1, column 8):\nunexpected end of input\nexpecting \"\\n\", \"\\r\\n\", \"\\r\", \"$--\", \"$\", \"${\" or \"$$\""
    );
    assert_eq!(
        parts[1],
        "false|string|Template expected, got number\n\twhile retrieving function argument template\n\twhile retrieving arguments for function apply"
    );
    assert_eq!(
        parts[2],
        "false|string|\"templates/default.custom\" (line 1, column 8):\nunexpected end of input\nexpecting \"\\n\", \"\\r\\n\", \"\\r\", \"$--\", \"$\", \"${\" or \"$$\"\n\twhile retrieving function argument template\n\twhile retrieving arguments for function apply"
    );
    assert_eq!(
        parts[3],
        "false|string|table expected, got number\n\twhile retrieving Map\n\twhile retrieving function argument context\n\twhile retrieving arguments for function apply"
    );

    // 7c: `pandoc.system.command` spawn failure matches <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> fatal stderr.
    let (rc, err) = run(
        "s_cmd_missing",
        r#"print(pcall(pandoc.system.command, "no-such-cmd-zz", {}))"#,
        "empty",
        empty_doc,
        |_| {},
    );
    assert_eq!(rc, 1);
    #[cfg(unix)]
    assert_eq!(
        err,
        concat!(
            "pandoc: no-such-cmd-zz: readCreateProcessWithExitCode: posix_spawnp: does not exist (No such file or directory)\n",
            "HasCallStack backtrace:\n",
            "  collectBacktraces, called at libraries/ghc-internal/src/GHC/Internal/Exception.hs:169:13 in ghc-internal:GHC.Internal.Exception\n",
            "  toExceptionWithBacktrace, called at libraries/ghc-internal/src/GHC/Internal/IO.hs:260:11 in ghc-internal:GHC.Internal.IO\n",
            "  throwIO, called at libraries/ghc-internal/src/GHC/Internal/IO/Exception.hs:315:19 in ghc-internal:GHC.Internal.IO.Exception\n",
            "  ioException, called at libraries/ghc-internal/src/GHC/Internal/IO/Exception.hs:319:20 in ghc-internal:GHC.Internal.IO.Exception\n\n\n",
        )
    );
    #[cfg(not(unix))]
    {
        assert!(err.starts_with("pandoc: no-such-cmd-zz: readCreateProcessWithExitCode: posix_spawnp: does not exist ("), "{err}");
        assert!(err.contains("HasCallStack backtrace:"), "{err}");
    }
}
