//! The OCR pack and its checks.
//!
//! The OCR pack is a signed pack of kind `executable` (ADR 0013). Its
//! manifest gives the path, the size, the SHA-256, the licence and the
//! notice of each file. The file `ocr.json` of the pack names its parts:
//!
//! ```json
//! {
//!   "runtime": "bin/weavon-ocr-onnx",
//!   "detector": "models/det.onnx",
//!   "recognizers": [
//!     {"languages": ["en", "zh-Hans", "zh-Hant", "ja"], "model": "models/rec.onnx", "dictionary": "dicts/ppocrv5.txt"},
//!     {"languages": ["ko"], "model": "models/rec-ko.onnx", "dictionary": "dicts/korean.txt"}
//!   ]
//! }
//! ```
//!
//! A pack folder is the files of the pack and its manifest as
//! `manifest.json`. [`check_dir`] checks the folder against the manifest.
//! [`check_wvpk`] checks a `.wvpk` file with its signature, against a
//! signed index and a root key, by the rules of `weavon-core`.
//!
//! Both checks then apply the OCR rules. Each file has a licence expression
//! of only the identifiers of [`PERMITTED_LICENCES`], the data pack rule of
//! ADR 0004, with no `WITH`: so the PP-OCRv5 weights are Apache-2.0 and the
//! runner is MIT. Each model and the runner have a notice. `ocr.json`, each
//! model and each dictionary are in the manifest. Each model starts as an
//! ONNX model, each dictionary passes [`Dictionary::parse`], and no language
//! has two recognizers.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::str::FromStr as _;
use std::sync::Mutex;

use weavon_ast::json::{JsonKind, JsonValue, parse_value};
use weavon_core::byte_source::ByteSource;
use weavon_core::pack::{
    PERMITTED_LICENCES, PackIndex, PackKind, PackLimits, PackName, PublicKey, RootKeyRing,
    verify_pack,
};
use weavon_core::revision::Sha256Digest;
use weavon_core::shared::Sha256Hasher;

use crate::ctc::Dictionary;
use crate::error::{Failure, Result};
use crate::onnx::{Device, OnnxBackend};

/// The manifest of a pack folder.
pub const MANIFEST: &str = "manifest.json";

/// The file of the pack that names its parts.
pub const CONFIG: &str = "ocr.json";

const MAX_JSON_BYTES: usize = 16 << 20;
const MAX_DICTIONARY_BYTES: usize = 16 << 20;
const JSON_DEPTH: usize = 16;

/// One file of the manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackFile {
    /// The relative path, with `/` between parts.
    pub path: String,
    /// The size, in bytes.
    pub size: u64,
    /// The SHA-256 of the bytes.
    pub sha256: Sha256Digest,
    /// The SPDX licence expression.
    pub licence: String,
    /// The notice that the licence asks for.
    pub notice: String,
}

/// One recognition model and its languages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recognizer {
    /// The model accepts different padding widths without changes to the text.
    pub width_buckets: bool,
    /// The BCP 47 tags of the languages that the model reads.
    pub languages: Vec<String>,
    /// The path of the model in the pack.
    pub model: String,
    /// The path of the dictionary of the model in the pack.
    pub dictionary: String,
}

/// The parts of an OCR pack, from `ocr.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OcrConfig {
    /// The runner accepts the dual-model session protocol.
    pub session: bool,
    /// The path of the ONNX runner in the pack.
    pub runtime: String,
    /// Devices that the pack supports in addition to the CPU, in preference order.
    pub accelerators: Vec<Device>,
    /// The path of the detection model in the pack.
    pub detector: String,
    /// The recognition models.
    pub recognizers: Vec<Recognizer>,
}

/// A pack that passed each check.
#[derive(Debug)]
pub struct CheckedPack {
    /// The pack name.
    pub name: String,
    /// The pack version.
    pub version: String,
    /// The Rust target triple of the pack.
    pub target: String,
    /// The files of the manifest.
    pub files: Vec<PackFile>,
    /// The parts of the pack.
    pub config: OcrConfig,
    root: Option<PathBuf>,
    dictionaries: HashMap<String, Dictionary>,
}

fn refused(message: impl Into<String>) -> Failure {
    Failure::Pack(message.into())
}

