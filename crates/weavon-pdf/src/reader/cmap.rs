//! The fonts of a page: the character codes, their text and their widths.
//!
//! A font gives text through its `/ToUnicode` CMap first. A simple font
//! without a CMap entry uses its encoding: a base encoding and the
//! `/Differences` glyph names. The widths come from `/Widths` or `/W`, or
//! from the standard font metrics. The base font name and the font flags
//! give the bold, italic and monospace style.

use std::rc::Rc;

use crate::PdfResult as Result;

use super::budget::Steps;
use super::document::Document;
use super::encoding::{BaseEncoding, glyph_text};
use super::parser::{Dict, Lexer, Object, Token};
use crate::embedded::font::Font as StandardFont;

/// The largest number of entries that the reader processes in one CMap.
/// Each entry of a `bfrange` counts, a duplicate entry too.
const MAX_CMAP_ENTRIES: usize = 65_536;
/// The largest number of entries that the reader processes in one `/W`
/// or `/Differences` array. Each entry of a range counts, a duplicate
/// entry too.
const MAX_WIDTH_ENTRIES: usize = 65_536;
/// The largest number of operands that a CMap section keeps.
const MAX_CMAP_OPERANDS: usize = 3 * MAX_CMAP_ENTRIES;
/// The largest destination of one CMap code, in bytes of UTF-16 data. The
/// reader cuts a longer destination. Real ligatures use a few code units.
const MAX_CMAP_DESTINATION: usize = 64;
/// The largest number of bytes of text that one CMap keeps.
const MAX_CMAP_TEXT_PER_CMAP: usize = 1 << 20;
/// The number of CIDs, which is the largest number of entries of a
/// `/CIDToGIDMap`.
const CIDS: usize = 1 << 16;
/// The default `/DW2` of a vertical font. It has the vertical origin `vy`
/// and then the vertical advance `w1y` (ISO 32000-1, 9.7.4.3).
const DEFAULT_DW2: [f64; 2] = [880.0, -1000.0];

/// A byte range of a codespace: the code length and the lowest and
/// highest code.
#[derive(Clone, Copy, Debug)]
struct Codespace {
    len: usize,
    low: u32,
    high: u32,
}

/// A parsed CMap: the codespace ranges and the text of each code.
#[derive(Debug, Default)]
pub(crate) struct CMap {
    codespaces: Vec<Codespace>,
    map: Vec<(u32, String)>,
    /// The bytes of text in `map`, replaced entries included.
    text: usize,
    vertical: bool,
}

impl CMap {
    /// Returns `true` when no `beginbfchar` or `beginbfrange` mappings were parsed.
    pub(crate) fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Decodes a raw PDF glyph byte sequence using this CMap's codespaces and mappings.
    pub(crate) fn decode_bytes(&self, bytes: &[u8]) -> Option<String> {
        let mut out = String::new();
        let mut pos = 0usize;
        while pos < bytes.len() {
            let mut matched = None;
            for len in 1..=4usize {
                let Some(slice) = bytes.get(pos..pos + len) else {
                    break;
                };
                let code = slice.iter().fold(0u32, |acc, &b| (acc << 8) | u32::from(b));
                let in_codespace = self.codespaces.is_empty()
                    || self
                        .codespaces
                        .iter()
                        .any(|cs| cs.len == len && code >= cs.low && code <= cs.high);
                if in_codespace && let Some(text) = self.get(code) {
                    matched = Some((len, text));
                    break;
                }
            }
            let (used, text) = matched?;
            out.push_str(text);
            pos += used;
        }
        Some(out)
    }

    fn get(&self, code: u32) -> Option<&str> {
        self.map
            .binary_search_by_key(&code, |&(k, _)| k)
            .ok()
            .map(|i| self.map[i].1.as_str())
    }

    fn finish(&mut self) {
        weavon_ast::SortCold::sort_cold_by_key(self.map.as_mut_slice(), |&(k, _)| k);
        self.map.dedup_by(|later, earlier| {
            if later.0 == earlier.0 {
                earlier.1 = std::mem::take(&mut later.1);
                true
            } else {
                false
            }
        });
    }

    /// Adds the text of one code. Returns `false` when the CMap would keep
    /// more than `max_text` bytes of text.
    fn insert(&mut self, code: u32, text: String, max_text: usize) -> bool {
        match self
            .text
            .checked_add(text.len())
            .filter(|&total| total <= max_text)
        {
            Some(total) => {
                self.text = total;
                self.map.push((code, text));
                true
            }
            None => false,
        }
    }
}

