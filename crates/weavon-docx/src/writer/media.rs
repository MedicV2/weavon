use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::{IntoText, text_from};

use crate::Result;
use weavon_archive::image::{ImageSize, image_size};
use weavon_archive::media::{
    OCTET_STREAM, decode_data_uri, decode_percent_bytes, extension_for_mime, image_size_and_mime,
    mime_from_extension,
};
use weavon_archive::mime;
use weavon_ast::walk::query_inlines;
use weavon_ast::{Attr, Inline, Pandoc, Target, Text};
use weavon_core::shared::{is_haskell_space, stringify};
use weavon_core::{Context, Diagnostic, Error, LogMessage, PathKind, ProcessRequest};
use weavon_vector::SvgLimits;

use super::Renderer;
use super::inlines::Run;
use super::xml::{Xml, bookmark_end};

/// HiDPI scale factor used when rasterizing SVG images to PNG in native mode.
const SVG_RASTER_SCALE: f64 = 2.0;

/// The number of EMUs (English Metric Units) in one point.
const EMU_PER_POINT: f64 = 12_700.0;

/// The largest extent that ECMA-376 permits (`ST_PositiveCoordinate`). Word
/// refuses a document with a larger extent, so the writer clamps to this
/// value. Pandoc writes the larger value.
const MAX_EMU: f64 = 27_273_042_316_900.0;

/// The text width in points that <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> uses for images when the
/// reference document does not give `w:pgSz` and `w:pgMar`.
pub(super) const PANDOC_PAGE_POINTS: i64 = 420;

pub(super) struct Image {
    pub(super) target: String,
    pub(super) mime: String,
    pub(super) bytes: Vec<u8>,
    id: u64,
    /// The size in inches for native mode.
    size: (f64, f64),
    /// The size in pixels and the resolution that <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> reads.
    pandoc: ImageSize,
    copy: SvgCopy,
}

/// The PNG copy of an SVG image, for a reader that cannot draw SVG.
pub(super) enum SvgCopy {
    /// The image is not an SVG.
    NotSvg,
    /// The conversion to PNG failed.
    Missing,
    /// The PNG bytes. Compat mode writes a new PNG part for each use of the
    /// image, as <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> does.
    Png(Vec<u8>),
    /// The relationship id of the one PNG part that native mode writes.
    Written(u64),
}

const SVG: &str = "image/svg+xml";

#[derive(Clone, Copy)]
pub(super) enum FetchFail {
    Missing,
    InvalidScheme,
}

/// The result of one image fetch in compat mode.
pub(super) enum Fetched {
    Failed(FetchFail),
    /// The bytes and the declared type, until the first use takes them.
    Image(Vec<u8>, Option<Text>),
    Used,
}

