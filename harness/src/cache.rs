//! The directory outside any checkout where `assay` keeps what it fetched
//! and what the last run found.

use std::path::PathBuf;

#[cfg(target_os = "macos")]
const HOME_RELATIVE: &str = "Library/Caches/assay";
#[cfg(not(target_os = "macos"))]
const HOME_RELATIVE: &str = ".cache/assay";

/// The cache directory, given a way to read environment variables.
pub fn directory_from(variable: impl Fn(&str) -> Option<String>) -> PathBuf {
    if let Some(directory) = variable("ASSAY_CACHE_DIR") {
        PathBuf::from(directory)
    } else if let Some(directory) = variable("XDG_CACHE_HOME") {
        PathBuf::from(directory).join("assay")
    } else {
        PathBuf::from(variable("HOME").unwrap_or_default()).join(HOME_RELATIVE)
    }
}
