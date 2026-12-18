use super::image::MAX_IMAGE_MIB;
use super::*;
use weavon_ast::slicing::SliceExt as _;

/// Legal Bates page numbering specification (prefix + zero-padded starting integer).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatesSpec {
    /// Text before the numeric sequence (for example `"CASE-"`).
    pub prefix: String,
    /// Starting page number (for example `1` for `"CASE-000001"`).
    pub start: u64,
    /// Minimum zero-padded digit width (for example `6` for `"CASE-000001"`).
    pub width: usize,
}

impl BatesSpec {
    /// Parses a Bates specification such as `"CASE-000001"` or `"EXH-0001"`.
    ///
    /// Requires at least one trailing ASCII digit. Returns `None` if the text
    /// has no trailing digits or overflows `u64`.
    pub fn parse(spec: &str) -> Option<Self> {
        let trimmed = spec.trim();
        if trimmed.is_empty() {
            return None;
        }
        let digit_start = trimmed
            .bytes()
            .rposition(|b| !b.is_ascii_digit())
            .map_or(0, |pos| pos + 1);
        let digits = trimmed.at(digit_start..);
        if digits.is_empty() {
            return None;
        }
        let start = digits.parse::<u64>().ok()?;
        Some(BatesSpec {
            prefix: trimmed.at(..digit_start).to_owned(),
            start,
            width: digits.len(),
        })
    }

    /// Formats the Bates stamp for the 0-based `page_index`.
    pub fn format_page(&self, page_index: usize) -> Option<String> {
        let num = self.start.checked_add(page_index as u64)?;
        Some(format!(
            "{}{:0width$}",
            self.prefix,
            num,
            width = self.width
        ))
    }
}

/// The error code of [`PdfFallbackMode::Document`]: the document has raw
/// LaTeX that only an external engine can typeset.
pub const PDF_FALLBACK_DOCUMENT_CODE: &str = "E_PDF_FALLBACK_DOCUMENT";

/// The size of each page.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum PageSize {
    /// US Letter, 612 x 792 points.
    #[default]
    Letter,
    /// ISO A4, 595.28 x 841.89 points.
    A4,
    /// A width and a height in points (1/72 inch).
    Custom {
        /// The page width in points.
        width_pt: f64,
        /// The page height in points.
        height_pt: f64,
    },
}

impl PageSize {
    /// Reads a page size name or two lengths.
    ///
    /// The names are `letter`, `a4`, `a3`, `a5` and `legal`, with an
    /// optional `paper` suffix, for example `a4paper`. Two lengths make a
    /// custom size, for example `210mm x 297mm` or `6in,9in`. The units are
    /// `pt`, `bp`, `mm`, `cm`, `in` and `px`. A length with no unit is in
    /// points. Returns `None` for other text.
    pub fn parse(text: &str) -> Option<Self> {
        let name = text.trim().to_ascii_lowercase();
        let name = name.strip_suffix("paper").unwrap_or(&name);
        weavon_ast::match_name! { name,
            "letter" | "us-letter" | "usletter" => return Some(PageSize::Letter),
            "a4" => return Some(PageSize::A4),
            "a3" => return Some(custom(841.89, 1190.55)),
            "a5" => return Some(custom(419.53, 595.28)),
            "legal" => return Some(custom(612.0, 1008.0)),
            _ => {}
        }
        let compact: String = name.chars().filter(|c| !c.is_whitespace()).collect();
        let (width, height) = compact
            .split_once(',')
            .or_else(|| compact.split_once('*'))
            .or_else(|| compact.split_once('x'))?;
        let width_pt = parse_length(width)?;
        let height_pt = parse_length(height)?;
        Some(PageSize::Custom {
            width_pt,
            height_pt,
        })
    }

    /// Returns the width and the height in points.
    pub fn dimensions(&self) -> (f64, f64) {
        match *self {
            PageSize::Letter => (612.0, 792.0),
            PageSize::A4 => (595.28, 841.89),
            PageSize::Custom {
                width_pt,
                height_pt,
            } => (width_pt, height_pt),
        }
    }

    /// Returns a landscape orientation of this page size (width >= height).
    pub fn landscape(self) -> Self {
        let (w, h) = self.dimensions();
        if w < h {
            PageSize::Custom {
                width_pt: h,
                height_pt: w,
            }
        } else {
            self
        }
    }
}

pub(super) fn custom(width_pt: f64, height_pt: f64) -> PageSize {
    PageSize::Custom {
        width_pt,
        height_pt,
    }
}

/// Reads a length such as `1in`, `2.5cm` or `11pt` and returns points.
pub(super) fn parse_length(text: &str) -> Option<f64> {
    parse_points(text).filter(|points| *points > 0.0)
}

