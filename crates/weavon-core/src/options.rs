//! Reader and writer options.

use crate::shared::text_from;
use std::collections::BTreeSet;
use std::fmt;
use std::sync::Arc;

use weavon_ast::Text;
use weavon_templates::{Context as TemplateContext, Template};

use crate::extensions::Extensions;
use crate::shared::default_abbreviations;

/// What a reader does with tracked changes in a word processor document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TrackChanges {
    /// Accept each change. This is the default.
    #[default]
    AcceptChanges,
    /// Reject each change.
    RejectChanges,
    /// Keep each change as a span with a class.
    AllChanges,
}

/// The cell output of a Jupyter notebook that the reader keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IpynbOutput {
    /// All outputs.
    All,
    /// No output.
    None,
    /// The best output for the target format.
    #[default]
    Best,
}

/// The password of an encrypted input file. `Debug` does not show it.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Password(Vec<u8>);

impl Password {
    /// Returns a password with the bytes of `value`.
    pub fn new(value: impl Into<Vec<u8>>) -> Self {
        Self(value.into())
    }

    /// Returns the bytes of the password.
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Password([REDACTED])")
    }
}

/// The default abbreviations or a shared set of custom abbreviations.
#[derive(Clone, Default)]
pub struct Abbreviations(Option<Arc<BTreeSet<Text>>>);

impl Abbreviations {
    /// Returns `true` if the set contains `text`.
    pub fn contains(&self, text: &str) -> bool {
        match &self.0 {
            Some(custom) => custom.contains(text),
            None => default_abbreviations().binary_search(&text).is_ok(),
        }
    }

    /// Returns the abbreviations in sorted order.
    pub fn iter(&self) -> impl Iterator<Item = &str> {
        let defaults = if self.0.is_none() {
            default_abbreviations()
        } else {
            &[]
        };
        defaults.iter().copied().chain(
            self.0
                .iter()
                .flat_map(|custom| custom.iter().map(Text::as_str)),
        )
    }

    /// Returns the number of abbreviations in the set.
    pub fn len(&self) -> usize {
        self.0
            .as_ref()
            .map_or_else(|| default_abbreviations().len(), |custom| custom.len())
    }

    /// Returns `true` if the set has no abbreviations.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl fmt::Debug for Abbreviations {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_set().entries(self.iter()).finish()
    }
}

impl PartialEq for Abbreviations {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(left), Some(right)) => left == right,
            (None, None) => true,
            _ => self.iter().eq(other.iter()),
        }
    }
}

impl Eq for Abbreviations {}

impl From<BTreeSet<Text>> for Abbreviations {
    fn from(custom: BTreeSet<Text>) -> Self {
        Self(Some(Arc::new(custom)))
    }
}

impl FromIterator<Text> for Abbreviations {
    fn from_iter<T: IntoIterator<Item = Text>>(items: T) -> Self {
        let mut custom = BTreeSet::new();
        for item in items {
            custom.insert(item);
        }
        Self::from(custom)
    }
}

/// The options of a reader. The fields match the reader options of Pandoc.
///
/// Make a value with `ReaderOptions::default()` and set fields, so that a new
/// field does not break the code.
#[derive(Debug, PartialEq)]
#[non_exhaustive]
pub struct ReaderOptions {
    /// The enabled syntax extensions.
    pub extensions: Extensions,
    /// `true` when the reader must parse a full document with metadata.
    pub standalone: bool,
    /// The line width that the reader assumes, for example for table widths.
    pub columns: i64,
    /// The number of spaces for one tab.
    pub tab_stop: i64,
    /// The classes for indented code blocks.
    pub indented_code_classes: Vec<Text>,
    /// The strings that the reader treats as abbreviations. The default is
    /// the list of [`crate::shared::default_abbreviations`], as in Pandoc.
    pub abbreviations: Abbreviations,
    /// The extension for an image path that has no extension.
    pub default_image_extension: Text,
    /// The treatment of tracked changes.
    pub track_changes: TrackChanges,
    /// `true` when the reader must remove HTML comments.
    pub strip_comments: bool,
    /// The name and value pairs for Typst inputs.
    pub typst_inputs: Vec<(Text, Text)>,
    /// The Jupyter notebook cell outputs to keep.
    pub ipynb_output: IpynbOutput,
    /// The base writer name, if the destination format is known.
    pub output_format: Option<Text>,
    /// `true` turns on the native behaviour of a reader (ADR 34 item 1).
    /// The caller sets it from the conversion mode, so a reader never reads
    /// the mode. The default is `false`, the behaviour of <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.
    pub native_features: bool,
    /// `true` keeps the source text of each plain YAML scalar in metadata,
    /// so `version: 3.10` stays `3.10` and does not become `3.1`. The
    /// default is `false`, the behaviour of <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.
    pub preserve_yaml_types: bool,
    /// The password of an encrypted PDF input. The empty password, the
    /// default, opens a file that has only an owner password.
    pub password: Password,
}

