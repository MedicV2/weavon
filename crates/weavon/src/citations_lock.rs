//! Citation lockfiles for persistent identifiers (ADR 34 item 10).
//!
//! A citation key with the prefix `doi:`, `arxiv:`, `pmid:` or `isbn:`
//! names a published work, for example `@doi:10.1000/xyz`. The resolver
//! puts a CSL reference for each such key into the `references` metadata,
//! so `--citeproc` formats the citation with no bibliography file.
//!
//! [`ResolveCitationsMode`] selects the resolver:
//!
//! | Mode       | Lockfile        | Network                          |
//! |------------|-----------------|----------------------------------|
//! | `off`      | not read        | not used                         |
//! | `lockfile` | read            | not used; a missing key is an error |
//! | `update`   | read and written | fetches only the missing keys   |
//!
//! The lockfile (`weavon-citations.lock.json` by default) holds sorted,
//! normalized CSL JSON, so the same references give the same bytes. All
//! file and network access goes through the [`Host`](weavon_core::Host) of
//! the context: a sandboxed host or a host with no network makes no request.

use weavon_core::shared::IntoText;
mod fetch;

use std::collections::{BTreeMap, HashSet};
use std::io::ErrorKind;

use weavon_ast::SortCold as _;
use weavon_ast::json::{JsonKind, JsonValue, parse_value};
use weavon_ast::walk::{Visitor, query};
use weavon_ast::{Inline, MetaValue, Pandoc};
use weavon_core::{ByteSpan, Context, Diagnostic, Error, FileId, Result};

use fetch::fetch_entry;

/// The default path of the lockfile.
pub const DEFAULT_LOCKFILE: &str = "weavon-citations.lock.json";

/// The version of the lockfile format.
pub const LOCKFILE_VERSION: u32 = 1;

/// The largest lockfile that the resolver reads, in bytes.
const MAX_LOCKFILE: usize = 64 << 20;

/// The largest nesting depth of the JSON that the resolver reads.
const MAX_JSON_DEPTH: usize = 64;

/// The largest reply of one request that the resolver reads, in bytes.
const MAX_FETCH_BYTES: usize = 8 << 20;

/// The largest DOI suffix, in bytes.
const MAX_DOI_SUFFIX: usize = 256;

/// The largest arXiv identifier, in bytes.
const MAX_ARXIV_ID: usize = 64;

/// The schemes of the persistent identifiers.
const SCHEMES: &[&str] = &["doi", "arxiv", "pmid", "isbn"];

/// The resolver of `--resolve-citations`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ResolveCitationsMode {
    /// No resolver: no file and no network access.
    #[default]
    Off,
    /// Reads the lockfile only. A key that is not in it is an error.
    Lockfile,
    /// Reads the lockfile, fetches the missing keys and writes the lockfile.
    Update,
}

impl ResolveCitationsMode {
    /// Reads `off`, `lockfile` or `update`.
    pub fn parse(value: &str) -> Option<Self> {
        weavon_ast::match_name! { value,
            "off" => Some(Self::Off),
            "lockfile" => Some(Self::Lockfile),
            "update" => Some(Self::Update),
            _ => None,
        }
    }

    /// Returns the name of the mode: `off`, `lockfile` or `update`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Lockfile => "lockfile",
            Self::Update => "update",
        }
    }
}

/// The settings of [`resolve_document_citations`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CitationLockOptions {
    /// The resolver.
    pub mode: ResolveCitationsMode,
    /// The path of the lockfile.
    pub lockfile_path: String,
}

impl Default for CitationLockOptions {
    fn default() -> Self {
        CitationLockOptions {
            mode: ResolveCitationsMode::Off,
            lockfile_path: DEFAULT_LOCKFILE.to_owned(),
        }
    }
}

/// One work in the lockfile: a normalized CSL JSON record.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LockEntry {
    /// The normalized key, for example `doi:10.1000/xyz`.
    pub id: String,
    /// The CSL type, for example `article-journal` or `book`.
    pub entry_type: String,
    /// The title.
    pub title: String,
    /// The authors as (family name, given name).
    pub authors: Vec<(String, String)>,
    /// The year of publication.
    pub year: Option<i32>,
    /// The journal, the book or the proceedings that holds the work.
    pub container_title: Option<String>,
    /// The volume.
    pub volume: Option<String>,
    /// The issue.
    pub issue: Option<String>,
    /// The page range.
    pub page: Option<String>,
    /// The DOI, without `https://doi.org/`.
    pub doi: Option<String>,
    /// The URL.
    pub url: Option<String>,
    /// The arXiv identifier.
    pub arxiv: Option<String>,
    /// The PubMed identifier.
    pub pmid: Option<String>,
    /// The ISBN.
    pub isbn: Option<String>,
}

