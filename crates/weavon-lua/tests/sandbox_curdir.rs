//! The `curdir` writer variable of a Lua filter under `--sandbox`. Native mode
//! hides it. Compat mode keeps the working directory, as the oracle does.

#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "a failed step stops the test with a panic"
)]

mod support;

use std::process::Command;

use weavon_ast::{Block, Inline, Pandoc};
use weavon_core::{CompatMode, Context};
use weavon_lua::{FilterEnvironment, LuaFilter, apply_filter};

const FILTER: &str = r#"
function Pandoc()
  local curdir = PANDOC_WRITER_OPTIONS.variables.curdir
  return pandoc.Pandoc{pandoc.Plain{pandoc.Str(tostring(curdir))}}
end
"#;

fn printed_curdir(environment: &FilterEnvironment, compat: CompatMode) -> String {
    let filter = LuaFilter {
        path: "curdir.lua",
        source: FILTER.as_bytes(),
    };
    let mut doc = Pandoc::default();
    let mut context = Context::pure().with_compat(compat);
    apply_filter(&mut doc, &filter, environment, &mut context).unwrap();
    match doc.blocks.as_slice() {
        [Block::Plain(inlines)] => match inlines.as_slice() {
            [Inline::Str(text)] => text.to_string(),
            other => panic!("unexpected inlines: {other:?}"),
        },
        other => panic!("unexpected blocks: {other:?}"),
    }
}

fn oracle_curdir() -> Option<String> {
    let pandoc = std::env::var_os("WEAVON_ORACLE_PANDOC")?;
    let directory = support::TempDir::new();
    let path = directory.path().join("curdir.lua");
    std::fs::write(&path, FILTER).unwrap();
    let output = Command::new(pandoc)
        .args(["--sandbox", "-f", "markdown", "-t", "plain", "--wrap=none"])
        .arg("--lua-filter")
        .arg(&path)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    Some(String::from_utf8(output.stdout).unwrap().trim_end().into())
}

#[test]
fn sandbox_hides_curdir() {
    let environment = FilterEnvironment::sandboxed("plain");
    assert_eq!(printed_curdir(&environment, CompatMode::Native), "nil");
}

#[test]
fn compat_sandbox_keeps_the_curdir_of_pandoc() {
    let working_directory = std::env::current_dir().unwrap().display().to_string();
    let mut environment = FilterEnvironment::new("plain");
    environment.sandbox = true;
    let got = printed_curdir(&environment, CompatMode::Pandoc3_14);
    assert_eq!(got, working_directory);
    if let Some(expected) = oracle_curdir() {
        assert_eq!(got, expected);
    }
}
