//! `weavon setup`: drop-in mode, font packs and shell completions after
//! any install method.

mod fonts;

use std::ffi::OsStr;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use weavon::{
    AddressPolicy, ConfiguredNativeHost, Error, FetchRequest, Host, NetworkPolicy, Result,
    WEAVON_VERSION,
};
use weavon_data::fonts::{FONT_PACK_GROUPS, FONT_PACKS, FontPackSpec, OFFICE_FONTS, OFFICE_GROUP};

use super::args::{Arg, Args};
use super::font_archive;
use fonts::{FontSource, default_fonts_dir, install_font_packs, is_list};

mod pandoc;

use pandoc::Spelling;

const KNOWN: &str = "undo fonts from dir force help as-pandoc unlink";

/// What `weavon setup` does.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Action {
    Status,
    Link(Spelling),
    Undo(Spelling),
    Fonts(String),
}

#[inline(never)]
pub(super) fn run(arguments: &[String]) -> Result<i32> {
    let mut args = Args::new("setup", KNOWN, arguments);
    let mut action = Action::Status;
    let mut undo = false;
    let mut dir = None;
    let mut from = None;
    let mut force = false;
    while let Some(arg) = args.next_arg() {
        let chosen = match arg {
            Arg::Positional(word) if word == "pandoc" => Action::Link(Spelling::New),
            Arg::Option(name, value) if name == "--as-pandoc" => {
                args.flag(&name, value)?;
                Action::Link(Spelling::Old { force: false })
            }
            Arg::Option(name, value) if name == "--unlink" => {
                args.flag(&name, value)?;
                Action::Undo(Spelling::Old { force: false })
            }
            Arg::Option(name, value) if name == "--fonts" => {
                Action::Fonts(args.value(&name, value)?)
            }
            Arg::Option(name, value) if name == "--undo" => {
                args.flag(&name, value)?;
                undo = true;
                continue;
            }
            Arg::Option(name, value) if name == "--dir" => {
                dir = Some(PathBuf::from(args.value(&name, value)?));
                continue;
            }
            Arg::Option(name, value) if name == "--from" => {
                from = Some(PathBuf::from(args.value(&name, value)?));
                continue;
            }
            Arg::Option(name, value) if name == "--force" => {
                args.flag(&name, value)?;
                force = true;
                continue;
            }
            Arg::Option(name, _) => return Err(args.unknown(&name)),
            Arg::Positional(path) => return Err(args.extra(&path)),
        };
        if action != Action::Status && action != chosen {
            return Err(usage_error(
                "use only one of pandoc, --fonts, --as-pandoc, or --unlink",
            ));
        }
        action = chosen;
    }
    if undo {
        if action != Action::Link(Spelling::New) {
            return Err(usage_error(
                "--undo works only with pandoc. Run 'weavon setup pandoc --undo'",
            ));
        }
        action = Action::Undo(Spelling::New);
    }
    let is_fonts = matches!(action, Action::Fonts(_));
    if force {
        match &mut action {
            Action::Link(Spelling::Old { force: forced }) => *forced = true,
            Action::Fonts(_) => {}
            _ => {
                return Err(usage_error(
                    "--force works only with --as-pandoc or --fonts",
                ));
            }
        }
    }
    if from.is_some() && !is_fonts {
        return Err(usage_error("--from works only with --fonts"));
    }
    if from.is_some() && matches!(&action, Action::Fonts(spec) if is_list(spec)) {
        return Err(usage_error("--from does not work with --fonts list"));
    }
    if dir.is_some() && action == Action::Status {
        return Err(usage_error("--dir works only with pandoc or --fonts"));
    }
    let text = match action {
        Action::Fonts(spec) => {
            let fonts_dir = dir.unwrap_or_else(default_fonts_dir);
            let offline = std::env::var("WEAVON_OFFLINE")
                .ok()
                .is_some_and(|v| weavon::ast::is_name!(v.as_str(), "1" | "true" | "TRUE" | "yes"));
            let mut host = ConfiguredNativeHost::new(if offline {
                NetworkPolicy::Disabled
            } else {
                NetworkPolicy::Enabled
            });
            let source = match &from {
                Some(folder) => FontSource::Folder(folder),
                None => FontSource::Network(&mut host),
            };
            install_font_packs(&spec, &fonts_dir, force, source)?
        }
        Action::Status => {
            let path_var = std::env::var_os("PATH").unwrap_or_default();
            let program = pandoc::weavon_program(&path_var)?;
            status(&program, &path_var)
        }
        Action::Link(spelling) => pandoc::make(dir, spelling)?,
        Action::Undo(spelling) => pandoc::undo(dir, spelling)?,
    };
    crate::write_stdout(text.as_bytes())?;
    Ok(0)
}

