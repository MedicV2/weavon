use super::*;

/// Returns `true` for a path of a TrueType or OpenType font file.
/// The template variables and metadata fields that name font files for the
/// embedded engine, in the order of the fallback chain: `mainfont` (the
/// main face; a collection also gives its bold face), `monofont` (the
/// monospaced face), `CJKmainfont` and `pdf-font` (fallback faces).
pub const EMBEDDED_FONT_FIELDS: [&str; 4] = ["mainfont", "monofont", "CJKmainfont", "pdf-font"];

/// The font file extensions that the embedded engine reads.
pub(super) const FONT_EXTENSIONS: [&str; 4] = [".ttf", ".otf", ".ttc", ".otc"];

/// Reads a font file value: a path that ends with `.ttf`, `.otf`, `.ttc`
/// or `.otc` (in any case), and for a collection an optional `#N` face
/// index, for example `msyh.ttc#1`. A value without such an extension, for
/// example the font name `Noto Serif`, is not a file.
pub(super) fn font_file(value: &str) -> Option<FontFile> {
    let is_font = |path: &str| {
        let lower = path.to_ascii_lowercase();
        FONT_EXTENSIONS.iter().any(|ext| lower.ends_with(ext))
    };
    if let Some((path, index)) = value.rsplit_once('#')
        && !index.is_empty()
        && index.len() <= 5
        && index.bytes().all(|b| b.is_ascii_digit())
        && is_font(path)
        && let Ok(index) = index.parse()
    {
        return Some(FontFile {
            path: path.to_owned(),
            index: Some(index),
            lang: None,
        });
    }
    is_font(value).then(|| FontFile {
        path: value.to_owned(),
        index: None,
        lang: None,
    })
}

/// Returns the path of the font file that a value of one of
/// [`EMBEDDED_FONT_FIELDS`] names, as the embedded engine reads it: the
/// spaces are normalized and a `#N` face index is removed. Returns `None`
/// for a value that is not a font file, for example a font name.
///
/// A host that limits file access, such as the `--sandbox` host of the
/// command line, uses this function to permit the font files that the
/// caller names.
///
/// ```
/// use weavon_pdf::embedded_font_path;
///
/// assert_eq!(embedded_font_path("/fonts/msyh.ttc#1").as_deref(), Some("/fonts/msyh.ttc"));
/// assert_eq!(embedded_font_path("Noto Serif"), None);
/// ```
pub fn embedded_font_path(value: &str) -> Option<String> {
    let clean = clean_texts(vec![value.to_owned()]).into_iter().next()?;
    font_file(&clean).map(|file| file.path)
}

/// Returns the paths of the font packs that the embedded engine reads from
/// the user data folder (`<dir>/fonts/<pack>`), in fallback order.
pub fn embedded_font_pack_paths(user_data_dir: &str) -> Vec<String> {
    font::font_pack_paths(user_data_dir)
}

/// The most distinct `font-family` names that one document may collect
/// before resolution.
pub(super) const MAX_CSS_FAMILY_NAMES: usize = 64;

