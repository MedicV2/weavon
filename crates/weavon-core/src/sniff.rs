//! Input format detection from content (ADR 34 item 6).
//!
//! In native mode, standard input with no `-f` gets its format from
//! [`sniff_format`]. The function reads only the bytes that it gets. It
//! looks at the start of the input and at the entry names of a ZIP archive,
//! within fixed limits.

use crate::encoding::decode_whole_chars;
use crate::shared::{IntoText, text_from};
use crate::{Error, Text};

/// Returns `true` when raw non-UTF-8 input bytes start with a binary document
/// magic header that a text reader must reject with [`Error::InputNotText`].
///
/// The checked headers match <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->:
/// - ZIP local file header (`PK\x03\x04`, covering DOCX, ODT, EPUB, PPTX, XLSX)
/// - PDF header (`%PDF-`)
/// - OLE2 Compound File Binary Format (`\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1`, covering DOC, XLS, PPT)
/// - DjVu (`AT&TFORM` + 4 bytes + `DJV`)
pub fn is_binary_input(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04")
        || bytes.starts_with(b"%PDF-")
        || bytes.starts_with(b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1")
        || (bytes.len() >= 15 && bytes.starts_with(b"AT&TFORM") && &bytes[12..15] == b"DJV")
}

/// Builds the [`Error::InputNotText`] error for a text reader that received
/// binary data from `name` (or standard input when `name` is empty).
pub fn input_not_text_error(name: &str) -> Error {
    let source: Text = if name.is_empty() {
        text_from("stdin")
    } else {
        weavon_ast::join_text!("file '", name, "'").into_text()
    };
    Error::InputNotText(source)
}

/// How sure [`sniff_format`] is about its result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SniffConfidence {
    /// A signature that identifies the format, for example a ZIP entry or a
    /// root element.
    High,
    /// A typical construct of the format that another format can also have.
    Medium,
    /// No signature matched. The result is `markdown`.
    Fallback,
}

/// The result of [`sniff_format`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SniffedFormat {
    /// The Pandoc reader name, for example `docx` or `latex`.
    pub format: &'static str,
    /// How sure the result is.
    pub confidence: SniffConfidence,
    /// The signature that matched, for messages.
    pub reason: &'static str,
}

impl SniffedFormat {
    fn new(format: &'static str, confidence: SniffConfidence, reason: &'static str) -> Self {
        SniffedFormat {
            format,
            confidence,
            reason,
        }
    }

    fn high(format: &'static str, reason: &'static str) -> Self {
        Self::new(format, SniffConfidence::High, reason)
    }

    fn medium(format: &'static str, reason: &'static str) -> Self {
        Self::new(format, SniffConfidence::Medium, reason)
    }

    fn fallback(reason: &'static str) -> Self {
        Self::new("markdown", SniffConfidence::Fallback, reason)
    }
}

/// The number of bytes at the start of a text input that the sniffer reads.
const TEXT_PREFIX: usize = 64 * 1024;
/// The number of lines at the start of a text input that the sniffer reads.
const MAX_LINES: usize = 400;
/// The largest number of ZIP entries that the sniffer reads.
const MAX_ZIP_ENTRIES: usize = 4096;

/// Returns the input format of `bytes`.
///
/// The checks run in this order:
///
/// 1. A ZIP archive (`PK\x03\x04` or the empty archive `PK\x05\x06`): its
///    entry names and its `mimetype` entry identify `docx`, `epub`, `odt`,
///    `pptx` and `xlsx`.
/// 2. `%PDF-` at byte 0: `pdf`. Text that only mentions `%PDF-` is not PDF.
/// 3. `{\rtf`: `rtf`.
/// 4. Text after white space, in the encoding that [`decode_text`] finds:
///    JSON (`json`, `ipynb`, `csljson`), then markup with `<` (`html`,
///    `docbook`, `jats`, `tei`, `opml`, `fb2`, `xml`), then line signatures
///    of `latex`, `bibtex`, `org`, `man`, `typst`, `rst` and `mediawiki`.
/// 5. Else `markdown` with [`SniffConfidence::Fallback`].
///
/// [`decode_text`]: crate::decode_text
pub fn sniff_format(bytes: &[u8]) -> SniffedFormat {
    if bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06") {
        return sniff_zip(bytes);
    }
    if bytes.starts_with(b"%PDF-") {
        return SniffedFormat::high("pdf", "starts with %PDF-");
    }
    let text = decode_whole_chars(bytes, TEXT_PREFIX);
    let text = text.trim_start();
    if text.starts_with("{\\rtf") {
        return SniffedFormat::high("rtf", "starts with {\\rtf");
    }
    if let Some(found) = sniff_json(text) {
        return found;
    }
    if text.starts_with('<')
        && let Some(found) = sniff_markup(text)
    {
        return found;
    }
    sniff_lines(text).unwrap_or_else(|| SniffedFormat::fallback("no format signature"))
}

