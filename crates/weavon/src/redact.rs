//! Deterministic redaction of document content and image metadata.

#![forbid(unsafe_code)]

use weavon_core::shared::IntoText;
mod image_metadata;
mod pii;
mod scrubber;
mod secrets;
mod terms;
mod verifier;

pub use image_metadata::{image_metadata_leaks, scrub_image_metadata};
pub use verifier::RedactionVerifier;

use std::collections::{BTreeMap, HashMap, HashSet};

use weavon_ast::SortCold as _;

use weavon_ast::walk::{self, VisitorMut};
use weavon_ast::{Attr, Block, Inline, Pandoc, Text};

use crate::shared::{
    IdentifierSet, auto_identifier, commonmark_auto_identifier, str_from, str_range, stringify,
    stringify_blocks,
};
use crate::{Error, MediaBag, Result};

use secrets::{PrivateKeyContinuations, doc_has_aws_secret_context};
use terms::{Atom, Terms, pattern};

/// Selects the built-in detectors. Custom rules apply to each profile.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RedactProfile {
    /// Detect personal and financial information.
    Pii,
    /// Detect keys, tokens, and private keys.
    Secrets,
    /// Remove all metadata.
    Metadata,
    /// Apply all detectors and remove all metadata.
    #[default]
    All,
}

/// Rules and replacement text for a redaction pass.
#[derive(Debug, Clone, Default)]
pub struct RedactOptions {
    /// The built-in rules to apply.
    pub profile: RedactProfile,
    /// Remove all document metadata even with a narrow profile.
    pub scrub_metadata: bool,
    /// Literal terms to replace.
    pub terms: Vec<String>,
    /// Glob patterns to replace.
    pub patterns: Vec<String>,
    /// Match literal terms with single-character Unicode lowercase conversion.
    pub case_insensitive: bool,
    /// Use a placeholder with the category name.
    pub typed_placeholders: bool,
    /// Override the placeholder text, including typed placeholders.
    pub replacement: Option<String>,
}

/// Counts of removed content. The report contains no matched values or paths.
#[derive(Debug, Default)]
pub struct RedactReport {
    /// The number of replacements per category.
    pub counts: BTreeMap<&'static str, usize>,
    /// The removed metadata keys. Unknown keys are reported as `[custom]`.
    pub metadata_keys: Vec<&'static str>,
    /// The number of JPEG images from which metadata was removed.
    pub exif_images: usize,
    /// The number of PNG and GIF images from which metadata was removed.
    pub other_scrubbed_images: usize,
    /// The number of images omitted because their framing failed validation.
    pub skipped_images: usize,
    /// The number of removed collaboration markers and comments.
    pub comments: usize,
}

/// Result of redacting a document together with in-memory matched tokens
/// retained exclusively for independent post-write verification (`--verify`).
#[derive(Debug, Default)]
pub struct RedactOutcome {
    /// Privacy-safe counts report (contains no matched values or paths).
    pub report: RedactReport,
    /// Distinct sensitive spans replaced during redaction (never printed).
    pub redacted_tokens: Vec<String>,
    /// Distinct metadata values stripped during redaction (never printed).
    pub removed_metadata_values: Vec<String>,
}

/// One detected leak found by [`RedactionVerifier`]. Contains only location
/// and category details — never raw sensitive values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedactionLeak {
    /// Where the leak was detected (for example `pdf:page-1:text` or `docx:word/comments.xml`).
    pub location: String,
    /// Category or rule that triggered the leak (for example `EMAIL`, `TERM`, `DOCX_REVISION`, `IMAGE_EXIF`).
    pub category: String,
    /// Human-readable explanation without echoing sensitive text.
    pub detail: String,
}

/// Scrubs a document and its images. Each original span is replaced once.
///
/// # Errors
///
/// Returns an option error for an invalid pattern or an error if the pattern
/// work limit is exceeded. The document can be partially changed on error.
pub fn redact_document(
    doc: &mut Pandoc,
    media: &mut MediaBag,
    options: &RedactOptions,
) -> Result<RedactReport> {
    redact_document_with_tokens(doc, media, options).map(|outcome| outcome.report)
}

/// Scrubs a document and its images, also returning matched tokens in memory
/// for independent post-write verification.
///
/// # Errors
///
/// Returns an option error for an invalid pattern or an error if the pattern
/// work limit is exceeded. The document can be partially changed on error.
pub fn redact_document_with_tokens(
    doc: &mut Pandoc,
    media: &mut MediaBag,
    options: &RedactOptions,
) -> Result<RedactOutcome> {
    let mut patterns = Vec::with_capacity(options.patterns.len());
    for s in &options.patterns {
        patterns.push(pattern(s)?);
    }
    let mut scrub = Scrubber {
        options,
        terms: Terms::new(&options.terms, options.case_insensitive),
        patterns,
        steps: 100_000_000,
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
    for term in &options.terms {
        if !term.is_empty() {
            scrub.redacted_tokens.insert(term.clone());
        }
    }
    let mut ids = IdentifierSet::new();
    let mut anchors = HashMap::new();
    visit_anchors(doc, |attr, label, heading| {
        if ids.register(&attr.id) && (heading || matches_slug(&attr.id, label)) {
            anchors.insert(attr.id.clone(), stringify(label));
        }
    });
    if scrub.scrubs_secrets() {
        walk::walk_mut(doc, &mut PrivateKeyContinuations);
        scrub.saw_aws_secret_context = doc_has_aws_secret_context(doc);
    }
    scrub.media(media);
    scrub.metadata(&mut doc.meta.0);
    walk::walk_mut(&mut doc.blocks, &mut scrub);
    scrub.anchors(doc, &anchors, &mut ids);
    if scrub.exceeded {
        return Err(Error::App(
            "The redaction patterns exceed the work limit.".into_text(),
        ));
    }
    let mut counts = BTreeMap::new();
    for (name, count) in CATEGORY_NAMES.split(' ').zip(scrub.counts) {
        if count != 0 {
            counts.insert(name, count);
        }
    }
    scrub.report.counts = counts;
    let mut redacted_tokens: Vec<String> = scrub.redacted_tokens.into_iter().collect();
    redacted_tokens.sort_cold();
    let mut removed_metadata_values: Vec<String> =
        scrub.removed_metadata_values.into_iter().collect();
    removed_metadata_values.sort_cold();
    Ok(RedactOutcome {
        report: scrub.report,
        redacted_tokens,
        removed_metadata_values,
    })
}

struct Scrubber<'a> {
    options: &'a RedactOptions,
    terms: Terms,
    patterns: Vec<Vec<Atom>>,
    steps: usize,
    exceeded: bool,
    renamed: HashMap<Text, Text>,
    removed_media: HashSet<Text>,
    pii_slug_tokens: HashSet<String>,
    term_slug_tokens: HashSet<String>,
    saw_aws_secret_context: bool,
    redacted_tokens: HashSet<String>,
    removed_metadata_values: HashSet<String>,
    counts: [usize; CATEGORY_COUNT],
    report: RedactReport,
}

const METADATA: &str = "author creator date title keywords subject description email phone address contributor publisher lastmodifiedby created modified";

