//! Maildir folders in a tar archive (POSIX ustar, with the GNU long name
//! and the pax `path` and `size` records).
//!
//! Each regular file in a folder named `cur` or `new` is one RFC 5322
//! message. File names that start with a dot are skipped. The messages come
//! in the order of their file names, which start with the delivery time in
//! Maildir, and then in the order of their paths.

use weavon_core::byte_source::ByteSource;

use crate::model::Mail;
use crate::source::{Cursor, read_vec};
use crate::{MAX_MESSAGE_BYTES, MAX_MESSAGES, MailError, rfc5322};

const BLOCK: u64 = 512;
const MAGIC: std::ops::Range<usize> = 257..262;
const MAX_HEADERS: usize = 1 << 16;
const MAX_META_BYTES: u64 = 64 << 10;

pub(crate) fn is_tar(head: &[u8]) -> bool {
    head.get(MAGIC) == Some(b"ustar".as_slice())
        && head
            .get(..BLOCK as usize)
            .and_then(|header| <&[u8; 512]>::try_from(header).ok())
            .is_some_and(checksum_matches)
}

fn checksum_matches(header: &[u8; 512]) -> bool {
    let sum: u64 = header
        .iter()
        .enumerate()
        .map(|(index, &byte)| {
            if (148..156).contains(&index) {
                u64::from(b' ')
            } else {
                u64::from(byte)
            }
        })
        .sum();
    tar_number(&header[148..156]) == Some(sum)
}

/// Reads an octal number field, or a base-256 number when the high bit of
/// the first byte is set, as GNU tar writes large sizes.
fn tar_number(field: &[u8]) -> Option<u64> {
    if let Some((&first, rest)) = field.split_first()
        && first & 0x80 != 0
    {
        return rest
            .iter()
            .try_fold(u64::from(first & 0x7F), |value, &byte| {
                value.checked_mul(256)?.checked_add(u64::from(byte))
            });
    }
    let digits = field
        .iter()
        .skip_while(|&&byte| byte == b' ')
        .take_while(|&&byte| byte != 0 && byte != b' ');
    let mut value = 0u64;
    let mut any = false;
    for &digit in digits {
        if !(b'0'..=b'7').contains(&digit) {
            return None;
        }
        value = value.checked_mul(8)?.checked_add(u64::from(digit - b'0'))?;
        any = true;
    }
    any.then_some(value)
}

fn field_text(field: &[u8]) -> String {
    let end = field
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(field.len());
    String::from_utf8_lossy(&field[..end]).into_owned()
}

struct MessageFile {
    path: String,
    offset: u64,
    size: u64,
}

impl MessageFile {
    fn file_name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or_default()
    }
}

fn is_message_path(path: &str) -> bool {
    let mut names = path.rsplit('/').filter(|name| !name.is_empty());
    let file = names.next().unwrap_or_default();
    let folder = names.next().unwrap_or_default();
    !file.starts_with('.') && matches!(folder, "cur" | "new")
}

pub(crate) fn for_each_message(
    source: &dyn ByteSource,
    emit: &mut dyn FnMut(Mail) -> Result<(), MailError>,
) -> Result<(), MailError> {
    let mut files = message_files(source)?;
    files.sort_by(|a, b| a.file_name().cmp(b.file_name()).then(a.path.cmp(&b.path)));
    for file in files {
        let bytes = read_vec(source, file.offset, file.size, MAX_MESSAGE_BYTES as u64)?;
        emit(rfc5322::parse(&bytes)?)?;
    }
    Ok(())
}

