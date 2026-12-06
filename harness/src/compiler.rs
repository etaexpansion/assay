//! The candidate compiler: what it can do, how a test is put to it, and what
//! it made of the test.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

use crate::directives::{self, Mode, Props, Target};
use crate::outcome::{Outcome, Verdict};
use crate::process::{self, Exit, Output, Spec};
use crate::suite::{self, Configuration, Test};

#[cfg(target_os = "macos")]
const DYNAMIC_LIBRARY: &str = "dylib";
#[cfg(not(target_os = "macos"))]
const DYNAMIC_LIBRARY: &str = "so";

/// What a candidate has declared it supports.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case", default, deny_unknown_fields)]
pub struct Capabilities {
    /// It can be trusted to reject invalid programs.
    pub reject: bool,
    /// Cargo can drive it.
    pub cargo: bool,
    /// It reports errors with line numbers in rustc's JSON format.
    pub error_lines: bool,
    /// Panics can unwind.
    pub unwind: bool,
    /// It accepts nightly features.
    pub nightly_features: bool,
    /// It accepts functions written in custom MIR.
    pub custom_mir: bool,
    /// It honors `-C linker` and the flags that go with it.
    pub external_linker: bool,
    /// The crate types it can produce.
    pub crate_types: Vec<String>,
}

impl Default for Capabilities {
    fn default() -> Capabilities {
        let crate_types = ["bin", "lib", "rlib", "proc-macro", "staticlib", "cdylib"];
        Capabilities {
            reject: true,
            cargo: true,
            error_lines: false,
            unwind: true,
            nightly_features: false,
            custom_mir: false,
            external_linker: true,
            crate_types: crate_types.map(str::to_string).to_vec(),
        }
    }
}

/// The exit status that means rustc itself failed.
pub const CRASH_STATUS: i32 = 101;

fn crash_statuses() -> Vec<i32> {
    vec![CRASH_STATUS]
}

/// How a compiler that does not take rustc's command line is run: the
/// arguments that check a file and the arguments that build it.
///
/// An argument may hold `{source}`, the file, `{output}`, the program to
/// write, `{edition}`, the edition the test asks for or 2015, and
/// `{opt-level}`, the optimization level.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Templates {
    /// The arguments that type check `{source}`.
    pub check: Vec<String>,
    /// The arguments that build `{source}` into the program `{output}`.
    pub build: Vec<String>,
    /// The exit statuses that mean the compiler itself failed. Any other
    /// status but zero means it rejected the program.
    #[serde(default = "crash_statuses")]
    pub crash_status: Vec<i32>,
}

impl Templates {
    fn template(&self, mode: Mode) -> &[String] {
        if mode.checks_only() {
            &self.check
        } else {
            &self.build
        }
    }

    /// What is wrong with the templates, if anything: each must name the
    /// file, and the one that builds must name the program.
    pub fn problem(&self) -> Option<String> {
        let lacks =
            |template: &[String], hole: &str| !template.iter().any(|word| word.contains(hole));
        let needed = [
            (lacks(&self.check, "{source}"), "`check` needs `{source}`"),
            (lacks(&self.build, "{source}"), "`build` needs `{source}`"),
            (lacks(&self.build, "{output}"), "`build` needs `{output}`"),
        ];
        let found = needed.into_iter().find(|(missing, _)| *missing);
        found.map(|(_, problem)| problem.to_string())
    }

    /// Why these commands cannot put `test` to the compiler under
    /// `configuration`, if they cannot: the test needs something only
    /// rustc's command line can say, or something the commands have no
    /// place for.
    pub fn refusal(&self, test: &Test, configuration: &Configuration) -> Option<String> {
        let props = &test.props;
        let template = self.template(props.mode);
        let takes = |hole: &str| template.iter().any(|word| word.contains(hole));
        let plain = props.compile_flags.is_empty()
            && props.rustc_env.is_empty()
            && test.revision.is_none()
            && !configuration.abort;
        let reasons = [
            (!plain, "needs rustc's command line"),
            (
                props.edition.is_some() && !takes("{edition}"),
                "needs an edition, and the candidate's commands take none",
            ),
            (
                configuration.opt_level != 0 && !takes("{opt-level}"),
                "needs an optimization level, and the candidate's commands take none",
            ),
        ];
        let found = reasons.into_iter().find(|(applies, _)| *applies);
        found.map(|(_, reason)| reason.to_string())
    }

    /// The arguments that put `test` to the compiler under `configuration`,
    /// with the program written into `scratch`.
    pub fn arguments(
        &self,
        test: &Test,
        configuration: &Configuration,
        scratch: &Path,
    ) -> Vec<String> {
        let props = &test.props;
        let edition = props.edition.clone().unwrap_or("2015".to_string());
        let filled = |word: &String| {
            word.replace("{source}", &test.path.display().to_string())
                .replace("{output}", &scratch.join("program").display().to_string())
                .replace("{edition}", &edition)
                .replace("{opt-level}", &configuration.opt_level.to_string())
        };
        self.template(props.mode).iter().map(filled).collect()
    }
}

