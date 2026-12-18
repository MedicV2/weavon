use super::*;

pub(super) fn scan_fast_para(
    scan: FastScan<'_>,
    tag_start: usize,
    mut budget: FastBudget,
    out: &mut FastBuffers,
) -> Result<Option<FastPara>, XmlError> {
    out.runs.clear();
    out.links.clear();
    out.decoded.clear();
    let bytes = scan.bytes();
    let max_attr_bytes = scan.max_attr_bytes;
    let mut p = tag_start + 5; // after `<w:p>`
    budget.add(1, ELEMENT_OVERHEAD_BYTES + 1); // `<w:p>`
    budget.check()?;

    let mut style_start = 0u32;
    let mut style_len = 0u32;
    let mut num_id_start = 0u32;
    let mut num_id_len = 0u32;
    let mut ilvl = 0i64;
    let mut has_num_pr = false;

    // Optional `<w:pPr>...</w:pPr>`.
    if eq7(bytes, p, b"<w:pPr>") {
        p += 7;
        budget.add(1, ELEMENT_OVERHEAD_BYTES + 3);
        if let Some((vs, vl, next)) =
            scan_w_val_tag(bytes, p, b"<w:pStyle w:val=\"", max_attr_bytes)
        {
            style_start = vs as u32;
            style_len = vl as u32;
            budget.add(2, ELEMENT_OVERHEAD_BYTES + 6 + 5 + vl);
            p = next;
        }
        if eq8(bytes, p, b"<w:numPr") && bytes.get(p + 8) == Some(&b'>') {
            p += 9;
            budget.add(1, ELEMENT_OVERHEAD_BYTES + 5);
            if let Some((vs, vl, next)) =
                scan_w_val_tag(bytes, p, b"<w:ilvl w:val=\"", max_attr_bytes)
            {
                let Some(parsed) = parse_fast_i64(bytes.at(vs..vs + vl)) else {
                    return Ok(None);
                };
                ilvl = parsed;
                budget.add(2, ELEMENT_OVERHEAD_BYTES + 4 + 5 + vl);
                p = next;
            }
            let Some((ns, nl, next)) =
                scan_w_val_tag(bytes, p, b"<w:numId w:val=\"", max_attr_bytes)
            else {
                return Ok(None);
            };
            num_id_start = ns as u32;
            num_id_len = nl as u32;
            has_num_pr = true;
            budget.add(2, ELEMENT_OVERHEAD_BYTES + 5 + 5 + nl);
            p = next;
            if !(eq8(bytes, p, b"</w:numP") && bytes.get(p + 8..p + 10) == Some(b"r>")) {
                return Ok(None);
            }
            p += 10;
        }
        if !eq8(bytes, p, b"</w:pPr>") {
            return Ok(None);
        }
        p += 8;
        budget.check()?;
    }

    // Scan child runs and hyperlinks up to `</w:p>`.
    let Some(end_pos) = scan_fast_para_runs(scan, p, &mut budget, out)? else {
        return Ok(None);
    };
    Ok(Some(FastPara {
        raw_start: tag_start,
        raw_end: end_pos,
        style_start,
        style_len,
        num_id_start,
        num_id_len,
        ilvl,
        has_num_pr,
        add_nodes: budget.nodes,
        add_bytes: budget.bytes,
    }))
}

pub(super) fn scan_fast_para_runs(
    scan: FastScan<'_>,
    mut p: usize,
    budget: &mut FastBudget,
    out: &mut FastBuffers,
) -> Result<Option<usize>, XmlError> {
    let bytes = scan.bytes();
    let len = bytes.len();
    while p < len {
        if bytes[p] != b'<' {
            return Ok(None);
        }
        let Some(&next_b) = bytes.get(p + 1) else {
            return Ok(None);
        };
        if next_b == b'/' {
            return Ok(eq6(bytes, p, b"</w:p>").then_some(p + 6));
        }
        let next = if eq5(bytes, p, b"<w:r>") {
            scan_fast_run(scan, p + 5, budget, out)?
        } else if eq8(bytes, p, b"<w:bookm") {
            scan_fast_bookmark(scan, p, budget, &mut out.runs)?
        } else if scan.m_bound && eq8(bytes, p, b"<m:oMath") {
            scan_fast_math(scan, p, budget, &mut out.runs)?
        } else if scan.r_bound
            && eq8(bytes, p, b"<w:hyper")
            && eq8(bytes, p + 8, b"link r:i")
            && bytes.get(p + 16..p + 19) == Some(b"d=\"")
        {
            scan_fast_hyperlink(scan, p + 19, budget, out)?
        } else {
            None
        };
        let Some(next) = next else {
            return Ok(None);
        };
        p = next;
    }
    Ok(None)
}

