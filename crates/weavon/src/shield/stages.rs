use super::{Sink, Site, intent, markup, office, pdf, unicode};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    not(any(feature = "format-html", feature = "format-office")),
    expect(
        dead_code,
        reason = "a build without a ZIP reader has no office formats"
    )
)]
pub(crate) enum Stage {
    Unicode,
    Intent,
    IntentEncoded,
    IntentMultilingual,
    MarkupMarkdown,
    MarkupBasic,
    MarkupHtmlCss,
    MarkupLatexRtf,
    Office,
    OfficeDocxEpub,
    OfficePptxOdf,
    OfficeXlsx,
    PdfStructure,
    PdfContent,
}

impl Stage {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Stage::Unicode => "unicode",
            Stage::Intent => "intent",
            Stage::IntentEncoded => "intent-encoded",
            Stage::IntentMultilingual => "intent-multilingual",
            Stage::MarkupMarkdown => "markup-markdown",
            Stage::MarkupBasic => "markup-basic",
            Stage::MarkupHtmlCss => "markup-html-css",
            Stage::MarkupLatexRtf => "markup-latex-rtf",
            Stage::Office => "office",
            Stage::OfficeDocxEpub => "office-docx-epub",
            Stage::OfficePptxOdf => "office-pptx-odf",
            Stage::OfficeXlsx => "office-xlsx",
            Stage::PdfStructure => "pdf-structure",
            Stage::PdfContent => "pdf-content",
        }
    }
}

