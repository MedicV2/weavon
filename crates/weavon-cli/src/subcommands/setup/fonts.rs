//! The font packs of `weavon setup --fonts`.

use super::*;
use crate::CliResult;
use weavon::shared::IntoText;

/// Maximum allowed size of a downloaded font pack file (64 MiB).
pub(super) const MAX_FONT_PACK_BYTES: u64 = 64 << 20;

pub(super) fn default_fonts_dir() -> PathBuf {
    PathBuf::from(crate::default_user_data_dir()).join("fonts")
}

pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    let digest = weavon::shared::sha256(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// The names that `--fonts` accepts, for the usage errors.
fn font_pack_choices() -> String {
    let mut names: Vec<&str> = FONT_PACKS.iter().map(|pack| pack.id).collect();
    names.extend(FONT_PACK_GROUPS.iter().map(|(group, _)| *group));
    names.extend([OFFICE_GROUP, "all"]);
    weavon_data::concat2(&(names.join(", ")), ", or list")
}

/// Returns the packs that `spec` names: pack names, group names such as
/// `cjk`, `office`, or `all`, separated by commas. Each pack comes once, in
/// the order of [`FONT_PACKS`], then the files of [`OFFICE_FONTS`].
pub(super) fn select_font_packs(spec: &str) -> CliResult<Vec<&'static FontPackSpec>> {
    let mut wanted: Vec<&str> = Vec::new();
    let mut office = false;
    for raw in spec.split(',') {
        let id = raw.trim().to_ascii_lowercase();
        if id.is_empty() {
            continue;
        }
        if id == "all" {
            wanted.extend(FONT_PACKS.iter().map(|pack| pack.id));
            office = true;
        } else if id == OFFICE_GROUP {
            office = true;
        } else if let Some((_, members)) = FONT_PACK_GROUPS.iter().find(|(group, _)| *group == id) {
            wanted.extend_from_slice(members);
        } else if let Some(pack) = FONT_PACKS.iter().find(|pack| pack.id == id) {
            wanted.push(pack.id);
        } else {
            return Err(usage_error(&format!(
                "unknown font pack '{id}' (choose {})",
                font_pack_choices()
            ))
            .into());
        }
    }
    let mut selected: Vec<&'static FontPackSpec> = FONT_PACKS
        .iter()
        .filter(|pack| wanted.contains(&pack.id))
        .collect();
    if office {
        selected.extend(OFFICE_FONTS.iter().flat_map(|font| font.files()));
    }
    if selected.is_empty() {
        return Err(usage_error(&weavon::ast::join_text!(
            "expected a font pack name (",
            font_pack_choices(),
            ")"
        ))
        .into());
    }
    Ok(selected)
}

