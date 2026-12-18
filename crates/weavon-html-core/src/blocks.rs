use super::*;
use weavon_ast::slicing::CopyExt as _;

/// Attempts to render an entire simple `<ul>` or `<ol>` (with optional 1-level
/// nested `<ul>`) directly into `buf` in a single pass and emit it via one
/// `Sink::text_ascii_multiline` call. Returns `true` if handled, or `false`
/// leaving `out` untouched.
#[allow(
    clippy::too_many_arguments,
    reason = "the sink, the buffer, the list tags and the wrap limits are separate inputs"
)]
pub fn try_render_simple_list_fast(
    out: &mut Sink,
    buf: &mut String,
    open_tag: &str,
    close_tag: &str,
    items: &[Vec<Block>],
    wraps: bool,
    limit: usize,
    allow_nested: bool,
) -> bool {
    if items.is_empty() || !open_tag.is_ascii() {
        return false;
    }
    let wrap_open_tag = wraps && open_tag.contains(' ');
    buf.clear();
    if !wrap_open_tag {
        buf.push_str(open_tag);
        buf.push('\n');
    }
    for item in items {
        match item.as_slice() {
            [Block::Plain(inlines)] => {
                let line_start = buf.len();
                buf.push_str("<li>");
                if !append_single_line_inlines(buf, inlines, line_start, wraps, limit, true) {
                    return false;
                }
                buf.push_str("</li>");
                if wraps && buf.len() - line_start > limit {
                    return false;
                }
                buf.push('\n');
            }
            [Block::Plain(inlines), Block::BulletList(sub)] if allow_nested && !sub.is_empty() => {
                let line_start = buf.len();
                buf.push_str("<li>");
                if !append_single_line_inlines(buf, inlines, line_start, wraps, limit, true) {
                    return false;
                }
                buf.push_str("\n<ul>\n");
                for s in sub {
                    let [Block::Plain(si)] = s.as_slice() else {
                        return false;
                    };
                    let sub_start = buf.len();
                    buf.push_str("<li>");
                    if !append_single_line_inlines(buf, si, sub_start, wraps, limit, true) {
                        return false;
                    }
                    buf.push_str("</li>");
                    if wraps && buf.len() - sub_start > limit {
                        return false;
                    }
                    buf.push('\n');
                }
                buf.push_str("</ul></li>\n");
            }
            _ => return false,
        }
    }
    buf.push_str(close_tag);
    if wrap_open_tag {
        let mut parts = open_tag.split(' ');
        if let Some(first) = parts.next() {
            out.text_sized(first, first.len());
            for part in parts {
                out.space();
                out.text_sized(part, part.len());
            }
        }
        out.newline();
    }
    out.text_ascii_multiline(buf, close_tag.len());
    true
}

/// Attempts to render an entire simple `<dl>` (plain single-line `<dt>` and
/// single-`Plain` `<dd>` items) in one pass into `buf` via `text_ascii_multiline`.
pub fn try_render_simple_deflist_fast(
    out: &mut Sink,
    buf: &mut String,
    items: &[(Vec<Inline>, Vec<Vec<Block>>)],
    wraps: bool,
    limit: usize,
) -> bool {
    if items.is_empty() {
        return false;
    }
    buf.clear();
    buf.push_str("<dl>\n");
    for (term, definitions) in items {
        if definitions.is_empty() {
            return false;
        }
        let dt_start = buf.len();
        buf.push_str("<dt>");
        if !append_single_line_inlines(buf, term, dt_start, wraps, limit, false) {
            return false;
        }
        buf.push_str("</dt>");
        if wraps && buf.len() - dt_start > limit {
            return false;
        }
        buf.push('\n');
        for def in definitions {
            let [Block::Plain(inlines)] = def.as_slice() else {
                return false;
            };
            buf.push_str("<dd>\n");
            let dd_start = buf.len();
            if !append_single_line_inlines(buf, inlines, dd_start, wraps, limit, false) {
                return false;
            }
            buf.push_str("\n</dd>\n");
        }
    }
    buf.push_str("</dl>");
    out.text_ascii_multiline(buf, 5);
    true
}

