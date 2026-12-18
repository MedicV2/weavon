use std::collections::{HashMap, HashSet};

use super::{Colour, MAX_DECODE_BYTES, Raster, ccitt, check_size, inflate, jpeg, unfilter};
use crate::error::{Failure, Result};
use crate::image::Gray;

const MAX_DEPTH: usize = 32;

#[derive(Debug, Clone, PartialEq)]
enum Obj {
    Null,
    Bool(bool),
    Int(i64),
    Real,
    Name(Vec<u8>),
    Str(Vec<u8>),
    Array(Vec<Obj>),
    Dict(Dict),
    Ref(u32),
    Stream(Dict, Vec<u8>),
}

type Dict = Vec<(Vec<u8>, Obj)>;

fn get<'a>(dict: &'a Dict, keys: &[&[u8]]) -> Option<&'a Obj> {
    dict.iter()
        .find(|(name, _)| keys.contains(&name.as_slice()))
        .map(|(_, value)| value)
}

fn malformed(what: &str) -> Failure {
    Failure::Input(format!("The PDF file is malformed. {what}"))
}

fn is_space(byte: u8) -> bool {
    matches!(byte, b'\0' | b'\t' | b'\n' | b'\x0c' | b'\r' | b' ')
}

fn is_delimiter(byte: u8) -> bool {
    matches!(
        byte,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}

struct Lexer<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Lexer<'a> {
    fn at(bytes: &'a [u8], at: usize) -> Option<Self> {
        (at <= bytes.len()).then_some(Lexer { bytes, at })
    }

    fn skip_space(&mut self) {
        while let Some(&byte) = self.bytes.get(self.at) {
            if is_space(byte) {
                self.at += 1;
            } else if byte == b'%' {
                while self
                    .bytes
                    .get(self.at)
                    .is_some_and(|&b| b != b'\n' && b != b'\r')
                {
                    self.at += 1;
                }
            } else {
                break;
            }
        }
    }

    fn word(&mut self) -> &[u8] {
        let start = self.at;
        while self
            .bytes
            .get(self.at)
            .is_some_and(|&b| !is_space(b) && !is_delimiter(b))
        {
            self.at += 1;
        }
        &self.bytes[start..self.at]
    }

    fn keyword(&mut self, expected: &[u8]) -> bool {
        self.skip_space();
        let start = self.at;
        if self.word() == expected {
            true
        } else {
            self.at = start;
            false
        }
    }

    fn integer(&mut self) -> Option<i64> {
        self.skip_space();
        let start = self.at;
        let word = self.word();
        match std::str::from_utf8(word).ok().and_then(|w| w.parse().ok()) {
            Some(value) => Some(value),
            None => {
                self.at = start;
                None
            }
        }
    }

    fn object(&mut self, depth: usize) -> Option<Obj> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.skip_space();
        match *self.bytes.get(self.at)? {
            b'/' => {
                self.at += 1;
                Some(Obj::Name(unescape_name(self.word())))
            }
            b'(' => self.literal_string().map(Obj::Str),
            b'<' if self.bytes.get(self.at + 1) == Some(&b'<') => {
                self.at += 2;
                let mut dict = Dict::new();
                loop {
                    self.skip_space();
                    if self.bytes.get(self.at..self.at + 2)? == b">>" {
                        self.at += 2;
                        return Some(Obj::Dict(dict));
                    }
                    let Obj::Name(key) = self.object(depth + 1)? else {
                        return None;
                    };
                    let value = self.object(depth + 1)?;
                    dict.push((key, value));
                }
            }
            b'<' => self.hex_string().map(Obj::Str),
            b'[' => {
                self.at += 1;
                let mut items = Vec::new();
                loop {
                    self.skip_space();
                    if *self.bytes.get(self.at)? == b']' {
                        self.at += 1;
                        return Some(Obj::Array(items));
                    }
                    items.push(self.object(depth + 1)?);
                }
            }
            _ => {
                let start = self.at;
                let word = self.word();
                match word {
                    b"true" => Some(Obj::Bool(true)),
                    b"false" => Some(Obj::Bool(false)),
                    b"null" => Some(Obj::Null),
                    _ => {
                        let text = std::str::from_utf8(word).ok()?;
                        if let Ok(number) = text.parse::<i64>() {
                            let after = self.at;
                            if let (Some(_), true) = (self.integer(), self.keyword(b"R")) {
                                return u32::try_from(number).ok().map(Obj::Ref);
                            }
                            self.at = after;
                            Some(Obj::Int(number))
                        } else if !text.is_empty() && text.parse::<f64>().is_ok() {
                            Some(Obj::Real)
                        } else {
                            self.at = start;
                            None
                        }
                    }
                }
            }
        }
    }

    fn literal_string(&mut self) -> Option<Vec<u8>> {
        self.at += 1;
        let mut out = Vec::new();
        let mut depth = 1usize;
        loop {
            let byte = *self.bytes.get(self.at)?;
            self.at += 1;
            match byte {
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(out);
                    }
                }
                b'\\' => {
                    let next = *self.bytes.get(self.at)?;
                    self.at += 1;
                    let value = match next {
                        b'n' => b'\n',
                        b'r' => b'\r',
                        b't' => b'\t',
                        b'b' => 8,
                        b'f' => 12,
                        b'0'..=b'7' => {
                            let mut value = u32::from(next - b'0');
                            for _ in 0..2 {
                                match self.bytes.get(self.at) {
                                    Some(&digit @ b'0'..=b'7') => {
                                        value = value * 8 + u32::from(digit - b'0');
                                        self.at += 1;
                                    }
                                    _ => break,
                                }
                            }
                            value as u8
                        }
                        b'\r' | b'\n' => {
                            if next == b'\r' && self.bytes.get(self.at) == Some(&b'\n') {
                                self.at += 1;
                            }
                            continue;
                        }
                        other => other,
                    };
                    out.push(value);
                    continue;
                }
                _ => {}
            }
            out.push(byte);
        }
    }

    fn hex_string(&mut self) -> Option<Vec<u8>> {
        self.at += 1;
        let start = self.at;
        while *self.bytes.get(self.at)? != b'>' {
            self.at += 1;
        }
        let digits = &self.bytes[start..self.at];
        self.at += 1;
        hex_decode(digits)
    }
}

