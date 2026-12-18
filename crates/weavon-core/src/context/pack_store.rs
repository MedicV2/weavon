#![expect(
    clippy::disallowed_methods,
    reason = "`FsPackStore` is the native file system adapter of the pack store and writes, renames and deletes the files of its folder"
)]

use std::collections::hash_map::RandomState;
use std::fs::{self, File};
use std::hash::{BuildHasher, Hasher};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::file_source::FileByteSource;
use crate::byte_source::ByteSource;
use crate::pack::{
    PackError, PackIndex, PackLimits, PackName, PackStore, RootKeyRing, SIGNATURE_LEN, StagedPack,
};

const KEPT_INDEX: &str = "index.signed";
const KEPT_INDEX_TMP: &str = "index.signed.tmp";
const LOCK_FILE: &str = "index.lock";

/// A pack folder on the native file system, by rules 12 and 13 of
/// `docs/adr/0013-pack-signatures.md`.
///
/// The store keeps the pack `NAME` in the file `NAME.wvpk`. It writes each
/// download to a new file `NAME.wvpk.PID.COUNT.RANDOM.tmp` that no other
/// install names, and renames that file in one atomic step. It refuses a
/// folder that is a symbolic link. On Unix it opens, renames and deletes
/// files through a handle of the folder, and syncs the folder after a rename.
///
/// [`FsPackStore::accept_index`] keeps the last accepted index by rule 9,
/// in the file `index.signed`. The file holds the bytes of
/// `index.json.sig`, then the bytes of `index.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsPackStore {
    dir: PathBuf,
}

impl FsPackStore {
    /// Returns the store of the folder `dir`. The first download makes the
    /// folder when it does not exist.
    pub fn new(dir: impl Into<PathBuf>) -> FsPackStore {
        FsPackStore {
            dir: dir.into().components().collect(),
        }
    }

    /// Returns the path of the installed pack `name`.
    pub fn pack_path(&self, name: &PackName) -> PathBuf {
        self.dir.join(installed_name(name))
    }

    /// Checks `index` and `signature`, the bytes of `index.json` and
    /// `index.json.sig`, by [`PackIndex::verify_update`] with the `sequence`
    /// of the last index that the store accepted. Then the store keeps them
    /// as the last accepted index, in one atomic rename. A second call with
    /// the same bytes writes nothing.
    ///
    /// An exclusive lock of the operating system holds from the read of the
    /// kept index to the rename. So of two calls at the same time, the second
    /// one checks against the index of the first one. On Unix the store locks
    /// the folder. On Windows, and on a file system that cannot lock a
    /// folder, such as NFS, it locks the file `index.lock` in the folder and
    /// keeps that file.
    ///
    /// # Errors
    ///
    /// [`PackError::InvalidIndex`] when the kept index does not pass the
    /// check with `roots`, or when `index` has the `sequence` of the kept
    /// index and different bytes. The error of [`PackIndex::verify_update`],
    /// or [`PackError::Io`] for an error of the file system.
    pub fn accept_index(
        &self,
        roots: &RootKeyRing,
        index: &[u8],
        signature: &[u8],
        limits: &PackLimits,
    ) -> Result<PackIndex, PackError> {
        fs::create_dir_all(&self.dir)?;
        let folder = Folder::open(&self.dir)?;
        let _lock = folder.lock()?;
        let kept = read_kept_index(&folder, limits)?;
        let accepted = self.check_against_kept(kept.as_deref(), roots, index, signature, limits)?;
        let signed = [signature, index].concat();
        if kept.as_deref() != Some(signed.as_slice()) {
            folder.remove(KEPT_INDEX_TMP)?;
            let mut file = folder.create(KEPT_INDEX_TMP)?;
            let written = file.write_all(&signed).and_then(|()| file.sync_all());
            drop(file);
            written
                .and_then(|()| folder.rename(KEPT_INDEX_TMP, KEPT_INDEX))
                .inspect_err(|_| {
                    let _ = folder.remove(KEPT_INDEX_TMP);
                })?;
        }
        Ok(accepted)
    }

    /// Checks `index` and `signature` as [`FsPackStore::accept_index`] does,
    /// and keeps nothing. The call takes no lock and makes, writes, or
    /// deletes no file or folder. A missing folder has no kept index.
    ///
    /// # Errors
    ///
    /// The errors of [`FsPackStore::accept_index`].
    pub fn check_index(
        &self,
        roots: &RootKeyRing,
        index: &[u8],
        signature: &[u8],
        limits: &PackLimits,
    ) -> Result<PackIndex, PackError> {
        let kept = match self.folder()? {
            Some(folder) => read_kept_index(&folder, limits)?,
            None => None,
        };
        self.check_against_kept(kept.as_deref(), roots, index, signature, limits)
    }

