//! JPEG and PNG images for the embedded engine.
//!
//! A JPEG file goes into the PDF without change, with the `DCTDecode`
//! filter. The engine reads only the frame header, so it does not decode
//! the pixels. A PNG file is decoded, then its color samples and its alpha
//! samples go into the PDF as 8-bit `FlateDecode` streams. An image that the
//! engine cannot read or that is larger than the limits gives a warning,
//! and the PDF shows the alt text instead. A limit of the document never
//! makes an image smaller.

use std::collections::HashMap;
use std::io::{Read, Write as _};
use weavon_ast::slicing::SliceExt as _;

use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use weavon_archive::fetch::fetch_resource;
use weavon_archive::image::image_size;
use weavon_ast::Attr;
use weavon_core::shared::sha256_hex;
use weavon_core::{Context, Diagnostic, Error};

use crate::{BoxError, PdfResult as Result};
use weavon_vector::{PdfExtGState, SvgLimits, parse_svg};

use super::image_decode::{self, DecodedImage, check_input_dimensions, target_dimensions};
use super::page_import::ImportedPage;

mod jpeg_info;
mod png;

use jpeg_info::parse_jpeg;
use png::{PNG_SIGNATURE, decode_png};
#[cfg(test)]
use png::{inflate_reserve, paeth, sample, to_8_bits, unfilter};

/// The largest width or height of an image, in pixels.
pub(super) const MAX_DIMENSION: u32 = 8192;
/// The largest decoded buffer of one PNG image, in bytes.
pub(super) const MAX_IMAGE_BYTES: usize = 32 << 20;
/// One MiB, in bytes.
const MIB: u64 = 1 << 20;
/// The default limit of the image bytes in one PDF, in MiB.
const DEFAULT_IMAGE_MIB: u64 = 256;
/// The largest value of `-V pdf-max-image-mib`.
pub(super) const MAX_IMAGE_MIB: u64 = 4096;
/// The largest number of different images in one document, and of image
/// sources that load. A source with the bytes of an earlier image loads too.
/// A document can have one SVG image for each formula.
pub(super) const MAX_IMAGES: usize = 4096;
/// The largest number of image sources that fail in one document, so many
/// broken images cannot repeat the work.
pub(super) const MAX_FAILED_SOURCES: usize = 1024;
/// The largest width or height of an image on the page, in points. It is
/// the largest page side.
pub(super) const MAX_POINTS: f64 = 14_400.0;
/// The smallest width or height of an image on the page, in points.
const MIN_POINTS: f64 = 0.5;
/// The largest initial buffer for decompressed PNG data. The buffer grows
/// only when the data is really there.
const INFLATE_RESERVE: usize = 256 * 1024;

/// The color space of the color samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ColorSpace {
    Gray,
    Rgb,
    Cmyk,
}

impl ColorSpace {
    pub(super) fn name(self) -> &'static str {
        match self {
            ColorSpace::Gray => "DeviceGray",
            ColorSpace::Rgb => "DeviceRGB",
            ColorSpace::Cmyk => "DeviceCMYK",
        }
    }
}

/// The compression of the color samples.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Filter {
    /// The JPEG bytes without change.
    Dct,
    /// 8-bit samples, compressed with zlib.
    Flate,
}

/// An image that is ready for a PDF image object.
#[derive(Debug)]
pub(super) struct Image {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) color: ColorSpace,
    pub(super) filter: Filter,
    /// The stream data: JPEG bytes, or compressed 8-bit samples.
    pub(super) data: Vec<u8>,
    /// `true` for an Adobe CMYK JPEG, which stores inverted values. The PDF
    /// then gets `/Decode [1 0 1 0 1 0 1 0]`.
    pub(super) inverted: bool,
    /// Compressed 8-bit alpha samples for a soft mask, if the image has
    /// transparent pixels.
    pub(super) alpha: Option<Vec<u8>>,
    /// The natural width and height in points, from the image resolution.
    pub(super) natural: (f64, f64),
    /// The vector content of an image that is a form XObject.
    pub(super) form: Option<Form>,
    /// The baseline of an SVG image in points above the bottom edge at the
    /// natural size. `None` when the SVG does not state one.
    pub(super) baseline: Option<f64>,
}

/// The content of a form XObject image.
#[derive(Debug)]
pub(super) enum Form {
    /// An SVG image before its content stream exists. The PDF writer parses
    /// `data` again with `limits`, so the document keeps no parsed image.
    Svg {
        data: Vec<u8>,
        limits: SvgLimits,
        source: String,
    },
    /// A content stream of `width` × `height` units.
    Vector {
        ops: String,
        width: f64,
        height: f64,
        gstates: Vec<PdfExtGState>,
    },
    /// The first page of a PDF file.
    Page(Box<ImportedPage>),
}