impl Renderer<'_> {
    pub(super) fn image(
        &mut self,
        out: &mut Xml,
        attr: &Attr,
        alt: &[Inline],
        target: &Target,
        run: Run<'_>,
        depth: usize,
    ) -> Result<()> {
        if !self.ensure_image(&target.url)? {
            return self.image_description(out, alt, target, run, depth);
        }
        let first = self.id();
        let second = self.id();
        let bookmark = self.bookmark(out, &attr.id);
        if let Some(&index) = self.media_index.get(target.url.as_str()) {
            let image = &self.media[index].1;
            let (cx, cy) = if self.native {
                dimensions(image.size, attr, self.options.dpi, self.width)
            } else {
                let (width, height) = pandoc_dimensions(attr, &self.figure_scales);
                pandoc_extent(image, width, height, self.options.dpi, self.page_points)
            };
            let id = image.id;
            let copy = match &image.copy {
                SvgCopy::NotSvg => None,
                SvgCopy::Missing => Some(None),
                SvgCopy::Written(png) => Some(Some(*png)),
                SvgCopy::Png(png) => {
                    let png = png.clone();
                    Some(Some(self.add_png(index, png)?))
                }
            };
            let alt = stringify(alt);
            let _ = write!(
                out,
                "<w:r><w:drawing><wp:inline><wp:extent cx=\"{cx}\" cy=\"{cy}\" /><wp:effectExtent b=\"0\" l=\"0\" r=\"0\" t=\"0\" /><wp:docPr descr=\""
            );
            out.escaped(&alt);
            out.raw("\" title=\"");
            out.escaped(&target.title);
            let _ = write!(
                out,
                "\" id=\"{first}\" name=\"Picture\" /><a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:pic><pic:nvPicPr><pic:cNvPr descr=\""
            );
            out.escaped(&target.url);
            let _ = write!(
                out,
                r#"" id="{second}" name="Picture" /><pic:cNvPicPr><a:picLocks noChangeArrowheads="1" noChangeAspect="1" /></pic:cNvPicPr></pic:nvPicPr><pic:blipFill>"#
            );
            match copy {
                None => {
                    let _ = write!(out, r#"<a:blip r:embed="rId{id}" />"#);
                }
                Some(png) => {
                    out.raw("<a:blip");
                    if let Some(png) = png {
                        let _ = write!(out, r#" r:embed="rId{png}""#);
                    }
                    let _ = write!(
                        out,
                        r#"><a:extLst><a:ext uri="{{28A0092B-C50C-407E-A947-70E740481C1C}}"><a14:useLocalDpi xmlns:a14="http://schemas.microsoft.com/office/drawing/2010/main" val="0" /></a:ext><a:ext uri="{{96DAC541-7B7A-43D3-8B79-37D633B846F1}}"><asvg:svgBlip xmlns:asvg="http://schemas.microsoft.com/office/drawing/2016/SVG/main" r:embed="rId{id}" /></a:ext></a:extLst></a:blip>"#
                    );
                }
            }
            let _ = write!(
                out,
                r#"<a:stretch><a:fillRect /></a:stretch></pic:blipFill><pic:spPr bwMode="auto"><a:xfrm><a:off x="0" y="0" /><a:ext cx="{cx}" cy="{cy}" /></a:xfrm><a:prstGeom prst="rect"><a:avLst /></a:prstGeom><a:noFill /><a:ln w="9525"><a:noFill /><a:headEnd /><a:tailEnd /></a:ln></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#
            );
        }
        bookmark_end(out, bookmark);
        Ok(())
    }

    pub(super) fn image_description(
        &mut self,
        out: &mut Xml,
        alt: &[Inline],
        target: &Target,
        run: Run<'_>,
        depth: usize,
    ) -> Result<()> {
        // Compat mode reports a failed fetch in `prepare_media`, before the render.
        let cached = self.fetched.get(target.url.as_str());
        if self.native || !matches!(cached, Some(Fetched::Failed(_))) {
            let message = match cached {
                Some(Fetched::Failed(FetchFail::InvalidScheme)) => {
                    LogMessage::CouldNotFetchResource(
                        target.url.clone(),
                        weavon_ast::join_text!(
                            weavon_core::invalid_scheme_message(&target.url),
                            "\nReplacing image with description."
                        )
                        .into_text(),
                    )
                }
                _ => LogMessage::CouldNotFetchResource(
                    target.url.clone(),
                    "replacing image with description".into_text(),
                ),
            };
            self.context.report(message);
        }
        self.inlines(out, alt, run, depth)
    }

    /// <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> fetches the images of the whole document before
    /// it writes. It reports each image that it cannot fetch, in document
    /// order, and then makes a PNG copy of each SVG image, in path order.
    pub(super) fn prepare_media(&mut self, doc: &Pandoc) {
        let mut sources = Vec::new();
        query_inlines(doc, |inline| {
            if let Inline::Image(image) = inline {
                sources.push(image.2.url.clone());
            }
        });
        let limit = self
            .context
            .limits
            .max_resource_size
            .min(self.budget.remaining() as u64);
        let mut svgs = BTreeMap::new();
        for source in sources {
            if !self.fetched.contains_key(source.as_str()) {
                let fetched = match fetch(self.context, &source, limit) {
                    Ok((bytes, declared)) => {
                        if compat_type(&source, declared.as_deref()) == SVG {
                            svgs.insert(source.to_string(), bytes.clone());
                        }
                        Fetched::Image(bytes, declared)
                    }
                    Err(fail) => Fetched::Failed(fail),
                };
                self.fetched.insert(source.to_string(), fetched);
            }
            if let Some(Fetched::Failed(fail)) = self.fetched.get(source.as_str()) {
                let message = if self.context.host().is_sandboxed() {
                    let name = if is_web_url(&source) {
                        source.to_string()
                    } else {
                        weavon_core::local_resource(&source, self.context.compat_mode())
                            .path()
                            .unwrap_or(&source)
                            .to_owned()
                    };
                    LogMessage::resource_not_found(&source, &name)
                } else {
                    match fail {
                        FetchFail::InvalidScheme => LogMessage::CouldNotFetchResource(
                            source.clone(),
                            weavon_ast::join_text!(
                                weavon_core::invalid_scheme_message(&source),
                                "\nReplacing image with description."
                            )
                            .into_text(),
                        ),
                        FetchFail::Missing => LogMessage::CouldNotFetchResource(
                            source,
                            "replacing image with description".into_text(),
                        ),
                    }
                };
                self.context.report(message);
            }
        }
        for (source, svg) in svgs {
            let png = self.rsvg(&source, &svg);
            self.svg_copies.insert(source, png);
        }
    }

    /// Converts an SVG image to PNG with `rsvg-convert`, as <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->
    /// does, and passes its standard error through.
    fn rsvg(&mut self, source: &str, svg: &[u8]) -> Option<Vec<u8>> {
        let dpi = weavon_core::shared::text_owned(self.options.dpi.to_string());
        let arguments = [
            "-f".into_text(),
            "png".into_text(),
            "-a".into_text(),
            "--dpi-x".into_text(),
            dpi.clone(),
            "--dpi-y".into_text(),
            dpi,
        ];
        let limit = self.context.limits.max_resource_size;
        let request = ProcessRequest {
            program: "rsvg-convert",
            arguments: &arguments,
            input: svg,
            working_directory: None,
            environment: &[],
            max_stdout_bytes: Some(limit),
            max_stderr_bytes: Some(limit),
        };
        let detail = match self.context.host().run_process_with(&request) {
            Ok(output) => {
                self.context.host().show_process_stderr(&output.stderr);
                if output.exit_code == 0 {
                    return Some(output.stdout);
                }
                "\"conversion from SVG failed\"".to_owned()
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => concat!(
                "\"check that rsvg-convert is in path.\\nrsvg-convert: createProcess: ",
                "posix_spawnp: does not exist (No such file or directory)\""
            )
            .to_owned(),
            Err(error) => {
                weavon_ast::join_text!(
                    "\"check that rsvg-convert is in path.\\nrsvg-convert: ",
                    error,
                    "\""
                )
            }
        };
        self.context.report(LogMessage::CouldNotConvertImage(
            source.into_text(),
            detail.into_text(),
        ));
        None
    }

    /// Writes a new PNG part for the SVG image at `index` and returns its
    /// relationship id.
    fn add_png(&mut self, index: usize, png: Vec<u8>) -> Result<u64> {
        self.budget.charge(png.len())?;
        let id = self.id();
        let target = self.media_target(id, "png");
        self.relation(id, "image", &target, false)?;
        if self.native {
            self.media[index].1.copy = SvgCopy::Written(id);
        }
        self.push_media(
            target.clone(),
            Image {
                pandoc: pandoc_size(&png, self.options.dpi),
                target,
                mime: "image/png".to_owned(),
                bytes: png,
                id,
                size: (0.0, 0.0),
                copy: SvgCopy::NotSvg,
            },
        );
        Ok(id)
    }

    fn push_media(&mut self, key: String, image: Image) {
        self.media_index
            .entry(key.clone())
            .or_insert(self.media.len());
        self.media.push((key, image));
    }

    /// Returns the part name of a new media file. A name that the reference
    /// document already uses takes the next id.
    fn media_target(&mut self, id: u64, extension: &str) -> String {
        let mut target = weavon_ast::join_text!("media/rId", id, ".", extension);
        while self
            .inherited_parts
            .contains(&weavon_data::concat2("word/", &target))
        {
            let suffix = self.id();
            target = weavon_ast::join_text!("media/rId", suffix, ".", extension);
        }
        target
    }

    pub(super) fn ensure_image(&mut self, source: &str) -> Result<bool> {
        if self.media_index.contains_key(source) {
            return Ok(true);
        }
        let limit = self
            .context
            .limits
            .max_resource_size
            .min(self.budget.remaining() as u64);
        let fetched = match self.fetched.get_mut(source) {
            Some(Fetched::Failed(_) | Fetched::Used) => None,
            Some(cached) => match std::mem::replace(cached, Fetched::Used) {
                Fetched::Image(bytes, declared) => Some((bytes, declared)),
                Fetched::Failed(_) | Fetched::Used => None,
            },
            None => match fetch(self.context, source, limit) {
                Ok(pair) => Some(pair),
                Err(fail) => {
                    self.fetched
                        .insert(source.to_owned(), Fetched::Failed(fail));
                    None
                }
            },
        };
        let Some((bytes, declared)) = fetched else {
            return Ok(false);
        };
        let native = self.context.compat_mode().is_native();
        let (mut pixels, sniffed) = image_size_and_mime(&bytes, None);
        let metafile = metafile(&bytes);
        let mime = if native {
            let is_image = |mime: &&str| mime.starts_with("image/");
            sniffed
                .or(metafile.map(|(mime, _)| mime))
                .or(declared.as_deref().filter(is_image))
                .or(mime_from_extension(source).filter(is_image))
        } else {
            Some(compat_type(source, declared.as_deref()))
        };
        let Some(mut mime) = mime.map(str::to_owned) else {
            return Ok(false);
        };
        let mut raster_scale: Option<f64> = None;
        let mut copy = SvgCopy::NotSvg;
        if native && is_svg(source, &bytes, &mime) {
            mime = SVG.to_owned();
            copy = SvgCopy::Missing;
            match weavon_vector::svg_to_png(&bytes, SVG_RASTER_SCALE, &SvgLimits::default()) {
                Err(error) => self.context.report(LogMessage::CouldNotConvertImage(
                    source.into_text(),
                    error.to_string().into_text(),
                )),
                Ok((png, width, height, unsupported)) => {
                    if !unsupported.is_empty() {
                        let mut features = Vec::new();
                        for feat in &unsupported {
                            if !features.contains(&feat.feature.as_str()) {
                                features.push(feat.feature.as_str());
                            }
                        }
                        self.context.emit_diagnostic(Diagnostic::warning(
                        "W_SVG_FEATURE_UNSUPPORTED",
                        format!(
                            "SVG '{source}' uses unsupported feature(s) skipped during rasterization: {}",
                            features.join(", ")
                        ),
                    ));
                    }
                    pixels = Some((width, height));
                    raster_scale = Some(SVG_RASTER_SCALE);
                    copy = SvgCopy::Png(png);
                }
            }
        } else if mime == SVG {
            copy = match self.svg_copies.remove(source).flatten() {
                Some(png) => SvgCopy::Png(png),
                None => SvgCopy::Missing,
            };
        }
        let extension = if native {
            extension_for_mime(&mime)
        } else {
            mime::preferred_extension(&mime).or_else(|| extension_for_mime(&mime))
        };
        let Some(extension) = extension else {
            return Ok(false);
        };
        self.budget
            .charge(bytes.len().saturating_add(source.len()))?;
        let id = self.id();
        let target = self.media_target(id, extension);
        self.relation(id, "image", &target, false)?;
        let size = match (raster_scale, pixels) {
            (Some(scale), Some((w, h))) => {
                let dpi = 72.0 * scale;
                (f64::from(w.max(1)) / dpi, f64::from(h.max(1)) / dpi)
            }
            _ => match metafile {
                Some((_, inches)) => inches,
                None => intrinsic_size(&bytes, pixels),
            },
        };
        self.push_media(
            source.to_owned(),
            Image {
                pandoc: pandoc_size(&bytes, self.options.dpi),
                target,
                mime,
                bytes,
                id,
                size,
                copy,
            },
        );
        Ok(true)
    }
}

/// <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> takes the stored type of a media item, a data URI
/// or a web response, and the extension of a local file.
fn compat_type<'a>(source: &str, declared: Option<&'a str>) -> &'a str {
    declared.or(mime::by_path(source)).unwrap_or(OCTET_STREAM)
}