/// A compiler: one that takes rustc's command line, unless it has
/// templates for its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Compiler {
    /// Where it is, as a path or as a name to find on `PATH`.
    pub path: PathBuf,
    /// Its own command line, when it does not take rustc's.
    pub templates: Option<Templates>,
    /// What it supports.
    pub capabilities: Capabilities,
    /// The target it compiles for.
    pub target: Target,
    /// How long one compilation may take.
    pub compile_timeout: Duration,
    /// How long one compiled program may run.
    pub run_timeout: Duration,
}

/// What happened when a test was put to the compiler.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Observation {
    /// The compiler reached a verdict.
    Verdict(Verdict),
    /// The compiler rejected the test without an error on any annotated line.
    Unmarked,
    /// The compiler died.
    Crash(String),
    /// The compiler or the program ran out of time.
    Timeout(String),
    /// The compiler could not be started.
    Infra(String),
}

/// An observation and the command line that reproduces it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Evaluation {
    /// What happened.
    pub observation: Observation,
    /// The commands that were run.
    pub command: String,
}

impl Compiler {
    /// A compiler at `path` with the default capabilities and time limits.
    pub fn new(path: impl Into<PathBuf>) -> Compiler {
        Compiler {
            path: path.into(),
            templates: None,
            capabilities: Capabilities::default(),
            target: Target::host(),
            compile_timeout: Duration::from_secs(120),
            run_timeout: Duration::from_secs(60),
        }
    }

    /// Why this compiler does not run `test` under `configuration`, if it
    /// does not.
    pub fn skip_reason(&self, test: &Test, configuration: &Configuration) -> Option<String> {
        let props = &test.props;
        let has = &self.capabilities;
        let mut needed: Vec<&str> = props.crate_types.iter().map(String::as_str).collect();
        if !props.proc_macros.is_empty() {
            needed.push("proc-macro");
        }
        if !props.aux_builds.is_empty() || !props.aux_crates.is_empty() {
            needed.push("rlib");
        }
        let missing = needed
            .into_iter()
            .find(|kind| !has.crate_types.iter().any(|known| known == kind));
        let unwinds = props.mode.runs() && (props.needs_unwind || !configuration.abort);
        let templates = self.templates.as_ref();
        let refusal = templates.and_then(|templates| templates.refusal(test, configuration));
        let reasons = [
            (!props.applicable, "is not for this target".to_string()),
            (
                props.mode.rejects() && !has.reject,
                "needs the `reject` capability".to_string(),
            ),
            (
                test.custom_mir && !has.custom_mir,
                "needs the `custom-mir` capability".to_string(),
            ),
            (
                test.nightly && !test.custom_mir && !has.nightly_features,
                "needs the `nightly-features` capability".to_string(),
            ),
            (
                unwinds && !has.unwind,
                "needs the `unwind` capability".to_string(),
            ),
            (
                missing.is_some(),
                format!("needs the crate type `{}`", missing.unwrap_or_default()),
            ),
            (refusal.is_some(), refusal.clone().unwrap_or_default()),
        ];
        reasons
            .into_iter()
            .find(|(applies, _)| *applies)
            .map(|(_, reason)| reason)
    }

    fn crashes(&self) -> Vec<i32> {
        let own = self.templates.as_ref();
        own.map_or_else(crash_statuses, |templates| templates.crash_status.clone())
    }

    /// A compiler invocation in `directory`.
    pub fn invoke(&self, directory: &Path, nightly: bool) -> Spec {
        let spec = Spec::new(&self.path, directory).timeout(self.compile_timeout);
        if nightly {
            spec.variable("RUSTC_BOOTSTRAP", "1")
        } else {
            spec
        }
    }

    /// Puts `test` to the compiler under `configuration`, working in
    /// `scratch`.
    pub fn observe(
        &self,
        test: &Test,
        configuration: &Configuration,
        scratch: &Path,
    ) -> Evaluation {
        let mut command = String::new();
        let observation = self.attempt(test, configuration, scratch, &mut command);
        Evaluation {
            observation,
            command,
        }
    }

