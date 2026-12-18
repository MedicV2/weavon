use std::borrow::Cow;
use std::io;
use std::path::Path;

use weavon_archive::media::{
    base64_encode, decode_data_uri, image_size_and_mime, media_key, sha1_hex,
};
use weavon_ast::walk::walk_inlines_mut;
use weavon_ast::{Attr, Inline, Pandoc};
use weavon_core::shared::{text_from, text_owned, text_words};
use weavon_core::{
    CommonState, CompatMode, Context, Error, Host, LogMessage, MediaItem, ProcessRequest, Result,
    Text,
};

use crate::driver::check_process_output;
use crate::plan::Engine;
use crate::staging::{Staging, join};
use crate::{PdfOptions, PdfPlan, check_size, file_error};

pub(crate) fn prepare<'a>(
    doc: &'a Pandoc,
    plan: &PdfPlan,
    context: &mut Context,
    staging: &mut Staging<'_>,
    dpi: i64,
    options: &mut PdfOptions<'_>,
) -> Result<Cow<'a, Pandoc>> {
    let mut has_images = false;
    weavon_ast::walk::query_inlines(doc, |inline| {
        has_images |= matches!(inline, Inline::Image(..))
    });
    if !has_images {
        return Ok(Cow::Borrowed(doc));
    }

    let limits = context.limits;
    let mut media = Media {
        engine: plan.engine,
        converts_svg: plan.engine.converts_svg(plan.program()),
        dpi,
        context,
        staging,
        urls: Vec::new(),
        staged: Vec::new(),
        bytes_left: limits.max_archive_size,
        url_bytes_left: limits.max_input_size,
    };
    let mut prepared = doc.clone();
    let mut result = Ok(());
    walk_inlines_mut(&mut prepared, |inline| {
        if result.is_ok() {
            result = media.prepare_inline(inline, options);
        }
    });
    result?;
    Ok(Cow::Owned(prepared))
}

struct Media<'a, 'host> {
    engine: Engine,
    converts_svg: bool,
    dpi: i64,
    context: &'a mut Context,
    staging: &'a mut Staging<'host>,
    urls: Vec<(Text, Option<Text>)>,
    // A converted PDF has a reserved path and no source content digest.
    staged: Vec<(Text, Option<Text>)>,
    bytes_left: u64,
    url_bytes_left: u64,
}

impl Media<'_, '_> {
    #[inline(never)]
    fn prepare_inline(&mut self, inline: &mut Inline, options: &mut PdfOptions<'_>) -> Result<()> {
        let Inline::Image(b) = inline else {
            return Ok(());
        };
        let (_, alt, target) = &mut **b;
        let found_idx = self.urls.iter().position(|(k, _)| *k == target.url);
        let idx = if let Some(i) = found_idx {
            i
        } else {
            if self.urls.len() >= self.context.limits.max_archive_entries {
                return Err(Error::Pdf(text_from(
                    "The document has too many image resources.",
                )));
            }
            let replacement = self.resolve(&target.url, options)?;
            self.urls.push((target.url.clone(), replacement));
            self.urls.len() - 1
        };

        if self.engine == Engine::Wkhtmltopdf {
            return Ok(());
        }
        if let Some(replacement) = self.urls.get(idx).and_then(|u| u.1.as_ref()) {
            check_size(replacement.len(), self.url_bytes_left, "Image references")?;
            self.url_bytes_left -= replacement.len() as u64;
            target.url.clone_from(replacement);
        } else {
            *inline = Inline::span(
                Attr::new(
                    "",
                    text_words("image placeholder"),
                    vec![
                        (
                            text_from("original-image-src"),
                            std::mem::take(&mut target.url),
                        ),
                        (
                            text_from("original-image-title"),
                            std::mem::take(&mut target.title),
                        ),
                    ],
                ),
                std::mem::take(alt),
            );
        }
        Ok(())
    }

