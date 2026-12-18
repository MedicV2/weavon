use super::{
    Diagnostic, LabeledSpan, Severity, location, optional, quoted, secondary_json, separator,
};
use crate::locator::Loc;
use crate::spans::{ByteSpan, SourceMap};

/// The change that removes the problem of a diagnostic.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct DiagnosticFix {
    /// One sentence that tells the user what to do.
    pub text: String,
    /// The change that a program can apply with no person, or `None` when
    /// the fix is for a person.
    pub kind: Option<FixKind>,
}

/// A change that a program can apply with no person.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum FixKind {
    /// Replace the source range of the primary span with `replace`.
    /// The JSON form writes it only when the span has a location.
    Edit {
        /// The new text of the range.
        replace: String,
    },
    /// Replace the command-line argument `from` with `to`. Use it only when
    /// exactly one argument is equal to `from`.
    Argument {
        /// One whole argument, as the user typed it.
        from: String,
        /// The argument that replaces `from`.
        to: String,
    },
}

impl DiagnosticFix {
    /// Returns a fix for a person, with the sentence `text`.
    pub fn new(text: impl Into<String>) -> Self {
        DiagnosticFix {
            text: text.into(),
            kind: None,
        }
    }

    /// Returns a fix that replaces the source range of the diagnostic with
    /// `replace`.
    pub fn edit(text: impl Into<String>, replace: impl Into<String>) -> Self {
        DiagnosticFix {
            text: text.into(),
            kind: Some(FixKind::Edit {
                replace: replace.into(),
            }),
        }
    }

    /// Returns a fix that replaces the argument `from` with `to`.
    pub fn argument(
        text: impl Into<String>,
        from: impl Into<String>,
        to: impl Into<String>,
    ) -> Self {
        DiagnosticFix {
            text: text.into(),
            kind: Some(FixKind::Argument {
                from: from.into(),
                to: to.into(),
            }),
        }
    }

    fn written_kind(&self, has_location: bool) -> Option<&FixKind> {
        self.kind
            .as_ref()
            .filter(|kind| has_location || !matches!(kind, FixKind::Edit { .. }))
    }

    fn write_json(&self, out: &mut String, has_location: bool) {
        out.push_str(",\"fix\":{\"text\":");
        quoted(out, &self.text);
        match self.written_kind(has_location) {
            Some(FixKind::Edit { replace }) => {
                out.push_str(",\"kind\":\"edit\",\"replace\":");
                quoted(out, replace);
            }
            Some(FixKind::Argument { from, to }) => {
                out.push_str(",\"kind\":\"argument\",\"from\":");
                quoted(out, from);
                out.push_str(",\"to\":");
                quoted(out, to);
            }
            None => {}
        }
        out.push('}');
    }
}