    fn check_against_kept(
        &self,
        kept: Option<&[u8]>,
        roots: &RootKeyRing,
        index: &[u8],
        signature: &[u8],
        limits: &PackLimits,
    ) -> Result<PackIndex, PackError> {
        let previous = match kept {
            Some(kept) => {
                let (kept_signature, kept_index) = kept.split_at(SIGNATURE_LEN.min(kept.len()));
                let checked =
                    PackIndex::verify_update(roots, None, kept_index, kept_signature, limits)
                        .map_err(|error| {
                            PackError::InvalidIndex(format!(
                                "The kept index {} does not pass the check. {error} Delete it to trust a different root key.",
                                self.dir.join(KEPT_INDEX).display()
                            ))
                        })?;
                Some((checked.sequence, kept_index))
            }
            None => None,
        };
        let accepted = PackIndex::verify_update(
            roots,
            previous.map(|(sequence, _)| sequence),
            index,
            signature,
            limits,
        )?;
        if let Some((sequence, kept_index)) = previous
            && sequence == accepted.sequence
            && kept_index != index
        {
            return Err(PackError::InvalidIndex(format!(
                "It has the sequence {sequence} of the kept index {}, and different bytes.",
                self.dir.join(KEPT_INDEX).display()
            )));
        }
        Ok(accepted)
    }

    fn folder(&self) -> io::Result<Option<Folder>> {
        match Folder::open(&self.dir) {
            Ok(folder) => Ok(Some(folder)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }
}

fn read_kept_index(folder: &Folder, limits: &PackLimits) -> io::Result<Option<Vec<u8>>> {
    let file = match folder.open_regular(KEPT_INDEX) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let limit = limits
        .max_index_bytes
        .saturating_add(SIGNATURE_LEN as u64 + 1);
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}

fn installed_name(name: &PackName) -> String {
    concat2(name.as_str(), ".wvpk")
}

fn concat2(a: &str, b: &str) -> String {
    let mut text = String::with_capacity(a.len() + b.len());
    text.push_str(a);
    text.push_str(b);
    text
}

fn unique_tmp_name(name: &PackName) -> String {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    let mut random = RandomState::new().build_hasher();
    random.write_u64(count);
    format!(
        "{name}.wvpk.{}.{count}.{:016x}.tmp",
        std::process::id(),
        random.finish()
    )
}

impl PackStore for FsPackStore {
    fn open_installed(&self, name: &PackName) -> io::Result<Option<Box<dyn ByteSource>>> {
        let Some(folder) = self.folder()? else {
            return Ok(None);
        };
        match folder.open_regular(&installed_name(name)) {
            Ok(file) => Ok(Some(Box::new(FileByteSource::from_file(file)?))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn remove_stale_tmp(&self, name: &PackName) -> io::Result<()> {
        let Some(folder) = self.folder()? else {
            return Ok(());
        };
        let prefix = concat2(name.as_str(), ".wvpk.");
        for entry in fs::read_dir(&self.dir)? {
            if let Some(file_name) = entry?.file_name().to_str()
                && file_name.starts_with(&prefix)
                && file_name.ends_with(".tmp")
            {
                folder.remove(file_name)?;
            }
        }
        Ok(())
    }

    fn write_tmp(&self, name: &PackName, download: &mut dyn Read) -> io::Result<StagedPack> {
        fs::create_dir_all(&self.dir)?;
        let folder = Folder::open(&self.dir)?;
        let tmp_name = unique_tmp_name(name);
        let mut file = folder.create(&tmp_name)?;
        let written = io::copy(download, &mut file)
            .and_then(|_| file.sync_all())
            .and_then(|()| FileByteSource::from_file(file));
        match written {
            Ok(source) => Ok(StagedPack::new(tmp_name, Box::new(source))),
            Err(error) => {
                let _ = folder.remove(&tmp_name);
                Err(error)
            }
        }
    }

    fn commit_tmp(&self, name: &PackName, staged: StagedPack) -> io::Result<()> {
        let tmp_name = staged.into_tmp_name();
        Folder::open(&self.dir)?.rename(&tmp_name, &installed_name(name))
    }

    fn remove_tmp(&self, staged: StagedPack) -> io::Result<()> {
        let tmp_name = staged.into_tmp_name();
        match self.folder()? {
            Some(folder) => folder.remove(&tmp_name),
            None => Ok(()),
        }
    }
}

#[cfg(unix)]
struct Folder(File);

#[cfg(unix)]
impl Folder {
    fn open(dir: &Path) -> io::Result<Folder> {
        use nix::fcntl::{OFlag, open};
        use nix::sys::stat::Mode;
        let flags = OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
        Ok(Folder(File::from(open(dir, flags, Mode::empty())?)))
    }

    fn create(&self, file_name: &str) -> io::Result<File> {
        use nix::fcntl::{OFlag, openat};
        use nix::sys::stat::Mode;
        let flags =
            OFlag::O_RDWR | OFlag::O_CREAT | OFlag::O_EXCL | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
        let fd = openat(&self.0, file_name, flags, Mode::from_bits_truncate(0o666))?;
        Ok(File::from(fd))
    }

    fn open_regular(&self, file_name: &str) -> io::Result<File> {
        use nix::fcntl::{OFlag, openat};
        use nix::sys::stat::Mode;
        let flags = OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC;
        let file = File::from(openat(&self.0, file_name, flags, Mode::empty())?);
        if !file.metadata()?.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                weavon_ast::join_text!(file_name, ": not a regular file"),
            ));
        }
        Ok(file)
    }

    fn remove(&self, file_name: &str) -> io::Result<()> {
        use nix::errno::Errno;
        use nix::unistd::{UnlinkatFlags, unlinkat};
        match unlinkat(&self.0, file_name, UnlinkatFlags::NoRemoveDir) {
            Ok(()) | Err(Errno::ENOENT) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        nix::fcntl::renameat(&self.0, from, &self.0, to)?;
        self.0.sync_all()
    }

    fn lock(&self) -> io::Result<nix::fcntl::Flock<File>> {
        use nix::errno::Errno;
        match lock_exclusive(self.0.try_clone()?) {
            Err(Errno::EBADF | Errno::ENOTSUP | Errno::ENOLCK) => self.lock_file(),
            locked => Ok(locked?),
        }
    }

    fn lock_file(&self) -> io::Result<nix::fcntl::Flock<File>> {
        use nix::fcntl::{OFlag, openat};
        use nix::sys::stat::Mode;
        let flags = OFlag::O_RDWR | OFlag::O_CREAT | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
        let fd = openat(&self.0, LOCK_FILE, flags, Mode::from_bits_truncate(0o666))?;
        let file = File::from(fd);
        if !file.metadata()?.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                weavon_ast::join_text!(LOCK_FILE, ": not a regular file"),
            ));
        }
        Ok(lock_exclusive(file)?)
    }
}