fn hex_decode(digits: &[u8]) -> Option<Vec<u8>> {
    let mut nibbles = Vec::with_capacity(digits.len());
    for &byte in digits {
        if is_space(byte) {
            continue;
        }
        if byte == b'>' {
            break;
        }
        nibbles.push((byte as char).to_digit(16)? as u8);
    }
    if nibbles.len() % 2 == 1 {
        nibbles.push(0);
    }
    Some(
        nibbles
            .chunks(2)
            .map(|pair| pair[0] << 4 | pair[1])
            .collect(),
    )
}

fn unescape_name(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'#'
            && let Some(byte) = raw
                .get(i + 1..i + 3)
                .and_then(|digits| std::str::from_utf8(digits).ok())
                .and_then(|digits| u8::from_str_radix(digits, 16).ok())
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(raw[i]);
        i += 1;
    }
    out
}

struct Document {
    objects: HashMap<u32, Obj>,
}

impl Document {
    fn parse(bytes: &[u8]) -> Document {
        let mut objects = HashMap::new();
        let mut at = 0;
        while at < bytes.len() {
            let starts_word = bytes[at].is_ascii_digit()
                && (at == 0 || is_space(bytes[at - 1]) || is_delimiter(bytes[at - 1]));
            if starts_word && let Some((number, object, end)) = parse_indirect(bytes, at) {
                objects.insert(number, object);
                at = end;
                continue;
            }
            at += 1;
        }
        let mut document = Document { objects };
        document.read_object_streams();
        document
    }

    fn read_object_streams(&mut self) {
        let streams: Vec<(Dict, Vec<u8>)> = self
            .objects
            .values()
            .filter_map(|object| match object {
                Obj::Stream(dict, data)
                    if get(dict, &[b"Type"]) == Some(&Obj::Name(b"ObjStm".to_vec())) =>
                {
                    Some((dict.clone(), data.clone()))
                }
                _ => None,
            })
            .collect();
        for (dict, data) in streams {
            let limit = data.len().saturating_mul(64).min(1 << 26);
            let Ok(data) = self.decode_stream(&dict, &data, limit) else {
                continue;
            };
            let (Some(Obj::Int(count)), Some(Obj::Int(first))) =
                (get(&dict, &[b"N"]), get(&dict, &[b"First"]))
            else {
                continue;
            };
            let mut header = Lexer {
                bytes: &data,
                at: 0,
            };
            for _ in 0..(*count).clamp(0, 100_000) {
                let (Some(number), Some(offset)) = (header.integer(), header.integer()) else {
                    break;
                };
                let start = first
                    .checked_add(offset)
                    .and_then(|at| usize::try_from(at).ok());
                let (Ok(number), Some(mut lexer)) = (
                    u32::try_from(number),
                    start.and_then(|at| Lexer::at(&data, at)),
                ) else {
                    break;
                };
                if let Some(object) = lexer.object(0) {
                    self.objects.entry(number).or_insert(object);
                }
            }
        }
    }

