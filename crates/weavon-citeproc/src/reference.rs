//! The reference model and its CSL JSON form: a port of `Reference`, `Val`,
//! `Name`, `Date`, `DateParts` and `Variable` of `Citeproc.Types`
//! (`citeproc` 0.14.1.1), with their `FromJSON` and `ToJSON` instances.

use weavon_ast::sort::SortCold;

use std::cmp::Ordering;
use std::collections::BTreeMap;

use crate::haskell;
use crate::json::{self, DecodeError, Json};
use crate::markup::{self, Markup, TooDeep};
use crate::style::haskell_words;
use crate::unicode_class::{is_alpha_num, is_lower};

/// A variable name. Two names that differ only in case are equal: they
/// compare with full Unicode case folding, as the upstream `CI Text` does.
#[derive(Debug, Clone)]
pub struct Variable {
    original: String,
    folded: String,
}

impl Variable {
    /// Makes a variable name.
    pub fn new(name: &str) -> Variable {
        Variable {
            original: name.to_owned(),
            folded: crate::case_fold::fold(name),
        }
    }

    /// The name as it was written.
    pub fn as_str(&self) -> &str {
        &self.original
    }

    pub(crate) fn folded_name(&self) -> &str {
        &self.folded
    }

    /// The type of the variable, which decides how its value is read.
    pub fn kind(&self) -> VariableType {
        variable_type(&self.folded)
    }
}

impl PartialEq for Variable {
    fn eq(&self, other: &Variable) -> bool {
        self.folded == other.folded
    }
}

impl Eq for Variable {}

impl PartialOrd for Variable {
    fn partial_cmp(&self, other: &Variable) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Variable {
    fn cmp(&self, other: &Variable) -> Ordering {
        self.folded.cmp(&other.folded)
    }
}

/// The type of a variable (`VariableType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VariableType {
    /// A date, for example `issued`.
    Date,
    /// A list of names, for example `author`.
    Name,
    /// A number, for example `volume`.
    Number,
    /// A plain string with no markup, for example `DOI`.
    String,
    /// Text with markup, for example `title`.
    Standard,
    /// A name that CSL does not define.
    Unknown,
}

/// The type of a variable from its lower-case name (`variableType`).
#[inline(never)]
fn variable_type(folded: &str) -> VariableType {
    match weavon_data::cold::lookup_byte(weavon_data::cold::CITEPROC_VAR_TYPES, folded) {
        Some(b'D') => VariableType::Date,
        Some(b'N') => VariableType::Name,
        Some(b'U') => VariableType::Number,
        Some(b'S') => VariableType::String,
        Some(b'T') => VariableType::Standard,
        _ => VariableType::Unknown,
    }
}

/// The value of a variable (`Val`). `T` is the type of formatted text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Val<T> {
    /// Plain text.
    Text(String),
    /// Formatted text.
    Fancy(T),
    /// A number.
    Num(i64),
    /// Names.
    Names(Vec<Name>),
    /// A date.
    Date(Date),
}

/// A name (`Name`). The order of the fields is the order of the derived
/// `Ord` of upstream.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Name {
    /// The family name.
    pub family: Option<String>,
    /// The given name.
    pub given: Option<String>,
    /// A particle that is not part of the family name for sorting, for example `van`.
    pub dropping_particle: Option<String>,
    /// A particle that is part of the family name, for example `de`.
    pub non_dropping_particle: Option<String>,
    /// A suffix, for example `Jr.`.
    pub suffix: Option<String>,
    /// A comma comes before the suffix.
    pub comma_suffix: bool,
    /// The given name never comes before the family name.
    pub static_ordering: bool,
    /// A name that has no parts, for example an organization.
    pub literal: Option<String>,
}

/// A date: one date or a range of dates (`Date`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Date {
    /// The parts of each date: year, month and day. Month 13 to 16 is a season.
    pub parts: Vec<DateParts>,
    /// The date is approximate.
    pub circa: bool,
    /// The season, 1 to 4.
    pub season: Option<i64>,
    /// A date that has no parts.
    pub literal: Option<String>,
}

/// Year, month and day; each part is optional from the end (`DateParts`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct DateParts(pub Vec<i64>);

/// One bibliographic item (`Reference`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Reference<T> {
    /// The identifier of the item.
    pub id: String,
    /// The type of the item, for example `book`. It can be empty.
    pub kind: String,
    /// The other variables.
    pub variables: BTreeMap<Variable, Val<T>>,
}

/// An error from reading a reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadError {
    /// An `aeson` decoding error.
    Decode(DecodeError),
    /// The markup of a string is nested deeper than the limit.
    TooDeep,
}

impl From<DecodeError> for ReadError {
    fn from(error: DecodeError) -> ReadError {
        ReadError::Decode(error)
    }
}

impl From<TooDeep> for ReadError {
    fn from(_: TooDeep) -> ReadError {
        ReadError::TooDeep
    }
}

impl ReadError {
    /// Moves the error under an array index.
    pub fn at_index(self, index: usize) -> ReadError {
        match self {
            ReadError::Decode(error) => ReadError::Decode(error.at_index(index)),
            ReadError::TooDeep => ReadError::TooDeep,
        }
    }

    /// Moves the error under an object key.
    pub fn at_key(self, key: &str) -> ReadError {
        match self {
            ReadError::Decode(error) => ReadError::Decode(error.at_key(key)),
            ReadError::TooDeep => ReadError::TooDeep,
        }
    }
}