trait Contents {
    fn read(&self, file: &PackFile, max: usize) -> Result<Vec<u8>>;
    fn prefix(&self, file: &PackFile, len: usize) -> Result<Vec<u8>>;
}

/// Checks the pack folder `dir`: the manifest, the size and the SHA-256 of
/// each file, and the OCR rules.
///
/// # Errors
///
/// [`Failure::Pack`] for the first check that fails.
pub fn check_dir(dir: &Path) -> Result<CheckedPack> {
    let manifest = read_limited(&dir.join(MANIFEST), MAX_JSON_BYTES)?;
    let manifest =
        std::str::from_utf8(&manifest).map_err(|_| refused(format!("{MANIFEST} is not UTF-8.")))?;
    let tape = parse_value(manifest, JSON_DEPTH)
        .map_err(|error| refused(format!("{MANIFEST} is not valid JSON. {error}")))?;
    let root = tape.root();
    let field = |key: &str| text(root, key, MANIFEST);
    let name = PackName::new(field("name")?)
        .map_err(|error| refused(format!("{MANIFEST}: {error}")))?
        .as_str()
        .to_owned();
    if field("kind")? != PackKind::Executable.as_str() {
        return Err(refused(format!(
            "{MANIFEST}: the kind of the OCR pack must be executable."
        )));
    }
    let version = field("version")?.to_owned();
    let target = field("target")?.to_owned();
    if version.is_empty() || field("key_id")?.is_empty() || target.split('-').count() < 3 {
        return Err(refused(format!(
            "{MANIFEST}: the version, the key_id and the target triple must not be empty."
        )));
    }
    let files = root
        .lookup("files")
        .filter(|files| files.kind() == JsonKind::Array)
        .ok_or_else(|| refused(format!("{MANIFEST} has no files array.")))?
        .items()
        .map(parse_file)
        .collect::<Result<Vec<_>>>()?;
    let mut seen = HashSet::new();
    for file in &files {
        if !seen.insert(file.path.as_str()) {
            return Err(refused(format!(
                "{MANIFEST} names {} two times.",
                file.path
            )));
        }
    }
    let verify = |group: &[PackFile]| group.iter().try_for_each(|file| verify_file(dir, file));
    if files.len() > 1 && files.iter().any(|file| file.size >= 4 << 20) {
        let (left, right) = files.split_at(files.len() / 2);
        std::thread::scope(|scope| {
            let Ok(job) = std::thread::Builder::new().spawn_scoped(scope, || verify(right)) else {
                return verify(&files);
            };
            let first = verify(left);
            let second = job.join().map_err(|_| refused("The pack check stopped."))?;
            first.and(second)
        })?;
    } else {
        verify(&files)?;
    }
    let source = Folder(dir.to_owned());
    let (config, dictionaries) = check_contents(&files, &source)?;
    check_executable(&dir.join(&config.runtime))?;
    Ok(CheckedPack {
        name,
        version,
        target,
        files,
        config,
        root: Some(dir.to_owned()),
        dictionaries,
    })
}

/// Checks the signed pack file `pack` by rule 5 of ADR 0013 against
/// `index`, a signed index that `root_key` signed, then applies the OCR
/// rules.
///
/// # Errors
///
/// [`Failure::Pack`] for the first check that fails.
pub fn check_wvpk(
    pack: &Path,
    root_key: &str,
    index: &Path,
    signature: &Path,
) -> Result<CheckedPack> {
    let root_key = PublicKey::from_hex(root_key)
        .ok_or_else(|| refused("The root key is not 64 hexadecimal digits."))?;
    let limits = PackLimits::default();
    let index_bytes = read_limited(index, MAX_JSON_BYTES)?;
    let signature = read_limited(signature, 1024)?;
    let index = PackIndex::verify_update(
        &RootKeyRing::new(vec![root_key]),
        None,
        &index_bytes,
        &signature,
        &limits,
    )
    .map_err(|error| refused(format!("The index is refused. {error}")))?;
    let file = File::open(pack).map_err(|error| refused(format!("{}: {error}", pack.display())))?;
    let source = FileSource::new(file)?;
    let verified = verify_pack(&source, &index, None, &limits)
        .map_err(|error| refused(format!("The pack is refused. {error}")))?;
    let manifest = verified.manifest();
    if manifest.kind != PackKind::Executable {
        return Err(refused("The kind of the OCR pack must be executable."));
    }
    let entry = index.pack(&manifest.name);
    if entry.is_none_or(|entry| entry.sha256 != verified.pack_sha256()) {
        return Err(refused(format!(
            "The index has no entry for the pack {} with its SHA-256.",
            manifest.name
        )));
    }
    let files: Vec<PackFile> = manifest
        .files
        .iter()
        .map(|file| PackFile {
            path: file.path.clone(),
            size: file.size,
            sha256: file.sha256,
            licence: file.licence.clone(),
            notice: file.notice.clone(),
        })
        .collect();
    let contents = Signed {
        source: &source,
        pack: &verified,
    };
    let (config, dictionaries) = check_contents(&files, &contents)?;
    Ok(CheckedPack {
        name: manifest.name.as_str().to_owned(),
        version: manifest.version.clone(),
        target: manifest.target.clone().unwrap_or_default(),
        files,
        config,
        root: None,
        dictionaries,
    })
}

