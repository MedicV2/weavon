//! The fonts that the text of a Word file names, and the page count that
//! Word stored in the file.

use std::collections::HashMap;

use weavon_archive::xml::{XmlBudget, XmlElement, XmlLimits, XmlNode, XmlOptions};
use weavon_archive::zip::{Archive, ArchiveLimits};
use weavon_ast::SortCold as _;
use weavon_core::ConversionLimits;

/// The Latin fonts of a Word file and its stored page count.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WordFonts {
    /// The font of the default paragraph style, or of the document defaults.
    pub body: Option<String>,
    /// Each font that the text uses, the body font first, once each
    /// (compared without case).
    pub fonts: Vec<String>,
    /// The page count that Word stored in `docProps/app.xml`.
    pub pages: Option<u32>,
}

/// Reads the fonts that a DOCX file names for Latin text: the body font,
/// the fonts of the styles that the text uses, and the fonts of the runs.
/// A style that no text uses adds nothing. A theme font reference gives the
/// typeface of the first theme. Returns `None` for a file that is not a ZIP
/// archive. A part that does not parse adds nothing.
pub fn word_fonts(bytes: &[u8], limits: &ConversionLimits) -> Option<WordFonts> {
    let mut archive = Archive::open(bytes, ArchiveLimits::from_limits(&limits.limits)).ok()?;
    let xml_budget = XmlBudget::new(XmlLimits::from_conversion_limits(limits));
    let mut names: Vec<String> = archive
        .entry_names()
        .into_iter()
        .map(str::to_owned)
        .collect();
    names.sort_cold();
    let mut parse = |name: &str| {
        let bytes = archive.read(name).ok()??;
        let text = String::from_utf8(bytes).ok()?;
        xml_budget.parse(&text, XmlOptions::default()).ok()
    };
    let theme = names
        .iter()
        .find(|name| is_theme_part(name))
        .and_then(|name| parse(name))
        .map(|doc| Theme::read(&doc.root))
        .unwrap_or_default();
    let styles = parse("word/styles.xml")
        .map(|doc| Styles::read(&doc.root, &theme))
        .unwrap_or_default();
    let mut fonts = Fonts::default();
    let body = styles.body();
    if let Some(body) = &body {
        fonts.add(body);
    }
    for name in names.iter().filter(|name| is_text_part(name)) {
        if let Some(doc) = parse(name) {
            fonts.collect(&doc.root, &styles, &theme);
        }
    }
    let pages = parse("docProps/app.xml").and_then(|doc| {
        doc.root
            .child_local("Pages")
            .and_then(|pages| pages.text().trim().parse().ok())
    });
    Some(WordFonts {
        body,
        fonts: fonts.0,
        pages,
    })
}

fn is_theme_part(name: &str) -> bool {
    name.starts_with("word/theme/theme") && name.ends_with(".xml")
}

/// The parts with text: the body, the headers and footers, the notes and
/// the comments.
fn is_text_part(name: &str) -> bool {
    let Some(stem) = name
        .strip_prefix("word/")
        .and_then(|rest| rest.strip_suffix(".xml"))
    else {
        return false;
    };
    let numbered = |prefix: &str| {
        stem.strip_prefix(prefix)
            .is_some_and(|number| number.bytes().all(|byte| byte.is_ascii_digit()))
    };
    weavon_ast::is_name!(stem, "document" | "footnotes" | "endnotes" | "comments")
        || numbered("header")
        || numbered("footer")
}

/// The Latin typefaces of the major (heading) and minor (body) theme fonts.
#[derive(Default)]
struct Theme {
    major: Option<String>,
    minor: Option<String>,
}

impl Theme {
    fn read(root: &XmlElement) -> Self {
        let latin = |scheme: &str| {
            descendants(root)
                .find(|element| element.name.local.as_str() == scheme)
                .and_then(|scheme| scheme.child_local("latin"))
                .and_then(|latin| latin.attr_local("typeface"))
                .and_then(non_empty)
        };
        Self {
            major: latin("majorFont"),
            minor: latin("minorFont"),
        }
    }
}