fn usage_error(message: &str) -> Error {
    crate::opt_err_fmt(format_args!(
        "weavon setup: {message}.\nTry weavon setup --help for more information."
    ))
}

fn status(program: &Path, path_var: &OsStr) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "weavon {WEAVON_VERSION} at {}", program.display());
    out.push('\n');
    pandoc::status(&mut out, path_var);
    out.push_str("\nFont packs\n");
    row(&mut out, "List packs", "weavon setup --fonts list");
    row(&mut out, "Install CJK", "weavon setup --fonts cjk");
    row(&mut out, "Office fonts", "weavon setup --fonts office");
    row(&mut out, "Install all", "weavon setup --fonts all");
    out.push_str("\nShell completions\n");
    let shell = std::env::var_os("SHELL").and_then(|shell| {
        Path::new(&shell)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
    });
    let lines: Vec<(&str, &str)> = super::completions::INSTALL
        .into_iter()
        .filter(|(name, _)| shell.as_deref().is_none_or(|shell| shell == *name))
        .collect();
    let lines = if lines.is_empty() {
        super::completions::INSTALL.to_vec()
    } else {
        lines
    };
    for (name, command) in lines {
        row(&mut out, name, command);
    }
    out
}

fn row(out: &mut String, label: &str, command: &str) {
    let _ = writeln!(out, "  {label:<14}{command}");
}

/// Returns `path` in a form that a shell reads as one word.
pub(super) fn quote(path: &Path) -> String {
    let text = path.display().to_string();
    let plain = !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/._-~+:\\".contains(&b));
    if plain {
        text
    } else if cfg!(windows) {
        weavon_data::concat3("\"", &text, "\"")
    } else {
        weavon_data::concat3("'", &(text.replace('\'', "'\\''")), "'")
    }
}

#[cfg(test)]
mod tests {
    use super::fonts::{
        MAX_FONT_PACK_BYTES, create_private_file, install_packs, list_font_packs,
        read_bounded_regular_file, select_font_packs, sha256_hex, write_private_temp,
    };
    use super::*;
    use weavon::ast::sort::SortCold;

    #[test]
    fn the_help_names_each_font_pack() {
        let usage = super::super::Subcommand::Setup.usage();
        let packs = FONT_PACKS.iter().map(|pack| pack.id);
        let groups = FONT_PACK_GROUPS.iter().map(|(group, _)| *group);
        for name in packs.chain(groups).chain([OFFICE_GROUP]) {
            assert!(
                usage.contains(name),
                "weavon setup --help does not name the font pack {name}"
            );
        }
    }

    /// A private folder that `Drop` removes.
    pub(super) struct Dir(pub(super) PathBuf);

    impl Dir {
        pub(super) fn new(name: &str) -> Dir {
            Dir::under(&std::env::temp_dir(), name)
        }

        /// Makes the folder in `/tmp`, because the temporary folder can be
        /// on a file system without FIFOs, for example exFAT.
        #[cfg(unix)]
        fn with_fifos(name: &str) -> Dir {
            Dir::under(Path::new("/tmp"), name)
        }

