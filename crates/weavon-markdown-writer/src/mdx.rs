//! Raw HTML clean-up for the `x_mdx_safe` extension.
//!
//! MDX 2 and later parse raw HTML as JSX. JSX rejects HTML comments, void
//! elements without a closing slash, and the attribute names `class` and
//! `for`. [`sanitize_html`] changes these three forms and keeps all other
//! text. Example: `<br><!-- x --><img class="a">` becomes
//! `<br />{/* x */}<img className="a" />`.

use weavon_ast::Text;
use weavon_ast::slicing::SliceExt as _;

/// The HTML elements that have no content and no closing tag.
const VOID_ELEMENTS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

/// Returns raw HTML that MDX 2 and later can compile. The function changes
/// each HTML comment to an MDX comment (it drops an empty comment), closes
/// each void element with ` />`, and renames the attributes `class` and `for`
/// to `className` and `htmlFor`. It does not change JSX components, which
/// start with an uppercase letter or contain a dot.
pub(crate) fn sanitize_html(text: &str) -> Text {
    let mut out = Text::with_capacity(text.len() + 8);
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        out.push_str(rest.at(..start));
        rest = rest.at(start..);
        if let Some(body) = rest.strip_prefix("<!--") {
            let (comment, after) = match body.find("-->") {
                Some(end) => (body.at(..end), body.at(end + 3..)),
                None => (body, ""),
            };
            let comment = comment.trim();
            if !comment.is_empty() {
                out.push_str("{/* ");
                out.push_str(&comment.replace("*/", "* /"));
                out.push_str(" */}");
            }
            rest = after;
        } else if rest.at(1..).starts_with(|c: char| c.is_ascii_alphabetic()) {
            rest = open_tag(rest, &mut out);
        } else {
            out.push('<');
            rest = rest.at(1..);
        }
    }
    out.push_str(rest);
    out
}

/// Writes the opening tag at the start of `text` to `out` and returns the
/// text after it. An unterminated tag is written with only its attribute
/// names changed.
fn open_tag<'a>(text: &'a str, out: &mut Text) -> &'a str {
    let name_end = text
        .at(1..)
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | ':' | '.' | '_')))
        .map_or(text.len(), |end| end + 1);
    let name = text.at(1..name_end);
    let html = name.starts_with(|c: char| c.is_ascii_lowercase()) && !name.contains('.');
    let void = html && VOID_ELEMENTS.contains(&name);
    out.push_str(text.at(..name_end));
    let mut rest = text.at(name_end..);
    let mut self_closed = false;
    loop {
        let Some(c) = rest.chars().next() else {
            return rest;
        };
        match c {
            '>' => {
                if void && !self_closed {
                    if !out.ends_with(char::is_whitespace) {
                        out.push(' ');
                    }
                    out.push_str("/>");
                } else {
                    out.push('>');
                }
                return rest.at(1..);
            }
            '/' => {
                self_closed = true;
                out.push('/');
                rest = rest.at(1..);
            }
            '=' => {
                out.push('=');
                rest = value(rest.at(1..), out);
            }
            '{' => {
                let end = braces_end(rest);
                out.push_str(rest.at(..end));
                rest = rest.at(end..);
            }
            c if c.is_whitespace() => {
                out.push(c);
                rest = rest.at(c.len_utf8()..);
            }
            _ => {
                let end = rest
                    .find(|c: char| c.is_whitespace() || matches!(c, '=' | '>' | '/' | '{'))
                    .unwrap_or(rest.len());
                let attribute = rest.at(..end);
                out.push_str(match attribute {
                    _ if !html => attribute,
                    _ if attribute.eq_ignore_ascii_case("class") => "className",
                    _ if attribute.eq_ignore_ascii_case("for") => "htmlFor",
                    _ => attribute,
                });
                self_closed = false;
                rest = rest.at(end..);
            }
        }
    }
}

/// Writes the attribute value at the start of `text` (after optional white
/// space) to `out` and returns the text after it.
fn value<'a>(text: &'a str, out: &mut Text) -> &'a str {
    let trimmed = text.trim_start();
    out.push_str(text.at(..text.len() - trimmed.len()));
    let end = match trimmed.chars().next() {
        Some(quote @ ('"' | '\'')) => trimmed
            .at(1..)
            .find(quote)
            .map_or(trimmed.len(), |end| end + 2),
        Some('{') => braces_end(trimmed),
        _ => trimmed
            .find(|c: char| c.is_whitespace() || c == '>')
            .unwrap_or(trimmed.len()),
    };
    out.push_str(trimmed.at(..end));
    trimmed.at(end..)
}

/// Returns the length of the JSX expression `{...}` at the start of `text`,
/// with nested braces and quoted strings. An unclosed expression takes the
/// full text.
fn braces_end(text: &str) -> usize {
    let mut depth = 0usize;
    let mut quote = None;
    for (index, c) in text.char_indices() {
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'' | '`') => quote = Some(c),
            (None, '{') => depth += 1,
            (None, '}') => {
                depth -= 1;
                if depth == 0 {
                    return index + 1;
                }
            }
            _ => {}
        }
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::sanitize_html;

    #[test]
    fn changes_comments_void_elements_and_attribute_names() {
        let cases = [
            ("<!-- comment -->", "{/* comment */}"),
            ("<!---->", ""),
            ("<!-- a */ b -->", "{/* a * / b */}"),
            ("<!-- open", "{/* open */}"),
            ("<br>", "<br />"),
            ("<br/>", "<br/>"),
            ("<br />", "<br />"),
            ("<hr >", "<hr />"),
            ("<img src=\"a.png\">", "<img src=\"a.png\" />"),
            (
                "<input type=checkbox checked>",
                "<input type=checkbox checked />",
            ),
            ("<div class=\"box\">", "<div className=\"box\">"),
            ("<label for='x' CLASS=y>", "<label htmlFor='x' className=y>"),
            (
                "<div title=\"class=a for=b\">",
                "<div title=\"class=a for=b\">",
            ),
            ("<Tabs class=\"a\">", "<Tabs class=\"a\">"),
            ("<my.Box class=\"a\">", "<my.Box class=\"a\">"),
            (
                "<div style={{a: \"}\"}} class=\"b\">",
                "<div style={{a: \"}\"}} className=\"b\">",
            ),
            ("<div className=\"a\">", "<div className=\"a\">"),
            ("</div>", "</div>"),
            ("a < b <", "a < b <"),
            ("<span class=\"x\"", "<span className=\"x\""),
            ("<p class=\"é\">ü<br></p>", "<p className=\"é\">ü<br /></p>"),
        ];
        for (input, expected) in cases {
            assert_eq!(sanitize_html(input), expected, "{input}");
        }
    }
}
