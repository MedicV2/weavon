use super::*;
use weavon_ast::join_text;

/// Extracted text, metadata, annotations, structure-tree strings, and embedded
/// images from a PDF, used by `weavon redact --verify` to audit that zero
/// sensitive tokens or forbidden metadata survive in any PDF layer.
#[derive(Debug, Default)]
pub struct PdfAuditSurface {
    /// Total number of pages in the PDF.
    pub page_count: usize,
    /// Per-page extracted text layers `(1-based page, text)`, including artifact runs.
    pub page_texts: Vec<(usize, String)>,
    /// Per-page and Form XObject decoded text operands (never raw PDF operator keywords).
    pub raw_stream_texts: Vec<(usize, String)>,
    /// `/ActualText` entries `(location, value)` from content streams, `/Properties`, and structure tree.
    pub actual_texts: Vec<(String, String)>,
    /// `/Alt` and `/E` entries `(location, value)` from content streams, `/Properties`, and structure tree.
    pub alt_texts: Vec<(String, String)>,
    /// `/Info` dictionary string entries `(key, value)`.
    pub info_entries: Vec<(String, String)>,
    /// Raw XMP metadata XML from Catalog `/Metadata`, if present.
    pub xmp_metadata: Option<String>,
    /// Additional XMP metadata streams `(location, xml)` found on Image or Form XObjects.
    pub extra_xmp: Vec<(String, String)>,
    /// Link annotation `/URI` and `/Contents` entries `(location, value)`.
    pub link_uris: Vec<(String, String)>,
    /// Raw embedded JPEG streams `(location, bytes)` found in page and nested Form XObjects.
    pub embedded_jpegs: Vec<(String, Vec<u8>)>,
    /// Non-empty whenever any part of the PDF audit was truncated, undecodable, or hit a budget/limit.
    pub incomplete_reasons: Vec<String>,
}

pub(super) fn join_interpreted_runs(runs: &[TextRun]) -> String {
    let mut out = String::new();
    let mut prev: Option<&TextRun> = None;
    for run in runs {
        if let Some(p) = prev {
            let size = p.font_size.max(run.font_size).max(1.0);
            let same_line = (p.y - run.y).abs() <= 0.35 * size;
            if !same_line {
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
            } else {
                let gap = run.x - p.end_x;
                if gap > 0.18 * size
                    && !out.ends_with(char::is_whitespace)
                    && !run.text.starts_with(char::is_whitespace)
                {
                    out.push(' ');
                }
            }
        }
        out.push_str(&run.text);
        prev = Some(run);
    }
    out
}

pub(super) fn collect_marked_dict_strings(
    doc: &mut Document<'_>,
    dict: &Dict,
    loc_prefix: &str,
    surface: &mut PdfAuditSurface,
) {
    if let Ok(Object::Str(raw)) = doc.lookup(dict, "ActualText") {
        let text = text_string(&raw);
        if !text.is_empty() {
            surface
                .actual_texts
                .push((join_text!(loc_prefix, ":ActualText"), text));
        }
    }
    if let Ok(Object::Str(raw)) = doc.lookup(dict, "Alt") {
        let text = text_string(&raw);
        if !text.is_empty() {
            surface
                .alt_texts
                .push((join_text!(loc_prefix, ":Alt"), text));
        }
    }
    if let Ok(Object::Str(raw)) = doc.lookup(dict, "E") {
        let text = text_string(&raw);
        if !text.is_empty() {
            surface.alt_texts.push((join_text!(loc_prefix, ":E"), text));
        }
    }
}

