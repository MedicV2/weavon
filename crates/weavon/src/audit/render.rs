//! The text, JSON and SARIF 2.1.0 forms of a [`LossReport`].

use weavon_ast::SortCold as _;

use std::fmt::Write as _;

use weavon_core::diagnostics::SARIF_SCHEMA;
use weavon_core::{Paint, TerminalText};

use super::{LossEvent, LossLocation, LossReport, LossSeverity};

/// The version of the JSON form. A change that removes or renames a key
/// adds 1.
pub(super) const JSON_VERSION: u64 = 1;

// ---------------------------------------------------------------------------
// Text form

fn display_file(name: &str) -> &str {
    if name.is_empty() { "<stdin>" } else { name }
}

fn severity_paint(severity: LossSeverity) -> Paint {
    match severity {
        LossSeverity::Dropped => Paint::Red,
        LossSeverity::Degraded => Paint::Yellow,
        LossSeverity::Flattened => Paint::Cyan,
    }
}

/// Writes one line for each event, then the summary.
///
/// An event line is `FILE:LINE:COL: SEVERITY[CODE]: MESSAGE`. An event with no
/// location starts with `SEVERITY`.
pub(super) fn human(report: &LossReport, color: bool) -> TerminalText {
    let mut out = TerminalText::new(color);
    for event in &report.events {
        if let Some(location) = &event.location {
            let _ = write!(
                out,
                "{}:{}:{}: ",
                display_file(&location.file),
                location.start_line,
                location.start_col
            );
        }
        out.paint(severity_paint(event.severity), event.severity.as_str());
        let _ = writeln!(out, "[{}]: {}", event.code, event.message);
    }
    let summary = report.summary();
    if !report.events.is_empty() {
        out.push("\n");
    }
    out.paint(Paint::Bold, "Loss report");
    let _ = writeln!(
        out,
        " {} -> {}: {} event(s): {} dropped, {} degraded, {} flattened",
        report.source_format,
        report.target_format,
        summary.events,
        summary.dropped,
        summary.degraded,
        summary.flattened
    );
    if !summary.categories.is_empty() {
        let categories: Vec<String> = summary
            .categories
            .iter()
            .map(|(category, count)| weavon_ast::join_text!(category.as_str(), " ", count))
            .collect();
        let _ = writeln!(out, "Categories: {}", categories.join(", "));
    }
    let _ = writeln!(
        out,
        "Fidelity: {}/100 ({})",
        summary.fidelity_score, summary.status
    );
    out
}

// ---------------------------------------------------------------------------
// JSON value

/// A JSON value. Object keys keep their order, so the output is
/// deterministic.
enum Json {
    Null,
    Bool(bool),
    Number(u64),
    String(String),
    Array(Vec<Json>),
    Object(Vec<(&'static str, Json)>),
    /// An object with keys that are not static, for example category names.
    Map(Vec<(String, Json)>),
}

impl Json {
    fn string(text: &str) -> Json {
        Json::String(text.to_owned())
    }

    fn optional(text: Option<&str>) -> Json {
        text.map_or(Json::Null, Json::string)
    }

    fn write(&self, out: &mut String) {
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(value) => out.push_str(if *value { "true" } else { "false" }),
            Json::Number(number) => crate::util::push_u64(out, *number),
            Json::String(text) => crate::util::push_json_str(out, text),
            Json::Array(items) => {
                out.push('[');
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    item.write(out);
                }
                out.push(']');
            }
            Json::Object(fields) => {
                write_object(out, fields.iter().map(|(key, value)| (*key, value)));
            }
            Json::Map(fields) => {
                write_object(out, fields.iter().map(|(key, value)| (key.as_str(), value)));
            }
        }
    }

    fn render(&self) -> String {
        let mut out = String::new();
        self.write(&mut out);
        out.push('\n');
        out
    }
}

fn write_object<'a>(out: &mut String, fields: impl Iterator<Item = (&'a str, &'a Json)>) {
    out.push('{');
    for (index, (key, value)) in fields.enumerate() {
        if index > 0 {
            out.push(',');
        }
        crate::util::push_json_str(out, key);
        out.push(':');
        value.write(out);
    }
    out.push('}');
}

fn summary_json(report: &LossReport) -> Json {
    let summary = report.summary();
    let categories = summary
        .categories
        .iter()
        .map(|(category, count)| (category.as_str().to_owned(), Json::Number(*count as u64)))
        .collect();
    Json::Object(vec![
        ("events", Json::Number(summary.events as u64)),
        ("dropped", Json::Number(summary.dropped as u64)),
        ("degraded", Json::Number(summary.degraded as u64)),
        ("flattened", Json::Number(summary.flattened as u64)),
        ("categories", Json::Map(categories)),
        (
            "fidelity_score",
            Json::Number(u64::from(summary.fidelity_score)),
        ),
        ("status", Json::string(summary.status)),
    ])
}

fn location_json(location: &LossLocation) -> Json {
    Json::Object(vec![
        ("file", Json::string(&location.file)),
        ("start_line", Json::Number(location.start_line.into())),
        ("start_col", Json::Number(location.start_col.into())),
        ("end_line", Json::Number(location.end_line.into())),
        ("end_col", Json::Number(location.end_col.into())),
        (
            "precision",
            Json::string(if location.exact {
                "exact"
            } else {
                "approximate"
            }),
        ),
    ])
}

