use super::*;

/// Where an object is.
#[derive(Clone, Copy)]
pub(super) enum Location {
    /// The byte offset of the `N G obj` header in the file.
    File(usize),
    /// The object with this index in the object stream with this number.
    Compressed { stream: u32, index: usize },
}

/// A decoded object stream: its bytes and the number and the byte offset
/// of each object in it.
pub(super) struct ObjectStream {
    pub(super) bytes: Vec<u8>,
    pub(super) objects: Vec<(u32, usize)>,
}

/// The largest number of cross-reference sections that the importer reads
/// through the `/Prev` chain.
pub(super) const MAX_XREF_SECTIONS: usize = 64;

/// The objects of a file, found through the cross-reference data.
pub(super) struct Source<'a> {
    pub(super) data: &'a [u8],
    /// The location of each object that is in use.
    pub(super) index: crate::U32Map<Location>,
    /// The decoded object streams, by object number.
    pub(super) streams: crate::U32Map<ObjectStream>,
    /// Object stream numbers currently being decoded, to break cyclic `/Length` references.
    pub(super) loading_streams: HashSet<u32>,
    /// The `/Root` entry of the newest trailer.
    pub(super) root: Obj,
    /// The decoded and copied bytes that the importer can still make.
    pub(super) budget: usize,
}

impl<'a> Source<'a> {
    /// Reads the cross-reference sections from `startxref` through the
    /// `/Prev` chain, and the trailer. A damaged cross-reference section or
    /// trailer is an error: the importer never scans the bytes for object
    /// headers, which a stream can contain.
    pub(super) fn open(data: &'a [u8], budget: usize) -> IResult<Self> {
        let base = find(&data[..data.len().min(1024)], b"%PDF-", 0)
            .ok_or("the input is not a PDF file")?;
        let tail_start = data.len().saturating_sub(1024);
        let startxref = data
            .get(tail_start..)
            .unwrap_or_default()
            .windows(9)
            .rposition(|window| window == b"startxref")
            .map(|at| tail_start + at + 9)
            .ok_or("the file has no startxref")?;
        let mut parser = Parser::new(data, startxref);
        parser.skip_white();
        let (offset, _) = parser
            .integer_ahead(parser.pos)
            .ok_or("the startxref offset is not a number")?;
        let mut source = Source {
            data,
            index: crate::U32Map::new(),
            streams: crate::U32Map::new(),
            loading_streams: HashSet::new(),
            root: Obj::Null,
            budget,
        };
        let mut decided: HashSet<u32> = HashSet::new();
        let mut visited: HashSet<usize> = HashSet::new();
        let mut next = Some(base.saturating_add(offset as usize));
        while let Some(at) = next.take() {
            if !visited.insert(at) {
                break;
            }
            if visited.len() > MAX_XREF_SECTIONS {
                return Err("the file has too many cross-reference sections".into());
            }
            let trailer = source.read_section(at, base, &mut decided)?;
            if trailer.get("Encrypt").is_some() {
                return Err("the file is encrypted".into());
            }
            if matches!(source.root, Obj::Null)
                && let Some(root) = trailer.get("Root")
            {
                source.root = root.clone();
            }
            next = match trailer.get("Prev") {
                Some(prev) => Some(
                    base.saturating_add(
                        prev.number()
                            .filter(|value| *value >= 0.0 && value.fract() == 0.0)
                            .ok_or("the trailer /Prev entry is not an offset")?
                            as usize,
                    ),
                ),
                None => None,
            };
        }
        if !matches!(source.root, Obj::Ref(_)) {
            return Err("the trailer has no /Root reference".into());
        }
        Ok(source)
    }

