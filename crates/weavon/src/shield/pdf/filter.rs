//! The stream filters that hold text (ISO 32000-1, clause 7.4).

use std::io::Read;

use flate2::read::ZlibDecoder;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum FilterError {
    Corrupt(&'static str),
    Unsupported(String),
    TooLarge,
}

impl std::fmt::Display for FilterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FilterError::Corrupt(filter) => write!(f, "the {filter} data is not valid"),
            FilterError::Unsupported(filter) => {
                write!(f, "the scan does not decode the {filter} filter")
            }
            FilterError::TooLarge => f.write_str("the decoded stream is larger than the limit"),
        }
    }
}

pub(super) fn decode(name: &str, data: &[u8], limit: u64) -> Result<Vec<u8>, FilterError> {
    let mut out = Output {
        bytes: Vec::new(),
        limit: usize::try_from(limit).unwrap_or(usize::MAX),
    };
    weavon_ast::match_name! { name,
        "FlateDecode" | "Fl" => return inflate(data, limit),
        "ASCIIHexDecode" | "AHx" => ascii_hex(data, &mut out)?,
        "ASCII85Decode" | "A85" => ascii85(data, &mut out)?,
        "RunLengthDecode" | "RL" => run_length(data, &mut out)?,
        other => return Err(FilterError::Unsupported(other.to_owned())),
    }
    Ok(out.bytes)
}

/// The decoded bytes of a filter.
struct Output {
    bytes: Vec<u8>,
    limit: usize,
}

impl Output {
    fn room(&self, count: usize) -> Result<(), FilterError> {
        if self.bytes.len().saturating_add(count) > self.limit {
            return Err(FilterError::TooLarge);
        }
        Ok(())
    }

    fn extend(&mut self, more: &[u8]) -> Result<(), FilterError> {
        self.room(more.len())?;
        self.bytes.extend_from_slice(more);
        Ok(())
    }

    fn repeat(&mut self, byte: u8, count: usize) -> Result<(), FilterError> {
        self.room(count)?;
        self.bytes.extend(std::iter::repeat_n(byte, count));
        Ok(())
    }
}

fn inflate(data: &[u8], limit: u64) -> Result<Vec<u8>, FilterError> {
    let mut out = Vec::new();
    ZlibDecoder::new(data)
        .take(limit.saturating_add(1))
        .read_to_end(&mut out)
        .map_err(|_| FilterError::Corrupt("FlateDecode"))?;
    if u64::try_from(out.len()).unwrap_or(u64::MAX) > limit {
        return Err(FilterError::TooLarge);
    }
    Ok(out)
}

fn ascii_hex(data: &[u8], out: &mut Output) -> Result<(), FilterError> {
    let mut high = None;
    for byte in data.iter().take_while(|&&byte| byte != b'>') {
        let Some(digit) = char::from(*byte)
            .to_digit(16)
            .and_then(|digit| u8::try_from(digit).ok())
        else {
            continue;
        };
        match high.take() {
            Some(high) => out.extend(&[high * 16 + digit])?,
            None => high = Some(digit),
        }
    }
    if let Some(high) = high {
        out.extend(&[high * 16])?;
    }
    Ok(())
}

fn ascii85(data: &[u8], out: &mut Output) -> Result<(), FilterError> {
    let mut group = [0u8; 5];
    let mut count = 0;
    let mut bytes = data.iter().copied();
    if data.starts_with(b"<~") {
        bytes.nth(1);
    }
    for byte in bytes {
        match byte {
            b'~' => break,
            b'z' if count == 0 => out.extend(&[0; 4])?,
            b'!'..=b'u' => {
                if let Some(slot) = group.get_mut(count) {
                    *slot = byte - b'!';
                }
                count += 1;
                if count == 5 {
                    out.extend(&ascii85_group(&group)?)?;
                    count = 0;
                }
            }
            byte if super::lex::is_white(byte) => {}
            _ => return Err(FilterError::Corrupt("ASCII85Decode")),
        }
    }
    if count > 1 {
        for slot in group.iter_mut().skip(count) {
            *slot = 84;
        }
        let decoded = ascii85_group(&group)?;
        out.extend(decoded.get(..count - 1).unwrap_or(&[]))?;
    }
    Ok(())
}

fn ascii85_group(group: &[u8; 5]) -> Result<[u8; 4], FilterError> {
    let value = group
        .iter()
        .try_fold(0u32, |total, &digit| {
            total.checked_mul(85)?.checked_add(u32::from(digit))
        })
        .ok_or(FilterError::Corrupt("ASCII85Decode"))?;
    Ok(value.to_be_bytes())
}

fn run_length(data: &[u8], out: &mut Output) -> Result<(), FilterError> {
    let mut index = 0;
    while let Some(&length) = data.get(index) {
        index += 1;
        match length {
            128 => break,
            0..=127 => {
                let end = index + usize::from(length) + 1;
                out.extend(data.get(index..end.min(data.len())).unwrap_or(&[]))?;
                index = end;
            }
            _ => {
                if let Some(&byte) = data.get(index) {
                    out.repeat(byte, 257 - usize::from(length))?;
                }
                index += 1;
            }
        }
    }
    Ok(())
}