/// The Latin font that a `w:rFonts` element names: `w:ascii`, then
/// `w:hAnsi`, then the theme font of `w:asciiTheme` or `w:hAnsiTheme`.
fn rfonts_font(rfonts: &XmlElement, theme: &Theme) -> Option<String> {
    for name in ["ascii", "hAnsi"] {
        if let Some(font) = rfonts.attr_local(name).and_then(non_empty) {
            return Some(font);
        }
    }
    ["asciiTheme", "hAnsiTheme"]
        .into_iter()
        .filter_map(|name| rfonts.attr_local(name))
        .find_map(|value| {
            if value.starts_with("major") {
                theme.major.clone()
            } else if value.starts_with("minor") {
                theme.minor.clone()
            } else {
                None
            }
        })
}

fn run_font(properties: &XmlElement, theme: &Theme) -> Option<String> {
    properties
        .child_local("rFonts")
        .and_then(|rfonts| rfonts_font(rfonts, theme))
}

/// One style of `word/styles.xml`.
struct Style {
    based_on: Option<String>,
    font: Option<String>,
}

#[derive(Default)]
struct Styles {
    by_id: HashMap<String, Style>,
    default_paragraph: Option<String>,
    document_default: Option<String>,
}

impl Styles {
    fn read(root: &XmlElement, theme: &Theme) -> Self {
        let document_default = root
            .child_local("docDefaults")
            .and_then(|defaults| defaults.child_local("rPrDefault"))
            .and_then(|default| default.child_local("rPr"))
            .and_then(|properties| run_font(properties, theme));
        let mut styles = Self {
            document_default,
            ..Self::default()
        };
        for style in root.children_local("style") {
            let Some(id) = style.attr_local("styleId") else {
                continue;
            };
            if style.attr_local("type") == Some("paragraph")
                && matches!(style.attr_local("default"), Some("1" | "true"))
            {
                styles.default_paragraph = Some(id.to_owned());
            }
            let font = style
                .child_local("rPr")
                .and_then(|properties| run_font(properties, theme));
            let based_on = style
                .child_local("basedOn")
                .and_then(|based_on| based_on.attr_local("val"))
                .map(str::to_owned);
            styles.by_id.insert(id.to_owned(), Style { based_on, font });
        }
        styles
    }

    /// The font of the style `id` or of the nearest style that it is based
    /// on. A loop of `w:basedOn` ends after each style is seen once.
    fn font(&self, id: &str) -> Option<String> {
        let mut next = Some(id);
        let mut seen = 0;
        while let Some(id) = next {
            let style = self.by_id.get(id)?;
            if style.font.is_some() || seen > self.by_id.len() {
                return style.font.clone();
            }
            seen += 1;
            next = style.based_on.as_deref();
        }
        None
    }

    fn body(&self) -> Option<String> {
        self.default_paragraph
            .as_deref()
            .and_then(|id| self.font(id))
            .or_else(|| self.document_default.clone())
    }
}

/// The fonts in the order that the text names them.
#[derive(Default)]
struct Fonts(Vec<String>);

impl Fonts {
    fn add(&mut self, font: &str) {
        if !self.0.iter().any(|known| known.eq_ignore_ascii_case(font)) {
            self.0.push(font.to_owned());
        }
    }

    fn collect(&mut self, root: &XmlElement, styles: &Styles, theme: &Theme) {
        for element in descendants(root) {
            let font = weavon_ast::match_name! { element.name.local.as_str(),
                "rFonts" => rfonts_font(element, theme),
                "pStyle" | "rStyle" | "tblStyle" => {
                    element.attr_local("val").and_then(|id| styles.font(id))
                },
                _ => None,
            };
            if let Some(font) = font {
                self.add(&font);
            }
        }
    }
}

