//! Runs the lint rules over one document.

use std::collections::{HashMap, HashSet};

use weavon_ast::SortCold as _;
use weavon_core::{ByteSpan, Context, Diagnostic, FileId, PathKind};

use crate::util::{crossref_target, has_scheme, join_path, percent_decode};

use super::markup::{Markup, front_matter_end};
use super::{Facts, LintOptions, crossref_key};

pub(super) struct Linter<'a> {
    options: &'a LintOptions,
    source: Option<&'a str>,
    file: Option<FileId>,
    file_name: Option<&'a str>,
    pub(super) out: Vec<Diagnostic>,
}

impl<'a> Linter<'a> {
    pub(super) fn new(
        options: &'a LintOptions,
        source: Option<&'a str>,
        file: Option<FileId>,
        file_name: Option<&'a str>,
    ) -> Self {
        Linter {
            options,
            source,
            file,
            file_name,
            out: Vec::new(),
        }
    }
}

impl Linter<'_> {
    fn is_html_context(&self, span: Option<ByteSpan>) -> bool {
        if let Some(name) = self.file_name {
            let lower = name.to_ascii_lowercase();
            if lower.ends_with(".html") || lower.ends_with(".htm") || lower.ends_with(".xhtml") {
                return true;
            }
        }
        if let Some(span) = span
            && Some(span.file) == self.file
            && let Some(slice) = self
                .source
                .and_then(|s| s.get(span.start as usize..span.end as usize))
            && slice.trim_start().starts_with('<')
        {
            return true;
        }
        self.source.is_some_and(|src| {
            let trimmed = src.trim_start();
            trimmed.starts_with("<!DOCTYPE")
                || trimmed.starts_with("<!doctype")
                || trimmed.starts_with("<html")
                || trimmed.starts_with("<HTML")
        })
    }

    fn enabled(&self, code: &str) -> bool {
        !self.options.disabled_rules.contains(code)
    }

    /// Returns the span of the first occurrence of `needle` in the source.
    fn find(&self, needle: &str) -> Option<ByteSpan> {
        if needle.is_empty() {
            return None;
        }
        let start = self.source?.find(needle)?;
        self.span(start, start + needle.len())
    }

    fn span(&self, start: usize, end: usize) -> Option<ByteSpan> {
        Some(ByteSpan::new(
            self.file?,
            u32::try_from(start).ok()?,
            u32::try_from(end).ok()?,
        ))
    }

    /// Returns the span of the first match of `needle` in the source text
    /// of `outer` that comes after a character of `open` and before a
    /// character of `close`, or at an end. A space in `open` or `close`
    /// stands for any white space.
    fn part(&self, outer: ByteSpan, needle: &str, open: &str, close: &str) -> Option<ByteSpan> {
        if needle.is_empty() || Some(outer.file) != self.file {
            return None;
        }
        let start = outer.start as usize;
        let text = self.source?.get(start..outer.end as usize)?;
        let delimiter =
            |set: &str, c: char| set.contains(c) || set.contains(' ') && c.is_whitespace();
        let (at, _) = text.match_indices(needle).find(|(at, _)| {
            let before = text.get(..*at).and_then(|s| s.chars().next_back());
            let after = text.get(at + needle.len()..).and_then(|s| s.chars().next());
            before.is_none_or(|c| delimiter(open, c)) && after.is_none_or(|c| delimiter(close, c))
        })?;
        self.span(start + at, start + at + needle.len())
    }

    /// Adds `replacement` as the suggestion of `diagnostic` when `target`,
    /// the text that it replaces, has a span. Else the help names the
    /// replacement, and no edit can change the wrong text.
    fn suggest(
        &self,
        diagnostic: Diagnostic,
        target: Option<ByteSpan>,
        replacement: String,
    ) -> Diagnostic {
        if target.is_some() {
            return diagnostic.with_suggestion(replacement);
        }
        let help = diagnostic.help.clone().unwrap_or_default();
        diagnostic.with_help(format!("{} (did you mean {}?)", help, replacement))
    }

    fn emit(&mut self, diagnostic: Diagnostic, span: Option<ByteSpan>) {
        self.out.push(match span {
            Some(span) => diagnostic.with_span(span),
            None => diagnostic,
        });
    }

    pub(super) fn headings(&mut self, facts: &Facts) {
        if !self.enabled("W001") {
            return;
        }
        let mut previous: Option<i64> = None;
        for (level, text, exact) in &facts.headings {
            if let Some(before) = previous
                && *level > before + 1
            {
                let diagnostic = Diagnostic::warning(
                    "W001",
                    format!(
                        "heading level skips from H{} to H{}: \"{}\"",
                        before, level, text
                    ),
                )
                .with_help(format!(
                    "use H{} here, or add the missing heading levels",
                    before + 1
                ));
                let span = exact.or_else(|| self.find(text));
                self.emit(diagnostic, span);
            }
            previous = Some(*level);
        }
    }

    pub(super) fn images(&mut self, facts: &Facts) {
        if !self.enabled("W002") {
            return;
        }
        for (alt, url, exact) in &facts.images {
            if alt.trim().is_empty() {
                let span = exact.or_else(|| self.find(url));
                let help = if self.is_html_context(span) {
                    "add an alt attribute: <img src=\"chart.png\" alt=\"A chart of sales\">"
                } else {
                    "describe the image in the brackets: ![A chart of sales](chart.png)"
                };
                let diagnostic = Diagnostic::warning(
                    "W002",
                    format!("the image {} has no alternative text", url),
                )
                .with_help(help);
                self.emit(diagnostic, span);
            }
        }
    }

    pub(super) fn empty_links(&mut self, facts: &Facts) {
        if !self.enabled("W003") {
            return;
        }
        for (text, has_image, url, exact) in &facts.links {
            let trimmed = text.trim();
            if trimmed.is_empty() && !has_image {
                let span = exact.or_else(|| self.find(&format!("]({}", url)));
                let help = if self.is_html_context(span) {
                    "write link text inside the anchor: <a href=\"guide.md\">Read the guide</a>"
                } else {
                    "write the link text in the brackets: [Read the guide](guide.md)"
                };
                let diagnostic =
                    Diagnostic::warning("W003", format!("the link to {} has no text", url))
                        .with_help(help);
                self.emit(diagnostic, span);
            } else if !has_image && is_generic_link_text(trimmed) {
                let span = exact
                    .or_else(|| self.find(&format!("[{}]({}", trimmed, url)))
                    .or_else(|| self.find(trimmed));
                let diagnostic = Diagnostic::warning(
                    "W003",
                    format!(
                        "the link to {} uses generic non-descriptive text \"{}\"",
                        url, trimmed
                    ),
                )
                .with_help("replace generic link text with a description of the link destination");
                self.emit(diagnostic, span);
            }
        }
    }

    pub(super) fn duplicate_ids(&mut self, facts: &Facts) {
        if !self.enabled("W004") {
            return;
        }
        let mut seen: Vec<(&str, &str)> = Vec::new();
        for (id, kind, exact) in &facts.ids {
            if *kind == "link" || *kind == "image" || *kind == "code" {
                continue;
            }
            match seen.binary_search_by(|(k, _)| (*k).cmp(id.as_str())) {
                Ok(i) => {
                    let first = seen[i].1;
                    let diagnostic = Diagnostic::warning(
                        "W004",
                        format!(
                            "the identifier \"{}\" of a {} is already used by a {}",
                            id, kind, first
                        ),
                    )
                    .with_help("give each element a unique identifier");
                    let span = exact.or_else(|| self.find(&format!("#{}", id)));
                    self.emit(diagnostic, span);
                }
                Err(i) => seen.insert(i, (id, kind)),
            }
        }
    }

    pub(super) fn fragments(&mut self, facts: &Facts) {
        if !self.enabled("W005") {
            return;
        }
        let mut ids: HashSet<&str> = facts.ids.iter().map(|(id, _, _)| id.as_str()).collect();
        ids.extend(self.options.known_targets.iter().map(String::as_str));
        for (_, _, url, exact) in &facts.links {
            let Some(fragment) = url.strip_prefix('#') else {
                continue;
            };
            let target = percent_decode(fragment);
            if fragment.is_empty() || ids.contains(target.as_str()) {
                continue;
            }
            let mut diagnostic = Diagnostic::warning(
                "W005",
                format!(
                    "the link target #{} is not an identifier of the document",
                    fragment
                ),
            )
            .with_help("link to an existing heading or element identifier");
            // The finding has the span of the destination, so that the
            // suggestion replaces only the destination of the link. In
            // `[text](dest "title")` and `<a href="dest">`, the destination
            // is the first match after `(`, `<`, `{`, a quote or `=`. A match
            // in the text comes after `[` or a space, and the title is later.
            let link = exact.or_else(|| self.find(&format!("]({}", url)));
            let target_span = link.map(|span| {
                if Some(span.file) == self.file
                    && let Some(text) = self
                        .source
                        .and_then(|s| s.get(span.start as usize..span.end as usize))
                    && text.starts_with('[')
                    && let Some(sep) = text.rfind("](")
                    && let Some(narrowed) =
                        self.span(span.start as usize + sep + 1, span.end as usize)
                {
                    narrowed
                } else {
                    span
                }
            });
            let destination =
                target_span.and_then(|link| self.part(link, url, "(<{\"'=", " )>}\"'"));
            if let Some(near) = weavon_core::did_you_mean(&target, ids.iter().copied()) {
                diagnostic = self.suggest(diagnostic, destination, format!("#{}", near));
            }
            self.emit(diagnostic, destination.or(link));
        }
    }

    pub(super) fn local_files(&mut self, facts: &Facts, context: &mut Context) {
        if !self.enabled("W006") {
            return;
        }
        let urls = facts
            .links
            .iter()
            .map(|(_, _, url, exact)| ("link", url, exact))
            .chain(
                facts
                    .images
                    .iter()
                    .map(|(_, url, exact)| ("image", url, exact)),
            );
        let base = self.options.base_dir.clone().unwrap_or_default();
        let mut checked = HashSet::new();
        for (kind, url, exact) in urls {
            // A site-root link such as `/img/logo.png` belongs to the site,
            // not to the file system.
            if url.is_empty() || url.starts_with(['#', '/']) || has_scheme(url) {
                continue;
            }
            let path = url.split(['?', '#']).next().unwrap_or(url);
            if path.is_empty() || !checked.insert(path.to_owned()) {
                continue;
            }
            let full = join_path(&base, &percent_decode(path));
            // A host without file access gives an error, so the rule skips the path.
            if let Ok(PathKind::Missing) = context.host().path_kind(&full, true) {
                let diagnostic = Diagnostic::warning(
                    "W006",
                    format!("the {} target {} is not a file ({})", kind, path, full),
                )
                .with_help("fix the path; a relative path starts at the folder of the document");
                let span = exact.or_else(|| self.find(path));
                self.emit(diagnostic, span);
            }
        }
    }

    pub(super) fn tables(&mut self, facts: &Facts) {
        if !self.enabled("W007") {
            return;
        }
        for (number, exact) in &facts.headless_tables {
            self.emit(
                Diagnostic::warning("W007", format!("table {} has no header row", number))
                    .with_help("add a header row, so that screen readers can name the columns"),
                *exact,
            );
        }
    }

    pub(super) fn crossrefs(&mut self, facts: &Facts) {
        if !self.enabled("W008") {
            return;
        }
        let mut ids: HashSet<&str> = facts.ids.iter().map(|(id, _, _)| id.as_str()).collect();
        ids.extend(self.options.known_targets.iter().map(String::as_str));
        let located = self.locate_crossrefs(&facts.literals);
        let mut reported = HashSet::new();
        let cites = facts
            .citations
            .iter()
            .map(|(id, exact)| (id, *exact, false));
        let prose = facts.prose_refs.iter().map(|id| (id, None, true));
        for (id, exact, in_prose) in cites.chain(prose) {
            let Some((_, target)) = crossref_target(id) else {
                continue;
            };
            if ids.contains(target.as_str()) || !reported.insert(target.clone()) {
                continue;
            }
            let span = match located.get(&target) {
                Some(&start) => self.span(start, start + 1 + target.len()),
                None if in_prose && self.source.is_some() => continue,
                None => None,
            };
            let diagnostic =
                Diagnostic::warning("W008", format!("the cross-reference @{} has no target", id))
                    .with_help(crate::util::cat3(
                        "add the label {#",
                        &target,
                        "} to the element",
                    ));
            self.emit(diagnostic, exact.or(span));
        }
    }

    fn locate_crossrefs(&self, literals: &[ByteSpan]) -> HashMap<String, usize> {
        let mut located = HashMap::new();
        let Some(source) = self.source else {
            return located;
        };
        let mut skip: Vec<_> = literals
            .iter()
            .filter(|span| Some(span.file) == self.file)
            .map(|span| (span.start as usize, span.end as usize))
            .collect();
        skip.sort_cold();
        let mut skip = skip.iter();
        let mut markup = Markup::new(source);
        let bytes = source.as_bytes();
        let mut at = front_matter_end(source);
        while at < bytes.len() {
            if let Some(&(_, end)) = skip.as_slice().first().filter(|(start, _)| *start <= at) {
                skip.next();
                at = at.max(end);
            } else if let Some(end) = markup.end(at) {
                at = end;
            } else {
                if bytes[at] == b'@'
                    && !is_escaped(source, at)
                    && let Some(key) = crossref_key(source, at)
                    && let Some((_, target)) = crossref_target(key)
                {
                    located.entry(target).or_insert(at);
                    at += key.len();
                }
                at += 1;
            }
        }
        located
    }

    pub(super) fn citations(&mut self, facts: &Facts) {
        if !self.enabled("W009") {
            return;
        }
        let Some(known) = &self.options.known_citations else {
            return;
        };
        let mut reported = HashSet::new();
        for (id, exact) in &facts.citations {
            if crossref_target(id).is_some() || known.contains(id) || !reported.insert(id.clone()) {
                continue;
            }
            let mut diagnostic = Diagnostic::warning(
                "W009",
                format!("the citation @{} is not in the bibliography", id),
            )
            .with_help("add the entry to the bibliography, or fix the key");
            // A citation can be one of several in brackets, so the finding
            // has the span of its key.
            let key = format!("@{}", id);
            let cite = exact.or_else(|| self.find(&key));
            let key_span = cite.and_then(|cite| self.part(cite, &key, " [;-", " ];,"));
            if let Some(near) = weavon_core::did_you_mean(id, known.iter().map(String::as_str)) {
                diagnostic = self.suggest(diagnostic, key_span, format!("@{}", near));
            }
            self.emit(diagnostic, key_span.or(cite));
        }
    }

    pub(super) fn front_matter(&mut self) {
        if !self.enabled("W010") {
            return;
        }
        let Some(source) = self.source else {
            return;
        };
        for (start, end, value) in float_hazards(source) {
            let diagnostic = Diagnostic::warning(
                "W010",
                format!(
                    "YAML reads the value {} as a float, so its text can change to {}",
                    value,
                    trim_float(&value)
                ),
            )
            .with_help(format!(
                "put the value in quotes to keep the text: \"{}\"",
                value
            ))
            .with_suggestion(format!("\"{}\"", value));
            let span = self.span(start, end);
            self.emit(diagnostic, span);
        }
    }
}