fn is_svg(source: &str, bytes: &[u8], mime: &str) -> bool {
    let base_mime = mime.split(';').next().unwrap_or("").trim();
    if base_mime.eq_ignore_ascii_case("image/svg+xml") {
        return true;
    }
    if source
        .split(['?', '#'])
        .next()
        .is_some_and(|path| path.to_ascii_lowercase().ends_with(".svg"))
    {
        return true;
    }
    let prefix = &bytes[..bytes.len().min(1024)];
    std::str::from_utf8(prefix).is_ok_and(|head| head.contains("<svg"))
}

fn fetch(
    context: &mut Context,
    source: &str,
    limit: u64,
) -> std::result::Result<(Vec<u8>, Option<weavon_ast::Text>), FetchFail> {
    if let Some(item) = context.media.get(source) {
        return (item.contents.len() as u64 <= limit)
            .then(|| (item.contents.clone(), Some(item.mime_type.clone())))
            .ok_or(FetchFail::Missing);
    }
    if source.starts_with("data:") {
        let (mime, bytes) = decode_data_uri(source, limit).ok_or(FetchFail::Missing)?;
        return Ok((bytes, Some(text_from(&mime))));
    }
    if is_web_url(source) {
        return fetch_url(context, source, limit).map_err(|_| FetchFail::Missing);
    }
    if let Some(resolved) =
        weavon_core::resolve_resource_url(context.state.source_url.as_deref(), source)
    {
        return fetch_url(context, &resolved, limit).map_err(|_| FetchFail::Missing);
    }
    let mode = context.compat_mode();
    let resource = weavon_core::local_resource(source, mode);
    let name = match &resource {
        weavon_core::LocalResource::Path(name)
        | weavon_core::LocalResource::FileUri { path: name, .. } => name.as_str(),
        weavon_core::LocalResource::InvalidFileUri => return Err(FetchFail::Missing),
        weavon_core::LocalResource::InvalidScheme => return Err(FetchFail::InvalidScheme),
    };
    let path = find_on_resource_path(name, context).ok_or(FetchFail::Missing)?;
    let bytes = context
        .read_file_limited(&path, limit as usize)
        .map_err(|_| FetchFail::Missing)?;
    context.report(LogMessage::LoadedResource(
        text_from(source),
        text_from(&path),
    ));
    let declared = mime::by_path(resource.mime_source(source, mode)).map(weavon_ast::Text::new);
    Ok((bytes, declared))
}

