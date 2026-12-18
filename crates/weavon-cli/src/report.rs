use weavon::{Error, Result};

use crate::{help, stderr};

/// Selects the JSON output of native commands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum JsonMode {
    /// Keep the default output and error format.
    #[default]
    Off,
    /// Write errors as JSON on standard error.
    Errors,
    /// Also select JSON results where the command supports them.
    Output,
}

impl JsonMode {
    pub(crate) fn enabled(self) -> bool {
        self != Self::Off
    }

    pub(crate) fn take(args: &mut Vec<String>) -> Self {
        if !args
            .iter()
            .any(|arg| matches!(arg.as_str(), "--json" | "--error-format=json"))
        {
            return Self::Off;
        }
        let mut mode = Self::Off;
        let mut value = false;
        let mut options = true;
        args.retain(|arg| {
            if !options || std::mem::take(&mut value) {
                return true;
            }
            match arg.as_str() {
                "--" => options = false,
                "--json" => {
                    mode = Self::Output;
                    return false;
                }
                "--error-format=json" => {
                    if mode == Self::Off {
                        mode = Self::Errors;
                    }
                    return false;
                }
                _ => value = crate::opts::requires_value(arg),
            }
            true
        });
        mode
    }

    pub(crate) fn run(self, program: &str, explicit: bool, mut args: Vec<String>) -> Result<i32> {
        if self == Self::Output {
            let command = args.first().map(String::as_str).unwrap_or_default();
            let flag = match command {
                "--help" | "-h" => return help::json(None),
                "help"
                    if !matches!(
                        args.get(1).map(String::as_str),
                        Some("licenses" | "licences")
                    ) =>
                {
                    return help::json(args.get(1).map(String::as_str));
                }
                #[cfg(feature = "index")]
                "index" | "grep" | "read" => Some("--json"),
                "inspect" | "doctor" | "licenses" | "licences" => Some("--json"),
                "help" => {
                    args.push("--json".to_owned());
                    None
                }
                "check" | "audit" | "extract" => Some("--format=json"),
                "lint" => Some("--diagnostics=json"),
                _ => None,
            };
            if let Some(flag) = flag {
                args.insert(1, flag.to_owned());
            }
        }
        let status =
            crate::run_checked(program, weavon::CompatMode::Native, explicit, &args, self)?;
        if status == 1
            && matches!(
                args.first().map(String::as_str),
                Some("check" | "lint" | "audit")
            )
        {
            write_error(&weavon::error::ErrorRecord::new(
                "E_CHECK",
                "The document failed the checks.",
                None,
            ));
        }
        Ok(status)
    }
}

pub(crate) fn exit(error: &Error) -> i32 {
    failure(error, None);
    error.exit_code()
}

pub(crate) fn failure(error: &Error, address: Option<&str>) -> String {
    let message = error.message();
    write_error(&error.record(&message, address))
}

fn write_error(record: &weavon::error::ErrorRecord<'_>) -> String {
    let json = record.json();
    let _ = stderr::text(&weavon_data::concat2(&json, "\n"));
    json
}

pub(crate) fn partial(w: &mut weavon::ast::json::JsonWriter) {
    let record = weavon::error::ErrorRecord::new("E_PARTIAL", "Some items failed.", None);
    w.field("error", |w| {
        w.object(|w| record.write_fields(w));
    });
}