#[derive(Clone, Copy)]
enum Category {
    Email,
    Phone,
    Ssn,
    Iban,
    Card,
    Ip,
    Secret,
    Term,
    Pattern,
}

const CATEGORY_COUNT: usize = 9;
const CATEGORY_NAMES: &str = "EMAIL PHONE SSN IBAN CARD IP SECRET TERM PATTERN";

impl Category {
    fn name(self) -> &'static str {
        CATEGORY_NAMES
            .split(' ')
            .nth(self as usize)
            .unwrap_or("SECRET")
    }

    fn placeholder(self) -> &'static str {
        match self {
            Self::Email => "[REDACTED:EMAIL]",
            Self::Phone => "[REDACTED:PHONE]",
            Self::Ssn => "[REDACTED:SSN]",
            Self::Iban => "[REDACTED:IBAN]",
            Self::Card => "[REDACTED:CARD]",
            Self::Ip => "[REDACTED:IP]",
            Self::Secret => "[REDACTED:SECRET]",
            Self::Term => "[REDACTED:TERM]",
            Self::Pattern => "[REDACTED:PATTERN]",
        }
    }
}

type Hit = (usize, usize, Category);

fn cleanup_after_inline_redaction(
    inlines: &mut Vec<Inline>,
    cite_touched: &[bool],
    matched_texts: &[String],
    cite_cursor: &mut usize,
) {
    let mut out = Vec::with_capacity(inlines.len());
    for mut node in std::mem::take(inlines) {
        match &mut node {
            Inline::Emph(children)
            | Inline::Strong(children)
            | Inline::Underline(children)
            | Inline::SmallCaps(children)
            | Inline::Strikeout(children)
            | Inline::Subscript(children)
            | Inline::Superscript(children) => {
                cleanup_after_inline_redaction(children, cite_touched, matched_texts, cite_cursor);
                if !children.is_empty() {
                    out.push(node);
                }
            }
            Inline::Span(span) => {
                cleanup_after_inline_redaction(
                    &mut span.1,
                    cite_touched,
                    matched_texts,
                    cite_cursor,
                );
                out.push(node);
            }
            Inline::Link(link) => {
                cleanup_after_inline_redaction(
                    &mut link.1,
                    cite_touched,
                    matched_texts,
                    cite_cursor,
                );
                out.push(node);
            }
            Inline::Cite(cite) => {
                let idx = *cite_cursor;
                *cite_cursor += 1;
                cleanup_after_inline_redaction(
                    &mut cite.1,
                    cite_touched,
                    matched_texts,
                    cite_cursor,
                );
                let touched = cite_touched.get(idx).copied().unwrap_or(false);
                if touched {
                    let rendered_empty = cite.1.is_empty();
                    cite.0.retain(|c| {
                        !rendered_empty
                            && !c.id.is_empty()
                            && !matched_texts.iter().any(|m| m.contains(c.id.as_str()))
                    });
                    if cite.0.is_empty() {
                        out.extend(std::mem::take(&mut cite.1));
                        continue;
                    }
                }
                out.push(node);
            }
            Inline::Str(s) if s.is_empty() => {}
            _ => out.push(node),
        }
    }
    *inlines = out;
}

/// Returns the span of each `#fragment` of an attribute value in raw markup,
/// from the `#` to the end of the fragment.
fn raw_fragments(text: &str) -> Vec<(usize, usize)> {
    text.match_indices('#')
        .filter_map(|(start, _)| {
            let (prefix, rest) = text.split_at_checked(start)?;
            if !prefix.trim_end().ends_with(['=', '"', '\'']) {
                return None;
            }
            let tail = rest.strip_prefix('#')?;
            let length = tail
                .find(|ch: char| ch.is_whitespace() || "#\"'<>".contains(ch))
                .unwrap_or(tail.len());
            Some((start, start + 1 + length))
        })
        .collect()
}

fn rewrite_raw_fragments(text: &mut Text, replace: &mut impl FnMut(&str) -> Option<Text>) {
    let mut clean = String::new();
    let mut last = 0;
    for (start, end) in raw_fragments(text) {
        if let Some(id) = replace(str_range(text, start + 1, end)) {
            clean.push_str(str_range(text, last, start + 1));
            clean.push_str(&id);
            last = end;
        }
    }
    if last != 0 {
        clean.push_str(str_from(text, last));
        *text = clean.into_text();
    }
}

fn matches_slug(id: &str, label: &[Inline]) -> bool {
    [
        auto_identifier(label, Default::default()),
        commonmark_auto_identifier(label, Default::default()),
    ]
    .iter()
    .any(|slug| {
        !slug.is_empty()
            && (id == slug.as_str()
                || id
                    .strip_prefix(slug.as_str())
                    .and_then(|tail| tail.strip_prefix('-'))
                    .is_some_and(|suffix| {
                        !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit())
                    }))
    })
}