impl Clone for ReaderOptions {
    #[inline(never)]
    fn clone(&self) -> Self {
        Self {
            extensions: self.extensions,
            standalone: self.standalone,
            columns: self.columns,
            tab_stop: self.tab_stop,
            indented_code_classes: self.indented_code_classes.clone(),
            abbreviations: self.abbreviations.clone(),
            default_image_extension: self.default_image_extension.clone(),
            track_changes: self.track_changes,
            strip_comments: self.strip_comments,
            typst_inputs: self.typst_inputs.clone(),
            ipynb_output: self.ipynb_output,
            output_format: self.output_format.clone(),
            native_features: self.native_features,
            preserve_yaml_types: self.preserve_yaml_types,
            password: self.password.clone(),
        }
    }
}

impl Default for ReaderOptions {
    fn default() -> Self {
        ReaderOptions {
            extensions: Extensions::empty(),
            standalone: false,
            columns: 80,
            tab_stop: 4,
            indented_code_classes: Vec::new(),
            abbreviations: Abbreviations::default(),
            default_image_extension: Text::default(),
            track_changes: TrackChanges::default(),
            strip_comments: false,
            typst_inputs: Vec::new(),
            ipynb_output: IpynbOutput::default(),
            output_format: None,
            native_features: false,
            preserve_yaml_types: false,
            password: Password::default(),
        }
    }
}

/// How an HTML writer shows math.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub enum HtmlMathMethod {
    /// Plain HTML with Unicode characters where possible.
    PlainMath,
    /// Images from a web service. The text is the service URL.
    WebTex(Text),
    /// GladTeX markup.
    GladTex,
    /// MathML. This is the default of <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.
    #[default]
    MathMl,
    /// MathJax. The text is the script URL.
    MathJax(Text),
    /// KaTeX. The text is the URL of the KaTeX files.
    KaTex(Text),
    /// Convert TeX math to inline SVG during HTML conversion (native mode,
    /// ADR 31). The output needs no script, style sheet or network access.
    MathSvg,
}

impl HtmlMathMethod {
    /// The MathJax script URL when the user gives no URL.
    pub const DEFAULT_MATHJAX_URL: &'static str =
        "https://cdn.jsdelivr.net/npm/mathjax@4/tex-chtml.js";
    /// The KaTeX files URL when the user gives no URL.
    pub const DEFAULT_KATEX_URL: &'static str = "https://cdn.jsdelivr.net/npm/katex@latest/dist/";
    /// The WebTeX service URL when the user gives no URL.
    pub const DEFAULT_WEBTEX_URL: &'static str = "https://latex.codecogs.com/png.latex?";

    /// Returns the default URL of the math method with the name `method`
    /// (`mathjax`, `katex` or `webtex`), or `None` for a method without a URL.
    pub fn default_url(method: &str) -> Option<&'static str> {
        weavon_ast::match_name! { method,
            "mathjax" => Some(Self::DEFAULT_MATHJAX_URL),
            "katex" => Some(Self::DEFAULT_KATEX_URL),
            "webtex" => Some(Self::DEFAULT_WEBTEX_URL),
            _ => None,
        }
    }
}

