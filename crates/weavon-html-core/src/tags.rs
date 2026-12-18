use super::*;

/// Writes the start tag of an element with no attributes.
#[inline]
pub fn write_open_empty(out: &mut Sink, name: &str) {
    if let Some(tag) = static_open_tag(name) {
        out.text_sized(tag, tag.len());
    } else {
        out.text_parts(&["<", name, ">"]);
    }
}

/// Writes the closing tag of an element.
#[inline]
pub fn write_close(out: &mut Sink, name: &str) {
    if let Some(tag) = static_close_tag(name) {
        out.text_sized(tag, tag.len());
    } else {
        out.text_parts(&["</", name, ">"]);
    }
}

const SPACE_OR_NON_ASCII: u8 = 4 | 8;

/// Writes a start or void tag with borrowed `(&str, &str)` attribute pairs.
pub fn write_tag_attrs_str(out: &mut Sink, name: &str, attrs: &[(&str, &str)], close_suffix: &str) {
    let Some((last, init)) = attrs.split_last() else {
        if close_suffix == "\">" {
            write_open_empty(out, name);
        } else {
            out.text_parts(&["<", name, " />"]);
        }
        return;
    };
    if let Some(mut fast) = out.try_fast_line() {
        let cp = fast.checkpoint();
        let mut ok = (text_flags(name) & 8) == 0
            && (text_flags(close_suffix) & 8) == 0
            && fast.write_parts_no_space(&["<", name], 1 + name.len());
        if ok {
            for &(key, value) in init {
                if (text_flags(key) & SPACE_OR_NON_ASCII) != 0
                    || (text_flags(value) & CODE_ESCAPE_MASK) != 0
                {
                    ok = false;
                    break;
                }
                fast.push_space();
                if !fast
                    .write_parts_no_space(&[key, "=\"", value, "\""], key.len() + value.len() + 3)
                {
                    ok = false;
                    break;
                }
            }
            if ok
                && (text_flags(last.0) & SPACE_OR_NON_ASCII) == 0
                && (text_flags(last.1) & CODE_ESCAPE_MASK) == 0
            {
                fast.push_space();
                if fast.write_parts_no_space(
                    &[last.0, "=\"", last.1, close_suffix],
                    last.0.len() + last.1.len() + 2 + close_suffix.len(),
                ) {
                    return;
                }
            }
        }
        fast.rollback(cp);
    }
    write_tag_open_prefix(out, name);
    for (key, value) in init {
        out.space();
        write_attr_token(out, key, value, "\"");
    }
    out.space();
    write_attr_token(out, last.0, last.1, close_suffix);
}

/// Writes a start or void tag with owned `(String, String)` attribute pairs.
pub fn write_tag_attrs_owned(
    out: &mut Sink,
    name: &str,
    attrs: &[(String, String)],
    close_suffix: &str,
) {
    let Some((last, init)) = attrs.split_last() else {
        if close_suffix == "\">" {
            write_open_empty(out, name);
        } else {
            out.text_parts(&["<", name, " />"]);
        }
        return;
    };
    write_tag_open_prefix(out, name);
    for (key, value) in init {
        out.space();
        write_attr_token(out, key, value, "\"");
    }
    out.space();
    write_attr_token(out, &last.0, &last.1, close_suffix);
}

#[inline]
fn write_tag_open_prefix(out: &mut Sink, name: &str) {
    let tag = weavon_ast::match_name! { name,
        "a" => "<a",
        "div" => "<div",
        "span" => "<span",
        "p" => "<p",
        "pre" => "<pre",
        "code" => "<code",
        "th" => "<th",
        "td" => "<td",
        "tr" => "<tr",
        "col" => "<col",
        "h1" => "<h1",
        "h2" => "<h2",
        "h3" => "<h3",
        "h4" => "<h4",
        "h5" => "<h5",
        "h6" => "<h6",
        "li" => "<li",
        "ol" => "<ol",
        "ul" => "<ul",
        "section" => "<section",
        "table" => "<table",
        "img" => "<img",
        "sup" => "<sup",
        _ => "",
    };
    if !tag.is_empty() {
        out.text_sized(tag, tag.len());
        return;
    }
    let nb = name.as_bytes();
    if nb.len() < 31 && nb.iter().all(|&b| (0x20..=0x7e).contains(&b)) {
        let mut buf = [0u8; 32];
        buf[0] = b'<';
        buf[1..1 + nb.len()].copy_from_slice(nb);
        if let Ok(s) = std::str::from_utf8(&buf[..1 + nb.len()]) {
            out.text_sized(s, s.len());
            return;
        }
    }
    out.text_parts(&["<", name]);
}

