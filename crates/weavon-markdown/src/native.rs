//! The native-only Markdown syntax: GitHub alerts, Obsidian callouts,
//! embeds, block references and tags, and CriticMarkup.
//!
//! Each construct needs its `x_` extension. With no `x_` extension, the
//! reader gives the same output as <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.

use weavon_ast::callout::{Callout, CalloutCollapse, CalloutKind};
use weavon_ast::slicing::EditExt as _;
use weavon_ast::slicing::SliceExt as _;
use weavon_ast::{Attr, Block, Inline, Pandoc, Target, Text};
use weavon_core::shared::{IntoText, text_from};
use weavon_core::{Context, Extension, Extensions, ReaderOptions, Result, default_extensions};

use crate::block::SPACE;

/// The class of an Obsidian embed (`![[target]]`).
pub const EMBED_CLASS: &str = "obsidian-embed";
/// The class of an Obsidian tag (`#tag`).
pub const TAG_CLASS: &str = "tag";
/// The class of the anchor of an Obsidian block identifier (`^id`).
pub const BLOCK_REF_CLASS: &str = "block-ref";

/// The file extensions that make an embed an image.
const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "gif", "svg", "webp", "bmp", "avif"];

/// Returns the extensions of the Obsidian dialect of Markdown.
///
/// The set is the default set of `markdown`, with `wikilinks_title_after_pipe`,
/// `autolink_bare_uris` and `mark` (Obsidian `==highlight==`), and the
/// native extensions `x_callouts`, `x_alerts`, `x_embeds`, `x_block_refs` and
/// `x_tags`. As in Obsidian, a block quote can start directly after a
/// paragraph line (no `blank_before_blockquote`), so `> > Nested` in a
/// callout is a nested quote.
pub fn obsidian_extensions() -> Extensions {
    let mut extensions = default_extensions("markdown");
    for extension in [
        Extension::WikilinksTitleAfterPipe,
        Extension::TexMathDollars,
        Extension::YamlMetadataBlock,
        Extension::TaskLists,
        Extension::PipeTables,
        Extension::Strikeout,
        Extension::Footnotes,
        Extension::FencedCodeBlocks,
        Extension::BacktickCodeBlocks,
        Extension::FencedCodeAttributes,
        Extension::AutolinkBareUris,
        Extension::SpaceInAtxHeader,
        Extension::Mark,
        Extension::XCallouts,
        Extension::XAlerts,
        Extension::XEmbeds,
        Extension::XBlockRefs,
        Extension::XTags,
    ] {
        extensions.enable(extension);
    }
    extensions.disable(Extension::BlankBeforeBlockquote);
    extensions
}

/// Reads Obsidian Markdown text into a document.
///
/// The function replaces the extensions of `options` with
/// [`obsidian_extensions`], and removes the Obsidian comments (`%%text%%`).
/// `source_name` is the name for messages.
pub fn read_obsidian(
    text: &str,
    source_name: &str,
    options: &ReaderOptions,
    context: &mut Context,
) -> Result<Pandoc> {
    let mut options = options.clone();
    options.extensions = obsidian_extensions();
    crate::read_markdown(&strip_comments(text), source_name, &options, context)
}

