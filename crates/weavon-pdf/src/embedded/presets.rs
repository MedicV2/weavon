//! Page presets, archival standards and the LaTeX fallback mode.

use super::hyphen::Hyphens;
use super::layout::Align;
use super::{EmbeddedPdfOptions, PageSize};

/// A named set of page and type settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PdfPreset {
    /// US Letter, 11 pt, page numbers. The default settings.
    Article,
    /// US Letter, 11 pt, the title in the header and page numbers.
    Report,
    /// 6 × 9 inch pages, 10.5 pt, the title and the page number in the
    /// header.
    Book,
    /// US Letter, 11 pt, no page numbers.
    Letter,
    /// US Letter, narrow margins, 10 pt, no page numbers.
    Resume,
    /// 16:9 pages, 20 pt, a new page before each level 1 and 2 heading.
    Slides,
}

impl PdfPreset {
    /// Reads a preset name: `article`, `report`, `book`, `letter`, `resume`
    /// or `slides`.
    pub fn parse(text: &str) -> Option<Self> {
        Some(
            weavon_ast::match_name! { text.trim().to_ascii_lowercase().as_str(),
                "article" => PdfPreset::Article,
                "report" => PdfPreset::Report,
                "book" => PdfPreset::Book,
                "letter" => PdfPreset::Letter,
                "resume" | "cv" => PdfPreset::Resume,
                "slides" | "beamer" => PdfPreset::Slides,
                _ => return None,
            },
        )
    }

    /// Returns the default options with the settings of the preset.
    pub fn options(self) -> EmbeddedPdfOptions {
        let mut options = EmbeddedPdfOptions {
            preset: Some(self),
            ..EmbeddedPdfOptions::default()
        };
        match self {
            PdfPreset::Article => {}
            PdfPreset::Report => options.header_right = Some("{title}".into()),
            PdfPreset::Book => {
                options.page_size = PageSize::Custom {
                    width_pt: 432.0,
                    height_pt: 648.0,
                };
                options.margin_pt = 54.0;
                options.font_size_pt = 10.5;
                options.line_height = 1.35;
                options.page_numbers = false;
                options.header_left = Some("{title}".into());
                options.header_right = Some("{page}".into());
            }
            PdfPreset::Letter => options.page_numbers = false,
            PdfPreset::Resume => {
                options.margin_pt = 40.0;
                options.font_size_pt = 10.0;
                options.line_height = 1.3;
                options.page_numbers = false;
            }
            PdfPreset::Slides => {
                options.page_size = PageSize::Custom {
                    width_pt: 720.0,
                    height_pt: 405.0,
                };
                options.margin_pt = 36.0;
                options.font_size_pt = 20.0;
                options.line_height = 1.3;
            }
        }
        options
    }

    /// The deepest heading level that starts a new page, or 0.
    pub(super) fn heading_break(self) -> usize {
        if self == PdfPreset::Slides { 2 } else { 0 }
    }

    /// The default body paragraph alignment of this preset.
    pub(super) fn text_align(self) -> Align {
        match self {
            PdfPreset::Resume | PdfPreset::Slides => Align::Start,
            PdfPreset::Article | PdfPreset::Report | PdfPreset::Book | PdfPreset::Letter => {
                Align::Justify
            }
        }
    }

    /// The default hyphenation mode of this preset.
    pub(super) fn hyphens(self) -> Hyphens {
        match self {
            PdfPreset::Slides => Hyphens::None,
            PdfPreset::Resume => Hyphens::Manual,
            PdfPreset::Article | PdfPreset::Report | PdfPreset::Book | PdfPreset::Letter => {
                Hyphens::Auto
            }
        }
    }

    /// Whether microtypography (optical protrusion and bounded expansion) is
    /// enabled by default for this preset.
    pub(super) fn microtype(self) -> bool {
        !matches!(self, PdfPreset::Slides)
    }
}