        fn under(base: &Path, name: &str) -> Dir {
            let dir = base.join(format!("weavon-setup-unit-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap_or_default();
            Dir(dir)
        }

        /// Returns the names in the folder, without the `._` metadata
        /// files that macOS makes on some file systems.
        fn names(&self) -> Vec<String> {
            let mut names: Vec<String> = std::fs::read_dir(&self.0)
                .unwrap()
                .filter_map(|entry| entry.ok())
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|name| !name.starts_with("._"))
                .collect();
            names.sort_cold();
            names
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn quote_keeps_a_plain_path_and_quotes_a_space() {
        assert_eq!(quote(Path::new("/usr/local/bin")), "/usr/local/bin");
        #[cfg(unix)]
        {
            assert_eq!(quote(Path::new("/a b/it's")), "'/a b/it'\\''s'");
        }
    }

    #[test]
    fn font_temp_files_are_new_private_and_unique() {
        let dir = Dir::new("fonts-temp");
        let first = write_private_temp(&dir.0, "a.ttf", b"one").unwrap();
        let second = write_private_temp(&dir.0, "a.ttf", b"two").unwrap();
        assert_ne!(first, second);
        assert_eq!(std::fs::read(&first).unwrap(), b"one");
        assert_eq!(std::fs::read(&second).unwrap(), b"two");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            // Some file systems, for example exFAT, do not keep modes.
            let probe = dir.0.join("probe");
            std::fs::write(&probe, b"").unwrap();
            std::fs::set_permissions(&probe, std::fs::Permissions::from_mode(0o640)).unwrap();
            let keeps_modes =
                std::fs::metadata(&probe).unwrap().permissions().mode() & 0o777 == 0o640;
            let mode = std::fs::metadata(&first).unwrap().permissions().mode();
            if keeps_modes {
                assert_eq!(mode & 0o777, 0o600);
            }
        }
        // An existing file at the path stays as it is.
        assert_eq!(
            create_private_file(&first).unwrap_err().kind(),
            std::io::ErrorKind::AlreadyExists
        );
        assert_eq!(std::fs::read(&first).unwrap(), b"one");
    }

    #[cfg(unix)]
    #[test]
    fn a_planted_symlink_is_never_followed() {
        let dir = Dir::new("fonts-symlink");
        let victim = dir.0.join("victim");
        std::fs::write(&victim, b"keep").unwrap();
        let planted = dir.0.join(".a.ttf.part-planted");
        std::os::unix::fs::symlink(&victim, &planted).unwrap();
        assert_eq!(
            create_private_file(&planted).unwrap_err().kind(),
            std::io::ErrorKind::AlreadyExists
        );
        // Plant links at the next names that the installer can pick.
        let pid = std::process::id();
        for count in 0..256 {
            let _ = std::os::unix::fs::symlink(
                &victim,
                dir.0.join(format!(".b.ttf.part-{pid}-{count}")),
            );
        }
        let written = write_private_temp(&dir.0, "b.ttf", b"font");
        assert_eq!(std::fs::read(&victim).unwrap(), b"keep");
        if let Ok(path) = written {
            assert!(!std::fs::symlink_metadata(&path).unwrap().is_symlink());
            assert_eq!(std::fs::read(&path).unwrap(), b"font");
        }
    }

    #[test]
    fn font_pack_install_verifies_sha256_and_rejects_tampered_payload() {
        struct TamperedHost;
        impl Host for TamperedHost {
            fn supports_single_hop_fetch(&self) -> bool {
                true
            }
            fn fetch(&mut self, request: &FetchRequest<'_>) -> Result<weavon::FetchResponse> {
                Ok(weavon::FetchResponse {
                    status: 200,
                    final_url: request.url.into(),
                    content_type: Some("font/ttf".into()),
                    body: b"corrupted font bytes".to_vec(),
                    location: None,
                })
            }
        }
        let dir = Dir::new("fonts-tamper");
        let mut host = TamperedHost;
        let err = install_font_packs("arabic", &dir.0, false, FontSource::Network(&mut host))
            .unwrap_err();
        assert!(err.to_string().contains("SHA-256 mismatch"), "{err}");
        assert!(!dir.0.join("DroidNaskh-Regular.ttf").exists());

        let listed =
            install_font_packs("list", &dir.0, false, FontSource::Network(&mut host)).unwrap();
        for pack in FONT_PACKS {
            assert!(
                listed.contains(pack.id) && listed.contains(pack.filename),
                "{listed}"
            );
        }
        assert!(
            listed.contains("cjk       japanese, chinese, korean"),
            "{listed}"
        );
        assert!(listed.contains("not installed"));
    }

    /// The content of the test pack and its SHA-256 digest.
    const TEST_FONT: &[u8] = b"test font bytes";
    const TEST_FONT_SHA256: &str =
        "96c95b37ed35296c14eb1309c88c6ba6486709b51f7a8f1221d40ffcdf16dddd";

    const TEST_PACK: FontPackSpec = FontPackSpec {
        id: "test",
        filename: "Test-Regular.ttf",
        url: "https://raw.githubusercontent.com/example/fonts/0000000000000000000000000000000000000000/Test-Regular.ttf",
        sha256: TEST_FONT_SHA256,
        license: "OFL-1.1",
        description: "test pack",
        member: None,
    };

    const RELEASE: &str = "https://github.com/example/fonts/releases/download/1.0/Fonts.zip";

    /// Two faces in one release archive on GitHub.
    const ARCHIVE_PACKS: [FontPackSpec; 2] = [
        FontPackSpec {
            filename: "Test-Regular.ttf",
            url: RELEASE,
            member: Some("fonts/regular.ttf"),
            ..TEST_PACK
        },
        FontPackSpec {
            filename: "Test-Bold.ttf",
            url: RELEASE,
            member: Some("fonts/bold.ttf"),
            ..TEST_PACK
        },
    ];

    fn release_zip() -> &'static [u8] {
        static ZIP: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
        ZIP.get_or_init(|| {
            let mut zip = weavon_archive::zip::ArchiveWriter::new();
            for name in ["fonts/regular.ttf", "fonts/bold.ttf"] {
                zip.write_deflated(name, TEST_FONT).unwrap();
            }
            zip.finish().unwrap()
        })
    }

