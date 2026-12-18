//! Opt-in asset optimization pass for `weavon build` (`--optimize-assets`).
//!
//! Performs two pure-Rust passes with zero extra crate dependencies:
//! 1. **Content-hash deduplication** using SHA-256 (`weavon::shared::sha256_hex`):
//!    identical images referenced across multiple paths or documents are emitted
//!    once into `<output_dir>/assets/<hash>.<ext>` and every AST `Inline::Image`
//!    target is rewritten to the deduplicated path.
//! 2. **Oversized raster downscaling & re-encoding**: PNG (and uncompressed
//!    24/32-bit BMP) images exceeding `max_image_width` (default `1600` px) are
//!    cleanly downscaled with an area/box filter and re-encoded as PNG at
//!    `flate2::Compression::best()` (level 9) with Paeth scanline filtering.
//!    Formats not losslessly re-encoded (JPEG, SVG, GIF, WebP) are still
//!    deduplicated by content hash and preserved byte-exact.
//!
//! Strict image-dimension (`MAX_IMAGE_DIM`, `MAX_IMAGE_PIXELS`) and byte-size
//! (`MAX_ASSET_INPUT_BYTES`) budgets protect against image bombs and OOMs.

use weavon::ast::slicing::SliceExt as _;
use weavon::shared::{IntoText, text_from};
mod image;

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::io::{Read as _, Write as _};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use image::{MAX_IMAGE_DIM, detect_verified_image, optimize_image_bytes};
use weavon::ast::walk::walk_inlines_mut;
use weavon::ast::{Inline, Pandoc, Text};
use weavon::shared::is_non_local_url;
use weavon::shared::sha256_hex;
use weavon::{Context, Error, MediaItem, Result};
use weavon_archive::image::{ImageType, image_type};
use weavon_archive::media::image_size_and_mime;
use weavon_vector::png::paeth_predictor;

/// Default maximum width (in pixels) before raster images are downscaled.
pub(crate) const DEFAULT_MAX_IMAGE_WIDTH: u32 = 1_600;

/// Maximum byte size of any single input image file read for optimization (64 MiB).
const MAX_ASSET_INPUT_BYTES: usize = 64 << 20;

/// Summary statistics accumulated across a `weavon build --optimize-assets` run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct AssetOptStats {
    /// Total local image references processed.
    pub references: usize,
    /// Number of unique deduplicated asset files emitted.
    pub unique: usize,
    /// Number of duplicate references collapsed into an already-emitted asset.
    pub deduplicated: usize,
    /// Number of unique images downscaled or re-encoded smaller.
    pub resized: usize,
    /// Total source image bytes across all references before optimization.
    pub bytes_before: u64,
    /// Total emitted unique asset bytes after deduplication and optimization.
    pub bytes_after: u64,
}

impl AssetOptStats {
    /// Formats a human-readable summary line when at least one asset was processed.
    pub(crate) fn summary_line(self) -> Option<String> {
        if self.references == 0 {
            return None;
        }
        let saved = self.bytes_before.saturating_sub(self.bytes_after);
        let pct = if self.bytes_before > 0 {
            (saved as f64 * 100.0) / (self.bytes_before as f64)
        } else {
            0.0
        };
        Some(format!(
            "Optimized assets: {} unique ({} deduplicated, {} resized), {} -> {} bytes (saved {} bytes, {:.1}%)",
            self.unique,
            self.deduplicated,
            self.resized,
            self.bytes_before,
            self.bytes_after,
            saved,
            pct
        ))
    }
}

/// One emitted deduplicated asset on disk and in memory.
#[derive(Debug)]
struct EmittedAsset {
    /// Filename inside `<output_dir>/assets/`, e.g. `0123456789abcdef.png`.
    file_name: String,
    /// MIME type for downstream `MediaBag` embedding.
    mime: &'static str,
    /// Optimized bytes (retained for embedding in PDF/EPUB/DOCX targets).
    bytes: Vec<u8>,
    resized: bool,
}

type AssetSlot = Arc<OnceLock<Result<Arc<EmittedAsset>>>>;

