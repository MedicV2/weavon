//! The trust record of a project file (`weavon trust`).
//!
//! A record holds, for one `weavon.yaml`, the canonical path and the
//! SHA-256 of the raw bytes of the file, the SHA-256 of each local script
//! that the file names, and the SHA-256 of each Lua file in the folder of
//! the file and in the folder of each Lua script. A found project file
//! applies its settings that need trust only when its record holds its path
//! and each hash is equal at the time of the run.
//!
//! Each record is one file in the trust folder of the user.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use weavon::shared::IntoText;

use weavon::ast::SortCold as _;
use weavon::config::{ExtendedConfig, FormatValue, ProjectFile, ScriptKind};
use weavon::shared::sha256_hex;
use weavon::{Host, StartRefusal};

mod path;
mod rule;
mod store;

pub use path::PathStyle;
use path::Root;
pub use store::{Entry, Lookup, Record, RecordState, Store};

const MAX_SCRIPT_BYTES: usize = 64 << 20;

const MAX_LUA_SEARCH_FOLDERS: usize = 4096;

const MAX_LUA_FILES: usize = 1024;

/// A SHA-256 digest in lowercase hexadecimal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sha256(String);

impl Sha256 {
    /// Returns the digest of `bytes`.
    pub fn of(bytes: &[u8]) -> Sha256 {
        Sha256(sha256_hex(bytes))
    }

    fn parse(text: &str) -> Option<Sha256> {
        (text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
            .then(|| Sha256(text.to_owned()))
    }
}

/// The data folders where the converter looks for a script: the user data
/// folder, then each folder of `PANDOC_DATA_DIRS`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DataFolders {
    /// The user data folder.
    pub user: String,
    /// The folders of `PANDOC_DATA_DIRS`.
    pub extra: Vec<String>,
}

struct ReadScript {
    setting: String,
    kind: ScriptKind,
    file: String,
    canonical: String,
    bytes: Vec<u8>,
}

fn read_scripts(
    config: &ExtendedConfig,
    folders: &DataFolders,
    project: &str,
    host: &mut dyn Host,
) -> Result<Vec<ReadScript>, String> {
    let trusted = config.clone().split().1;
    let mut out = Vec::new();
    for script in trusted.local_scripts() {
        let found = crate::filter::locate_script(
            script.kind,
            script.path,
            &folders.user,
            &folders.extra,
            host,
        );
        let file = match found {
            Some(file) => file,
            None if script.kind.searches_path(script.path) => {
                match program_in_project(script.path, project, host) {
                    Some(file) => file,
                    None => continue,
                }
            }
            None if script.kind == ScriptKind::JsonFilter => continue,
            None => return Err(weavon::ast::join_text!(script.path, " does not exist")),
        };
        let bytes = host
            .read_regular_file(&file, Some(MAX_SCRIPT_BYTES))
            .map_err(|error| weavon::ast::join_text!("cannot read ", file, ": ", error))?;
        let canonical = host
            .canonical_path(&file)
            .map_err(|error| weavon::ast::join_text!("cannot read ", file, ": ", error))?
            .as_str()
            .to_owned();
        out.push(ReadScript {
            setting: script.path.to_owned(),
            kind: script.kind,
            file,
            canonical,
            bytes,
        });
    }
    Ok(out)
}

fn program_in_project(name: &str, project: &str, host: &mut dyn Host) -> Option<String> {
    let path_variable = host.environment_variable("PATH").unwrap_or_default();
    let file = weavon::find_on_absolute_path(name, &path_variable, host)?;
    in_project(&file, project, host).then_some(file)
}

/// Returns `true` when `file`, or the file that a link at `file` gives, is
/// in the folder `project`. A `.venv/bin/python` link to the interpreter of
/// the system is in the project.
fn in_project(file: &str, project: &str, host: &mut dyn Host) -> bool {
    let style = PathStyle::HOST;
    let inside = |path: std::io::Result<weavon::ast::Text>| {
        path.is_ok_and(|path| style.is_inside(path.as_str(), project))
    };
    inside(host.canonical_path(style.parent(file).0)) || inside(host.canonical_path(file))
}

