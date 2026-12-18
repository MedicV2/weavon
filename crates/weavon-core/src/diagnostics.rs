//! Structured diagnostics for native mode (ADR 34 item 4).
//!
//! A [`Diagnostic`] has a stable rule code, a severity, a message and
//! optional source spans. [`render_human`], [`render_json`] and
//! [`render_sarif`] write a list of diagnostics in the three forms of
//! `--diagnostics=human|json|sarif`. [`did_you_mean`] finds the nearest
//! known name for an unknown name.
//!
//! Compat mode does not use these forms: its warning text and its `--log`
//! JSON stay equal to Pandoc.

use std::borrow::Cow;
use std::fmt::Write as _;
use weavon_ast::SortCold as _;

use crate::json::Json;
use crate::locator::Loc;
use crate::spans::{ByteSpan, SourceMap, SourceRange};

mod envelope;

pub use envelope::{DiagnosticEntry, DiagnosticFix, FixKind, render_diagnostics_envelope};

/// The severity of a diagnostic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Severity {
    /// The conversion cannot give a correct result.
    Error,
    /// The result is possibly not what the author wants.
    Warning,
    /// A fact about the conversion.
    Info,
    /// A possible improvement.
    Hint,
}

impl Severity {
    /// Returns the lowercase name: `error`, `warning`, `info` or `hint`.
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Info => "info",
            Severity::Hint => "hint",
        }
    }

    /// Returns the SARIF 2.1.0 `level`: `error`, `warning` or `note`.
    pub fn sarif_level(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Info | Severity::Hint => "note",
        }
    }

    fn paint(self) -> Paint {
        match self {
            Severity::Error => Paint::Red,
            Severity::Warning => Paint::Yellow,
            Severity::Info => Paint::Cyan,
            Severity::Hint => Paint::Green,
        }
    }
}

/// The output form of `--diagnostics`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DiagnosticFormat {
    /// Text for a terminal, with source snippets.
    #[default]
    Human,
    /// A JSON array.
    Json,
    /// A SARIF 2.1.0 log.
    Sarif,
}

impl DiagnosticFormat {
    /// Returns the format for a `--diagnostics` value: `human`, `json` or
    /// `sarif`.
    pub fn parse(value: &str) -> Option<Self> {
        weavon_ast::match_name! { value,
            "human" => Some(Self::Human),
            "json" => Some(Self::Json),
            "sarif" => Some(Self::Sarif),
            _ => None,
        }
    }
}

/// A secondary span with a label, for example the first definition of a
/// duplicate identifier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabeledSpan {
    /// The span.
    pub span: ByteSpan,
    /// The text to show at the span.
    pub label: String,
}

/// One message about the input or the conversion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// The stable rule code, for example `unknown-extension`.
    pub code: String,
    /// The severity.
    pub severity: Severity,
    /// The message.
    pub message: String,
    /// The span that caused the diagnostic.
    pub primary: Option<ByteSpan>,
    /// Related spans.
    pub secondary: Vec<LabeledSpan>,
    /// An explanation of a possible fix.
    pub help: Option<String>,
    /// The replacement text that fixes the problem, for example the nearest
    /// known name.
    pub suggestion: Option<String>,
}

impl Diagnostic {
    /// Makes a diagnostic with no span.
    pub fn new(code: impl Into<String>, severity: Severity, message: impl Into<String>) -> Self {
        Diagnostic {
            code: code.into(),
            severity,
            message: message.into(),
            primary: None,
            secondary: Vec::new(),
            help: None,
            suggestion: None,
        }
    }

    /// Makes an error.
    pub fn error(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(code, Severity::Error, message)
    }

    /// Makes a warning.
    pub fn warning(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(code, Severity::Warning, message)
    }

    /// Makes an information message.
    pub fn info(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(code, Severity::Info, message)
    }

    /// Makes a hint.
    pub fn hint(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(code, Severity::Hint, message)
    }

    /// Sets the primary span.
    #[must_use]
    pub fn with_span(mut self, span: ByteSpan) -> Self {
        self.primary = Some(span);
        self
    }

    /// Adds a secondary span with a label.
    #[must_use]
    pub fn with_secondary(mut self, span: ByteSpan, label: impl Into<String>) -> Self {
        self.secondary.push(LabeledSpan {
            span,
            label: label.into(),
        });
        self
    }

    /// Sets the help text.
    #[must_use]
    pub fn with_help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }

    /// Sets the suggested replacement.
    #[must_use]
    pub fn with_suggestion(mut self, suggestion: impl Into<String>) -> Self {
        self.suggestion = Some(suggestion.into());
        self
    }

    /// Returns the diagnostic with the part of the input that it is about.
    pub fn with_loc(self, loc: Loc) -> DiagnosticEntry {
        DiagnosticEntry::from(self).with_loc(loc)
    }

    /// Returns the diagnostic with the change that removes the problem.
    pub fn with_fix(self, fix: DiagnosticFix) -> DiagnosticEntry {
        DiagnosticEntry::from(self).with_fix(fix)
    }
}