/// How a writer shows citations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CiteMethod {
    /// Use the citation processor. This is the default.
    #[default]
    Citeproc,
    /// Write natbib commands.
    Natbib,
    /// Write biblatex commands.
    Biblatex,
}

/// How an HTML writer hides e-mail addresses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ObfuscationMethod {
    /// No obfuscation. This is the default.
    #[default]
    NoObfuscation,
    /// Character references.
    ReferenceObfuscation,
    /// JavaScript.
    JavascriptObfuscation,
}

/// How a writer wraps text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum WrapOption {
    /// Wrap at the column width. This is the default.
    #[default]
    WrapAuto,
    /// Do not wrap.
    WrapNone,
    /// Keep the line breaks of the source.
    WrapPreserve,
}

/// The division type of the top-level headings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TopLevelDivision {
    /// Parts.
    TopLevelPart,
    /// Chapters.
    TopLevelChapter,
    /// Sections.
    TopLevelSection,
    /// The default of the output format.
    #[default]
    TopLevelDefault,
}

/// Where a writer puts footnotes and link references.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ReferenceLocation {
    /// At the end of the block.
    EndOfBlock,
    /// At the end of the section.
    EndOfSection,
    /// At the end of the document. This is the default.
    #[default]
    EndOfDocument,
}

/// Where a writer puts the caption of a figure or a table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CaptionPosition {
    /// Above the figure or the table.
    CaptionAbove,
    /// Below the figure or the table.
    CaptionBelow,
}

/// A file that the caller has read for a writer: the path as the user gave
/// it and the bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedFile {
    /// The path as the user gave it.
    pub path: Text,
    /// The content of the file.
    pub bytes: std::sync::Arc<[u8]>,
}

/// How a writer highlights code.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum HighlightMethod {
    /// Use the default method for the format.
    #[default]
    Default,
    /// Use the format's own syntax highlighting.
    Idiomatic,
    /// Disable syntax highlighting.
    None,
    /// Use a named style or a theme file.
    Style(Text),
}