    fn resolve<'a>(&'a self, mut object: &'a Obj) -> &'a Obj {
        for _ in 0..MAX_DEPTH {
            match object {
                Obj::Ref(number) => match self.objects.get(number) {
                    Some(target) => object = target,
                    None => return &Obj::Null,
                },
                _ => return object,
            }
        }
        &Obj::Null
    }

    fn dict<'a>(&'a self, object: Option<&'a Obj>) -> Option<&'a Dict> {
        match self.resolve(object?) {
            Obj::Dict(dict) | Obj::Stream(dict, _) => Some(dict),
            _ => None,
        }
    }

    fn pages(&self) -> Vec<Page<'_>> {
        let catalog = self.objects.values().find_map(|object| match object {
            Obj::Dict(dict) if get(dict, &[b"Type"]) == Some(&Obj::Name(b"Catalog".to_vec())) => {
                get(dict, &[b"Pages"])
            }
            _ => None,
        });
        let mut pages = Vec::new();
        if let Some(root) = catalog {
            self.collect_pages(root, None, 0, 0, &mut pages, &mut HashSet::new());
        }
        if pages.is_empty() {
            let mut numbers: Vec<&u32> = self.objects.keys().collect();
            numbers.sort_unstable();
            for number in numbers {
                if let Some(Obj::Dict(dict)) = self.objects.get(number)
                    && get(dict, &[b"Type"]) == Some(&Obj::Name(b"Page".to_vec()))
                {
                    pages.push(Page {
                        resources: self.dict(get(dict, &[b"Resources"])),
                        rotate: self.integer(get(dict, &[b"Rotate"])).unwrap_or(0),
                    });
                }
            }
        }
        pages
    }

    fn collect_pages<'a>(
        &'a self,
        node: &'a Obj,
        resources: Option<&'a Dict>,
        rotate: i64,
        depth: usize,
        pages: &mut Vec<Page<'a>>,
        seen: &mut HashSet<u32>,
    ) {
        if depth > MAX_DEPTH {
            return;
        }
        if let Obj::Ref(number) = node
            && !seen.insert(*number)
        {
            return;
        }
        let Some(dict) = self.dict(Some(node)) else {
            return;
        };
        let resources = self.dict(get(dict, &[b"Resources"])).or(resources);
        let rotate = self.integer(get(dict, &[b"Rotate"])).unwrap_or(rotate);
        match self.resolve(get(dict, &[b"Kids"]).unwrap_or(&Obj::Null)) {
            Obj::Array(kids) => {
                for kid in kids {
                    self.collect_pages(kid, resources, rotate, depth + 1, pages, seen);
                }
            }
            _ => pages.push(Page { resources, rotate }),
        }
    }

    fn integer(&self, object: Option<&Obj>) -> Option<i64> {
        match self.resolve(object?) {
            Obj::Int(value) => Some(*value),
            _ => None,
        }
    }

    fn largest_image<'a>(
        &'a self,
        resources: Option<&'a Dict>,
        depth: usize,
    ) -> Option<(&'a Dict, &'a [u8])> {
        if depth > 4 {
            return None;
        }
        let xobjects = self.dict(get(resources?, &[b"XObject"]))?;
        let mut best: Option<(i64, &Dict, &[u8])> = None;
        for (_, value) in xobjects {
            let Obj::Stream(dict, data) = self.resolve(value) else {
                continue;
            };
            let candidate = match get(dict, &[b"Subtype"]) {
                Some(Obj::Name(kind)) if kind == b"Image" => {
                    let width = self.integer(get(dict, &[b"Width", b"W"])).unwrap_or(0);
                    let height = self.integer(get(dict, &[b"Height", b"H"])).unwrap_or(0);
                    Some((width.saturating_mul(height), dict, data.as_slice()))
                }
                Some(Obj::Name(kind)) if kind == b"Form" => self
                    .largest_image(self.dict(get(dict, &[b"Resources"])), depth + 1)
                    .map(|(dict, data)| {
                        let width = self.integer(get(dict, &[b"Width", b"W"])).unwrap_or(0);
                        let height = self.integer(get(dict, &[b"Height", b"H"])).unwrap_or(0);
                        (width.saturating_mul(height), dict, data)
                    }),
                _ => None,
            };
            if let Some(candidate) = candidate
                && best.is_none_or(|(area, _, _)| candidate.0 > area)
            {
                best = Some(candidate);
            }
        }
        best.map(|(_, dict, data)| (dict, data))
    }

    fn decode_stream(&self, dict: &Dict, data: &[u8], limit: usize) -> Result<Vec<u8>> {
        let filters = match get(dict, &[b"Filter", b"F"]).map(|f| self.resolve(f)) {
            None | Some(Obj::Null) => Vec::new(),
            Some(Obj::Name(name)) => vec![name.clone()],
            Some(Obj::Array(items)) => items
                .iter()
                .filter_map(|item| match self.resolve(item) {
                    Obj::Name(name) => Some(name.clone()),
                    _ => None,
                })
                .collect(),
            Some(_) => return Err(malformed("A stream has a filter that is not a name.")),
        };
        let parameters: Vec<Option<&Dict>> =
            match get(dict, &[b"DecodeParms", b"DP"]).map(|p| self.resolve(p)) {
                Some(Obj::Array(items)) => items.iter().map(|item| self.dict(Some(item))).collect(),
                Some(Obj::Dict(parameters)) => vec![Some(parameters)],
                _ => Vec::new(),
            };
        let mut bytes = data.to_vec();
        for (index, filter) in filters.iter().enumerate() {
            let parameters = parameters.get(index).copied().flatten();
            let limit = if index + 1 == filters.len() {
                limit
            } else {
                MAX_DECODE_BYTES
            };
            bytes = match filter.as_slice() {
                b"FlateDecode" | b"Fl" => {
                    let inflated = inflate(&bytes, 0, limit)?;
                    self.unpredict(inflated, parameters)?
                }
                b"DCTDecode" | b"DCT" => {
                    let color_transform = parameters
                        .and_then(|parameters| self.integer(get(parameters, &[b"ColorTransform"])))
                        .map(|code| code != 0);
                    jpeg::samples(&bytes, color_transform, limit)?
                }
                b"CCITTFaxDecode" | b"CCF" => {
                    ccitt::decode(&bytes, &self.fax_parameters(parameters)?, limit)?
                }
                b"ASCIIHexDecode" | b"AHx" => {
                    hex_decode(&bytes).ok_or_else(|| malformed("A hex stream has a bad digit."))?
                }
                other => {
                    return Err(Failure::Input(format!(
                        "The page image uses the filter {}, which is not supported.",
                        String::from_utf8_lossy(other)
                    )));
                }
            };
        }
        Ok(bytes)
    }

    fn fax_parameters(&self, parameters: Option<&Dict>) -> Result<ccitt::Parameters> {
        let value = |key: &[u8]| {
            parameters
                .and_then(|p| get(p, &[key]))
                .map(|v| self.resolve(v))
        };
        let number = |key: &[u8], default: i64| match value(key) {
            Some(Obj::Int(number)) => *number,
            _ => default,
        };
        let flag = |key: &[u8]| matches!(value(key), Some(Obj::Bool(true)));
        if number(b"K", 0) >= 0 {
            return Err(Failure::Input(
                "The page image uses CCITT Group 3 coding, and only Group 4 is supported."
                    .to_owned(),
            ));
        }
        let columns = usize::try_from(number(b"Columns", 1728))
            .ok()
            .filter(|&columns| columns > 0)
            .ok_or_else(|| malformed("A CCITT image has no valid /Columns."))?;
        Ok(ccitt::Parameters {
            columns,
            rows: usize::try_from(number(b"Rows", 0))
                .ok()
                .filter(|&rows| rows > 0),
            black_is_1: flag(b"BlackIs1"),
            byte_align: flag(b"EncodedByteAlign"),
        })
    }

    fn unpredict(&self, data: Vec<u8>, parameters: Option<&Dict>) -> Result<Vec<u8>> {
        let Some(parameters) = parameters else {
            return Ok(data);
        };
        let number =
            |key: &[u8], default: i64| self.integer(get(parameters, &[key])).unwrap_or(default);
        let predictor = number(b"Predictor", 1);
        if predictor < 10 {
            return match predictor {
                1 => Ok(data),
                _ => Err(Failure::Input(
                    "The TIFF predictor of a page image is not supported.".to_owned(),
                )),
            };
        }
        let colors = usize::try_from(number(b"Colors", 1))
            .unwrap_or(1)
            .clamp(1, 32);
        let bits = usize::try_from(number(b"BitsPerComponent", 8))
            .unwrap_or(8)
            .clamp(1, 16);
        let columns = usize::try_from(number(b"Columns", 1)).unwrap_or(1).max(1);
        let row_bytes = (colors * bits * columns).div_ceil(8);
        let height = data.len() / (row_bytes + 1);
        unfilter(&data, height, row_bytes, (colors * bits).div_ceil(8).max(1))
    }

    fn image(&self, dict: &Dict, data: &[u8]) -> Result<Gray> {
        let dimension = |keys: &[&[u8]]| {
            self.integer(get(dict, keys))
                .and_then(|value| usize::try_from(value).ok())
                .ok_or_else(|| malformed("The page image has no valid size."))
        };
        let width = dimension(&[b"Width", b"W"])?;
        let height = dimension(&[b"Height", b"H"])?;
        check_size(width, height)?;
        let mask = matches!(
            get(dict, &[b"ImageMask", b"IM"]).map(|m| self.resolve(m)),
            Some(Obj::Bool(true))
        );
        let (colour, bits) = if mask {
            (Colour::Gray, 1)
        } else {
            let bits = self
                .integer(get(dict, &[b"BitsPerComponent", b"BPC"]))
                .and_then(|bits| u8::try_from(bits).ok())
                .filter(|bits| matches!(bits, 1 | 2 | 4 | 8 | 16))
                .ok_or_else(|| malformed("The page image has no valid bit depth."))?;
            let space = get(dict, &[b"ColorSpace", b"CS"]).unwrap_or(&Obj::Null);
            (self.colour(space, 0)?, bits)
        };
        let invert = matches!(
            get(dict, &[b"Decode", b"D"]).map(|d| self.resolve(d)),
            Some(Obj::Array(range)) if matches!(range.first(), Some(Obj::Int(1)))
        );
        let row_bytes = Raster::row_bytes(width, colour.components(), bits);
        let need = row_bytes * height;
        let raw = self.decode_stream(dict, data, need + height + 1)?;
        Raster {
            width,
            height,
            bits,
            colour,
            invert,
            data: &raw,
        }
        .to_gray()
    }

    fn colour(&self, space: &Obj, depth: usize) -> Result<Colour> {
        let unsupported = |name: &[u8]| {
            Failure::Input(format!(
                "The colour space {} of the page image is not supported.",
                String::from_utf8_lossy(name)
            ))
        };
        if depth > 4 {
            return Err(malformed("A colour space nests too deep."));
        }
        match self.resolve(space) {
            Obj::Name(name) => match name.as_slice() {
                b"DeviceGray" | b"G" | b"CalGray" => Ok(Colour::Gray),
                b"DeviceRGB" | b"RGB" | b"CalRGB" => Ok(Colour::Rgb),
                b"DeviceCMYK" | b"CMYK" => Ok(Colour::Cmyk),
                other => Err(unsupported(other)),
            },
            Obj::Array(items) => {
                let family = match items.first().map(|item| self.resolve(item)) {
                    Some(Obj::Name(name)) => name.as_slice(),
                    _ => return Err(malformed("A colour space array has no family name.")),
                };
                match family {
                    b"CalGray" => Ok(Colour::Gray),
                    b"CalRGB" | b"Lab" => Ok(Colour::Rgb),
                    b"ICCBased" => {
                        let components = self
                            .dict(items.get(1))
                            .and_then(|stream| self.integer(get(stream, &[b"N"])));
                        match components {
                            Some(1) => Ok(Colour::Gray),
                            Some(3) => Ok(Colour::Rgb),
                            Some(4) => Ok(Colour::Cmyk),
                            _ => Err(malformed("An ICC colour space has no valid /N.")),
                        }
                    }
                    b"Indexed" | b"I" => {
                        let base = self.colour(items.get(1).unwrap_or(&Obj::Null), depth + 1)?;
                        let lookup = match items.get(3).map(|item| self.resolve(item)) {
                            Some(Obj::Str(bytes)) => bytes.clone(),
                            Some(Obj::Stream(dict, data)) => {
                                self.decode_stream(dict, data, 256 * 4)?
                            }
                            _ => return Err(malformed("An indexed colour space has no table.")),
                        };
                        let palette = lookup
                            .chunks_exact(base.components())
                            .map(|entry| {
                                let raster = Raster {
                                    width: 1,
                                    height: 1,
                                    bits: 8,
                                    colour: base.clone(),
                                    invert: false,
                                    data: entry,
                                };
                                raster.to_gray().map(|gray| {
                                    let value = gray.pixels()[0];
                                    [value, value, value]
                                })
                            })
                            .collect::<Result<Vec<_>>>()?;
                        Ok(Colour::Palette(palette))
                    }
                    other => Err(unsupported(other)),
                }
            }
            _ => Err(malformed("The page image has no colour space.")),
        }
    }
}