/// Returns the name to show for a file. Standard input has no name.
fn display_name(name: &str) -> &str {
    if name.is_empty() { "<stdin>" } else { name }
}

/// One character for each control character, so that the marker line under
/// a source line stays in its column.
fn terminal_char(c: char) -> Option<char> {
    match c {
        '\n' | '\t' => None,
        '\0'..='\u{1f}' => char::from_u32(0x2400 + u32::from(c)),
        '\u{7f}' => Some('\u{2421}'),
        '\u{80}'..='\u{9f}' => Some(char::REPLACEMENT_CHARACTER),
        _ => None,
    }
}

/// Returns `text` with each control character other than a line break and
/// a tab replaced by one visible character, so that a message or a file name
/// from a document cannot control the terminal.
pub fn terminal_text(text: &str) -> Cow<'_, str> {
    if text.chars().all(|c| terminal_char(c).is_none()) {
        return Cow::Borrowed(text);
    }
    Cow::Owned(
        text.chars()
            .map(|c| terminal_char(c).unwrap_or(c))
            .collect(),
    )
}

/// Returns `bytes` with the same pictures as [`terminal_text`] for each
/// control character, and each other byte kept. A byte in `0x80..=0x9F`
/// that is not part of a UTF-8 character becomes U+FFFD, because a terminal
/// in an 8-bit mode reads such a byte as a control character.
pub fn terminal_bytes(bytes: &[u8]) -> Cow<'_, [u8]> {
    let mut out = Vec::new();
    let mut changed = false;
    for chunk in bytes.utf8_chunks() {
        let valid = terminal_text(chunk.valid());
        changed |= matches!(valid, Cow::Owned(_));
        out.extend_from_slice(valid.as_bytes());
        for &byte in chunk.invalid() {
            if (0x80..=0x9f).contains(&byte) {
                changed = true;
                out.extend_from_slice("\u{fffd}".as_bytes());
            } else {
                out.push(byte);
            }
        }
    }
    if changed {
        Cow::Owned(out)
    } else {
        Cow::Borrowed(bytes)
    }
}

// ---------------------------------------------------------------------------
// Human form

/// A color of [`TerminalText`]. Each color is bold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Paint {
    /// Bold with no color.
    Bold,
    /// Errors.
    Red,
    /// Warnings.
    Yellow,
    /// Information.
    Cyan,
    /// Hints.
    Green,
    /// The gutter and the secondary spans.
    Blue,
}

impl Paint {
    fn code(self) -> &'static str {
        match self {
            Paint::Bold => "\x1b[1m",
            Paint::Red => "\x1b[1;31m",
            Paint::Yellow => "\x1b[1;33m",
            Paint::Cyan => "\x1b[1;36m",
            Paint::Green => "\x1b[1;32m",
            Paint::Blue => "\x1b[1;34m",
        }
    }
}

const RESET: &str = "\x1b[0m";

/// Text for a terminal. Each control character of the text, other than a
/// line break and a tab, shows as one visible character, as in
/// [`terminal_text`]. So the only escape sequences in the text are the
/// codes of [`Paint`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TerminalText {
    text: String,
    color: bool,
}

impl TerminalText {
    /// Returns empty text. With `color`, [`TerminalText::paint`] adds the
    /// codes of its color.
    pub fn new(color: bool) -> TerminalText {
        TerminalText {
            text: String::new(),
            color,
        }
    }

    /// Adds `text` with no color.
    pub fn push(&mut self, text: &str) {
        self.text.push_str(&terminal_text(text));
    }

    /// Adds `text` in the color `paint`.
    pub fn paint(&mut self, paint: Paint, text: &str) {
        if self.color {
            self.text.push_str(paint.code());
            self.push(text);
            self.text.push_str(RESET);
        } else {
            self.push(text);
        }
    }

    /// Returns the text with its color codes.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Returns the text with its color codes.
    pub fn into_string(self) -> String {
        self.text
    }
}

impl std::fmt::Write for TerminalText {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        self.push(text);
        Ok(())
    }
}

/// Writes diagnostics as text for a terminal, in the style of `rustc`.
///
/// Each diagnostic has a header line, then a snippet with a line number
/// gutter for each span that the source map knows. A `^~~~` line marks the
/// primary span and a `----` line marks a secondary span. With `color`, the
/// text has ANSI color codes.
///
/// ```text
/// warning[unknown-extension]: unknown extension 'fenced-divs'
///  --> doc.md:1:10
///   |
/// 1 | markdown+fenced-divs
///   |          ^~~~~~~~~~~
///   = help: Pandoc extension names use '_'
///   = suggestion: fenced_divs
/// ```
///
/// Each control character of a message or a file name shows as one visible
/// character, so the text cannot control a terminal:
///
/// ```
/// use weavon_core::{Diagnostic, SourceMap, render_human};
///
/// let warning = Diagnostic::warning("w", "a\u{1b}[2Jb");
/// let text: String = render_human(&[warning], &SourceMap::new(), false);
/// assert_eq!(text, "warning[w]: a\u{241b}[2Jb\n");
/// ```
pub fn render_human(diagnostics: &[Diagnostic], sources: &SourceMap, color: bool) -> String {
    render_terminal(diagnostics, sources, color).into_string()
}

