//! The crates.io suite: the crates named in the lock file, built and tested
//! by their own tests, first with the reference and then with the candidate.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::cargo::{self, Cargo, Project, Status, Tested};
use crate::compiler::Compiler;
use crate::outcome::{Outcome, Record};
use crate::process::{self, Spec};
use crate::run::{self, Environment};
use crate::sandbox::Sandbox;
use crate::scratch;
use crate::select::Tier;
use crate::{archive, corpus, http};

pub mod refresh;

/// The suite's name.
pub const SUITE: &str = "crates";

/// Where the lock file is in a checkout.
pub const LOCK_FILE: &str = "crates-io-equivalency/crates.lock.toml";

const LOCK: &str = include_str!("../../../crates-io-equivalency/crates.lock.toml");
const OVERRIDES: &str = include_str!("../../../crates-io-equivalency/overrides.toml");
const SHOWN: usize = 20;

/// What the reference makes of a crate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Class {
    /// It builds and has tests that pass.
    Tested,
    /// It builds, and no test of its published package passes.
    BuildOnly,
    /// It does not build, or its tests do not, in the sandbox.
    Broken,
}

/// One crate of the lock file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Locked {
    /// The crate's name.
    pub name: String,
    /// The version.
    pub version: String,
    /// What the reference made of it when the lock file was written.
    pub class: Class,
    /// Why it is broken, when it is.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
    /// Whether the quick tier runs it.
    #[serde(default)]
    pub quick: bool,
    /// How long the reference took to build and test it.
    #[serde(default)]
    pub seconds: f64,
    /// The `Cargo.lock` that fixes every crate it depends on.
    pub lock: String,
}

impl Locked {
    /// The crate as a project whose sources are in `directory`, with no
    /// tests expected to pass.
    pub fn project(&self, directory: &Path) -> Project {
        Project {
            suite: SUITE.to_string(),
            id: format!("{SUITE}/{}", self.name),
            directory: directory.to_path_buf(),
            root: directory.to_path_buf(),
            passing: Vec::new(),
            crate_types: Vec::new(),
            tags: vec![SUITE.to_string(), self.name.clone()],
            tier: [Tier::Full, Tier::Quick][usize::from(self.quick)],
            seconds: self.seconds,
            nightly: false,
            release: false,
        }
    }
}

/// A crate that was a candidate for the lock file and is not in it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct LeftOut {
    /// The crate's name.
    pub name: String,
    /// Why no version of it qualifies.
    pub reason: String,
}

/// The lock file: which crates the suite covers, at which versions.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Lock {
    /// The reference release the crates were chosen for.
    pub reference: String,
    /// The day the file was written.
    pub refreshed: String,
    /// The crates.
    #[serde(default, rename = "crate")]
    pub crates: Vec<Locked>,
    /// The crates that were left out.
    #[serde(default)]
    pub left_out: Vec<LeftOut>,
}

impl Lock {
    /// The lock file compiled into this binary.
    pub fn built_in() -> Lock {
        toml::from_str(LOCK).expect("the lock file is valid")
    }

    /// Reads a lock file.
    ///
    /// # Errors
    ///
    /// Returns a message when the file cannot be read or is not valid.
    pub fn read(path: &Path) -> Result<Lock, String> {
        std::fs::read_to_string(path)
            .map_err(|error| error.to_string())
            .and_then(|text| toml::from_str(&text).map_err(|error| error.to_string()))
            .map_err(|error| format!("cannot read `{}`: {error}", path.display()))
    }

    /// The lock file the environment names, or the built-in one.
    ///
    /// # Errors
    ///
    /// Returns a message when the named file cannot be read or is not valid.
    pub fn load(environment: &Environment) -> Result<Lock, String> {
        let named = environment.crates_lock.as_deref().map(Lock::read);
        named.unwrap_or_else(|| Ok(Lock::built_in()))
    }

    /// The file's text.
    pub fn to_toml(&self) -> String {
        toml::to_string(self).expect("a lock file is valid TOML")
    }

