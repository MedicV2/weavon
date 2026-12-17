use std::fmt;

pub(crate) const HEADER_SEARCH_LEN: usize = 1024;

/// The PDF version of the file header, as in `%PDF-1.7`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    /// The number before the point.
    pub major: u8,
    /// The number after the point.
    pub minor: u8,
}

impl fmt::Display for Version {
    #[inline]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

impl Version {
    /// Reads the PDF version from the header at the start of a file.
    /// Returns `None` when a byte other than CR or LF follows the version
    /// (ISO 32000-1, 7.5.2).
    /// The version in the catalog can be higher than the header version.
    #[inline]
    pub fn from_header(bytes: &[u8]) -> Option<Self> {
        let head = &bytes[..bytes.len().min(HEADER_SEARCH_LEN)];
        let at = head.windows(5).position(|window| window == b"%PDF-")?;
        let mut rest = &head[at + 5..];
        let major = number(&mut rest)?;
        rest = rest.strip_prefix(b".")?;
        let minor = number(&mut rest)?;
        matches!(rest, [] | [b'\r' | b'\n', ..]).then_some(Self { major, minor })
    }
}

fn number(rest: &mut &[u8]) -> Option<u8> {
    let mut value = None;
    while let [digit @ b'0'..=b'9', tail @ ..] = *rest {
        value = Some(
            value
                .unwrap_or(0u8)
                .checked_mul(10)?
                .checked_add(digit - b'0')?,
        );
        *rest = tail;
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_header_version_has_two_numbers_and_fits_the_search_window() {
        for (bytes, minor) in [
            (b"%PDF-1.7\r\n".as_slice(), 7),
            (b"%PDF-1.7\n", 7),
            (b"%PDF-1.4\r%\xE2\xE3\xCF\xD3", 4),
            (b"%PDF-1.0", 0),
        ] {
            assert_eq!(
                Version::from_header(bytes),
                Some(Version { major: 1, minor })
            );
        }
        assert_eq!(
            Version::from_header(b"%PDF-2.0"),
            Some(Version { major: 2, minor: 0 })
        );
        for bytes in [
            b"%PDF-x.7".as_slice(),
            b"%PDF-1x.7",
            b"%PDF-1.",
            b"%PDF-256.0",
            b"%PDF-1.7junk",
            b"%PDF-1.7junk\n",
            b"%PDF-1.7 \n",
        ] {
            assert!(
                Version::from_header(bytes).is_none(),
                "{}",
                bytes.escape_ascii()
            );
        }
        let mut bytes = vec![b' '; HEADER_SEARCH_LEN];
        bytes.extend_from_slice(b"%PDF-2.0");
        assert!(Version::from_header(&bytes).is_none());
    }
}