/// Writes diagnostics as [`render_human`] does, as [`TerminalText`].
pub fn render_terminal(
    diagnostics: &[Diagnostic],
    sources: &SourceMap,
    color: bool,
) -> TerminalText {
    let mut out = TerminalText::new(color);
    for (index, diagnostic) in diagnostics.iter().enumerate() {
        if index > 0 {
            out.push("\n");
        }
        render_one_human(&mut out, diagnostic, sources);
    }
    out
}

fn render_one_human(out: &mut TerminalText, diagnostic: &Diagnostic, sources: &SourceMap) {
    let severity = diagnostic.severity;
    let title = if diagnostic.code.is_empty() {
        severity.as_str().to_owned()
    } else {
        weavon_ast::join_text!(severity.as_str(), "[", diagnostic.code, "]")
    };
    out.paint(severity.paint(), &title);
    out.paint(
        Paint::Bold,
        &weavon_ast::join_text!(": ", diagnostic.message),
    );
    out.push("\n");

    let primary = diagnostic
        .primary
        .and_then(|span| sources.lookup_range(span));
    let secondary: Vec<(SourceRange, &str)> = diagnostic
        .secondary
        .iter()
        .filter_map(|labeled| {
            sources
                .lookup_range(labeled.span)
                .map(|range| (range, labeled.label.as_str()))
        })
        .collect();
    let widest_line = primary
        .iter()
        .chain(secondary.iter().map(|(range, _)| range))
        .map(|range| range.start.line)
        .max()
        .unwrap_or(0);
    let pad = " ".repeat(widest_line.to_string().len());

    if let Some(range) = &primary {
        let marker = Marker {
            first: '^',
            rest: '~',
            paint: severity.paint(),
        };
        render_snippet(out, sources, range, "-->", marker, "", &pad);
    }
    for (range, label) in &secondary {
        let marker = Marker {
            first: '-',
            rest: '-',
            paint: Paint::Blue,
        };
        render_snippet(out, sources, range, ":::", marker, label, &pad);
    }
    for (name, text) in [
        ("help", &diagnostic.help),
        ("suggestion", &diagnostic.suggestion),
    ] {
        if let Some(text) = text {
            let _ = write!(out, "{pad} ");
            out.paint(Paint::Blue, "=");
            let _ = writeln!(out, " {name}: {text}");
        }
    }
}

fn snippet_text(c: char) -> Option<Cow<'static, str>> {
    match c {
        '\t' => Some(Cow::Borrowed("    ")),
        c if reorders_or_hides_text(c) => Some(Cow::Owned(format!("\\u{{{:X}}}", u32::from(c)))),
        _ => None,
    }
}

fn reorders_or_hides_text(c: char) -> bool {
    let bidi_format = matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
    let zero_width = matches!(c, '\u{200B}' | '\u{2060}' | '\u{FEFF}');
    let tag = matches!(c, '\u{E0000}'..='\u{E007F}');
    bidi_format || zero_width || tag
}

#[derive(Clone, Copy)]
struct Marker {
    first: char,
    rest: char,
    paint: Paint,
}

fn render_snippet(
    out: &mut TerminalText,
    sources: &SourceMap,
    range: &SourceRange,
    arrow: &str,
    marker: Marker,
    label: &str,
    pad: &str,
) {
    out.push(pad);
    out.paint(Paint::Blue, arrow);
    let _ = writeln!(
        out,
        " {}:{}:{}",
        display_name(&range.file_name),
        range.start.line,
        range.start.col
    );
    let bar = |out: &mut TerminalText| {
        out.push(pad);
        out.push(" ");
        out.paint(Paint::Blue, "|");
    };
    bar(out);
    out.push("\n");
    let line = sources
        .line_text(range.byte_span.file, range.start.line)
        .unwrap_or("");
    let shown = line.chars().fold(String::new(), |mut shown, c| {
        match snippet_text(c) {
            Some(text) => shown.push_str(&text),
            None => shown.push(c),
        }
        shown
    });
    let number = format!("{:>width$}", range.start.line, width = pad.len());
    out.paint(Paint::Blue, &number);
    out.push(" ");
    out.paint(Paint::Blue, "|");
    let _ = writeln!(out, " {}", shown.trim_end());

    // The marker starts at the start column and ends at the end column, or
    // at the end of the line for a span over more than one line.
    let start_char = (range.start.col as usize).saturating_sub(1);
    let line_chars = line.chars().count();
    let end_char = if range.end.line == range.start.line {
        (range.end.col as usize).saturating_sub(1)
    } else {
        line_chars
    };
    let width_of = |from: usize, to: usize| -> usize {
        line.chars()
            .skip(from)
            .take(to.saturating_sub(from))
            .map(|c| {
                snippet_text(c).map_or_else(
                    || weavon_layout::char_width(terminal_char(c).unwrap_or(c)),
                    |text| text.len(),
                )
            })
            .sum()
    };
    let indent = width_of(0, start_char) + start_char.saturating_sub(line_chars);
    let length = width_of(start_char, end_char).max(1);
    let mut underline = String::with_capacity(length);
    underline.push(marker.first);
    underline.extend(std::iter::repeat_n(marker.rest, length - 1));
    bar(out);
    out.push(" ");
    out.push(&" ".repeat(indent));
    out.paint(marker.paint, &underline);
    if !label.is_empty() {
        out.push(" ");
        out.paint(marker.paint, label);
    }
    out.push("\n");
}