fn event_json(event: &LossEvent) -> Json {
    Json::Object(vec![
        ("code", Json::string(&event.code)),
        ("severity", Json::string(event.severity.as_str())),
        ("category", Json::string(event.category.as_str())),
        ("origin", Json::string(event.origin.as_str())),
        ("message", Json::string(&event.message)),
        ("subject", Json::optional(event.subject.as_deref())),
        (
            "node_path",
            event
                .node_path
                .as_ref()
                .map_or(Json::Null, |path| Json::String(path.to_string())),
        ),
        (
            "node_kind",
            event
                .node_kind
                .map_or(Json::Null, |kind| Json::String(format!("{kind:?}"))),
        ),
        (
            "location",
            event.location.as_ref().map_or(Json::Null, location_json),
        ),
        ("count", Json::Number(event.count.into())),
    ])
}

/// Writes the report as one JSON object on one line with a final newline.
///
/// The keys are `version`, `source_format`, `target_format`, `summary` and
/// `events`. The `summary` has `events`, `dropped`, `degraded`,
/// `flattened`, `categories` (an object of counts), `fidelity_score` and
/// `status`. Each event has `code`, `severity`, `category`, `origin`,
/// `message`, `subject`, `node_path` (for example `/0/1`), `node_kind`,
/// `location` and `count`. A `location` has `file`, `start_line`,
/// `start_col`, `end_line`, `end_col` and `precision` (`exact` or
/// `approximate`). A missing value is `null`.
pub(super) fn json(report: &LossReport) -> String {
    Json::Object(vec![
        ("version", Json::Number(JSON_VERSION)),
        ("source_format", Json::string(&report.source_format)),
        ("target_format", Json::string(&report.target_format)),
        ("summary", summary_json(report)),
        (
            "events",
            Json::Array(report.events.iter().map(event_json).collect()),
        ),
    ])
    .render()
}

// ---------------------------------------------------------------------------
// SARIF form

/// Returns a relative URI reference for a file name, as `weavon lint` does.
pub(super) fn file_uri(name: &str) -> String {
    if name.is_empty() {
        return "stdin".to_owned();
    }
    crate::util::file_uri_ref(name)
}

fn sarif_location(location: &LossLocation) -> Json {
    Json::Object(vec![(
        "physicalLocation",
        Json::Object(vec![
            (
                "artifactLocation",
                Json::Object(vec![("uri", Json::String(file_uri(&location.file)))]),
            ),
            (
                "region",
                Json::Object(vec![
                    ("startLine", Json::Number(location.start_line.into())),
                    ("startColumn", Json::Number(location.start_col.into())),
                    ("endLine", Json::Number(location.end_line.into())),
                    ("endColumn", Json::Number(location.end_col.into())),
                ]),
            ),
        ]),
    )])
}

/// Writes the report as a SARIF 2.1.0 log with one run, in the form of
/// `weavon lint --diagnostics sarif`, on one line with a final newline.
///
/// The rules are the distinct codes in name order. The `level` of a result
/// is `error` for a drop, `warning` for a degradation and `note` for a
/// flattened structure. The `properties` of a result have `lossSeverity`,
/// `category`, `origin`, `count` and, when known, `subject`, `nodePath`
/// and `precision`. The `properties` of the run have the formats and the
/// summary.
pub(super) fn sarif(report: &LossReport, tool_version: &str) -> String {
    let mut codes: Vec<&str> = report
        .events
        .iter()
        .map(|event| event.code.as_str())
        .collect();
    codes.sort_cold();
    codes.dedup();
    let rules = codes
        .iter()
        .map(|code| Json::Object(vec![("id", Json::string(code))]))
        .collect();
    let results = report
        .events
        .iter()
        .map(|event| {
            let rule_index = codes
                .binary_search(&event.code.as_str())
                .unwrap_or_default();
            let mut properties = vec![
                ("lossSeverity", Json::string(event.severity.as_str())),
                ("category", Json::string(event.category.as_str())),
                ("origin", Json::string(event.origin.as_str())),
                ("count", Json::Number(event.count.into())),
            ];
            if let Some(subject) = &event.subject {
                properties.push(("subject", Json::string(subject)));
            }
            if let Some(path) = &event.node_path {
                properties.push(("nodePath", Json::String(path.to_string())));
            }
            if let Some(location) = &event.location {
                properties.push(("exactLocation", Json::Bool(location.exact)));
            }
            Json::Object(vec![
                ("ruleId", Json::string(&event.code)),
                ("ruleIndex", Json::Number(rule_index as u64)),
                ("level", Json::string(event.severity.sarif_level())),
                (
                    "message",
                    Json::Object(vec![("text", Json::string(&event.message))]),
                ),
                (
                    "locations",
                    Json::Array(event.location.iter().map(sarif_location).collect()),
                ),
                ("properties", Json::Object(properties)),
            ])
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
                (
                    "properties",
                    Json::Object(vec![
                        ("sourceFormat", Json::string(&report.source_format)),
                        ("targetFormat", Json::string(&report.target_format)),
                        ("summary", summary_json(report)),
                    ]),
                ),
            ])]),
        ),
    ])
    .render()
}
