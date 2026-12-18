use crate::shared::IntoText;
use std::fmt;

use weavon_ast::Text;

/// How much the program reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum Verbosity {
    /// Errors only. This is the level of `--quiet`.
    Error,
    /// Errors and warnings. This is the default level.
    #[default]
    Warning,
    /// Errors, warnings and information. This is the level of `--verbose`.
    Info,
}

impl Verbosity {
    /// Returns the label that Pandoc prints before a message, for example `WARNING`.
    pub fn label(self) -> &'static str {
        match self {
            Verbosity::Error => "ERROR",
            Verbosity::Warning => "WARNING",
            Verbosity::Info => "INFO",
        }
    }
}

/// A position in an input source.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct SourcePos {
    /// The source name. An empty string means standard input.
    pub source: Text,
    /// The 1-based line.
    pub line: u32,
    /// The 1-based column.
    pub column: u32,
}

impl SourcePos {
    /// Makes a position.
    pub fn new(source: impl Into<Text>, line: u32, column: u32) -> Self {
        SourcePos {
            source: source.into(),
            line,
            column,
        }
    }
}

impl fmt::Display for SourcePos {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.source.is_empty() {
            write!(f, "{} ", self.source)?;
        }
        write!(f, "line {} column {}", self.line, self.column)
    }
}

/// A message that a reader, a writer or the application reports.
///
/// Each variant matches one Pandoc log message type. [`LogMessage::text`]
/// gives the text that Pandoc prints after the `[WARNING]` or `[INFO]` label.
///
/// `DuplicateLinkReference` is verified against <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->. Verify each other
/// text against the oracle when a workstream first reports it, and send a
/// difference to the coordinator.
#[derive(Debug, PartialEq, Eq)]
#[allow(
    missing_docs,
    reason = "each variant has the name of the Pandoc log message type that the doc comment above names"
)]
pub enum LogMessage {
    SkippedContent(Text, SourcePos),
    IgnoredElement(Text),
    DuplicateLinkReference(Text, SourcePos),
    DuplicateNoteReference(Text, SourcePos),
    NoteDefinedButNotUsed(Text, SourcePos),
    DuplicateIdentifier(Text, SourcePos),
    ReferenceNotFound(Text, SourcePos),
    CircularReference(Text, SourcePos),
    UndefinedToggle(Text, SourcePos),
    ParsingUnescaped(Text, SourcePos),
    CouldNotLoadIncludeFile(Text, SourcePos),
    CouldNotParseIncludeFile(Text, SourcePos),
    MacroAlreadyDefined(Text, SourcePos),
    /// The text is the Haskell `show` form of the inline.
    InlineNotRendered(Text),
    /// The text is the Haskell `show` form of the block.
    BlockNotRendered(Text),
    DocxParserWarning(Text),
    PowerpointTemplateWarning(Text),
    IgnoredIoError(Text),
    CouldNotFetchResource(Text, Text),
    CouldNotDetermineImageSize(Text, Text),
    CouldNotConvertImage(Text, Text),
    CouldNotDetermineMimeType(Text),
    CouldNotConvertTexMath(Text, Text),
    CouldNotParseCss(Text),
    Fetching(Text),
    Extracting(Text),
    LoadedResource(Text, Text),
    ScriptingInfo(Text, Option<SourcePos>),
    ScriptingWarning(Text, Option<SourcePos>),
    NoTitleElement(Text),
    NoLangSpecified,
    InvalidLang(Text),
    CouldNotHighlight(Text),
    MissingCharacter(Text),
    Deprecated(Text, Text),
    NoTranslation(Text),
    CouldNotLoadTranslations(Text, Text),
    UnusualConversion(Text),
    UnexpectedXmlElement(Text, Text),
    UnknownOrgExportOption(Text),
    CouldNotDeduceFormat(Vec<Text>, Text),
    RunningFilter(Text),
    FilterCompleted(Text, u64),
    CiteprocWarning(Text),
    AtxHeadingInLhs(i64, Text),
    EnvironmentVariableUndefined(Text),
    DuplicateAttribute(Text, Text),
    NotUtf8Encoded(Text),
    MakePdfInfo(Text, Text),
    MakePdfWarning(Text),
    UnclosedDiv(SourcePos, SourcePos),
    UnsupportedCodePage(i64),
    YamlWarning(SourcePos, Text),
}