/// Scans a decoded content stream (page or Form XObject) and extracts ONLY decoded
/// text operands (`Tj`, `TJ`, `'`, `"`) and `/ActualText`/`/Alt`/`/E` property
/// dictionary strings — never raw PDF operator keywords such as `BT`, `ET`, or `Tf`.
pub(super) fn scan_audit_content_stream(
    doc: &mut Document<'_>,
    stream: &[u8],
    loc_prefix: &str,
    surface: &mut PdfAuditSurface,
) -> String {
    let mut text_out = String::new();
    let max_depth = doc.max_depth();
    let mut parser = Parser::new(stream, 0, max_depth);
    parser.lexer.max_tokens = 2_000_000;
    let mut operands: Vec<Object> = Vec::new();
    let mut in_inline_dict = false;

    loop {
        let token = match parser.lexer.next() {
            Ok(Some(tok)) => tok,
            Ok(None) => break,
            Err(err) => {
                surface.incomplete_reasons.push(join_text!(
                    loc_prefix,
                    ": content stream tokenization failed or exceeded limit: ",
                    err
                ));
                break;
            }
        };
        if in_inline_dict {
            if matches!(token, Token::Keyword(b"ID")) {
                in_inline_dict = false;
                skip_inline_image_data(&mut parser.lexer);
            }
            continue;
        }
        let Token::Keyword(op) = token else {
            match parser.object_from(token, 0) {
                Ok(obj) => {
                    if operands.len() < 256 {
                        operands.push(obj);
                    }
                }
                Err(err) => {
                    surface.incomplete_reasons.push(join_text!(
                        loc_prefix,
                        ": content stream operand parse failed: ",
                        err
                    ));
                    break;
                }
            }
            continue;
        };
        match op {
            b"BI" => {
                in_inline_dict = true;
            }
            b"Tj" => {
                if let Some(bytes) = operands.last().and_then(Object::as_bytes) {
                    text_out.push_str(&text_string(bytes));
                }
            }
            b"'" | b"\"" => {
                if !text_out.is_empty() && !text_out.ends_with('\n') {
                    text_out.push('\n');
                }
                if let Some(bytes) = operands.last().and_then(Object::as_bytes) {
                    text_out.push_str(&text_string(bytes));
                }
            }
            b"TJ" => {
                if let Some(items) = operands.last().and_then(Object::as_array) {
                    for item in items.iter() {
                        match item {
                            Object::Str(bytes) => text_out.push_str(&text_string(bytes)),
                            other => {
                                if let Some(adj) = other.as_f64()
                                    && adj < -180.0
                                    && !text_out.is_empty()
                                    && !text_out.ends_with(char::is_whitespace)
                                {
                                    text_out.push(' ');
                                }
                            }
                        }
                    }
                }
            }
            b"Td" | b"TD" | b"Tm" | b"T*" | b"ET" => {
                if !text_out.is_empty() && !text_out.ends_with('\n') {
                    text_out.push('\n');
                }
            }
            b"BDC" | b"DP" => {
                if let Some(Object::Dict(dict)) = operands.get(1) {
                    collect_marked_dict_strings(doc, dict, loc_prefix, surface);
                }
            }
            _ => {}
        }
        operands.clear();
    }
    text_out
}