fn is_generic_link_text(text: &str) -> bool {
    let normalized = text
        .trim()
        .trim_end_matches(['.', ',', '!', '?', ':', ';'])
        .trim()
        .to_ascii_lowercase();
    matches!(
        normalized.as_str(),
        "click here" | "here" | "read more" | "link"
    )
}

/// Returns the byte range and the text of each plain decimal scalar with a
/// trailing zero in the YAML front matter of `source`, for example `3.10`.
fn float_hazards(source: &str) -> Vec<(usize, usize, String)> {
    let mut out = Vec::new();
    let body = source.strip_prefix('\u{feff}').unwrap_or(source);
    let offset = source.len() - body.len();
    let mut lines = body.split_inclusive('\n').peekable();
    let Some(first) = lines.next() else {
        return out;
    };
    // A blank line after the first `---` makes it a horizontal rule.
    if first.trim_end() != "---" || lines.peek().is_none_or(|line| line.trim().is_empty()) {
        return out;
    }
    let mut position = offset + first.len();
    for line in lines {
        let text = line.trim_end_matches(['\n', '\r']);
        if text == "---" || text == "..." {
            break;
        }
        if let Some((start, value)) = scalar_value(text)
            && is_float_hazard(value)
        {
            let start = position + start;
            out.push((start, start + value.len(), value.to_owned()));
        }
        position += line.len();
    }
    out
}