/// The CSS `font-family` names of the style sheet and of the inline `style`
/// attributes in the document, in first-seen order. A generic family and a
/// CSS-wide keyword stay out.
pub(super) fn css_family_names(doc: &Pandoc, sheet: &css::Sheet) -> Vec<String> {
    use weavon_ast::walk::{Visitor, query};

    struct Collector {
        names: Vec<String>,
        seen: std::collections::HashSet<String>,
    }

    impl Collector {
        fn attr(&mut self, attr: &weavon_ast::Attr) {
            let Some(value) = attr.get("style") else {
                return;
            };
            let Some(family) = css::inline_style(value).family else {
                return;
            };
            for name in family.literals() {
                if self.seen.insert(name.to_ascii_lowercase()) {
                    self.names.push(name.to_owned());
                }
            }
        }

        fn rows(&mut self, rows: &[weavon_ast::Row]) {
            for row in rows {
                self.attr(&row.attr);
                for cell in &row.cells {
                    self.attr(&cell.attr);
                }
            }
        }

        fn table(&mut self, table: &weavon_ast::Table) {
            self.attr(&table.attr);
            self.attr(&table.head.attr);
            self.rows(&table.head.rows);
            for body in &table.bodies {
                self.attr(&body.attr);
                self.rows(&body.head);
                self.rows(&body.body);
            }
            self.attr(&table.foot.attr);
            self.rows(&table.foot.rows);
        }
    }

    impl Visitor for Collector {
        fn inline(&mut self, inline: &Inline) {
            match inline {
                Inline::Code(content) => self.attr(&content.0),
                Inline::Link(content) => self.attr(&content.0),
                Inline::Image(content) => self.attr(&content.0),
                Inline::Span(content) => self.attr(&content.0),
                Inline::RawInline(content) if inline_html::is_html(&content.0.0) => {
                    for event in inline_html::events(&content.1) {
                        if let inline_html::Event::Open(_, inline_html::Tag::Span(attr)) = event {
                            self.attr(&attr);
                        }
                    }
                }
                _ => {}
            }
        }

        fn block(&mut self, block: &Block) {
            match block {
                Block::CodeBlock(content) => self.attr(&content.0),
                Block::Header(content) => self.attr(&content.1),
                Block::Figure(content) => self.attr(&content.0),
                Block::Div(content) => self.attr(&content.0),
                Block::Table(table) => self.table(table),
                _ => {}
            }
        }
    }

    let names = sheet.font_family_names();
    let mut collector = Collector {
        seen: names
            .iter()
            .map(|name| name.trim().to_ascii_lowercase())
            .collect(),
        names,
    };
    query(doc, &mut collector);
    collector.names.truncate(MAX_CSS_FAMILY_NAMES);
    collector.names
}

