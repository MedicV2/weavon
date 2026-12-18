use super::*;
use weavon_ast::slicing::SliceExt as _;

#[derive(Default)]
pub(super) struct Entries {
    dense: Vec<Option<Entry>>,
    sparse: crate::U32Map<Entry>,
    len: usize,
}

impl Entries {
    pub(super) fn len(&self) -> usize {
        self.len
    }

    pub(super) fn get(&self, id: u32) -> Option<Entry> {
        match self.dense.get(id as usize) {
            Some(Some(entry)) => Some(*entry),
            _ => self.sparse.get(&id).copied(),
        }
    }

    pub(super) fn insert(&mut self, id: u32, entry: Entry) {
        let index = id as usize;
        if let Some(slot @ Some(_)) = self.dense.get_mut(index) {
            *slot = Some(entry);
        } else if self.sparse.contains_key(&id) {
            self.sparse.insert(id, entry);
        } else {
            self.len += 1;
            if index < self.dense.len() {
                *self.dense.at_mut(index) = Some(entry);
            } else if index <= dense_limit(self.len) {
                self.dense.resize(index + 1, None);
                *self.dense.at_mut(index) = Some(entry);
            } else {
                self.sparse.insert(id, entry);
            }
        }
    }

    fn reserve(&mut self, start: u32, count: usize) {
        let end = (start as usize).saturating_add(count);
        if end > self.dense.len() && end <= dense_limit(self.len + count) {
            self.dense.reserve_exact(end - self.dense.len());
        }
    }

    pub(super) fn insert_if_absent(&mut self, id: u32, entry: Entry) {
        if self.get(id).is_none() {
            self.insert(id, entry);
        }
    }

    pub(super) fn clear(&mut self) {
        *self = Entries::default();
    }

    pub(super) fn ids(&self) -> Vec<u32> {
        let mut ids: Vec<u32> = self.sparse.keys().collect();
        for (id, entry) in (0..=u32::MAX).zip(&self.dense) {
            if entry.is_some() {
                ids.push(id);
            }
        }
        ids.sort_cold();
        ids
    }
}

fn dense_limit(entries: usize) -> usize {
    entries.saturating_mul(2).saturating_add(4096)
}

pub(super) fn section_of(trailer: Dict) -> Section {
    let offset = |key: &str| {
        trailer
            .get(key)
            .and_then(Object::as_i64)
            .and_then(|value| usize::try_from(value).ok())
    };
    Section {
        prev: offset("Prev"),
        xref_stream: offset("XRefStm"),
        trailer,
    }
}

/// Returns a big-endian unsigned number.
pub(super) fn be(bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .fold(0u64, |value, &byte| value << 8 | u64::from(byte))
}

/// Reads `n g` before the `obj` keyword at `at`. Returns the object
/// number and the offset of `n`.
pub(super) fn object_header_before(bytes: &[u8], at: usize) -> Option<(u32, usize)> {
    let is_white = super::super::parser::is_white;
    let mut position = at;
    let skip_white = |position: &mut usize| {
        while let Some(&b) = position.checked_sub(1).and_then(|i| bytes.get(i)) {
            if !is_white(b) {
                break;
            }
            *position -= 1;
        }
    };
    let digits = |position: &mut usize| {
        let end = *position;
        while end - *position < 10
            && let Some(&b) = position.checked_sub(1).and_then(|i| bytes.get(i))
            && b.is_ascii_digit()
        {
            *position -= 1;
        }
        (*position < end).then_some((*position, end))
    };
    skip_white(&mut position);
    digits(&mut position)?;
    let before = position;
    skip_white(&mut position);
    if position == before {
        return None;
    }
    let (start, end) = digits(&mut position)?;
    if position
        .checked_sub(1)
        .and_then(|i| bytes.get(i))
        .is_some_and(|&b| !is_white(b))
    {
        return None;
    }
    let id = std::str::from_utf8(bytes.get(start..end)?)
        .ok()?
        .parse()
        .ok()?;
    Some((id, start))
}

