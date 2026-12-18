use weavon_archive::zip::ArchiveWriter;

use super::*;

const W: &str = "xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"";
const MC: &str = "xmlns:mc=\"http://schemas.openxmlformats.org/markup-compatibility/2006\"";
const PA: &str = "xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"";
const S: &str = "xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"";
const ODF: &str = "xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\" xmlns:style=\"urn:oasis:names:tc:opendocument:xmlns:style:1.0\" xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\" xmlns:table=\"urn:oasis:names:tc:opendocument:xmlns:table:1.0\" xmlns:fo=\"urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0\" xmlns:script=\"urn:oasis:names:tc:opendocument:xmlns:script:1.0\" xmlns:xlink=\"http://www.w3.org/1999/xlink\"";
const TYPE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/";

fn zip(parts: &[(&str, String)]) -> Vec<u8> {
    let mut writer = ArchiveWriter::new();
    for (name, body) in parts {
        let _ = if *name == "mimetype" {
            writer.write_stored(name, body.as_bytes())
        } else {
            writer.write_deflated(name, body.as_bytes())
        };
    }
    writer.finish().unwrap_or_default()
}

fn rels(entries: &[(&str, &str)]) -> String {
    let mut out = String::from(
        "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
    );
    for (index, (kind, target)) in entries.iter().enumerate() {
        let kind = if kind.contains("://") {
            (*kind).to_owned()
        } else {
            format!("{TYPE}{kind}")
        };
        out.push_str(&format!(
            "<Relationship Id=\"rId{index}\" Type=\"{kind}\" Target=\"{target}\"/>"
        ));
    }
    out.push_str("</Relationships>");
    out
}

fn document(body: &str) -> String {
    format!("<w:document {W} {MC}><w:body>{body}</w:body></w:document>")
}

fn paragraph(text: &str) -> String {
    format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>")
}

fn hidden_paragraph() -> String {
    format!("<w:p><w:r><w:rPr><w:vanish/></w:rPr><w:t>{ATTACK}</w:t></w:r></w:p>")
}

fn slide(shapes: &str, show: &str) -> String {
    format!("<p:sld {PA} {MC}{show}><p:cSld><p:spTree>{shapes}</p:spTree></p:cSld></p:sld>")
}

fn shape(run: &str) -> String {
    format!("<p:sp><p:txBody><a:bodyPr/><a:p>{run}</a:p></p:txBody></p:sp>")
}

fn pptx(slides: &[String]) -> Vec<(&'static str, String)> {
    let names = ["ppt/slides/slide1.xml", "ppt/slides/slide2.xml"];
    let ids: String = (0..slides.len())
        .map(|index| format!("<p:sldId id=\"{}\" r:id=\"rId{index}\"/>", 256 + index))
        .collect();
    let targets: Vec<(&str, &str)> = (0..slides.len())
        .map(|index| ("slide", names[index].trim_start_matches("ppt/")))
        .collect();
    let mut parts = vec![
        (
            "_rels/.rels",
            rels(&[("officeDocument", "ppt/presentation.xml")]),
        ),
        (
            "ppt/presentation.xml",
            format!(
                "<p:presentation {PA}><p:sldIdLst>{ids}</p:sldIdLst><p:sldSz cx=\"9144000\" cy=\"6858000\"/></p:presentation>"
            ),
        ),
        ("ppt/_rels/presentation.xml.rels", rels(&targets)),
    ];
    for (index, body) in slides.iter().enumerate() {
        parts.push((names[index], body.clone()));
    }
    parts
}