pub(super) fn settings(
    options: &EmbeddedPdfOptions,
    default_page: &css::PageRule,
) -> PdfResult<layout::Settings> {
    let invalid = |message: &str| Err(pdf_err(message));
    let (width, height) = options.page_size.dimensions();
    let in_range =
        |value: f64, low: f64, high: f64| value.is_finite() && (low..=high).contains(&value);
    if !in_range(width, 72.0, 14_400.0) || !in_range(height, 72.0, 14_400.0) {
        return invalid("The page width and height must be from 72 to 14400 points.");
    }
    let margin = options.margin_pt;
    if !margin.is_finite() || margin < 0.0 {
        return invalid(
            "The margins must leave at least 72 points of width and height for the content.",
        );
    }
    let top = default_page.margin_top.unwrap_or(margin);
    let right = default_page.margin_right.unwrap_or(margin);
    let bottom = default_page.margin_bottom.unwrap_or(margin);
    let left = default_page.margin_left.unwrap_or(margin);
    if !top.is_finite()
        || !right.is_finite()
        || !bottom.is_finite()
        || !left.is_finite()
        || top < 0.0
        || right < 0.0
        || bottom < 0.0
        || left < 0.0
        || width - left - right < 72.0
        || height - top - bottom < 72.0
    {
        return invalid(
            "The margins must leave at least 72 points of width and height for the content.",
        );
    }
    if !in_range(options.font_size_pt, 4.0, 96.0) {
        return invalid("The font size must be from 4 to 96 points.");
    }
    if !in_range(options.line_height, 1.0, 3.0) {
        return invalid("The line height must be from 1.0 to 3.0.");
    }
    if !(1..=MAX_EMBEDDED_MAX_PAGES).contains(&options.max_pages) {
        return Err(pdf_err(weavon_ast::join_text!(
            "The page limit must be from 1 to ",
            MAX_EMBEDDED_MAX_PAGES,
            "."
        )));
    }
    if !(1..=2).contains(&options.columns) {
        return invalid("The column count must be 1 or 2.");
    }
    let headings = std::array::from_fn(|index| {
        let size = layout::HEADING_SIZES[index] * options.font_size_pt / 11.0;
        layout::HeadingStyle {
            size,
            line_height: 1.25,
            before: size * 0.9,
            after: size * 0.45,
            color: layout::HEADING,
            family: None,
            align: layout::Align::Start,
            break_before: None,
            break_after: None,
            string_set: None,
        }
    });
    Ok(layout::Settings {
        width,
        height,
        margin,
        font_size: options.font_size_pt,
        line_height: options.line_height,
        page_numbers: options.page_numbers,
        max_pages: options.max_pages,
        columns: options.columns,
        header: [None, None],
        footer: [None, None],
        headings,
        color: layout::TEXT,
        heading_break: 0,
        fallback: PdfFallbackMode::Off,
        macros: Macros::default(),
        preamble: String::new(),
        pdfa: false,
        image_mib: None,
        text_align: layout::Align::Justify,
        dir: None,
        hyphens: hyphen::Hyphens::Auto,
        lang: Some(hyphen::HyphenLang::EnUs),
        notes_title: None,
        notes: layout::NotePlacement::Endnotes,
        protrusion: true,
        expansion: true,
        text_autospace: cjk::TextAutospace::Normal,
        text_spacing_trim: cjk::TextSpacingTrim::Normal,
        line_break: weavon_font::LineBreakStrictness::Normal,
        word_break: weavon_font::WordBreak::Normal,
        text_indent: 0.0,
        text_emphasis: None,
        sheet: css::Sheet::default(),
        table_of_contents: options.table_of_contents,
        toc_depth: options.toc_depth.clamp(1, 6),
        number_sections: options.number_sections,
        number_offset: options.number_offset.clone(),
        table_caption_position: options.table_caption_position,
        figure_caption_position: options.figure_caption_position,
        list_of_figures: options.list_of_figures,
        list_of_tables: options.list_of_tables,
        prepend_pages: 0,
        append_pages: 0,
        has_bates: false,
        highlight_style: None,
        highlight_registry: None,
        source: SourceLayout::default(),
        html: html::HtmlTables::default(),
    })
}

/// Resolves the requested highlight style name or KDE `.theme` JSON file.
pub(super) fn load_highlight_style(
    name: Option<&str>,
    preloaded: Option<&LoadedFile>,
    context: &mut Context,
) -> PdfResult<Option<HighlightStyle>> {
    let Some(raw) = name else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    if trimmed.eq_ignore_ascii_case("default") || trimmed.eq_ignore_ascii_case("idiomatic") {
        return Ok(HighlightStyle::builtin("pygments"));
    }
    if let Some(style) = HighlightStyle::builtin(trimmed) {
        return Ok(Some(style));
    }
    let owned;
    let bytes: &[u8] = if let Some(file) = preloaded
        && file.path == trimmed
    {
        &file.bytes
    } else {
        owned = context
            .read_file_limited(trimmed, MAX_THEME_BYTES)
            .map_err(|_| {
                pdf_err(weavon_ast::join_text!(
                    "Could not read highlighting theme ",
                    trimmed,
                    "."
                ))
            })?;
        &owned
    };
    let text = std::str::from_utf8(bytes).map_err(|_| {
        pdf_err(weavon_ast::join_text!(
            "Could not read highlighting theme ",
            trimmed,
            "."
        ))
    })?;
    HighlightStyle::from_json(text).map(Some).map_err(|_| {
        pdf_err(weavon_ast::join_text!(
            "Could not read highlighting theme ",
            trimmed,
            "."
        ))
    })
}