    fn attempt(
        &self,
        test: &Test,
        configuration: &Configuration,
        scratch: &Path,
        command: &mut String,
    ) -> Observation {
        let props = &test.props;
        let directory = test.path.parent().unwrap_or(Path::new("."));
        let mut externs = Vec::new();
        if let Err(observation) = self.auxiliaries(
            props,
            directory,
            scratch,
            test.nightly,
            &mut externs,
            command,
        ) {
            return observation;
        }
        let marked = self.capabilities.error_lines && !props.error_lines.is_empty();
        let mut arguments = match &self.templates {
            Some(templates) => templates.arguments(test, configuration, scratch),
            None => self.arguments(test, configuration, scratch),
        };
        arguments.extend(externs);
        if marked {
            arguments.push("--error-format=json".to_string());
        }
        arguments.extend(props.compile_flags.iter().cloned());
        let mut spec = self.invoke(scratch, test.nightly).arguments(arguments);
        for (name, value) in &props.rustc_env {
            spec = spec.variable(name, value);
        }
        *command = spec.display();
        let output = process::run(&spec);
        if let Some(observation) = failure(&output, &self.crashes()) {
            let rejected = observation == Observation::Verdict(Verdict::Rejected);
            let on_marked_line = error_lines(&output.stderr)
                .iter()
                .any(|line| props.error_lines.contains(line));
            return if rejected && marked && !on_marked_line {
                Observation::Unmarked
            } else {
                observation
            };
        }
        if !props.mode.runs() {
            return Observation::Verdict(Verdict::Accepted);
        }
        let mut program = Spec::new(scratch.join("program"), scratch)
            .arguments(props.run_flags.iter().cloned())
            .timeout(self.run_timeout);
        program
            .environment
            .retain(|(name, _)| name == "PATH" || name == "TMPDIR");
        program = program.variable("RUST_TEST_THREADS", "1");
        for (name, value) in &props.exec_env {
            program = program.variable(name, value);
        }
        *command = format!("{command} && {}", program.display());
        let output = process::run(&program);
        let harness = props.compile_flags.iter().any(|flag| flag == "--test");
        let stdout = if harness {
            untimed(&output.stdout)
        } else {
            output.stdout
        };
        match output.exit {
            Exit::Timeout => Observation::Timeout("the program ran out of time".to_string()),
            exit => Observation::Verdict(Verdict::Ran { exit, stdout }),
        }
    }

    fn arguments(&self, test: &Test, configuration: &Configuration, scratch: &Path) -> Vec<String> {
        let props = &test.props;
        let normalize = |revision: &String| revision.to_lowercase().replace('-', "_");
        let mut arguments = vec![test.path.display().to_string()];
        arguments.extend(
            props
                .edition
                .iter()
                .map(|edition| format!("--edition={edition}")),
        );
        arguments.push(format!("-Copt-level={}", configuration.opt_level));
        if configuration.abort {
            arguments.push("-Cpanic=abort".to_string());
        }
        if props.mode != Mode::RunPass {
            arguments.extend(["-A", "unused", "-W", "unused_attributes"].map(str::to_string));
        }
        let allowed = [
            "internal_features",
            "incomplete_features",
            "unused_parens",
            "unused_braces",
        ];
        arguments.extend(
            allowed
                .iter()
                .flat_map(|lint| ["-A".to_string(), lint.to_string()]),
        );
        arguments.extend(
            test.revision
                .iter()
                .flat_map(|revision| ["--cfg".to_string(), normalize(revision)]),
        );
        if !props.no_auto_check_cfg {
            let names: Vec<String> = ["test".to_string(), "FALSE".to_string()]
                .into_iter()
                .chain(props.revisions.iter().map(normalize))
                .collect();
            arguments.extend([
                "--check-cfg".to_string(),
                format!("cfg({})", names.join(",")),
            ]);
        }
        if props.mode.runs() {
            arguments.extend([
                "-o".to_string(),
                scratch.join("program").display().to_string(),
            ]);
        } else {
            let output = scratch.join("output").display().to_string();
            arguments.extend(["--out-dir".to_string(), output]);
        }
        if props.mode.checks_only() {
            arguments.push("--emit=metadata".to_string());
        }
        let auxiliary = scratch.join("auxiliary");
        if auxiliary.exists() {
            arguments.extend(["-L".to_string(), auxiliary.display().to_string()]);
        }
        arguments
    }