/// Renders a contiguous prefix of plain list items (`<li>...</li>`),
/// including 1-level nested plain `<ul>` lists when `allow_nested` is true,
/// directly in `weavon-html-core` (`"s"`). Returns the index of the first
/// item that requires the cold path.
pub fn try_render_plain_list_items_fast(
    out: &mut Sink,
    items: &[Vec<Block>],
    cfg: FastInlineConfig,
    allow_nested: bool,
) -> usize {
    let mut idx = 0;
    while idx < items.len() {
        match items[idx].as_slice() {
            [Block::Plain(inlines)] if is_fast_renderable_slice(inlines, cfg) => {
                out.cr();
                out.text_sized("<li>", 4);
                let mut i = 0;
                let (_, closed) =
                    fast_plain_inlines_loop_with_close(out, inlines, &mut i, cfg, Some("</li>"));
                if !closed {
                    out.text_sized("</li>", 5);
                }
                idx += 1;
            }
            [Block::Plain(inlines), Block::BulletList(sub)]
                if allow_nested
                    && !sub.is_empty()
                    && is_fast_renderable_slice(inlines, cfg)
                    && sub.iter().all(|s| {
                        matches!(s.as_slice(), [Block::Plain(si)] if is_fast_renderable_slice(si, cfg))
                    }) =>
            {
                out.cr();
                out.text_sized("<li>", 4);
                let mut i = 0;
                fast_plain_inlines_loop(out, inlines, &mut i, cfg);
                out.cr();
                out.text_sized("<ul>", 4);
                out.newline();
                for s in sub {
                    if let [Block::Plain(si)] = s.as_slice() {
                        out.cr();
                        out.text_sized("<li>", 4);
                        let mut j = 0;
                        let (_, closed) = fast_plain_inlines_loop_with_close(
                            out,
                            si,
                            &mut j,
                            cfg,
                            Some("</li>"),
                        );
                        if !closed {
                            out.text_sized("</li>", 5);
                        }
                    }
                }
                out.cr();
                out.text_sized("</ul>", 5);
                out.text_sized("</li>", 5);
                idx += 1;
            }
            _ => break,
        }
    }
    idx
}

/// Formats `prefix` followed by decimal `n` into a stack buffer.
#[doc(hidden)]
#[inline]
pub fn fmt_prefixed_usize<'a>(buf: &'a mut [u8; 32], prefix: &[u8], mut n: usize) -> &'a str {
    let mut digits = [0u8; 20];
    let mut at = digits.len();
    loop {
        at -= 1;
        *digits.at_mut(at) = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    let dlen = digits.len() - at;
    let plen = prefix.len();
    buf[..plen].copy_from_slice(prefix);
    buf[plen..plen + dlen].copy_all(&digits[at..]);
    std::str::from_utf8(&buf[..plen + dlen]).unwrap_or_default()
}

/// Renders a simple HTML5 header (`<h1>`..`<h6>`) with zero pre-scanning.
///
/// Writes `<hN[ id="..."]>` and runs `fast_plain_inlines_loop` once. If all
/// inlines were rendered, writes `</hN>` and returns `None`; otherwise returns
/// `Some((tag, next_idx))` so the caller finishes `&inlines[next_idx..]` and
/// closes `tag`.
pub fn render_simple_header_fast(
    out: &mut Sink,
    level: i64,
    id: &str,
    inlines: &[Inline],
    cfg: FastInlineConfig,
) -> Option<(&'static str, usize)> {
    let (tag, close_tag) = match level {
        1 => ("h1", "</h1>"),
        2 => ("h2", "</h2>"),
        3 => ("h3", "</h3>"),
        4 => ("h4", "</h4>"),
        5 => ("h5", "</h5>"),
        6 => ("h6", "</h6>"),
        _ => ("h1", "</h1>"),
    };
    if id.is_empty() {
        write_open_empty(out, tag);
    } else {
        write_tag_attrs_str(out, tag, &[("id", id)], "\">");
    }
    let mut i = 0;
    let (hook, closed) =
        fast_plain_inlines_loop_with_close(out, inlines, &mut i, cfg, Some(close_tag));
    if hook.is_none() && i >= inlines.len() {
        if !closed {
            out.text_sized(close_tag, 5);
        }
        return None;
    }
    Some((tag, i))
}

