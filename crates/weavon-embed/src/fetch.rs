use std::io::{ErrorKind, Read};
use std::path::Path;
use std::rc::Rc;
use weavon_ast::slicing::SliceExt as _;
use weavon_core::shared::{IntoText, text_from};

use flate2::read::GzDecoder;
use weavon_archive::media::{base64_decode_lenient, decode_percent_bytes};
use weavon_archive::mime;
use weavon_core::error::io_error;
use weavon_core::{Context, Error, Host, LogMessage, Result, Text};

use crate::css::Base;

const MAX_CSS_EXPANSIONS: usize = 16_384;
const SIZE_LIMIT: &str = "the resource exceeds the size limit";
const GZIP_ERROR: &str = "could not decompress: Codec.Compression.Zlib: compressed data stream format error (incorrect header check)";

#[derive(Clone)]
pub(crate) enum Fetched {
    AlreadyData,
    Unchanged,
    Failed,
    Item(Rc<Resource>),
}

pub(crate) struct Resource {
    pub(crate) mime: Text,
    pub(crate) bytes: Vec<u8>,
    pub(crate) base: Base,
    pub(crate) import_key: Text,
}

pub(crate) struct Fetcher<'a> {
    context: &'a mut Context,
    host: Option<&'a mut dyn Host>,
    cache: Vec<((Option<Text>, Text), Fetched)>,
    remaining: u64,
    cache_remaining: u64,
    css_bytes_remaining: u64,
    css_expansions_remaining: usize,
}

impl<'a> Fetcher<'a> {
    pub(crate) fn new(context: &'a mut Context, host: Option<&'a mut dyn Host>) -> Self {
        Self {
            remaining: context.limits.max_embedded_size,
            cache_remaining: context.limits.max_embedded_size,
            css_bytes_remaining: context.limits.max_embedded_size,
            css_expansions_remaining: MAX_CSS_EXPANSIONS,
            context,
            host,
            cache: Vec::new(),
        }
    }

    pub(crate) fn check_deadline(&self) -> Result<()> {
        self.context.check_deadline()
    }

    pub(crate) fn fetch(&mut self, url: &str, hint: Option<&str>) -> Result<Fetched> {
        self.check_deadline()?;
        if url.starts_with("data:") {
            return Ok(Fetched::AlreadyData);
        }
        if url.starts_with('#') {
            return Ok(Fetched::Unchanged);
        }
        let hint = hint.filter(|value| !value.is_empty());
        let key = (hint.map(Text::new), text_from(url));
        if let Some((_, result)) = self.cache.iter().find(|(k, _)| k == &key) {
            return Ok(result.clone());
        }
        let result = self.load(url, hint)?;
        if let Fetched::Item(item) = &result {
            self.cache_remaining = self
                .cache_remaining
                .checked_sub(item.bytes.len() as u64)
                .ok_or_else(embed_size_error)?;
        }
        self.cache.push((key, result.clone()));
        Ok(result)
    }

    pub(crate) fn warning(&mut self, url: &str, detail: &str) {
        self.context.report(LogMessage::CouldNotFetchResource(
            url.into_text(),
            detail.into_text(),
        ));
    }

    fn failed(&mut self, url: &str, detail: &str) -> Result<Fetched> {
        self.warning(url, detail);
        Ok(Fetched::Failed)
    }

    pub(crate) fn max_depth(&self) -> usize {
        self.context.limits.max_nesting_depth
    }

    fn host(&mut self) -> &mut dyn Host {
        match self.host.as_deref_mut() {
            Some(host) => host,
            None => self.context.host(),
        }
    }

    pub(crate) fn charge_css_expansion(&mut self, bytes: usize) -> Result<()> {
        self.css_expansions_remaining = self
            .css_expansions_remaining
            .checked_sub(1)
            .ok_or_else(embed_size_error)?;
        self.css_bytes_remaining = self
            .css_bytes_remaining
            .checked_sub(bytes as u64)
            .ok_or_else(embed_size_error)?;
        Ok(())
    }

