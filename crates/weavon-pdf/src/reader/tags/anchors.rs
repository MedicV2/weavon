use super::*;

pub(super) fn collect_internal_targets(
    nodes: &[Node],
    explicit: &mut Vec<(usize, Option<f64>)>,
    named: &mut HashSet<String>,
) {
    for node in nodes {
        match node {
            Node::Annot(Some(AnnotTarget::Explicit { page, y })) => explicit.push((*page, *y)),
            Node::Annot(Some(AnnotTarget::Named(name))) => {
                named.insert(name.strip_prefix('#').unwrap_or(name).to_owned());
            }
            Node::Elem(elem) => collect_internal_targets(&elem.kids, explicit, named),
            _ => {}
        }
    }
}

pub(super) fn peek_node_runs<'r>(
    nodes: &[Node],
    runs: &[((usize, i64), Vec<&'r TextRun>)],
    out: &mut Vec<(usize, &'r TextRun)>,
) {
    for node in nodes {
        match node {
            Node::Content { page, mcid } => {
                if let Ok(i) = runs.binary_search_by_key(&(*page, *mcid), |&(k, _)| k) {
                    for run in &runs[i].1 {
                        out.push((*page, *run));
                    }
                }
            }
            Node::Elem(elem) if elem.tag != "Artifact" => peek_node_runs(&elem.kids, runs, out),
            _ => {}
        }
    }
}

pub(super) fn slugify_heading(text: &str, used: &mut HashSet<String>) -> String {
    let mut base = String::new();
    let mut prev_dash = false;
    for c in text.chars() {
        if c.is_alphanumeric() {
            for lc in c.to_lowercase() {
                base.push(lc);
            }
            prev_dash = false;
        } else if (c.is_whitespace() || c == '-' || c == '_') && !base.is_empty() && !prev_dash {
            base.push('-');
            prev_dash = true;
        }
    }
    while base.ends_with('-') {
        base.pop();
    }
    if base.is_empty() {
        base = "section".to_owned();
    }
    if used.insert(base.clone()) {
        return base;
    }
    let mut suffix = 1usize;
    loop {
        let candidate = weavon_ast::join_text!(base, "-", suffix);
        if used.insert(candidate.clone()) {
            return candidate;
        }
        suffix += 1;
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "anchor collector threads tree, run index, and destination tables"
)]
pub(super) fn collect_heading_anchors(
    nodes: &[Node],
    runs: &[((usize, i64), Vec<&TextRun>)],
    named_dests: &[(String, usize, Option<f64>)],
    explicit_dests: &[(usize, Option<f64>)],
    named_links: &HashSet<String>,
    used_slugs: &mut HashSet<String>,
    claimed_named: &mut HashSet<String>,
    heading_ids: &mut Vec<(usize, String)>,
    heading_targets: &mut Vec<(usize, f64, String)>,
) {
    for node in nodes {
        let Node::Elem(elem) = node else { continue };
        if heading_level(elem.tag).is_some() {
            let mut found = Vec::new();
            peek_node_runs(&elem.kids, runs, &mut found);
            if let Some(&(page, first_run)) = found.first() {
                let y = first_run.y;
                let matched_named = named_dests
                    .iter()
                    .filter(|(name, p, ny)| {
                        !claimed_named.contains(name)
                            && *p == page
                            && ny.is_none_or(|ny| (ny - y).abs() <= 30.0)
                    })
                    .min_by(|(_, _, a), (_, _, b)| {
                        let da = a.map_or(15.0, |ny| (ny - y).abs());
                        let db = b.map_or(15.0, |ny| (ny - y).abs());
                        da.total_cmp(&db)
                    })
                    .map(|(name, _, _)| name.clone());
                let is_explicitly_targeted = explicit_dests
                    .iter()
                    .any(|&(p, ty)| p == page && ty.is_none_or(|ty| (ty - y).abs() <= 30.0));
                let assigned = match matched_named {
                    Some(name) if is_explicitly_targeted || named_links.contains(&name) => {
                        claimed_named.insert(name.clone());
                        Some(name)
                    }
                    _ if is_explicitly_targeted => {
                        let heading_text: String = found
                            .iter()
                            .map(|(_, r)| r.text.as_str())
                            .collect::<Vec<_>>()
                            .join(" ");
                        Some(slugify_heading(&heading_text, used_slugs))
                    }
                    _ => None,
                };
                if let Some(id) = assigned {
                    heading_ids.push((std::ptr::from_ref(elem) as usize, id.clone()));
                    heading_targets.push((page, y, id));
                }
            }
        } else {
            collect_heading_anchors(
                &elem.kids,
                runs,
                named_dests,
                explicit_dests,
                named_links,
                used_slugs,
                claimed_named,
                heading_ids,
                heading_targets,
            );
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "note anchor collector threads tree, run index, destination tables, and counter"
)]
pub(super) fn collect_note_anchors(
    nodes: &[Node],
    runs: &[((usize, i64), Vec<&TextRun>)],
    named_dests: &[(String, usize, Option<f64>)],
    explicit_dests: &[(usize, Option<f64>)],
    named_links: &HashSet<String>,
    used_slugs: &mut HashSet<String>,
    claimed_named: &mut HashSet<String>,
    note_counter: &mut usize,
    note_ids: &mut Vec<(usize, String)>,
    note_targets: &mut Vec<(usize, f64, String)>,
) {
    for node in nodes {
        let Node::Elem(elem) = node else { continue };
        if matches!(elem.tag, "Note" | "FENote") {
            let mut found = Vec::new();
            peek_node_runs(&elem.kids, runs, &mut found);
            if let Some(&(page, first_run)) = found.first() {
                let y = first_run.y;
                let matched_named = named_dests
                    .iter()
                    .filter(|(name, p, ny)| {
                        !claimed_named.contains(name)
                            && *p == page
                            && ny.is_none_or(|ny| (ny - y).abs() <= 36.0)
                    })
                    .min_by(|(_, _, a), (_, _, b)| {
                        let da = a.map_or(18.0, |ny| (ny - y).abs());
                        let db = b.map_or(18.0, |ny| (ny - y).abs());
                        da.total_cmp(&db)
                    })
                    .map(|(name, _, _)| name.clone());
                let is_explicitly_targeted = explicit_dests
                    .iter()
                    .any(|&(p, ty)| p == page && ty.is_none_or(|ty| (ty - y).abs() <= 36.0));
                let assigned = match matched_named {
                    Some(name) if is_explicitly_targeted || named_links.contains(&name) => {
                        claimed_named.insert(name.clone());
                        Some(name)
                    }
                    _ if is_explicitly_targeted => {
                        *note_counter += 1;
                        let mut candidate = weavon_ast::join_text!("fn", *note_counter);
                        while !used_slugs.insert(candidate.clone()) {
                            *note_counter += 1;
                            candidate = weavon_ast::join_text!("fn", *note_counter);
                        }
                        Some(candidate)
                    }
                    _ => None,
                };
                if let Some(id) = assigned {
                    note_ids.push((std::ptr::from_ref(elem) as usize, id.clone()));
                    note_targets.push((page, y, id));
                }
            }
        } else {
            collect_note_anchors(
                &elem.kids,
                runs,
                named_dests,
                explicit_dests,
                named_links,
                used_slugs,
                claimed_named,
                note_counter,
                note_ids,
                note_targets,
            );
        }
    }
}
