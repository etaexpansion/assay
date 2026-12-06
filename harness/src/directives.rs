//! The header directives and error annotations of a test file, in the syntax
//! the official compiler's `tests/ui` uses.

/// What a test asks of the compiler and of the program it builds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Type checking must fail.
    CheckFail,
    /// A full build must fail.
    BuildFail,
    /// Type checking must succeed.
    CheckPass,
    /// A full build must succeed.
    BuildPass,
    /// The program must run and exit with status zero.
    RunPass,
    /// The program must run and exit with a failure status.
    RunFail,
    /// The program must run and be killed by a signal.
    RunCrash,
}

impl Mode {
    /// Whether the program is built and run.
    pub fn runs(self) -> bool {
        matches!(self, Mode::RunPass | Mode::RunFail | Mode::RunCrash)
    }

    /// Whether the compiler stops after type checking.
    pub fn checks_only(self) -> bool {
        matches!(self, Mode::CheckFail | Mode::CheckPass)
    }

    /// Whether the compiler must reject the test.
    pub fn rejects(self) -> bool {
        matches!(self, Mode::CheckFail | Mode::BuildFail)
    }
}

/// The target a test is being run for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// The target triple.
    pub triple: String,
}

impl Target {
    /// The target `assay` itself was built for.
    pub fn host() -> Target {
        Target {
            triple: env!("ASSAY_TARGET").to_string(),
        }
    }

    fn names(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self.triple.split('-').collect();
        names.push(&self.triple);
        names.extend(["unix", "64bit", "stable", "dist"]);
        if names.contains(&"darwin") {
            names.push("macos");
        }
        if names.contains(&"linux") {
            names.push("elf");
        }
        names
    }
}

/// Everything a test file's directives say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Props {
    /// The test mode. A file that names none must fail type checking.
    pub mode: Mode,
    /// The edition, when the test pins one.
    pub edition: Option<String>,
    /// The names of the test's revisions.
    pub revisions: Vec<String>,
    /// Extra compiler flags.
    pub compile_flags: Vec<String>,
    /// Arguments for the compiled program.
    pub run_flags: Vec<String>,
    /// Environment variables for the compiled program.
    pub exec_env: Vec<(String, String)>,
    /// Environment variables for the compiler.
    pub rustc_env: Vec<(String, String)>,
    /// Auxiliary crates to build first and make available with `-L`.
    pub aux_builds: Vec<String>,
    /// Auxiliary crates to build first and pass with `--extern name=`.
    pub aux_crates: Vec<(String, String)>,
    /// Auxiliary procedural macro crates.
    pub proc_macros: Vec<String>,
    /// The exit status a `run-fail` test expects.
    pub failure_status: Option<i32>,
    /// Whether the test depends on unwinding.
    pub needs_unwind: bool,
    /// Crate types the test needs the compiler to produce.
    pub crate_types: Vec<String>,
    /// Whether the file is support code for another test and not a test.
    pub auxiliary: bool,
    /// Whether an auxiliary crate chooses its own crate type.
    pub no_prefer_dynamic: bool,
    /// Whether the automatic `--check-cfg` is left out.
    pub no_auto_check_cfg: bool,
    /// Whether the test applies to the target.
    pub applicable: bool,
    /// The lines that annotations say carry an error, starting from 1.
    pub error_lines: Vec<usize>,
    /// Directives `assay` does not honor. A test with any is not usable.
    pub unsupported: Vec<String>,
}

impl Props {
    /// Whether the compile flags set the option `-C key`.
    pub fn pins(&self, key: &str) -> bool {
        let prefix = format!("{key}=");
        self.compile_flags.iter().any(|flag| {
            flag.strip_prefix("-C")
                .unwrap_or(flag)
                .starts_with(prefix.as_str())
        })
    }

    /// Whether the test turns on a language feature that only a nightly
    /// compiler accepts.
    pub fn uses_features(source: &str) -> bool {
        !features(source).is_empty()
    }
}

/// The language features a file turns on with `#![feature(...)]`.
pub fn features(source: &str) -> Vec<String> {
    let word = |character: char| character.is_alphanumeric() || character == '_';
    let mut found = Vec::new();
    let mut rest = source;
    while let Some(start) = rest.find("#![") {
        let line = rest[..start].rsplit('\n').next().unwrap_or_default();
        let body = &rest[start + "#![".len()..];
        let mut depth = 1usize;
        let closes = |character: char| {
            match character {
                '[' => depth += 1,
                ']' => depth -= 1,
                _ => {}
            }
            depth == 0
        };
        let attribute = &body[..body.find(closes).unwrap_or(body.len())];
        let gates = attribute.starts_with("feature(") || attribute.starts_with("cfg_attr(");
        if line.trim().is_empty() && gates {
            for (at, _) in attribute.match_indices("feature(") {
                let list = &attribute[at + "feature(".len()..];
                let names = list[..list.find(')').unwrap_or(list.len())].split(',');
                let names = names.map(str::trim).filter(|name| !name.is_empty());
                if !attribute[..at].ends_with(word) {
                    found.extend(names.map(str::to_string));
                }
            }
        }
        rest = &body[attribute.len()..];
    }
    found
}