impl Image {
    /// Returns an image that is a form XObject.
    fn form(form: Form, natural: (f64, f64)) -> Self {
        Image {
            width: 0,
            height: 0,
            color: ColorSpace::Rgb,
            filter: Filter::Flate,
            data: Vec::new(),
            inverted: false,
            alpha: None,
            natural,
            form: Some(form),
            baseline: None,
        }
    }
}

/// Returns `true` for SVG bytes, from the media type, the file name or the
/// start of the content.
fn is_svg(bytes: &[u8], url: &str, mime: &str) -> bool {
    if mime.eq_ignore_ascii_case("image/svg+xml") {
        return true;
    }
    let path = url.split(['?', '#']).next().unwrap_or(url);
    if path.to_ascii_lowercase().ends_with(".svg") {
        return true;
    }
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(1024)]).to_ascii_lowercase();
    let head = head.trim_start_matches('\u{FEFF}').trim_start();
    head.starts_with("<svg")
        || (head.starts_with("<?xml") || head.starts_with("<!doctype svg")) && head.contains("<svg")
}

/// Why an image did not load.
pub(super) struct Failure(Box<FailureKind>);

enum FailureKind {
    /// The conversion must stop, for example at the deadline.
    Stop(BoxError),
    /// Fetching or reading the image file failed (missing file, permissions, sandbox).
    Fetch {
        reason: String,
        sandbox_network: bool,
    },
    /// The PDF shows the alt text in place of the image.
    Skip(String),
    /// The image does not fit in the image limit of the document, so the PDF
    /// shows the alt text in place of the image.
    Budget(String),
    /// A CMYK image under the sRGB output intent of PDF/A that could not be
    /// converted to sRGB: the PDF shows the alt text in place of the image.
    PdfaCmyk,
}

impl From<Error> for Failure {
    #[cold]
    #[inline(never)]
    fn from(error: Error) -> Self {
        Failure(Box::new(FailureKind::Stop(error.into())))
    }
}

impl From<BoxError> for Failure {
    #[cold]
    #[inline(never)]
    fn from(error: BoxError) -> Self {
        Failure(Box::new(FailureKind::Stop(error)))
    }
}

#[cold]
#[inline(never)]
pub(super) fn skip_str(reason: String) -> Failure {
    Failure(Box::new(FailureKind::Skip(reason)))
}

pub(super) fn skip<T>(reason: impl Into<String>) -> std::result::Result<T, Failure> {
    Err(skip_str(reason.into()))
}

#[cold]
#[inline(never)]
fn fetch_fail<T>(
    reason: impl Into<String>,
    sandbox_network: bool,
) -> std::result::Result<T, Failure> {
    Err(Failure(Box::new(FailureKind::Fetch {
        reason: reason.into(),
        sandbox_network,
    })))
}

/// The image byte limits of one document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ImageLimit {
    /// The largest sum of the image bytes that the PDF stores. An SVG image
    /// counts its file bytes.
    document: u64,
    /// The largest sum of the decoded bytes that the document can try to
    /// use. An image that fails to decode counts too.
    work: u64,
    /// A larger `-V pdf-max-image-mib` value gives a larger limit.
    can_raise: bool,
}

impl ImageLimit {
    /// Returns the limits for `requested_mib`, the value of
    /// `-V pdf-max-image-mib`, or for [`DEFAULT_IMAGE_MIB`]. The PDF limit
    /// is at most `max_output` bytes, and the work limit is 4 times the PDF
    /// limit.
    pub(super) fn new(requested_mib: Option<u64>, max_output: u64) -> Self {
        let document = requested_mib
            .unwrap_or(DEFAULT_IMAGE_MIB)
            .saturating_mul(MIB)
            .min(max_output);
        ImageLimit {
            document,
            work: document.saturating_mul(4),
            can_raise: document < max_output.min(MAX_IMAGE_MIB * MIB),
        }
    }
}

/// Returns a number of bytes in MiB, with one decimal place when the number
/// is not a whole number of MiB.
fn mib(bytes: u64) -> String {
    if bytes.is_multiple_of(MIB) {
        format!("{}", bytes / MIB)
    } else {
        format!("{:.1}", bytes as f64 / MIB as f64)
    }
}

#[cold]
#[inline(never)]
fn over_budget(reason: String) -> Failure {
    Failure(Box::new(FailureKind::Budget(reason)))
}

/// Returns the bytes that the PDF stores for an image.
fn stored_len(image: &Image) -> u64 {
    let alpha = image.alpha.as_ref().map_or(0, Vec::len);
    (image.data.len() as u64).saturating_add(alpha as u64)
}

/// The bytes that one more image can use.
#[derive(Clone, Copy)]
struct Budget {
    /// The stored bytes that are left of the PDF limit.
    document: u64,
    /// The decoded bytes that are left of the work limit.
    work: u64,
    /// The limits of the document, for the messages.
    limit: ImageLimit,
}

