//! The argument parser of the subcommands.
//!
//! An option is `--name`, `--name=VALUE`, `--name VALUE`, `-x`, `-xVALUE`
//! or `-x VALUE`. `--` ends the options, and `-` is standard input.

use crate::CliResult;
use weavon::ast::slicing::SliceExt as _;
use weavon::shared::IntoText;
use weavon::{Error, did_you_mean};

/// One argument.
pub(super) enum Arg {
    /// An option as the user typed its name (`--from`, `-f`) and the value
    /// after `=` or after a short name.
    Option(String, Option<String>),
    /// An input.
    Positional(String),
}

/// The arguments of one subcommand.
pub(super) struct Args<'a> {
    rest: std::slice::Iter<'a, String>,
    only_inputs: bool,
    command: &'static str,
    known: &'static str,
}

impl<'a> Args<'a> {
    /// `known` holds space-separated long option names of the subcommand, for the
    /// "did you mean?" hint.
    pub(super) fn new(command: &'static str, known: &'static str, args: &'a [String]) -> Self {
        Args {
            rest: args.iter(),
            only_inputs: false,
            command,
            known,
        }
    }

    /// Returns the next argument.
    pub(super) fn next_arg(&mut self) -> Option<Arg> {
        let arg = self.rest.next()?;
        if self.only_inputs || arg == "-" || !arg.starts_with('-') {
            return Some(Arg::Positional(arg.clone()));
        }
        if arg == "--" {
            self.only_inputs = true;
            return self.next_arg();
        }
        if let Some(long) = arg.strip_prefix("--") {
            return Some(match long.split_once('=') {
                Some((name, value)) => {
                    Arg::Option(weavon_data::concat2("--", name), Some(value.to_owned()))
                }
                None => Arg::Option(arg.clone(), None),
            });
        }
        let mut chars = arg.at(1..).chars();
        let short = chars.next().map(String::from).unwrap_or_default();
        let tail = chars.as_str();
        Some(Arg::Option(
            weavon_data::concat2("-", &short),
            (!tail.is_empty()).then(|| tail.to_owned()),
        ))
    }

    /// Returns the value of an option: the inline value, else the next
    /// argument.
    pub(super) fn value(&mut self, name: &str, inline: Option<String>) -> CliResult<String> {
        match inline {
            Some(value) => Ok(value),
            None => self.rest.next().cloned().ok_or_else(|| {
                crate::opt_err_fmt(format_args!(
                    "weavon {}: option `{name}' requires an argument",
                    self.command
                ))
                .into()
            }),
        }
    }

    /// Returns the value of an option as a whole number.
    pub(super) fn number(&mut self, name: &str, inline: Option<String>) -> CliResult<usize> {
        let value = self.value(name, inline)?;
        value
            .parse()
            .map_err(|_| {
                crate::opt_err_fmt(format_args!(
                    "weavon {}: option `{name}' needs a whole number, not '{value}'",
                    self.command
                ))
            })
            .map_err(Into::into)
    }

    /// Checks that a flag has no value.
    pub(super) fn flag(&self, name: &str, inline: Option<String>) -> CliResult<()> {
        match inline {
            None => Ok(()),
            Some(_) => Err(crate::opt_err_fmt(format_args!(
                "weavon {}: option `{name}' doesn't allow an argument",
                self.command
            ))
            .into()),
        }
    }

    /// Returns the error for an unknown option, with a "did you mean?" hint.
    pub(super) fn unknown(&self, name: &str) -> Error {
        let mut message =
            weavon_data::concat5("weavon ", self.command, ": unknown option ", name, ".");
        if let Some(near) = name
            .strip_prefix("--")
            .and_then(|long| did_you_mean(long, self.known.split_ascii_whitespace()))
        {
            message.push_str(&weavon_data::concat3("\nDid you mean '--", near, "'?"));
        }
        message.push_str(&weavon::ast::join_text!(
            "\nTry weavon ",
            self.command,
            " --help for more information."
        ));
        Error::Option(message.into_text())
    }

    /// Returns the error for an extra input.
    pub(super) fn extra(&self, input: &str) -> Error {
        crate::opt_err_fmt(format_args!(
            "weavon {}: unexpected argument '{input}'.\nTry weavon {} --help for more information.",
            self.command, self.command
        ))
    }
}