const MODES: [(&str, Mode); 7] = [
    ("check-fail", Mode::CheckFail),
    ("build-fail", Mode::BuildFail),
    ("check-pass", Mode::CheckPass),
    ("build-pass", Mode::BuildPass),
    ("run-pass", Mode::RunPass),
    ("run-fail", Mode::RunFail),
    ("run-crash", Mode::RunCrash),
];

const IGNORED: [&str; 21] = [
    "run-rustfix",
    "rustfix-only-machine-applicable",
    "reference",
    "error-pattern",
    "regex-error-pattern",
    "normalize-stderr",
    "normalize-stderr-32bit",
    "normalize-stderr-64bit",
    "normalize-stdout",
    "dont-require-annotations",
    "dont-check-compiler-stderr",
    "dont-check-compiler-stdout",
    "dont-check-failure-status",
    "check-run-results",
    "check-stdout",
    "stderr-per-bitwidth",
    "force-host",
    "unused-revision-names",
    "forbid-output",
    "min-llvm-version",
    "compare-output-by-lines",
];

const NEEDS_MET: [&str; 9] = [
    "threads",
    "subprocess",
    "dynamic-linking",
    "target-std",
    "asm-support",
    "relocation-model-pic",
    "symlink",
    "run-enabled",
    "deterministic-layouts",
];

const VALUE_FLAGS: [&str; 15] = [
    "--edition",
    "--cfg",
    "--check-cfg",
    "--crate-type",
    "--crate-name",
    "--cap-lints",
    "--force-warn",
    "--allow",
    "--warn",
    "--deny",
    "--forbid",
    "-A",
    "-W",
    "-D",
    "-F",
];

const CODEGEN_OPTIONS: [&str; 12] = [
    "opt-level",
    "panic",
    "debug-assertions",
    "overflow-checks",
    "debuginfo",
    "codegen-units",
    "strip",
    "prefer-dynamic",
    "force-unwind-tables",
    "symbol-mangling-version",
    "extra-filename",
    "metadata",
];

/// Reads the directives and annotations of `source` as they apply to one
/// revision on one target. With no revision, directives restricted to a
/// revision are left out.
pub fn parse(source: &str, revision: Option<&str>, target: &Target) -> Props {
    let mut props = Props {
        mode: Mode::CheckFail,
        edition: None,
        revisions: Vec::new(),
        compile_flags: Vec::new(),
        run_flags: Vec::new(),
        exec_env: Vec::new(),
        rustc_env: Vec::new(),
        aux_builds: Vec::new(),
        aux_crates: Vec::new(),
        proc_macros: Vec::new(),
        failure_status: None,
        needs_unwind: false,
        crate_types: Vec::new(),
        auxiliary: false,
        no_prefer_dynamic: false,
        no_auto_check_cfg: false,
        applicable: true,
        error_lines: Vec::new(),
        unsupported: Vec::new(),
    };
    let mut previous = 0;
    for (index, line) in source.lines().enumerate() {
        if let Some(directive) = line.trim_start().strip_prefix("//@") {
            if let Some(directive) = for_revision(directive.trim_start(), revision) {
                apply(&mut props, directive.trim(), target);
            }
        } else if let Some((line, error)) = annotated_line(line, index + 1, previous, revision) {
            previous = line;
            if error && line != 0 && !props.error_lines.contains(&line) {
                props.error_lines.push(line);
            }
        }
    }
    if !flags_allowed(&props.compile_flags) {
        props.unsupported.push("compile-flags".to_string());
    }
    props
}

fn for_revision<'a>(text: &'a str, revision: Option<&str>) -> Option<&'a str> {
    let Some(bracketed) = text.strip_prefix('[') else {
        return Some(text);
    };
    let (names, rest) = bracketed.split_once(']')?;
    names
        .split(',')
        .any(|name| Some(name.trim()) == revision)
        .then_some(rest)
}