fn start_file(
    request: &weavon::ProcessRequest<'_>,
    host: &mut dyn Host,
) -> Result<String, StartRefusal> {
    let program = request.program;
    if program.contains(['/', '\\']) {
        let cwd = host.working_directory().map_err(|error| {
            StartRefusal::Refused(weavon::ast::join_text!(
                "cannot check ",
                program,
                ": ",
                error
            ))
        })?;
        let folder = match request.working_directory {
            Some(folder) => PathStyle::HOST.absolute(folder, cwd.as_str()),
            None => cwd.as_str().to_owned(),
        };
        let file = PathStyle::HOST.absolute(program, &folder);
        let exe = weavon::ast::join_text!(file, ".exe");
        return Ok(
            if cfg!(windows) && !host.file_exists(&file) && host.file_exists(&exe) {
                exe
            } else {
                file
            },
        );
    }
    let path_variable = match request
        .environment
        .iter()
        .rev()
        .find(|(name, _)| name.eq_ignore_ascii_case("PATH"))
    {
        Some((_, value)) => value.as_deref().unwrap_or_default().to_owned(),
        None => host
            .environment_variable("PATH")
            .map(|value| value.as_str().to_owned())
            .unwrap_or_default(),
    };
    weavon::find_on_absolute_path(program, &path_variable, host).ok_or_else(|| {
        StartRefusal::NotFound(weavon::ast::join_text!(
            program,
            " is in no folder of the PATH with an absolute path"
        ))
    })
}

fn read_started_programs(
    config: &ExtendedConfig,
    project: &str,
    host: &mut dyn Host,
) -> Result<Vec<ReadScript>, String> {
    let trusted = config.clone().split().1;
    let mut names: Vec<&str> = trusted
        .local_scripts()
        .iter()
        .filter(|script| script.kind == ScriptKind::JsonFilter)
        .filter_map(|script| crate::filter::interpreter(script.path))
        .collect();
    let writer = match config.base.to.as_deref().map(FormatValue::parse) {
        Some(FormatValue::BuiltIn(writer)) if trusted.pdf_program.is_none() => {
            weavon_pdf::resolve_pdf_plan(Some(writer.as_str()), None).ok()
        }
        _ => None,
    };
    if let Some(plan) = &writer {
        names.push(plan.program());
    }
    if trusted.pdf_fallback_fragment {
        names.extend(weavon_pdf::FRAGMENT_ENGINES);
    }
    let mut out = Vec::new();
    for name in names {
        let Some(file) = program_in_project(name, project, host) else {
            continue;
        };
        let bytes = host
            .read_regular_file(&file, Some(MAX_SCRIPT_BYTES))
            .map_err(|error| weavon::ast::join_text!("cannot read ", file, ": ", error))?;
        let canonical = host
            .canonical_path(&file)
            .map_err(|error| weavon::ast::join_text!("cannot read ", file, ": ", error))?
            .as_str()
            .to_owned();
        out.push(ReadScript {
            setting: name.to_owned(),
            kind: ScriptKind::Program,
            file,
            canonical,
            bytes,
        });
    }
    Ok(out)
}

/// The Lua scripts of a trusted project file and the guard of their code
/// loaders. The converter runs the bytes that the check hashed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustedScripts {
    lua: BTreeMap<String, LuaScript>,
    named: BTreeSet<String>,
    project: String,
    programs: BTreeMap<String, Sha256>,
    guard: LuaGuard,
}

/// A Lua script that the check read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LuaScript {
    /// The file that the converter would find.
    pub file: String,
    /// The bytes that the check hashed.
    pub bytes: Arc<[u8]>,
}

impl TrustedScripts {
    /// Returns the checked script for the path that a setting gives.
    pub fn lua_script(&self, setting: &str) -> Option<&LuaScript> {
        self.lua.get(setting)
    }

    /// Returns `true` when the project file names `setting` as a filter,
    /// a custom script or a PDF engine.
    pub fn names(&self, setting: &str) -> bool {
        self.named.contains(setting)
    }

    /// Returns the guard of the code loaders.
    pub fn guard(&self) -> &LuaGuard {
        &self.guard
    }

