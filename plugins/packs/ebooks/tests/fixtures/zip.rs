use weavon_archive::zip::ArchiveWriter;

pub(crate) fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = ArchiveWriter::new();
    for (name, data) in files {
        writer.write_deflated(name, data).expect("the entry writes");
    }
    writer.finish().expect("the archive writes")
}

pub(crate) fn zip_owned(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let named: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(name, data)| (name.as_str(), data.as_slice()))
        .collect();
    zip(&named)
}

pub(crate) struct Layout {
    pub(crate) head: Vec<u8>,
    pub(crate) zeros: u64,
    pub(crate) tail: Vec<u8>,
}

impl Layout {
    pub(crate) fn len(&self) -> u64 {
        self.head.len() as u64 + self.zeros + self.tail.len() as u64
    }

    pub(crate) fn read_at(&self, offset: u64, buf: &mut [u8]) -> usize {
        let zeros_start = self.head.len() as u64;
        let tail_start = zeros_start + self.zeros;
        let mut done = 0;
        while done < buf.len() {
            let at = offset + done as u64;
            let rest = &mut buf[done..];
            let count = if at < zeros_start {
                let from = &self.head[at as usize..];
                let count = from.len().min(rest.len());
                rest[..count].copy_from_slice(&from[..count]);
                count
            } else if at < tail_start {
                let count = (tail_start - at).min(rest.len() as u64) as usize;
                rest[..count].fill(0);
                count
            } else {
                let from = self
                    .tail
                    .get((at - tail_start) as usize..)
                    .unwrap_or_default();
                let count = from.len().min(rest.len());
                rest[..count].copy_from_slice(&from[..count]);
                count
            };
            if count == 0 {
                break;
            }
            done += count;
        }
        done
    }

    pub(crate) fn to_vec(&self) -> Vec<u8> {
        let mut bytes = vec![0; self.len() as usize];
        assert_eq!(self.read_at(0, &mut bytes), bytes.len());
        bytes
    }
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = flate2::Crc::new();
    crc.update(data);
    crc.sum()
}

fn zeros_crc32(mut len: u64) -> u32 {
    let mut total = flate2::Crc::new();
    let mut block = flate2::Crc::new();
    block.update(&[0]);
    while len > 0 {
        if len & 1 == 1 {
            total.combine(&block);
        }
        let mut doubled = flate2::Crc::new();
        doubled.combine(&block);
        doubled.combine(&block);
        block = doubled;
        len >>= 1;
    }
    total.sum()
}

fn put16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put64(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&value.to_le_bytes());
}

pub(crate) fn stored_zip(files: &[(&str, &[u8])], zeros: u64, zip64: bool) -> Layout {
    const FLAGS: u16 = 1 << 11;
    const DATE: u16 = (1 << 5) | 1;
    let version = if zip64 { 45 } else { 10 };
    let mut head = Vec::new();
    let mut central = Vec::new();
    let mut entry = |head: &mut Vec<u8>, name: &str, crc: u32, size: u64| {
        let offset = head.len() as u64;
        let size32 = u32::try_from(size).expect("a stored entry is below 4 GiB");
        put32(head, 0x0403_4B50);
        for value in [version, FLAGS, 0, 0, DATE] {
            put16(head, value);
        }
        for value in [crc, size32, size32] {
            put32(head, value);
        }
        put16(head, name.len() as u16);
        put16(head, 0);
        head.extend_from_slice(name.as_bytes());

        put32(&mut central, 0x0201_4B50);
        for value in [0x031E, version, FLAGS, 0, 0, DATE] {
            put16(&mut central, value);
        }
        put32(&mut central, crc);
        if zip64 {
            put32(&mut central, u32::MAX);
            put32(&mut central, u32::MAX);
        } else {
            put32(&mut central, size32);
            put32(&mut central, size32);
        }
        put16(&mut central, name.len() as u16);
        put16(&mut central, if zip64 { 28 } else { 0 });
        for value in [0, 0, 0] {
            put16(&mut central, value);
        }
        put32(&mut central, 0);
        put32(
            &mut central,
            if zip64 {
                u32::MAX
            } else {
                u32::try_from(offset).expect("the offset is below 4 GiB")
            },
        );
        central.extend_from_slice(name.as_bytes());
        if zip64 {
            put16(&mut central, 1);
            put16(&mut central, 24);
            put64(&mut central, size);
            put64(&mut central, size);
            put64(&mut central, offset);
        }
    };
    for (name, data) in files {
        entry(&mut head, name, crc32(data), data.len() as u64);
        head.extend_from_slice(data);
    }
    entry(&mut head, "Data/padding.bin", zeros_crc32(zeros), zeros);
    let count = files.len() as u64 + 1;
    let directory_offset = head.len() as u64 + zeros;
    let directory_size = central.len() as u64;
    let mut tail = central;
    if zip64 {
        let record = directory_offset + directory_size;
        put32(&mut tail, 0x0606_4B50);
        put64(&mut tail, 44);
        put16(&mut tail, 0x031E);
        put16(&mut tail, 45);
        put32(&mut tail, 0);
        put32(&mut tail, 0);
        put64(&mut tail, count);
        put64(&mut tail, count);
        put64(&mut tail, directory_size);
        put64(&mut tail, directory_offset);
        put32(&mut tail, 0x0706_4B50);
        put32(&mut tail, 0);
        put64(&mut tail, record);
        put32(&mut tail, 1);
    }
    put32(&mut tail, 0x0605_4B50);
    put16(&mut tail, 0);
    put16(&mut tail, 0);
    let count16 = if zip64 { u16::MAX } else { count as u16 };
    put16(&mut tail, count16);
    put16(&mut tail, count16);
    if zip64 {
        put32(&mut tail, u32::MAX);
        put32(&mut tail, u32::MAX);
    } else {
        put32(&mut tail, directory_size as u32);
        put32(
            &mut tail,
            u32::try_from(directory_offset).expect("the directory is below 4 GiB"),
        );
    }
    put16(&mut tail, 0);
    Layout { head, zeros, tail }
}

