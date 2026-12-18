//! The citation filter (`--citeproc`): reads the style, the locale, the
//! references and the citations of a document, runs [`crate::citeproc`] and
//! puts the citations and the bibliography into the document.
//!
//! Pandoc's filter code is under the GPL. These rules come from the Pandoc
//! manual and from black-box probes of Pandoc only.

mod citations;
mod notes;

use std::collections::HashSet;
use weavon_ast::join_text;

use crate::loader::bibliography::{
    bibliography_files, find_style, format_of, load_references, read_abbreviations, to_inlines,
    unknown_format,
};
pub use crate::loader::bibliography::{collect_references, unsupported_bibliography};
#[cfg(test)]
use citations::{Collected, NoteLocation, parse_locator};
use citations::{LOCATOR_NAMES, Visit, collect_citations, locator_terms, visit_citations};
pub use citations::{PageLabel, biblatex_page_label};
use notes::{MoveNotes, clean_quotes, note_citation};

use weavon_ast::{
    Attr, Block, Citation as PandocCitation, CitationMode, Inline, MetaValue, Pandoc, walk,
};
use weavon_core::shared::{stringify, stringify_meta};
use weavon_core::{Context, Error, LogMessage, Result};

use crate::citeproc::{Citation, CitationItem, Input, citeproc_until};
use crate::error::CoreResult;
use crate::eval::EvalError;
use crate::lang::{Lang, parse_lang};
use crate::output::RenderOptions;
use crate::reference::Reference;
use crate::types::{ItemType, Locale, Style, TextCase};

/// Converts a CSL YAML bibliography (the text and the file name) to the
/// metadata maps of its `references`.
pub type YamlReferences<'h> = &'h mut dyn FnMut(&mut Context, &str, &str) -> Result<Vec<MetaValue>>;

/// Bibliography formats that use an external reader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BibFormat {
    /// BibTeX.
    BibTeX,
    /// BibLaTeX.
    BibLaTeX,
    /// Research Information Systems (RIS) tag format.
    Ris,
}

/// Reads bibliography text, its file name and format into reference metadata maps.
pub type BibReferences<'h> =
    &'h mut dyn FnMut(&mut Context, &str, &str, BibFormat) -> Result<Vec<MetaValue>>;

/// The parts of the filter that depend on the program: the resource path
/// and the Markdown reader of a CSL YAML bibliography.
pub struct Hooks<'h> {
    /// The path of a file of the resource path, or `None` when no file has
    /// that name.
    pub find_resource: &'h mut dyn FnMut(&mut Context, &str) -> Option<String>,
    /// The `references` of a CSL YAML bibliography as metadata maps.
    pub yaml_references: YamlReferences<'h>,
    /// Reads references from BibTeX, BibLaTeX or RIS when a reader is available.
    pub bib_references: Option<BibReferences<'h>>,
}

fn evaluation_error(error: EvalError) -> Error {
    let message = match error {
        EvalError::TooDeep => "the citations are nested too deeply",
        EvalError::WorkLimit => "The citations exceed the evaluation limit.",
        EvalError::Deadline => return Error::Timeout,
    };
    Error::App(weavon_core::shared::text_from(message))
}

fn meta_text(doc: &Pandoc, key: &str) -> Option<String> {
    doc.meta.get(key).map(|v| stringify_meta(v).into_string())
}

/// A Boolean metadata field: `true`, or a text such as `yes`.
fn meta_flag(doc: &Pandoc, key: &str) -> Option<bool> {
    match doc.meta.get(key)? {
        MetaValue::MetaBool(b) => Some(*b),
        value => {
            let text = stringify_meta(value).to_lowercase();
            Some(weavon_ast::is_name!(text.as_str(), "true" | "yes" | "on"))
        }
    }
}

/// Runs the citation filter on a document.
pub fn process_citations(context: &mut Context, doc: &mut Pandoc, hooks: Hooks) -> Result<()> {
    process_citations_inner(context, doc, hooks).map_err(Error::from)
}