    /// A host that answers the first fetch with a redirect to `location`
    /// and each other fetch with the release archive.
    struct ReleaseHost {
        location: &'static str,
        seen: Vec<String>,
    }

    impl Host for ReleaseHost {
        fn supports_single_hop_fetch(&self) -> bool {
            true
        }
        fn fetch(&mut self, request: &FetchRequest<'_>) -> Result<weavon::FetchResponse> {
            assert_eq!(request.max_redirects, 0);
            self.seen.push(request.url.to_owned());
            let first = self.seen.len() == 1;
            Ok(weavon::FetchResponse {
                status: if first { 302 } else { 200 },
                final_url: request.url.into(),
                content_type: None,
                body: if first {
                    Vec::new()
                } else {
                    release_zip().to_vec()
                },
                location: first.then(|| self.location.into()),
            })
        }
    }

    #[test]
    fn a_release_archive_downloads_once_after_one_redirect_to_github() {
        let dir = Dir::new("fonts-release");
        let location = "https://release-assets.githubusercontent.com/asset/1?sig=x";
        let mut host = ReleaseHost {
            location,
            seen: Vec::new(),
        };
        let packs: Vec<&FontPackSpec> = ARCHIVE_PACKS.iter().collect();
        let out = install_packs(&packs, &dir.0, false, FontSource::Network(&mut host)).unwrap();
        assert_eq!(host.seen, [RELEASE, location]);
        assert_eq!(out.matches("test: installed").count(), 2, "{out}");
        assert_eq!(dir.names(), ["Test-Bold.ttf", "Test-Regular.ttf"]);
        assert_eq!(
            std::fs::read(dir.0.join("Test-Bold.ttf")).unwrap(),
            TEST_FONT
        );
    }

    #[test]
    fn a_second_redirect_after_a_github_asset_is_refused() {
        let dir = Dir::new("fonts-second-redirect");
        let target = "https://release-assets.githubusercontent.com/asset/fonts";
        let mut host = RecordingHost::new(302, Some(target), b"");
        let error = install_packs(
            &[&ARCHIVE_PACKS[0]],
            &dir.0,
            false,
            FontSource::Network(&mut host),
        )
        .unwrap_err()
        .to_string();
        assert_eq!(host.seen.len(), 2);
        assert!(
            error.contains("HTTP 302 redirect") && !error.contains("follow no redirects"),
            "{error}"
        );
    }

    #[test]
    fn a_release_redirect_to_another_host_fails() {
        for location in [
            "https://internal.example/asset",
            "http://release-assets.githubusercontent.com/asset",
            "https://release-assets.githubusercontent.com.example/asset",
        ] {
            let dir = Dir::new("fonts-release-other");
            let mut host = ReleaseHost {
                location,
                seen: Vec::new(),
            };
            let err = install_packs(
                &[&ARCHIVE_PACKS[0]],
                &dir.0,
                false,
                FontSource::Network(&mut host),
            )
            .unwrap_err()
            .to_string();
            assert!(err.contains("HTTP 302 redirect"), "{location}: {err}");
            assert_eq!(host.seen, [RELEASE], "{location}");
        }
    }

