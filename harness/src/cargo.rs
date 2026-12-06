//! The cargo driver: builds and tests a cargo package with the candidate,
//! through the reference's cargo, and judges the package's tests one by one.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::compiler::Compiler;
use crate::outcome::{Outcome, Record};
use crate::process::{self, Exit, Output, Spec};
use crate::sandbox::Sandbox;
use crate::scratch::Scratch;
use crate::select::Tier;
use crate::{archive, suite};

/// The file in a package's directory that lists the tests expected to pass,
/// one to a line, as [`results`] names them.
pub const PASSING: &str = "passing.txt";

/// The configuration most cargo packages are built under, as results name
/// it.
pub const CONFIGURATION: &str = "dev";
/// The configuration of a package built with optimizations.
pub const RELEASE: &str = "release";

const CAPTURE: usize = 64 << 20;
const SHOWN: usize = 40;
const DOC: &str = "doc:";
const FETCH: &str = "cargo fetch";

/// A cargo package, or a workspace of them, with the tests it must pass.
#[derive(Clone, Debug, PartialEq)]
pub struct Project {
    /// The suite it belongs to.
    pub suite: String,
    /// Its identifier: the suite and the directory's path within it.
    pub id: String,
    /// The directory that holds its `Cargo.toml`.
    pub directory: PathBuf,
    /// The directory that is copied to build it: its own, or one above it
    /// that also holds files the package reaches for.
    pub root: PathBuf,
    /// The tests that pass under the reference.
    pub passing: Vec<String>,
    /// The crate types its manifests ask the compiler for by name.
    pub crate_types: Vec<String>,
    /// The names it can be selected by.
    pub tags: Vec<String>,
    /// The smallest tier that runs it.
    pub tier: Tier,
    /// How long the reference took, where that was recorded.
    pub seconds: f64,
    /// Whether it uses nightly features.
    pub nightly: bool,
    /// Whether it is built with optimizations.
    pub release: bool,
}

impl Project {
    /// The configuration it is built under, as results name it.
    pub fn configuration(&self) -> &'static str {
        [CONFIGURATION, RELEASE][usize::from(self.release)]
    }

    /// The name that identifies the package's own result.
    pub fn key(&self) -> String {
        format!("{}@{}", self.id, self.configuration())
    }
}

fn crate_types(directory: &Path) -> Vec<String> {
    let mut kinds = BTreeSet::new();
    let manifests = archive::files(directory);
    let manifests = manifests
        .iter()
        .filter(|file| file.file_name().is_some_and(|name| name == "Cargo.toml"));
    for file in manifests {
        let text = suite::text(&directory.join(file));
        let manifest: toml::Table = toml::from_str(&text).unwrap_or_default();
        let library = manifest.get("lib").and_then(toml::Value::as_table);
        let setting = |name: &str| library.and_then(|library| library.get(name));
        if setting("proc-macro").and_then(toml::Value::as_bool) == Some(true) {
            kinds.insert("proc-macro".to_string());
        }
        let named = setting("crate-type").and_then(toml::Value::as_array);
        let named = named.into_iter().flatten().filter_map(toml::Value::as_str);
        kinds.extend(named.map(str::to_string));
    }
    kinds.into_iter().collect()
}

/// The cargo projects under `root`: every directory that holds both a
/// `Cargo.toml` and a list of passing tests.
pub fn projects(root: &Path, suite: &str) -> Vec<Project> {
    let lists = archive::files(root).into_iter().filter(|file| {
        file.file_name().is_some_and(|name| name == PASSING)
            && root.join(file).with_file_name("Cargo.toml").exists()
    });
    lists
        .map(|list| {
            let relative = list.parent().unwrap_or(Path::new(""));
            let directory = root.join(relative);
            let listed = suite::text(&root.join(&list));
            let passing = listed.lines().map(str::trim);
            let id = format!("{suite}/{}", relative.display());
            Project {
                suite: suite.to_string(),
                tags: id.split('/').map(str::to_string).collect(),
                id,
                passing: passing
                    .filter(|line| !line.is_empty())
                    .map(str::to_string)
                    .collect(),
                crate_types: crate_types(&directory),
                root: directory.clone(),
                directory,
                tier: Tier::Quick,
                seconds: 0.0,
                nightly: false,
                release: false,
            }
        })
        .collect()
}

/// What one test did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// It passed.
    Passed,
    /// It failed.
    Failed,
    /// It was not run because it is marked as ignored.
    Ignored,
}