    /// Refuses a program in the project folder that `weavon trust` did not
    /// record, and a recorded program that fails the rule or its hash. The
    /// rule runs before the hash, so that the start follows the hash
    /// directly.
    fn check_program(
        &self,
        file: &str,
        contents: Option<&[u8]>,
        host: &mut dyn Host,
    ) -> Result<(), StartRefusal> {
        let canonical = host
            .canonical_path(file)
            .map_err(|error| match error.kind() {
                std::io::ErrorKind::NotFound => StartRefusal::NotFound(error.to_string()),
                _ => StartRefusal::Refused(weavon::ast::join_text!(
                    "cannot check ",
                    file,
                    ": ",
                    error
                )),
            })?;
        let refused = StartRefusal::Refused;
        match self.programs.get(canonical.as_str()) {
            Some(digest) => {
                rule::check(file, host).map_err(|refusal| refused(refusal.to_string()))?;
                let same = match contents {
                    Some(contents) => Sha256::of(contents) == *digest,
                    None => host
                        .read_regular_file(file, Some(MAX_SCRIPT_BYTES))
                        .is_ok_and(|bytes| Sha256::of(&bytes) == *digest),
                };
                if same {
                    Ok(())
                } else {
                    Err(refused(weavon::ast::join_text!(
                        file,
                        " changed after 'weavon trust'. Run 'weavon trust' to trust the new version."
                    )))
                }
            }
            None if in_project(file, &self.project, host) => Err(refused(weavon::ast::join_text!(
                file,
                " is in the folder of a trusted weavon.yaml, and 'weavon trust' did not record it. 'weavon trust' records each filter, interpreter and PDF engine of weavon.yaml."
            ))),
            None => Ok(()),
        }
    }
}

impl weavon::StartGuard for TrustedScripts {
    fn program(
        &self,
        request: &weavon::ProcessRequest<'_>,
    ) -> Result<weavon::ast::Text, StartRefusal> {
        let host = &mut weavon::NativeHost;
        let file = start_file(request, host)?;
        self.check_program(&file, None, host)?;
        Ok(file.into_text())
    }

    fn contents(&self, path: &str, contents: &[u8]) -> Result<(), StartRefusal> {
        let host = &mut weavon::NativeHost;
        let request = weavon::ProcessRequest {
            program: path,
            arguments: &[],
            input: &[],
            working_directory: None,
            environment: &[],
            max_stdout_bytes: None,
            max_stderr_bytes: None,
        };
        let file = start_file(&request, host)?;
        self.check_program(&file, Some(contents), host)
    }
}

/// What the guard tells a code loader.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuardDecision {
    /// The file is outside each guarded folder.
    Outside,
    /// The loader runs these bytes.
    Load(Vec<u8>),
    /// The loader stops with this message.
    Refuse(String),
}

/// The guard of the code loaders of a trusted script. In each guarded
/// folder, a loader runs a Lua file only when the record holds its hash.
/// A JSON filter in Python or another language loads its modules with the
/// loader of that language, which this guard does not see.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LuaGuard {
    roots: Vec<String>,
    files: BTreeMap<String, Sha256>,
    identity: [u8; 32],
}

impl LuaGuard {
    /// Returns the identity of the rule: the digest of the record.
    pub fn identity(&self) -> [u8; 32] {
        self.identity
    }

    /// Returns `true` when the file that the system opens for `path` is in
    /// a guarded folder, by the path that the links of its folder give, or
    /// by the path that its own link gives. A working folder that cannot be
    /// read counts as guarded.
    pub fn guards(&self, path: &str, host: &mut dyn Host) -> bool {
        let style = PathStyle::HOST;
        let Some(opened) = opened_path(path, host) else {
            return true;
        };
        let (folder, name) = style.parent(&opened);
        let in_folder = weavon::ast::match_name! { name,
            "" | "." | ".." => None,
            _ => host
                .canonical_path(folder)
                .ok()
                .map(|folder| format!("{}{}{name}", folder.as_str(), style.separator())),
        };
        let target = host
            .canonical_path(&opened)
            .ok()
            .map(|path| path.as_str().to_owned());
        let paths = [in_folder, target];
        self.roots.iter().any(|root| {
            paths
                .iter()
                .flatten()
                .any(|path| style.is_inside(path, root))
        })
    }

