//! ODT (ZIP) and FODT (single XML) readers.

mod convert;
mod styles;

use crate::CrateResult as Result;
use weavon_archive::xml::{self, XmlBudget, XmlError, XmlOptions};
use weavon_archive::zip::{Archive, ArchiveLimits};
use weavon_ast::Pandoc;
use weavon_core::{Context, Error, ReaderOptions, Sources};

use crate::ns::{OFFICE, is_el};
use crate::reader::convert::convert_office_text;
use crate::reader::styles::StyleTable;

/// Reads a binary `.odt` ZIP archive into a [`Pandoc`] document.
pub(crate) fn read_odt(
    bytes: &[u8],
    options: &ReaderOptions,
    context: &mut Context,
) -> Result<Pandoc> {
    let limits = ArchiveLimits::from_limits(&context.limits);
    let mode = context.compat_mode();
    let mut archive = Archive::open_in_mode(bytes, limits, mode).map_err(|err| {
        err.native_refusal("ODT", mode)
            .unwrap_or_else(|| crate::parse_err_fmt(format_args!("Could not unzip ODT: {err}")))
    })?;

    let content_bytes = archive
        .read("content.xml")
        .map_err(|err| crate::parse_err_fmt(format_args!("Could not unzip ODT: {err}")))?
        .ok_or_else(|| crate::parse_err("Could not find content.xml"))?;
    let styles_bytes = archive
        .read("styles.xml")
        .map_err(|err| crate::parse_err_fmt(format_args!("Could not unzip ODT: {err}")))?
        .ok_or_else(|| crate::parse_err("Could not find styles.xml"))?;

    let content_str = decode_part(&content_bytes)?;
    let styles_str = decode_part(&styles_bytes)?;

    let xml_budget = XmlBudget::for_document(context);
    let xml_opts = XmlOptions::default();

    let styles_doc = parse_part("styles.xml", styles_str, &xml_budget, xml_opts)?;
    let content_doc = parse_part("content.xml", content_str, &xml_budget, xml_opts)?;

    if !is_el(&styles_doc.root, OFFICE, "document-styles") {
        return Err(crate::BoxError::from(crate::parse_err(
            "Could not convert opendocument",
        )));
    }
    if !is_el(&content_doc.root, OFFICE, "document-content") {
        return Err(crate::BoxError::from(crate::parse_err(
            "Could not convert opendocument",
        )));
    }

    let office_text = content_doc
        .root
        .child(OFFICE, "body")
        .and_then(|body| body.child(OFFICE, "text"))
        .ok_or_else(|| crate::parse_err("Could not convert opendocument"))?;

    let style_table = StyleTable::from_roots(
        [&styles_doc.root, &content_doc.root],
        context.limits.max_nesting_depth,
    );

    convert_office_text(
        office_text,
        &style_table,
        Some(&mut archive),
        false,
        options,
        context,
    )
}

/// Reads a flat `.fodt` XML document into a [`Pandoc`] document.
pub(crate) fn read_fodt(
    sources: &Sources,
    options: &ReaderOptions,
    context: &mut Context,
) -> Result<Pandoc> {
    let size = sources
        .0
        .iter()
        .fold(sources.0.len().saturating_sub(1), |size, source| {
            size.saturating_add(source.text.len())
                .saturating_add(usize::from(
                    !source.text.is_empty() && !source.text.ends_with('\n'),
                ))
        });
    if size as u64 > context.limits.max_input_size {
        return Err(crate::BoxError::from(Error::Parse(
            weavon_core::shared::text_owned(weavon_data::concat5(
                "FODT input size ",
                &weavon_data::usize_str(size),
                " exceeds limit of ",
                &weavon_data::u64_str(context.limits.max_input_size),
                " bytes",
            )),
        )));
    }
    let xml_budget = XmlBudget::for_document(context);
    let xml_opts = XmlOptions::default();
    let doc = xml_budget
        .parse(&sources.concat(), xml_opts)
        .map_err(|err| Error::Xml {
            file: weavon_ast::Text::default(),
            message: err.format_pandoc(),
        })?;

    if !is_el(&doc.root, OFFICE, "document") {
        return Err(crate::BoxError::from(Error::Parse(
            weavon_core::shared::text_from(
                "Expected office:document at the root of the flat OpenDocument file",
            ),
        )));
    }
    if !context.compat_mode().is_native()
        && doc.root.child(OFFICE, "styles").is_none()
        && doc.root.child(OFFICE, "automatic-styles").is_none()
    {
        return Err(crate::BoxError::from(crate::parse_err(
            "Could not read styles",
        )));
    }
    let office_text = doc
        .root
        .child(OFFICE, "body")
        .and_then(|body| body.child(OFFICE, "text"))
        .ok_or_else(|| crate::parse_err("Could not convert opendocument"))?;

    let style_table = StyleTable::from_roots([&doc.root], context.limits.max_nesting_depth);

    convert_office_text(office_text, &style_table, None, true, options, context)
}