fn unit(line: &str) -> Option<String> {
    if let Some(name) = line.strip_prefix("Doc-tests ") {
        return Some(format!("{DOC}{name}"));
    }
    let rest = line.strip_prefix("Running ")?;
    let rest = rest.strip_prefix("unittests ").unwrap_or(rest);
    let (source, binary) = rest.strip_suffix(')')?.rsplit_once(" (")?;
    let file = binary.rsplit('/').next().unwrap_or(binary);
    let stem = file.rsplit_once('-').map_or(file, |(stem, _)| stem);
    Some(format!("{stem}:{source}"))
}

/// Reads what every test did from the output of `cargo test`, standard error
/// included.
///
/// A test is named `<unit>::<test>`. The unit of a test binary is
/// `<binary>:<source file>`, as in `demo:src/lib.rs`, and the unit of a
/// package's doc tests is `doc:<package>`. A test binary that does not use
/// the standard harness is one test, `<unit>::main`, which passes when the
/// binary exits with status zero.
pub fn results(output: &str) -> BTreeMap<String, Status> {
    struct Unit {
        name: String,
        harness: bool,
        failed: bool,
    }
    fn close(unit: Option<Unit>, results: &mut BTreeMap<String, Status>) {
        for unit in unit.into_iter().filter(|unit| !unit.harness) {
            let status = [Status::Passed, Status::Failed][usize::from(unit.failed)];
            results.insert(format!("{}::main", unit.name), status);
        }
    }
    let mut results = BTreeMap::new();
    let mut current: Option<Unit> = None;
    for line in output.lines() {
        if let Some(name) = unit(line.trim()) {
            let started = Unit {
                name,
                harness: false,
                failed: false,
            };
            close(current.replace(started), &mut results);
            continue;
        }
        let Some(unit) = &mut current else {
            continue;
        };
        let test = line.strip_prefix("test ");
        let test = test.and_then(|rest| rest.rsplit_once(" ..."));
        unit.harness |= line.starts_with("running ") || line.starts_with("test result: ");
        unit.failed |= line.starts_with("error: test failed");
        if let Some((test, word)) = test {
            let word = word.trim_start();
            let word = word.split(|character: char| !character.is_alphabetic());
            let status = match word.into_iter().next() {
                Some("ok") => Status::Passed,
                Some("ignored") => Status::Ignored,
                _ => Status::Failed,
            };
            results.insert(format!("{}::{test}", unit.name), status);
        }
    }
    close(current, &mut results);
    results
}

/// What building and testing a package came to.
#[derive(Clone, Debug, PartialEq)]
pub struct Tested {
    /// The cargo command that did not finish, and how it ended. `None` when
    /// the package was built and its tests were run.
    pub stopped: Option<(&'static str, Exit)>,
    /// What each test did.
    pub tests: BTreeMap<String, Status>,
    /// What cargo printed last.
    pub log: String,
}

impl Tested {
    /// The cargo command that did not finish, how it ended, and the last
    /// `shown` lines it printed. `None` when the package was built and its
    /// tests were run.
    pub fn failure(&self, shown: usize) -> Option<String> {
        let (command, exit) = self.stopped.as_ref()?;
        let lines: Vec<&str> = self.log.lines().collect();
        let last = lines[lines.len().saturating_sub(shown)..].join("\n");
        Some(format!(
            "`{command}` did not finish (status {exit})\n{last}"
        ))
    }
}

/// The reference's cargo, pointed at the candidate.
#[derive(Clone, Debug)]
pub struct Cargo {
    /// The reference's `cargo`.
    pub program: PathBuf,
    /// The reference's `rustdoc`, which hands doc tests to the candidate.
    pub rustdoc: PathBuf,
    /// The candidate.
    pub candidate: Compiler,
    /// How many compilations cargo may run at once.
    pub jobs: usize,
    /// How long each cargo command may take.
    pub timeout: Duration,
    /// Whether doc tests are run.
    pub doc_tests: bool,
    /// Whether the package's `Cargo.lock` must be used as it is.
    pub locked: bool,
    /// Whether cargo first fetches what the package depends on.
    pub fetches: bool,
    /// Whether that fetch must make do with what was fetched before.
    pub offline: bool,
    /// The directory cargo keeps fetched sources in, in place of its own.
    pub home: Option<PathBuf>,
    /// Environment variables for cargo and everything it runs.
    pub environment: Vec<(String, String)>,
    /// What confines cargo and everything it runs. The temporary copy is
    /// added to what it may write.
    pub sandbox: Option<Sandbox>,
}

fn program(path: &Path) -> String {
    let path = if path.components().count() > 1 {
        std::path::absolute(path).unwrap_or(path.to_path_buf())
    } else {
        path.to_path_buf()
    };
    path.display().to_string()
}

fn copy(from: &Path, to: &Path) {
    let files = archive::files(from);
    for file in files.iter().filter(|file| !file.starts_with("target")) {
        let target = to.join(file);
        std::fs::create_dir_all(target.parent().unwrap_or(to))
            .and_then(|()| std::fs::copy(from.join(file), &target))
            .expect("temporary storage can be written");
    }
}

impl Cargo {
    /// The cargo and rustdoc that sit beside the reference compiler, driving
    /// `candidate` with one job and without doc tests.
    pub fn beside(reference: &Path, candidate: &Compiler) -> Cargo {
        Cargo {
            program: reference.with_file_name("cargo"),
            rustdoc: reference.with_file_name("rustdoc"),
            candidate: candidate.clone(),
            jobs: 1,
            timeout: Duration::from_secs(1800),
            doc_tests: false,
            locked: false,
            fetches: false,
            offline: false,
            home: None,
            environment: Vec::new(),
            sandbox: None,
        }
    }

