//! `weavon completions`: shell completion scripts for native mode.
//!
//! The scripts come from the option tables, the subcommand list and the
//! format lists of this program, so a new option or format needs no change
//! here. Weavon writes its own scripts. The scripts of Pandoc are GPL text.
//! `--bash-completion` keeps its compat-mode script.

use std::fmt::Write as _;
use weavon::ast::SortCold as _;

use weavon::Result;

use super::Subcommand;
use super::args::{Arg, Args};
use super::document::write_output;
use crate::info::{input_formats, output_formats};

const KNOWN: &str = "help";

/// The shells that have a script.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shell {
    Bash,
    Zsh,
    Fish,
    Powershell,
}

const SHELLS: [(&str, Shell); 4] = [
    ("bash", Shell::Bash),
    ("zsh", Shell::Zsh),
    ("fish", Shell::Fish),
    ("powershell", Shell::Powershell),
];

/// The command that installs the script of each shell, as [`USAGE`] shows
/// it. `weavon setup` prints the line of the current shell.
pub(super) const INSTALL: [(&str, &str); 4] = [
    (
        "bash",
        "weavon completions bash > ~/.local/share/bash-completion/completions/weavon",
    ),
    ("zsh", "weavon completions zsh > \"${fpath[1]}/_weavon\""),
    (
        "fish",
        "weavon completions fish > ~/.config/fish/completions/weavon.fish",
    ),
    ("powershell", "weavon completions powershell >> $PROFILE"),
];

/// What an option takes after its name.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Value {
    /// A flag, or an option whose value can only follow `=`.
    None,
    /// A file or a folder.
    Path,
    /// Text that the script cannot complete.
    Text,
    /// One word of a fixed list.
    Words(Vec<&'static str>),
}

/// One option with all its spellings (`-f`, `--from`, `-r`, `--read`).
#[derive(Debug)]
struct Flag {
    names: Vec<String>,
    value: Value,
}

/// The things that the scripts complete.
struct Model {
    commands: Vec<(&'static str, &'static str)>,
    flags: Vec<Flag>,
}

#[inline(never)]
pub(super) fn run(arguments: &[String]) -> Result<i32> {
    let mut args = Args::new("completions", KNOWN, arguments);
    let mut shell = None;
    while let Some(arg) = args.next_arg() {
        match arg {
            Arg::Option(name, _) => return Err(args.unknown(&name)),
            Arg::Positional(word) if shell.is_none() => shell = Some(parse_shell(&word)?),
            Arg::Positional(word) => return Err(args.extra(&word)),
        }
    }
    let shell = shell.ok_or_else(|| {
        crate::opt_err(
            "weavon completions: a SHELL is necessary (bash, zsh, fish or powershell).\n\
             Try weavon completions --help for more information.",
        )
    })?;
    write_output(None, script(shell, &model()).as_bytes())?;
    Ok(0)
}

fn parse_shell(word: &str) -> Result<Shell> {
    SHELLS
        .iter()
        .find(|(name, _)| *name == word)
        .map(|(_, shell)| *shell)
        .ok_or_else(|| {
            crate::opt_err_fmt(format_args!(
                "weavon completions: unknown shell '{word}'. Use bash, zsh, fish or powershell.\n\
                 Try weavon completions --help for more information."
            ))
        })
}

fn sorted(
    first: impl IntoIterator<Item = &'static str>,
    second: &[&'static str],
) -> Vec<&'static str> {
    let mut names: Vec<&'static str> = first.into_iter().chain(second.iter().copied()).collect();
    names.sort_cold();
    names.dedup();
    names
}

/// Returns the completion of the value of an option.
fn value_of(long: &str, arg: Option<&'static str>) -> Value {
    match long {
        "from" => {
            return Value::Words(sorted(
                input_formats(),
                weavon::formats::native_reader_names(),
            ));
        }
        "to" => {
            return Value::Words(sorted(
                output_formats(),
                weavon::formats::native_writer_names(),
            ));
        }
        "pdf-engine" => {
            return Value::Words(sorted(
                weavon_pdf::PDF_ENGINES.iter().copied(),
                &[weavon_pdf::EMBEDDED_ENGINE],
            ));
        }
        _ => {}
    }
    match arg {
        None => Value::None,
        Some("FILE" | "PATH" | "SCRIPTPATH" | "STYLE|FILE" | "DIRECTORY" | "DIR") => Value::Path,
        Some(words)
            if words.contains('|')
                && words.bytes().all(|b| {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || b"|-.".contains(&b)
                }) =>
        {
            Value::Words(words.split('|').collect())
        }
        Some(_) => Value::Text,
    }
}