pub(crate) fn stored_zip_of_len(files: &[(String, Vec<u8>)], len: u64) -> Layout {
    let named: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(name, data)| (name.as_str(), data.as_slice()))
        .collect();
    let empty = stored_zip(&named, 0, false).len();
    stored_zip(&named, len - empty, false)
}

pub(crate) const UTF8_NAME: u16 = 1 << 11;
pub(crate) const UNICODE_PATH: u16 = 0x7075;

pub(crate) struct RawEntry {
    pub(crate) name: Vec<u8>,
    pub(crate) flags: u16,
    pub(crate) extra: Vec<u8>,
    pub(crate) method: u16,
    pub(crate) data: Vec<u8>,
    pub(crate) crc: u32,
    pub(crate) size: u32,
}

impl RawEntry {
    pub(crate) fn stored(name: &[u8], data: &[u8]) -> RawEntry {
        RawEntry {
            name: name.to_vec(),
            flags: 0,
            extra: Vec::new(),
            method: 0,
            data: data.to_vec(),
            crc: crc32(data),
            size: u32::try_from(data.len()).expect("the entry is below 4 GiB"),
        }
    }

    pub(crate) fn deflated(name: &[u8], data: &[u8]) -> RawEntry {
        let archive = zip(&[("entry", data)]);
        let field = |at: usize| usize::from(u16::from_le_bytes([archive[at], archive[at + 1]]));
        let compressed = u32::from_le_bytes(archive[18..22].try_into().expect("4 bytes"));
        let start = 30 + field(26) + field(28);
        RawEntry {
            method: 8,
            data: archive[start..start + compressed as usize].to_vec(),
            ..RawEntry::stored(name, data)
        }
    }

    pub(crate) fn unicode_path(mut self, name_crc: u32, name: &[u8]) -> RawEntry {
        put16(&mut self.extra, UNICODE_PATH);
        put16(&mut self.extra, 5 + name.len() as u16);
        self.extra.push(1);
        put32(&mut self.extra, name_crc);
        self.extra.extend_from_slice(name);
        self
    }
}

pub(crate) fn name_crc(name: &[u8]) -> u32 {
    crc32(name)
}

pub(crate) fn raw_zip(entries: &[RawEntry]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for entry in entries {
        let offset = u32::try_from(out.len()).expect("the archive is below 4 GiB");
        let compressed = u32::try_from(entry.data.len()).expect("the entry is below 4 GiB");
        let name_len = entry.name.len() as u16;
        put32(&mut out, 0x0403_4B50);
        for value in [20, entry.flags, entry.method, 0, 0] {
            put16(&mut out, value);
        }
        for value in [entry.crc, compressed, entry.size] {
            put32(&mut out, value);
        }
        put16(&mut out, name_len);
        put16(&mut out, 0);
        out.extend_from_slice(&entry.name);
        out.extend_from_slice(&entry.data);

        put32(&mut central, 0x0201_4B50);
        for value in [0x031E, 20, entry.flags, entry.method, 0, 0] {
            put16(&mut central, value);
        }
        for value in [entry.crc, compressed, entry.size] {
            put32(&mut central, value);
        }
        for value in [name_len, entry.extra.len() as u16, 0, 0, 0] {
            put16(&mut central, value);
        }
        put32(&mut central, 0);
        put32(&mut central, offset);
        central.extend_from_slice(&entry.name);
        central.extend_from_slice(&entry.extra);
    }
    let count = entries.len() as u16;
    let directory_offset = u32::try_from(out.len()).expect("the archive is below 4 GiB");
    let directory_size = central.len() as u32;
    out.extend_from_slice(&central);
    put32(&mut out, 0x0605_4B50);
    for value in [0, 0, count, count] {
        put16(&mut out, value);
    }
    put32(&mut out, directory_size);
    put32(&mut out, directory_offset);
    put16(&mut out, 0);
    out
}