struct Page<'a> {
    resources: Option<&'a Dict>,
    rotate: i64,
}

fn parse_indirect(bytes: &[u8], at: usize) -> Option<(u32, Obj, usize)> {
    let mut lexer = Lexer { bytes, at };
    let number = u32::try_from(lexer.integer()?).ok()?;
    lexer.integer()?;
    if !lexer.keyword(b"obj") {
        return None;
    }
    let object = lexer.object(0)?;
    let object = match object {
        Obj::Dict(dict) if lexer.keyword(b"stream") => {
            match bytes.get(lexer.at) {
                Some(b'\r') if bytes.get(lexer.at + 1) == Some(&b'\n') => lexer.at += 2,
                Some(b'\r' | b'\n') => lexer.at += 1,
                _ => {}
            }
            let start = lexer.at;
            let declared = match get(&dict, &[b"Length"]) {
                Some(Obj::Int(length)) => usize::try_from(*length).ok(),
                _ => None,
            };
            let end = declared
                .and_then(|length| start.checked_add(length))
                .filter(|&end| {
                    Lexer::at(bytes, end).is_some_and(|mut probe| probe.keyword(b"endstream"))
                })
                .or_else(|| {
                    bytes[start..]
                        .windows(9)
                        .position(|window| window == b"endstream")
                        .map(|offset| {
                            let mut end = start + offset;
                            if bytes[..end].ends_with(b"\r\n") {
                                end -= 2;
                            } else if bytes[..end].ends_with(b"\n") || bytes[..end].ends_with(b"\r")
                            {
                                end -= 1;
                            }
                            end.max(start)
                        })
                })?;
            lexer.at = end;
            lexer.keyword(b"endstream");
            Obj::Stream(dict, bytes[start..end].to_vec())
        }
        other => other,
    };
    lexer.keyword(b"endobj");
    Some((number, object, lexer.at))
}