/// Removes each Obsidian comment: the text from `%%` to the next `%%`, also
/// over many lines. The line ends of a comment stay, so the line numbers of
/// the messages do not change. Fenced code and code spans keep their text.
/// A `%%` with no closing `%%` stays text.
pub(crate) fn strip_comments(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains("%%") {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    // The fence character and length of the open code block.
    let mut fence: Option<(char, usize)> = None;
    let mut in_comment = false;
    // The source offset of the open comment and the length of `out` there.
    let mut opened = (0, 0);
    let mut line_start = 0;
    for line in text.split_inclusive('\n') {
        let offset = line_start;
        line_start += line.len();
        let trimmed = line.trim_start_matches(' ');
        let marker = trimmed.chars().next().filter(|ch| matches!(ch, '`' | '~'));
        let run = marker.map_or(0, |ch| trimmed.chars().take_while(|c| *c == ch).count());
        if !in_comment && line.len() - trimmed.len() <= 3 && run >= 3 {
            match fence {
                None => fence = marker.map(|ch| (ch, run)),
                Some((ch, length)) if marker == Some(ch) && run >= length => fence = None,
                Some(_) => {}
            }
            out.push_str(line);
            continue;
        }
        if fence.is_some() {
            out.push_str(line);
            continue;
        }
        let mut rest = line;
        while !rest.is_empty() {
            if in_comment {
                match rest.find("%%") {
                    Some(end) => {
                        rest = rest.at(end + 2..);
                        in_comment = false;
                    }
                    None => {
                        out.extend(rest.chars().filter(|ch| *ch == '\n'));
                        rest = "";
                    }
                }
                continue;
            }
            let next_code = rest.find('`');
            let next_comment = rest.find("%%");
            match (next_code, next_comment) {
                (Some(code), Some(comment)) if comment < code => {
                    out.push_str(rest.at(..comment));
                    opened = (offset + line.len() - rest.len() + comment, out.len());
                    rest = rest.at(comment + 2..);
                    in_comment = true;
                }
                (Some(code), _) => {
                    // A code span keeps its text up to its closing backticks.
                    let end = code + code_span_len(rest.at(code..));
                    out.push_str(rest.at(..end));
                    rest = rest.at(end..);
                }
                (None, Some(comment)) => {
                    out.push_str(rest.at(..comment));
                    opened = (offset + line.len() - rest.len() + comment, out.len());
                    rest = rest.at(comment + 2..);
                    in_comment = true;
                }
                (None, None) => {
                    out.push_str(rest);
                    rest = "";
                }
            }
        }
    }
    if in_comment {
        // No closing `%%`: the text from the open `%%` stays as it is.
        let (source, written) = opened;
        out.truncate_at(written);
        out.push_str(text.at(source..));
    }
    std::borrow::Cow::Owned(out)
}

/// Returns the length of the code span at the start of `text`, which starts
/// with a run of backticks: up to the end of the next run of the same
/// length, else only the opening run.
fn code_span_len(text: &str) -> usize {
    let ticks = text.len() - text.trim_start_matches('`').len();
    let mut index = ticks;
    while let Some(offset) = text.at(index..).find('`') {
        let start = index + offset;
        let run = text.at(start..).len() - text.at(start..).trim_start_matches('`').len();
        if run == ticks {
            return start + run;
        }
        index = start + run;
    }
    ticks
}

/// Reads the first line of a block quote as a callout header, for example
/// `[!tip]- Title`. The body of the result is empty.
///
/// With `obsidian` (`x_callouts`), each kind, a fold marker and a title can
/// follow. Without it (`x_alerts` only), the line must be one of the five
/// GitHub alerts and nothing more. Letter case has no effect.
pub(crate) fn callout_header(line: &str, obsidian: bool) -> Option<Callout> {
    let rest = line.trim_matches(SPACE).strip_prefix("[!")?;
    let end = rest.find(']')?;
    let name = rest.get(..end)?;
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
    {
        return None;
    }
    let after = rest.get(end + 1..)?;
    let kind = CalloutKind::parse(name);
    if !obsidian {
        let alert = matches!(
            kind,
            CalloutKind::Note
                | CalloutKind::Tip
                | CalloutKind::Important
                | CalloutKind::Warning
                | CalloutKind::Caution
        ) && name.eq_ignore_ascii_case(kind.as_str());
        return (alert && after.is_empty()).then(|| Callout::new(kind, Vec::new()));
    }
    let (collapse, title) = match after.strip_prefix('+') {
        Some(title) => (CalloutCollapse::Open, title),
        None => match after.strip_prefix('-') {
            Some(title) => (CalloutCollapse::Closed, title),
            None => (CalloutCollapse::None, after),
        },
    };
    if !title.is_empty() && !title.starts_with(char::is_whitespace) {
        return None;
    }
    let title = title.trim_matches(SPACE);
    let mut callout = Callout::new(kind, Vec::new());
    callout.collapse = collapse;
    callout.title = (!title.is_empty()).then(|| text_from(title));
    Some(callout)
}

/// The parts of the text inside `![[` and `]]`.
pub(crate) struct Embed {
    pub target: Text,
    pub heading: Option<Text>,
    pub block_ref: Option<Text>,
    pub alias: Option<Text>,
}

impl Embed {
    /// Splits `target#heading|alias` or `target#^block|alias`. Returns
    /// `None` when the text is empty.
    pub(crate) fn parse(inner: &str) -> Option<Self> {
        let (link, alias) = match inner.split_once('|') {
            Some((link, alias)) => (link, Some(alias.trim_matches(SPACE))),
            None => (inner, None),
        };
        let link = link.trim_matches(SPACE);
        if link.is_empty() {
            return None;
        }
        let (target, anchor) = match link.split_once('#') {
            Some((target, anchor)) => (target.trim_matches(SPACE), Some(anchor)),
            None => (link, None),
        };
        let (heading, block_ref) = match anchor.map(|a| a.trim_matches(SPACE)) {
            Some(anchor) => match anchor.strip_prefix('^') {
                Some(id) => (None, Some(id)),
                None => (Some(anchor), None),
            },
            None => (None, None),
        };
        let owned = |s: Option<&str>| s.filter(|s| !s.is_empty()).map(Text::new);
        Some(Embed {
            target: text_from(target),
            heading: owned(heading),
            block_ref: owned(block_ref),
            alias: owned(alias),
        })
    }

    /// Tells whether the target is an image file.
    pub(crate) fn is_image(&self) -> bool {
        self.target.rsplit_once('.').is_some_and(|(_, extension)| {
            IMAGE_EXTENSIONS
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
    }

    /// Returns the width and the optional height of an alias such as `300`
    /// or `300x200`.
    pub(crate) fn size(&self) -> Option<(&str, Option<&str>)> {
        let alias = self.alias.as_deref()?;
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        match alias.split_once('x') {
            Some((width, height)) if digits(width) && digits(height) => Some((width, Some(height))),
            None if digits(alias) => Some((alias, None)),
            _ => None,
        }
    }

    /// Makes the inline of the embed. `label` is the parsed alias (or the
    /// parsed target for a note).
    pub(crate) fn into_inline(self, label: Vec<Inline>) -> Inline {
        if self.is_image() {
            let mut attributes = Vec::new();
            let alt = match self.size() {
                Some((width, height)) => {
                    attributes.push(("width".into_text(), text_from(width)));
                    if let Some(height) = height {
                        attributes.push(("height".into_text(), text_from(height)));
                    }
                    Vec::new()
                }
                None => label,
            };
            let attr = Attr::new("", vec![EMBED_CLASS.into_text()], attributes);
            return Inline::image(attr, alt, Target::new(self.target, ""));
        }
        let mut attributes = vec![("data-target".into_text(), self.target)];
        if let Some(heading) = self.heading {
            attributes.push(("data-heading".into_text(), heading));
        }
        if let Some(block_ref) = self.block_ref {
            attributes.push(("data-block-ref".into_text(), block_ref));
        }
        if let Some(alias) = self.alias {
            attributes.push(("data-alias".into_text(), alias));
        }
        Inline::span(
            Attr::new("", vec![EMBED_CLASS.into_text()], attributes),
            label,
        )
    }
}

/// Tells whether `name` (the text after `#`) is a tag name: it holds a
/// letter, and it is not a hexadecimal color such as `ff00aa`. A color has
/// 3, 4, 6 or 8 hexadecimal digits with at least one decimal digit, so that
/// words such as `#bad` stay tags.
pub(crate) fn is_tag_name(name: &str) -> bool {
    let color = matches!(name.len(), 3 | 4 | 6 | 8)
        && name.bytes().all(|b| b.is_ascii_hexdigit())
        && name.bytes().any(|b| b.is_ascii_digit());
    name.chars().any(char::is_alphabetic) && !color
}

/// Tells whether `c` can be in a tag name.
pub(crate) fn is_tag_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '/')
}

/// Makes the span of the tag `#name`.
pub(crate) fn tag_span(name: Text) -> Inline {
    let mut text = Text::with_capacity(1 + name.len());
    text.push('#');
    text.push_str(&name);
    Inline::span(
        Attr::new(
            "",
            vec![TAG_CLASS.into_text()],
            vec![("data-tag".into_text(), name)],
        ),
        vec![Inline::Str(text)],
    )
}

/// Makes a CriticMarkup span with one class.
pub(crate) fn critic_span(class: &str, content: Vec<Inline>) -> Inline {
    Inline::span(Attr::new("", vec![class.into_text()], vec![]), content)
}

/// Replaces a trailing ` ^block-id` of each paragraph and plain block of
/// the document with an empty anchor span (`x_block_refs`). A block that
/// holds only `^block-id` becomes an anchor too.
pub(crate) fn anchor_block_refs(doc: &mut Pandoc) {
    weavon_ast::walk::walk_blocks_mut(doc, |block| {
        if let Block::Para(inlines) | Block::Plain(inlines) = block {
            anchor_trailing_ref(inlines);
        }
    });
}

fn anchor_trailing_ref(inlines: &mut Vec<Inline>) {
    let Some(Inline::Str(last)) = inlines.last() else {
        return;
    };
    let Some(id) = last.strip_prefix('^') else {
        return;
    };
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return;
    }
    let before = inlines.len() - 1;
    let spaced = before
        .checked_sub(1)
        .and_then(|k| inlines.get(k))
        .is_some_and(|x| matches!(x, Inline::Space | Inline::SoftBreak));
    if before != 0 && !spaced {
        return;
    }
    let anchor = Inline::span(
        Attr::new(id, vec![BLOCK_REF_CLASS.into_text()], vec![]),
        Vec::new(),
    );
    inlines.truncate(before.saturating_sub(1));
    inlines.push(anchor);
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn headers_of_callouts_and_alerts() {
        let tip = callout_header("[!tip]+ Helpful Title ", true).unwrap();
        assert_eq!(tip.kind, CalloutKind::Tip);
        assert_eq!(tip.collapse, CalloutCollapse::Open);
        assert_eq!(tip.title.as_deref(), Some("Helpful Title"));
        let faq = callout_header("[!FAQ]-", true).unwrap();
        assert_eq!(faq.kind, CalloutKind::Question);
        assert_eq!(faq.collapse, CalloutCollapse::Closed);
        assert_eq!(faq.title, None);
        assert!(callout_header("[!tip]x", true).is_none());
        assert!(callout_header("[!]", true).is_none());
        assert!(callout_header("[!a b]", true).is_none());
        assert!(callout_header("[!note] ", false).is_some());
        assert!(callout_header("[!Warning]", false).is_some());
        assert!(callout_header("[!note] Title", false).is_none());
        assert!(callout_header("[!note]+", false).is_none());
        assert!(callout_header("[!hint]", false).is_none());
        assert!(callout_header("[!info]", false).is_none());
    }

    #[test]
    fn tag_names_need_a_letter_and_no_color() {
        for name in ["tag", "foo/bar-baz", "bad", "cafe", "fff", "1st", "über"] {
            assert!(is_tag_name(name), "{name}");
        }
        for name in ["123", "ff00aa", "f0f", "-", "/", "12-3"] {
            assert!(!is_tag_name(name), "{name}");
        }
    }

    #[test]
    fn embed_parts() {
        let embed = Embed::parse("Note#^abc|Alias").unwrap();
        assert_eq!(embed.target, "Note");
        assert_eq!(embed.block_ref.as_deref(), Some("abc"));
        assert_eq!(embed.heading, None);
        assert_eq!(embed.alias.as_deref(), Some("Alias"));
        assert!(Embed::parse(" ").is_none());
        let image = Embed::parse("a.PNG|300x200").unwrap();
        assert!(image.is_image());
        assert_eq!(image.size(), Some(("300", Some("200"))));
        assert_eq!(Embed::parse("a.png|x2").unwrap().size(), None);
    }
}
