//! The oracle corpus: the official compiler's tests with the verdicts the
//! reference gave them, as it is laid out on disk, fetched, and cached.

pub mod build;
pub mod import;
pub mod publish;
pub mod record;

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::cargo::{Cargo, Project};
use crate::compiler::Compiler;
use crate::directives::{self, Target};
use crate::outcome::Verdict;
use crate::recipe::{self, Support};
use crate::run::Environment;
use crate::scratch::{self, Scratch};
use crate::select::Tier;
use crate::suite::{self, Test};
use crate::{archive, fuzz, http};

/// The name of the asset that holds the tests.
pub const TESTS_ARCHIVE: &str = "tests.tar.zst";

/// The file whose presence says a cached corpus or an unpacked upstream
/// tree is whole.
pub const MARKER: &str = "complete";

/// The name of the asset that holds one target's expectations.
pub fn expectations_archive(triple: &str) -> String {
    format!("expected-{triple}.tar.zst")
}

/// What a test asks of the compiler.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// The compiler must reject it.
    Reject,
    /// The compiler must accept it.
    Accept,
    /// It must compile, and the program is run.
    Run,
}

/// One test in the manifest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// The test's identifier.
    pub id: String,
    /// Its file, relative to the corpus's `tests` directory.
    pub path: String,
    /// What it asks of the compiler.
    pub kind: Kind,
    /// The names it can be selected by.
    pub tags: Vec<String>,
    /// The smallest tier that runs it.
    pub tier: Tier,
}

/// The list of everything in a corpus, and what it was built from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// The corpus's tag.
    pub tag: String,
    /// The reference release.
    pub release: String,
    /// The commit of the official repository the tests come from.
    pub upstream: String,
    /// The commit of Assay that built the corpus.
    pub assay: String,
    /// Every test.
    pub tests: Vec<Entry>,
    /// The fuzz seeds whose programs are in the corpus.
    pub seeds: Vec<u64>,
    /// The cargo packages of tests.
    #[serde(default)]
    pub packages: Vec<Package>,
    /// The `run-make` scripts.
    #[serde(default)]
    pub scripts: Vec<Script>,
    /// The package of the library the scripts are written against, as a
    /// directory relative to the corpus's `packages` directory.
    #[serde(default)]
    pub support: Option<String>,
}

/// One `run-make` script in the manifest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Script {
    /// The script's identifier.
    pub id: String,
    /// Its directory, relative to the corpus.
    pub path: String,
    /// Whether it compiles anything that turns on a nightly feature.
    pub nightly: bool,
    /// Whether it tells the compiler which linker to run, or how.
    pub external_linker: bool,
    /// The crate types it asks the compiler for.
    pub crate_types: Vec<String>,
    /// The names it can be selected by.
    pub tags: Vec<String>,
    /// The smallest tier that runs it.
    pub tier: Tier,
}

/// A script that passes under the reference.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Passed {
    /// The script's identifier.
    pub script: String,
    /// How long the reference took.
    pub seconds: f64,
}

/// One cargo package of tests in the manifest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Package {
    /// The package's identifier.
    pub id: String,
    /// Its directory, relative to the corpus's `packages` directory.
    pub path: String,
    /// The names it can be selected by.
    pub tags: Vec<String>,
    /// The smallest tier that runs it.
    pub tier: Tier,
}

/// The tests of a package that pass under the reference.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Passing {
    /// The package's identifier.
    pub package: String,
    /// The tests, as the cargo driver names them.
    pub tests: Vec<String>,
    /// How long the reference took.
    pub seconds: f64,
}

/// The verdict the reference gave one test under one configuration.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Expectation {
    /// The test's identifier.
    pub test: String,
    /// The configuration's name.
    pub configuration: String,
    /// The verdict.
    pub verdict: Verdict,
    /// How long the reference took.
    pub seconds: f64,
}

/// A test, or one configuration of a test, that has no expectation, and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Quarantine {
    /// The test's identifier.
    pub test: String,
    /// The configuration, or `None` for the whole test.
    pub configuration: Option<String>,
    /// The rule that quarantined it.
    pub reason: String,
    /// What was seen.
    pub detail: String,
}

/// Writes values as JSON lines.
pub fn to_lines<T: Serialize>(values: &[T]) -> String {
    let line = |value| serde_json::to_string(value).expect("the value is valid JSON") + "\n";
    values.iter().map(line).collect()
}

/// Reads a file of JSON lines.
///
/// # Errors
///
/// Returns a message when the file cannot be read or a line is not valid.
pub fn from_lines<T: DeserializeOwned>(path: &Path) -> Result<Vec<T>, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("cannot read `{}`: {error}", path.display()))?;
    let lines = text.lines().filter(|line| !line.trim().is_empty());
    lines
        .map(|line| {
            serde_json::from_str(line).map_err(|error| format!("`{}`: {error}", path.display()))
        })
        .collect()
}

