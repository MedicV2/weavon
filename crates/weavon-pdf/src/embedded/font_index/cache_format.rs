use super::*;
use weavon_ast::slicing::SliceExt as _;

pub(super) fn put_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

pub(super) fn put_str(out: &mut Vec<u8>, s: &str) {
    let len = u16::try_from(s.len()).unwrap_or(u16::MAX);
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(s.as_bytes().at(..usize::from(len)));
}

pub(super) fn take_bytes<'a>(cur: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    let (head, tail) = cur.split_at_checked(n)?;
    *cur = tail;
    Some(head)
}

pub(super) fn take_u8(cur: &mut &[u8]) -> Option<u8> {
    Some(take_bytes(cur, 1)?[0])
}

pub(super) fn take_u16(cur: &mut &[u8]) -> Option<u16> {
    Some(u16::from_le_bytes(take_bytes(cur, 2)?.try_into().ok()?))
}

pub(super) fn take_i16(cur: &mut &[u8]) -> Option<i16> {
    Some(i16::from_le_bytes(take_bytes(cur, 2)?.try_into().ok()?))
}

pub(super) fn take_u32(cur: &mut &[u8]) -> Option<u32> {
    Some(u32::from_le_bytes(take_bytes(cur, 4)?.try_into().ok()?))
}

pub(super) fn take_i64(cur: &mut &[u8]) -> Option<i64> {
    Some(i64::from_le_bytes(take_bytes(cur, 8)?.try_into().ok()?))
}

pub(super) fn take_u64(cur: &mut &[u8]) -> Option<u64> {
    Some(u64::from_le_bytes(take_bytes(cur, 8)?.try_into().ok()?))
}

pub(super) fn take_str(cur: &mut &[u8]) -> Option<String> {
    let len = usize::from(take_u16(cur)?);
    let raw = take_bytes(cur, len)?;
    std::str::from_utf8(raw).ok().map(str::to_owned)
}

impl FontIndex {
    /// Serializes the index into the compact `WVNFI001` binary format.
    pub(in super::super) fn serialize(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.faces.len() * 96 + 256);
        out.extend_from_slice(CACHE_MAGIC);
        put_u32(&mut out, self.roots.len() as u32);
        for root in &self.roots {
            put_str(&mut out, root);
        }
        put_u32(&mut out, self.watched.len() as u32);
        for stamp in &self.watched {
            put_str(&mut out, &stamp.path);
            out.extend_from_slice(&stamp.mtime_sec.to_le_bytes());
            out.extend_from_slice(&stamp.mtime_nsec.to_le_bytes());
        }
        put_u32(&mut out, self.paths.len() as u32);
        for path in &self.paths {
            put_str(&mut out, path);
        }
        put_u32(&mut out, self.faces.len() as u32);
        for face in &self.faces {
            put_u32(&mut out, face.path_id);
            out.extend_from_slice(&face.face_index.to_le_bytes());
            put_str(&mut out, &face.family);
            put_str(&mut out, &face.postscript);
            out.extend_from_slice(&face.style.weight.to_le_bytes());
            out.extend_from_slice(&face.style.width.to_le_bytes());
            let flags = u8::from(face.style.italic)
                | (u8::from(face.is_cff) << 1)
                | (u8::from(face.is_hidden_ui) << 2)
                | (u8::from(face.is_pan_unicode) << 3)
                | ((face.class as u8) << 4);
            out.push(flags);
            out.extend_from_slice(&face.units_per_em.to_le_bytes());
            out.extend_from_slice(&face.x_height.to_le_bytes());
            out.extend_from_slice(&face.cap_height.to_le_bytes());
            out.extend_from_slice(&face.ideo_height.to_le_bytes());
            out.extend_from_slice(&face.coverage.script_mask.to_le_bytes());
            for word in face.coverage.bmp_pages {
                out.extend_from_slice(&word.to_le_bytes());
            }
            out.extend_from_slice(&face.coverage.smp_pages.to_le_bytes());
        }
        out
    }

    /// Deserializes a `WVNFI001` cache buffer, returning `None` if corrupt or
    /// truncated.
    pub(in super::super) fn deserialize(bytes: &[u8]) -> Option<Self> {
        if bytes.get(..8)? != CACHE_MAGIC {
            return None;
        }
        let mut cur = bytes.at(8..);
        let root_count = take_u32(&mut cur)? as usize;
        if root_count > 1024 {
            return None;
        }
        let mut roots = Vec::with_capacity(root_count);
        for _ in 0..root_count {
            roots.push(take_str(&mut cur)?);
        }
        let watched_count = take_u32(&mut cur)? as usize;
        if watched_count > 4096 {
            return None;
        }
        let mut watched = Vec::with_capacity(watched_count);
        for _ in 0..watched_count {
            let path = take_str(&mut cur)?;
            let mtime_sec = take_i64(&mut cur)?;
            let mtime_nsec = take_u32(&mut cur)?;
            watched.push(DirStamp {
                path,
                mtime_sec,
                mtime_nsec,
            });
        }
        let path_count = take_u32(&mut cur)? as usize;
        if path_count > 65_536 {
            return None;
        }
        let mut paths = Vec::with_capacity(path_count);
        for _ in 0..path_count {
            paths.push(take_str(&mut cur)?);
        }
        let face_count = take_u32(&mut cur)? as usize;
        if face_count > 131_072 {
            return None;
        }
        let mut faces = Vec::with_capacity(face_count);
        for _ in 0..face_count {
            let path_id = take_u32(&mut cur)?;
            if (path_id as usize) >= paths.len() {
                return None;
            }
            let face_index = take_u16(&mut cur)?;
            let family = take_str(&mut cur)?;
            let postscript = take_str(&mut cur)?;
            let weight = take_u16(&mut cur)?;
            let width = take_u16(&mut cur)?;
            let flags = take_u8(&mut cur)?;
            let units_per_em = take_u16(&mut cur)?;
            let x_height = take_i16(&mut cur)?;
            let cap_height = take_i16(&mut cur)?;
            let ideo_height = take_i16(&mut cur)?;
            let script_mask = take_u64(&mut cur)?;
            let bmp_pages = [
                take_u64(&mut cur)?,
                take_u64(&mut cur)?,
                take_u64(&mut cur)?,
                take_u64(&mut cur)?,
            ];
            let smp_pages = take_u64(&mut cur)?;
            faces.push(IndexedFace {
                path_id,
                face_index,
                family,
                postscript,
                style: FaceStyle {
                    weight,
                    italic: flags & 1 != 0,
                    width,
                },
                class: IndexedClass::from_u8((flags >> 4) & 0x03),
                is_cff: flags & 2 != 0,
                is_hidden_ui: flags & 4 != 0,
                is_pan_unicode: flags & 8 != 0,
                units_per_em,
                x_height,
                cap_height,
                ideo_height,
                coverage: CoverageSummary {
                    script_mask,
                    bmp_pages,
                    smp_pages,
                },
            });
        }
        if !cur.is_empty() {
            return None;
        }
        Some(Self {
            roots,
            watched,
            paths,
            faces,
        })
    }
}
