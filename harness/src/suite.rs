//! Single-file tests: how they are found on disk, which configurations each
//! runs under, and what verdict each one states.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::directives::{self, Mode, Props, Target};
use crate::outcome::Verdict;
use crate::process::Exit;
use crate::select::Tier;

/// One way of building a test.
#[derive(Debug, PartialEq, Eq)]
pub struct Configuration {
    /// The name used in results and baselines.
    pub name: &'static str,
    /// The optimization level.
    pub opt_level: u8,
    /// Whether panics abort instead of unwinding.
    pub abort: bool,
}

/// Every configuration. The first is the one the quick tier uses.
pub static CONFIGURATIONS: [Configuration; 4] = [
    Configuration {
        name: "opt0",
        opt_level: 0,
        abort: false,
    },
    Configuration {
        name: "opt3",
        opt_level: 3,
        abort: false,
    },
    Configuration {
        name: "opt0-abort",
        opt_level: 0,
        abort: true,
    },
    Configuration {
        name: "opt3-abort",
        opt_level: 3,
        abort: true,
    },
];

/// The signal a program that aborts is killed by.
pub const ABORT_SIGNAL: i32 = libc::SIGABRT;

/// One test, which is one revision of one file.
#[derive(Clone, Debug, PartialEq)]
pub struct Test {
    /// The suite it belongs to.
    pub suite: String,
    /// Its identifier: the suite, the path without its extension, and the
    /// revision if it has one.
    pub id: String,
    /// The file.
    pub path: PathBuf,
    /// The revision.
    pub revision: Option<String>,
    /// Its directives.
    pub props: Props,
    /// Whether it, or an auxiliary crate it builds, turns on a nightly
    /// feature.
    pub nightly: bool,
    /// Whether it is written in custom MIR.
    pub custom_mir: bool,
    /// The names it can be selected by.
    pub tags: Vec<String>,
    /// The smallest tier that runs it.
    pub tier: Tier,
    /// The verdict expected under each configuration it has one for.
    pub expected: BTreeMap<String, Verdict>,
    /// How long the reference took, where that was recorded.
    pub seconds: f64,
}

impl Test {
    /// The configurations the test's directives allow.
    pub fn configurations(&self) -> Vec<&'static Configuration> {
        let props = &self.props;
        let one_level = props.mode.checks_only()
            || props.pins("opt-level")
            || props.compile_flags.iter().any(|flag| flag == "-O");
        let aborts = props.mode == Mode::RunPass && !props.needs_unwind && !props.pins("panic");
        CONFIGURATIONS
            .iter()
            .filter(|configuration| !(one_level && configuration.opt_level != 0))
            .filter(|configuration| aborts || !configuration.abort)
            .collect()
    }

    /// The verdict the test's own directives state, with the stdout kept in
    /// the file beside it.
    pub fn stated(&self) -> Verdict {
        let exit = match self.props.mode {
            Mode::CheckFail | Mode::BuildFail => return Verdict::Rejected,
            Mode::CheckPass | Mode::BuildPass => return Verdict::Accepted,
            Mode::RunPass => Exit::Code(0),
            Mode::RunFail => Exit::Code(self.props.failure_status.unwrap_or(101)),
            Mode::RunCrash => Exit::Signal(ABORT_SIGNAL),
        };
        let shared = self.path.with_extension("stdout");
        let own = self
            .revision
            .as_ref()
            .map(|revision| self.path.with_extension(format!("{revision}.stdout")));
        let stdout = own
            .and_then(|path| std::fs::read(path).ok())
            .or_else(|| std::fs::read(shared).ok())
            .unwrap_or_default();
        Verdict::Ran { exit, stdout }
    }

    /// Expects the stated verdict under every configuration the test allows.
    pub fn expect_stated(&mut self) {
        let stated = self.stated();
        self.expected = self
            .configurations()
            .into_iter()
            .map(|configuration| (configuration.name.to_string(), stated.clone()))
            .collect();
    }
}

