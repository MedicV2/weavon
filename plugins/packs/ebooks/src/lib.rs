//! The `ebooks` plugin of Weavon. It reads one book, comic, fixed-layout
//! document, or screenplay and writes it as Pandoc JSON through the plugin
//! interface `weavon-plugin-1`.
//!
//! | Format | Recognised by | Output |
//! | --- | --- | --- |
//! | Mobipocket and KF8 (`mobi`, `azw3`, `kf8`) | `BOOKMOBI` or `TEXtREAd` at offset 60 | the metadata of the EXTH header and the text of the book |
//! | Comic book archive (`cbz`) | a ZIP archive with images | the metadata of `ComicInfo.xml` and a figure for each page |
//! | XPS and OpenXPS (`xps`, `oxps`) | a ZIP archive with `.fpage` parts | the core properties and the text of each page in reading order |
//! | Final Draft (`fdx`) | the XML root `FinalDraft` | the title page and the script |

#![forbid(unsafe_code)]

mod cbz;
mod charset;
mod fdx;
mod html;
mod huff;
mod indx;
mod lz77;
mod markup;
mod mobi;
mod palm;
mod render;
mod xml;
mod xps;

use weavon_plugin_kit::zip::{self, Archive};
use weavon_plugin_sdk::{Error, Failure, Input, Output};

/// The size in bytes of the largest input that the plugin reads.
pub const MAX_INPUT_BYTES: u64 = 4 << 30;
const MAX_RECORD_BYTES: u64 = 256 << 10;
const MAX_TEXT_BYTES: u64 = 8 << 20;
const MAX_TABLE_RECORDS: u32 = 1_024;
const MAX_INDEX_ENTRIES: usize = 1 << 16;
const MAX_DICTIONARY_BYTES: usize = 4 << 20;
const MAX_DEPTH: usize = 128;
const MAX_INLINES: usize = 1 << 16;
const MAX_ENTRIES: usize = 16_384;
const MAX_DIRECTORY_BYTES: u64 = 4 << 20;
const MAX_ENTRY_BYTES: u64 = 8 << 20;
const MAX_INFLATED_BYTES: u64 = 64 << 20;
const MAX_RATIO: u64 = 100;
const ZIP: zip::Limits = zip::Limits {
    entries: MAX_ENTRIES,
    directory_bytes: MAX_DIRECTORY_BYTES,
    entry_bytes: MAX_ENTRY_BYTES,
    inflated_bytes: MAX_INFLATED_BYTES,
    ratio: MAX_RATIO,
};
const MAX_XML_BYTES: u64 = 4 << 20;
const MAX_PAGES: usize = 10_000;
const MAX_GLYPH_RUNS: usize = 100_000;

weavon_plugin_sdk::export_plugin!(run);

/// A format of `plugin.json`. Each name is the `name` of one format of the
/// descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// A Mobipocket book, or a PalmDOC text.
    Mobi,
    /// A Kindle book in the KF8 format, or a MOBI file with a KF8 part.
    Azw3,
    /// A KF8 book.
    Kf8,
    /// A comic book ZIP archive.
    Cbz,
    /// An XPS document.
    Xps,
    /// An OpenXPS document (ECMA-388).
    Oxps,
    /// A Final Draft screenplay.
    Fdx,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    Kindle,
    Zip(Option<Package>),
    Screenplay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Package {
    Comic,
    Xps,
}

impl Format {
    /// Each format, in the order of `plugin.json`.
    pub const ALL: [Format; 7] = [
        Format::Mobi,
        Format::Azw3,
        Format::Kf8,
        Format::Cbz,
        Format::Xps,
        Format::Oxps,
        Format::Fdx,
    ];

    /// Returns the name of the format in `plugin.json`.
    pub const fn name(self) -> &'static str {
        match self {
            Format::Mobi => "mobi",
            Format::Azw3 => "azw3",
            Format::Kf8 => "kf8",
            Format::Cbz => "cbz",
            Format::Xps => "xps",
            Format::Oxps => "oxps",
            Format::Fdx => "fdx",
        }
    }

    /// Returns the format with the name `name` in `plugin.json`.
    pub fn from_name(name: &str) -> Option<Format> {
        Format::ALL.into_iter().find(|format| format.name() == name)
    }

    fn family(self) -> Family {
        match self {
            Format::Mobi | Format::Azw3 | Format::Kf8 => Family::Kindle,
            Format::Cbz => Family::Zip(Some(Package::Comic)),
            Format::Xps | Format::Oxps => Family::Zip(Some(Package::Xps)),
            Format::Fdx => Family::Screenplay,
        }
    }
}

fn read_failure(error: Error) -> Failure {
    match error {
        Error::TooLarge { .. } => Failure::Limit,
        Error::UnexpectedEof => Failure::Malformed,
        _ => Failure::Input,
    }
}

fn read(input: &Input, offset: u64, len: u64, cap: u64) -> Result<Vec<u8>, Failure> {
    input.read_slice_at(offset, len, cap).map_err(read_failure)
}

fn sniff(input: &Input) -> Result<Family, Failure> {
    let head = read(
        input,
        0,
        input.len().min(xml::SNIFF_BYTES),
        xml::SNIFF_BYTES,
    )?;
    if head
        .get(palm::TYPE_RANGE)
        .is_some_and(|kind| palm::KINDS.iter().any(|known| known.as_slice() == kind))
    {
        Ok(Family::Kindle)
    } else if head.starts_with(zip::LOCAL) {
        Ok(Family::Zip(None))
    } else if xml::has_start_tag(&head, fdx::ROOT) {
        Ok(Family::Screenplay)
    } else {
        Err(Failure::UnknownFormat)
    }
}

/// Reads the input of the plugin, finds its format from its first bytes,
/// and writes it as Pandoc JSON.
///
/// # Errors
///
/// The errors of [`convert`].
pub fn run(input: &Input, output: &mut Output) -> Result<(), Failure> {
    convert(input, output, None)
}

/// Reads the input as `format`, or finds the format from the first bytes
/// when `format` is `None`, and writes the input as Pandoc JSON.
///
/// # Errors
///
/// [`Failure::UnknownFormat`] for an input in no format of the plugin, or
/// not in `format`, [`Failure::Malformed`] for an input that breaks its
/// format, [`Failure::Limit`] for an input that passes a cap of the plugin,
/// [`Failure::Encrypted`] for a book with DRM or an archive with an
/// encrypted entry, and [`Failure::Input`] or [`Failure::Output`] when the
/// host refuses a read or a write.
pub fn convert(input: &Input, output: &mut Output, format: Option<Format>) -> Result<(), Failure> {
    if input.len() > MAX_INPUT_BYTES {
        return Err(Failure::Limit);
    }
    let family = match format {
        Some(format) => format.family(),
        None => sniff(input)?,
    };
    match family {
        Family::Kindle => mobi::write(input, output),
        Family::Screenplay => fdx::write(input, output),
        Family::Zip(package) => {
            let mut archive = Archive::open(input, ZIP)?;
            let package = match package {
                Some(package) => package,
                None if xps::is_package(&mut archive)? => Package::Xps,
                None => Package::Comic,
            };
            match package {
                Package::Xps => xps::write(archive, output),
                Package::Comic => cbz::write(archive, output),
            }
        }
    }
}

#[cfg(test)]
mod tests;