fn model() -> Model {
    let mut commands: Vec<(&'static str, &'static str)> = vec![(
        "convert",
        "Convert files or stdin (explicit alias for default action)",
    )];
    commands.extend(
        Subcommand::ALL
            .iter()
            .filter(|command| !command.hidden())
            .filter(|command| super::index::built(**command))
            .map(|command| (command.name(), command.summary())),
    );
    if cfg!(feature = "server") {
        commands.push(super::SERVER);
    }
    let mut flags = vec![Flag {
        names: vec!["--compat".to_owned()],
        value: Value::Words(vec!["native", "pandoc-3.14", "pandoc-3.13"]),
    }];
    for def in crate::opts::OPTIONS {
        let arg = match def.arg() {
            crate::opts::Arg::Required(name) => Some(name),
            crate::opts::Arg::None | crate::opts::Arg::Optional(_) => None,
        };
        let names = def
            .short()
            .chars()
            .map(|c| format!("-{c}"))
            .chain(
                def.long_names()
                    .map(|name| weavon_data::concat2("--", name)),
            )
            .collect();
        let value = value_of(def.first_long(), arg);
        flags.push(Flag { names, value });
    }
    for def in crate::native::native_options() {
        let names = def
            .short
            .map(|c| format!("-{c}"))
            .into_iter()
            .chain(std::iter::once(weavon_data::concat2("--", def.long)))
            .collect();
        // An optional argument comes only after `=`, so the next word is
        // not its value.
        let value = if def.optional {
            Value::None
        } else {
            value_of(def.long, def.value)
        };
        flags.push(Flag { names, value });
    }
    Model { commands, flags }
}

fn script(shell: Shell, model: &Model) -> String {
    match shell {
        Shell::Bash => bash(model),
        Shell::Zsh => zsh(model),
        Shell::Fish => fish(model),
        Shell::Powershell => powershell(model),
    }
}

fn shell_names() -> String {
    SHELLS.map(|(name, _)| name).join(" ")
}

fn all_names(model: &Model) -> String {
    let names: Vec<&str> = model
        .flags
        .iter()
        .flat_map(|flag| flag.names.iter().map(String::as_str))
        .collect();
    names.join(" ")
}

fn command_names(model: &Model) -> String {
    let names: Vec<&str> = model.commands.iter().map(|(name, _)| *name).collect();
    names.join(" ")
}

fn bash(model: &Model) -> String {
    let mut cases = String::new();
    let mut takes_value = Vec::new();
    for flag in &model.flags {
        match &flag.value {
            Value::None => {}
            Value::Path | Value::Text => takes_value.extend(flag.names.iter().map(String::as_str)),
            Value::Words(words) => {
                let _ = writeln!(
                    cases,
                    "        {}) words=\"{}\" ;;",
                    flag.names.join("|"),
                    words.join(" ")
                );
            }
        }
    }
    let _ = writeln!(cases, "        {}) return 0 ;;", takes_value.join("|"));
    crate::cold_text::get(crate::cold_text::COMPLETIONS_BASH)
        .replace("__CASES__", &cases)
        .replace("__OPTIONS__", &all_names(model))
        .replace("__COMMANDS__", &command_names(model))
        .replace("__SHELLS__", &shell_names())
}

fn zsh(model: &Model) -> String {
    let mut commands = String::new();
    for (name, summary) in &model.commands {
        let _ = writeln!(commands, "    '{name}:{summary}'");
    }
    let mut cases = String::new();
    let mut paths = Vec::new();
    let mut texts = Vec::new();
    for flag in &model.flags {
        match &flag.value {
            Value::None => {}
            Value::Path => paths.extend(flag.names.iter().map(String::as_str)),
            Value::Text => texts.extend(flag.names.iter().map(String::as_str)),
            Value::Words(words) => {
                let _ = writeln!(
                    cases,
                    "    ({}) compadd -- {}; return ;;",
                    flag.names.join("|"),
                    words.join(" ")
                );
            }
        }
    }
    let _ = writeln!(cases, "    ({}) _files; return ;;", paths.join("|"));
    let _ = writeln!(cases, "    ({}) return 0 ;;", texts.join("|"));
    crate::cold_text::get(crate::cold_text::COMPLETIONS_ZSH)
        .replace("__COMMANDS__", &commands)
        .replace("__CASES__", &cases)
        .replace("__OPTIONS__", &all_names(model))
        .replace("__SHELLS__", &shell_names())
}

fn fish(model: &Model) -> String {
    let mut text =
        String::from("# Fish completion for weavon. Generated by `weavon completions fish`.\n");
    for (name, summary) in &model.commands {
        let _ = writeln!(
            text,
            "complete -c weavon -n __fish_use_subcommand -a {name} -d '{summary}'"
        );
    }
    let _ = writeln!(
        text,
        "complete -c weavon -n '__fish_seen_subcommand_from completions' -f -a '{}'",
        shell_names()
    );
    for flag in &model.flags {
        text.push_str("complete -c weavon");
        for name in &flag.names {
            match name.strip_prefix("--") {
                Some(long) => {
                    let _ = write!(text, " -l {long}");
                }
                None => {
                    let _ = write!(text, " -s {}", &name[1..]);
                }
            }
        }
        match &flag.value {
            Value::None => {}
            Value::Path => text.push_str(" -r -F"),
            Value::Text => text.push_str(" -x"),
            Value::Words(words) => {
                let _ = write!(text, " -x -a '{}'", words.join(" "));
            }
        }
        text.push('\n');
    }
    text
}

