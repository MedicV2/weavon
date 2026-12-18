//! Conversion errors and exit codes.

use crate::shared::{IntoText, text_from};
use std::fmt;
use weavon_ast::slicing::EditExt as _;

use crate::FormatId;
use weavon_ast::Text;

use crate::CompatMode;

/// The result type of Weavon operations.
pub type Result<T> = std::result::Result<T, Error>;

/// Returns the error of Pandoc for a failed file operation.
pub fn io_error(path: &str, operation: &str, error: &std::io::Error) -> Error {
    let message = format!("{path}: {operation}: {}", io_detail(error)).into_text();
    if matches!(operation, "withFile" | "createDirectory") {
        Error::file(path, FileFailure::Output, error, message)
    } else {
        Error::Io(message)
    }
}

/// The cause of a failed file operation in native mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileFailure {
    /// The program could not read the input.
    Input,
    /// The program could not write the output.
    Output,
    /// The file system refused access.
    Permission,
}

/// Returns the GHC text of an I/O error: the kind and the system message.
fn io_detail(error: &std::io::Error) -> String {
    use std::io::ErrorKind;
    // The system message without the ` (os error N)` part of Rust.
    let system = error.to_string();
    let system = system
        .rsplit_once(" (os error")
        .map_or(system.as_str(), |(text, _)| text)
        .to_owned();
    match error.kind() {
        ErrorKind::NotFound => "does not exist (No such file or directory)".to_owned(),
        ErrorKind::IsADirectory => "inappropriate type (is a directory)".to_owned(),
        ErrorKind::NotADirectory => weavon_ast::join_text!("inappropriate type (", system, ")"),
        ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => {
            weavon_ast::join_text!("permission denied (", system, ")")
        }
        ErrorKind::AlreadyExists => "already exists (File exists)".to_owned(),
        ErrorKind::StorageFull => weavon_ast::join_text!("resource exhausted (", system, ")"),
        ErrorKind::InvalidFilename if cfg!(windows) => {
            "invalid argument (Invalid argument)".to_owned()
        }
        ErrorKind::InvalidFilename => weavon_ast::join_text!("invalid argument (", system, ")"),
        _ => weavon_ast::join_text!("failed (", system, ")"),
    }
}