pub(super) fn resolve_standards(
    options: &EmbeddedPdfOptions,
    lookup: &dyn Fn(&str) -> Vec<String>,
    context: &mut Context,
) -> (Vec<PdfStandard>, bool) {
    match &options.standards {
        Some(standards) => (standards.clone(), true),
        None => {
            let names = lookup("pdf-standard");
            let parsed: Vec<PdfStandard> = names
                .iter()
                .flat_map(|text| {
                    text.split([',', ' '])
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                })
                .filter(|name| !name.is_empty() && !name.eq_ignore_ascii_case("none"))
                .filter_map(|name| {
                    let standard = PdfStandard::parse(&name);
                    if standard.is_none() {
                        warn_help(
                            context,
                            "W_PDF_STANDARD_UNSUPPORTED",
                            weavon_ast::join_text!(
                                "The embedded PDF engine does not support the standard ",
                                name,
                                "."
                            ),
                            "Use pdfa-2b, pdfa-2u or pdfua-1.",
                        );
                    }
                    standard
                })
                .collect();
            if names.is_empty() {
                (PdfStandard::defaults(), false)
            } else {
                (parsed, true)
            }
        }
    }
}

pub(super) fn check_attachment_standards(
    standards: &mut Vec<PdfStandard>,
    explicit_standards: bool,
    context: &mut Context,
) -> PdfResult<()> {
    if explicit_standards && standards.contains(&PdfStandard::Ua1) {
        return Err(pdf_err(
            "PDF/UA-1 (--pdf-standard=pdfua-1) cannot be combined with --pdf-prepend or --pdf-append because imported pages do not preserve full /StructTreeRoot and /ParentTree remapping.",
        ));
    }
    if !explicit_standards {
        // Do not emit an invalid PDF/UA-1 claim when external pages are assembled.
        standards.retain(|std| *std != PdfStandard::Ua1);
    }
    warn_help_str(
        context,
        "W_PDF_ASSEMBLY_UNTAGGED",
        "PDF/UA-1 structure tags are omitted on assembled PDFs (--pdf-prepend/--pdf-append) because imported pages do not preserve full /StructTreeRoot remapping.",
        "Remove --pdf-prepend/--pdf-append when a tagged PDF/UA-1 document is required.",
    );
    Ok(())
}

pub(super) fn resolve_fallback(
    options: &EmbeddedPdfOptions,
    lookup: &dyn Fn(&str) -> Vec<String>,
    context: &mut Context,
) -> PdfFallbackMode {
    options
        .fallback
        .or_else(|| {
            context
                .trusted_pdf_fallback()
                .and_then(PdfFallbackMode::parse)
        })
        .unwrap_or_else(|| {
            if !lookup("pdf-fallback").is_empty() {
                warn_help_str(
                    context,
                    "W_PDF_FALLBACK_UNTRUSTED",
                    "Document metadata cannot enable the external LaTeX fallback, so the engine ignores pdf-fallback.",
                    "Use --pdf-fallback=fragment or --pdf-fallback=document, or set pdf-fallback in a weavon.yaml that you trust with 'weavon trust'.",
                );
            }
            PdfFallbackMode::Off
        })
}

pub(super) fn check_preamble(
    preamble: &latex_boundary::Preamble,
    doc: &Pandoc,
    fallback: PdfFallbackMode,
    context: &mut Context,
) -> PdfResult<()> {
    for name in &preamble.unsupported {
        warn_help(
            context,
            "W_PDF_LATEX_PACKAGE_UNSUPPORTED",
            weavon_ast::join_text!(
                "The embedded PDF engine does not support the LaTeX package ",
                name,
                " and skips it."
            ),
            "Use --pdf-fallback=document or an external engine, for example --pdf-engine=lualatex.",
        );
    }
    if fallback == PdfFallbackMode::Document && latex_boundary::needs_engine(doc, preamble) {
        warn_help_str(
            context,
            "W_PDF_FALLBACK_DOCUMENT",
            "The document has raw LaTeX that the embedded PDF engine cannot typeset, so it needs an external LaTeX engine.",
            "Convert the document with --pdf-engine=lualatex, xelatex or pdflatex.",
        );
        return Err(pdf_err(weavon_ast::join_text!(
            PDF_FALLBACK_DOCUMENT_CODE,
            ": the document needs an external LaTeX engine."
        )));
    }
    Ok(())
}

