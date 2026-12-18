//! Checks written output for text that the redaction missed.

use std::collections::{HashMap, HashSet};

use crate::Result;
use crate::shared::str_range;

use super::pii::{normalize_obfuscated, percent_decoded};
use super::secrets::assignment_parts;
use super::terms::{Atom, Terms, pattern};
use super::{
    CATEGORY_COUNT, CATEGORY_NAMES, Category, RedactOptions, RedactProfile, RedactReport,
    RedactionLeak, Scrubber,
};

/// Independent post-write verifier that scans written output text and metadata
/// against the active [`RedactOptions`] and previously redacted literal tokens.
pub struct RedactionVerifier {
    options: RedactOptions,
    terms: Terms,
    patterns: Vec<Vec<Atom>>,
    redacted_tokens: Terms,
    removed_metadata: Terms,
    steps: usize,
    exceeded: bool,
}

impl RedactionVerifier {
    /// Compiles detectors and token tries for verifying redacted outputs.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Option`](crate::Error::Option) if any pattern in `options.patterns` is invalid.
    pub fn new(
        options: &RedactOptions,
        redacted_tokens: &[String],
        removed_metadata_values: &[String],
    ) -> Result<Self> {
        let mut patterns = Vec::with_capacity(options.patterns.len());
        for s in &options.patterns {
            patterns.push(pattern(s)?);
        }
        let filtered_tokens: Vec<String> = redacted_tokens
            .iter()
            .filter(|t| !is_placeholder(t))
            .cloned()
            .collect();
        let filtered_meta: Vec<String> = removed_metadata_values
            .iter()
            .filter(|t| !is_placeholder(t))
            .cloned()
            .collect();
        Ok(Self {
            options: options.clone(),
            terms: Terms::new(&options.terms, options.case_insensitive),
            patterns,
            redacted_tokens: Terms::new(&filtered_tokens, options.case_insensitive),
            removed_metadata: Terms::new(&filtered_meta, true),
            steps: 100_000_000,
            exceeded: false,
        })
    }

    /// Returns `true` when metadata scrubbing is active for these options.
    pub fn scrubs_metadata(&self) -> bool {
        self.options.scrub_metadata
            || matches!(
                self.options.profile,
                RedactProfile::Metadata | RedactProfile::All
            )
    }

    /// Returns `true` if pattern verification exhausted its work budget.
    pub fn budget_exceeded(&self) -> bool {
        self.exceeded
    }