    /// Decides what a code loader does with the Lua file `path`.
    pub fn load(&self, path: &str, host: &mut dyn Host) -> GuardDecision {
        if !self.guards(path, host) {
            return GuardDecision::Outside;
        }
        let Some(opened) = opened_path(path, host) else {
            return GuardDecision::Refuse(weavon::ast::join_text!(
                "cannot check ",
                path,
                ", because the working folder cannot be read"
            ));
        };
        let bytes = match host.read_regular_file(&opened, Some(MAX_SCRIPT_BYTES)) {
            Ok(bytes) => bytes,
            Err(error) => {
                return GuardDecision::Refuse(weavon::ast::join_text!(
                    "cannot open ",
                    path,
                    ": ",
                    error
                ));
            }
        };
        let recorded = host
            .canonical_path(&opened)
            .ok()
            .and_then(|key| self.files.get(key.as_str()));
        match recorded {
            Some(digest) if *digest == Sha256::of(&bytes) => GuardDecision::Load(bytes),
            Some(_) => GuardDecision::Refuse(weavon::ast::join_text!(
                path,
                " changed after 'weavon trust'. Check the change, then run 'weavon trust'."
            )),
            None => GuardDecision::Refuse(weavon::ast::join_text!(
                path,
                " is in the folder of a trusted weavon.yaml, and 'weavon trust' did not record it. Check the file, then run 'weavon trust'."
            )),
        }
    }
}

fn opened_path(path: &str, host: &mut dyn Host) -> Option<String> {
    let cwd = host.working_directory().ok()?;
    Some(PathStyle::HOST.joined(path, cwd.as_str()))
}

/// Returns the path of a project file in a trust record. A link named
/// `weavon.yaml` gets the canonical path of its own folder and its own
/// name, because its relative paths start in that folder. Each other file
/// gets its canonical path.
///
/// # Errors
///
/// A folder that cannot be read gives the error of the system.
pub fn config_identity(path: &str, host: &mut dyn Host) -> std::io::Result<String> {
    let style = PathStyle::HOST;
    if !matches!(
        host.path_kind(path, false),
        Ok(weavon::PathKind::SymbolicLink)
    ) {
        return host
            .canonical_path(path)
            .map(|path| path.as_str().to_owned());
    }
    let absolute = style.absolute(path, host.working_directory()?.as_str());
    let (folder, name) = style.parent(&absolute);
    let folder = host.canonical_path(folder)?;
    let folder = folder
        .as_str()
        .trim_end_matches(|c: char| style.is_separator(c));
    Ok(format!("{folder}{}{name}", style.separator()))
}

/// Why a found project file does not get trust from its record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The trust folder has no record of the file.
    NoRecord,
    /// A file differs from its record, or a script cannot be read. The text
    /// names the file.
    Changed(String),
}