impl Budget {
    /// Fails before a decode that needs `work` decoded bytes and gives at
    /// least `color` bytes of color samples.
    fn decode(self, work: u64, color: u64) -> std::result::Result<(), Failure> {
        if work > self.work {
            return Err(over_budget(weavon_ast::join_text!(
                "the images of the document tried to decode more than ",
                mib(self.limit.work),
                " MiB"
            )));
        }
        // Deflate makes data at most 1032 times smaller, and zlib adds 6 bytes.
        self.store(color / 1032 + 6)
    }

    /// Fails when the PDF cannot store `stored` more bytes.
    fn store(self, stored: u64) -> std::result::Result<(), Failure> {
        if stored > self.document {
            return Err(over_budget(weavon_ast::join_text!(
                "the images of the document need more than ",
                mib(self.limit.document),
                " MiB in the PDF"
            )));
        }
        Ok(())
    }
}

/// Cached outcome of compiling and importing one LaTeX fragment: either
/// `(image_index, natural_size_pt)` or the diagnostic failure reason.
pub(super) type FragmentCacheEntry = std::result::Result<(usize, (f64, f64)), String>;

/// The images of one document. Each different image loads one time, and
/// identical image bytes share one PDF object.
pub(super) struct ImageStore {
    images: Vec<Image>,
    by_digest: HashMap<String, usize>,
    by_url: Vec<(String, Option<usize>)>,
    /// Cached LaTeX fragment imports keyed by `(preamble, source)` digest so
    /// multi-pass layout reuses imported pages without double-counting slots.
    by_fragment: Vec<(String, FragmentCacheEntry)>,
    /// The stored bytes of the images in `images`.
    stored: u64,
    /// The decoded bytes of all images that passed the budget check before
    /// the decode, also the images that failed after it.
    work: u64,
    /// The image byte limits of the document.
    limit: ImageLimit,
    /// The number of sources that loaded.
    loaded_sources: usize,
    /// The number of sources that failed.
    failed_sources: usize,
    /// A source limit stopped the loads, and its warning exists.
    stopped: bool,
    /// PDF/A is active: the output intent is sRGB, so a CMYK image does not
    /// show.
    pdfa: bool,
}

impl ImageStore {
    /// Returns an empty store. With `pdfa`, a CMYK image gives
    /// `W_PDF_PDFA_CMYK_IMAGE` and the PDF shows its alt text.
    pub(super) fn new(pdfa: bool, limit: ImageLimit) -> Self {
        ImageStore {
            images: Vec::new(),
            by_digest: HashMap::new(),
            by_url: Vec::new(),
            by_fragment: Vec::new(),
            stored: 0,
            work: 0,
            limit,
            loaded_sources: 0,
            failed_sources: 0,
            stopped: false,
            pdfa,
        }
    }

    /// Loads the image at `url` and returns its index. Returns `None` when
    /// the PDF must show the alt text. A failed image gives the warning
    /// `W_PDF_IMAGE_FALLBACK` one time for each URL. Returns an error only
    /// when the conversion must stop.
    pub(super) fn load(&mut self, context: &mut Context, url: &str) -> Result<Option<usize>> {
        // A long data URI keys the cache by its digest, so the cache does
        // not keep a second copy of the image.
        let key = if url.len() > 1024 {
            sha256_hex(url.as_bytes())
        } else {
            url.to_owned()
        };
        if let Ok(i) = self
            .by_url
            .binary_search_by(|(k, _)| k.as_str().cmp(key.as_str()))
        {
            return Ok(self.by_url[i].1);
        }
        context.check_deadline()?;
        if self.loaded_sources >= MAX_IMAGES || self.failed_sources >= MAX_FAILED_SOURCES {
            if !self.stopped {
                self.stopped = true;
                let limit = if self.failed_sources >= MAX_FAILED_SOURCES {
                    weavon_ast::join_text!(MAX_FAILED_SOURCES, " image sources that fail")
                } else {
                    weavon_ast::join_text!(MAX_IMAGES, " images")
                };
                context.emit_diagnostic(Diagnostic::warning(
                    "W_PDF_IMAGE_FALLBACK",
                    weavon_ast::join_text!(
                        "The document has more than ",
                        limit,
                        ". The PDF shows the alt text for each later image."
                    ),
                ));
            }
            return Ok(None);
        }
        let loaded = match self.fetch_and_decode(context, url) {
            Ok(index) => Some(index),
            Err(Failure(kind)) => match *kind {
                FailureKind::Stop(error) => return Err(error),
                FailureKind::PdfaCmyk => {
                    context.emit_diagnostic(
                        Diagnostic::warning(
                            "W_PDF_PDFA_CMYK_IMAGE",
                            weavon_ast::join_text!("The image ", short_url(url), " is a CMYK JPEG, and PDF/A with an sRGB output intent cannot show CMYK colors. The PDF shows the alt text."),
                        )
                        .with_help("Convert the image to RGB, or use --pdf-standard=none or pdfua-1 for a PDF without PDF/A."),
                    );
                    None
                }
                FailureKind::Fetch {
                    reason,
                    sandbox_network,
                } => {
                    let help = if sandbox_network {
                        "Pass a local image file or embed the image as a data URI, or run without --sandbox."
                    } else {
                        "Check that the image path exists and is readable, or pass --resource-path."
                    };
                    warn_fallback(context, url, &reason, help.to_owned());
                    None
                }
                FailureKind::Skip(reason) => {
                    let help = "Use a JPEG, PNG, GIF, WebP or SVG image within the size limits.";
                    warn_fallback(context, url, &reason, help.to_owned());
                    None
                }
                FailureKind::Budget(reason) => {
                    let help = if self.limit.can_raise {
                        weavon_ast::join_text!(
                            "Raise the limit with -V pdf-max-image-mib=N (up to ",
                            MAX_IMAGE_MIB,
                            ")."
                        )
                    } else {
                        "Use smaller or fewer images.".to_owned()
                    };
                    warn_fallback(context, url, &reason, help);
                    None
                }
            },
        };
        match loaded {
            Some(_) => self.loaded_sources += 1,
            None => self.failed_sources += 1,
        }
        match self
            .by_url
            .binary_search_by(|(k, _)| k.as_str().cmp(key.as_str()))
        {
            Ok(i) => self.by_url[i].1 = loaded,
            Err(i) => self.by_url.insert(i, (key, loaded)),
        }
        Ok(loaded)
    }

