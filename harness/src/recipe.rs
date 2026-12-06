//! `run-make` scripts: tests of what a compiler writes and of the part it
//! takes in a build. Each is a directory holding a script, `rmake.rs`, that
//! drives the compiler and passes or fails. The reference compiles the
//! script against upstream's support library, and the script is pointed at
//! the candidate.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::archive;
use crate::compiler::Compiler;
use crate::outcome::{Outcome, Record};
use crate::process::{self, Exit, Spec};
use crate::scratch::Scratch;
use crate::select::Tier;

/// The configuration results of scripts are filed under.
pub const CONFIGURATION: &str = "script";

/// The name of the script in its directory.
pub const SCRIPT: &str = "rmake.rs";

/// The crate types a script can ask a compiler for by name.
pub const CRATE_TYPES: [&str; 7] = [
    "bin",
    "lib",
    "rlib",
    "dylib",
    "cdylib",
    "staticlib",
    "proc-macro",
];

const CAPTURE: usize = 16 << 20;
const SHOWN: usize = 40;
const FLAGS: &str = "-ffunction-sections -fdata-sections -fPIC";

#[cfg(target_os = "macos")]
const LIBRARY_PATH: &str = "DYLD_LIBRARY_PATH";
#[cfg(not(target_os = "macos"))]
const LIBRARY_PATH: &str = "LD_LIBRARY_PATH";

/// One script.
#[derive(Clone, Debug, PartialEq)]
pub struct Script {
    /// The suite it belongs to.
    pub suite: String,
    /// Its identifier.
    pub id: String,
    /// The directory that holds `rmake.rs` and the files it works on.
    pub directory: PathBuf,
    /// Whether it compiles anything that turns on a nightly feature.
    pub nightly: bool,
    /// Whether it tells the compiler which linker to run, or how.
    pub external_linker: bool,
    /// The crate types it asks the compiler for.
    pub crate_types: Vec<String>,
    /// Whether it depends on unwinding.
    pub needs_unwind: bool,
    /// The names it can be selected by.
    pub tags: Vec<String>,
    /// The smallest tier that runs it.
    pub tier: Tier,
    /// How long the reference took, where that was recorded.
    pub seconds: f64,
}

impl Script {
    /// The name that identifies the script's result.
    pub fn key(&self) -> String {
        format!("{}@{CONFIGURATION}", self.id)
    }
}

/// The crate types `text`, the sources of a script, asks a compiler for.
pub fn crate_types(text: &str) -> Vec<String> {
    let asked = |kind: &str| {
        let forms = [
            format!("crate_type(\"{kind}\")"),
            format!("crate_type = \"{kind}\""),
            format!("crate-type={kind}"),
            format!("crate-type\", \"{kind}\""),
        ];
        forms.iter().any(|form| text.contains(form.as_str()))
    };
    let kinds = CRATE_TYPES.into_iter().filter(|kind| asked(kind));
    kinds.map(str::to_string).collect()
}

/// Where upstream's support library is and how it is built.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Support {
    /// The library's package.
    pub package: PathBuf,
    /// The directory it is built in, which is kept between runs.
    pub target: PathBuf,
    /// The directory cargo keeps fetched sources in.
    pub home: PathBuf,
    /// Whether the package's `Cargo.lock` must be used as it is. Without
    /// this cargo cuts the lock file down to what the library needs.
    pub locked: bool,
    /// Whether cargo must make do with what was fetched before.
    pub offline: bool,
}

fn last(text: &[u8], shown: usize) -> String {
    let text = String::from_utf8_lossy(text);
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(shown)..].join("\n")
}

fn merged(program: &Path, directory: &Path) -> Spec {
    let merged = ["-c", "exec \"$@\" 2>&1", "sh"];
    let program = program.display().to_string();
    Spec::new("sh", directory)
        .arguments(merged)
        .arguments([program])
        .capture(CAPTURE)
}