/// The options of a writer. The fields match the writer options of Pandoc.
///
/// The coordinator adds a field when a writer needs one. Make a value with
/// `WriterOptions::default()` and set fields, so that a new field does not
/// break the code.
#[derive(Debug, PartialEq)]
#[non_exhaustive]
pub struct WriterOptions {
    /// The template for standalone output. `None` gives a fragment.
    pub template: Option<Template>,
    /// The template variables from the command line.
    pub variables: TemplateContext,
    /// The number of spaces for one tab.
    pub tab_stop: i64,
    /// `true` to include a table of contents.
    pub table_of_contents: bool,
    /// `true` to include a list of figures.
    pub list_of_figures: bool,
    /// `true` to include a list of tables.
    pub list_of_tables: bool,
    /// `true` to show list items one at a time in slide shows.
    pub incremental: bool,
    /// The math method for HTML output.
    pub html_math_method: HtmlMathMethod,
    /// `true` to number sections.
    pub number_sections: bool,
    /// The start numbers for section levels.
    pub number_offset: Vec<i64>,
    /// `true` to put sections in `section` elements.
    pub section_divs: bool,
    /// The enabled syntax extensions.
    pub extensions: Extensions,
    /// `true` to write reference links in Markdown and reStructuredText.
    pub reference_links: bool,
    /// The dots per inch for image size conversion.
    pub dpi: i64,
    /// The text wrap mode.
    pub wrap_text: WrapOption,
    /// The line width for wrapping.
    pub columns: i64,
    /// The method for e-mail obfuscation.
    pub email_obfuscation: ObfuscationMethod,
    /// A prefix for each identifier in the output.
    pub identifier_prefix: Text,
    /// The citation method.
    pub cite_method: CiteMethod,
    /// `true` to write `q` elements for quotations in HTML.
    pub html_q_tags: bool,
    /// The heading level that makes a slide. `None` means automatic.
    pub slide_level: Option<i64>,
    /// The division type of the top-level headings.
    pub top_level_division: TopLevelDivision,
    /// `true` to use the `listings` package in LaTeX.
    pub listings: bool,
    /// The requested syntax highlighting method.
    pub highlight_method: HighlightMethod,
    /// The highlighting style name or path. `None` disables highlighting.
    pub highlight_style: Option<Text>,
    /// Pre-loaded highlighting theme file bytes when `highlight_style` names
    /// a `.theme` file. Writers reuse these bytes when `path == highlight_style`
    /// without re-reading the file, so paths such as `/dev/stdin` work.
    pub highlight_theme: Option<LoadedFile>,
    /// `true` to write setext headings in Markdown.
    pub setext_headers: bool,
    /// `true` to write list tables in reStructuredText.
    pub list_tables: bool,
    /// The subdirectory for EPUB content.
    pub epub_subdirectory: Text,
    /// Additional EPUB metadata in XML.
    pub epub_metadata: Option<Text>,
    /// The font files to embed in an EPUB.
    pub epub_fonts: Vec<Text>,
    /// `true` to include a title page in an EPUB.
    pub epub_title_page: bool,
    /// The heading level at which chunked output is split into files.
    pub split_level: i64,
    /// The file name template for chunked HTML.
    pub chunk_template: Text,
    /// The depth of the table of contents.
    pub toc_depth: i64,
    /// The reference document for DOCX, ODT or PPTX output.
    pub reference_doc: Option<Text>,
    /// The location of footnotes and link references.
    pub reference_location: ReferenceLocation,
    /// The position of figure captions.
    pub figure_caption_position: CaptionPosition,
    /// The position of table captions.
    pub table_caption_position: CaptionPosition,
    /// The additional syntax definition files, read by the caller. A writer
    /// does not read them again, so a path such as `/dev/stdin` works.
    pub syntax_definitions: Vec<LoadedFile>,
    /// `true` to prefer ASCII characters in the output.
    pub prefer_ascii: bool,
    /// `true` to link to images in ODT output and not embed them.
    pub link_images: bool,
    /// `true` turns on the native behaviour of a writer (ADR 34 item 1).
    /// The caller sets it from the conversion mode, so a writer never reads
    /// the mode. The default is `false`, the behaviour of <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->.
    pub native_features: bool,
}

impl Clone for WriterOptions {
    #[inline(never)]
    fn clone(&self) -> Self {
        WriterOptions {
            template: self.template.clone(),
            variables: self.variables.clone(),
            tab_stop: self.tab_stop,
            table_of_contents: self.table_of_contents,
            list_of_figures: self.list_of_figures,
            list_of_tables: self.list_of_tables,
            incremental: self.incremental,
            html_math_method: self.html_math_method.clone(),
            number_sections: self.number_sections,
            number_offset: self.number_offset.clone(),
            section_divs: self.section_divs,
            extensions: self.extensions,
            reference_links: self.reference_links,
            dpi: self.dpi,
            wrap_text: self.wrap_text,
            columns: self.columns,
            email_obfuscation: self.email_obfuscation,
            identifier_prefix: self.identifier_prefix.clone(),
            cite_method: self.cite_method,
            html_q_tags: self.html_q_tags,
            slide_level: self.slide_level,
            top_level_division: self.top_level_division,
            listings: self.listings,
            highlight_method: self.highlight_method.clone(),
            highlight_style: self.highlight_style.clone(),
            highlight_theme: self.highlight_theme.clone(),
            setext_headers: self.setext_headers,
            list_tables: self.list_tables,
            epub_subdirectory: self.epub_subdirectory.clone(),
            epub_metadata: self.epub_metadata.clone(),
            epub_fonts: self.epub_fonts.clone(),
            epub_title_page: self.epub_title_page,
            split_level: self.split_level,
            chunk_template: self.chunk_template.clone(),
            toc_depth: self.toc_depth,
            reference_doc: self.reference_doc.clone(),
            reference_location: self.reference_location,
            figure_caption_position: self.figure_caption_position,
            table_caption_position: self.table_caption_position,
            syntax_definitions: self.syntax_definitions.clone(),
            prefer_ascii: self.prefer_ascii,
            link_images: self.link_images,
            native_features: self.native_features,
        }
    }
}