// ---------------------------------------------------------------------------
// ZIP archives

fn read_u16(bytes: &[u8], at: usize) -> Option<usize> {
    let pair = bytes.get(at..at.checked_add(2)?)?;
    Some(usize::from(u16::from_le_bytes([pair[0], pair[1]])))
}

fn read_u32(bytes: &[u8], at: usize) -> Option<usize> {
    let quad = bytes.get(at..at.checked_add(4)?)?;
    usize::try_from(u32::from_le_bytes([quad[0], quad[1], quad[2], quad[3]])).ok()
}

/// The entry names of an archive, and the text of a stored `mimetype` entry.
#[derive(Default)]
struct ZipEntries<'a> {
    names: Vec<&'a [u8]>,
    mimetype: Option<&'a [u8]>,
}

/// Reads the local file headers from the start of the archive. The walk
/// stops at an entry with a data descriptor, because its header has no size.
fn read_local_headers<'a>(bytes: &'a [u8], entries: &mut ZipEntries<'a>) {
    let mut rest = bytes;
    while entries.names.len() < MAX_ZIP_ENTRIES && rest.starts_with(b"PK\x03\x04") {
        let (Some(flags), Some(method), Some(size), Some(name_len), Some(extra_len)) = (
            read_u16(rest, 6),
            read_u16(rest, 8),
            read_u32(rest, 18),
            read_u16(rest, 26),
            read_u16(rest, 28),
        ) else {
            return;
        };
        let name_end = 30 + name_len;
        let Some(name) = rest.get(30..name_end) else {
            return;
        };
        entries.names.push(name);
        let data_start = name_end + extra_len;
        let data_end = data_start.saturating_add(size);
        if name == b"mimetype" && method == 0 {
            entries.mimetype = rest.get(data_start..data_end);
        }
        if flags & 0x0008 != 0 {
            return;
        }
        let Some(next) = rest.get(data_end..) else {
            return;
        };
        rest = next;
    }
}

/// Reads the entry names of the central directory at the end of the archive.
fn read_central_directory<'a>(bytes: &'a [u8], entries: &mut ZipEntries<'a>) {
    // The end record is 22 bytes plus a comment of at most 65535 bytes.
    let search_from = bytes.len().saturating_sub(22 + 0xFFFF);
    let Some(end) = bytes
        .get(search_from..)
        .unwrap_or_default()
        .windows(4)
        .rposition(|window| window == b"PK\x05\x06")
        .map(|position| search_from + position)
    else {
        return;
    };
    let (Some(count), Some(start)) = (read_u16(bytes, end + 10), read_u32(bytes, end + 16)) else {
        return;
    };
    let Some(mut rest) = bytes.get(start..) else {
        return;
    };
    for _ in 0..count.min(MAX_ZIP_ENTRIES) {
        if !rest.starts_with(b"PK\x01\x02") {
            return;
        }
        let (Some(name_len), Some(extra_len), Some(comment_len)) =
            (read_u16(rest, 28), read_u16(rest, 30), read_u16(rest, 32))
        else {
            return;
        };
        let Some(name) = rest.get(46..46 + name_len) else {
            return;
        };
        if !entries.names.contains(&name) {
            entries.names.push(name);
        }
        let Some(next) = rest.get(46 + name_len + extra_len + comment_len..) else {
            return;
        };
        rest = next;
    }
}

fn sniff_zip(bytes: &[u8]) -> SniffedFormat {
    let mut entries = ZipEntries::default();
    read_local_headers(bytes, &mut entries);
    read_central_directory(bytes, &mut entries);
    let has = |name: &[u8]| entries.names.contains(&name);
    let mimetype = entries.mimetype.map(<[u8]>::trim_ascii);
    if mimetype == Some(b"application/epub+zip".as_slice()) {
        return SniffedFormat::high("epub", "ZIP mimetype application/epub+zip");
    }
    if mimetype == Some(b"application/vnd.oasis.opendocument.text".as_slice()) {
        return SniffedFormat::high(
            "odt",
            "ZIP mimetype application/vnd.oasis.opendocument.text",
        );
    }
    if has(b"word/document.xml") {
        return SniffedFormat::high("docx", "ZIP entry word/document.xml");
    }
    if has(b"ppt/presentation.xml") {
        return SniffedFormat::high("pptx", "ZIP entry ppt/presentation.xml");
    }
    if has(b"xl/workbook.xml") {
        return SniffedFormat::high("xlsx", "ZIP entry xl/workbook.xml");
    }
    if has(b"META-INF/container.xml") {
        return SniffedFormat::high("epub", "ZIP entry META-INF/container.xml");
    }
    if entries.names.is_empty() {
        return SniffedFormat::fallback("empty ZIP archive");
    }
    SniffedFormat::fallback("ZIP archive of an unknown kind")
}

