//! Recording: running the reference over a corpus's tests to learn the
//! verdict each one expects, and quarantining the tests that cannot be
//! trusted to have one.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;

use crate::cargo::{Cargo, Project, Status};
use crate::compiler::{Compiler, Observation};
use crate::corpus::{Expectation, Passed, Passing, Quarantine};
use crate::directives::{Mode, Props};
use crate::outcome::Verdict;
use crate::process::Exit;
use crate::recipe::{Attempt, Recipes, Script};
use crate::scratch::Scratch;
use crate::suite::{self, Configuration, Test};
use crate::{fuzz, schedule};

/// The reason for a test whose source depends on unspecified behavior.
pub const UNSPECIFIED: &str = "depends on unspecified behavior";
/// The reason for a test the reference judged differently twice.
pub const UNSTABLE: &str = "two recordings differ";
/// The reason for a test the reference does not judge the way its
/// directives say.
pub const DISAGREES: &str = "the reference disagrees with the directives";
/// The detail for a test the reference rejects with no error on a line the
/// test annotates.
pub const UNMARKED: &str = "the reference's errors are on no annotated line";
/// The reason for a test the reference could not judge.
pub const BROKEN: &str = "the reference reached no verdict";
/// The reason for a test whose behavior depends on the optimization level.
pub const OPT_LEVELS: &str = "differs between optimization levels";

/// The reason for a test whose program prints where its source is.
pub const PLACED: &str = "prints where its source is";

/// The reason for a fuzz seed whose two forms the reference does not give
/// one verdict.
pub const FORMS: &str = "the forms of a fuzz seed differ";

/// What recording found.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Recorded {
    /// The verdicts.
    pub expectations: Vec<Expectation>,
    /// What has none, and why.
    pub quarantine: Vec<Quarantine>,
    /// The tests of each cargo package that pass.
    pub packages: Vec<Passing>,
    /// The `run-make` scripts that pass.
    pub scripts: Vec<Passed>,
}

/// The reference at `path`, as a compiler that supports everything, held to
/// the lines a test annotates.
pub fn reference(path: &Path) -> Compiler {
    let mut compiler = Compiler::new(path);
    compiler.capabilities.error_lines = true;
    compiler.capabilities.nightly_features = true;
    compiler.capabilities.custom_mir = true;
    compiler.capabilities.crate_types.push("dylib".to_string());
    compiler
}

/// Whether `verdict` is what a test's directives say must happen.
pub fn claimed(props: &Props, verdict: &Verdict) -> bool {
    match (props.mode, verdict) {
        (Mode::CheckFail | Mode::BuildFail, Verdict::Rejected)
        | (Mode::CheckPass | Mode::BuildPass, Verdict::Accepted) => true,
        (Mode::RunPass, Verdict::Ran { exit, .. }) => *exit == Exit::Code(0),
        (Mode::RunFail, Verdict::Ran { exit, .. }) => {
            *exit == Exit::Code(props.failure_status.unwrap_or(101))
        }
        (Mode::RunCrash, Verdict::Ran { exit, .. }) => matches!(exit, Exit::Signal(_)),
        _ => false,
    }
}

fn judge(
    props: &Props,
    place: &str,
    first: Observation,
    second: &Observation,
) -> Result<Verdict, (&'static str, String)> {
    let placed = |stdout: &[u8]| String::from_utf8_lossy(stdout).contains(place);
    match first {
        first if first != *second => Err((UNSTABLE, format!("{first:?}, then {second:?}"))),
        Observation::Verdict(Verdict::Ran { stdout, .. }) if placed(&stdout) => {
            Err((PLACED, format!("its output names `{place}`")))
        }
        Observation::Verdict(verdict) if claimed(props, &verdict) => Ok(verdict),
        Observation::Verdict(verdict) => {
            Err((DISAGREES, format!("the reference's verdict: {verdict}")))
        }
        Observation::Unmarked => Err((DISAGREES, UNMARKED.to_string())),
        other => Err((BROKEN, format!("{other:?}"))),
    }
}