/// The lockfile: the entries by normalized key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CitationLockfile {
    /// The format version, [`LOCKFILE_VERSION`].
    pub version: u32,
    /// The entries by normalized key.
    pub entries: BTreeMap<String, LockEntry>,
}

impl Default for CitationLockfile {
    fn default() -> Self {
        CitationLockfile {
            version: LOCKFILE_VERSION,
            entries: BTreeMap::new(),
        }
    }
}

/// The counts of [`resolve_document_citations`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CitationResolveStats {
    /// The distinct persistent-identifier keys in the document.
    pub keys: usize,
    /// The keys that the lockfile had.
    pub locked: usize,
    /// The keys that the resolver fetched.
    pub fetched: usize,
    /// The references that the resolver added to the metadata.
    pub injected: usize,
}

/// Returns the scheme and the normalized identifier of a citation key, or
/// `None` for a key that is not a persistent identifier.
///
/// The prefix is case-insensitive. A DOI and an arXiv identifier become
/// lowercase. An ISBN loses its hyphens and spaces. A DOI must have the
/// form `10.NNNN/suffix` and an arXiv identifier the form `2101.00001`,
/// `2101.00001v2` or `hep-th/9901001`, so an identifier cannot change the
/// path of a request URL.
///
/// ```
/// use weavon::citations_lock::parse_persistent_id;
/// assert_eq!(
///     parse_persistent_id("DOI:10.1000/XYZ"),
///     Some(("doi", "10.1000/xyz".to_owned()))
/// );
/// assert_eq!(parse_persistent_id("smith2020"), None);
/// ```
pub fn parse_persistent_id(cite_id: &str) -> Option<(&'static str, String)> {
    let (prefix, rest) = cite_id.split_once(':')?;
    let scheme = SCHEMES
        .iter()
        .find(|scheme| scheme.eq_ignore_ascii_case(prefix))?;
    let rest = rest.trim();
    let id = weavon_ast::match_name! { *scheme,
        "doi" => {
            let lower = rest.to_lowercase();
            let lower = ["https://doi.org/", "http://doi.org/", "https://dx.doi.org/"]
                .iter()
                .find_map(|prefix| lower.strip_prefix(prefix))
                .map_or(lower.clone(), str::to_owned);
            is_valid_doi(&lower).then_some(lower)?
        },
        "arxiv" => {
            let lower = rest.to_lowercase();
            is_valid_arxiv(&lower).then_some(lower)?
        },
        "pmid" => {
            let valid =
                !rest.is_empty() && rest.len() <= 12 && rest.bytes().all(|b| b.is_ascii_digit());
            valid.then(|| rest.to_owned())?
        },
        _ => {
            let digits: String = rest
                .chars()
                .filter(|c| !matches!(c, '-' | ' '))
                .map(|c| c.to_ascii_uppercase())
                .collect();
            let bytes = digits.as_bytes();
            let valid = match bytes.len() {
                10 => {
                    bytes[..9].iter().all(u8::is_ascii_digit)
                        && (bytes[9].is_ascii_digit() || bytes[9] == b'X')
                }
                13 => bytes.iter().all(u8::is_ascii_digit),
                _ => false,
            };
            valid.then_some(digits)?
        }
    };
    Some((scheme, id))
}

/// Returns `true` for a lowercase DOI `10.NNNN[.NNNN]/suffix`: a
/// registrant code of 4 to 9 digits, and a suffix of at most 256 bytes
/// with no white space, control character, `?`, `#`, `&`, `\`, `..` or
/// empty, `.` or `..` part between slashes.
fn is_valid_doi(doi: &str) -> bool {
    let Some((prefix, suffix)) = doi.split_once('/') else {
        return false;
    };
    let Some(registrant) = prefix.strip_prefix("10.") else {
        return false;
    };
    let mut parts = registrant.split('.');
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let first_ok = parts
        .next()
        .is_some_and(|first| (4..=9).contains(&first.len()) && digits(first));
    first_ok
        && parts.all(digits)
        && !suffix.is_empty()
        && suffix.len() <= MAX_DOI_SUFFIX
        && !suffix.contains("..")
        && !suffix
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '?' | '#' | '&' | '\\'))
        && suffix
            .split('/')
            .all(|part| !weavon_ast::is_name!(part, "" | "." | ".."))
}

