use weavon_ast::callout::{CALLOUT_CLASS, Callout, CalloutCollapse};

use super::*;

/// What a name with a special meaning does to a div. `tools/classes.py`
/// found the names with the oracle and records their matrix in `classes.jsonl`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum DivRule {
    /// The div is never the section of its first heading.
    NoSection,
    /// As `NoSection`, and its units are joined with no separator.
    Columns,
    /// As `NoSection`, and each `width` pair becomes a `style` pair at the end.
    Column,
    /// HTML5 adds `role="list"`. The identifier `refs` has this rule too.
    BibBody,
    /// HTML5 adds `role="listitem"`, and each paragraph inside is plain text.
    Entry,
}

/// The classes with a special meaning on a div.
const DIV_CLASSES: &[(&str, DivRule)] = &[
    ("cell", DivRule::NoSection),
    ("column", DivRule::Column),
    ("columns", DivRule::Columns),
    ("csl-bib-body", DivRule::BibBody),
    ("csl-entry", DivRule::Entry),
    ("fragment", DivRule::NoSection),
];

/// Reads the callout parts of a div other than its content, or `None` for
/// a div that is not a callout. The box keeps the recursive frame of `div` small.
#[inline(never)]
fn callout_view(attr: &Attr) -> Option<Box<Callout>> {
    if !attr.has_class(CALLOUT_CLASS) {
        return None;
    }
    Callout::from_block(&Block::div(attr.clone(), Vec::new())).map(Box::new)
}

/// Returns the value of the first `wrapper` pair.
fn wrapper_value(attr: &Attr) -> Option<&str> {
    attr.attributes
        .iter()
        .find_map(|(key, value)| (key == "wrapper").then_some(value.as_str()))
}

/// Returns `true` when a name of the div has the rule.
fn has_div_rule(attr: &Attr, rule: DivRule) -> bool {
    (rule == DivRule::BibBody && attr.id == "refs")
        || attr
            .classes
            .iter()
            .any(|class| DIV_CLASSES.contains(&(class.as_str(), rule)))
}

/// Returns `true` for a div that is never the section of its first heading.
/// The class `section` cancels the rule.
pub(in super::super) fn never_a_section(attr: &Attr) -> bool {
    !attr.has_class("section")
        && [DivRule::NoSection, DivRule::Columns, DivRule::Column]
            .into_iter()
            .any(|rule| has_div_rule(attr, rule))
}

/// Returns `true` for a `csl-no-*` class.
pub(in super::super) fn is_csl_style_class(class: &str) -> bool {
    weavon_ast::is_name!(class, "csl-no-emph" | "csl-no-strong" | "csl-no-smallcaps")
}

/// Returns `true` for a CSL class that makes a span a `div`.
pub(in super::super) fn is_csl_block_class(class: &str) -> bool {
    weavon_ast::is_name!(
        class,
        "csl-block" | "csl-left-margin" | "csl-right-inline" | "csl-indent"
    )
}

/// Returns the styles of the `csl-no-*` classes, in the fixed order of Pandoc:
/// emphasis, strong emphasis, small capitals. A repeated class counts once.
pub(in super::super) fn csl_styles(classes: &[Text]) -> String {
    [
        ("csl-no-emph", "font-style:normal;"),
        ("csl-no-strong", "font-weight:normal;"),
        ("csl-no-smallcaps", "font-variant:normal;"),
    ]
    .iter()
    .filter(|(class, _)| classes.iter().any(|c| c == class))
    .map(|(_, style)| *style)
    .collect()
}