    fn fetch_and_decode(
        &mut self,
        context: &mut Context,
        url: &str,
    ) -> std::result::Result<usize, Failure> {
        let trimmed = url.trim();
        let lower = trimmed.to_ascii_lowercase();
        let remote = trimmed.starts_with("//")
            || lower.starts_with("http:")
            || lower.starts_with("https:")
            || lower.starts_with("ftp:");
        if remote && context.host().is_sandboxed() {
            return fetch_fail("the sandbox does not allow network access", true);
        }
        let resource_path = context.state.resource_path.clone();
        let limit = context.limits.max_resource_size;
        let (bytes, mime) = match fetch_resource(context, trimmed, &resource_path, &[], limit) {
            Ok(fetched) => fetched,
            Err(error) => return fetch_fail(error.to_string(), false),
        };
        context.check_deadline()?;
        let digest = sha256_hex(&bytes);
        if let Some(&index) = self.by_digest.get(&digest) {
            return Ok(index);
        }
        if self.images.len() >= MAX_IMAGES {
            return skip(weavon_ast::join_text!(
                "the document has more than ",
                MAX_IMAGES,
                " images"
            ));
        }
        let budget = Budget {
            document: self.limit.document.saturating_sub(self.stored),
            work: self.limit.work.saturating_sub(self.work),
            limit: self.limit,
        };
        if is_svg(&bytes, trimmed, &mime) {
            let stored = bytes.len() as u64;
            budget.store(stored)?;
            let limits = SvgLimits {
                max_bytes: usize::try_from(limit).unwrap_or(usize::MAX),
                ..SvgLimits::default()
            };
            let (scene, unsupported) = match parse_svg(&bytes, &limits) {
                Ok(parsed) => parsed,
                Err(error) => {
                    return skip(weavon_ast::join_text!(
                        "the SVG image does not parse: ",
                        error
                    ));
                }
            };
            let mut seen: Vec<&str> = Vec::new();
            for feature in &unsupported {
                if seen.contains(&feature.feature.as_str()) || seen.len() >= 8 {
                    continue;
                }
                seen.push(&feature.feature);
            }
            if !seen.is_empty() {
                context.emit_diagnostic(
                    Diagnostic::warning(
                        "W_SVG_FEATURE_UNSUPPORTED",
                        weavon_ast::join_text!(
                            "The SVG image ",
                            short_url(url),
                            " uses features that the embedded PDF engine does not draw: ",
                            seen.join(", "),
                            "."
                        ),
                    )
                    .with_help("Simplify the SVG image, or convert it to PNG."),
                );
            }
            let (w, h) = (scene.width, scene.height);
            if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
                return skip("the SVG image has no size");
            }
            // One CSS pixel is 0.75 points.
            let natural = (
                (w * 0.75).clamp(MIN_POINTS, MAX_POINTS),
                (h * 0.75).clamp(MIN_POINTS, MAX_POINTS),
            );
            self.stored = self.stored.saturating_add(stored);
            let baseline = scene.baseline.map(|b| b * natural.1 / h);
            self.images.push(Image::form(
                Form::Svg {
                    data: bytes,
                    limits,
                    source: short_url(url),
                },
                natural,
            ));
            let index = self.images.len() - 1;
            self.images[index].baseline = baseline;
            self.by_digest.insert(digest, index);
            return Ok(index);
        }
        let image = decode(bytes, self.pdfa, context, budget, &mut self.work)?;
        self.stored = self.stored.saturating_add(stored_len(&image));
        self.images.push(image);
        let index = self.images.len() - 1;
        self.by_digest.insert(digest, index);
        Ok(index)
    }

    pub(super) fn get(&self, index: usize) -> &Image {
        self.images.at(index)
    }

    /// Adds a form XObject image, for example an imported page. Returns
    /// `None` when the document has too many images.
    pub(super) fn add_form(&mut self, form: Form, natural: (f64, f64)) -> Option<usize> {
        if self.images.len() >= MAX_IMAGES {
            return None;
        }
        let natural = (
            natural.0.clamp(MIN_POINTS, MAX_POINTS),
            natural.1.clamp(MIN_POINTS, MAX_POINTS),
        );
        self.images.push(Image::form(form, natural));
        Some(self.images.len() - 1)
    }

    /// Looks up a previously compiled/imported LaTeX fragment by content key.
    pub(super) fn fragment_cached(&self, key: &str) -> Option<&FragmentCacheEntry> {
        self.by_fragment
            .binary_search_by(|(k, _)| k.as_str().cmp(key))
            .ok()
            .map(|i| &self.by_fragment[i].1)
    }

    /// Stores a compiled/imported LaTeX fragment result under its content key.
    pub(super) fn cache_fragment(&mut self, key: String, result: FragmentCacheEntry) {
        match self
            .by_fragment
            .binary_search_by(|(k, _)| k.as_str().cmp(key.as_str()))
        {
            Ok(i) => self.by_fragment[i].1 = result,
            Err(i) => self.by_fragment.insert(i, (key, result)),
        }
    }

    /// Moves the images out of the store.
    pub(super) fn take_images(&mut self) -> Vec<Image> {
        std::mem::take(&mut self.images)
    }
}