/// An unpacked corpus.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Corpus {
    /// Its directory.
    pub root: PathBuf,
    /// Its manifest.
    pub manifest: Manifest,
}

impl Corpus {
    /// Opens the corpus unpacked at `root`.
    ///
    /// # Errors
    ///
    /// Returns a message when there is no valid manifest there.
    pub fn open(root: &Path) -> Result<Corpus, String> {
        let path = root.join("manifest.json");
        let manifest = std::fs::read_to_string(&path)
            .map_err(|error| error.to_string())
            .and_then(|text| serde_json::from_str(&text).map_err(|error| error.to_string()))
            .map_err(|error| format!("`{}` is not a corpus: {error}", root.display()))?;
        Ok(Corpus {
            root: root.to_path_buf(),
            manifest,
        })
    }

    /// Where the expectations for `triple` are kept.
    pub fn expected(&self, triple: &str) -> PathBuf {
        self.root.join("expected").join(triple)
    }

    /// Every test in the manifest, read from its file, with no expectations.
    pub fn sources(&self, target: &Target) -> Vec<Test> {
        let root = self.root.join("tests");
        let entries: BTreeMap<&str, &Entry> = self
            .manifest
            .tests
            .iter()
            .map(|entry| (entry.id.as_str(), entry))
            .collect();
        let paths: BTreeSet<&str> = entries.values().map(|entry| entry.path.as_str()).collect();
        let mut tests = Vec::new();
        for path in paths {
            for mut test in suite::load_file(&root, &root.join(path), "oracle", target) {
                if let Some(entry) = entries.get(test.id.as_str()) {
                    test.tier = entry.tier;
                    test.tags = entry.tags.clone();
                    tests.push(test);
                }
            }
        }
        tests
    }

    /// Where the MIR form of a fuzz seed's program is kept.
    pub fn seed(&self, seed: u64) -> PathBuf {
        let name = fuzz::seed_name(seed);
        self.root.join("fuzz").join(format!("{name}.rs"))
    }

    /// Both forms of every fuzz seed in the manifest, written under
    /// `directory`, with no expectations.
    pub fn seed_sources(&self, target: &Target, directory: &Path) -> Vec<Test> {
        let mut tests = Vec::new();
        for seed in &self.manifest.seeds {
            let mir = suite::text(&self.seed(*seed));
            let name = fuzz::seed_name(*seed);
            tests.extend(fuzz::forms(directory, &name, &mir, target).unwrap_or_default());
        }
        tests
    }

    /// The tests the reference gave a verdict on `target`, each expecting
    /// that verdict.
    ///
    /// # Errors
    ///
    /// Returns a message when the corpus has no expectations for `target`.
    pub fn tests(&self, target: &Target) -> Result<Vec<Test>, String> {
        self.expecting(target, self.sources(target))
    }

    /// Both forms of every fuzz seed the reference gave a verdict on
    /// `target`, written under `directory`, each expecting that verdict.
    ///
    /// # Errors
    ///
    /// Returns a message when the corpus has no expectations for `target`.
    pub fn seeds(&self, target: &Target, directory: &Path) -> Result<Vec<Test>, String> {
        self.expecting(target, self.seed_sources(target, directory))
    }

    fn expecting(&self, target: &Target, mut tests: Vec<Test>) -> Result<Vec<Test>, String> {
        let triple = &target.triple;
        let file = self.expected(triple).join("expectations.jsonl");
        let expectations: Vec<Expectation> = from_lines(&file).map_err(|error| {
            let tag = &self.manifest.tag;
            format!("the corpus `{tag}` has no expectations for `{triple}`: {error}")
        })?;
        let mut expected: BTreeMap<String, (BTreeMap<String, Verdict>, f64)> = BTreeMap::new();
        for expectation in expectations {
            let entry = expected.entry(expectation.test).or_default();
            entry
                .0
                .insert(expectation.configuration, expectation.verdict);
            entry.1 += expectation.seconds;
        }
        tests.retain_mut(|test| {
            let found = expected.remove(&test.id);
            let known = found.is_some();
            let (verdicts, seconds) = found.unwrap_or_default();
            test.expected = verdicts;
            test.seconds = seconds;
            known
        });
        Ok(tests)
    }

    /// Every cargo package in the manifest, with no tests expected to
    /// pass. A package is built with optimizations, with nightly features,
    /// in a copy of the whole `packages` directory.
    pub fn package_sources(&self) -> Vec<Project> {
        let root = self.root.join("packages");
        let project = |package: &Package| Project {
            suite: "oracle".to_string(),
            id: package.id.clone(),
            directory: root.join(&package.path),
            root: root.clone(),
            passing: Vec::new(),
            crate_types: Vec::new(),
            tags: package.tags.clone(),
            tier: package.tier,
            seconds: 0.0,
            nightly: true,
            release: true,
        };
        self.manifest.packages.iter().map(project).collect()
    }