// ---------------------------------------------------------------------------
// JSON form

fn json_location(range: &SourceRange) -> Json {
    Json::Object(vec![
        ("file", Json::string(&range.file_name)),
        ("start_line", Json::Number(range.start.line.into())),
        ("start_col", Json::Number(range.start.col.into())),
        ("end_line", Json::Number(range.end.line.into())),
        ("end_col", Json::Number(range.end.col.into())),
    ])
}

/// Writes diagnostics as one JSON array on one line, with a final newline.
///
/// Each element has the keys `code`, `severity`, `message`, `location`,
/// `secondary`, `help` and `suggestion`, in this order. A `location` has the
/// keys `file`, `start_line`, `start_col`, `end_line` and `end_col`. Lines and
/// columns start at 1, and columns count characters. A missing location, help
/// or suggestion is `null`. Each element of `secondary` has a `location` and
/// a `label`.
pub fn render_json(diagnostics: &[Diagnostic], sources: &SourceMap) -> String {
    let items = diagnostics
        .iter()
        .map(|diagnostic| {
            let secondary = diagnostic
                .secondary
                .iter()
                .map(|labeled| secondary_json(sources, Some(labeled.span), None, &labeled.label))
                .collect();
            diagnostic_json(
                diagnostic,
                sources,
                Vec::new(),
                secondary,
                diagnostic.suggestion.as_deref(),
            )
        })
        .collect();
    Json::Array(items).render_line()
}

fn secondary_json(
    sources: &SourceMap,
    span: Option<ByteSpan>,
    loc: Option<&Loc>,
    label: &str,
) -> Json {
    let location = span
        .and_then(|span| sources.lookup_range(span))
        .map_or(Json::Null, |range| json_location(&range));
    let mut fields = vec![("location", location)];
    if let Some(loc) = loc {
        fields.push(("loc", Json::String(loc.to_string())));
    }
    fields.push(("label", Json::string(label)));
    Json::Object(fields)
}

fn diagnostic_json(
    diagnostic: &Diagnostic,
    sources: &SourceMap,
    after_message: Vec<(&'static str, Json)>,
    secondary: Vec<Json>,
    suggestion: Option<&str>,
) -> Json {
    let location = diagnostic
        .primary
        .and_then(|span| sources.lookup_range(span))
        .map_or(Json::Null, |range| json_location(&range));
    let mut fields = vec![
        ("code", Json::string(&diagnostic.code)),
        ("severity", Json::string(diagnostic.severity.as_str())),
        ("message", Json::string(&diagnostic.message)),
    ];
    fields.extend(after_message);
    fields.extend([
        ("location", location),
        ("secondary", Json::Array(secondary)),
        ("help", Json::optional(diagnostic.help.as_deref())),
        ("suggestion", Json::optional(suggestion)),
    ]);
    Json::Object(fields)
}

// ---------------------------------------------------------------------------
// SARIF form

/// The JSON schema of SARIF 2.1.0.
pub const SARIF_SCHEMA: &str = "https://json.schemastore.org/sarif-2.1.0.json";

/// Returns a relative URI reference for a file name. Each byte outside the
/// RFC 3986 unreserved set and `/` gets a percent escape. A backslash
/// becomes `/`.
fn file_uri(name: &str) -> String {
    if name.is_empty() {
        return "stdin".to_owned();
    }
    let mut uri = String::with_capacity(name.len());
    for byte in name.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                uri.push(byte as char);
            }
            b'\\' => uri.push('/'),
            byte => {
                let _ = write!(uri, "%{byte:02X}");
            }
        }
    }
    uri
}

fn sarif_location(range: &SourceRange, label: Option<&str>) -> Json {
    let mut fields = vec![(
        "physicalLocation",
        Json::Object(vec![
            (
                "artifactLocation",
                Json::Object(vec![("uri", Json::String(file_uri(&range.file_name)))]),
            ),
            (
                "region",
                Json::Object(vec![
                    ("startLine", Json::Number(range.start.line.into())),
                    ("startColumn", Json::Number(range.start.col.into())),
                    ("endLine", Json::Number(range.end.line.into())),
                    ("endColumn", Json::Number(range.end.col.into())),
                ]),
            ),
        ]),
    )];
    if let Some(label) = label {
        fields.push(("message", Json::Object(vec![("text", Json::string(label))])));
    }
    Json::Object(fields)
}