    pub(crate) fn check_budget(&self, bytes: usize) -> Result<()> {
        if bytes as u64 > self.remaining {
            return Err(embed_size_error());
        }
        Ok(())
    }

    pub(crate) fn charge(&mut self, bytes: usize) -> Result<()> {
        self.check_budget(bytes)?;
        self.remaining -= bytes as u64;
        Ok(())
    }

    fn load(&mut self, url: &str, hint: Option<&str>) -> Result<Fetched> {
        let key = path_key(path_part(url));
        let found = self
            .context
            .media
            .get(url)
            .map(|item| (text_from(url), item))
            .or_else(|| self.context.media.get(&key).map(|item| (key.clone(), item)));
        if let Some((media_key, item)) = found {
            if item.contents.len() > self.read_limit(&media_key) {
                return self.failed(url, SIZE_LIMIT);
            }
            let mime = item.mime_type.clone();
            let contents = item.contents.clone();
            return self.finish(
                url,
                &media_key,
                mime,
                contents,
                Base::MediaBag(directory(&media_key).into_text()),
                media_key.clone(),
            );
        }

        if let Some((scheme, rest)) = scheme_parts(url) {
            if scheme.eq_ignore_ascii_case("data") {
                return self.decode_data(url, rest);
            }
            if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
                return self.http(url, hint);
            }
            return match weavon_core::local_resource(url, self.context.compat_mode()) {
                weavon_core::LocalResource::FileUri {
                    path,
                    absolute: true,
                } => self.file_url(&path, hint),
                weavon_core::LocalResource::FileUri {
                    path,
                    absolute: false,
                }
                | weavon_core::LocalResource::Path(path) => self.local(url, path, hint),
                weavon_core::LocalResource::InvalidFileUri => self.failed(url, ""),
                weavon_core::LocalResource::InvalidScheme => {
                    if self.host().is_sandboxed() {
                        self.failed(url, "")
                    } else {
                        self.invalid_url(url, "Invalid scheme")
                    }
                }
            };
        }