fn non_empty(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// Each element below `root`, depth first, in document order.
fn descendants(root: &XmlElement) -> impl Iterator<Item = &XmlElement> {
    let mut stack: Vec<&XmlElement> = vec![root];
    std::iter::from_fn(move || {
        let element = stack.pop()?;
        stack.extend(element.children.iter().rev().filter_map(|node| match node {
            XmlNode::Element(child) => Some(child),
            XmlNode::Text(_) => None,
        }));
        Some(element)
    })
    .skip(1)
}

#[cfg(test)]
mod tests {
    use weavon_archive::zip::ArchiveWriter;

    use super::*;

    const W: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;

    fn docx(parts: &[(&str, String)]) -> Vec<u8> {
        let mut zip = ArchiveWriter::new();
        for (name, text) in parts {
            zip.write_deflated(name, text.as_bytes()).unwrap();
        }
        zip.finish().unwrap()
    }

    fn read(parts: &[(&str, String)]) -> WordFonts {
        word_fonts(&docx(parts), &ConversionLimits::default()).unwrap()
    }

    fn theme() -> String {
        r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:themeElements><a:fontScheme name="Office"><a:majorFont><a:latin typeface="Calibri Light"/></a:majorFont><a:minorFont><a:latin typeface="Calibri"/></a:minorFont></a:fontScheme></a:themeElements></a:theme>"#.to_owned()
    }

    fn styles() -> String {
        format!(
            r#"<w:styles {W}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:asciiTheme="minorHAnsi" w:hAnsiTheme="minorHAnsi"/></w:rPr></w:rPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Heading1"><w:basedOn w:val="Normal"/><w:rPr><w:rFonts w:asciiTheme="majorHAnsi"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Heading2"><w:basedOn w:val="Heading1"/></w:style><w:style w:type="paragraph" w:styleId="Unused"><w:rPr><w:rFonts w:ascii="Unused Font"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="Loop"><w:basedOn w:val="Loop"/></w:style></w:styles>"#
        )
    }

    fn document(body: &str) -> String {
        format!(r#"<w:document {W}><w:body>{body}</w:body></w:document>"#)
    }

    #[test]
    fn the_fonts_are_the_body_font_then_the_fonts_of_the_text() {
        let fonts = read(&[
            ("word/theme/theme1.xml", theme()),
            ("word/styles.xml", styles()),
            (
                "word/document.xml",
                document(
                    r#"<w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:rPr><w:rFonts w:ascii="Georgia" w:hAnsi="Georgia"/></w:rPr><w:t>a</w:t></w:r><w:r><w:rPr><w:rFonts w:hAnsi="Times New Roman" w:eastAsia="MS Mincho"/></w:rPr></w:r><w:r><w:rPr><w:rFonts w:ascii="georgia"/></w:rPr></w:r></w:p><w:p><w:pPr><w:pStyle w:val="Loop"/></w:pPr></w:p>"#,
                ),
            ),
            (
                "word/footer2.xml",
                format!(r#"<w:ftr {W}><w:p><w:r><w:rPr><w:rFonts w:ascii="Arial"/></w:rPr></w:r></w:p></w:ftr>"#),
            ),
            (
                "docProps/app.xml",
                r#"<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties"><Pages> 12 </Pages></Properties>"#.to_owned(),
            ),
        ]);
        assert_eq!(fonts.body.as_deref(), Some("Calibri"));
        assert_eq!(
            fonts.fonts,
            [
                "Calibri",
                "Calibri Light",
                "Georgia",
                "Times New Roman",
                "Arial"
            ]
        );
        assert_eq!(fonts.pages, Some(12));
    }

    #[test]
    fn a_file_with_no_styles_and_no_runs_names_no_font() {
        let fonts = read(&[("word/document.xml", document("<w:p/>"))]);
        assert_eq!(fonts, WordFonts::default());
        assert_eq!(word_fonts(b"not a zip", &ConversionLimits::default()), None);
    }
}