    /// Reads one cross-reference table or stream at `at` and returns its
    /// trailer dictionary. An entry of an object that a newer section
    /// already has does not count.
    pub(super) fn read_section(
        &mut self,
        at: usize,
        base: usize,
        decided: &mut HashSet<u32>,
    ) -> IResult<Obj> {
        let data = self.data;
        let mut parser = Parser::new(data, at);
        parser.skip_white();
        if !data
            .get(parser.pos..)
            .is_some_and(|rest| rest.starts_with(b"xref"))
        {
            let (dict, raw) = self.parse_at(Location::File(at), None, true)?;
            if !dict.get("Type").is_some_and(|kind| kind.is_name("XRef")) {
                return Err("the startxref offset has no cross-reference data".into());
            }
            let raw = raw.ok_or("the cross-reference stream has no data")?;
            self.read_xref_stream(&dict, raw, base, decided)?;
            return Ok(dict);
        }
        parser.pos += 4;
        let mut entries = Vec::new();
        loop {
            parser.skip_white();
            if data
                .get(parser.pos..)
                .is_some_and(|rest| rest.starts_with(b"trailer"))
            {
                parser.pos += 7;
                break;
            }
            let damaged = || "the cross-reference table is damaged".to_owned();
            let (first, end) = parser.integer_ahead(parser.pos).ok_or_else(damaged)?;
            parser.pos = end;
            parser.skip_white();
            let (count, end) = parser.integer_ahead(parser.pos).ok_or_else(damaged)?;
            parser.pos = end;
            // Each entry has at least 18 bytes.
            if count as usize > (data.len() - parser.pos) / 18 {
                return Err(damaged().into());
            }
            for k in 0..count {
                parser.skip_white();
                let (offset, end) = parser.integer_ahead(parser.pos).ok_or_else(damaged)?;
                parser.pos = end;
                parser.skip_white();
                let (_, end) = parser.integer_ahead(parser.pos).ok_or_else(damaged)?;
                parser.pos = end;
                parser.skip_white();
                let kind = *data.get(parser.pos).ok_or_else(damaged)?;
                parser.pos += 1;
                let number = first.checked_add(k).ok_or_else(damaged)?;
                match kind {
                    b'n' => entries.push((
                        number,
                        Some(Location::File(base.saturating_add(offset as usize))),
                    )),
                    b'f' => entries.push((number, None)),
                    _ => return Err(damaged().into()),
                }
            }
        }
        let trailer = parser.object(0)?;
        if !matches!(trailer, Obj::Dict(_)) {
            return Err("the trailer is not a dictionary".into());
        }
        // A hybrid file: the stream has the objects that the table hides.
        if let Some(stream_at) = trailer.get("XRefStm").and_then(Obj::number) {
            let at = base.saturating_add(stream_at.max(0.0) as usize);
            let (dict, raw) = self.parse_at(Location::File(at), None, true)?;
            let raw = raw.ok_or("the cross-reference stream has no data")?;
            self.read_xref_stream(&dict, raw, base, decided)?;
        }
        for (number, location) in entries {
            self.decide(decided, number, location);
        }
        Ok(trailer)
    }

    pub(super) fn decide(
        &mut self,
        decided: &mut HashSet<u32>,
        number: u32,
        location: Option<Location>,
    ) {
        if decided.insert(number)
            && let Some(location) = location
        {
            self.index.insert(number, location);
        }
    }