// ---------------------------------------------------------------------------
// JSON

fn sniff_json(text: &str) -> Option<SniffedFormat> {
    if text.starts_with('{') {
        if text.contains("\"pandoc-api-version\"") {
            return Some(SniffedFormat::high("json", "JSON with pandoc-api-version"));
        }
        if text.contains("\"nbformat\"") && text.contains("\"cells\"") {
            return Some(SniffedFormat::high("ipynb", "JSON with nbformat and cells"));
        }
        if text.contains("\"blocks\"") && text.contains("\"meta\"") {
            return Some(SniffedFormat::medium("json", "JSON with blocks and meta"));
        }
        return None;
    }
    let rest = text.strip_prefix('[')?.trim_start();
    if rest.starts_with('{') && text.contains("\"id\"") && text.contains("\"type\"") {
        return Some(SniffedFormat::high(
            "csljson",
            "JSON array with id and type",
        ));
    }
    None
}

// ---------------------------------------------------------------------------
// Markup

fn is_html_element(name: &str) -> bool {
    weavon_ast::is_name!(
        name,
        "html"
            | "head"
            | "body"
            | "div"
            | "p"
            | "article"
            | "main"
            | "table"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "section"
            | "header"
            | "nav"
            | "span"
            | "ul"
            | "ol"
            | "meta"
            | "link"
            | "title"
            | "style"
            | "script"
            | "a"
            | "img"
            | "pre"
            | "blockquote"
    )
}

/// Returns the text after a construct that ends with `end`.
fn skip_past<'a>(text: &'a str, end: &str) -> &'a str {
    text.split_once(end).map_or("", |(_, after)| after)
}

/// Returns the name of the first element, after the XML declaration,
/// processing instructions, comments and the document type declaration.
/// Also returns the document type declaration.
fn root_element(mut text: &str) -> (Option<&str>, Option<&str>) {
    let mut doctype = None;
    loop {
        text = text.trim_start();
        if text.starts_with("<?") {
            text = skip_past(text, "?>");
        } else if text.starts_with("<!--") {
            text = skip_past(text, "-->");
        } else if text
            .get(..9)
            .is_some_and(|start| start.eq_ignore_ascii_case("<!doctype"))
        {
            let mut scanner = crate::shared::xml_scan::Scanner::new(text.as_bytes());
            if scanner.read().is_err() {
                return (None, Some(text));
            }
            let end = scanner.position();
            doctype = text.get(..end);
            text = text.get(end..).unwrap_or("");
        } else {
            break;
        }
    }
    let name = text.strip_prefix('<').map(|rest| {
        let end = rest
            .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
            .unwrap_or(rest.len());
        rest.get(..end).unwrap_or(rest)
    });
    (name.filter(|name| !name.is_empty()), doctype)
}

/// Returns the declaration header of a `<!DOCTYPE ...>` before any unquoted
/// `[` that begins an internal DTD subset.
fn doctype_header(doctype: &str) -> &str {
    let mut quote: Option<u8> = None;
    for (i, &b) in doctype.as_bytes().iter().enumerate() {
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if matches!(b, b'"' | b'\'') => quote = Some(b),
            None if b == b'[' => return doctype.get(..i).unwrap_or(doctype),
            None => {}
        }
    }
    doctype
}

