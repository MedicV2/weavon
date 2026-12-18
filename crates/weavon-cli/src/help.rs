//! `weavon help [COMMAND | --all]` in native mode.

use weavon::ast::slicing::SliceExt as _;
use weavon::shared::IntoText;
use weavon::{Error, Result};

use crate::cold_text::{LOCAL_CONVERT_HELP, local};
#[cfg(feature = "server")]
use crate::native_server_help;
use crate::{info, licenses, native, subcommands, write_stdout, write_stdout_text};

pub(crate) fn run(arguments: &[String]) -> Result<i32> {
    let Some(topic) = arguments.first().map(String::as_str) else {
        write_stdout_text(&info::native_help())?;
        return Ok(0);
    };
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
        write_stdout_text(&native_server_help("weavon"))?;
        return Ok(0);
    }
    if let Some(command) = subcommands::Subcommand::from_name(topic)
        .or_else(|| subcommands::Subcommand::from_alias(topic).map(|(command, _)| command))
    {
        write_stdout(command.usage().as_bytes())?;
        return Ok(0);
    }
    let hint = native::hints::subcommand_hint(topic)
        .map(|near| weavon_data::concat3("\nhint: did you mean 'weavon help ", near, "'?"))
        .unwrap_or_else(|| "\nhint: run 'weavon --help' to list available commands".to_owned());
    Err(Error::Option(
        weavon_data::concat4("error: unknown command '", topic, "'", &hint).into_text(),
    ))
}