#[expect(
    clippy::too_many_arguments,
    reason = "recursive resource walk tracks document, page number, cycle/depth guards, and audit surface"
)]
pub(super) fn audit_resources_recursive(
    doc: &mut Document<'_>,
    resources: &Dict,
    page_num: usize,
    loc_prefix: &str,
    depth: usize,
    nodes_seen: &mut usize,
    visited_xobjects: &mut HashSet<u32>,
    visited_properties: &mut HashSet<u32>,
    surface: &mut PdfAuditSurface,
) {
    *nodes_seen += 1;
    if *nodes_seen > MAX_RESOURCE_NODES {
        surface.incomplete_reasons.push(join_text!(
            loc_prefix,
            ": resource audit exceeded ",
            MAX_RESOURCE_NODES,
            "-node limit"
        ));
        return;
    }
    if depth > MAX_XOBJECT_DEPTH {
        surface.incomplete_reasons.push(join_text!(
            loc_prefix,
            ": Form XObject recursion exceeded ",
            MAX_XOBJECT_DEPTH,
            "-level limit"
        ));
        return;
    }

    // 1. Inspect `/Properties` for `/ActualText`, `/Alt`, and `/E` marked-content dictionaries.
    match doc.lookup(resources, "Properties") {
        Ok(Object::Dict(props)) => {
            for (prop_name, prop_val) in props.iter() {
                if let Some(id) = prop_val.ref_id()
                    && !visited_properties.insert(id)
                {
                    continue;
                }
                match doc.resolve(prop_val) {
                    Ok(Object::Dict(prop_dict)) => {
                        let prop_loc = join_text!(loc_prefix, ":prop-", prop_name);
                        collect_marked_dict_strings(doc, &prop_dict, &prop_loc, surface);
                    }
                    Ok(_) => {}
                    Err(err) => surface.incomplete_reasons.push(format!(
                        "{loc_prefix}:prop-{prop_name}: could not resolve property dict: {err}"
                    )),
                }
            }
        }
        Ok(_) => {}
        Err(err) => surface.incomplete_reasons.push(join_text!(
            loc_prefix,
            ": could not resolve /Properties: ",
            err
        )),
    }

    // 2. Inspect `/XObject` for embedded JPEGs, image XMP metadata, and nested Form XObjects.
    match doc.lookup(resources, "XObject") {
        Ok(Object::Dict(xobj_dict)) => {
            for (name, val) in xobj_dict.iter() {
                if let Some(id) = val.ref_id()
                    && !visited_xobjects.insert(id)
                {
                    continue;
                }
                let xobj_loc = join_text!(loc_prefix, ":xobj-", name);
                let resolved = match doc.resolve(val) {
                    Ok(obj) => obj,
                    Err(err) => {
                        surface.incomplete_reasons.push(join_text!(
                            xobj_loc,
                            ": could not resolve XObject: ",
                            err
                        ));
                        continue;
                    }
                };
                let Object::Stream(stream) = resolved else {
                    continue;
                };
                let subtype = doc
                    .lookup(&stream.dict, "Subtype")
                    .ok()
                    .and_then(|o| o.as_name().map(str::to_owned));
                match subtype.as_deref() {
                    Some("Image") => {
                        let is_dct = match doc.lookup(&stream.dict, "Filter") {
                            Ok(Object::Name(f)) => f.as_ref() == "DCTDecode",
                            Ok(Object::Array(arr)) => arr.iter().any(|f| {
                                matches!(doc.resolve(f), Ok(Object::Name(name)) if &*name == "DCTDecode")
                            }),
                            _ => false,
                        };
                        if is_dct {
                            match doc.encoded_stream_bytes(&stream) {
                                Ok(Some(data)) => surface.embedded_jpegs.push((
                                    join_text!(loc_prefix, ":image-", name),
                                    data.into_owned(),
                                )),
                                Ok(None) => surface.incomplete_reasons.push(join_text!(
                                    xobj_loc,
                                    ": the encrypted JPEG data is not valid"
                                )),
                                Err(err) => surface.incomplete_reasons.push(join_text!(
                                    xobj_loc,
                                    ": JPEG stream read error: ",
                                    err
                                )),
                            }
                        }
                        extract_stream_xmp(
                            doc,
                            &stream.dict,
                            &join_text!(xobj_loc, ":xmp"),
                            surface,
                        );
                    }
                    Some("Form") => {
                        extract_stream_xmp(
                            doc,
                            &stream.dict,
                            &join_text!(xobj_loc, ":xmp"),
                            surface,
                        );
                        match doc.decode_stream(&stream) {
                            Ok(Ok(form_bytes)) => {
                                let form_text =
                                    scan_audit_content_stream(doc, &form_bytes, &xobj_loc, surface);
                                if !form_text.trim().is_empty() {
                                    surface.raw_stream_texts.push((page_num, form_text));
                                }
                            }
                            Ok(Err(msg)) => {
                                surface.incomplete_reasons.push(join_text!(
                                    xobj_loc,
                                    ": Form XObject stream decode failed: ",
                                    msg
                                ));
                            }
                            Err(err) => {
                                surface.incomplete_reasons.push(join_text!(
                                    xobj_loc,
                                    ": Form XObject stream budget error: ",
                                    err
                                ));
                            }
                        }
                        match doc.lookup(&stream.dict, "Resources") {
                            Ok(Object::Dict(sub_res)) => {
                                audit_resources_recursive(
                                    doc,
                                    &sub_res,
                                    page_num,
                                    &xobj_loc,
                                    depth + 1,
                                    nodes_seen,
                                    visited_xobjects,
                                    visited_properties,
                                    surface,
                                );
                            }
                            Ok(_) => {}
                            Err(err) => surface.incomplete_reasons.push(join_text!(
                                xobj_loc,
                                ": could not resolve Form /Resources: ",
                                err
                            )),
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(_) => {}
        Err(err) => surface.incomplete_reasons.push(join_text!(
            loc_prefix,
            ": could not resolve /XObject: ",
            err
        )),
    }
}

/// Returns the number of pages of a PDF.
pub fn pdf_page_count(bytes: &[u8]) -> Result<usize> {
    let context = Context::pure();
    Ok(Document::open(bytes, &context, &Password::default())?
        .pages()?
        .len())
}

/// Extracts all inspectable text, metadata, structure-tree, annotation, and
/// embedded JPEG surfaces from a PDF byte buffer for redaction verification.
pub fn extract_pdf_audit_surface(bytes: &[u8]) -> Result<PdfAuditSurface> {
    let context = Context::pure();
    let mut doc = Document::open(bytes, &context, &Password::default())?;
    let catalog = doc.catalog()?;
    let pages = doc.pages()?;
    let mut surface = PdfAuditSurface {
        page_count: pages.len(),
        ..PdfAuditSurface::default()
    };

    // Inspect Catalog `/Metadata` XMP stream and fail closed if present but undecodable.
    match doc.lookup(&catalog, "Metadata") {
        Ok(Object::Null) => {}
        Ok(Object::Stream(stream)) => match doc.decode_stream(&stream) {
            Ok(Ok(decoded)) => match String::from_utf8(decoded) {
                Ok(xml) => surface.xmp_metadata = Some(xml),
                Err(_) => surface
                    .incomplete_reasons
                    .push("pdf:xmp: catalog /Metadata stream is not valid UTF-8".to_owned()),
            },
            Ok(Err(msg)) => surface.incomplete_reasons.push(join_text!(
                "pdf:xmp: catalog /Metadata decode failed: ",
                msg
            )),
            Err(err) => surface
                .incomplete_reasons
                .push(join_text!("pdf:xmp: catalog /Metadata budget error: ", err)),
        },
        Ok(_) => {}
        Err(err) => surface.incomplete_reasons.push(join_text!(
            "pdf:xmp: could not resolve catalog /Metadata: ",
            err
        )),
    }

    if let Some(info) = doc.info()? {
        for (key, val) in info.iter() {
            if let Ok(Object::Str(raw)) = doc.resolve(val) {
                let text = text_string(&raw);
                if !text.is_empty() {
                    surface.info_entries.push((key.clone(), text));
                }
            }
        }
    }

    let mut cache = ResourceCache::default();
    let mut budget = Budget::new(&context);
    let mut visited_xobjects: HashSet<u32> = HashSet::new();
    let mut visited_properties: HashSet<u32> = HashSet::new();
    let mut resource_nodes = 0usize;

    for (idx, page) in pages.iter().enumerate() {
        let page_num = idx + 1;
        let page_prefix = join_text!("pdf:page-", page_num);
        let interpreted = content::interpret(&mut doc, &mut cache, &mut budget, page)?;
        if interpreted.skipped_streams > 0 {
            surface.incomplete_reasons.push(format!(
                "{page_prefix}: content interpreter skipped {} undecodable stream(s)",
                interpreted.skipped_streams
            ));
        }
        if interpreted.truncated {
            surface.incomplete_reasons.push(join_text!(
                page_prefix,
                ": content interpreter was truncated by page work limit"
            ));
        }
        if budget.exhausted {
            surface.incomplete_reasons.push(join_text!(
                page_prefix,
                ": document content audit budget was exhausted"
            ));
        }
        let page_text = join_interpreted_runs(&interpreted.runs);
        surface.page_texts.push((page_num, page_text));

        match page_content_bytes(&mut doc, page) {
            Ok(raw_stream) => {
                let decoded_operands =
                    scan_audit_content_stream(&mut doc, &raw_stream, &page_prefix, &mut surface);
                if !decoded_operands.trim().is_empty() {
                    surface.raw_stream_texts.push((page_num, decoded_operands));
                }
            }
            Err(reason) => {
                surface
                    .incomplete_reasons
                    .push(join_text!(page_prefix, ": ", reason));
            }
        }

        if let Ok(annots_obj) = doc.lookup(&page.dict, "Annots")
            && let Some(annots) = annots_obj.as_array()
        {
            for (aidx, annot) in annots.iter().enumerate() {
                let Ok(resolved) = doc.resolve(annot) else {
                    surface.incomplete_reasons.push(format!(
                        "{page_prefix}:annot-{}: could not resolve annotation",
                        aidx + 1
                    ));
                    continue;
                };
                let Some(dict) = resolved.as_dict() else {
                    continue;
                };
                if let Ok(Object::Str(raw)) = doc.lookup(dict, "Contents") {
                    let text = text_string(&raw);
                    if !text.is_empty() {
                        surface
                            .link_uris
                            .push((format!("{page_prefix}:annot-{}:Contents", aidx + 1), text));
                    }
                }
                if let Ok(act_obj) = doc.lookup(dict, "A")
                    && let Some(act) = act_obj.as_dict()
                    && let Ok(Object::Str(raw)) = doc.lookup(act, "URI")
                {
                    let uri = text_string(&raw);
                    if !uri.is_empty() {
                        surface
                            .link_uris
                            .push((format!("{page_prefix}:annot-{}:URI", aidx + 1), uri));
                    }
                }
            }
        }

        audit_resources_recursive(
            &mut doc,
            &page.resources,
            page_num,
            &page_prefix,
            0,
            &mut resource_nodes,
            &mut visited_xobjects,
            &mut visited_properties,
            &mut surface,
        );
    }

    // Walk structure tree for /ActualText, /Alt, and /E.
    if let Ok(root_obj) = doc.lookup(&catalog, "StructTreeRoot")
        && let Some(root) = root_obj.as_dict()
    {
        let mut visited: HashSet<u32> = HashSet::new();
        let mut nodes = 0usize;
        let mut stack: Vec<Object> = root.get("K").cloned().into_iter().collect();
        while let Some(item) = stack.pop() {
            nodes += 1;
            if nodes > MAX_STRUCT_NODES {
                surface.incomplete_reasons.push(format!(
                    "pdf:struct: structure tree traversal exceeded {MAX_STRUCT_NODES}-node limit"
                ));
                break;
            }
            if let Some(id) = item.ref_id()
                && !visited.insert(id)
            {
                continue;
            }
            let resolved = match doc.resolve(&item) {
                Ok(obj) => obj,
                Err(err) => {
                    surface.incomplete_reasons.push(join_text!(
                        "pdf:struct: could not resolve structure tree node: ",
                        err
                    ));
                    continue;
                }
            };
            match resolved {
                Object::Array(kids) => {
                    for kid in kids.iter().rev() {
                        stack.push(kid.clone());
                    }
                }
                Object::Dict(dict) => {
                    let tag = dict
                        .get("S")
                        .and_then(Object::as_name)
                        .unwrap_or("StructElem");
                    collect_marked_dict_strings(
                        &mut doc,
                        &dict,
                        &join_text!("pdf:struct:", tag),
                        &mut surface,
                    );
                    if let Some(k) = dict.get("K") {
                        stack.push(k.clone());
                    }
                }
                _ => {}
            }
        }
    }

    Ok(surface)
}