    /// Reads the entries of a cross-reference stream.
    pub(super) fn read_xref_stream(
        &mut self,
        dict: &Obj,
        raw: &[u8],
        base: usize,
        decided: &mut HashSet<u32>,
    ) -> IResult<()> {
        let damaged = || StrErr::from("the cross-reference stream is damaged");
        let widths: Vec<usize> = match dict.get("W") {
            Some(Obj::Array(items)) if items.len() == 3 => {
                let mut out = Vec::with_capacity(3);
                for item in items {
                    let w = item
                        .number()
                        .filter(|w| (0.0..=8.0).contains(w) && w.fract() == 0.0)
                        .ok_or_else(damaged)?;
                    out.push(w as usize);
                }
                out
            }
            _ => return Err(damaged()),
        };
        let row: usize = widths.iter().sum();
        if row == 0 {
            return Err(damaged());
        }
        let size = dict.get("Size").and_then(Obj::number).ok_or_else(damaged)?;
        let ranges: Vec<f64> = match dict.get("Index") {
            Some(Obj::Array(items)) => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    out.push(item.number().ok_or_else(damaged)?);
                }
                out
            }
            None => vec![0.0, size],
            Some(_) => return Err(damaged()),
        };
        if !ranges.len().is_multiple_of(2) {
            return Err(damaged());
        }
        let decoded = self.decode_with_predictor(dict, raw, row)?;
        let mut rows = decoded.chunks_exact(row);
        let field = |bytes: &[u8]| bytes.iter().fold(0u64, |acc, b| (acc << 8) | u64::from(*b));
        let &[w0, w1, _] = widths.as_slice() else {
            return Err(damaged());
        };
        for &[first_f, count_f] in ranges.as_chunks::<2>().0 {
            if !first_f.is_finite()
                || !count_f.is_finite()
                || first_f < 0.0
                || count_f < 0.0
                || first_f.fract() != 0.0
                || count_f.fract() != 0.0
                || first_f > f64::from(u32::MAX)
                || count_f > (decoded.len() / row) as f64
            {
                return Err(damaged());
            }
            let first = first_f as u32;
            let count = count_f as u32;
            for k in 0..count {
                let entry = rows.next().ok_or_else(damaged)?;
                let (a, rest) = entry.split_at_checked(w0).ok_or_else(damaged)?;
                let (b, c) = rest.split_at_checked(w1).ok_or_else(damaged)?;
                let kind = if w0 == 0 { 1 } else { field(a) };
                let number = first.checked_add(k).ok_or_else(damaged)?;
                let location = match kind {
                    1 => Some(Location::File(base.saturating_add(
                        usize::try_from(field(b)).map_err(|_| damaged())?,
                    ))),
                    2 => Some(Location::Compressed {
                        stream: u32::try_from(field(b)).map_err(|_| damaged())?,
                        index: usize::try_from(field(c)).map_err(|_| damaged())?,
                    }),
                    _ => None,
                };
                self.decide(decided, number, location);
            }
        }
        Ok(())
    }

    /// Takes `bytes` from the budget.
    pub(super) fn charge(&mut self, bytes: usize) -> IResult<()> {
        if bytes > self.budget {
            return Err("the streams of the page need too many bytes".into());
        }
        self.budget -= bytes;
        Ok(())
    }

    /// Decodes and indexes the object stream `number`, if it is not done.
    pub(super) fn load_object_stream(&mut self, number: u32) -> IResult<()> {
        if self.streams.contains_key(&number) {
            return Ok(());
        }
        if !self.loading_streams.insert(number) {
            return Err(
                weavon_ast::join_text!("cyclic object stream dependency on ", number).into(),
            );
        }
        let result = self.load_object_stream_inner(number);
        self.loading_streams.remove(&number);
        result
    }

    pub(super) fn load_object_stream_inner(&mut self, number: u32) -> IResult<()> {
        let Some(&Location::File(at)) = self.index.get(&number) else {
            return Err(weavon_ast::join_text!("the object stream ", number, " is missing").into());
        };
        let (dict, raw) = self.parse_at(Location::File(at), Some(number), true)?;
        if !dict.get("Type").is_some_and(|kind| kind.is_name("ObjStm")) {
            return Err(
                weavon_ast::join_text!("the object ", number, " is not an object stream").into(),
            );
        }
        let raw = raw.ok_or("an object stream has no data")?;
        let decoded = self.decode(&dict, raw)?;
        let count = dict.get("N").and_then(Obj::number).unwrap_or(0.0) as usize;
        let first = dict.get("First").and_then(Obj::number).unwrap_or(0.0) as usize;
        let mut header = Parser::new(&decoded, 0);
        let mut objects = Vec::new();
        for _ in 0..count.min(decoded.len() / 2) {
            header.skip_white();
            let Some((object, end)) = header.integer_ahead(header.pos) else {
                break;
            };
            header.pos = end;
            header.skip_white();
            let Some((relative, end)) = header.integer_ahead(header.pos) else {
                break;
            };
            header.pos = end;
            objects.push((object, first.saturating_add(relative as usize)));
        }
        self.streams.insert(
            number,
            ObjectStream {
                bytes: decoded,
                objects,
            },
        );
        Ok(())
    }

    /// Parses the object at `location` and, for a stream in the file,
    /// returns its raw data without a copy. `number` is the object number
    /// that the `N G obj` header must have; `None` takes any number. Without
    /// `with_stream`, the stream data is not read.
    pub(super) fn parse_at(
        &mut self,
        location: Location,
        number: Option<u32>,
        with_stream: bool,
    ) -> IResult<(Obj, Option<&'a [u8]>)> {
        self.parse_at_inner(location, number, with_stream, 0)
    }

    pub(super) fn parse_at_inner(
        &mut self,
        location: Location,
        number: Option<u32>,
        with_stream: bool,
        length_depth: usize,
    ) -> IResult<(Obj, Option<&'a [u8]>)> {
        let offset = match location {
            Location::File(offset) => offset,
            Location::Compressed { stream, index } => {
                self.load_object_stream(stream)?;
                let ObjectStream { bytes, objects } =
                    self.streams.get(&stream).ok_or_else(|| {
                        weavon_ast::join_text!("the object stream ", stream, " is missing")
                    })?;
                let &(object, offset) = objects.get(index).ok_or_else(|| {
                    weavon_ast::join_text!("the object stream ", stream, " has no object ", index)
                })?;
                if number.is_some_and(|number| number != object) {
                    return Err(weavon_ast::join_text!(
                        "the object stream ",
                        stream,
                        " does not have the object"
                    )
                    .into());
                }
                let value = Parser::new(bytes, offset).object(0)?;
                return Ok((value, None));
            }
        };
        let data = self.data;
        let mut parser = Parser::new(data, offset);
        parser.skip_white();
        let bad_header = || {
            weavon_ast::join_text!(
                "the cross-reference offset ",
                offset,
                " has no object header"
            )
        };
        let (found, end) = parser.integer_ahead(parser.pos).ok_or_else(bad_header)?;
        if number.is_some_and(|number| number != found) {
            return Err(bad_header().into());
        }
        parser.pos = end;
        parser.skip_white();
        let (_, end) = parser.integer_ahead(parser.pos).ok_or_else(bad_header)?;
        parser.pos = end;
        parser.skip_white();
        if !data
            .get(parser.pos..)
            .is_some_and(|rest| rest.starts_with(b"obj"))
        {
            return Err(bad_header().into());
        }
        parser.pos += 3;
        let value = parser.object(0)?;
        parser.skip_white();
        if !with_stream
            || !data
                .get(parser.pos..)
                .is_some_and(|rest| rest.starts_with(b"stream"))
        {
            return Ok((value, None));
        }
        let mut start = parser.pos + 6;
        if data.get(start) == Some(&b'\r') {
            start += 1;
        }
        if data.get(start) == Some(&b'\n') {
            start += 1;
        }
        let length = match value.get("Length") {
            Some(Obj::Ref(target)) => {
                if length_depth >= 4 {
                    return Err("stream /Length indirection nests too deeply".into());
                }
                let Some(&loc) = self.index.get(target) else {
                    return Err("the stream length object is missing".into());
                };
                self.parse_at_inner(loc, Some(*target), false, length_depth + 1)?
                    .0
                    .number()
            }
            Some(other) => other.number(),
            None => None,
        };
        let length = length
            .filter(|length| *length >= 0.0 && length.fract() == 0.0)
            .ok_or("a stream has no valid /Length")? as usize;
        let end = start
            .checked_add(length)
            .filter(|end| *end <= data.len())
            .ok_or("a stream runs past the end of the file")?;
        let ends = data
            .get(end..)
            .unwrap_or_default()
            .iter()
            .position(|b| !is_white(*b))
            .is_some_and(|skip| {
                data.get(end + skip..)
                    .is_some_and(|s| s.starts_with(b"endstream"))
            });
        if !ends {
            return Err("a stream /Length does not end at endstream".into());
        }
        Ok((value, data.get(start..end)))
    }

    pub(super) fn get(&mut self, number: u32) -> IResult<(Obj, Option<&'a [u8]>)> {
        let location = self
            .index
            .get(&number)
            .copied()
            .ok_or_else(|| weavon_ast::join_text!("the object ", number, " is missing"))?;
        self.parse_at(location, Some(number), true)
    }

    pub(super) fn resolve(&mut self, obj: &Obj) -> IResult<Obj> {
        match obj {
            Obj::Ref(number) => self.get(*number).map(|(value, _)| value),
            other => Ok(other.clone()),
        }
    }

    /// Decodes stream data with no filter or `/FlateDecode`. The budget
    /// pays for each output byte before the copy, also for a stream
    /// without a filter.
    pub(super) fn decode(&mut self, dict: &Obj, raw: &[u8]) -> IResult<Vec<u8>> {
        if dict
            .get("DecodeParms")
            .is_some_and(|parms| !matches!(parms, Obj::Null))
            && dict.get("Filter").is_some()
        {
            return Err("a stream uses decode parameters".into());
        }
        self.inflate(dict, raw)
    }

    pub(super) fn inflate(&mut self, dict: &Obj, raw: &[u8]) -> IResult<Vec<u8>> {
        let filters: Vec<Obj> = match dict.get("Filter") {
            None | Some(Obj::Null) => Vec::new(),
            Some(Obj::Array(items)) => items.clone(),
            Some(other) => vec![other.clone()],
        };
        if filters.is_empty() {
            self.charge(raw.len())?;
            return Ok(raw.to_vec());
        }
        let mut data = raw.to_vec();
        for filter in filters {
            if !(filter.is_name("FlateDecode") || filter.is_name("Fl")) {
                return Err("a stream uses a filter other than FlateDecode".into());
            }
            let mut out = Vec::new();
            let limit = self.budget as u64 + 1;
            ZlibDecoder::new(data.as_slice())
                .take(limit)
                .read_to_end(&mut out)
                .map_err(|error| weavon_ast::join_text!("a stream does not decompress: ", error))?;
            self.charge(out.len())?;
            data = out;
        }
        Ok(data)
    }

    /// Decodes a cross-reference stream, with the PNG predictors that
    /// `/DecodeParms` can give for rows of `row` bytes.
    pub(super) fn decode_with_predictor(
        &mut self,
        dict: &Obj,
        raw: &[u8],
        row: usize,
    ) -> IResult<Vec<u8>> {
        let data = self.inflate(dict, raw)?;
        let parms = match dict.get("DecodeParms") {
            Some(Obj::Array(items)) => items.first().cloned().unwrap_or(Obj::Null),
            Some(other) => other.clone(),
            None => Obj::Null,
        };
        let number =
            |key: &str, default: f64| parms.get(key).and_then(Obj::number).unwrap_or(default);
        let predictor = number("Predictor", 1.0);
        if predictor < 10.0 {
            return if predictor <= 1.0 {
                Ok(data)
            } else {
                Err("the cross-reference stream uses a TIFF predictor".into())
            };
        }
        if number("Colors", 1.0) != 1.0 || number("BitsPerComponent", 8.0) != 8.0 {
            return Err("the cross-reference stream predictor is not supported".into());
        }
        let columns = number("Columns", 1.0);
        if columns != row as f64 {
            return Err("the cross-reference stream predictor has the wrong columns".into());
        }
        let mut out = Vec::with_capacity(data.len());
        let mut previous = vec![0u8; row];
        for line in data.chunks(row.saturating_add(1).max(1)) {
            let (&kind, bytes) = line.split_first().ok_or("an empty predictor row")?;
            if bytes.len() != row {
                return Err("the cross-reference stream is damaged".into());
            }
            let mut current = vec![0u8; row];
            for (i, &src) in bytes.iter().enumerate() {
                let left = i
                    .checked_sub(1)
                    .and_then(|j| current.get(j).copied())
                    .unwrap_or(0);
                let up = previous.get(i).copied().unwrap_or(0);
                let up_left = i
                    .checked_sub(1)
                    .and_then(|j| previous.get(j).copied())
                    .unwrap_or(0);
                let guess = match kind {
                    0 => 0,
                    1 => left,
                    2 => up,
                    3 => ((u16::from(left) + u16::from(up)) / 2) as u8,
                    4 => {
                        let p = i16::from(left) + i16::from(up) - i16::from(up_left);
                        let (pa, pb, pc) = (
                            (p - i16::from(left)).abs(),
                            (p - i16::from(up)).abs(),
                            (p - i16::from(up_left)).abs(),
                        );
                        if pa <= pb && pa <= pc {
                            left
                        } else if pb <= pc {
                            up
                        } else {
                            up_left
                        }
                    }
                    _ => return Err("the cross-reference stream is damaged".into()),
                };
                if let Some(slot) = current.get_mut(i) {
                    *slot = src.wrapping_add(guess);
                }
            }
            out.extend_from_slice(&current);
            previous = current;
        }
        Ok(out)
    }
}
