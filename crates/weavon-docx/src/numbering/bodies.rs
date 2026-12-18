use super::*;
use weavon_core::shared::text_from;

/// Matches `<w:lvlOverride w:ilvl="N"><w:startOverride w:val="M" /></w:lvlOverride>`
/// (with `/>` or ` />`). Returns `Some((ilvl_slice, start_slice, next_pos))`.
#[inline]
fn scan_fast_start_override(bytes: &[u8], pos: usize) -> Option<(&[u8], &[u8], usize)> {
    const OPEN_LEN: usize = 23; // b"<w:lvlOverride w:ilvl=\""
    const MID_LEN: usize = 25; // b"\"><w:startOverride w:val=\""
    const CLOSE_LEN: usize = 16; // b"</w:lvlOverride>"
    let oh = bytes.get(pos..pos + OPEN_LEN)?;
    if load_u64_slice(&oh[..8]) != u64::from_ne_bytes(*b"<w:lvlOv")
        || load_u64_slice(&oh[8..16]) != u64::from_ne_bytes(*b"erride w")
        || load_u64_slice(&oh[15..23]) != u64::from_ne_bytes(*b"w:ilvl=\"")
    {
        return None;
    }
    let ilvl_start = pos + OPEN_LEN;
    let mut p = ilvl_start;
    while p < bytes.len() && bytes[p] != b'"' {
        if bytes[p] == b'<' || bytes[p] == b'&' {
            return None;
        }
        p += 1;
    }
    let ilvl = bytes.at(ilvl_start..p);
    let mh = bytes.get(p..p + MID_LEN)?;
    if load_u64_slice(&mh[..8]) != u64::from_ne_bytes(*b"\"><w:sta")
        || load_u64_slice(&mh[8..16]) != u64::from_ne_bytes(*b"rtOverri")
        || load_u64_slice(&mh[16..24]) != u64::from_ne_bytes(*b"de w:val")
        || mh[24] != b'='
    {
        return None;
    }
    // Check opening quote after `=` (MID is 26 bytes: `"><w:startOverride w:val="`).
    if *bytes.get(p + MID_LEN)? != b'"' {
        return None;
    }
    let val_start = p + MID_LEN + 1;
    p = val_start;
    while p < bytes.len() && bytes[p] != b'"' {
        if bytes[p] == b'<' || bytes[p] == b'&' {
            return None;
        }
        p += 1;
    }
    let val = bytes.at(val_start..p);
    p += 1;
    let tail = bytes.get(p..)?;
    if tail.len() >= 2 && tail[0] == b'/' && tail[1] == b'>' {
        p += 2;
    } else if tail.len() >= 3 && tail[0] == b' ' && tail[1] == b'/' && tail[2] == b'>' {
        p += 3;
    } else {
        return None;
    }
    let ch = bytes.get(p..p + CLOSE_LEN)?;
    if load_u64_slice(&ch[..8]) != u64::from_ne_bytes(*b"</w:lvlO")
        || load_u64_slice(&ch[8..16]) != u64::from_ne_bytes(*b"verride>")
    {
        return None;
    }
    Some((ilvl, val, p + CLOSE_LEN))
}

