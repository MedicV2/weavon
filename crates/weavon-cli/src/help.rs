//! `weavon help [COMMAND | --all]` in native mode.

use crate::subcommands::Subcommand;
use std::fmt::Write as _;
use weavon::ast::json::JsonWriter;
use weavon::ast::slicing::SliceExt as _;
use weavon::error::pandoc_exit_codes;
use weavon::shared::IntoText;
use weavon::{Error, Result};

use crate::cold_text::{LOCAL_CONVERT_HELP, local};
#[cfg(feature = "server")]
use crate::write_native_server_help;
use crate::{info, licenses, native, subcommands, write_stdout, write_stdout_text};

pub(crate) fn run(arguments: &[String]) -> Result<i32> {
    let Some(topic) = arguments.first().map(String::as_str) else {
        write_stdout_text(&info::native_help())?;
        return Ok(0);
    };
    if topic == "exit-codes" {
        let mut out = String::new();
        for &(name, code) in EXIT_CODES {
            let _ = writeln!(out, "{code} {name}");
        }
        let _ = writeln!(
            out,
            "\n--compat=pandoc uses the exit codes of Pandoc {}.",
            weavon::PANDOC_VERSION
        );
        for (name, code) in pandoc_exit_codes() {
            let _ = writeln!(out, "{code} {name}");
        }
        write_stdout_text(&out)?;
        return Ok(0);
    }
    if matches!(topic, "--all" | "all") {
        write_stdout_text(&info::native_help_all())?;
        return Ok(0);
    }
    if weavon::ast::is_name!(topic, "help" | "-h" | "--help") {
        write_stdout_text("Usage: weavon help [COMMAND | --all]\n\n")?;
        write_stdout_text(&info::native_help())?;
        return Ok(0);
    }
    if matches!(topic, "licenses" | "licences") {
        return licenses::run(arguments.at(1..));
    }
    if topic == "version" {
        write_stdout(
            b"Usage: weavon version\n\nPrints the Weavon version, features, and default user data directory.\nIf a regular file named 'version' exists in the current directory, weavon converts that file instead.\nUse 'weavon --version' to always print the version.\n",
        )?;
        return Ok(0);
    }
    if topic == "convert" {
        write_stdout(local(LOCAL_CONVERT_HELP).as_bytes())?;
        return Ok(0);
    }
    #[cfg(feature = "server")]
    if matches!(topic, "server" | "serve") {
        write_native_server_help("weavon")?;
        return Ok(0);
    }
    if let Some(command) = subcommands::Subcommand::from_name(topic)
        .or_else(|| subcommands::Subcommand::from_alias(topic).map(|(command, _)| command))
    {
        write_stdout(command.usage().as_bytes())?;
        return Ok(0);
    }
    Err(unknown(topic))
}

fn unknown(topic: &str) -> Error {
    let hint = native::hints::subcommand_hint(topic)
        .map(|near| weavon_data::concat3("\nhint: did you mean 'weavon help ", near, "'?"))
        .unwrap_or_else(|| "\nhint: run 'weavon --help' to list available commands".to_owned());
    Error::Option(weavon_data::concat4("error: unknown command '", topic, "'", &hint).into_text())
}

const EXIT_CODES: &[(&str, i32)] = &[
    ("ok", 0),
    ("usage", 6),
    ("input", 1),
    ("output", 1),
    ("permission", 1),
    ("check", 1),
    ("partial", 1),
    ("cancelled", 4),
    ("limit", weavon::memory::MEMORY_EXIT_CODE),
    ("internal", 62),
];

pub(crate) fn json(topic: Option<&str>) -> Result<i32> {
    let mut w = JsonWriter::new();
    let mut found = topic.is_none() || topic == Some("exit-codes");
    w.object(|w| {
        w.field_usize("schema_version", 1)
            .field_str("version", weavon::WEAVON_VERSION);
        w.field("commands", |w| {
            w.array(|w| {
                info::commands(&mut |_, name, summary| {
                    if topic.is_none_or(|requested| requested == name) {
                        found = true;
                        command(w, name, summary);
                    }
                });
                if topic == Some("check") {
                    found = true;
                    command(w, "check", Subcommand::Check.summary());
                }
            });
        });
        w.field("exit_codes", |w| {
            w.object(|w| {
                for &(name, code) in EXIT_CODES {
                    w.field_i64(name, code.into());
                }
                w.field_str("pandoc_version", weavon::PANDOC_VERSION);
                w.field("pandoc", |w| {
                    w.object(|w| {
                        for (name, code) in pandoc_exit_codes() {
                            w.field_i64(name, code.into());
                        }
                    });
                });
            });
        });
    });
    if !found {
        return Err(unknown(topic.unwrap_or_default()));
    }
    let mut text = w.into_string();
    text.push('\n');
    write_stdout(text.as_bytes())?;
    Ok(0)
}

fn command(w: &mut JsonWriter, name: &str, summary: &str) {
    use weavon_data::cold;
    let usage = match name {
        "convert" => local(LOCAL_CONVERT_HELP),
        "server" => cold::get(cold::CLI_LIB_NATIVE_SERVER_HELP),
        _ => Subcommand::from_name(name).map_or("", Subcommand::usage),
    };
    let (arguments, example) = cold::lookup(cold::CLI_EXAMPLES, name)
        .and_then(|s| s.split_once('\t'))
        .unwrap_or_default();
    w.item(|w| {
        w.object(|w| {
            w.field_str("name", name)
                .field_str("summary", summary)
                .field_str("usage", usage.trim_end());
            w.field("arguments", |w| {
                w.array(|w| {
                    for arg in arguments.split_ascii_whitespace() {
                        w.item_str(arg);
                    }
                });
            });
            w.field("options", |w| {
                w.array(|w| {
                    let mut flags = vec!["--json", "--error-format", "--help", "--compat"];
                    collect_flags(&mut flags, usage);
                    let all;
                    if matches!(name, "convert" | "build" | "watch") {
                        all = crate::opts::help_text();
                        collect_flags(&mut flags, &all);
                        collect_flags(
                            &mut flags,
                            local(crate::cold_text::LOCAL_NATIVE_OPTIONS_HELP),
                        );
                    }
                    for flag in flags {
                        w.item_str(flag);
                    }
                });
            });
            w.field("examples", |w| {
                w.array(|w| {
                    w.item_str(&format!("weavon {name} {example}"));
                });
            });
        });
    });
}

fn collect_flags<'a>(flags: &mut Vec<&'a str>, text: &'a str) {
    for line in text.lines().map(str::trim_start) {
        if !line.starts_with(['-', '['])
            && !line.starts_with("Usage:")
            && !line.starts_with("weavon ")
        {
            continue;
        }
        let options = if line.starts_with('-') && !line.starts_with("--") {
            line
        } else {
            line.split_once("  ").map_or(line, |(options, _)| options)
        };
        for word in options.split_ascii_whitespace() {
            let word = word.trim_start_matches(['[', '(', '`']);
            if word.starts_with('-') {
                let end = word
                    .bytes()
                    .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-')
                    .count();
                let flag = &word[..end];
                if flag.len() > 1 && flag != "--" && !flags.contains(&flag) {
                    flags.push(flag);
                }
            }
        }
    }
}