/// Renders a `<p>...</p>` paragraph with zero pre-scanning.
///
/// Writes `<p>` and runs `fast_plain_inlines_loop` once. If all inlines were
/// rendered, writes `</p>` and returns `None`; otherwise returns `Some(next_idx)`
/// so the caller finishes `&inlines[next_idx..]` and writes `</p>`.
pub fn render_simple_para_fast(
    out: &mut Sink,
    inlines: &[Inline],
    cfg: FastInlineConfig,
) -> Option<usize> {
    out.text_sized("<p>", 3);
    let mut i = 0;
    let (hook, closed) =
        fast_plain_inlines_loop_with_close(out, inlines, &mut i, cfg, Some("</p>"));
    if hook.is_none() && i >= inlines.len() {
        if !closed {
            out.text_sized("</p>", 4);
        }
        return None;
    }
    Some(i)
}

/// Writes an HTML5 footnote reference anchor (`<a href="#fnN" ...>`) in `"s"`.
pub fn write_note_ref_html5_fast(out: &mut Sink, number: usize) {
    let mut num_buf = [0u8; 32];
    let num = fmt_prefixed_usize(&mut num_buf, b"", number);
    let nlen = num.len();
    if let Some(mut fast) = out.try_fast_line() {
        let cp = fast.checkpoint();
        let ok = fast.write_word_space("<a")
            && fast.write_parts_no_space(&["href=\"#fn", num, "\""], 10 + nlen)
            && {
                fast.push_space();
                fast.write_word_space("class=\"footnote-ref\"")
            }
            && fast.write_parts_no_space(&["id=\"fnref", num, "\""], 10 + nlen)
            && {
                fast.push_space();
                fast.write_parts_no_space(
                    &["role=\"doc-noteref\"><sup>", num, "</sup></a>"],
                    34 + nlen,
                )
            };
        if ok {
            return;
        }
        fast.rollback(cp);
    }
    out.text_sized("<a", 2);
    out.space();
    out.text_parts_sized(&["href=\"#fn", num, "\""], 10 + nlen, 10 + nlen);
    out.space();
    out.text_sized("class=\"footnote-ref\"", 20);
    out.space();
    out.text_parts_sized(&["id=\"fnref", num, "\""], 10 + nlen, 10 + nlen);
    out.space();
    let tail_len = 34 + nlen;
    out.text_parts_sized(
        &["role=\"doc-noteref\"><sup>", num, "</sup></a>"],
        tail_len,
        tail_len,
    );
}

/// Writes an HTML5 footnote backlink anchor (`<a href="#fnrefN" ...>`) in `"s"`.
pub fn write_note_backlink_html5_fast(out: &mut Sink, number: usize) {
    let mut href_buf = [0u8; 32];
    let href = fmt_prefixed_usize(&mut href_buf, b"#fnref", number);
    out.text_sized("<a", 2);
    out.space();
    out.text_parts_sized(&["href=\"", href, "\""], 7 + href.len(), 7 + href.len());
    out.space();
    out.text_sized("class=\"footnote-back\"", 21);
    out.space();
    out.text_sized("role=\"doc-backlink\">\u{21A9}\u{FE0E}</a>", 25);
}

/// Writes `<li id="fnN">` + recorded note + `</li>` directly in `"s"`.
pub fn write_footnote_li_html5_fast(out: &mut Sink, number: usize, recorded: &weavon_layout::Tape) {
    let mut id_buf = [0u8; 32];
    let id_str = fmt_prefixed_usize(&mut id_buf, b"fn", number);
    out.cr();
    write_tag_attrs_str(out, "li", &[("id", id_str)], "\">");
    out.append(recorded);
    out.text_sized("</li>", 5);
}

/// Renders a simple single-`Para` HTML5 footnote (`<p>...<a class="footnote-back">...</a></p>`)
/// directly in `weavon-html-core` (`"s"`) with zero pre-scanning.
///
/// Returns `Ok(())` if fully rendered, `Err(Some(next_idx))` if `<p>` was
/// emitted and the caller must finish `&inlines[next_idx..]`, write the
/// backlink, and close `</p>`, or `Err(None)` if untouched (not a single `Para`).
pub fn render_simple_note_content_fast(
    out: &mut Sink,
    blocks: &[Block],
    number: usize,
    cfg: FastInlineConfig,
) -> Result<(), Option<usize>> {
    let [Block::Para(inlines)] = blocks else {
        return Err(None);
    };
    out.text_sized("<p>", 3);
    let mut i = 0;
    if fast_plain_inlines_loop(out, inlines, &mut i, cfg).is_none() && i >= inlines.len() {
        write_note_backlink_html5_fast(out, number);
        out.text_sized("</p>", 4);
        return Ok(());
    }
    Err(Some(i))
}