impl CheckedPack {
    /// Returns the backend for the language `language`, or for the first
    /// recognizer when `language` is `None`.
    ///
    /// # Errors
    ///
    /// [`Failure::Pack`] for a pack file with no folder, a pack for a
    /// different machine, or a language that no recognizer reads.
    pub fn backend(&self, language: Option<&str>) -> Result<OnnxBackend> {
        self.backend_on(language, None)
    }

    /// Selects the requested device or the first accelerator of the pack.
    /// Uses the CPU if the pack or machine lacks the selected accelerator.
    ///
    /// # Errors
    ///
    /// The same pack errors as [`Self::backend`].
    pub fn backend_on(
        &self,
        language: Option<&str>,
        requested: Option<Device>,
    ) -> Result<OnnxBackend> {
        let root = self
            .root
            .as_ref()
            .ok_or_else(|| refused("Install the pack to a folder to run it."))?;
        if !target_matches(&self.target) {
            return Err(refused(format!(
                "The pack is for {}, and this machine is {}-{}.",
                self.target,
                std::env::consts::ARCH,
                std::env::consts::OS
            )));
        }
        let recognizer = match language {
            Some(language) => self
                .config
                .recognizers
                .iter()
                .find(|r| r.languages.iter().any(|l| l == language))
                .ok_or_else(|| refused(format!("The pack reads no language {language}.")))?,
            None => self
                .config
                .recognizers
                .first()
                .ok_or_else(|| refused("The pack has no recognizer."))?,
        };
        let dictionary = self
            .dictionaries
            .get(&recognizer.dictionary)
            .cloned()
            .ok_or_else(|| refused("The pack has no dictionary of its recognizer."))?;
        let mut backend = OnnxBackend::new(
            root.join(&self.config.runtime),
            root.join(&self.config.detector),
            root.join(&recognizer.model),
            dictionary,
        );
        let devices = &self.config.accelerators;
        if cfg!(all(target_os = "macos", target_arch = "aarch64"))
            && let Some(device) = requested.or_else(|| devices.first().copied())
            && devices.contains(&device)
        {
            backend.device = device;
        }
        backend.width_buckets = recognizer.width_buckets;
        if self.config.session {
            backend.start_session()?;
        }
        Ok(backend)
    }
}

fn target_matches(target: &str) -> bool {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        other => other,
    };
    let mut parts = target.split('-');
    parts.next() == Some(std::env::consts::ARCH) && target.contains(os)
}

fn text<'t>(object: JsonValue<'t>, key: &str, place: &str) -> Result<&'t str> {
    object
        .lookup(key)
        .and_then(|value| value.as_str())
        .ok_or_else(|| refused(format!("{place}: the field {key} is not a string.")))
}

fn parse_file(value: JsonValue<'_>) -> Result<PackFile> {
    let place = "A file of the manifest";
    let path = text(value, "path", place)?.to_owned();
    if !is_safe_path(&path) {
        return Err(refused(format!(
            "The manifest path {path:?} is not a safe relative path."
        )));
    }
    let number = |key: &str| match value.lookup(key).map(|v| v.kind()) {
        Some(JsonKind::Number(digits)) => digits.parse::<u64>().ok(),
        _ => None,
    };
    let size = number("size")
        .filter(|_| number("offset").is_some())
        .ok_or_else(|| refused(format!("{place} {path} has no valid offset and size.")))?;
    let sha256 = Sha256Digest::from_str(text(value, "sha256", place)?)
        .map_err(|_| refused(format!("{place} {path} has no valid sha256.")))?;
    Ok(PackFile {
        path,
        size,
        sha256,
        licence: text(value, "licence", place)?.to_owned(),
        notice: text(value, "notice", place)?.to_owned(),
    })
}