fn powershell_list(words: &[&str]) -> String {
    let quoted: Vec<String> = words
        .iter()
        .map(|word| weavon_data::concat3("'", word, "'"))
        .collect();
    weavon_data::concat3("@(", &(quoted.join(", ")), ")")
}

fn powershell(model: &Model) -> String {
    let mut commands = String::new();
    for (name, summary) in &model.commands {
        let _ = writeln!(commands, "        '{name}' = '{summary}'");
    }
    let names: Vec<&str> = model
        .flags
        .iter()
        .flat_map(|flag| flag.names.iter().map(String::as_str))
        .collect();
    let mut cases = String::new();
    for flag in &model.flags {
        let names = powershell_list(&flag.names.iter().map(String::as_str).collect::<Vec<_>>());
        match &flag.value {
            Value::None => {}
            Value::Path | Value::Text => {
                let _ = writeln!(cases, "        {{ $_ -cin {names} }} {{ return }}");
            }
            Value::Words(words) => {
                let _ = writeln!(
                    cases,
                    "        {{ $_ -cin {names} }} {{ $candidates = {}; break }}",
                    powershell_list(words)
                );
            }
        }
    }
    crate::cold_text::get(crate::cold_text::COMPLETIONS_PS1)
        .replace("__COMMANDS__", &commands)
        .replace("__OPTIONS__", &powershell_list(&names))
        .replace("__CASES__", &cases)
        .replace(
            "__SHELLS__",
            &powershell_list(&SHELLS.map(|(name, _)| name)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flag<'a>(model: &'a Model, name: &str) -> &'a Flag {
        model
            .flags
            .iter()
            .find(|flag| flag.names.iter().any(|n| n == name))
            .unwrap_or_else(|| panic!("{name} is in the model"))
    }

    #[test]
    fn the_model_maps_option_values_to_completions() {
        let model = model();
        let Value::Words(inputs) = &flag(&model, "--from").value else {
            panic!("--from completes words");
        };
        assert!(inputs.contains(&"markdown") && inputs.contains(&"obsidian"));
        let Value::Words(outputs) = &flag(&model, "-t").value else {
            panic!("-t completes words");
        };
        assert!(outputs.contains(&"html5") && outputs.contains(&"llm-markdown"));
        let Value::Words(engines) = &flag(&model, "--pdf-engine").value else {
            panic!("--pdf-engine completes words");
        };
        assert!(engines.contains(&"embedded") && engines.contains(&"typst"));
        assert_eq!(
            flag(&model, "--compat").value,
            Value::Words(vec!["native", "pandoc-3.14", "pandoc-3.13"])
        );
        assert_eq!(
            flag(&model, "--diagnostics").value,
            Value::Words(vec!["human", "json", "sarif"])
        );
        assert_eq!(
            flag(&model, "--filter-api").value,
            Value::Words(vec!["1.22", "1.23"])
        );
        assert_eq!(flag(&model, "-o").value, Value::Path);
        assert_eq!(flag(&model, "--lua-filter").value, Value::Path);
        assert_eq!(flag(&model, "-M").value, Value::Text);
        for name in [
            "--clean",
            "--main-content",
            "--math-svg",
            "-C",
            "--citeproc",
            "--sandbox",
        ] {
            assert_eq!(flag(&model, name).value, Value::None, "{name}");
        }
        assert_eq!(flag(&model, "-f").names, ["-f", "-r", "--from", "--read"]);
    }

    #[test]
    fn each_script_names_each_command_and_option() {
        let model = model();
        for (_, shell) in SHELLS {
            let text = script(shell, &model);
            for word in [
                "build",
                "watch",
                "doctor",
                "completions",
                "from",
                "pdf-engine",
            ] {
                assert!(text.contains(word), "{shell:?}: {word}");
            }
            assert!(text.contains("markdown_strict"), "{shell:?}");
            assert!(
                !text.contains("pandoc ") && !text.contains("_pandoc"),
                "{shell:?}"
            );
        }
        assert_eq!(parse_shell("zsh").ok(), Some(Shell::Zsh));
        assert!(parse_shell("tcsh").is_err());
    }

    #[test]
    fn the_usage_shows_each_install_command() {
        for (shell, command) in INSTALL {
            assert!(parse_shell(shell).is_ok(), "{shell}");
            assert!(
                Subcommand::Completions
                    .usage()
                    .contains(&format!("  {shell:<12}{command}\n")),
                "{shell}"
            );
        }
    }
}