/// A conversion error.
///
/// Each variant matches one Pandoc error type. [`Error::exit_code`] gives the
/// exit code from the "Exit codes" section of the Pandoc manual. The `Display`
/// form is the text that Pandoc prints to standard error.
///
/// The messages of `UnknownReader`, `UnknownWriter`, `UnsupportedExtension`,
/// `Parse`, `CouldNotFindDataFile`, `CouldNotFindMetadataFile` and `Filter` are
/// verified against <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->. Verify each other message
/// against the oracle when a workstream first produces it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// An input or output operation failed. The text is the full message.
    Io(Text),
    /// A warning occurred and `--fail-if-warnings` is set.
    FailOnWarning,
    /// A general application error.
    App(Text),
    /// A template did not compile or did not render.
    Template(Text),
    /// A command-line option or a defaults file is not valid.
    Option(Text),
    /// A format specification has a syntax error. The text is the full message.
    /// The Pandoc manual does not list this error. <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> exits with 20.
    Format(Text),
    /// The input format is not known.
    UnknownReader(Text),
    /// The output format is not known.
    UnknownWriter(Text),
    /// The format does not accept the extension.
    UnsupportedExtension {
        /// The extension name.
        extension: Text,
        /// The format name.
        format: Text,
    },
    /// Citation processing failed.
    Citeproc(Text),
    /// A bibliography file is not valid.
    Bibliography {
        /// The bibliography file.
        file: Text,
        /// The details.
        message: Text,
    },
    /// The EPUB subdirectory name has characters that are not permitted.
    EpubSubdirectory(Text),
    /// The PDF engine failed.
    Pdf(Text),
    /// An XML document is not valid.
    Xml {
        /// The file that holds the XML, or an empty string.
        file: Text,
        /// The details.
        message: Text,
    },
    /// The PDF engine program is not installed.
    PdfProgramNotFound(Text),
    /// A network request failed.
    Http {
        /// The URL.
        url: Text,
        /// The details.
        message: Text,
    },
    /// An internal condition that must not occur.
    ShouldNeverHappen(Text),
    /// An error with no more specific type.
    Some(Text),
    /// The input has a syntax error. The text is the full message.
    Parse(Text),
    /// PDF production failed.
    MakePdf(Text),
    /// A syntax definition for highlighting is not valid.
    SyntaxMap(Text),
    /// A filter failed.
    Filter {
        /// The filter name.
        filter: Text,
        /// The details.
        message: Text,
    },
    /// A Lua script failed.
    Lua(Text),
    /// This build has no Lua support.
    NoScriptingEngine,
    /// A macro expands to itself without end.
    MacroLoop(Text),
    /// The input is not valid UTF-8.
    Utf8Decoding {
        /// The input name.
        source: Text,
        /// The byte offset of the first bad byte.
        offset: u64,
        /// The bad byte.
        byte: u8,
    },
    /// A Jupyter notebook is not valid.
    IpynbDecoding(Text),
    /// The character set is not supported.
    UnsupportedCharset(Text),
    /// A text reader got binary input.
    InputNotText(Text),
    /// A data file is not in the data directory or in the built-in data.
    CouldNotFindDataFile(Text),
    /// A metadata file is not in the working directory or the data directory.
    CouldNotFindMetadataFile(Text),
    /// A resource is not in the resource path.
    ResourceNotFound(Text),
    /// A custom writer runs with `--standalone`, but the command line has
    /// no `--template` and the script has no `Template` function. The text
    /// is the script path.
    NoTemplate(Text),
    /// A failure that stops the whole program at once with exit code 1,
    /// also inside a Lua `pcall`: for example a program that
    /// `pandoc.system.command` cannot start (row I-LUA-15). The text is the
    /// full message. For an exception that Pandoc does not catch, it starts
    /// with the `pandoc: ` prefix of GHC ([`Error::uncaught`]).
    Fatal(Text),
    /// A [`CancelToken`](crate::CancelToken) stopped the conversion. Pandoc
    /// has no such error. The exit code is 4, as for a passed deadline.
    Cancelled,
    /// The conversion deadline passed. Pandoc has no such error. The exit
    /// code is 4.
    Timeout,
}

/// An exception that the Haskell program of Pandoc does not catch, by the
/// place that raises it.
///
/// The call stack is the text of the <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> release binary. Its file names,
/// line numbers and package names come from the GHC and library builds of
/// that binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Uncaught {
    /// A failed file operation.
    Io,
    /// Bytes that are not UTF-8, in a file that the library `text` decodes.
    TextDecode,
    /// The `error` of the library `scientific` for a number that it cannot
    /// convert to an `Int`.
    Scientific,
    /// The `error` of the library `parsec` for `many` with a parser that
    /// accepts an empty string.
    Parsec,
}

impl Uncaught {
    fn call_stack(self) -> &'static str {
        match self {
            Uncaught::Io => weavon_data::cold::get(weavon_data::cold::ERROR_STACK_IO),
            Uncaught::TextDecode => {
                weavon_data::cold::get(weavon_data::cold::ERROR_STACK_TEXTDECODE)
            }
            Uncaught::Scientific => {
                weavon_data::cold::get(weavon_data::cold::ERROR_STACK_SCIENTIFIC)
            }
            Uncaught::Parsec => weavon_data::cold::get(weavon_data::cold::ERROR_STACK_PARSEC),
        }
    }
}

/// Standard error message returned when a conversion deadline expires.
pub const DEADLINE_MESSAGE: &str = "The conversion deadline passed.";

impl Error {
    /// Returns the error of Pandoc for an exception that it does not catch.
    /// GHC prints `pandoc: `, the message and the call stack of the
    /// exception, and exits with code 1.
    pub fn uncaught(message: &str, origin: Uncaught) -> Error {
        Error::Fatal(
            weavon_data::concat5("pandoc: ", message, "\n", origin.call_stack(), "\n").into_text(),
        )
    }

