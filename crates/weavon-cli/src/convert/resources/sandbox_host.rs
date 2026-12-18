//! The host of a `--sandbox` run. It permits only the files and the URLs
//! that the caller names.

use super::*;
use weavon::shared::IntoText;

/// The host of `--sandbox`: it reads only the local files and command-line
/// input URLs that the command line or a defaults file names, and only when
/// the conversion needs them. Secondary remote resources (images, CSS,
/// includes) and all other system access are blocked, and permitted input URLs
/// still pass through the same network address guard as non-sandbox runs.
///
/// The font files of the embedded PDF engine are permitted only when the
/// caller names them: a `-V` or `-M` value (or a `variables` or `metadata`
/// key of a defaults file) of `mainfont`, `monofont`, `CJKmainfont` or
/// `pdf-font`, and the font packs of the user data folder. Metadata in the
/// document itself never permits a file. Only the font loader reads these
/// files ([`weavon::Host::read_font`]): an image or an include that names
/// one stays blocked.
#[derive(Debug, Default)]
pub struct SandboxHost {
    permitted: HashSet<String>,
    /// Permitted command-line input HTTP(S) URLs (with `#fragment` stripped).
    permitted_urls: HashSet<String>,
    /// Guarded network host used only for permitted command-line input URLs.
    inner: weavon::GuardedNativeHost,
    filter_host: weavon::ScopedNativeHost,
    /// The font files that the caller names. Only regular files read.
    fonts: HashSet<String>,
    /// The font packs of the user data folder. A pack reads only when it is
    /// a regular file in the font pack folder after all links.
    font_packs: HashSet<String>,
    extract_media: Option<String>,
}

/// Returns the font files that the caller names for the embedded PDF engine:
/// the `-V` and `-M` values of [`weavon_pdf::EMBEDDED_FONT_FIELDS`] (also
/// from a defaults file) that name font files. The document metadata is not
/// in `settings`, so it never adds a file.
pub(in crate::convert) fn caller_font_files(settings: &Settings) -> HashSet<String> {
    fn json_texts(value: &VarJson, out: &mut Vec<String>) {
        match value {
            VarJson::String(text) => out.push(text.clone()),
            VarJson::Array(items) => items.iter().for_each(|item| json_texts(item, out)),
            _ => {}
        }
    }
    let is_font_field = |name: &str| weavon_pdf::EMBEDDED_FONT_FIELDS.contains(&name);
    let mut values = Vec::new();
    for (name, value) in &settings.variables {
        if is_font_field(name) {
            match value {
                VarValue::Text(text) => values.push(text.clone()),
                VarValue::Json(json) => json_texts(json, &mut values),
            }
        }
    }
    for (name, value) in &settings.metadata {
        if is_font_field(name) {
            match value {
                MetaValue::MetaList(items) => {
                    values.extend(items.iter().map(weavon_pdf::embedded_font_meta_text));
                }
                MetaValue::MetaBool(_) => {}
                other => values.push(weavon_pdf::embedded_font_meta_text(other)),
            }
        }
    }
    values
        .iter()
        .filter_map(|value| weavon_pdf::embedded_font_path(value))
        .collect()
}

/// Reads the font pack `path` when it is a regular file in its folder (the
/// font pack folder) after all links are resolved. A link in the font pack
/// folder to a file in another folder gives "not found".
fn read_font_pack(path: &str, max_bytes: usize) -> std::io::Result<Vec<u8>> {
    let folder = Path::new(path)
        .parent()
        .ok_or(std::io::ErrorKind::NotFound)?
        .canonicalize()?;
    let file = Path::new(path).canonicalize()?;
    if !file.starts_with(&folder) {
        return Err(std::io::ErrorKind::NotFound.into());
    }
    let file = file.to_str().ok_or(std::io::ErrorKind::NotFound)?;
    weavon::Host::read_regular_file(&mut weavon::NativeHost, file, Some(max_bytes))
}