/// An archival or accessibility standard that the PDF claims.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PdfStandard {
    /// PDF/A-2b: visual archival form.
    A2b,
    /// PDF/A-2u: PDF/A-2b with Unicode text for each glyph.
    A2u,
    /// PDF/UA-1: universal accessibility (tagged PDF).
    Ua1,
}

impl PdfStandard {
    /// Reads a standard: `a-2b`, `a-2u` or `ua-1`, with or without the
    /// `pdf/` prefix and the hyphen, in any case.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim().to_ascii_lowercase();
        let text = text
            .strip_prefix("pdf/")
            .or_else(|| text.strip_prefix("pdf"))
            .unwrap_or(&text);
        let compact: String = text.chars().filter(|c| *c != '-' && *c != '_').collect();
        Some(weavon_ast::match_name! { compact.as_str(),
            "a2b" => PdfStandard::A2b,
            "a2u" | "a2a" | "a" => PdfStandard::A2u,
            "ua1" | "ua" => PdfStandard::Ua1,
            _ => return None,
        })
    }

    /// The default standards: PDF/A-2u and PDF/UA-1.
    pub fn defaults() -> Vec<Self> {
        vec![PdfStandard::A2u, PdfStandard::Ua1]
    }
}

/// What the engine does with raw LaTeX that it cannot typeset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PdfFallbackMode {
    /// Skip it with the warning `W_PDF_UNSUPPORTED_RAW_LATEX`.
    #[default]
    Off,
    /// Compile each such raw block with an external LaTeX engine as a
    /// standalone fragment and import the result as vector graphics.
    Fragment,
    /// Give the error with the code [`crate::PDF_FALLBACK_DOCUMENT_CODE`],
    /// so the caller can convert the whole document with an external
    /// engine.
    Document,
}

impl PdfFallbackMode {
    /// Reads a mode: `off`, `fragment` or `document`.
    pub fn parse(text: &str) -> Option<Self> {
        Some(
            weavon_ast::match_name! { text.trim().to_ascii_lowercase().as_str(),
                "off" | "none" | "false" | "no" => PdfFallbackMode::Off,
                "fragment" | "fragments" => PdfFallbackMode::Fragment,
                "document" | "full" => PdfFallbackMode::Document,
                _ => return None,
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_presets_standards_and_modes() {
        assert_eq!(PdfPreset::parse(" Slides "), Some(PdfPreset::Slides));
        assert_eq!(PdfPreset::parse("poster"), None);
        assert_eq!(
            PdfPreset::Book.options().page_size.dimensions(),
            (432.0, 648.0)
        );
        assert_eq!(PdfStandard::parse("PDF/A-2u"), Some(PdfStandard::A2u));
        assert_eq!(PdfStandard::parse("pdfa-2u"), Some(PdfStandard::A2u));
        assert_eq!(PdfStandard::parse("a-2u"), Some(PdfStandard::A2u));
        assert_eq!(PdfStandard::parse("a-2b"), Some(PdfStandard::A2b));
        assert_eq!(PdfStandard::parse("pdfa-2b"), Some(PdfStandard::A2b));
        assert_eq!(PdfStandard::parse("ua-1"), Some(PdfStandard::Ua1));
        assert_eq!(PdfStandard::parse("pdfua-1"), Some(PdfStandard::Ua1));
        assert_eq!(PdfStandard::parse("x-4"), None);
        assert_eq!(
            PdfFallbackMode::parse("fragment"),
            Some(PdfFallbackMode::Fragment)
        );
        assert_eq!(PdfPreset::Book.text_align(), Align::Justify);
        assert_eq!(PdfPreset::Book.hyphens(), Hyphens::Auto);
        assert!(PdfPreset::Book.microtype());
        assert_eq!(PdfPreset::Slides.text_align(), Align::Start);
        assert_eq!(PdfPreset::Slides.hyphens(), Hyphens::None);
        assert!(!PdfPreset::Slides.microtype());
        assert_eq!(PdfPreset::Resume.text_align(), Align::Start);
        assert_eq!(PdfPreset::Resume.hyphens(), Hyphens::Manual);
    }
}