    /// Returns the error of a step in which Pandoc does not catch a failed
    /// file operation, for example the write of the output file. In compat
    /// mode an [`Error::Io`] becomes [`Error::uncaught`] with
    /// [`Uncaught::Io`]. Native mode and each other error keep their form.
    pub fn uncaught_io(self, mode: CompatMode) -> Error {
        match self {
            Self::Io(ref message) if mode.is_compat() => Error::uncaught(
                self.details().map_or(message.as_str(), |d| d.message),
                Uncaught::Io,
            ),
            other => other,
        }
    }

    /// Returns the message of the error without the call stack that
    /// [`Error::uncaught`] adds for parity with Pandoc.
    pub fn message(&self) -> String {
        let mut text = self.to_string();
        let call_stack = [
            "\nHasCallStack backtrace:",
            "\nCallStack (from HasCallStack):",
        ]
        .iter()
        .filter_map(|start| text.find(start))
        .min();
        if let Some(end) = call_stack {
            text.truncate_at(end);
        }
        text
    }
}

macro_rules! error_codes {
    ($($variant:pat => ($code:literal, $status:literal),)*) => {
        /// The error codes and exit statuses of compatibility mode.
        pub const PANDOC_EXIT_CODES: &[(&str, i32)] = &[$(($code, $status),)*];

        /// Iterates over compatibility codes without a table of string pointers.
        pub fn pandoc_exit_codes() -> impl Iterator<Item = (&'static str, i32)> {
            concat!($($code, " ",)*).split_ascii_whitespace().zip([$($status,)*])
        }

        impl Error {
            /// Returns the stable diagnostic code of the error.
            /// A code keeps its text in each release.
            pub fn code(&self) -> &'static str {
                if matches!(self, Self::App(_) | Self::Option(_)) && let Some(details) = self.details() {
                    return details.code;
                }
                match self {
                    $($variant => $code,)*
                    Error::Cancelled => "E_CANCELLED",
                    Error::Timeout => "E_TIMEOUT",
                }
            }

            /// Returns the process exit status of the error.
            pub fn exit_code(&self) -> i32 {
                match self {
                    $($variant => $status,)*
                    Error::Cancelled | Error::Timeout => 4,
                }
            }
        }
    };
}

error_codes! {
    Error::Io(_) => ("E_IO", 1),
    Error::FailOnWarning => ("E_FAIL_ON_WARNING", 3),
    Error::App(_) => ("E_APP", 4),
    Error::Template(_) => ("E_TEMPLATE", 5),
    Error::Option(_) => ("E_OPTION", 6),
    Error::Format(_) => ("E_FORMAT", 20),
    Error::UnknownReader(_) => ("E_UNKNOWN_READER", 21),
    Error::UnknownWriter(_) => ("E_UNKNOWN_WRITER", 22),
    Error::UnsupportedExtension { .. } => ("E_UNSUPPORTED_EXTENSION", 23),
    Error::Citeproc(_) => ("E_CITEPROC", 24),
    Error::Bibliography { .. } => ("E_BIBLIOGRAPHY", 25),
    Error::EpubSubdirectory(_) => ("E_EPUB_SUBDIRECTORY", 31),
    Error::Pdf(_) => ("E_PDF", 43),
    Error::Xml { .. } => ("E_XML", 44),
    Error::PdfProgramNotFound(_) => ("E_PDF_PROGRAM_NOT_FOUND", 47),
    Error::Http { .. } => ("E_HTTP", 61),
    Error::ShouldNeverHappen(_) => ("E_SHOULD_NEVER_HAPPEN", 62),
    Error::Some(_) => ("E_SOME", 63),
    Error::Parse(_) => ("E_PARSE", 64),
    Error::MakePdf(_) => ("E_MAKE_PDF", 66),
    Error::SyntaxMap(_) => ("E_SYNTAX_MAP", 67),
    Error::Filter { .. } => ("E_FILTER", 83),
    Error::Lua(_) => ("E_LUA", 84),
    Error::NoScriptingEngine => ("E_NO_SCRIPTING_ENGINE", 89),
    Error::MacroLoop(_) => ("E_MACRO_LOOP", 91),
    Error::Utf8Decoding { .. } => ("E_UTF8_DECODING", 92),
    Error::IpynbDecoding(_) => ("E_IPYNB_DECODING", 93),
    Error::UnsupportedCharset(_) => ("E_UNSUPPORTED_CHARSET", 94),
    Error::InputNotText(_) => ("E_INPUT_NOT_TEXT", 95),
    Error::CouldNotFindDataFile(_) => ("E_COULD_NOT_FIND_DATA_FILE", 97),
    Error::CouldNotFindMetadataFile(_) => ("E_COULD_NOT_FIND_METADATA_FILE", 98),
    Error::ResourceNotFound(_) => ("E_RESOURCE_NOT_FOUND", 99),
    Error::NoTemplate(_) => ("E_NO_TEMPLATE", 87),
    Error::Fatal(_) => ("E_FATAL", 1),
}