    fn auxiliaries(
        &self,
        props: &Props,
        directory: &Path,
        scratch: &Path,
        nightly: bool,
        externs: &mut Vec<String>,
        command: &mut String,
    ) -> Result<(), Observation> {
        let output = scratch.join("auxiliary");
        let stem = |file: &String| {
            let name = Path::new(file).file_stem().unwrap_or_default();
            name.to_string_lossy().replace('-', "_")
        };
        let unnamed = props.aux_builds.iter().map(|file| (file, None, "lib"));
        let named = props
            .aux_crates
            .iter()
            .map(|(name, file)| (file, Some(name.clone()), "lib"));
        let macros = props
            .proc_macros
            .iter()
            .map(|file| (file, Some(stem(file)), "proc-macro"));
        for (file, name, kind) in unnamed.chain(named).chain(macros) {
            let path = directory.join("auxiliary").join(file);
            let own = directives::parse(&suite::text(&path), None, &self.target);
            self.auxiliaries(&own, directory, scratch, nightly, &mut Vec::new(), command)?;
            let _ = std::fs::create_dir_all(&output);
            let mut arguments = vec![path.display().to_string()];
            arguments.extend(
                own.edition
                    .iter()
                    .map(|edition| format!("--edition={edition}")),
            );
            arguments.extend(["-L".to_string(), output.display().to_string()]);
            if !own.no_prefer_dynamic || kind == "proc-macro" {
                arguments.extend(["--crate-type".to_string(), kind.to_string()]);
            }
            match name {
                None => arguments.extend(["--out-dir".to_string(), output.display().to_string()]),
                Some(name) => {
                    let extension = if kind == "lib" {
                        "rlib"
                    } else {
                        DYNAMIC_LIBRARY
                    };
                    let artifact = output.join(format!("lib{}.{extension}", stem(file)));
                    let artifact = artifact.display().to_string();
                    externs.extend(["--extern".to_string(), format!("{name}={artifact}")]);
                    arguments.extend(["-o".to_string(), artifact]);
                }
            }
            arguments.extend(own.compile_flags.iter().cloned());
            let spec = self.invoke(scratch, nightly).arguments(arguments);
            *command = spec.display();
            if let Some(observation) = failure(&process::run(&spec), &self.crashes()) {
                return Err(observation);
            }
        }
        Ok(())
    }
}

/// What a compiler's exit says went wrong, or `None` if it succeeded. An
/// exit with one of the statuses in `crashes` means the compiler itself
/// failed.
pub fn failure(output: &Output, crashes: &[i32]) -> Option<Observation> {
    match &output.exit {
        Exit::Code(0) => None,
        Exit::Code(status) if crashes.contains(status) => Some(Observation::Crash(format!(
            "the compiler exited with status {status}"
        ))),
        Exit::Code(_) => Some(Observation::Verdict(Verdict::Rejected)),
        Exit::Signal(signal) => Some(Observation::Crash(format!(
            "the compiler was killed by signal {signal}"
        ))),
        Exit::Timeout => Some(Observation::Timeout(
            "the compiler ran out of time".to_string(),
        )),
        Exit::Unstarted(reason) => Some(Observation::Infra(format!(
            "the compiler could not be started: {reason}"
        ))),
    }
}

/// What a program built with `--test` printed, without the time the test
/// harness says each summary took: a `test result: ` line ends before its
/// `; finished in `.
pub fn untimed(stdout: &[u8]) -> Vec<u8> {
    const SUMMARY: &[u8] = b"test result: ";
    const TIME: &[u8] = b"; finished in ";
    let mut steady = Vec::with_capacity(stdout.len());
    for line in stdout.split_inclusive(|byte| *byte == b'\n') {
        let time = line
            .windows(TIME.len())
            .position(|window| window == TIME)
            .filter(|_| line.starts_with(SUMMARY));
        match time {
            Some(end) => {
                steady.extend_from_slice(&line[..end]);
                steady.extend(line.ends_with(b"\n").then_some(b'\n'));
            }
            None => steady.extend_from_slice(line),
        }
    }
    steady
}

/// The lines on which a compiler's JSON diagnostics place an error: the
/// line of each error's primary span and, when that span is inside a macro,
/// the line of every macro call it came through.
pub fn error_lines(stderr: &[u8]) -> Vec<usize> {
    let text = String::from_utf8_lossy(stderr);
    let messages = text
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|message| message["level"] == "error");
    let mut lines = Vec::new();
    for message in messages {
        let spans = message["spans"].as_array().into_iter().flatten();
        for span in spans.filter(|span| span["is_primary"] == true) {
            let mut frame = Some(span);
            while let Some(span) = frame {
                lines.extend(span["line_start"].as_u64().map(|line| line as usize));
                frame = span.get("expansion").and_then(|call| call.get("span"));
            }
        }
    }
    lines
}

/// Compares what was observed with what was expected.
pub fn judge(expected: &Verdict, observation: &Observation) -> (Outcome, String) {
    match observation {
        Observation::Verdict(found) if found == expected => (Outcome::Pass, String::new()),
        Observation::Verdict(found) => (
            Outcome::Fail,
            format!("expected: {expected}\n   found: {found}"),
        ),
        Observation::Unmarked => (
            Outcome::Fail,
            "rejected, but with no error on an annotated line".to_string(),
        ),
        Observation::Crash(reason) => (Outcome::Crash, reason.clone()),
        Observation::Timeout(reason) => (Outcome::Timeout, reason.clone()),
        Observation::Infra(reason) => (Outcome::Infra, reason.clone()),
    }
}