/// Reads a reference from a CSL JSON object (`parseJSON` of `Reference`).
///
/// Formatted text has the markup of CSL JSON. Markup deeper than
/// `max_depth` gives [`ReadError::TooDeep`].
pub fn read_reference(value: &Json, max_depth: usize) -> Result<Reference<Vec<Markup>>, ReadError> {
    let Json::Object(object) = value else {
        return Err(DecodeError::mismatch_in("Map", "Object", value).into());
    };
    // `M.Map Variable Value`: of two keys that differ only in case, the first in code point order wins.
    let mut raw: Vec<(Variable, &Json)> = Vec::with_capacity(object.len());
    for (key, value) in object {
        raw.push((Variable::new(key), value));
    }
    raw.sort_cold_by(|a, b| a.0.cmp(&b.0));
    raw.dedup_by(|a, b| a.0 == b.0);
    let mut reference = Reference::default();
    for (variable, value) in raw {
        add_field(&mut reference, variable, value, max_depth)?;
    }
    Ok(reference)
}

fn add_field(
    reference: &mut Reference<Vec<Markup>>,
    variable: Variable,
    value: &Json,
    max_depth: usize,
) -> Result<(), ReadError> {
    weavon_ast::match_name! { variable.folded.as_str(),
        "id" => reference.id = read_string(value)?,
        "type" => reference.kind = read_string(value)?,
        "journalabbreviation" | "shorttitle" => {
            add_field(
                reference,
                Variable::new("container-title-short"),
                value,
                max_depth,
            )?;
        },
        "note" => {
            let text = json::text(value)?;
            let all = NoteRange {
                start: 0,
                end: text.len(),
                no_newline: false,
                no_brace: false,
            };
            add_note(reference, text, all, max_depth)?;
        },
        _ => {
            let parsed = match variable.kind() {
                VariableType::String => Some(Val::Text(read_string(value)?)),
                VariableType::Standard => Some(match value {
                    Json::String(text) => Val::Fancy(markup::parse(text, max_depth)?),
                    _ => Val::Text(read_string(value)?),
                }),
                VariableType::Number => Some(match value {
                    Json::String(text) => Val::Fancy(markup::parse(text, max_depth)?),
                    Json::Number(number) => match number.to_int() {
                        Ok(number) => Val::Num(number),
                        Err(_) => {
                            return Err(DecodeError::mismatch_in("Text", "String", value).into());
                        }
                    },
                    other => return Err(DecodeError::mismatch("String or Number", other).into()),
                }),
                VariableType::Date => Some(Val::Date(read_date(value)?)),
                VariableType::Name => Some(Val::Names(read_names(value)?)),
                VariableType::Unknown => match value {
                    Json::String(text) => Some(Val::Fancy(markup::parse(text, max_depth)?)),
                    Json::Number(_) => Some(Val::Text(read_string(value)?)),
                    _ => None,
                },
            };
            if let Some(parsed) = parsed {
                // `M.insert`: the new key replaces the old one.
                reference.variables.remove(&variable);
                reference.variables.insert(variable, parsed);
            }
        }
    }
    Ok(())
}

/// `readString`: a string, or a whole number as decimal text.
fn read_string(value: &Json) -> Result<String, DecodeError> {
    match value {
        Json::String(text) => Ok(text.clone()),
        Json::Number(number) => Ok(number.to_int()?.to_string()),
        other => Err(DecodeError::mismatch("String or Number", other)),
    }
}

/// A part of a note text. The flags say that the part holds no newline or
/// no `}`, so a search for one can stop at once.
#[derive(Debug, Clone, Copy)]
struct NoteRange {
    start: usize,
    end: usize,
    no_newline: bool,
    no_brace: bool,
}

/// The fields of a note and its rest. A note field can hold a note field
/// again (`note: note: x`): each level reads a part of the one text, so the
/// work is linear in the text length.
fn add_note(
    reference: &mut Reference<Vec<Markup>>,
    text: &str,
    range: NoteRange,
    max_depth: usize,
) -> Result<(), ReadError> {
    let (fields, rest) = parse_note(text, range);
    let inner = max_depth.checked_sub(1).ok_or(ReadError::TooDeep)?;
    for field in consolidate_names(text, fields) {
        match field {
            NoteField::Note(range) => add_note(reference, text, range, inner)?,
            NoteField::Other(name, value) => {
                add_field(reference, Variable::new(name), &value, inner)?;
            }
        }
    }
    let rest = text.get(rest..range.end).unwrap_or("");
    if !rest.is_empty() {
        reference
            .variables
            .insert(Variable::new("note"), Val::Text(rest.to_owned()));
    }
    Ok(())
}

/// Finds `needle` in the range, or gives `None` at once when a flag says that
/// the range has none.
fn find_in(text: &str, start: usize, end: usize, needle: char, absent: bool) -> Option<usize> {
    if absent {
        return None;
    }
    let found = text.get(start..end)?.find(needle).map(|at| start + at);
    #[cfg(test)]
    NOTE_SCAN.with(|count| count.set(count.get() + found.unwrap_or(end) - start));
    found
}