impl Support {
    /// Builds the library with the reference's cargo, which does nothing
    /// when it is already built, and returns the library with the
    /// directories that hold what it depends on.
    ///
    /// # Errors
    ///
    /// Returns a message when the library does not build.
    pub fn build(&self, reference: &Path) -> Result<(PathBuf, Vec<PathBuf>), String> {
        let spec = merged(&reference.with_file_name("cargo"), &self.package)
            .arguments(["build", "--release"])
            .arguments(self.locked.then_some("--locked"))
            .arguments(self.offline.then_some("--offline"))
            .variable("RUSTC", reference.display().to_string())
            .variable("CARGO_TARGET_DIR", self.target.display().to_string())
            .variable("CARGO_HOME", self.home.display().to_string())
            .variable("CARGO_TERM_COLOR", "never")
            .timeout(Duration::from_secs(1800));
        let output = process::run(&spec);
        if !output.success() {
            return Err(format!(
                "the `run-make` support library does not build (status {}):\n{}",
                output.exit,
                last(&output.stdout, SHOWN)
            ));
        }
        let built = self.target.join("release");
        let inside = |directory: PathBuf| {
            let entries = std::fs::read_dir(directory).into_iter().flatten().flatten();
            entries.map(|entry| entry.path()).collect::<Vec<PathBuf>>()
        };
        let units = inside(built.join("build")).into_iter().flat_map(inside);
        let mut search: Vec<PathBuf> = units.map(|unit| unit.join("out")).collect();
        search.sort();
        Ok((built.join("librun_make_support.rlib"), search))
    }
}

/// How one run of a script ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Attempt {
    /// The script exited with status zero.
    Passed,
    /// The script did anything else, with how it ended and the last of
    /// what it printed.
    Failed(String),
    /// The script ran out of time.
    TimedOut,
    /// The reference did not compile the script.
    Unbuilt(String),
}

/// Everything needed to run scripts against one candidate.
#[derive(Clone, Debug)]
pub struct Recipes {
    /// The reference compiler, which compiles the scripts.
    pub reference: PathBuf,
    /// The candidate, which the scripts drive.
    pub candidate: Compiler,
    /// The support library.
    pub library: PathBuf,
    /// The directories that hold what the support library depends on.
    pub search: Vec<PathBuf>,
    /// The candidate's sysroot.
    pub sysroot: PathBuf,
    /// The directory of the reference's object-file tools.
    pub tools: PathBuf,
    /// How long a script may run.
    pub timeout: Duration,
}

/// Why `candidate` does not run `script`, if it does not.
pub fn skip_reason(candidate: &Compiler, script: &Script) -> Option<String> {
    let has = &candidate.capabilities;
    let missing = script
        .crate_types
        .iter()
        .find(|kind| !has.crate_types.contains(kind));
    let reasons = [
        (
            candidate.templates.is_some(),
            "needs rustc's command line".to_string(),
        ),
        (
            script.nightly && !has.nightly_features,
            "needs the `nightly-features` capability".to_string(),
        ),
        (
            script.external_linker && !has.external_linker,
            "needs the `external-linker` capability".to_string(),
        ),
        (
            script.needs_unwind && !has.unwind,
            "needs the `unwind` capability".to_string(),
        ),
        (
            missing.is_some(),
            format!("needs the crate type `{}`", missing.map_or("", |kind| kind)),
        ),
    ];
    let found = reasons.into_iter().find(|(applies, _)| *applies);
    found.map(|(_, reason)| reason)
}

fn path(path: &Path) -> String {
    let path = if path.components().count() > 1 {
        std::path::absolute(path).unwrap_or(path.to_path_buf())
    } else {
        path.to_path_buf()
    };
    path.display().to_string()
}