#[inline(never)]
fn process_citations_inner(
    context: &mut Context,
    doc: &mut Pandoc,
    mut hooks: Hooks,
) -> CoreResult<()> {
    let tf = weavon_core::shared::text_from;
    let to = weavon_core::shared::text_owned;
    let max_depth = context.limits.max_nesting_depth;
    crate::deep::check_document(doc, max_depth)
        .map_err(|_| Error::App(tf("the document is nested too deeply for the citations")))?;
    let style_name = meta_text(doc, "csl").or_else(|| meta_text(doc, "citation-style"));
    let bibliography = bibliography_files(doc);
    let has_references = matches!(doc.meta.get("references"),
        Some(MetaValue::MetaList(items)) if !items.is_empty());
    if style_name.is_none()
        && bibliography.is_empty()
        && !has_references
        && doc.meta.get("citation-abbreviations").is_none()
    {
        let mut has_citations = false;
        visit_citations(doc, &mut |visit| {
            has_citations |= matches!(visit, Visit::Cite { .. })
        });
        if !has_citations {
            return Ok(());
        }
    }
    let deadline = context.deadline();
    Context::check_deadline_at(deadline)?;
    let style = match style_name {
        Some(name) => {
            let path = find_style(context, &name, hooks.find_resource)?;
            crate::loader::read_style(context, &path)?
        }
        None => match crate::loader::read_default_style(context) {
            Ok(style) => style,
            Err(error) => {
                // Pandoc has a built-in style, so the errors of the
                // bibliography files come first.
                for file in &bibliography {
                    if !file.starts_with('/') && (hooks.find_resource)(context, file).is_none() {
                        return Err(Error::ResourceNotFound(tf(file)).into());
                    }
                    if format_of(file).is_none() {
                        return Err(unknown_format(file).into());
                    }
                }
                if let Some(file) = meta_text(doc, "citation-abbreviations")
                    && !file.starts_with('/')
                    && (hooks.find_resource)(context, &file).is_none()
                {
                    return Err(Error::ResourceNotFound(to(file)).into());
                }
                return Err(error.into());
            }
        },
    };
    let lang = match meta_text(doc, "lang") {
        Some(text) => match parse_lang(&text) {
            Ok(lang) => Some(lang),
            Err(_) => {
                context.report(LogMessage::InvalidLang(to(text)));
                None
            }
        },
        None => None,
    };
    let locale = crate::loader::style_locale(context, &style, lang.as_ref())?;

    let mut ris_ids = Vec::new();
    let loaded_refs = load_references(context, doc, &mut hooks, Some(&mut ris_ids))?;
    let mut references = Vec::with_capacity(loaded_refs.len());
    for reference in loaded_refs {
        Context::check_deadline_at(deadline)?;
        references.push(to_inlines(reference, &locale, max_depth)?);
    }
    let abbreviations = match meta_text(doc, "citation-abbreviations") {
        Some(file) => Some(read_abbreviations(context, &file, &mut hooks)?),
        None => None,
    };

    let terms = locator_terms(&locale, &LOCATOR_NAMES);
    let collected = collect_citations(doc, &terms);
    let mut nocite = ris_ids;
    if let Some(value) = doc.meta.get("nocite") {
        walk::query_inlines(value, |inline| {
            if let Inline::Cite(b) = inline {
                let (citations, _) = &**b;
                nocite.extend(citations.iter().map(|c| c.id.to_string()));
            }
        });
    }
    let all = nocite.iter().any(|id| id == "*");
    let mut citations: Vec<Citation> = collected.iter().map(|c| c.citation.clone()).collect();
    // A `nocite` key with no reference gives no warning (oracle).
    let known: HashSet<&str> = references.iter().map(|r| r.id.as_str()).collect();
    let nocite_items: Vec<CitationItem> = nocite
        .iter()
        .filter(|id| known.contains(id.as_str()))
        .map(|id| CitationItem::new(id))
        .collect();
    if !nocite_items.is_empty() {
        citations.push(Citation {
            items: nocite_items,
            ..Citation::default()
        });
    }
    let cited: HashSet<&str> = citations
        .iter()
        .flat_map(|c| &c.items)
        .map(|i| i.id.as_str())
        .collect();
    let references: Vec<Reference<Vec<Inline>>> = references
        .into_iter()
        .filter(|r| all || cited.contains(r.id.as_str()))
        .collect();
    let show_bibliography =
        style.bibliography.is_some() && !meta_flag(doc, "suppress-bibliography").unwrap_or(false);
    let options = RenderOptions {
        // Citations link to entries only when the bibliography is shown.
        link_citations: show_bibliography && meta_flag(doc, "link-citations").unwrap_or(false),
        link_bibliography: meta_flag(doc, "link-bibliography").unwrap_or(true),
    };
    let input = Input {
        style: &style,
        locale: &locale,
        lang: lang.as_ref(),
        abbreviations: abbreviations.as_ref(),
        references,
        citations: &citations,
        max_depth,
    };
    let result = citeproc_until(options, input, deadline).map_err(evaluation_error)?;
    for warning in &result.warnings {
        context.report(LogMessage::CiteprocWarning(tf(warning)));
    }

    if result.citations.len() != citations.len() {
        return Err(Error::App(tf(
            "The citation processor returned an incorrect number of results.",
        ))
        .into());
    }
    let is_note = style.options.is_note_style;
    let mut contents = Vec::with_capacity(collected.len());
    for (cite, rendered) in collected.iter().zip(result.citations) {
        Context::check_deadline_at(deadline)?;
        let inlines = clean_quotes(rendered);
        let inlines = if is_note {
            note_citation(inlines, cite, locale.language.as_ref(), max_depth)?
        } else {
            inlines
        };
        contents.push(inlines);
    }
    let mut contents = contents.into_iter();
    visit_citations(doc, &mut |visit| {
        if let Visit::Cite {
            inline: Inline::Cite(b),
            ..
        } = visit
            && let Some(new) = contents.next()
        {
            let (_, content) = &mut **b;
            *content = new;
        }
    });
    let after_punctuation = meta_flag(doc, "notes-after-punctuation").unwrap_or(is_note);
    let mut mover = MoveNotes {
        after_punctuation,
        punctuation_in_quote: locale.punctuation_in_quote == Some(true),
    };
    walk::walk_mut(doc, &mut mover);

    if show_bibliography {
        let entries: Vec<Block> = result
            .bibliography
            .into_iter()
            .map(|(id, inlines)| {
                let mut inlines = clean_quotes(inlines);
                if let [Inline::Span(left), Inline::Span(right), ..] = inlines.as_mut_slice()
                    && left.0.classes == ["csl-left-margin"]
                    && right.0.classes == ["csl-right-inline"]
                    && !matches!(left.1.last(), Some(Inline::Space))
                {
                    left.1.push(Inline::Space);
                }
                Block::div(
                    Attr::new(join_text!("ref-", id), vec![tf("csl-entry")], Vec::new()),
                    vec![Block::Para(inlines)],
                )
            })
            .collect();
        if !entries.is_empty() {
            insert_bibliography(doc, &style, entries, context.compat_mode().is_native());
        }
    }
    Ok(())
}