pub(super) fn apply_preamble_page(
    options: &mut EmbeddedPdfOptions,
    preamble: &latex_boundary::Preamble,
) {
    let defaults = EmbeddedPdfOptions::default();
    if options.margin_pt == defaults.margin_pt
        && let Some(margin) = preamble.margin
    {
        options.margin_pt = margin;
    }
    if options.page_size == defaults.page_size
        && let Some(size) = preamble.page_size
    {
        options.page_size = size;
    }
    if preamble.landscape {
        options.page_size = options.page_size.landscape();
    }
}

pub(super) fn document_css(
    options: &EmbeddedPdfOptions,
    lookup: &dyn Fn(&str) -> Vec<String>,
    doc: &Pandoc,
    native: bool,
    context: &mut Context,
) -> String {
    let mut css = options
        .css
        .clone()
        .or_else(|| lookup("pdf-css").into_iter().next())
        .unwrap_or_default();
    if native && !css.contains('{') && css.trim().to_ascii_lowercase().ends_with(".css") {
        let path = css.trim().to_owned();
        css = match context.read_file_limited(&path, 1 << 20) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(_) => {
                context.emit_diagnostic(Diagnostic::warning(
                    "W_PDF_CSS_UNAVAILABLE",
                    weavon_ast::join_text!(
                        "The embedded PDF engine cannot read the style sheet ",
                        path,
                        "."
                    ),
                ));
                String::new()
            }
        };
    }
    for block in &doc.blocks {
        if let Block::RawBlock(b) = block
            && inline_html::is_html(&b.0.0)
            && let Some(start) = b.1.find("<style")
            && let Some(open) = b.1.get(start..).and_then(|s| s.find('>'))
            && let Some(end) = b.1.find("</style>")
            && let Some(inner) = b.1.get(start + open + 1..end)
        {
            css.push('\n');
            css.push_str(inner);
        }
    }
    css
}

pub(super) fn apply_sheet_options(
    options: &mut EmbeddedPdfOptions,
    sheet: &css::Sheet,
    lookup: &dyn Fn(&str) -> Vec<String>,
    flag: &dyn Fn(&str) -> Option<String>,
) {
    if let Some(size) = sheet.page_size {
        let (w, h) = size.dimensions();
        if w.is_finite()
            && (72.0..=14_400.0).contains(&w)
            && h.is_finite()
            && (72.0..=14_400.0).contains(&h)
        {
            options.page_size = size;
        }
    }
    if let Some(size) = sheet.body.font_size {
        options.font_size_pt = size.resolve(options.font_size_pt);
    }
    if let Some(height) = sheet.body.line_height {
        options.line_height = height;
    }
    if let Some(columns) = sheet.body.columns {
        options.columns = columns;
    }
    if let Some(columns) = lookup("pdf-columns")
        .into_iter()
        .chain(lookup("columns"))
        .find_map(|text| text.trim().parse::<usize>().ok())
    {
        options.columns = columns;
    }

    if !options.table_of_contents
        && flag("toc")
            .or_else(|| flag("table-of-contents"))
            .and_then(|v| css::parse_bool_flag(&v))
            == Some(true)
    {
        options.table_of_contents = true;
    }
    if !options.number_sections
        && flag("numbersections")
            .or_else(|| flag("number-sections"))
            .and_then(|v| css::parse_bool_flag(&v))
            == Some(true)
    {
        options.number_sections = true;
    }
    if let Some(depth) = lookup("toc-depth")
        .into_iter()
        .find_map(|text| text.trim().parse::<usize>().ok())
    {
        options.toc_depth = depth.clamp(1, 6);
    }
}