fn sniff_markup(text: &str) -> Option<SniffedFormat> {
    let (root, doctype) = root_element(text);
    let doctype_lower = doctype
        .map(doctype_header)
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let has_declaration = text.starts_with("<?xml");
    if doctype_lower.starts_with("<!doctype html") {
        return Some(SniffedFormat::high("html", "HTML document type"));
    }
    let root = root?;
    // The local name, without a namespace prefix such as `db:`.
    let local = root.rsplit(':').next().unwrap_or(root);
    let jats = doctype_lower.contains("jats")
        || doctype_lower.contains("nlm")
        || text.contains("<article-meta")
        || text.contains("dtd-version=");
    let docbook =
        doctype_lower.contains("docbook") || text.contains("http://docbook.org/ns/docbook");
    match local {
        "TEI" | "teiCorpus" => Some(SniffedFormat::high("tei", "root element TEI")),
        "opml" => Some(SniffedFormat::high("opml", "root element opml")),
        "FictionBook" => Some(SniffedFormat::high("fb2", "root element FictionBook")),
        "Pandoc" => Some(SniffedFormat::high("xml", "root element Pandoc")),
        "article" if jats => Some(SniffedFormat::high("jats", "article with JATS markers")),
        "article" | "book" | "chapter" | "section" | "set" if docbook => Some(SniffedFormat::high(
            "docbook",
            "root element with the DocBook namespace",
        )),
        "book" | "chapter" | "refentry" if has_declaration => Some(SniffedFormat::medium(
            "docbook",
            "XML root element of DocBook",
        )),
        "article" if has_declaration => {
            Some(SniffedFormat::medium("docbook", "XML article element"))
        }
        "html" => Some(SniffedFormat::high("html", "root element html")),
        _ if is_html_element(&local.to_ascii_lowercase()) => {
            Some(SniffedFormat::medium("html", "leading HTML element"))
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Line signatures

fn is_bibtex_type(name: &str) -> bool {
    weavon_ast::is_name!(
        name,
        "article"
            | "book"
            | "booklet"
            | "conference"
            | "inbook"
            | "incollection"
            | "inproceedings"
            | "manual"
            | "mastersthesis"
            | "misc"
            | "online"
            | "phdthesis"
            | "proceedings"
            | "report"
            | "techreport"
            | "thesis"
            | "unpublished"
            | "string"
            | "preamble"
            | "comment"
    )
}

/// Returns `true` for a BibTeX entry start such as `@article{key,`.
fn is_bibtex_entry(line: &str) -> bool {
    let Some(rest) = line.strip_prefix('@') else {
        return false;
    };
    let end = rest
        .find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(rest.len());
    let (kind, after) = rest.split_at(end);
    is_bibtex_type(&kind.to_ascii_lowercase()) && after.trim_start().starts_with(['{', '('])
}

/// Returns `true` for an Org keyword line such as `#+TITLE: x`.
fn is_org_keyword(line: &str) -> bool {
    let Some(rest) = line.strip_prefix("#+") else {
        return false;
    };
    let upper = rest.to_ascii_uppercase();
    [
        "TITLE:",
        "AUTHOR:",
        "OPTIONS:",
        "DATE:",
        "BEGIN_SRC",
        "STARTUP:",
    ]
    .iter()
    .any(|keyword| upper.starts_with(keyword))
}

/// Returns `true` for a line of one repeated punctuation character, at least
/// three long, as under an RST or setext heading.
fn is_underline(line: &str, chars: &[char]) -> bool {
    let line = line.trim_end();
    let mut iter = line.chars();
    let Some(first) = iter.next() else {
        return false;
    };
    chars.contains(&first) && line.len() >= 3 && iter.all(|c| c == first)
}

/// Returns `true` for an RST explicit markup line such as `.. note::` or
/// `.. _label:`.
fn is_rst_directive(line: &str) -> bool {
    let Some(rest) = line.strip_prefix(".. ") else {
        return false;
    };
    rest.starts_with('_')
        || rest.starts_with('[')
        || rest.starts_with('|')
        || rest
            .split_once("::")
            .is_some_and(|(head, _)| head.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
}

/// Returns `true` for a MediaWiki heading such as `== Title ==`.
fn is_wiki_heading(line: &str) -> bool {
    let line = line.trim_end();
    let level = line.chars().take_while(|c| *c == '=').count();
    (2..=6).contains(&level)
        && line.len() > 2 * level
        && line.ends_with(&"=".repeat(level))
        && line.get(level..).is_some_and(|s| s.starts_with(' '))
}

fn sniff_lines(text: &str) -> Option<SniffedFormat> {
    let lines: Vec<&str> = text.lines().take(MAX_LINES).collect();
    let any = |test: &dyn Fn(&str) -> bool| lines.iter().any(|line| test(line));

    if any(&|line| line.starts_with("\\documentclass")) {
        return Some(SniffedFormat::high("latex", "\\documentclass"));
    }
    if any(&|line| {
        line.starts_with("\\begin{document}")
            || line.starts_with("\\usepackage")
            || line.starts_with("\\section{")
            || line.starts_with("\\chapter{")
    }) {
        return Some(SniffedFormat::medium(
            "latex",
            "LaTeX command at a line start",
        ));
    }
    let first_entry = lines
        .iter()
        .find(|line| !line.trim().is_empty() && !line.starts_with('%'));
    if first_entry.is_some_and(|line| is_bibtex_entry(line)) {
        return Some(SniffedFormat::high("bibtex", "BibTeX entry"));
    }
    if any(&is_org_keyword) {
        return Some(SniffedFormat::high("org", "Org keyword line"));
    }
    if any(&|line| line.trim() == ":PROPERTIES:") && any(&|line| line.starts_with("* ")) {
        return Some(SniffedFormat::medium(
            "org",
            "Org heading with a property drawer",
        ));
    }
    let roff = |line: &str| line.starts_with(".\\\"") || line.starts_with("'\\\"");
    let man_line = lines.iter().find(|line| !roff(line) && !line.is_empty());
    if man_line.is_some_and(|line| line.starts_with(".TH ")) {
        return Some(SniffedFormat::high("man", ".TH macro"));
    }
    if man_line.is_some_and(|line| line.starts_with(".SH ")) {
        return Some(SniffedFormat::medium("man", ".SH macro"));
    }
    if any(&|line| {
        ["#set ", "#show ", "#import ", "#let "]
            .iter()
            .any(|keyword| line.starts_with(keyword))
    }) {
        return Some(SniffedFormat::medium("typst", "Typst code line"));
    }
    if any(&is_rst_directive) {
        let underline = lines.windows(2).any(|pair| {
            !pair[0].trim().is_empty() && is_underline(pair[1], &['=', '-', '~', '^', '*'])
        });
        return Some(if underline {
            SniffedFormat::high("rst", "RST directive and heading underline")
        } else {
            SniffedFormat::medium("rst", "RST directive")
        });
    }
    if any(&is_wiki_heading) && (text.contains("[[") || text.contains("'''")) {
        return Some(SniffedFormat::medium(
            "mediawiki",
            "MediaWiki heading and markup",
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Makes a ZIP archive with stored entries. With `descriptor`, each local
    /// header has the data descriptor flag and no size, so only the central
    /// directory gives the names.
    fn zip(entries: &[(&str, &[u8])], descriptor: bool) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, data) in entries {
            let offset = out.len() as u32;
            let flags: u16 = if descriptor { 0x0008 } else { 0 };
            let size = if descriptor { 0 } else { data.len() as u32 };
            out.extend_from_slice(b"PK\x03\x04");
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&flags.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // stored
            out.extend_from_slice(&[0; 8]); // time, date, crc
            out.extend_from_slice(&size.to_le_bytes());
            out.extend_from_slice(&size.to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(data);
            central.extend_from_slice(b"PK\x01\x02");
            central.extend_from_slice(&[20, 0, 20, 0]);
            central.extend_from_slice(&flags.to_le_bytes());
            central.extend_from_slice(&[0; 14]); // method, time, date, crc, sizes...
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(name.len() as u16).to_le_bytes());
            central.extend_from_slice(&[0; 12]); // extra, comment, disk, attributes
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name.as_bytes());
        }
        let central_offset = out.len() as u32;
        let central_size = central.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(b"PK\x05\x06");
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&central_size.to_le_bytes());
        out.extend_from_slice(&central_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    fn format_of(bytes: &[u8]) -> &'static str {
        sniff_format(bytes).format
    }

    fn check(text: &str, format: &str, confidence: SniffConfidence) {
        let found = sniff_format(text.as_bytes());
        assert_eq!(
            (found.format, found.confidence),
            (format, confidence),
            "{text:?}"
        );
        assert!(!found.reason.is_empty());
    }

    #[test]
    fn the_test_archive_has_the_central_directory_layout() {
        // A central directory header has 46 bytes before its name.
        let archive = zip(&[("a", b"x")], false);
        let central = archive
            .windows(4)
            .position(|window| window == b"PK\x01\x02")
            .unwrap();
        assert_eq!(&archive[central + 46..central + 47], b"a");
        assert_eq!(read_u16(&archive, central + 28), Some(1));
        assert_eq!(read_u32(&archive, central + 42), Some(0));
    }

    #[test]
    fn identifies_office_archives_by_entry_names() {
        let xml: &[u8] = b"<x/>";
        for (entry, format) in [
            ("word/document.xml", "docx"),
            ("ppt/presentation.xml", "pptx"),
            ("xl/workbook.xml", "xlsx"),
        ] {
            for descriptor in [false, true] {
                let archive = zip(
                    &[
                        ("[Content_Types].xml", xml),
                        ("_rels/.rels", xml),
                        (entry, xml),
                    ],
                    descriptor,
                );
                let found = sniff_format(&archive);
                assert_eq!(found.format, format, "{entry} {descriptor}");
                assert_eq!(found.confidence, SniffConfidence::High);
            }
        }
    }

    #[test]
    fn identifies_epub_and_odt_archives() {
        let epub = zip(
            &[
                ("mimetype", b"application/epub+zip"),
                ("META-INF/container.xml", b"<container/>"),
            ],
            false,
        );
        assert_eq!(
            sniff_format(&epub).reason,
            "ZIP mimetype application/epub+zip"
        );
        assert_eq!(format_of(&epub), "epub");
        let epub_without_mimetype = zip(&[("META-INF/container.xml", b"<container/>")], true);
        assert_eq!(format_of(&epub_without_mimetype), "epub");
        let odt = zip(
            &[
                ("mimetype", b"application/vnd.oasis.opendocument.text"),
                ("content.xml", b"<office:document-content/>"),
                ("META-INF/manifest.xml", b"<manifest/>"),
            ],
            false,
        );
        assert_eq!(format_of(&odt), "odt");
        let ods = zip(
            &[(
                "mimetype",
                b"application/vnd.oasis.opendocument.spreadsheet",
            )],
            false,
        );
        assert_eq!(sniff_format(&ods).confidence, SniffConfidence::Fallback);
    }

    #[test]
    fn identifies_pdf_only_at_byte_zero() {
        let found = sniff_format(b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n1 0 obj\n");
        assert_eq!(found, SniffedFormat::high("pdf", "starts with %PDF-"));
        for text in [
            &b"Explain %PDF-1.7\n"[..],
            b"The header is `%PDF-1.7`.\n",
            b"  %PDF-1.7\n",
            b"\xEF\xBB\xBF%PDF-1.7\n",
            b"%PDF",
        ] {
            assert_ne!(sniff_format(text).format, "pdf", "{text:?}");
        }
    }

    #[test]
    fn an_empty_or_broken_archive_falls_back() {
        let empty = zip(&[], false);
        assert!(empty.starts_with(b"PK\x05\x06"));
        let found = sniff_format(&empty);
        assert_eq!(found, SniffedFormat::fallback("empty ZIP archive"));
        let truncated = &zip(&[("word/document.xml", b"<x/>")], false)[..20];
        assert_eq!(
            sniff_format(truncated).confidence,
            SniffConfidence::Fallback
        );
        assert_eq!(
            sniff_format(b"PK\x03\x04").confidence,
            SniffConfidence::Fallback
        );
    }

    #[test]
    fn identifies_rtf() {
        check("{\\rtf1\\ansi hello}", "rtf", SniffConfidence::High);
    }

    #[test]
    fn identifies_json_formats() {
        check(
            "\u{feff}  {\"pandoc-api-version\":[1,23,1],\"meta\":{},\"blocks\":[]}",
            "json",
            SniffConfidence::High,
        );
        check(
            "{\"blocks\":[],\"meta\":{}}",
            "json",
            SniffConfidence::Medium,
        );
        check(
            "{\n \"cells\": [],\n \"metadata\": {},\n \"nbformat\": 4\n}",
            "ipynb",
            SniffConfidence::High,
        );
        check(
            "[\n  {\"id\": \"doe2020\", \"type\": \"book\", \"title\": \"T\"}\n]",
            "csljson",
            SniffConfidence::High,
        );
        // A Markdown link at the start is not JSON.
        check(
            "[a link](http://x.org) with \"id\" and \"type\"",
            "markdown",
            SniffConfidence::Fallback,
        );
        check("{\"other\": 1}", "markdown", SniffConfidence::Fallback);
    }

    #[test]
    fn identifies_html() {
        check(
            "<!DOCTYPE html>\n<html><body>x</body></html>",
            "html",
            SniffConfidence::High,
        );
        check("<html lang=\"en\">", "html", SniffConfidence::High);
        for start in [
            "<head>",
            "<body>",
            "<div class=\"x\">",
            "<p>x</p>",
            "<article>",
            "<main>",
            "<table>",
            "<h1>T</h1>",
            "<H3>T</H3>",
            "<!-- c -->\n<section>",
        ] {
            check(start, "html", SniffConfidence::Medium);
        }
    }

    #[test]
    fn identifies_xml_formats() {
        check(
            r#"<!DOCTYPE opml [<!ELEMENT opml ANY>]><opml version="2.0"/>"#,
            "opml",
            SniffConfidence::High,
        );
        check(
            r#"<!DOCTYPE TEI SYSTEM "local>a.dtd"><TEI/>"#,
            "tei",
            SniffConfidence::High,
        );
        check(
            "<?xml version=\"1.0\"?>\n<book xmlns=\"http://docbook.org/ns/docbook\" version=\"5.0\">",
            "docbook",
            SniffConfidence::High,
        );
        check(
            "<?xml version=\"1.0\"?>\n<!DOCTYPE article PUBLIC \"-//OASIS//DTD DocBook XML V4.5//EN\" \"x\">\n<article>",
            "docbook",
            SniffConfidence::High,
        );
        check(
            "<?xml version=\"1.0\"?>\n<chapter>",
            "docbook",
            SniffConfidence::Medium,
        );
        check(
            "<?xml version=\"1.0\"?>\n<!DOCTYPE article PUBLIC \"-//NLM//DTD JATS (Z39.96) Journal Archiving and Interchange DTD v1.2 20190208//EN\" \"JATS-archivearticle1.dtd\">\n<article>",
            "jats",
            SniffConfidence::High,
        );
        check(
            "<article dtd-version=\"1.2\" article-type=\"research-article\"><front><article-meta>",
            "jats",
            SniffConfidence::High,
        );
        check(
            "<?xml version=\"1.0\"?>\n<TEI xmlns=\"http://www.tei-c.org/ns/1.0\">",
            "tei",
            SniffConfidence::High,
        );
        check(
            "<?xml version=\"1.0\"?>\n<opml version=\"2.0\">",
            "opml",
            SniffConfidence::High,
        );
        check(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<FictionBook xmlns=\"http://www.gribuser.ru/xml/fictionbook/2.0\">",
            "fb2",
            SniffConfidence::High,
        );
        check(
            "<?xml version=\"1.0\"?>\n<Pandoc api-version=\"1,23\">",
            "xml",
            SniffConfidence::High,
        );
        check(
            "<?xml version=\"1.0\"?>\n<unknown/>",
            "markdown",
            SniffConfidence::Fallback,
        );
    }

    #[test]
    fn ignores_internal_dtd_subset_when_checking_doctype_keywords() {
        check(
            "<?xml version=\"1.0\"?>\n<!DOCTYPE article [\n  <!ENTITY journal \"JATS\">\n]>\n<article xmlns=\"http://docbook.org/ns/docbook\"><title>T</title></article>",
            "docbook",
            SniffConfidence::High,
        );
        check(
            "<?xml version=\"1.0\"?>\n<!DOCTYPE article PUBLIC \"-//NLM//DTD [JATS]//EN\" \"x.dtd\" [<!ENTITY note \"docbook\">]>\n<article/>",
            "jats",
            SniffConfidence::High,
        );
    }

    #[test]
    fn identifies_latex() {
        check(
            "% comment\n\\documentclass{article}\n",
            "latex",
            SniffConfidence::High,
        );
        check(
            "\\begin{document}\nx\n\\end{document}",
            "latex",
            SniffConfidence::Medium,
        );
        check("\\usepackage{amsmath}\n", "latex", SniffConfidence::Medium);
        check("\\section{Intro}\nText.", "latex", SniffConfidence::Medium);
    }

    #[test]
    fn identifies_org() {
        check(
            "#+TITLE: Notes\n\n* Heading\n",
            "org",
            SniffConfidence::High,
        );
        check("#+author: me\n", "org", SniffConfidence::High);
        check("#+OPTIONS: toc:nil\n", "org", SniffConfidence::High);
        check(
            "* Heading\n:PROPERTIES:\n:ID: x\n:END:\nText\n",
            "org",
            SniffConfidence::Medium,
        );
        // A Markdown list item is not an Org heading.
        check("* item\n* item\n", "markdown", SniffConfidence::Fallback);
    }

    #[test]
    fn identifies_bibtex() {
        for start in [
            "@article{doe2020,",
            "@Book{x,",
            "@inproceedings {y,",
            "@misc(z,",
        ] {
            check(
                &format!("{start}\n  title = {{T}}\n}}\n"),
                "bibtex",
                SniffConfidence::High,
            );
        }
        check("@someone said hi", "markdown", SniffConfidence::Fallback);
    }

    #[test]
    fn identifies_typst() {
        check(
            "#set page(width: 10cm)\n= Title\n",
            "typst",
            SniffConfidence::Medium,
        );
        check("#import \"x.typ\": *\n", "typst", SniffConfidence::Medium);
        check("#let x = 1\n", "typst", SniffConfidence::Medium);
        check(
            "#show heading: set text(red)\n",
            "typst",
            SniffConfidence::Medium,
        );
        check("# set things\n", "markdown", SniffConfidence::Fallback);
    }

    #[test]
    fn identifies_rst() {
        check(
            "Title\n=====\n\n.. note::\n\n   Text.\n",
            "rst",
            SniffConfidence::High,
        );
        check(".. _label:\n\nText\n", "rst", SniffConfidence::Medium);
        // A setext heading alone is Markdown.
        check(
            "Title\n=====\n\nText\n",
            "markdown",
            SniffConfidence::Fallback,
        );
    }

    #[test]
    fn identifies_man() {
        check(
            ".\\\" comment\n.TH LS 1\n.SH NAME\n",
            "man",
            SniffConfidence::High,
        );
        check(".SH NAME\nls\n", "man", SniffConfidence::Medium);
    }

    #[test]
    fn identifies_mediawiki() {
        check(
            "== Section ==\nSee [[Other page]] and '''bold'''.\n",
            "mediawiki",
            SniffConfidence::Medium,
        );
        check(
            "== Section ==\nplain\n",
            "markdown",
            SniffConfidence::Fallback,
        );
    }

    #[test]
    fn identifies_text_in_utf16_and_utf32() {
        let html = "<!DOCTYPE html><p>hi</p>";
        let json = "{\"pandoc-api-version\":[1,23,1],\"meta\":{},\"blocks\":[]}";
        let utf16 = |mark: &[u8], text: &str, unit: fn(u16) -> [u8; 2]| {
            let mut bytes = mark.to_vec();
            text.encode_utf16()
                .for_each(|code_unit| bytes.extend_from_slice(&unit(code_unit)));
            bytes
        };
        let utf32 = |mark: &[u8], text: &str, unit: fn(u32) -> [u8; 4]| {
            let mut bytes = mark.to_vec();
            text.chars()
                .for_each(|c| bytes.extend_from_slice(&unit(u32::from(c))));
            bytes
        };
        let mut cut = html.to_owned();
        cut.extend(std::iter::repeat_n(' ', TEXT_PREFIX / 2 - 2 - html.len()));
        cut.push('\u{1f600}');
        for (bytes, format) in [
            (utf16(b"", html, u16::to_le_bytes), "html"),
            (utf16(b"\xFE\xFF", html, u16::to_be_bytes), "html"),
            (utf16(b"\xFF\xFE", &cut, u16::to_le_bytes), "html"),
            (utf32(b"\x00\x00\xFE\xFF", json, u32::to_be_bytes), "json"),
            (utf32(b"\xFF\xFE\x00\x00", html, u32::to_le_bytes), "html"),
        ] {
            assert_eq!(format_of(&bytes), format, "{:?}", bytes.get(..8));
        }
    }

    #[test]
    fn identifies_long_text_that_the_prefix_cuts_inside_a_character() {
        let html = "<!DOCTYPE html><p>hi</p>";
        let json = "{\"pandoc-api-version\":[1,23,1],\"meta\":{},\"blocks\":[]}";
        let cut = |text: &str, len: usize, last: char| {
            let mut padded = text.to_owned();
            padded.extend(std::iter::repeat_n(' ', len - text.len()));
            padded.push(last);
            padded
        };
        let utf16 = |text: String, unit: fn(u16) -> [u8; 2]| -> Vec<u8> {
            text.encode_utf16().flat_map(unit).collect()
        };
        let units = TEXT_PREFIX / 2 - 1;
        for (bytes, format) in [
            (
                cut(&format!("\u{a0}{html}"), TEXT_PREFIX - 1, '\u{e9}').into_bytes(),
                "html",
            ),
            (
                utf16(cut(html, units, '\u{1f600}'), u16::to_le_bytes),
                "html",
            ),
            (
                utf16(cut(json, units, '\u{1f600}'), u16::to_be_bytes),
                "json",
            ),
        ] {
            assert_eq!(format_of(&bytes), format, "{:?}", bytes.get(..8));
        }
    }

    #[test]
    fn falls_back_to_markdown() {
        check(
            "# Title\n\nSome *text*.\n",
            "markdown",
            SniffConfidence::Fallback,
        );
        check("", "markdown", SniffConfidence::Fallback);
        assert_eq!(format_of(&[0xff, 0xfe, 0x00]), "markdown");
    }

    #[test]
    fn binary_input_detection_matches_pandoc_signatures() {
        for bytes in [
            b"PK\x03\x04".as_slice(),
            b"PK\x03\x04\x14\x00\x08\x08\xff".as_slice(),
            b"%PDF-".as_slice(),
            b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n".as_slice(),
            b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1".as_slice(),
            b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1\x00\x00".as_slice(),
            b"AT&TFORM\x00\x00\x00\x10DJVU".as_slice(),
            b"AT&TFORM1234DJVM".as_slice(),
            b"AT&TFORM1234DJV".as_slice(),
        ] {
            assert!(is_binary_input(bytes), "expected binary: {bytes:?}");
        }

        for bytes in [
            b"".as_slice(),
            b"PK\x03".as_slice(),
            b"PK\x05\x06\xff".as_slice(),
            b"PK\x07\x08\xff".as_slice(),
            b"%PDF".as_slice(),
            b" %PDF-1.4".as_slice(),
            b"\xD0\xCF\x11\xE0\xA1\xB1\x1A".as_slice(),
            b"AT&TFORM1234DJ".as_slice(),
            b"AT&TFORM1234PM44".as_slice(),
            b"\xEF\xBB\xBFPK\x03\x04\xff".as_slice(),
            b"\xEF\xBB\xBF%PDF-\xff".as_slice(),
            b"\x89PNG\r\n\x1A\n\xff".as_slice(),
            b"\x1F\x8B\x08\x00\xff".as_slice(),
            b"hello\x00world".as_slice(),
            b"caf\xE9\n".as_slice(),
            b"\xFF\xFEh\x00i\x00".as_slice(),
            b"\xFE\xFF\x00h\x00i".as_slice(),
        ] {
            assert!(!is_binary_input(bytes), "expected non-binary: {bytes:?}");
        }
    }

    #[test]
    fn input_not_text_error_formats_file_and_stdin() {
        let file_err = input_not_text_error("b.docx");
        assert_eq!(file_err, Error::InputNotText("file 'b.docx'".into()));
        assert_eq!(file_err.exit_code(), 95);

        let stdin_err = input_not_text_error("");
        assert_eq!(stdin_err, Error::InputNotText("stdin".into()));
        assert_eq!(stdin_err.exit_code(), 95);
    }
}