impl Recipes {
    /// Builds the support library and asks both compilers where their
    /// sysroots are. A candidate that does not say is taken to sit in the
    /// `bin` directory of its sysroot.
    ///
    /// # Errors
    ///
    /// Returns a message when the support library does not build.
    pub fn prepare(
        reference: &Path,
        candidate: &Compiler,
        support: &Support,
    ) -> Result<Recipes, String> {
        let (library, search) = support.build(reference)?;
        let said = |compiler: &Compiler| {
            let asked = compiler.invoke(Path::new("."), false);
            let printed = process::run(&asked.arguments(["--print", "sysroot"]));
            let named = String::from_utf8_lossy(&printed.stdout).trim().to_string();
            (printed.success() && !named.is_empty()).then(|| PathBuf::from(named))
        };
        let beside = Path::new(&path(&candidate.path)).to_path_buf();
        let beside = beside.parent().and_then(Path::parent);
        let triple = &candidate.target.triple;
        let tools = said(&Compiler::new(reference)).unwrap_or_default();
        Ok(Recipes {
            reference: reference.to_path_buf(),
            candidate: candidate.clone(),
            library,
            search,
            sysroot: said(candidate)
                .or(beside.map(Path::to_path_buf))
                .unwrap_or_default(),
            tools: tools.join("lib").join("rustlib").join(triple).join("bin"),
            timeout: Duration::from_secs(600),
        })
    }

    /// The command that runs the compiled script `program` in `directory`:
    /// the candidate as `RUSTC`, the system's C compilers, and the
    /// reference's object-file tools. The script is run directly, since a
    /// shell in between would drop the library path on macOS.
    pub fn command(&self, script: &Script, program: &Path, directory: &Path) -> Spec {
        let triple = &self.candidate.target.triple;
        let library = |sysroot: &Path| sysroot.join("lib").display().to_string();
        let target = |sysroot: &Path| sysroot.join("lib").join("rustlib").join(triple);
        let variables = [
            ("RUSTC", path(&self.candidate.path)),
            ("TARGET", triple.clone()),
            ("LD_LIB_PATH_ENVVAR", LIBRARY_PATH.to_string()),
            (LIBRARY_PATH, library(&self.sysroot)),
            ("HOST_RUSTC_DYLIB_PATH", library(&self.sysroot)),
            (
                "TARGET_EXE_DYLIB_PATH",
                target(&self.sysroot).join("lib").display().to_string(),
            ),
            ("LLVM_BIN_DIR", self.tools.display().to_string()),
            ("LLVM_COMPONENTS", String::new()),
            ("CC", "cc".to_string()),
            ("CXX", "c++".to_string()),
            ("AR", "ar".to_string()),
            ("CC_DEFAULT_FLAGS", FLAGS.to_string()),
            ("CXX_DEFAULT_FLAGS", FLAGS.to_string()),
            ("PYTHON", "python3".to_string()),
        ];
        let nightly = script.nightly.then(|| ("RUSTC_BOOTSTRAP", "1".to_string()));
        let mut spec = Spec::new(program, directory)
            .capture(CAPTURE)
            .timeout(self.timeout);
        for (name, value) in variables.into_iter().chain(nightly) {
            spec = spec.variable(name, value);
        }
        spec
    }