enum RunKind {
    Text(FastTextKind),
    Styled(u32, u32),
}

#[inline(always)]
fn scan_fast_run(
    scan: FastScan<'_>,
    mut p: usize,
    budget: &mut FastBudget,
    out: &mut FastBuffers,
) -> Result<Option<usize>, XmlError> {
    let bytes = scan.bytes();
    budget.add(1, ELEMENT_OVERHEAD_BYTES + 1);
    // Dispatch on `<w:X` using inline u32 compare so the dominant plain `<w:t>` case
    // does zero wasted checks for `<w:rPr>` or `<w:br>`.
    let kind = match bytes.get(p..p + 4).map(load_u32_slice) {
        Some(w) if w == u32::from_ne_bytes(*b"<w:t") => {
            if is_wt_space_run(bytes, p) {
                budget.add(3, ELEMENT_OVERHEAD_BYTES + 1 + 9 + 8 + 1);
                budget.check()?;
                out.runs.push(FastRun::Space);
                return Ok(Some(p + 39));
            }
            RunKind::Text(FastTextKind::Plain)
        }
        Some(w) if w == u32::from_ne_bytes(*b"<w:r") && eq7(bytes, p, b"<w:rPr>") => {
            let Some((kind, next)) = scan_fast_run_props(scan, p, budget) else {
                return Ok(None);
            };
            p = next;
            kind
        }
        Some(w) if w == u32::from_ne_bytes(*b"<w:b") => {
            let Some(after_br) = scan_empty_tag(bytes, p, b"<w:br") else {
                return Ok(None);
            };
            if !eq6(bytes, after_br, b"</w:r>") {
                return Ok(None);
            }
            budget.add(1, ELEMENT_OVERHEAD_BYTES + 2);
            budget.check()?;
            out.runs.push(FastRun::LineBreak);
            return Ok(Some(after_br + 6));
        }
        Some(w) if w == u32::from_ne_bytes(*b"<w:f") => {
            return scan_fast_note_ref(scan, p, NoteRef::Footnote, budget, &mut out.runs);
        }
        Some(w) if w == u32::from_ne_bytes(*b"<w:e") => {
            return scan_fast_note_ref(scan, p, NoteRef::Endnote, budget, &mut out.runs);
        }
        _ => return Ok(None),
    };
    // After `<w:rPr>...</w:rPr>`, a run may hold `<w:footnoteReference/>` or `<w:endnoteReference/>`
    // instead of `<w:t>`.
    if bytes.get(p..p + 4) == Some(b"<w:f") {
        return scan_fast_note_ref(scan, p, NoteRef::Footnote, budget, &mut out.runs);
    }
    if bytes.get(p..p + 4) == Some(b"<w:e") {
        return scan_fast_note_ref(scan, p, NoteRef::Endnote, budget, &mut out.runs);
    }
    let Some((ts, tl, len_flags, has_space, after_r)) =
        scan_wt_run_close(scan.source, p, &mut out.decoded, budget.bytes_left())?
    else {
        return Ok(None);
    };
    budget.add(
        1 + usize::from(has_space) + usize::from(tl > 0),
        ELEMENT_OVERHEAD_BYTES + 1 + if has_space { 9 + 8 } else { 0 } + tl,
    );
    budget.check()?;
    out.runs.push(match kind {
        RunKind::Text(tk) => FastRun::Text {
            kind: tk,
            text_start: ts as u32,
            text_len_and_flags: len_flags,
        },
        RunKind::Styled(style_start, style_len) => FastRun::Styled {
            style_start,
            style_len,
            text_start: ts as u32,
            text_len_and_flags: len_flags,
        },
    });
    Ok(Some(after_r))
}