/// Records one test: every configuration it allows is put to the reference
/// twice.
///
/// The whole test is quarantined when its source contains one of the
/// `unspecified` markers, or when an unwinding configuration is unstable,
/// prints the directory the test is in, disagrees with the directives, or
/// reaches no verdict, or when the unwinding configurations disagree with
/// each other. An aborting
/// configuration with one of those problems is quarantined alone.
pub fn record_test(reference: &Compiler, test: &Test, unspecified: &[String]) -> Recorded {
    let quarantine =
        |configuration: Option<&Configuration>, reason: &str, detail: String| Quarantine {
            test: test.id.clone(),
            configuration: configuration.map(|configuration| configuration.name.to_string()),
            reason: reason.to_string(),
            detail,
        };
    let whole = |reason: &str, detail: String| Recorded {
        quarantine: vec![quarantine(None, reason, detail)],
        ..Recorded::default()
    };
    let source = suite::text(&test.path);
    if let Some(marker) = unspecified
        .iter()
        .find(|marker| source.contains(marker.as_str()))
    {
        return whole(UNSPECIFIED, format!("the source mentions `{marker}`"));
    }
    let file = std::path::absolute(&test.path).unwrap_or(test.path.clone());
    let place = file.parent().unwrap_or(&file).display().to_string();
    let mut recorded = Recorded::default();
    let mut verdicts: Vec<(&Configuration, Verdict, f64)> = Vec::new();
    for configuration in test.configurations() {
        if reference.skip_reason(test, configuration).is_some() {
            continue;
        }
        let started = Instant::now();
        let first = reference.observe(test, configuration, Scratch::new().path());
        let seconds = started.elapsed().as_secs_f64();
        let second = reference.observe(test, configuration, Scratch::new().path());
        match judge(&test.props, &place, first.observation, &second.observation) {
            Ok(verdict) => verdicts.push((configuration, verdict, seconds)),
            Err((reason, detail)) if configuration.abort => {
                recorded
                    .quarantine
                    .push(quarantine(Some(configuration), reason, detail));
            }
            Err((reason, detail)) => return whole(reason, detail),
        }
    }
    let differ = |abort: bool| {
        let mut group = verdicts.iter().filter(|entry| entry.0.abort == abort);
        let first = group.next().map(|entry| &entry.1);
        group.any(|entry| Some(&entry.1) != first)
    };
    if differ(false) {
        return whole(OPT_LEVELS, String::new());
    }
    if differ(true) {
        for (configuration, ..) in verdicts.iter().filter(|entry| entry.0.abort) {
            recorded
                .quarantine
                .push(quarantine(Some(configuration), OPT_LEVELS, String::new()));
        }
        verdicts.retain(|entry| !entry.0.abort);
    }
    let expectation =
        |(configuration, verdict, seconds): (&Configuration, Verdict, f64)| Expectation {
            test: test.id.clone(),
            configuration: configuration.name.to_string(),
            verdict,
            seconds,
        };
    recorded.expectations = verdicts.into_iter().map(expectation).collect();
    recorded
}

const SHOWN: usize = 20;

/// Records one cargo package: the reference builds and tests it twice, and
/// the tests that pass both times are the ones expected to pass.
///
/// # Errors
///
/// Returns the package's quarantine entry when the reference does not
/// build it or its tests.
pub fn record_package(reference: &Cargo, project: &Project) -> Result<Passing, Quarantine> {
    let started = Instant::now();
    let first = reference.test(project);
    let seconds = started.elapsed().as_secs_f64();
    let second = reference.test(project);
    let failure = first.failure(SHOWN).or_else(|| second.failure(SHOWN));
    if let Some(detail) = failure {
        return Err(Quarantine {
            test: project.id.clone(),
            configuration: None,
            reason: BROKEN.to_string(),
            detail,
        });
    }
    let passed =
        |tests: &BTreeMap<String, Status>, name: &String| tests.get(name) == Some(&Status::Passed);
    let both = first.tests.keys();
    let both = both.filter(|name| passed(&first.tests, name) && passed(&second.tests, name));
    Ok(Passing {
        package: project.id.clone(),
        tests: both.cloned().collect(),
        seconds,
    })
}