fn pack_decoded(
    decoded: DecodedImage,
    orig_width: u32,
    orig_height: u32,
    bytes: &[u8],
    context: &Context,
) -> std::result::Result<Image, Failure> {
    context.check_deadline()?;
    let alpha = match decoded.alpha {
        Some(a) if a.iter().any(|&v| v != 255) => Some(zlib(&a)?),
        _ => None,
    };
    Ok(Image {
        width: decoded.width,
        height: decoded.height,
        color: decoded.color_space,
        filter: Filter::Flate,
        data: zlib(&decoded.color)?,
        inverted: false,
        alpha,
        natural: natural_size(bytes, orig_width, orig_height),
        form: None,
        baseline: None,
    })
}

/// A decoder of [`image_decode`]: bytes, context, and the largest decoded
/// size of the image.
type Decoder = fn(&[u8], &Context, usize) -> std::result::Result<DecodedImage, Failure>;

/// Decodes a JPEG, GIF or WebP image of `width` x `height` pixels with
/// `decoder`. The work counts the decoded bytes, also when the decode fails.
fn decode_raster(
    bytes: &[u8],
    (width, height): (u32, u32),
    context: &Context,
    budget: Budget,
    work: &mut u64,
    decoder: Decoder,
) -> std::result::Result<Image, Failure> {
    // The decoders give at most 3 color samples and 1 alpha sample for each
    // pixel, so these dimensions have the fewest pixels.
    let (w, h) = target_dimensions(width, height, 3, true, MAX_IMAGE_BYTES)?;
    let pixels = u64::from(w) * u64::from(h);
    budget.decode(pixels * 4, pixels)?;
    let decoded = match decoder(bytes, context, MAX_IMAGE_BYTES) {
        Ok(decoded) => decoded,
        Err(error) => {
            *work = work.saturating_add(pixels * 4);
            return Err(error);
        }
    };
    let decoded_len = decoded.color.len() + decoded.alpha.as_ref().map_or(0, Vec::len);
    *work = work.saturating_add(decoded_len as u64);
    let image = pack_decoded(decoded, width, height, bytes, context)?;
    budget.store(stored_len(&image))?;
    Ok(image)
}