    /// The cargo packages the reference built and tested on `triple`, each
    /// expecting the tests that passed there.
    pub fn packages(&self, triple: &str) -> Vec<Project> {
        let file = self.expected(triple).join("packages.jsonl");
        let passing: Vec<Passing> = from_lines(&file).unwrap_or_default();
        let mut packages = self.package_sources();
        packages.retain_mut(|project| {
            let found = passing.iter().find(|entry| entry.package == project.id);
            project.passing = found.map(|entry| entry.tests.clone()).unwrap_or_default();
            project.seconds = found.map_or(0.0, |entry| entry.seconds);
            found.is_some()
        });
        packages
    }

    /// Every script in the manifest that is for `target`, with no time
    /// recorded.
    pub fn script_sources(&self, target: &Target) -> Vec<recipe::Script> {
        let mut scripts = Vec::new();
        for entry in &self.manifest.scripts {
            let directory = self.root.join(&entry.path);
            let text = suite::text(&directory.join(recipe::SCRIPT));
            let props = directives::parse(&text, None, target);
            let mut crate_types = entry.crate_types.clone();
            let more = props.crate_types.iter();
            crate_types.extend(
                more.filter(|kind| !entry.crate_types.contains(kind))
                    .cloned(),
            );
            scripts.extend(props.applicable.then(|| recipe::Script {
                suite: "oracle".to_string(),
                id: entry.id.clone(),
                directory,
                nightly: entry.nightly,
                external_linker: entry.external_linker,
                crate_types,
                needs_unwind: props.needs_unwind,
                tags: entry.tags.clone(),
                tier: entry.tier,
                seconds: 0.0,
            }));
        }
        scripts
    }

    /// The scripts that pass under the reference on `target`.
    pub fn scripts(&self, target: &Target) -> Vec<recipe::Script> {
        let file = self.expected(&target.triple).join("scripts.jsonl");
        let passed: Vec<Passed> = from_lines(&file).unwrap_or_default();
        let mut scripts = self.script_sources(target);
        scripts.retain_mut(|script| {
            let found = passed.iter().find(|entry| entry.script == script.id);
            script.seconds = found.map_or(0.0, |entry| entry.seconds);
            found.is_some()
        });
        scripts
    }

    /// Where the library the scripts are written against is, and how it is
    /// built: in `cache`, fetching what it depends on into the cache.
    /// `None` when the corpus has no scripts.
    pub fn support(&self, cache: &Path, locked: bool, offline: bool) -> Option<Support> {
        let package = self.manifest.support.as_ref();
        package.map(|package| Support {
            package: self.root.join("packages").join(package),
            target: cache.join("run-make-support").join(&self.manifest.tag),
            home: cache.join("cargo-home"),
            locked,
            offline,
        })
    }

    /// The cargo driver for the corpus's packages: `reference`'s cargo
    /// pointed at `candidate`, held to each package's lock file, fetching
    /// what a package depends on into the cache first. `offline` makes that
    /// fetch do with what is in the cache.
    pub fn driver(reference: &Path, candidate: &Compiler, cache: &Path, offline: bool) -> Cargo {
        let mut cargo = Cargo::beside(reference, candidate);
        cargo.locked = true;
        cargo.fetches = true;
        cargo.offline = offline;
        cargo.home = Some(cache.join("cargo-home"));
        cargo
    }

    /// What is quarantined on `triple`.
    ///
    /// # Errors
    ///
    /// Returns a message when the corpus has no expectations for `triple`.
    pub fn quarantine(&self, triple: &str) -> Result<Vec<Quarantine>, String> {
        from_lines(&self.expected(triple).join("quarantine.jsonl"))
    }
}

/// Takes the lock file at `path`, waiting for any other process that holds
/// it. The lock is released when the file is dropped.
///
/// # Panics
///
/// Panics when the file cannot be written.
pub fn lock(path: &Path) -> File {
    scratch::write(path, "");
    let file = File::open(path).expect("the lock file was just written");
    unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
    file
}

/// Where the cache keeps the corpus tagged `tag`.
pub fn cached(environment: &Environment, tag: &str) -> PathBuf {
    environment.cache.join("corpus").join(tag)
}

