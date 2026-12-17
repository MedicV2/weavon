//! Checks that the DOCX reader shows the SVG part of a drawing. When the SVG
//! part or its relationship is missing, native mode shows the raster
//! fallback and compat mode shows no image, as
//! <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> does.

use weavon_archive::zip::ArchiveWriter;
use weavon_ast::{Block, Inline};
use weavon_core::{CompatMode, Context, Reader, ReaderOptions};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const PNG: &[u8] = b"\x89\x50\x4e\x47\x0d\x0a\x1a\x0a\x00\x00\x00\x0d\x49\x48\x44\x52\x00\x00\x00\x01\x00\x00\x00\x01\x08\x06\x00\x00\x00\x1f\x15\xc4\x89\x00\x00\x00\x0d\x49\x44\x41\x54\x78\xda\x63\xfc\xcf\xc0\x50\x0f\x00\x04\x85\x01\x80\x84\xa9\x8c\x21\x00\x00\x00\x00\x49\x45\x4e\x44\xae\x42\x60\x82";
const SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"/>"#;
const IMAGE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/image";

const DOCUMENT: &[u8] = br#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
  xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"
  xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"
  xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
  xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"
  xmlns:asvg="http://schemas.microsoft.com/office/drawing/2016/SVG/main">
  <w:body><w:p><w:r><w:drawing><wp:inline>
    <wp:extent cx="914400" cy="914400"/>
    <wp:docPr id="1" name="Picture 1" descr="alt"/>
    <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture">
      <pic:pic><pic:blipFill>
        <a:blip r:embed="rIdPng"><a:extLst>
          <a:ext uri="{96DAC541-7B7A-43D3-8B79-37D633B846F1}"><asvg:svgBlip r:embed="rIdSvg"/></a:ext>
        </a:extLst></a:blip>
      </pic:blipFill></pic:pic>
    </a:graphicData></a:graphic>
  </wp:inline></w:drawing></w:r></w:p></w:body>
</w:document>"#;

fn docx(svg_relationship: bool, svg_part: bool) -> TestResult<Vec<u8>> {
    let mut relationships = format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rIdPng" Type="{IMAGE}" Target="media/image1.png"/>"#
    );
    if svg_relationship {
        relationships +=
            &format!(r#"<Relationship Id="rIdSvg" Type="{IMAGE}" Target="media/image2.svg"/>"#);
    }
    relationships += "</Relationships>";
    let mut archive = ArchiveWriter::new();
    archive.write_deflated(
        "_rels/.rels",
        br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#,
    )?;
    archive.write_deflated("word/document.xml", DOCUMENT)?;
    archive.write_deflated("word/_rels/document.xml.rels", relationships.as_bytes())?;
    archive.write_deflated("word/media/image1.png", PNG)?;
    if svg_part {
        archive.write_deflated("word/media/image2.svg", SVG)?;
    }
    Ok(archive.finish()?)
}

fn images(bytes: &[u8], mode: CompatMode) -> TestResult<Vec<String>> {
    let Some(Reader::Binary(reader)) = weavon_docx::reader("docx") else {
        return Err("The DOCX reader reads bytes.".into());
    };
    let mut context = Context::pure();
    context.set_compat_mode(mode);
    let doc = reader.read(bytes, &ReaderOptions::default(), &mut context)?;
    Ok(doc
        .blocks
        .iter()
        .flat_map(|block| match block {
            Block::Para(items) => items.as_slice(),
            _ => &[],
        })
        .filter_map(|item| match item {
            Inline::Image(b) => Some(b.2.url.to_string()),
            _ => None,
        })
        .collect())
}

#[test]
fn docx_reader_shows_the_svg_part_of_a_drawing() -> TestResult {
    let bytes = docx(true, true)?;
    for mode in [CompatMode::Native, CompatMode::Pandoc3_14] {
        assert_eq!(images(&bytes, mode)?, ["media/image2.svg"], "{mode:?}");
    }
    Ok(())
}

#[test]
fn docx_reader_shows_the_raster_fallback_of_a_missing_svg_only_in_native_mode() -> TestResult {
    for bytes in [docx(false, true)?, docx(true, false)?] {
        assert_eq!(images(&bytes, CompatMode::Native)?, ["media/image1.png"]);
        assert_eq!(
            images(&bytes, CompatMode::Pandoc3_14)?,
            Vec::<String>::new()
        );
    }
    Ok(())
}