/// Puts the bibliography into the div `refs`, or at the end of the
/// document after the `reference-section-title` heading.
fn insert_bibliography(doc: &mut Pandoc, style: &Style, entries: Vec<Block>, native: bool) {
    let tf = weavon_core::shared::text_from;
    let to = weavon_core::shared::text_owned;
    let mut classes: Vec<weavon_ast::Text> = vec![tf("references"), tf("csl-bib-body")];
    if style.options.hanging_indent {
        classes.push(tf("hanging-indent"));
    }
    let mut attributes: Vec<(weavon_ast::Text, weavon_ast::Text)> = Vec::new();
    if let Some(n) = style.options.entry_spacing {
        attributes.push((tf("entry-spacing"), to(n.to_string())));
    }
    if let Some(n) = style.options.line_spacing {
        attributes.push((tf("line-spacing"), to(n.to_string())));
    }
    let mut owners = std::collections::HashMap::new();
    let mut groups = Vec::new();
    if native {
        walk::walk_blocks_mut(&mut doc.blocks, |block| {
            if let Block::Div(b) = block
                && let Some(ids) = b.0.get("x_jats_refs")
            {
                for id in ids.split_whitespace() {
                    owners.entry(id.to_owned()).or_insert(groups.len());
                }
                groups.push(Vec::new());
            }
        });
    }
    if !groups.is_empty() {
        for entry in &entries {
            if let Block::Div(b) = entry
                && let Some(id) = b.0.id.strip_prefix("ref-")
            {
                groups[owners.get(id).copied().unwrap_or(0)].push(entry);
            }
        }
    }
    let mut scoped = groups.into_iter();
    // An unscoped div `refs` gets the full bibliography (oracle).
    let mut found = false;
    walk::walk_blocks_mut(&mut doc.blocks, |block| {
        if let Block::Div(b) = block
            && (b.0.id == "refs" || native && b.0.get("x_jats_refs").is_some())
        {
            let (attr, content) = &mut **b;
            let source = if native && attr.get("x_jats_refs").is_some() {
                attr.attributes.retain(|(key, _)| key != "x_jats_refs");
                scoped.next()
            } else {
                None
            };
            attr.classes.extend(classes.iter().cloned());
            attr.attributes.extend(attributes.iter().cloned());
            if let Some(source) = source {
                content.extend(source.into_iter().cloned());
            } else {
                content.extend(entries.iter().cloned());
            }
            found = true;
        }
    });
    if !found {
        let title = doc.meta.get("reference-section-title").cloned();
        // A final heading is the heading of the bibliography.
        if title.is_none()
            && let Some(Block::Header(b)) = doc.blocks.last_mut()
            && !b.1.classes.iter().any(|c| c == "unnumbered")
        {
            b.1.classes.insert(0, tf("unnumbered"));
        }
        if let Some(title) = &title {
            let title = match title {
                MetaValue::MetaInlines(inlines) => inlines.clone(),
                MetaValue::MetaString(text) => vec![Inline::Str(text.clone())],
                other => vec![Inline::Str(stringify_meta(other))],
            };
            doc.blocks.push(Block::header(
                1,
                Attr::new("bibliography", vec![tf("unnumbered")], Vec::new()),
                title,
            ));
        }
        doc.blocks
            .push(Block::div(Attr::new("refs", classes, attributes), entries));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_references_without_a_style() -> Result<()> {
        let mut context = Context::pure();
        let mut hooks = Hooks {
            find_resource: &mut |_, _| None,
            yaml_references: &mut |_, _, _| Ok(Vec::new()),
            bib_references: None,
        };
        let mut doc = Pandoc::default();
        doc.meta.insert(
            "references",
            MetaValue::MetaList(vec![
                MetaValue::MetaMap(
                    [
                        ("id".into(), MetaValue::MetaString("doe".into())),
                        ("title".into(), MetaValue::MetaString("A Title".into())),
                    ]
                    .into(),
                ),
                MetaValue::MetaMap(Default::default()),
            ]),
        );
        let references = collect_references(&mut context, &doc, &mut hooks)?;
        assert_eq!(references.len(), 1);
        assert_eq!(references[0].id, "doe");
        assert!(
            references[0]
                .variables
                .keys()
                .any(|key| key.as_str() == "title")
        );
        doc.meta
            .insert("bibliography", MetaValue::MetaString("nope.bib".into()));
        assert_eq!(
            collect_references(&mut context, &doc, &mut hooks)
                .err()
                .map(|e| e.to_string()),
            Some("File 'nope.bib' not found in resource path".into())
        );
        Ok(())
    }

    /// Review Neon 1.3.3: the filter stops at the conversion deadline.
    #[test]
    fn an_expired_deadline_stops_the_filter() {
        let mut context = Context::pure();
        context.set_deadline(Some(std::time::Instant::now()));
        let hooks = Hooks {
            find_resource: &mut |_, _| None,
            yaml_references: &mut |_, _, _| Ok(Vec::new()),
            bib_references: None,
        };
        let mut doc = Pandoc::default();
        doc.meta.insert(
            "references",
            MetaValue::MetaList(vec![MetaValue::MetaMap(
                [("id".into(), MetaValue::MetaString("doe".into()))].into(),
            )]),
        );
        let error = process_citations(&mut context, &mut doc, hooks).unwrap_err();
        assert!(error.to_string().contains("deadline"), "{error}");
    }

    #[test]
    fn citation_math_stays_in_the_suffix() {
        let suffix = [
            Inline::Str(",".into()),
            Inline::Space,
            Inline::Math(weavon_ast::MathType::InlineMath, "x^2".into()),
        ];
        assert_eq!(parse_locator(&[], &suffix), (None, suffix.to_vec()));
    }

    #[test]
    fn a_braced_locator_accepts_space_before_the_page_label() {
        let terms = [("p.".into(), "page".into())];
        let suffix = [Inline::Str("{ p.\u{a0}9 }".into())];
        assert_eq!(
            parse_locator(&terms, &suffix),
            (Some(("page".into(), "9 ".into())), vec![])
        );
    }

    #[test]
    fn author_in_text_in_a_note_uses_a_comma_between_nonempty_parts() {
        let cite = Collected {
            citation: Citation::default(),
            note_location: NoteLocation::Inside,
            author_in_text: true,
        };
        let note = |inlines| Inline::span(Attr::new("", vec!["csl-note".into()], vec![]), inlines);
        let author = Inline::Str("Doe".into());
        let title = Inline::Str("Title".into());
        for (input, expected) in [
            (vec![note(vec![title.clone()])], vec![title.clone()]),
            (
                vec![author.clone(), note(vec![])],
                vec![author.clone(), Inline::span(Attr::default(), vec![])],
            ),
            (
                vec![author.clone(), note(vec![title.clone()])],
                vec![author, Inline::Str(",".into()), Inline::Space, title],
            ),
        ] {
            assert_eq!(note_citation(input, &cite, None, 100).ok(), Some(expected));
        }
    }

    #[test]
    fn superscript_citations_can_follow_punctuation() {
        let cite = Inline::cite(
            vec![],
            vec![Inline::Superscript(vec![Inline::Str("1".into())])],
        );
        for after_punctuation in [true, false] {
            let text = Inline::Str("Word".into());
            let comma = Inline::Str(",".into());
            let mut inlines = vec![text.clone(), Inline::Space, cite.clone(), comma.clone()];
            let mut mover = MoveNotes {
                after_punctuation,
                punctuation_in_quote: false,
            };
            walk::VisitorMut::inlines(&mut mover, &mut inlines);
            let expected = if after_punctuation {
                vec![text, comma, cite.clone()]
            } else {
                vec![text, cite.clone(), comma]
            };
            assert_eq!(inlines, expected);
        }
    }
}