impl SandboxHost {
    /// Returns a host that permits the files that the settings name: each
    /// named file and a highlighting theme file. Templates are read past
    /// this host (`TemplateFiles`).
    pub fn new(settings: &Settings, inputs: &[String], data_dir: &str) -> Self {
        let mut permitted: HashSet<String> = inputs
            .iter()
            .chain(&settings.metadata_files)
            .chain(&settings.css)
            .chain(&settings.bibliography)
            .chain(&settings.syntax_definitions)
            .chain(&settings.epub_fonts)
            .chain(settings.abbreviations.iter())
            .chain(settings.reference_doc.iter())
            .chain(settings.epub_metadata.iter())
            .chain(settings.epub_cover_image.iter())
            .chain(settings.csl.iter())
            .chain(settings.citation_abbreviations.iter())
            .chain(&settings.citation_abbreviations_options)
            .cloned()
            .collect();
        for include in settings
            .include_in_header
            .iter()
            .chain(&settings.include_before_body)
            .chain(&settings.include_after_body)
        {
            permitted.extend(resource_candidates(include, &settings.resource_path));
        }
        if settings.syntax_highlighting.ends_with(".theme") {
            permitted.insert(settings.syntax_highlighting.clone());
        }
        // The sandbox does not limit the search of the user data folder or PANDOC_DATA_DIRS.
        let extra_data_dirs = crate::pandoc_data_dirs();
        for dir in std::iter::once(data_dir).chain(extra_data_dirs.iter().map(String::as_str)) {
            permitted.extend(
                settings
                    .metadata_files
                    .iter()
                    .filter(|path| stays_in_metadata_directory(path))
                    .map(|path| data_metadata_file(path, dir)),
            );
            permitted.insert(data_abbreviations(dir));
        }
        // `--resolve-citations` names the citation lockfile: `lockfile`
        // mode reads it with no network access.
        if settings.native.mode.is_native()
            && settings.native.resolve_citations
                != weavon::citations_lock::ResolveCitationsMode::Off
        {
            permitted.insert(
                settings
                    .native
                    .citations_lockfile
                    .clone()
                    .unwrap_or_else(|| weavon::citations_lock::DEFAULT_LOCKFILE.to_owned()),
            );
        }
        // `--sandbox` does not limit filters: each place of the filter search is permitted.
        let path_variable = std::env::var("PATH").unwrap_or_default();
        for filter in &settings.filters {
            if let Filter::Json(path) = filter {
                permitted.extend(crate::filter::candidates_with_extra(
                    path,
                    data_dir,
                    &extra_data_dirs,
                    &path_variable,
                ));
            }
        }
        let permitted_urls: HashSet<String> = inputs
            .iter()
            .filter(|input| super::is_http_url(input))
            .map(|url| url.split('#').next().unwrap_or(url).to_owned())
            .collect();
        SandboxHost {
            permitted,
            permitted_urls,
            inner: crate::native_host(settings, inputs),
            filter_host: weavon::ScopedNativeHost::new(),
            fonts: caller_font_files(settings),
            font_packs: weavon_pdf::embedded_font_pack_paths(data_dir)
                .into_iter()
                .collect(),
            extract_media: settings.extract_media.clone(),
        }
    }

    fn check_read(&self, path: &str) -> std::io::Result<()> {
        if !self.permitted.contains(path) {
            return Err(std::io::ErrorKind::NotFound.into());
        }
        if cfg!(windows) && Path::new(path).is_dir() {
            return Err(std::io::ErrorKind::IsADirectory.into());
        }
        Ok(())
    }
}

impl weavon::Host for SandboxHost {
    fn is_sandboxed(&self) -> bool {
        true
    }

    /// Reads a named file of each kind, also `/dev/stdin` or a pipe, as Pandoc does.
    fn read_file(&mut self, path: &str) -> std::io::Result<Vec<u8>> {
        self.check_read(path)?;
        std::fs::read(path)
    }

    fn read_file_limited(&mut self, path: &str, max_bytes: usize) -> std::io::Result<Vec<u8>> {
        self.check_read(path)?;
        weavon::read_real_file_limited(path, max_bytes)
    }

    /// Reads a permitted file strictly as a regular non-symlink file, bounded
    /// by `max_bytes`, so symlinks and FIFOs cannot escape or block `--sandbox`.
    fn read_regular_file(
        &mut self,
        path: &str,
        max_bytes: Option<usize>,
    ) -> std::io::Result<Vec<u8>> {
        self.check_read(path)?;
        read_regular_file_nofollow(path, max_bytes)
    }

    /// Reads a font file that the caller names, or a font pack of the user
    /// data folder. Only regular files read, so a device or a pipe never
    /// opens.
    fn read_font(&mut self, path: &str, max_bytes: usize) -> std::io::Result<Vec<u8>> {
        if self.fonts.contains(path) {
            weavon::Host::read_regular_file(&mut weavon::NativeHost, path, Some(max_bytes))
        } else if self.font_packs.contains(path) {
            read_font_pack(path, max_bytes)
        } else {
            Err(std::io::ErrorKind::NotFound.into())
        }
    }

    /// Only a named regular file exists, so a check never blocks on a device.
    fn file_exists(&mut self, path: &str) -> bool {
        self.permitted.contains(path) && Path::new(path).is_file()
    }