fn apply(props: &mut Props, directive: &str, target: &Target) {
    let end = directive
        .find(|character: char| !(character.is_ascii_alphanumeric() || "-_".contains(character)))
        .unwrap_or(directive.len());
    let name = &directive[..end];
    let value = directive[end..].trim_start_matches(':').trim();
    let pair = |separator| {
        value
            .split_once(separator)
            .map(|(left, right): (&str, &str)| (left.trim().to_string(), right.trim().to_string()))
    };
    if let Some((_, mode)) = MODES.iter().find(|(known, _)| *known == name) {
        props.mode = *mode;
    } else if IGNORED.contains(&name) || name == "ignore-pass" {
    } else if name == "ignore-auxiliary" {
        props.auxiliary = true;
    } else if name == "ignore-target" {
        props.applicable &= !names_target(value, target);
    } else if name == "only-target" {
        props.applicable &= names_target(value, target);
    } else if let Some(condition) = name.strip_prefix("ignore-") {
        props.applicable &= !holds(condition, target);
    } else if let Some(condition) = name.strip_prefix("only-") {
        props.applicable &= holds(condition, target);
    } else if name == "needs-unwind" {
        props.needs_unwind = true;
    } else if name == "needs-crate-type" {
        props
            .crate_types
            .extend(value.split(',').map(|kind| kind.trim().to_string()));
    } else if let Some(need) = name.strip_prefix("needs-") {
        props.applicable &= NEEDS_MET.contains(&need) || need == "target-has-atomic";
    } else if name == "edition" {
        props.edition = value.split("..").next().map(str::to_string);
    } else if name == "revisions" {
        props
            .revisions
            .extend(value.split_whitespace().map(str::to_string));
    } else if name == "compile-flags" {
        props.compile_flags.extend(split_flags(value));
    } else if name == "run-flags" {
        props.run_flags.extend(split_flags(value));
    } else if name == "aux-build" {
        props.aux_builds.push(value.to_string());
    } else if name == "proc-macro" {
        props.proc_macros.push(value.to_string());
    } else if name == "no-prefer-dynamic" {
        props.no_prefer_dynamic = true;
    } else if name == "no-auto-check-cfg" {
        props.no_auto_check_cfg = true;
    } else if name == "failure-status" && value.parse::<i32>().is_ok() {
        props.failure_status = value.parse().ok();
    } else if let ("exec-env", Some(variable)) = (name, pair('=')) {
        props.exec_env.push(variable);
    } else if let ("rustc-env", Some(variable)) = (name, pair('=')) {
        props.rustc_env.push(variable);
    } else if let ("aux-crate", Some(krate)) = (name, pair('=')) {
        if krate.0.contains(':') {
            props.unsupported.push(name.to_string());
        }
        props.aux_crates.push(krate);
    } else {
        props.unsupported.push(name.to_string());
    }
}

fn names_target(value: &str, target: &Target) -> bool {
    value
        .split_whitespace()
        .any(|word| target.triple.contains(word))
}

fn holds(condition: &str, target: &Target) -> bool {
    condition == "test" || target.names().contains(&condition)
}

/// Splits a directive's value into flags. Single quotes group words.
pub fn split_flags(value: &str) -> Vec<String> {
    let mut flags = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut started = false;
    for character in value.chars() {
        if character == '\'' {
            quoted = !quoted;
            started = true;
        } else if character.is_whitespace() && !quoted {
            if started {
                flags.push(std::mem::take(&mut current));
            }
            started = false;
        } else {
            current.push(character);
            started = true;
        }
    }
    if started {
        flags.push(current);
    }
    flags
}

/// Whether every flag is one a test may pass to the compiler.
pub fn flags_allowed(flags: &[String]) -> bool {
    let mut flags = flags.iter().map(String::as_str);
    while let Some(flag) = flags.next() {
        let codegen = |option: &str| {
            let key = option.split('=').next().unwrap_or(option);
            CODEGEN_OPTIONS.contains(&key)
        };
        let allowed = if VALUE_FLAGS.contains(&flag) {
            flags.next().is_some()
        } else if flag == "-C" {
            flags.next().is_some_and(codegen)
        } else if let Some(option) = flag.strip_prefix("-C") {
            codegen(option)
        } else {
            ["-O", "-g", "--test"].contains(&flag)
                || VALUE_FLAGS.iter().any(|known| {
                    flag.strip_prefix(known).is_some_and(|rest| {
                        rest.starts_with('=') || (known.len() == 2 && !rest.is_empty())
                    })
                })
        };
        if !allowed {
            return false;
        }
    }
    true
}

fn annotated_line(
    line: &str,
    number: usize,
    previous: usize,
    revision: Option<&str>,
) -> Option<(usize, bool)> {
    let mut search = line;
    while let Some(position) = search.find("//") {
        search = &search[position + 2..];
        let Some(marker) = for_revision(search, revision) else {
            continue;
        };
        let Some(marker) = marker.strip_prefix('~') else {
            continue;
        };
        let adjusted = marker.trim_start_matches(['^', 'v', '|', '?']);
        let adjustment = &marker[..marker.len() - adjusted.len()];
        let distance = adjustment.len();
        let target = match adjustment.chars().next() {
            None => number,
            Some('^') => number.saturating_sub(distance),
            Some('v') => number + distance,
            Some('|') => previous,
            Some(_) => 0,
        };
        return Some((target, adjusted.trim_start().starts_with("ERROR")));
    }
    None
}
