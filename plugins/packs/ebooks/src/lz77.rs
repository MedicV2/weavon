use weavon_plugin_sdk::Failure;

pub(crate) fn decompress(record: &[u8], cap: usize) -> Result<Vec<u8>, Failure> {
    let mut out: Vec<u8> = Vec::with_capacity(cap.min(record.len().saturating_mul(4)));
    let mut at = 0;
    while let Some(&byte) = record.get(at) {
        at += 1;
        match byte {
            0x01..=0x08 => {
                let end = at + usize::from(byte);
                out.extend_from_slice(record.get(at..end).ok_or(Failure::Malformed)?);
                at = end;
            }
            0x80..=0xBF => {
                let low = *record.get(at).ok_or(Failure::Malformed)?;
                at += 1;
                let pair = u16::from_be_bytes([byte, low]) & 0x3FFF;
                let distance = usize::from(pair >> 3);
                let length = usize::from(pair & 0x07) + 3;
                let start = match out.len().checked_sub(distance) {
                    Some(start) if distance > 0 => start,
                    _ => return Err(Failure::Malformed),
                };
                if distance >= length {
                    out.extend_from_within(start..start + length);
                } else {
                    for index in start..start + length {
                        out.push(out[index]);
                    }
                }
            }
            0xC0..=0xFF => out.extend_from_slice(&[b' ', byte ^ 0x80]),
            _ => out.push(byte),
        }
        if out.len() > cap {
            return Err(Failure::Malformed);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use weavon_plugin_sdk::Failure;

    use super::decompress;

    #[test]
    fn codes_give_literals_runs_copies_and_spaces() {
        let record = [b'a', b'b', b'c', 0x80, 0x18, 0xE4, 0x02, 0xC3, 0x01];
        assert_eq!(
            decompress(&record, 64).as_deref(),
            Ok(&b"abcabc d\xC3\x01"[..])
        );
    }

    #[test]
    fn overlapping_copy_repeats_the_last_bytes() {
        assert_eq!(
            decompress(&[b'x', 0x80, 0x0F], 64).as_deref(),
            Ok(&b"xxxxxxxxxxx"[..])
        );
    }

    #[test]
    fn broken_records_are_malformed() {
        assert_eq!(decompress(&[0x80, 0x08], 64), Err(Failure::Malformed));
        assert_eq!(decompress(&[b'a', 0x80, 0x10], 64), Err(Failure::Malformed));
        assert_eq!(decompress(&[0x03, b'a'], 64), Err(Failure::Malformed));
        assert_eq!(decompress(&[b'a', 0x80], 64), Err(Failure::Malformed));
        assert_eq!(decompress(&[0xC1, 0xC1], 3), Err(Failure::Malformed));
    }
}