#[cfg(test)]
thread_local! {
    /// The bytes that note searches examine, for the step-count test.
    static NOTE_SCAN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The range of `text[start..end]` without the white space at its ends (`T.strip`).
fn strip_range(text: &str, start: usize, end: usize) -> (usize, usize) {
    let part = text.get(start..end).unwrap_or("");
    let lead = part.len() - part.trim_start_matches(haskell::is_space).len();
    let stripped = haskell::strip(part);
    (start + lead, start + lead + stripped.len())
}

/// `parseNote`: fields such as `issued: 2001` at the start of a note. Gives
/// each field name with the range of its value, and the start of the rest.
fn parse_note(text: &str, range: NoteRange) -> (Vec<(&str, NoteRange)>, usize) {
    let mut fields = Vec::new();
    let mut at = range.start;
    let end = range.end;
    loop {
        let rest = text.get(at..end).unwrap_or("");
        if let Some(after) = rest.strip_prefix("{:")
            && let Some((name, after)) = variable_name(after)
            && let Some(after) = after.strip_prefix(':')
        {
            let value_start = end - after.len();
            if let Some(close) = find_in(text, value_start, end, '}', range.no_brace) {
                let (start, stop) = strip_range(text, value_start, close);
                fields.push((
                    name,
                    NoteRange {
                        start,
                        end: stop,
                        no_brace: true,
                        ..range
                    },
                ));
                at = close + 1;
                continue;
            }
        }
        if let Some((name, after)) = variable_name(rest)
            && let Some(after) = after.strip_prefix(':')
        {
            let value_start = end - after.len();
            let line_end = find_in(text, value_start, end, '\n', range.no_newline).unwrap_or(end);
            let (start, stop) = strip_range(text, value_start, line_end);
            fields.push((
                name,
                NoteRange {
                    start,
                    end: stop,
                    no_newline: true,
                    ..range
                },
            ));
            at = (line_end + 1).min(end);
            continue;
        }
        return (fields, at);
    }
}

/// Haskell `isLetter`: the general category L*.
fn is_letter(c: char) -> bool {
    is_alpha_num(c) && !c.is_numeric()
}

fn variable_name(text: &str) -> Option<(&str, &str)> {
    let end = text
        .char_indices()
        .find(|(_, c)| !(is_letter(*c) || *c == '-'))
        .map_or(text.len(), |(index, _)| index);
    (end > 0).then(|| text.split_at(end))
}

/// A field of a note, after `consolidateNameVariables`.
enum NoteField<'a> {
    /// A note inside the note.
    Note(NoteRange),
    /// Another variable with its value.
    Other(&'a str, Json),
}

/// `consolidateNameVariables`: each name variable gives one array of all its values.
fn consolidate_names<'a>(text: &str, fields: Vec<(&'a str, NoteRange)>) -> Vec<NoteField<'a>> {
    let mut out: Vec<NoteField<'a>> = Vec::new();
    let mut name_index: Vec<(Variable, usize)> = Vec::new();
    for (name, range) in fields {
        let variable = Variable::new(name);
        let value = || Json::String(text.get(range.start..range.end).unwrap_or("").to_owned());
        if variable.folded == "note" {
            out.push(NoteField::Note(range));
        } else if variable.kind() == VariableType::Name {
            if let Some(&(_, index)) = name_index.iter().find(|(v, _)| *v == variable) {
                if let Some(NoteField::Other(_, Json::Array(items))) = out.get_mut(index) {
                    items.push(value());
                }
            } else {
                name_index.push((variable, out.len()));
                out.push(NoteField::Other(name, Json::Array(vec![value()])));
            }
        } else {
            out.push(NoteField::Other(name, value()));
        }
    }
    out
}

fn read_names(value: &Json) -> Result<Vec<Name>, DecodeError> {
    let items = json::array(value)?;
    let mut out = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        out.push(read_name(item).map_err(|error| error.at_index(index))?);
    }
    Ok(out)
}

fn read_name(value: &Json) -> Result<Name, DecodeError> {
    let object = match value {
        Json::String(text) => return Ok(cheater_name(text)),
        Json::Object(object) => object,
        other => return Err(DecodeError::mismatch_in("Name", "Object", other)),
    };
    let field = |key: &str| -> Result<Option<String>, DecodeError> {
        json::optional(object, key)
            .map(|value| {
                json::text(value)
                    .map(fix_apostrophes)
                    .map_err(|e| e.at_key(key))
            })
            .transpose()
    };
    let flag = |key: &str| -> Result<bool, DecodeError> {
        json::optional(object, key).map_or(Ok(false), as_bool)
    };
    Ok(Name {
        family: field("family")?.map(|t| remove_outer_quotes(&t)),
        given: field("given")?.map(|t| remove_outer_quotes(&t)),
        dropping_particle: field("dropping-particle")?,
        non_dropping_particle: field("non-dropping-particle")?,
        suffix: field("suffix")?,
        comma_suffix: flag("comma-suffix")?,
        static_ordering: flag("static-ordering")?,
        literal: field("literal")?,
    })
}

fn fix_apostrophes(text: &str) -> String {
    text.replace('\'', "\u{2019}")
}

/// `removeOuterQuotes`: a text that starts and ends with `"` loses both
/// ends; the one-character text `"` becomes empty.
fn remove_outer_quotes(text: &str) -> String {
    if text.starts_with('"') && text.ends_with('"') {
        drop_ends(text)
    } else {
        text.to_owned()
    }
}

/// `asBool`.
fn as_bool(value: &Json) -> Result<bool, DecodeError> {
    match value {
        Json::String(text) => Ok(text == "true"),
        Json::Bool(value) => Ok(*value),
        Json::Number(number) => Ok(number.is_one()),
        other => Err(DecodeError::mismatch("Bool", other)),
    }
}

/// `asInt`.
fn as_int(value: &Json) -> Result<i64, DecodeError> {
    match value {
        Json::String(text) => read_as_int(text).ok_or_else(|| DecodeError::new("not a number")),
        Json::Number(number) => number.to_int(),
        other => Err(DecodeError::mismatch("Number", other)),
    }
}

pub use crate::types::read_as_int;

/// The cheater syntax of a name: `Family || Given`.
fn cheater_name(text: &str) -> Name {
    let mut parts = text.split("||");
    let family = parts.next().map(|t| haskell::strip(t).to_owned());
    let given = parts.next().map(|t| haskell::strip(t).to_owned());
    extract_particles(Name {
        family,
        given,
        ..Name::default()
    })
}

