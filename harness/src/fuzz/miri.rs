//! Miri, which says whether a generated program has undefined behavior.

use std::path::Path;
use std::time::Duration;

use crate::process::{self, Spec};
use crate::scratch::Scratch;

/// Miri from one nightly toolchain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Miri {
    /// The `rustup` program.
    pub rustup: String,
    /// The toolchain.
    pub toolchain: String,
    /// The standard library Miri interprets programs against.
    pub sysroot: String,
}

/// Finds Miri in `toolchain`, preparing its standard library under
/// `<cache>/miri/<toolchain>` when that has not been done. `None` means the
/// toolchain or its Miri is not installed.
pub fn find(rustup: &Path, toolchain: &str, cache: &Path) -> Option<Miri> {
    let library = cache.join("miri").join(toolchain);
    let setup = Spec::new(rustup, ".")
        .arguments([
            "run",
            toolchain,
            "cargo",
            "miri",
            "setup",
            "--print-sysroot",
        ])
        .variable("MIRI_SYSROOT", library.display().to_string())
        .timeout(Duration::from_secs(1800));
    let output = process::run(&setup);
    let sysroot = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (output.success() && !sysroot.is_empty()).then(|| Miri {
        rustup: rustup.display().to_string(),
        toolchain: toolchain.to_string(),
        sysroot,
    })
}

impl Miri {
    /// Runs a program under Miri with Tree Borrows and returns its stdout.
    ///
    /// The nightly names one intrinsic differently from the reference, so
    /// `fmaf64` is given to it as `fma`.
    ///
    /// # Errors
    ///
    /// Returns what Miri said, from its first error on, when it rejects the
    /// program or runs out of time.
    pub fn run(&self, source: &str) -> Result<Vec<u8>, String> {
        let scratch = Scratch::new();
        let renamed = source
            .replace("intrinsics::fmaf32", "intrinsics::fma")
            .replace("intrinsics::fmaf64", "intrinsics::fma");
        let file = scratch.write("main.rs", renamed);
        let arguments = [
            "run",
            &self.toolchain,
            "miri",
            "--sysroot",
            &self.sysroot,
            "-A",
            "warnings",
            "-Zmiri-tree-borrows",
        ];
        let spec = Spec::new(&self.rustup, scratch.path())
            .arguments(arguments)
            .arguments([file.display().to_string()])
            .timeout(Duration::from_secs(1800));
        let output = process::run(&spec);
        if output.success() {
            Ok(output.stdout)
        } else {
            let said = String::from_utf8_lossy(&output.stderr);
            let from = said.find("error").unwrap_or(0);
            let shown: Vec<&str> = said[from..].lines().take(12).collect();
            Err(format!(
                "Miri (status {}): {}",
                output.exit,
                shown.join("\n")
            ))
        }
    }
}
