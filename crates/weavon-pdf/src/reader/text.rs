//! Text helpers: PDF text strings, the joining of text runs into inlines
//! and the inline clean-up.

use weavon_ast::slicing::EditExt as _;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Attr, Inline};
use weavon_core::shared::IntoText;

use super::content::TextRun;
use super::encoding::pdf_doc;

/// Decodes a PDF text string: UTF-16BE or UTF-8 with a byte order mark,
/// or `PDFDocEncoding`.
pub(crate) fn text_string(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let units = rest
            .chunks(2)
            .map(|pair| u16::from_be_bytes([pair.copy_at(0), *pair.get(1).unwrap_or(&0)]));
        return char::decode_utf16(units)
            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect();
    }
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    bytes
        .iter()
        .map(|&byte| pdf_doc(byte).unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

/// Splits text into `Str` and `Space` inlines.
pub(crate) fn words(text: &str) -> Vec<Inline> {
    let mut out = Vec::new();
    let mut word = weavon_ast::Text::default();
    for c in text.chars() {
        if c.is_whitespace() {
            if !word.is_empty() {
                out.push(Inline::Str(std::mem::take(&mut word)));
            }
            if !matches!(out.last(), Some(Inline::Space) | None) {
                out.push(Inline::Space);
            }
        } else {
            word.push(c);
        }
    }
    if !word.is_empty() {
        out.push(Inline::Str(word));
    }
    if matches!(out.last(), Some(Inline::Space)) {
        out.pop();
    }
    out
}

/// What goes between two runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Separator {
    None,
    Space,
    /// The first run ends with a hyphen at a line end: remove the hyphen.
    Dehyphen,
}

/// Returns `true` when two runs are on the same line.
pub(crate) fn same_line(first: &TextRun, second: &TextRun) -> bool {
    let size = first.font_size.max(second.font_size).max(0.1);
    (first.y - second.y).abs() <= 0.4 * size
}

/// Returns the separator between two runs in reading order. A horizontal
/// gap above 0.18 of the font size is a space. A line change is a space,
/// or the removal of a hyphen that splits a word.
pub(crate) fn separator(first: &TextRun, second: &TextRun) -> Separator {
    let boundary_space =
        first.text.ends_with(char::is_whitespace) || second.text.starts_with(char::is_whitespace);
    if same_line(first, second) {
        let size = first.font_size.max(second.font_size).max(0.1);
        let gap = second.x - first.end_x;
        let rtl_gap = if second.end_x <= first.x + 0.01 {
            first.x - second.end_x
        } else {
            0.0
        };
        if !boundary_space
            && (gap > 0.18 * size || rtl_gap > 0.18 * size || second.x + size < first.x)
        {
            return Separator::Space;
        }
        return Separator::None;
    }
    if boundary_space {
        return Separator::None;
    }
    let mut tail = first.text.chars().rev();
    match tail.next() {
        Some('\u{00AD}')
            if tail.next().is_some_and(char::is_alphabetic)
                && second.text.chars().next().is_some_and(char::is_lowercase) =>
        {
            return Separator::Dehyphen;
        }
        Some('-')
            if tail.next().is_some_and(char::is_alphabetic)
                && second.text.chars().next().is_some_and(char::is_lowercase) =>
        {
            if should_preserve_compound_hyphen(&first.text, &second.text) {
                return Separator::None;
            }
            return Separator::Dehyphen;
        }
        _ => {}
    }
    Separator::Space
}

fn should_preserve_compound_hyphen(first: &str, second: &str) -> bool {
    let prefix_token = first.split_whitespace().last().unwrap_or("");
    let stem = prefix_token.strip_suffix('-').unwrap_or("");
    if stem.is_empty() {
        return false;
    }
    if stem.contains('-') {
        return true;
    }
    let next_word: String = second
        .chars()
        .take_while(|c| c.is_alphabetic())
        .flat_map(char::to_lowercase)
        .collect();
    if next_word.len() < 2 {
        return false;
    }
    if crate::cold_tables::text(crate::cold_tables::INFLECTION_SUFFIXES)
        .split(' ')
        .any(|s| s == next_word.as_str())
    {
        return false;
    }
    let stem_lower: String = stem
        .chars()
        .skip_while(|c| !c.is_alphabetic())
        .flat_map(char::to_lowercase)
        .collect();
    if crate::cold_tables::text(crate::cold_tables::COMPOUND_PAIRS)
        .split(' ')
        .any(|pair| {
            pair.split_once('-')
                .is_some_and(|(p, s)| p == stem_lower && next_word.starts_with(s))
        })
    {
        return true;
    }
    if next_word.len() < 3 {
        return false;
    }
    if stem_lower == "anti" && next_word.starts_with('i') {
        return true;
    }
    if stem_lower == "user" && !weavon_ast::is_name!(next_word.as_str(), "name" | "names" | "land")
    {
        return true;
    }
    crate::cold_tables::text(crate::cold_tables::COMPOUND_PREFIXES)
        .split(' ')
        .any(|p| p == stem_lower.as_str())
}

