use std::fmt::Write as _;

use weavon_core::revision::Sha256Digest;

use super::{ShieldReport, ShieldVerdict};
use crate::util::push_json_str;

/// The facts that the envelope writes about the document.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct EnvelopeMeta {
    /// The name of the document.
    pub source: Option<String>,
    /// The SHA-256 digest of the source bytes.
    pub source_sha256: Sha256Digest,
    /// The verdict of the scan.
    pub verdict: ShieldVerdict,
    /// `true` when the scan read each part of the document.
    pub complete: bool,
    /// The number of findings of the scan.
    pub finding_count: usize,
    /// A boundary token from the caller. With `None`, the token comes from
    /// the source digest.
    pub boundary_token: Option<String>,
}

impl EnvelopeMeta {
    /// Returns the facts of `report`.
    pub fn from_report(report: &ShieldReport) -> Self {
        EnvelopeMeta {
            source: report.source_name().map(str::to_owned),
            source_sha256: report.source_sha256(),
            verdict: report.verdict(),
            complete: report.complete(),
            finding_count: report.findings().len(),
            boundary_token: None,
        }
    }

    /// Returns the facts of a document that no scan read. The verdict is
    /// [`ShieldVerdict::Incomplete`].
    pub fn unscanned(source_bytes: &[u8]) -> Self {
        EnvelopeMeta {
            source: None,
            source_sha256: Sha256Digest::of(source_bytes),
            verdict: ShieldVerdict::Incomplete,
            complete: false,
            finding_count: 0,
            boundary_token: None,
        }
    }

    /// Sets the boundary token. The envelope changes a token that is not
    /// 16 hexadecimal digits, or that the text contains.
    #[must_use]
    pub fn with_boundary_token(mut self, token: impl Into<String>) -> Self {
        self.boundary_token = Some(token.into());
        self
    }

    /// Sets the name of the document.
    #[must_use]
    pub fn with_source(mut self, source: impl Into<String>) -> Self {
        self.source = Some(source.into());
        self
    }
}

/// Wraps untrusted text in an envelope.
#[derive(Debug, Clone, Copy)]
pub struct UntrustedEnvelope;

/// A wrapped document. It has a text form for a prompt and a JSON form for
/// a tool result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvelopeOutput {
    boundary_token: String,
    text: String,
    json: String,
}

impl EnvelopeOutput {
    /// Returns the boundary token. It is 16 lowercase hexadecimal digits
    /// that the content does not contain.
    pub fn boundary_token(&self) -> &str {
        &self.boundary_token
    }

    /// Returns the text form, which is the open line, the content and the
    /// close line.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Returns the JSON form, one object with the keys `trust`, `source`,
    /// `source_sha256`, `verdict`, `complete`, `finding_count`,
    /// `boundary_token` and `content`.
    pub fn json(&self) -> &str {
        &self.json
    }
}

const MARKER: &str = "WEAVON_UNTRUSTED_DOCUMENT_";

impl UntrustedEnvelope {
    /// Wraps `content` with the facts of `meta`.
    ///
    /// The text form is:
    ///
    /// ```text
    /// <<<WEAVON_UNTRUSTED_DOCUMENT_<token> source="..." sha256="..." verdict="..." complete=true findings=0>>>
    /// content
    /// <<<END_WEAVON_UNTRUSTED_DOCUMENT_<token>>>>
    /// ```
    ///
    /// The content stays byte for byte. A close line in the content has a
    /// different token, so it does not close the envelope.
    pub fn wrap(content: &str, meta: EnvelopeMeta) -> EnvelopeOutput {
        let token = boundary_token(content, &meta);
        EnvelopeOutput {
            text: envelope_text(content, &meta, &token),
            json: envelope_json(content, &meta, &token),
            boundary_token: token,
        }
    }

    /// Returns the text form of [`UntrustedEnvelope::wrap`] and does not
    /// make the JSON form.
    pub fn wrap_text(content: &str, meta: EnvelopeMeta) -> String {
        envelope_text(content, &meta, &boundary_token(content, &meta))
    }
}

