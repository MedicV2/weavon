use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use weavon_ast::slicing::SliceExt as _;

use crate::http::{Cors, Request, Response};

const CSP: &str = "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; img-src 'self' blob: data:; object-src 'none'; base-uri 'none'; frame-ancestors 'none'";

const TYPES: &[(&str, &str)] = &[
    (".html", "text/html; charset=utf-8"),
    (".js", "text/javascript; charset=utf-8"),
    (".mjs", "text/javascript; charset=utf-8"),
    (".css", "text/css; charset=utf-8"),
    (".svg", "image/svg+xml"),
    (".json", "application/json; charset=utf-8"),
    (".wasm", "application/wasm"),
    (".woff2", "font/woff2"),
    (".png", "image/png"),
    (".ico", "image/x-icon"),
    (".txt", "text/plain; charset=utf-8"),
];

pub(crate) fn same_origin(request: &Request) -> bool {
    let mut hosts = request.headers("host");
    let mut origins = request.headers("origin");
    matches!((hosts.next(), origins.next()), (Some(host), Some(origin))
        if origin.strip_prefix("http://") == Some(host)
            && hosts.next().is_none() && origins.next().is_none())
}

pub(crate) struct Directory {
    #[cfg(unix)]
    root: std::os::fd::OwnedFd,
    #[cfg(not(unix))]
    root: std::path::PathBuf,
}

impl Directory {
    pub(crate) fn open(path: &Path) -> io::Result<Self> {
        #[cfg(unix)]
        let root = {
            use nix::fcntl::{OFlag, open};
            open(
                path,
                OFlag::O_DIRECTORY | OFlag::O_CLOEXEC | OFlag::O_NOFOLLOW,
                nix::sys::stat::Mode::empty(),
            )?
        };
        #[cfg(not(unix))]
        let root = path.canonicalize()?;
        Ok(Self { root })
    }

    #[cfg(unix)]
    fn file(&self, path: &str) -> Option<File> {
        use nix::fcntl::{OFlag, openat};
        use nix::sys::stat::Mode;
        let flags = OFlag::O_CLOEXEC | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK;
        let mut dir = &self.root;
        let mut child;
        let mut parts = path.split('/');
        let name = parts.next_back()?;
        for segment in parts {
            child = openat(dir, segment, flags | OFlag::O_DIRECTORY, Mode::empty()).ok()?;
            dir = &child;
        }
        Some(openat(dir, name, flags, Mode::empty()).ok()?.into())
    }

    #[cfg(not(unix))]
    fn file(&self, path: &str) -> Option<File> {
        let file = self.root.join(path).canonicalize().ok()?;
        if !file.starts_with(&self.root) {
            return None;
        }
        weavon_core::open_regular_nofollow(&file).ok()
    }

    pub(crate) fn route(
        &self,
        request: &Request,
        limit: usize,
        cors: Cors<'_>,
    ) -> Option<Response> {
        if !matches!(request.method.as_str(), "GET" | "HEAD") {
            return None;
        }
        let target = request.target.split('?').next()?;
        let path = match target {
            "/" | "/ui/" => "index.html",
            _ if target.starts_with("/ui/") => target.at(4..),
            _ => {
                let name = target.strip_prefix('/')?;
                if name.contains('/') || !name.contains('.') {
                    return None;
                }
                name
            }
        };
        let mut response = self
            .asset(path, limit.min(32 << 20))
            .unwrap_or_else(|| Response::empty(404));
        response
            .headers
            .push(("X-Content-Type-Options".into(), "nosniff".into()));
        response
            .headers
            .push(("Referrer-Policy".into(), "no-referrer".into()));
        response
            .headers
            .push(("Content-Security-Policy".into(), CSP.into()));
        response.cors(cors);
        Some(response)
    }

    fn asset(&self, path: &str, limit: usize) -> Option<Response> {
        if path.contains('%')
            || path
                .split('/')
                .any(|part| part.starts_with('.') || !weavon_core::is_safe_media_segment(part))
        {
            return None;
        }
        let mime = TYPES.iter().find(|(suffix, _)| path.ends_with(suffix))?.1;
        let file = self.file(path)?;
        let meta = file.metadata().ok()?;
        if !meta.is_file() {
            return None;
        }
        if meta.len() > limit as u64 {
            return Some(Response::empty(413));
        }
        let mut bytes = Vec::new();
        file.take(limit as u64 + 1).read_to_end(&mut bytes).ok()?;
        Some(if bytes.len() > limit {
            Response::empty(413)
        } else {
            Response::with_body(200, mime, bytes)
        })
    }
}