    /// Gives the kind of a named file only.
    fn path_kind(&mut self, path: &str, follow_links: bool) -> std::io::Result<weavon::PathKind> {
        if !self.permitted.contains(path) {
            return Err(std::io::ErrorKind::NotFound.into());
        }
        weavon::Host::path_kind(&mut weavon::NativeHost, path, follow_links)
    }

    /// Confined write path for `--extract-media` under `--sandbox`: writes only
    /// inside the user-specified `--extract-media` directory without following symlinks,
    /// while keeping all other filesystem writes and arbitrary reads disabled.
    fn write_media_file(
        &mut self,
        root_dir: &str,
        rel_path: &str,
        contents: &[u8],
    ) -> std::io::Result<()> {
        if self.extract_media.as_deref() == Some(root_dir) {
            weavon::write_real_media_file(root_dir, rel_path, contents)
        } else {
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                weavon_data::concat2(
                    root_dir,
                    ": media extraction path is not permitted in sandbox",
                ),
            ))
        }
    }

    fn fetch(&mut self, request: &weavon::FetchRequest<'_>) -> Result<weavon::FetchResponse> {
        weavon::Host::fetch_with_idle(
            self,
            request,
            Some(weavon::FetchRequest::DEFAULT_IDLE_TIMEOUT),
        )
    }

    fn fetch_with_idle(
        &mut self,
        request: &weavon::FetchRequest<'_>,
        idle_timeout: Option<std::time::Duration>,
    ) -> Result<weavon::FetchResponse> {
        if self.permitted_urls.contains(request.url) {
            weavon::Host::fetch_with_idle(&mut self.inner, request, idle_timeout)
        } else {
            Err(Error::Http {
                url: request.url.into_text(),
                message: "network access is not available in sandbox mode".into_text(),
            })
        }
    }

    /// Shows warnings and info messages on standard error, as without `--sandbox`.
    fn show_log_message(&mut self, message: &LogMessage) {
        weavon::Host::show_log_message(&mut weavon::NativeHost, message);
    }

    fn show_process_stderr(&mut self, bytes: &[u8]) {
        weavon::Host::show_process_stderr(&mut weavon::NativeHost, bytes);
    }

    fn write_standard_stream(&mut self, stream: weavon::StandardStream, bytes: &[u8]) {
        weavon::Host::write_standard_stream(&mut weavon::NativeHost, stream, bytes);
    }

    fn processor_time(&mut self) -> std::io::Result<std::time::Duration> {
        weavon::Host::processor_time(&mut weavon::NativeHost)
    }

    /// Gives the filter search and the filter runner their variables, as
    /// without `--sandbox`: Pandoc runs filters outside the sandbox. The
    /// readers and writers see no environment (oracle: `SOURCE_DATE_EPOCH`
    /// gives no `pdf-trailer-id`, and `\today` is 1970-01-01).
    fn environment_variable(&mut self, name: &str) -> Option<weavon::Text> {
        if crate::filter::ENVIRONMENT_VARIABLES.contains(&name) {
            weavon::Host::environment_variable(&mut self.filter_host, name)
        } else {
            None
        }
    }

    /// Gives the working directory to the variable `curdir`: Pandoc fills it
    /// also with `--sandbox`.
    fn working_directory(&mut self) -> std::io::Result<weavon::Text> {
        weavon::Host::working_directory(&mut weavon::NativeHost)
    }

    /// Sets a variable of the environment of a filter.
    fn set_environment_variable(&mut self, name: &str, value: Option<&str>) -> std::io::Result<()> {
        weavon::Host::set_environment_variable(&mut self.filter_host, name, value)
    }

    /// Runs a filter: Pandoc runs filters also with `--sandbox`.
    fn run_process(
        &mut self,
        program: &str,
        arguments: &[weavon::Text],
        input: &[u8],
    ) -> std::io::Result<weavon::ProcessOutput> {
        weavon::Host::run_process(&mut self.filter_host, program, arguments, input)
    }

    /// Runs a filter with a working directory, an environment, or output
    /// limits, under the same rule as `run_process`.
    fn run_process_with(
        &mut self,
        request: &weavon::ProcessRequest<'_>,
    ) -> std::io::Result<weavon::ProcessOutput> {
        weavon::Host::run_process_with(&mut self.filter_host, request)
    }

    /// Runs a filter with a deadline and cancellation token, under the same
    /// rule as `run_process`.
    fn run_process_until(
        &mut self,
        request: &weavon::ProcessRequest<'_>,
        deadline: Option<std::time::Instant>,
        cancel: Option<&weavon::CancelToken>,
    ) -> std::io::Result<weavon::ProcessOutput> {
        weavon::Host::run_process_until(&mut self.filter_host, request, deadline, cancel)
    }
}

