use crate::CrateResult as Result;
use weavon_ast::{Attr, Block, Inline, MetaValue, Pandoc};
use weavon_layout::{Doc, hcat, literal, vcat};

use super::{Write, container, is_letter, meta_items, tagged};
use weavon_core::shared::stringify_meta;
use weavon_templates::{Context, Val};

pub(super) fn xml_id(id: &str) -> String {
    let mut output = String::new();
    for (index, ch) in id.chars().enumerate() {
        let letter = is_letter(ch);
        let continuation = ch.is_ascii_digit()
            || matches!(ch, '.' | '-' | '\u{00B7}' | '\u{0300}'..='\u{036F}' | '\u{203F}'..='\u{2040}');
        let valid = letter || ch == '_' || index > 0 && continuation;
        if valid {
            output.push(ch);
        } else {
            output.push('U');
            weavon_data::push_hex(&mut output, u64::from(u32::from(ch)), 4, true);
        }
    }
    output
}

pub(super) fn credit_roles(vars: &mut Context) {
    let Some(authors) = vars.0.get_mut("author") else {
        return;
    };
    for author in items(authors) {
        let Val::Map(author) = author else { continue };
        let Some(roles) = author.0.get_mut("roles") else {
            continue;
        };
        for role in items(roles) {
            let Val::Map(role) = role else { continue };
            if role.get("credit-name").is_some() {
                continue;
            }
            let Some(Val::Simple(credit)) = role.get("credit") else {
                continue;
            };
            let name = credit_name(&credit.render(None));
            role.insert("credit-name", Val::text(name));
        }
    }
}

fn items(value: &mut Val) -> &mut [Val] {
    match value {
        Val::List(items) => items,
        other => std::slice::from_mut(other),
    }
}

fn credit_name(slug: &str) -> &'static str {
    weavon_data::cold::lookup(weavon_data::cold::JATS_CREDIT, slug).unwrap_or("")
}

pub(super) fn date_parts(value: &MetaValue) -> Option<Vec<String>> {
    let parts = match value {
        MetaValue::MetaMap(date) => {
            if let Some(MetaValue::MetaList(dates)) = date.get("date-parts") {
                let MetaValue::MetaList(parts) = dates.first()? else {
                    return None;
                };
                parts
                    .iter()
                    .take(3)
                    .map(|v| stringify_meta(v).into_string())
                    .collect()
            } else {
                return date_parts(date.get("raw").or_else(|| date.get("literal"))?);
            }
        }
        other => stringify_meta(other)
            .trim()
            .split('-')
            .map(str::to_owned)
            .collect::<Vec<_>>(),
    };
    let (year, rest) = parts.split_first()?;
    if rest.len() > 2 || year.is_empty() || !year.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let month = rest
        .first()
        .map(|month| month.parse::<u8>().ok().filter(|n| (1..=12).contains(n)));
    let day = rest
        .get(1)
        .map(|day| day.parse::<u8>().ok().filter(|n| (1..=31).contains(n)));
    if matches!(month, Some(None)) || matches!(day, Some(None)) {
        return None;
    }
    Some(
        std::iter::once(year.clone())
            .chain(
                month
                    .into_iter()
                    .chain(day)
                    .flatten()
                    .map(|n| format!("{n:02}")),
            )
            .collect(),
    )
}