impl Clone for LogMessage {
    #[inline(never)]
    fn clone(&self) -> Self {
        use LogMessage::*;
        match self {
            SkippedContent(a, b) => SkippedContent(a.clone(), b.clone()),
            IgnoredElement(a) => IgnoredElement(a.clone()),
            DuplicateLinkReference(a, b) => DuplicateLinkReference(a.clone(), b.clone()),
            DuplicateNoteReference(a, b) => DuplicateNoteReference(a.clone(), b.clone()),
            NoteDefinedButNotUsed(a, b) => NoteDefinedButNotUsed(a.clone(), b.clone()),
            DuplicateIdentifier(a, b) => DuplicateIdentifier(a.clone(), b.clone()),
            ReferenceNotFound(a, b) => ReferenceNotFound(a.clone(), b.clone()),
            CircularReference(a, b) => CircularReference(a.clone(), b.clone()),
            UndefinedToggle(a, b) => UndefinedToggle(a.clone(), b.clone()),
            ParsingUnescaped(a, b) => ParsingUnescaped(a.clone(), b.clone()),
            CouldNotLoadIncludeFile(a, b) => CouldNotLoadIncludeFile(a.clone(), b.clone()),
            CouldNotParseIncludeFile(a, b) => CouldNotParseIncludeFile(a.clone(), b.clone()),
            MacroAlreadyDefined(a, b) => MacroAlreadyDefined(a.clone(), b.clone()),
            InlineNotRendered(a) => InlineNotRendered(a.clone()),
            BlockNotRendered(a) => BlockNotRendered(a.clone()),
            DocxParserWarning(a) => DocxParserWarning(a.clone()),
            PowerpointTemplateWarning(a) => PowerpointTemplateWarning(a.clone()),
            IgnoredIoError(a) => IgnoredIoError(a.clone()),
            CouldNotFetchResource(a, b) => CouldNotFetchResource(a.clone(), b.clone()),
            CouldNotDetermineImageSize(a, b) => CouldNotDetermineImageSize(a.clone(), b.clone()),
            CouldNotConvertImage(a, b) => CouldNotConvertImage(a.clone(), b.clone()),
            CouldNotDetermineMimeType(a) => CouldNotDetermineMimeType(a.clone()),
            CouldNotConvertTexMath(a, b) => CouldNotConvertTexMath(a.clone(), b.clone()),
            CouldNotParseCss(a) => CouldNotParseCss(a.clone()),
            Fetching(a) => Fetching(a.clone()),
            Extracting(a) => Extracting(a.clone()),
            LoadedResource(a, b) => LoadedResource(a.clone(), b.clone()),
            ScriptingInfo(a, b) => ScriptingInfo(a.clone(), b.clone()),
            ScriptingWarning(a, b) => ScriptingWarning(a.clone(), b.clone()),
            NoTitleElement(a) => NoTitleElement(a.clone()),
            NoLangSpecified => NoLangSpecified,
            InvalidLang(a) => InvalidLang(a.clone()),
            CouldNotHighlight(a) => CouldNotHighlight(a.clone()),
            MissingCharacter(a) => MissingCharacter(a.clone()),
            Deprecated(a, b) => Deprecated(a.clone(), b.clone()),
            NoTranslation(a) => NoTranslation(a.clone()),
            CouldNotLoadTranslations(a, b) => CouldNotLoadTranslations(a.clone(), b.clone()),
            UnusualConversion(a) => UnusualConversion(a.clone()),
            UnexpectedXmlElement(a, b) => UnexpectedXmlElement(a.clone(), b.clone()),
            UnknownOrgExportOption(a) => UnknownOrgExportOption(a.clone()),
            CouldNotDeduceFormat(a, b) => CouldNotDeduceFormat(a.clone(), b.clone()),
            RunningFilter(a) => RunningFilter(a.clone()),
            FilterCompleted(a, b) => FilterCompleted(a.clone(), *b),
            CiteprocWarning(a) => CiteprocWarning(a.clone()),
            AtxHeadingInLhs(a, b) => AtxHeadingInLhs(*a, b.clone()),
            EnvironmentVariableUndefined(a) => EnvironmentVariableUndefined(a.clone()),
            DuplicateAttribute(a, b) => DuplicateAttribute(a.clone(), b.clone()),
            NotUtf8Encoded(a) => NotUtf8Encoded(a.clone()),
            MakePdfInfo(a, b) => MakePdfInfo(a.clone(), b.clone()),
            MakePdfWarning(a) => MakePdfWarning(a.clone()),
            UnclosedDiv(a, b) => UnclosedDiv(a.clone(), b.clone()),
            UnsupportedCodePage(a) => UnsupportedCodePage(*a),
            YamlWarning(a, b) => YamlWarning(a.clone(), b.clone()),
        }
    }
}