    fn resolve(&mut self, url: &str, options: &mut PdfOptions<'_>) -> Result<Option<Text>> {
        let key = url.strip_prefix("./").unwrap_or(url);
        let native = self.context.compat_mode().is_native();
        let limit = self.context.limits.max_resource_size.min(self.bytes_left);
        let mut loaded = None;
        let item = match self
            .context
            .media
            .get(url)
            .or_else(|| self.context.media.get(key))
        {
            Some(item) => item,
            None => {
                let mode = self.context.compat_mode();
                loaded = load(self.staging.host, &self.context.state, mode, url, limit)?;
                let Some(item) = loaded.as_ref() else {
                    self.context.report(LogMessage::CouldNotFetchResource(
                        text_from(url),
                        text_from("replacing image with description"),
                    ));
                    return Ok(None);
                };
                item
            }
        };
        check_size(item.contents.len(), limit, "Image resource")?;
        self.bytes_left -= item.contents.len() as u64;

        let replacement = match self.engine {
            Engine::WeasyPrint | Engine::PagedJs | Engine::Prince => {
                let encoded_size = item.contents.len().div_ceil(3).saturating_mul(4);
                let size = encoded_size
                    .saturating_add(item.mime_type.len())
                    .saturating_add(13);
                check_size(size, self.url_bytes_left, "Image references")?;
                text_owned(weavon_ast::join_text!(
                    "data:",
                    item.mime_type,
                    ";base64,",
                    base64_encode(&item.contents)
                ))
            }
            Engine::Wkhtmltopdf => Text::default(),
            _ => {
                let path = stage_item(self.staging, &mut self.staged, key, item)?;
                if self.engine == Engine::Typst {
                    text_owned(format!("./{}/{path}", self.staging.name()?))
                } else {
                    let source = join(&self.staging.root, &path);
                    if self.converts_svg
                        && Path::new(&path)
                            .extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"))
                    {
                        if native {
                            let svg = item.contents.clone();
                            self.rasterize_svg(&svg, source)?
                        } else {
                            self.convert_svg(source, options)?
                        }
                    } else {
                        source
                    }
                }
            }
        };
        if let Some(item) = loaded {
            self.context.media.insert(key, item);
        }
        Ok(Some(replacement))
    }

    /// Rasterizes an SVG image to PNG in pure Rust (native mode), at the
    /// requested resolution. A failure keeps the SVG path and reports it.
    fn rasterize_svg(&mut self, svg: &[u8], source: Text) -> Result<Text> {
        let scale = (self.dpi.max(1) as f64 / 96.0).clamp(0.25, 16.0);
        let limits = weavon_vector::SvgLimits {
            max_bytes: usize::try_from(self.context.limits.max_resource_size).unwrap_or(usize::MAX),
            ..weavon_vector::SvgLimits::default()
        };
        let png = match weavon_vector::svg_to_png(svg, scale, &limits) {
            Ok((png, _, _, _)) => png,
            Err(error) => {
                self.context.report(LogMessage::CouldNotConvertImage(
                    source.clone(),
                    text_owned(weavon_ast::join_text!(
                        "conversion from SVG failed: ",
                        error
                    )),
                ));
                return Ok(source);
            }
        };
        let name: Text = text_owned(weavon_ast::join_text!(sha1_hex(source.as_bytes()), ".png"));
        let path = join(&self.staging.root, &name);
        match self.staged.iter().find(|(k, _)| *k == name).map(|(_, v)| v) {
            Some(None) => return Ok(path),
            Some(Some(_)) => return Err(staging_collision(&name)),
            None if self.staging.host.file_exists(&path) => return Err(staging_collision(&name)),
            None => {}
        }
        self.staging.write(&name, &png)?;
        self.staged.push((name, None));
        Ok(path)
    }

    fn convert_svg(&mut self, source: Text, options: &mut PdfOptions<'_>) -> Result<Text> {
        let name: Text = text_owned(weavon_ast::join_text!(sha1_hex(source.as_bytes()), ".pdf"));
        let pdf = join(&self.staging.root, &name);
        match self.staged.iter().find(|(k, _)| *k == name).map(|(_, v)| v) {
            Some(None) => return Ok(pdf),
            Some(Some(_)) => return Err(staging_collision(&name)),
            None if self.staging.host.file_exists(&pdf) => return Err(staging_collision(&name)),
            None => {}
        }

        let dpi = text_owned(self.dpi.to_string());
        let mut rsvg_args = text_words("-f pdf -a --dpi-x");
        rsvg_args.push(dpi.clone());
        rsvg_args.push(text_from("--dpi-y"));
        rsvg_args.push(dpi);
        rsvg_args.push(text_from("-o"));
        rsvg_args.push(pdf.clone());
        rsvg_args.push(source.clone());
        let cwd = self.staging.cwd.clone();
        let request = ProcessRequest {
            program: "rsvg-convert",
            arguments: &rsvg_args,
            input: &[],
            working_directory: Some(&cwd),
            environment: &[],
            max_stdout_bytes: Some(self.context.limits.max_resource_size),
            max_stderr_bytes: Some(self.context.limits.max_resource_size),
        };
        let warning: Text = match self.staging.run_process(&request) {
            Ok(output) => {
                check_process_output(&output, options, self.context.limits, false)?;
                if output.exit_code == 0 {
                    self.staged.push((name, None));
                    return Ok(pdf);
                }
                let _ = self.staging.host.remove_file(&pdf);
                text_from("conversion from SVG failed")
            }
            Err(error) if error.kind() == std::io::ErrorKind::FileTooLarge => {
                return Err(Error::Pdf(text_owned(weavon_ast::join_text!(
                    "rsvg-convert: ",
                    error
                ))));
            }
            Err(error) => text_owned(weavon_ast::join_text!(
                "check that rsvg-convert is in path.\n  rsvg-convert: ",
                error
            )),
        };
        self.context
            .report(LogMessage::CouldNotConvertImage(source.clone(), warning));
        Ok(source)
    }
}

