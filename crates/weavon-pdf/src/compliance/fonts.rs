use super::*;

pub(super) fn has_permitted_standard_encoding(doc: &mut Document<'_>, fdict: &Dict) -> bool {
    let Ok(enc) = doc.lookup(fdict, "Encoding") else {
        return false;
    };
    let is_standard = |name: &str| {
        weavon_ast::is_name!(
            name,
            "WinAnsiEncoding" | "MacRomanEncoding" | "MacExpertEncoding"
        )
    };
    match enc {
        Object::Name(name) => is_standard(&name),
        Object::Dict(enc_dict) => {
            let base_ok = doc
                .lookup(&enc_dict, "BaseEncoding")
                .ok()
                .and_then(|o| o.as_name().map(str::to_owned))
                .is_some_and(|name| is_standard(&name));
            let has_differences = enc_dict.contains_key("Differences");
            base_ok && !has_differences
        }
        _ => false,
    }
}

pub(super) fn is_valid_tounicode_stream(
    doc: &mut Document<'_>,
    fdict: &Dict,
) -> std::result::Result<bool, String> {
    match doc.lookup(fdict, "ToUnicode") {
        Ok(Object::Null) => Ok(false),
        Ok(Object::Stream(stream)) => {
            let decoded = match doc.decode_stream(&stream) {
                Ok(Ok(bytes)) => bytes,
                Ok(Err(msg)) => return Err(weavon_ast::join_text!("decode failed: ", msg)),
                Err(err) => return Err(weavon_ast::join_text!("stream error: ", err)),
            };
            let mut steps = Steps::new(200_000, None);
            let parsed = cmap::parse_cmap(&decoded, &mut steps, 2 << 20)
                .map_err(|err| weavon_ast::join_text!("CMap parse failed: ", err))?;
            if parsed.is_empty() {
                return Err("empty CMap with no beginbfchar/beginbfrange mappings".to_owned());
            }
            Ok(true)
        }
        Ok(_) => Err("/ToUnicode is not a stream".to_owned()),
        Err(err) => Err(weavon_ast::join_text!(
            "could not resolve /ToUnicode: ",
            err
        )),
    }
}

