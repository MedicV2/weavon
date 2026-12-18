use super::*;

#[derive(Clone, Copy)]
pub(super) struct McFrame {
    pub(super) is_artifact: bool,
    pub(super) is_figure: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct FigureMcid {
    pub(super) pg: Option<u32>,
    pub(super) stm: Option<u32>,
    pub(super) mcid: i64,
}

#[derive(Clone, Copy)]
pub(super) enum StreamScope {
    Page,
    Form(Option<u32>),
}

#[derive(Default)]
pub(super) struct FigureScanState {
    pub(super) active_forms: Vec<u32>,
    pub(super) visited_forms: HashSet<(u32, Option<u32>, bool, bool)>,
    pub(super) untagged: Vec<String>,
    pub(super) incomplete: Option<String>,
}

#[expect(
    clippy::too_many_arguments,
    reason = "content stream image audit needs document, page id, stream scope, figure mcids, recursion state, and results"
)]
pub(super) fn scan_stream_untagged_images(
    doc: &mut Document<'_>,
    stream: &[u8],
    resources: &Dict,
    page_idx: usize,
    page_obj_id: Option<u32>,
    stream_scope: StreamScope,
    figure_mcids: &HashSet<FigureMcid>,
    initial_artifact: bool,
    initial_figure: bool,
    depth: usize,
    state: &mut FigureScanState,
) {
    if depth > MAX_XOBJECT_DEPTH {
        state.incomplete.get_or_insert_with(|| {
            weavon_ast::join_text!(
                "Form XObject nesting exceeded ",
                MAX_XOBJECT_DEPTH,
                "-level limit during /Figure audit"
            )
        });
        return;
    }
    let max_depth = doc.max_depth();
    let mut parser = Parser::new(stream, 0, max_depth);
    parser.lexer.max_tokens = 2_000_000;
    let mut operands: Vec<Object> = Vec::new();
    let mut in_inline_dict = false;
    let mut mc_stack: Vec<McFrame> = Vec::new();

    let props_dict = doc
        .lookup(resources, "Properties")
        .ok()
        .and_then(|o| o.as_dict().cloned());
    let xobj_dict = doc
        .lookup(resources, "XObject")
        .ok()
        .and_then(|o| o.as_dict().cloned());

    loop {
        let token = match parser.lexer.next() {
            Ok(Some(tok)) => tok,
            Ok(None) | Err(_) => break,
        };
        if in_inline_dict {
            if matches!(token, Token::Keyword(b"ID")) {
                in_inline_dict = false;
                skip_inline_image_data(&mut parser.lexer);
            }
            continue;
        }
        let Token::Keyword(op) = token else {
            if let Ok(obj) = parser.object_from(token, 0)
                && operands.len() < 256
            {
                operands.push(obj);
            }
            continue;
        };
        match op {
            b"BMC" => {
                let tag = operands.first().and_then(Object::as_name).unwrap_or("");
                // BMC carries no property dictionary and cannot reference a /StructTreeRoot /MCID.
                mc_stack.push(McFrame {
                    is_artifact: tag == "Artifact",
                    is_figure: false,
                });
            }
            b"BDC" => {
                let tag = operands.first().and_then(Object::as_name).unwrap_or("");
                let mcid = operands
                    .get(1)
                    .and_then(|o| marked_content_id(doc, props_dict.as_ref(), o));
                let mcid_in_fig = mcid
                    .is_some_and(|m| is_figure_mcid(figure_mcids, stream_scope, page_obj_id, m));
                mc_stack.push(McFrame {
                    is_artifact: tag == "Artifact",
                    is_figure: mcid_in_fig,
                });
            }
            b"EMC" => {
                mc_stack.pop();
            }
            b"BI" => {
                let in_artifact = initial_artifact || mc_stack.iter().any(|f| f.is_artifact);
                let in_figure = initial_figure || mc_stack.iter().any(|f| f.is_figure);
                if !in_artifact && !in_figure {
                    state.untagged.push(weavon_ast::join_text!(
                        "page ",
                        page_idx + 1,
                        " inline image"
                    ));
                }
                in_inline_dict = true;
            }
            b"Do" => {
                if let Some(name) = operands.last().and_then(Object::as_name)
                    && let Some(xobj_ref) = xobj_dict.as_ref().and_then(|d| d.get(name))
                {
                    let in_artifact = initial_artifact || mc_stack.iter().any(|f| f.is_artifact);
                    let in_figure = initial_figure || mc_stack.iter().any(|f| f.is_figure);
                    let ref_id = xobj_ref.ref_id();
                    if let Ok(Object::Stream(xstream)) = doc.resolve(xobj_ref) {
                        let subtype = doc
                            .lookup(&xstream.dict, "Subtype")
                            .ok()
                            .and_then(|o| o.as_name().map(str::to_owned));
                        match subtype.as_deref() {
                            Some("Image") => {
                                if !in_artifact && !in_figure {
                                    state
                                        .untagged
                                        .push(format!("page {} image /{name}", page_idx + 1));
                                }
                            }
                            Some("Form") => {
                                let cyclic =
                                    ref_id.is_some_and(|id| state.active_forms.contains(&id));
                                let already_visited = ref_id.is_some_and(|id| {
                                    state.visited_forms.contains(&(
                                        id,
                                        page_obj_id,
                                        in_artifact,
                                        in_figure,
                                    ))
                                });
                                if !cyclic && !already_visited {
                                    if state.visited_forms.len() >= MAX_RESOURCE_NODES {
                                        state.incomplete.get_or_insert_with(|| {
                                            weavon_ast::join_text!(
                                                "Form XObject traversal exceeded ",
                                                MAX_RESOURCE_NODES,
                                                "-node limit during /Figure audit"
                                            )
                                        });
                                    } else {
                                        if let Some(id) = ref_id {
                                            state.visited_forms.insert((
                                                id,
                                                page_obj_id,
                                                in_artifact,
                                                in_figure,
                                            ));
                                        }
                                        if let Ok(Ok(form_bytes)) = doc.decode_stream(&xstream) {
                                            let sub_res = doc
                                                .lookup(&xstream.dict, "Resources")
                                                .ok()
                                                .and_then(|o| o.as_dict().cloned())
                                                .unwrap_or_else(|| resources.clone());
                                            if let Some(id) = ref_id {
                                                state.active_forms.push(id);
                                            }
                                            scan_stream_untagged_images(
                                                doc,
                                                &form_bytes,
                                                &sub_res,
                                                page_idx,
                                                page_obj_id,
                                                StreamScope::Form(ref_id),
                                                figure_mcids,
                                                in_artifact,
                                                in_figure,
                                                depth + 1,
                                                state,
                                            );
                                            if ref_id.is_some() {
                                                state.active_forms.pop();
                                            }
                                        }
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            _ => {}
        }
        operands.clear();
    }
}

fn marked_content_id(
    doc: &mut Document<'_>,
    props_dict: Option<&Dict>,
    obj: &Object,
) -> Option<i64> {
    match obj {
        Object::Dict(d) => doc.lookup(d, "MCID").ok().and_then(|v| v.as_i64()),
        Object::Name(name) => props_dict
            .and_then(|p| p.get(name.as_ref()))
            .and_then(|entry| doc.resolve(entry).ok())
            .and_then(|o| o.as_dict().cloned())
            .and_then(|d| doc.lookup(&d, "MCID").ok())
            .and_then(|v| v.as_i64()),
        _ => None,
    }
}

fn is_figure_mcid(
    figure_mcids: &HashSet<FigureMcid>,
    stream_scope: StreamScope,
    page_obj_id: Option<u32>,
    mcid: i64,
) -> bool {
    match stream_scope {
        StreamScope::Page => {
            figure_mcids.contains(&FigureMcid {
                pg: page_obj_id,
                stm: None,
                mcid,
            }) || figure_mcids.contains(&FigureMcid {
                pg: None,
                stm: None,
                mcid,
            })
        }
        StreamScope::Form(Some(stm_id)) => {
            figure_mcids.contains(&FigureMcid {
                pg: page_obj_id,
                stm: Some(stm_id),
                mcid,
            }) || figure_mcids.contains(&FigureMcid {
                pg: None,
                stm: Some(stm_id),
                mcid,
            })
        }
        StreamScope::Form(None) => false,
    }
}

pub(super) fn check_figure_alt(
    doc: &mut Document<'_>,
    catalog: &Dict,
    pages: &[Page],
) -> (bool, String) {
    let Ok(root_obj) = doc.lookup(catalog, "StructTreeRoot") else {
        return (
            false,
            "Missing /StructTreeRoot; cannot verify Figure /Alt text.".to_owned(),
        );
    };
    let Some(root) = root_obj.as_dict() else {
        return (
            false,
            "Missing /StructTreeRoot; cannot verify Figure /Alt text.".to_owned(),
        );
    };
    let role_map = load_role_map(doc, root);

    let mut figure_count = 0usize;
    let mut missing_alt = 0usize;
    let mut figure_mcids: HashSet<FigureMcid> = HashSet::new();
    let mut visited: HashSet<u32> = HashSet::new();
    let mut nodes = 0usize;
    let mut truncated = false;
    let mut stack: Vec<(Object, bool, Option<u32>)> = root
        .get("K")
        .cloned()
        .into_iter()
        .map(|k| (k, false, None))
        .collect();

    while let Some((item, in_figure, inherited_pg)) = stack.pop() {
        nodes += 1;
        if nodes > MAX_STRUCT_NODES {
            truncated = true;
            break;
        }
        if let Some(id) = item.ref_id()
            && !visited.insert(id)
        {
            continue;
        }
        let Ok(resolved) = doc.resolve(&item) else {
            continue;
        };
        match resolved {
            Object::Int(mcid) if in_figure => {
                figure_mcids.insert(FigureMcid {
                    pg: inherited_pg,
                    stm: None,
                    mcid,
                });
            }
            Object::Array(kids) => {
                for kid in kids.iter().rev() {
                    stack.push((kid.clone(), in_figure, inherited_pg));
                }
            }
            Object::Dict(dict) => {
                if dict.get("Type").and_then(Object::as_name) == Some("MCR") {
                    if in_figure && let Some(mcid) = dict.get("MCID").and_then(Object::as_i64) {
                        let pg = dict.get("Pg").and_then(Object::ref_id).or(inherited_pg);
                        let stm = dict.get("Stm").and_then(Object::ref_id);
                        figure_mcids.insert(FigureMcid { pg, stm, mcid });
                    }
                    continue;
                }
                let pg = dict.get("Pg").and_then(Object::ref_id).or(inherited_pg);
                let mut child_in_figure = in_figure;
                if let Some(tag) = dict.get("S").and_then(Object::as_name) {
                    let mapped = resolve_role(&role_map, tag);
                    if mapped == "Figure" {
                        figure_count += 1;
                        child_in_figure = true;
                        let has_alt = has_non_empty_pdf_string(doc, &dict, "Alt")
                            || has_non_empty_pdf_string(doc, &dict, "ActualText");
                        if !has_alt {
                            missing_alt += 1;
                        }
                    }
                }
                if let Some(k) = dict.get("K") {
                    stack.push((k.clone(), child_in_figure, pg));
                }
            }
            _ => {}
        }
    }

    if truncated {
        return (
            false,
            weavon_ast::join_text!(
                "Structure tree exceeded ",
                MAX_STRUCT_NODES,
                "-node limit; /Figure /Alt audit is incomplete."
            ),
        );
    }

    let mut scan_state = FigureScanState::default();
    for (page_idx, page) in pages.iter().enumerate() {
        let Ok(stream) = page_content_bytes(doc, page) else {
            continue;
        };
        scan_stream_untagged_images(
            doc,
            &stream,
            &page.resources,
            page_idx,
            page.id,
            StreamScope::Page,
            &figure_mcids,
            false,
            false,
            0,
            &mut scan_state,
        );
    }

    if let Some(reason) = scan_state.incomplete {
        return (
            false,
            weavon_ast::join_text!(reason, "; /Figure /Alt audit is incomplete."),
        );
    }

    if !scan_state.untagged.is_empty() {
        let shown = scan_state
            .untagged
            .into_iter()
            .take(6)
            .collect::<Vec<_>>()
            .join(", ");
        let detail = if missing_alt > 0 {
            format!(
                "{missing_alt} of {figure_count} /Figure structure element(s) are missing /Alt text, and visible content image(s) lack a /Figure tag: {shown}."
            )
        } else {
            weavon_ast::join_text!(
                "Visible content image(s) lack a /Figure structure tag and /Alt text: ",
                shown,
                "."
            )
        };
        return (false, detail);
    }

    if missing_alt == 0 {
        if figure_count == 0 {
            (true, "No /Figure structure elements found.".to_owned())
        } else {
            (
                true,
                weavon_ast::join_text!(
                    "All ",
                    figure_count,
                    " /Figure structure element(s) have non-empty /Alt text."
                ),
            )
        }
    } else {
        (
            false,
            weavon_ast::join_text!(
                missing_alt,
                " of ",
                figure_count,
                " /Figure structure element(s) are missing non-empty /Alt text."
            ),
        )
    }
}

pub(super) fn has_non_empty_pdf_string(doc: &mut Document<'_>, dict: &Dict, key: &str) -> bool {
    match doc.lookup(dict, key) {
        Ok(Object::Str(bytes)) => !text_string(&bytes).trim().is_empty(),
        _ => false,
    }
}
