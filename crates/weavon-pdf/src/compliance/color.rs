use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum IccColorSpace {
    Rgb,
    Cmyk,
    Gray,
}

impl IccColorSpace {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Rgb => "RGB",
            Self::Cmyk => "CMYK",
            Self::Gray => "GRAY",
        }
    }

    pub(super) fn expected_components(self) -> i64 {
        match self {
            Self::Rgb => 3,
            Self::Cmyk => 4,
            Self::Gray => 1,
        }
    }
}

/// Validates an uncompressed ICC profile header (ISO 15076-1 / ICC.1) and optional `/N` entry.
pub(super) fn validate_icc_profile(
    decoded: &[u8],
    stream_dict: &Dict,
    doc: &mut Document<'_>,
) -> std::result::Result<IccColorSpace, String> {
    if decoded.len() < 128 {
        return Err(weavon_ast::join_text!(
            "ICC profile is too short (",
            decoded.len(),
            " bytes; minimum ICC header is 128 bytes)"
        ));
    }
    let declared_size =
        u32::from_be_bytes([decoded[0], decoded[1], decoded[2], decoded[3]]) as usize;
    if declared_size < 128 || declared_size > decoded.len() {
        return Err(format!(
            "ICC header profile size ({declared_size}) is invalid for {}-byte stream",
            decoded.len()
        ));
    }
    if &decoded[36..40] != b"acsp" {
        return Err(
            "ICC profile header is missing required 'acsp' signature at offset 36".to_owned(),
        );
    }
    let space = match &decoded[16..20] {
        b"RGB " => IccColorSpace::Rgb,
        b"CMYK" => IccColorSpace::Cmyk,
        b"GRAY" => IccColorSpace::Gray,
        other => {
            let tag = String::from_utf8_lossy(other);
            return Err(weavon_ast::join_text!(
                "ICC profile color space '",
                tag,
                "' is not supported for PDF/A-2u OutputIntent (expected RGB, CMYK, or GRAY)"
            ));
        }
    };
    if let Ok(Object::Int(n)) = doc.lookup(stream_dict, "N")
        && n != space.expected_components()
    {
        return Err(format!(
            "ICC profile stream /N {n} does not match ICC {} color space ({} components)",
            space.label(),
            space.expected_components()
        ));
    }
    Ok(space)
}

#[derive(Default)]
pub(super) struct DeviceColorUsage {
    pub(super) rgb: bool,
    pub(super) cmyk: bool,
    pub(super) incomplete: Option<String>,
}

pub(super) fn scan_object_device_color(
    doc: &mut Document<'_>,
    obj: &Object,
    depth: usize,
    usage: &mut DeviceColorUsage,
) {
    if depth > 16 || usage.incomplete.is_some() {
        return;
    }
    let resolved = match doc.resolve(obj) {
        Ok(val) => val,
        Err(err) => {
            usage.incomplete = Some(weavon_ast::join_text!(
                "could not resolve ColorSpace object: ",
                err
            ));
            return;
        }
    };
    match resolved {
        Object::Name(name) => match name.as_ref() {
            "DeviceRGB" => usage.rgb = true,
            "DeviceCMYK" => usage.cmyk = true,
            _ => {}
        },
        Object::Array(items) => {
            for item in items.iter() {
                scan_object_device_color(doc, item, depth + 1, usage);
            }
        }
        Object::Dict(dict) => {
            for val in dict.values() {
                scan_object_device_color(doc, val, depth + 1, usage);
            }
        }
        _ => {}
    }
}