    /// Scans `text` from `location` for any surviving sensitive patterns or
    /// previously redacted tokens, appending findings to `leaks`.
    pub fn scan_text(&mut self, location: &str, text: &str, leaks: &mut Vec<RedactionLeak>) {
        if text.is_empty() {
            return;
        }
        if self.exceeded {
            leaks.push(RedactionLeak {
                location: location.to_owned(),
                category: "VERIFIER_INCOMPLETE".to_owned(),
                detail:
                    "Redaction verification pattern work budget was exceeded; audit is incomplete."
                        .to_owned(),
            });
            return;
        }
        let mut detector = Scrubber {
            options: &self.options,
            terms: Terms::new(&[], false),
            patterns: Vec::new(),
            steps: self.steps,
            exceeded: false,
            renamed: HashMap::new(),
            removed_media: HashSet::new(),
            pii_slug_tokens: HashSet::new(),
            term_slug_tokens: HashSet::new(),
            saw_aws_secret_context: false,
            redacted_tokens: HashSet::new(),
            removed_metadata_values: HashSet::new(),
            counts: [0; CATEGORY_COUNT],
            report: RedactReport::default(),
        };
        std::mem::swap(&mut detector.terms, &mut self.terms);
        std::mem::swap(&mut detector.patterns, &mut self.patterns);
        let mut pending = detector.hits(text);
        let mut hits = Vec::new();
        while let Some((start, end, category)) = pending.pop() {
            // In written markup, a key and the next element can look like
            // one assignment, for example `secret: ![logo](u?token=x)` or
            // `secret: <img src="u">`. The redactor reads the key and the
            // element as different nodes. An assignment value that starts
            // with markup or holds a placeholder is thus not a secret, and
            // only the value is checked again.
            let value = matches!(category, Category::Secret)
                .then(|| assignment_parts(str_range(text, start, end)))
                .flatten()
                .filter(|&(value, length)| {
                    let value = str_range(text, start + value, end);
                    length == end - start
                        && (value.starts_with(['<', '[', '!']) || self.has_placeholder(value))
                });
            match value {
                Some((value, _)) => {
                    let inner = start + value;
                    pending.extend(
                        detector
                            .hits(str_range(text, inner, end))
                            .into_iter()
                            .map(|(s, e, c)| (inner + s, inner + e, c)),
                    );
                }
                None => hits.push((start, end, category)),
            }
        }
        weavon_ast::SortCold::sort_cold_by_key(hits.as_mut_slice(), |hit| hit.0);
        self.steps = detector.steps;
        let hit_limit = detector.exceeded;
        std::mem::swap(&mut detector.terms, &mut self.terms);
        std::mem::swap(&mut detector.patterns, &mut self.patterns);

        if hit_limit {
            self.exceeded = true;
            leaks.push(RedactionLeak {
                location: location.to_owned(),
                category: "VERIFIER_INCOMPLETE".to_owned(),
                detail:
                    "Redaction verification pattern work budget was exceeded; audit is incomplete."
                        .to_owned(),
            });
        }

        let mut reported_categories: Vec<&'static str> = Vec::new();
        for (start, end, category) in hits {
            let matched = str_range(text, start, end);
            if is_placeholder(matched) {
                continue;
            }
            let cat_name = category.name();
            if !reported_categories.contains(&cat_name) {
                reported_categories.push(cat_name);
                leaks.push(RedactionLeak {
                    location: location.to_owned(),
                    category: cat_name.to_owned(),
                    detail: weavon_ast::join_text!(
                        "Detected unredacted ",
                        cat_name,
                        " match in output."
                    ),
                });
            }
        }

        let mut token_hits = Vec::new();
        self.redacted_tokens.matches(text, &mut token_hits);
        if let Some((normalized, _, _)) = normalize_obfuscated(text) {
            let mut normalized_hits = Vec::new();
            self.redacted_tokens
                .matches(&normalized, &mut normalized_hits);
            token_hits.extend(normalized_hits);
        }
        if let Some((decoded, _)) = percent_decoded(text) {
            let mut decoded_hits = Vec::new();
            self.redacted_tokens.matches(&decoded, &mut decoded_hits);
            token_hits.extend(decoded_hits);
            if let Some((normalized, _, _)) = normalize_obfuscated(&decoded) {
                let mut normalized_hits = Vec::new();
                self.redacted_tokens
                    .matches(&normalized, &mut normalized_hits);
                token_hits.extend(normalized_hits);
            }
        }
        if token_hits.iter().any(|&end| end != 0) && !reported_categories.contains(&"TERM") {
            leaks.push(RedactionLeak {
                location: location.to_owned(),
                category: "REDACTED_TOKEN".to_owned(),
                detail: "Previously redacted token survived in output.".to_owned(),
            });
        }
    }

    /// Returns `true` when `text` holds a placeholder: `[REDACTED`, also
    /// with a Markdown escape or a category, or the `--replacement` text.
    fn has_placeholder(&self, text: &str) -> bool {
        text.contains("[REDACTED")
            || self
                .options
                .replacement
                .as_deref()
                .is_some_and(|replacement| !replacement.is_empty() && text.contains(replacement))
    }

    /// Scans metadata text (such as PDF `/Info`, XMP, or DOCX `docProps/*.xml`)
    /// for both general sensitive patterns and stripped metadata values.
    pub fn scan_metadata_text(
        &mut self,
        location: &str,
        text: &str,
        leaks: &mut Vec<RedactionLeak>,
    ) {
        self.scan_text(location, text, leaks);
        if self.scrubs_metadata() && !text.is_empty() {
            let mut meta_hits = Vec::new();
            self.removed_metadata.matches(text, &mut meta_hits);
            if meta_hits.iter().any(|&end| end != 0) {
                leaks.push(RedactionLeak {
                    location: location.to_owned(),
                    category: "METADATA".to_owned(),
                    detail: "Stripped metadata value survived in output metadata.".to_owned(),
                });
            }
        }
    }
}

fn is_placeholder(text: &str) -> bool {
    text == "[REDACTED]"
        || text
            .strip_prefix("[REDACTED:")
            .and_then(|rest| rest.strip_suffix(']'))
            .is_some_and(|name| CATEGORY_NAMES.split(' ').any(|c| c == name))
}