#[inline]
fn write_attr_token(out: &mut Sink, key: &str, value: &str, suffix: &str) {
    let key = write_attr_name(out, key);
    if (text_flags(key) & 8) == 0 && (text_flags(value) & CODE_ESCAPE_MASK) == 0 {
        let total = key.len() + 2 + value.len() + suffix.len();
        out.text_parts_sized(&[key, "=\"", value, suffix], total, total);
        return;
    }
    out.text_parts(&[key, "=\"", &escape_attribute_borrowed(value), suffix]);
}

/// Writes an attribute name up to its last single space, and returns the
/// rest of the name. Pandoc breaks a line at a single space in a name, but
/// not in a run of two or more spaces.
pub fn write_attr_name<'k>(out: &mut Sink, key: &'k str) -> &'k str {
    let bytes = key.as_bytes();
    let space = |i: usize| bytes.get(i) == Some(&b' ');
    let mut start = 0;
    for (i, _) in key.match_indices(' ') {
        if (i == 0 || !space(i - 1)) && !space(i + 1) {
            if start < i {
                out.text(&key[start..i]);
            }
            out.space();
            start = i + 1;
        }
    }
    &key[start..]
}

fn static_open_tag(name: &str) -> Option<&'static str> {
    Some(weavon_ast::match_name! { name,
        "p" => "<p>",
        "em" => "<em>",
        "strong" => "<strong>",
        "code" => "<code>",
        "li" => "<li>",
        "ul" => "<ul>",
        "ol" => "<ol>",
        "tr" => "<tr>",
        "td" => "<td>",
        "th" => "<th>",
        "thead" => "<thead>",
        "tbody" => "<tbody>",
        "tfoot" => "<tfoot>",
        "table" => "<table>",
        "blockquote" => "<blockquote>",
        "pre" => "<pre>",
        "div" => "<div>",
        "span" => "<span>",
        "a" => "<a>",
        "u" => "<u>",
        "del" => "<del>",
        "sup" => "<sup>",
        "sub" => "<sub>",
        "q" => "<q>",
        "dt" => "<dt>",
        "dd" => "<dd>",
        "dl" => "<dl>",
        "h1" => "<h1>",
        "h2" => "<h2>",
        "h3" => "<h3>",
        "h4" => "<h4>",
        "h5" => "<h5>",
        "h6" => "<h6>",
        "section" => "<section>",
        "aside" => "<aside>",
        "figure" => "<figure>",
        "figcaption" => "<figcaption>",
        "var" => "<var>",
        "mark" => "<mark>",
        "kbd" => "<kbd>",
        "abbr" => "<abbr>",
        "dfn" => "<dfn>",
        _ => return None,
    })
}

fn static_close_tag(name: &str) -> Option<&'static str> {
    Some(weavon_ast::match_name! { name,
        "p" => "</p>",
        "em" => "</em>",
        "strong" => "</strong>",
        "code" => "</code>",
        "li" => "</li>",
        "ul" => "</ul>",
        "ol" => "</ol>",
        "tr" => "</tr>",
        "td" => "</td>",
        "th" => "</th>",
        "thead" => "</thead>",
        "tbody" => "</tbody>",
        "tfoot" => "</tfoot>",
        "table" => "</table>",
        "blockquote" => "</blockquote>",
        "pre" => "</pre>",
        "div" => "</div>",
        "span" => "</span>",
        "a" => "</a>",
        "u" => "</u>",
        "del" => "</del>",
        "sup" => "</sup>",
        "sub" => "</sub>",
        "q" => "</q>",
        "dt" => "</dt>",
        "dd" => "</dd>",
        "dl" => "</dl>",
        "h1" => "</h1>",
        "h2" => "</h2>",
        "h3" => "</h3>",
        "h4" => "</h4>",
        "h5" => "</h5>",
        "h6" => "</h6>",
        "section" => "</section>",
        "aside" => "</aside>",
        "figure" => "</figure>",
        "figcaption" => "</figcaption>",
        "var" => "</var>",
        "mark" => "</mark>",
        "kbd" => "</kbd>",
        "abbr" => "</abbr>",
        "dfn" => "</dfn>",
        _ => return None,
    })
}