fn message_files(source: &dyn ByteSource) -> Result<Vec<MessageFile>, MailError> {
    let mut cursor = Cursor::new(source, 0, source.len());
    let mut files = Vec::new();
    let mut overrides = Overrides::default();
    for _ in 0..MAX_HEADERS {
        if cursor.remaining() < BLOCK {
            return Ok(files);
        }
        let header: [u8; 512] = cursor.array()?;
        if header.iter().all(|&byte| byte == 0) {
            return Ok(files);
        }
        if !checksum_matches(&header) {
            return Err(MailError::Malformed);
        }
        let header_size = tar_number(&header[124..136]).ok_or(MailError::Malformed)?;
        let offset = cursor.position();
        let meta = || read_vec(source, offset, header_size, MAX_META_BYTES);
        let size = match header[156] {
            b'L' => {
                overrides.path = Some(field_text(&meta()?));
                header_size
            }
            b'x' => {
                overrides.read_pax(&meta()?)?;
                header_size
            }
            b'g' | b'K' => header_size,
            typeflag => {
                let Overrides { path, size } = std::mem::take(&mut overrides);
                let size = size.unwrap_or(header_size);
                if matches!(typeflag, b'0' | 0) {
                    let path = path.unwrap_or_else(|| header_path(&header));
                    if is_message_path(&path) {
                        if files.len() == MAX_MESSAGES {
                            return Err(MailError::Limit);
                        }
                        files.push(MessageFile { path, offset, size });
                    }
                }
                size
            }
        };
        let padded = size
            .checked_next_multiple_of(BLOCK)
            .ok_or(MailError::Malformed)?;
        cursor.skip(padded)?;
    }
    Err(MailError::Limit)
}

/// GNU headers have no prefix field.
fn header_path(header: &[u8; 512]) -> String {
    let name = field_text(&header[..100]);
    let prefix = if &header[257..263] == b"ustar\0" {
        field_text(&header[345..500])
    } else {
        String::new()
    };
    if prefix.is_empty() {
        name
    } else {
        format!("{prefix}/{name}")
    }
}

#[derive(Default)]
struct Overrides {
    path: Option<String>,
    size: Option<u64>,
}

impl Overrides {
    /// Each pax record is `LENGTH KEY=VALUE` and a newline, and `LENGTH`
    /// counts the whole record.
    fn read_pax(&mut self, data: &[u8]) -> Result<(), MailError> {
        let mut rest = data;
        while !rest.is_empty() {
            let space = rest
                .iter()
                .position(|&byte| byte == b' ')
                .ok_or(MailError::Malformed)?;
            let len = decimal(&rest[..space])
                .and_then(|len| usize::try_from(len).ok())
                .ok_or(MailError::Malformed)?;
            let record = rest
                .get(space + 1..len)
                .and_then(|record| record.strip_suffix(b"\n"))
                .ok_or(MailError::Malformed)?;
            if let Some(value) = record.strip_prefix(b"path=") {
                self.path = Some(String::from_utf8_lossy(value).into_owned());
            } else if let Some(value) = record.strip_prefix(b"size=") {
                self.size = Some(decimal(value).ok_or(MailError::Malformed)?);
            }
            rest = &rest[len..];
        }
        Ok(())
    }
}

fn decimal(digits: &[u8]) -> Option<u64> {
    std::str::from_utf8(digits)
        .ok()
        .filter(|text| text.bytes().all(|byte| byte.is_ascii_digit()))?
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tar_numbers_are_octal_or_base_256() {
        assert_eq!(tar_number(b"00000001750\0"), Some(1000));
        assert_eq!(tar_number(b"   17 \0"), Some(15));
        assert_eq!(
            tar_number(&[0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x03, 0xE8]),
            Some(1000)
        );
        assert_eq!(tar_number(b"0009\0"), None);
        assert_eq!(tar_number(b"\0\0\0"), None);
    }

    #[test]
    fn only_files_in_cur_or_new_are_messages() {
        assert!(is_message_path("Maildir/cur/1700000000.M1P2.host:2,S"));
        assert!(is_message_path("new/1"));
        assert!(!is_message_path("Maildir/tmp/1"));
        assert!(!is_message_path("Maildir/cur/.hidden"));
        assert!(!is_message_path("cur"));
    }

    #[test]
    fn pax_records_give_the_path_and_the_size() {
        let mut overrides = Overrides::default();
        let data = b"20 mtime=1700000000\n22 path=Maildir/cur/1\n12 size=345\n";
        assert_eq!(overrides.read_pax(data), Ok(()));
        assert_eq!(overrides.path.as_deref(), Some("Maildir/cur/1"));
        assert_eq!(overrides.size, Some(345));
    }

    #[test]
    fn broken_pax_records_are_malformed() {
        for data in [
            b"99 path=x\n".as_slice(),
            b"0 path=x\n",
            b"+9 path=x\n",
            b"11 size=-5\n",
            b"11 size=+5\n",
            b"8 size=\n",
            b"29 size=99999999999999999999\n",
        ] {
            let result = Overrides::default().read_pax(data);
            assert_eq!(result, Err(MailError::Malformed), "{data:?}");
        }
    }
}
