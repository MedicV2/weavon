//! The result of `pandoc.system.xdg` on Windows.

use weavon_core::search_path::Platform;

use crate::path::rules;

const PLATFORM: Platform = Platform::Windows;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Found {
    One(String),
    Many(Vec<String>),
}

/// The directory of the kind `key` (`config`, `data`, `cache`, `state`,
/// `datadirs` or `configdirs`) on Windows, with the optional `file` below it.
/// A `file` that is a rooted path replaces the directory, and the result with
/// a `file` is normalised.
pub(crate) fn windows(
    key: &str,
    file: Option<&str>,
    variable: &dyn Fn(&str) -> Option<String>,
) -> Found {
    let known = |name: &str| variable(name).filter(|value| !value.is_empty());
    let base = weavon_ast::match_name! { key,
        "datadirs" | "configdirs" => {
            return Found::Many(vec![
                known("ProgramData").unwrap_or_else(|| r"C:\ProgramData".to_string()),
            ]);
        },
        "config" | "data" => (known("APPDATA"), r"AppData\Roaming"),
        _ => (known("LOCALAPPDATA"), r"AppData\Local"),
    };
    let directory = base.0.unwrap_or_else(|| {
        let home = known("USERPROFILE").unwrap_or_default();
        rules::combine(PLATFORM, &home, base.1)
    });
    match file.filter(|file| !file.is_empty()) {
        Some(file) => Found::One(rules::normalise(
            PLATFORM,
            &rules::combine(PLATFORM, &directory, file),
        )),
        None => Found::One(directory),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE: &str = include_str!("../tests/data/xdg-windows.tsv");

    fn variable(name: &str) -> Option<String> {
        match name {
            "APPDATA" => Some(r"C:\Users\runneradmin\AppData\Roaming".to_string()),
            "LOCALAPPDATA" => Some(r"C:\Users\runneradmin\AppData\Local".to_string()),
            "ProgramData" => Some(r"C:\ProgramData".to_string()),
            _ => None,
        }
    }

    fn expected(result: &str) -> Found {
        match result.strip_prefix('[') {
            Some(list) => Found::Many(
                list.trim_end_matches(']')
                    .split(',')
                    .map(|item| item.trim_matches('"').to_string())
                    .collect(),
            ),
            None => Found::One(result.trim_matches('"').to_string()),
        }
    }

    fn differences(kind: &str) -> Vec<String> {
        let mut found = Vec::new();
        for line in TABLE.lines() {
            let mut fields = line.split('\t');
            let (id, args, result) = (fields.next(), fields.next(), fields.next());
            let (Some(id), Some(args), Some(result)) = (id, args, result) else {
                panic!("a broken row: {line}");
            };
            if id.split('.').nth(1) != Some(kind) {
                continue;
            }
            let (key, file) = match args.split_once(',') {
                Some((key, file)) => (key, Some(file)),
                None => (args, None),
            };
            let got = windows(key, file, &variable);
            if got != expected(result) {
                found.push(format!("{id} {args:?}: expected {result}, got {got:?}"));
            }
        }
        found
    }

    macro_rules! xdg_tests {
        ($($name:ident: $kind:literal;)*) => {$(
            #[test]
            fn $name() {
                let found = differences($kind);
                assert!(found.is_empty(), "{} rows differ:\n{}", found.len(), found.join("\n"));
            }
        )*};
    }

    xdg_tests! {
        windows_xdg_config_is_the_roaming_folder: "config";
        windows_xdg_data_is_the_roaming_folder: "data";
        windows_xdg_cache_is_the_local_folder: "cache";
        windows_xdg_state_is_the_local_folder: "state";
        windows_xdg_datadirs_is_the_program_data_folder: "datadirs";
        windows_xdg_configdirs_is_the_program_data_folder: "configdirs";
    }
}