mod record;
pub use record::ErrorRecord;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(message) | Error::Option(message) | Error::App(message) => {
                f.write_str(self.details().map_or(message.as_str(), |d| d.message))
            }
            Error::Format(message)
            | Error::Fatal(message)
            | Error::Some(message)
            | Error::Parse(message)
            | Error::MakePdf(message)
            | Error::SyntaxMap(message)
            | Error::Citeproc(message) => f.write_str(message),
            Error::FailOnWarning => f.write_str("Failing because there were warnings."),
            Error::Cancelled => f.write_str("The conversion was cancelled."),
            Error::Timeout => f.write_str(DEADLINE_MESSAGE),
            Error::Template(message) => write!(f, "Error compiling template {message}"),
            // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> adds a line for `-f pdf`, `-f PDF` and `-f pdf+smart`.
            // Each caller gives the format name without extensions and in
            // lowercase, so all three give `pdf` here.
            Error::UnknownReader(format) if format == FormatId::Pdf => f.write_str(
                "Unknown input format 'pdf'\nPandoc can convert to PDF, but not from PDF.",
            ),
            Error::UnknownReader(format) if format == "doc" => f.write_str(
                "Unknown input format 'doc'\nPandoc can convert from DOCX, but not from DOC.\nTry using Word to save your DOC file as DOCX, and convert that with pandoc.",
            ),
            Error::UnknownReader(format) => write!(f, "Unknown input format '{format}'"),
            Error::UnknownWriter(format) if format == "doc" => f.write_str(
                "Unknown output format 'doc'\nPandoc can convert to DOCX, but not to DOC.",
            ),
            Error::UnknownWriter(format) => write!(f, "Unknown output format '{format}'"),
            Error::UnsupportedExtension { extension, format } => write!(
                f,
                "The extension '{extension}' is not supported for {format}.\n\
                 Use --list-extensions={format} to list supported extensions."
            ),
            Error::Bibliography { file, message } => {
                write!(f, "Error reading bibliography file {file}:\n{message}")
            }
            Error::EpubSubdirectory(name) => {
                write!(
                    f,
                    "EPUB subdirectory name '{name}' contains illegal characters"
                )
            }
            Error::Pdf(message) => write!(f, "Error producing PDF.\n{message}"),
            Error::Xml { file, message } if file.is_empty() => write!(f, "Invalid XML:\n{message}"),
            Error::Xml { file, message } => write!(f, "Invalid XML in {file}:\n{message}"),
            Error::PdfProgramNotFound(program) => write!(
                f,
                "{program} not found. Please select a different --pdf-engine or install {program}"
            ),
            Error::Http { url, message } => write!(f, "Could not fetch {url}\n{message}"),
            Error::ShouldNeverHappen(message) => write!(
                f,
                "Something we thought was impossible happened!\n\
                 Please report this to pandoc's developers: {message}"
            ),
            Error::Filter { filter, message } => {
                write!(f, "Error running filter '{filter}':\n{message}")
            }
            Error::Lua(message) => write!(f, "Error running Lua:\n{message}"),
            Error::NoScriptingEngine => {
                f.write_str("This version of pandoc has been compiled without Lua support.")
            }
            Error::MacroLoop(name) => write!(f, "Loop encountered in expanding macro {name}"),
            Error::Utf8Decoding {
                source,
                offset,
                byte,
            } => write!(
                f,
                "UTF-8 decoding error in {source} at byte offset {offset} ({byte:2x}).\n\
                 The input must be a UTF-8 encoded text."
            ),
            Error::IpynbDecoding(message) => write!(f, "ipynb decoding error: {message}"),
            Error::UnsupportedCharset(charset) => write!(f, "Unsupported charset {charset}"),
            Error::InputNotText(source) => write!(
                f,
                "Expected text as an input, but received binary data from {source}.\n\
                 If you intended to convert from binary format, verify that it's supported and use\n\
                 explicit -f FORMAT."
            ),
            Error::CouldNotFindDataFile(name) => write!(f, "Could not find data file '{name}'"),
            Error::CouldNotFindMetadataFile(name) => {
                write!(f, "Could not find metadata file '{name}'")
            }
            Error::ResourceNotFound(name) => {
                write!(f, "File '{name}' not found in resource path")
            }
            Error::NoTemplate(script) => write!(f, "No template defined in '{script}'"),
        }
    }
}