pub(super) fn page_image(bytes: &[u8], page: usize) -> Result<Gray> {
    let document = Document::parse(bytes);
    let pages = document.pages();
    let chosen = match pages.as_slice() {
        [] => return Err(malformed("It has no page.")),
        [only_page] => only_page,
        _ => pages.get(page.wrapping_sub(1)).ok_or_else(|| {
            Failure::Input(format!(
                "The PDF file has {} pages, so it has no page {page}.",
                pages.len()
            ))
        })?,
    };
    image(&document, chosen)
}

pub(crate) fn images(bytes: &[u8], mut send: impl FnMut(Gray) -> Result<()>) -> Result<()> {
    let document = Document::parse(bytes);
    let pages = document.pages();
    if pages.is_empty() {
        return Err(malformed("It has no page."));
    }
    for page in pages {
        send(image(&document, &page)?)?;
    }
    Ok(())
}

fn image(document: &Document, chosen: &Page<'_>) -> Result<Gray> {
    let (dict, data) = document
        .largest_image(chosen.resources, 0)
        .ok_or_else(|| Failure::Input("The page has no image to read.".to_owned()))?;
    let image = document.image(dict, data)?;
    let quarters = (chosen.rotate.rem_euclid(360) / 90) as u32;
    Ok(image.turned(quarters))
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use super::page_image;
    use crate::error::Failure;

    pub(crate) fn pdf(pages: &[(&str, &[u8], i64)]) -> Vec<u8> {
        let mut bodies: Vec<Vec<u8>> = vec![Vec::new(), Vec::new()];
        let mut kids = Vec::new();
        for (dict, data, rotate) in pages {
            let image = bodies.len() + 1;
            let mut body = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
            body.extend_from_slice(data);
            body.extend_from_slice(b"\nendstream");
            bodies.push(body);
            kids.push(format!("{} 0 R", bodies.len() + 1));
            bodies.push(
                format!(
                    "<< /Type /Page /Parent 2 0 R /Rotate {rotate} /Resources << /XObject << /Im1 {image} 0 R >> >> >>"
                )
                .into_bytes(),
            );
        }
        bodies[0] = b"<< /Type /Catalog /Pages 2 0 R >>".to_vec();
        bodies[1] = format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            kids.join(" "),
            pages.len()
        )
        .into_bytes();
        let mut out = b"%PDF-1.4\n".to_vec();
        for (index, body) in bodies.iter().enumerate() {
            out.extend_from_slice(format!("{} 0 obj\n", index + 1).as_bytes());
            out.extend_from_slice(body);
            out.extend_from_slice(b"\nendobj\n");
        }
        out.extend_from_slice(b"trailer\n<< /Root 1 0 R >>\n%%EOF\n");
        out
    }

    const GRAY: &str = "/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8";

    #[test]
    fn a_raw_gray_image_decodes_and_the_page_number_picks_the_page() {
        let file = pdf(&[(GRAY, &[0, 255, 255, 0], 0), (GRAY, &[9, 9, 9, 9], 0)]);
        assert_eq!(page_image(&file, 1).unwrap().pixels(), [0, 255, 255, 0]);
        assert_eq!(page_image(&file, 2).unwrap().pixels(), [9, 9, 9, 9]);
        assert!(matches!(page_image(&file, 3), Err(Failure::Input(_))));
        let one = pdf(&[(GRAY, &[1, 2, 3, 4], 90)]);
        assert_eq!(page_image(&one, 7).unwrap().pixels(), [3, 1, 4, 2]);
    }

    #[test]
    fn flate_with_a_png_predictor_and_a_one_bit_mask_decode() {
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(&[2, 10, 20, 2, 5, 5]).unwrap();
        let data = encoder.finish().unwrap();
        let dict =
            format!("{GRAY} /Filter [/FlateDecode] /DecodeParms [<< /Predictor 12 /Columns 2 >>]");
        let file = pdf(&[(&dict, &data, 0)]);
        assert_eq!(page_image(&file, 1).unwrap().pixels(), [10, 20, 15, 25]);
        let mask = "/Subtype /Image /Width 3 /Height 1 /ImageMask true";
        let file = pdf(&[(mask, &[0b0100_0000], 0)]);
        assert_eq!(page_image(&file, 1).unwrap().pixels(), [0, 255, 0]);
    }

    #[test]
    fn an_unsupported_or_damaged_image_is_an_input_failure() {
        let jpeg = GRAY.replace(
            "/BitsPerComponent 8",
            "/BitsPerComponent 8 /Filter /DCTDecode",
        );
        let cases: Vec<Vec<u8>> = vec![
            pdf(&[(&jpeg, &[0xff, 0xd8], 0)]),
            pdf(&[(GRAY, &[0, 1], 0)]),
            pdf(&[(&GRAY.replace("/Width 2", "/Width -2"), &[0; 4], 0)]),
            b"%PDF-1.4\n1 0 obj << /Type /Catalog".to_vec(),
            b"%PDF-1.7\n".to_vec(),
            b"%PDF-1.4\n1 0 obj << /Length 999999 >> stream\nab".to_vec(),
            b"%PDF-1.4\n1 0 obj << /Type /ObjStm /N 1 /First 4 >> stream\n2 99999\nendstream endobj"
                .to_vec(),
            b"%PDF-1.4\n1 0 obj << /Type /ObjStm /N 1 /First 9223372036854775807 >> stream\n2 1\nendstream endobj"
                .to_vec(),
        ];
        for file in cases {
            assert!(matches!(page_image(&file, 1), Err(Failure::Input(_))));
        }
        let huge = GRAY.replace("/Width 2 /Height 2", "/Width 200000 /Height 200000");
        assert!(matches!(
            page_image(&pdf(&[(&huge, &[0; 4], 0)]), 1),
            Err(Failure::Limit(_))
        ));
    }
}