struct OptimizerState {
    by_hash: HashMap<String, AssetSlot>,
    stats: AssetOptStats,
}

/// Filesystem read policy for [`AssetOptimizer`].
#[derive(Debug, Clone)]
pub(crate) enum AssetReadPolicy {
    /// `--sandbox` mode: never read host filesystem paths via `std::fs`;
    /// optimize only images already present in `context.media`.
    MediaOnly,
    /// Non-sandbox mode: allow reading regular image files only when their
    /// canonical path falls under one of these canonical root directories.
    /// An empty root list denies all filesystem reads (fail-closed).
    ConfinedRoots(Vec<PathBuf>),
}

/// Thread-safe asset optimizer shared across parallel `weavon build` workers.
pub(crate) struct AssetOptimizer {
    assets_dir: PathBuf,
    approved_output_root: PathBuf,
    read_policy: AssetReadPolicy,
    max_image_width: u32,
    state: Mutex<OptimizerState>,
}

impl AssetOptimizer {
    /// Creates a new asset optimizer emitting deduplicated files under `assets_dir`.
    pub(crate) fn new(
        assets_dir: PathBuf,
        approved_output_root: PathBuf,
        read_policy: AssetReadPolicy,
        max_image_width: u32,
    ) -> Self {
        Self {
            assets_dir,
            approved_output_root,
            read_policy,
            max_image_width: max_image_width.clamp(1, MAX_IMAGE_DIM),
            state: Mutex::new(OptimizerState {
                by_hash: HashMap::new(),
                stats: AssetOptStats::default(),
            }),
        }
    }

    /// Returns a snapshot of accumulated optimization statistics.
    pub(crate) fn stats(&self) -> AssetOptStats {
        self.state.lock().map(|s| s.stats).unwrap_or_default()
    }