pub(super) fn apply_typography(
    settings: &mut layout::Settings,
    sheet: &css::Sheet,
    flag: &dyn Fn(&str) -> Option<String>,
    font_size_pt: f64,
) {
    if let Some(align) = sheet.para.text_align.or(sheet.body.text_align) {
        settings.text_align = align;
    }
    if let Some(hyphens) = sheet.para.hyphens.or(sheet.body.hyphens) {
        settings.hyphens = hyphens;
    }
    if let Some(protrusion) = sheet.para.protrusion.or(sheet.body.protrusion) {
        settings.protrusion = protrusion;
    }
    if let Some(expansion) = sheet.para.expansion.or(sheet.body.expansion) {
        settings.expansion = expansion;
    }
    if let Some(align) = flag("text-align")
        .or_else(|| flag("pdf-align"))
        .and_then(|v| layout::Align::parse(&v))
    {
        settings.text_align = align;
    }
    if let Some(hyphens) = flag("hyphens")
        .or_else(|| flag("hyphenate"))
        .and_then(|v| hyphen::Hyphens::parse(&v))
    {
        settings.hyphens = hyphens;
    }
    if let Some(microtype) = flag("microtype")
        .or_else(|| flag("pdf-microtype"))
        .and_then(|v| css::parse_bool_flag(&v))
    {
        settings.protrusion = microtype;
        settings.expansion = microtype;
    }
    if let Some(protrusion) = flag("hanging-punctuation")
        .or_else(|| flag("protrusion"))
        .and_then(|v| css::parse_bool_flag(&v))
    {
        settings.protrusion = protrusion;
    }
    if let Some(expansion) = flag("font-expansion")
        .or_else(|| flag("expansion"))
        .and_then(|v| css::parse_bool_flag(&v))
    {
        settings.expansion = expansion;
    }
    if let Some(autospace) = sheet.para.text_autospace.or(sheet.body.text_autospace) {
        settings.text_autospace = autospace;
    }
    if let Some(autospace) = flag("text-autospace").and_then(|v| cjk::TextAutospace::parse(&v)) {
        settings.text_autospace = autospace;
    }
    if let Some(trim) = sheet
        .para
        .text_spacing_trim
        .or(sheet.body.text_spacing_trim)
    {
        settings.text_spacing_trim = trim;
    }
    if let Some(trim) = flag("text-spacing-trim").and_then(|v| cjk::TextSpacingTrim::parse(&v)) {
        settings.text_spacing_trim = trim;
    }
    if let Some(lb) = sheet.para.line_break.or(sheet.body.line_break) {
        settings.line_break = lb;
    }
    if let Some(lb) = flag("line-break").and_then(|v| cjk::parse_line_break(&v)) {
        settings.line_break = lb;
    }
    if let Some(wb) = sheet.para.word_break.or(sheet.body.word_break) {
        settings.word_break = wb;
    }
    if let Some(wb) = flag("word-break").and_then(|v| cjk::parse_word_break(&v)) {
        settings.word_break = wb;
    }
    if let Some(indent) = sheet.para.text_indent.or(sheet.body.text_indent) {
        settings.text_indent = indent.resolve(font_size_pt);
    }
    if let Some(em) = sheet.para.text_emphasis.or(sheet.body.text_emphasis) {
        settings.text_emphasis = em;
    }
    if let Some(color) = sheet.body.color {
        settings.color = color;
    }
}