/// Returns `true` for a lowercase arXiv identifier of at most 64 bytes: the
/// new form `YYMM.NNNN` or `YYMM.NNNNN`, or the old form
/// `archive[.subject]/YYMMNNN`, each with an optional version `vN`.
fn is_valid_arxiv(id: &str) -> bool {
    let all_digits = |text: &str| text.bytes().all(|b| b.is_ascii_digit());
    if id.len() > MAX_ARXIV_ID {
        return false;
    }
    let id = match id.rsplit_once('v') {
        Some((base, version))
            if !version.is_empty() && all_digits(version) && !base.ends_with('/') =>
        {
            base
        }
        _ => id,
    };
    if let Some((archive, number)) = id.split_once('/') {
        let name = |part: &str| {
            !part.is_empty()
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
        };
        let archive_ok = match archive.split_once('.') {
            Some((archive, subject)) => name(archive) && name(subject),
            None => name(archive),
        };
        return archive_ok && number.len() == 7 && all_digits(number);
    }
    match id.split_once('.') {
        Some((month, number)) => {
            month.len() == 4
                && all_digits(month)
                && (4..=5).contains(&number.len())
                && all_digits(number)
        }
        None => false,
    }
}

/// Returns `true` for an `http://` or `https://` URL with no white space
/// and no control character.
fn is_valid_url(url: &str) -> bool {
    let lower = url.get(..8).unwrap_or(url).to_ascii_lowercase();
    (lower.starts_with("http://") || lower.starts_with("https://"))
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// Returns the normalized lockfile key of a citation key.
fn lock_key(cite_id: &str) -> Option<String> {
    parse_persistent_id(cite_id).map(|(scheme, id)| weavon_ast::join_text!(scheme, ":", id))
}

// ---------------------------------------------------------------------------
// JSON

/// Appends a JSON string literal.
fn json_string(out: &mut String, text: &str) {
    crate::util::push_json_str(out, text);
}

impl LockEntry {
    /// The CSL JSON fields of the entry, in sorted key order. Each value is
    /// JSON text.
    fn fields(&self) -> Vec<(&'static str, String)> {
        let mut fields = Vec::new();
        let text = |value: &str| {
            let mut out = String::new();
            json_string(&mut out, value);
            out
        };
        fields.push(("id", text(&self.id)));
        fields.push(("type", text(&self.entry_type)));
        if !self.title.is_empty() {
            fields.push(("title", text(&self.title)));
        }
        if !self.authors.is_empty() {
            let names: Vec<String> = self
                .authors
                .iter()
                .map(|(family, given)| {
                    let mut out = String::from("{\"family\": ");
                    json_string(&mut out, family);
                    if !given.is_empty() {
                        out.push_str(", \"given\": ");
                        json_string(&mut out, given);
                    }
                    out.push('}');
                    out
                })
                .collect();
            fields.push(("author", weavon_ast::join_text!("[", names.join(", "), "]")));
        }
        if let Some(year) = self.year {
            fields.push(("issued", format!("{{\"date-parts\": [[{}]]}}", year)));
        }
        for (key, value) in [
            ("container-title", &self.container_title),
            ("volume", &self.volume),
            ("issue", &self.issue),
            ("page", &self.page),
            ("DOI", &self.doi),
            ("URL", &self.url),
            ("arxiv", &self.arxiv),
            ("PMID", &self.pmid),
            ("ISBN", &self.isbn),
        ] {
            if let Some(value) = value.as_deref().filter(|value| !value.is_empty()) {
                fields.push((key, text(value)));
            }
        }
        fields.sort_cold_by_key(|&(k, _)| k);
        fields
    }

    /// Reads an entry from a CSL JSON object. `key` is the lockfile key.
    fn from_csl(key: &str, value: JsonValue<'_>) -> LockEntry {
        let text = |name: &str| value.lookup(name).and_then(|v| scalar_text(&v));
        let mut authors = Vec::new();
        if let Some(list) = value.lookup("author") {
            for name in list.items() {
                let family = name.lookup("family").and_then(|v| scalar_text(&v));
                let given = name.lookup("given").and_then(|v| scalar_text(&v));
                let literal = name.lookup("literal").and_then(|v| scalar_text(&v));
                match (family, literal) {
                    (Some(family), _) => authors.push((family, given.unwrap_or_default())),
                    (None, Some(literal)) => authors.push((literal, String::new())),
                    (None, None) => {}
                }
            }
        }
        let year = value
            .lookup("issued")
            .and_then(|issued| csl_year(&issued))
            .or_else(|| text("year").and_then(|y| first_year(&y)));
        LockEntry {
            id: key.to_owned(),
            entry_type: text("type").unwrap_or_else(|| "article".to_owned()),
            title: text("title").unwrap_or_default(),
            authors,
            year,
            container_title: text("container-title"),
            volume: text("volume"),
            issue: text("issue"),
            page: text("page"),
            doi: text("DOI").map(|doi| doi.to_lowercase()),
            url: text("URL").filter(|url| is_valid_url(url)),
            arxiv: text("arxiv")
                .map(|id| id.to_lowercase())
                .filter(|id| is_valid_arxiv(id)),
            pmid: text("PMID"),
            isbn: text("ISBN"),
        }
    }

    /// Returns the CSL reference as document metadata. `cite_id` is the
    /// key as the document writes it.
    fn to_meta(&self, cite_id: &str) -> MetaValue {
        let tf = weavon_core::shared::text_from;
        let mut map = BTreeMap::new();
        let string = |text: &str| MetaValue::MetaString(tf(text));
        map.insert(tf("id"), string(cite_id));
        map.insert(tf("type"), string(&self.entry_type));
        if !self.title.is_empty() {
            map.insert(tf("title"), string(&self.title));
        }
        if !self.authors.is_empty() {
            let names = self
                .authors
                .iter()
                .map(|(family, given)| {
                    let mut name = BTreeMap::new();
                    name.insert(tf("family"), string(family));
                    if !given.is_empty() {
                        name.insert(tf("given"), string(given));
                    }
                    MetaValue::MetaMap(name)
                })
                .collect();
            map.insert(tf("author"), MetaValue::MetaList(names));
        }
        if let Some(year) = self.year {
            let mut issued = BTreeMap::new();
            issued.insert(
                tf("date-parts"),
                MetaValue::MetaList(vec![MetaValue::MetaList(vec![string(&year.to_string())])]),
            );
            map.insert(tf("issued"), MetaValue::MetaMap(issued));
        }
        let url = self
            .url
            .clone()
            .filter(|url| is_valid_url(url))
            .or_else(|| {
                self.arxiv
                    .as_ref()
                    .filter(|id| is_valid_arxiv(id))
                    .map(|id| format!("https://arxiv.org/abs/{}", id))
            });
        for (key, value) in [
            ("container-title", &self.container_title),
            ("volume", &self.volume),
            ("issue", &self.issue),
            ("page", &self.page),
            ("DOI", &self.doi),
            ("URL", &url),
            ("PMID", &self.pmid),
            ("ISBN", &self.isbn),
        ] {
            if let Some(value) = value.as_deref().filter(|value| !value.is_empty()) {
                map.insert(tf(key), string(value));
            }
        }
        MetaValue::MetaMap(map)
    }
}

/// Returns the text of a string or a number.
fn scalar_text(value: &JsonValue<'_>) -> Option<String> {
    match value.kind() {
        JsonKind::String(text) | JsonKind::Number(text) => {
            let text = collapse_space(text);
            (!text.is_empty()).then_some(text)
        }
        // Crossref gives titles as a list of strings.
        JsonKind::Array => value.items().next().and_then(|item| scalar_text(&item)),
        _ => None,
    }
}

/// Joins each run of white space into one space and trims the ends.
fn collapse_space(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Returns the year of a CSL date: `{"date-parts": [[2020, 1]]}`.
fn csl_year(date: &JsonValue<'_>) -> Option<i32> {
    let parts = date.lookup("date-parts")?;
    let first = parts.items().next()?;
    let year = first.items().next()?;
    scalar_text(&year).and_then(|text| text.parse().ok())
}

/// Returns the first four-digit number of a text, for example in
/// `March 2004` or `2021-01-05T00:00:00Z`.
fn first_year(text: &str) -> Option<i32> {
    let bytes = text.as_bytes();
    (0..bytes.len().saturating_sub(3)).find_map(|start| {
        let window = bytes.get(start..start + 4)?;
        let before = start.checked_sub(1).and_then(|i| bytes.get(i));
        let after = bytes.get(start + 4);
        let digits = window.iter().all(u8::is_ascii_digit);
        let alone =
            !before.is_some_and(u8::is_ascii_digit) && !after.is_some_and(u8::is_ascii_digit);
        if digits && alone {
            std::str::from_utf8(window).ok()?.parse().ok()
        } else {
            None
        }
    })
}

impl CitationLockfile {
    /// Returns the lockfile as JSON with sorted keys and a final new line.
    /// The same entries give the same bytes.
    pub fn to_json(&self) -> String {
        let mut out = String::from("{\n  \"entries\": {\n");
        let count = self.entries.len();
        for (index, (key, entry)) in self.entries.iter().enumerate() {
            out.push_str("    ");
            json_string(&mut out, key);
            out.push_str(": {\n");
            let fields = entry.fields();
            let field_count = fields.len();
            for (field_index, (name, value)) in fields.into_iter().enumerate() {
                out.push_str("      ");
                json_string(&mut out, name);
                out.push_str(": ");
                out.push_str(&value);
                if field_index + 1 < field_count {
                    out.push(',');
                }
                out.push('\n');
            }
            out.push_str("    }");
            if index + 1 < count {
                out.push(',');
            }
            out.push('\n');
        }
        out.push_str("  },\n  \"version\": ");
        crate::util::push_u64(&mut out, u64::from(self.version));
        out.push_str("\n}\n");
        out
    }

    /// Reads a lockfile from JSON text.
    ///
    /// # Errors
    ///
    /// Text that is not JSON, a root that is not an object, an unknown
    /// version and an entry that is not an object give [`Error::Parse`].
    pub fn from_json(text: &str) -> Result<Self> {
        let tape = parse_value(text, MAX_JSON_DEPTH).map_err(|error| {
            Error::Parse(weavon_core::shared::text_owned(weavon_ast::join_text!(
                "the citation lockfile is not JSON: ",
                error
            )))
        })?;
        let root = tape.root();
        if root.kind() != JsonKind::Object {
            return Err(Error::Parse(weavon_core::shared::text_from(
                "the citation lockfile is not a JSON object",
            )));
        }
        let version = match root.lookup("version").map(|v| v.kind()) {
            Some(JsonKind::Number(number)) => number.parse::<u32>().ok(),
            None => Some(LOCKFILE_VERSION),
            _ => None,
        };
        let version = version
            .filter(|version| *version == LOCKFILE_VERSION)
            .ok_or_else(|| {
                Error::Parse(weavon_core::shared::text_owned(weavon_ast::join_text!(
                    "the citation lockfile version is not ",
                    LOCKFILE_VERSION
                )))
            })?;
        let mut entries = BTreeMap::new();
        if let Some(list) = root.lookup("entries") {
            if list.kind() != JsonKind::Object {
                return Err(Error::Parse(weavon_core::shared::text_from(
                    "the lockfile `entries` is not an object",
                )));
            }
            for (key, value) in list.entries() {
                if value.kind() != JsonKind::Object {
                    return Err(Error::Parse(weavon_core::shared::text_owned(
                        weavon_ast::join_text!("the lockfile entry ", key, " is not an object"),
                    )));
                }
                let key = lock_key(key).unwrap_or_else(|| key.to_owned());
                entries.insert(key.clone(), LockEntry::from_csl(&key, value));
            }
        }
        Ok(CitationLockfile { version, entries })
    }
}

// ---------------------------------------------------------------------------
// The document step

/// Collects the citation keys of a document in document order, once each.
fn citation_keys(doc: &Pandoc) -> Vec<String> {
    struct Keys(Vec<String>, HashSet<String>);
    impl Visitor for Keys {
        fn inline(&mut self, inline: &Inline) {
            if let Inline::Cite(b) = inline {
                let (citations, _) = &**b;
                for citation in citations {
                    if self.1.insert(citation.id.to_string()) {
                        self.0.push(citation.id.to_string());
                    }
                }
            }
        }
    }
    let mut keys = Keys(Vec::new(), HashSet::new());
    query(doc, &mut keys);
    keys.0
}

/// Returns the largest lockfile that the resolver reads. The file is
/// at most 64 MiB, or less when the input limit of the context is smaller.
fn lockfile_limit(context: &Context) -> usize {
    MAX_LOCKFILE.min(usize::try_from(context.limits.max_input_size).unwrap_or(usize::MAX))
}

/// Reads the lockfile. A missing file gives an empty lockfile.
fn read_lockfile(path: &str, context: &mut Context) -> Result<Option<CitationLockfile>> {
    let limit = lockfile_limit(context);
    match context.host().read_file_limited(path, limit) {
        Ok(bytes) => {
            let text = String::from_utf8(bytes).map_err(|_| {
                let error =
                    Error::Parse(weavon_core::shared::text_from("the lockfile is not UTF-8"));
                lockfile_error(context, path, &error)
            })?;
            CitationLockfile::from_json(&text)
                .map(Some)
                .map_err(|error| lockfile_error(context, path, &error))
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(weavon_core::error::io_error(path, "openFile", &error)),
    }
}

fn lockfile_error(context: &mut Context, path: &str, error: &Error) -> Error {
    let message = weavon_ast::join_text!(path, ": ", error);
    context.emit_diagnostic(Diagnostic::error("E_CITATION_LOCKFILE", message.clone()));
    Error::App(message.into_text())
}

/// Returns the span of `@key` in the first source file.
fn key_span(context: &Context, key: &str) -> Option<ByteSpan> {
    let source = context.source_map().file_content(FileId(0))?;
    let needle = weavon_ast::join_text!("@", key);
    let start = source.find(&needle)?;
    Some(ByteSpan::new(
        FileId(0),
        u32::try_from(start).ok()?,
        u32::try_from(start + needle.len()).ok()?,
    ))
}

/// Resolves the persistent-identifier citations of a document and adds
/// their CSL references to the `references` metadata.
///
/// A reference with the same `id` that the metadata already has stays, and
/// the resolver adds no second one.
///
/// # Errors
///
/// In `lockfile` mode, a key that is not in the lockfile gives the
/// diagnostic `E_CITATION_UNLOCKED` and an error. In `update` mode, a
/// sandboxed host gives `E_CITATION_NETWORK`, and a failed request gives
/// `E_CITATION_FETCH`. A lockfile that is not valid gives
/// `E_CITATION_LOCKFILE`.
pub fn resolve_document_citations(
    doc: &mut Pandoc,
    options: &CitationLockOptions,
    context: &mut Context,
) -> Result<CitationResolveStats> {
    let mut stats = CitationResolveStats::default();
    if options.mode == ResolveCitationsMode::Off {
        return Ok(stats);
    }
    // The citation keys that are persistent identifiers, with their
    // lockfile keys.
    let cited: Vec<(String, String)> = citation_keys(doc)
        .into_iter()
        .filter_map(|cite| lock_key(&cite).map(|key| (cite, key)))
        .collect();
    let mut distinct: Vec<&str> = cited.iter().map(|(_, key)| key.as_str()).collect();
    distinct.sort_cold();
    distinct.dedup();
    stats.keys = distinct.len();
    if cited.is_empty() {
        return Ok(stats);
    }
    context.check_deadline()?;
    let path = options.lockfile_path.as_str();
    let existing = read_lockfile(path, context)?;
    let mut lockfile = existing.clone().unwrap_or_default();
    let missing: Vec<&str> = distinct
        .iter()
        .copied()
        .filter(|key| !lockfile.entries.contains_key(*key))
        .collect();
    stats.locked = distinct.len() - missing.len();
    match options.mode {
        ResolveCitationsMode::Off => {}
        ResolveCitationsMode::Lockfile => {
            if let Some(first) = missing.first() {
                for key in &missing {
                    let cite = cited
                        .iter()
                        .find(|(_, k)| k == key)
                        .map_or(*key, |(cite, _)| cite.as_str());
                    let mut diagnostic = Diagnostic::error(
                        "E_CITATION_UNLOCKED",
                        weavon_ast::join_text!(
                            "the citation @",
                            cite,
                            " is not in the lockfile ",
                            path
                        ),
                    )
                    .with_help("run with --resolve-citations=update to add it");
                    if let Some(span) = key_span(context, cite) {
                        diagnostic = diagnostic.with_span(span);
                    }
                    context.emit_diagnostic(diagnostic);
                }
                let cite = cited
                    .iter()
                    .find(|(_, k)| k == first)
                    .map_or(*first, |(cite, _)| cite.as_str());
                let more = match missing.len() {
                    1 => String::new(),
                    count => weavon_ast::join_text!(" (", count, " keys are missing)"),
                };
                return Err(Error::App(
                    format!(
                        "the citation @{} is not in the lockfile {}{}",
                        cite, path, more
                    )
                    .into_text(),
                ));
            }
        }
        ResolveCitationsMode::Update => {
            if !missing.is_empty() && context.host().is_sandboxed() {
                let message = weavon_ast::join_text!(
                    "--resolve-citations=update needs the network, and --sandbox does not permit it (",
                    missing.len(),
                    " keys are missing)"
                );
                context.emit_diagnostic(Diagnostic::error("E_CITATION_NETWORK", message.clone()));
                return Err(Error::App(message.into_text()));
            }
            for key in &missing {
                context.check_deadline()?;
                let Some((scheme, id)) = parse_persistent_id(key) else {
                    continue;
                };
                match fetch_entry(key, scheme, &id, context) {
                    Ok(entry) => {
                        lockfile.entries.insert((*key).to_owned(), entry);
                        stats.fetched += 1;
                    }
                    Err(error) => {
                        let message = weavon_ast::join_text!(
                            "cannot resolve the citation ",
                            key,
                            ": ",
                            error
                        );
                        let mut diagnostic = Diagnostic::error("E_CITATION_FETCH", message.clone());
                        if let Some(span) = cited
                            .iter()
                            .find(|(_, k)| k == key)
                            .and_then(|(cite, _)| key_span(context, cite))
                        {
                            diagnostic = diagnostic.with_span(span);
                        }
                        context.emit_diagnostic(diagnostic);
                        return Err(Error::App(message.into_text()));
                    }
                }
            }
            if existing.as_ref() != Some(&lockfile) {
                let json = lockfile.to_json();
                let limit = lockfile_limit(context);
                if json.len() > limit {
                    let error = Error::App(
                        weavon_ast::join_text!(
                            "the lockfile needs ",
                            json.len(),
                            " bytes, and the resolver reads at most ",
                            limit,
                            " bytes"
                        )
                        .into_text(),
                    );
                    return Err(lockfile_error(context, path, &error));
                }
                // A new file and a rename: an interrupted write keeps the
                // old lockfile, and a symbolic link stops the write.
                crate::util::replace_file(context.host(), path, json.as_bytes(), false)
                    .map_err(|error| weavon_core::error::io_error(path, "writeFile", &error))?;
            }
        }
    }
    stats.injected = inject_references(doc, &lockfile, &cited);
    Ok(stats)
}

/// Adds a CSL reference for each cited key to the `references` metadata.
/// Returns the number of new references.
fn inject_references(
    doc: &mut Pandoc,
    lockfile: &CitationLockfile,
    cited: &[(String, String)],
) -> usize {
    let mut list = match doc.meta.0.remove("references") {
        Some(MetaValue::MetaList(items)) => items,
        Some(other) => vec![other],
        None => Vec::new(),
    };
    let mut present: HashSet<String> = list
        .iter()
        .filter_map(|item| match item {
            MetaValue::MetaMap(map) => map
                .get("id")
                .map(|v| weavon_core::shared::stringify_meta(v).into_string()),
            _ => None,
        })
        .collect();
    let mut added = 0;
    for (cite, key) in cited {
        if present.contains(cite) {
            continue;
        }
        if let Some(entry) = lockfile.entries.get(key) {
            list.push(entry.to_meta(cite));
            present.insert(cite.clone());
            added += 1;
        }
    }
    if !list.is_empty() {
        doc.meta.insert("references", MetaValue::MetaList(list));
    }
    added
}

#[cfg(test)]
mod tests;