impl Html<'_> {
    pub(in super::super) fn div(
        &mut self,
        attr: &Attr,
        content: &[Block],
        depth: usize,
        sections: bool,
        extra: Attrs,
    ) -> Result<()> {
        self.wrote_bibliography |= attr.has_class("csl-bib-body");
        if self.native
            && let Some(callout) = callout_view(attr)
        {
            return self.callout(&callout, content, depth, extra);
        }
        if let (false, Some("section"), Some((Block::Header(b), rest))) = (
            sections,
            attr.classes.first().map(Text::as_str),
            content.split_first(),
        ) {
            let (level, heading, inlines) = &**b;
            let section = LooseSection {
                level: *level,
                heading,
                inlines,
                rest,
                rest_spans: None,
            };
            return self.loose_section(attr, &section, depth, extra);
        }
        // Pandoc writes a wrapper div with one block as that block, with the
        // attributes of the div after its own. On the section path, one
        // section that holds all blocks is one block; the attributes go to
        // each unit of the section that has no element.
        let one_section = || {
            sections
                && matches!(content.first(), Some(Block::Header(..)))
                && self.section_spans(content).first() == Some(&content.len())
        };
        if wrapper_value(attr) == Some("1") && (content.len() == 1 || one_section()) {
            // Pandoc computes the attributes of the wrapper after its block,
            // so their warnings come after those of the block.
            let (attrs, later) = self.warn_later(|w| w.wrapper_attrs(attr, extra));
            let written = if sections {
                self.enter(depth).and_then(|depth| {
                    let spans = self.section_spans(content);
                    match self.section_unit(content, &spans, 0) {
                        Some(unit) => self.unit_at_level(unit, depth, &attrs),
                        None => Ok(()),
                    }
                })
            } else {
                match content {
                    [child] if self.block_present(child) => self
                        .enter(depth)
                        .and_then(|depth| self.block_at_level(child, depth, attrs)),
                    [child] => {
                        self.report_skipped_block(child);
                        Ok(())
                    }
                    _ => Ok(()),
                }
            };
            self.report_later(later);
            return written;
        }
        let notes = self.slides.is_some() && attr.has_class("notes");
        if notes && !self.html5() {
            return Ok(());
        }
        // Pandoc computes the attributes after the content, so their
        // warnings come after those of the content.
        let (element, later) = self.warn_later(|w| w.div_element(attr, extra, notes));
        if let Some((name, attrs)) = &element {
            self.open(name, attrs);
            self.out.newline();
        }
        let outer_plain = self.plain_paragraphs;
        self.plain_paragraphs = outer_plain || has_div_rule(attr, DivRule::Entry);
        let incremental = !notes
            && (attr.has_class("incremental")
                || (!attr.has_class("nonincremental") && self.incremental));
        self.push_incremental(incremental);
        let separator = if has_div_rule(attr, DivRule::Columns) {
            ""
        } else {
            "\n"
        };
        // The table of contents goes into a div that is not a section only
        // when the div holds one unit: one block, or one heading with its
        // section (`src/toc.jsonl`).
        let hidden = self.toc_hidden;
        if self.options.table_of_contents && self.options.template.is_some() {
            self.toc_hidden = hidden || self.section_unit_count(content) != 1;
        }
        let pauses = self.slides.is_some() && content.iter().any(slides::is_pause);
        let body = match (sections, pauses) {
            (true, true) => self.section_content(content, None, depth, separator, &[]),
            (true, false) => self.section_units(content, None, depth, separator, &[]),
            (false, true) => self.block_content(content, depth, separator, &[]),
            (false, false) => self.lines(content, depth, separator, &[]),
        };
        self.toc_hidden = hidden;
        self.plain_paragraphs = outer_plain;
        self.pop_incremental();
        body?;
        if let Some((name, _)) = element {
            self.out.newline();
            self.close(name);
        }
        self.report_later(later);
        Ok(())
    }

    /// Writes a callout in native mode. A callout that can fold is a
    /// `details` element with a `summary` title. Other callouts, and each
    /// callout in HTML4, are an `aside` (HTML4: `div`) with a title `div`.
    /// A separate frame keeps these locals off the recursive frame of `div`.
    #[inline(never)]
    pub(super) fn callout(
        &mut self,
        callout: &Callout,
        content: &[Block],
        depth: usize,
        extra: Attrs,
    ) -> Result<()> {
        let kind = callout.kind.as_str();
        let mut classes = vec![
            weavon_core::shared::text_from("callout"),
            format!("callout-{kind}").into(),
        ];
        classes.extend(callout.extra_classes.iter().cloned());
        let mut pairs = vec![(
            weavon_core::shared::text_from("data-callout"),
            weavon_core::shared::text_from(kind),
        )];
        pairs.extend(callout.extra_attrs.iter().cloned());
        // The attributes come after the content in Pandoc, and so do their warnings.
        let (mut attrs, later) =
            self.warn_later(|w| w.attrs(&Attr::new(callout.id.clone(), classes, pairs)));
        attrs.extend(extra);
        let title = match &callout.title {
            Some(title) => self.escape(title),
            None => self.escape(&callout.kind.title()),
        };
        let title_class = [("class".to_owned(), "callout-title".to_owned())];
        let name = match callout.collapse {
            CalloutCollapse::Open | CalloutCollapse::Closed if self.html5() => {
                self.tag_start("details", &attrs);
                if callout.collapse == CalloutCollapse::Open {
                    self.out.text(" open");
                }
                self.out.text(">");
                self.out.newline();
                self.text_element("summary", &title_class, &title);
                "details"
            }
            _ => {
                let name = if self.html5() { "aside" } else { "div" };
                self.open(name, &attrs);
                self.out.newline();
                self.text_element("div", &title_class, &title);
                name
            }
        };
        self.out.newline();
        // The headings of a callout are not in the table of contents.
        let hidden = self.toc_hidden;
        if self.options.table_of_contents && self.options.template.is_some() {
            self.toc_hidden = true;
        }
        let body_class = [("class".to_owned(), "callout-body".to_owned())];
        let body = self.block_element("div", &body_class, |w| w.lines(content, depth, "\n", &[]));
        self.toc_hidden = hidden;
        body?;
        self.out.newline();
        self.close(name);
        self.report_later(later);
        Ok(())
    }

    /// Returns the attributes of a wrapper div without its `wrapper` pair.
    #[inline(never)]
    fn wrapper_attrs(&self, attr: &Attr, extra: Attrs) -> Attrs {
        let pairs = attr
            .attributes
            .iter()
            .filter(|(key, _)| key != "wrapper")
            .cloned()
            .collect();
        let own = Attr::new(attr.id.clone(), attr.classes.clone(), pairs);
        let mut attrs = self.attrs(&own);
        attrs.extend(extra);
        attrs
    }

    /// Returns the element and the attributes of a div, or `None` when the
    /// div gives its content without an element. A separate frame keeps
    /// these locals off the recursive frame of `div`.
    #[inline(never)]
    fn div_element(&self, attr: &Attr, extra: Attrs, notes: bool) -> Option<(&'static str, Attrs)> {
        if notes {
            let mut attrs = self.attrs(attr);
            attrs.extend(extra);
            if self.revealjs() {
                return Some(("aside", attrs));
            }
            attrs.push(("role".into(), "note".into()));
            return Some(("div", attrs));
        }
        let attr = if self.slides.is_some()
            && (attr.has_class("incremental") || attr.has_class("nonincremental"))
        {
            let mut attr = attr.clone();
            attr.classes
                .retain(|class| !matches!(class.as_str(), "incremental" | "nonincremental"));
            if attr.id.is_empty()
                && attr.classes.is_empty()
                && attr.attributes.is_empty()
                && extra.is_empty()
            {
                return None;
            }
            std::borrow::Cow::Owned(attr)
        } else {
            std::borrow::Cow::Borrowed(attr)
        };
        let (name, attr) = if attr.has_class("section") && self.html5() {
            let classes = attr
                .classes
                .iter()
                .filter(|c| *c != "section")
                .cloned()
                .collect();
            (
                "section",
                Attr::new(attr.id.clone(), classes, attr.attributes.clone()),
            )
        } else {
            ("div", attr.into_owned())
        };
        let mut attrs = self.div_attrs(&attr);
        attrs.extend(extra);
        Some((name, attrs))
    }

    /// Returns the attributes of a `div` element with the rules of its
    /// special names. A pair that a rule adds comes last, so an own pair with
    /// the same key wins with a warning, as in Pandoc.
    #[inline(never)]
    fn div_attrs(&self, attr: &Attr) -> Attrs {
        let mut pairs = attr.attributes.clone();
        if has_div_rule(attr, DivRule::Column) {
            let (widths, mut rest): (Vec<_>, Vec<_>) =
                pairs.into_iter().partition(|(key, _)| key == "width");
            rest.extend(widths.into_iter().map(|(_, value)| {
                (
                    weavon_core::shared::text_from("style"),
                    weavon_ast::join_text!("width:", value, ";").into(),
                )
            }));
            pairs = rest;
        }
        if self.html5() {
            for (rule, role) in [(DivRule::BibBody, "list"), (DivRule::Entry, "listitem")] {
                if has_div_rule(attr, rule) {
                    pairs.push((
                        weavon_core::shared::text_from("role"),
                        weavon_core::shared::text_from(role),
                    ));
                }
            }
        }
        self.attrs(&Attr::new(attr.id.clone(), attr.classes.clone(), pairs))
    }
}
