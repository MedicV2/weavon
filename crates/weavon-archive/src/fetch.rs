//! Resource lookup for documents and the media bag.

use std::io::ErrorKind;
use std::path::Path;
use weavon_core::shared::{IntoText, text_from};

use weavon_ast::Text;
use weavon_core::error::io_error;
use weavon_core::{Context, Error, LogMessage, Result};

use crate::media::{base64_decode_percent_lenient, decode_percent_bytes, sha1_hex};

/// Reads a data URI, a URL, or a file from the resource path.
pub fn fetch_resource(
    context: &mut Context,
    source: &str,
    resource_path: &[Text],
    headers: &[(Text, Text)],
    max_bytes: u64,
) -> Result<(Vec<u8>, Text)> {
    let max_bytes = max_bytes.min(context.limits.max_resource_size);
    let limit = usize::try_from(max_bytes).unwrap_or(usize::MAX);
    let too_large = || {
        Error::App(
            weavon_ast::join_text!(source, ": the resource exceeds the size limit").into_text(),
        )
    };
    if let Some(data) = data_payload(source) {
        let (header, payload) = data.split_once(',').unwrap_or((data, ""));
        let (mime, bytes) = if let Some(mime) = header.strip_suffix(";base64") {
            (mime, base64_decode_percent_lenient(payload, limit))
        } else {
            (header, decode_percent_bytes(payload, limit))
        };
        return Ok((bytes.ok_or_else(too_large)?, text_from(mime)));
    }
    if let Some(item) = context.media.get(source) {
        if item.contents.len() > limit {
            return Err(too_large());
        }
        return Ok((item.contents.clone(), item.mime_type.clone()));
    }

    let absolute_url = if source.starts_with("//") {
        let scheme = context
            .state
            .source_url
            .as_deref()
            .and_then(|url| url.split_once(':'))
            .map_or("http", |(scheme, _)| scheme);
        Some(weavon_ast::join_text!(scheme, ":", source))
    } else {
        weavon_core::resolve_resource_url(context.state.source_url.as_deref(), source)
    };
    let location = absolute_url.as_deref().unwrap_or(source);
    let web = location.split_once(':').is_some_and(|(scheme, _)| {
        scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
    });
    if web {
        let url = location
            .split('#')
            .next()
            .unwrap_or(location)
            .replace(' ', "%20");
        context.report(LogMessage::Fetching(url.clone().into_text()));
        let (bytes, mime) = context.host().fetch_url(&url, headers)?;
        if bytes.len() > limit {
            return Err(too_large());
        }
        return Ok((bytes, mime.unwrap_or_default()));
    }
    let mode = context.compat_mode();
    let resource = weavon_core::local_resource(source, mode);
    let path = match &resource {
        weavon_core::LocalResource::Path(path)
        | weavon_core::LocalResource::FileUri { path, .. } => path.as_str(),
        weavon_core::LocalResource::InvalidFileUri => {
            return Err(Error::ResourceNotFound(source.into_text()));
        }
        weavon_core::LocalResource::InvalidScheme => {
            return Err(Error::Http {
                url: source.into_text(),
                message: weavon_core::invalid_scheme_message(source).into_text(),
            });
        }
    };
    let missing = || Error::ResourceNotFound(path.into_text());
    let absolute = Path::new(path).is_absolute();
    let path_text = text_from(path);
    let candidates = if absolute || resource_path.is_empty() {
        std::slice::from_ref(&path_text)
    } else {
        resource_path
    };
    let mime_src = resource.mime_source(source, mode);
    for directory in candidates {
        let candidate =
            if absolute || resource_path.is_empty() || matches!(directory.as_str(), "" | ".") {
                path.to_owned()
            } else {
                format!("{}/{path}", directory.trim_end_matches('/'))
            };
        match context.host().read_file_limited(&candidate, limit) {
            Ok(bytes) => {
                context.report(LogMessage::LoadedResource(
                    text_from(path),
                    text_from(&candidate),
                ));
                let mime_path = mime_src
                    .rsplit_once('.')
                    .filter(|(_, ext)| ext.eq_ignore_ascii_case("gz"))
                    .map_or(mime_src, |(base, _)| base);
                return Ok((
                    bytes,
                    crate::mime::by_path(mime_path)
                        .unwrap_or_default()
                        .into_text(),
                ));
            }
            Err(error) if error.kind() == ErrorKind::FileTooLarge => return Err(too_large()),
            Err(error) if absolute => return Err(io_error(&candidate, "withBinaryFile", &error)),
            Err(_) => {}
        }
    }
    Err(missing())
}

fn data_payload(source: &str) -> Option<&str> {
    let (scheme, rest) = source.split_once(':')?;
    if scheme.eq_ignore_ascii_case("data") {
        rest.split('#').next()
    } else {
        None
    }
}