#[cfg(unix)]
fn lock_exclusive(mut file: File) -> nix::Result<nix::fcntl::Flock<File>> {
    use nix::fcntl::{Flock, FlockArg};
    loop {
        match Flock::lock(file, FlockArg::LockExclusive) {
            Err((returned, nix::errno::Errno::EINTR)) => file = returned,
            locked => return locked.map_err(|(_, errno)| errno),
        }
    }
}

#[cfg(windows)]
struct Folder(PathBuf);

#[cfg(windows)]
impl Folder {
    fn open(dir: &Path) -> io::Result<Folder> {
        let meta = fs::symlink_metadata(dir)?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                weavon_ast::join_text!(
                    dir.display(),
                    ": the pack folder is a symbolic link or not a folder"
                ),
            ));
        }
        Ok(Folder(dir.to_path_buf()))
    }

    fn create(&self, file_name: &str) -> io::Result<File> {
        fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(self.0.join(file_name))
    }

    fn open_regular(&self, file_name: &str) -> io::Result<File> {
        super::open_regular_nofollow(&self.0.join(file_name))
    }

    fn remove(&self, file_name: &str) -> io::Result<()> {
        match fs::remove_file(self.0.join(file_name)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        fs::rename(self.0.join(from), self.0.join(to))
    }

    fn lock(&self) -> io::Result<File> {
        use std::os::windows::fs::OpenOptionsExt;
        use std::time::{Duration, Instant};
        const LONGEST_WAIT: Duration = Duration::from_secs(10);
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        let path = self.0.join(LOCK_FILE);
        let deadline = Instant::now() + LONGEST_WAIT;
        let mut pause = Duration::from_millis(1);
        loop {
            let error = match fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .share_mode(0)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(&path)
            {
                Ok(file) if is_lock_file(&file.metadata()?) => return Ok(file),
                Ok(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        weavon_ast::join_text!(LOCK_FILE, ": not a regular file"),
                    ));
                }
                Err(error) => error,
            };
            if !may_retry(&error, &path) || Instant::now() >= deadline {
                return Err(error);
            }
            std::thread::sleep(pause);
            pause = (pause * 2).min(Duration::from_millis(16));
        }
    }
}