    #[test]
    fn from_dir_names_the_archive_file_to_extract() {
        let dir = Dir::new("fonts-release-from");
        let err = install_packs(
            &[&ARCHIVE_PACKS[0]],
            &dir.0,
            false,
            FontSource::Folder(&dir.0),
        )
        .unwrap_err()
        .to_string();
        assert!(
            err.contains(&format!(
                "Extract fonts/regular.ttf of {RELEASE} into that folder first."
            )),
            "{err}"
        );
    }

    #[test]
    fn office_selects_each_office_font_file_and_all_includes_them() {
        let office = select_font_packs("office").unwrap();
        assert_eq!(office.len(), 26);
        assert!(office.iter().all(|file| file.id == OFFICE_GROUP));
        let all = select_font_packs("all").unwrap();
        assert_eq!(all.len(), FONT_PACKS.len() + 26);
        let mixed = select_font_packs("math, OFFICE").unwrap();
        assert_eq!(mixed[0].id, "math");
        assert_eq!(mixed.len(), 27);
        let err = select_font_packs("offices").unwrap_err().to_string();
        assert!(err.contains("office, all, or list"), "{err}");

        let dir = Dir::new("fonts-office-list");
        std::fs::write(dir.0.join("Carlito-Regular.ttf"), b"not the font").unwrap();
        let listed = list_font_packs(&dir.0);
        assert!(
            listed.contains("Office fonts (office): 0 of 26 files installed"),
            "{listed}"
        );
        assert!(
            listed.contains("Carlito, Caladea, Liberation Sans, Liberation Serif, Liberation Mono, Gelasio, Selawik replace Calibri, Cambria, Arial, Times New Roman, Courier New, Georgia, Segoe UI"),
            "{listed}"
        );
    }

    /// A host that answers each fetch with `status`, `location` and `body`,
    /// and records the URL, the address policy and the redirect limit of
    /// each request.
    struct RecordingHost {
        status: u16,
        location: Option<&'static str>,
        body: &'static [u8],
        seen: Vec<(String, AddressPolicy, u32)>,
    }

    impl RecordingHost {
        fn new(status: u16, location: Option<&'static str>, body: &'static [u8]) -> Self {
            RecordingHost {
                status,
                location,
                body,
                seen: Vec::new(),
            }
        }
    }

    impl Host for RecordingHost {
        fn supports_single_hop_fetch(&self) -> bool {
            true
        }
        fn fetch(&mut self, request: &FetchRequest<'_>) -> Result<weavon::FetchResponse> {
            self.seen.push((
                request.url.to_owned(),
                request.addresses,
                request.max_redirects,
            ));
            Ok(weavon::FetchResponse {
                status: self.status,
                final_url: request.url.into(),
                content_type: Some("font/ttf".into()),
                body: self.body.to_vec(),
                location: self.location.map(Into::into),
            })
        }
    }

    #[test]
    fn the_test_digest_matches_the_test_font() {
        assert_eq!(sha256_hex(TEST_FONT), TEST_FONT_SHA256);
    }

    #[test]
    fn a_font_download_is_one_request_with_any_address_policy_and_no_redirects() {
        // `AddressPolicy::Any` makes `curl` keep `HTTPS_PROXY` and
        // `ALL_PROXY` (no `--noproxy '*'`) and accept a fake-IP DNS answer
        // such as 198.18.0.86.
        let dir = Dir::new("fonts-proxy");
        let mut host = RecordingHost::new(200, None, TEST_FONT);
        let out =
            install_packs(&[&TEST_PACK], &dir.0, false, FontSource::Network(&mut host)).unwrap();
        assert!(out.contains("test: installed"), "{out}");
        assert_eq!(
            host.seen,
            [(TEST_PACK.url.to_owned(), AddressPolicy::Any, 0)]
        );
        assert_eq!(
            std::fs::read(dir.0.join("Test-Regular.ttf")).unwrap(),
            TEST_FONT
        );

        // A real pack sends the same request, and a wrong body stops at the
        // SHA-256 check.
        let mut host = RecordingHost::new(200, None, b"not the font");
        let err = install_font_packs("japanese", &dir.0, false, FontSource::Network(&mut host))
            .unwrap_err();
        assert!(err.to_string().contains("SHA-256 mismatch"), "{err}");
        assert_eq!(host.seen.len(), 1);
        assert_eq!(host.seen[0].1, AddressPolicy::Any);
        assert_eq!(host.seen[0].2, 0);
        assert!(!dir.0.join("Kosugi-Regular.ttf").exists());
    }