/// Parses `<w:num>...</w:num>` in a single forward pass up to `</w:num>`.
/// Returns `Some((pos_after_close, Option<NumIndexEntry>))`, or `None` on unexpected XML syntax.
pub(super) fn parse_num_body(
    bytes: &[u8],
    body_start: usize,
    max_depth: usize,
) -> Option<(usize, Option<NumIndexEntry>)> {
    let len = bytes.len();
    let mut pos = skip_ws(bytes, body_start);

    // Fast path: `<w:abstractNumId w:val="..." />` as first child, followed by zero or more
    // `<w:lvlOverride w:ilvl="N"><w:startOverride w:val="M" /></w:lvlOverride>` and `</w:num>`.
    const ABS_OPEN_LEN: usize = 24; // b"<w:abstractNumId w:val=\""
    if let Some(ah) = bytes.get(pos..pos + ABS_OPEN_LEN)
        && load_u64_slice(&ah[..8]) == u64::from_ne_bytes(*b"<w:abstr")
        && load_u64_slice(&ah[8..16]) == u64::from_ne_bytes(*b"actNumId")
        && load_u64_slice(&ah[16..24]) == u64::from_ne_bytes(*b" w:val=\"")
    {
        let abs_start = pos + ABS_OPEN_LEN;
        let mut p = abs_start;
        while p < len && bytes[p] != b'"' {
            if bytes[p] == b'<' || bytes[p] == b'&' {
                return None;
            }
            p += 1;
        }
        let abs_end = p;
        p += 1;
        let tail = bytes.get(p..)?;
        let after_abs = if tail.len() >= 2 && tail[0] == b'/' && tail[1] == b'>' {
            Some(p + 2)
        } else if tail.len() >= 3 && tail[0] == b' ' && tail[1] == b'/' && tail[2] == b'>' {
            Some(p + 3)
        } else {
            None
        };
        if let Some(mut check_pos) = after_abs {
            let ov_start = skip_ws(bytes, check_pos);
            check_pos = ov_start;
            let mut has_override = false;
            let mut simple_overrides = true;
            let mut fast_starts = [NO_FAST_START_OV; 2];
            loop {
                check_pos = skip_ws(bytes, check_pos);
                if check_pos + 1 >= len || bytes.copy_at(check_pos) != b'<' {
                    return None;
                }
                if bytes[check_pos + 1] == b'/' {
                    let close_end = consume_close_tag(bytes, check_pos + 2, b"w:num")?;
                    let (ov_s, ov_e) = if has_override {
                        (ov_start as u32, check_pos as u32)
                    } else {
                        (0, 0)
                    };
                    return Some((
                        close_end,
                        Some(NumIndexEntry {
                            abs_start: abs_start as u32,
                            abs_end: abs_end as u32,
                            ov_start: ov_s,
                            ov_end: ov_e,
                            fast_starts,
                            simple_overrides,
                        }),
                    ));
                }
                if let Some((ilvl_b, val_b, next_pos)) = scan_fast_start_override(bytes, check_pos)
                {
                    has_override = true;
                    let slot = if ilvl_b.len() == 1 {
                        match ilvl_b[0] {
                            b'0' => Some(0),
                            b'1' => Some(1),
                            _ => None,
                        }
                    } else {
                        None
                    };
                    if let Some(idx) = slot {
                        if let Ok(val_s) = std::str::from_utf8(val_b)
                            && let Some(v) = parse_ascii_i64(val_s)
                            && let Ok(v32) = i32::try_from(v)
                            && v32 != NO_FAST_START_OV
                        {
                            fast_starts[idx] = v32;
                        } else {
                            simple_overrides = false;
                            fast_starts = [NO_FAST_START_OV; 2];
                        }
                    }
                    check_pos = next_pos;
                    continue;
                }
                let (tag_name, tag_after) = read_tag_name(bytes, check_pos + 1)?;
                if tag_name == b"w:lvlOverride" {
                    has_override = true;
                    simple_overrides = false;
                    fast_starts = [NO_FAST_START_OV; 2];
                }
                let (tag_end, tag_empty) = scan_tag_attrs(bytes, tag_after, false, |_, _, _| true)?;
                check_pos = if tag_empty {
                    tag_end
                } else {
                    skip_balanced_element(bytes, tag_end, tag_name, max_depth)?
                };
            }
        }
    }

    // General path: scan direct children inside `<w:num>` up to `</w:num>`.
    let mut abs_span: Option<(usize, usize)> = None;
    let mut has_override = false;
    loop {
        pos = skip_ws(bytes, pos);
        if pos + 1 >= len || bytes.copy_at(pos) != b'<' {
            return None;
        }
        if bytes[pos + 1] == b'/' {
            let close_end = consume_close_tag(bytes, pos + 2, b"w:num")?;
            return Some((
                close_end,
                abs_span.map(|abs| NumIndexEntry {
                    abs_start: abs.0 as u32,
                    abs_end: abs.1 as u32,
                    ov_start: if has_override { body_start as u32 } else { 0 },
                    ov_end: if has_override { pos as u32 } else { 0 },
                    fast_starts: [NO_FAST_START_OV; 2],
                    simple_overrides: !has_override,
                }),
            ));
        }
        let (tag_name, after_name) = read_tag_name(bytes, pos + 1)?;
        if tag_name == b"w:abstractNumId" && abs_span.is_none() {
            let (after_open, empty, val) = scan_single_w_attr(bytes, after_name, b"w:val", b"val")?;
            abs_span = val;
            pos = if empty {
                after_open
            } else {
                skip_balanced_element(bytes, after_open, tag_name, max_depth)?
            };
        } else {
            if tag_name == b"w:lvlOverride" {
                has_override = true;
            }
            let (after_open, empty) = scan_tag_attrs(bytes, after_name, false, |_, _, _| true)?;
            pos = if empty {
                after_open
            } else {
                skip_balanced_element(bytes, after_open, tag_name, max_depth)?
            };
        }
    }
}