fn stage_item(
    staging: &mut Staging<'_>,
    staged: &mut Vec<(Text, Option<Text>)>,
    key: &str,
    item: &MediaItem,
) -> Result<Text> {
    let path_hint = if key.starts_with("data:") { "" } else { key };
    let mut path = media_key(path_hint, Some(&item.mime_type), &item.contents);
    let digest: Text = text_owned(sha1_hex(&item.contents));
    let head = path.split('/').next().unwrap_or(&path).to_ascii_lowercase();
    // The engine uses these names in the staging directory.
    if head.starts_with("input.") || head == "texput.pdf" {
        path = text_owned(weavon_ast::join_text!(digest, "/", path));
    }
    if let Some((_, previous)) = staged.iter().find(|(k, _)| *k == path) {
        if previous.as_ref() == Some(&digest) {
            return Ok(path);
        }
        return Err(staging_collision(&path));
    }
    if staging.host.file_exists(&join(&staging.root, &path)) {
        return Err(staging_collision(&path));
    }
    staging.write(&path, &item.contents)?;
    staged.push((path.clone(), Some(digest)));
    Ok(path)
}

fn staging_collision(path: &str) -> Error {
    Error::Pdf(text_owned(weavon_ast::join_text!(
        "Image resources use the same staging path ",
        path,
        "."
    )))
}

fn load(
    host: &mut dyn Host,
    state: &CommonState,
    mode: CompatMode,
    url: &str,
    limit: u64,
) -> Result<Option<MediaItem>> {
    if url.starts_with("data:") {
        return Ok(
            decode_data_uri(url, limit).map(|(mime_type, contents)| MediaItem {
                mime_type: text_owned(mime_type),
                contents,
            }),
        );
    }
    if url.starts_with("http://") || url.starts_with("https://") {
        return match host.fetch_url(url, &state.request_headers) {
            Ok((contents, mime)) => {
                check_size(contents.len(), limit, "Image resource")?;
                Ok(Some(MediaItem {
                    mime_type: mime.unwrap_or_else(|| mime_for(url, &contents)),
                    contents,
                }))
            }
            Err(_) => Ok(None),
        };
    }
    if let Some(resolved) = weavon_core::resolve_resource_url(state.source_url.as_deref(), url) {
        return match host.fetch_url(&resolved, &state.request_headers) {
            Ok((contents, mime)) => {
                check_size(contents.len(), limit, "Image resource")?;
                Ok(Some(MediaItem {
                    mime_type: mime.unwrap_or_else(|| mime_for(&resolved, &contents)),
                    contents,
                }))
            }
            Err(_) => Ok(None),
        };
    }
    let resource = weavon_core::local_resource(url, mode);
    let Some(path) = resource.path() else {
        return Ok(None);
    };
    let mime_src = resource.mime_source(url, mode);
    let candidates: Vec<Text> = if Path::new(path).is_absolute() {
        vec![text_from(path)]
    } else {
        state
            .resource_path
            .iter()
            .map(|dir| join(dir, path.trim_start_matches("./")))
            .collect()
    };
    let limit = usize::try_from(limit).unwrap_or(usize::MAX);
    for candidate in candidates {
        match host.read_file_limited(&candidate, limit) {
            Ok(contents) => {
                return Ok(Some(MediaItem {
                    mime_type: mime_for(mime_src, &contents),
                    contents,
                }));
            }
            Err(error) if error.kind() == io::ErrorKind::FileTooLarge => {
                return Err(file_error(&candidate, error));
            }
            Err(_) => {}
        }
    }
    Ok(None)
}

fn mime_for(path: &str, contents: &[u8]) -> Text {
    text_from(
        image_size_and_mime(contents, Some(path))
            .1
            .unwrap_or("application/octet-stream"),
    )
}