#[cfg(windows)]
fn may_retry(error: &io::Error, lock_file: &Path) -> bool {
    const ERROR_ACCESS_DENIED: i32 = 5;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    const ERROR_LOCK_VIOLATION: i32 = 33;
    match error.raw_os_error() {
        Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION) => true,
        // CreateFileW fails with ERROR_ACCESS_DENIED while a delete of the file is pending.
        // https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-deletefilew
        Some(ERROR_ACCESS_DENIED) => match fs::symlink_metadata(lock_file) {
            Ok(meta) => is_lock_file(&meta) && !meta.permissions().readonly(),
            Err(stat) => stat.kind() != io::ErrorKind::NotFound,
        },
        _ => false,
    }
}

#[cfg(windows)]
fn is_lock_file(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
    meta.is_file() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
}

#[cfg(test)]
mod tests {
    use std::io::{self, Read};
    use std::path::{Path, PathBuf};
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::sync::{Arc, Barrier};
    use std::time::Duration;

    use super::FsPackStore;
    use crate::byte_source::SliceSource;
    use crate::context::FileByteSource;
    #[cfg(unix)]
    use crate::pack::PackStore;
    use crate::pack::test_support::{data_pack, index_json, name, root_key, roots, verified_index};
    use crate::pack::{
        InstallOutcome, PackError, PackIndex, PackLimits, install_pack, verify_pack,
    };

    const WAIT: Duration = Duration::from_secs(20);
    #[cfg(unix)]
    const INDEX_FILES: &[&str] = &["index.signed"];
    #[cfg(windows)]
    const INDEX_FILES: &[&str] = &["index.lock", "index.signed"];