fn scan_fast_run_props(
    scan: FastScan<'_>,
    mut p: usize,
    budget: &mut FastBudget,
) -> Option<(RunKind, usize)> {
    let bytes = scan.bytes();
    p += 7;
    budget.add(1, ELEMENT_OVERHEAD_BYTES + 3);
    let kind = match bytes.get(p + 3) {
        Some(&b'r') => {
            let (vs, vl, next) =
                scan_w_val_tag(bytes, p, b"<w:rStyle w:val=\"", scan.max_attr_bytes)?;
            budget.add(2, ELEMENT_OVERHEAD_BYTES + 6 + 5 + vl);
            p = next;
            RunKind::Styled(vs as u32, vl as u32)
        }
        Some(&b'b') => {
            p = scan_empty_tag(bytes, p, b"<w:b")?;
            budget.add(1, ELEMENT_OVERHEAD_BYTES + 1);
            if let Some(next) = scan_empty_tag(bytes, p, b"<w:bCs") {
                budget.add(1, ELEMENT_OVERHEAD_BYTES + 3);
                p = next;
            }
            RunKind::Text(FastTextKind::Bold)
        }
        Some(&b'i') => {
            p = scan_empty_tag(bytes, p, b"<w:i")?;
            budget.add(1, ELEMENT_OVERHEAD_BYTES + 1);
            if let Some(next) = scan_empty_tag(bytes, p, b"<w:iCs") {
                budget.add(1, ELEMENT_OVERHEAD_BYTES + 3);
                p = next;
            }
            RunKind::Text(FastTextKind::Italic)
        }
        _ => return None,
    };
    eq8(bytes, p, b"</w:rPr>").then_some((kind, p + 8))
}

#[derive(Clone, Copy)]
enum NoteRef {
    Footnote,
    Endnote,
}

#[inline]
fn scan_fast_note_ref(
    scan: FastScan<'_>,
    p: usize,
    kind: NoteRef,
    budget: &mut FastBudget,
    runs: &mut Vec<FastRun>,
) -> Result<Option<usize>, XmlError> {
    let bytes = scan.bytes();
    let (prefix, name_bytes): (&[u8], usize) = match kind {
        NoteRef::Footnote => (b"<w:footnoteReference w:id=\"", 17),
        NoteRef::Endnote => (b"<w:endnoteReference w:id=\"", 16),
    };
    let Some((id_start, id_len, after_ref)) = scan_w_val_tag(bytes, p, prefix, scan.max_attr_bytes)
    else {
        return Ok(None);
    };
    if !eq6(bytes, after_ref, b"</w:r>") {
        return Ok(None);
    }
    budget.add(2, ELEMENT_OVERHEAD_BYTES + name_bytes + 4 + id_len);
    budget.check()?;
    let (id_start, id_len) = (id_start as u32, id_len as u32);
    runs.push(match kind {
        NoteRef::Footnote => FastRun::FootnoteRef { id_start, id_len },
        NoteRef::Endnote => FastRun::EndnoteRef { id_start, id_len },
    });
    Ok(Some(after_ref + 6))
}

fn scan_fast_bookmark(
    scan: FastScan<'_>,
    p: usize,
    budget: &mut FastBudget,
    runs: &mut Vec<FastRun>,
) -> Result<Option<usize>, XmlError> {
    let bytes = scan.bytes();
    let max_attr_bytes = scan.max_attr_bytes;
    if eq8(bytes, p + 8, b"arkStart") && bytes.get(p + 16) == Some(&b' ') {
        let mut bp = p + 17;
        let mut name_start = 0usize;
        let mut name_len = 0usize;
        let mut seen_id = false;
        let mut seen_name = false;
        let mut attrs_bytes = 0usize;
        let mut attr_count = 0usize;
        let closed_at = loop {
            if bytes.get(bp..bp + 2) == Some(b"/>") {
                break Some(bp + 2);
            }
            if bytes.get(bp..bp + 3) == Some(b" />") {
                break Some(bp + 3);
            }
            if bytes.get(bp) == Some(&b' ') {
                bp += 1;
            }
            if eq6(bytes, bp, b"w:id=\"") {
                if seen_id {
                    break None;
                }
                let Some((vl, next)) = scan_quoted_plain(bytes, bp + 6, max_attr_bytes) else {
                    return Ok(None);
                };
                seen_id = true;
                attr_count += 1;
                attrs_bytes += 4 + vl;
                bp = next;
            } else if eq8(bytes, bp, b"w:name=\"") {
                if seen_name {
                    break None;
                }
                let ns = bp + 8;
                let Some((vl, next)) = scan_quoted_plain(bytes, ns, max_attr_bytes) else {
                    return Ok(None);
                };
                seen_name = true;
                name_start = ns;
                name_len = vl;
                attr_count += 1;
                attrs_bytes += 6 + vl;
                bp = next;
            } else {
                break None;
            }
        };
        let Some(after) = closed_at else {
            return Ok(None);
        };
        budget.add(1 + attr_count, ELEMENT_OVERHEAD_BYTES + 13 + attrs_bytes);
        budget.check()?;
        if seen_name && name_len > 0 {
            runs.push(FastRun::Bookmark {
                name_start: name_start as u32,
                name_len: name_len as u32,
            });
        }
        return Ok(Some(after));
    }
    if eq8(bytes, p + 8, b"arkEnd w") {
        let Some((_, vl, after)) =
            scan_w_val_tag(bytes, p, b"<w:bookmarkEnd w:id=\"", max_attr_bytes)
        else {
            return Ok(None);
        };
        budget.add(2, ELEMENT_OVERHEAD_BYTES + 11 + 4 + vl);
        budget.check()?;
        return Ok(Some(after));
    }
    Ok(None)
}