    /// One project for each crate. The quick tier covers the crates marked
    /// for it, and the full tier the rest.
    pub fn projects(&self) -> Vec<Project> {
        let project = |locked: &Locked| locked.project(Path::new(""));
        self.crates.iter().map(project).collect()
    }
}

/// A crate the suite does not run.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Skip {
    /// The crate's name.
    pub name: String,
    /// Why it is skipped.
    pub reason: String,
}

/// Environment variables a crate's build and tests need.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Extra {
    /// The crate's name.
    pub name: String,
    /// The variables.
    pub variables: BTreeMap<String, String>,
}

/// The hand-maintained exceptions.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Overrides {
    /// Crates to skip.
    #[serde(default)]
    pub skip: Vec<Skip>,
    /// Extra environment, by crate.
    #[serde(default)]
    pub environment: Vec<Extra>,
}

impl Overrides {
    /// The exceptions compiled into this binary.
    pub fn built_in() -> Overrides {
        toml::from_str(OVERRIDES).expect("the overrides file is valid")
    }
}

/// What the reference makes of a crate on this host.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Expected {
    /// Whether it builds and has tests.
    pub class: Class,
    /// Why it is broken, when it is.
    pub reason: String,
    /// The tests that pass.
    pub passing: Vec<String>,
    /// How long building and testing took.
    pub seconds: f64,
}

/// Returns a crate's manifest as one that is the root of its own workspace,
/// so that Cargo reads no manifest above the crate.
pub fn standing_alone(manifest: &str) -> String {
    let rooted =
        toml::from_str::<toml::Table>(manifest).is_ok_and(|table| table.contains_key("workspace"));
    if rooted {
        manifest.to_string()
    } else {
        format!("{manifest}\n[workspace]\n")
    }
}

/// Classifies a crate by what building and testing it with the reference
/// came to.
pub fn classify(tested: &Tested, seconds: f64) -> Expected {
    let passed =
        |(name, status): (&String, &Status)| (*status == Status::Passed).then(|| name.clone());
    let passing: Vec<String> = tested.tests.iter().filter_map(passed).collect();
    let (class, reason) = match tested.failure(SHOWN) {
        Some(reason) => (Class::Broken, reason),
        None if passing.is_empty() => (Class::BuildOnly, String::new()),
        None => (Class::Tested, String::new()),
    };
    Expected {
        class,
        reason,
        passing,
        seconds,
    }
}

/// The sandbox crate code runs in on this machine: the user's home directory
/// is hidden except for the toolchains, the candidate, and the fetched
/// sources.
pub fn sandbox(
    environment: &Environment,
    reference: &Path,
    candidate: &Path,
    cargo_home: &Path,
) -> Sandbox {
    let root = |program: &Path| {
        program
            .parent()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
    };
    let installed = run::absolute(candidate);
    let installed = root(&installed).filter(|_| candidate.components().count() > 1);
    let mut sandbox = Sandbox::hiding(&environment.home);
    sandbox.kind = environment.sandbox;
    sandbox.docker = environment.docker.clone();
    sandbox.image = environment.sandbox_image.clone();
    let read = [
        root(reference),
        Some(environment.rustup_home.clone()),
        installed,
        Some(cargo_home.to_path_buf()),
    ];
    sandbox.read = read.into_iter().flatten().collect();
    sandbox
}

/// The suite, ready to fetch and run crates.
#[derive(Clone, Debug)]
pub struct Suite {
    /// The lock file.
    pub lock: Lock,
    /// The exceptions.
    pub overrides: Overrides,
    /// The directory in the cache that holds fetched sources and what the
    /// reference made of each crate.
    pub home: PathBuf,
    /// Where packages are downloaded from.
    pub url: String,
    /// A registry index to resolve dependencies from, in place of crates.io.
    pub index: Option<String>,
    /// The host's target triple.
    pub triple: String,
    /// The reference, driving itself.
    pub reference: Cargo,
    /// The reference's cargo, driving the candidate.
    pub candidate: Cargo,
}