pub(super) fn scan_content_device_color(stream: &[u8], usage: &mut DeviceColorUsage) {
    let mut lexer = Lexer::new(stream, 0);
    lexer.max_tokens = 2_000_000;
    let mut in_inline_dict = false;
    let mut prev_name: Option<String> = None;
    loop {
        match lexer.next() {
            Ok(Some(Token::Name(name))) => {
                if name == "DeviceRGB" {
                    usage.rgb = true;
                } else if name == "DeviceCMYK" {
                    usage.cmyk = true;
                } else if in_inline_dict && prev_name.as_deref() == Some("CS") {
                    if name == "RGB" {
                        usage.rgb = true;
                    } else if name == "CMYK" {
                        usage.cmyk = true;
                    }
                }
                prev_name = Some(name);
            }
            Ok(Some(Token::Keyword(word))) => {
                if !in_inline_dict {
                    match word {
                        b"rg" | b"RG" => usage.rgb = true,
                        b"k" | b"K" => usage.cmyk = true,
                        b"BI" => in_inline_dict = true,
                        _ => {}
                    }
                } else if word == b"ID" {
                    in_inline_dict = false;
                    skip_inline_image_data(&mut lexer);
                }
                prev_name = None;
            }
            Ok(Some(_)) => prev_name = None,
            Ok(None) => break,
            Err(_) => {
                usage.incomplete =
                    Some("content stream color-space scan exceeded lexer limit".to_owned());
                break;
            }
        }
    }
}