/// Decodes JPEG, PNG, GIF, or WebP bytes.
fn decode(
    bytes: Vec<u8>,
    pdfa: bool,
    context: &Context,
    budget: Budget,
    work: &mut u64,
) -> std::result::Result<Image, Failure> {
    if bytes.starts_with(&[0xFF, 0xD8]) {
        let mut image = parse_jpeg(&bytes)?;
        let oversized = image.width > MAX_DIMENSION || image.height > MAX_DIMENSION;
        let convert_cmyk = pdfa && image.color == ColorSpace::Cmyk;
        if convert_cmyk || oversized {
            let (orig_w, orig_h) = (image.width, image.height);
            let decoded = decode_raster(
                &bytes,
                (orig_w, orig_h),
                context,
                budget,
                work,
                image_decode::decode_jpeg,
            );
            return match decoded {
                Ok(image) => Ok(image),
                Err(err) if matches!(*err.0, FailureKind::Stop(_) | FailureKind::Budget(_)) => {
                    Err(err)
                }
                Err(_) if convert_cmyk => Err(Failure(Box::new(FailureKind::PdfaCmyk))),
                Err(_) if oversized => skip(format!(
                    "the image is {orig_w} x {orig_h} pixels, and the limit is {MAX_DIMENSION} pixels for each side"
                )),
                Err(err) => Err(err),
            };
        }
        budget.store(bytes.len() as u64)?;
        image.natural = natural_size(&bytes, image.width, image.height);
        image.data = bytes;
        return Ok(image);
    }
    if bytes.starts_with(PNG_SIGNATURE) {
        let (mut image, orig_w, orig_h) = decode_png(&bytes, context, budget, work)?;
        budget.store(stored_len(&image))?;
        image.natural = natural_size(&bytes, orig_w, orig_h);
        return Ok(image);
    }
    if image_decode::is_gif(&bytes) {
        let size = (
            u32::from(u16::from_le_bytes([bytes.copy_at(6), bytes.copy_at(7)])),
            u32::from(u16::from_le_bytes([bytes.copy_at(8), bytes.copy_at(9)])),
        );
        return decode_raster(
            &bytes,
            size,
            context,
            budget,
            work,
            image_decode::decode_gif,
        );
    }
    if image_decode::is_webp(&bytes) {
        let Ok(size) = image_size(&bytes, 72) else {
            return skip("the WebP file has no valid size");
        };
        return decode_raster(
            &bytes,
            (size.width, size.height),
            context,
            budget,
            work,
            image_decode::decode_webp,
        );
    }
    skip("the image is not a JPEG, PNG, GIF, or WebP file")
}

/// Gives the warning `W_PDF_IMAGE_FALLBACK` for the image at `url`.
fn warn_fallback(context: &mut Context, url: &str, reason: &str, help: String) {
    context.emit_diagnostic(
        Diagnostic::warning(
            "W_PDF_IMAGE_FALLBACK",
            format!(
                "The embedded PDF engine cannot show the image {}: {reason}. The PDF shows the alt text.",
                short_url(url)
            ),
        )
        .with_help(help),
    );
}

/// Returns a URL for a message: a data URI shows only its media type.
fn short_url(url: &str) -> String {
    let url = url.trim();
    if url
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:"))
    {
        let header = url.split([',', ';']).next().unwrap_or("data:");
        return weavon_ast::join_text!("<", header, " URI>");
    }
    if url.chars().count() > 120 {
        let start: String = url.chars().take(117).collect();
        return weavon_ast::join_text!(start, "...");
    }
    url.to_owned()
}

/// Returns the size in points from the resolution in the file. A file
/// without a resolution has 72 pixels for each inch, so one pixel is one
/// point.
fn natural_size(bytes: &[u8], width: u32, height: u32) -> (f64, f64) {
    let (dpi_x, dpi_y) = image_size(bytes, 72)
        .map(|size| (size.dpi_x, size.dpi_y))
        .unwrap_or((72, 72));
    let points = |pixels: u32, dpi: u32| {
        let dpi = if dpi == 0 { 72.0 } else { f64::from(dpi) };
        f64::from(pixels) * 72.0 / dpi
    };
    (points(width, dpi_x), points(height, dpi_y))
}

fn be16(bytes: &[u8], at: usize) -> Option<u16> {
    let pair = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_be_bytes([pair[0], pair[1]]))
}

fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    let quad = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes([quad[0], quad[1], quad[2], quad[3]]))
}

/// Compresses bytes with zlib. The output depends on the input only.
fn zlib(bytes: &[u8]) -> std::result::Result<Vec<u8>, Failure> {
    deflate(bytes).map_or_else(|_| skip("the image data did not compress"), Ok)
}

/// Compresses bytes with zlib at the default level. The output depends on
/// the input only.
pub(super) fn deflate(bytes: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut encoder = ZlibEncoder::new(
        Vec::with_capacity(bytes.len() / 2 + 64),
        Compression::default(),
    );
    encoder.write_all(bytes)?;
    encoder.finish()
}

// Size.

/// Returns the width and the height that the attributes of an image ask
/// for, in points. `content` is the width and the height of the page
/// content area, for percentages. A missing dimension keeps the aspect
/// ratio, and no dimension gives the natural size. Each side is at most
/// [`MAX_POINTS`], with the same aspect ratio.
pub(super) fn requested_size(attr: &Attr, natural: (f64, f64), content: (f64, f64)) -> (f64, f64) {
    let attribute = |name: &str, whole: f64| {
        attr.attributes
            .iter()
            .find(|(key, _)| key == name)
            .and_then(|(_, value)| attribute_length(value, whole))
    };
    let (natural_w, natural_h) = (natural.0.max(0.01), natural.1.max(0.01));
    let ratio = natural_h / natural_w;
    let size = match (
        attribute("width", content.0),
        attribute("height", content.1),
    ) {
        (Some(w), Some(h)) => (w, h),
        (Some(w), None) => (w, w * ratio),
        (None, Some(h)) => (h / ratio, h),
        (None, None) => (natural_w, natural_h),
    };
    fit(size, MAX_POINTS, MAX_POINTS)
}