/// Reads a margin. A margin can be zero, for example `0` or `0pt`.
pub(super) fn parse_margin(text: &str) -> Option<f64> {
    parse_points(text).filter(|points| *points >= 0.0)
}

pub(super) fn parse_points(text: &str) -> Option<f64> {
    let text = text.trim();
    let split = text
        .find(|c: char| c.is_ascii_alphabetic())
        .unwrap_or(text.len());
    let (number, unit) = text.split_at(split);
    let number: f64 = number.trim().parse().ok()?;
    let factor = weavon_ast::match_name! { unit.trim(),
        "" | "pt" | "bp" => 1.0,
        "mm" => 72.0 / 25.4,
        "cm" => 72.0 / 2.54,
        "in" => 72.0,
        "px" => 0.75,
        _ => return None,
    };
    let points = number * factor;
    points.is_finite().then_some(points)
}

/// The settings of the embedded PDF engine.
#[derive(Clone, Debug, PartialEq)]
pub struct EmbeddedPdfOptions {
    /// The page size. The default is [`PageSize::Letter`].
    pub page_size: PageSize,
    /// The margin on each side of the page, in points. The default is 72
    /// (one inch).
    pub margin_pt: f64,
    /// The body font size in points. The default is 11.
    pub font_size_pt: f64,
    /// The distance between two baselines, as a multiple of the font size.
    /// The default is 1.4.
    pub line_height: f64,
    /// Whether each page shows its number at the bottom. The default is
    /// `true`.
    pub page_numbers: bool,
    /// The largest number of pages (`1..=10000`). A longer document gives an
    /// error. The default is 1000.
    pub max_pages: usize,
    /// A preset for the settings that keep their default value. `None`
    /// uses the `pdf-preset` metadata field, if any.
    pub preset: Option<PdfPreset>,
    /// The standards that the PDF claims. `None` uses the `pdf-standard`
    /// metadata field, or else PDF/A-2u and PDF/UA-1.
    pub standards: Option<Vec<PdfStandard>>,
    /// What to do with raw LaTeX that the engine cannot typeset. `None`
    /// uses the trusted mode of the context
    /// ([`Context::trusted_pdf_fallback`]), or else
    /// [`PdfFallbackMode::Off`]. The `pdf-fallback` metadata field never
    /// enables an external engine.
    pub fallback: Option<PdfFallbackMode>,
    /// The number of body columns: 1 or 2. The default is 1.
    pub columns: usize,
    /// The text at the left of the page header. `{page}`, `{pages}` and
    /// `{title}` become the page number, the page count and the title.
    pub header_left: Option<String>,
    /// The text at the right of the page header.
    pub header_right: Option<String>,
    /// The text at the left of the page footer.
    pub footer_left: Option<String>,
    /// The text at the right of the page footer.
    pub footer_right: Option<String>,
    /// A style sheet (see the `css` module of the engine). `None` uses the
    /// `pdf-css` metadata field: CSS text, or in native mode the path of a
    /// `.css` file.
    pub css: Option<String>,
    /// External PDF byte buffers to prepend BEFORE the generated body pages.
    pub prepend_pdfs: Vec<Vec<u8>>,
    /// External PDF byte buffers to append AFTER the generated body pages.
    pub append_pdfs: Vec<Vec<u8>>,
    /// Diagonal translucent watermark text stamped across every page.
    pub watermark: Option<String>,
    /// Legal Bates numbering specification (e.g. `"CASE-000001"`).
    pub bates: Option<String>,
    /// Whether to render a Table of Contents block. The default is `false`.
    pub table_of_contents: bool,
    /// Maximum heading depth included in the Table of Contents (1..=6). The default is 3.
    pub toc_depth: usize,
    /// Whether to prefix headings with section numbers. The default is `false`.
    pub number_sections: bool,
    /// Starting offsets for section numbering levels (e.g. `[2, 1]`).
    pub number_offset: Vec<i64>,
    /// Position of table captions (`CaptionAbove` or `CaptionBelow`).
    pub table_caption_position: CaptionPosition,
    /// Position of figure captions (`CaptionAbove` or `CaptionBelow`).
    pub figure_caption_position: CaptionPosition,
    /// Whether to render a List of Figures when figures exist. The default is `false`.
    pub list_of_figures: bool,
    /// Whether to render a List of Tables when captioned tables exist. The default is `false`.
    pub list_of_tables: bool,
    /// Syntax highlighting style name (`"pygments"`, `"tango"`, `"kate"`,
    /// `"monochrome"`, `"zenburn"`, `"breezedark"`, `"espresso"`, `"haddock"`,
    /// or a KDE `.theme` path). `None` disables syntax highlighting.
    pub highlight_style: Option<String>,
    /// Pre-loaded KDE `.theme` file bytes when `highlight_style` names a theme file.
    pub highlight_theme: Option<LoadedFile>,
    /// Additional KDE XML syntax definition files for code block highlighting.
    pub syntax_definitions: Vec<LoadedFile>,
}