pub(super) fn apply_heading_rules(
    settings: &mut layout::Settings,
    sheet: &css::Sheet,
    font_size_pt: f64,
) {
    for (style, rule) in settings.headings.iter_mut().zip(&sheet.headings) {
        let base = font_size_pt;
        if let Some(size) = rule.font_size {
            style.size = size.resolve(base);
            style.before = style.size * 0.9;
            style.after = style.size * 0.45;
        }
        if let Some(height) = rule.line_height {
            style.line_height = height;
        }
        if let Some(top) = rule.margin_top {
            style.before = top.resolve(style.size);
        }
        if let Some(bottom) = rule.margin_bottom {
            style.after = bottom.resolve(style.size);
        }
        if let Some(color) = rule.color {
            style.color = color;
        }
        if let Some(family) = &rule.family {
            style.family = Some(family.clone());
        }
        if let Some(align) = rule.text_align {
            style.align = match align {
                layout::Align::Justify => layout::Align::Start,
                other => other,
            };
        }
        style.break_before = rule.break_before;
        style.break_after = rule.break_after;
        style.string_set = rule.string_set.clone();
    }
}

pub(super) fn explicit_fonts(
    lookup: &dyn Fn(&str) -> Vec<String>,
    cjk: Option<font::CjkLang>,
    native: bool,
    context: &mut Context,
) -> Vec<(Role, FontFile)> {
    let mut explicit = Vec::new();
    for name in EMBEDDED_FONT_FIELDS {
        let role = match name {
            "mainfont" => Role::Main,
            "monofont" => Role::Mono,
            _ => Role::Fallback,
        };
        let inherit_cjk_lang = name == "CJKmainfont";
        for value in lookup(name) {
            if let Some(mut file) = font_file(&value) {
                if inherit_cjk_lang && file.index.is_none() && file.lang.is_none() {
                    file.lang = cjk;
                }
                explicit.push((role, file));
            } else if value.contains('/') || value.contains('\\') || value.starts_with('.') {
                explicit.push((
                    role,
                    FontFile {
                        path: value,
                        index: None,
                        lang: if inherit_cjk_lang { cjk } else { None },
                    },
                ));
            } else if font::is_bundled_core_family(role, &value) {
                // Already bundled as the engine's core font for this role (works under --sandbox).
            } else if let Some(mut resolved) = font::resolve_system_font_family(context, &value) {
                if inherit_cjk_lang && resolved.index.is_none() && resolved.lang.is_none() {
                    resolved.lang = cjk;
                }
                explicit.push((role, resolved));
            } else if native {
                let help = if context.host().is_sandboxed() {
                    "With --sandbox, pass a TrueType or OpenType font file path (for example `-V mainfont=/path/font.ttf`)."
                } else {
                    "Install the font or pass a TrueType/OpenType font file path (.ttf, .otf, .ttc, .otc)."
                };
                warn_help(
                    context,
                    "W_PDF_FONT_UNAVAILABLE",
                    weavon_ast::join_text!(
                        "The embedded PDF engine cannot resolve ",
                        name,
                        "='",
                        value,
                        "'. It uses the core fonts."
                    ),
                    help,
                );
            }
        }
    }
    explicit
}

pub(super) fn first_text(
    value: Option<&String>,
    lookup: &dyn Fn(&str) -> Vec<String>,
    key: &str,
) -> Option<String> {
    value
        .cloned()
        .or_else(|| lookup(key).into_iter().next())
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
}

pub(super) fn parse_bates(bates_raw: Option<&str>) -> PdfResult<Option<BatesSpec>> {
    Ok(match bates_raw {
        Some(raw) => Some(BatesSpec::parse(raw).ok_or_else(|| {
            pdf_err(weavon_ast::join_text!(
                "Invalid pdf-bates specification '",
                raw,
                "': expected a trailing integer such as CASE-000001."
            ))
        })?),
        None => None,
    })
}

pub(super) fn apply_running_texts(
    settings: &mut layout::Settings,
    options: &EmbeddedPdfOptions,
    info: &DocInfo,
) {
    let title = info.title.clone().unwrap_or_default();
    let running = |text: &Option<String>| text.as_ref().map(|text| text.replace("{title}", &title));
    settings.header = [
        running(&options.header_left),
        running(&options.header_right),
    ];
    settings.footer = [
        running(&options.footer_left),
        running(&options.footer_right),
    ];
}