fn is_particle_punct(c: char) -> bool {
    matches!(c, '\'' | '\u{2019}' | '-' | '\u{2013}' | '.')
}

fn is_particle_char(c: char) -> bool {
    is_lower(c) || is_particle_punct(c)
}

fn is_particle(word: &str) -> bool {
    word.chars().all(is_particle_char)
}

/// `extractParticles`: lower-case words around a name become particles.
pub fn extract_particles(name: Name) -> Name {
    extract_non_dropping_particle(extract_dropping_particle(extract_suffix(name)))
}

fn extract_suffix(mut name: Name) -> Name {
    if name.suffix.is_some() {
        return name;
    }
    let Some(given) = name.given.clone() else {
        return name;
    };
    if given.starts_with('"') && given.ends_with('"') {
        name.given = Some(drop_ends(&given));
        return name;
    }
    let Some(comma) = given.find(',') else {
        return name;
    };
    let (before, after) = given.split_at(comma);
    if before.is_empty() {
        return name;
    }
    if let Some(rest) = after.strip_prefix(",!") {
        name.given = Some(before.to_owned());
        name.suffix = Some(haskell::strip(rest).to_owned());
        name.comma_suffix = true;
    } else {
        name.given = Some(before.to_owned());
        name.suffix = Some(haskell::strip(after.get(1..).unwrap_or("")).to_owned());
    }
    name
}

/// `T.drop 1 . T.dropEnd 1`.
fn drop_ends(text: &str) -> String {
    let mut chars = text.chars();
    chars.next();
    chars.next_back();
    chars.as_str().to_owned()
}

fn extract_non_dropping_particle(mut name: Name) -> Name {
    if name.non_dropping_particle.is_some() {
        return name;
    }
    let Some(family) = name.family.clone() else {
        return name;
    };
    if family.starts_with('"') && family.ends_with('"') {
        name.family = Some(drop_ends(&family));
        return name;
    }
    let words: Vec<&str> = haskell_words(&family).collect();
    let particles = words.iter().take_while(|w| is_particle(w)).count();
    if particles == 0 {
        let pieces: Vec<&str> = family.split(is_particle_punct).collect();
        if let [first, second] = pieces.as_slice()
            && is_particle(first)
        {
            let punct: String = family
                .chars()
                .find(|c| is_particle_punct(*c))
                .map(String::from)
                .unwrap_or_default();
            name.non_dropping_particle = Some(weavon_ast::join_text!(first, punct));
            name.family = Some((*second).to_owned());
        }
    } else if particles < words.len() {
        name.family = Some(words.get(particles..).unwrap_or_default().join(" "));
        name.non_dropping_particle = Some(words.get(..particles).unwrap_or_default().join(" "));
    }
    name
}

fn extract_dropping_particle(mut name: Name) -> Name {
    if name.dropping_particle.is_some() {
        return name;
    }
    let Some(given) = name.given.clone() else {
        return name;
    };
    let words: Vec<&str> = haskell_words(&given).collect();
    let Some(first_particle) = words.iter().position(|w| is_particle(w)) else {
        return name;
    };
    let tail = words.get(first_particle..).unwrap_or_default();
    if first_particle == 0 || !tail.iter().all(|w| is_particle(w)) {
        return name;
    }
    name.given = Some(words.get(..first_particle).unwrap_or_default().join(" "));
    name.dropping_particle = Some(tail.join(" "));
    name
}

fn read_date(value: &Json) -> Result<Date, DecodeError> {
    let object = match value {
        Json::String(text) => return Ok(raw_date(text)),
        Json::Object(object) => object,
        other => return Err(DecodeError::mismatch_in("Date", "Object", other)),
    };
    if let Some(Json::String(raw)) = json::get(object, "raw") {
        return Ok(raw_date(raw));
    }
    let parts = match json::optional(object, "date-parts") {
        None => Vec::new(),
        Some(value) => json::array(value)
            .and_then(|items| {
                items
                    .iter()
                    .enumerate()
                    .map(|(index, item)| read_date_parts(item).map_err(|e| e.at_index(index)))
                    .collect()
            })
            .map_err(|error| error.at_key("date-parts"))?,
    };
    let circa = json::get(object, "circa")
        .and_then(|value| as_bool(value).ok())
        .unwrap_or(false);
    let season = json::get(object, "season").and_then(|value| as_int(value).ok());
    let literal = json::optional(object, "literal")
        .map(|value| {
            json::text(value)
                .map(str::to_owned)
                .map_err(|e| e.at_key("literal"))
        })
        .transpose()?;
    Ok(Date {
        parts,
        circa,
        season,
        literal,
    })
}

fn read_date_parts(value: &Json) -> Result<DateParts, DecodeError> {
    let mut out = Vec::new();
    for item in json::array(value)? {
        if !matches!(item, Json::String(text) if text.is_empty()) {
            out.push(as_int(item)?);
        }
    }
    Ok(DateParts(out))
}

/// `rawDate`: a date from text; text that is no date becomes a literal.
pub fn raw_date(text: &str) -> Date {
    raw_date_edtf(text)
        .or_else(|| raw_date_old(text))
        .unwrap_or_else(|| Date {
            literal: Some(text.to_owned()),
            ..Date::default()
        })
}

/// `rawDateEDTF`: an ISO 8601 or EDTF date or range.
pub fn raw_date_edtf(text: &str) -> Option<Date> {
    let pieces: Vec<&str> = text.split('/').collect();
    let handled = match pieces.as_slice() {
        [x] if x.contains('u') => {
            weavon_ast::join_text!(x.replace('u', "0"), "/", x.replace('u', "9"))
        }
        [x, "open" | "unknown"] => weavon_ast::join_text!(x, "/"),
        _ => text.to_owned(),
    };
    raw_date_iso(&handled)
}