impl Default for EmbeddedPdfOptions {
    fn default() -> Self {
        EmbeddedPdfOptions {
            page_size: PageSize::Letter,
            margin_pt: 72.0,
            font_size_pt: 11.0,
            line_height: 1.4,
            page_numbers: true,
            max_pages: DEFAULT_EMBEDDED_MAX_PAGES,
            preset: None,
            standards: None,
            fallback: None,
            columns: 1,
            header_left: None,
            header_right: None,
            footer_left: None,
            footer_right: None,
            css: None,
            prepend_pdfs: Vec::new(),
            append_pdfs: Vec::new(),
            watermark: None,
            bates: None,
            table_of_contents: false,
            toc_depth: 3,
            number_sections: false,
            number_offset: Vec::new(),
            table_caption_position: CaptionPosition::CaptionAbove,
            figure_caption_position: CaptionPosition::CaptionBelow,
            list_of_figures: false,
            list_of_tables: false,
            highlight_style: Some("pygments".to_owned()),
            highlight_theme: None,
            syntax_definitions: Vec::new(),
        }
    }
}

impl EmbeddedPdfOptions {
    /// Returns the preset settings with each setting of `self` that is
    /// not the default on top.
    pub(super) fn over_preset(&self, preset: PdfPreset) -> Self {
        let base = EmbeddedPdfOptions::default();
        let mut out = preset.options();
        macro_rules! keep {
            ($($field:ident),*) => {
                $(if self.$field != base.$field {
                    out.$field = self.$field.clone();
                })*
            };
        }
        keep!(
            page_size,
            margin_pt,
            font_size_pt,
            line_height,
            page_numbers,
            max_pages,
            standards,
            fallback,
            columns,
            header_left,
            header_right,
            footer_left,
            footer_right,
            css,
            prepend_pdfs,
            append_pdfs,
            watermark,
            bates,
            table_of_contents,
            toc_depth,
            number_sections,
            number_offset,
            table_caption_position,
            figure_caption_position,
            list_of_figures,
            list_of_tables,
            highlight_style,
            highlight_theme,
            syntax_definitions
        );
        out
    }
}

/// Resolves the localized heading for the endnotes section from the active
/// translation table or `weavon-data`'s Pandoc term tables (`terms.tsv`).
///
/// English documents without a custom override return `None` so the default
/// `"Notes"` heading stays byte-identical.
pub(super) fn translated_notes_title(lang: &str, context: &mut Context) -> Option<String> {
    let trimmed = lang.trim();
    let is_english = trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("en")
        || trimmed
            .get(..3)
            .is_some_and(|p| p.eq_ignore_ascii_case("en-") || p.eq_ignore_ascii_case("en_"));
    if let Some(table) = context.translations_loaded()
        && let Some(val) = table.get("Note")
        && !val.is_empty()
        && !(is_english && val.as_str() == "Note")
    {
        return Some(val.as_str().to_owned());
    }
    if is_english {
        return None;
    }
    let norm = trimmed.replace('_', "-");
    let parts: Vec<&str> = norm.split('-').filter(|s| !s.is_empty()).collect();
    let base = *parts.first()?;
    let script = parts
        .iter()
        .skip(1)
        .find(|s| s.len() == 4 && s.bytes().all(|b| b.is_ascii_alphabetic()))
        .copied();
    let region = parts
        .iter()
        .skip(1)
        .find(|s| {
            (s.len() == 2 && s.bytes().all(|b| b.is_ascii_alphabetic()))
                || (s.len() == 3 && s.bytes().all(|b| b.is_ascii_digit()))
        })
        .copied();
    let mut candidates: Vec<String> = Vec::with_capacity(4);
    candidates.push(norm.clone());
    if let Some(sc) = script {
        candidates.push(weavon_ast::join_text!(base, "-", sc));
    } else if base.eq_ignore_ascii_case("zh") {
        let likely = match region {
            Some(r)
                if r.eq_ignore_ascii_case("TW")
                    || r.eq_ignore_ascii_case("HK")
                    || r.eq_ignore_ascii_case("MO") =>
            {
                "zh-Hant"
            }
            _ => "zh-Hans",
        };
        candidates.push(likely.to_owned());
    }
    candidates.push(base.to_owned());
    for tag in candidates {
        if let Some(table) = weavon_data::terms::term_table(&tag)
            && let Some(&(_, value)) = table.iter().find(|&&(k, _)| k == "Note")
            && !value.is_empty()
        {
            return Some(value.to_owned());
        }
    }
    None
}

