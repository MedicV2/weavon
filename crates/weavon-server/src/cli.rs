use std::fmt;
use weavon_ast::slicing::SliceExt as _;

use crate::ServerConfig;

/// The action selected by the server arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerCliAction {
    /// Start the server with these settings.
    Run(ServerConfig),
    /// Write this help text to standard output.
    Help(String),
    /// Write this version text to standard output.
    Version(String),
}

/// A server argument error. The message ends with a newline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerArgError(String);

impl ServerArgError {
    /// Returns the Pandoc exit code for an option error.
    pub const fn exit_code(&self) -> i32 {
        6
    }
}

impl fmt::Display for ServerArgError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ServerArgError {}

const TRY_HELP: &str = "Try --help for more information.\n";

/// The local address of a native server with no `--host`. Only this
/// computer can connect to it.
pub const NATIVE_DEFAULT_BIND_ADDR: &str = "127.0.0.1";

enum OptionValue<'a> {
    Port(&'a str),
    Timeout(&'a str),
    Host(&'a str),
    Ui(&'a str),
    MaxMemory(&'a str),
    CorsAllowOrigin(&'a str),
    Help,
    Version,
}

fn long_option(name: &str, native: bool) -> Option<&'static str> {
    const COMPAT_NAMES: &[&str] = &["port", "timeout", "help", "version"];
    const NATIVE_NAMES: &[&str] = &[
        "port",
        "timeout",
        "host",
        "bind",
        "ui",
        "max-memory",
        "cors-allow-origin",
        "help",
        "version",
    ];
    let names = if native { NATIVE_NAMES } else { COMPAT_NAMES };
    let mut matches = names
        .iter()
        .copied()
        .filter(|option| !name.is_empty() && option.starts_with(name));
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

#[inline(never)]
fn push_option<'a>(
    name: &str,
    spelling: &str,
    attached: Option<&'a str>,
    args: &mut dyn Iterator<Item = &'a str>,
    options: &mut Vec<OptionValue<'a>>,
    errors: &mut String,
) {
    let value = weavon_ast::match_name! { name,
        "port" | "timeout" | "host" | "bind" | "ui" | "max-memory" | "cors-allow-origin" => {
            let Some(value) = attached.or_else(|| args.next()) else {
                let argument = if matches!(name, "host" | "bind") {
                    "ADDR"
                } else if name == "ui" {
                    "DIR"
                } else if name == "max-memory" {
                    "MIB"
                } else if name == "cors-allow-origin" {
                    "ORIGIN"
                } else {
                    "NUMBER"
                };
                errors.push_str(&format!(
                    "option `{spelling}' requires an argument {argument}\n"
                ));
                return;
            };
            weavon_ast::match_name! { name,
                "ui" => OptionValue::Ui(value),
                "port" => OptionValue::Port(value),
                "timeout" => OptionValue::Timeout(value),
                "max-memory" => OptionValue::MaxMemory(value),
                "cors-allow-origin" => OptionValue::CorsAllowOrigin(value),
                _ => OptionValue::Host(value),
            }
        },
        _ => {
            if attached.is_some() {
                errors.push_str(&weavon_data::concat3(
                    "option `",
                    spelling,
                    "' doesn't allow an argument\n",
                ));
                return;
            }
            if name == "help" {
                OptionValue::Help
            } else {
                OptionValue::Version
            }
        }
    };
    options.push(value);
}

/// Parses server options after the executable name or the `server` subcommand.
///
/// The options and the messages are those of `pandoc-server` 3.14, and the
/// server listens on all network interfaces (`0.0.0.0`).
pub fn parse_server_args(args: &[String]) -> Result<ServerCliAction, ServerArgError> {
    parse(args, false)
}

/// Parses the server options of native mode (`weavon server`).
///
/// Native mode adds `--host ADDR` and its alias `--bind ADDR`. With no
/// `--host`, the server listens on [`NATIVE_DEFAULT_BIND_ADDR`], so only
/// this computer can connect. `--host 0.0.0.0` accepts connections from
/// the network, for example in a container. The help text starts with
/// `Usage: weavon server`.
pub fn parse_native_server_args(args: &[String]) -> Result<ServerCliAction, ServerArgError> {
    parse(args, true)
}

fn parse(args: &[String], native: bool) -> Result<ServerCliAction, ServerArgError> {
    let mut args = args.iter().map(String::as_str);
    let mut options = Vec::new();
    let mut positionals = Vec::new();
    let mut errors = String::new();

    while let Some(arg) = args.next() {
        if arg == "--" {
            positionals.extend(args);
            break;
        }
        if let Some(long) = arg.strip_prefix("--") {
            let (name, attached) = long
                .split_once('=')
                .map_or((long, None), |(name, value)| (name, Some(value)));
            if let Some(option) = long_option(name, native) {
                push_option(
                    option,
                    &weavon_data::concat2("--", name),
                    attached,
                    &mut args,
                    &mut options,
                    &mut errors,
                );
            } else {
                errors.push_str(&weavon_data::concat3("Unknown option: ", arg, "\n"));
            }
        } else if let Some(short) = arg.strip_prefix('-').filter(|short| !short.is_empty()) {
            for (index, key) in short.char_indices() {
                let option = match key {
                    'p' => "port",
                    't' => "timeout",
                    'h' => "help",
                    'v' => "version",
                    _ => {
                        errors.push_str(&weavon_ast::join_text!("Unknown option: -", key, "\n"));
                        continue;
                    }
                };
                let takes_value = matches!(key, 'p' | 't');
                let attached = short.at(index + key.len_utf8()..);
                let attached = (takes_value && !attached.is_empty()).then_some(attached);
                push_option(
                    option,
                    &weavon_ast::join_text!("-", key),
                    attached,
                    &mut args,
                    &mut options,
                    &mut errors,
                );
                if takes_value {
                    break;
                }
            }
        } else {
            positionals.push(arg);
        }
    }

    if !errors.is_empty() {
        errors.push_str(TRY_HELP);
        return Err(ServerArgError(errors));
    }
    if !positionals.is_empty() {
        return Err(ServerArgError(weavon_ast::join_text!(
            "Unknown arguments: ",
            positionals.join(" "),
            "\n"
        )));
    }

    let mut config = ServerConfig::default();
    if native {
        config.bind_addr = NATIVE_DEFAULT_BIND_ADDR.into();
    }
    for option in options {
        match option {
            OptionValue::Help => {
                let mut help: String = weavon_data::cold::get(if native {
                    weavon_data::cold::SRV_CLI_NATIVE_HELP
                } else {
                    weavon_data::cold::SRV_CLI_HELP
                })
                .into();
                if native && !help.contains("native-only") {
                    help = help
                        .replace("(default 127.0.0.1)", "(default 127.0.0.1; native-only)")
                        .replace("same as --host", "same as --host (native-only)");
                }
                return Ok(ServerCliAction::Help(help));
            }
            OptionValue::Version => {
                return Ok(ServerCliAction::Version(weavon_ast::join_text!(
                    "weavon ",
                    weavon::WEAVON_VERSION,
                    " (compatible with Pandoc ",
                    weavon::PANDOC_VERSION,
                    ")\nFeatures: +server\n"
                )));
            }
            OptionValue::Port(value) => config.port = number(value)?,
            OptionValue::Timeout(value) => config.timeout_secs = number(value)?,
            OptionValue::MaxMemory(value) => {
                let limit = weavon::memory::MemoryLimit::parse_mib(value)
                    .map_err(|message| ServerArgError(weavon_ast::join_text!(message, "\n")))?;
                config.max_memory = Some(limit);
            }
            OptionValue::Ui(value) => {
                let Some(dir) = std::fs::canonicalize(value).ok().filter(|dir| dir.is_dir()) else {
                    return Err(ServerArgError(
                        "The --ui option requires an existing directory.\n".into(),
                    ));
                };
                config.ui = Some(dir);
            }
            OptionValue::Host(value) => {
                let value = value.trim();
                if value.is_empty() {
                    return Err(ServerArgError(
                        "option `--host' requires an address, for example 127.0.0.1 or 0.0.0.0\n"
                            .into(),
                    ));
                }
                config.bind_addr = value.into();
            }
            OptionValue::CorsAllowOrigin(value) => {
                if value.trim().is_empty() {
                    return Err(ServerArgError(
                        "option `--cors-allow-origin' requires an origin, for example https://app.example or *\n"
                            .into(),
                    ));
                }
                for entry in value.split(',') {
                    let origin = entry.trim();
                    if !crate::http::is_valid_cors_origin(origin) {
                        return Err(ServerArgError(format!(
                            "Invalid origin `{origin}' for `--cors-allow-origin'. Use an http:// or https:// origin, or *.\n"
                        )));
                    }
                    config.cors_allow_origins.push(origin.into());
                }
            }
        }
    }
    Ok(ServerCliAction::Run(config))
}

fn number<T: std::str::FromStr>(value: &str) -> Result<T, ServerArgError> {
    value
        .trim()
        .parse()
        .map_err(|_| ServerArgError(weavon_data::concat2(&*value, " is not a number\n")))
}

#[cfg(test)]
mod tests {

    use super::*;

    fn parse(args: &[&str]) -> Result<ServerCliAction, ServerArgError> {
        parse_server_args(&args.iter().map(|arg| (*arg).into()).collect::<Vec<_>>())
    }

    #[test]
    fn defaults_and_attached_values() {
        assert_eq!(
            parse(&[]),
            Ok(ServerCliAction::Run(ServerConfig::default()))
        );
        assert_eq!(
            parse(&["-p9342", "--timeout=0", "--por", "42"]),
            Ok(ServerCliAction::Run(ServerConfig {
                port: 42,
                timeout_secs: 0,
                ..ServerConfig::default()
            }))
        );
    }

    #[test]
    fn native_mode_listens_on_loopback_and_accepts_host_and_bind() {
        let native = |args: &[&str]| {
            parse_native_server_args(&args.iter().map(|arg| (*arg).into()).collect::<Vec<_>>())
        };
        let address = |action| match action {
            Ok(ServerCliAction::Run(config)) => config.bind_addr,
            other => unreachable!("{other:?}"),
        };
        assert_eq!(address(native(&[])), "127.0.0.1");
        assert_eq!(address(parse(&[])), "0.0.0.0");
        assert_eq!(address(native(&["--host", "0.0.0.0"])), "0.0.0.0");
        assert_eq!(address(native(&["--bind=::1", "-p0"])), "::1");
        assert_eq!(address(native(&["--ho=10.0.0.2"])), "10.0.0.2");
        let memory = |action| match action {
            Ok(ServerCliAction::Run(config)) => config.max_memory.map(|limit| limit.bytes()),
            other => unreachable!("{other:?}"),
        };
        assert_eq!(memory(native(&[])), None);
        assert_eq!(memory(native(&["--max-memory", "64"])), Some(64 << 20));
        assert_eq!(memory(native(&["--max-m=8"])), Some(8 << 20));
        assert!(native(&["--max-memory", "0"]).is_err());
        assert!(parse(&["--max-memory", "64"]).is_err());
        let Ok(ServerCliAction::Help(help)) = native(&["--help"]) else {
            unreachable!("native help");
        };
        assert!(
            help.starts_with("Usage: weavon server [OPTION...]\n"),
            "{help}"
        );
        assert!(
            help.contains("--host=ADDR")
                && help.contains("--bind=ADDR")
                && help.contains("native-only"),
            "{help}"
        );
        // Compat mode rejects `--host` and `--bind` to match `pandoc-server`.
        assert_eq!(
            parse(&["--host", "127.0.0.1"]).unwrap_err().to_string(),
            "Unknown option: --host\nTry --help for more information.\n"
        );
        assert_eq!(
            parse(&["--bind=::1"]).unwrap_err().to_string(),
            "Unknown option: --bind=::1\nTry --help for more information.\n"
        );
        assert_eq!(
            native(&["--host"]).unwrap_err().to_string(),
            "option `--host' requires an argument ADDR\nTry --help for more information.\n"
        );
        assert!(native(&["--host="]).is_err());

        let origins = |action| match action {
            Ok(ServerCliAction::Run(config)) => config.cors_allow_origins,
            other => unreachable!("{other:?}"),
        };
        assert!(origins(native(&[])).is_empty());
        assert_eq!(
            origins(native(&[
                "--cors-allow-origin",
                "https://app.example",
                "--cors-allow-origin=http://localhost:3000,http://127.0.0.1:8080",
            ])),
            vec![
                "https://app.example".to_owned(),
                "http://localhost:3000".to_owned(),
                "http://127.0.0.1:8080".to_owned(),
            ]
        );
        assert_eq!(
            origins(native(&["--cors-allow-origin=*"])),
            vec!["*".to_owned()]
        );
        assert!(native(&["--cors-allow-origin="]).is_err());
        assert!(native(&["--cors-allow-origin", "null"]).is_err());
        assert!(native(&["--cors-allow-origin", "https://app.example/path"]).is_err());
        assert_eq!(
            native(&["--cors-allow-origin"]).unwrap_err().to_string(),
            "option `--cors-allow-origin' requires an argument ORIGIN\nTry --help for more information.\n"
        );
        assert_eq!(
            parse(&["--cors-allow-origin", "https://app.example"])
                .unwrap_err()
                .to_string(),
            "Unknown option: --cors-allow-origin\nTry --help for more information.\n"
        );
        assert!(help.contains("--cors-allow-origin=ORIGIN"), "{help}");
    }

    #[test]
    fn validates_option_names_before_processing_values() {
        assert!(matches!(
            parse(&["--help", "-t", "abc"]),
            Ok(ServerCliAction::Help(_))
        ));
        for (args, diagnostic) in [
            (&["-t", "abc", "--help"][..], "abc is not a number\n"),
            (
                &["--help", "--bogus"],
                "Unknown option: --bogus\nTry --help for more information.\n",
            ),
            (&["file.md"], "Unknown arguments: file.md\n"),
            (
                &["--port"],
                "option `--port' requires an argument NUMBER\nTry --help for more information.\n",
            ),
        ] {
            let error = parse(args).unwrap_err();
            assert_eq!(error.exit_code(), 6);
            assert_eq!(error.to_string(), diagnostic);
        }
    }
}