    /// Returns the set of root-relative asset URLs (`assets/<file_name>`) emitted so far.
    pub(crate) fn emitted_root_urls(&self) -> HashSet<String> {
        self.state
            .lock()
            .map(|s| {
                s.by_hash
                    .values()
                    .filter_map(|slot| slot.get()?.as_ref().ok())
                    .map(|asset| weavon_data::concat2("assets/", &asset.file_name))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Optimizes and deduplicates all local `Inline::Image` references in `doc`.
    ///
    /// Rewrites each local image URL to the relative path from `output_file_dir`
    /// to `<output_dir>/assets/<hash>.<ext>`, emits each unique asset once to
    /// disk, and populates `context.media` with the optimized bytes so binary
    /// targets (PDF, EPUB, DOCX) also embed the optimized image.
    pub(crate) fn optimize_document(
        &self,
        doc: &mut Pandoc,
        source_dir: &Path,
        output_file_dir: &Path,
        context: &mut Context,
    ) -> Result<()> {
        let mut first_error: Option<Error> = None;

        walk_inlines_mut(doc, |inline| {
            if first_error.is_some() {
                return;
            }
            let Inline::Image(b) = inline else {
                return;
            };
            let (_, _, target) = &mut **b;
            let raw_url = target.url.to_string();
            if is_non_local_url(&raw_url) {
                return;
            }
            match self.process_one_image(&raw_url, source_dir, output_file_dir, context) {
                Ok(Some(rewritten_url)) => {
                    target.url = Text::from(rewritten_url);
                }
                Ok(None) => {}
                Err(err) => first_error = Some(err),
            }
        });

        match first_error {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }

    fn process_one_image(
        &self,
        raw_url: &str,
        source_dir: &Path,
        output_file_dir: &Path,
        context: &mut Context,
    ) -> Result<Option<String>> {
        let clean_ref = raw_url.split(['?', '#']).next().unwrap_or(raw_url);
        if clean_ref.is_empty() {
            return Ok(None);
        }

        let original = if let Some(item) = context.media.get(clean_ref) {
            Cow::Borrowed(item.contents.as_slice())
        } else {
            let Some(bytes) = self.read_local_asset(clean_ref, source_dir)? else {
                return Ok(None);
            };
            Cow::Owned(bytes)
        };
        let Some(image) = detect_verified_image(&original) else {
            return Ok(None);
        };
        let digest = sha256_hex(&original);
        let emitted = self.get_or_emit(&digest, original.len() as u64, || {
            let (bytes, ext, mime, resized) =
                optimize_image_bytes(original, self.max_image_width, image);
            let file_name = weavon_data::concat3(digest.at(..16), ".", ext);
            self.emit_asset_confined(&file_name, &bytes)?;
            Ok(EmittedAsset {
                file_name,
                mime,
                bytes,
                resized,
            })
        })?;

        let resolved_out_dir = super::batch::resolve_real_path(output_file_dir)
            .unwrap_or_else(|_| output_file_dir.to_path_buf());
        let resolved_assets_dir = super::batch::resolve_real_path(&self.assets_dir)
            .unwrap_or_else(|_| self.assets_dir.clone());
        let full_asset_path = resolved_assets_dir.join(&emitted.file_name);
        let rel_url = relative_posix_path(&resolved_out_dir, &full_asset_path);
        if context.media.get(&rel_url).is_none_or(|item| {
            item.mime_type.as_str() != emitted.mime || item.contents != emitted.bytes
        }) {
            context.media.insert(
                text_from(rel_url.as_str()),
                MediaItem {
                    mime_type: text_from(emitted.mime),
                    contents: emitted.bytes.clone(),
                },
            );
        }
        Ok(Some(rel_url))
    }

    fn get_or_emit(
        &self,
        digest: &str,
        size: u64,
        emit: impl FnOnce() -> Result<EmittedAsset>,
    ) -> Result<Arc<EmittedAsset>> {
        let lock_error = |_| Error::ShouldNeverHappen("asset optimizer lock poisoned".into_text());
        let slot = {
            let mut state = self.state.lock().map_err(lock_error)?;
            state.stats.references += 1;
            state.stats.bytes_before = state.stats.bytes_before.saturating_add(size);
            Arc::clone(state.by_hash.entry(digest.to_owned()).or_default())
        };
        let mut unique = false;
        let asset = slot
            .get_or_init(|| {
                unique = true;
                emit().map(Arc::new)
            })
            .clone()?;
        let mut state = self.state.lock().map_err(lock_error)?;
        if unique {
            state.stats.unique += 1;
            state.stats.resized += usize::from(asset.resized);
            state.stats.bytes_after = state
                .stats
                .bytes_after
                .saturating_add(asset.bytes.len() as u64);
        } else {
            state.stats.deduplicated += 1;
        }
        Ok(asset)
    }

    /// Verifies symlink-safe confinement inside `approved_output_root` before
    /// creating `assets/` or writing any temporary or final asset file.
    fn emit_asset_confined(&self, file_name: &str, bytes: &[u8]) -> Result<()> {
        let mut name_comps = Path::new(file_name).components();
        let valid_name = matches!(name_comps.next(), Some(Component::Normal(_)))
            && name_comps.next().is_none()
            && !file_name.contains(['/', '\\', '\0']);
        if !valid_name {
            return Err(crate::opt_err_fmt(format_args!(
                "weavon build: invalid optimized asset filename '{file_name}'"
            )));
        }

        let canonical_root =
            super::batch::resolve_real_path(&self.approved_output_root).map_err(|error| {
                weavon::error::io_error(
                    &self.approved_output_root.to_string_lossy(),
                    "canonicalize",
                    &error,
                )
            })?;

        // Check lexical & symlink-resolved confinement BEFORE any directory creation.
        let resolved_assets = super::batch::ensure_within_root(
            &canonical_root,
            &self.assets_dir,
            "assets directory",
            &self.assets_dir.to_string_lossy(),
        )?;

        // Reject any pre-existing symlink on intermediate directories or `assets/` itself
        // underneath the approved output root.
        let rel_assets = self
            .assets_dir
            .strip_prefix(&self.approved_output_root)
            .or_else(|_| self.assets_dir.strip_prefix(&canonical_root))
            .map_err(|_| {
                crate::opt_err_fmt(format_args!(
                    "weavon build: assets directory '{}' escapes output directory '{}'",
                    self.assets_dir.display(),
                    canonical_root.display()
                ))
            })?;
        let mut probe = canonical_root.clone();
        for comp in rel_assets.components() {
            match comp {
                Component::Normal(seg) => {
                    probe.push(seg);
                    if let Ok(meta) = std::fs::symlink_metadata(&probe)
                        && meta.file_type().is_symlink()
                    {
                        return Err(crate::opt_err_fmt(format_args!(
                            "weavon build: assets directory '{}' traverses symlink '{}'",
                            self.assets_dir.display(),
                            probe.display()
                        )));
                    }
                }
                Component::CurDir => {}
                _ => {
                    return Err(crate::opt_err_fmt(format_args!(
                        "weavon build: assets directory '{}' escapes output directory",
                        self.assets_dir.display()
                    )));
                }
            }
        }

        std::fs::create_dir_all(&resolved_assets).map_err(|error| {
            weavon::error::io_error(
                &resolved_assets.to_string_lossy(),
                "createDirectory",
                &error,
            )
        })?;

        let canon_root_after = std::fs::canonicalize(&canonical_root).map_err(|error| {
            weavon::error::io_error(&canonical_root.to_string_lossy(), "canonicalize", &error)
        })?;
        let canon_assets = std::fs::canonicalize(&resolved_assets).map_err(|error| {
            weavon::error::io_error(&resolved_assets.to_string_lossy(), "canonicalize", &error)
        })?;
        if !canon_assets.starts_with(&canon_root_after) {
            return Err(crate::opt_err_fmt(format_args!(
                "weavon build: assets directory '{}' escapes output directory '{}'",
                canon_assets.display(),
                canon_root_after.display()
            )));
        }

        let dest_path = canon_assets.join(file_name);
        if let Ok(meta) = std::fs::symlink_metadata(&dest_path)
            && meta.file_type().is_symlink()
        {
            return Err(crate::opt_err_fmt(format_args!(
                "weavon build: refusing to overwrite symlink asset '{}'",
                dest_path.display()
            )));
        }
        super::batch::ensure_within_root(
            &canon_root_after,
            &dest_path,
            "optimized asset",
            &dest_path.to_string_lossy(),
        )?;
        super::batch::write_bytes_atomic(&dest_path, bytes)
    }

    fn read_local_asset(&self, rel_path: &str, source_dir: &Path) -> Result<Option<Vec<u8>>> {
        let allowed_roots = match &self.read_policy {
            AssetReadPolicy::MediaOnly => return Ok(None),
            AssetReadPolicy::ConfinedRoots(roots) => roots,
        };
        if allowed_roots.is_empty() {
            return Ok(None);
        }
        let decoded = weavon_archive::media::decode_percent_bytes(rel_path, 4_096)
            .and_then(|b| String::from_utf8(b).ok())
            .unwrap_or_else(|| rel_path.to_owned());
        if decoded.contains('\0') {
            return Ok(None);
        }
        let candidate = Path::new(&decoded);
        let full = if candidate.is_absolute() {
            candidate.to_path_buf()
        } else {
            source_dir.join(candidate)
        };
        let Ok(canonical) = std::fs::canonicalize(&full) else {
            return Ok(None);
        };
        if !allowed_roots.iter().any(|root| canonical.starts_with(root)) {
            return Ok(None);
        }
        let Ok(meta) = std::fs::metadata(&canonical) else {
            return Ok(None);
        };
        if !meta.is_file() || meta.len() > MAX_ASSET_INPUT_BYTES as u64 {
            return Ok(None);
        }
        let bytes = std::fs::read(&canonical).map_err(|err| {
            weavon::error::io_error(&canonical.to_string_lossy(), "withBinaryFile", &err)
        })?;
        Ok(Some(bytes))
    }
}

/// Rebases root-relative optimized asset URLs (`assets/<hash>.<ext>`) inside `doc`
/// so they are relative to `target_dir` (e.g. `../assets/<hash>.png` for `guide/index.html`).
pub(crate) fn rebase_asset_urls(
    doc: &mut Pandoc,
    output_root: &Path,
    target_dir: &Path,
    emitted_root_urls: &HashSet<String>,
) {
    if emitted_root_urls.is_empty() {
        return;
    }
    let resolved_root =
        super::batch::resolve_real_path(output_root).unwrap_or_else(|_| output_root.to_path_buf());
    let resolved_target =
        super::batch::resolve_real_path(target_dir).unwrap_or_else(|_| target_dir.to_path_buf());
    if resolved_target == resolved_root {
        return;
    }
    walk_inlines_mut(doc, |inline| {
        if let Inline::Image(b) = inline {
            let (_, _, target) = &mut **b;
            let url = target.url.as_str();
            if emitted_root_urls.contains(url) {
                let full_asset = resolved_root.join(url);
                let rebased = relative_posix_path(&resolved_target, &full_asset);
                target.url = Text::from(rebased);
            }
        }
    });
}

/// Computes a POSIX relative path from `from_dir` to `to_file`.
fn relative_posix_path(from_dir: &Path, to_file: &Path) -> String {
    let from_comps: Vec<_> = from_dir.components().collect();
    let to_comps: Vec<_> = to_file.components().collect();
    let common = from_comps
        .iter()
        .zip(&to_comps)
        .take_while(|(a, b)| a == b)
        .count();
    let mut parts: Vec<String> = Vec::new();
    for comp in from_comps.at(common..) {
        if matches!(comp, Component::Normal(_)) {
            parts.push("..".to_owned());
        }
    }
    for comp in to_comps.at(common..) {
        if let Component::Normal(seg) = comp {
            parts.push(seg.to_string_lossy().into_owned());
        }
    }
    if parts.is_empty() {
        to_file
            .file_name()
            .map_or_else(|| "asset".to_owned(), |n| n.to_string_lossy().into_owned())
    } else {
        parts.join("/")
    }
}

// ---------------------------------------------------------------------------
// Pure-Rust raster optimization (PNG + BMP decode -> box downscale -> PNG encode)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::image::{
        PNG_SIGNATURE, RgbaImage, decode_bmp_rgba8, decode_png_rgba8, downscale_rgba,
        encode_png_best, write_png_chunk,
    };
    use super::*;

    fn synthetic_gradient_png(width: u32, height: u32) -> Vec<u8> {
        let mut data = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                data.push(((x * 255) / width.max(1)) as u8);
                data.push(((y * 255) / height.max(1)) as u8);
                data.push(((x ^ y) & 0xFF) as u8);
                data.push(255);
            }
        }
        encode_png_best(&RgbaImage {
            width,
            height,
            data,
        })
        .unwrap_or_default()
    }