/// Checks a found project file against its trust record. `config` is the
/// result of the parse of `file.bytes`, with the selected profile.
pub fn check(
    file: &ProjectFile,
    config: &ExtendedConfig,
    folders: &DataFolders,
    host: &mut dyn Host,
) -> Result<Arc<TrustedScripts>, Refusal> {
    let style = PathStyle::HOST;
    let store = Store::open(host).map_err(|_| Refusal::NoRecord)?;
    let canonical = config_identity(&file.path, host).map_err(|_| Refusal::NoRecord)?;
    let record = match store.get(&canonical) {
        Lookup::Found(record) => record,
        Lookup::Missing => return Err(Refusal::NoRecord),
        Lookup::Ignored(message) => {
            super::config::warn(&message);
            return Err(Refusal::NoRecord);
        }
    };
    let cwd = host
        .working_directory()
        .map(|cwd| cwd.as_str().to_owned())
        .unwrap_or_default();
    if record.config.sha256 != Sha256::of(&file.bytes) {
        return Err(Refusal::Changed(weavon::ast::join_text!(
            style.shown_on(&file.path, &cwd, host),
            " changed after 'weavon trust'"
        )));
    }
    let project = style.parent(&canonical).0.to_owned();
    let mut named = BTreeSet::new();
    for script in config.clone().split().1.local_scripts() {
        named.insert(script.path.to_owned());
    }
    let scripts = read_scripts(config, folders, &project, host).map_err(Refusal::Changed)?;
    let mut lua = BTreeMap::new();
    let mut roots = vec![
        style.absolute(style.parent(&file.path).0, &cwd),
        style.parent(&canonical).0.to_owned(),
    ];
    for script in scripts {
        let digest = Sha256::of(&script.bytes);
        let entry = record
            .scripts
            .iter()
            .find(|entry| entry.path == script.canonical);
        match entry {
            Some(entry) if entry.sha256 == digest => {}
            Some(_) => {
                return Err(Refusal::Changed(weavon::ast::join_text!(
                    style.shown_on(&script.file, &cwd, host),
                    " changed after 'weavon trust'"
                )));
            }
            None => {
                return Err(Refusal::Changed(weavon::ast::join_text!(
                    style.shown_on(&script.file, &cwd, host),
                    " is not a script that 'weavon trust' recorded"
                )));
            }
        }
        if script.kind.is_lua() {
            roots.push(style.absolute(style.parent(&script.file).0, &cwd));
            roots.push(style.parent(&script.canonical).0.to_owned());
            lua.insert(
                script.setting,
                LuaScript {
                    file: script.file,
                    bytes: script.bytes.into(),
                },
            );
        }
    }
    let identity = weavon::shared::sha256(record.to_text().as_bytes());
    let digests = |entries: Vec<Entry>| {
        let mut by_path = BTreeMap::new();
        for entry in entries {
            by_path.insert(entry.path, entry.sha256);
        }
        by_path
    };
    Ok(Arc::new(TrustedScripts {
        lua,
        named,
        project,
        programs: digests(record.scripts),
        guard: LuaGuard {
            roots,
            files: digests(record.lua),
            identity,
        },
    }))
}

/// What `weavon trust` recorded for one project file.
#[derive(Debug, Clone)]
pub struct Recorded {
    /// The hashes of the project file, its scripts and the Lua files of
    /// the guarded folders.
    pub record: Record,
    /// The file of each script, as the converter finds it.
    pub scripts: Vec<String>,
    /// The settings that need trust and that the file or a profile sets.
    pub keys: Vec<&'static str>,
    /// `true` when the search for Lua files stopped at a limit.
    pub stopped: bool,
}