pub(super) fn parse_abstract_num_body(
    source: &str,
    mut pos: usize,
    max_depth: usize,
    levels: &mut Vec<(i64, LevelDef)>,
    any_p_style: &mut bool,
) -> Option<usize> {
    let bytes = source.as_bytes();
    let len = bytes.len();
    loop {
        pos = skip_ws(bytes, pos);
        if pos + 1 >= len || bytes.copy_at(pos) != b'<' {
            return None;
        }
        if bytes[pos + 1] == b'/' {
            return consume_close_tag(bytes, pos + 2, b"w:abstractNum");
        }
        let (tag_name, after_name) = read_tag_name(bytes, pos + 1)?;
        if tag_name == b"w:lvl" {
            let (after_open, empty, ilvl_span) =
                scan_single_w_attr(bytes, after_name, b"w:ilvl", b"ilvl")?;
            pos = after_open;
            let (next_pos, def_opt) = parse_lvl_body(source, pos, empty, ilvl_span, max_depth)?;
            pos = next_pos;
            if let Some((ilvl, def)) = def_opt {
                if def.p_style.is_some() {
                    *any_p_style = true;
                }
                if let Some((_, existing)) = levels.iter_mut().find(|(k, _)| *k == ilvl) {
                    *existing = def;
                } else {
                    levels.push((ilvl, def));
                }
            }
        } else {
            let (after_open, empty) = scan_tag_attrs(bytes, after_name, false, |_, _, _| true)?;
            pos = after_open;
            if !empty {
                pos = skip_balanced_element(bytes, pos, tag_name, max_depth)?;
            }
        }
    }
}

fn parse_lvl_body(
    source: &str,
    mut pos: usize,
    empty: bool,
    ilvl_span: Option<(usize, usize)>,
    max_depth: usize,
) -> Option<(usize, Option<(i64, LevelDef)>)> {
    let bytes = source.as_bytes();
    let len = bytes.len();
    let ilvl = ilvl_span.and_then(|(s, e)| parse_ascii_i64(source.at(s..e)));
    let mut start: Option<i64> = None;
    let mut num_fmt: Option<Text> = None;
    let mut lvl_text: Option<&str> = None;
    let mut font: Option<Text> = None;
    let mut p_style: Option<Text> = None;
    let mut indent: Option<i64> = None;

    if !empty {
        loop {
            pos = skip_ws(bytes, pos);
            if pos + 1 >= len || bytes.copy_at(pos) != b'<' {
                return None;
            }
            if bytes[pos + 1] == b'/' {
                pos = consume_close_tag(bytes, pos + 2, b"w:lvl")?;
                break;
            }
            let (tag_name, after_name) = read_tag_name(bytes, pos + 1)?;
            match tag_name {
                b"w:start" if start.is_none() => {
                    let (after_open, is_empty, val) =
                        scan_single_w_attr(bytes, after_name, b"w:val", b"val")?;
                    start = val.and_then(|(s, e)| parse_ascii_i64(source.at(s..e)));
                    pos = if is_empty {
                        after_open
                    } else {
                        skip_balanced_element(bytes, after_open, tag_name, max_depth)?
                    };
                }
                b"w:numFmt" if num_fmt.is_none() => {
                    let (after_open, is_empty, val) =
                        scan_single_w_attr(bytes, after_name, b"w:val", b"val")?;
                    num_fmt = val.map(|(s, e)| text_from(source.at(s..e)));
                    pos = if is_empty {
                        after_open
                    } else {
                        skip_balanced_element(bytes, after_open, tag_name, max_depth)?
                    };
                }
                b"w:lvlText" if lvl_text.is_none() => {
                    let (after_open, is_empty, val) =
                        scan_single_w_attr(bytes, after_name, b"w:val", b"val")?;
                    lvl_text = val.map(|(s, e)| source.at(s..e));
                    pos = if is_empty {
                        after_open
                    } else {
                        skip_balanced_element(bytes, after_open, tag_name, max_depth)?
                    };
                }
                b"w:pStyle" if p_style.is_none() => {
                    let (after_open, is_empty, val) =
                        scan_single_w_attr(bytes, after_name, b"w:val", b"val")?;
                    p_style = val.map(|(s, e)| text_from(source.at(s..e)));
                    pos = if is_empty {
                        after_open
                    } else {
                        skip_balanced_element(bytes, after_open, tag_name, max_depth)?
                    };
                }
                b"w:rPr" if font.is_none() => {
                    let (after_open, is_empty) =
                        scan_tag_attrs(bytes, after_name, false, |_, _, _| true)?;
                    pos = after_open;
                    if !is_empty {
                        pos = parse_rpr_font(source, pos, max_depth, &mut font)?;
                    }
                }
                b"w:pPr" if indent.is_none() => {
                    let (after_open, is_empty) =
                        scan_tag_attrs(bytes, after_name, false, |_, _, _| true)?;
                    pos = after_open;
                    if !is_empty {
                        pos = parse_ppr_indent(source, pos, max_depth, &mut indent)?;
                    }
                }
                _ => {
                    let (after_open, is_empty) =
                        scan_tag_attrs(bytes, after_name, false, |_, _, _| true)?;
                    pos = if is_empty {
                        after_open
                    } else {
                        skip_balanced_element(bytes, after_open, tag_name, max_depth)?
                    };
                }
            }
        }
    }

    let def = ilvl.map(|ilvl| {
        (
            ilvl,
            LevelDef {
                start: start.unwrap_or(1),
                num_fmt,
                lvl_text: text_from(lvl_text.unwrap_or("")),
                font,
                p_style,
                indent,
            },
        )
    });
    Some((pos, def))
}

