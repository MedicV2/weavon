use weavon_archive::xml::XmlElement;
use weavon_ast::Inline;

use super::{parse_excel_bool, text_inlines};

fn struck(run: &XmlElement, ns: &str) -> bool {
    run.child(ns, "rPr")
        .and_then(|props| props.child(ns, "strike"))
        .is_some_and(|strike| {
            strike
                .attr_unqualified("val")
                .is_none_or(|value| parse_excel_bool(value) == Some(true))
        })
}

pub(super) fn struck_inlines(item: &XmlElement, ns: &str) -> Option<Vec<Inline>> {
    if item.child(ns, "t").is_some() || !item.children_ns(ns, "r").any(|run| struck(run, ns)) {
        return None;
    }
    let whitespace = |inline: &Inline| matches!(inline, Inline::Space | Inline::SoftBreak);
    let mut tokens = Vec::<(bool, Inline)>::new();
    for run in item.children_ns(ns, "r") {
        let Some(text) = run.child(ns, "t") else {
            continue;
        };
        let strike = struck(run, ns);
        for inline in text_inlines(&text.text()) {
            if whitespace(&inline)
                && let Some((previous_strike, previous)) = tokens.last_mut()
                && whitespace(previous)
            {
                if matches!(inline, Inline::SoftBreak) {
                    *previous = inline;
                }
                *previous_strike &= strike;
            } else {
                tokens.push((strike, inline));
            }
        }
    }
    let mut output = Vec::new();
    let mut group = Vec::new();
    for (strike, inline) in tokens {
        if strike {
            group.push(inline);
        } else {
            if !group.is_empty() {
                output.push(Inline::Strikeout(std::mem::take(&mut group)));
            }
            output.push(inline);
        }
    }
    if !group.is_empty() {
        output.push(Inline::Strikeout(group));
    }
    Some(output)
}