    #[test]
    fn a_redirect_fails_without_a_second_request() {
        for target in [
            "https://internal.example/fonts",
            "http://raw.githubusercontent.com/test",
        ] {
            let dir = Dir::new("fonts-redirect");
            let mut host = RecordingHost::new(302, Some(target), b"");
            let err = install_packs(&[&TEST_PACK], &dir.0, false, FontSource::Network(&mut host))
                .unwrap_err()
                .to_string();
            assert!(
                err.contains("HTTP 302 redirect") && err.contains(target),
                "{err}"
            );
            assert_eq!(host.seen.len(), 1, "{target}");
            assert_eq!(std::fs::read_dir(&dir.0).map(Iterator::count).ok(), Some(0));
        }
    }

    /// Runs `f` on its own thread and fails when it does not end in 10
    /// seconds, so a read that waits for a FIFO writer fails the test.
    #[cfg(unix)]
    fn within_ten_seconds<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = send.send(f());
        });
        receive
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("the call waited for more than 10 seconds")
    }

    #[cfg(unix)]
    fn make_fifo(path: &Path) {
        use nix::sys::stat::Mode;
        nix::unistd::mkfifo(path, Mode::S_IRUSR | Mode::S_IWUSR).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_fifo_is_refused_without_waiting() {
        // Source (`--from DIR`).
        let dest = Dir::with_fifos("fonts-fifo-dest");
        let from = Dir::with_fifos("fonts-fifo-src");
        make_fifo(&from.0.join("Test-Regular.ttf"));
        let (dest_dir, from_dir) = (dest.0.clone(), from.0.clone());
        let err = within_ten_seconds(move || {
            install_packs(
                &[&TEST_PACK],
                &dest_dir,
                false,
                FontSource::Folder(&from_dir),
            )
            .unwrap_err()
            .to_string()
        });
        assert!(err.contains("not a regular file"), "{err}");
        assert_eq!(
            std::fs::read_dir(&dest.0).map(Iterator::count).ok(),
            Some(0)
        );

        // Destination: a FIFO is not installed, and the install replaces it.
        std::fs::remove_file(from.0.join("Test-Regular.ttf")).unwrap();
        std::fs::write(from.0.join("Test-Regular.ttf"), TEST_FONT).unwrap();
        make_fifo(&dest.0.join("Test-Regular.ttf"));
        let (dest_dir, from_dir) = (dest.0.clone(), from.0.clone());
        let out = within_ten_seconds(move || {
            install_packs(
                &[&TEST_PACK],
                &dest_dir,
                false,
                FontSource::Folder(&from_dir),
            )
            .unwrap()
        });
        assert!(out.contains("test: installed"), "{out}");
        let installed = dest.0.join("Test-Regular.ttf");
        assert!(std::fs::symlink_metadata(&installed).unwrap().is_file());
        assert_eq!(std::fs::read(&installed).unwrap(), TEST_FONT);

        // `--fonts list`.
        let list = Dir::with_fifos("fonts-fifo-list");
        make_fifo(&list.0.join("Kosugi-Regular.ttf"));
        let list_dir = list.0.clone();
        let listed = within_ten_seconds(move || list_font_packs(&list_dir));
        let row = listed
            .lines()
            .find(|line| line.contains("Kosugi-Regular.ttf"))
            .unwrap_or_default();
        assert!(row.contains("[not installed]"), "{listed}");
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_is_never_read_as_a_font_file() {
        use super::fonts::{is_installed, list_packs};

        let real = Dir::new("fonts-link-real");
        let target = real.0.join("Test-Regular.ttf");
        std::fs::write(&target, TEST_FONT).unwrap();

        // Source.
        let from = Dir::new("fonts-link-src");
        let dest = Dir::new("fonts-link-dest");
        std::os::unix::fs::symlink(&target, from.0.join("Test-Regular.ttf")).unwrap();
        let err = install_packs(&[&TEST_PACK], &dest.0, false, FontSource::Folder(&from.0))
            .unwrap_err()
            .to_string();
        assert!(err.contains("not a regular file"), "{err}");
        assert_eq!(
            std::fs::read_dir(&dest.0).map(Iterator::count).ok(),
            Some(0)
        );

        // Destination: a link to a verified file is not installed, and the
        // install replaces the link, not the file that it points to.
        let source = Dir::new("fonts-link-good-src");
        std::fs::write(source.0.join("Test-Regular.ttf"), TEST_FONT).unwrap();
        let link = dest.0.join("Test-Regular.ttf");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(!is_installed(&TEST_PACK, &link));
        let out =
            install_packs(&[&TEST_PACK], &dest.0, false, FontSource::Folder(&source.0)).unwrap();
        assert!(out.contains("test: installed"), "{out}");
        assert!(!std::fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(std::fs::read(&target).unwrap(), TEST_FONT);

        // `--fonts list`: a symlink to a file with the exact expected SHA-256
        // must still be reported as `[not installed]`.
        let list = Dir::new("fonts-link-list");
        let real_valid = real.0.join("Test-Regular.ttf");
        std::fs::write(&real_valid, TEST_FONT).unwrap();
        std::os::unix::fs::symlink(&real_valid, list.0.join("Test-Regular.ttf")).unwrap();
        let listed = list_packs(&[TEST_PACK], &list.0);
        assert!(listed.contains("[not installed]"), "{listed}");
        assert!(!listed.contains("[installed]"), "{listed}");

        let kosugi = real.0.join("Kosugi-Regular.ttf");
        std::fs::write(&kosugi, b"x").unwrap();
        std::os::unix::fs::symlink(&kosugi, list.0.join("Kosugi-Regular.ttf")).unwrap();
        let full_listed = list_font_packs(&list.0);
        assert!(
            full_listed.contains("Kosugi-Regular.ttf") && !full_listed.contains("[installed]"),
            "{full_listed}"
        );
    }

    #[test]
    fn a_file_above_the_limit_is_refused_before_it_is_read() {
        let dir = Dir::new("fonts-bounded");
        let path = dir.0.join("f");
        std::fs::write(&path, b"0123456789").unwrap();
        assert_eq!(read_bounded_regular_file(&path, 10).unwrap(), b"0123456789");
        let err = read_bounded_regular_file(&path, 9).unwrap_err();
        assert!(err.to_string().contains("larger than 9 bytes"), "{err}");
        assert!(read_bounded_regular_file(&dir.0, 10).is_err());

        // A sparse file one byte above the pack limit: the length check on
        // the open file refuses it, so no memory holds 64 MiB.
        let from = Dir::new("fonts-bounded-src");
        let dest = Dir::new("fonts-bounded-dest");
        let big = std::fs::File::create(from.0.join("Test-Regular.ttf")).unwrap();
        big.set_len(MAX_FONT_PACK_BYTES + 1).unwrap();
        drop(big);
        let err = install_packs(&[&TEST_PACK], &dest.0, false, FontSource::Folder(&from.0))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains(&format!("larger than {MAX_FONT_PACK_BYTES} bytes")),
            "{err}"
        );
        assert_eq!(
            std::fs::read_dir(&dest.0).map(Iterator::count).ok(),
            Some(0)
        );
    }

    #[test]
    fn the_same_folder_as_source_and_destination_is_safe() {
        let dir = Dir::new("fonts-same");
        let file = dir.0.join("Test-Regular.ttf");
        std::fs::write(&file, TEST_FONT).unwrap();
        let out = install_packs(&[&TEST_PACK], &dir.0, false, FontSource::Folder(&dir.0)).unwrap();
        assert!(out.contains("already installed"), "{out}");
        let out = install_packs(&[&TEST_PACK], &dir.0, true, FontSource::Folder(&dir.0)).unwrap();
        assert!(out.contains("test: installed"), "{out}");
        assert_eq!(std::fs::read(&file).unwrap(), TEST_FONT);
        assert_eq!(dir.names(), ["Test-Regular.ttf"]);

        // A changed file stops at the SHA-256 check and stays as it is.
        std::fs::write(&file, b"corrupted").unwrap();
        let err = install_packs(&[&TEST_PACK], &dir.0, true, FontSource::Folder(&dir.0))
            .unwrap_err()
            .to_string();
        assert!(err.contains("SHA-256 mismatch"), "{err}");
        assert_eq!(std::fs::read(&file).unwrap(), b"corrupted");
        assert_eq!(dir.names(), ["Test-Regular.ttf"]);
    }

    #[test]
    fn from_does_not_work_with_list() {
        let arguments: Vec<String> = ["--fonts", "list", "--from", "somewhere"]
            .iter()
            .map(|text| (*text).to_owned())
            .collect();
        let err = run(&arguments).unwrap_err().to_string();
        assert!(
            err.contains("--from does not work with --fonts list"),
            "{err}"
        );
    }

    #[test]
    fn from_dir_installs_a_verified_file_and_refuses_a_bad_one() {
        let dir = Dir::new("fonts-from-dest");
        let from = Dir::new("fonts-from-src");
        std::fs::write(from.0.join("Test-Regular.ttf"), TEST_FONT).unwrap();
        let out = install_packs(&[&TEST_PACK], &dir.0, false, FontSource::Folder(&from.0)).unwrap();
        assert!(
            out.contains("test: installed") && out.contains("SHA-256 verified"),
            "{out}"
        );
        assert_eq!(
            std::fs::read(dir.0.join("Test-Regular.ttf")).unwrap(),
            TEST_FONT
        );
        let again =
            install_packs(&[&TEST_PACK], &dir.0, false, FontSource::Folder(&from.0)).unwrap();
        assert!(again.contains("already installed"), "{again}");

        // A changed file stops at the SHA-256 check and writes nothing.
        let empty = Dir::new("fonts-from-empty");
        std::fs::write(from.0.join("Test-Regular.ttf"), b"corrupted").unwrap();
        let err =
            install_packs(&[&TEST_PACK], &empty.0, false, FontSource::Folder(&from.0)).unwrap_err();
        assert!(err.to_string().contains("SHA-256 mismatch"), "{err}");
        assert_eq!(
            std::fs::read_dir(&empty.0).map(Iterator::count).ok(),
            Some(0)
        );

        // A missing file names the file and the download URL.
        std::fs::remove_file(from.0.join("Test-Regular.ttf")).unwrap();
        let err =
            install_packs(&[&TEST_PACK], &empty.0, false, FontSource::Folder(&from.0)).unwrap_err();
        let text = err.to_string();
        assert!(
            text.contains("does not exist") && text.contains(TEST_PACK.url),
            "{text}"
        );
        assert_eq!(
            std::fs::read_dir(&empty.0).map(Iterator::count).ok(),
            Some(0)
        );
    }

    #[test]
    fn cjk_selects_all_three_cjk_packs() {
        let ids = |spec: &str| -> Vec<&str> {
            select_font_packs(spec)
                .unwrap()
                .iter()
                .map(|pack| pack.id)
                .collect()
        };
        assert_eq!(ids("cjk"), ["japanese", "chinese", "korean"]);
        assert_eq!(ids("CJK"), ["japanese", "chinese", "korean"]);
        assert_eq!(ids("hangul"), ["korean"]);
        assert_eq!(
            ids("math, korean,cjk"),
            ["japanese", "chinese", "korean", "math"]
        );
        let err = select_font_packs("klingon").unwrap_err().to_string();
        assert!(
            err.contains(
                "japanese, chinese, korean, arabic, math, cjk, hangul, office, all, or list"
            ),
            "{err}"
        );
        assert!(select_font_packs(" , ").is_err());
    }

    #[test]
    fn fonts_list_accepts_list_and_double_dash_list() {
        assert!(is_list("list"));
        assert!(is_list("LIST"));
        assert!(is_list("--list"));
        assert!(is_list(" --LIST "));
        assert!(!is_list("cjk"));

        let dir = Dir::new("fonts-list-alias");
        let listed = install_font_packs("--list", &dir.0, false, FontSource::Folder(&dir.0))
            .expect("--fonts --list should succeed");
        assert!(listed.contains("Font pack folder:"), "{listed}");
        assert!(listed.contains("japanese"), "{listed}");
    }
}