/// The stages of the scan that [`scan_with_stages`](super::scan_with_stages)
/// runs. A program that links only some stages links only their code.
///
/// When a document needs a stage that is not here, the report gets a
/// `W_SHIELD_INCOMPLETE` finding, so it is never
/// [`Clean`](super::ShieldVerdict::Clean).
#[doc(hidden)]
#[derive(Clone, Copy)]
pub struct ScanStages {
    pub(super) unicode: Option<fn(&mut Sink<'_>, &Site, &str, bool)>,
    pub(super) intent: Option<intent::Intent>,
    pub(super) intent_encoded: Option<fn(&mut Sink<'_>, &Site, &str)>,
    pub(super) intent_multilingual: Option<fn() -> &'static intent::Lexicon>,
    pub(super) markup_markdown: Option<fn(&mut Sink<'_>, &str, &Site)>,
    pub(super) markup_basic: Option<markup::TextScan>,
    pub(super) markup_html_css: Option<markup::Html>,
    pub(super) markup_latex_rtf: Option<markup::TextScan>,
    pub(super) office: Option<office::Formats>,
    pub(super) pdf_structure: Option<fn(&mut Sink<'_>, &[u8])>,
    pub(super) pdf_content: Option<pdf::Content>,
}

impl ScanStages {
    /// No stage.
    pub const NONE: ScanStages = ScanStages {
        unicode: None,
        intent: None,
        intent_encoded: None,
        intent_multilingual: None,
        markup_markdown: None,
        markup_basic: None,
        markup_html_css: None,
        markup_latex_rtf: None,
        office: None,
        pdf_structure: None,
        pdf_content: None,
    };

    /// Each stage, which [`scan`](super::scan) runs.
    pub const ALL: ScanStages = ScanStages::NONE
        .with_unicode()
        .with_intent()
        .with_intent_encoded()
        .with_intent_multilingual()
        .with_markup_markdown()
        .with_markup_basic()
        .with_markup_html_css()
        .with_markup_latex_rtf()
        .with_office_docx_epub()
        .with_office_pptx_odf()
        .with_office_xlsx()
        .with_pdf_structure()
        .with_pdf_content();

    /// Adds the check for invisible Unicode characters.
    #[must_use]
    pub const fn with_unicode(mut self) -> Self {
        self.unicode = Some(unicode::report);
        self
    }

    /// Adds the check of text for instructions in English to an AI model and
    /// for chat-role tokens.
    #[must_use]
    pub const fn with_intent(mut self) -> Self {
        self.intent = Some(intent::Intent::STAGE);
        self
    }

    /// Adds the check of base64 and hexadecimal text for instructions to an
    /// AI model. It works only with [`with_intent`](Self::with_intent).
    #[must_use]
    pub const fn with_intent_encoded(mut self) -> Self {
        self.intent_encoded = Some(intent::scan_encoded);
        self
    }

    /// Adds the patterns that find instructions to an AI model in languages
    /// other than English. It works only with
    /// [`with_intent`](Self::with_intent).
    #[must_use]
    pub const fn with_intent_multilingual(mut self) -> Self {
        self.intent_multilingual = Some(intent::multilingual);
        self
    }

    /// Adds Markdown. An HTML element in Markdown also needs
    /// [`with_markup_html`](Self::with_markup_html) or
    /// [`with_markup_html_css`](Self::with_markup_html_css).
    #[must_use]
    pub const fn with_markup_markdown(mut self) -> Self {
        self.markup_markdown = Some(markup::markdown::scan);
        self
    }

    /// Adds reStructuredText, AsciiDoc and Org.
    #[must_use]
    pub const fn with_markup_basic(mut self) -> Self {
        self.markup_basic = Some(markup::basic);
        self
    }

    /// Adds HTML and the `style` attributes that hide an element. Markdown
    /// and EPUB also use this stage. The stage does not read style sheets,
    /// text colors, or backgrounds. A `<style>` element, a text color, a
    /// background, or an EPUB CSS file makes the report incomplete, and the
    /// report names the `markup-html-css` stage.
    /// [`with_markup_html_css`](Self::with_markup_html_css) reads these parts.
    /// When the stages already have that stage, this function changes nothing.
    #[must_use]
    pub const fn with_markup_html(mut self) -> Self {
        if self.markup_html_css.is_none() {
            self.markup_html_css = Some(markup::Html::WITHOUT_CASCADE);
        }
        self
    }

    /// Adds HTML and CSS, which Markdown and EPUB also use.
    #[must_use]
    pub const fn with_markup_html_css(mut self) -> Self {
        self.markup_html_css = Some(markup::Html::STAGE);
        self
    }

    /// Adds LaTeX and RTF.
    #[must_use]
    pub const fn with_markup_latex_rtf(mut self) -> Self {
        self.markup_latex_rtf = Some(markup::latex_rtf);
        self
    }

    /// Adds the scan of the parts that each ZIP package can hold, such as
    /// document properties, custom XML, macros, embedded objects, and links
    /// to outside addresses. Without the stage of its format, a DOCX, EPUB,
    /// PPTX, ODF, or XLSX file makes the report incomplete, and the report
    /// names that stage. The scan then checks the text of each XML part that
    /// no format scan read as hidden text. Each format stage, such as
    /// [`with_office_docx_epub`](Self::with_office_docx_epub), also adds this
    /// stage.
    #[must_use]
    pub const fn with_office_package(mut self) -> Self {
        self.office = Some(office::Formats::or_none(self.office));
        self
    }

    /// Adds DOCX and EPUB packages.
    #[must_use]
    pub const fn with_office_docx_epub(mut self) -> Self {
        self.office = Some(office::Formats::or_none(self.office).with_docx_epub());
        self
    }

    /// Adds PPTX and OpenDocument packages.
    #[must_use]
    pub const fn with_office_pptx_odf(mut self) -> Self {
        self.office = Some(office::Formats::or_none(self.office).with_pptx_odf());
        self
    }

    /// Adds XLSX packages.
    #[must_use]
    pub const fn with_office_xlsx(mut self) -> Self {
        self.office = Some(office::Formats::or_none(self.office).with_xlsx());
        self
    }

    /// Adds the objects, actions, metadata and annotations of a PDF.
    #[must_use]
    pub const fn with_pdf_structure(mut self) -> Self {
        self.pdf_structure = Some(pdf::scan);
        self
    }

    /// Adds the text that the content streams of a PDF draw.
    #[must_use]
    pub const fn with_pdf_content(mut self) -> Self {
        self.pdf_content = Some(pdf::Content::STAGE);
        self
    }
}
