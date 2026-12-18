#[cfg(any(feature = "format-html", feature = "format-office"))]
use super::markup::{css, html};
use super::rules::{self, ConstRule, Rule};
use super::stages::Stage;
use super::{ScanStages, ShieldFinding, ShieldOptions, ShieldSeverity, unicode};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Site {
    pub(crate) part: Option<String>,
    pub(crate) locator: Option<String>,
    pub(crate) span: Option<(usize, usize)>,
    pub(crate) hidden_part: Option<Rule>,
}

impl Site {
    pub(crate) fn part(part: impl Into<String>) -> Self {
        Site {
            part: Some(part.into()),
            ..Site::default()
        }
    }

    pub(crate) fn span(start: usize, end: usize) -> Self {
        Site {
            span: Some((start, end)),
            ..Site::default()
        }
    }

    #[must_use]
    pub(crate) fn with_locator(mut self, locator: Option<String>) -> Self {
        self.locator = locator;
        self
    }

    pub(crate) fn sub(&self, start: usize, end: usize) -> Site {
        Site {
            span: self.span.map(|(base, _)| (base + start, base + end)),
            ..self.clone()
        }
    }
}

type FindingKey = (Rule, Option<String>, Option<(usize, usize)>, String);

pub(crate) struct Sink<'a> {
    pub(crate) options: &'a ShieldOptions,
    pub(crate) stages: &'a ScanStages,
    pub(super) findings: Vec<ShieldFinding>,
    seen: Vec<FindingKey>,
    pub(super) truncated: bool,
    pub(crate) decoded_left: u64,
    missing: u16,
}

impl<'a> Sink<'a> {
    pub(super) fn new(options: &'a ShieldOptions, stages: &'a ScanStages) -> Self {
        Sink {
            options,
            stages,
            findings: Vec::new(),
            seen: Vec::new(),
            truncated: false,
            decoded_left: options.limits.max_embedded_size,
            missing: 0,
        }
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn missing(&mut self, stage: Stage, site: &Site) {
        let bit = 1 << stage as u16;
        if self.missing & bit == 0 {
            self.missing |= bit;
            self.push_incomplete(
                site,
                stage.name(),
                weavon_ast::join_text!(
                    "The scan runs without its ",
                    stage.name(),
                    " stage, so it did not read the parts that need that stage."
                ),
            );
        }
    }

    pub(crate) fn push(
        &mut self,
        rule: Rule,
        severity: ShieldSeverity,
        site: &Site,
        snippet: &str,
        message: String,
    ) {
        if let Some((site, snippet, message)) = self.admit(rule, site, snippet, message) {
            self.findings
                .push(rule.finding(severity, &site, snippet, message));
        }
    }

    pub(crate) fn push_const(
        &mut self,
        rule: ConstRule,
        severity: ShieldSeverity,
        site: &Site,
        snippet: &str,
        message: String,
    ) {
        if let Some((site, snippet, message)) = self.admit(rule.rule, site, snippet, message) {
            self.findings
                .push(rule.finding(severity, &site, snippet, message));
        }
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn incomplete(&mut self, site: &Site, message: String) {
        self.push_incomplete(site, "", message);
    }

    fn push_incomplete(&mut self, site: &Site, snippet: &str, message: String) {
        self.push_const(
            rules::INCOMPLETE_RULE,
            ShieldSeverity::Low,
            site,
            snippet,
            message,
        );
    }

    fn admit(
        &mut self,
        rule: Rule,
        site: &Site,
        snippet: &str,
        message: String,
    ) -> Option<(Site, String, String)> {
        if self.truncated {
            return None;
        }
        let snippet = unicode::sanitize_snippet(snippet);
        let key = (rule, site.part.clone(), site.span, snippet.clone());
        if self.seen.contains(&key) {
            return None;
        }
        if self.findings.len() >= self.options.max_findings {
            self.truncated = true;
            self.findings.push(rules::incomplete(
                &Site::default(),
                String::new(),
                weavon_ast::join_text!(
                    "The scan found more than ",
                    self.options.max_findings,
                    " findings and kept only the first ",
                    self.options.max_findings,
                    "."
                ),
            ));
            return None;
        }
        self.seen.push(key);
        let site = Site {
            part: site
                .part
                .as_deref()
                .map(|part| unicode::escape_text(part).into_owned()),
            locator: site
                .locator
                .as_deref()
                .map(|locator| unicode::escape_text(locator).into_owned()),
            span: site.span,
            hidden_part: site.hidden_part,
        };
        Some((site, snippet, unicode::escape_text(&message).into_owned()))
    }

    pub(crate) fn found(&self, rule: Rule) -> bool {
        self.seen.iter().any(|key| key.0 == rule)
    }

    pub(crate) fn hidden_text(&mut self, rule: Rule, site: &Site, text: &str) {
        match self.stages.intent {
            Some(intent) => intent.hidden(self, rule, site, text),
            None => self.missing(Stage::Intent, site),
        }
    }

    pub(crate) fn visible_text(&mut self, site: &Site, text: &str) {
        if let Some(rule) = site.hidden_part {
            return self.hidden_text(rule, site, text);
        }
        match self.stages.intent {
            Some(intent) => (intent.visible)(self, site, text),
            None => self.missing(Stage::Intent, site),
        }
    }

    pub(crate) fn code_text(&mut self, site: &Site, text: &str) {
        if !self.options.check_visible_directives {
            return;
        }
        match self.stages.intent {
            Some(intent) => (intent.code)(self, site, text),
            None => self.missing(Stage::Intent, site),
        }
    }

    pub(crate) fn unicode(&mut self, site: &Site, text: &str) {
        self.unicode_hits(site, text, true);
    }

    pub(crate) fn unicode_decoded(&mut self, site: &Site, text: &str) {
        self.unicode_hits(site, text, false);
    }

    fn unicode_hits(&mut self, site: &Site, text: &str, spans: bool) {
        match self.stages.unicode {
            Some(report) => report(self, site, text, spans),
            None => self.missing(Stage::Unicode, site),
        }
    }

    pub(crate) fn hidden(&mut self, rule: Rule, site: &Site, text: &str) {
        self.unicode(site, text);
        self.hidden_text(rule, site, text);
    }

    #[cfg(any(feature = "format-html", feature = "format-office"))]
    pub(crate) fn visible(&mut self, site: &Site, text: &str) {
        self.unicode(site, text);
        self.visible_text(site, text);
    }

    #[cfg(any(feature = "format-html", feature = "format-office"))]
    pub(crate) fn html(&mut self, text: &str, mode: html::Mode, sheet: &css::Sheet, site: &Site) {
        match self.stages.markup_html_css {
            Some(html) => (html.scan)(self, text, mode, sheet, site),
            None => self.missing(Stage::MarkupHtmlCss, site),
        }
    }

    #[cfg(any(feature = "format-html", feature = "format-office"))]
    pub(crate) fn style(&mut self, sheet: &mut css::Sheet, text: &str, site: &Site) {
        if let Some(html) = self.stages.markup_html_css {
            match html.add_sheet {
                Some(add) => add(sheet, text),
                None => self.missing(Stage::MarkupHtmlCss, site),
            }
        }
    }
}
