//! The `xml` plugin of Weavon. It reads one document in a specialist XML
//! vocabulary and writes it as Pandoc JSON through the plugin interface
//! `weavon-plugin-1`.
//!
//! | Format | Recognised by | Output |
//! | --- | --- | --- |
//! | DITA topic or map (`dita`) | the root `topic`, `concept`, `task`, `reference`, `glossentry`, `glossgroup`, or `troubleshooting`, or the root `map` or `bookmap` with the word `DITA` or `ditaarch` before it | the title, the body with its nested topics, or the tree of the topic references of a map |
//! | S1000D data module (`s1000d`) | the root `dmodule` | the title, the issue date, and the data module code, then the content |
//! | Akoma Ntoso (`akoma-ntoso`) | the root `akomaNtoso` | the title and the date, then each part of the document with its number and heading |
//! | XBRL instance (`xbrl`) | the root `xbrl` with the XBRL 2.1 instance namespace | the contexts, the units, and the facts of each context |
//! | Inline XBRL (`ixbrl`) | the root `html` with an Inline XBRL namespace | the text of the report, then its contexts, units, and facts |

#![forbid(unsafe_code)]

mod akn;
mod dita;
mod s1000d;
mod xbrl;

use weavon_plugin_kit::{read, read_all, xml};
use weavon_plugin_sdk::{Failure, Input, Output};

weavon_plugin_sdk::export_plugin!(run);

/// A format of `plugin.json`. Each name is the `name` of one format of the
/// descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// A DITA topic or map.
    Dita,
    /// An S1000D data module.
    S1000d,
    /// An Akoma Ntoso document.
    AkomaNtoso,
    /// An XBRL 2.1 instance document.
    Xbrl,
    /// An Inline XBRL document.
    Ixbrl,
}

const DITA_TOPICS: [&str; 7] = [
    "topic",
    "concept",
    "task",
    "reference",
    "glossentry",
    "glossgroup",
    "troubleshooting",
];

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

impl Format {
    /// Each format, in the order of `plugin.json`.
    pub const ALL: [Format; 5] = [
        Format::Dita,
        Format::S1000d,
        Format::AkomaNtoso,
        Format::Xbrl,
        Format::Ixbrl,
    ];

    /// Returns the name of the format in `plugin.json`.
    pub const fn name(self) -> &'static str {
        match self {
            Format::Dita => "dita",
            Format::S1000d => "s1000d",
            Format::AkomaNtoso => "akoma-ntoso",
            Format::Xbrl => "xbrl",
            Format::Ixbrl => "ixbrl",
        }
    }

    /// Returns the format with the name `name` in `plugin.json`.
    pub fn from_name(name: &str) -> Option<Format> {
        Format::ALL.into_iter().find(|format| format.name() == name)
    }

    fn of_root(name: &str, head: &[u8]) -> Option<Format> {
        match xml::local(name) {
            local if DITA_TOPICS.contains(&local) => Some(Format::Dita),
            "map" | "bookmap" if contains(head, b"DITA") || contains(head, b"ditaarch") => {
                Some(Format::Dita)
            }
            "dmodule" => Some(Format::S1000d),
            "akomaNtoso" => Some(Format::AkomaNtoso),
            "xbrl" if contains(head, xbrl::INSTANCE.as_bytes()) => Some(Format::Xbrl),
            "html" if xbrl::INLINE.iter().any(|ns| contains(head, ns.as_bytes())) => {
                Some(Format::Ixbrl)
            }
            _ => None,
        }
    }
}

/// Reads the input of the plugin, finds its format from its root element,
/// and writes it as Pandoc JSON.
///
/// # Errors
///
/// The errors of [`convert`].
pub fn run(input: &Input, output: &mut Output) -> Result<(), Failure> {
    convert(input, output, None)
}

/// Reads the input as `format`, or finds the format from the root element
/// when `format` is `None`, and writes the input as Pandoc JSON.
///
/// # Errors
///
/// [`Failure::UnknownFormat`] for an input in no format of the plugin, or
/// not in `format`, [`Failure::Malformed`] for an input that is not
/// well-formed XML, [`Failure::Limit`] for an input that passes a cap of the
/// plugin, and [`Failure::Input`] or [`Failure::Output`] when the host
/// refuses a read or a write.
pub fn convert(input: &Input, output: &mut Output, format: Option<Format>) -> Result<(), Failure> {
    let head = read(
        input,
        0,
        input.len().min(xml::SNIFF_BYTES),
        xml::SNIFF_BYTES,
    )?;
    let found = xml::root_name(&head)
        .and_then(|name| Format::of_root(&name, &head))
        .ok_or(Failure::UnknownFormat)?;
    if format.is_some_and(|format| format != found) {
        return Err(Failure::UnknownFormat);
    }
    let doc = xml::parse(&read_all(input, xml::MAX_XML_BYTES)?, true)?;
    let root = doc.root();
    match found {
        Format::Dita => dita::write(root, output),
        Format::S1000d => s1000d::write(root, output),
        Format::AkomaNtoso => akn::write(root, output),
        Format::Xbrl => xbrl::write_instance(root, output),
        Format::Ixbrl => xbrl::write_inline(root, output),
    }
}

#[cfg(test)]
mod tests;