    fn optimizer() -> AssetOptimizer {
        AssetOptimizer::new(
            PathBuf::new(),
            PathBuf::new(),
            AssetReadPolicy::MediaOnly,
            16,
        )
    }

    fn resize(bytes: &[u8]) -> EmittedAsset {
        let image = detect_verified_image(bytes).unwrap();
        let (bytes, _, mime, resized) = optimize_image_bytes(Cow::Borrowed(bytes), 16, image);
        EmittedAsset {
            file_name: "test.png".into(),
            mime,
            bytes,
            resized,
        }
    }

    #[test]
    fn distinct_images_can_resize_at_the_same_time() {
        use std::sync::mpsc::channel;
        let optimizer = optimizer();
        let (tx, rx) = channel();
        let (other_tx, other_rx) = channel();
        std::thread::scope(|scope| {
            let worker =
                |width, tx: std::sync::mpsc::Sender<()>, rx: std::sync::mpsc::Receiver<()>| {
                    let bytes = synthetic_gradient_png(width, 32);
                    optimizer
                        .get_or_emit(&sha256_hex(&bytes), bytes.len() as u64, || {
                            tx.send(()).unwrap();
                            rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
                            Ok(resize(&bytes))
                        })
                        .unwrap()
                };
            let first = scope.spawn(move || worker(64, tx, other_rx));
            let second = worker(96, other_tx, rx);
            assert_ne!(first.join().unwrap().bytes, second.bytes);
        });
        let stats = optimizer.stats();
        assert_eq!((stats.unique, stats.resized), (2, 2));
    }

