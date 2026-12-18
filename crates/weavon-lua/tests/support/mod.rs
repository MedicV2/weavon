use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

pub(super) struct TempDir(PathBuf);

impl TempDir {
    pub(super) fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("weavon-lua-{}-{id}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("cannot create {}: {error}", path.display()),
            }
        }
    }

    pub(super) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        const ERROR_SHARING_VIOLATION: i32 = 32;
        for delay in [10, 20, 40, 80] {
            match fs::remove_dir_all(&self.0) {
                Err(error)
                    if cfg!(windows) && error.raw_os_error() == Some(ERROR_SHARING_VIOLATION) =>
                {
                    std::thread::sleep(Duration::from_millis(delay));
                }
                _ => return,
            }
        }
        let _ = fs::remove_dir_all(&self.0);
    }
}