fn scan_fast_math(
    scan: FastScan<'_>,
    p: usize,
    budget: &mut FastBudget,
    runs: &mut Vec<FastRun>,
) -> Result<Option<usize>, XmlError> {
    let Some((bs, be, after, mn, mb)) = scan_fast_omath(scan.bytes(), p, scan.max_attr_bytes)
    else {
        return Ok(None);
    };
    budget.add(mn, mb);
    budget.check()?;
    runs.push(FastRun::OMath {
        start: bs as u32,
        end: be as u32,
    });
    Ok(Some(after))
}

fn scan_fast_hyperlink(
    scan: FastScan<'_>,
    rid_start: usize,
    budget: &mut FastBudget,
    out: &mut FastBuffers,
) -> Result<Option<usize>, XmlError> {
    let bytes = scan.bytes();
    let max_attr_bytes = scan.max_attr_bytes;
    let Some((rid_len, mut hp)) = scan_quoted_plain(bytes, rid_start, max_attr_bytes) else {
        return Ok(None);
    };
    let mut tip_start = 0usize;
    let mut tip_len = 0usize;
    let mut has_tip = false;
    if eq12(bytes, hp, b" w:tooltip=\"") {
        tip_start = hp + 12;
        let Some((tl, after_tip)) = scan_quoted_plain(bytes, tip_start, max_attr_bytes) else {
            return Ok(None);
        };
        tip_len = tl;
        has_tip = true;
        hp = after_tip;
    }
    if bytes.get(hp) != Some(&b'>') {
        return Ok(None);
    }
    hp += 1;
    budget.add(
        2 + usize::from(has_tip),
        ELEMENT_OVERHEAD_BYTES + 9 + 4 + rid_len + if has_tip { 9 + tip_len } else { 0 },
    );
    if !eq5(bytes, hp, b"<w:r>") {
        return Ok(None);
    }
    hp += 5;
    budget.add(1, ELEMENT_OVERHEAD_BYTES + 1);
    let mut h_style_start = 0u32;
    let mut h_style_len = 0u32;
    if eq7(bytes, hp, b"<w:rPr>") {
        hp += 7;
        budget.add(1, ELEMENT_OVERHEAD_BYTES + 3);
        let Some((vs, vl, next)) = scan_w_val_tag(bytes, hp, b"<w:rStyle w:val=\"", max_attr_bytes)
        else {
            return Ok(None);
        };
        if !eq8(bytes, next, b"</w:rPr>") {
            return Ok(None);
        }
        h_style_start = vs as u32;
        h_style_len = vl as u32;
        budget.add(2, ELEMENT_OVERHEAD_BYTES + 6 + 5 + vl);
        hp = next + 8;
    }
    let Some((ts, tl, len_flags, has_space, after_r)) =
        scan_wt_run_close(scan.source, hp, &mut out.decoded, budget.bytes_left())?
    else {
        return Ok(None);
    };
    if !(eq8(bytes, after_r, b"</w:hype") && eq6(bytes, after_r + 8, b"rlink>")) {
        return Ok(None);
    }
    budget.add(
        1 + usize::from(has_space) + usize::from(tl > 0),
        ELEMENT_OVERHEAD_BYTES + 1 + if has_space { 9 + 8 } else { 0 } + tl,
    );
    budget.check()?;
    let link_idx = out.links.len() as u32;
    out.links.push(FastLink {
        rid_start: rid_start as u32,
        rid_len: rid_len as u32,
        tip_start: tip_start as u32,
        tip_len: tip_len as u32,
        style_start: h_style_start,
        style_len: h_style_len,
        text_start: ts as u32,
        text_len_and_flags: len_flags,
    });
    out.runs.push(FastRun::Hyperlink(link_idx));
    Ok(Some(after_r + 14))
}