/// Makes the trust record of a project file: the file, the scripts of the
/// file and of each profile, and the Lua files of the guarded folders. A
/// record with no Lua script has no Lua file. The search does not follow a
/// link to a folder.
///
/// # Errors
///
/// A file that does not parse, or a script that cannot be read, gives an
/// error message.
pub fn record(
    file: &ProjectFile,
    folders: &DataFolders,
    host: &mut dyn Host,
) -> Result<Recorded, String> {
    let style = PathStyle::HOST;
    let config_path = config_identity(&file.path, host)
        .map_err(|error| format!("cannot read {}: {error}", file.path))?;
    let top = file.parse(None, host).map_err(|error| error.to_string())?;
    let mut configs = Vec::with_capacity(top.base.available_profiles.len() + 1);
    for profile in &top.base.available_profiles {
        configs.push(
            file.parse(Some(profile.as_str()), host)
                .map_err(|error| error.to_string())?,
        );
    }
    configs.insert(0, top);
    let mut keys: Vec<&'static str> = Vec::new();
    let mut scripts: Vec<ReadScript> = Vec::new();
    for config in &configs {
        for key in config.clone().split().1.skipped_keys() {
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
        let project = style.parent(&config_path).0;
        let found = read_scripts(config, folders, project, host)?;
        for script in found
            .into_iter()
            .chain(read_started_programs(config, project, host)?)
        {
            if !scripts
                .iter()
                .any(|seen| seen.canonical == script.canonical)
            {
                scripts.push(script);
            }
        }
    }
    for script in scripts.iter().filter(|script| !script.kind.is_lua()) {
        rule::check(&script.file, host).map_err(|refusal| refusal.to_string())?;
    }
    let lua_folders: Vec<String> = scripts
        .iter()
        .filter(|script| script.kind.is_lua())
        .map(|script| style.parent(&script.canonical).0.to_owned())
        .collect();
    let roots = if lua_folders.is_empty() {
        Vec::new()
    } else {
        std::iter::once(style.parent(&config_path).0.to_owned())
            .chain(lua_folders)
            .collect()
    };
    let lua = lua_files(&roots, host);
    let paths = std::iter::once(&config_path)
        .chain(scripts.iter().map(|script| &script.canonical))
        .chain(lua.files.iter().map(|entry| &entry.path));
    for path in paths {
        if path.contains(['\n', '\r']) {
            return Err(format!(
                "cannot record {path:?}, because its path has a line break"
            ));
        }
    }
    Ok(Recorded {
        record: Record {
            config: Entry {
                path: config_path,
                sha256: Sha256::of(&file.bytes),
            },
            scripts: scripts
                .iter()
                .map(|script| Entry {
                    path: script.canonical.clone(),
                    sha256: Sha256::of(&script.bytes),
                })
                .collect(),
            lua: lua.files,
        },
        scripts: scripts.into_iter().map(|script| script.file).collect(),
        keys,
        stopped: lua.stopped,
    })
}

/// Reads the project file `path`, makes its record and writes it to the
/// trust folder.
///
/// # Errors
///
/// A file that cannot be read or parsed, a script that cannot be read, and
/// a trust folder that cannot be written give an error message.
pub fn trust_file(path: &str, host: &mut dyn Host) -> Result<Recorded, String> {
    let file = ProjectFile::read(path, host).map_err(|error| error.to_string())?;
    let folders = DataFolders {
        user: crate::default_user_data_dir(),
        extra: crate::pandoc_data_dirs(),
    };
    let recorded = record(&file, &folders, host)?;
    Store::open(host)?.put(&recorded.record, host)?;
    Ok(recorded)
}

struct LuaFiles {
    files: Vec<Entry>,
    stopped: bool,
}

fn lua_files(roots: &[String], host: &mut dyn Host) -> LuaFiles {
    let style = PathStyle::HOST;
    let mut visited = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    let mut pending: Vec<String> = roots.to_vec();
    let mut stopped = false;
    'search: while let Some(folder) = pending.pop() {
        if !visited.insert(folder.clone()) {
            continue;
        }
        if visited.len() > MAX_LUA_SEARCH_FOLDERS {
            stopped = true;
            break;
        }
        let Ok(mut names) = host.list_directory(&folder) else {
            continue;
        };
        names.sort_cold_by(|a, b| a.as_str().cmp(b.as_str()));
        for name in names.iter().rev() {
            let name = name.as_str();
            if name == ".git" {
                continue;
            }
            let path = format!("{folder}{}{name}", style.separator());
            let Ok(canonical) = host.canonical_path(&path) else {
                continue;
            };
            let canonical = canonical.as_str().to_owned();
            if matches!(
                host.path_kind(&path, false),
                Ok(weavon::PathKind::Directory)
            ) {
                pending.push(canonical);
                continue;
            }
            match host.path_kind(&path, true) {
                Ok(weavon::PathKind::File)
                    if name.ends_with(".lua") && seen.insert(canonical.clone()) =>
                {
                    if out.len() == MAX_LUA_FILES {
                        stopped = true;
                        break 'search;
                    }
                    if let Ok(bytes) = host.read_regular_file(&path, Some(MAX_SCRIPT_BYTES)) {
                        out.push(Entry {
                            path: canonical,
                            sha256: Sha256::of(&bytes),
                        });
                    }
                }
                _ => {}
            }
        }
    }
    out.sort_cold_by(|a, b| a.path.cmp(&b.path));
    LuaFiles {
        files: out,
        stopped,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn digest(byte: char) -> Sha256 {
        Sha256(byte.to_string().repeat(64))
    }

    fn sample() -> Record {
        Record {
            config: Entry {
                path: "/p/weavon.yaml".to_owned(),
                sha256: digest('a'),
            },
            scripts: vec![Entry {
                path: "/p/a b/f.lua".to_owned(),
                sha256: digest('b'),
            }],
            lua: vec![Entry {
                path: "/p/lib/u.lua".to_owned(),
                sha256: digest('c'),
            }],
        }
    }

    #[test]
    fn a_record_reads_back_the_text_that_it_writes() {
        let record = sample();
        let text = record.to_text();
        assert!(text.starts_with("weavon-trust 1\nconfig aaaa"));
        assert_eq!(Record::parse(text.as_bytes()), Some(record));
    }

    #[test]
    fn a_damaged_record_is_no_record() {
        let text = sample().to_text();
        let damaged = [
            String::new(),
            text.replacen("weavon-trust 1", "weavon-trust 2", 1),
            text.replacen("config", "script", 1),
            text.replacen(&"a".repeat(64), &"A".repeat(64), 1),
            text[..text.len() - 1].to_owned(),
            text[..text.len() / 2].to_owned(),
            text.replacen("lua ", "lua", 1),
            format!("{text}script {} /p/late.lua\n", "d".repeat(64)),
        ];
        for text in damaged {
            assert_eq!(Record::parse(text.as_bytes()), None, "{text:?}");
        }
    }

    #[test]
    fn windows_paths_have_one_form_for_each_file() {
        let style = PathStyle::WINDOWS;
        assert_eq!(style.plain(r"\\?\C:\Users\me\p"), r"C:\Users\me\p");
        assert_eq!(style.plain(r"\\?\UNC\server\share\p"), r"\\server\share\p");
        assert_eq!(style.absolute(r"lib\u.lua", r"C:\p"), r"C:\p\lib\u.lua");
        assert_eq!(style.absolute("../q/./u.lua", r"C:\p\sub"), r"C:\p\q\u.lua");
        assert_eq!(style.absolute(r"\x.lua", r"D:\p"), r"D:\x.lua");
        assert_eq!(style.absolute("C:x.lua", r"C:\p"), r"C:\p\x.lua");
        assert_eq!(style.absolute(r"c:lib\..\x.lua", r"C:\p"), r"C:\p\x.lua");
        assert_eq!(style.joined(r"c:lib\x.lua", r"C:\p\"), r"C:\p\lib\x.lua");
        assert!(style.is_inside(&style.absolute(r"C:lib\f.lua", r"C:\p"), r"C:\p"));
        if !cfg!(windows) {
            assert_eq!(style.absolute("D:x.lua", r"C:\p"), r"D:\x.lua");
            assert_eq!(style.joined("D:x.lua", r"C:\p"), "D:x.lua");
        }
        assert!(style.is_inside(r"c:\P\lib\U.lua", r"\\?\C:\p"));
        assert!(style.is_inside(r"C:/p/lib/u.lua", r"C:\p"));
        assert!(style.is_inside(r"\\server\share\p\u.lua", r"\\?\UNC\server\share\p"));
        assert!(!style.is_inside(r"D:\p\u.lua", r"C:\p"));
        assert!(!style.is_inside(r"C:\pq\u.lua", r"C:\p"));
        assert!(!style.is_inside(r"lib\u.lua", r"C:\p"));
    }

    #[test]
    fn posix_paths_keep_letter_case_and_macos_paths_do_not() {
        assert!(!PathStyle::POSIX.is_inside("/P/u.lua", "/p"));
        assert!(PathStyle::MACOS.is_inside("/P/u.lua", "/p"));
        assert!(PathStyle::POSIX.is_inside("/p", "/p"));
        assert!(!PathStyle::POSIX.is_inside("/pq/u.lua", "/p"));
        assert_eq!(
            PathStyle::POSIX.absolute("../x/./u.lua", "/p/sub"),
            "/p/x/u.lua"
        );
        assert_eq!(PathStyle::POSIX.shown("/p/sub/u.lua", "/p"), "sub/u.lua");
        assert_eq!(PathStyle::POSIX.shown("/q/u.lua", "/p"), "/q/u.lua");
        assert_eq!(PathStyle::POSIX.parent("/u.lua"), ("/", "u.lua"));
        assert_eq!(PathStyle::POSIX.parent("u.lua"), (".", "u.lua"));
    }

    struct AliasHost(BTreeMap<String, String>);

    impl Host for AliasHost {
        fn canonical_path(&mut self, path: &str) -> std::io::Result<weavon::ast::Text> {
            self.0
                .get(path)
                .map(|target| target.as_str().into())
                .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))
        }
    }

    #[test]
    fn shown_on_resolves_folder_aliases_without_following_a_final_link() {
        let mut host = AliasHost(BTreeMap::from([
            (
                "/var/folders/p/bin".to_owned(),
                "/private/var/folders/p/bin".to_owned(),
            ),
            (
                "/var/folders/p/bin/python".to_owned(),
                "/usr/bin/python3".to_owned(),
            ),
            (
                r"C:\Users\RUNNER~1\p".to_owned(),
                r"\\?\C:\Users\runneradmin\p".to_owned(),
            ),
        ]));
        assert_eq!(
            PathStyle::MACOS.shown_on(
                "/var/folders/p/bin/python",
                "/private/var/folders/p",
                &mut host
            ),
            "bin/python"
        );
        assert_eq!(
            PathStyle::WINDOWS.shown_on(
                r"\\?\C:\Users\runneradmin\p\weavon.yaml",
                r"C:\Users\RUNNER~1\p",
                &mut host
            ),
            "weavon.yaml"
        );
        assert_eq!(
            PathStyle::MACOS.shown_on("/opt/tools/python", "/private/var/folders/p", &mut host),
            "/opt/tools/python"
        );
    }

    #[cfg(unix)]
    struct Order(Vec<&'static str>);

    #[cfg(unix)]
    impl Host for Order {
        fn read_regular_file(
            &mut self,
            path: &str,
            max: Option<usize>,
        ) -> std::io::Result<Vec<u8>> {
            self.0.push("hash");
            weavon::NativeHost.read_regular_file(path, max)
        }

        fn entry_access(&mut self, paths: &[&str]) -> std::io::Result<Vec<weavon::EntryAccess>> {
            self.0.push("rule");
            weavon::NativeHost.entry_access(paths)
        }

        fn accounts(&mut self) -> std::io::Result<weavon::Accounts> {
            self.0.push("rule");
            weavon::NativeHost.accounts()
        }

        fn working_directory(&mut self) -> std::io::Result<weavon::ast::Text> {
            weavon::NativeHost.working_directory()
        }

        fn canonical_path(&mut self, path: &str) -> std::io::Result<weavon::ast::Text> {
            weavon::NativeHost.canonical_path(path)
        }

        fn read_link(&mut self, path: &str) -> std::io::Result<weavon::ast::Text> {
            weavon::NativeHost.read_link(path)
        }

        fn path_kind(&mut self, path: &str, follow: bool) -> std::io::Result<weavon::PathKind> {
            weavon::NativeHost.path_kind(path, follow)
        }
    }

    #[cfg(unix)]
    fn recorded_program(name: &str) -> (std::path::PathBuf, String, TrustedScripts) {
        let folder = std::env::temp_dir().join(format!("weavon-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("the folder is made");
        let file = folder.join("prog");
        std::fs::write(&file, b"x").expect("the program is written");
        let file = file.to_str().expect("the path is text").to_owned();
        let canonical = weavon::NativeHost
            .canonical_path(&file)
            .expect("the path is canonical");
        let trusted = TrustedScripts {
            lua: BTreeMap::new(),
            named: BTreeSet::new(),
            project: folder.to_str().expect("the path is text").to_owned(),
            programs: BTreeMap::from([(canonical.as_str().to_owned(), Sha256::of(b"x"))]),
            guard: LuaGuard {
                roots: Vec::new(),
                files: BTreeMap::new(),
                identity: [0; 32],
            },
        };
        (folder, file, trusted)
    }

    #[cfg(unix)]
    #[test]
    fn the_rule_check_of_a_program_comes_before_its_hash() {
        let (folder, file, trusted) = recorded_program("order");
        let mut host = Order(Vec::new());
        let result = trusted.check_program(&file, None, &mut host);
        std::fs::remove_dir_all(&folder).expect("the folder is removed");
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(host.0.last(), Some(&"hash"), "{:?}", host.0);
    }

    #[cfg(unix)]
    #[test]
    fn the_guard_checks_the_bytes_that_the_caller_runs_and_not_the_file() {
        use weavon::StartGuard as _;
        let (folder, file, trusted) = recorded_program("contents");
        let same = trusted.contents(&file, b"x");
        let changed = trusted.contents(&file, b"y");
        std::fs::remove_dir_all(&folder).expect("the folder is removed");
        assert_eq!(same, Ok(()));
        assert!(
            matches!(&changed, Err(StartRefusal::Refused(message)) if message.contains("changed after 'weavon trust'")),
            "{changed:?}"
        );
    }
}