/// Records one `run-make` script: the reference runs it twice, and it is
/// expected to pass when it passes both times.
///
/// # Errors
///
/// Returns the script's quarantine entry when it does not.
pub fn record_script(recipes: &Recipes, script: &Script) -> Result<Passed, Quarantine> {
    let started = Instant::now();
    let first = recipes.attempt(script, Scratch::new().path()).0;
    let seconds = started.elapsed().as_secs_f64();
    let second = recipes.attempt(script, Scratch::new().path()).0;
    let (reason, detail) = match (first, second) {
        (Attempt::Passed, Attempt::Passed) => {
            return Ok(Passed {
                script: script.id.clone(),
                seconds,
            });
        }
        (Attempt::Failed(detail), Attempt::Failed(_)) => (DISAGREES, detail),
        (Attempt::Unbuilt(detail), _) => (BROKEN, detail),
        (Attempt::TimedOut, Attempt::TimedOut) => {
            (BROKEN, "the script ran out of time".to_string())
        }
        (first, second) => (UNSTABLE, format!("{first:?}, then {second:?}")),
    };
    Err(Quarantine {
        test: script.id.clone(),
        configuration: None,
        reason: reason.to_string(),
        detail,
    })
}

/// Quarantines every form of a fuzz seed unless the reference gave all its
/// forms, under every configuration, one and the same verdict.
pub fn agree(recorded: &mut Recorded, seeds: &[u64]) {
    for seed in seeds {
        let name = fuzz::seed_name(*seed);
        let ids = fuzz::FORMS.map(|form| format!("{}/{name}/{form}", fuzz::SUITE));
        let of = |id: &String| {
            let own = recorded
                .expectations
                .iter()
                .filter(move |entry| entry.test == *id);
            own.map(|entry| (&entry.configuration, &entry.verdict))
                .collect::<Vec<_>>()
        };
        let verdicts: Vec<Vec<_>> = ids.iter().map(of).collect();
        let first = verdicts[0].first().map(|(_, verdict)| *verdict);
        let same = verdicts.iter().all(|form| *form == verdicts[0])
            && verdicts[0]
                .iter()
                .all(|(_, verdict)| Some(*verdict) == first);
        if first.is_some() && same {
            continue;
        }
        let known = |id: &String| recorded.expectations.iter().any(|entry| entry.test == *id);
        let entries: Vec<Quarantine> = ids
            .iter()
            .filter(|id| known(id))
            .map(|id| Quarantine {
                test: id.clone(),
                configuration: None,
                reason: FORMS.to_string(),
                detail: String::new(),
            })
            .collect();
        recorded.quarantine.extend(entries);
        recorded
            .expectations
            .retain(|entry| !ids.contains(&entry.test));
    }
}

/// Records every test on up to `workers` threads. `progress` is told at
/// each tenth of the way.
pub fn record(
    reference: &Compiler,
    tests: &[Test],
    unspecified: &[String],
    workers: usize,
    progress: &mut dyn FnMut(&str),
) -> Recorded {
    let mut done = 0;
    let results = schedule::schedule(
        tests,
        workers,
        |test| record_test(reference, test, unspecified),
        |_, _| {
            done += 1;
            if done * 10 / tests.len() != (done - 1) * 10 / tests.len() {
                progress(&format!("recorded {done} of {} tests\n", tests.len()));
            }
            true
        },
    );
    let mut recorded = Recorded::default();
    for result in results.into_iter().flatten() {
        recorded.expectations.extend(result.expectations);
        recorded.quarantine.extend(result.quarantine);
    }
    recorded
}