fn raw_date_iso(raw: &str) -> Option<Date> {
    let ranges: Vec<&str> = raw.split('/').map(haskell::strip).collect();
    let circa = ranges.iter().any(|r| r.ends_with('~'));
    let mut parts = Vec::with_capacity(ranges.len());
    for range in &ranges {
        parts.push(iso_parts(range)?);
    }
    Some(Date {
        parts,
        circa,
        ..Date::default()
    })
}

fn iso_parts(text: &str) -> Option<DateParts> {
    let (has_y, text) = match text.strip_prefix('y') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let (negative, text) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let end = text.find(['~', '?', '%', 'T']).unwrap_or(text.len());
    let text = weavon_core::shared::str_to(text, end);
    let read_year = |year: &str| -> Option<i64> {
        let length = year.chars().count();
        if !(length == 4 || has_y && length >= 4) {
            return None;
        }
        let value = read_as_int(year)?;
        Some(if negative {
            value.wrapping_neg().wrapping_sub(1)
        } else if value == 0 {
            -1
        } else {
            value
        })
    };
    let two = |piece: &str| {
        (piece.chars().count() == 2)
            .then(|| read_as_int(piece))
            .flatten()
    };
    let pieces: Vec<&str> = text.split('-').collect();
    match pieces.as_slice() {
        [""] => Some(DateParts(vec![0])),
        [y, m, d] => {
            let (m, d) = (two(m)?, two(d)?);
            Some(DateParts(vec![read_year(y)?, m, d]))
        }
        [y, m] => {
            let m = two(m)?;
            Some(DateParts(vec![read_year(y)?, m]))
        }
        [y] => Some(DateParts(vec![read_year(y)?])),
        _ => None,
    }
}