        if url.starts_with("//") {
            let scheme = self
                .context
                .state
                .source_url
                .as_deref()
                .and_then(scheme_parts)
                .map_or("http", |(scheme, _)| scheme);
            return self.http(&weavon_ast::join_text!(scheme, ":", url), hint);
        }
        if let Some(resolved) =
            weavon_core::resolve_resource_url(self.context.state.source_url.as_deref(), url)
        {
            return self.http(&resolved, hint);
        }
        let full = weavon_core::shared::percent_decode(url);
        let stripped = path_part(url);
        if stripped != url {
            let fallback = weavon_core::shared::percent_decode(stripped);
            if self.host().is_sandboxed() {
                return self.failed(&fallback, "");
            }
            if let Some(fetched) = self.try_local(url, &full, hint, false)? {
                return Ok(fetched);
            }
            return self.local(url, fallback, hint);
        }
        self.local(url, full, hint)
    }

    fn decode_data(&mut self, url: &str, rest: &str) -> Result<Fetched> {
        let rest = rest.split('#').next().unwrap_or(rest);
        let (header, payload) = rest.split_once(',').unwrap_or((rest, ""));
        let limit = usize::try_from(self.context.limits.max_resource_size).unwrap_or(usize::MAX);
        let (mime, bytes) = if let Some(header) = header.strip_suffix(";base64") {
            let Some(payload) = decode_percent_bytes(payload, payload.len()) else {
                return self.failed(url, SIZE_LIMIT);
            };
            (
                header.trim_end(),
                base64_decode_lenient(&String::from_utf8_lossy(&payload), limit),
            )
        } else {
            (header.trim(), decode_percent_bytes(payload, limit))
        };
        let Some(bytes) = bytes else {
            return self.failed(url, SIZE_LIMIT);
        };
        Ok(Fetched::Item(Rc::new(Resource {
            mime: mime.into_text(),
            bytes,
            base: Base::Document,
            import_key: url.into_text(),
        })))
    }

    fn http(&mut self, url: &str, hint: Option<&str>) -> Result<Fetched> {
        let escaped = url.contains(' ').then(|| url.replace(' ', "%20"));
        let url = escaped.as_deref().unwrap_or(url);
        if self.host().is_sandboxed() {
            return self.failed(url, "");
        }
        self.context.report(LogMessage::Fetching(url.into_text()));
        let request_url = url.split('#').next().unwrap_or(url);
        let Some((_, path)) = http_parts(request_url) else {
            return self.invalid_url(url, "URL must be absolute");
        };
        let mut headers = self.context.state.request_headers.clone();
        if !headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("user-agent"))
        {
            headers.push((
                "User-Agent".into_text(),
                weavon_ast::join_text!("pandoc/", weavon_core::PANDOC_VERSION).into_text(),
            ));
        }
        match self.host().fetch_url(request_url, &headers) {
            Ok((bytes, mime)) => self.finish(
                url,
                path_part(path),
                mime.unwrap_or_else(|| fallback_mime(hint).into_text()),
                bytes,
                Base::Url(request_url.into_text()),
                request_url.into_text(),
            ),
            Err(Error::Http { message, .. }) => self.failed(url, &message),
            Err(error) => self.failed(url, &error.to_string()),
        }
    }

    fn invalid_url(&mut self, url: &str, reason: &str) -> Result<Fetched> {
        self.failed(url, &format!("InvalidUrlException {url:?} {reason:?}"))
    }

    fn file_url(&mut self, path: &str, hint: Option<&str>) -> Result<Fetched> {
        if self.host().is_sandboxed() {
            return self.failed(path, "");
        }
        let limit = self.read_limit(path);
        match self.host().read_file_limited(path, limit) {
            Ok(bytes) => {
                self.context.report(LogMessage::LoadedResource(
                    path.into_text(),
                    path.into_text(),
                ));
                self.local_item(path, path, hint, bytes)
            }
            Err(error) if error.kind() == ErrorKind::FileTooLarge => self.failed(path, SIZE_LIMIT),
            Err(error) => Err(io_error(path, "withBinaryFile", &error)),
        }
    }

    fn local(&mut self, url: &str, path: String, hint: Option<&str>) -> Result<Fetched> {
        if self.host().is_sandboxed() {
            return self.failed(&path, "");
        }
        if let Some(fetched) = self.try_local(url, &path, hint, true)? {
            return Ok(fetched);
        }
        self.failed(&path, "")
    }

    fn try_local(
        &mut self,
        url: &str,
        path: &str,
        hint: Option<&str>,
        fatal_on_absolute: bool,
    ) -> Result<Option<Fetched>> {
        let absolute = path.starts_with('/') || Path::new(path).is_absolute();
        let candidates = if absolute {
            vec![path.to_owned()]
        } else {
            self.context
                .state
                .resource_path
                .iter()
                .map(|dir| {
                    if dir == "." || dir.is_empty() {
                        path.to_owned()
                    } else {
                        let dir = dir.trim_end_matches('/');
                        weavon_ast::join_text!(dir, "/", path)
                    }
                })
                .collect()
        };
        let limit = self.read_limit(path);
        for candidate in candidates {
            self.check_deadline()?;
            match self.host().read_file_limited(&candidate, limit) {
                Ok(bytes) => {
                    self.context.report(LogMessage::LoadedResource(
                        text_from(path),
                        text_from(&candidate),
                    ));
                    return self.local_item(url, path, hint, bytes).map(Some);
                }
                Err(error) if error.kind() == ErrorKind::FileTooLarge => {
                    return self.failed(url, SIZE_LIMIT).map(Some);
                }
                Err(error) if absolute && fatal_on_absolute => {
                    return Err(io_error(&candidate, "withBinaryFile", &error));
                }
                Err(_) => {}
            }
        }
        Ok(None)
    }

    fn local_item(
        &mut self,
        url: &str,
        path: &str,
        hint: Option<&str>,
        bytes: Vec<u8>,
    ) -> Result<Fetched> {
        let mime_path = if let Some((name, ext)) = path.rsplit_once('.')
            && ext.eq_ignore_ascii_case("gz")
        {
            name
        } else {
            path
        };
        let mime = mime::by_path(mime_path).unwrap_or_else(|| fallback_mime(hint));
        self.finish(
            url,
            path,
            mime.into_text(),
            bytes,
            Base::Path(directory(path_part(url)).into_text()),
            path_key(path),
        )
    }

    fn read_limit(&self, path: &str) -> usize {
        let limit = self.context.limits.max_resource_size;
        let limit = if is_gzip(path) {
            // Allow gzip headers and framing for small compressed files.
            limit.saturating_add(65_536)
        } else {
            limit
        };
        usize::try_from(limit).unwrap_or(usize::MAX)
    }

    fn within_limit(&self, len: usize) -> bool {
        len as u64 <= self.context.limits.max_resource_size
    }

    fn finish(
        &mut self,
        url: &str,
        path: &str,
        mime: Text,
        mut bytes: Vec<u8>,
        base: Base,
        import_key: Text,
    ) -> Result<Fetched> {
        if bytes.len() > self.read_limit(path) {
            return self.failed(url, SIZE_LIMIT);
        }
        if is_gzip(path) {
            let mut decoded = Vec::new();
            let limit = self
                .context
                .limits
                .max_resource_size
                .min(self.cache_remaining)
                .saturating_add(1);
            if GzDecoder::new(bytes.as_slice())
                .take(limit)
                .read_to_end(&mut decoded)
                .is_err()
            {
                return self.failed(url, GZIP_ERROR);
            }
            bytes = decoded;
        }
        if !self.within_limit(bytes.len()) {
            return self.failed(url, SIZE_LIMIT);
        }
        Ok(Fetched::Item(Rc::new(Resource {
            mime,
            bytes,
            base,
            import_key,
        })))
    }
}