impl Write<'_> {
    pub(super) fn wrapper_paragraphs(&mut self, blocks: &[Block], level: usize) -> Result<Doc> {
        let mut result = Vec::new();
        for block in blocks {
            let content = self.block(block, level)?;
            if !content.is_empty() {
                result.push(if matches!(block, Block::Plain(_) | Block::Para(_)) {
                    content
                } else {
                    container("p", " specific-use=\"wrapper\"", content)
                });
            }
        }
        Ok(vcat(result))
    }

    pub(super) fn jats_section(
        &mut self,
        a: &Attr,
        unnumbered: bool,
        title: &[Inline],
        children: &[Block],
        nesting: usize,
    ) -> Result<Doc> {
        let attrs = self.id(&a.id);
        let title = tagged("title", "", self.inlines_with_breaks(title, true)?);
        let refs_start = self.refs.len();
        let body = self.blocks(children, nesting + 1)?;
        if nesting == 0
            && body.is_empty()
            && let Some(heading) = self.refs.get_mut(refs_start)
        {
            *heading = title;
            return Ok(Doc::default());
        }
        let label = if self.opts.number_sections && !unnumbered {
            a.get("number")
                .map_or_else(Doc::default, |number| tagged("label", "", self.esc(number)))
        } else {
            Doc::default()
        };
        Ok(container("sec", &attrs, vcat([label, title, body])))
    }

    pub(super) fn jats_references(&mut self, children: &[Block], level: usize) -> Result<Doc> {
        let mut refs = Vec::new();
        let mut mixed = Vec::new();
        let mut heading = None;
        // Element citations list the cited references in the
        // order of the metadata, whatever the div holds.
        for (id, fields) in &self.bibliography {
            refs.push(container(
                "ref",
                &self.id(&weavon_data::concat2("ref-", id)),
                self.citation(fields),
            ));
        }
        for reference in children {
            match reference {
                Block::Div(b) if refs.is_empty() => {
                    let (a, blocks) = &**b;
                    let citation = tagged("mixed-citation", "", self.caption(blocks)?);
                    mixed.push(container("ref", &self.id(&a.id), citation));
                }
                Block::Header(b) => {
                    let (_, _, inlines) = &**b;
                    heading = Some(tagged("title", "", self.inlines(inlines)?));
                }
                _ => {}
            }
        }
        let entries = if refs.is_empty() { mixed } else { refs };
        Ok(if level > 1 {
            container("ref-list", "", vcat(heading.into_iter().chain(entries)))
        } else {
            self.refs
                .push(heading.unwrap_or_else(|| tagged("title", "", Doc::default())));
            self.refs.extend(entries);
            Doc::default()
        })
    }

    pub(super) fn jats_div(&mut self, a: &Attr, children: &[Block], level: usize) -> Result<Doc> {
        let tag = if children
            .iter()
            .all(|block| matches!(block, Block::Plain(_)))
        {
            "p"
        } else {
            "boxed-text"
        };
        Ok(container(
            tag,
            &(self.id(&a.id) + &self.language(a)),
            self.blocks(children, level)?,
        ))
    }

    fn citation(&self, reference: &Fields) -> Doc {
        let mut fields = Vec::new();
        fields.extend(self.citation_names(reference, "author"));
        let book = reference
            .get("type")
            .is_some_and(|kind| stringify_meta(kind) == "book");
        let titles = if book {
            [("title", "source"), ("collection-title", "series")]
        } else {
            [("title", "article-title"), ("container-title", "source")]
        };
        for (key, tag) in titles {
            if let Some(value) = reference.get(key) {
                fields.push(tagged(tag, "", self.esc(&stringify_meta(value))));
            }
        }
        fields.extend(self.citation_names(reference, "editor"));
        for (key, tag) in [
            ("publisher", "publisher-name"),
            ("publisher-place", "publisher-loc"),
        ] {
            if let Some(value) = reference.get(key) {
                fields.push(tagged(tag, "", self.esc(&stringify_meta(value))));
            }
        }
        if let Some(date) = reference
            .get("issued")
            .and_then(|date| self.citation_date(date))
        {
            fields.push(date);
        }
        if let Some(date) = reference
            .get("accessed")
            .and_then(|date| self.citation_date(date))
        {
            fields.push(tagged(
                "date-in-citation",
                " content-type=\"access-date\"",
                date,
            ));
        }
        for key in ["volume", "issue"] {
            if let Some(value) = reference.get(key) {
                fields.push(tagged(key, "", self.esc(&stringify_meta(value))));
            }
        }
        for (key, kind) in [("DOI", "doi"), ("PMID", "pmid"), ("PMCID", "pmcid")] {
            if let Some(value) = reference.get(key).or_else(|| reference.get(kind)) {
                fields.push(tagged(
                    "pub-id",
                    &self.attr("pub-id-type", kind),
                    self.esc(&stringify_meta(value)),
                ));
            }
        }
        if let Some(page) = reference.get("page") {
            let page = stringify_meta(page);
            let (first, last) = page.split_once(['-', '–', '—']).unwrap_or((&page, ""));
            fields.push(tagged("fpage", "", self.esc(first.trim())));
            if !last.is_empty() {
                fields.push(tagged("lpage", "", self.esc(last.trim())));
            }
        } else if let Some(page) = reference.get("page-first") {
            fields.push(tagged("fpage", "", self.esc(&stringify_meta(page))));
        }
        let attrs = reference.get("type").map_or_else(String::new, |kind| {
            self.attr("publication-type", &stringify_meta(kind))
        });
        container("element-citation", &attrs, vcat(fields))
    }

    fn citation_date(&self, value: &MetaValue) -> Option<Doc> {
        let parts = date_parts(value)?;
        let iso = parts.join("-");
        let mut fields = vec![tagged(
            "year",
            &self.attr("iso-8601-date", &iso),
            self.esc(parts.first()?),
        )];
        fields.extend(
            ["month", "day"]
                .into_iter()
                .zip(parts.iter().skip(1))
                .map(|(tag, value)| tagged(tag, "", self.esc(value))),
        );
        Some(hcat(fields))
    }

    fn citation_names(&self, reference: &Fields, key: &str) -> Option<Doc> {
        let names = meta_items(reference.get(key)?).map(|author| {
            let MetaValue::MetaMap(author) = author else {
                return tagged("string-name", "", self.esc(&stringify_meta(author)));
            };
            if let Some(value) = author.get("literal") {
                let name = stringify_meta(value);
                return if name == "others" {
                    literal("<etal/>")
                } else {
                    tagged("string-name", "", self.esc(&name))
                };
            }
            let join = |keys: &[&str]| {
                keys.iter()
                    .filter_map(|key| author.get(*key))
                    .map(stringify_meta)
                    .filter(|value| !value.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            let fields = [
                ("surname", join(&["non-dropping-particle", "family"])),
                ("given-names", join(&["given", "dropping-particle"])),
                ("suffix", join(&["suffix"])),
            ]
            .into_iter()
            .filter(|(_, value)| !value.is_empty())
            .map(|(tag, value)| tagged(tag, "", self.esc(&value)));
            tagged("name", "", hcat(fields))
        });
        Some(container(
            "person-group",
            &self.attr("person-group-type", key),
            vcat(names),
        ))
    }
}

pub(super) type Fields = std::collections::BTreeMap<weavon_ast::Text, MetaValue>;

/// Returns the cited references with their identifiers, in metadata order.
pub(super) fn reference_index(doc: &Pandoc) -> Vec<(weavon_ast::Text, &Fields)> {
    let Some(MetaValue::MetaList(references)) = doc.meta.get("references") else {
        return Vec::new();
    };
    let mut cited: Vec<weavon_ast::Text> = Vec::new();
    weavon_ast::walk::query_inlines(doc, |inline| {
        if let Inline::Cite(b) = inline {
            let (citations, _) = &**b;
            for citation in citations {
                if !cited.contains(&citation.id) {
                    cited.push(citation.id.clone());
                }
            }
        }
    });
    let has_star = cited.iter().any(|c| c == "*");
    references
        .iter()
        .filter_map(|reference| {
            let MetaValue::MetaMap(fields) = reference else {
                return None;
            };
            let id = stringify_meta(fields.get("id")?);
            (has_star || cited.contains(&id)).then_some((id, fields))
        })
        .collect()
}