impl<'a> Document<'a> {
    /// Returns the first `endstream` at or after `start`. Each byte of
    /// the file is searched at most one time, also for many streams with
    /// a wrong `/Length`.
    pub(super) fn endstream_after(&mut self, start: usize) -> Result<Option<usize>> {
        let pos = self.endstreams.partition_point(|&(k, _)| k <= start);
        if let Some(&(_, found)) = pos.checked_sub(1).and_then(|i| self.endstreams.get(i))
            && found.is_none_or(|found| start <= found)
        {
            return Ok(found);
        }
        let later = self.endstreams.get(pos).copied();
        let found = match later {
            // No `endstream` starts in `from..found`, so the search stops
            // before `from`.
            Some((from, found)) => {
                let end = from.saturating_add(b"endstream".len() - 1);
                self.input.find(b"endstream", start, end)?.or(found)
            }
            None => self.input.find(b"endstream", start, usize::MAX)?,
        };
        if let Some(prev) = pos.checked_sub(1).and_then(|i| self.endstreams.get_mut(i))
            && prev.0 == start
        {
            prev.1 = found;
        } else {
            self.endstreams.insert_at(pos, (start, found));
        }
        Ok(found)
    }

    // Cross-reference data.

    /// Reads the cross-reference chain. Returns `false` when the data is
    /// broken, so the caller scans the file instead. A cycle and a chain
    /// that is too long are errors.
    pub(super) fn read_xref(&mut self) -> Result<bool> {
        let tail_start = self.input.len().saturating_sub(1024);
        let tail = self.input.window(tail_start, 1024)?;
        let from = tail_start - tail.base;
        let Some(position) = rfind(tail.get(from..).unwrap_or_default(), b"startxref") else {
            return Ok(false);
        };
        let mut parser = Parser::new(&tail, from + position + 9, 1);
        let Ok(Some(Token::Int(start))) = parser.lexer.next() else {
            return Ok(false);
        };
        let Ok(mut offset) = usize::try_from(start) else {
            return Ok(false);
        };
        let mut visited = HashSet::new();
        let mut streams_seen = HashSet::new();
        let mut first = true;
        loop {
            self.check_deadline()?;
            if !visited.insert(offset) {
                return Err(parse_error("the cross-reference /Prev chain has a cycle"));
            }
            if visited.len() > MAX_XREF_SECTIONS {
                return Err(parse_error(weavon_ast::join_text!(
                    "the cross-reference /Prev chain has more than ",
                    MAX_XREF_SECTIONS,
                    " sections"
                )));
            }
            let section = match self.read_section_at(offset) {
                Some(section) => section,
                None if first => return Ok(false),
                None => break,
            };
            first = false;
            if let Some(stream) = section.xref_stream
                && streams_seen.insert(stream)
            {
                let _ = self.read_section_at(stream);
            }
            for (key, value) in section.trailer {
                self.trailer.insert_if_absent(key, value);
            }
            match section.prev {
                Some(prev) => offset = prev,
                None => break,
            }
        }
        Ok(true)
    }

    pub(super) fn read_section_at(&mut self, offset: usize) -> Option<Section> {
        if let Some(section) = self.read_section(offset) {
            return Some(section);
        }
        if self.header_offset > 0 {
            return self.read_section(offset.checked_add(self.header_offset)?);
        }
        None
    }

    pub(super) fn read_section(&mut self, offset: usize) -> Option<Section> {
        let mut size = FIRST_WINDOW;
        loop {
            let window = self.input.window(offset, size).ok()?;
            let mut parser = Parser::new(&window, offset.checked_sub(window.base)?, self.max_depth);
            parser.lexer.skip_white();
            let start = parser.lexer.pos;
            let table = window.get(start..)?.starts_with(b"xref");
            let section = if table {
                parser.lexer.pos += 4;
                self.read_table_body(&mut parser)
            } else {
                None
            };
            let end = parser.lexer.pos;
            if !window.reaches_end && end + WINDOW_MARGIN > window.len() {
                size = size.saturating_mul(4);
                continue;
            }
            if !table {
                break;
            }
            self.charge_lexed(start + 4, end).ok()?;
            return section;
        }
        let Object::Stream(stream) = self.parse_indirect_at(offset, None).ok()? else {
            return None;
        };
        if stream.dict.get("Type").and_then(Object::as_name) != Some("XRef") {
            return None;
        }
        self.read_xref_stream(&stream).ok()?;
        Some(section_of((*stream.dict).clone()))
    }

