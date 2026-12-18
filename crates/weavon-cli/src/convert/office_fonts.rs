//! Select the body font for a Word document. Report changes in font
//! metrics and page count when the PDF is ready.

use weavon::ast::Pandoc;
use weavon::{Context, Diagnostic, PathKind, WriterOptions};
use weavon_data::fonts::{OfficeFont, office_font};
use weavon_docx::WordFonts;
use weavon_templates::Val;

/// The font that the PDF uses for the text of a Word file.
pub(super) enum BodyFont {
    /// The `mainfont` of the command line or of the metadata.
    Chosen(String),
    /// The installed open font of the body font of the Word file.
    Open(&'static OfficeFont),
    /// The core font of the PDF engine.
    Core,
}

impl BodyFont {
    fn name(&self) -> &str {
        match self {
            BodyFont::Chosen(name) => name,
            BodyFont::Open(font) => font.open,
            BodyFont::Core => "Arimo",
        }
    }
}

/// The Word fonts of a conversion and the font that the PDF uses for them.
pub(super) struct WordPdf {
    fonts: WordFonts,
    body: BodyFont,
}

/// Chooses the font of the text. A `mainfont` of the command line or of
/// the metadata stays. Otherwise the installed open font of the body font
/// becomes `mainfont`, with its Bold face. Under `--sandbox` the PDF engine
/// reads no font file that the command line does not name, so the core font
/// stays.
pub(super) fn choose(
    fonts: WordFonts,
    doc: &Pandoc,
    writer_options: &mut WriterOptions,
    context: &mut Context,
) -> WordPdf {
    let body = if let Some(name) = chosen_main_font(doc, writer_options) {
        BodyFont::Chosen(name)
    } else if let Some((font, files)) = installed_open_font(&fonts, context) {
        writer_options.variables.insert(
            "mainfont",
            Val::List(files.into_iter().map(Val::text).collect()),
        );
        BodyFont::Open(font)
    } else {
        BodyFont::Core
    };
    WordPdf { fonts, body }
}

fn chosen_main_font(doc: &Pandoc, writer_options: &WriterOptions) -> Option<String> {
    let variable = match writer_options.variables.get("mainfont") {
        Some(Val::List(items)) => items.first().and_then(simple_text),
        Some(value) => simple_text(value),
        None => None,
    };
    variable.or_else(|| {
        doc.meta
            .0
            .get("mainfont")
            .map(|value| weavon_pdf::embedded_font_meta_text(value).trim().to_owned())
            .filter(|text| !text.is_empty())
    })
}

fn simple_text(value: &Val) -> Option<String> {
    match value {
        Val::Simple(doc) => {
            Some(doc.render(None).trim().to_owned()).filter(|text| !text.is_empty())
        }
        _ => None,
    }
}

/// The open font of the body font and the paths of its Regular and Bold
/// files, when both are in the font folder of the user data folder.
fn installed_open_font(
    fonts: &WordFonts,
    context: &mut Context,
) -> Option<(&'static OfficeFont, [String; 2])> {
    if context.host().is_sandboxed() {
        return None;
    }
    let font = office_font(fonts.body.as_deref()?)?;
    let dir = context.state.user_data_dir.clone()?;
    let path = |filename: &str| format!("{}/fonts/{filename}", dir.trim_end_matches('/'));
    let files = [path(font.regular.filename), path(font.bold.filename)];
    files
        .iter()
        .all(|file| context.host().path_kind(file, true).ok() == Some(PathKind::File))
        .then_some((font, files))
}

impl WordPdf {
    /// Reports each Word font that the PDF does not use, and a page count
    /// that differs from the count that Word stored. `whole` is `false` when
    /// the PDF has pages of other PDF files.
    pub(super) fn report(&self, pdf: &[u8], whole: bool, context: &mut Context) {
        let used = self.body.name();
        for font in &self.fonts.fonts {
            if font.eq_ignore_ascii_case(used)
                || office_font(font).is_some_and(|pair| pair.open.eq_ignore_ascii_case(used))
            {
                continue;
            }
            let mut warning = Diagnostic::warning(
                "W_FONT_SUBSTITUTED",
                weavon::ast::join_text!("The PDF uses ", used, " in place of the font ", font, "."),
            );
            if let Some(help) = self.help(font, context) {
                warning = warning.with_help(help);
            }
            context.emit_diagnostic(warning);
        }
        let Some(stored) = self.fonts.pages.filter(|_| whole) else {
            return;
        };
        if let Ok(pages) = weavon_pdf::pdf_page_count(pdf)
            && let Ok(stored) = usize::try_from(stored)
            && pages != stored
        {
            context.emit_diagnostic(Diagnostic::info(
                "W_PAGE_COUNT_DRIFT",
                weavon::ast::join_text!(
                    "The PDF has ",
                    page_count(pages),
                    ". Word stored ",
                    page_count(stored),
                    " for this file."
                ),
            ));
        }
    }

    fn help(&self, font: &str, context: &mut Context) -> Option<String> {
        let open = office_font(font)?;
        let is_body = self
            .fonts
            .body
            .as_deref()
            .is_some_and(|body| body.eq_ignore_ascii_case(font));
        (is_body && matches!(self.body, BodyFont::Core) && !context.host().is_sandboxed()).then(
            || {
                weavon::ast::join_text!(
                    "Run `weavon setup --fonts office` to use ",
                    open.open,
                    ", an open font in place of ",
                    open.office,
                    "."
                )
            },
        )
    }
}

fn page_count(pages: usize) -> String {
    if pages == 1 {
        "1 page".to_owned()
    } else {
        weavon::ast::join_text!(pages, " pages")
    }
}
