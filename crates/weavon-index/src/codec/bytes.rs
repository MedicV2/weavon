use crate::error::IndexError;

#[derive(Default)]
pub(crate) struct ByteWriter {
    pub(crate) bytes: Vec<u8>,
}

impl ByteWriter {
    pub(crate) fn u8(&mut self, value: u8) {
        self.bytes.push(value);
    }

    pub(crate) fn u32(&mut self, value: u32) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    pub(crate) fn u64(&mut self, value: u64) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    pub(crate) fn i64(&mut self, value: i64) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    pub(crate) fn raw(&mut self, value: &[u8]) {
        self.bytes.extend_from_slice(value);
    }

    pub(crate) fn varint(&mut self, mut value: u64) {
        while value >= 0x80 {
            self.bytes.push((value as u8) | 0x80);
            value >>= 7;
        }
        self.bytes.push(value as u8);
    }

    pub(crate) fn str(&mut self, value: &str) {
        self.varint(value.len() as u64);
        self.raw(value.as_bytes());
    }
}

pub(crate) struct ByteReader<'a> {
    bytes: &'a [u8],
    section: &'static str,
}

impl<'a> ByteReader<'a> {
    pub(crate) fn new(bytes: &'a [u8], section: &'static str) -> Self {
        ByteReader { bytes, section }
    }

    pub(crate) fn corrupt(&self, reason: &'static str) -> IndexError {
        IndexError::Corrupt {
            section: self.section,
            reason,
        }
    }

    #[inline(always)]
    pub(crate) fn take(&mut self, count: usize) -> Result<&'a [u8], IndexError> {
        if count > self.bytes.len() {
            return Err(self.corrupt("a value runs past the end of the section"));
        }
        let (head, tail) = self.bytes.split_at(count);
        self.bytes = tail;
        Ok(head)
    }

    #[inline(always)]
    pub(crate) fn array<const N: usize>(&mut self) -> Result<[u8; N], IndexError> {
        let mut out = [0u8; N];
        out.copy_from_slice(self.take(N)?);
        Ok(out)
    }

    #[inline(always)]
    pub(crate) fn u8(&mut self) -> Result<u8, IndexError> {
        Ok(self.array::<1>()?[0])
    }

    #[inline(always)]
    pub(crate) fn u32(&mut self) -> Result<u32, IndexError> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    #[inline(always)]
    pub(crate) fn u64(&mut self) -> Result<u64, IndexError> {
        Ok(u64::from_le_bytes(self.array()?))
    }

    #[inline(always)]
    pub(crate) fn i64(&mut self) -> Result<i64, IndexError> {
        Ok(i64::from_le_bytes(self.array()?))
    }

    #[inline(always)]
    pub(crate) fn varint(&mut self) -> Result<u64, IndexError> {
        if let Some((&byte, rest)) = self.bytes.split_first()
            && byte < 0x80
        {
            self.bytes = rest;
            return Ok(u64::from(byte));
        }
        self.long_varint()
    }

    fn long_varint(&mut self) -> Result<u64, IndexError> {
        let mut value = 0u64;
        let mut shift = 0;
        while shift < 64 {
            let byte = self.u8()?;
            let part = u64::from(byte & 0x7f);
            if shift == 63 && part > 1 {
                break;
            }
            value |= part << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
            shift += 7;
        }
        Err(self.corrupt("a number is larger than 64 bits"))
    }

    #[inline(always)]
    pub(crate) fn varint_u32(&mut self) -> Result<u32, IndexError> {
        u32::try_from(self.varint()?).map_err(|_| self.corrupt("a number is larger than 32 bits"))
    }

    #[inline(always)]
    pub(crate) fn str(&mut self) -> Result<&'a str, IndexError> {
        let len = usize::try_from(self.varint()?).unwrap_or(usize::MAX);
        let bytes = self.take(len)?;
        std::str::from_utf8(bytes).map_err(|_| self.corrupt("a text is not UTF-8"))
    }

    pub(crate) fn count(&mut self, min_size: usize) -> Result<usize, IndexError> {
        let count = self.u32()? as usize;
        if count.saturating_mul(min_size) > self.bytes.len() {
            return Err(self.corrupt("a count is larger than the section can hold"));
        }
        Ok(count)
    }

    pub(crate) fn finish(&self) -> Result<(), IndexError> {
        if self.bytes.is_empty() {
            Ok(())
        } else {
            Err(self.corrupt("the section has bytes after its last value"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn varints_round_trip_and_reject_overflow() {
        let mut writer = ByteWriter::default();
        for value in [0, 1, 127, 128, 300, u64::from(u32::MAX), u64::MAX] {
            writer.varint(value);
        }
        let mut reader = ByteReader::new(&writer.bytes, "test");
        for value in [0, 1, 127, 128, 300, u64::from(u32::MAX), u64::MAX] {
            assert_eq!(reader.varint().unwrap(), value);
        }
        reader.finish().unwrap();
        let overflow = [0xff; 10];
        assert!(ByteReader::new(&overflow, "test").varint().is_err());
        assert!(ByteReader::new(&[0x80], "test").varint().is_err());
    }

    #[test]
    fn counts_are_checked_before_allocation() {
        let bytes = [0xff, 0xff, 0xff, 0x7f, 0, 0];
        let mut reader = ByteReader::new(&bytes, "test");
        assert!(matches!(
            reader.count(1),
            Err(IndexError::Corrupt {
                section: "test",
                ..
            })
        ));
        let mut reader = ByteReader::new(&[2, 0, 0, 0, 1, 2], "test");
        assert_eq!(reader.count(1).unwrap(), 2);
        let mut reader = ByteReader::new(&[2, 0, 0, 0, 1, 2], "test");
        assert!(reader.count(2).is_err());
    }
}