    pub(super) fn insert_entry(&mut self, id: u32, entry: Entry) -> Option<()> {
        if self.entries.len() >= MAX_ENTRIES {
            return None;
        }
        self.entries.insert_if_absent(id, entry);
        Some(())
    }

    pub(super) fn read_table_body(&mut self, parser: &mut Parser<'_>) -> Option<Section> {
        loop {
            match parser.lexer.next().ok()?? {
                Token::Keyword(b"trailer") => {
                    let Object::Dict(trailer) = parser.object().ok()? else {
                        return None;
                    };
                    return Some(section_of(Rc::unwrap_or_clone(trailer)));
                }
                Token::Int(start) => {
                    let Some(Token::Int(count)) = parser.lexer.next().ok()? else {
                        return None;
                    };
                    let start = u32::try_from(start).ok()?;
                    let count = usize::try_from(count).ok()?;
                    // Each entry has at least six bytes.
                    if count > self.input.len() / 6 {
                        return None;
                    }
                    self.entries.reserve(start, count);
                    for index in 0..count {
                        if index % 4096 == 4095 {
                            self.check_deadline().ok()?;
                        }
                        let Some(Token::Int(offset)) = parser.lexer.next().ok()? else {
                            return None;
                        };
                        let Some(Token::Int(_)) = parser.lexer.next().ok()? else {
                            return None;
                        };
                        let Some(Token::Keyword(kind)) = parser.lexer.next().ok()? else {
                            return None;
                        };
                        let id = start.checked_add(u32::try_from(index).ok()?)?;
                        if kind == b"n"
                            && let Ok(offset) = usize::try_from(offset)
                            && offset > 0
                        {
                            self.insert_entry(id, Entry::Offset(offset))?;
                        }
                    }
                }
                _ => return None,
            }
        }
    }