impl Default for WriterOptions {
    fn default() -> Self {
        WriterOptions {
            template: None,
            variables: TemplateContext::default(),
            tab_stop: 4,
            table_of_contents: false,
            list_of_figures: false,
            list_of_tables: false,
            incremental: false,
            html_math_method: HtmlMathMethod::default(),
            number_sections: false,
            number_offset: vec![0, 0, 0, 0, 0, 0],
            section_divs: false,
            extensions: Extensions::empty(),
            reference_links: false,
            dpi: 96,
            wrap_text: WrapOption::default(),
            columns: 72,
            email_obfuscation: ObfuscationMethod::default(),
            identifier_prefix: Text::default(),
            cite_method: CiteMethod::default(),
            html_q_tags: false,
            slide_level: None,
            top_level_division: TopLevelDivision::default(),
            listings: false,
            highlight_method: HighlightMethod::default(),
            highlight_style: Some(text_from("pygments")),
            highlight_theme: None,
            setext_headers: false,
            list_tables: false,
            epub_subdirectory: text_from("EPUB"),
            epub_metadata: None,
            epub_fonts: Vec::new(),
            epub_title_page: true,
            split_level: 1,
            chunk_template: text_from("%s-%i.html"),
            toc_depth: 3,
            reference_doc: None,
            reference_location: ReferenceLocation::default(),
            figure_caption_position: CaptionPosition::CaptionBelow,
            table_caption_position: CaptionPosition::CaptionAbove,
            syntax_definitions: Vec::new(),
            prefer_ascii: false,
            link_images: false,
            native_features: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_reader_options_hold_the_abbreviation_list() {
        // <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> joins `Mr.` to the next word and does not join `mr.`.
        let options = ReaderOptions::default();
        assert!(options.abbreviations.contains("Mr."));
        assert!(options.abbreviations.contains("e.g."));
        assert!(!options.abbreviations.contains("mr."));
        assert_eq!(
            options.abbreviations.len(),
            crate::shared::default_abbreviations().len()
        );
    }

    #[test]
    fn custom_abbreviations_replace_the_defaults() {
        let defaults = Abbreviations::default();
        let copy: Abbreviations = defaults.iter().map(Text::from).collect();
        assert_eq!(defaults, copy);
        let custom: Abbreviations = [Text::from("Zz.")].into_iter().collect();
        assert!(custom.contains("Zz."));
        assert!(!custom.contains("Mr."));
        let empty: Abbreviations = std::iter::empty().collect();
        assert!(empty.is_empty());
        assert_ne!(defaults, empty);
    }

    #[test]
    fn the_default_math_method_is_mathml_as_in_pandoc() {
        // `pandoc lua` prints `mathml` for `pandoc.WriterOptions({}).html_math_method`.
        assert_eq!(
            WriterOptions::default().html_math_method,
            HtmlMathMethod::MathMl
        );
    }

    #[test]
    fn only_mathjax_katex_and_webtex_have_a_default_url() {
        assert_eq!(
            HtmlMathMethod::default_url("mathjax"),
            Some("https://cdn.jsdelivr.net/npm/mathjax@4/tex-chtml.js")
        );
        assert_eq!(
            HtmlMathMethod::default_url("katex"),
            Some("https://cdn.jsdelivr.net/npm/katex@latest/dist/")
        );
        assert_eq!(
            HtmlMathMethod::default_url("webtex"),
            Some("https://latex.codecogs.com/png.latex?")
        );
        for method in ["mathml", "plain", "gladtex", "MathJax"] {
            assert_eq!(HtmlMathMethod::default_url(method), None);
        }
    }
}