/// Finds the corpus tagged `tag` with expectations for `triple`: the
/// directory `ASSAY_CORPUS` names, or the cache's copy, which is downloaded
/// first when it is not there. `progress` is told about a download.
///
/// # Errors
///
/// Returns a message when the corpus is not in the cache and cannot be
/// downloaded or unpacked.
///
/// # Panics
///
/// Panics when the cache directory cannot be written.
pub fn resolve(
    environment: &Environment,
    tag: &str,
    triple: &str,
    offline: bool,
    progress: &mut dyn FnMut(&str),
) -> Result<PathBuf, String> {
    if let Some(directory) = &environment.corpus {
        return Ok(directory.clone());
    }
    let home = environment.cache.join("corpus");
    let entry = cached(environment, tag);
    if entry.join(MARKER).exists() {
        return Ok(entry);
    }
    let _lock = lock(&home.join(format!("{tag}.lock")));
    if entry.join(MARKER).exists() {
        return Ok(entry);
    }
    let downloads = home.join("downloads").join(tag);
    let archives = [TESTS_ARCHIVE.to_string(), expectations_archive(triple)];
    for name in &archives {
        let file = downloads.join(name);
        let url = format!("{}/{tag}/{name}", environment.corpus_url);
        let by_hand = format!("download `{url}` to `{}`", file.display());
        if file.exists() {
            continue;
        }
        if offline {
            return Err(format!(
                "the corpus `{tag}` is not in the cache and `--offline` was given; {by_hand}"
            ));
        }
        progress(&format!("downloading {url}\n"));
        http::download(&url, &file).map_err(|error| {
            format!("cannot fetch the corpus `{tag}` for `{triple}`: {error}; or {by_hand}")
        })?;
    }
    let staging = Scratch::inside(&home);
    for name in &archives {
        let file = downloads.join(name);
        archive::unpack(&file, staging.path()).inspect_err(|_| {
            let _ = std::fs::remove_file(&file);
        })?;
    }
    staging.write(MARKER, tag);
    let _ = std::fs::remove_dir_all(&entry);
    std::fs::rename(staging.keep(), &entry).expect("the cache directory is writable");
    let _ = std::fs::remove_dir_all(&downloads);
    let _ = std::fs::remove_dir(home.join("downloads"));
    Ok(entry)
}

/// Describes the corpus tagged `tag`: where it is, what it was built from,
/// and what it holds for `target`.
pub fn status(environment: &Environment, tag: &str, target: &Target) -> String {
    let triple = &target.triple;
    let entry = cached(environment, tag);
    let (place, root) = match &environment.corpus {
        Some(directory) => (
            format!("ASSAY_CORPUS, `{}`", directory.display()),
            Some(directory.clone()),
        ),
        None if entry.join(MARKER).exists() => {
            (format!("the cache, `{}`", entry.display()), Some(entry))
        }
        None => (
            format!(
                "not fetched; `assay corpus fetch` downloads it from {}/{tag}/",
                environment.corpus_url
            ),
            None,
        ),
    };
    let mut text = format!("corpus       {tag}\nsource       {place}\n");
    let Some(root) = root else {
        return text;
    };
    let corpus = match Corpus::open(&root) {
        Ok(corpus) => corpus,
        Err(error) => return format!("{text}problem      {error}\n"),
    };
    let manifest = &corpus.manifest;
    let quick = manifest
        .tests
        .iter()
        .filter(|test| test.tier == Tier::Quick);
    text += &format!(
        "upstream     rust-lang/rust {}\nbuilt by     assay {}\ntests        {} ({} in the quick tier)\npackages     {}\nscripts      {}\n",
        manifest.upstream,
        manifest.assay,
        manifest.tests.len(),
        quick.count(),
        manifest.packages.len(),
        manifest.scripts.len()
    );
    let recorded = corpus.tests(target).and_then(|tests| {
        let quarantine = corpus.quarantine(triple);
        quarantine.map(|quarantine| (tests.len(), quarantine.len()))
    });
    let packages = corpus.packages(triple).len();
    let scripts = corpus.scripts(target).len();
    text += &match recorded {
        Ok((expected, quarantined)) => format!(
            "expectations {expected} tests, {packages} packages and {scripts} scripts on {triple}, {quarantined} quarantine entries\n"
        ),
        Err(error) => format!("expectations {error}\n"),
    };
    text
}

/// Removes every cached corpus other than the one tagged `tag`, and returns
/// what was removed.
pub fn prune(environment: &Environment, tag: &str) -> Vec<PathBuf> {
    let home = environment.cache.join("corpus");
    let entries = std::fs::read_dir(&home).into_iter().flatten().flatten();
    let mut removed: Vec<PathBuf> = entries
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| name != tag && name != format!("{tag}.lock").as_str())
        })
        .collect();
    removed.sort();
    for path in &removed {
        let _ = std::fs::remove_dir_all(path);
        let _ = std::fs::remove_file(path);
    }
    removed
}