fn visit_anchors(doc: &mut Pandoc, visit: impl FnMut(&mut Attr, &[Inline], bool)) {
    struct Anchors<F>(F);
    impl<F: FnMut(&mut Attr, &[Inline], bool)> Anchors<F> {
        fn attr(&mut self, attr: &mut Attr, label: &[Inline], heading: bool) {
            if !attr.id.is_empty() {
                (self.0)(attr, label, heading);
            }
        }

        fn caption(&mut self, attr: &mut Attr, caption: &weavon_ast::Caption) {
            if let Some(label) = &caption.short {
                self.attr(attr, label, false);
            } else if !attr.id.is_empty() {
                self.attr(attr, &[Inline::Str(stringify_blocks(&caption.long))], false);
            }
        }
    }
    impl<F: FnMut(&mut Attr, &[Inline], bool)> VisitorMut for Anchors<F> {
        fn inline(&mut self, inline: &mut Inline) {
            match inline {
                Inline::Code(b) => self.attr(&mut b.0, &[Inline::Str(b.1.clone())], false),
                Inline::Span(b) => self.attr(&mut b.0, &b.1, false),
                Inline::Link(b) | Inline::Image(b) => self.attr(&mut b.0, &b.1, false),
                _ => {}
            }
        }

        fn block(&mut self, block: &mut Block) {
            match block {
                Block::Header(b) => self.attr(&mut b.1, &b.2, true),
                Block::CodeBlock(b) => self.attr(&mut b.0, &[Inline::Str(b.1.clone())], false),
                Block::Div(b) if !b.0.id.is_empty() => {
                    self.attr(&mut b.0, &[Inline::Str(stringify_blocks(&b.1))], false);
                }
                Block::Figure(b) => self.caption(&mut b.0, &b.1),
                Block::Table(table) => {
                    self.caption(&mut table.attr, &table.caption);
                    self.attr(&mut table.head.attr, &[], false);
                    self.attr(&mut table.foot.attr, &[], false);
                    for body in &mut table.bodies {
                        self.attr(&mut body.attr, &[], false);
                    }
                    for row in table_rows(table) {
                        self.attr(&mut row.attr, &[], false);
                        for cell in &mut row.cells {
                            self.attr(&mut cell.attr, &[], false);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    walk::walk_mut(doc, &mut Anchors(visit));
}

fn table_rows(table: &mut weavon_ast::Table) -> impl Iterator<Item = &mut weavon_ast::Row> {
    table
        .head
        .rows
        .iter_mut()
        .chain(
            table
                .bodies
                .iter_mut()
                .flat_map(|body| body.head.iter_mut().chain(&mut body.body)),
        )
        .chain(&mut table.foot.rows)
}

fn collaboration(attr: &Attr) -> bool {
    "comment-start comment-end comment insertion deletion paragraph-insertion paragraph-deletion"
        .split(' ')
        .any(|class| attr.has_class(class))
}

#[cfg(test)]
mod tests {
    use super::image_metadata::{PNG_SIGNATURE, png_crc, strip_gif, strip_jpeg, strip_png};
    use super::pii::percent_decoded;
    use super::*;
    use weavon_ast::{Format, MetaValue};

    fn engine(input: &str, options: &RedactOptions) -> (String, RedactReport) {
        let mut doc = Pandoc {
            blocks: vec![Block::code_block(Attr::default(), input.into())],
            ..Pandoc::default()
        };
        let report = redact_document(&mut doc, &mut MediaBag::default(), options)
            .unwrap_or_else(|e| unreachable!("{e}"));
        let [Block::CodeBlock(block)] = doc.blocks.as_slice() else {
            unreachable!("expected a code block");
        };
        (block.1.to_string(), report)
    }

    fn typed() -> RedactOptions {
        RedactOptions {
            typed_placeholders: true,
            ..RedactOptions::default()
        }
    }

    #[test]
    fn people() {
        let cases = [
            ("first.last+tag@sub.example.com.", "[REDACTED:EMAIL]."),
            (
                "a..b@example.com and a@-example.com",
                "a..b@example.com and a@-example.com",
            ),
            (
                "(415) 555-2671 / +44 20 7946 0958 / 1-415-555-2671",
                "[REDACTED:PHONE] / [REDACTED:PHONE] / [REDACTED:PHONE]",
            ),
            (
                "2025-11-25 / SKU123-45-6789 / 0123456789",
                "2025-11-25 / SKU123-45-6789 / 0123456789",
            ),
            ("123-45-6789", "[REDACTED:SSN]"),
            (
                "666-45-6789 / 900-45-6789 / 100-00-5678 / 100-21-0000",
                "666-45-6789 / 900-45-6789 / 100-00-5678 / 100-21-0000",
            ),
        ];
        for (source, expected) in cases {
            assert_eq!(engine(source, &typed()).0, expected);
        }
    }

    #[test]
    fn checksums() {
        let cases = [
            ("GB82 WEST 1234 5698 7654 32", "[REDACTED:IBAN]"),
            ("DE89370400440532013000", "[REDACTED:IBAN]"),
            ("gb82 west 1234 5698 7654 32", "[REDACTED:IBAN]"),
            ("DE30AAAA00000000000000", "DE30AAAA00000000000000"),
            ("GB83 WEST 1234 5698 7654 32", "GB83 WEST 1234 5698 7654 32"),
            ("4111 1111 1111 1111", "[REDACTED:CARD]"),
            ("3782-822463-10005", "[REDACTED:CARD]"),
            ("4111 1111 1111 1112", "4111 1111 1111 1112"),
            ("0000000000000000", "0000000000000000"),
        ];
        for (source, expected) in cases {
            assert_eq!(engine(source, &typed()).0, expected);
        }
    }

    #[test]
    fn addresses() {
        let (result, report) = engine(
            "192.0.2.100. [2001:db8::8] ::ffff:192.0.2.1 300.1.2.3 1.2.3.4.5 2001:::1 x1.2.3.4 192.0.2.1:80",
            &typed(),
        );
        assert_eq!(
            result,
            "[REDACTED:IP]. [[REDACTED:IP]] [REDACTED:IP] 300.1.2.3 1.2.3.4.5 2001:::1 x1.2.3.4 [REDACTED:IP]:80"
        );
        assert_eq!(report.counts.get("IP"), Some(&4));
    }

    #[test]
    fn secrets_and_report() {
        let keys = [
            "sk-abcdefghij",
            "sk-proj-abcdefghij",
            "sk-ant-abcdefghij",
            "ghp_abcdefghijklmnopqrstuvwxyz0123456789",
            "gho_abcdefghijklmnopqrstuvwxyz0123456789",
            "github_pat_abcdefghijklmnopqrstuvwxyz0123456789",
            "AKIAABCDEFGHIJKLMNOP",
            "xoxb-1234567890-abcd",
            "AIza01234567890123456789012345678901234",
            "Bearer abc.def_123",
            "-----BEGIN RSA PRIVATE KEY-----\naGVsbG8=\n-----END RSA PRIVATE KEY-----",
        ];
        let (result, report) = engine(&keys.join("; "), &typed());
        assert_eq!(result, vec!["[REDACTED:SECRET]"; keys.len()].join("; "));
        assert_eq!(report.counts.get("SECRET"), Some(&keys.len()));
        let report = format!("{report:?}");
        for key in keys {
            assert!(!report.contains(key));
        }
    }

    #[test]
    fn longest_terms_and_globs() {
        let options = RedactOptions {
            terms: ["aba", "ba", "abacus", "café", "aba"]
                .map(String::from)
                .to_vec(),
            patterns: vec![r"key-[a-z][0-9]\d\w?".into(), "foo*bar".into()],
            case_insensitive: true,
            profile: RedactProfile::Metadata,
            ..typed()
        };
        assert_eq!(
            engine("ABACUS Ababa CAFÉ key-a42_X foo z bar bar!", &options).0,
            "[REDACTED:TERM] [REDACTED:TERM][REDACTED:TERM] [REDACTED:TERM] [REDACTED:PATTERN] [REDACTED:PATTERN]!"
        );
        assert_eq!(
            engine(
                "aa",
                &RedactOptions {
                    terms: vec!["a".into(), "aa".into()],
                    ..options.clone()
                }
            )
            .0,
            "[REDACTED:TERM]"
        );
        let mut doc = Pandoc::default();
        let mut bag = MediaBag::default();
        let invalid = RedactOptions {
            patterns: vec!["[z-a]".into()],
            ..options
        };
        assert!(redact_document(&mut doc, &mut bag, &invalid).is_err());
        doc.blocks.push(Block::code_block(
            Attr::default(),
            "a".repeat(10_001).into(),
        ));
        let expensive = RedactOptions {
            patterns: vec!["?".repeat(10_001)],
            ..RedactOptions::default()
        };
        assert!(redact_document(&mut doc, &mut bag, &expensive).is_err());
    }

    #[test]
    fn metadata_and_collaboration() -> Result<()> {
        let span = |class: &str, text: &str| {
            Inline::span(
                Attr::new(
                    "",
                    vec![class.into()],
                    vec![("author".into(), "Alice".into())],
                ),
                vec![Inline::Str(text.into())],
            )
        };
        let mut doc = Pandoc {
            blocks: vec![
                Block::raw_block(Format("html".into()), "<!-- secret -->".into()),
                Block::Para(vec![
                    span("comment-start", "secret"),
                    span("insertion", "keep me"),
                    span("deletion", "secret"),
                    span("comment-end", ""),
                    Inline::Space,
                    Inline::Strong(vec![Inline::Str("Bearer".into())]),
                    Inline::Space,
                    Inline::Str("private.value".into()),
                ]),
            ],
            ..Pandoc::default()
        };
        doc.meta
            .0
            .insert("author".into(), MetaValue::MetaString("Alice".into()));
        doc.meta.0.insert(
            "raw-secret-key".into(),
            MetaValue::MetaString("secret".into()),
        );
        let report = redact_document(&mut doc, &mut MediaBag::default(), &typed())?;
        assert!(doc.meta.0.is_empty());
        assert_eq!(report.metadata_keys, vec!["author", "[custom]"]);
        assert_eq!(report.comments, 5);
        assert_eq!(
            crate::shared::stringify_blocks(&doc.blocks),
            "keep me [REDACTED:SECRET]"
        );
        Ok(())
    }

    #[test]
    fn unicode_delimiters_and_identifier_boundaries() {
        let cases = [
            ("SSN:\u{00a0}123-45-6789", "SSN:\u{00a0}[REDACTED:SSN]"),
            (
                "Card\u{00a0}4111 1111 1111 1111",
                "Card\u{00a0}[REDACTED:CARD]",
            ),
            ("“AKIAABCDEFGHIJKLMNOP”", "“[REDACTED:SECRET]”"),
            ("Tel：+44 20 7946 0958", "Tel：[REDACTED:PHONE]"),
            ("IP—192.168.1.10", "IP—[REDACTED:IP]"),
            (
                "IBAN\u{00a0}DE89370400440532013000",
                "IBAN\u{00a0}[REDACTED:IBAN]",
            ),
            (
                "「alice@example.com」–‘123-45-6789’",
                "「[REDACTED:EMAIL]」–‘[REDACTED:SSN]’",
            ),
            (
                "文AKIAABCDEFGHIJKLMNOP AKIAABCDEFGHIJKLMNOP文 é123-45-6789",
                "文[REDACTED:SECRET] [REDACTED:SECRET]文 é123-45-6789",
            ),
        ];
        for (source, expected) in cases {
            assert_eq!(engine(source, &typed()).0, expected);
        }
    }

    #[test]
    fn credentials_and_address_precision() {
        let suffix = "Abcdefghijklmnopqrstuvwxyz1234";
        for prefix in [
            "sk_live_", "rk_live_", "sk_test_", "pk_live_", "whsec_", "ghu_", "ghs_", "ghr_",
            "glpat-", "npm_", "xoxa-", "xoxp-", "xoxr-", "xoxe-",
        ] {
            assert_eq!(
                engine(&format!("{prefix}{suffix}"), &typed()).0,
                "[REDACTED:SECRET]"
            );
        }
        for source in [
            "ASIAABCDEFGHIJKLMNOP",
            "eyJxxxxxxxx.eyJyyyyyyyy.zzzzzzzz",
            "https://hooks.slack.com/services/T123/B456/fakeExample123",
            "api_key=fake",
            "apikey: fake",
            "password = 'fake word'",
            "password = ‘fake word’",
            "password = \"x",
            "passwd=fake",
            "secret=fake",
            "access_token=fake",
            "auth_token=fake",
            "\"client_secret\": \"fake\u{00a0}value\"",
            "aws_secret_access_key = fake",
            "-----BEGIN PGP PRIVATE KEY BLOCK-----\nVersion: test\n\nYWJjZA==\n=abcd\n-----END PGP PRIVATE KEY BLOCK-----",
            "-----BEGIN ENCRYPTED PRIVATE KEY-----\naGVsbG8=",
            "-----BEGIN PGP PRIVATE KEY BLOCK-----\n\nYWJjZA==\n=abcd",
        ] {
            assert_eq!(engine(source, &typed()).0, "[REDACTED:SECRET]");
        }
        let valid = "main :: IO (); use a::b; Abc::Def std::fmt v1.2.3.4 v.1.2.3.4 VERSION 1.2.3.4 Release 1.2.3.4. The bearer of bad news.";
        assert_eq!(engine(valid, &typed()).0, valid);
        assert_eq!(
            engine("::1 and fe80::1", &typed()).0,
            "[REDACTED:IP] and [REDACTED:IP]"
        );
    }

    #[test]
    fn rewrites_attribute_ids_and_fragment_targets() -> Result<()> {
        let id = "alice@example.com";
        let mut doc = Pandoc {
            blocks: vec![
                Block::Para(vec![
                    Inline::link(
                        Attr::default(),
                        vec![Inline::Str("Jump".into())],
                        weavon_ast::Target::new("#alice%40example.com", ""),
                    ),
                    Inline::raw_inline(
                        Format("html".into()),
                        r##"<a href="#alice%40example.com">Raw</a>"##.into(),
                    ),
                ]),
                Block::header(
                    1,
                    Attr::new(id, vec![id.into()], vec![("data-owner".into(), id.into())]),
                    vec![Inline::Str("Heading".into())],
                ),
            ],
            ..Pandoc::default()
        };
        redact_document(&mut doc, &mut MediaBag::default(), &typed())?;
        let [Block::Para(line), Block::Header(head)] = doc.blocks.as_slice() else {
            unreachable!("expected a link and a heading");
        };
        let [Inline::Link(link), Inline::RawInline(raw)] = line.as_slice() else {
            unreachable!("expected two links");
        };
        assert_eq!(raw.1, r##"<a href="#redactedemail">Raw</a>"##);
        assert_eq!(head.1.id, "redactedemail");
        assert_eq!(link.2.url, "#redactedemail");
        assert_eq!(head.1.classes, vec![Text::from("[REDACTED:EMAIL]")]);
        assert_eq!(head.1.attributes[0].1, "[REDACTED:EMAIL]");
        Ok(())
    }

    #[test]
    fn narrow_profiles_scrub_metadata_values() -> Result<()> {
        let mut doc = Pandoc::default();
        for (key, value) in [
            ("title", "Report"),
            ("author", "alice@example.com"),
            ("password", "example"),
        ] {
            doc.meta
                .0
                .insert(key.into(), MetaValue::MetaString(value.into()));
        }
        let expected = doc.meta.0.keys().cloned().collect::<Vec<_>>();
        let report = redact_document(
            &mut doc,
            &mut MediaBag::default(),
            &RedactOptions {
                profile: RedactProfile::Secrets,
                ..typed()
            },
        )?;
        assert_eq!(doc.meta.0.keys().cloned().collect::<Vec<_>>(), expected);
        assert!(report.metadata_keys.is_empty());
        assert_eq!(
            crate::shared::stringify_meta(&doc.meta.0["password"]),
            "[REDACTED:SECRET]"
        );
        assert_eq!(
            crate::shared::stringify_meta(&doc.meta.0["author"]),
            "alice@example.com"
        );
        Ok(())
    }

    #[test]
    fn jpeg_metadata_and_trailing_bytes_are_removed_and_bad_images_are_omitted() -> Result<()> {
        let original = include_bytes!("../../weavon-pdf/tests/fixtures/rgb.jpg");
        let metadata = b"\xff\xe1\x00\x0fExif\0\0private\xff\xfe\x00\x06note\xff\xe2\x00\x06MPF\0\xff\xec\x00\x06appc\xff\xed\x00\x06IPTC\xff\xee\x00\x06appe";
        let jpeg = [
            &original[..2],
            metadata,
            &original[2..],
            b"\xff\xd8private thumbnail",
        ]
        .concat();
        let mut bag = MediaBag::default();
        let item = |contents| crate::MediaItem {
            mime_type: "image/jpeg".into(),
            contents,
        };
        bag.insert("test.jpg", item(jpeg));
        bag.insert(
            "broken.jpg",
            item([&original[..original.len() - 1], metadata].concat()),
        );
        bag.insert(
            "plain.jpg",
            crate::MediaItem {
                mime_type: "application/octet-stream".into(),
                contents: b"not a JPEG".to_vec(),
            },
        );
        let report = redact_document(&mut Pandoc::default(), &mut bag, &typed())?;
        assert_eq!(report.exif_images, 1);
        assert_eq!(report.skipped_images, 2);
        let clean = &bag
            .get("test.jpg")
            .ok_or_else(|| Error::App("Missing JPEG".into()))?
            .contents;
        assert_eq!(Some(clean.clone()), strip_jpeg(original));
        assert!(bag.get("broken.jpg").is_none());
        assert!(bag.get("plain.jpg").is_none());
        Ok(())
    }

    #[test]
    fn png_checks_chunk_lengths_and_crc_and_gif_keeps_image_data() {
        fn png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
            let body = [kind.as_slice(), data].concat();
            [
                &(data.len() as u32).to_be_bytes(),
                body.as_slice(),
                &png_crc(&body).to_be_bytes(),
            ]
            .concat()
        }
        assert_eq!(png_crc(b"IEND"), 0xae42_6082);
        let header = png_chunk(b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0]);
        let image = png_chunk(b"IDAT", b"image data");
        let end = png_chunk(b"IEND", b"");
        let mut png = [PNG_SIGNATURE, header.as_slice()].concat();
        for kind in [b"tEXt", b"iTXt", b"zTXt", b"eXIf", b"tIME"] {
            png.extend(png_chunk(kind, b"private"));
        }
        png.extend(&image);
        png.extend(&end);
        let clean = [PNG_SIGNATURE, &header, &image, &end].concat();
        assert_eq!(strip_png(&png), Some(clean));
        assert!(strip_png(&png[..png.len() - 1]).is_none());
        png[PNG_SIGNATURE.len() + 8] ^= 1;
        assert!(strip_png(&png).is_none());

        let header = b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff";
        let comment = b"\x21\xfe\x07private\x03abc\0";
        let image = b"\x2c\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0\x3b";
        let gif = [header.as_slice(), comment, image].concat();
        assert_eq!(strip_gif(&gif), Some([header.as_slice(), image].concat()));
        assert!(strip_gif(&gif[..gif.len() - 1]).is_none());
    }

    #[test]
    fn fullwidth_colon_and_false_positive_guards() -> Result<()> {
        let mut doc = Pandoc {
            blocks: vec![Block::Para(vec![Inline::Str(
                "password\u{FF1A}s3cr3tVal! use std::a1::b2; foo::1 The bearer of-something Release: 1.2.3.4"
                    .into(),
            )])],
            ..Pandoc::default()
        };
        let options = RedactOptions {
            typed_placeholders: true,
            ..RedactOptions::default()
        };
        let _ = redact_document(&mut doc, &mut MediaBag::default(), &options)?;
        let text = match &doc.blocks[0] {
            Block::Para(inlines) => inlines
                .iter()
                .map(|i| match i {
                    Inline::Str(s) => s.as_str(),
                    _ => "",
                })
                .collect::<String>(),
            _ => String::new(),
        };
        assert!(!text.contains("s3cr3tVal!"), "{text}");
        assert!(text.contains("[REDACTED:SECRET]"), "{text}");
        assert!(text.contains("std::a1::b2"), "{text}");
        assert!(text.contains("foo::1"), "{text}");
        assert!(text.contains("The bearer of-something"), "{text}");
        assert!(text.contains("Release: 1.2.3.4"), "{text}");
        Ok(())
    }

    #[test]
    fn literal_term_preserves_whitespace_boundaries_in_verifier() -> Result<()> {
        let mut doc = Pandoc {
            blocks: vec![Block::code_block(
                Attr::default(),
                "alphabet and alpha end".into(),
            )],
            ..Pandoc::default()
        };
        let options = RedactOptions {
            terms: vec![" alpha ".into()],
            profile: RedactProfile::Metadata,
            ..RedactOptions::default()
        };
        let outcome = redact_document_with_tokens(&mut doc, &mut MediaBag::default(), &options)?;
        assert_eq!(outcome.redacted_tokens, vec![" alpha ".to_owned()]);
        let [Block::CodeBlock(block)] = doc.blocks.as_slice() else {
            unreachable!("expected a code block");
        };
        assert_eq!(block.1.as_str(), "alphabet and[REDACTED]end");
        let mut verifier = RedactionVerifier::new(
            &options,
            &outcome.redacted_tokens,
            &outcome.removed_metadata_values,
        )?;
        let mut leaks = Vec::new();
        verifier.scan_text("doc", block.1.as_str(), &mut leaks);
        assert!(
            leaks.is_empty(),
            "exact boundary term ' alpha ' must not falsely match 'alphabet': {leaks:?}"
        );
        Ok(())
    }

    #[test]
    fn verifier_fails_closed_when_pattern_budget_exceeded() -> Result<()> {
        let options = RedactOptions {
            patterns: vec!["?".repeat(10_001)],
            profile: RedactProfile::Metadata,
            ..RedactOptions::default()
        };
        let mut verifier = RedactionVerifier::new(&options, &[], &[])?;
        let mut leaks = Vec::new();
        verifier.scan_text("doc", &"a".repeat(10_001), &mut leaks);
        assert!(verifier.budget_exceeded());
        assert!(
            leaks.iter().any(|l| l.category == "VERIFIER_INCOMPLETE"),
            "expected VERIFIER_INCOMPLETE leak, got {leaks:?}"
        );
        Ok(())
    }

    #[test]
    fn percent_encoded_values_are_redacted_and_verified() -> Result<()> {
        let pii = RedactOptions {
            profile: RedactProfile::Pii,
            ..typed()
        };
        assert_eq!(
            engine("mailto:alice%40example.com", &pii).0,
            "mailto:[REDACTED:EMAIL]"
        );
        assert_eq!(
            engine("see bob%2540example.org now", &pii).0,
            "see [REDACTED:EMAIL] now"
        );
        assert_eq!(
            engine("100%25 sure, caf%C3%A9", &pii).0,
            "100%25 sure, caf%C3%A9"
        );
        assert_eq!(percent_decoded("a%+1b%4"), None);
        assert_eq!(
            percent_decoded("x%41%C3%A9"),
            Some(("xAé".to_owned(), vec![0, 1, 4, 7, 10]))
        );

        let mut doc = Pandoc {
            blocks: vec![Block::Para(vec![Inline::link(
                Attr::default(),
                vec![Inline::Str("alice@example.com".into())],
                weavon_ast::Target::new("https://example.org/?email=alice%40example.com", ""),
            )])],
            ..Pandoc::default()
        };
        let outcome = redact_document_with_tokens(&mut doc, &mut MediaBag::default(), &pii)?;
        let mut url = String::new();
        walk::walk_inlines_mut(&mut doc, |inline| {
            if let Inline::Link(link) = inline {
                url = link.2.url.to_string();
            }
        });
        assert!(!url.contains("alice"), "{url}");
        let mut verifier = RedactionVerifier::new(&pii, &outcome.redacted_tokens, &[])?;
        let mut leaks = Vec::new();
        verifier.scan_text("out", &url, &mut leaks);
        assert!(leaks.is_empty(), "{leaks:?}");
        verifier.scan_text(
            "out",
            "https://example.org/?email=alice%40example.com",
            &mut leaks,
        );
        assert!(
            leaks.iter().any(|leak| leak.category == "EMAIL"),
            "{leaks:?}"
        );
        Ok(())
    }

    #[test]
    fn uri_credentials_are_one_secret_before_the_email_rule() {
        for profile in [
            RedactProfile::Pii,
            RedactProfile::Secrets,
            RedactProfile::All,
        ] {
            let options = RedactOptions { profile, ..typed() };
            for (source, expected) in [
                (
                    "postgres://admin:SuperSecretPass123@db.internal:5432/prod",
                    "postgres://[REDACTED:SECRET]@db.internal:5432/prod",
                ),
                (
                    "(redis://:hunter2@cache:6379)",
                    "(redis://[REDACTED:SECRET]@cache:6379)",
                ),
            ] {
                assert_eq!(engine(source, &options).0, expected, "{profile:?}");
            }
            let user_only = "https://alice@example.org/x";
            assert!(
                !engine(user_only, &options).0.contains("SECRET"),
                "{profile:?}"
            );
        }
        let metadata = RedactOptions {
            profile: RedactProfile::Metadata,
            ..typed()
        };
        let source = "postgres://admin:pw@db/prod";
        assert_eq!(engine(source, &metadata).0, source);
    }

    #[test]
    fn verifier_accepts_assignments_whose_value_was_redacted() -> Result<()> {
        let mut verifier = RedactionVerifier::new(&RedactOptions::default(), &[], &[])?;
        for clean in [
            "Image URL secret: ![logo](https://corp.com/img?token=\\[REDACTED\\] \"secret title\").",
            "<p>Image URL secret: <img src=\"https://corp.com/img?token=[REDACTED]\" /></p>",
            "secret: [REDACTED:SECRET]",
            "password: https://x.org/?k=[REDACTED]",
        ] {
            let mut leaks = Vec::new();
            verifier.scan_text("out", clean, &mut leaks);
            assert!(leaks.is_empty(), "{clean}: {leaks:?}");
        }
        for leaked in [
            "secret: hunter2",
            "secret: ![x](u?t=[REDACTED]) ghp_1234567890abcdef1234567890abcdef1234",
            "secret: [REDACTED] alice@example.com",
        ] {
            let mut leaks = Vec::new();
            verifier.scan_text("out", leaked, &mut leaks);
            assert!(!leaks.is_empty(), "{leaked}");
        }
        Ok(())
    }

    #[test]
    fn us_phones_and_aws_secret_access_keys() {
        let pii = RedactOptions {
            profile: RedactProfile::Pii,
            ..typed()
        };
        assert_eq!(
            engine("(555) 123-4567 / 555-123-4567 / 555.123.4567", &pii).0,
            "[REDACTED:PHONE] / [REDACTED:PHONE] / [REDACTED:PHONE]"
        );
        // Version numbers with invalid NANP exchange digits must not match as phones.
        assert_eq!(
            engine("release 202.101.2026", &pii).0,
            "release 202.101.2026"
        );

        let secrets = RedactOptions {
            profile: RedactProfile::Secrets,
            ..typed()
        };
        let aws_line = "AWS Access Key: AKIAIOSFODNN7EXAMPLE\nAWS Secret Access Key: wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY";
        let redacted = engine(aws_line, &secrets).0;
        assert!(!redacted.contains("AKIAIOSFODNN7EXAMPLE"), "{redacted}");
        assert!(
            !redacted.contains("wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY"),
            "{redacted}"
        );
        assert_eq!(
            redacted,
            "AWS Access Key: [REDACTED:SECRET]\nAWS Secret Access Key: [REDACTED:SECRET]"
        );

        // Prose mentioning "Asia" must not trigger case-insensitive ASIA AWS key context.
        let asia_prose = "Notes from Asia: wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY";
        assert_eq!(engine(asia_prose, &secrets).0, asia_prose);

        let sha1 = "commit 0123456789abcdef0123456789abcdef01234567 in aws repo";
        assert_eq!(engine(sha1, &secrets).0, sha1);
    }

    #[test]
    fn email_does_not_eat_url_prefixes() {
        let pii = RedactOptions {
            profile: RedactProfile::Pii,
            ..typed()
        };
        assert_eq!(
            engine("https://example.com/alice@secret.com/pic.png", &pii).0,
            "https://example.com/[REDACTED:EMAIL]/pic.png"
        );
        assert_eq!(
            engine("https://example.org/?email=alice%40example.com", &pii).0,
            "https://example.org/?email=[REDACTED:EMAIL]"
        );
        assert_eq!(
            engine("mail a!b@example.com or mailto:a!b@example.com", &pii).0,
            "mail [REDACTED:EMAIL] or mailto:[REDACTED:EMAIL]"
        );
    }

    #[test]
    fn span_div_ids_and_classes_redact_ssn_and_respect_ignore_case() -> Result<()> {
        let mut doc = Pandoc {
            blocks: vec![
                Block::Para(vec![Inline::span(
                    Attr::new("ssn-123-45-6789", vec!["ssn-123-45-6789".into()], vec![]),
                    vec![Inline::Str("Hello".into())],
                )]),
                Block::div(
                    Attr::new("ssn-123-45-6789", vec!["cls-123-45-6789".into()], vec![]),
                    vec![Block::Para(vec![Inline::Str("World".into())])],
                ),
            ],
            ..Pandoc::default()
        };
        redact_document(&mut doc, &mut MediaBag::default(), &typed())?;
        let [Block::Para(inlines), Block::Div(div)] = doc.blocks.as_slice() else {
            unreachable!();
        };
        let [Inline::Span(span)] = inlines.as_slice() else {
            unreachable!();
        };
        assert!(!span.0.id.contains("123-45-6789"), "{}", span.0.id);
        assert!(
            !span.0.classes[0].contains("123-45-6789"),
            "{}",
            span.0.classes[0]
        );
        assert!(!div.0.id.contains("123-45-6789"), "{}", div.0.id);
        assert!(
            !div.0.classes[0].contains("123-45-6789"),
            "{}",
            div.0.classes[0]
        );

        let mut verifier = RedactionVerifier::new(&RedactOptions::default(), &[], &[])?;
        let mut leaks = Vec::new();
        verifier.scan_text(
            "html:output",
            r#"<span id="ssn-123-45-6789">Hello</span>"#,
            &mut leaks,
        );
        assert!(
            leaks.iter().any(|l| l.category == "SSN"),
            "verifier must catch SSN inside HTML id attribute: {leaks:?}"
        );

        let mut case_doc = Pandoc {
            blocks: vec![
                Block::Para(vec![Inline::Str("SecretCode".into())]),
                Block::Para(vec![
                    Inline::span(
                        Attr::new("secretcode", vec![], vec![]),
                        vec![Inline::Str("Lower".into())],
                    ),
                    Inline::span(
                        Attr::new("SecretCode", vec![], vec![]),
                        vec![Inline::Str("Exact".into())],
                    ),
                ]),
            ],
            ..Pandoc::default()
        };
        let sensitive = RedactOptions {
            profile: RedactProfile::Metadata,
            terms: vec!["SecretCode".into()],
            case_insensitive: false,
            ..RedactOptions::default()
        };
        redact_document(&mut case_doc, &mut MediaBag::default(), &sensitive)?;
        let Block::Para(spans) = &case_doc.blocks[1] else {
            unreachable!();
        };
        let [Inline::Span(lower), Inline::Span(exact)] = spans.as_slice() else {
            unreachable!();
        };
        assert_eq!(lower.0.id.as_str(), "secretcode");
        assert_ne!(exact.0.id.as_str(), "SecretCode");

        let mut insensitive_doc = Pandoc {
            blocks: vec![Block::Para(vec![Inline::span(
                Attr::new("secretcode", vec![], vec![]),
                vec![Inline::Str("Lower".into())],
            )])],
            ..Pandoc::default()
        };
        let insensitive = RedactOptions {
            case_insensitive: true,
            ..sensitive
        };
        redact_document(&mut insensitive_doc, &mut MediaBag::default(), &insensitive)?;
        let Block::Para(spans) = &insensitive_doc.blocks[0] else {
            unreachable!();
        };
        let [Inline::Span(lower)] = spans.as_slice() else {
            unreachable!();
        };
        assert_ne!(lower.0.id.as_str(), "secretcode");
        Ok(())
    }

    #[test]
    fn split_email_citation_and_cross_run_emphasis_do_not_leak_or_corrupt() -> Result<()> {
        let cite = weavon_ast::Citation {
            id: "secretcorp.com".into(),
            prefix: vec![],
            suffix: vec![],
            mode: weavon_ast::CitationMode::AuthorInText,
            note_num: 0,
            hash: 0,
        };
        let mut doc = Pandoc {
            blocks: vec![
                Block::Para(vec![
                    Inline::Strong(vec![Inline::Str("alice".into())]),
                    Inline::cite(vec![cite], vec![Inline::Str("@secretcorp.com".into())]),
                ]),
                Block::Para(vec![
                    Inline::Strong(vec![Inline::Str("Project".into())]),
                    Inline::Space,
                    Inline::Emph(vec![Inline::Str("Nightingale".into())]),
                ]),
                Block::Para(vec![
                    Inline::Str("john@exa".into()),
                    Inline::Emph(vec![Inline::Str("mple".into())]),
                    Inline::Str(".com".into()),
                ]),
            ],
            ..Pandoc::default()
        };
        let options = RedactOptions {
            terms: vec!["Project Nightingale".into()],
            ..RedactOptions::default()
        };
        redact_document(&mut doc, &mut MediaBag::default(), &options)?;

        let [Block::Para(p0), Block::Para(p1), Block::Para(p2)] = doc.blocks.as_slice() else {
            unreachable!();
        };
        assert!(
            !p0.iter().any(|i| matches!(i, Inline::Cite(_))),
            "split email Cite must be unwrapped so citationId cannot leak: {p0:?}"
        );
        assert_eq!(
            p1,
            &[Inline::Strong(vec![Inline::Str("[REDACTED]".into())])]
        );
        assert_eq!(p2, &[Inline::Str("[REDACTED]".into())]);
        Ok(())
    }

    #[test]
    fn dotted_version_numbers_are_not_redacted_as_phone_numbers() {
        let pii = RedactOptions {
            profile: RedactProfile::Pii,
            ..typed()
        };
        for sample in [
            "release 202.234.2026",
            "version 202.234.2026",
            "v 202.234.2026",
            "release: 202.234.2026",
            "version 1.202.234.2026",
        ] {
            assert_eq!(
                engine(sample, &pii).0,
                sample,
                "dotted version should not match phone: {sample}"
            );
        }
        assert_eq!(
            engine("call 202.234.2026 now", &pii).0,
            "call [REDACTED:PHONE] now"
        );
        assert_eq!(
            engine("release 202-234-2026 now", &pii).0,
            "release [REDACTED:PHONE] now"
        );
        assert_eq!(
            engine("version +1 202.234.2026 now", &pii).0,
            "version [REDACTED:PHONE] now"
        );
    }

    #[test]
    fn multilingual_adjacent_pii_and_secrets_are_redacted_and_verified() -> Result<()> {
        let cases = [
            (
                "请联系alice@example.com获取资料。",
                "请联系[REDACTED:EMAIL]获取资料。",
                "EMAIL",
            ),
            (
                "alice@example.com으로 연락하고 전화202-555-0199확인하세요.",
                "[REDACTED:EMAIL]으로 연락하고 전화[REDACTED:PHONE]확인하세요.",
                "EMAIL",
            ),
            (
                "マイナンバーは123-45-6789です。APIキーsk-proj-abcdefgh12345678を使用。",
                "マイナンバーは[REDACTED:SSN]です。APIキー[REDACTED:SECRET]を使用。",
                "SSN",
            ),
            (
                "ติดต่อalice@example.comหรือโทร202-555-0199ด่วน",
                "ติดต่อ[REDACTED:EMAIL]หรือโทร[REDACTED:PHONE]ด่วน",
                "EMAIL",
            ),
            (
                "تواصل معalice@example.comبخصوص المفتاحghp_abcdefghijklmnopqrstuvwxyz0123456789هنا.",
                "تواصل مع[REDACTED:EMAIL]بخصوص المفتاح[REDACTED:SECRET]هنا.",
                "SECRET",
            ),
            (
                "कृपयाalice@example.comपर संपर्क करें और123-45-6789भेजें।",
                "कृपया[REDACTED:EMAIL]पर संपर्क करें और[REDACTED:SSN]भेजें।",
                "SSN",
            ),
            (
                "服务器192.0.2.100和卡号4111 1111 1111 1111确认",
                "服务器[REDACTED:IP]和卡号[REDACTED:CARD]确认",
                "IP",
            ),
            (
                "キーAKIAABCDEFGHIJKLMNOP確認",
                "キー[REDACTED:SECRET]確認",
                "SECRET",
            ),
        ];

        let options = typed();
        for (source, expected, expected_leak_cat) in cases {
            assert_eq!(
                engine(source, &options).0,
                expected,
                "failed to redact adjacent non-Latin PII/secret: {source}"
            );

            // Unredacted source must be flagged by RedactionVerifier.
            let mut verifier = RedactionVerifier::new(&options, &[], &[])?;
            let mut leaks = Vec::new();
            verifier.scan_text("doc", source, &mut leaks);
            assert!(
                leaks.iter().any(|leak| leak.category == expected_leak_cat),
                "verifier missed {expected_leak_cat} in {source}: {leaks:?}"
            );

            // Redacted output must pass verification with zero leaks.
            let mut clean_leaks = Vec::new();
            verifier.scan_text("doc", expected, &mut clean_leaks);
            assert!(
                clean_leaks.is_empty(),
                "verifier reported false leak on {expected}: {clean_leaks:?}"
            );
        }

        // Normal Latin words, identifiers, non-ASCII digits, and version numbers stay unredacted.
        for safe in [
            "SKU123-45-6789",
            "é123-45-6789",
            "ə123-45-6789",
            "９123-45-6789",
            "٩123-45-6789",
            "123-45-6789０",
            "x1.2.3.4",
            "v1.2.3.4",
            "version 1.2.3.4",
            "userAKIAABCDEFGHIJKLMNOP",
        ] {
            assert_eq!(engine(safe, &options).0, safe, "false positive on {safe}");
        }
        Ok(())
    }

    #[test]
    fn custom_terms_match_nfc_nfd_and_spaceless_scripts() -> Result<()> {
        // NFD macOS Korean Hangul Jamo for "한국어 비밀프로젝트입니다"
        let nfd_korean = "\u{1112}\u{1161}\u{11AB}\u{1100}\u{116E}\u{11A8}\u{110B}\u{1165} \u{1107}\u{1175}\u{1106}\u{1175}\u{11AF}\u{1111}\u{1173}\u{1105}\u{1169}\u{110C}\u{1166}\u{11A8}\u{1110}\u{1173}\u{110B}\u{1175}\u{11B8}\u{1102}\u{1175}\u{1103}\u{1161}";
        let expected_nfd_korean = "\u{1112}\u{1161}\u{11AB}\u{1100}\u{116E}\u{11A8}\u{110B}\u{1165} [REDACTED:TERM]\u{110B}\u{1175}\u{11B8}\u{1102}\u{1175}\u{1103}\u{1161}";

        // NFD Vietnamese for "Tài liệu mật quan trọng" (including reversed mark order on mật)
        let nfd_vietnamese =
            "Ta\u{0300}i lie\u{0323}\u{0302}u ma\u{0302}\u{0323}t quan tro\u{0323}ng";
        let expected_nfd_vietnamese =
            "Ta\u{0300}i lie\u{0323}\u{0302}u [REDACTED:TERM] quan tro\u{0323}ng";

        let options = RedactOptions {
            terms: vec![
                "비밀프로젝트".into(),
                "mật".into(),
                "秘密项目".into(),
                "極秘計画".into(),
                "سري".into(),
                "गोपनीय".into(),
            ],
            profile: RedactProfile::Metadata,
            ..typed()
        };

        assert_eq!(engine(nfd_korean, &options).0, expected_nfd_korean);
        assert_eq!(
            engine("한국어 비밀프로젝트입니다", &options).0,
            "한국어 [REDACTED:TERM]입니다"
        );
        assert_eq!(engine(nfd_vietnamese, &options).0, expected_nfd_vietnamese);
        assert_eq!(
            engine("Tài liệu mật quan trọng", &options).0,
            "Tài liệu [REDACTED:TERM] quan trọng"
        );
        assert_eq!(
            engine("请查看秘密项目文档和極秘計画資料", &options).0,
            "请查看[REDACTED:TERM]文档和[REDACTED:TERM]資料"
        );
        assert_eq!(
            engine("هذا ملف سري وهذا दस्तावेज़ गोपनीय है", &options).0,
            "هذا ملف [REDACTED:TERM] وهذا दस्तावेज़ [REDACTED:TERM] है"
        );

        // NFD CLI term must also match NFC document text.
        let nfd_term_options = RedactOptions {
            terms: vec![
                "\u{1107}\u{1175}\u{1106}\u{1175}\u{11AF}\u{1111}\u{1173}\u{1105}\u{1169}\u{110C}\u{1166}\u{11A8}\u{1110}\u{1173}".into(),
                "ma\u{0323}\u{0302}t".into(),
            ],
            case_insensitive: true,
            profile: RedactProfile::Metadata,
            ..typed()
        };
        assert_eq!(
            engine("비밀프로젝트와 MẬT", &nfd_term_options).0,
            "[REDACTED:TERM]와 [REDACTED:TERM]"
        );

        // Verifier must catch both NFD and NFC leaks.
        let mut verifier = RedactionVerifier::new(&options, &[], &[])?;
        for leaked in [
            nfd_korean,
            "비밀프로젝트",
            nfd_vietnamese,
            "mật",
            "请查看秘密项目文档",
        ] {
            let mut leaks = Vec::new();
            verifier.scan_text("doc", leaked, &mut leaks);
            assert!(
                leaks.iter().any(|l| l.category == "TERM"),
                "verifier failed to catch term leak in {leaked:?}: {leaks:?}"
            );
        }
        let mut clean_leaks = Vec::new();
        verifier.scan_text("doc", expected_nfd_korean, &mut clean_leaks);
        verifier.scan_text("doc", expected_nfd_vietnamese, &mut clean_leaks);
        assert!(clean_leaks.is_empty(), "unexpected leak: {clean_leaks:?}");
        Ok(())
    }

    #[test]
    fn fullwidth_and_zero_width_obfuscated_pii_are_redacted_and_verified() -> Result<()> {
        let options = RedactOptions {
            profile: RedactProfile::Pii,
            ..typed()
        };
        assert_eq!(
            engine(
                "SSN １２３-４５-６７８９ and １２３－４５－６７８９.",
                &options
            )
            .0,
            "SSN [REDACTED:SSN] and [REDACTED:SSN]."
        );
        assert_eq!(
            engine("Mail ｈｅｉｄｉ＠ｅｘａｍｐｌｅ．ｃｏｍ today.", &options).0,
            "Mail [REDACTED:EMAIL] today."
        );
        assert_eq!(
            engine(
                "Split h\u{200B}e\u{200C}i\u{200D}di@\u{FEFF}example.com end.",
                &options
            )
            .0,
            "Split [REDACTED:EMAIL] end."
        );
        assert_eq!(
            engine("Keep \u{200B}heidi@example.com\u{200B}!", &options).0,
            "Keep \u{200B}[REDACTED:EMAIL]\u{200B}!"
        );

        let mut verifier = RedactionVerifier::new(&options, &[], &[])?;
        for (sample, expected_cat) in [
            ("１２３-４５-６７８９", "SSN"),
            ("ｈｅｉｄｉ＠ｅｘａｍｐｌｅ．ｃｏｍ", "EMAIL"),
            ("h\u{200B}eidi@example.com", "EMAIL"),
        ] {
            let mut leaks = Vec::new();
            verifier.scan_text("doc", sample, &mut leaks);
            assert!(
                leaks.iter().any(|l| l.category == expected_cat),
                "verifier failed to catch {expected_cat} in {sample:?}: {leaks:?}"
            );
        }
        Ok(())
    }
}