/// Returns the MIME type and the size in inches of a WMF file with a placeable
/// header or of an EMF file. The size comes from the bounding box of the WMF
/// header or from the frame of the EMF header.
fn metafile(bytes: &[u8]) -> Option<(&'static str, (f64, f64))> {
    let i16_at = |at: usize| {
        Some(f64::from(i16::from_le_bytes(
            bytes.get(at..at + 2)?.try_into().ok()?,
        )))
    };
    let i32_at = |at: usize| {
        Some(f64::from(i32::from_le_bytes(
            bytes.get(at..at + 4)?.try_into().ok()?,
        )))
    };
    let positive = |(w, h): (f64, f64)| (w > 0.0 && h > 0.0).then_some((w, h));
    if bytes.starts_with(&[0xD7, 0xCD, 0xC6, 0x9A]) {
        let units = f64::from(u16::from_le_bytes(bytes.get(14..16)?.try_into().ok()?));
        let width = (i16_at(10)? - i16_at(6)?).abs() / units;
        let height = (i16_at(12)? - i16_at(8)?).abs() / units;
        return Some((
            "image/x-wmf",
            positive((width, height)).unwrap_or((1.0, 1.0)),
        ));
    }
    if bytes.starts_with(&[1, 0, 0, 0]) && bytes.get(40..44) == Some(b" EMF") {
        const HUNDREDTHS_OF_MM_PER_INCH: f64 = 2540.0;
        let width = (i32_at(32)? - i32_at(24)?) / HUNDREDTHS_OF_MM_PER_INCH;
        let height = (i32_at(36)? - i32_at(28)?) / HUNDREDTHS_OF_MM_PER_INCH;
        return Some((
            "image/x-emf",
            positive((width, height)).unwrap_or((1.0, 1.0)),
        ));
    }
    None
}