impl LogMessage {
    /// The warning for an image `source` whose file `name` is on no folder of
    /// the resource path. `name` is the decoded name that the writer looked
    /// for, shown in the Haskell form, as in
    /// `PandocResourceNotFound "\25130 a.png"`.
    pub fn resource_not_found(source: &str, name: &str) -> Self {
        let mut detail = String::from("PandocResourceNotFound ");
        detail.push_str(&crate::shared::show_string(name));
        LogMessage::CouldNotFetchResource(source.into_text(), detail.into_text())
    }

    /// The warning for a resource `source` whose fetch failed with a Pandoc
    /// HTTP error (including `InvalidUrlException` for unsupported schemes).
    pub fn http_error(source: &str, url: &str, message: &str) -> Self {
        let mut detail = String::from("PandocHttpError ");
        detail.push_str(&crate::shared::show_string(url));
        detail.push(' ');
        detail.push_str(&crate::shared::show_string(message));
        LogMessage::CouldNotFetchResource(source.into_text(), detail.into_text())
    }

    /// Returns the level of the message.
    pub fn level(&self) -> Verbosity {
        use LogMessage::*;
        match self {
            SkippedContent(..)
            | IgnoredElement(..)
            | ParsingUnescaped(..)
            | InlineNotRendered(..)
            | BlockNotRendered(..)
            | Fetching(..)
            | Extracting(..)
            | LoadedResource(..)
            | ScriptingInfo(..)
            | NoTitleElement(..)
            | NoLangSpecified
            | UnusualConversion(..)
            | UnexpectedXmlElement(..)
            | RunningFilter(..)
            | FilterCompleted(..)
            | MakePdfInfo(..) => Verbosity::Info,
            _ => Verbosity::Warning,
        }
    }