fn envelope_text(content: &str, meta: &EnvelopeMeta, token: &str) -> String {
    let mut text = String::with_capacity(content.len() + 256);
    let _ = write!(text, "<<<{MARKER}{token}");
    if let Some(source) = &meta.source {
        let _ = write!(text, " source=\"{}\"", quote_attribute(source));
    }
    let _ = writeln!(
        text,
        " sha256=\"{}\" verdict=\"{}\" complete={} findings={}>>>",
        meta.source_sha256,
        meta.verdict.as_str(),
        meta.complete,
        meta.finding_count
    );
    text.push_str(content);
    if !content.is_empty() && !content.ends_with('\n') {
        text.push('\n');
    }
    let _ = write!(text, "<<<END_{MARKER}{token}>>>");
    text
}

fn boundary_token(content: &str, meta: &EnvelopeMeta) -> String {
    if let Some(token) = &meta.boundary_token
        && token.len() == 16
        && token.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        let token = token.to_ascii_lowercase();
        if !contains_ignore_case(content, &token) {
            return token;
        }
    }
    let mut seed = meta.source_sha256.as_bytes().to_vec();
    if let Some(token) = &meta.boundary_token {
        seed.extend_from_slice(token.as_bytes());
    }
    let mut counter: u64 = 0;
    loop {
        let mut input = seed.clone();
        input.extend_from_slice(&counter.to_le_bytes());
        let digest = Sha256Digest::of(&input).to_string();
        let token = digest.get(..16).unwrap_or(&digest).to_owned();
        if !contains_ignore_case(content, &token) {
            return token;
        }
        counter += 1;
    }
}

fn contains_ignore_case(content: &str, token: &str) -> bool {
    !token.is_empty()
        && content
            .as_bytes()
            .windows(token.len())
            .any(|window| window.eq_ignore_ascii_case(token.as_bytes()))
}

fn quote_attribute(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '"' | '\\' | '<' | '>' | '\u{2028}' | '\u{2029}' | '\u{FFF9}'..='\u{FFFB}' => {
                let _ = write!(out, "\\u{{{:X}}}", u32::from(c));
            }
            c if c.is_control() || super::unicode::is_invisible(c) => {
                let _ = write!(out, "\\u{{{:X}}}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out
}

fn envelope_json(content: &str, meta: &EnvelopeMeta, token: &str) -> String {
    let mut out = String::with_capacity(content.len() + 256);
    out.push_str("{\"trust\":\"untrusted\",\"source\":");
    match &meta.source {
        Some(source) => push_json_str(&mut out, source),
        None => out.push_str("null"),
    }
    let _ = write!(
        out,
        ",\"source_sha256\":\"{}\",\"verdict\":\"{}\",\"complete\":{},\"finding_count\":{},\"boundary_token\":\"{token}\",\"content\":",
        meta.source_sha256,
        meta.verdict.as_str(),
        meta.complete,
        meta.finding_count
    );
    push_json_str(&mut out, content);
    out.push('}');
    out
}

#[cfg(test)]
mod tests {
    use super::{EnvelopeMeta, UntrustedEnvelope};

    #[test]
    fn interlinear_annotation_characters_in_the_source_are_escaped() {
        let meta = EnvelopeMeta::unscanned(b"").with_source("a\u{FFF9}b\u{FFFA}c\u{FFFB}d");
        let output = UntrustedEnvelope::wrap("x", meta);
        let open = output.text().lines().next().unwrap_or_default();
        assert!(
            open.contains(r#" source="a\u{FFF9}b\u{FFFA}c\u{FFFB}d" "#),
            "{open}"
        );
    }

    #[test]
    fn wrap_text_is_the_text_form_of_wrap() {
        let close = "<<<END_WEAVON_UNTRUSTED_DOCUMENT_0123456789abcdef>>>";
        for content in ["", "x", "line\r\n", close] {
            let meta = EnvelopeMeta::unscanned(content.as_bytes())
                .with_boundary_token("0123456789ABCDEF")
                .with_source("doc\u{FFF9}.md");
            let text = UntrustedEnvelope::wrap_text(content, meta.clone());
            assert_eq!(
                text,
                UntrustedEnvelope::wrap(content, meta).text(),
                "{content:?}"
            );
        }
    }
}
