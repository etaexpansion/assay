//! Rustlantis, the generator of run-fuzzing programs: fetched at its pinned
//! commit, patched, and built with the reference on first use.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::corpus::{self, MARKER};
use crate::process::{self, Spec};
use crate::{archive, http, patch, scratch};

const PROGRAM_LIMIT: usize = 64 << 20;

/// The version of Rustlantis `assay` uses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pin {
    /// Where source archives are downloaded from.
    pub url: String,
    /// The commit.
    pub commit: String,
    /// The patch applied to that commit.
    pub patch: String,
}

/// A built Rustlantis.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Generator {
    /// The program that writes one program per seed.
    pub program: PathBuf,
    /// The directory it runs in, which holds its settings.
    pub directory: PathBuf,
}

/// Finds the pinned Rustlantis in the cache, fetching and building it first
/// when it is not there. `rustup` runs the cargo of the reference `release`.
///
/// # Errors
///
/// Returns a message when it is not built and `offline` forbids fetching
/// it, it cannot be downloaded, the patch does not apply, or it does not
/// build.
///
/// # Panics
///
/// Panics when the cache directory cannot be written.
pub fn ensure(
    pin: &Pin,
    cache: &Path,
    rustup: &Path,
    release: &str,
    offline: bool,
    progress: &mut dyn FnMut(&str),
) -> Result<Generator, String> {
    let commit = &pin.commit;
    let home = cache.join("rustlantis");
    let tree = home.join(commit);
    let generator = Generator {
        program: tree.join("target/release/generate"),
        directory: tree.clone(),
    };
    if tree.join(MARKER).exists() {
        return Ok(generator);
    }
    let _lock = corpus::lock(&home.join(format!("{commit}.lock")));
    if tree.join(MARKER).exists() {
        return Ok(generator);
    }
    let archive = home.join(format!("{commit}.tar.gz"));
    let url = format!("{}/{commit}.tar.gz", pin.url);
    if offline {
        return Err(format!(
            "Rustlantis is not built and `--offline` was given; fresh fuzz seeds need `{url}`"
        ));
    }
    progress(&format!("downloading {url}\n"));
    http::download(&url, &archive)?;
    let _ = std::fs::remove_dir_all(&tree);
    archive::unpack_source(&archive, &[String::new()], &tree)?;
    let _ = std::fs::remove_file(&archive);
    patch::apply_in(&tree, &pin.patch)
        .map_err(|error| format!("the patch for Rustlantis does not apply: {error}"))?;
    let settings = std::fs::read(tree.join("config.toml.example")).unwrap_or_default();
    scratch::write(&tree.join("config.toml"), settings);
    progress("building Rustlantis\n");
    let build = Spec::new(rustup, &tree)
        .arguments([
            "run",
            release,
            "cargo",
            "build",
            "--release",
            "-p",
            "generate",
        ])
        .variable("RUSTC_BOOTSTRAP", "1")
        .timeout(Duration::from_secs(3600));
    let output = process::run(&build);
    if !output.success() {
        let said = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "Rustlantis did not build (status {}):\n{}",
            output.exit,
            said.trim()
        ));
    }
    scratch::write(&tree.join(MARKER), commit);
    Ok(generator)
}

impl Generator {
    /// The program for `seed`, in its MIR form.
    ///
    /// # Errors
    ///
    /// Returns a message when the generator fails.
    pub fn generate(&self, seed: u64) -> Result<String, String> {
        let spec = Spec::new(&self.program, &self.directory)
            .arguments([seed.to_string()])
            .timeout(Duration::from_secs(300))
            .capture(PROGRAM_LIMIT);
        let output = process::run(&spec);
        if output.success() {
            Ok(String::from_utf8_lossy(&output.stdout).into_owned())
        } else {
            Err(format!(
                "Rustlantis failed on seed {seed} (status {})",
                output.exit
            ))
        }
    }
}