    fn file_names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn temp_dir(test: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("weavon-pack-store-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[derive(Clone)]
    struct SignedIndex {
        index: Vec<u8>,
        signature: [u8; 64],
    }

    impl SignedIndex {
        fn new(sequence: u64, packs: &[(&str, &[u8])]) -> SignedIndex {
            let index = index_json(sequence, packs).to_string().into_bytes();
            let signature = PackIndex::sign(&index, &root_key()).to_bytes();
            SignedIndex { index, signature }
        }

        fn kept_bytes(&self) -> Vec<u8> {
            [&self.signature[..], &self.index].concat()
        }

        fn accept(&self, store: &FsPackStore) -> Result<u64, PackError> {
            store
                .accept_index(
                    &roots(),
                    &self.index,
                    &self.signature,
                    &PackLimits::default(),
                )
                .map(|index| index.sequence)
        }
    }

    #[test]
    fn a_store_keeps_the_last_accepted_index_and_refuses_an_older_one() {
        let dir = temp_dir("index");
        let store = FsPackStore::new(&dir);
        let (one, two, three) = (
            SignedIndex::new(1, &[]),
            SignedIndex::new(2, &[]),
            SignedIndex::new(3, &[]),
        );
        let kept = || std::fs::read(dir.join("index.signed")).unwrap();

        assert_eq!(two.accept(&store).unwrap(), 2);
        assert_eq!(kept(), two.kept_bytes());
        let error = one.accept(&store).unwrap_err();
        assert!(
            matches!(
                error,
                PackError::RollbackDetected {
                    previous: 2,
                    received: 1
                }
            ),
            "{error:?}"
        );
        assert_eq!(kept(), two.kept_bytes());
        assert_eq!(two.accept(&store).unwrap(), 2);

        std::fs::write(dir.join("index.signed.tmp"), b"stale").unwrap();
        assert_eq!(three.accept(&store).unwrap(), 3);
        assert_eq!(kept(), three.kept_bytes());
        assert_eq!(file_names(&dir), INDEX_FILES);

        let mut tampered = three.kept_bytes();
        *tampered.last_mut().unwrap() ^= 1;
        std::fs::write(dir.join("index.signed"), &tampered).unwrap();
        let error = three.accept(&store).unwrap_err();
        assert!(matches!(error, PackError::InvalidIndex(_)), "{error:?}");
        assert_eq!(kept(), tampered);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_store_refuses_a_different_index_with_the_sequence_of_the_kept_index() {
        let dir = temp_dir("equivocation");
        let store = FsPackStore::new(&dir);
        let pack = data_pack("fonts", &[("a.txt", b"alpha")]);
        let first = SignedIndex::new(2, &[]);
        let other = SignedIndex::new(2, &[("fonts", &pack)]);

        assert_eq!(first.accept(&store).unwrap(), 2);
        let error = other.accept(&store).unwrap_err();
        assert!(matches!(error, PackError::InvalidIndex(_)), "{error:?}");
        assert_eq!(
            std::fs::read(dir.join("index.signed")).unwrap(),
            first.kept_bytes()
        );
        assert_eq!(first.accept(&store).unwrap(), 2);
        assert_eq!(file_names(&dir), INDEX_FILES);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_check_refuses_what_an_accept_refuses_and_keeps_nothing() {
        let dir = temp_dir("check");
        let store = FsPackStore::new(&dir);
        let pack = data_pack("fonts", &[("a.txt", b"alpha")]);
        let (one, two, three) = (
            SignedIndex::new(1, &[]),
            SignedIndex::new(2, &[]),
            SignedIndex::new(3, &[]),
        );
        let other_two = SignedIndex::new(2, &[("fonts", &pack)]);
        let check = |signed: &SignedIndex| {
            store
                .check_index(
                    &roots(),
                    &signed.index,
                    &signed.signature,
                    &PackLimits::default(),
                )
                .map(|index| index.sequence)
        };

        assert_eq!(check(&two).unwrap(), 2);
        assert!(!dir.exists());
        assert_eq!(two.accept(&store).unwrap(), 2);
        let error = check(&one).unwrap_err();
        assert!(
            matches!(
                error,
                PackError::RollbackDetected {
                    previous: 2,
                    received: 1
                }
            ),
            "{error:?}"
        );
        let error = check(&other_two).unwrap_err();
        assert!(matches!(error, PackError::InvalidIndex(_)), "{error:?}");
        assert_eq!(check(&two).unwrap(), 2);
        assert_eq!(check(&three).unwrap(), 3);
        assert_eq!(
            std::fs::read(dir.join("index.signed")).unwrap(),
            two.kept_bytes()
        );
        assert_eq!(file_names(&dir), INDEX_FILES);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn at_once<T: Send + 'static>(
        threads: usize,
        work: impl Fn(usize) -> T + Send + Sync + 'static,
    ) -> Vec<T> {
        let start = Arc::new(Barrier::new(threads));
        let work = Arc::new(work);
        let handles: Vec<_> = (0..threads)
            .map(|thread| {
                let (start, work) = (Arc::clone(&start), Arc::clone(&work));
                std::thread::spawn(move || {
                    start.wait();
                    work(thread)
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect()
    }

    #[test]
    fn concurrent_accepts_never_replace_a_later_index_with_an_earlier_one() {
        let dir = temp_dir("index-race");
        let store = FsPackStore::new(&dir);
        let (two, three) = (SignedIndex::new(2, &[]), SignedIndex::new(3, &[]));
        let results = at_once(4, {
            let (store, two, three) = (store.clone(), two.clone(), three.clone());
            move |thread| {
                let mut results = Vec::new();
                for _ in 0..4 {
                    if thread % 2 == 0 {
                        results.push((3, three.accept(&store)));
                    }
                    results.push((2, two.accept(&store)));
                }
                (thread, results)
            }
        });
        for (thread, results) in results {
            let mut kept_three = false;
            for (sequence, result) in results {
                match (sequence, result) {
                    (3, Ok(3)) => kept_three = true,
                    (2, Ok(2)) if !kept_three => {}
                    (
                        2,
                        Err(PackError::RollbackDetected {
                            previous: 3,
                            received: 2,
                        }),
                    ) => {}
                    other => panic!("thread {thread}, after 3 {kept_three}: {other:?}"),
                }
            }
        }
        assert_eq!(
            std::fs::read(dir.join("index.signed")).unwrap(),
            three.kept_bytes()
        );
        assert_eq!(file_names(&dir), INDEX_FILES);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn concurrent_accepts_of_one_index_all_succeed() {
        let dir = temp_dir("index-same");
        let store = FsPackStore::new(&dir);
        let two = SignedIndex::new(2, &[]);
        let results = at_once(4, {
            let (store, two) = (store.clone(), two.clone());
            move |_| two.accept(&store)
        });
        for result in results {
            assert_eq!(result.unwrap(), 2);
        }
        assert_eq!(
            std::fs::read(dir.join("index.signed")).unwrap(),
            two.kept_bytes()
        );
        assert_eq!(file_names(&dir), INDEX_FILES);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn the_lock_file_excludes_a_second_lock_stays_after_release_and_must_be_regular() {
        use nix::errno::Errno;
        use nix::fcntl::{Flock, FlockArg};
        let dir = temp_dir("lock-file");
        std::fs::create_dir_all(&dir).unwrap();
        let folder = super::Folder::open(&dir).unwrap();
        let lock_file = dir.join("index.lock");
        let try_lock = || {
            let file = std::fs::File::open(&lock_file).unwrap();
            Flock::lock(file, FlockArg::LockExclusiveNonblock)
                .map(drop)
                .map_err(|(_, errno)| errno)
        };

        let lock = folder.lock_file().unwrap();
        assert_eq!(try_lock(), Err(Errno::EWOULDBLOCK));
        drop(lock);
        assert_eq!(try_lock(), Ok(()));
        assert_eq!(file_names(&dir), ["index.lock"]);

        std::fs::remove_file(&lock_file).unwrap();
        std::os::unix::fs::symlink(dir.join("target"), &lock_file).unwrap();
        assert!(folder.lock_file().is_err());
        std::fs::remove_file(&lock_file).unwrap();
        nix::unistd::mkfifo(&lock_file, nix::sys::stat::Mode::S_IRWXU).unwrap();
        let error = folder.lock_file().unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{error}");
        assert_eq!(file_names(&dir), ["index.lock"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_store_refuses_a_folder_at_its_lock_file_at_once() {
        let dir = temp_dir("lock-folder");
        std::fs::create_dir_all(dir.join("index.lock")).unwrap();
        let error = SignedIndex::new(1, &[])
            .accept(&FsPackStore::new(&dir))
            .unwrap_err();
        assert!(matches!(error, PackError::Io(_)), "{error:?}");
        assert_eq!(file_names(&dir), ["index.lock"]);
        let writable = dir.join("writable");
        let read_only = dir.join("read-only");
        std::fs::write(&writable, b"").unwrap();
        std::fs::write(&read_only, b"").unwrap();
        let writable_permissions = std::fs::metadata(&writable).unwrap().permissions();
        let mut permissions = writable_permissions.clone();
        permissions.set_readonly(true);
        std::fs::set_permissions(&read_only, permissions).unwrap();
        let access_denied = io::Error::from_raw_os_error(5);
        assert!(super::may_retry(&access_denied, &writable));
        assert!(!super::may_retry(&access_denied, &dir.join("index.lock")));
        assert!(!super::may_retry(&access_denied, &dir.join("missing")));
        assert!(!super::may_retry(&access_denied, &read_only));
        std::fs::set_permissions(&read_only, writable_permissions).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_install_writes_the_pack_and_a_second_install_does_nothing() {
        let dir = temp_dir("repeat");
        let store = FsPackStore::new(dir.join("packs"));
        let pack = data_pack("fonts", &[("a.txt", b"alpha")]);
        let index = verified_index(&index_json(1, &[("fonts", &pack)]));
        let limits = PackLimits::default();

        let first = install_pack(
            &store,
            &index,
            &name("fonts"),
            &mut pack.as_slice(),
            &limits,
        )
        .unwrap();
        assert!(matches!(first, InstallOutcome::Installed(_)));
        assert_eq!(
            std::fs::read(store.pack_path(&name("fonts"))).unwrap(),
            pack
        );

        std::fs::write(dir.join("packs/fonts.wvpk.tmp"), b"stale").unwrap();
        let second = install_pack(
            &store,
            &index,
            &name("fonts"),
            &mut &b"never read"[..],
            &limits,
        )
        .unwrap();
        assert!(matches!(second, InstallOutcome::AlreadyInstalled(_)));
        assert_eq!(second.pack(), first.pack());
        assert!(!dir.join("packs/fonts.wvpk.tmp").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_install_replaces_a_corrupt_tmp_file_from_an_earlier_run() {
        let dir = temp_dir("crash");
        let store = FsPackStore::new(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("fonts.wvpk.tmp"), b"WVPK half a download").unwrap();
        let pack = data_pack("fonts", &[("a.txt", b"alpha")]);
        let index = verified_index(&index_json(1, &[("fonts", &pack)]));

        let outcome = install_pack(
            &store,
            &index,
            &name("fonts"),
            &mut pack.as_slice(),
            &PackLimits::default(),
        )
        .unwrap();
        assert!(matches!(outcome, InstallOutcome::Installed(_)));
        assert_eq!(std::fs::read(dir.join("fonts.wvpk")).unwrap(), pack);
        assert!(!dir.join("fonts.wvpk.tmp").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_tampered_download_leaves_the_installed_pack_and_no_tmp_file() {
        let dir = temp_dir("tampered");
        let store = FsPackStore::new(&dir);
        let old = data_pack("fonts", &[("a.txt", b"alpha")]);
        let old_index = verified_index(&index_json(1, &[("fonts", &old)]));
        install_pack(
            &store,
            &old_index,
            &name("fonts"),
            &mut old.as_slice(),
            &PackLimits::default(),
        )
        .unwrap();

        let new = data_pack("fonts", &[("a.txt", b"bravo")]);
        let new_index = verified_index(&index_json(2, &[("fonts", &new)]));
        let mut tampered = new.clone();
        *tampered.last_mut().unwrap() ^= 1;
        let error = install_pack(
            &store,
            &new_index,
            &name("fonts"),
            &mut tampered.as_slice(),
            &PackLimits::default(),
        )
        .unwrap_err();
        assert!(
            matches!(error, PackError::PackHashMismatch { .. }),
            "{error:?}"
        );
        assert_eq!(std::fs::read(dir.join("fonts.wvpk")).unwrap(), old);
        assert!(!dir.join("fonts.wvpk.tmp").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_install_deletes_each_tmp_file_of_its_pack_from_an_earlier_run() {
        let dir = temp_dir("stale");
        std::fs::create_dir_all(&dir).unwrap();
        for stale in [
            "fonts.wvpk.tmp",
            "fonts.wvpk.77.0.0123456789abcdef.tmp",
            "other.wvpk.tmp",
        ] {
            std::fs::write(dir.join(stale), b"WVPK half a download").unwrap();
        }
        let pack = data_pack("fonts", &[("a.txt", b"alpha")]);
        let index = verified_index(&index_json(1, &[("fonts", &pack)]));
        let outcome = install_pack(
            &FsPackStore::new(&dir),
            &index,
            &name("fonts"),
            &mut pack.as_slice(),
            &PackLimits::default(),
        )
        .unwrap();
        assert!(matches!(outcome, InstallOutcome::Installed(_)));
        assert_eq!(file_names(&dir), ["fonts.wvpk", "other.wvpk.tmp"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_store_refuses_a_symbolic_link_at_its_folder() {
        let dir = temp_dir("link");
        let real = dir.join("real");
        std::fs::create_dir_all(&real).unwrap();
        let link = dir.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let pack = data_pack("fonts", &[("a.txt", b"alpha")]);
        let index = verified_index(&index_json(1, &[("fonts", &pack)]));
        let error = install_pack(
            &FsPackStore::new(&link),
            &index,
            &name("fonts"),
            &mut pack.as_slice(),
            &PackLimits::default(),
        )
        .unwrap_err();
        assert!(matches!(error, PackError::Io(_)), "{error:?}");
        assert!(file_names(&real).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_store_refuses_a_symbolic_link_at_its_folder_with_trailing_separators() {
        let dir = temp_dir("link-separators");
        let real = dir.join("real");
        std::fs::create_dir_all(&real).unwrap();
        let files = ["fonts.wvpk", "fonts.wvpk.1.0.0123456789abcdef.tmp"];
        for file in files {
            std::fs::write(real.join(file), b"WVPK").unwrap();
        }
        let link = dir.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let dangling = dir.join("dangling");
        std::os::unix::fs::symlink(real.join("missing"), &dangling).unwrap();
        for target in [&link, &dangling] {
            for suffix in ["/", "///", "/."] {
                let store = FsPackStore::new(format!("{}{suffix}", target.display()));
                let refused = (
                    store.open_installed(&name("fonts")).is_err(),
                    store.remove_stale_tmp(&name("fonts")).is_err(),
                    store.write_tmp(&name("fonts"), &mut &b"WVPK"[..]).is_err(),
                );
                assert_eq!(
                    (refused, file_names(&real)),
                    ((true, true, true), files.map(String::from).to_vec()),
                    "{}{suffix}",
                    target.display()
                );
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_store_drops_the_trailing_separators_of_its_folder_and_keeps_a_root() {
        #[cfg(unix)]
        let cases = [
            ("/a/b/", "/a/b"),
            ("/a/b///", "/a/b"),
            ("foo/", "foo"),
            ("evil:/", "evil:"),
            ("/", "/"),
            ("///", "/"),
        ];
        #[cfg(windows)]
        let cases = [
            (r"C:\a\b\", r"C:\a\b"),
            ("C:/a/b///", r"C:\a\b"),
            (r"foo\", "foo"),
            (r"C:\", r"C:\"),
            ("C:/", r"C:\"),
            (r"\", r"\"),
            (r"\\server\share\", r"\\server\share\"),
        ];
        for (dir, clean) in cases {
            assert_eq!(FsPackStore::new(dir).dir.as_os_str(), clean, "{dir}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_store_refuses_an_installed_pack_that_is_a_fifo_a_link_or_a_folder_at_once() {
        let dir = temp_dir("not-regular");
        std::fs::create_dir_all(dir.join("folder.wvpk")).unwrap();
        std::fs::write(dir.join("real.bin"), b"WVPK").unwrap();
        std::os::unix::fs::symlink(dir.join("real.bin"), dir.join("link.wvpk")).unwrap();
        nix::unistd::mkfifo(&dir.join("pipe.wvpk"), nix::sys::stat::Mode::S_IRWXU).unwrap();
        let packs = ["pipe", "link", "folder"];
        let (sender, receiver) = mpsc::channel();
        let store = FsPackStore::new(&dir);
        std::thread::spawn(move || {
            for pack in packs {
                let _ = sender.send((pack, store.open_installed(&name(pack)).is_err()));
            }
        });
        for pack in packs {
            assert_eq!(receiver.recv_timeout(WAIT), Ok((pack, true)));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    struct StartOtherAtEnd<'a> {
        bytes: &'a [u8],
        start_other: Option<Sender<()>>,
        other_wrote: Receiver<()>,
        other_was_writing: bool,
    }

    impl Read for StartOtherAtEnd<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.bytes.is_empty() {
                if let Some(start) = self.start_other.take() {
                    start.send(()).unwrap();
                    self.other_was_writing = self.other_wrote.recv_timeout(WAIT).is_ok();
                }
                return Ok(0);
            }
            self.bytes.read(buf)
        }
    }

    struct HalfThenWait {
        half: Vec<u8>,
        wrote: Sender<()>,
        release: Receiver<()>,
    }

    impl Read for HalfThenWait {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.half.is_empty() {
                let _ = self.wrote.send(());
                let _ = self.release.recv_timeout(WAIT);
                return Ok(0);
            }
            let count = self.half.as_slice().read(buf)?;
            self.half.drain(..count);
            Ok(count)
        }
    }

    #[test]
    fn a_second_install_during_the_first_never_commits_a_partial_download() {
        let dir = temp_dir("race");
        let store = FsPackStore::new(&dir);
        let pack = data_pack("fonts", &[("a.txt", b"alpha")]);
        let index = verified_index(&index_json(1, &[("fonts", &pack)]));
        let limits = PackLimits::default();
        let (start_b, b_may_start) = mpsc::channel();
        let (b_wrote, half_written) = mpsc::channel();
        let (release_b, b_released) = mpsc::channel();
        let b = std::thread::spawn({
            let (store, index, half) = (
                store.clone(),
                index.clone(),
                pack[..pack.len() / 2].to_vec(),
            );
            move || {
                b_may_start.recv_timeout(WAIT).unwrap();
                let mut download = HalfThenWait {
                    half,
                    wrote: b_wrote,
                    release: b_released,
                };
                install_pack(&store, &index, &name("fonts"), &mut download, &limits)
            }
        });
        let mut download = StartOtherAtEnd {
            bytes: &pack,
            start_other: Some(start_b),
            other_wrote: half_written,
            other_was_writing: false,
        };
        let a = install_pack(&store, &index, &name("fonts"), &mut download, &limits);
        release_b.send(()).unwrap();
        let b = b.join().unwrap();
        assert!(download.other_was_writing);
        assert!(b.is_err(), "{b:?}");
        let installed = dir.join("fonts.wvpk");
        if installed.exists() {
            let source = FileByteSource::open(&installed).unwrap();
            verify_pack(&source, &index, index.pack(&name("fonts")), &limits).unwrap();
        }
        if let Ok(outcome) = a {
            assert!(matches!(outcome, InstallOutcome::Installed(_)));
            assert_eq!(std::fs::read(&installed).unwrap(), pack);
        }

        let outcome = install_pack(
            &store,
            &index,
            &name("fonts"),
            &mut pack.as_slice(),
            &limits,
        )
        .unwrap();
        assert!(matches!(
            outcome,
            InstallOutcome::Installed(_) | InstallOutcome::AlreadyInstalled(_)
        ));
        verify_pack(
            &SliceSource(std::fs::read(&installed).unwrap()),
            &index,
            None,
            &limits,
        )
        .unwrap();
        assert_eq!(file_names(&dir), ["fonts.wvpk"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