/// Returns the source, or a SHA-1 content key for a data URI.
pub fn media_key(source: &str, mime: &str, contents: &[u8]) -> Text {
    if data_payload(source).is_none() {
        return source.into_text();
    }
    let digest = sha1_hex(contents);
    match crate::mime::preferred_extension(mime) {
        Some(extension) => weavon_ast::join_text!(digest, ".", extension).into_text(),
        None => digest.into_text(),
    }
}

#[cfg(test)]
mod tests {
    use weavon_core::Host;

    use super::*;

    #[test]
    fn reads_data_uris_and_applies_a_byte_limit() -> Result<()> {
        let mut context = Context::pure();
        for (source, mime, contents) in [
            ("data:,a+b", "", &b"a+b"[..]),
            (
                "data:text/plain;charset=utf-8,a%20b#fragment",
                "text/plain;charset=utf-8",
                &b"a b"[..],
            ),
            ("DATA:image/png;base64,YWI%3D", "image/png", &b"ab"[..]),
            ("data:image/png;base64,YWI", "image/png", &b"ab"[..]),
            ("data:foo", "foo", &b""[..]),
        ] {
            assert_eq!(
                fetch_resource(&mut context, source, &[], &[], 8)?,
                (contents.to_vec(), mime.into())
            );
        }
        assert!(fetch_resource(&mut context, "data:,abc", &[], &[], 2).is_err());
        assert_eq!(
            media_key("data:image/png,abc", "image/png", b"abc"),
            "a9993e364706816aba3e25717850c26c9cd0d89d.png"
        );
        for (mime, extension) in [
            ("application/octet-stream", ".so"),
            ("text/html;charset=utf-8", ".shtml"),
            ("image/tiff", ".tiff"),
            ("Text/Plain", ""),
        ] {
            assert_eq!(
                media_key("data:,abc", mime, b"abc"),
                format!("a9993e364706816aba3e25717850c26c9cd0d89d{extension}")
            );
        }
        assert_eq!(media_key("/a.png", "image/png", b"abc"), "/a.png");
        Ok(())
    }

    #[test]
    fn searches_the_resource_path_in_order() -> Result<()> {
        let mut context = Context::pure();
        for (path, bytes) in [("first/a.dat", b"12"), ("second/a.dat", b"34")] {
            context
                .host()
                .write_file(path, bytes)
                .map_err(|error| Error::Io(error.to_string().into()))?;
        }
        let paths = ["absent".into(), "first".into(), "second".into()];
        assert_eq!(
            fetch_resource(&mut context, "a%2edat", &paths, &[], 2)?,
            (b"12".to_vec(), "chemical/x-mopac-input".into())
        );
        for (path, mime) in [("a.unknown", ""), ("a.dat.gz", "chemical/x-mopac-input")] {
            context
                .host()
                .write_file(path, b"bytes")
                .map_err(|error| Error::Io(error.to_string().into()))?;
            assert_eq!(
                fetch_resource(&mut context, path, &[], &[], 8)?,
                (b"bytes".to_vec(), mime.into())
            );
        }
        assert!(fetch_resource(&mut context, "a.dat", &paths, &[], 1).is_err());
        assert!(matches!(
            fetch_resource(&mut context, "absent.jpg", &paths, &[], 10),
            Err(Error::ResourceNotFound(path)) if path == "absent.jpg"
        ));
        Ok(())
    }

    struct TestHost;

    impl Host for TestHost {
        fn fetch_url(
            &mut self,
            url: &str,
            headers: &[(Text, Text)],
        ) -> Result<(Vec<u8>, Option<Text>)> {
            assert_eq!(headers, [("X-Test".into(), "value".into())]);
            let mime = match url {
                "https://example.com/a" => Some("text/plain".into()),
                "https://example.com/unknown" => None,
                _ => return Err(Error::App(format!("Unexpected test URL {url}").into())),
            };
            Ok((b"web".to_vec(), mime))
        }

        fn read_file(&mut self, path: &str) -> std::io::Result<Vec<u8>> {
            Err(std::io::Error::new(ErrorKind::NotFound, path.to_owned()))
        }
    }

    #[test]
    fn fetches_urls_through_the_host() -> Result<()> {
        let mut context = Context::new(Box::new(TestHost));
        let headers = [("X-Test".into(), "value".into())];
        let url = "https://example.com/a#anchor";
        assert_eq!(
            fetch_resource(&mut context, url, &[], &headers, 8)?,
            (b"web".to_vec(), "text/plain".into())
        );
        context.state.source_url = Some("https://example.com/document".into());
        assert_eq!(
            fetch_resource(&mut context, "//example.com/unknown", &[], &headers, 8)?,
            (b"web".to_vec(), Text::default())
        );
        assert!(fetch_resource(&mut context, url, &[], &headers, 2).is_err());
        Ok(())
    }
}