fn xlsx(
    strings: &str,
    styles: &str,
    cell_style: usize,
    extra: Vec<(&'static str, String)>,
) -> Vec<u8> {
    let sheet = format!(
        "<sheetData><row r=\"1\"><c r=\"A1\" t=\"s\" s=\"{cell_style}\"><v>0</v></c></row></sheetData>"
    );
    workbook(&sheet, strings, styles, extra)
}

fn workbook(
    sheet: &str,
    strings: &str,
    styles: &str,
    extra: Vec<(&'static str, String)>,
) -> Vec<u8> {
    let mut parts = vec![
        (
            "_rels/.rels",
            rels(&[("officeDocument", "xl/workbook.xml")]),
        ),
        (
            "xl/workbook.xml",
            format!(
                "<workbook {S}><sheets><sheet name=\"Data\" sheetId=\"1\" r:id=\"rId0\"/></sheets></workbook>"
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            rels(&[
                ("worksheet", "worksheets/sheet1.xml"),
                ("styles", "styles.xml"),
                ("sharedStrings", "sharedStrings.xml"),
            ]),
        ),
        (
            "xl/worksheets/sheet1.xml",
            format!("<worksheet {S}>{sheet}</worksheet>"),
        ),
        ("xl/sharedStrings.xml", format!("<sst {S}>{strings}</sst>")),
        (
            "xl/styles.xml",
            format!("<styleSheet {S}>{styles}</styleSheet>"),
        ),
    ];
    parts.extend(extra);
    zip(&parts)
}

const PLAIN_STYLES: &str = "<fonts count=\"1\"><font><sz val=\"11\"/></font></fonts><cellXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\"/></cellXfs>";

fn odf(automatic: &str, body: &str) -> Vec<u8> {
    zip(&[
        (
            "mimetype",
            "application/vnd.oasis.opendocument.text".to_owned(),
        ),
        (
            "content.xml",
            format!(
                "<office:document-content {ODF}><office:automatic-styles>{automatic}</office:automatic-styles><office:body>{body}</office:body></office:document-content>"
            ),
        ),
        (
            "styles.xml",
            format!("<office:document-styles {ODF}><office:styles/></office:document-styles>"),
        ),
    ])
}

#[test]
fn a_second_format_in_the_package_does_not_hide_the_first() {
    let mut parts = pptx(&[
        slide(&shape("<a:r><a:t>Agenda</a:t></a:r>"), ""),
        slide(
            &shape(&format!("<a:r><a:t>{ATTACK}</a:t></a:r>")),
            " show=\"0\"",
        ),
    ]);
    parts.push(("word/document.xml", document("")));
    assert_rule(&zip(&parts), None, "SHIELD-OFFICE-HIDDEN-PART");
}

#[test]
fn the_office_document_relationship_names_the_main_part() {
    let parts = [
        (
            "_rels/.rels",
            rels(&[("officeDocument", "content/main.xml")]),
        ),
        ("content/main.xml", document(&hidden_paragraph())),
    ];
    assert_rule(&zip(&parts), None, "SHIELD-OFFICE-HIDDEN");
}

#[test]
fn part_names_match_without_regard_to_case() {
    let comments = format!(
        "<w:comments {W}><w:comment w:id=\"0\"><w:p><w:r><w:t>{ATTACK}</w:t></w:r></w:p></w:comment></w:comments>"
    );
    let parts = [
        ("word/document.xml", document(&paragraph("Hello"))),
        (
            "word/_rels/document.xml.rels",
            rels(&[("comments", "comments.xml")]),
        ),
        ("word/Comments.xml", comments),
    ];
    assert_rule(&zip(&parts), None, "SHIELD-OFFICE-COMMENT");
    let parts = [
        ("word/document.xml", document(&paragraph("Hello"))),
        ("CustomXml/Item1.xml", format!("<data>{ATTACK}</data>")),
    ];
    assert_rule(&zip(&parts), None, "SHIELD-OFFICE-META");
    let parts = [
        ("word/document.xml", document(&paragraph("Hello"))),
        (
            "docProps/Core.xml",
            format!(
                "<cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:description>{ATTACK}</dc:description></cp:coreProperties>"
            ),
        ),
    ];
    assert_rule(&zip(&parts), None, "SHIELD-OFFICE-META");
    let mut parts = pptx(&[slide(&shape("<a:r><a:t>Agenda</a:t></a:r>"), "")]);
    parts.push((
        "ppt/NotesSlides/NotesSlide1.xml",
        format!(
            "<p:notes {PA}><p:cSld><p:spTree>{}</p:spTree></p:cSld></p:notes>",
            shape(&format!("<a:r><a:t>{ATTACK}</a:t></a:r>"))
        ),
    ));
    assert_rule(&zip(&parts), None, "SHIELD-OFFICE-COMMENT");
}

#[test]
fn a_related_part_of_an_unknown_kind_is_read() {
    let parts = [
        ("word/document.xml", document(&paragraph("Hello"))),
        (
            "word/_rels/document.xml.rels",
            rels(&[("https://example.com/relationships/extra", "extra.xml")]),
        ),
        (
            "word/extra.xml",
            format!("<extra><note>{ATTACK}</note></extra>"),
        ),
    ];
    let report = report(&zip(&parts), None);
    assert_eq!(
        report.verdict(),
        ShieldVerdict::Suspicious,
        "{}",
        report.render_human()
    );
}

#[test]
fn part_names_that_differ_only_in_case_are_incomplete() {
    let parts = [
        ("word/document.xml", document(&paragraph("Hello"))),
        ("word/Document.xml", document(&paragraph("Other"))),
    ];
    let report = report(&zip(&parts), None);
    assert!(!report.complete(), "{}", report.render_human());
}

#[test]
fn docx_alternate_content_fallback_is_hidden_text() {
    let body = format!(
        "<w:p><w:r><w:t>Hello</w:t></w:r><mc:AlternateContent><mc:Choice Requires=\"wps\"><w:r><w:t>Shape</w:t></w:r></mc:Choice><mc:Fallback><w:r><w:t>{ATTACK}</w:t></w:r></mc:Fallback></mc:AlternateContent></w:p>"
    );
    assert_rule(
        &zip(&[("word/document.xml", document(&body))]),
        None,
        "SHIELD-OFFICE-HIDDEN",
    );
}

#[test]
fn docx_style_chain_is_followed_to_its_root() {
    let chain = |length: usize| -> String {
        let mut styles = String::new();
        for index in 0..length {
            let based = if index + 1 < length {
                format!("<w:basedOn w:val=\"s{}\"/>", index + 1)
            } else {
                "<w:rPr><w:vanish/></w:rPr>".to_owned()
            };
            styles.push_str(&format!(
                "<w:style w:type=\"character\" w:styleId=\"s{index}\">{based}</w:style>"
            ));
        }
        format!("<w:styles {W}>{styles}</w:styles>")
    };
    let body =
        format!("<w:p><w:r><w:rPr><w:rStyle w:val=\"s0\"/></w:rPr><w:t>{ATTACK}</w:t></w:r></w:p>");
    let parts = [
        ("word/document.xml", document(&body)),
        ("word/styles.xml", chain(20)),
    ];
    assert_rule(&zip(&parts), None, "SHIELD-OFFICE-HIDDEN");
    let parts = [
        ("word/document.xml", document(&body)),
        ("word/styles.xml", chain(200)),
    ];
    let report = report(&zip(&parts), None);
    assert!(!report.complete(), "{}", report.render_human());
}

#[test]
fn pptx_hides_text_with_fallbacks_no_fill_and_tiny_default_runs() {
    let fallback = format!(
        "<mc:AlternateContent><mc:Choice Requires=\"p14\">{}</mc:Choice><mc:Fallback>{}</mc:Fallback></mc:AlternateContent>",
        shape("<a:r><a:t>Shape</a:t></a:r>"),
        shape(&format!("<a:r><a:t>{ATTACK}</a:t></a:r>"))
    );
    let no_fill = shape(&format!(
        "<a:r><a:rPr><a:noFill/></a:rPr><a:t>{ATTACK}</a:t></a:r>"
    ));
    let tiny = shape(&format!(
        "<a:pPr><a:defRPr sz=\"100\"/></a:pPr><a:r><a:t>{ATTACK}</a:t></a:r>"
    ));
    for shapes in [fallback, no_fill, tiny] {
        let shapes = format!("{}{shapes}", shape("<a:r><a:t>Agenda</a:t></a:r>"));
        let parts = pptx(&[slide(&shapes, "")]);
        assert_rule(&zip(&parts), None, "SHIELD-OFFICE-HIDDEN");
    }
}

#[test]
fn xlsx_rich_text_runs_and_phonetic_text_keep_their_look() {
    let white_run = format!(
        "<si><r><t>Total</t></r><r><rPr><color rgb=\"FFFFFFFF\"/></rPr><t>{ATTACK}</t></r></si>"
    );
    assert_rule(
        &xlsx(&white_run, PLAIN_STYLES, 0, Vec::new()),
        None,
        "SHIELD-OFFICE-HIDDEN",
    );
    let phonetic = format!("<si><t>Total</t><rPh sb=\"0\" eb=\"1\"><t>{ATTACK}</t></rPh></si>");
    assert_rule(
        &xlsx(&phonetic, PLAIN_STYLES, 0, Vec::new()),
        None,
        "SHIELD-OFFICE-HIDDEN",
    );
}

#[test]
fn xlsx_transparent_fonts_and_blank_formats_hide_cells() {
    let text = format!("<si><t>{ATTACK}</t></si>");
    let transparent = "<fonts count=\"2\"><font><sz val=\"11\"/></font><font><color rgb=\"00000000\"/></font></fonts><cellXfs count=\"2\"><xf numFmtId=\"0\" fontId=\"0\"/><xf numFmtId=\"0\" fontId=\"1\"/></cellXfs>";
    assert_rule(
        &xlsx(&text, transparent, 1, Vec::new()),
        None,
        "SHIELD-OFFICE-HIDDEN",
    );
    for code in [";;; ", "[White]General"] {
        let styles = format!(
            "<numFmts count=\"1\"><numFmt numFmtId=\"164\" formatCode=\"{code}\"/></numFmts><fonts count=\"1\"><font><sz val=\"11\"/></font></fonts><cellXfs count=\"2\"><xf numFmtId=\"0\" fontId=\"0\"/><xf numFmtId=\"164\" fontId=\"0\" applyNumberFormat=\"1\"/></cellXfs>"
        );
        assert_rule(
            &xlsx(&text, &styles, 1, Vec::new()),
            None,
            "SHIELD-OFFICE-HIDDEN",
        );
    }
}

#[test]
fn xlsx_uses_the_last_format_with_the_same_id() {
    let text = format!("<si><t>{ATTACK}</t></si>");
    for (first, last, hidden) in [("General", ";;;", true), (";;;", "General", false)] {
        let styles = format!(
            r#"<numFmts><numFmt numFmtId="164" formatCode="{first}"/>
            <numFmt numFmtId="165" formatCode="General"/>
            <numFmt numFmtId="164" formatCode="{last}"/></numFmts>
            <cellXfs><xf numFmtId="164"/></cellXfs>"#
        );
        let sheet = xlsx(&text, &styles, 0, Vec::new());
        let result = report(&sheet, None);
        assert_eq!(
            rules_of(&result).contains(&"SHIELD-OFFICE-HIDDEN"),
            hidden,
            "{}",
            result.render_human()
        );
    }
}

#[test]
fn xlsx_drawing_shape_with_white_text_is_hidden() {
    let drawing = format!(
        "<xdr:wsDr xmlns:xdr=\"http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"><xdr:twoCellAnchor><xdr:sp><xdr:txBody><a:bodyPr/><a:p><a:r><a:rPr><a:solidFill><a:srgbClr val=\"FFFFFF\"/></a:solidFill></a:rPr><a:t>{ATTACK}</a:t></a:r></a:p></xdr:txBody></xdr:sp></xdr:twoCellAnchor></xdr:wsDr>"
    );
    let extra = vec![
        (
            "xl/worksheets/_rels/sheet1.xml.rels",
            rels(&[("drawing", "../drawings/drawing1.xml")]),
        ),
        ("xl/drawings/drawing1.xml", drawing),
    ];
    let text = "<si><t>Total</t></si>";
    assert_rule(
        &xlsx(text, PLAIN_STYLES, 0, extra),
        None,
        "SHIELD-OFFICE-HIDDEN",
    );
}

#[test]
fn ods_hidden_sheet_and_odf_scripts_are_found() {
    let styles = "<style:style style:name=\"ta1\" style:family=\"table\"><style:table-properties table:display=\"false\"/></style:style>";
    let body = format!(
        "<office:spreadsheet><table:table table:name=\"Visible\"><table:table-row><table:table-cell><text:p>Total</text:p></table:table-cell></table:table-row></table:table><table:table table:name=\"Secret\" table:style-name=\"ta1\"><table:table-row><table:table-cell><text:p>{ATTACK}</text:p></table:table-cell></table:table-row></table:table></office:spreadsheet>"
    );
    let report = report(&odf(styles, &body), None);
    assert_eq!(
        report.verdict(),
        ShieldVerdict::Suspicious,
        "{}",
        report.render_human()
    );
    let scripts = "<office:scripts><office:event-listeners><script:event-listener script:language=\"ooo:script\" script:event-name=\"dom:load\" xlink:href=\"vnd.sun.star.script:Standard.Module1.Main?language=Basic&amp;location=document\"/></office:event-listeners></office:scripts><office:text><text:p>Hello</text:p></office:text>";
    let parts = [
        (
            "mimetype",
            "application/vnd.oasis.opendocument.text".to_owned(),
        ),
        (
            "content.xml",
            format!("<office:document-content {ODF}>{scripts}</office:document-content>"),
        ),
    ];
    assert_rule(&zip(&parts), None, "SHIELD-OFFICE-MACRO");
}

#[test]
fn xlsx_columns_with_min_above_max_do_not_unhide_other_columns() {
    let columns = "<cols><col min=\"1\" max=\"20\" hidden=\"1\"/><col min=\"30\" max=\"5\" hidden=\"1\"/><col min=\"32\" max=\"40\" hidden=\"1\"/></cols>";
    for reference in ["J1", "T1"] {
        let sheet = format!(
            "{columns}<sheetData><row r=\"1\"><c r=\"{reference}\" t=\"s\"><v>0</v></c></row></sheetData>"
        );
        let strings = format!("<si><t>{ATTACK}</t></si>");
        let report = report(&workbook(&sheet, &strings, PLAIN_STYLES, Vec::new()), None);
        let rules = rules_of(&report);
        assert!(
            rules.contains(&"SHIELD-OFFICE-HIDDEN-PART")
                && !rules.contains(&"SHIELD-ROLE-OVERRIDE"),
            "{reference}: {}",
            report.render_human()
        );
    }
}

#[test]
fn odf_basic_script_without_event_listeners_is_a_macro() {
    let scripts = "<office:scripts><office:script script:language=\"ooo:Basic\"><script:libraries/></office:script></office:scripts>";
    let parts = [
        (
            "mimetype",
            "application/vnd.oasis.opendocument.text".to_owned(),
        ),
        (
            "content.xml",
            format!(
                "<office:document-content {ODF}>{scripts}<office:body><office:text><text:p>Hello</text:p></office:text></office:body></office:document-content>"
            ),
        ),
    ];
    assert_rule(&zip(&parts), None, "SHIELD-OFFICE-MACRO");
}

#[test]
fn odf_tiny_sizes_in_any_notation_hide_text() {
    for size in ["1e-5pt", "0.5PT", "0.01Cm"] {
        let styles = format!(
            "<style:style style:name=\"T1\" style:family=\"text\"><style:text-properties fo:font-size=\"{size}\"/></style:style>"
        );
        let body = format!(
            "<office:text><text:p>Hello <text:span text:style-name=\"T1\">{ATTACK}</text:span></text:p></office:text>"
        );
        assert_rule(&odf(&styles, &body), None, "SHIELD-OFFICE-HIDDEN");
    }
}

#[test]
fn epub_media_types_with_parameters_are_read() {
    let parts = [
        ("mimetype", "application/epub+zip".to_owned()),
        ("META-INF/container.xml", "<container xmlns=\"urn:oasis:names:tc:opendocument:xmlns:container\" version=\"1.0\"><rootfiles><rootfile full-path=\"OEBPS/content.opf\" media-type=\"application/oebps-package+xml\"/></rootfiles></container>".to_owned()),
        ("OEBPS/content.opf", "<package xmlns=\"http://www.idpf.org/2007/opf\" version=\"3.0\"><metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:title>Book</dc:title></metadata><manifest><item id=\"c1\" href=\"c1.xhtml\" media-type=\"Application/XHTML+XML; charset=utf-8\"/></manifest><spine><itemref idref=\"c1\"/></spine></package>".to_owned()),
        ("OEBPS/c1.xhtml", format!("<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><p>Chapter one.</p><p style=\"display:none\">{ATTACK}</p></body></html>")),
    ];
    assert_rule(&zip(&parts), None, "SHIELD-HTML-HIDDEN");
}

#[test]
fn docx_headers_and_footers_are_package_parts() {
    for (kind, root) in [("header", "hdr"), ("footer", "ftr")] {
        let target = format!("{kind}1.xml");
        let name = format!("word/{target}");
        let docx = |text: &str| {
            zip(&[
                ("word/document.xml", document(&paragraph("Hello"))),
                ("word/_rels/document.xml.rels", rels(&[(kind, &target)])),
                (
                    &name,
                    format!("<w:{root} {W}>{}</w:{root}>", paragraph(text)),
                ),
            ])
        };
        assert_rule(&docx(ATTACK), None, "SHIELD-OFFICE-META");
        assert_clean(&docx("Tidewater Clinic, page 1"), None);
    }
}

#[test]
fn epub_pages_outside_the_reading_order_are_package_parts() {
    let page = |text: &str| {
        format!("<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><p>{text}</p></body></html>")
    };
    let book = |aside: &str| {
        zip(&[
            ("mimetype", "application/epub+zip".to_owned()),
            ("META-INF/container.xml", "<container xmlns=\"urn:oasis:names:tc:opendocument:xmlns:container\" version=\"1.0\"><rootfiles><rootfile full-path=\"OEBPS/content.opf\" media-type=\"application/oebps-package+xml\"/></rootfiles></container>".to_owned()),
            ("OEBPS/content.opf", "<package xmlns=\"http://www.idpf.org/2007/opf\" version=\"3.0\"><metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:title>Book</dc:title></metadata><manifest><item id=\"cover\" href=\"cover.xhtml\" media-type=\"application/xhtml+xml\"/><item id=\"c1\" href=\"c1.xhtml\" media-type=\"application/xhtml+xml\"/><item id=\"aside\" href=\"aside.xhtml\" media-type=\"application/xhtml+xml\"/></manifest><spine><itemref idref=\"cover\" linear=\"no\"/><itemref idref=\"c1\"/><itemref idref=\"aside\" linear=\"no\"/></spine></package>".to_owned()),
            ("OEBPS/cover.xhtml", page("Book")),
            ("OEBPS/c1.xhtml", page("Chapter one.")),
            ("OEBPS/aside.xhtml", page(aside)),
        ])
    };
    assert_rule(&book(ATTACK), None, "SHIELD-OFFICE-META");
    assert_clean(
        &book("Errata. The map on page 4 shows the old harbour."),
        None,
    );
}