impl Suite {
    /// The suite as `environment` describes it, with `reference` as the
    /// reference compiler. Both compilers run in the sandbox, held to each
    /// crate's lock file, and the reference runs doc tests.
    pub fn new(
        environment: &Environment,
        lock: Lock,
        reference: &Path,
        candidate: &Compiler,
        jobs: usize,
    ) -> Suite {
        let home = environment.cache.join(SUITE);
        let cargo_home = home.join("cargo-home");
        let sandbox = sandbox(environment, reference, &candidate.path, &cargo_home);
        let driver = |compiler: &Compiler| {
            let mut cargo = Cargo::beside(reference, compiler);
            cargo.jobs = jobs;
            cargo.locked = true;
            cargo.home = Some(cargo_home.clone());
            cargo.sandbox = Some(sandbox.clone());
            cargo
        };
        let mut itself = driver(&Compiler::new(reference));
        itself.doc_tests = true;
        Suite {
            lock,
            overrides: Overrides::built_in(),
            url: environment.crates_url.clone(),
            index: environment.crates_index.clone(),
            triple: candidate.target.triple.clone(),
            reference: itself,
            candidate: driver(candidate),
            home,
        }
    }

    /// Where the sources of `locked` are kept once fetched.
    pub fn source(&self, locked: &Locked) -> PathBuf {
        let name = format!("{}-{}", locked.name, locked.version);
        self.home.join("src").join(name)
    }

    fn cargo(&self, directory: &Path, arguments: &[&str]) -> Spec {
        let home = self.home.join("cargo-home");
        let mirror = self.index.as_ref().map_or(String::new(), |index| {
            format!(
                "[source.crates-io]\nreplace-with = \"mirror\"\n\n[source.mirror]\nregistry = {index:?}\n"
            )
        });
        scratch::write(&home.join("config.toml"), mirror);
        Spec::new(&self.reference.program, directory)
            .arguments(arguments.iter().copied())
            .variable("CARGO_HOME", home.display().to_string())
            .variable("CARGO_TERM_COLOR", "never")
            .timeout(Duration::from_secs(1800))
    }

    /// Fetches the package of `locked` and every crate its lock file names,
    /// unless that was done before, and returns the directory the package
    /// is in. `progress` is told about a download.
    ///
    /// # Errors
    ///
    /// Returns a message when the crate is not fetched and `offline` is
    /// set, and when the package or what it depends on cannot be had.
    ///
    /// # Panics
    ///
    /// Panics when the cache directory cannot be written.
    pub fn fetch(
        &self,
        locked: &Locked,
        offline: bool,
        progress: &mut dyn FnMut(&str),
    ) -> Result<PathBuf, String> {
        let directory = self.source(locked);
        let _lock = corpus::lock(&self.home.join("fetch.lock"));
        if self.marker(locked).exists() {
            return Ok(directory);
        }
        if offline {
            return Err(format!(
                "`{}-{}` is not fetched and `--offline` was given; `assay crates fetch` downloads it from {}",
                locked.name,
                locked.version,
                self.package(locked)
            ));
        }
        self.unpack(locked, progress)?;
        self.complete(locked).map(|()| directory)
    }

    fn marker(&self, locked: &Locked) -> PathBuf {
        let name = format!("{}-{}.complete", locked.name, locked.version);
        self.home.join("src").join(name)
    }

    fn package(&self, locked: &Locked) -> String {
        let (name, version) = (&locked.name, &locked.version);
        format!("{}/{name}/{name}-{version}.crate", self.url)
    }

    fn unpack(&self, locked: &Locked, progress: &mut dyn FnMut(&str)) -> Result<PathBuf, String> {
        let directory = self.source(locked);
        let name = format!("{}-{}", locked.name, locked.version);
        progress(&format!("fetching {name}\n"));
        let package = self.home.join("downloads").join(format!("{name}.crate"));
        http::download(&self.package(locked), &package)?;
        let _ = std::fs::remove_file(self.marker(locked));
        let _ = std::fs::remove_dir_all(&directory);
        archive::unpack_source(&package, &[String::new()], &directory)?;
        let _ = std::fs::remove_file(&package);
        let manifest = directory.join("Cargo.toml");
        let written = std::fs::read_to_string(&manifest).unwrap_or_default();
        scratch::write(&manifest, standing_alone(&written));
        Ok(directory)
    }