pub(super) fn scan_device_color_spaces(doc: &mut Document<'_>, pages: &[Page]) -> DeviceColorUsage {
    let mut usage = DeviceColorUsage::default();
    let mut visited_xobjs: HashSet<u32> = HashSet::new();
    let mut res_nodes = 0usize;
    let mut resource_queue: Vec<(Dict, usize)> = Vec::new();

    for (idx, page) in pages.iter().enumerate() {
        match page_content_bytes(doc, page) {
            Ok(stream) => scan_content_device_color(&stream, &mut usage),
            Err(reason) => {
                usage.incomplete = Some(format!("page {}: {reason}", idx + 1));
                return usage;
            }
        }
        if usage.incomplete.is_some() {
            return usage;
        }
        resource_queue.push(((*page.resources).clone(), 0));
    }

    while let Some((res_dict, depth)) = resource_queue.pop() {
        res_nodes += 1;
        if res_nodes > MAX_RESOURCE_NODES {
            usage.incomplete = Some(weavon_ast::join_text!(
                "resource traversal exceeded ",
                MAX_RESOURCE_NODES,
                "-node limit during color-space audit"
            ));
            return usage;
        }
        if depth > MAX_XOBJECT_DEPTH {
            usage.incomplete = Some(weavon_ast::join_text!(
                "Form XObject nesting exceeded ",
                MAX_XOBJECT_DEPTH,
                "-level limit during color-space audit"
            ));
            return usage;
        }
        if let Ok(cs_obj) = doc.lookup(&res_dict, "ColorSpace") {
            scan_object_device_color(doc, &cs_obj, 0, &mut usage);
            if usage.incomplete.is_some() {
                return usage;
            }
        }
        if let Ok(xobj_obj) = doc.lookup(&res_dict, "XObject")
            && let Some(xobj_dict) = xobj_obj.as_dict()
        {
            for xval in xobj_dict.values() {
                if let Some(id) = xval.ref_id()
                    && !visited_xobjs.insert(id)
                {
                    continue;
                }
                let Ok(Object::Stream(stream)) = doc.resolve(xval) else {
                    continue;
                };
                let subtype = doc
                    .lookup(&stream.dict, "Subtype")
                    .ok()
                    .and_then(|o| o.as_name().map(str::to_owned));
                match subtype.as_deref() {
                    Some("Image") => {
                        if let Ok(cs) = doc.lookup(&stream.dict, "ColorSpace") {
                            scan_object_device_color(doc, &cs, 0, &mut usage);
                            if usage.incomplete.is_some() {
                                return usage;
                            }
                        }
                    }
                    Some("Form") => {
                        match doc.decode_stream(&stream) {
                            Ok(Ok(bytes)) => scan_content_device_color(&bytes, &mut usage),
                            Ok(Err(msg)) => {
                                usage.incomplete = Some(weavon_ast::join_text!(
                                    "Form XObject decode failed: ",
                                    msg
                                ));
                                return usage;
                            }
                            Err(err) => {
                                usage.incomplete = Some(weavon_ast::join_text!(
                                    "Form XObject budget error: ",
                                    err
                                ));
                                return usage;
                            }
                        }
                        if usage.incomplete.is_some() {
                            return usage;
                        }
                        if let Ok(sub_res) = doc.lookup(&stream.dict, "Resources")
                            && let Some(sub_dict) = sub_res.as_dict()
                        {
                            resource_queue.push((sub_dict.clone(), depth + 1));
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    usage
}

pub(super) fn check_output_intents(
    doc: &mut Document<'_>,
    catalog: &Dict,
    pages: &[Page],
) -> (bool, String) {
    let Ok(intents) = doc.lookup(catalog, "OutputIntents") else {
        return (
            false,
            "Catalog /OutputIntents could not be resolved.".to_owned(),
        );
    };
    let Some(items) = intents.as_array() else {
        return (
            false,
            "Catalog is missing /OutputIntents array required for PDF/A-2u.".to_owned(),
        );
    };
    let mut profile_space: Option<IccColorSpace> = None;
    let mut profile_errors: Vec<String> = Vec::new();
    for item in items {
        let Ok(resolved) = doc.resolve(item) else {
            continue;
        };
        let Some(dict) = resolved.as_dict() else {
            continue;
        };
        let subtype = doc
            .lookup(dict, "S")
            .ok()
            .and_then(|o| o.as_name().map(str::to_owned));
        if subtype.as_deref() != Some("GTS_PDFA1") {
            continue;
        }
        match doc.lookup(dict, "DestOutputProfile") {
            Ok(Object::Stream(icc)) => match doc.decode_stream(&icc) {
                Ok(Ok(decoded)) => match validate_icc_profile(&decoded, &icc.dict, doc) {
                    Ok(space) => {
                        profile_space = Some(space);
                        break;
                    }
                    Err(reason) => profile_errors.push(reason),
                },
                Ok(Err(msg)) => {
                    profile_errors.push(weavon_ast::join_text!("ICC stream decode failed: ", msg))
                }
                Err(err) => profile_errors.push(weavon_ast::join_text!("ICC stream error: ", err)),
            },
            _ => profile_errors.push("missing /DestOutputProfile stream".to_owned()),
        }
    }
    let Some(space) = profile_space else {
        let detail = if profile_errors.is_empty() {
            "Catalog /OutputIntents has no /GTS_PDFA1 entry with a valid /DestOutputProfile ICC profile."
                .to_owned()
        } else {
            weavon_ast::join_text!(
                "Invalid /GTS_PDFA1 OutputIntent ICC profile: ",
                profile_errors.join("; "),
                "."
            )
        };
        return (false, detail);
    };

    let usage = scan_device_color_spaces(doc, pages);
    if let Some(reason) = usage.incomplete {
        return (
            false,
            weavon_ast::join_text!(
                "Could not verify color space compatibility with OutputIntent: ",
                reason,
                "."
            ),
        );
    }
    if usage.rgb && space != IccColorSpace::Rgb {
        return (
            false,
            weavon_ast::join_text!(
                "PDF uses DeviceRGB color space but /GTS_PDFA1 OutputIntent ICC profile is ",
                space.label(),
                " (expected RGB)."
            ),
        );
    }
    if usage.cmyk && space != IccColorSpace::Cmyk {
        return (
            false,
            weavon_ast::join_text!(
                "PDF uses DeviceCMYK color space but /GTS_PDFA1 OutputIntent ICC profile is ",
                space.label(),
                " (expected CMYK)."
            ),
        );
    }
    (
        true,
        weavon_ast::join_text!(
            "Catalog has /OutputIntents with /S /GTS_PDFA1 and valid ",
            space.label(),
            " ICC /DestOutputProfile matching device color space usage."
        ),
    )
}