fn intrinsic_size(bytes: &[u8], pixels: Option<(u32, u32)>) -> (f64, f64) {
    let (w, h) = pixels.unwrap_or((120, 120));
    let (x, y) = density(bytes).unwrap_or((72.0, 72.0));
    (f64::from(w.max(1)) / x, f64::from(h.max(1)) / y)
}

fn density(bytes: &[u8]) -> Option<(f64, f64)> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let mut chunk = bytes.get(8..)?;
        while chunk.len() >= 12 {
            let size = u32::from_be_bytes(chunk.get(..4)?.try_into().ok()?) as usize;
            if chunk.get(4..8)? == b"pHYs" && size == 9 && chunk.get(16) == Some(&1) {
                let x = u32::from_be_bytes(chunk.get(8..12)?.try_into().ok()?);
                let y = u32::from_be_bytes(chunk.get(12..16)?.try_into().ok()?);
                return (x > 0 && y > 0).then_some((f64::from(x) * 0.0254, f64::from(y) * 0.0254));
            }
            if chunk.get(4..8)? == b"IDAT" {
                break;
            }
            chunk = chunk.get(size.checked_add(12)?..)?;
        }
    } else if bytes.starts_with(b"\xff\xd8\xff\xe0") && bytes.get(6..11)? == b"JFIF\0" {
        let unit = match bytes.get(13)? {
            1 => 1.0,
            2 => 2.54,
            _ => return None,
        };
        let x = u16::from_be_bytes(bytes.get(14..16)?.try_into().ok()?);
        let y = u16::from_be_bytes(bytes.get(16..18)?.try_into().ok()?);
        return (x > 0 && y > 0).then_some((f64::from(x) * unit, f64::from(y) * unit));
    }
    None
}

fn dimensions(size: (f64, f64), attr: &Attr, dpi: i64, text_width: i64) -> (i64, i64) {
    let dpi = dpi.max(1) as f64;
    let max = text_width as f64 / 1440.0;
    let width = attr.get("width").and_then(|value| inches(value, dpi, max));
    let height = attr.get("height").and_then(|value| inches(value, dpi, max));
    let (width, height) = match (width, height) {
        (Some(w), Some(h)) => (w, h),
        (Some(w), None) => (w, w * size.1 / size.0),
        (None, Some(h)) => (h * size.0 / size.1, h),
        (None, None) => size,
    };
    let scale = (max / width).min(1.0);
    (
        extent((width * scale * 914_400.0).round()),
        extent((height * scale * 914_400.0).round()),
    )
}

fn inches(value: &str, dpi: f64, max: f64) -> Option<f64> {
    let split = value
        .find(|ch: char| !ch.is_ascii_digit() && ch != '.')
        .unwrap_or(value.len());
    let number = value.at(..split).parse::<f64>().ok()?;
    let factor = weavon_ast::match_name! { value[split..].trim(),
        "in" => 1.0,
        "cm" => 1.0 / 2.54,
        "mm" => 1.0 / 25.4,
        "pt" => 1.0 / 72.0,
        "pc" => 1.0 / 6.0,
        "%" => max / 100.0,
        "px" | "" => 1.0 / dpi,
        _ => return None,
    };
    let result = number * factor;
    (result.is_finite() && result > 0.0).then_some(result)
}

/// Converts a whole number of EMUs to an attribute value. NaN becomes 0, and
/// the value stays in the range of `ST_PositiveCoordinate`.
fn extent(value: f64) -> i64 {
    if value.is_nan() {
        return 0;
    }
    value.clamp(0.0, MAX_EMU) as i64
}