fn decode_part(bytes: &[u8]) -> Result<&str> {
    (xml::decode_utf8(bytes).map_err(|err| match err {
        XmlError::NotUtf8 { .. } => Error::Fatal(err.format_pandoc()),
        other => Error::Parse(other.format_pandoc()),
    }))
    .map_err(Into::into)
}

fn parse_part(name: &str, text: &str, budget: &XmlBudget, opts: XmlOptions) -> Result<xml::XmlDoc> {
    (budget.parse(text, opts).map_err(|err| {
        err.native_refusal("ODT").unwrap_or_else(|| Error::Xml {
            file: weavon_core::shared::text_owned(weavon_data::concat3("'", &*name, "'")),
            message: err.format_pandoc(),
        })
    }))
    .map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;
    use weavon_archive::zip::ArchiveWriter;
    use weavon_ast::{Block, Inline};

    fn flat(styles: &str, body: &str, context: &mut Context) -> Result<Pandoc> {
        let document = format!(
            "<office:document xmlns:office=\"{OFFICE}\" xmlns:text=\"{}\" xmlns:table=\"{}\" xmlns:style=\"{}\" xmlns:draw=\"{}\" xmlns:xlink=\"{}\"><office:styles>{styles}</office:styles><office:body><office:text>{body}</office:text></office:body></office:document>",
            crate::ns::TEXT,
            crate::ns::TABLE,
            crate::ns::STYLE,
            crate::ns::DRAW,
            crate::ns::XLINK,
        );
        read_fodt(
            &Sources::from_text(document),
            &ReaderOptions::default(),
            context,
        )
    }

    #[test]
    fn fodt_reports_the_pandoc_span_for_an_unexpected_close_tag() {
        assert_eq!(
            read_fodt(
                &Sources::from_text("<a><b></a>"),
                &ReaderOptions::default(),
                &mut Context::pure(),
            )
            .map_err(Error::from),
            Err(Error::Xml {
                file: weavon_ast::Text::default(),
                message: "1:7 (6)-1:11 (10): Unexpected close tag a".into(),
            })
        );
    }

    #[test]
    fn native_hyperlinks_follow_bookmark_anchors() -> Result<()> {
        let body = r##"
            <text:p><text:a xlink:href="#budget">Budget</text:a>
            <text:a xlink:href="#project%20plan">Plan</text:a>
            <text:a xlink:href="#appendix">Appendix</text:a>
            <text:a xlink:href="other.odt#budget">Other budget</text:a></text:p>
            <text:p><text:bookmark text:name="budget"/>Budget figures.</text:p>
            <text:p><text:bookmark-start text:name="project plan"/>Plan details.<text:bookmark-end text:name="project plan"/></text:p>
            <text:p><text:reference-mark text:name="appendix"/>Appendix.</text:p>
        "##;
        let mut context = Context::pure();
        for (mode, expected) in [
            (
                weavon_core::CompatMode::Native,
                ["#anchor", "#anchor-1", "#appendix", "other.odt#budget"],
            ),
            (
                weavon_core::CompatMode::Pandoc3_14,
                [
                    "#budget",
                    "#project%20plan",
                    "#appendix",
                    "other.odt#budget",
                ],
            ),
        ] {
            context.set_compat_mode(mode);
            let doc = flat("", body, &mut context)?;
            let [
                Block::Para(links),
                Block::Para(point),
                Block::Para(range),
                ..,
            ] = doc.blocks.as_slice()
            else {
                panic!("expected links and bookmark paragraphs");
            };
            let targets: Vec<_> = links
                .iter()
                .filter_map(|inline| match inline {
                    Inline::Link(link) => Some(link.2.url.as_str()),
                    _ => None,
                })
                .collect();
            assert_eq!(targets, expected);
            assert!(matches!(&point[0], Inline::Span(span) if span.0.id == "anchor"));
            assert!(matches!(&range[0], Inline::Span(span) if span.0.id == "anchor-1"));
        }
        Ok(())
    }

    #[test]
    fn explicit_space_counts_follow_pandoc_number_parsing() -> Result<()> {
        let doc = flat(
            "",
            r#"<text:p>A<text:s text:c="+3"/>B<text:s text:c="9223372036854775808"/>C<text:s text:c="18446744073709551618"/>D</text:p>"#,
            &mut Context::pure(),
        )?;
        assert_eq!(
            doc.blocks,
            vec![Block::Para(vec![
                Inline::Str("A".into()),
                Inline::Space,
                Inline::Str("BC".into()),
                Inline::Space,
                Inline::Space,
                Inline::Str("D".into()),
            ])]
        );
        Ok(())
    }

    #[test]
    fn excessive_depth_and_repeats_fail_on_a_two_mib_stack() -> std::thread::Result<()> {
        std::thread::Builder::new()
            .stack_size(2 << 20)
            .spawn(|| {
                let deep = "<text:section>".repeat(10_000) + &"</text:section>".repeat(10_000);
                assert!(matches!(flat("", &deep, &mut Context::pure()).map_err(Error::from), Err(Error::Xml { .. })));

                for table in [
                    "<table:table><table:table-row table:number-rows-repeated=\"1000000000\" /></table:table>",
                    "<table:table><table:table-row table:number-rows-repeated=\"1000\"><table:table-cell table:number-columns-repeated=\"1000\" /></table:table-row></table:table>",
                    "<table:table><table:table-row><table:table-cell table:number-columns-spanned=\"1000000000\" /></table:table-row></table:table>",
                ] {
                    assert!(matches!(flat("", table, &mut Context::pure()).map_err(Error::from), Err(Error::Parse(_))));
                }

                let cycle = concat!(
                    "<style:style style:name=\"A\" style:family=\"paragraph\" style:parent-style-name=\"B\"/>",
                    "<style:style style:name=\"B\" style:family=\"paragraph\" style:parent-style-name=\"A\"/>",
                );
                assert_eq!(
                    flat(cycle, "<text:p text:style-name=\"A\">cycle</text:p>", &mut Context::pure()).map(|doc| doc.blocks),
                    Ok(vec![Block::Para(vec![Inline::Str("cycle".into())])]),
                );
            }).map_err(|error| Box::new(error) as Box<dyn std::any::Any + Send>)?
            .join()
    }

    #[test]
    fn explicit_spaces_replace_an_adjacent_literal_space() -> Result<()> {
        let doc = flat(
            "",
            r#"<text:p>x <text:span>  </text:span><text:s text:c="2"/>y<text:s text:c="-3"/>z</text:p>"#,
            &mut Context::pure(),
        )?;
        assert_eq!(
            doc.blocks,
            vec![Block::Para(vec![
                Inline::Str("x".into()),
                Inline::Space,
                Inline::Space,
                Inline::Str("yz".into()),
            ])]
        );
        Ok(())
    }
    #[test]
    fn explicit_space_counts_have_local_and_document_limits() -> Result<()> {
        let spaces = r#"<text:s text:c="1000000"/>"#;
        let body = format!("<text:p>x{}y</text:p>", spaces.repeat(9));
        let doc = flat("", &body, &mut Context::pure())?;
        assert_eq!(
            doc.blocks,
            vec![Block::Para(
                [Inline::Str("x".into())]
                    .into_iter()
                    .chain(std::iter::repeat_n(Inline::Space, 8_992))
                    .chain([Inline::Str("y".into())])
                    .collect(),
            )]
        );
        let code = format!(
            r#"<text:p text:style-name="Preformatted_20_Text">a{spaces}<text:s text:c="-3"/>b</text:p>"#
        );
        let doc = flat("", &code, &mut Context::pure())?;
        assert_eq!(
            doc.blocks,
            vec![Block::code_block(
                Default::default(),
                format!("a{}b", " ".repeat(1_000)).into()
            )]
        );
        let mut context = Context::pure();
        context.limits.max_input_size = 5_000;
        assert!(
            matches!(flat("", &body, &mut context).map_err(Error::from), Err(Error::Parse(message)) if message.contains("space count"))
        );
        Ok(())
    }

    #[test]
    fn ruby_keeps_the_base_word_separate_from_its_reading() -> Result<()> {
        let body = "<text:p><text:ruby><text:ruby-base>東京</text:ruby-base>\
                    <text:ruby-text>とうきょう</text:ruby-text></text:ruby>駅</text:p>";
        let mut context = Context::pure();
        for (mode, expected) in [
            (weavon_core::CompatMode::Pandoc3_14, "東京駅"),
            (weavon_core::CompatMode::Native, "東京(とうきょう)駅"),
        ] {
            context.set_compat_mode(mode);
            let doc = flat("", body, &mut context)?;
            let [Block::Para(inlines)] = doc.blocks.as_slice() else {
                return Err(Error::App("Expected a paragraph.".into()).into());
            };
            assert_eq!(weavon_core::shared::stringify(inlines), expected);
        }
        Ok(())
    }

    #[test]
    fn native_text_spans_keep_their_declared_language() -> Result<()> {
        let styles = r#"<style:style style:name="FrenchCanada" style:family="text">
             <style:text-properties xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0"
                fo:language="fr" fo:country="CA"/>
           </style:style>
           <style:style style:name="BoldFrench" style:family="text" style:parent-style-name="FrenchCanada">
             <style:text-properties xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0"
                fo:font-weight="bold"/>
           </style:style>
           <style:style style:name="German" style:family="text">
             <style:text-properties style:rfc-language-tag="de-AT-1901"/>
           </style:style>"#;
        let mut context = Context::pure();
        context.set_compat_mode(weavon_core::CompatMode::Native);
        for (style, text, lang) in [
            ("FrenchCanada", "Très bien", Some("fr-CA")),
            ("BoldFrench", "Au revoir", Some("fr-CA")),
            ("German", "Guten Morgen", Some("de-AT-1901")),
            ("FrenchCanada", "Bonjour 東京", None),
            ("Missing", "goodbye", None),
        ] {
            let body = format!(
                "<text:p><text:span text:style-name=\"{style}\">{text}</text:span></text:p>"
            );
            let doc = flat(styles, &body, &mut context)?;
            let [Block::Para(inlines)] = doc.blocks.as_slice() else {
                return Err(Error::App("Expected one paragraph.".into()).into());
            };
            assert_eq!(weavon_core::shared::stringify(inlines), text);
            let actual = match inlines.as_slice() {
                [Inline::Span(span)] => span.0.get("lang"),
                _ => None,
            };
            assert_eq!(actual, lang, "{style}: {text}");
            if style == "BoldFrench" {
                assert!(
                    matches!(inlines.as_slice(), [Inline::Span(span)] if matches!(span.1.as_slice(), [Inline::Strong(_)]))
                );
            }
        }
        Ok(())
    }

    #[test]
    fn paragraph_styles_keep_hidden_text_and_inherit_quote_and_code() -> Result<()> {
        let styles = r#"
<style:style style:name="Hidden" style:family="paragraph"><style:text-properties text:display="none"/></style:style>
<style:style style:name="Quote" style:family="paragraph" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0"><style:paragraph-properties fo:margin-left="6mm"/></style:style>
<style:style style:name="NestedQuote" style:family="paragraph" style:parent-style-name="Quote"/>
<style:style style:name="NestedCode" style:family="paragraph" style:parent-style-name="Preformatted_20_Text"/>"#;
        let doc = flat(
            styles,
            r#"
<text:p text:style-name="Hidden"><text:span text:style-name="Hidden">Visible</text:span></text:p>
<text:p text:style-name="NestedQuote">Quote</text:p>
<text:p text:style-name="NestedCode">Code</text:p>
<text:h text:outline-level="0">Zero</text:h><text:h text:outline-level="9">Nine</text:h>"#,
            &mut Context::pure(),
        )?;
        assert!(matches!(doc.blocks.as_slice(), [
            Block::Para(text), Block::BlockQuote(quote), Block::CodeBlock(code),
            Block::Header(h0), Block::Header(h9)
        ] if text == &[Inline::Str("Visible".into())]
            && quote == &[Block::Para(vec![Inline::Str("Quote".into())])]
            && code.1 == "Code"
            && h0.0 == 0
            && h9.0 == 9));
        Ok(())
    }

    #[test]
    fn table_width_uses_rows_and_clips_spans() -> Result<()> {
        let doc = flat(
            r#"<style:style style:name="Other" style:family="paragraph" style:parent-style-name="Caption"/>"#,
            r#"<text:p text:style-name="Other">Separate paragraph</text:p>
<table:table><table:table-column table:number-columns-repeated="1000000000"/>
<table:table-row><table:table-cell table:number-columns-spanned="0"><text:p>Omitted</text:p></table:table-cell></table:table-row>
</table:table><text:p text:style-name="Table">Table caption</text:p>
<table:table><table:table-row><table:table-cell table:number-columns-repeated="x" table:number-rows-spanned="5"><text:p>Cell</text:p></table:table-cell></table:table-row></table:table>"#,
            &mut Context::pure(),
        )?;
        let [Block::Para(_), Block::Table(empty), Block::Table(single)] = doc.blocks.as_slice()
        else {
            return Err(Error::App("Expected a paragraph and two tables.".into()).into());
        };
        assert!(empty.col_specs.is_empty() && empty.bodies[0].body[0].cells.is_empty());
        assert_eq!(
            empty.caption.long,
            [Block::Para(vec![
                Inline::Str("Table".into()),
                Inline::Space,
                Inline::Str("caption".into())
            ])]
        );
        assert_eq!(single.col_specs.len(), 1);
        let cells = &single.bodies[0].body[0].cells;
        assert_eq!(cells.len(), 1);
        assert_eq!(cells[0].row_span, 1);
        Ok(())
    }

    #[test]
    fn native_image_descriptions_are_independent_of_captions() -> Result<()> {
        use weavon_core::{CompatMode, shared::stringify};

        let frame = format!(
            r#"<draw:frame xmlns:svg="{}"><draw:image xlink:href="chart.png"/><svg:title>Sales chart</svg:title><svg:desc>Revenue rose &amp; costs fell.</svg:desc></draw:frame>"#,
            crate::ns::SVG,
        );
        let undescribed = r#"<draw:frame><draw:image xlink:href="chart.png"/></draw:frame>"#;
        for (mode, plain_alt, described_alt) in [
            (
                CompatMode::Native,
                "Revenue rose & costs fell.",
                "Revenue rose & costs fell.",
            ),
            (CompatMode::Pandoc3_14, "", "Caption text"),
        ] {
            let body = format!(
                "<text:p>{frame}</text:p><text:p><draw:frame><draw:text-box><text:p>{frame}Caption text</text:p></draw:text-box></draw:frame></text:p><text:p><draw:frame><draw:text-box><text:p>{undescribed}Caption text</text:p></draw:text-box></draw:frame></text:p>"
            );
            let doc = flat("", &body, &mut Context::pure().with_compat(mode))?;
            let [
                Block::Para(plain),
                Block::Figure(described),
                Block::Figure(control),
            ] = doc.blocks.as_slice()
            else {
                return Err(Error::App("Expected an image and two figures.".into()).into());
            };
            assert!(matches!(plain.as_slice(), [Inline::Image(image)]
                if stringify(&image.1) == plain_alt && image.2.title == "sales-chart"));
            for (figure, alt) in [(described, described_alt), (control, "Caption text")] {
                assert!(matches!(figure.1.long.as_slice(), [Block::Plain(caption)]
                    if stringify(caption) == "Caption text"));
                assert!(matches!(figure.2.as_slice(), [Block::Plain(inlines)]
                    if matches!(inlines.as_slice(), [Inline::Image(image)]
                        if stringify(&image.1) == alt)));
            }
        }
        Ok(())
    }

    #[test]
    fn text_box_figure_extracts_its_image_once() -> Result<()> {
        let mut context = Context::pure();
        let doc = flat(
            "",
            r#"<text:p><draw:frame><draw:text-box><text:p><draw:frame>
<draw:image draw:mime-type="image/gif"><office:binary-data>R0lG
  ODlh AQAB  AIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7</office:binary-data></draw:image>
</draw:frame></text:p></draw:text-box></draw:frame></text:p>"#,
            &mut context,
        )?;
        let [Block::Figure(bx)] = doc.blocks.as_slice() else {
            return Err(Error::App("Expected a figure.".into()).into());
        };
        let (_, caption, body) = &**bx;
        assert_eq!(caption.long, [Block::Plain(Vec::new())]);
        assert!(matches!(body.as_slice(), [Block::Plain(inlines)]
            if matches!(inlines.as_slice(), [Inline::Image(b)]
                if b.1.is_empty() && b.2.url == "Pictures/image1.gif")));
        assert_eq!(context.media.len(), 1);
        assert!(context.media.get("Pictures/image1.gif").is_some());
        Ok(())
    }

    #[test]
    fn percent_encoded_image_href_matches_media_key() -> Result<()> {
        let href = "Pictures/a%20b.gif";
        let mut zip = ArchiveWriter::new();
        let content = format!(
            r#"<office:document-content xmlns:office="{OFFICE}" xmlns:text="{}" xmlns:draw="{}" xmlns:xlink="{}"><office:body><office:text><text:p><draw:frame><draw:image xlink:href="{href}"/></draw:frame></text:p></office:text></office:body></office:document-content>"#,
            crate::ns::TEXT,
            crate::ns::DRAW,
            crate::ns::XLINK,
        );
        let styles = format!(
            r#"<office:document-styles xmlns:office="{OFFICE}"><office:styles/></office:document-styles>"#
        );
        zip.write_deflated("content.xml", content.as_bytes())
            .map_err(|error| Error::App(error.to_string().into()))?;
        zip.write_deflated("styles.xml", styles.as_bytes())
            .map_err(|error| Error::App(error.to_string().into()))?;
        zip.write_stored(href, b"GIF89a")
            .map_err(|error| Error::App(error.to_string().into()))?;
        let mut context = Context::pure();
        let bytes = zip
            .finish()
            .map_err(|error| Error::App(error.to_string().into()))?;
        let doc = read_odt(&bytes, &ReaderOptions::default(), &mut context)?;
        assert!(matches!(doc.blocks.as_slice(), [Block::Para(inlines)]
            if matches!(inlines.as_slice(), [Inline::Image(b)]
                if b.2.url == href && context.media.get(&b.2.url).is_some())));
        Ok(())
    }

    #[test]
    fn flat_document_reports_the_expected_root() {
        let error = read_fodt(
            &Sources::from_text("<unrelated/>"),
            &ReaderOptions::default(),
            &mut Context::pure(),
        );
        assert!(matches!(error, Err(error) if error.exit_code() == 64
            && error.to_string().contains("Expected office:document at the root of the flat OpenDocument file")));
    }

    #[test]
    fn list_item_start_values_do_not_change_the_list_start() -> Result<()> {
        let styles = r#"<text:list-style style:name="Steps"><text:list-level-style-number text:level="1" style:num-format="1" style:num-suffix="."/></text:list-style>"#;
        let item = |start: &str, text: &str| {
            format!(
                r#"<text:list-item text:start-value="{start}"><text:p>{text}</text:p></text:list-item>"#
            )
        };
        let body = format!(
            r#"<text:list text:style-name="Steps">{}{}</text:list><text:list text:style-name="Steps" text:continue-numbering="true">{}</text:list>"#,
            item("4", "a"),
            item("9", "b"),
            item("7", "c")
        );
        let doc = flat(styles, &body, &mut Context::pure())?;
        let starts: Vec<i64> = doc
            .blocks
            .iter()
            .filter_map(|block| match block {
                Block::OrderedList(b) => {
                    let (attributes, _) = &**b;
                    Some(attributes.start)
                }
                _ => None,
            })
            .collect();
        assert_eq!(starts, [1, 3]);
        Ok(())
    }

    #[test]
    fn native_list_headers_do_not_count_and_items_can_restart_numbering() -> Result<()> {
        let styles = r#"<text:list-style style:name="Steps"><text:list-level-style-number text:level="1" style:num-format="1" style:num-suffix="."/></text:list-style>"#;
        let body = r#"
          <text:list text:style-name="Steps" xml:id="steps">
            <text:list-header><text:p>Setup</text:p></text:list-header>
            <text:list-item><text:p>Check</text:p></text:list-item>
            <text:list-item text:start-value="5"><text:p>Resume</text:p></text:list-item>
            <text:list-item><text:p>Record</text:p></text:list-item>
          </text:list>
          <text:p>Next page</text:p>
          <text:list text:style-name="Steps" text:continue-list="steps">
            <text:list-item><text:p>Finish</text:p></text:list-item>
          </text:list>"#;
        let mut context = Context::pure().with_compat(weavon_core::CompatMode::Native);
        let doc = flat(styles, body, &mut context)?;
        let [
            Block::Para(header),
            Block::OrderedList(first),
            Block::OrderedList(restart),
            Block::Para(_),
            Block::OrderedList(continued),
        ] = doc.blocks.as_slice()
        else {
            panic!("expected unnumbered header and three numbered lists");
        };
        assert_eq!(header, &[Inline::Str("Setup".into())]);
        assert_eq!((first.0.start, first.1.len()), (1, 1));
        assert_eq!((restart.0.start, restart.1.len()), (5, 2));
        assert_eq!((continued.0.start, continued.1.len()), (7, 1));
        Ok(())
    }

    #[test]
    fn code_keeps_the_plain_text_of_its_inlines() -> Result<()> {
        let styles = r#"<style:style style:name="Preformatted_20_Text" style:family="paragraph"/><style:style style:name="Source_20_Text" style:family="text"/>"#;
        let body = r#"<text:p text:style-name="Preformatted_20_Text">a<text:tab/>b<text:line-break/>c  <text:s text:c="2"/>d</text:p><text:p>e <text:span text:style-name="Source_20_Text">f<text:line-break/>g</text:span></text:p>"#;
        let doc = flat(styles, body, &mut Context::pure())?;
        let code = |text: &str| Inline::code(Default::default(), text.into());
        assert_eq!(
            doc.blocks,
            vec![
                Block::code_block(Default::default(), "a b c  d".into()),
                Block::Para(vec![Inline::Str("e".into()), Inline::Space, code("f g")]),
            ]
        );
        Ok(())
    }

    #[test]
    fn native_flat_odt_accepts_a_document_without_styles() -> Result<()> {
        let input = Sources::from_text(
            r#"<office:document xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0"
                    xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0"
                    office:mimetype="application/vnd.oasis.opendocument.text" office:version="1.3">
               <office:body><office:text><text:p>Checked.</text:p></office:text></office:body>
               </office:document>"#,
        );
        let options = ReaderOptions::default();
        let mut context = Context::pure();
        assert!(
            matches!(read_fodt(&input, &options, &mut context).map_err(Error::from),
            Err(Error::Parse(message)) if message == "Could not read styles")
        );
        context.set_compat_mode(weavon_core::CompatMode::Native);
        let doc = read_fodt(&input, &options, &mut context)?;
        assert_eq!(
            doc.blocks,
            [Block::Para(vec![Inline::Str("Checked.".into())])]
        );
        Ok(())
    }

    #[test]
    fn line_breaks_absorb_adjacent_spaces() -> Result<()> {
        let body = r#"<text:p>a <text:line-break/> b<text:line-break/><text:tab/>c<text:line-break/><text:s text:c="2"/>d<text:tab/>
e</text:p>"#;
        let doc = flat("", body, &mut Context::pure())?;
        let word = |text: &str| Inline::Str(text.into());
        assert_eq!(
            doc.blocks,
            vec![Block::Para(vec![
                word("a"),
                Inline::LineBreak,
                word("b"),
                Inline::LineBreak,
                word("c"),
                Inline::LineBreak,
                Inline::Space,
                word("d"),
                Inline::SoftBreak,
                word("e"),
            ])]
        );
        Ok(())
    }
}