    fn invoke(&self, scratch: &Scratch, project: &Project, arguments: &[&str]) -> Output {
        let inside = |name: &str| scratch.path().join(name).display().to_string();
        let within = project.directory.strip_prefix(&project.root);
        let within = scratch
            .path()
            .join("package")
            .join(within.unwrap_or(Path::new("")));
        let merged = ["-c", "exec \"$@\" 2>&1", "sh"];
        let mut spec = Spec::new("sh", within)
            .arguments(merged)
            .arguments([self.program.display().to_string()])
            .arguments(arguments.iter().copied())
            .arguments(self.locked.then_some("--locked"))
            .variable("RUSTC", program(&self.candidate.path))
            .variable("RUSTDOC", inside("rustdoc"))
            .variable("CARGO_TARGET_DIR", inside("target"))
            .variable("CARGO_TERM_COLOR", "never")
            .variable("CARGO_BUILD_JOBS", self.jobs.to_string())
            .timeout(self.timeout)
            .capture(CAPTURE);
        let home = self.home.iter().map(|home| {
            let home = home.display().to_string();
            ("CARGO_HOME".to_string(), home)
        });
        let nightly = project
            .nightly
            .then(|| ("RUSTC_BOOTSTRAP".to_string(), "1".to_string()));
        let variables = home.chain(nightly).chain(self.environment.iter().cloned());
        for (name, value) in variables {
            spec = spec.variable(&name, value);
        }
        if let Some(sandbox) = &self.sandbox {
            let mut sandbox = sandbox.clone();
            sandbox.write.push(scratch.path().to_path_buf());
            let confined = spec
                .variable("HOME", inside("home"))
                .variable("TMPDIR", inside("tmp"));
            spec = sandbox.wrap(confined);
        }
        process::run(&spec)
    }

    fn command(&self, scratch: &Scratch, project: &Project, arguments: &[&str]) -> Output {
        let mut arguments = arguments.to_vec();
        arguments.extend(["--workspace", "--offline"]);
        arguments.extend(project.release.then_some("--release"));
        self.invoke(scratch, project, &arguments)
    }

    fn copied(project: &Project) -> Scratch {
        let scratch = Scratch::new();
        copy(&project.root, &scratch.path().join("package"));
        scratch.write("home/.keep", "");
        scratch.write("tmp/.keep", "");
        scratch
    }

    /// Runs one cargo command on `project` with the candidate, in a
    /// temporary copy where nothing is built yet, and returns what cargo
    /// left behind. Its standard output holds everything cargo printed.
    ///
    /// # Panics
    ///
    /// Panics when the copy cannot be written to temporary storage.
    pub fn build(&self, project: &Project, arguments: &[&str]) -> Output {
        self.command(&Cargo::copied(project), project, arguments)
    }