/// Reads an image dimension: a length with a unit, a percentage of
/// `whole`, or a number of pixels at 96 pixels for each inch. The result
/// is at most [`MAX_POINTS`].
fn attribute_length(value: &str, whole: f64) -> Option<f64> {
    let value = value.trim();
    let points = if let Some(percent) = value.strip_suffix('%') {
        percent.trim().parse::<f64>().ok()? / 100.0 * whole
    } else if let Ok(pixels) = value.parse::<f64>() {
        pixels * 0.75
    } else {
        super::parse_points(value)?
    };
    (points.is_finite() && points > 0.0).then(|| points.min(MAX_POINTS))
}

/// Scales a size down to fit in `max_w` x `max_h`, with the same aspect
/// ratio. A size that fits stays the same. The result is always finite and
/// at least [`MIN_POINTS`] on each side: a side that is not a positive
/// number counts as [`MIN_POINTS`], and a limit that is not a positive
/// number counts as [`MAX_POINTS`].
pub(super) fn fit((w, h): (f64, f64), max_w: f64, max_h: f64) -> (f64, f64) {
    let positive = |value: f64| value.is_finite() && value > 0.0;
    let side = |value: f64| if positive(value) { value } else { MIN_POINTS };
    let limit = |value: f64| {
        if positive(value) {
            value.min(MAX_POINTS)
        } else {
            MAX_POINTS
        }
    };
    let (w, h) = (side(w), side(h));
    let scale = (limit(max_w) / w).min(limit(max_h) / h).min(1.0);
    ((w * scale).max(MIN_POINTS), (h * scale).max(MIN_POINTS))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unfilters_each_png_filter_type() {
        let previous = [10u8, 20, 30, 40];
        let mut sub = [1u8, 2, 3, 4];
        unfilter(1, &mut sub, Some(&previous), 1).ok();
        assert_eq!(sub, [1, 3, 6, 10]);
        let mut up = [1u8, 2, 3, 4];
        unfilter(2, &mut up, Some(&previous), 1).ok();
        assert_eq!(up, [11, 22, 33, 44]);
        let mut average = [1u8, 2, 3, 4];
        unfilter(3, &mut average, Some(&previous), 1).ok();
        assert_eq!(average, [6, 15, 25, 36]);
        let mut paeth_row = [1u8, 2, 3, 4];
        unfilter(4, &mut paeth_row, Some(&previous), 1).ok();
        assert_eq!(paeth_row, [11, 22, 33, 44]);
        assert!(unfilter(5, &mut [0u8], None, 1).is_err());
        assert_eq!(paeth(10, 20, 15), 15);
    }

    #[test]
    fn reads_samples_at_each_depth() {
        assert_eq!(sample(&[0b1011_0000], 2, 1), 1);
        assert_eq!(sample(&[0b1110_0100], 1, 2), 2);
        assert_eq!(sample(&[0xAB], 1, 4), 0xB);
        assert_eq!(sample(&[0x12, 0x34], 0, 16), 0x1234);
        assert_eq!(to_8_bits(1, 1), 255);
        assert_eq!(to_8_bits(2, 2), 170);
        assert_eq!(to_8_bits(0xABCD, 16), 0xAB);
    }

    #[test]
    fn reads_size_attributes() {
        let attr = |pairs: &[(&str, &str)]| {
            Attr::new(
                "",
                vec![],
                pairs
                    .iter()
                    .map(|(key, value)| ((*key).into(), (*value).into()))
                    .collect(),
            )
        };
        let natural = (200.0, 100.0);
        let content = (400.0, 600.0);
        assert_eq!(requested_size(&attr(&[]), natural, content), (200.0, 100.0));
        assert_eq!(
            requested_size(&attr(&[("width", "1in")]), natural, content),
            (72.0, 36.0)
        );
        assert_eq!(
            requested_size(&attr(&[("height", "50%")]), natural, content),
            (600.0, 300.0)
        );
        assert_eq!(
            requested_size(
                &attr(&[("width", "100"), ("height", "2cm")]),
                natural,
                content
            ),
            (75.0, 72.0 / 2.54 * 2.0)
        );
        assert_eq!(
            requested_size(&attr(&[("width", "huge")]), natural, content),
            natural
        );
        assert_eq!(fit((800.0, 400.0), 400.0, 1000.0), (400.0, 200.0));
        assert_eq!(fit((100.0, 50.0), 400.0, 1000.0), (100.0, 50.0));
    }

    #[test]
    fn extreme_sizes_stay_finite_and_bounded() {
        let attr = |key: &str, value: &str| Attr::new("", vec![], vec![(key.into(), value.into())]);
        let natural = (10.0, 20.0);
        let content = (468.0, 648.0);
        for (key, value) in [
            ("width", "1e308"),
            ("height", "1e308"),
            ("width", "inf"),
            ("width", "-5"),
            ("height", "0"),
            ("width", "NaN"),
            ("width", "1e308%"),
        ] {
            let (w, h) = requested_size(&attr(key, value), natural, content);
            assert!(w.is_finite() && h.is_finite(), "{key}={value}: {w} x {h}");
            assert!((MIN_POINTS..=MAX_POINTS).contains(&w), "{key}={value}: {w}");
            assert!((MIN_POINTS..=MAX_POINTS).contains(&h), "{key}={value}: {h}");
        }
        // A huge width keeps the aspect ratio of the image.
        assert_eq!(
            requested_size(&attr("width", "1e308"), natural, content),
            (7200.0, 14_400.0)
        );
        for size in [
            (f64::INFINITY, 10.0),
            (f64::NAN, f64::NAN),
            (0.0, 0.0),
            (-1.0, 5.0),
            (1e308, 1e308),
        ] {
            let (w, h) = fit(size, 468.0, 648.0);
            assert!(w.is_finite() && h.is_finite() && w >= MIN_POINTS && h >= MIN_POINTS);
            assert!(w <= 468.0 && h <= 648.0, "{size:?}: {w} x {h}");
        }
        let (w, h) = fit((100.0, 50.0), f64::NAN, 0.0);
        assert_eq!((w, h), (100.0, 50.0));
    }

    #[test]
    fn inflate_reserves_little_for_a_short_stream() {
        assert_eq!(inflate_reserve(2, 33_521_664), 8);
        assert_eq!(inflate_reserve(1 << 20, 33_521_664), INFLATE_RESERVE);
        assert_eq!(inflate_reserve(1 << 20, 100), 100);
    }

    #[test]
    fn jpeg_decode_propagates_deadline_stop_instead_of_pdfa_cmyk_or_skip() {
        // Build a valid 4-component CMYK JPEG (with SOF0 + SOS) so `parse_jpeg` succeeds
        // and `decode()` enters `image_decode::decode_jpeg`.
        let mut cmyk = vec![0xFF, 0xD8];
        cmyk.extend_from_slice(&[
            0xFF, 0xC0, 0x00, 0x14, 0x08, 0x00, 0x08, 0x00, 0x08, 0x04, 0x01, 0x11, 0x00, 0x02,
            0x11, 0x00, 0x03, 0x11, 0x00, 0x04, 0x11, 0x00,
        ]);
        cmyk.extend_from_slice(&[
            0xFF, 0xDA, 0x00, 0x0E, 0x04, 0x01, 0x00, 0x02, 0x00, 0x03, 0x00, 0x04, 0x00, 0x00,
            0x3F, 0x00, 0x00, 0xFF, 0xD9,
        ]);
        let mut ctx = Context::pure();
        let cancel = weavon_core::CancelToken::new();
        cancel.cancel();
        ctx.set_cancel_token(Some(cancel));
        let limit = ImageLimit::new(None, u64::MAX);
        let budget = Budget {
            document: limit.document,
            work: limit.work,
            limit,
        };
        let mut work = 0;
        let err = decode(cmyk, true, &ctx, budget, &mut work)
            .expect_err("cancelled context must fail decode");
        assert!(
            matches!(*err.0, FailureKind::Stop(_)),
            "deadline/cancel error from decode_jpeg must propagate FailureKind::Stop"
        );
    }

    #[test]
    fn the_image_limit_counts_in_u64_up_to_4096_mib() {
        let default = ImageLimit::new(None, u64::MAX);
        assert_eq!((default.document, default.work), (256 << 20, 1 << 30));
        assert!(default.can_raise);
        let largest = ImageLimit::new(Some(MAX_IMAGE_MIB), u64::MAX);
        assert_eq!((largest.document, largest.work), (4 << 30, 16 << 30));
        assert!(!largest.can_raise);
        let budget = Budget {
            document: largest.document,
            work: largest.work,
            limit: largest,
        };
        assert!(budget.decode(15 << 30, 15 << 30).is_ok());
        assert!(budget.decode((16 << 30) + 1, 0).is_err());
        let capped = ImageLimit::new(Some(MAX_IMAGE_MIB), 64 << 20);
        assert_eq!((capped.document, capped.work), (64 << 20, 256 << 20));
        assert!(!capped.can_raise);
        assert!(ImageLimit::new(Some(16), 64 << 20).can_raise);
        assert_eq!(mib(3 << 19), "1.5");
    }
}
