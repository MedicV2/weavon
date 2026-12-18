//! Reads one font file from the `.tar.gz` or `.zip` archive of a font
//! release, for `weavon setup --fonts`.

use std::io::Read as _;
use weavon::ast::slicing::SliceExt as _;

use weavon_archive::zip::{Archive, ArchiveLimits};

const BLOCK: usize = 512;

/// Returns the file `member` of the archive `bytes` that `url` names. The
/// end of `url` gives the archive format. The file and, for a `.tar.gz`
/// archive, the uncompressed archive are at most `max` bytes.
pub(super) fn extract(bytes: &[u8], url: &str, member: &str, max: u64) -> Result<Vec<u8>, String> {
    if url.ends_with(".tar.gz") || url.ends_with(".tgz") {
        let mut tar = Vec::new();
        flate2::read::GzDecoder::new(bytes)
            .take(max.saturating_add(1))
            .read_to_end(&mut tar)
            .map_err(|error| weavon::ast::join_text!("the archive does not decompress: ", error))?;
        if tar.len() as u64 > max {
            return Err(weavon::ast::join_text!(
                "the archive is larger than ",
                max,
                " bytes"
            ));
        }
        tar_member(&tar, member)
    } else if url.ends_with(".zip") {
        let limits = ArchiveLimits {
            max_entry: max,
            ..ArchiveLimits::default()
        };
        Archive::open(bytes, limits)
            .and_then(|mut archive| archive.read(member))
            .map_err(|error| format!("the archive does not open: {error:?}"))?
            .ok_or_else(|| "the archive has no such file".to_owned())
    } else {
        Err("the archive format is not .tar.gz or .zip".to_owned())
    }
}

/// Returns the regular file `member` of an uncompressed ustar archive.
fn tar_member(tar: &[u8], member: &str) -> Result<Vec<u8>, String> {
    let mut offset = 0;
    while let Some(header) = tar.get(offset..offset + BLOCK) {
        if header.iter().all(|&byte| byte == 0) {
            break;
        }
        let size = octal(&header[124..136]).ok_or("a file size in the archive is not valid")?;
        let start = offset + BLOCK;
        let end = start
            .checked_add(size)
            .filter(|&end| end <= tar.len())
            .ok_or("the archive is cut off")?;
        let regular = matches!(header[156], b'0' | 0);
        if regular && tar_name(header) == member {
            return Ok(tar[start..end].to_vec());
        }
        offset = start + size.div_ceil(BLOCK) * BLOCK;
    }
    Err("the archive has no such file".to_owned())
}

/// The path of a ustar header: the prefix field, a slash and the name field.
fn tar_name(header: &[u8]) -> String {
    let field = |range: std::ops::Range<usize>| {
        let bytes = header.at(range);
        let len = bytes
            .iter()
            .position(|&byte| byte == 0)
            .unwrap_or(bytes.len());
        String::from_utf8_lossy(&bytes[..len]).into_owned()
    };
    let name = field(0..100);
    let prefix = if &header[257..262] == b"ustar" {
        field(345..500)
    } else {
        String::new()
    };
    if prefix.is_empty() {
        name
    } else {
        weavon::ast::join_text!(prefix, "/", name)
    }
}

fn octal(field: &[u8]) -> Option<usize> {
    let digits = std::str::from_utf8(field)
        .ok()?
        .trim_matches(|c: char| c == '\0' || c == ' ');
    usize::from_str_radix(digits, 8).ok()
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use weavon_archive::zip::ArchiveWriter;

    use super::*;

    fn header(name: &str, size: usize, kind: u8) -> Vec<u8> {
        let mut block = vec![0u8; BLOCK];
        block[..name.len()].copy_from_slice(name.as_bytes());
        let size = format!("{size:011o}\0");
        block[124..136].copy_from_slice(size.as_bytes());
        block[156] = kind;
        block[257..263].copy_from_slice(b"ustar\0");
        block
    }

    fn tar_gz(files: &[(&str, &[u8], u8)]) -> Vec<u8> {
        let mut tar = Vec::new();
        for (name, body, kind) in files {
            tar.extend(header(name, body.len(), *kind));
            tar.extend_from_slice(body);
            tar.resize(tar.len().div_ceil(BLOCK) * BLOCK, 0);
        }
        tar.extend([0u8; 2 * BLOCK]);
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(&tar).unwrap();
        gz.finish().unwrap()
    }

    #[test]
    fn a_tar_gz_gives_the_named_regular_file() {
        let archive = tar_gz(&[
            ("fonts/", b"", b'5'),
            ("fonts/A.ttf", &[1; 700], b'0'),
            ("fonts/B.ttf", b"bee", b'0'),
        ]);
        let url = "https://example.org/fonts.tar.gz";
        assert_eq!(
            extract(&archive, url, "fonts/B.ttf", 1 << 20).unwrap(),
            b"bee"
        );
        assert_eq!(
            extract(&archive, url, "fonts/A.ttf", 1 << 20).unwrap(),
            [1; 700]
        );
        let missing = extract(&archive, url, "fonts/C.ttf", 1 << 20).unwrap_err();
        assert!(missing.contains("no such file"), "{missing}");
        let large = extract(&archive, url, "fonts/B.ttf", 100).unwrap_err();
        assert!(large.contains("larger than 100 bytes"), "{large}");
    }

    #[test]
    fn a_cut_tar_and_another_format_fail() {
        let mut tar = header("A.ttf", 4096, b'0');
        tar.extend([0u8; 10]);
        assert!(tar_member(&tar, "A.ttf").unwrap_err().contains("cut off"));
        let error = extract(b"", "https://example.org/fonts.7z", "A.ttf", 1).unwrap_err();
        assert!(error.contains("not .tar.gz or .zip"), "{error}");
    }

    #[test]
    fn a_zip_gives_the_named_file() {
        let mut zip = ArchiveWriter::new();
        zip.write_deflated("selawk.ttf", b"regular").unwrap();
        zip.write_deflated("selawkb.ttf", b"bold").unwrap();
        let zip = zip.finish().unwrap();
        let url = "https://example.org/Release.zip";
        assert_eq!(extract(&zip, url, "selawkb.ttf", 1 << 20).unwrap(), b"bold");
        assert!(extract(&zip, url, "other.ttf", 1 << 20).is_err());
    }
}