    /// Returns the message text without the level label.
    pub fn text(&self) -> Text {
        use LogMessage::*;
        #[inline(never)]
        fn cat(parts: &[&str]) -> Text {
            let mut out = String::with_capacity(parts.iter().map(|s| s.len()).sum());
            for p in parts {
                out.push_str(p);
            }
            crate::shared::text_owned(out)
        }
        #[inline(never)]
        fn at_pos(prefix: &str, mid: &str, suffix: &str, pos: &SourcePos) -> Text {
            let pos_s = pos.to_string();
            cat(&[prefix, mid, suffix, &pos_s])
        }
        #[inline(never)]
        fn opt_detail(prefix: &str, item: &str, sep: &str, detail: &str) -> Text {
            if detail.is_empty() {
                cat(&[prefix, item])
            } else {
                cat(&[prefix, item, sep, detail])
            }
        }
        match self {
            SkippedContent(content, pos) => at_pos("Skipped '", content, "' at ", pos),
            IgnoredElement(element) => cat(&["Ignored element ", element]),
            DuplicateLinkReference(key, pos) => {
                at_pos("Duplicate link reference '", key, "' at ", pos)
            }
            DuplicateNoteReference(key, pos) => {
                at_pos("Duplicate note reference '", key, "' at ", pos)
            }
            NoteDefinedButNotUsed(key, pos) => {
                let pos_s = pos.to_string();
                cat(&[
                    "Note with key '",
                    key,
                    "' defined at ",
                    &pos_s,
                    " but not used.",
                ])
            }
            DuplicateIdentifier(id, pos) => at_pos("Duplicate identifier '", id, "' at ", pos),
            ReferenceNotFound(key, pos) => at_pos("Reference not found for '", key, "' at ", pos),
            CircularReference(key, pos) => at_pos("Circular reference '", key, "' at ", pos),
            UndefinedToggle(name, pos) => at_pos("Undefined toggle '", name, "' at ", pos),
            ParsingUnescaped(text, pos) => at_pos("Parsing unescaped '", text, "' at ", pos),
            CouldNotLoadIncludeFile(file, pos) => {
                at_pos("Could not load include file ", file, " at ", pos)
            }
            CouldNotParseIncludeFile(file, pos) => {
                at_pos("Parsing include file ", file, " failed at ", pos)
            }
            MacroAlreadyDefined(name, pos) => {
                at_pos("Macro '", name, "' already defined, ignoring at ", pos)
            }
            InlineNotRendered(shown) | BlockNotRendered(shown) => cat(&["Not rendering ", shown]),
            DocxParserWarning(detail) => cat(&["Docx parser warning: ", detail]),
            PowerpointTemplateWarning(detail) => cat(&["Powerpoint template warning: ", detail]),
            IgnoredIoError(detail) => cat(&["IO Error (ignored): ", detail]),
            CouldNotFetchResource(resource, detail) => {
                opt_detail("Could not fetch resource ", resource, ": ", detail)
            }
            CouldNotDetermineImageSize(image, detail) => {
                opt_detail("Could not determine image size for ", image, ": ", detail)
            }
            CouldNotConvertImage(image, detail) => {
                opt_detail("Could not convert image ", image, ": ", detail)
            }
            CouldNotDetermineMimeType(file) => cat(&["Could not determine mime type for ", file]),
            CouldNotConvertTexMath(math, detail) => {
                if detail.is_empty() {
                    cat(&["Could not convert TeX math ", math, ", rendering as TeX"])
                } else {
                    cat(&[
                        "Could not convert TeX math ",
                        math,
                        ", rendering as TeX:\n",
                        detail,
                    ])
                }
            }
            CouldNotParseCss(detail) => cat(&["Could not parse CSS:\n", detail]),
            Fetching(resource) => cat(&["Fetching ", resource, "..."]),
            Extracting(file) => cat(&["Extracting ", file, "..."]),
            LoadedResource(original, found) => cat(&["Loaded ", original, " from ", found]),
            ScriptingInfo(detail, pos) | ScriptingWarning(detail, pos) => {
                let label = if matches!(self, ScriptingInfo(..)) {
                    "Scripting info"
                } else {
                    "Scripting warning"
                };
                match pos {
                    Some(pos) => {
                        let pos_s = pos.to_string();
                        cat(&[label, " at ", &pos_s, ": ", detail])
                    }
                    None => cat(&[label, ": ", detail]),
                }
            }
            NoTitleElement(fallback) => cat(&[
                "This document format requires a nonempty <title> element.\nDefaulting to '",
                fallback,
                "' as the title.\nTo specify a title, use --variable pagetitle=\"...\".",
            ]),
            NoLangSpecified => crate::shared::text_from(
                "No value for 'lang' was specified in the metadata.\n\
                 It is recommended that lang be specified for this format.",
            ),
            InvalidLang(lang) => cat(&[
                "Invalid 'lang' value '",
                lang,
                "'.\nUse an IETF language tag like 'en-US'.",
            ]),
            CouldNotHighlight(detail) => cat(&["Could not highlight code block:\n", detail]),
            MissingCharacter(detail) => cat(&["Missing character: ", detail]),
            Deprecated(thing, detail) => opt_detail("Deprecated: ", thing, ". ", detail),
            NoTranslation(term) => cat(&["The term ", term, " has no translation defined."]),
            CouldNotLoadTranslations(lang, detail) => {
                opt_detail("Could not load translations for ", lang, "\n", detail)
            }
            UnusualConversion(detail) => cat(&["Unusual conversion: ", detail]),
            UnexpectedXmlElement(element, parent) => {
                cat(&["Unexpected XML element ", element, " in ", parent])
            }
            UnknownOrgExportOption(option) => {
                cat(&["Ignoring unknown Org export option: ", option])
            }
            CouldNotDeduceFormat(extensions, format) => {
                let joined = extensions.join(" or ");
                cat(&[
                    "Could not deduce format from file extension ",
                    &joined,
                    "\nDefaulting to ",
                    format,
                ])
            }
            RunningFilter(filter) => cat(&["Running filter ", filter]),
            FilterCompleted(filter, milliseconds) => {
                let ms = milliseconds.to_string();
                cat(&["Completed filter ", filter, " in ", &ms, " ms"])
            }
            CiteprocWarning(detail) => cat(&["Citeproc: ", detail]),
            AtxHeadingInLhs(level, contents) => cat(&[
                "Rendering heading '",
                contents,
                "' as a paragraph.\nATX headings cannot be used in literate Haskell, because '#' is not\nallowed in column 1.",
                if *level < 3 {
                    " Consider using --markdown-headings=setext."
                } else {
                    ""
                },
            ]),
            EnvironmentVariableUndefined(name) => cat(&[
                "Undefined environment variable ",
                name,
                " in defaults file.",
            ]),
            DuplicateAttribute(name, value) => {
                crate::shared::text_owned(format!("Ignoring duplicate attribute {name}={value:?}."))
            }
            NotUtf8Encoded(source) => {
                cat(&[source, " is not UTF-8 encoded: falling back to latin1."])
            }
            MakePdfInfo(head, detail) => {
                if detail.is_empty() {
                    head.clone()
                } else {
                    cat(&[head, "\n", detail])
                }
            }
            MakePdfWarning(detail) => detail.clone(),
            UnclosedDiv(open, close) => {
                let o = open.to_string();
                let c = close.to_string();
                cat(&["Div at ", &o, " unclosed at ", &c, ", closing implicitly."])
            }
            UnsupportedCodePage(page) => {
                let p = page.to_string();
                cat(&[
                    "Unsupported code page ",
                    &p,
                    ". Text will likely be garbled.",
                ])
            }
            YamlWarning(pos, detail) => {
                let pos_s = pos.to_string();
                cat(&["YAML warning (", &pos_s, "): ", detail])
            }
        }
    }