/// The document data for the title block and the PDF metadata.
#[derive(Clone, Debug, Default)]
pub(super) struct DocInfo {
    pub(super) title: Option<String>,
    pub(super) subtitle: Option<String>,
    pub(super) authors: Vec<String>,
    pub(super) date: Option<String>,
    pub(super) lang: String,
    pub(super) abstract_override: Option<String>,
    pub(super) abstract_title: Option<String>,
    pub(super) toc_title: Option<String>,
}

impl DocInfo {
    pub(super) fn from_meta(meta: &Meta) -> Self {
        let first = |name: &str| meta_texts(meta, name).into_iter().next();
        DocInfo {
            title: first("title"),
            subtitle: first("subtitle"),
            authors: meta_texts(meta, "author"),
            date: first("date"),
            lang: first("lang").unwrap_or_else(|| "en".to_owned()),
            abstract_override: None,
            abstract_title: first("abstract-title"),
            toc_title: first("toc-title"),
        }
    }
}

/// Extracts a font or stylesheet path from a metadata value, keeping raw TeX
/// commands starting with `\` (such as `\Users`, `\Temp`) that Markdown YAML
/// parsing produces for unquoted Windows file paths.
pub fn embedded_font_meta_text(value: &MetaValue) -> String {
    fn push_inlines(inlines: &[Inline], out: &mut String) {
        for inline in inlines {
            match inline {
                Inline::RawInline(b)
                    if b.0.0.eq_ignore_ascii_case("tex") && b.1.starts_with('\\') =>
                {
                    out.push_str(&b.1);
                }
                Inline::Emph(c)
                | Inline::Underline(c)
                | Inline::Strong(c)
                | Inline::Strikeout(c)
                | Inline::Superscript(c)
                | Inline::Subscript(c)
                | Inline::SmallCaps(c) => push_inlines(c, out),
                Inline::Span(b) => push_inlines(&b.1, out),
                Inline::Link(b) | Inline::Image(b) => push_inlines(&b.1, out),
                Inline::Cite(b) => push_inlines(&b.1, out),
                other => out.push_str(&stringify(std::slice::from_ref(other))),
            }
        }
    }
    match value {
        MetaValue::MetaInlines(inlines) => {
            let mut out = String::new();
            push_inlines(inlines, &mut out);
            out
        }
        MetaValue::MetaBlocks(blocks) => {
            let mut out = String::new();
            for block in blocks {
                match block {
                    Block::Plain(inlines) | Block::Para(inlines) => push_inlines(inlines, &mut out),
                    other => out.push_str(&stringify_blocks(std::slice::from_ref(other))),
                }
            }
            out
        }
        other => stringify_meta(other).into_string(),
    }
}

/// Returns the text of each value of a metadata field. Empty text does not
/// count.
pub(super) fn meta_texts(meta: &Meta, name: &str) -> Vec<String> {
    let to_text = |item: &MetaValue| {
        if EMBEDDED_FONT_FIELDS.contains(&name) || name == "pdf-css" {
            embedded_font_meta_text(item)
        } else {
            stringify_meta(item).into_string()
        }
    };
    let texts = match meta.0.get(name) {
        None | Some(MetaValue::MetaBool(_)) => Vec::new(),
        Some(MetaValue::MetaList(items)) => items.iter().map(to_text).collect(),
        Some(value) => vec![to_text(value)],
    };
    clean_texts(texts)
}

/// Returns a metadata field as a string, including YAML booleans (`true`/`false`).
pub(super) fn meta_flag(meta: &Meta, name: &str) -> Option<String> {
    match meta.0.get(name)? {
        MetaValue::MetaBool(flag) => Some(if *flag { "true" } else { "false" }.to_owned()),
        other => clean_texts(vec![stringify_meta(other).into_string()])
            .into_iter()
            .next(),
    }
}

/// Returns the note placement that one settings source asks for: its
/// `pdf-notes` text, else its `notes` text, else `endnotes` for a true
/// `endnotes` flag and `footnotes` for a false one.
pub(super) fn notes_setting(
    text: impl Fn(&str) -> Option<String>,
    flag: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    text("pdf-notes").or_else(|| text("notes")).or_else(|| {
        flag("endnotes").map(|value| {
            if value.eq_ignore_ascii_case("false") {
                "footnotes".to_owned()
            } else {
                "endnotes".to_owned()
            }
        })
    })
}

