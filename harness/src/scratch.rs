//! Temporary directories that are removed when dropped.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// A directory of its own for one piece of work.
#[derive(Debug)]
pub struct Scratch {
    path: PathBuf,
}

impl Scratch {
    /// Creates a fresh, empty directory under the system's temporary
    /// directory.
    ///
    /// # Panics
    ///
    /// Panics when the directory cannot be created, which means the machine
    /// has no usable temporary storage.
    pub fn new() -> Scratch {
        Scratch::inside(&std::env::temp_dir())
    }

    /// Creates a fresh, empty directory under `parent`.
    ///
    /// # Panics
    ///
    /// Panics when the directory cannot be created.
    pub fn inside(parent: &Path) -> Scratch {
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!("assay-{}-{number}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path)
            .unwrap_or_else(|error| panic!("cannot create `{}`: {error}", path.display()));
        Scratch { path }
    }

    /// The directory.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Writes a file inside the directory, creating its parent directories,
    /// and returns its path.
    ///
    /// # Panics
    ///
    /// Panics when the file cannot be written.
    pub fn write(&self, name: &str, contents: impl AsRef<[u8]>) -> PathBuf {
        let path = self.path.join(name);
        write(&path, contents);
        path
    }
    /// Leaves the directory in place when this value is dropped, and
    /// returns its path.
    pub fn keep(mut self) -> PathBuf {
        std::mem::take(&mut self.path)
    }
}

impl Default for Scratch {
    fn default() -> Scratch {
        Scratch::new()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if !self.path.as_os_str().is_empty() {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

/// Writes a file, creating its parent directories.
///
/// # Panics
///
/// Panics when the file cannot be written. Callers use this only for files
/// in directories `assay` owns.
pub fn write(path: &Path, contents: impl AsRef<[u8]>) {
    let parent = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent)
        .and_then(|()| std::fs::write(path, contents))
        .unwrap_or_else(|error| panic!("cannot write `{}`: {error}", path.display()));
}