    /// Returns the lines that Pandoc prints to standard error for the message.
    ///
    /// The first line starts with the level label. Each later line of the
    /// message is indented by two spaces. The result ends with a newline.
    pub fn render(&self) -> Text {
        let text = self.text();
        let mut out = weavon_ast::join_text!("[", self.level().label(), "] ");
        for (index, line) in text.split('\n').enumerate() {
            if index > 0 {
                out.push_str("\n  ");
            }
            out.push_str(line);
        }
        out.push('\n');
        crate::shared::text_owned(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macro_already_defined_matches_pandoc() {
        // Standard error of: printf '\\newcommand{\\a}{x}\\newcommand{\\a}{y}\\a\n' | pandoc -f latex
        let message = LogMessage::MacroAlreadyDefined("\\a".into(), SourcePos::new("", 1, 19));
        assert_eq!(
            message.render(),
            "[WARNING] Macro '\\a' already defined, ignoring at line 1 column 19\n"
        );
    }

    #[test]
    fn duplicate_link_reference_matches_pandoc() {
        // Standard error of: printf '[x]: a\n[x]: b\n' | pandoc -f markdown -t html
        let message = LogMessage::DuplicateLinkReference("[x]".into(), SourcePos::new("", 2, 1));
        assert_eq!(
            message.render(),
            "[WARNING] Duplicate link reference '[x]' at line 2 column 1\n"
        );
        assert_eq!(message.level(), Verbosity::Warning);
    }

    #[test]
    fn a_position_in_a_file_starts_with_the_file_name() {
        assert_eq!(
            SourcePos::new("a.md", 3, 7).to_string(),
            "a.md line 3 column 7"
        );
        assert_eq!(SourcePos::new("", 3, 7).to_string(), "line 3 column 7");
    }

    #[test]
    fn later_lines_are_indented() {
        let message = LogMessage::NoLangSpecified;
        assert_eq!(
            message.render(),
            "[INFO] No value for 'lang' was specified in the metadata.\n  \
             It is recommended that lang be specified for this format.\n"
        );
    }

    #[test]
    fn no_title_element_matches_pandoc() {
        // The `pretty` field of: printf 'hi\n' | pandoc -s -t html --log=/dev/stdout -o /dev/null
        let message = LogMessage::NoTitleElement("-".into());
        assert_eq!(
            message.text(),
            "This document format requires a nonempty <title> element.\n\
             Defaulting to '-' as the title.\n\
             To specify a title, use --variable pagetitle=\"...\"."
        );
        // The `verbosity` field of the same log.
        assert_eq!(message.level(), Verbosity::Info);
    }

    #[test]
    fn levels_are_ordered_from_quiet_to_verbose() {
        assert!(Verbosity::Error < Verbosity::Warning);
        assert!(Verbosity::Warning < Verbosity::Info);
        assert_eq!(Verbosity::default(), Verbosity::Warning);
        assert_eq!(Verbosity::Error.label(), "ERROR");
        assert_eq!(LogMessage::Fetching("x".into()).level(), Verbosity::Info);
    }

    #[test]
    fn a_missing_resource_shows_its_name_in_the_haskell_form() {
        assert_eq!(
            LogMessage::resource_not_found("%E6%88%AA%20a%00.png", "截 a\0.png").text(),
            "Could not fetch resource %E6%88%AA%20a%00.png: PandocResourceNotFound \"\\25130 a\\NUL.png\""
        );
    }

    #[test]
    fn optional_details_are_left_out_when_empty() {
        assert_eq!(
            LogMessage::CouldNotFetchResource("a.png".into(), weavon_ast::Text::default()).text(),
            "Could not fetch resource a.png"
        );
        assert_eq!(
            LogMessage::CouldNotFetchResource("a.png".into(), "gone".into()).text(),
            "Could not fetch resource a.png: gone"
        );
        assert_eq!(
            LogMessage::CouldNotConvertTexMath("x".into(), weavon_ast::Text::default()).text(),
            "Could not convert TeX math x, rendering as TeX"
        );
        assert_eq!(
            LogMessage::Deprecated("a".into(), weavon_ast::Text::default()).text(),
            "Deprecated: a"
        );
        assert_eq!(
            LogMessage::Deprecated("a".into(), "b".into()).text(),
            "Deprecated: a. b"
        );
    }
}
