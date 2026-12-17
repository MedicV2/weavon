//! The `exports` plugin of Weavon. It reads the export of a note or chat
//! service and writes it as Pandoc JSON through the plugin interface
//! `weavon-plugin-1`.
//!
//! | Format | Recognised by | Output |
//! | --- | --- | --- |
//! | Evernote export (`enex`) | the root `en-export` | each note with its metadata, its content, and its attachments |
//! | Slack export (`slack`) | a ZIP archive with `channels.json` or `users.json` | each conversation with its messages, by day |
//! | Discord data package (`discord`) | a ZIP archive with `messages/index.json` | each channel with its messages, by day |

#![forbid(unsafe_code)]

mod chat;
mod discord;
mod enex;
mod md5;
mod slack;

use weavon_ast::json::{JsonTape, JsonValue};
use weavon_plugin_kit::read;
use weavon_plugin_kit::xml::{SNIFF_BYTES, root_name};
use weavon_plugin_kit::zip::{self, Archive, LOCAL};
use weavon_plugin_sdk::{Failure, Input, Output};

weavon_plugin_sdk::export_plugin!(run);

/// The largest JSON file of a chat export, in bytes.
pub const MAX_JSON_BYTES: u64 = 2 << 20;

/// The longest message text of a chat export that the plugin reads, in
/// bytes. A longer text stops with an ellipsis.
pub const MAX_TEXT_BYTES: usize = 32 << 10;

/// The largest number of JSON values of one file of a chat export.
pub const MAX_JSON_VALUES: usize = 1 << 17;

/// The longest start tag of a `data` element of an Evernote export, in
/// bytes.
pub const MAX_TAG_BYTES: usize = 4 << 10;

const ZIP: zip::Limits = zip::Limits {
    entries: 1 << 14,
    directory_bytes: 2 << 20,
    entry_bytes: MAX_JSON_BYTES,
    inflated_bytes: 256 << 20,
    ratio: 200,
};

/// A format of `plugin.json`. Each name is the `name` of one format of the
/// descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// An Evernote export.
    Enex,
    /// A Slack workspace export.
    Slack,
    /// A Discord data package.
    Discord,
}

impl Format {
    /// Each format, in the order of `plugin.json`.
    pub const ALL: [Format; 3] = [Format::Enex, Format::Slack, Format::Discord];

    /// Returns the name of the format in `plugin.json`.
    pub const fn name(self) -> &'static str {
        match self {
            Format::Enex => "enex",
            Format::Slack => "slack",
            Format::Discord => "discord",
        }
    }

    /// Returns the format with the name `name` in `plugin.json`.
    pub fn from_name(name: &str) -> Option<Format> {
        Format::ALL.into_iter().find(|format| format.name() == name)
    }

    fn of_archive(archive: &Archive<'_>) -> Option<Format> {
        if archive.find(discord::INDEX).is_some() {
            Some(Format::Discord)
        } else if slack::is_export(archive) {
            Some(Format::Slack)
        } else {
            None
        }
    }
}

/// Reads the input of the plugin, finds its format, and writes it as Pandoc
/// JSON.
///
/// # Errors
///
/// The errors of [`convert`].
pub fn run(input: &Input, output: &mut Output) -> Result<(), Failure> {
    convert(input, output, None)
}

/// Reads the input as `format`, or finds the format when `format` is
/// `None`, and writes the input as Pandoc JSON.
///
/// # Errors
///
/// [`Failure::UnknownFormat`] for an input in no format of the plugin, or
/// not in `format`, [`Failure::Malformed`] for an input that breaks the
/// rules of its format, [`Failure::Limit`] for an input that passes a cap
/// of the plugin, [`Failure::Encrypted`] for an encrypted archive entry,
/// and [`Failure::Input`] or [`Failure::Output`] when the host refuses a
/// read or a write.
pub fn convert(input: &Input, output: &mut Output, format: Option<Format>) -> Result<(), Failure> {
    let mut magic = [0; 4];
    let is_zip = match input.read_exact_at(0, &mut magic) {
        Ok(()) => magic == *LOCAL,
        Err(_) => false,
    };
    let (found, archive) = if is_zip {
        let archive = Archive::open(input, ZIP)?;
        let found = Format::of_archive(&archive).ok_or(Failure::UnknownFormat)?;
        (found, Some(archive))
    } else {
        let head = read(input, 0, input.len().min(SNIFF_BYTES), SNIFF_BYTES)?;
        let root = root_name(&head).ok_or(Failure::UnknownFormat)?;
        if root != "en-export" {
            return Err(Failure::UnknownFormat);
        }
        (Format::Enex, None)
    };
    if format.is_some_and(|format| format != found) {
        return Err(Failure::UnknownFormat);
    }
    match (found, archive) {
        (Format::Slack, Some(mut archive)) => slack::write(&mut archive, output),
        (Format::Discord, Some(mut archive)) => discord::write(&mut archive, output),
        _ => enex::write(input, output),
    }
}

fn with_json<T>(
    archive: &mut Archive<'_>,
    index: usize,
    read: impl FnOnce(JsonValue<'_>) -> Result<T, Failure>,
) -> Result<T, Failure> {
    let bytes = archive.read(index, MAX_JSON_BYTES)?;
    let tape = JsonTape::parse_with_max_values(&bytes, MAX_JSON_VALUES).map_err(|error| {
        if error.is_too_deep() || error.is_too_many_values() {
            Failure::Limit
        } else {
            Failure::Malformed
        }
    })?;
    read(tape.root())
}

#[cfg(test)]
mod tests;