/// Every `.rs` file under `root`, sorted, leaving out auxiliary directories
/// and cargo packages.
///
/// # Errors
///
/// Returns a message when `root` cannot be read.
pub fn sources(root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut found = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        let entries = std::fs::read_dir(&directory)
            .map_err(|error| format!("cannot read `{}`: {error}", directory.display()))?;
        for path in entries.flatten().map(|entry| entry.path()) {
            let auxiliary = path.file_name().is_some_and(|name| name == "auxiliary");
            if path.is_dir() {
                if !auxiliary && !path.join("Cargo.toml").exists() {
                    pending.push(path);
                }
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                found.push(path);
            }
        }
    }
    found.sort();
    Ok(found)
}

/// Reads the text of a test file. Bytes that are not UTF-8 are replaced.
pub fn text(path: &Path) -> String {
    String::from_utf8_lossy(&std::fs::read(path).unwrap_or_default()).into_owned()
}

/// The text of every auxiliary crate the test at `path` builds, and of the
/// ones those build in turn.
pub fn support(path: &Path, props: &Props, target: &Target) -> String {
    let directory = path.parent().unwrap_or(Path::new(".")).join("auxiliary");
    let named = props.aux_crates.iter().map(|(_, file)| file);
    let files = props
        .aux_builds
        .iter()
        .chain(named)
        .chain(&props.proc_macros);
    let mut pending: Vec<PathBuf> = files.map(|file| directory.join(file)).collect();
    let mut seen = Vec::new();
    let mut found = String::new();
    while let Some(file) = pending.pop() {
        if seen.contains(&file) {
            continue;
        }
        let source = text(&file);
        let own = directives::parse(&source, None, target);
        let named = own.aux_crates.iter().map(|(_, file)| file);
        let files = own.aux_builds.iter().chain(named).chain(&own.proc_macros);
        pending.extend(files.map(|file| directory.join(file)));
        found.push_str(&source);
        found.push('\n');
        seen.push(file);
    }
    found
}

/// Loads the tests in one file: one per revision, or one if it has none.
/// A file marked as support code for other tests yields nothing.
pub fn load_file(root: &Path, path: &Path, suite: &str, target: &Target) -> Vec<Test> {
    let source = text(path);
    let shared = directives::parse(&source, None, target);
    if shared.auxiliary {
        return Vec::new();
    }
    let relative = path.strip_prefix(root).unwrap_or(path).with_extension("");
    let name = relative.to_string_lossy().replace('\\', "/");
    let mut tags: Vec<String> = relative
        .parent()
        .into_iter()
        .flat_map(Path::components)
        .map(|component| component.as_os_str().to_string_lossy().into_owned())
        .collect();
    tags.insert(0, suite.to_string());
    let revisions: Vec<Option<String>> = if shared.revisions.is_empty() {
        vec![None]
    } else {
        shared.revisions.iter().cloned().map(Some).collect()
    };
    revisions
        .into_iter()
        .map(|revision| {
            let props = directives::parse(&source, revision.as_deref(), target);
            let mut tags = tags.clone();
            tags.extend(
                props
                    .edition
                    .iter()
                    .map(|edition| format!("edition-{edition}")),
            );
            let suffix = revision.iter().map(|revision| format!("#{revision}"));
            let support = support(path, &props, target);
            Test {
                suite: suite.to_string(),
                id: format!("{suite}/{name}{}", suffix.collect::<String>()),
                path: path.to_path_buf(),
                revision,
                props,
                nightly: Props::uses_features(&source) || Props::uses_features(&support),
                custom_mir: source.contains("custom_mir"),
                tags,
                tier: Tier::Quick,
                expected: BTreeMap::new(),
                seconds: 0.0,
            }
        })
        .collect()
}

/// Loads every test under `root`, each expecting the verdict it states.
///
/// # Errors
///
/// Returns a message when `root` cannot be read, or when a test uses a
/// directive `assay` does not honor.
pub fn load_stated(root: &Path, suite: &str, target: &Target) -> Result<Vec<Test>, String> {
    let mut tests = Vec::new();
    for path in sources(root)? {
        for mut test in load_file(root, &path, suite, target) {
            if let Some(directive) = test.props.unsupported.first() {
                return Err(format!(
                    "`{}` uses the unsupported directive `{directive}`",
                    path.display()
                ));
            }
            test.expect_stated();
            tests.push(test);
        }
    }
    Ok(tests)
}