/// Returns the offset and the text of the plain scalar of a `key: value` or
/// `- value` line, without a comment.
fn scalar_value(line: &str) -> Option<(usize, &str)> {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') {
        return None;
    }
    let value_start = if let Some(rest) = trimmed.strip_prefix("- ") {
        line.len() - rest.len()
    } else {
        let colon = line.find(": ")?;
        colon + 2
    };
    let value = line.get(value_start..)?;
    let value = match value.split_once(" #") {
        Some((before, _)) => before,
        None => value,
    };
    let lead = value.len() - value.trim_start().len();
    let value = value.trim();
    (!value.is_empty()).then_some((value_start + lead, value))
}

/// Returns `true` for `3.10`, `2.0` or `-1.20`: a decimal with a trailing
/// zero after the point.
fn is_float_hazard(value: &str) -> bool {
    let digits = value.strip_prefix(['+', '-']).unwrap_or(value);
    let Some((whole, fraction)) = digits.split_once('.') else {
        return false;
    };
    !whole.is_empty()
        && whole.bytes().all(|b| b.is_ascii_digit())
        && !fraction.is_empty()
        && fraction.bytes().all(|b| b.is_ascii_digit())
        && fraction.ends_with('0')
}

/// Returns the shortest text of the float: `3.10` gives `3.1`, and `2.0`
/// gives `2`.
fn trim_float(value: &str) -> &str {
    value.trim_end_matches('0').trim_end_matches('.')
}

fn is_escaped(source: &str, at: usize) -> bool {
    !(at - source[..at].trim_end_matches('\\').len()).is_multiple_of(2)
}