/// Returns the size and resolution of an image as <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> reads them.
/// Pandoc uses 300 by 200 pixels at 72 dpi for an image that it cannot read.
/// A size or a resolution of 0 would make an infinite or a NaN extent, so
/// the writer uses 1 pixel and 72 dpi then.
fn pandoc_size(bytes: &[u8], dpi: i64) -> ImageSize {
    let dpi = u32::try_from(dpi.max(1)).unwrap_or(u32::MAX);
    let size = image_size(bytes, dpi).unwrap_or(ImageSize {
        width: 300,
        height: 200,
        dpi_x: 72,
        dpi_y: 72,
    });
    let resolution = |value: u32| if value == 0 { 72 } else { value };
    ImageSize {
        width: size.width.max(1),
        height: size.height.max(1),
        dpi_x: resolution(size.dpi_x),
        dpi_y: resolution(size.dpi_y),
    }
}

/// The width and height attributes of an image in <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact -->: a missing or
/// invalid attribute is `None`. In a figure with more than one block, Pandoc
/// scales each image by `1 / blocks` for each enclosing figure, from the
/// outermost one.
fn pandoc_dimensions(attr: &Attr, scales: &[f64]) -> (Option<Dimension>, Option<Dimension>) {
    let mut width = attr.get("width").and_then(Dimension::parse);
    let mut height = attr.get("height").and_then(Dimension::parse);
    for &factor in scales {
        width = width.unwrap_or(Dimension::Percent(100.0)).scale(factor);
        height = height.and_then(|dimension| dimension.scale(factor));
    }
    (width, height)
}

/// Returns `cx` and `cy` as <!-- fact:pandoc_version -->Pandoc 3.14<!-- /fact --> computes them in its DOCX writer.
/// An absolute size has the image ratio in pixels. A percentage has priority
/// over an absolute size and is relative to the text width. Pandoc truncates
/// each value, and an image wider than the text width gets the text width.
fn pandoc_extent(
    image: &Image,
    width: Option<Dimension>,
    height: Option<Dimension>,
    dpi: i64,
    page_points: i64,
) -> (i64, i64) {
    let page = page_points.max(0) as f64;
    let dpi = dpi.max(1) as f64;
    let size = image.pandoc;
    let (px, py) = (f64::from(size.width), f64::from(size.height));
    let ratio = px / py;
    let points =
        |dimension: Option<Dimension>| dimension.and_then(|dimension| dimension.points(dpi));
    let (mut x, mut y) = match (points(width), points(height)) {
        (Some(w), Some(h)) => (w, h),
        (Some(w), None) => (w, w / ratio),
        (None, Some(h)) => (h * ratio, h),
        (None, None) => (
            px * 72.0 / f64::from(size.dpi_x),
            py * 72.0 / f64::from(size.dpi_y),
        ),
    };
    let percent = |dimension: Option<Dimension>| match dimension {
        Some(Dimension::Percent(value)) => Some(value / 100.0 * page),
        _ => None,
    };
    match (percent(width), percent(height)) {
        (Some(w), Some(h)) => (x, y) = (w, h),
        (Some(w), None) => (x, y) = (w, y / x * w),
        (None, Some(h)) => (x, y) = (x / y * h, h),
        (None, None) => {}
    }
    let (x, y) = (x * EMU_PER_POINT, y * EMU_PER_POINT);
    let page = page * EMU_PER_POINT;
    if x > page {
        (extent(page), extent((page / x * y).floor()))
    } else {
        (extent(x.floor()), extent(y.floor()))
    }
}

/// A length from the `width` or `height` attribute of an image, as Pandoc
/// 3.14 reads it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Dimension {
    /// A whole number of pixels.
    Pixel(f64),
    Inch(f64),
    Centimeter(f64),
    Millimeter(f64),
    Point(f64),
    Pica(f64),
    /// One em is 11/64 inch.
    Em(f64),
    Percent(f64),
}

impl Dimension {
    /// Reads digits with an optional fraction (`2`, `2.5`, but not `.5`,
    /// `2.` or `1e3`), optional spaces and a unit.
    fn parse(value: &str) -> Option<Self> {
        let integer = value.bytes().take_while(u8::is_ascii_digit).count();
        if integer == 0 {
            return None;
        }
        let mut end = integer;
        if value.at(end..).starts_with('.') {
            let fraction = value
                .at(end + 1..)
                .bytes()
                .take_while(u8::is_ascii_digit)
                .count();
            if fraction > 0 {
                end += 1 + fraction;
            }
        }
        let number = value.at(..end).parse::<f64>().ok()?;
        Some(
            weavon_ast::match_name! { value[end..].trim_start_matches(is_haskell_space),
                "" | "px" => Self::Pixel(number.floor()),
                "in" => Self::Inch(number),
                "cm" => Self::Centimeter(number),
                "mm" => Self::Millimeter(number),
                "pt" => Self::Point(number),
                "pc" => Self::Pica(number),
                "em" => Self::Em(number),
                "%" => Self::Percent(number),
                _ => return None,
            },
        )
    }