pub(super) fn check_fonts(doc: &mut Document<'_>, pages: &[Page]) -> (bool, String, bool, String) {
    let mut visited_resources: HashSet<u32> = HashSet::new();
    let mut visited_fonts: HashSet<u32> = HashSet::new();
    let mut total_fonts = 0usize;
    let mut unembedded: Vec<String> = Vec::new();
    let mut missing_to_unicode: Vec<String> = Vec::new();
    let mut truncated = false;

    let mut queue: Vec<Dict> = pages.iter().map(|p| (*p.resources).clone()).collect();
    let mut res_count = 0usize;

    while let Some(resources) = queue.pop() {
        res_count += 1;
        if res_count > MAX_RESOURCE_NODES {
            truncated = true;
            break;
        }
        if let Ok(font_obj) = doc.lookup(&resources, "Font")
            && let Some(font_dict) = font_obj.as_dict()
        {
            for (font_key, font_val) in font_dict {
                if let Some(id) = font_val.ref_id()
                    && !visited_fonts.insert(id)
                {
                    continue;
                }
                let Ok(resolved) = doc.resolve(font_val) else {
                    unembedded.push(weavon_ast::join_text!(font_key, " (unresolvable)"));
                    missing_to_unicode.push(weavon_ast::join_text!(font_key, " (unresolvable)"));
                    continue;
                };
                let Some(fdict) = resolved.as_dict() else {
                    continue;
                };
                total_fonts += 1;
                let base_name = doc
                    .lookup(fdict, "BaseFont")
                    .ok()
                    .and_then(|o| o.as_name().map(str::to_owned))
                    .unwrap_or_else(|| font_key.clone());
                let subtype = doc
                    .lookup(fdict, "Subtype")
                    .ok()
                    .and_then(|o| o.as_name().map(str::to_owned))
                    .unwrap_or_default();

                let embedded = match subtype.as_str() {
                    "Type3" => doc
                        .lookup(fdict, "CharProcs")
                        .ok()
                        .and_then(|o| o.as_dict().map(|_| ()))
                        .is_some(),
                    "Type0" => check_type0_embedded(doc, fdict),
                    _ => check_descriptor_embedded(doc, fdict),
                };
                if !embedded {
                    unembedded.push(base_name.clone());
                }

                let is_simple_font =
                    weavon_ast::is_name!(subtype.as_str(), "Type1" | "MMType1" | "TrueType");
                match is_valid_tounicode_stream(doc, fdict) {
                    Ok(true) => {}
                    Ok(false) => {
                        if !(is_simple_font && has_permitted_standard_encoding(doc, fdict)) {
                            missing_to_unicode.push(base_name);
                        }
                    }
                    Err(reason) => {
                        missing_to_unicode
                            .push(weavon_ast::join_text!(base_name, " (", reason, ")"));
                    }
                }
            }
        }

        if let Ok(xobj_obj) = doc.lookup(&resources, "XObject")
            && let Some(xobj_dict) = xobj_obj.as_dict()
        {
            for xval in xobj_dict.values() {
                if let Some(id) = xval.ref_id()
                    && !visited_resources.insert(id)
                {
                    continue;
                }
                if let Ok(Object::Stream(stream)) = doc.resolve(xval)
                    && doc
                        .lookup(&stream.dict, "Subtype")
                        .ok()
                        .and_then(|o| o.as_name().map(str::to_owned))
                        .as_deref()
                        == Some("Form")
                    && let Ok(sub_res) = doc.lookup(&stream.dict, "Resources")
                    && let Some(sub_dict) = sub_res.as_dict()
                {
                    queue.push(sub_dict.clone());
                }
            }
        }
    }

    if truncated {
        let msg = weavon_ast::join_text!(
            "Resource traversal exceeded ",
            MAX_RESOURCE_NODES,
            "-node limit; font compliance audit is incomplete."
        );
        return (false, msg.clone(), false, msg);
    }

    let embed_ok = unembedded.is_empty();
    let embed_msg = if embed_ok {
        weavon_ast::join_text!("All ", total_fonts, " font(s) have embedded font programs.")
    } else {
        weavon_ast::join_text!(
            "Unembedded font(s) found: ",
            unembedded
                .into_iter()
                .take(8)
                .collect::<Vec<_>>()
                .join(", "),
            "."
        )
    };
    let tu_ok = missing_to_unicode.is_empty();
    let tu_msg = if tu_ok {
        weavon_ast::join_text!(
            "All ",
            total_fonts,
            " font(s) have valid Unicode mappings (/ToUnicode CMap or permitted standard encoding)."
        )
    } else {
        weavon_ast::join_text!(
            "Font(s) missing valid /ToUnicode CMap: ",
            missing_to_unicode
                .into_iter()
                .take(8)
                .collect::<Vec<_>>()
                .join(", "),
            "."
        )
    };
    (embed_ok, embed_msg, tu_ok, tu_msg)
}

pub(super) fn check_type0_embedded(doc: &mut Document<'_>, fdict: &Dict) -> bool {
    let Ok(desc_obj) = doc.lookup(fdict, "DescendantFonts") else {
        return false;
    };
    let Some(descendants) = desc_obj.as_array() else {
        return false;
    };
    if descendants.is_empty() {
        return false;
    }
    for desc in descendants {
        let Ok(resolved) = doc.resolve(desc) else {
            return false;
        };
        let Some(cid_dict) = resolved.as_dict() else {
            return false;
        };
        if !check_descriptor_embedded(doc, cid_dict) {
            return false;
        }
    }
    true
}

pub(super) fn check_descriptor_embedded(doc: &mut Document<'_>, fdict: &Dict) -> bool {
    let Ok(fd_obj) = doc.lookup(fdict, "FontDescriptor") else {
        return false;
    };
    let Some(fd) = fd_obj.as_dict() else {
        return false;
    };
    for key in ["FontFile", "FontFile2", "FontFile3"] {
        if let Ok(Object::Stream(stream)) = doc.lookup(fd, key)
            && doc
                .encoded_stream_bytes(&stream)
                .is_ok_and(|data| data.is_some_and(|data| !data.is_empty()))
        {
            return true;
        }
    }
    false
}