fn parse_rpr_font(
    source: &str,
    mut pos: usize,
    max_depth: usize,
    font_out: &mut Option<Text>,
) -> Option<usize> {
    let bytes = source.as_bytes();
    let len = bytes.len();
    loop {
        pos = skip_ws(bytes, pos);
        if pos + 1 >= len || bytes.copy_at(pos) != b'<' {
            return None;
        }
        if bytes[pos + 1] == b'/' {
            return consume_close_tag(bytes, pos + 2, b"w:rPr");
        }
        let (tag_name, after_name) = read_tag_name(bytes, pos + 1)?;
        if tag_name == b"w:rFonts" && font_out.is_none() {
            let mut ascii = None;
            let mut ascii_u = None;
            let mut hansi = None;
            let mut hansi_u = None;
            let mut cs = None;
            let mut cs_u = None;
            let (after_open, is_empty) = scan_tag_attrs(bytes, after_name, false, |k, vs, ve| {
                match k {
                    b"w:ascii" if ascii.is_none() => ascii = Some((vs, ve)),
                    b"ascii" if ascii_u.is_none() => ascii_u = Some((vs, ve)),
                    b"w:hAnsi" if hansi.is_none() => hansi = Some((vs, ve)),
                    b"hAnsi" if hansi_u.is_none() => hansi_u = Some((vs, ve)),
                    b"w:cs" if cs.is_none() => cs = Some((vs, ve)),
                    b"cs" if cs_u.is_none() => cs_u = Some((vs, ve)),
                    _ => {}
                }
                true
            })?;
            if let Some((s, e)) = ascii.or(ascii_u).or(hansi).or(hansi_u).or(cs).or(cs_u) {
                *font_out = Some(text_from(source.at(s..e)));
            }
            pos = if is_empty {
                after_open
            } else {
                skip_balanced_element(bytes, after_open, tag_name, max_depth)?
            };
        } else {
            let (after_open, is_empty) = scan_tag_attrs(bytes, after_name, false, |_, _, _| true)?;
            pos = if is_empty {
                after_open
            } else {
                skip_balanced_element(bytes, after_open, tag_name, max_depth)?
            };
        }
    }
}