    /// Returns an absolute length in points at `dpi` pixels per inch;
    /// `None` for a percentage.
    fn points(self, dpi: f64) -> Option<f64> {
        let inches = match self {
            Self::Pixel(value) => return Some(value / dpi * 72.0),
            Self::Percent(_) => return None,
            Self::Inch(value) => value,
            Self::Centimeter(value) => value * 0.393_700_787_4,
            Self::Millimeter(value) => value * 0.039_370_078_74,
            Self::Point(value) => value / 72.0,
            Self::Pica(value) => value / 6.0,
            Self::Em(value) => value * (11.0 / 64.0),
        };
        Some(72.0 * inches)
    }

    /// Multiplies the length by `factor` as Pandoc does when it writes the
    /// attribute again and reads it later. A pixel count is rounded half to
    /// even. A percentage keeps all digits, but Pandoc writes a value below
    /// 0.1 or from 10^7 in scientific notation, which it cannot read again.
    /// Other units keep 5 decimals.
    fn scale(self, factor: f64) -> Option<Self> {
        let fixed = |value: f64| show_fl(factor * value);
        Some(match self {
            Self::Pixel(value) => {
                let value = (factor * value).round_ties_even();
                if !value.is_finite() {
                    return None;
                }
                Self::Pixel(value)
            }
            Self::Percent(value) => {
                let value = factor * value;
                if value != 0.0 && !(0.1..1e7).contains(&value) {
                    return None;
                }
                Self::Percent(value)
            }
            Self::Inch(value) => Self::Inch(fixed(value)?),
            Self::Centimeter(value) => Self::Centimeter(fixed(value)?),
            Self::Millimeter(value) => Self::Millimeter(fixed(value)?),
            Self::Point(value) => Self::Point(fixed(value)?),
            Self::Pica(value) => Self::Pica(fixed(value)?),
            Self::Em(value) => Self::Em(fixed(value)?),
        })
    }
}

/// Rounds a non-negative number to 5 decimals as Haskell `showFFloat (Just 5)`
/// does: it rounds the shortest decimal form of the number, half to even.
/// Returns `None` for a value that Pandoc cannot read again.
fn show_fl(value: f64) -> Option<f64> {
    const DECIMALS: i64 = 5;
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    if value == 0.0 {
        return Some(0.0);
    }
    // `{:e}` gives the shortest digits that identify the number, as the
    // Haskell function `floatToDigits` does.
    let text = format!("{value:e}");
    let (mantissa, exponent) = text.split_once('e')?;
    let exponent = exponent.parse::<i64>().ok()?;
    let digits: Vec<u8> = mantissa
        .bytes()
        .filter(u8::is_ascii_digit)
        .map(|digit| digit - b'0')
        .collect();
    // The value is 0.d1 d2 d3 ... times 10^point.
    let point = exponent + 1;
    let mut all = Vec::new();
    if point < 0 {
        all.resize(usize::try_from(-point).ok()?, 0);
    }
    all.extend_from_slice(&digits);
    let keep = usize::try_from(point.max(0) + DECIMALS).ok()?;
    let mut kept: Vec<u8> = all.iter().copied().take(keep).collect();
    kept.resize(keep, 0);
    let rest = all.get(keep..).unwrap_or_default();
    let previous_even = kept.last().is_none_or(|digit| digit % 2 == 0);
    let round_up = match rest.split_first() {
        Some((5, tail)) if previous_even && tail.iter().all(|digit| *digit == 0) => false,
        Some((first, _)) => *first >= 5,
        None => false,
    };
    if round_up {
        let mut index = kept.len();
        loop {
            if index == 0 {
                kept.insert(0, 1);
                break;
            }
            index -= 1;
            if kept.copy_at(index) == 9 {
                *kept.at_mut(index) = 0;
            } else {
                *kept.at_mut(index) += 1;
                break;
            }
        }
    }
    let split = kept.len() - usize::try_from(DECIMALS).ok()?;
    let mut number: String = kept
        .at(..split)
        .iter()
        .map(|d| char::from(b'0' + d))
        .collect();
    if number.is_empty() {
        number.push('0');
    }
    number.push('.');
    number.extend(kept.at(split..).iter().map(|d| char::from(b'0' + d)));
    number.parse().ok()
}

pub(super) fn resource_path(name: &str, context: &mut Context) -> Option<String> {
    if let Some(uri) = name.strip_prefix("file://") {
        let uri = uri
            .strip_prefix("localhost")
            .filter(|path| path.starts_with('/'))
            .unwrap_or(uri);
        if !uri.starts_with('/') {
            return None;
        }
        let path = uri.split(['?', '#']).next()?;
        if !valid_uri_path(path) {
            return None;
        }
        let bytes = decode_percent_bytes(path, path.len())?;
        if bytes.contains(&0) {
            return None;
        }
        return String::from_utf8(bytes).ok();
    }
    find_on_resource_path(name, context)
}

