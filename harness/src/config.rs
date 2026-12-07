//! The pinned reference, and the `assay.toml` that describes a candidate.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

use crate::compiler::{Capabilities, Compiler, Templates};
use crate::directives::Target;
use crate::process::{self, Spec};

/// What this version of `assay` is pinned to.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Pin {
    /// The reference release.
    pub release: String,
    /// The commit of that release's tag in the official repository.
    pub commit: String,
    /// The revision of the oracle corpus for that release.
    pub corpus_revision: u32,
    /// The revision of the basic suite.
    pub basic_revision: u32,
    /// The nightly toolchain that supplies Miri.
    pub miri_toolchain: String,
}

impl Pin {
    /// The tag of the oracle corpus this version of `assay` uses.
    pub fn corpus_tag(&self) -> String {
        format!("corpus-{}-{}", self.release, self.corpus_revision)
    }

    /// The tag of the release that holds the basic suite this version of
    /// `assay` is built with.
    pub fn basic_tag(&self) -> String {
        format!("basic-{}", self.basic_revision)
    }
}

/// The pin compiled into this binary.
pub fn pin() -> Pin {
    toml::from_str(include_str!("../../reference.toml")).expect("reference.toml is valid")
}

/// Where the reference `rustc` is: `configured` when a project names it, and
/// otherwise wherever `rustup` keeps the pinned release.
///
/// # Errors
///
/// Returns a message when the pinned release is not installed.
pub fn reference(configured: Option<PathBuf>, rustup: &Path) -> Result<PathBuf, String> {
    if let Some(path) = configured {
        return Ok(path);
    }
    let release = pin().release;
    let which = Spec::new(rustup, ".").arguments(["which", "rustc", "--toolchain", &release]);
    let output = process::run(&which);
    let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if output.success() && !path.is_empty() {
        Ok(PathBuf::from(path))
    } else {
        Err(format!(
            "the reference toolchain {release} is not installed; run `assay doctor --install`"
        ))
    }
}

/// The program a bare `name` stands for: the one in the first of
/// `directories` that holds it. When that directory also holds `rustup`,
/// the program there only starts a toolchain's own, and the answer is the
/// one `rustup` names. A path, and a name that no directory holds, come back
/// as given.
pub fn located(name: &Path, directories: &[PathBuf], rustup: &Path) -> PathBuf {
    let holds = |directory: &&PathBuf| directory.join(name).is_file();
    let bare = name.components().count() == 1;
    let Some(directory) = directories.iter().find(holds).filter(|_| bare) else {
        return name.to_path_buf();
    };
    let found = directory.join(name);
    if !directory.join("rustup").is_file() {
        return found;
    }
    let which = Spec::new(rustup, ".").arguments(["which", &name.to_string_lossy()]);
    let output = process::run(&which);
    let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if output.success() && !path.is_empty() {
        PathBuf::from(path)
    } else {
        found
    }
}

/// A project's `assay.toml`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Config {
    /// Where the reference compiler is.
    #[serde(default)]
    pub reference: Reference,
    /// The compiler being judged.
    pub candidate: Candidate,
    /// The candidate's known failures.
    #[serde(default)]
    pub baseline: BaselineFile,
}

/// The `[reference]` table.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Reference {
    /// The release the project expects to be tested against.
    pub toolchain: Option<String>,
    /// The reference `rustc`, when it is not installed through rustup.
    pub path: Option<PathBuf>,
}

/// The `[candidate]` table.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Candidate {
    /// How the candidate is invoked.
    #[serde(default)]
    pub driver: Driver,
    /// Where the candidate is.
    pub path: PathBuf,
    /// The candidate's own command line, for the `command` driver.
    pub command: Option<Templates>,
    /// What the candidate supports.
    #[serde(default)]
    pub capabilities: Capabilities,
    /// Seconds one compilation may take.
    #[serde(default = "compile_timeout")]
    pub compile_timeout: u64,
    /// Seconds one compiled program may run.
    #[serde(default = "run_timeout")]
    pub run_timeout: u64,
}

fn compile_timeout() -> u64 {
    120
}

fn run_timeout() -> u64 {
    60
}

/// How a candidate is invoked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Driver {
    /// The candidate accepts rustc's command line.
    #[default]
    Rustc,
    /// The candidate has a command line of its own, given as templates.
    Command,
}

/// The `[baseline]` table.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct BaselineFile {
    /// The baseline file.
    pub path: PathBuf,
}

impl Default for BaselineFile {
    fn default() -> BaselineFile {
        BaselineFile {
            path: PathBuf::from("assay-baseline.toml"),
        }
    }
}

fn beside(directory: &Path, path: &Path) -> PathBuf {
    let joined = directory.join(path);
    if path.components().count() > 1 || joined.exists() {
        joined
    } else {
        path.to_path_buf()
    }
}

/// Reads an `assay.toml`. Paths in it are taken relative to its directory,
/// except a bare program name, which is looked up on `PATH`.
///
/// # Errors
///
/// Returns a message when the file cannot be read, is not valid, or asks for
/// a reference release other than the pinned one.
pub fn load(path: &Path) -> Result<Config, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("cannot read `{}`: {error}", path.display()))?;
    let mut config: Config =
        toml::from_str(&text).map_err(|error| format!("`{}`: {error}", path.display()))?;
    let pinned = pin().release;
    if let Some(wanted) = config
        .reference
        .toolchain
        .as_ref()
        .filter(|wanted| **wanted != pinned)
    {
        return Err(format!(
            "`{}` asks for reference {wanted}, and this version of assay tests against {pinned}",
            path.display()
        ));
    }
    let problem = match (config.candidate.driver, &config.candidate.command) {
        (Driver::Rustc, None) => None,
        (Driver::Rustc, Some(_)) => {
            Some("`[candidate.command]` is only for the `command` driver".to_string())
        }
        (Driver::Command, None) => {
            Some("the `command` driver needs a `[candidate.command]` table".to_string())
        }
        (Driver::Command, Some(templates)) => templates.problem(),
    };
    if let Some(problem) = problem {
        return Err(format!("`{}`: {problem}", path.display()));
    }
    let directory = path.parent().unwrap_or(Path::new(""));
    config.candidate.path = beside(directory, &config.candidate.path);
    config.baseline.path = directory.join(&config.baseline.path);
    config.reference.path = config.reference.path.map(|path| beside(directory, &path));
    Ok(config)
}

impl Config {
    /// The candidate as a compiler for the host. One with a command line of
    /// its own builds only programs, is not driven by cargo, and is not
    /// held to rustc's error format or linker flags, whatever capabilities
    /// it declares.
    pub fn compiler(&self) -> Compiler {
        let mut capabilities = self.candidate.capabilities.clone();
        if self.candidate.command.is_some() {
            capabilities.cargo = false;
            capabilities.error_lines = false;
            capabilities.external_linker = false;
            capabilities.crate_types = vec!["bin".to_string()];
        }
        Compiler {
            path: self.candidate.path.clone(),
            templates: self.candidate.command.clone(),
            capabilities,
            target: Target::host(),
            compile_timeout: Duration::from_secs(self.candidate.compile_timeout),
            run_timeout: Duration::from_secs(self.candidate.run_timeout),
        }
    }
}