fn embed_size_error() -> Error {
    Error::App("The embedded resources exceed the size limit.".into_text())
}

pub(crate) fn scheme_parts(url: &str) -> Option<(&str, &str)> {
    let (scheme, rest) = url.split_once(':')?;
    let mut bytes = scheme.bytes();
    if scheme.len() < 2
        || !bytes.next()?.is_ascii_alphabetic()
        || !bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.'))
    {
        return None;
    }
    Some((scheme, rest))
}

pub(crate) fn path_part(url: &str) -> &str {
    url.split(['?', '#']).next().unwrap_or(url)
}

pub(crate) fn http_parts(url: &str) -> Option<(&str, &str)> {
    let (scheme, rest) = scheme_parts(url)?;
    let authority = rest.strip_prefix("//")?;
    let end = authority.find(['/', '?', '#']).unwrap_or(authority.len());
    if end == 0 {
        return None;
    }
    Some((url.at(..scheme.len() + 3 + end), authority.at(end..)))
}

fn fallback_mime(hint: Option<&str>) -> &str {
    hint.unwrap_or("application/octet-stream")
}

fn is_gzip(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("gz") || ext.eq_ignore_ascii_case("svgz"))
}

fn directory(path: &str) -> &str {
    path.rsplit_once('/')
        .map_or(".", |(dir, _)| if dir.is_empty() { "/" } else { dir })
}

fn path_key(path: &str) -> Text {
    let mut keys = Vec::new();
    for part in path.split('/') {
        match part {
            "." | "" => {}
            ".." if keys.last().is_some_and(|last| *last != "..") => {
                keys.pop();
            }
            ".." if path.starts_with('/') => {}
            _ => keys.push(part),
        }
    }
    if path.starts_with('/') {
        weavon_ast::join_text!("/", keys.join("/")).into_text()
    } else {
        keys.join("/").into_text()
    }
}