    pub(super) fn read_xref_stream(&mut self, stream: &Stream) -> Result<()> {
        let data = self.decode_strict(stream)?;
        let widths: Vec<usize> = stream
            .dict
            .get("W")
            .and_then(Object::as_array)
            .unwrap_or_default()
            .iter()
            .map(|width| width.as_i64().and_then(|w| usize::try_from(w).ok()))
            .collect::<Option<_>>()
            .ok_or_else(|| parse_error("the cross-reference stream /W is not valid"))?;
        if widths.len() != 3 || widths.iter().any(|&width| width > 8) {
            return Err(parse_error("the cross-reference stream /W is not valid"));
        }
        let row = widths.iter().sum::<usize>();
        if row == 0 {
            return Err(parse_error("the cross-reference stream /W is empty"));
        }
        let size = stream
            .dict
            .get("Size")
            .and_then(Object::as_i64)
            .unwrap_or(0);
        let index = match stream.dict.get("Index").and_then(Object::as_array) {
            Some(index) => index.iter().filter_map(Object::as_i64).collect(),
            None => vec![0, size],
        };
        let mut position = 0usize;
        for pair in index.chunks(2) {
            let [start, count] = pair else { break };
            let (Ok(start), Ok(count)) = (u32::try_from(*start), usize::try_from(*count)) else {
                break;
            };
            let rows = data.len().saturating_sub(position) / row;
            self.entries.reserve(start, count.min(rows));
            for offset in 0..count {
                let Some(fields) = data.get(position..position + row) else {
                    return Ok(());
                };
                position += row;
                let Some((kind, rest)) = fields.split_at_checked(widths[0]) else {
                    return Ok(());
                };
                let Some((second, third)) = rest.split_at_checked(widths[1]) else {
                    return Ok(());
                };
                let kind = if widths[0] == 0 { 1 } else { be(kind) };
                let Some(id) = u32::try_from(offset)
                    .ok()
                    .and_then(|o| start.checked_add(o))
                else {
                    break;
                };
                let entry = match kind {
                    1 => usize::try_from(be(second)).ok().map(Entry::Offset),
                    2 => u32::try_from(be(second)).ok().map(|stream| Entry::Packed {
                        stream,
                        index: u32::try_from(be(third)).unwrap_or(u32::MAX),
                    }),
                    _ => None,
                };
                if let Some(entry) = entry
                    && self.insert_entry(id, entry).is_none()
                {
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    /// Scans the whole file for `n g obj` and `trailer`, for files with
    /// broken cross-reference data. Each scan reads each byte one time.
    pub(super) fn reconstruct(&mut self) -> Result<()> {
        self.entries.clear();
        self.cache.clear();
        let mut found: HashMap<u32, usize> = HashMap::new();
        let mut trailer = Dict::new();
        let whole = self.input.window(0, usize::MAX)?;
        let bytes: &[u8] = &whole;
        let mut position = 0usize;
        let mut scans = 0usize;
        while let Some(at) = find(bytes, b"obj", position) {
            position = at + 3;
            scans += 1;
            if scans.is_multiple_of(1024) {
                self.check_deadline()?;
            }
            if bytes.get(at + 3).is_some_and(|&b| {
                !super::super::parser::is_white(b) && !super::super::parser::is_delimiter(b)
            }) {
                continue;
            }
            if let Some((id, start)) = object_header_before(bytes, at)
                && found.len() < MAX_ENTRIES
            {
                found.insert(id, start);
            }
        }
        let mut position = 0usize;
        let mut scans = 0usize;
        while let Some(at) = find(bytes, b"trailer", position) {
            scans += 1;
            if scans.is_multiple_of(1024) {
                self.check_deadline()?;
            }
            position = at + 7;
            let mut parser = Parser::new(bytes, position, self.max_depth);
            parser.lexer.skip_white();
            // The scan goes on after the bytes that the parser read, also
            // after white space, a comment or a dictionary that is not
            // valid. So no byte is read two times.
            position = position.max(parser.lexer.pos);
            if !bytes
                .get(parser.lexer.pos..)
                .is_some_and(|s| s.starts_with(b"<<"))
            {
                continue;
            }
            let result = parser.object();
            position = position.max(parser.lexer.pos);
            if let Ok(Object::Dict(dict)) = result {
                trailer.extend(Rc::unwrap_or_clone(dict));
            }
        }
        for (id, offset) in found {
            self.entries.insert(id, Entry::Offset(offset));
        }
        let ids = self.entries.ids();
        for (count, &id) in ids.iter().enumerate() {
            if count % 256 == 255 {
                self.check_deadline()?;
            }
            let Ok(object) = self.get(id) else { continue };
            let Some(dict) = object.as_dict() else {
                continue;
            };
            match dict.get("Type").and_then(Object::as_name) {
                Some("ObjStm") => {
                    if let Ok(stream) = self.object_stream(id) {
                        for (index, &(packed, _)) in stream.objects.iter().enumerate() {
                            let index = u32::try_from(index).unwrap_or(u32::MAX);
                            self.entries
                                .insert_if_absent(packed, Entry::Packed { stream: id, index });
                        }
                    }
                }
                Some("XRef") => {
                    for key in ["Root", "Info", "Encrypt"] {
                        if let Some(value) = dict.get(key) {
                            trailer.insert_if_absent(key.to_owned(), value.clone());
                        }
                    }
                }
                _ => {}
            }
        }
        if !trailer.contains_key("Root") {
            let ids = self.entries.ids();
            for (count, id) in ids.into_iter().enumerate() {
                if count % 256 == 255 {
                    self.check_deadline()?;
                }
                let Ok(object) = self.get(id) else { continue };
                if object
                    .as_dict()
                    .and_then(|dict| dict.get("Type"))
                    .and_then(Object::as_name)
                    == Some("Catalog")
                {
                    trailer.insert("Root".into(), Object::Ref(id, 0));
                    break;
                }
            }
        }
        self.trailer = trailer;
        Ok(())
    }
}