fn find_on_resource_path(name: &str, context: &mut Context) -> Option<String> {
    if name.starts_with('/') || Path::new(name).is_absolute() {
        return Some(name.to_owned());
    }
    for dir in context.state.resource_path.clone() {
        let path = if dir == "." {
            name.into()
        } else {
            let sep = if dir.contains('\\') && !dir.contains('/') {
                "\\"
            } else {
                "/"
            };
            format!("{}{sep}{name}", dir.trim_end_matches(['/', '\\']))
        };
        if is_file(context, &path) {
            return Some(path);
        }
    }
    None
}

pub(super) fn is_file(context: &mut Context, path: &str) -> bool {
    matches!(context.host().path_kind(path, true), Ok(PathKind::File))
}

fn valid_uri_path(path: &str) -> bool {
    let mut bytes = path.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            if !bytes.next().is_some_and(|b| b.is_ascii_hexdigit())
                || !bytes.next().is_some_and(|b| b.is_ascii_hexdigit())
            {
                return false;
            }
        } else if !byte.is_ascii_alphanumeric() && !b"-._~!$&'()*+,;=:@/".contains(&byte) {
            return false;
        }
    }
    true
}

pub(super) fn is_web_url(source: &str) -> bool {
    source.starts_with("http://") || source.starts_with("https://")
}

pub(super) fn fetch_url(
    context: &mut Context,
    source: &str,
    limit: u64,
) -> Result<(Vec<u8>, Option<weavon_ast::Text>)> {
    let headers = context.state.request_headers.clone();
    let response = context.host().fetch_url(source, &headers)?;
    if response.0.len() as u64 > limit {
        return Err(Error::Http {
            url: text_from(source),
            message: weavon_ast::join_text!("The response exceeds the limit of ", limit, " bytes.")
                .into_text(),
        }
        .into());
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::{Dimension, show_fl};

    #[test]
    fn reads_dimensions_as_pandoc_does() {
        assert_eq!(Dimension::parse("120.7"), Some(Dimension::Pixel(120.0)));
        assert_eq!(Dimension::parse("2.5in"), Some(Dimension::Inch(2.5)));
        assert_eq!(Dimension::parse("3em"), Some(Dimension::Em(3.0)));
        assert_eq!(Dimension::parse("50%"), Some(Dimension::Percent(50.0)));
        assert_eq!(Dimension::parse("2 \t\u{a0}in"), Some(Dimension::Inch(2.0)));
        assert_eq!(Dimension::parse("120 "), Some(Dimension::Pixel(120.0)));
        for invalid in [
            "",
            ".5in",
            "2.in",
            "1e3px",
            "-2in",
            " 2in",
            "2in ",
            "2\u{2028}in",
            "2IN",
            "50%25",
        ] {
            assert_eq!(Dimension::parse(invalid), None, "{invalid}");
        }
        let infinite = format!("1{}in", "0".repeat(400));
        assert_eq!(
            Dimension::parse(&infinite),
            Some(Dimension::Inch(f64::INFINITY))
        );
    }

    #[test]
    fn rounds_like_show_ffloat_with_5_decimals() {
        let cases = [
            (1.0 / 3.0, 0.33333),
            (0.123_455, 0.12346),
            (0.123_445, 0.12344),
            (1.234_565, 1.23456),
            (3.999_995, 4.0),
            (0.000_004_9, 0.0),
            (0.000_005_1, 0.000_01),
            (1e20, 1e20),
            (0.0, 0.0),
        ];
        for (value, expected) in cases {
            assert_eq!(show_fl(value), Some(expected), "{value}");
        }
        assert_eq!(show_fl(f64::INFINITY), None);
        assert_eq!(show_fl(f64::NAN), None);
    }

    #[test]
    fn scaled_dimensions_follow_the_written_attribute() {
        assert_eq!(
            Dimension::Pixel(101.0).scale(0.5),
            Some(Dimension::Pixel(50.0))
        );
        assert_eq!(
            Dimension::Pixel(103.0).scale(0.5),
            Some(Dimension::Pixel(52.0))
        );
        assert_eq!(
            Dimension::Percent(0.3).scale(1.0 / 3.0),
            None,
            "0.09999999999999999 has a scientific form"
        );
        assert_eq!(
            Dimension::Percent(100.0).scale(1.0 / 3.0),
            Some(Dimension::Percent(100.0 * (1.0 / 3.0)))
        );
        assert_eq!(
            Dimension::Inch(1.0).scale(1.0 / 3.0),
            Some(Dimension::Inch(0.33333))
        );
    }
}