/// Reads `path` strictly as a regular non-symlink file (`O_NOFOLLOW | O_NONBLOCK`
/// on Unix), bounded by `max_bytes` when given.
fn read_regular_file_nofollow(path: &str, max_bytes: Option<usize>) -> std::io::Result<Vec<u8>> {
    use std::io::Read as _;

    #[cfg(unix)]
    let mut file = {
        use nix::fcntl::OFlag;
        use std::os::unix::fs::OpenOptionsExt as _;

        let open_nb = || {
            std::fs::OpenOptions::new()
                .read(true)
                .custom_flags((OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC).bits())
                .open(path)
        };
        #[cfg(target_os = "macos")]
        let opened = {
            let mut opened = open_nb();
            if matches!(&opened, Err(err) if err.raw_os_error() == Some(93)) {
                // Keep O_NONBLOCK on retry so a FIFO swapped in before open can never block.
                for _ in 0..2 {
                    opened = open_nb();
                    if !matches!(&opened, Err(err) if err.raw_os_error() == Some(93)) {
                        break;
                    }
                }
            }
            opened
        };
        #[cfg(not(target_os = "macos"))]
        let opened = open_nb();
        match opened {
            Ok(file) => file,
            Err(err) if err.raw_os_error() == Some(nix::errno::Errno::ELOOP as i32) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    weavon_data::concat2(path, ": symbolic links are not permitted"),
                ));
            }
            Err(err) => return Err(err),
        }
    };

    #[cfg(not(unix))]
    let mut file = {
        let lmeta = std::fs::symlink_metadata(path)?;
        if lmeta.file_type().is_symlink() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                weavon_data::concat2(path, ": symbolic links are not permitted"),
            ));
        }
        if lmeta.is_dir() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::IsADirectory,
                weavon_data::concat2(path, ": is a directory"),
            ));
        }
        if !lmeta.file_type().is_file() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                weavon_data::concat2(path, ": not a regular file"),
            ));
        }
        std::fs::File::open(path)?
    };

    let meta = file.metadata()?;
    if meta.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::IsADirectory,
            weavon_data::concat2(path, ": is a directory"),
        ));
    }
    if !meta.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            weavon_data::concat2(path, ": not a regular file"),
        ));
    }
    let mut bytes = Vec::new();
    match max_bytes {
        Some(max) => {
            if meta.len() > max as u64 {
                let mut msg = weavon_data::concat2(path, ": file is larger than ");
                weavon_data::push_usize(&mut msg, max);
                msg.push_str(" bytes");
                return Err(std::io::Error::new(std::io::ErrorKind::FileTooLarge, msg));
            }
            let limit = u64::try_from(max).unwrap_or(u64::MAX).saturating_add(1);
            file.take(limit).read_to_end(&mut bytes)?;
            if bytes.len() > max {
                let mut msg = weavon_data::concat2(path, ": file is larger than ");
                weavon_data::push_usize(&mut msg, max);
                msg.push_str(" bytes");
                return Err(std::io::Error::new(std::io::ErrorKind::FileTooLarge, msg));
            }
        }
        None => {
            file.read_to_end(&mut bytes)?;
        }
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::read_regular_file_nofollow;

    #[test]
    fn read_regular_file_nofollow_blocks_dir_symlink_and_fifo() {
        let base =
            std::env::temp_dir().join(format!("weavon-resources-nofollow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let file = base.join("ok.txt");
        std::fs::write(&file, b"hello").unwrap();
        let data = read_regular_file_nofollow(file.to_str().unwrap(), Some(16)).unwrap();
        assert_eq!(data, b"hello");

        let too_big = read_regular_file_nofollow(file.to_str().unwrap(), Some(3));
        assert!(too_big.is_err());

        let dir_err = read_regular_file_nofollow(base.to_str().unwrap(), Some(16));
        assert!(dir_err.is_err());

        #[cfg(unix)]
        {
            let link = base.join("link.txt");
            std::os::unix::fs::symlink(&file, &link).unwrap();
            let sym_err = read_regular_file_nofollow(link.to_str().unwrap(), Some(16)).unwrap_err();
            assert_eq!(sym_err.kind(), std::io::ErrorKind::PermissionDenied);

            let fifo = base.join("pipe.txt");
            nix::unistd::mkfifo(
                &fifo,
                nix::sys::stat::Mode::S_IRUSR | nix::sys::stat::Mode::S_IWUSR,
            )
            .unwrap();
            let fifo_err =
                read_regular_file_nofollow(fifo.to_str().unwrap(), Some(16)).unwrap_err();
            assert_eq!(fifo_err.kind(), std::io::ErrorKind::PermissionDenied);
        }

        let _ = std::fs::remove_dir_all(&base);
    }
}