/// Writes diagnostics as a SARIF 2.1.0 log with one run, on one line with a
/// final newline.
///
/// The tool driver is `weavon` with the version `tool_version`. The rules
/// are the distinct codes in name order, and each result refers to its rule
/// by `ruleId` and `ruleIndex`. Columns count Unicode code points, so the run
/// sets `columnKind` to `unicodeCodePoints`. The help text and the
/// suggestion go in the `properties` of the result.
pub fn render_sarif(diagnostics: &[Diagnostic], sources: &SourceMap, tool_version: &str) -> String {
    let mut codes: Vec<&str> = diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect();
    codes.sort_cold();
    codes.dedup();
    let rules = codes
        .iter()
        .map(|code| Json::Object(vec![("id", Json::string(code))]))
        .collect();
    let results = diagnostics
        .iter()
        .map(|diagnostic| {
            let rule_index = codes
                .binary_search(&diagnostic.code.as_str())
                .unwrap_or_default();
            let locations = diagnostic
                .primary
                .and_then(|span| sources.lookup_range(span))
                .map(|range| sarif_location(&range, None))
                .into_iter()
                .collect();
            let mut fields = vec![
                ("ruleId", Json::string(&diagnostic.code)),
                ("ruleIndex", Json::Number(rule_index as u64)),
                ("level", Json::string(diagnostic.severity.sarif_level())),
                (
                    "message",
                    Json::Object(vec![("text", Json::string(&diagnostic.message))]),
                ),
                ("locations", Json::Array(locations)),
            ];
            let related: Vec<Json> = diagnostic
                .secondary
                .iter()
                .filter_map(|labeled| {
                    sources
                        .lookup_range(labeled.span)
                        .map(|range| sarif_location(&range, Some(&labeled.label)))
                })
                .collect();
            if !related.is_empty() {
                fields.push(("relatedLocations", Json::Array(related)));
            }
            let mut properties = Vec::new();
            if let Some(help) = &diagnostic.help {
                properties.push(("help", Json::string(help)));
            }
            if let Some(suggestion) = &diagnostic.suggestion {
                properties.push(("suggestion", Json::string(suggestion)));
            }
            if !properties.is_empty() {
                fields.push(("properties", Json::Object(properties)));
            }
            Json::Object(fields)
        })
        .collect();
    Json::Object(vec![
        ("$schema", Json::string(SARIF_SCHEMA)),
        ("version", Json::string("2.1.0")),
        (
            "runs",
            Json::Array(vec![Json::Object(vec![
                (
                    "tool",
                    Json::Object(vec![(
                        "driver",
                        Json::Object(vec![
                            ("name", Json::string("weavon")),
                            ("version", Json::string(tool_version)),
                            ("rules", Json::Array(rules)),
                        ]),
                    )]),
                ),
                ("columnKind", Json::string("unicodeCodePoints")),
                ("results", Json::Array(results)),
            ])]),
        ),
    ])
    .render_line()
}

// ---------------------------------------------------------------------------
// Name suggestions

/// Returns the lowercase form of a name with `-` in place of `_`.
fn normalize_name(name: &str) -> Vec<char> {
    name.chars()
        .flat_map(char::to_lowercase)
        .map(|c| if c == '-' { '_' } else { c })
        .collect()
}

/// Returns the optimal string alignment distance: the number of character
/// insertions, deletions, substitutions and swaps of two adjacent
/// characters that change `a` into `b`.
fn osa_distance(a: &[char], b: &[char]) -> usize {
    let width = b.len() + 1;
    // Three rows: two rows back, one row back, and the current row.
    let mut rows = vec![0usize; width * 3];
    if let Some(first_row) = rows.get_mut(..width) {
        for (j, cell) in first_row.iter_mut().enumerate() {
            *cell = j;
        }
    }
    let at = |r: &[usize], idx: usize| r.get(idx).copied().unwrap_or(0);
    for (idx_a, &ca) in a.iter().enumerate() {
        let i = idx_a + 1;
        let current = (i % 3) * width;
        let previous = ((i - 1) % 3) * width;
        let before = ((i + 1) % 3) * width;
        if let Some(slot) = rows.get_mut(current) {
            *slot = i;
        }
        for (idx_b, &cb) in b.iter().enumerate() {
            let j = idx_b + 1;
            let cost = usize::from(ca != cb);
            let mut best = (at(&rows, previous + j) + 1)
                .min(at(&rows, current + j - 1) + 1)
                .min(at(&rows, previous + j - 1) + cost);
            if idx_a > 0
                && idx_b > 0
                && Some(&ca) == b.get(idx_b - 1)
                && a.get(idx_a - 1) == Some(&cb)
            {
                best = best.min(at(&rows, before + j - 2) + 1);
            }
            if let Some(slot) = rows.get_mut(current + j) {
                *slot = best;
            }
        }
    }
    at(&rows, (a.len() % 3) * width + b.len())
}

