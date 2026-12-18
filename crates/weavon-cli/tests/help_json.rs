//! Checks the JSON help contract against the installed command list.

use std::collections::BTreeSet;
use std::process::{Command, Output};

use serde_json::Value;

type Result = std::result::Result<(), Box<dyn std::error::Error>>;

fn run(args: &[&str]) -> std::io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_weavon"))
        .args(args)
        .env_remove("WEAVON_COMPAT")
        .output()
}

fn help(args: &[&str]) -> std::result::Result<Value, Box<dyn std::error::Error>> {
    let out = run(args)?;
    assert!(out.status.success(), "{args:?} {out:?}");
    assert!(out.stderr.is_empty(), "{out:?}");
    let root: Value = serde_json::from_slice(&out.stdout)?;
    assert_eq!(root["schema_version"], 1);
    assert_eq!(root["version"], weavon::WEAVON_VERSION);
    Ok(root)
}

fn validate_command(command: &Value) -> Result {
    for key in ["name", "summary", "usage"] {
        assert!(!command[key].as_str().ok_or(key)?.is_empty());
    }
    for key in ["arguments", "options", "examples"] {
        for value in command[key].as_array().ok_or(key)? {
            assert!(!value.as_str().ok_or(key)?.is_empty());
        }
    }
    assert!(
        command["examples"][0]
            .as_str()
            .is_some_and(|line| line.starts_with("weavon "))
    );
    let options = command["options"].as_array().ok_or("options")?;
    let mut unique = BTreeSet::new();
    for option in options {
        let flag = option.as_str().ok_or("option")?;
        assert!(flag.starts_with('-') && unique.insert(flag), "{flag}");
    }
    assert!(unique.contains("--json") && unique.contains("--error-format"));
    Ok(())
}

#[test]
fn help_json_matches_the_screen_and_every_topic() -> Result {
    let screen = String::from_utf8(run(&["--help"])?.stdout)?;
    let root = help(&["--help", "--json"])?;
    let mut names = BTreeSet::new();
    for command in root["commands"].as_array().ok_or("commands")? {
        validate_command(command)?;
        let name = command["name"].as_str().ok_or("name")?;
        assert!(names.insert(name), "{name}");
        assert!(
            !command["examples"][0]
                .as_str()
                .ok_or("example")?
                .ends_with(' ')
        );
        if name == "server" {
            assert!(
                command["options"]
                    .as_array()
                    .ok_or("options")?
                    .iter()
                    .any(|flag| flag == "--ui")
            );
        }
        let single = help(&["help", name, "--json"])?;
        assert_eq!(single["commands"], serde_json::json!([command]));
        let usage = run(&["help", name])?;
        assert_eq!(
            command["usage"],
            String::from_utf8(usage.stdout)?.trim_end()
        );
        if matches!(name, "convert" | "build" | "watch") {
            let flags = command["options"].as_array().ok_or("options")?;
            for def in weavon_cli::opts::OPTIONS {
                for spelling in def.id.spellings().split('/') {
                    assert!(
                        flags.iter().any(|flag| flag == spelling),
                        "{name} {spelling}"
                    );
                }
            }
            for def in weavon_cli::native::native_options() {
                let long = format!("--{}", def.long);
                assert!(flags.iter().any(|flag| flag == &long), "{name} {long}");
                if let Some(c) = def.short {
                    let short = format!("-{c}");
                    assert!(flags.iter().any(|flag| flag == &short), "{name} {short}");
                }
            }
        }
    }
    let shown: BTreeSet<_> = screen
        .lines()
        .filter_map(|line| line.strip_prefix("    "))
        .filter_map(|line| line.split_ascii_whitespace().next())
        .collect();
    assert!(shown.contains("convert") && shown.contains("inspect"));
    assert_eq!(names, shown);
    for name in ["index", "grep", "read"] {
        assert_eq!(names.contains(name), cfg!(feature = "index"), "{name}");
    }
    assert_eq!(names.contains("edit"), cfg!(feature = "office-edit"));
    assert!(names.contains("pdf"));
    assert_eq!(names.contains("server"), cfg!(feature = "server"));
    assert!(!names.contains("scan"));
    assert_eq!(
        help(&["help", "check", "--json"])?["commands"][0]["name"],
        "check"
    );
    Ok(())
}

#[cfg(feature = "server")]
#[test]
fn native_server_help_uses_lf_in_each_form() -> Result {
    let json = help(&["help", "server", "--json"])?;
    let usage = json["commands"][0]["usage"].as_str().ok_or("usage")?;
    assert!(!usage.contains('\r'));
    for args in [["help", "server"], ["help", "serve"], ["server", "--help"]] {
        let out = run(&args)?;
        assert!(out.status.success(), "{args:?} {out:?}");
        assert_eq!(String::from_utf8(out.stdout)?.trim_end_matches('\n'), usage);
    }
    Ok(())
}

#[test]
fn exit_codes_match_the_json_table() -> Result {
    let root = help(&["--help", "--json"])?;
    let topic = help(&["help", "exit-codes", "--json"])?;
    let codes = &topic["exit_codes"];
    assert_eq!(*codes, root["exit_codes"]);
    let screen = String::from_utf8(run(&["help", "exit-codes"])?.stdout)?;
    assert!(screen.contains("--compat=pandoc") && screen.contains(weavon::PANDOC_VERSION));
    for (name, value) in [
        ("ok", 0),
        ("usage", 6),
        ("input", 1),
        ("output", 1),
        ("permission", 1),
        ("check", 1),
        ("partial", 1),
        ("cancelled", 4),
    ] {
        assert_eq!(codes[name], value);
        assert!(screen.contains(name));
    }
    assert_eq!(codes["pandoc"]["E_UNKNOWN_WRITER"], 22);
    Ok(())
}

#[test]
fn bad_topic_is_a_usage_error() -> Result {
    let out = run(&["help", "missing-command", "--json"])?;
    assert_eq!(out.status.code(), Some(6));
    assert!(out.stdout.is_empty());
    let error: Value = serde_json::from_slice(&out.stderr)?;
    assert_eq!(error["schema_version"], 1);
    assert_eq!(error["code"], "E_USAGE");
    assert_eq!(error["fix"], "weavon --help");
    assert!(
        error["message"]
            .as_str()
            .ok_or("message")?
            .contains("missing-command")
    );
    assert!(error.get("address").is_some_and(Value::is_null));
    Ok(())
}