/// The styles to ignore, for example bold in a heading where each run is
/// bold.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Ignore {
    pub(crate) bold: bool,
    pub(crate) italic: bool,
    pub(crate) monospace: bool,
}

impl Ignore {
    /// Ignores each style that all runs have, so a style of a whole block
    /// does not become inline markup.
    pub(crate) fn uniform(runs: &[&TextRun]) -> Self {
        let nonempty: Vec<&&TextRun> = runs
            .iter()
            .filter(|run| !run.text.trim().is_empty())
            .collect();
        if nonempty.is_empty() {
            return Ignore::default();
        }
        Ignore {
            bold: nonempty.iter().all(|run| run.bold),
            italic: nonempty.iter().all(|run| run.italic),
            monospace: false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Style {
    bold: bool,
    italic: bool,
    monospace: bool,
    superscript: bool,
}

/// Joins runs in reading order into inlines. Bold runs become `Strong`,
/// italic runs `Emph` and monospace runs `Code`.
pub(crate) fn assemble(runs: &[&TextRun], ignore: Ignore) -> Vec<Inline> {
    let tagged: Vec<(&TextRun, bool)> = runs.iter().copied().map(|r| (r, false)).collect();
    assemble_with_scripts(&tagged, ignore)
}

/// Joins runs in reading order into inlines, wrapping superscript runs in
/// `Inline::Superscript` while keeping inline spacing accurate across baseline
/// rises.
pub(crate) fn assemble_with_scripts(runs: &[(&TextRun, bool)], ignore: Ignore) -> Vec<Inline> {
    let mut segments: Vec<(Style, String)> = Vec::new();
    let mut previous: Option<(&TextRun, bool)> = None;
    for &(run, superscript) in runs {
        let style = Style {
            bold: run.bold && !ignore.bold,
            italic: run.italic && !ignore.italic,
            monospace: run.monospace && !ignore.monospace,
            superscript,
        };
        if let Some((prev_run, prev_sup)) = previous
            && let Some((_, text)) = segments.last_mut()
        {
            let sep = script_separator(prev_run, prev_sup, run, superscript);
            match sep {
                Separator::Space => {
                    if prev_sup && !superscript {
                        segments.push((
                            Style {
                                bold: false,
                                italic: false,
                                monospace: false,
                                superscript: false,
                            },
                            " ".to_owned(),
                        ));
                    } else {
                        text.push(' ');
                    }
                }
                Separator::Dehyphen => {
                    text.pop();
                }
                Separator::None => {}
            }
        }
        match segments.last_mut() {
            Some((last, text)) if *last == style => text.push_str(&run.text),
            _ => segments.push((style, run.text.clone())),
        }
        previous = Some((run, superscript));
    }
    let mut out = Vec::new();
    for (style, text) in segments {
        styled(&mut out, style, &text);
    }
    clean(out)
}

fn script_separator(
    first: &TextRun,
    first_sup: bool,
    second: &TextRun,
    second_sup: bool,
) -> Separator {
    if first_sup != second_sup {
        let size = first.font_size.max(second.font_size).max(0.1);
        if (first.y - second.y).abs() <= 0.9 * size {
            let boundary_space = first.text.ends_with(char::is_whitespace)
                || second.text.starts_with(char::is_whitespace);
            if boundary_space {
                return Separator::None;
            }
            let gap = second.x - first.end_x;
            if second_sup {
                return if gap > 0.35 * size || second.x + size < first.x {
                    Separator::Space
                } else {
                    Separator::None
                };
            }
            return if gap > 0.18 * size || second.x + size < first.x {
                Separator::Space
            } else {
                Separator::None
            };
        }
    }
    separator(first, second)
}

/// Adds styled text. Spaces at the ends stay outside the markup.
fn styled(out: &mut Vec<Inline>, style: Style, text: &str) {
    let core = text.trim();
    if core.is_empty() {
        if !text.is_empty() {
            out.push(Inline::Space);
        }
        return;
    }
    if text.starts_with(char::is_whitespace) {
        out.push(Inline::Space);
    }
    if style.monospace {
        let code = Inline::code(Attr::default(), core.into_text());
        if style.superscript {
            out.push(Inline::Superscript(vec![code]));
        } else {
            out.push(code);
        }
    } else {
        let mut inner = words(core);
        if style.italic {
            inner = vec![Inline::Emph(inner)];
        }
        if style.bold {
            inner = vec![Inline::Strong(inner)];
        }
        if style.superscript {
            inner = vec![Inline::Superscript(inner)];
        }
        out.extend(inner);
    }
    if text.ends_with(char::is_whitespace) {
        out.push(Inline::Space);
    }
}

/// Joins adjacent `Str` inlines, removes repeated spaces and removes
/// spaces at the ends.
pub(crate) fn clean(inlines: Vec<Inline>) -> Vec<Inline> {
    let mut out: Vec<Inline> = Vec::with_capacity(inlines.len());
    for inline in inlines {
        match inline {
            Inline::Space => {
                if !matches!(out.last(), None | Some(Inline::Space)) {
                    out.push(Inline::Space);
                }
            }
            Inline::Str(text) if text.is_empty() => {}
            Inline::Str(text) => match out.last_mut() {
                Some(Inline::Str(last)) => last.push_str(&text),
                _ => out.push(Inline::Str(text)),
            },
            other => out.push(other),
        }
    }
    while matches!(out.last(), Some(Inline::Space)) {
        out.pop();
    }
    if matches!(out.first(), Some(Inline::Space)) {
        out.remove_at(0);
    }
    out
}

/// Returns the plain text of inlines.
pub(crate) fn plain(inlines: &[Inline]) -> String {
    let mut out = String::new();
    for inline in inlines {
        match inline {
            Inline::Str(text) => out.push_str(text),
            Inline::Code(b) => {
                let (_, text) = &**b;
                out.push_str(text)
            }
            Inline::Space | Inline::SoftBreak | Inline::LineBreak => out.push(' '),
            Inline::Emph(inner)
            | Inline::Strong(inner)
            | Inline::Underline(inner)
            | Inline::Strikeout(inner)
            | Inline::Superscript(inner)
            | Inline::Subscript(inner)
            | Inline::SmallCaps(inner)
            | Inline::Quoted(_, inner) => out.push_str(&plain(inner)),
            Inline::Span(b) => {
                let (_, inner) = &**b;
                out.push_str(&plain(inner))
            }
            Inline::Link(b) => {
                let (_, inner, _) = &**b;
                out.push_str(&plain(inner))
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(text: &str, x: f64, y: f64, end_x: f64, bold: bool) -> TextRun {
        TextRun {
            text: text.into(),
            x,
            y,
            end_x,
            font_size: 10.0,
            bold,
            italic: false,
            monospace: false,
            mcid: None,
            is_artifact: false,
            rtl_ordered: false,
        }
    }

    #[test]
    fn joins_runs_with_spaces_styles_and_hyphens() {
        let first = run("Hello", 0.0, 100.0, 25.0, false);
        let second = run("bold", 28.0, 100.0, 45.0, true);
        let third = run("inter-", 50.0, 100.0, 80.0, false);
        let fourth = run("national", 0.0, 88.0, 40.0, false);
        let inlines = assemble(&[&first, &second, &third, &fourth], Ignore::default());
        assert_eq!(
            inlines,
            vec![
                Inline::Str("Hello".into()),
                Inline::Space,
                Inline::Strong(vec![Inline::Str("bold".into())]),
                Inline::Space,
                Inline::Str("international".into()),
            ]
        );
    }

    #[test]
    fn decodes_text_strings() {
        assert_eq!(text_string(b"\xFE\xFF\x00A\x03\xB1"), "Aα");
        assert_eq!(text_string(b"\xEF\xBB\xBFcaf\xC3\xA9"), "café");
        assert_eq!(text_string(b"\x93fi\x94"), "\u{FB01}fi\u{FB02}");
    }
}