impl std::error::Error for Error {}

/// Returns an [`Error::App`] with the message `msg`.
#[cold]
#[inline(never)]
pub fn app_err(msg: &str) -> Error {
    Error::App(text_from(msg))
}

/// Returns an [`Error::App`] with a formatted message.
#[cold]
#[inline(never)]
pub fn app_err_fmt(args: fmt::Arguments<'_>) -> Error {
    Error::App(crate::shared::text_owned(args.to_string()))
}

/// An [`Error`] in a box, for the internal functions of a crate.
///
/// A `Result<(), BoxError>` has the size of one pointer, and a `Result<(), Error>`
/// is several times larger.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoxError(pub Box<Error>);

impl std::ops::Deref for BoxError {
    type Target = Error;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl fmt::Display for BoxError {
    #[cold]
    #[inline(never)]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl From<Error> for BoxError {
    #[cold]
    #[inline(never)]
    fn from(err: Error) -> Self {
        Self(Box::new(err))
    }
}

impl From<BoxError> for Error {
    #[cold]
    #[inline(never)]
    fn from(err: BoxError) -> Self {
        *err.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_match_pandoc() {
        // Each expected string is the standard error output of Pandoc.
        assert_eq!(
            Error::NoTemplate("w.lua".into()).to_string(),
            "No template defined in 'w.lua'"
        );
        assert_eq!(
            Error::UnknownReader("nosuch".into()).to_string(),
            "Unknown input format 'nosuch'"
        );
        assert_eq!(
            Error::UnknownReader("pdf".into()).to_string(),
            "Unknown input format 'pdf'\nPandoc can convert to PDF, but not from PDF."
        );
        assert_eq!(
            Error::UnknownWriter("nosuch".into()).to_string(),
            "Unknown output format 'nosuch'"
        );
        assert_eq!(
            Error::CouldNotFindDataFile("nosuch.x".into()).to_string(),
            "Could not find data file 'nosuch.x'"
        );
        assert_eq!(
            Error::CouldNotFindMetadataFile("nosuch.yaml".into()).to_string(),
            "Could not find metadata file 'nosuch.yaml'"
        );
        assert_eq!(
            Error::Filter {
                filter: "nosuch.lua".into(),
                message: "cannot open nosuch.lua: No such file or directory".into()
            }
            .to_string(),
            "Error running filter 'nosuch.lua':\ncannot open nosuch.lua: No such file or directory"
        );
        assert_eq!(
            Error::UnsupportedExtension {
                extension: "smart".into(),
                format: "json".into()
            }
            .to_string(),
            "The extension 'smart' is not supported for json.\n\
             Use --list-extensions=json to list supported extensions."
        );
    }

    #[test]
    fn a_cancelled_conversion_exits_as_a_passed_deadline_does() {
        assert_eq!(Error::Cancelled.exit_code(), 4);
        assert_eq!(
            Error::Cancelled.to_string(),
            "The conversion was cancelled."
        );
        assert_eq!(Error::Timeout.exit_code(), 4);
        assert_eq!(Error::Timeout.to_string(), DEADLINE_MESSAGE);
    }

    #[cfg(unix)]
    #[test]
    fn a_file_name_that_is_too_long_keeps_the_system_text() {
        // Pandoc 3.14 on macOS and Linux, for a file name of 300 characters.
        let name = "a".repeat(300);
        let error = std::fs::File::open(std::env::temp_dir().join(&name)).unwrap_err();
        assert_eq!(
            io_error("x.md", "withBinaryFile", &error).to_string(),
            "x.md: withBinaryFile: invalid argument (File name too long)"
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_file_name_that_windows_refuses_is_an_invalid_argument() {
        // Pandoc 3.14 on Windows, for the input `http://127.0.0.1:1/a b.md`.
        let error = std::io::Error::from(std::io::ErrorKind::InvalidFilename);
        assert_eq!(
            io_error("a b.md", "withBinaryFile", &error).to_string(),
            "a b.md: withBinaryFile: invalid argument (Invalid argument)"
        );
    }

    #[test]
    fn a_utf8_error_pads_the_byte_with_a_space() {
        // Each byte text is the standard error output of Pandoc for an
        // include file with that byte after a lead byte.
        for (byte, text) in [
            (0x00, "( 0)"),
            (0x09, "( 9)"),
            (0x0f, "( f)"),
            (0x10, "(10)"),
            (0xff, "(ff)"),
        ] {
            assert_eq!(
                Error::Utf8Decoding {
                    source: "'bad.txt'".into(),
                    offset: 3,
                    byte,
                }
                .to_string(),
                format!(
                    "UTF-8 decoding error in 'bad.txt' at byte offset 3 {text}.\n\
                     The input must be a UTF-8 encoded text."
                )
            );
        }
    }

    #[test]
    fn a_message_has_no_call_stack() {
        for origin in [
            Uncaught::Io,
            Uncaught::TextDecode,
            Uncaught::Scientific,
            Uncaught::Parsec,
        ] {
            let error = Error::uncaught("bad input", origin);
            assert!(error.to_string().contains("CallStack"), "{error}");
            assert_eq!(error.message(), "pandoc: bad input");
        }
        assert_eq!(
            Error::Parse("line 1\nline 2".into()).message(),
            "line 1\nline 2"
        );
    }

    #[test]
    fn codes_are_stable() {
        assert_eq!(Error::Io("x".into()).code(), "E_IO");
        assert_eq!(Error::UnknownWriter("x".into()).code(), "E_UNKNOWN_WRITER");
        assert_eq!(Error::Timeout.code(), "E_TIMEOUT");
    }

    #[test]
    fn native_details_stay_out_of_the_message() {
        let path = "a: b\n#c";
        let error = Error::address(path, Some("a: b\n#b1"));
        let message = error.message();
        assert_eq!(message, "No part matches 'a: b\n#c'.");
        assert_eq!(error.code(), "E_ADDRESS");
        let record = error.record(&message, Some("row"));
        assert_eq!(record.address, Some(path));
        assert_eq!(record.fix, Some("a: b\n#b1"));

        let error = Error::file(
            path,
            FileFailure::Output,
            &std::io::ErrorKind::PermissionDenied.into(),
            "Access denied.".into(),
        );
        assert_eq!(error.code(), "E_IO");
        assert_eq!(error.to_string(), "Access denied.");
        assert_eq!(error.record("Access denied.", None).address, Some(path));
        assert_eq!(
            error.record("Access denied.", Some("row")).address,
            Some("row")
        );
        assert_eq!(
            error.uncaught_io(CompatMode::Pandoc3_14).message(),
            "pandoc: Access denied."
        );
    }

    #[test]
    fn error_codes_cover_the_native_variants() {
        for (error, name, status) in [
            (Error::Cancelled, "E_CANCELLED", 4),
            (Error::Timeout, "E_TIMEOUT", 4),
            (Error::ocr_pack_missing(), "E_OCR_PACK_MISSING", 4),
            (Error::tool_missing("7z"), "E_TOOL_MISSING", 4),
            (Error::address("a#b9", Some("a#b2")), "E_ADDRESS", 6),
            (
                Error::file(
                    "a",
                    FileFailure::Input,
                    &std::io::ErrorKind::NotFound.into(),
                    "Cannot read a.".into(),
                ),
                "E_INPUT",
                1,
            ),
            (
                Error::file(
                    "b",
                    FileFailure::Output,
                    &std::io::ErrorKind::NotFound.into(),
                    "Cannot write b.".into(),
                ),
                "E_OUTPUT",
                1,
            ),
            (
                Error::file(
                    "c",
                    FileFailure::Output,
                    &std::io::ErrorKind::PermissionDenied.into(),
                    "Access denied.".into(),
                ),
                "E_PERMISSION",
                1,
            ),
        ] {
            let message = error.message();
            let record = error.record(&message, None);
            assert_eq!(error.exit_code(), status);
            assert_eq!(record.code, name);
            assert!(record.fix.is_some_and(|fix| !fix.is_empty()), "{name}");
            assert!(!record.message.is_empty());
        }
    }

    #[test]
    fn exit_codes_match_the_pandoc_manual() {
        // The pairs are from the "Exit codes" section of the Pandoc 3.14 manual.
        let text = || Text::from("x");
        let cases: Vec<(Error, i32)> = vec![
            (Error::Io(text()), 1),
            (Error::FailOnWarning, 3),
            (Error::App(text()), 4),
            (Error::Template(text()), 5),
            (Error::Option(text()), 6),
            (Error::Format(text()), 20),
            (Error::UnknownReader(text()), 21),
            (Error::UnknownWriter(text()), 22),
            (
                Error::UnsupportedExtension {
                    extension: text(),
                    format: text(),
                },
                23,
            ),
            (Error::Citeproc(text()), 24),
            (
                Error::Bibliography {
                    file: text(),
                    message: text(),
                },
                25,
            ),
            (Error::EpubSubdirectory(text()), 31),
            (Error::Pdf(text()), 43),
            (
                Error::Xml {
                    file: text(),
                    message: text(),
                },
                44,
            ),
            (Error::PdfProgramNotFound(text()), 47),
            (
                Error::Http {
                    url: text(),
                    message: text(),
                },
                61,
            ),
            (Error::ShouldNeverHappen(text()), 62),
            (Error::Some(text()), 63),
            (Error::Parse(text()), 64),
            (Error::MakePdf(text()), 66),
            (Error::SyntaxMap(text()), 67),
            (
                Error::Filter {
                    filter: text(),
                    message: text(),
                },
                83,
            ),
            (Error::Lua(text()), 84),
            (Error::NoTemplate(text()), 87),
            (Error::NoScriptingEngine, 89),
            (Error::MacroLoop(text()), 91),
            (
                Error::Utf8Decoding {
                    source: text(),
                    offset: 0,
                    byte: 0,
                },
                92,
            ),
            (Error::IpynbDecoding(text()), 93),
            (Error::UnsupportedCharset(text()), 94),
            (Error::InputNotText(text()), 95),
            (Error::CouldNotFindDataFile(text()), 97),
            (Error::CouldNotFindMetadataFile(text()), 98),
            (Error::ResourceNotFound(text()), 99),
            (Error::Fatal(text()), 1),
        ];
        assert_eq!(cases.len(), PANDOC_EXIT_CODES.len());
        for (error, code) in cases {
            assert_eq!(error.exit_code(), code, "{error:?}");
            assert!(PANDOC_EXIT_CODES.contains(&(error.code(), code)));
            assert!(error.native_code().starts_with("E_"));
            assert!(error.native_code().len() > 2);
        }
    }

    #[test]
    fn an_uncaught_file_failure_has_the_text_of_ghc_only_in_compat_mode() {
        let failure = || Error::Io("dir: withFile: inappropriate type (Is a directory)".into());
        let compat = failure().uncaught_io(CompatMode::Pandoc3_14);
        assert_eq!(compat.exit_code(), 1);
        let text = compat.to_string();
        assert!(text.starts_with(
            "pandoc: dir: withFile: inappropriate type (Is a directory)\nHasCallStack backtrace:\n"
        ));
        assert!(text.ends_with("in ghc-internal:GHC.Internal.IO.Exception\n\n"));
        assert_eq!(failure().uncaught_io(CompatMode::Native), failure());
        let syntax = Error::SyntaxMap("bad".into());
        assert_eq!(syntax.clone().uncaught_io(CompatMode::Pandoc3_14), syntax);
    }
}
