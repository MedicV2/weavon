use super::*;

pub(super) fn check_struct_tree_root(doc: &mut Document<'_>, catalog: &Dict) -> (bool, String) {
    let Ok(root_obj) = doc.lookup(catalog, "StructTreeRoot") else {
        return (
            false,
            "Catalog /StructTreeRoot could not be resolved.".to_owned(),
        );
    };
    let Some(root) = root_obj.as_dict() else {
        return (
            false,
            "Catalog is missing /StructTreeRoot dictionary.".to_owned(),
        );
    };
    match doc.lookup(root, "ParentTree") {
        Ok(pt) if pt.as_dict().is_some() => (
            true,
            "Catalog contains /StructTreeRoot with /ParentTree.".to_owned(),
        ),
        _ => (
            false,
            "/StructTreeRoot is missing /ParentTree dictionary.".to_owned(),
        ),
    }
}

pub(super) fn load_role_map(doc: &mut Document<'_>, root: &Dict) -> Vec<(String, String)> {
    let mut role_map: Vec<(String, String)> = Vec::new();
    if let Ok(rm_obj) = doc.lookup(root, "RoleMap")
        && let Some(rm) = rm_obj.as_dict()
    {
        for (k, v) in rm {
            if let Some(target) = v.as_name() {
                if let Some(entry) = role_map.iter_mut().find(|(ek, _)| ek == k) {
                    entry.1 = target.to_owned();
                } else {
                    role_map.push((k.clone(), target.to_owned()));
                }
            }
        }
    }
    role_map
}

pub(super) fn resolve_role<'a>(role_map: &'a [(String, String)], tag: &'a str) -> &'a str {
    let mut current = tag;
    for _ in 0..8 {
        match role_map.iter().find(|(k, _)| k == current) {
            Some((_, next)) if next != current => current = next.as_str(),
            _ => break,
        }
    }
    current
}

pub(super) fn numbered_heading_level(tag: &str) -> Option<u8> {
    weavon_ast::match_name! { tag,
        "H1" => Some(1),
        "H2" => Some(2),
        "H3" => Some(3),
        "H4" => Some(4),
        "H5" => Some(5),
        "H6" => Some(6),
        _ => None,
    }
}

pub(super) fn check_heading_hierarchy(doc: &mut Document<'_>, catalog: &Dict) -> (bool, String) {
    let Ok(root_obj) = doc.lookup(catalog, "StructTreeRoot") else {
        return (
            false,
            "Missing /StructTreeRoot; cannot verify heading hierarchy.".to_owned(),
        );
    };
    let Some(root) = root_obj.as_dict() else {
        return (
            false,
            "Missing /StructTreeRoot; cannot verify heading hierarchy.".to_owned(),
        );
    };
    let role_map = load_role_map(doc, root);
    let mut prev_level: Option<u8> = None;
    let mut heading_count = 0usize;
    let mut skips: Vec<String> = Vec::new();
    let mut visited: HashSet<u32> = HashSet::new();
    let mut nodes = 0usize;
    let mut truncated = false;
    let mut stack: Vec<Object> = root.get("K").cloned().into_iter().collect();

    while let Some(item) = stack.pop() {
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
            Object::Array(kids) => {
                for kid in kids.iter().rev() {
                    stack.push(kid.clone());
                }
            }
            Object::Dict(dict) => {
                if let Some(tag) = dict.get("S").and_then(Object::as_name) {
                    let mapped = resolve_role(&role_map, tag);
                    if let Some(level) = numbered_heading_level(mapped) {
                        heading_count += 1;
                        if let Some(prev) = prev_level {
                            if level > prev + 1 {
                                skips.push(weavon_ast::join_text!("H", prev, " -> H", level));
                            }
                        } else if level > 1 {
                            skips.push(weavon_ast::join_text!(
                                "first heading is H",
                                level,
                                " (expected H1)"
                            ));
                        }
                        prev_level = Some(level);
                    }
                }
                if let Some(k) = dict.get("K") {
                    stack.push(k.clone());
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
                "-node limit; heading hierarchy audit is incomplete."
            ),
        );
    }

    if skips.is_empty() {
        (
            true,
            weavon_ast::join_text!(
                "Heading hierarchy is sequential across ",
                heading_count,
                " numbered heading(s)."
            ),
        )
    } else {
        (
            false,
            weavon_ast::join_text!(
                "Invalid heading hierarchy (PDF/UA-1 checkpoints 14-002/14-003): ",
                skips.into_iter().take(6).collect::<Vec<_>>().join(", "),
                "."
            ),
        )
    }
}