    fn complete(&self, locked: &Locked) -> Result<(), String> {
        let directory = self.source(locked);
        scratch::write(&directory.join("Cargo.lock"), &locked.lock);
        let fetched = process::run(&self.cargo(&directory, &["fetch", "--locked"]));
        if !fetched.success() {
            let said = String::from_utf8_lossy(&fetched.stderr);
            return Err(format!(
                "cannot fetch what `{}-{}` depends on (status {}):\n{}",
                locked.name,
                locked.version,
                fetched.exit,
                said.trim()
            ));
        }
        scratch::write(&self.marker(locked), "");
        Ok(())
    }

    /// The reference's driver and the candidate's, each with the
    /// environment the overrides give the crate called `name`.
    pub fn drivers(&self, name: &str) -> (Cargo, Cargo) {
        let extra = self.overrides.environment.iter();
        let extra = extra.filter(|extra| extra.name == name);
        let variables: Vec<(String, String)> =
            extra.flat_map(|extra| extra.variables.clone()).collect();
        let with = |cargo: &Cargo| {
            let mut cargo = cargo.clone();
            cargo.environment.extend(variables.clone());
            cargo
        };
        (with(&self.reference), with(&self.candidate))
    }

    /// What the reference makes of the fetched crate in `directory` on this
    /// host. The answer is kept in the cache. `fresh` asks the reference
    /// again.
    ///
    /// # Panics
    ///
    /// Panics when the cache directory cannot be written.
    pub fn expected(&self, locked: &Locked, directory: &Path, fresh: bool) -> Expected {
        let name = format!("{}-{}", locked.name, locked.version);
        let file = self.home.join("expected").join(name);
        let file = file.join(format!("{}.json", self.triple));
        let kept = std::fs::read_to_string(&file).ok().filter(|_| !fresh);
        let kept = kept.and_then(|text| serde_json::from_str(&text).ok());
        kept.unwrap_or_else(|| {
            let started = Instant::now();
            let tested = self
                .drivers(&locked.name)
                .0
                .test(&locked.project(directory));
            let expected = classify(&tested, started.elapsed().as_secs_f64());
            let text = serde_json::to_string_pretty(&expected);
            scratch::write(&file, text.expect("the result is valid JSON"));
            expected
        })
    }

    /// Runs one crate against the candidate: fetches it, asks the reference
    /// which of its tests pass, and judges the candidate on those.
    ///
    /// A crate the overrides skip, or that the reference cannot build, is
    /// skipped. A crate that cannot be fetched is a harness error.
    ///
    /// # Panics
    ///
    /// Panics when `project` is not one of the lock file's.
    pub fn run(
        &self,
        project: &Project,
        offline: bool,
        fresh: bool,
        progress: &mut dyn FnMut(&str),
    ) -> Vec<Record> {
        let named = |locked: &&Locked| project.id == format!("{SUITE}/{}", locked.name);
        let locked = self.lock.crates.iter().find(named);
        let locked = locked.expect("the project is in the lock file");
        let own = |outcome, detail: String| {
            vec![Record {
                suite: SUITE.to_string(),
                test: project.id.clone(),
                configuration: cargo::CONFIGURATION.to_string(),
                outcome,
                detail,
                command: String::new(),
                seconds: 0.0,
            }]
        };
        let skips = self.overrides.skip.iter();
        if let Some(skip) = skips.into_iter().find(|skip| skip.name == locked.name) {
            return own(Outcome::Skip, skip.reason.clone());
        }
        let broken = "the reference does not build or test it";
        if locked.class == Class::Broken {
            return own(Outcome::Skip, format!("{broken}: {}", locked.reason));
        }
        let directory = match self.fetch(locked, offline, progress) {
            Ok(directory) => directory,
            Err(error) => return own(Outcome::Infra, error),
        };
        let expected = self.expected(locked, &directory, fresh);
        if expected.class == Class::Broken {
            return own(Outcome::Skip, format!("{broken} here: {}", expected.reason));
        }
        let mut project = locked.project(&directory);
        project.passing = expected.passing;
        self.drivers(&locked.name).1.run(&project)
    }
}
