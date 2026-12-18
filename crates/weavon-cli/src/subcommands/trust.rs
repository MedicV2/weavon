use weavon::{Host, Result};

use super::args::{Arg, Args};
use crate::native::trust::{PathStyle, RecordState, Store, config_identity, trust_file};

const KNOWN: &str = "help list remove";

pub(super) fn run(arguments: &[String]) -> Result<i32> {
    let mut args = Args::new("trust", KNOWN, arguments);
    let (mut list, mut remove, mut file) = (false, false, None);
    while let Some(arg) = args.next_arg() {
        match arg {
            Arg::Option(name, value) if name == "--list" => {
                args.flag(&name, value)?;
                list = true;
            }
            Arg::Option(name, value) if name == "--remove" => {
                args.flag(&name, value)?;
                remove = true;
            }
            Arg::Option(name, _) => return Err(args.unknown(&name)),
            Arg::Positional(path) if file.is_none() => file = Some(path),
            Arg::Positional(path) => return Err(args.extra(&path)),
        }
    }
    if list && (remove || file.is_some()) {
        return Err(crate::opt_err(
            "weavon trust: --list cannot be used with --remove or a file.",
        ));
    }
    let mut host = weavon::NativeHost;
    let store = Store::open(&mut host)
        .map_err(|message| crate::opt_err_fmt(format_args!("weavon trust: {message}")))?;
    let cwd = host
        .working_directory()
        .map(|cwd| cwd.as_str().to_owned())
        .unwrap_or_default();
    if list {
        return show_records(&store, &cwd, &mut host);
    }
    let path = match file {
        Some(path) => path,
        None => crate::native::config::discover(".", &mut host).ok_or_else(|| {
            crate::opt_err(
                "weavon trust: no weavon.yaml was found from this folder up to the folder with .git.",
            )
        })?,
    };
    if remove {
        let key = config_identity(&path, &mut host)
            .unwrap_or_else(|_| PathStyle::HOST.absolute(&path, &cwd));
        let removed = store
            .remove(&key, &mut host)
            .map_err(|message| crate::opt_err_fmt(format_args!("weavon trust: {message}")))?;
        let display = shown(&key, &cwd, &mut host);
        return if removed {
            write(&weavon::ast::join_text!(
                "Removed the trust of ",
                display,
                ".\n"
            ))
        } else {
            Err(crate::opt_err_fmt(format_args!(
                "weavon trust: {display} has no trust record."
            )))
        };
    }
    let recorded = trust_file(&path, &mut host)
        .map_err(|message| crate::opt_err_fmt(format_args!("weavon trust: {message}")))?;
    if recorded.stopped {
        crate::native::config::warn(
            "weavon trust stopped the search for Lua files at a limit. A script cannot load a Lua file that the record does not hold.",
        );
    }
    let mut text = weavon::ast::join_text!(
        "Trusted ",
        shown(&recorded.record.config.path, &cwd, &mut host),
        "\n"
    );
    for script in &recorded.scripts {
        text.push_str(&weavon::ast::join_text!(
            "Script: ",
            shown(script, &cwd, &mut host),
            "\n"
        ));
    }
    let scripts: Vec<&str> = recorded
        .record
        .scripts
        .iter()
        .map(|entry| entry.path.as_str())
        .collect();
    for entry in &recorded.record.lua {
        if !scripts.contains(&entry.path.as_str()) {
            text.push_str(&weavon::ast::join_text!(
                "Lua file: ",
                shown(&entry.path, &cwd, &mut host),
                "\n"
            ));
        }
    }
    if recorded.keys.is_empty() {
        text.push_str("The file has only data settings, which apply without trust.\n");
    } else {
        text.push_str(&weavon::ast::join_text!(
            "Settings that now apply: ",
            recorded.keys.join(", "),
            "\n"
        ));
    }
    write(&text)
}

fn shown(path: &str, cwd: &str, host: &mut dyn Host) -> String {
    weavon::terminal_text(&PathStyle::HOST.shown_on(path, cwd, host)).into_owned()
}

fn show_records(store: &Store, cwd: &str, host: &mut dyn Host) -> Result<i32> {
    let mut text = String::new();
    for found in store.all(host) {
        let record = match found {
            Ok(record) => record,
            Err(message) => {
                crate::native::config::warn(&message);
                continue;
            }
        };
        let state = match record.state(host) {
            RecordState::Missing => "  (missing)",
            RecordState::Changed => "  (changed)",
            RecordState::Same => "",
        };
        text.push_str(&format!(
            "{}{state}\n",
            shown(&record.config.path, cwd, host)
        ));
    }
    if text.is_empty() {
        text.push_str("No file is trusted.\n");
    }
    write(&text)
}

fn write(text: &str) -> Result<i32> {
    crate::write_stdout(text.as_bytes())?;
    Ok(0)
}
