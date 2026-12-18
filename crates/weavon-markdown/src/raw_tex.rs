//! Markdown restrictions on Beamer overlays in raw TeX commands.

use std::borrow::Cow;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::ucd;
use weavon_core::shared::text_from;
use weavon_latex_reader::RawTex;

fn valid_overlay(body: &str) -> bool {
    if weavon_ast::is_name!(
        body,
        "beamer" | "handout" | "trans" | "article" | "second" | "presentation"
    ) {
        return true;
    }
    let mut has_nonletter = false;
    for c in body.chars() {
        if !ucd::is_letter(c) {
            if !ucd::is_number(c) && !matches!(c, ' ' | '\t' | '+' | '-' | ',' | ':' | '@' | '|') {
                return false;
            }
            has_nonletter = true;
        }
    }
    has_nonletter
}

/// The TeX scanner accepts any single-line angle group. Hide invalid openers
/// from the scanner. Each replacement keeps the original byte offsets.
fn overlay_input(text: &str) -> Cow<'_, str> {
    let mut input = Cow::Borrowed(text);
    for (open, _) in text.match_indices('<') {
        let rest = text.at(open + 1..);
        if let Some(close) = rest.find(['<', '>', '\r', '\n'])
            && (rest.as_bytes().copy_at(close) == b'<'
                || (rest.as_bytes()[close] == b'>' && !valid_overlay(rest.at(..close))))
        {
            input.to_mut().replace_range(open..open + 1, "!");
        }
    }
    input
}

fn parse_command(text: &str) -> Option<RawTex> {
    let input = overlay_input(text);
    let mut raw = weavon_latex_reader::raw_tex_inline(&input)?;
    if matches!(input, Cow::Owned(_)) {
        raw.text = text_from(text.get(..raw.len)?);
    }
    Some(raw)
}

fn prefix(text: &str, bytes: usize) -> &str {
    let mut end = bytes.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.at(..end)
}

pub(super) fn inline_command(text: &str) -> Option<RawTex> {
    if !text.strip_prefix('\\')?.starts_with(char::is_alphabetic) {
        return None;
    }
    let short = prefix(text, 64);
    crate::step(short.len());
    let raw = parse_command(short);
    if short.len() == text.len() {
        return raw;
    }
    // A short window can end inside an overlay, even when the scanner
    // accepts the command before it. Look for its closer in the full window.
    let partial_overlay = short
        .rsplit_once('<')
        .is_some_and(|(_, tail)| !tail.contains(['>', '\r', '\n']));
    if !partial_overlay && raw.as_ref().is_some_and(|r| r.len < short.len()) {
        return raw;
    }
    let window = prefix(text, crate::inline::RAW_TEX_WINDOW);
    crate::step(window.len());
    if window.contains('}') || (partial_overlay && window.at(short.len()..).contains('>')) {
        parse_command(window)
    } else {
        raw
    }
}

pub(super) fn block_commands(text: &str) -> Option<(usize, usize)> {
    let input = overlay_input(text);
    let (end, raw) = weavon_latex_reader::raw_tex_block(&input)?;
    Some((end, raw.len()))
}

#[cfg(test)]
mod tests {
    use crate::tests::read_with;

    /// `expected` is the output of the oracle `pandoc -f markdown -t json`.
    #[test]
    fn raw_tex_ends_after_a_command_without_arguments() {
        for (input, expected) in [
            (
                "a \\bar{L} b\n",
                r#"{"pandoc-api-version":[1,23,1,2],"meta":{},"blocks":[{"t":"Para","c":[{"t":"Str","c":"a"},{"t":"Space"},{"t":"RawInline","c":["tex","\\bar"]},{"t":"Str","c":"{L}"},{"t":"Space"},{"t":"Str","c":"b"}]}]}"#,
            ),
            (
                "a \\bar[a]{L} \\bar*{L} \\bar {L} \\bar{}{L} \\bar{\\hat{L}} b\n",
                r#"{"pandoc-api-version":[1,23,1,2],"meta":{},"blocks":[{"t":"Para","c":[{"t":"Str","c":"a"},{"t":"Space"},{"t":"RawInline","c":["tex","\\bar"]},{"t":"Str","c":"[a]{L}"},{"t":"Space"},{"t":"RawInline","c":["tex","\\bar*"]},{"t":"Str","c":"{L}"},{"t":"Space"},{"t":"RawInline","c":["tex","\\bar "]},{"t":"Str","c":"{L}"},{"t":"Space"},{"t":"RawInline","c":["tex","\\bar{}"]},{"t":"Str","c":"{L}"},{"t":"Space"},{"t":"RawInline","c":["tex","\\bar"]},{"t":"Str","c":"{"},{"t":"RawInline","c":["tex","\\hat{L}"]},{"t":"Str","c":"}"},{"t":"Space"},{"t":"Str","c":"b"}]}]}"#,
            ),
            (
                "a \\ss{L} \\l[a]{L} \\LaTeX[a]{L} \\tiny[a]{L} \\footnotemark[1]{L} \\hat{L} b\n",
                r#"{"pandoc-api-version":[1,23,1,2],"meta":{},"blocks":[{"t":"Para","c":[{"t":"Str","c":"a"},{"t":"Space"},{"t":"RawInline","c":["tex","\\ss"]},{"t":"Str","c":"{L}"},{"t":"Space"},{"t":"RawInline","c":["tex","\\l"]},{"t":"Str","c":"[a]{L}"},{"t":"Space"},{"t":"RawInline","c":["tex","\\LaTeX"]},{"t":"Str","c":"[a]{L}"},{"t":"Space"},{"t":"RawInline","c":["tex","\\tiny"]},{"t":"Str","c":"[a]{L}"},{"t":"Space"},{"t":"RawInline","c":["tex","\\footnotemark[1]"]},{"t":"Str","c":"{L}"},{"t":"Space"},{"t":"RawInline","c":["tex","\\hat{L}"]},{"t":"Space"},{"t":"Str","c":"b"}]}]}"#,
            ),
        ] {
            let actual = weavon_ast::json::to_json(&read_with(input, "markdown"));
            assert_eq!(actual, expected, "input: {input:?}");
        }
    }
}