    /// Builds `project` with the candidate and runs its tests, in a
    /// temporary copy.
    ///
    /// # Panics
    ///
    /// Panics when the copy cannot be written to temporary storage.
    pub fn test(&self, project: &Project) -> Tested {
        let scratch = Cargo::copied(project);
        let wrapper = format!(
            "#!/bin/sh\nRUSTC_BOOTSTRAP=1 exec {} \"$@\" -Zunstable-options --test-builder {}\n",
            process::quote(&self.rustdoc.display().to_string()),
            process::quote(&program(&self.candidate.path))
        );
        let wrapper = scratch.write("rustdoc", wrapper);
        let executable = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(&wrapper, executable).expect("the file was just written");
        let text = |output: &Output| String::from_utf8_lossy(&output.stdout).into_owned();
        let stopped = |command: &'static str, output: &Output| Tested {
            stopped: Some((command, output.exit.clone())),
            tests: BTreeMap::new(),
            log: text(output),
        };
        if self.fetches {
            let offline = self.offline.then_some("--offline");
            let arguments: Vec<&str> = ["fetch"].into_iter().chain(offline).collect();
            let output = self.invoke(&scratch, project, &arguments);
            if !output.success() {
                return stopped(FETCH, &output);
            }
        }
        let builds: [(&'static str, &[&str]); 2] = [
            ("cargo build", &["build"]),
            ("cargo test --no-run", &["test", "--no-run", "--tests"]),
        ];
        for (command, arguments) in builds {
            let output = self.command(&scratch, project, arguments);
            if !output.success() {
                return stopped(command, &output);
            }
        }
        let ran = self.command(&scratch, project, &["test", "--no-fail-fast", "--tests"]);
        if !matches!(ran.exit, Exit::Code(_)) {
            return stopped("cargo test", &ran);
        }
        let mut log = text(&ran);
        if self.doc_tests {
            let documented = self.command(&scratch, project, &["test", "--no-fail-fast", "--doc"]);
            log.push_str(&text(&documented));
        }
        Tested {
            stopped: None,
            tests: results(&log),
            log,
        }
    }

    /// Why the candidate cannot build `project`, if it cannot.
    pub fn skip_reason(&self, project: &Project) -> Option<String> {
        let has = &self.candidate.capabilities;
        if !has.cargo {
            return Some("needs the `cargo` capability".to_string());
        }
        if project.nightly && !has.nightly_features {
            return Some("needs the `nightly-features` capability".to_string());
        }
        let missing = project
            .crate_types
            .iter()
            .find(|kind| !has.crate_types.contains(kind));
        missing.map(|kind| format!("needs the `{kind}` crate type"))
    }

    /// Builds and tests `project` with the candidate. The first result is
    /// the package's own: whether it and its tests were built. When they
    /// were, one result follows for each test the project expects to pass.
    /// Doc tests are judged only when they are run.
    pub fn run(&self, project: &Project) -> Vec<Record> {
        let command = format!(
            "cd {} && {}RUSTC={} {} test --workspace --offline{}",
            process::quote(&project.directory.display().to_string()),
            ["", "RUSTC_BOOTSTRAP=1 "][usize::from(project.nightly)],
            process::quote(&program(&self.candidate.path)),
            process::quote(&self.program.display().to_string()),
            ["", " --release"][usize::from(project.release)]
        );
        let record = |test: String, outcome, detail: String, seconds| Record {
            suite: project.suite.clone(),
            test,
            configuration: project.configuration().to_string(),
            outcome,
            detail,
            command: command.clone(),
            seconds,
        };
        let own = |outcome, detail| vec![record(project.id.clone(), outcome, detail, 0.0)];
        if let Some(reason) = self.skip_reason(project) {
            return own(Outcome::Skip, reason);
        }
        let manifest = project.directory.join("Cargo.toml");
        if let Some(missing) = [&self.program, &manifest]
            .into_iter()
            .find(|path| !path.exists())
        {
            return own(
                Outcome::Infra,
                format!("`{}` does not exist", missing.display()),
            );
        }
        let started = Instant::now();
        let tested = self.test(project);
        let seconds = started.elapsed().as_secs_f64();
        if let Some((command, exit)) = &tested.stopped {
            let outcome = match exit {
                _ if *command == FETCH => Outcome::Infra,
                Exit::Timeout => Outcome::Timeout,
                _ => Outcome::Fail,
            };
            let detail = tested.failure(SHOWN).unwrap_or_default();
            return vec![record(project.id.clone(), outcome, detail, seconds)];
        }
        let mut records = vec![record(
            project.id.clone(),
            Outcome::Pass,
            String::new(),
            seconds,
        )];
        let judged = project
            .passing
            .iter()
            .filter(|name| self.doc_tests || !name.starts_with(DOC));
        for name in judged {
            let (outcome, detail) = match tested.tests.get(name) {
                Some(Status::Passed) => (Outcome::Pass, ""),
                Some(Status::Failed) => (Outcome::Fail, "the test fails"),
                Some(Status::Ignored) => (Outcome::Fail, "the test is ignored"),
                None => (Outcome::Fail, "the test did not run"),
            };
            let test = format!("{}::{name}", project.id);
            records.push(record(test, outcome, detail.to_string(), 0.0));
        }
        records
    }
}