#[derive(Debug)]
enum Widths {
    Simple {
        first: u32,
        widths: Vec<f64>,
        missing: f64,
    },
    Composite {
        default: f64,
        widths: Vec<(u32, f64)>,
    },
    /// No widths in the file: the metrics of a standard font.
    Standard(StandardFont),
    Fixed(f64),
}

#[derive(Debug)]
struct VerticalMetrics {
    default: [f64; 2],
    metrics: Vec<(u32, [f64; 3])>,
}

impl VerticalMetrics {
    /// The default vertical origin is at half of the horizontal width
    /// `width` (ISO 32000-1, 9.7.4.3).
    fn of(&self, code: u32, width: f64, scale: f64) -> Vertical {
        let [vy, w1y] = self.default;
        let [advance, x, y] = self
            .metrics
            .binary_search_by_key(&code, |&(k, _)| k)
            .ok()
            .and_then(|index| self.metrics.get(index))
            .map_or([w1y, width / 2.0, vy], |&(_, metrics)| metrics);
        Vertical {
            advance: advance * scale,
            origin: (x * scale, y * scale),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Vertical {
    /// The vertical advance `w1y`. A negative advance moves down.
    pub(crate) advance: f64,
    /// The position `(vx, vy)` of the vertical origin from the horizontal
    /// origin.
    pub(crate) origin: (f64, f64),
}

/// One font of a page.
#[derive(Debug)]
pub(crate) struct Font {
    composite: bool,
    to_unicode: Option<CMap>,
    identity_unicode: bool,
    /// The text of each code of a simple font.
    simple: Vec<Option<String>>,
    /// The code spaces of a composite font.
    codespaces: Vec<Codespace>,
    cid_to_gid: Option<Vec<u16>>,
    widths: Widths,
    vertical: Option<VerticalMetrics>,
    /// The size of one width unit in text space: 1/1000, or the
    /// `/FontMatrix` scale of a Type 3 font.
    scale: f64,
    pub(crate) bold: bool,
    pub(crate) italic: bool,
    pub(crate) monospace: bool,
    pub(crate) name: Rc<str>,
    pub(crate) ascent: f64,
    pub(crate) descent: f64,
}

const EM_ASCENT: f64 = 0.8;
const EM_DESCENT: f64 = -0.2;

/// One glyph of a string.
pub(crate) struct Glyph<'f> {
    pub(crate) code: u32,
    pub(crate) text: &'f str,
    /// The advance width in text space for a font size of 1.
    pub(crate) width: f64,
    /// `true` for the single-byte code 32, which takes word spacing.
    pub(crate) is_space: bool,
    pub(crate) vertical: Option<Vertical>,
}

impl Font {
    /// A font for text that names no font: Helvetica with the WinAnsi
    /// encoding.
    pub(crate) fn fallback() -> Self {
        Font {
            composite: false,
            to_unicode: None,
            identity_unicode: false,
            simple: simple_table(BaseEncoding::WinAnsi, &[]),
            codespaces: Vec::new(),
            cid_to_gid: None,
            widths: Widths::Standard(StandardFont::REGULAR),
            vertical: None,
            scale: 0.001,
            bold: false,
            italic: false,
            monospace: false,
            name: Rc::from("Helvetica"),
            ascent: EM_ASCENT,
            descent: EM_DESCENT,
        }
    }

    /// Loads a font dictionary. Damaged parts fall back to defaults; only
    /// limits and the deadline are errors.
    pub(crate) fn load(document: &mut Document<'_>, dict: &Dict) -> Result<Font> {
        let subtype = dict.get("Subtype").and_then(Object::as_name).unwrap_or("");
        let base_font = dict
            .get("BaseFont")
            .and_then(Object::as_name)
            .unwrap_or("")
            .to_owned();
        let composite = subtype == "Type0";
        let descendant = if composite {
            match document.lookup(dict, "DescendantFonts")? {
                Object::Array(items) => match items.first() {
                    Some(item) => document.resolve(item)?.as_dict().cloned(),
                    None => None,
                },
                other => other.as_dict().cloned(),
            }
        } else {
            None
        };
        let metrics_dict = descendant.as_ref().unwrap_or(dict);
        let descriptor = document.lookup_dict(metrics_dict, "FontDescriptor")?;
        let flags = descriptor
            .get("Flags")
            .and_then(Object::as_i64)
            .unwrap_or(0);
        let weight = descriptor
            .get("FontWeight")
            .and_then(Object::as_f64)
            .unwrap_or(0.0);
        let angle = descriptor
            .get("ItalicAngle")
            .and_then(Object::as_f64)
            .unwrap_or(0.0);
        let name = strip_subset(&base_font).to_ascii_lowercase();
        let bold = ["bold", "black", "heavy", "semibold", "demi"]
            .iter()
            .any(|word| name.contains(word))
            || weight >= 600.0
            || flags & 0x40000 != 0;
        let italic = ["italic", "oblique"].iter().any(|word| name.contains(word))
            || angle.abs() > 0.5
            || flags & 0x40 != 0;
        let name_without_unicode = name.replace("unicode", "");
        let monospace = [
            "courier", "mono", "code", "consol", "menlo", "cousine", "monaco",
        ]
        .iter()
        .any(|word| name_without_unicode.contains(word))
            || flags & 1 != 0;

        let (to_unicode, identity_unicode) = match document.lookup(dict, "ToUnicode")? {
            Object::Stream(stream) => match document.decode_stream(&stream)? {
                Ok(data) => (Some(font_cmap(document, &data)?), false),
                Err(_) => (None, false),
            },
            Object::Name(name) => (None, name.starts_with("Identity")),
            _ => (None, false),
        };

        let mut font = Font {
            composite,
            to_unicode,
            identity_unicode,
            simple: Vec::new(),
            codespaces: Vec::new(),
            cid_to_gid: None,
            widths: Widths::Fixed(0.5),
            vertical: None,
            scale: 0.001,
            bold,
            italic,
            monospace,
            name: Rc::from(
                dict.get("BaseFont")
                    .or_else(|| dict.get("Name"))
                    .and_then(Object::as_name)
                    .unwrap_or(""),
            ),
            ascent: EM_ASCENT,
            descent: EM_DESCENT,
        };
        if composite {
            let (codespaces, vertical) = match document.lookup(dict, "Encoding")? {
                Object::Stream(stream) => {
                    let mode = stream.dict.get("WMode").and_then(Object::as_i64) == Some(1);
                    match document.decode_stream(&stream)? {
                        Ok(data) => {
                            let cmap = font_cmap(document, &data)?;
                            (cmap.codespaces, mode || cmap.vertical)
                        }
                        Err(_) => (Vec::new(), mode),
                    }
                }
                Object::Name(name) => (Vec::new(), &*name == "V" || name.ends_with("-V")),
                _ => (Vec::new(), false),
            };
            font.codespaces = codespaces;
            if font.codespaces.is_empty()
                && let Some(cmap) = &font.to_unicode
            {
                font.codespaces = cmap.codespaces.clone();
            }
            if font.codespaces.is_empty() {
                font.codespaces.push(Codespace {
                    len: 2,
                    low: 0,
                    high: 0xFFFF,
                });
            }
            let default = metrics_dict
                .get("DW")
                .and_then(Object::as_f64)
                .unwrap_or(1000.0);
            let widths = cid_metrics(document, metrics_dict, "W")?;
            let widths = widths.into_iter().map(|(cid, [width])| (cid, width));
            font.widths = Widths::Composite {
                default,
                widths: widths.collect(),
            };
            if vertical {
                let default = match document.lookup(metrics_dict, "DW2")? {
                    Object::Array(items) => numbers(&items).unwrap_or(DEFAULT_DW2),
                    _ => DEFAULT_DW2,
                };
                font.vertical = Some(VerticalMetrics {
                    default,
                    metrics: cid_metrics(document, metrics_dict, "W2")?,
                });
            }
            if metrics_dict.get("Subtype").and_then(Object::as_name) == Some("CIDFontType2")
                && let Object::Stream(map) = document.lookup(metrics_dict, "CIDToGIDMap")?
                && let Ok(map) = document.decode_stream(&map)?
            {
                font.cid_to_gid = Some(
                    map.as_chunks()
                        .0
                        .iter()
                        .take(CIDS)
                        .map(|&pair| u16::from_be_bytes(pair))
                        .collect(),
                );
            }
        } else {
            font.simple = simple_encoding(document, dict, subtype, &name)?;
            if subtype == "Type3"
                && let Some(matrix) = document.lookup(dict, "FontMatrix")?.as_array()
                && let Some(scale) = matrix.first().and_then(Object::as_f64)
            {
                font.scale = scale.abs();
            }
            font.widths = simple_widths(document, dict, &descriptor, &name, bold)?;
        }
        let metric = |key| descriptor.get(key).and_then(Object::as_f64);
        if let (Some(ascent), Some(descent)) = (metric("Ascent"), metric("Descent"))
            && ascent > descent
        {
            font.ascent = ascent * font.scale;
            font.descent = descent * font.scale;
        }
        Ok(font)
    }

    /// Calls `each` for each glyph of a string, stopping when it returns `false`.
    pub(crate) fn glyphs(&self, bytes: &[u8], mut each: impl FnMut(Glyph<'_>) -> bool) {
        let mut position = 0usize;
        while let Some(&b) = bytes.get(position) {
            let (code, len) = if self.composite {
                self.next_code(bytes.get(position..).unwrap_or_default())
            } else {
                (u32::from(b), 1)
            };
            position += len;
            let units = self.width(code);
            let vertical = self
                .vertical
                .as_ref()
                .map(|metrics| metrics.of(code, units, self.scale));
            let width = units * self.scale;
            let mapped = self.to_unicode.as_ref().and_then(|cmap| cmap.get(code));
            let mut buffer = [0u8; 4];
            let text: &str = match mapped {
                Some(text) => text,
                None if self.identity_unicode => char::from_u32(code)
                    .unwrap_or(char::REPLACEMENT_CHARACTER)
                    .encode_utf8(&mut buffer),
                None if !self.composite => self
                    .simple
                    .get(code as usize)
                    .and_then(Option::as_deref)
                    .unwrap_or("\u{FFFD}"),
                None => "\u{FFFD}",
            };
            if !each(Glyph {
                code,
                text,
                width,
                is_space: len == 1 && code == 32,
                vertical,
            }) {
                break;
            }
        }
    }

    pub(crate) fn is_vertical(&self) -> bool {
        self.vertical.is_some()
    }

    /// A TrueType CID font maps the CID through its `/CIDToGIDMap`
    /// (ISO 32000-1, Table 117).
    pub(crate) fn glyph_id(&self, code: u32) -> u32 {
        match &self.cid_to_gid {
            Some(map) => usize::try_from(code)
                .ok()
                .and_then(|cid| map.get(cid))
                .map_or(0, |&gid| u32::from(gid)),
            None => code,
        }
    }

    fn next_code(&self, bytes: &[u8]) -> (u32, usize) {
        for len in 1..=4usize.min(bytes.len()) {
            let code = be(bytes.get(..len).unwrap_or_default());
            if self
                .codespaces
                .iter()
                .any(|space| space.len == len && (space.low..=space.high).contains(&code))
            {
                return (code, len);
            }
        }
        let len = 2.min(bytes.len());
        (be(bytes.get(..len).unwrap_or_default()), len)
    }

    fn width(&self, code: u32) -> f64 {
        match &self.widths {
            Widths::Simple {
                first,
                widths,
                missing,
            } => code
                .checked_sub(*first)
                .and_then(|index| widths.get(index as usize))
                .copied()
                .unwrap_or(*missing),
            Widths::Composite { default, widths } => widths
                .binary_search_by_key(&code, |&(k, _)| k)
                .ok()
                .map_or(*default, |i| widths[i].1),
            Widths::Standard(font) => {
                f64::from(font.glyph_width(u8::try_from(code).unwrap_or(b'n')))
            }
            Widths::Fixed(width) => *width * 1000.0,
        }
    }
}

fn be(bytes: &[u8]) -> u32 {
    bytes
        .iter()
        .fold(0u32, |value, &byte| value << 8 | u32::from(byte))
}

/// Removes a subset prefix such as `ABCDEF+`.
fn strip_subset(name: &str) -> &str {
    match name.split_once('+') {
        Some((prefix, rest))
            if prefix.len() == 6 && prefix.bytes().all(|b| b.is_ascii_uppercase()) =>
        {
            rest
        }
        _ => name,
    }
}

fn simple_table(base: BaseEncoding, differences: &[(u8, String)]) -> Vec<Option<String>> {
    let mut table: Vec<Option<String>> = (0..=255u8)
        .map(|code| base.decode(code).map(String::from))
        .collect();
    for (code, text) in differences {
        if let Some(slot) = table.get_mut(usize::from(*code)) {
            *slot = Some(text.clone());
        }
    }
    table
}

fn simple_encoding(
    document: &mut Document<'_>,
    dict: &Dict,
    subtype: &str,
    name: &str,
) -> Result<Vec<Option<String>>> {
    let symbolic = name.contains("symbol") || name.contains("dingbats");
    let default = if subtype == "TrueType" || symbolic {
        BaseEncoding::WinAnsi
    } else {
        BaseEncoding::Standard
    };
    let (base, differences) = match document.lookup(dict, "Encoding")? {
        Object::Name(name) => (
            BaseEncoding::from_name(&name).unwrap_or(default),
            Vec::new(),
        ),
        Object::Dict(encoding) => {
            let base = encoding
                .get("BaseEncoding")
                .and_then(Object::as_name)
                .and_then(BaseEncoding::from_name)
                .unwrap_or(default);
            let differences = match document.lookup(&encoding, "Differences")? {
                Object::Array(items) => {
                    let mut steps = document.font_steps(MAX_WIDTH_ENTRIES);
                    let table = differences(&items, &mut steps)?;
                    document.spend_font_steps(&steps);
                    table
                }
                _ => Vec::new(),
            };
            (base, differences)
        }
        _ => (default, Vec::new()),
    };
    Ok(simple_table(base, &differences))
}

/// Reads a `/Differences` array: a code followed by glyph names for the
/// codes that follow. Each item takes one step.
fn differences(items: &[Object], steps: &mut Steps<'_>) -> Result<Vec<(u8, String)>> {
    let mut out = Vec::new();
    let mut code: Option<u32> = None;
    for item in items {
        if !steps.step()? {
            break;
        }
        match item {
            Object::Int(value) => code = u32::try_from(*value).ok(),
            Object::Name(name) => {
                if let Some(current) = code {
                    if let (Ok(byte), Some(text)) = (u8::try_from(current), glyph_text(name)) {
                        out.push((byte, text));
                    }
                    code = Some(current.saturating_add(1));
                }
            }
            _ => {}
        }
    }
    Ok(out)
}

fn simple_widths(
    document: &mut Document<'_>,
    dict: &Dict,
    descriptor: &Dict,
    name: &str,
    bold: bool,
) -> Result<Widths> {
    let first = dict.get("FirstChar").and_then(Object::as_i64).unwrap_or(0);
    let missing = descriptor
        .get("MissingWidth")
        .and_then(Object::as_f64)
        .unwrap_or(0.0);
    if let Object::Array(items) = document.lookup(dict, "Widths")? {
        let mut widths = Vec::new();
        for item in items.iter().take(256) {
            widths.push(document.resolve(item)?.as_f64().unwrap_or(missing));
        }
        if !widths.is_empty() {
            return Ok(Widths::Simple {
                first: u32::try_from(first).unwrap_or(0),
                widths,
                missing,
            });
        }
    }
    let fixed = ["courier", "mono", "code", "consol", "menlo"]
        .iter()
        .any(|word| name.contains(word));
    Ok(if fixed {
        Widths::Fixed(0.6)
    } else if bold {
        Widths::Standard(StandardFont::BOLD)
    } else {
        Widths::Standard(StandardFont::REGULAR)
    })
}

/// Reads a `/W` array of `N = 1` width or a `/W2` array of `N = 3`
/// vertical metrics for each CID. A group is `c [v1 v2 ...]` with `N`
/// values for each CID from `c`, or `c_first c_last v` with the `N`
/// values `v` for each CID of the range (ISO 32000-1, 9.7.4.3).
fn cid_metrics<const N: usize>(
    document: &mut Document<'_>,
    dict: &Dict,
    key: &str,
) -> Result<Vec<(u32, [f64; N])>> {
    let mut out: Vec<(u32, [f64; N])> = Vec::new();
    let Object::Array(items) = document.lookup(dict, key)? else {
        return Ok(out);
    };
    let mut steps = document.font_steps(MAX_WIDTH_ENTRIES);
    let mut index = 0usize;
    'groups: while let Some(item) = items.get(index)
        && steps.step()?
    {
        let Some(start) = item.as_i64().and_then(|v| u32::try_from(v).ok()) else {
            break;
        };
        match items
            .get(index + 1)
            .map(|item| document.resolve(item))
            .transpose()?
        {
            Some(Object::Array(values)) => {
                for (offset, values) in values.as_chunks::<N>().0.iter().enumerate() {
                    if !steps.step()? {
                        break 'groups;
                    }
                    if let (Some(values), Ok(offset)) = (numbers(values), u32::try_from(offset)) {
                        out.push((start.saturating_add(offset), values));
                    }
                }
                index += 2;
            }
            Some(last) => {
                let (Some(last), Some(values)) = (
                    last.as_i64().and_then(|v| u32::try_from(v).ok()),
                    items.get(index + 2..index + 2 + N).and_then(numbers),
                ) else {
                    break;
                };
                let mut code = start;
                while code <= last {
                    if !steps.step()? {
                        break 'groups;
                    }
                    out.push((code, values));
                    code = match code.checked_add(1) {
                        Some(next) => next,
                        None => break,
                    };
                }
                index += 2 + N;
            }
            None => break,
        }
    }
    document.spend_font_steps(&steps);
    weavon_ast::SortCold::sort_cold_by_key(out.as_mut_slice(), |&(k, _)| k);
    out.dedup_by(|later, earlier| {
        if later.0 == earlier.0 {
            earlier.1 = later.1;
            true
        } else {
            false
        }
    });
    Ok(out)
}

fn numbers<const N: usize>(items: &[Object]) -> Option<[f64; N]> {
    if items.len() != N {
        return None;
    }
    let mut out = [0.0; N];
    for (value, item) in out.iter_mut().zip(items) {
        *value = item.as_f64()?;
    }
    Some(out)
}

// CMaps.

fn utf16_text(bytes: &[u8]) -> String {
    let units = bytes.chunks(2).map(|pair| {
        u16::from_be_bytes([
            pair.first().copied().unwrap_or(0),
            pair.get(1).copied().unwrap_or(0),
        ])
    });
    char::decode_utf16(units)
        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

/// Returns the first [`MAX_CMAP_DESTINATION`] bytes of a destination.
fn destination(bytes: &[u8]) -> &[u8] {
    bytes
        .get(..bytes.len().min(MAX_CMAP_DESTINATION))
        .unwrap_or(bytes)
}

/// Returns the destination bytes plus `offset`, added to the last code
/// unit.
fn increment(bytes: &[u8], offset: u32) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    if bytes.len() < 2 {
        let value = bytes.first().copied().map_or(0, u32::from) + offset;
        return char::from_u32(value).map(String::from).unwrap_or_default();
    }
    let mut owned = bytes.to_vec();
    let end = owned.len() - owned.len() % 2;
    if let Some(tail) = owned.get_mut(end - 2..end) {
        let last = u16::from_be_bytes([tail[0], tail[1]]);
        tail.copy_from_slice(&last.wrapping_add(offset as u16).to_be_bytes());
    }
    utf16_text(&owned)
}

/// Parses the CMap of a font. The work takes from the font work of the
/// document.
fn font_cmap(document: &mut Document<'_>, data: &[u8]) -> Result<CMap> {
    let mut steps = document.font_steps(MAX_CMAP_ENTRIES);
    let max_text = document.cmap_text.min(MAX_CMAP_TEXT_PER_CMAP);
    let cmap = parse_cmap(data, &mut steps, max_text)?;
    document.spend_font_steps(&steps);
    document.cmap_text = document.cmap_text.saturating_sub(cmap.text);
    Ok(cmap)
}

/// One operand of a CMap section.
#[derive(Debug)]
enum Operand {
    Str(Vec<u8>),
    Array(Vec<Vec<u8>>),
}

/// The kinds of CMap sections that the reader uses.
#[derive(Clone, Copy)]
enum Section {
    Codespace,
    Char,
    Range,
}

/// Each code space, each `bfchar` pair and each code of a `bfrange` takes
/// one step, a duplicate code too. So a range such as `<0000> <FFFF>`
/// that repeats many times cannot do unlimited work. Each destination is
/// at most [`MAX_CMAP_DESTINATION`] bytes, and the CMap keeps at most
/// `max_text` bytes of text. The parse stops when no step or no text is
/// left. The error is the deadline.
pub(crate) fn parse_cmap(data: &[u8], steps: &mut Steps<'_>, max_text: usize) -> Result<CMap> {
    let mut cmap = CMap::default();
    let mut lexer = Lexer::new(data, 0);
    let mut operands: Vec<Operand> = Vec::new();
    let mut array: Option<Vec<Vec<u8>>> = None;
    let mut section: Option<Section> = None;
    let mut wmode = false;
    while let Ok(Some(token)) = lexer.next() {
        let after_wmode = std::mem::replace(
            &mut wmode,
            matches!(&token, Token::Name(name) if name == "WMode"),
        );
        if lexer.tokens.is_multiple_of(4096) {
            steps.check_deadline()?;
        }
        let keep = operands.len() < MAX_CMAP_OPERANDS;
        match token {
            Token::Str(bytes) => match &mut array {
                Some(items) if items.len() < MAX_CMAP_ENTRIES => items.push(bytes),
                Some(_) => {}
                None if keep => operands.push(Operand::Str(bytes)),
                None => {}
            },
            Token::Int(mode) if after_wmode => cmap.vertical = mode == 1,
            Token::ArrayOpen => array = Some(Vec::new()),
            Token::ArrayClose => {
                if let Some(items) = array.take()
                    && keep
                {
                    operands.push(Operand::Array(items));
                }
            }
            Token::Keyword(word) => {
                match word {
                    b"begincodespacerange" => section = Some(Section::Codespace),
                    b"beginbfchar" => section = Some(Section::Char),
                    b"beginbfrange" => section = Some(Section::Range),
                    b"endcodespacerange" | b"endbfchar" | b"endbfrange" => {
                        if let Some(kind) = section.take()
                            && !apply(&mut cmap, kind, &operands, steps, max_text)?
                        {
                            cmap.finish();
                            return Ok(cmap);
                        }
                    }
                    _ => {}
                }
                operands.clear();
                array = None;
            }
            _ => {}
        }
    }
    cmap.finish();
    Ok(cmap)
}

/// Applies one CMap section. Returns `false` when no step or no text is
/// left.
fn apply(
    cmap: &mut CMap,
    kind: Section,
    operands: &[Operand],
    steps: &mut Steps<'_>,
    max_text: usize,
) -> Result<bool> {
    match kind {
        Section::Codespace => {
            for pair in operands.chunks(2) {
                if !steps.step()? {
                    return Ok(false);
                }
                if let [Operand::Str(low), Operand::Str(high)] = pair
                    && !low.is_empty()
                    && low.len() <= 4
                    && low.len() == high.len()
                {
                    cmap.codespaces.push(Codespace {
                        len: low.len(),
                        low: be(low),
                        high: be(high),
                    });
                }
            }
        }
        Section::Char => {
            for pair in operands.chunks(2) {
                if !steps.step()? {
                    return Ok(false);
                }
                if let [Operand::Str(source), Operand::Str(target)] = pair
                    && !source.is_empty()
                    && source.len() <= 4
                    && !cmap.insert(be(source), utf16_text(destination(target)), max_text)
                {
                    return Ok(false);
                }
            }
        }
        Section::Range => {
            for triple in operands.chunks(3) {
                let [Operand::Str(low), Operand::Str(high), target] = triple else {
                    if !steps.step()? {
                        return Ok(false);
                    }
                    continue;
                };
                if low.is_empty() || low.len() > 4 || high.len() != low.len() {
                    if !steps.step()? {
                        return Ok(false);
                    }
                    continue;
                }
                let (low, high) = (be(low), be(high));
                if high < low {
                    if !steps.step()? {
                        return Ok(false);
                    }
                    continue;
                }
                let mut code = low;
                let mut offset = 0u32;
                loop {
                    if !steps.step()? {
                        return Ok(false);
                    }
                    let text = match target {
                        Operand::Array(items) => match items.get(offset as usize) {
                            Some(item) => utf16_text(destination(item)),
                            None => break,
                        },
                        // An empty string is a valid destination: the
                        // code has no text.
                        Operand::Str(target) => increment(destination(target), offset),
                    };
                    if !cmap.insert(code, text, max_text) {
                        return Ok(false);
                    }
                    if code == high {
                        break;
                    }
                    code += 1;
                    offset += 1;
                }
            }
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(data: &[u8]) -> CMap {
        parse_cmap(
            data,
            &mut Steps::new(MAX_CMAP_ENTRIES, None),
            MAX_CMAP_TEXT_PER_CMAP,
        )
        .unwrap()
    }

    #[test]
    fn parses_bfchar_and_both_bfrange_forms() {
        let cmap = parse(
            b"1 begincodespacerange <0000> <FFFF> endcodespacerange\n\
              2 beginbfchar <0001> <03B1> <0002> <D83DDE00> endbfchar\n\
              2 beginbfrange <0010> <0012> <0041> <0020> <0021> [<00E9> <00660069>] endbfrange",
        );
        assert_eq!(cmap.codespaces.len(), 1);
        assert_eq!(cmap.get(1), Some("α"));
        assert_eq!(cmap.get(2), Some("😀"));
        assert_eq!(cmap.get(0x12), Some("C"));
        assert_eq!(cmap.get(0x20), Some("é"));
        assert_eq!(cmap.get(0x21), Some("fi"));
    }

    #[test]
    fn limits_huge_ranges() {
        let cmap = parse(
            b"3 beginbfrange <00000000> <FFFFFFFF> <0041> <0000> <FFFF> <0041> <0000> <FFFF> <0041> endbfrange",
        );
        assert!(cmap.map.len() <= MAX_CMAP_ENTRIES);
    }

    #[test]
    fn repeated_ranges_count_each_code() {
        // 200 copies of the same full range: each copy has 65,535 codes,
        // but the map never grows. The step count stops the work after
        // 65,536 codes in total.
        let mut data = b"200 beginbfrange ".to_vec();
        for _ in 0..200 {
            data.extend_from_slice(b"<0000> <FFFE> <0041> ");
        }
        data.extend_from_slice(b"endbfrange");
        let mut steps = Steps::new(MAX_CMAP_ENTRIES, None);
        let start = std::time::Instant::now();
        let cmap = parse_cmap(&data, &mut steps, MAX_CMAP_TEXT_PER_CMAP).unwrap();
        assert_eq!(steps.done(), MAX_CMAP_ENTRIES);
        assert_eq!(cmap.map.len(), 65_535);
        if std::env::var_os("WEAVON_TIMING").is_some() {
            assert!(start.elapsed() < std::time::Duration::from_secs(2));
        }
    }

    #[test]
    fn an_empty_destination_is_not_an_array() {
        let cmap =
            parse(b"2 beginbfrange <0010> <0011> <> <0020> <0021> [<0041> <0042>] endbfrange");
        assert_eq!(cmap.get(0x10), Some(""));
        assert_eq!(cmap.get(0x20), Some("A"));
        assert_eq!(cmap.get(0x21), Some("B"));
    }

    #[test]
    fn differences_follow_codes() {
        let items = vec![
            Object::Int(65),
            Object::Name("emdash".into()),
            Object::Name("fi".into()),
            Object::Int(1),
            Object::Name("alpha".into()),
        ];
        let table = differences(&items, &mut Steps::new(MAX_WIDTH_ENTRIES, None)).unwrap();
        assert_eq!(
            table,
            vec![
                (65, "—".to_owned()),
                (66, "fi".to_owned()),
                (1, "α".to_owned())
            ]
        );
    }

    #[test]
    fn proportional_unicode_font_is_not_detected_as_monospace() {
        let mut pdf = b"%PDF-1.7\n".to_vec();
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [] /Count 0 >>",
            "<< /Type /Font /Subtype /Type1 /BaseFont /ABCDEF+ArialUnicodeMS >>",
            "<< /Type /Font /Subtype /Type1 /BaseFont /ABCDEF+FiraCode-Regular >>",
            "<< /Type /Font /Subtype /Type1 /BaseFont /ABCDEF+Cousine-Regular >>",
        ];
        let mut offs = Vec::new();
        for (i, body) in objects.iter().enumerate() {
            offs.push(pdf.len());
            pdf.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
        }
        let xref = pdf.len();
        pdf.extend_from_slice(
            format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
        );
        for off in offs {
            pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .as_bytes(),
        );
        let ctx = weavon_core::Context::pure();
        let mut doc = Document::open(&pdf, &ctx, &weavon_core::Password::default()).unwrap();
        let unicode_dict = doc
            .resolve(&Object::Ref(3, 0))
            .unwrap()
            .as_dict()
            .unwrap()
            .clone();
        let firacode_dict = doc
            .resolve(&Object::Ref(4, 0))
            .unwrap()
            .as_dict()
            .unwrap()
            .clone();
        let cousine_dict = doc
            .resolve(&Object::Ref(5, 0))
            .unwrap()
            .as_dict()
            .unwrap()
            .clone();
        assert!(!Font::load(&mut doc, &unicode_dict).unwrap().monospace);
        assert!(Font::load(&mut doc, &firacode_dict).unwrap().monospace);
        assert!(Font::load(&mut doc, &cousine_dict).unwrap().monospace);
    }
}