pub(super) fn skip_inline_image_data(lexer: &mut Lexer<'_>) {
    let data = lexer.data;
    let mut position = lexer.pos + 1;
    while position + 2 <= data.len() {
        if data.get(position - 1).is_some_and(|&b| is_white(b))
            && data.get(position..).is_some_and(|s| s.starts_with(b"EI"))
            && data
                .get(position + 2)
                .is_none_or(|&b| is_white(b) || is_delimiter(b))
        {
            lexer.pos = position + 2;
            return;
        }
        position += 1;
    }
    lexer.pos = data.len();
}

pub(super) fn check_balanced_marked_content(
    doc: &mut Document<'_>,
    pages: &[Page],
) -> (bool, String) {
    let mut issues: Vec<String> = Vec::new();
    for (page_idx, page) in pages.iter().enumerate() {
        let streams = match page_content_bytes(doc, page) {
            Ok(bytes) => bytes,
            Err(reason) => {
                issues.push(format!("page {}: {reason}", page_idx + 1));
                continue;
            }
        };
        let mut depth: isize = 0;
        let mut underflow = false;
        let mut untagged_op: Option<String> = None;
        let mut in_inline_dict = false;
        let mut lexer = Lexer::new(&streams, 0);
        lexer.max_tokens = 2_000_000;
        loop {
            match lexer.next() {
                Ok(Some(Token::Keyword(word))) => {
                    if in_inline_dict {
                        if word == b"ID" {
                            in_inline_dict = false;
                            skip_inline_image_data(&mut lexer);
                        }
                        continue;
                    }
                    match word {
                        b"BMC" | b"BDC" => depth += 1,
                        b"EMC" => {
                            depth -= 1;
                            if depth < 0 {
                                underflow = true;
                                break;
                            }
                        }
                        b"BI" => {
                            if depth == 0 && untagged_op.is_none() {
                                untagged_op = Some("BI".to_owned());
                            }
                            in_inline_dict = true;
                        }
                        b"Tj" | b"TJ" | b"'" | b"\"" | b"S" | b"s" | b"f" | b"F" | b"f*" | b"B"
                        | b"B*" | b"b" | b"b*" | b"Do" | b"sh"
                            if depth == 0 && untagged_op.is_none() =>
                        {
                            untagged_op = Some(String::from_utf8_lossy(word).into_owned());
                        }
                        _ => {}
                    }
                }
                Ok(Some(_)) => {}
                Ok(None) => break,
                Err(_) => {
                    issues.push(weavon_ast::join_text!(
                        "page ",
                        page_idx + 1,
                        ": content stream tokenization exceeded limit"
                    ));
                    break;
                }
            }
        }
        if underflow {
            issues.push(weavon_ast::join_text!(
                "page ",
                page_idx + 1,
                ": unmatched EMC (closed without matching BDC/BMC)"
            ));
        } else if depth != 0 {
            issues.push(format!(
                "page {}: {depth} unclosed BDC/BMC sequence(s)",
                page_idx + 1
            ));
        }
        if let Some(op) = untagged_op {
            issues.push(format!(
                "page {}: untagged content operator '{op}' outside BDC/BMC or /Artifact sequence",
                page_idx + 1
            ));
        }
    }

    if issues.is_empty() {
        (
            true,
            weavon_ast::join_text!(
                "Marked-content BDC/BMC/EMC operators are balanced and cover all page content across ",
                pages.len(),
                " page(s)."
            ),
        )
    } else {
        (
            false,
            weavon_ast::join_text!(
                "Marked-content/tagging issue(s): ",
                issues.into_iter().take(6).collect::<Vec<_>>().join("; "),
                "."
            ),
        )
    }
}

pub(super) fn page_content_bytes(
    doc: &mut Document<'_>,
    page: &Page,
) -> std::result::Result<Vec<u8>, String> {
    let contents = match doc.lookup(&page.dict, "Contents") {
        Ok(obj) => obj,
        Err(err) => return Err(weavon_ast::join_text!("could not resolve /Contents: ", err)),
    };
    let mut out = Vec::new();
    match contents {
        Object::Null => {}
        Object::Stream(stream) => match doc.decode_stream(&stream) {
            Ok(Ok(data)) => out.extend_from_slice(&data),
            Ok(Err(msg)) => return Err(weavon_ast::join_text!("stream decode failed: ", msg)),
            Err(err) => return Err(weavon_ast::join_text!("stream budget error: ", err)),
        },
        Object::Array(items) => {
            for item in items.iter() {
                let Ok(Object::Stream(stream)) = doc.resolve(item) else {
                    continue;
                };
                match doc.decode_stream(&stream) {
                    Ok(Ok(data)) => {
                        out.extend_from_slice(&data);
                        out.push(b'\n');
                    }
                    Ok(Err(msg)) => {
                        return Err(weavon_ast::join_text!("stream decode failed: ", msg));
                    }
                    Err(err) => return Err(weavon_ast::join_text!("stream budget error: ", err)),
                }
            }
        }
        _ => {}
    }
    Ok(out)
}