fn raw_date_old(raw: &str) -> Option<Date> {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    const SEASONS: [&str; 4] = ["spr", "sum", "fal", "win"];
    let text_month = |text: &str| -> Option<i64> {
        let key: String = text.chars().take(3).collect::<String>().to_lowercase();
        let found = MONTHS
            .iter()
            .position(|m| *m == key)
            .map(|n| n + 1)
            .or_else(|| SEASONS.iter().position(|s| *s == key).map(|n| n + 13))?;
        i64::try_from(found).ok()
    };
    let month = |text: &str| read_as_int(text).or_else(|| text_month(text));
    let parts = raw
        .split('-')
        .map(|range| {
            let pieces: Vec<&str> = haskell::strip(range).split([' ', '/', ',']).collect();
            match pieces.as_slice() {
                [m, d, y] => {
                    let y = read_as_int(y)?;
                    let m = month(m)?;
                    Some(DateParts(vec![y, m, read_as_int(d)?]))
                }
                [m, y] => {
                    let y = read_as_int(y)?;
                    Some(DateParts(vec![y, month(m)?]))
                }
                [y] => Some(DateParts(vec![read_as_int(y)?])),
                _ => None,
            }
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Date {
        parts,
        ..Date::default()
    })
}

fn json_object(mut fields: Vec<(String, JsonOut)>) -> JsonOut {
    fields.reverse();
    fields.sort_cold_by(|a, b| a.0.cmp(&b.0));
    fields.dedup_by(|a, b| a.0 == b.0);
    JsonOut::Object(fields)
}

/// Writes a reference as a CSL JSON object value (`toJSON`), with markup
/// rendered by `render`.
pub fn reference_to_json<T>(reference: &Reference<T>, render: &dyn Fn(&T) -> String) -> JsonOut {
    let mut fields: Vec<(String, JsonOut)> = Vec::new();
    for (variable, value) in &reference.variables {
        fields.push((variable.as_str().to_owned(), val_to_json(value, render)));
    }
    fields.push(("id".into(), JsonOut::String(reference.id.clone())));
    fields.push(("type".into(), JsonOut::String(reference.kind.clone())));
    json_object(fields)
}

fn val_to_json<T>(value: &Val<T>, render: &dyn Fn(&T) -> String) -> JsonOut {
    match value {
        Val::Text(text) => JsonOut::String(text.clone()),
        Val::Fancy(fancy) => JsonOut::String(render(fancy)),
        Val::Num(number) => JsonOut::Int(*number),
        Val::Names(names) => JsonOut::Array(names.iter().map(name_to_json).collect()),
        Val::Date(date) => date_to_json(date),
    }
}

fn name_to_json(name: &Name) -> JsonOut {
    let mut fields = Vec::new();
    let mut text = |key: &str, value: &Option<String>| {
        if let Some(value) = value {
            fields.push((key.to_owned(), JsonOut::String(value.clone())));
        }
    };
    text("family", &name.family);
    text("given", &name.given);
    text("dropping-particle", &name.dropping_particle);
    text("non-dropping-particle", &name.non_dropping_particle);
    text("suffix", &name.suffix);
    text("literal", &name.literal);
    if name.comma_suffix {
        fields.push(("comma-suffix".into(), JsonOut::Bool(true)));
    }
    if name.static_ordering {
        fields.push(("static-ordering".into(), JsonOut::Bool(true)));
    }
    json_object(fields)
}

fn date_to_json(date: &Date) -> JsonOut {
    let mut fields = Vec::new();
    if date.circa {
        fields.push(("circa".into(), JsonOut::Bool(true)));
    }
    if let Some(season) = date.season {
        fields.push(("season".into(), JsonOut::Int(season)));
    }
    if let Some(literal) = &date.literal {
        fields.push(("literal".into(), JsonOut::String(literal.clone())));
    }
    let parts = date
        .parts
        .iter()
        .map(|parts| JsonOut::Array(parts.0.iter().map(|n| JsonOut::Int(*n)).collect()))
        .collect();
    fields.push(("date-parts".into(), JsonOut::Array(parts)));
    json_object(fields)
}

/// A JSON value to write. Object keys are in code point order.
#[derive(Debug, Clone, PartialEq)]
pub enum JsonOut {
    /// `true` or `false`.
    Bool(bool),
    /// A whole number.
    Int(i64),
    /// A string.
    String(String),
    /// An array.
    Array(Vec<JsonOut>),
    /// An object with keys in sorted order.
    Object(Vec<(String, JsonOut)>),
}

/// Drops the children on the heap: the derived drop recurses once for each level.
impl Drop for JsonOut {
    fn drop(&mut self) {
        let mut pending = take_children(self);
        while let Some(mut value) = pending.pop() {
            pending.append(&mut take_children(&mut value));
        }
    }
}

fn take_children(value: &mut JsonOut) -> Vec<JsonOut> {
    match value {
        JsonOut::Array(items) => std::mem::take(items),
        JsonOut::Object(fields) => std::mem::take(fields).into_iter().map(|(_, v)| v).collect(),
        JsonOut::Bool(_) | JsonOut::Int(_) | JsonOut::String(_) => Vec::new(),
    }
}

/// Writes a value as `aeson-pretty` does with sorted keys: an indent of two
/// spaces, one entry on each line, and no final newline.
///
/// The walk keeps its pending work on the heap, so a deep value cannot
/// overflow the stack.
pub fn write_pretty(value: &JsonOut) -> String {
    let mut out = String::new();
    let mut work = vec![Pretty::Value(value, 0)];
    while let Some(step) = work.pop() {
        match step {
            Pretty::Entry { first, key, level } => {
                if !first {
                    out.push(',');
                }
                newline(&mut out, level);
                if let Some(key) = key {
                    json::write_string(&mut out, key);
                    out.push_str(": ");
                }
            }
            Pretty::Close(close, level) => {
                newline(&mut out, level);
                out.push(close);
            }
            Pretty::Value(value, level) => match value {
                JsonOut::Bool(value) => out.push_str(if *value { "true" } else { "false" }),
                JsonOut::Int(value) => out.push_str(&value.to_string()),
                JsonOut::String(text) => json::write_string(&mut out, text),
                JsonOut::Array(items) if items.is_empty() => out.push_str("[]"),
                JsonOut::Object(fields) if fields.is_empty() => out.push_str("{}"),
                JsonOut::Array(items) => {
                    out.push('[');
                    work.push(Pretty::Close(']', level));
                    for (index, item) in items.iter().enumerate().rev() {
                        work.push(Pretty::Value(item, level + 1));
                        work.push(Pretty::Entry {
                            first: index == 0,
                            key: None,
                            level: level + 1,
                        });
                    }
                }
                JsonOut::Object(fields) => {
                    out.push('{');
                    work.push(Pretty::Close('}', level));
                    for (index, (key, item)) in fields.iter().enumerate().rev() {
                        work.push(Pretty::Value(item, level + 1));
                        work.push(Pretty::Entry {
                            first: index == 0,
                            key: Some(key),
                            level: level + 1,
                        });
                    }
                }
            },
        }
    }
    out
}

/// Pending work of [`write_pretty`].
enum Pretty<'a> {
    Value(&'a JsonOut, usize),
    /// The separator, the line break and the key before an entry.
    Entry {
        first: bool,
        key: Option<&'a str>,
        level: usize,
    },
    Close(char, usize),
}

fn newline(out: &mut String, level: usize) {
    out.push('\n');
    for _ in 0..level {
        out.push_str("  ");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note_scan(note: &str) -> (usize, Reference<Vec<Markup>>) {
        NOTE_SCAN.with(|count| count.set(0));
        let object = vec![("note".to_owned(), Json::String(note.to_owned()))];
        let reference = read_reference(&Json::Object(object), 1_000_000).unwrap();
        (NOTE_SCAN.with(std::cell::Cell::get), reference)
    }

    #[test]
    fn nested_notes_read_in_linear_steps() {
        // Nested notes should not copy and rescan the rest of the input at each level.
        let forms: [fn(usize) -> String; 3] = [
            |n| format!("{}x", "note: ".repeat(n)),
            |n| format!("{}x{}", "{:note:".repeat(n), "}".repeat(n)),
            |n| format!("{}x\ny", "note: {:note:".repeat(n)),
        ];
        for form in forms {
            let result = std::thread::Builder::new()
                .stack_size(256 << 20)
                .spawn(move || {
                    let (small, _) = note_scan(&form(1_000));
                    let (large, reference) = note_scan(&form(4_000));
                    (small, large, reference.variables.len())
                })
                .unwrap()
                .join()
                .unwrap();
            let (small, large, variables) = result;
            assert!(variables >= 1);
            assert!(
                large <= 5 * small.max(1) + 100,
                "{small} then {large} bytes"
            );
            assert!(large <= 4 * form(4_000).len(), "{large} bytes");
        }
    }

    #[test]
    fn nested_notes_keep_their_fields() {
        let (_, reference) = note_scan("note: note: x");
        assert_eq!(
            reference.variables.get(&Variable::new("note")),
            Some(&Val::Text("x".into()))
        );
        let (_, reference) = note_scan("{:note:title: T\nrest}tail");
        assert!(reference.variables.contains_key(&Variable::new("title")));
        assert_eq!(
            reference.variables.get(&Variable::new("note")),
            Some(&Val::Text("tail".into()))
        );
    }

    fn parts(date: &Date) -> Vec<Vec<i64>> {
        date.parts.iter().map(|p| p.0.clone()).collect()
    }

    fn read(text: &str) -> Result<Reference<Vec<Markup>>, ReadError> {
        let value = Json::from_value(weavon_ast::json::parse_value(text, 128).unwrap().root());
        read_reference(&value, 128)
    }

    fn error(text: &str) -> String {
        match read(text).unwrap_err() {
            ReadError::Decode(error) => error.to_string(),
            ReadError::TooDeep => "too deep".into(),
        }
    }

    #[test]
    fn raw_dates_have_the_oracle_parts() {
        // Oracle: `pandoc -f csljson -t csljson` of `{"raw": TEXT}`.
        let cases: [(&str, &[&[i64]], bool); 10] = [
            ("2001-02-03/2004-05", &[&[2001, 2, 3], &[2004, 5]], false),
            ("199u", &[&[1990], &[1999]], false),
            ("2001/open", &[&[2001], &[0]], false),
            ("-0044", &[&[-45]], false),
            ("0000", &[&[-1]], false),
            ("May 2001", &[&[2001, 5]], false),
            ("spring 2001", &[&[2001, 13]], false),
            ("1999~", &[&[1999]], true),
            ("y12345", &[&[12345]], false),
            ("3/4/2001", &[&[2001, 3, 4]], false),
        ];
        for (text, expected, circa) in cases {
            let date = raw_date(text);
            assert_eq!(parts(&date), expected, "{text}");
            assert_eq!(date.circa, circa, "{text}");
            assert_eq!(date.literal, None, "{text}");
        }
        assert_eq!(raw_date("junk").literal.as_deref(), Some("junk"));
        assert_eq!(parts(&raw_date("2001-123")), [[2001], [123]]);
        assert_eq!(raw_date_edtf("May 2001"), None);
        assert_eq!(read_as_int("-12"), Some(-12));
        assert_eq!(read_as_int("+1"), None);
        assert_eq!(read_as_int("-"), None);
    }

    #[test]
    fn cheater_names_split_particles_and_suffixes() {
        // Oracle: `"editor": ["de la Fontaine || Jean", ...]`.
        let name = cheater_name("de la Fontaine || Jean");
        assert_eq!(name.family.as_deref(), Some("Fontaine"));
        assert_eq!(name.non_dropping_particle.as_deref(), Some("de la"));
        let name = cheater_name("Berg || Anna van, Jr.");
        assert_eq!(name.given.as_deref(), Some("Anna"));
        assert_eq!(name.dropping_particle.as_deref(), Some("van"));
        assert_eq!(name.suffix.as_deref(), Some("Jr."));
        let name = cheater_name("Arc || Jeanne,! III");
        assert_eq!(name.suffix.as_deref(), Some("III"));
        assert!(name.comma_suffix);
        let name = cheater_name("d\u{2019}Arc || \"Pat, Jr.\"");
        assert_eq!(name.non_dropping_particle.as_deref(), Some("d\u{2019}"));
        assert_eq!(name.family.as_deref(), Some("Arc"));
        assert_eq!(name.given.as_deref(), Some("Pat, Jr."));
        let name = cheater_name("\"van Berg\"");
        assert_eq!(name.family.as_deref(), Some("van Berg"));
        assert_eq!(cheater_name("van der").family.as_deref(), Some("van der"));
    }

    #[test]
    fn notes_give_fields() {
        // Oracle: the note `original-date: 1990\nauthor: Doe || J.\nauthor: Roe\nrest of note`.
        let reference =
            read(r#"{"note":"original-date: 1990\nauthor: Doe || J.\nauthor: Roe\nrest of note"}"#)
                .unwrap();
        let get = |key: &str| reference.variables.get(&Variable::new(key)).cloned();
        assert_eq!(get("note"), Some(Val::Text("rest of note".into())));
        let Some(Val::Names(names)) = get("author") else {
            panic!("names")
        };
        assert_eq!(names.len(), 2);
        let Some(Val::Date(date)) = get("original-date") else {
            panic!("date")
        };
        assert_eq!(parts(&date), [[1990]]);
        let reference = read(r#"{"note":"{:issued: 2001}{:volume: 7} more {:x"}"#).unwrap();
        assert_eq!(
            reference.variables.get(&Variable::new("note")),
            Some(&Val::Text(" more {:x".into()))
        );
        assert_eq!(
            read(r#"{"note":"issued: 2001"}"#)
                .unwrap()
                .variables
                .get(&Variable::new("note")),
            None
        );
    }

    #[test]
    fn values_of_each_type() {
        let reference = read(
            r#"{"ID":"x","id":"k","Title":"a","title":"b","volume":3,"page":"1-2","DOI":5,"zzz":12,"zzb":true,"shortTitle":"S","issued":{"date-parts":[[2001,"","3"]],"circa":1,"season":"2","literal":null}}"#,
        )
        .unwrap();
        assert_eq!(reference.id, "x");
        let keys: Vec<&str> = reference.variables.keys().map(Variable::as_str).collect();
        assert_eq!(
            keys,
            [
                "container-title-short",
                "DOI",
                "issued",
                "page",
                "Title",
                "volume",
                "zzz"
            ]
        );
        let get = |key: &str| reference.variables.get(&Variable::new(key)).cloned();
        assert_eq!(get("volume"), Some(Val::Num(3)));
        assert_eq!(get("DOI"), Some(Val::Text("5".into())));
        assert_eq!(get("zzz"), Some(Val::Text("12".into())));
        let Some(Val::Date(date)) = get("issued") else {
            panic!("date")
        };
        assert_eq!(parts(&date), [[2001, 3]]);
        assert!(date.circa);
        assert_eq!(date.season, Some(2));
    }

    #[test]
    fn errors_have_the_aeson_texts() {
        assert_eq!(
            error(r#"{"title":true}"#),
            "Error in $: expected String or Number, but encountered Boolean"
        );
        assert_eq!(
            error(r#"{"author":[{"family":"x","comma-suffix":[1]}]}"#),
            "Error in $[0]: expected Bool, but encountered Array"
        );
        assert_eq!(
            error(r#"{"issued":5}"#),
            "Error in $: parsing Date failed, expected Object, but encountered Number"
        );
        assert_eq!(
            error(r#"{"issued":{"date-parts":[[true]]}}"#),
            "Error in $['date-parts'][0]: expected Number, but encountered Boolean"
        );
        assert_eq!(
            error(r#"{"issued":{"literal":5}}"#),
            "Error in $.literal: parsing Text failed, expected String, but encountered Number"
        );
        assert_eq!(
            error(r#"{"note":5}"#),
            "Error in $: parsing Text failed, expected String, but encountered Number"
        );
        let text = r#"{"title":"<b><b>x</b></b>"}"#;
        let value = Json::from_value(weavon_ast::json::parse_value(text, 128).unwrap().root());
        assert_eq!(read_reference(&value, 1), Err(ReadError::TooDeep));
    }

    #[test]
    fn reference_keys_that_differ_only_in_case_use_code_point_order() {
        let reference = read(r#"{"title":"lower","Title":"upper","id":"a"}"#).unwrap();
        let title = reference.variables.get(&Variable::new("title"));
        assert_eq!(title, Some(&Val::Fancy(vec![Markup::Text("upper".into())])));
    }

    #[test]
    fn output_object_sorts_keys_and_keeps_the_last_value() {
        let object = json_object(vec![
            ("z".into(), JsonOut::Int(1)),
            ("a".into(), JsonOut::Int(2)),
            ("z".into(), JsonOut::Int(3)),
        ]);
        assert_eq!(write_pretty(&object), "{\n  \"a\": 2,\n  \"z\": 3\n}");
    }

    #[test]
    fn writing_gives_sorted_keys_and_two_space_indent() {
        let mut reference: Reference<String> = Reference {
            id: "a".into(),
            ..Reference::default()
        };
        reference
            .variables
            .insert(Variable::new("title"), Val::Fancy("T".into()));
        reference
            .variables
            .insert(Variable::new("DOI"), Val::Num(5));
        reference.variables.insert(
            Variable::new("author"),
            Val::Names(vec![Name {
                family: Some("F".into()),
                comma_suffix: true,
                static_ordering: true,
                ..Name::default()
            }]),
        );
        reference.variables.insert(
            Variable::new("issued"),
            Val::Date(Date {
                circa: true,
                season: Some(1),
                literal: Some("L".into()),
                ..Date::default()
            }),
        );
        let out = write_pretty(&reference_to_json(&reference, &|t: &String| t.clone()));
        assert_eq!(
            out,
            "{\n  \"DOI\": 5,\n  \"author\": [\n    {\n      \"comma-suffix\": true,\n      \"family\": \"F\",\n      \"static-ordering\": true\n    }\n  ],\n  \"id\": \"a\",\n  \"issued\": {\n    \"circa\": true,\n    \"date-parts\": [],\n    \"literal\": \"L\",\n    \"season\": 1\n  },\n  \"title\": \"T\",\n  \"type\": \"\"\n}"
        );
        assert_eq!(write_pretty(&JsonOut::Object(Vec::new())), "{}");
        assert_eq!(write_pretty(&JsonOut::Bool(false)), "false");
    }

    #[test]
    fn variables_btree_preserves_public_api_duplicate_spelling_and_scaling() {
        // Public API: Reference::variables is a BTreeMap<Variable, Val<T>>.
        let variables: BTreeMap<Variable, Val<String>> = [
            (Variable::new("Title"), Val::Text("first".into())),
            (Variable::new("title"), Val::Text("second".into())),
        ]
        .into_iter()
        .collect();
        let reference = Reference {
            id: "a".into(),
            kind: "book".into(),
            variables,
        };
        let (key, val) = reference.variables.iter().next().unwrap();
        assert_eq!(key.as_str(), "title");
        assert_eq!(val, &Val::Text("second".into()));

        // Reverse-ordered custom fields via note parsing and top-level JSON
        // exercise repeated out-of-order insertions without quadratic behavior.
        let alpha_key = |mut n: usize| -> String {
            let mut buf = [b'a'; 4];
            for slot in buf.iter_mut().rev() {
                *slot = b'a' + (n % 26) as u8;
                n /= 26;
            }
            format!("custom-{}", std::str::from_utf8(&buf).unwrap())
        };
        let mut note = String::new();
        for i in (0..4_000).rev() {
            note.push_str(&format!("{}: v{i}\n", alpha_key(i)));
        }
        let mut fields = vec![
            ("id".to_owned(), Json::String("big".into())),
            ("note".to_owned(), Json::String(note)),
        ];
        for i in (0..4_000).rev() {
            fields.push((format!("extra-{i:04}"), Json::String(format!("e{i}"))));
        }
        let loaded = read_reference(&Json::Object(fields), 128).unwrap();
        assert_eq!(loaded.variables.len(), 8_000);
        assert_eq!(
            loaded.variables.get(&Variable::new(&alpha_key(0))),
            Some(&Val::Fancy(vec![Markup::Text("v0".into())]))
        );
        assert_eq!(
            loaded.variables.get(&Variable::new("extra-3999")),
            Some(&Val::Fancy(vec![Markup::Text("e3999".into())]))
        );
    }
}