/// Returns the known name that is nearest to `input`, for a "did you mean?"
/// hint.
///
/// The comparison ignores letter case and treats `-` and `_` as equal. A
/// candidate that is equal to `input` in this form wins. Otherwise the
/// candidate with the smallest optimal string alignment distance wins, if
/// the distance is at most `max(2, n / 3)` for an input of `n` characters.
/// The first candidate wins a tie. For example, `fenced-divs` gives
/// `fenced_divs` and `embed-resource` gives `embed-resources`.
pub fn did_you_mean<'a>(
    input: &str,
    candidates: impl IntoIterator<Item = &'a str>,
) -> Option<&'a str> {
    let wanted = normalize_name(input);
    if wanted.is_empty() {
        return None;
    }
    let limit = (wanted.len() / 3).max(2);
    let mut best: Option<(usize, &'a str)> = None;
    for candidate in candidates {
        let normalized = normalize_name(candidate);
        if normalized == wanted {
            return Some(candidate);
        }
        // The distance is at least the difference of the lengths.
        if normalized.len().abs_diff(wanted.len()) > limit {
            continue;
        }
        let distance = osa_distance(&wanted, &normalized);
        if distance <= limit && best.is_none_or(|(known, _)| distance < known) {
            best = Some((distance, candidate));
        }
    }
    best.map(|(_, candidate)| candidate)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::write_json_string;
    use crate::spans::FileId;

    fn sample() -> (SourceMap, Vec<Diagnostic>) {
        let mut map = SourceMap::new();
        let file = map.add_file("doc.md", "# Title\n\nSee [x](#nosuch) \"here\".\n");
        let diagnostics = vec![
            Diagnostic::warning("broken-anchor", "no heading has the id 'nosuch'")
                .with_span(ByteSpan::new(file, 17, 24))
                .with_secondary(ByteSpan::new(file, 0, 7), "the nearest heading")
                .with_help("check the identifier")
                .with_suggestion("#title"),
            Diagnostic::error("io", "cannot read \"a\\b\"\n\u{1}"),
        ];
        (map, diagnostics)
    }

    #[test]
    fn parses_each_diagnostic_format() {
        assert_eq!(
            DiagnosticFormat::parse("human"),
            Some(DiagnosticFormat::Human)
        );
        assert_eq!(
            DiagnosticFormat::parse("json"),
            Some(DiagnosticFormat::Json)
        );
        assert_eq!(
            DiagnosticFormat::parse("sarif"),
            Some(DiagnosticFormat::Sarif)
        );
        assert_eq!(DiagnosticFormat::parse("xml"), None);
    }

    #[test]
    fn the_builder_sets_each_field() {
        let span = ByteSpan::new(FileId(0), 1, 2);
        let diagnostic = Diagnostic::hint("c", "m")
            .with_span(span)
            .with_secondary(span, "l")
            .with_help("h")
            .with_suggestion("s");
        assert_eq!(diagnostic.severity, Severity::Hint);
        assert_eq!(diagnostic.primary, Some(span));
        assert_eq!(
            diagnostic.secondary,
            [LabeledSpan {
                span,
                label: "l".into()
            }]
        );
        assert_eq!(diagnostic.help.as_deref(), Some("h"));
        assert_eq!(diagnostic.suggestion.as_deref(), Some("s"));
        assert_eq!(Diagnostic::info("c", "m").severity, Severity::Info);
        assert_eq!(Diagnostic::error("c", "m").severity, Severity::Error);
    }

    #[test]
    fn renders_human_text_with_snippets() {
        let (map, diagnostics) = sample();
        let expected = "\
warning[broken-anchor]: no heading has the id 'nosuch'
 --> doc.md:3:9
  |
3 | See [x](#nosuch) \"here\".
  |         ^~~~~~~
 ::: doc.md:1:1
  |
1 | # Title
  | ------- the nearest heading
  = help: check the identifier
  = suggestion: #title

error[io]: cannot read \"a\\b\"\n\u{2401}
";
        assert_eq!(render_human(&diagnostics, &map, false), expected);
    }

    #[test]
    fn the_bytes_of_a_stream_show_each_control_character_as_a_picture() {
        let mut controls = Vec::new();
        let mut pictures = String::new();
        for c in ('\0'..='\u{9f}').filter(|c| c.is_control() && !matches!(c, '\n' | '\t')) {
            let mut utf8 = [0; 2];
            controls.extend_from_slice(c.encode_utf8(&mut utf8).as_bytes());
            pictures.push(terminal_char(c).unwrap_or(c));
        }
        assert_eq!(&*terminal_bytes(&controls), pictures.as_bytes());
        assert_eq!(&*terminal_bytes(b"\x9b[2J"), "\u{fffd}[2J".as_bytes());
        assert_eq!(&*terminal_bytes(b"\xe2\x82"), b"\xe2\xef\xbf\xbd");
        for kept in [
            &b"a\tb\nc"[..],
            "\u{e9}\u{20ac}".as_bytes(),
            b"caf\xe9 \xff",
        ] {
            assert!(matches!(terminal_bytes(kept), Cow::Borrowed(bytes) if bytes == kept));
        }
    }

    #[test]
    fn each_control_character_of_a_diagnostic_shows_as_one_visible_character() {
        let controls: String = ('\0'..='\u{9f}')
            .filter(|c| c.is_control() && *c != '\n')
            .collect();
        let mut map = SourceMap::new();
        let line = format!("x{controls}y");
        let file = map.add_file(format!("a{controls}.md"), format!("{line}\n"));
        let at_y = u32::try_from(line.len() - 1).unwrap_or(0);
        let diagnostic = Diagnostic::warning("c", format!("m{controls}"))
            .with_span(ByteSpan::new(file, at_y, at_y + 1))
            .with_secondary(ByteSpan::new(file, 0, 1), &controls)
            .with_help(&controls)
            .with_suggestion(&controls);
        let colors = [
            Paint::Blue.code(),
            Paint::Bold.code(),
            RESET,
            Paint::Yellow.code(),
        ];
        for color in [false, true] {
            let text = colors.iter().fold(
                render_human(std::slice::from_ref(&diagnostic), &map, color),
                |text, code| text.replace(code, ""),
            );
            let raw: Vec<char> = text
                .chars()
                .filter(|c| c.is_control() && !matches!(c, '\n' | '\t'))
                .collect();
            assert!(raw.is_empty(), "{raw:?} in {text}");
            let lines: Vec<&str> = text.lines().collect();
            let snippet = lines.iter().position(|l| l.ends_with('y')).unwrap_or(0);
            let column = |l: &str, mark: char| l.chars().position(|c| c == mark);
            assert_eq!(
                column(lines[snippet], 'y'),
                column(lines[snippet + 1], '^'),
                "{text}"
            );
        }
        let json = render_json(&[diagnostic], &map);
        assert!(json.trim_end().chars().all(|c| !c.is_control()), "{json}");
    }

    #[test]
    fn human_text_marks_a_span_over_lines_to_the_end_of_the_first_line() {
        let mut map = SourceMap::new();
        let file = map.add_file("", "ab\tcd\nef\n");
        let diagnostic = Diagnostic::error("", "m").with_span(ByteSpan::new(file, 3, 7));
        let expected = "\
error: m
 --> <stdin>:1:4
  |
1 | ab    cd
  |       ^~
";
        assert_eq!(render_human(&[diagnostic], &map, false), expected);
    }

    #[test]
    fn a_snippet_shows_bidirectional_and_tag_characters_as_code_points() {
        let mut map = SourceMap::new();
        let file = map.add_file("doc.md", "a\u{202e}b <x>\n\u{e0061}c\n");
        let after_override = Diagnostic::warning("c", "m").with_span(ByteSpan::new(file, 6, 9));
        let on_tag = Diagnostic::warning("c", "m").with_span(ByteSpan::new(file, 10, 14));
        let expected = r"warning[c]: m
 --> doc.md:1:5
  |
1 | a\u{202E}b <x>
  |            ^~~

warning[c]: m
 --> doc.md:2:1
  |
2 | \u{E0061}c
  | ^~~~~~~~~
";
        assert_eq!(
            render_human(&[after_override, on_tag], &map, false),
            expected
        );
    }

    #[test]
    fn human_text_with_color_has_ansi_codes() {
        let (map, diagnostics) = sample();
        let text = render_human(&diagnostics[..1], &map, true);
        assert!(text.starts_with("\x1b[1;33mwarning[broken-anchor]\x1b[0m"));
        assert!(text.contains("\x1b[1;34m-->\x1b[0m"));
        assert!(text.contains("\x1b[1;33m^~~~~~~\x1b[0m"));
    }

    #[test]
    fn renders_a_json_array() {
        let (map, diagnostics) = sample();
        let expected = concat!(
            r#"[{"code":"broken-anchor","severity":"warning","#,
            r#""message":"no heading has the id 'nosuch'","#,
            r#""location":{"file":"doc.md","start_line":3,"start_col":9,"end_line":3,"end_col":16},"#,
            r#""secondary":[{"location":{"file":"doc.md","start_line":1,"start_col":1,"end_line":1,"end_col":8},"label":"the nearest heading"}],"#,
            r##""help":"check the identifier","suggestion":"#title"},"##,
            r#"{"code":"io","severity":"error","message":"cannot read \"a\\b\"\n\u0001","#,
            r#""location":null,"secondary":[],"help":null,"suggestion":null}]"#,
            "\n"
        );
        assert_eq!(render_json(&diagnostics, &map), expected);
        assert_eq!(render_json(&[], &map), "[]\n");
    }

    #[test]
    fn escapes_json_strings_as_rfc_8259_requires() {
        let mut out = String::new();
        write_json_string(&mut out, "q\"b\\n\n\r\t\u{8}\u{c}\u{1f}é\u{2028}");
        assert_eq!(
            out,
            r#""q\"b\\n\n\r\t\b\f\u001fé"#.to_owned() + "\u{2028}\""
        );
    }

    #[test]
    fn renders_a_sarif_2_1_0_log() {
        let (mut map, diagnostics) = sample();
        let spaced = map.add_file("dir\\a b.md", "x");
        let mut diagnostics = diagnostics;
        diagnostics
            .push(Diagnostic::hint("broken-anchor", "m").with_span(ByteSpan::new(spaced, 0, 1)));
        let sarif = render_sarif(&diagnostics, &map, env!("CARGO_PKG_VERSION"));
        let value: serde_json::Value = serde_json::from_str(&sarif).unwrap();
        assert_eq!(value["$schema"], SARIF_SCHEMA);
        assert_eq!(value["version"], "2.1.0");
        let run = &value["runs"][0];
        assert_eq!(run["tool"]["driver"]["name"], "weavon");
        assert_eq!(run["tool"]["driver"]["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(
            run["tool"]["driver"]["rules"],
            serde_json::json!([{"id": "broken-anchor"}, {"id": "io"}])
        );
        let first = &run["results"][0];
        assert_eq!(first["ruleId"], "broken-anchor");
        assert_eq!(first["ruleIndex"], 0);
        assert_eq!(first["level"], "warning");
        assert_eq!(first["message"]["text"], "no heading has the id 'nosuch'");
        let location = &first["locations"][0]["physicalLocation"];
        assert_eq!(location["artifactLocation"]["uri"], "doc.md");
        assert_eq!(
            location["region"],
            serde_json::json!({"startLine": 3, "startColumn": 9, "endLine": 3, "endColumn": 16})
        );
        assert_eq!(
            first["relatedLocations"][0]["message"]["text"],
            "the nearest heading"
        );
        assert_eq!(first["properties"]["suggestion"], "#title");
        let second = &run["results"][1];
        assert_eq!(second["ruleIndex"], 1);
        assert_eq!(second["level"], "error");
        assert_eq!(second["locations"], serde_json::json!([]));
        assert!(second.get("properties").is_none());
        let third = &run["results"][2];
        assert_eq!(third["level"], "note");
        assert_eq!(
            third["locations"][0]["physicalLocation"]["artifactLocation"]["uri"],
            "dir/a%20b.md"
        );
        assert!(sarif.ends_with("}\n"));
    }

    #[test]
    fn suggests_the_nearest_name() {
        let extensions = ["fenced_divs", "fenced_code_blocks", "smart", "emoji"];
        assert_eq!(did_you_mean("fenced-divs", extensions), Some("fenced_divs"));
        assert_eq!(did_you_mean("FENCED_DIVS", extensions), Some("fenced_divs"));
        assert_eq!(did_you_mean("smrat", extensions), Some("smart"));
        assert_eq!(did_you_mean("smat", extensions), Some("smart"));
        assert_eq!(did_you_mean("emojis", extensions), Some("emoji"));
        assert_eq!(did_you_mean("tables", extensions), None);
        assert_eq!(did_you_mean("", extensions), None);
        let options = ["embed-resources", "standalone", "self-contained"];
        assert_eq!(
            did_you_mean("embed-resource", options),
            Some("embed-resources")
        );
        assert_eq!(did_you_mean("standlone", options), Some("standalone"));
        assert_eq!(did_you_mean("xyz", options), None);
    }

    #[test]
    fn an_exact_normalized_match_wins_over_a_nearer_spelling() {
        assert_eq!(did_you_mean("a-b", ["a_c", "A_B"]), Some("A_B"));
        assert_eq!(did_you_mean("abcd", ["abce", "abcf"]), Some("abce"));
    }

    #[test]
    fn the_distance_counts_a_swap_as_one_edit() {
        let chars = |s: &str| s.chars().collect::<Vec<_>>();
        assert_eq!(osa_distance(&chars("ab"), &chars("ba")), 1);
        assert_eq!(osa_distance(&chars("kitten"), &chars("sitting")), 3);
        assert_eq!(osa_distance(&chars(""), &chars("abc")), 3);
        assert_eq!(osa_distance(&chars("ca"), &chars("abc")), 3);
    }

    #[test]
    fn renders_cjk_display_width_caret_alignment() {
        let cases = [
            (
                "ko.md",
                "앞에 한국어 텍스트가 많이 있을 때 [깨진링크](#없는-앵커) 확인.\n",
                "[깨진링크]",
            ),
            (
                "zh.md",
                "前面的中文说明文字在这里 [失效链接](#缺失) 结束。\n",
                "[失效链接]",
            ),
            (
                "ja.md",
                "先頭の日本語テキストの後ろに [リンク切れ](#無し) があります。\n",
                "[リンク切れ]",
            ),
        ];
        for (name, source, needle) in cases {
            let mut map = SourceMap::new();
            let file = map.add_file(name, source);
            let Some(start) = source.find(needle) else {
                unreachable!("needle in source");
            };
            let end = start + needle.len();
            let diag = Diagnostic::warning("broken-anchor", "missing anchor")
                .with_span(ByteSpan::new(file, start as u32, end as u32));
            let rendered = render_human(&[diag], &map, false);
            let lines: Vec<&str> = rendered.lines().collect();
            let Some(caret_line) = lines.iter().find(|l| l.contains('^')) else {
                unreachable!("caret line present");
            };
            let Some((_, after_bar)) = caret_line.split_once("| ") else {
                unreachable!("gutter separator");
            };
            let expected_indent: usize =
                source[..start].chars().map(weavon_layout::char_width).sum();
            let expected_len: usize = needle.chars().map(weavon_layout::char_width).sum();
            let expected_marker = format!(
                "{}^{}",
                " ".repeat(expected_indent),
                "~".repeat(expected_len - 1)
            );
            assert_eq!(after_bar, expected_marker, "misaligned caret for {name}");
        }
    }
}