fn parse_ppr_indent(
    source: &str,
    mut pos: usize,
    max_depth: usize,
    indent_out: &mut Option<i64>,
) -> Option<usize> {
    let bytes = source.as_bytes();
    let len = bytes.len();
    loop {
        pos = skip_ws(bytes, pos);
        if pos + 1 >= len || bytes.copy_at(pos) != b'<' {
            return None;
        }
        if bytes[pos + 1] == b'/' {
            return consume_close_tag(bytes, pos + 2, b"w:pPr");
        }
        let (tag_name, after_name) = read_tag_name(bytes, pos + 1)?;
        if tag_name == b"w:ind" && indent_out.is_none() {
            let mut left = None;
            let mut left_u = None;
            let mut start = None;
            let mut start_u = None;
            let (after_open, is_empty) = scan_tag_attrs(bytes, after_name, false, |k, vs, ve| {
                match k {
                    b"w:left" if left.is_none() => left = Some((vs, ve)),
                    b"left" if left_u.is_none() => left_u = Some((vs, ve)),
                    b"w:start" if start.is_none() => start = Some((vs, ve)),
                    b"start" if start_u.is_none() => start_u = Some((vs, ve)),
                    _ => {}
                }
                true
            })?;
            if let Some((s, e)) = left.or(left_u).or(start).or(start_u) {
                *indent_out = parse_ascii_i64(source.at(s..e));
            }
            pos = if is_empty {
                after_open
            } else {
                skip_balanced_element(bytes, after_open, tag_name, max_depth)?
            };
        } else {
            let (after_open, is_empty) = scan_tag_attrs(bytes, after_name, false, |_, _, _| true)?;
            pos = if is_empty {
                after_open
            } else {
                skip_balanced_element(bytes, after_open, tag_name, max_depth)?
            };
        }
    }
}

pub(super) fn parse_overrides_slice(slice: &str) -> ParsedOverrides {
    let bytes = slice.as_bytes();
    let len = bytes.len();
    let mut pos = 0usize;
    let mut out = ParsedOverrides::default();

    while pos < len {
        pos = skip_ws(bytes, pos);
        if pos + 1 >= len || bytes.copy_at(pos) != b'<' || bytes[pos + 1] == b'/' {
            break;
        }
        let Some((tag_name, after_name)) = read_tag_name(bytes, pos + 1) else {
            break;
        };
        if tag_name == b"w:lvlOverride" {
            let Some((after_open, empty, ilvl_span)) =
                scan_single_w_attr(bytes, after_name, b"w:ilvl", b"ilvl")
            else {
                break;
            };
            pos = after_open;
            let ilvl = ilvl_span.and_then(|(s, e)| parse_ascii_i64(slice.at(s..e)));
            let mut start_override: Option<i64> = None;
            let mut lvl_override: Option<LevelDef> = None;

            if !empty {
                loop {
                    while pos < len && bytes[pos] != b'<' {
                        pos += 1;
                    }
                    if pos + 1 >= len {
                        return out;
                    }
                    if bytes[pos + 1] == b'/' {
                        let Some(next) = consume_close_tag(bytes, pos + 2, b"w:lvlOverride") else {
                            return out;
                        };
                        pos = next;
                        break;
                    }
                    let Some((child_name, c_after_name)) = read_tag_name(bytes, pos + 1) else {
                        return out;
                    };
                    if child_name == b"w:startOverride" && start_override.is_none() {
                        let Some((c_after_open, c_empty, val)) =
                            scan_single_w_attr(bytes, c_after_name, b"w:val", b"val")
                        else {
                            return out;
                        };
                        start_override = val.and_then(|(s, e)| parse_ascii_i64(slice.at(s..e)));
                        pos = if c_empty {
                            c_after_open
                        } else {
                            let Some(next) =
                                skip_balanced_element(bytes, c_after_open, child_name, 32)
                            else {
                                return out;
                            };
                            next
                        };
                    } else if child_name == b"w:lvl" && lvl_override.is_none() {
                        let Some((c_after_open, c_empty, c_ilvl)) =
                            scan_single_w_attr(bytes, c_after_name, b"w:ilvl", b"ilvl")
                        else {
                            return out;
                        };
                        let Some((next, parsed_lvl)) =
                            parse_lvl_body(slice, c_after_open, c_empty, c_ilvl, 32)
                        else {
                            return out;
                        };
                        lvl_override = parsed_lvl.map(|(_, d)| d);
                        pos = next;
                    } else {
                        let Some((c_after_open, c_empty)) =
                            scan_tag_attrs(bytes, c_after_name, false, |_, _, _| true)
                        else {
                            return out;
                        };
                        pos = if c_empty {
                            c_after_open
                        } else {
                            let Some(next) =
                                skip_balanced_element(bytes, c_after_open, child_name, 32)
                            else {
                                return out;
                            };
                            next
                        };
                    }
                }
            }

            if let Some(ilvl) = ilvl {
                out.insert(ilvl, start_override, lvl_override);
            }
        } else {
            let Some((after_open, empty)) =
                scan_tag_attrs(bytes, after_name, false, |_, _, _| true)
            else {
                break;
            };
            pos = if empty {
                after_open
            } else {
                let Some(next) = skip_balanced_element(bytes, after_open, tag_name, 32) else {
                    break;
                };
                next
            };
        }
    }

    out
}
