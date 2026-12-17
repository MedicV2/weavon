use std::fmt;
use std::io;

use crate::limits::Limit;
use crate::object::{Name, ObjRef};
use crate::page_range::PageRangeError;

/// An error of a read or a write of PDF objects.
#[derive(Debug)]
#[non_exhaustive]
pub enum CosError {
    /// The byte source or the output failed.
    Io(io::Error),
    /// The bytes do not follow the PDF syntax.
    Malformed {
        /// The byte offset of the problem, or zero if the offset is unknown.
        offset: u64,
        /// What is wrong.
        reason: &'static str,
    },
    /// The input passed a limit of [`CosLimits`](crate::CosLimits).
    Limit(Limit),
    /// The trailer has an `/Encrypt` entry. The crate cannot decrypt.
    Encrypted,
    /// A stream uses a filter that the crate cannot decode.
    UnsupportedFilter(Name),
    /// A reference occurs twice in a chain or a tree that requires unique nodes.
    Cycle(ObjRef),
    /// A repair scan made the cross-reference index, or the file does not
    /// end with `startxref`, an offset and `%%EOF`, so an incremental
    /// update has no valid `/Prev` section to point at.
    DamagedXref,
    /// The cancel token of the limits is set.
    Cancelled,
    /// The deadline of the limits passed.
    Timeout,
    /// An incremental update needs a value that the writer cannot write,
    /// such as an object number above 4294967294 or an offset of more than
    /// 10 digits in a cross-reference table.
    Overflow(&'static str),
    /// A page list does not fit the pages of the document.
    Pages(PageRangeError),
    /// A page cannot take a change.
    Page {
        /// The 1-based number of the page.
        number: usize,
        /// Why the page cannot take the change.
        reason: &'static str,
    },
    /// A form field cannot take a value.
    Field {
        /// The full name of the field.
        name: String,
        /// Why the field cannot take the value.
        reason: &'static str,
    },
    /// An argument of the call is not valid, such as a number that is not
    /// finite or an opacity above 1.
    Invalid(&'static str),
}

impl CosError {
    pub(crate) fn malformed(offset: u64, reason: &'static str) -> Self {
        CosError::Malformed { offset, reason }
    }
}

pub(crate) fn skip_damage<T>(result: Result<T>) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(CosError::Malformed { .. } | CosError::UnsupportedFilter(_) | CosError::Cycle(_)) => {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

impl fmt::Display for CosError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CosError::Io(error) => write!(f, "the PDF bytes cannot be read or written ({error})"),
            CosError::Malformed { offset, reason } => {
                write!(f, "the PDF is malformed at byte {offset} ({reason})")
            }
            CosError::Limit(limit) => write!(f, "the PDF passed the limit {limit}"),
            CosError::Encrypted => f.write_str("the PDF is encrypted"),
            CosError::UnsupportedFilter(name) => write!(
                f,
                "the stream filter /{} is not supported",
                String::from_utf8_lossy(name.as_bytes())
            ),
            CosError::Cycle(r) => write!(f, "the reference {r} refers back to itself"),
            CosError::DamagedXref => f.write_str(
                "the cross-reference data is damaged, so an incremental update cannot follow it",
            ),
            CosError::Cancelled => f.write_str("the read was cancelled"),
            CosError::Timeout => f.write_str("the read passed its deadline"),
            CosError::Overflow(reason) => write!(f, "the update cannot be written ({reason})"),
            CosError::Pages(error) => {
                write!(f, "the page list does not fit the document ({error})")
            }
            CosError::Page { number, reason } => {
                write!(f, "page {number} cannot take the change ({reason})")
            }
            CosError::Field { name, reason } => {
                write!(f, "the form field {name} cannot take the value ({reason})")
            }
            CosError::Invalid(reason) => write!(f, "the argument is not valid ({reason})"),
        }
    }
}

impl std::error::Error for CosError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            CosError::Io(error) => Some(error),
            CosError::Pages(error) => Some(error),
            _ => None,
        }
    }
}

impl From<PageRangeError> for CosError {
    fn from(error: PageRangeError) -> Self {
        CosError::Pages(error)
    }
}

/// Returns the `CosError` that `error` holds, or `CosError::Io` when
/// `error` holds no `CosError`.
impl From<io::Error> for CosError {
    fn from(error: io::Error) -> Self {
        error.downcast::<CosError>().unwrap_or_else(CosError::Io)
    }
}

/// Puts `error` in an `io::Error`, from which `CosError::from` takes it
/// back.
impl From<CosError> for io::Error {
    fn from(error: CosError) -> Self {
        io::Error::other(error)
    }
}

pub(crate) type Result<T> = std::result::Result<T, CosError>;