    #[test]
    fn concurrent_requests_share_the_same_image_or_write_error() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let bytes = synthetic_gradient_png(64, 32);
        let digest = sha256_hex(&bytes);
        for fail in [false, true] {
            let optimizer = optimizer();
            let starts = AtomicUsize::new(0);
            let ready = std::sync::Barrier::new(8);
            let results = std::thread::scope(|scope| {
                let mut threads = Vec::new();
                for _ in 0..8 {
                    threads.push(scope.spawn(|| {
                        ready.wait();
                        optimizer.get_or_emit(&digest, bytes.len() as u64, || {
                            starts.fetch_add(1, Ordering::Relaxed);
                            let asset = resize(&bytes);
                            if fail {
                                return Err(Error::Io("write failed".into()));
                            }
                            Ok(asset)
                        })
                    }));
                }
                threads
                    .into_iter()
                    .map(|thread| thread.join().unwrap())
                    .collect::<Vec<_>>()
            });
            assert_eq!(starts.load(Ordering::Relaxed), 1);
            let stats = optimizer.stats();
            assert_eq!(stats.references, 8);
            if fail {
                for result in results {
                    assert_eq!(result.unwrap_err(), Error::Io("write failed".into()));
                }
                assert_eq!(stats.unique, 0);
                assert!(optimizer.emitted_root_urls().is_empty());
            } else {
                let first = results[0].as_ref().unwrap();
                assert!(
                    results
                        .iter()
                        .all(|r| Arc::ptr_eq(first, r.as_ref().unwrap()))
                );
                assert_eq!((stats.unique, stats.resized, stats.deduplicated), (1, 1, 7));
                assert_eq!(stats.bytes_after, first.bytes.len() as u64);
            }
        }
    }

    #[test]
    fn downscales_oversized_png_and_roundtrips_valid_dimensions() {
        let big = synthetic_gradient_png(2400, 1200);
        let (opt, ext, mime, resized) = optimize_image_bytes(
            Cow::Borrowed(&big),
            1200,
            detect_verified_image(&big).unwrap(),
        );
        assert!(resized);
        assert_eq!(ext, "png");
        assert_eq!(mime, "image/png");
        assert!(opt.len() < big.len(), "{} vs {}", opt.len(), big.len());
        let decoded = decode_png_rgba8(&opt).unwrap_or(RgbaImage {
            width: 0,
            height: 0,
            data: Vec::new(),
        });
        assert_eq!((decoded.width, decoded.height), (1200, 600));
    }

    #[test]
    fn keeps_non_png_formats_byte_exact_and_rejects_non_images() {
        let svg = br#"<svg width="2000" height="1000" xmlns="http://www.w3.org/2000/svg"></svg>"#;
        let (opt, ext, mime, resized) = optimize_image_bytes(
            Cow::Borrowed(svg),
            1600,
            detect_verified_image(svg).unwrap(),
        );
        assert!(!resized);
        assert_eq!(opt, svg);
        assert_eq!(ext, "svg");
        assert_eq!(mime, "image/svg+xml");

        // Unrecognized/non-image bytes must never be emitted into assets/.
        assert!(detect_verified_image(b"root:x:0:0:root:/root:/bin/sh").is_none());
        assert!(detect_verified_image(b"<html><body>not an image</body></html>").is_none());
    }

    #[test]
    fn apng_is_preserved_verbatim_without_reencoding() {
        let base = synthetic_gradient_png(200, 100);
        // Inject an `acTL` chunk immediately after `IHDR` (offset 8 + 25 = 33).
        let mut apng = Vec::with_capacity(base.len() + 20);
        apng.extend_from_slice(&base[..33]);
        let actl_data = [0, 0, 0, 2, 0, 0, 0, 0]; // 2 frames, infinite loop
        write_png_chunk(&mut apng, *b"acTL", &actl_data);
        apng.extend_from_slice(&base[33..]);

        let (opt, ext, mime, resized) = optimize_image_bytes(
            Cow::Borrowed(&apng),
            50,
            detect_verified_image(&apng).unwrap(),
        );
        assert!(!resized, "APNG must not be resized or re-encoded");
        assert_eq!(ext, "png");
        assert_eq!(mime, "image/png");
        assert_eq!(opt, apng, "APNG bytes must be preserved verbatim");
    }

    #[test]
    fn sixteen_bit_png_trns_transparency_key_is_preserved() {
        // 2x1 16-bit RGB PNG where pixel 0 matches tRNS key and pixel 1 does not.
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
        let row: [u8; 13] = [
            0, // None filter
            0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC, // pixel 0: matches tRNS
            0x12, 0x35, 0x56, 0x78, 0x9A, 0xBC, // pixel 1: differs in low byte -> opaque!
        ];
        assert!(encoder.write_all(&row).is_ok());
        let idat = encoder.finish().unwrap_or_default();

        let mut png = PNG_SIGNATURE.to_vec();
        let mut ihdr = [0u8; 13];
        ihdr[0..4].copy_from_slice(&2u32.to_be_bytes());
        ihdr[4..8].copy_from_slice(&1u32.to_be_bytes());
        ihdr[8] = 16; // 16-bit
        ihdr[9] = 2; // RGB
        write_png_chunk(&mut png, *b"IHDR", &ihdr);
        write_png_chunk(&mut png, *b"tRNS", &[0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC]);
        write_png_chunk(&mut png, *b"IDAT", &idat);
        write_png_chunk(&mut png, *b"IEND", &[]);

        let decoded = decode_png_rgba8(&png).unwrap_or(RgbaImage {
            width: 0,
            height: 0,
            data: Vec::new(),
        });
        assert_eq!(
            decoded.data,
            vec![0x12, 0x56, 0x9A, 0, 0x12, 0x56, 0x9A, 255]
        );
    }

    #[test]
    fn thirty_two_bit_xrgb_bmp_with_zero_alpha_is_treated_as_opaque() {
        // Build a minimal 2x1 32-bit BI_RGB BMP where all 4th bytes are 0 (XRGB).
        let mut bmp = vec![0u8; 54 + 8];
        bmp[0..2].copy_from_slice(b"BM");
        let file_size = bmp.len() as u32;
        bmp[2..6].copy_from_slice(&file_size.to_le_bytes());
        bmp[10..14].copy_from_slice(&54u32.to_le_bytes());
        bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
        bmp[18..22].copy_from_slice(&2i32.to_le_bytes());
        bmp[22..26].copy_from_slice(&1i32.to_le_bytes());
        bmp[26..28].copy_from_slice(&1u16.to_le_bytes());
        bmp[28..30].copy_from_slice(&32u16.to_le_bytes());
        // Pixel 0: B=10, G=20, R=30, X=0; Pixel 1: B=40, G=50, R=60, X=0.
        bmp[54..62].copy_from_slice(&[10, 20, 30, 0, 40, 50, 60, 0]);

        let decoded = decode_bmp_rgba8(&bmp).unwrap_or(RgbaImage {
            width: 0,
            height: 0,
            data: Vec::new(),
        });
        assert_eq!(decoded.data, vec![30, 20, 10, 255, 60, 50, 40, 255]);
    }

    #[test]
    fn downscale_uses_alpha_premultiplied_weighting() {
        // 2x1 image: opaque white + transparent black -> should stay pure white (255,255,255,128).
        let src = RgbaImage {
            width: 2,
            height: 1,
            data: vec![255, 255, 255, 255, 0, 0, 0, 0],
        };
        let dst = downscale_rgba(&src, 1, 1);
        assert_eq!(dst.data, vec![255, 255, 255, 128]);
    }
}