fn is_safe_path(path: &str) -> bool {
    !path.is_empty()
        && !path
            .chars()
            .any(|c| c.is_control() || c == '\\' || c == ':')
        && path.split('/').all(|part| {
            !part.is_empty() && part != "." && part != ".." && !part.ends_with(['.', ' '])
        })
}

fn read_limited(path: &Path, max: usize) -> Result<Vec<u8>> {
    let file = File::open(path).map_err(|error| refused(format!("{}: {error}", path.display())))?;
    let mut bytes = Vec::new();
    file.take(max as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| refused(format!("{}: {error}", path.display())))?;
    if bytes.len() > max {
        return Err(refused(format!(
            "{} is larger than {max} bytes.",
            path.display()
        )));
    }
    Ok(bytes)
}

fn verify_file(dir: &Path, file: &PackFile) -> Result<()> {
    let path = dir.join(&file.path);
    let metadata = std::fs::symlink_metadata(&path)
        .map_err(|error| refused(format!("{}: {error}", file.path)))?;
    if !metadata.file_type().is_file() {
        return Err(refused(format!("{} is not a regular file.", file.path)));
    }
    if metadata.len() != file.size {
        return Err(refused(format!(
            "{} has {} bytes, and the manifest gives {}.",
            file.path,
            metadata.len(),
            file.size
        )));
    }
    let digest = File::open(&path)
        .and_then(file_digest)
        .map_err(|error| refused(format!("{}: {error}", file.path)))?;
    if digest != file.sha256 {
        return Err(refused(format!(
            "The SHA-256 of {} differs from the manifest.",
            file.path
        )));
    }
    Ok(())
}

fn file_digest(mut reader: File) -> std::io::Result<Sha256Digest> {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    if reader.metadata()?.len() >= 4 << 20 {
        if let Ok(input) = reader.try_clone()
            && let Ok(output) = std::process::Command::new("/usr/bin/openssl")
                .env_clear()
                .args(["dgst", "-sha256", "-binary"])
                .stdin(input)
                .output()
            && output.status.success()
            && reader.stream_position()? == reader.metadata()?.len()
            && let Ok(bytes) = output.stdout.try_into()
        {
            return Ok(Sha256Digest::from_bytes(bytes));
        }
        reader.rewind()?;
    }
    let mut hasher = Sha256Hasher::new();
    let mut buffer = vec![0u8; 1 << 16];
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    Ok(Sha256Digest::from_bytes(hasher.finish()))
}

fn check_contents(
    files: &[PackFile],
    contents: &dyn Contents,
) -> Result<(OcrConfig, HashMap<String, Dictionary>)> {
    for file in files {
        check_licence(file)?;
    }
    let find = |path: &str| {
        files
            .iter()
            .find(|file| file.path == path)
            .ok_or_else(|| refused(format!("The manifest has no file {path}.")))
    };
    let config_bytes = contents.read(find(CONFIG)?, MAX_JSON_BYTES)?;
    let config = parse_config(&config_bytes)?;
    for part in std::iter::once(&config.runtime)
        .chain(std::iter::once(&config.detector))
        .chain(config.recognizers.iter().map(|r| &r.model))
    {
        if find(part)?.notice.trim().is_empty() {
            return Err(refused(format!("{part} has no notice for its licence.")));
        }
    }
    for model in
        std::iter::once(&config.detector).chain(config.recognizers.iter().map(|r| &r.model))
    {
        let head = contents.prefix(find(model)?, 2)?;
        if !matches!(head.as_slice(), [0x08, version] if (3..=20).contains(version)) {
            return Err(refused(format!(
                "{model} does not start as an ONNX model (field ir_version)."
            )));
        }
    }
    let mut dictionaries = HashMap::new();
    let mut languages = HashSet::new();
    for recognizer in &config.recognizers {
        if recognizer.languages.is_empty() {
            return Err(refused(format!(
                "The recognizer {} has no language.",
                recognizer.model
            )));
        }
        for language in &recognizer.languages {
            if !languages.insert(language.as_str()) {
                return Err(refused(format!(
                    "Two recognizers read the language {language}."
                )));
            }
        }
        if !dictionaries.contains_key(&recognizer.dictionary) {
            let bytes = contents.read(find(&recognizer.dictionary)?, MAX_DICTIONARY_BYTES)?;
            let dictionary = Dictionary::parse(&bytes)
                .map_err(|error| refused(format!("{}: {error}", recognizer.dictionary)))?;
            dictionaries.insert(recognizer.dictionary.clone(), dictionary);
        }
    }
    Ok((config, dictionaries))
}