impl FixKind {
    fn new_text(&self) -> &str {
        match self {
            FixKind::Edit { replace: new } | FixKind::Argument { to: new, .. } => new,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Secondary {
    Span(LabeledSpan, Option<Loc>),
    Loc(Loc, String),
}

/// A diagnostic with the `loc` and `fix` fields of version `"1.0"` of the
/// `"weavon.diagnostics"` schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticEntry {
    diagnostic: Diagnostic,
    loc: Option<Loc>,
    fix: Option<DiagnosticFix>,
    secondary: Vec<Secondary>,
}

impl From<Diagnostic> for DiagnosticEntry {
    fn from(diagnostic: Diagnostic) -> Self {
        DiagnosticEntry {
            secondary: diagnostic
                .secondary
                .iter()
                .map(|labeled| Secondary::Span(labeled.clone(), None))
                .collect(),
            diagnostic,
            loc: None,
            fix: None,
        }
    }
}

impl DiagnosticEntry {
    /// Returns the diagnostic.
    pub fn diagnostic(&self) -> &Diagnostic {
        &self.diagnostic
    }

    /// Returns the part of the input that the diagnostic is about.
    pub fn loc(&self) -> Option<&Loc> {
        self.loc.as_ref()
    }

    /// Returns the change that removes the problem.
    pub fn fix(&self) -> Option<&DiagnosticFix> {
        self.fix.as_ref()
    }

    /// Sets the part of the input that the diagnostic is about. A
    /// diagnostic about an option or the command line has no `loc`.
    #[must_use]
    pub fn with_loc(mut self, loc: Loc) -> Self {
        self.loc = Some(loc);
        self
    }

    /// Sets the change that removes the problem. Also sets the help of the
    /// diagnostic to the text of the fix, and the suggestion to the new text
    /// of the kind. The suggestion is `None` when the fix has no kind, or
    /// when the fix is an edit and the diagnostic has no primary span.
    #[must_use]
    pub fn with_fix(mut self, fix: DiagnosticFix) -> Self {
        self.diagnostic.help = Some(fix.text.clone());
        self.diagnostic.suggestion = fix
            .written_kind(self.diagnostic.primary.is_some())
            .map(|kind| kind.new_text().to_owned());
        self.fix = Some(fix);
        self
    }

    /// Adds a secondary span with a label, and the part of the input that
    /// the span names when `loc` has one.
    #[must_use]
    pub fn with_secondary(
        mut self,
        span: ByteSpan,
        loc: Option<Loc>,
        label: impl Into<String>,
    ) -> Self {
        let labeled = LabeledSpan {
            span,
            label: label.into(),
        };
        self.diagnostic.secondary.push(labeled.clone());
        self.secondary.push(Secondary::Span(labeled, loc));
        self
    }

    /// Adds a secondary part of the input that has no span, for example a
    /// block of a PDF page. Only [`render_diagnostics_envelope`] writes it.
    #[must_use]
    pub fn with_secondary_loc(mut self, loc: Loc, label: impl Into<String>) -> Self {
        self.secondary.push(Secondary::Loc(loc, label.into()));
        self
    }
}

pub(super) fn write_diagnostic(
    out: &mut String,
    d: &Diagnostic,
    sources: &SourceMap,
    entry: Option<&DiagnosticEntry>,
) {
    separator(out);
    let range = d.primary.and_then(|span| sources.lookup_range(span));
    out.push_str("{\"code\":");
    quoted(out, &d.code);
    out.push_str(",\"severity\":");
    quoted(out, d.severity.as_str());
    out.push_str(",\"message\":");
    quoted(out, &d.message);
    let loc = entry.and_then(|e| e.loc.as_ref());
    let fix = entry.and_then(|e| e.fix.as_ref());
    if let Some(loc) = loc {
        out.push_str(",\"loc\":");
        quoted(out, &loc.to_string());
    }
    let mut suggestion = d.suggestion.as_deref();
    if let Some(fix) = fix {
        fix.write_json(out, range.is_some());
        suggestion = fix.written_kind(range.is_some()).map(FixKind::new_text);
    } else if loc.is_none() && d.severity == Severity::Error && d.code.starts_with("E_") {
        let record = crate::error::ErrorRecord::new(
            &d.code,
            &d.message,
            range.as_ref().map(|r| r.file_name.as_str()),
        );
        out.push_str(",\"schema_version\":1,\"address\":");
        optional(out, record.address);
        out.push_str(",\"fix\":");
        optional(out, record.fix);
    }
    out.push_str(",\"location\":");
    location(out, range.as_ref());
    out.push_str(",\"secondary\":[");
    if let Some(entry) = entry {
        for item in &entry.secondary {
            match item {
                Secondary::Span(labeled, loc) => secondary_json(
                    out,
                    sources,
                    Some(labeled.span),
                    loc.as_ref(),
                    &labeled.label,
                ),
                Secondary::Loc(loc, label) => secondary_json(out, sources, None, Some(loc), label),
            }
        }
    } else {
        for labeled in &d.secondary {
            secondary_json(out, sources, Some(labeled.span), None, &labeled.label);
        }
    }
    out.push_str("],\"help\":");
    optional(out, d.help.as_deref());
    out.push_str(",\"suggestion\":");
    optional(out, suggestion);
    out.push('}');
}

/// Writes the root object of version `"1.0"` of the `"weavon.diagnostics"`
/// schema of `docs/adr/0011-errors.md` on one line, with a final newline.
///
/// The object has the keys `schema`, `schema_version` and `diagnostics`.
/// Each element of `diagnostics` has the keys of [`render_json`], with
/// `loc` and then `fix` after `message` when the entry has them. A `fix`
/// has `text`, and `kind` with `replace`, or `kind` with `from` and `to`.
/// When the entry has a `fix`, `suggestion` is its `replace` or its `to`,
/// or `null` when the `fix` has neither. An item of `secondary` has `loc`
/// between `location` and `label` when the item has one.
///
/// [`render_json`]: super::render_json
pub fn render_diagnostics_envelope(entries: &[DiagnosticEntry], sources: &SourceMap) -> String {
    let mut out = String::from(
        "{\"schema\":\"weavon.diagnostics\",\"schema_version\":\"1.0\",\"diagnostics\":[",
    );
    for entry in entries {
        write_diagnostic(&mut out, &entry.diagnostic, sources, Some(entry));
    }
    out.push_str("]}\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagnostics::render_json;
    use crate::locator::PlainPath;
    use crate::spans::ByteSpan;
    use serde_json::{Value, json};

    fn parse(text: &str) -> Value {
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn the_unknown_writer_example_of_the_record_gives_an_argument_fix() {
        let entry = Diagnostic::error("E_UNKNOWN_WRITER", "Unknown output format 'htlm'").with_fix(
            DiagnosticFix::argument("Use the output format html.", "htlm", "html"),
        );
        let text = render_diagnostics_envelope(&[entry], &SourceMap::new());
        assert_eq!(
            text,
            concat!(
                r#"{"schema":"weavon.diagnostics","schema_version":"1.0","diagnostics":["#,
                r#"{"code":"E_UNKNOWN_WRITER","severity":"error","message":"Unknown output format 'htlm'","#,
                r#""fix":{"text":"Use the output format html.","kind":"argument","from":"htlm","to":"html"},"#,
                r#""location":null,"secondary":[],"help":"Use the output format html.","suggestion":"html"}]}"#,
                "\n"
            )
        );
    }

    #[test]
    fn an_edit_fix_has_its_kind_only_when_the_diagnostic_has_a_location() {
        let mut map = SourceMap::new();
        let file = map.add_file("notes.md", "[the title](#titel)\n");
        let fix = DiagnosticFix::edit("Link to the identifier title.", "#title");
        let located = Diagnostic::warning("W005", "No target #titel")
            .with_span(ByteSpan::new(file, 12, 18))
            .with_loc("notes.md#b1".parse().unwrap())
            .with_fix(fix.clone());
        let unlocated = Diagnostic::warning("W005", "No target #titel").with_fix(fix);
        let text = render_diagnostics_envelope(&[located, unlocated], &map);
        let root = parse(&text);
        let diagnostics = &root["diagnostics"];
        assert_eq!(diagnostics[0]["loc"], json!("notes.md#b1"));
        assert_eq!(
            diagnostics[0]["fix"],
            json!({"text": "Link to the identifier title.", "kind": "edit", "replace": "#title"})
        );
        assert_eq!(diagnostics[0]["suggestion"], json!("#title"));
        assert_eq!(diagnostics[0]["location"]["start_col"], json!(13));
        assert_eq!(
            diagnostics[1]["fix"],
            json!({"text": "Link to the identifier title."})
        );
        assert_eq!(diagnostics[1].get("loc"), None);
        let first = &text[..text.find("},{").unwrap()];
        let keys = [
            "code",
            "severity",
            "message",
            "loc",
            "fix",
            "location",
            "secondary",
            "help",
            "suggestion",
        ]
        .map(|key| first.find(&format!("\"{key}\":")).unwrap());
        assert!(keys.is_sorted(), "{first}");
    }

    #[test]
    fn a_fix_with_no_replace_and_no_to_in_the_json_has_a_null_suggestion() {
        let mut map = SourceMap::new();
        let file = map.add_file("notes.md", "[the title](#titel)\n");
        let edit = DiagnosticFix::edit("Link to the identifier title.", "#title");
        let no_span = Diagnostic::warning("W005", "No target #titel").with_fix(edit.clone());
        let unmapped = Diagnostic::warning("W005", "No target #titel")
            .with_span(ByteSpan::new(file, 12, 18))
            .with_fix(edit);
        let for_a_person = DiagnosticFix::new("Check the link.");
        let after_a_suggestion = Diagnostic::warning("W005", "No target #titel")
            .with_suggestion("#stale")
            .with_fix(for_a_person.clone());
        let after_a_fix = Diagnostic::warning("W005", "No target #titel")
            .with_fix(DiagnosticFix::argument("Use html.", "htlm", "html"))
            .with_fix(for_a_person);
        let entries = [no_span, unmapped, after_a_suggestion, after_a_fix];
        let root = parse(&render_diagnostics_envelope(&entries, &SourceMap::new()));
        let diagnostics = root["diagnostics"].as_array().unwrap();
        let pairs: Vec<(&Value, &Value)> = diagnostics
            .iter()
            .map(|item| (&item["fix"], &item["suggestion"]))
            .collect();
        assert_eq!(
            pairs,
            [
                (
                    &json!({"text": "Link to the identifier title."}),
                    &Value::Null
                ),
                (
                    &json!({"text": "Link to the identifier title."}),
                    &Value::Null
                ),
                (&json!({"text": "Check the link."}), &Value::Null),
                (&json!({"text": "Check the link."}), &Value::Null),
            ]
        );
        for entry in [&entries[0], &entries[2], &entries[3]] {
            assert_eq!(entry.diagnostic().suggestion, None);
        }
    }

    #[test]
    fn an_ambiguous_heading_number_of_a_pdf_lists_the_loc_of_each_candidate() {
        let entry = Diagnostic::error("E_AMBIGUOUS_LOCATOR", "Two headings have the number 1.1")
            .with_loc("contract.pdf".parse().unwrap())
            .with_secondary_loc("contract.pdf#p2/b4".parse().unwrap(), "clause 1.1")
            .with_secondary_loc("contract.pdf#p9/b1".parse().unwrap(), "schedule clause 1.1");
        assert_eq!(
            render_diagnostics_envelope(std::slice::from_ref(&entry), &SourceMap::new()),
            concat!(
                r#"{"schema":"weavon.diagnostics","schema_version":"1.0","diagnostics":["#,
                r#"{"code":"E_AMBIGUOUS_LOCATOR","severity":"error","message":"Two headings have the number 1.1","#,
                r#""loc":"contract.pdf","location":null,"secondary":["#,
                r#"{"location":null,"loc":"contract.pdf#p2/b4","label":"clause 1.1"},"#,
                r#"{"location":null,"loc":"contract.pdf#p9/b1","label":"schedule clause 1.1"}],"#,
                r#""help":null,"suggestion":null}]}"#,
                "\n"
            )
        );
        assert!(entry.diagnostic().secondary.is_empty());
    }

    #[test]
    fn secondary_items_keep_their_order_and_have_a_loc_only_when_given_one() {
        let mut map = SourceMap::new();
        let file = map.add_file("notes.md", "# Intro\n\n# Intro\n\n# Intro\n");
        let entry = Diagnostic::error("E_AMBIGUOUS_LOCATOR", "Three headings are Intro")
            .with_secondary(ByteSpan::new(file, 0, 7), "plain")
            .with_loc("notes.md".parse().unwrap())
            .with_secondary(
                ByteSpan::new(file, 9, 16),
                Some("notes.md#b2".parse().unwrap()),
                "span and loc",
            )
            .with_secondary_loc("notes.md#b9".parse().unwrap(), "loc only")
            .with_secondary(ByteSpan::new(file, 18, 25), None, "span only");
        let line = |number: u32| {
            json!({
                "file": "notes.md",
                "start_line": number,
                "start_col": 1,
                "end_line": number,
                "end_col": 8,
            })
        };
        let text = render_diagnostics_envelope(std::slice::from_ref(&entry), &map);
        assert_eq!(
            parse(&text)["diagnostics"][0]["secondary"],
            json!([
                {"location": line(1), "label": "plain"},
                {"location": line(3), "loc": "notes.md#b2", "label": "span and loc"},
                {"location": null, "loc": "notes.md#b9", "label": "loc only"},
                {"location": line(5), "label": "span only"},
            ])
        );
        assert!(
            text.contains(r#""end_col":8},"loc":"notes.md#b2","label":"span and loc"}"#),
            "{text}"
        );
        let plain = parse(&render_json(std::slice::from_ref(entry.diagnostic()), &map));
        assert_eq!(
            plain[0]["secondary"],
            json!([
                {"location": line(1), "label": "plain"},
                {"location": line(3), "label": "span and loc"},
                {"location": line(5), "label": "span only"},
            ])
        );
    }

    #[test]
    fn an_entry_with_no_loc_and_no_fix_has_the_object_of_render_json() {
        let mut map = SourceMap::new();
        let file = map.add_file("doc.md", "# Title\n\nSee [x](#nosuch).\n");
        let diagnostics = [
            Diagnostic::warning("broken-anchor", "no heading has the id 'nosuch'")
                .with_span(ByteSpan::new(file, 17, 24))
                .with_secondary(ByteSpan::new(file, 0, 7), "the nearest heading")
                .with_help("check the identifier")
                .with_suggestion("#title"),
            Diagnostic::error("E_IO", "cannot read \"a\\b\"\n\u{1}"),
        ];
        let entries: Vec<DiagnosticEntry> = diagnostics
            .iter()
            .cloned()
            .map(DiagnosticEntry::from)
            .collect();
        let root = parse(&render_diagnostics_envelope(&entries, &map));
        assert_eq!(root["schema"], json!("weavon.diagnostics"));
        assert_eq!(root["schema_version"], json!("1.0"));
        assert_eq!(root["diagnostics"], parse(&render_json(&diagnostics, &map)));
        assert_eq!(
            render_diagnostics_envelope(&[], &map),
            "{\"schema\":\"weavon.diagnostics\",\"schema_version\":\"1.0\",\"diagnostics\":[]}\n"
        );
    }

    #[test]
    fn a_whole_file_loc_prints_the_path_as_the_user_gave_it() {
        let entry = Diagnostic::error("E_IO", "No such file")
            .with_loc("rate%25.md".parse().unwrap())
            .with_fix(DiagnosticFix::new("Check the path."));
        assert_eq!(
            entry.loc(),
            Some(&Loc::Path(PlainPath::new("rate%25.md").unwrap()))
        );
        assert_eq!(entry.diagnostic().help.as_deref(), Some("Check the path."));
        assert_eq!(entry.diagnostic().suggestion, None);
        let root = parse(&render_diagnostics_envelope(&[entry], &SourceMap::new()));
        assert_eq!(root["diagnostics"][0]["loc"], json!("rate%25.md"));
    }
}