    /// Compiles `script` with the reference and runs it against the
    /// candidate, in a copy of its directory under `scratch`. Returns how
    /// that ended and a command that runs the script again.
    ///
    /// # Panics
    ///
    /// Panics when `scratch` cannot be written.
    pub fn attempt(&self, script: &Script, scratch: &Path) -> (Attempt, String) {
        let program = scratch.join("rmake");
        let directory = scratch.join("rmake_out");
        let writable = "temporary storage can be written";
        std::fs::create_dir_all(&directory).expect(writable);
        let files = archive::files(&script.directory);
        for file in files.iter().filter(|file| *file != Path::new(SCRIPT)) {
            let target = directory.join(file);
            std::fs::create_dir_all(target.parent().unwrap_or(&directory))
                .and_then(|()| std::fs::copy(script.directory.join(file), &target))
                .expect(writable);
        }
        let search = self.search.iter();
        let search = search.map(|directory| format!("-Ldependency={}", directory.display()));
        let compile = merged(&self.reference, scratch)
            .arguments(["--edition=2024".to_string(), "-o".to_string()])
            .arguments([program.display().to_string()])
            .arguments(search)
            .arguments(["--extern".to_string()])
            .arguments([format!("run_make_support={}", self.library.display())])
            .arguments([script.directory.join(SCRIPT).display().to_string()])
            .timeout(self.timeout);
        let run = self.command(script, &program, &directory);
        let variables = run.environment.iter();
        let variables = variables.filter(|(name, _)| !process::INHERITED.contains(&name.as_str()));
        let variables = variables.map(|(name, value)| process::quote(&format!("{name}={value}")));
        let command = format!(
            "cd {} && {} {}",
            process::quote(&directory.display().to_string()),
            variables.collect::<Vec<String>>().join(" "),
            process::quote(&program.display().to_string())
        );
        let compiled = process::run(&compile);
        if !compiled.success() {
            let detail = format!(
                "the reference did not compile the script (status {}):\n{}",
                compiled.exit,
                last(&compiled.stdout, SHOWN)
            );
            return (Attempt::Unbuilt(detail), command);
        }
        let ran = process::run(&run);
        let attempt = match ran.exit {
            Exit::Code(0) => Attempt::Passed,
            Exit::Timeout => Attempt::TimedOut,
            exit => Attempt::Failed(format!(
                "the script did not pass (status {exit}):\n{}",
                last(&[ran.stdout, ran.stderr].concat(), SHOWN)
            )),
        };
        (attempt, command)
    }

    /// Runs `script` against the candidate. A script that fails is run
    /// again to see whether the failure is stable, and what it worked on is
    /// kept.
    pub fn run(&self, script: &Script) -> Record {
        let started = Instant::now();
        let scratch = Scratch::new();
        let (first, command) = self.attempt(script, scratch.path());
        let (outcome, detail) = match first {
            Attempt::Passed => (Outcome::Pass, String::new()),
            Attempt::Unbuilt(detail) => (Outcome::Infra, detail),
            Attempt::TimedOut => (Outcome::Timeout, "the script ran out of time".to_string()),
            Attempt::Failed(detail) => {
                let again = self.attempt(script, Scratch::new().path()).0;
                let stable = again != Attempt::Passed;
                let outcome = [Outcome::Flaky, Outcome::Fail][usize::from(stable)];
                let prefix = ["the script failed, then passed\n", ""][usize::from(stable)];
                (outcome, format!("{prefix}{detail}"))
            }
        };
        if outcome.is_failure() {
            scratch.keep();
        }
        record(
            script,
            outcome,
            detail,
            command,
            started.elapsed().as_secs_f64(),
        )
    }
}

fn record(
    script: &Script,
    outcome: Outcome,
    detail: String,
    command: String,
    seconds: f64,
) -> Record {
    Record {
        suite: script.suite.clone(),
        test: script.id.clone(),
        configuration: CONFIGURATION.to_string(),
        outcome,
        detail,
        command,
        seconds,
    }
}

/// The result of `script` for `candidate`: a skip when the candidate lacks
/// something the script needs, a harness error when the support library
/// could not be made ready, and otherwise what running it gives.
pub fn judge(recipes: &Result<Recipes, String>, candidate: &Compiler, script: &Script) -> Record {
    let unrun = |outcome, detail: String| record(script, outcome, detail, String::new(), 0.0);
    match (skip_reason(candidate, script), recipes) {
        (Some(reason), _) => unrun(Outcome::Skip, reason),
        (None, Err(error)) => unrun(Outcome::Infra, error.clone()),
        (None, Ok(recipes)) => recipes.run(script),
    }
}