/// Returns the text of each value of a template variable.
pub(super) fn variable_texts(options: &WriterOptions, name: &str) -> Vec<String> {
    let simple = |value: &Val| match value {
        Val::Simple(doc) => Some(doc.render(None)),
        _ => None,
    };
    let texts = match options.variables.get(name) {
        Some(Val::List(items)) => items.iter().filter_map(simple).collect(),
        Some(value) => simple(value).into_iter().collect(),
        None => Vec::new(),
    };
    clean_texts(texts)
}

/// Returns a template variable as a string, including booleans (`true`/`false`).
pub(super) fn variable_flag(options: &WriterOptions, name: &str) -> Option<String> {
    match options.variables.get(name)? {
        Val::Bool(flag) => Some(if *flag { "true" } else { "false" }.to_owned()),
        Val::Simple(doc) => clean_texts(vec![doc.render(None)]).into_iter().next(),
        _ => None,
    }
}

pub(super) fn clean_texts(texts: Vec<String>) -> Vec<String> {
    texts
        .into_iter()
        .map(|text| text.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|text| !text.is_empty())
        .collect()
}

#[cold]
#[inline(never)]
pub(super) fn warn_help(context: &mut Context, code: &str, message: String, help: &str) {
    context.emit_diagnostic(Diagnostic::warning(code, message).with_help(help));
}

#[cold]
#[inline(never)]
pub(super) fn warn_help_str(context: &mut Context, code: &str, message: &str, help: &str) {
    warn_help(context, code, message.to_owned(), help);
}

#[cold]
#[inline(never)]
pub(super) fn invalid_max_pages_err() -> crate::BoxError {
    pdf_err(weavon_ast::join_text!(
        "Invalid pdf-max-pages value: expected an integer from 1 to ",
        MAX_EMBEDDED_MAX_PAGES,
        "."
    ))
}

/// Parses and validates a `pdf-max-pages` value (`1..=MAX_EMBEDDED_MAX_PAGES`).
pub(super) fn parse_pdf_max_pages(raw: &str) -> PdfResult<usize> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return Err(pdf_err(weavon_ast::join_text!(
            "Invalid pdf-max-pages value '",
            trimmed,
            "': expected an integer from 1 to ",
            MAX_EMBEDDED_MAX_PAGES,
            "."
        )));
    }
    trimmed
        .parse::<usize>()
        .ok()
        .filter(|pages| (1..=MAX_EMBEDDED_MAX_PAGES).contains(pages))
        .ok_or_else(|| {
            pdf_err(weavon_ast::join_text!(
                "Invalid pdf-max-pages value '",
                trimmed,
                "': must be from 1 to ",
                MAX_EMBEDDED_MAX_PAGES,
                "."
            ))
        })
}

/// Parses the caller-supplied `pdf-max-image-mib` template variable, a whole
/// number of MiB from 1 to [`MAX_IMAGE_MIB`]. Repeated
/// `-V pdf-max-image-mib=...` flags accumulate as a [`Val::List`], so the
/// last value wins.
pub(super) fn parse_pdf_max_image_mib_val(value: &Val) -> PdfResult<u64> {
    let raw = match value {
        Val::Simple(doc) => doc.render(None),
        Val::List(items) => match items.last() {
            Some(Val::Simple(doc)) => doc.render(None),
            _ => String::new(),
        },
        _ => String::new(),
    };
    let trimmed = raw.trim();
    Some(trimmed)
        .filter(|text| text.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|text| text.parse::<u64>().ok())
        .filter(|mib| (1..=MAX_IMAGE_MIB).contains(mib))
        .ok_or_else(|| {
            pdf_err(weavon_ast::join_text!(
                "Invalid pdf-max-image-mib value '",
                trimmed,
                "': expected a whole number of MiB from 1 to ",
                MAX_IMAGE_MIB,
                "."
            ))
        })
}

/// Parses the caller-supplied `pdf-max-pages` template variable.
///
/// Repeated `-V pdf-max-pages=...` flags accumulate as a [`Val::List`], so the
/// last value wins.
pub(super) fn parse_pdf_max_pages_val(value: &Val) -> PdfResult<usize> {
    match value {
        Val::Simple(doc) => parse_pdf_max_pages(&doc.render(None)),
        Val::List(items) => match items.last() {
            Some(Val::Simple(doc)) => parse_pdf_max_pages(&doc.render(None)),
            _ => Err(invalid_max_pages_err()),
        },
        _ => Err(invalid_max_pages_err()),
    }
}