fn flag(object: JsonValue<'_>, name: &str) -> Result<bool> {
    match object.lookup(name) {
        None => Ok(false),
        Some(value) => value
            .as_bool()
            .ok_or_else(|| refused(format!("{CONFIG}: {name} must be a boolean."))),
    }
}

fn parse_config(bytes: &[u8]) -> Result<OcrConfig> {
    let text_of =
        std::str::from_utf8(bytes).map_err(|_| refused(format!("{CONFIG} is not UTF-8.")))?;
    let tape = parse_value(text_of, JSON_DEPTH)
        .map_err(|error| refused(format!("{CONFIG} is not valid JSON. {error}")))?;
    let root = tape.root();
    let recognizers = root
        .lookup("recognizers")
        .filter(|value| value.kind() == JsonKind::Array && !value.is_empty())
        .ok_or_else(|| refused(format!("{CONFIG} has no recognizers.")))?
        .items()
        .map(|item| {
            let languages = item
                .lookup("languages")
                .filter(|value| value.kind() == JsonKind::Array)
                .ok_or_else(|| refused(format!("{CONFIG}: a recognizer has no languages array.")))?
                .items()
                .map(|language| {
                    language
                        .as_str()
                        .filter(|tag| is_language_tag(tag))
                        .map(str::to_owned)
                        .ok_or_else(|| {
                            refused(format!("{CONFIG}: a language is not a BCP 47 tag."))
                        })
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(Recognizer {
                width_buckets: flag(item, "width_buckets")?,
                languages,
                model: text(item, "model", CONFIG)?.to_owned(),
                dictionary: text(item, "dictionary", CONFIG)?.to_owned(),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let mut accelerators = Vec::new();
    if let Some(list) = root.lookup("accelerators") {
        if list.kind() != JsonKind::Array {
            return Err(refused("The accelerators field must be an array."));
        }
        for value in list.items() {
            let device = value
                .as_str()
                .and_then(|s| s.parse::<Device>().ok())
                .filter(|d| *d != Device::Cpu && !accelerators.contains(d))
                .ok_or_else(|| refused("List each accelerator once. Use metal or coreml."))?;
            accelerators.push(device);
        }
    }
    Ok(OcrConfig {
        session: flag(root, "session")?,
        accelerators,
        runtime: text(root, "runtime", CONFIG)?.to_owned(),
        detector: text(root, "detector", CONFIG)?.to_owned(),
        recognizers,
    })
}

fn is_language_tag(tag: &str) -> bool {
    tag.split('-').all(|part| {
        (1..=8).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_alphanumeric())
    })
}

fn check_licence(file: &PackFile) -> Result<()> {
    let wrong = || {
        refused(format!(
            "{} has the licence {:?}. The OCR pack takes only {}.",
            file.path,
            file.licence,
            PERMITTED_LICENCES.join(", ")
        ))
    };
    let spaced = file.licence.replace('(', " ( ").replace(')', " ) ");
    let mut expect_operand = true;
    let mut depth = 0usize;
    for token in spaced.split_whitespace() {
        expect_operand = match (expect_operand, token) {
            (true, "(") => {
                depth += 1;
                true
            }
            (false, ")") if depth > 0 => {
                depth -= 1;
                false
            }
            (false, "AND" | "OR") => true,
            (true, id) if PERMITTED_LICENCES.contains(&id) => false,
            _ => return Err(wrong()),
        };
    }
    if expect_operand || depth != 0 {
        return Err(wrong());
    }
    Ok(())
}

#[cfg(unix)]
fn check_executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = std::fs::metadata(path)
        .map_err(|error| refused(format!("{}: {error}", path.display())))?
        .permissions()
        .mode();
    if mode & 0o111 == 0 {
        return Err(refused(format!("{} is not executable.", path.display())));
    }
    Ok(())
}

#[cfg(not(unix))]
fn check_executable(_path: &Path) -> Result<()> {
    Ok(())
}

struct Folder(PathBuf);

impl Contents for Folder {
    fn read(&self, file: &PackFile, max: usize) -> Result<Vec<u8>> {
        let bytes = read_limited(&self.0.join(&file.path), max)?;
        if Sha256Digest::of(&bytes) != file.sha256 {
            return Err(refused(format!("{} changed after its check.", file.path)));
        }
        Ok(bytes)
    }

    fn prefix(&self, file: &PackFile, len: usize) -> Result<Vec<u8>> {
        let mut bytes = Vec::with_capacity(len);
        File::open(self.0.join(&file.path))
            .and_then(|f| f.take(len as u64).read_to_end(&mut bytes))
            .map_err(|error| refused(format!("{}: {error}", file.path)))?;
        Ok(bytes)
    }
}

struct Signed<'a> {
    source: &'a FileSource,
    pack: &'a weavon_core::pack::VerifiedPack,
}

impl Contents for Signed<'_> {
    fn read(&self, file: &PackFile, max: usize) -> Result<Vec<u8>> {
        self.pack
            .read_file(self.source, &file.path, max)
            .map_err(|error| refused(format!("{}: {error}", file.path)))
    }

    fn prefix(&self, file: &PackFile, len: usize) -> Result<Vec<u8>> {
        let entry = self
            .pack
            .file_entry(&file.path)
            .ok_or_else(|| refused(format!("The pack has no file {}.", file.path)))?;
        let mut bytes = vec![0u8; len.min(file.size as usize)];
        self.source
            .read_exact_at(entry.offset, &mut bytes)
            .map_err(|error| refused(format!("{}: {error}", file.path)))?;
        Ok(bytes)
    }
}

struct FileSource {
    file: Mutex<File>,
    len: u64,
}

impl FileSource {
    fn new(file: File) -> Result<FileSource> {
        let len = file
            .metadata()
            .map_err(|error| refused(format!("The pack file has no size. {error}")))?
            .len();
        Ok(FileSource {
            file: Mutex::new(file),
            len,
        })
    }
}

impl ByteSource for FileSource {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> std::io::Result<usize> {
        let mut file = self
            .file
            .lock()
            .map_err(|_| std::io::Error::other("The pack file lock is poisoned."))?;
        file.seek(SeekFrom::Start(offset))?;
        file.read(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::{PackFile, check_licence, is_safe_path};
    use weavon_core::revision::Sha256Digest;

    #[test]
    fn a_licence_expression_takes_only_the_data_pack_list() {
        let file = |licence: &str| PackFile {
            path: "models/rec.onnx".to_owned(),
            size: 0,
            sha256: Sha256Digest::of(b""),
            licence: licence.to_owned(),
            notice: String::new(),
        };
        for good in [
            "Apache-2.0",
            "MIT",
            "MIT OR Apache-2.0",
            "(MIT OR Apache-2.0) AND Unicode-3.0",
        ] {
            assert!(check_licence(&file(good)).is_ok(), "{good}");
        }
        for bad in [
            "",
            "GPL-3.0-only",
            "Apache-2.0 WITH LLVM-exception",
            "LicenseRef-PaddleOCR",
            "MIT AND",
            "(MIT",
            "MIT)",
            "mit",
            "OpenRAIL-M",
        ] {
            assert!(check_licence(&file(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_manifest_path_stays_in_the_pack() {
        for good in ["ocr.json", "models/det.onnx", "a/b/c.txt"] {
            assert!(is_safe_path(good), "{good}");
        }
        for bad in [
            "",
            "/etc/passwd",
            "../x",
            "a/../b",
            "a//b",
            "a\\b",
            "C:x",
            "a/.",
            "a/b ",
        ] {
            assert!(!is_safe_path(bad), "{bad:?}");
        }
    }
}