/// Where `weavon setup --fonts` gets the font files.
pub(super) enum FontSource<'a> {
    /// Downloads each file from its pinned URL.
    Network(&'a mut dyn Host),
    /// Reads each file with its pack file name from a local folder
    /// (`--from DIR`).
    Folder(&'a Path),
}

pub(super) fn install_font_packs(
    spec: &str,
    fonts_dir: &Path,
    force: bool,
    source: FontSource<'_>,
) -> CliResult<String> {
    if is_list(spec) {
        return Ok(list_font_packs(fonts_dir));
    }
    let packs = select_font_packs(spec)?;
    install_packs(&packs, fonts_dir, force, source)
}

/// Returns `true` for the `--fonts` value `list` or `--list`.
pub(super) fn is_list(spec: &str) -> bool {
    let trimmed = spec.trim();
    trimmed.eq_ignore_ascii_case("list") || trimmed.eq_ignore_ascii_case("--list")
}

/// Returns `true` when `path` is a regular file with the pinned SHA-256
/// digest of `pack`. A symbolic link, a FIFO or a file that is too large is
/// not installed.
pub(super) fn is_installed(pack: &FontPackSpec, path: &Path) -> bool {
    read_bounded_regular_file(path, MAX_FONT_PACK_BYTES)
        .is_ok_and(|bytes| sha256_hex(&bytes) == pack.sha256)
}

pub(super) fn list_font_packs(fonts_dir: &Path) -> String {
    let mut out = list_packs(FONT_PACKS, fonts_dir);
    let files: Vec<&FontPackSpec> = OFFICE_FONTS.iter().flat_map(|font| font.files()).collect();
    let installed = files
        .iter()
        .filter(|file| is_installed(file, &fonts_dir.join(file.filename)))
        .count();
    let opens: Vec<&str> = OFFICE_FONTS.iter().map(|font| font.open).collect();
    let offices: Vec<&str> = OFFICE_FONTS.iter().map(|font| font.office).collect();
    let _ = writeln!(
        out,
        "Office fonts ({OFFICE_GROUP}): {} of {} files installed (OFL-1.1, Apache-2.0)\n  {} replace {}",
        installed,
        files.len(),
        opens.join(", "),
        offices.join(", ")
    );
    out
}

pub(super) fn list_packs(packs: &[FontPackSpec], fonts_dir: &Path) -> String {
    let mut out = weavon::ast::join_text!("Font pack folder: ", fonts_dir.display(), "\n");
    for pack in packs {
        let installed = is_installed(pack, &fonts_dir.join(pack.filename));
        let state = if installed {
            "installed"
        } else {
            "not installed"
        };
        let _ = writeln!(
            out,
            "  {:<9} {:<35} [{state}] ({}) - {}",
            pack.id, pack.filename, pack.license, pack.description
        );
    }
    out.push_str("Groups:\n");
    for (group, members) in FONT_PACK_GROUPS {
        let _ = writeln!(out, "  {group:<9} {}", members.join(", "));
    }
    let _ = writeln!(out, "  {:<9} every pack", "all");
    out
}

pub(super) fn install_packs(
    packs: &[&FontPackSpec],
    fonts_dir: &Path,
    force: bool,
    mut source: FontSource<'_>,
) -> CliResult<String> {
    std::fs::create_dir_all(fonts_dir).map_err(|error| {
        weavon::error::io_error(&fonts_dir.to_string_lossy(), "createDirectory", &error)
    })?;
    let mut out = String::new();
    let mut archives: Vec<(&str, Vec<u8>)> = Vec::new();
    for pack in packs {
        let dest = fonts_dir.join(pack.filename);
        if !force && is_installed(pack, &dest) {
            let _ = writeln!(out, "{}: already installed ({})", pack.id, dest.display());
            continue;
        }
        let body = match &mut source {
            FontSource::Network(host) => match pack.member {
                None => download_pack(pack, &mut **host)?,
                Some(member) => archive_member(pack, member, &mut **host, &mut archives)?,
            },
            FontSource::Folder(folder) => read_local_pack(pack, folder)?,
        };
        let actual = sha256_hex(&body);
        if actual != pack.sha256 {
            return Err(crate::app_err_fmt(format_args!(
                "weavon setup --fonts {}: SHA-256 mismatch (expected {}, got {})",
                pack.id, pack.sha256, actual
            ))
            .into());
        }
        let tmp = write_private_temp(fonts_dir, pack.filename, &body).map_err(|error| {
            weavon::error::io_error(&fonts_dir.to_string_lossy(), "writeFile", &error)
        })?;
        std::fs::rename(&tmp, &dest).map_err(|error| {
            let _ = std::fs::remove_file(&tmp);
            weavon::error::io_error(&dest.to_string_lossy(), "renameFile", &error)
        })?;
        let _ = writeln!(
            out,
            "{}: installed {} ({} bytes, {}, SHA-256 verified)",
            pack.id,
            dest.display(),
            body.len(),
            pack.license
        );
    }
    Ok(out)
}

/// Returns the font file `member` of the archive at `pack.url`. Each archive
/// downloads once for all of its files.
fn archive_member<'a>(
    pack: &'a FontPackSpec,
    member: &str,
    host: &mut dyn Host,
    archives: &mut Vec<(&'a str, Vec<u8>)>,
) -> CliResult<Vec<u8>> {
    let index = match archives.iter().position(|(url, _)| *url == pack.url) {
        Some(index) => index,
        None => {
            archives.push((pack.url, download_pack(pack, host)?));
            archives.len() - 1
        }
    };
    font_archive::extract(&archives[index].1, pack.url, member, MAX_FONT_PACK_BYTES)
        .map_err(|reason| {
            crate::app_err_fmt(format_args!(
                "weavon setup --fonts {}: {member} in {}: {reason}",
                pack.id, pack.url
            ))
        })
        .map_err(Into::into)
}

/// Returns `true` for the download host of a release file on GitHub. A
/// release URL of `github.com` answers with a redirect to this host.
fn is_github_asset_url(url: &str) -> bool {
    [
        "objects.githubusercontent.com",
        "release-assets.githubusercontent.com",
    ]
    .iter()
    .any(|host| {
        url.strip_prefix("https://")
            .and_then(|rest| rest.strip_prefix(host))
            .is_some_and(|rest| rest.starts_with('/'))
    })
}

/// Downloads a pack file with one request to its pinned URL. The request
/// follows no redirect, so a server or a proxy cannot send it to another
/// host. The one exception is a `github.com` URL, whose redirect to the
/// release file host of GitHub gets one more request. The SHA-256 check of
/// the caller makes the content safe. The fetch uses
/// [`AddressPolicy::Any`], so `curl` uses the proxy of `HTTPS_PROXY` or
/// `ALL_PROXY` and accepts the addresses of a fake-IP DNS proxy, for
/// example `198.18.0.0/15`.
fn download_pack(pack: &FontPackSpec, host: &mut dyn Host) -> CliResult<Vec<u8>> {
    let http_error = |message: String| Error::Http {
        url: pack.url.into_text(),
        message: message.into_text(),
    };
    if !host.supports_single_hop_fetch() {
        return Err(http_error(weavon::ast::join_text!(
            "cannot download font pack '",
            pack.id,
            "' without following redirects"
        ))
        .into());
    }
    let fetch = |host: &mut dyn Host, url: &str| {
        let request = FetchRequest {
            max_bytes: MAX_FONT_PACK_BYTES,
            addresses: AddressPolicy::Any,
            ..FetchRequest::new(url, &[])
        }
        .no_redirects();
        host.fetch(&request)
    };
    let mut response = fetch(host, pack.url)?;
    if (300..400).contains(&response.status)
        && pack.url.starts_with("https://github.com/")
        && let Some(target) = response
            .location
            .as_deref()
            .filter(|target| is_github_asset_url(target))
            .map(str::to_owned)
    {
        response = fetch(host, &target)?;
    }
    if (300..400).contains(&response.status) {
        return Err(http_error(format!(
            "Refused HTTP {} redirect for font pack '{}' to {}",
            response.status,
            pack.id,
            response.location.as_deref().unwrap_or("an unknown URL")
        ))
        .into());
    }
    if !response.is_success() {
        return Err(http_error(weavon::ast::join_text!(
            "HTTP ",
            response.status,
            " while downloading font pack '",
            pack.id,
            "'"
        ))
        .into());
    }
    if response.body.len() as u64 > MAX_FONT_PACK_BYTES {
        return Err(http_error(weavon::ast::join_text!(
            "the response exceeds ",
            MAX_FONT_PACK_BYTES,
            " bytes"
        ))
        .into());
    }
    Ok(response.body)
}

/// Reads the file of `pack` from `folder` (`--from DIR`), at most
/// [`MAX_FONT_PACK_BYTES`] bytes.
fn read_local_pack(pack: &FontPackSpec, folder: &Path) -> CliResult<Vec<u8>> {
    let path = folder.join(pack.filename);
    read_bounded_regular_file(&path, MAX_FONT_PACK_BYTES)
        .map_err(|error| {
            let shown = path.display();
            let message = if error.kind() == std::io::ErrorKind::NotFound {
                let step = match pack.member {
                    Some(member) => format!("Extract {member} of {} into that folder", pack.url),
                    None => weavon::ast::join_text!("Download ", pack.url, " to that folder"),
                };
                format!(
                    "weavon setup --fonts {} --from {}: {shown} does not exist.\n{step} first.",
                    pack.id,
                    folder.display(),
                )
            } else {
                format!("weavon setup --fonts {}: {shown}: {error}", pack.id)
            };
            Error::App(message.into_text())
        })
        .map_err(Into::into)
}

/// Reads a regular file of at most `max_bytes` bytes. The function refuses a
/// symbolic link and a file that is not regular, for example a FIFO or a
/// device, before it reads. On Unix the open also uses `O_NOFOLLOW` and
/// `O_NONBLOCK`, so a file that changes to a link or a FIFO after the check
/// does not make the open follow the link or wait for a FIFO writer. The
/// read stops after `max_bytes + 1` bytes, so a file that grows does not
/// fill the memory.
pub(super) fn read_bounded_regular_file(path: &Path, max_bytes: u64) -> std::io::Result<Vec<u8>> {
    use std::io::Read as _;
    let not_regular = || {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a regular file (a symbolic link, a FIFO, a device or a folder)",
        )
    };
    let too_large = || {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            weavon::ast::join_text!("the file is larger than ", max_bytes, " bytes"),
        )
    };
    if !std::fs::symlink_metadata(path)?.is_file() {
        return Err(not_regular());
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use nix::fcntl::OFlag;
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags((OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK).bits());
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(not_regular());
    }
    if metadata.len() > max_bytes {
        return Err(too_large());
    }
    let mut body = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut body)?;
    if body.len() as u64 > max_bytes {
        return Err(too_large());
    }
    Ok(body)
}

/// Creates a new file at `path` that only the owner can read and write.
/// The call fails when anything, also a symbolic link, is at `path`, so it
/// never follows a link or overwrites a file.
pub(super) fn create_private_file(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path)
}

/// Writes `bytes` to a new private file in `dir` with a name that no other
/// process or call uses (`.NAME.part-PID-COUNTER`), and returns its path.
/// A write error removes the file.
pub(super) fn write_private_temp(dir: &Path, name: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    use std::io::Write as _;
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    const ATTEMPTS: usize = 64;
    for _ in 0..ATTEMPTS {
        let count = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!(".{name}.part-{}-{count}", std::process::id()));
        let mut file = match create_private_file(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        };
        return match file.write_all(bytes).and_then(|()| file.sync_all()) {
            Ok(()) => Ok(path),
            Err(error) => {
                drop(file);
                let _ = std::fs::remove_file(&path);
                Err(error)
            }
        };
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "no free temporary file name",
    ))
}
