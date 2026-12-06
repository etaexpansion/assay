mod common;

use std::path::{Path, PathBuf};

use assay::bench::{self, Change, Comparison, Measurement, Pair, Profile, Results};
use assay::compiler::Compiler;
use assay::config;
use assay::crates::{Class, Lock, Locked, Skip, Suite};
use assay::run::Environment;
use assay::sandbox::Kind;
use assay::scratch::Scratch;
use proptest::prelude::*;

use common::{Server, fake_docker, reference, script, serve, tarball, words};

fn installed() -> PathBuf {
    config::reference(None, Path::new("rustup")).unwrap()
}

fn package(name: &str, version: &str, source: &str) -> Vec<u8> {
    let manifest =
        format!("[package]\nname = \"{name}\"\nversion = \"{version}\"\nedition = \"2021\"\n");
    let files = [
        ("Cargo.toml".to_string(), manifest),
        ("src/lib.rs".to_string(), source.to_string()),
    ];
    tarball(&files, &format!("{name}-{version}"))
}

fn registry() -> Server {
    let server = serve();
    let tiny = "pub fn double(number: u32) -> u32 {\n    number * 2\n}\n";
    server.add("/tiny/tiny-1.0.0.crate", package("tiny", "1.0.0", tiny));
    server.add(
        "/plain/plain-0.1.0.crate",
        package("plain", "0.1.0", "pub fn nothing() {}\n"),
    );
    server.add(
        "/broken/broken-0.2.0.crate",
        package("broken", "0.2.0", "compile_error!(\"never builds\");\n"),
    );
    server
}

fn locked(name: &str, version: &str, class: Class) -> Locked {
    Locked {
        name: name.to_string(),
        version: version.to_string(),
        class,
        reason: String::new(),
        quick: false,
        seconds: 0.0,
        lock: format!("version = 4\n\n[[package]]\nname = \"{name}\"\nversion = \"{version}\"\n"),
    }
}

fn lock() -> Lock {
    Lock {
        reference: config::pin().release,
        refreshed: "2026-12-05".to_string(),
        crates: vec![
            locked("tiny", "1.0.0", Class::Tested),
            locked("plain", "0.1.0", Class::BuildOnly),
            locked("broken", "0.2.0", Class::Tested),
            locked("refused", "3.0.0", Class::Broken),
            locked("absent", "9.9.9", Class::Tested),
        ],
        left_out: Vec::new(),
    }
}

fn environment(scratch: &Scratch, server: &Server) -> Environment {
    Environment {
        cache: scratch.path().join("cache"),
        work: scratch.path().join("work"),
        rustup: PathBuf::from("rustup"),
        home: scratch.path().join("home"),
        rustup_home: scratch.path().join("home/.rustup"),
        sandbox: Kind::Docker,
        docker: fake_docker(scratch),
        sandbox_image: "image:tag".to_string(),
        crates_url: server.url.clone(),
        ..Environment::default()
    }
}

fn suite(scratch: &Scratch, server: &Server, candidate: impl Into<PathBuf>) -> Suite {
    let environment = environment(scratch, server);
    let candidate = Compiler::new(candidate);
    Suite::new(&environment, lock(), &installed(), &candidate, 4)
}

fn timed(suite: &Suite, filter: &str, repeat: usize) -> Result<Results, String> {
    bench::run(suite, &[filter.to_string()], repeat, false, &mut |_| {})
}

#[test]
fn every_kind_of_build_has_a_name_and_a_cargo_command() {
    let names: Vec<&str> = Profile::ALL.iter().map(|profile| profile.name()).collect();
    assert_eq!(names, ["check", "debug", "optimized"]);
    let commands: Vec<String> = Profile::ALL
        .iter()
        .map(|profile| profile.arguments().join(" "))
        .collect();
    assert_eq!(commands, ["check", "build", "build --release"]);
    assert_eq!(
        serde_json::to_string(&Profile::Optimized).unwrap(),
        "\"optimized\""
    );
}

#[test]
fn samples_are_summed_up_by_their_median_and_spread() {
    assert_eq!(bench::median(&[]), None);
    assert_eq!(bench::median(&[3.0]), Some(3.0));
    assert_eq!(bench::median(&[4.0, 1.0]), Some(2.5));
    assert_eq!(bench::median(&[9.0, 1.0, 2.0]), Some(2.0));
    assert_eq!(bench::spread(&[]), 0.0);
    assert_eq!(bench::spread(&[0.0, 0.0]), 0.0);
    assert_eq!(bench::spread(&[1.0, 2.0, 3.0]), 0.5);
    assert_eq!(bench::geometric_mean(&[]), None);
    assert_eq!(bench::geometric_mean(&[4.0]), Some(4.0));
    let mean = bench::geometric_mean(&[0.5, 2.0, 1.0]).unwrap();
    assert!((mean - 1.0).abs() < 1e-12, "{mean}");
}

fn measured(name: &str, profile: Profile, reference: &[f64], candidate: &[f64]) -> Measurement {
    Measurement {
        name: name.to_string(),
        version: "1.0.0".to_string(),
        profile,
        reference: reference.to_vec(),
        candidate: candidate.to_vec(),
        failure: String::new(),
    }
}

fn results(measurements: Vec<Measurement>) -> Results {
    Results {
        reference: "1.100.1".to_string(),
        target: "aarch64-apple-darwin".to_string(),
        repeat: 3,
        jobs: 8,
        measurements,
    }
}

#[test]
fn a_measurement_compares_the_medians_unless_a_build_failed() {
    let mut measurement = measured("serde", Profile::Debug, &[2.0, 1.0, 4.0], &[3.0, 5.0, 2.0]);
    assert_eq!(measurement.ratio(), Some(1.5));
    assert_eq!(measurement.key(), "serde 1.0.0 debug");
    measurement.failure = "the candidate did not finish".to_string();
    assert_eq!(measurement.ratio(), None);
    assert_eq!(measured("serde", Profile::Debug, &[], &[1.0]).ratio(), None);
    assert_eq!(measured("serde", Profile::Debug, &[1.0], &[]).ratio(), None);
    assert_eq!(
        measured("serde", Profile::Debug, &[0.0], &[1.0]).ratio(),
        None
    );
}

#[test]
fn a_crate_is_timed_under_both_compilers_for_every_kind_of_build() {
    let scratch = Scratch::new();
    let server = registry();
    let mut suite = suite(&scratch, &server, reference());
    let mut said = Vec::new();
    let filters = ["tin".to_string(), "missing".to_string()];
    let found = bench::run(&suite, &filters, 2, false, &mut |line| {
        said.push(line.to_string())
    })
    .unwrap();
    assert_eq!(said, ["fetching tiny-1.0.0\n", "timing tiny-1.0.0\n"]);
    assert_eq!(found.reference, config::pin().release);
    assert_eq!(found.target, Compiler::new("rustc").target.triple);
    assert_eq!((found.repeat, found.jobs), (2, 4));
    let profiles: Vec<Profile> = found.measurements.iter().map(|one| one.profile).collect();
    assert_eq!(profiles, Profile::ALL);
    for measurement in &found.measurements {
        assert_eq!(
            (measurement.name.as_str(), measurement.version.as_str()),
            ("tiny", "1.0.0")
        );
        assert_eq!(measurement.failure, "");
        assert_eq!(measurement.reference.len(), 2);
        assert_eq!(measurement.candidate.len(), 2);
        let all = measurement.reference.iter().chain(&measurement.candidate);
        assert!(all.clone().all(|seconds| *seconds > 0.0));
        assert!(measurement.ratio().unwrap() > 0.0);
    }
    assert_eq!(found.ratios(Profile::Check).len(), 1);
    let report = found.report();
    assert!(
        report.starts_with(&format!(
            "Build times with the candidate over those with reference {} on {}: the median of 2 with 4 jobs.\n\n| Build | Crates | Candidate / reference | Slowest |\n|---|---|---|---|\n| check | 1 | ",
            found.reference, found.target
        )),
        "{report}"
    );
    assert!(report.contains("| tiny 1.0.0 | optimized | "), "{report}");
    assert!(!report.contains("Not compared"), "{report}");
    let log = std::fs::read_to_string(scratch.path().join("docker.log")).unwrap();
    for command in ["check", "build", "build --release"] {
        let line = format!("/cargo {command} --workspace --offline --locked\n");
        assert_eq!(log.matches(&line).count(), 4, "{log}");
    }

    let every = bench::run(&suite, &[], 1, true, &mut |_| {}).unwrap_err();
    assert!(every.contains("`plain-0.1.0` is not fetched"), "{every}");
    suite.overrides.skip = vec![Skip {
        name: "plain".to_string(),
        reason: "it has nothing to build".to_string(),
    }];
    suite.lock.crates.truncate(2);
    let kept = bench::run(&suite, &[], 1, true, &mut |_| {}).unwrap();
    assert_eq!(kept.measurements.len(), 3);
    assert!(kept.measurements.iter().all(|one| one.reference.len() == 1));
    suite.lock.crates[0].class = Class::Broken;
    let nothing = bench::run(&suite, &[], 1, true, &mut |_| {}).unwrap();
    assert_eq!(nothing.measurements, []);
    let report = nothing.report();
    assert!(report.contains("| check | 0 | - | - |\n"), "{report}");
}

#[test]
fn a_build_that_does_not_finish_is_reported_and_not_compared() {
    let scratch = Scratch::new();
    let server = registry();
    let mut suite = suite(&scratch, &server, reference());
    let broken = timed(&suite, "broken", 2).unwrap();
    assert_eq!(broken.measurements.len(), 3);
    assert_eq!(
        broken.measurements[0].failure,
        "the reference did not finish `cargo check` (status 101)"
    );
    assert_eq!(
        broken.measurements[2].failure,
        "the reference did not finish `cargo build --release` (status 101)"
    );
    assert!(broken.measurements.iter().all(|one| one.ratio().is_none()));
    assert!(
        broken
            .measurements
            .iter()
            .all(|one| one.reference.is_empty() && one.candidate.is_empty())
    );
    let report = broken.report();
    assert!(
        report.contains("| broken 0.2.0 | check | 0.00 s ±0% | 0.00 s ±0% | - |\n"),
        "{report}"
    );
    assert!(
        report.ends_with(
            "\nNot compared:\n\n- broken 0.2.0 check: the reference did not finish `cargo check` (status 101)\n- broken 0.2.0 debug: the reference did not finish `cargo build` (status 101)\n- broken 0.2.0 optimized: the reference did not finish `cargo build --release` (status 101)\n"
        ),
        "{report}"
    );

    let tools = Scratch::new();
    suite.candidate.candidate = Compiler::new(script(&tools, "refuses", "exit 1"));
    let refuses = timed(&suite, "tiny", 2).unwrap();
    assert_eq!(
        refuses.measurements[1].failure,
        "the candidate did not finish `cargo build` (status 101)"
    );
    assert_eq!(refuses.measurements[1].reference.len(), 1);
    assert!(refuses.measurements[1].candidate.is_empty());

    suite.candidate.candidate.capabilities.cargo = false;
    let unable = timed(&suite, "tiny", 2).unwrap();
    assert!(
        unable.measurements.iter().all(|one| {
            one.failure == "needs the `cargo` capability" && one.reference.is_empty()
        })
    );

    let absent = timed(&suite, "absent", 1).unwrap_err();
    assert!(absent.starts_with("cannot download `"), "{absent}");
}

#[test]
fn two_results_are_compared_on_the_builds_both_have() {
    let before = results(vec![
        measured("serde", Profile::Check, &[1.0], &[1.0]),
        measured("serde", Profile::Debug, &[1.0], &[2.0]),
        measured("syn", Profile::Debug, &[2.0], &[1.0]),
        measured("rand", Profile::Debug, &[1.0], &[1.0]),
        measured("only-before", Profile::Optimized, &[1.0], &[1.0]),
    ]);
    let mut failed = measured("rand", Profile::Debug, &[1.0], &[1.0]);
    failed.failure = "the candidate did not finish `cargo build` (status 101)".to_string();
    let after = results(vec![
        measured("serde", Profile::Check, &[1.0], &[0.5]),
        measured("serde", Profile::Debug, &[1.0], &[4.0]),
        measured("syn", Profile::Debug, &[2.0], &[2.0]),
        failed,
        measured("only-after", Profile::Optimized, &[1.0], &[1.0]),
    ]);
    let comparison = bench::compare(&before, &after);
    assert_eq!(
        comparison.changes[0],
        Change {
            profile: Profile::Check,
            crates: 1,
            before: 1.0,
            after: 0.5
        }
    );
    assert_eq!(comparison.changes.len(), 2);
    let debug = &comparison.changes[1];
    assert_eq!((debug.profile, debug.crates), (Profile::Debug, 2));
    assert!((debug.before - 1.0).abs() < 1e-12 && (debug.after - 2.0).abs() < 1e-12);
    assert!((debug.growth() - 1.0).abs() < 1e-12);
    let keys: Vec<&str> = comparison.pairs.iter().map(|pair| &*pair.key).collect();
    assert_eq!(
        keys,
        ["serde 1.0.0 debug", "syn 1.0.0 debug", "serde 1.0.0 check"]
    );
    assert_eq!(
        comparison.pairs[2],
        Pair {
            key: "serde 1.0.0 check".to_string(),
            before: 1.0,
            after: 0.5
        }
    );
    assert_eq!(
        comparison.report(),
        "| Build | Crates | Before | After | Change |\n|---|---|---|---|---|\n| check | 1 | 1.00 | 0.50 | -50.0% |\n| debug | 2 | 1.00 | 2.00 | +100.0% |\n\nSlowed down the most:\n\n- serde 1.0.0 debug: 2.00 to 4.00 (+100.0%)\n- syn 1.0.0 debug: 0.50 to 1.00 (+100.0%)\n"
    );
    assert_eq!(
        comparison.regressions(0.5),
        ["debug builds slowed down by +100.0%, and +50.0% is allowed"]
    );
    assert_eq!(comparison.regressions(1.5), Vec::<String>::new());

    let faster = bench::compare(&after, &before);
    assert!(
        faster.report().ends_with(
            "| debug | 2 | 2.00 | 1.00 | -50.0% |\n\nSlowed down the most:\n\n- serde 1.0.0 check: 0.50 to 1.00 (+100.0%)\n"
        ),
        "{}",
        faster.report()
    );
    let same = bench::compare(&before, &before);
    assert!(
        same.report()
            .ends_with("| optimized | 1 | 1.00 | 1.00 | +0.0% |\n"),
        "{}",
        same.report()
    );
    let apart = bench::compare(&before, &results(Vec::new()));
    assert_eq!(
        apart,
        Comparison {
            changes: Vec::new(),
            pairs: Vec::new()
        }
    );
    assert_eq!(
        apart.report(),
        "The two results compare no build in common.\n"
    );
}

fn assay(arguments: &[&str], environment: &Environment) -> (Result<u8, String>, String) {
    let mut output = Vec::new();
    let status = assay::cli::run(&words(arguments), environment, &mut output);
    (status, String::from_utf8(output).unwrap())
}

#[test]
fn the_command_line_times_the_locked_crates_and_compares_results() {
    let scratch = Scratch::new();
    let server = registry();
    let mut environment = environment(&scratch, &server);
    let mut lock = lock();
    lock.crates.truncate(1);
    environment.crates_lock = Some(scratch.write("crates.lock.toml", lock.to_toml()));
    let config = common::config(&scratch, &reference(), "");
    let config = config.display().to_string();

    let usage = Err("usage: assay bench run|compare <OLD> <NEW>".to_string());
    assert_eq!(assay(&["bench"], &environment).0, usage);
    assert_eq!(assay(&["bench", "compare", "one"], &environment).0, usage);
    assert!(
        assay(&["bench", "run", "--unknown"], &environment)
            .0
            .is_err()
    );
    let run = ["bench", "run", "--config", &config];
    let with = |extra: &[&'static str]| [&run[..], extra].concat();
    assert_eq!(
        assay(&with(&["--offline"]), &environment).0.unwrap_err(),
        format!(
            "`tiny-1.0.0` is not fetched and `--offline` was given; `assay crates fetch` downloads it from {}/tiny/tiny-1.0.0.crate",
            server.url
        )
    );
    for (option, number) in [("--jobs", "many"), ("--repeat", "often")] {
        assert_eq!(
            assay(&with(&[option, number]), &environment).0,
            Err(format!("`{option}` needs a number, not `{number}`"))
        );
    }
    assert!(assay(&["bench", "run"], &environment).0.is_err());

    let (status, said) = assay(&with(&["--repeat=0", "--jobs", "2"]), &environment);
    assert_eq!(status, Ok(0), "{said}");
    let written = environment.work.join("bench.json");
    assert!(
        said.starts_with(
            "fetching tiny-1.0.0\ntiming tiny-1.0.0\n\nBuild times with the candidate"
        ),
        "{said}"
    );
    assert!(
        said.ends_with(&format!("\nwrote {}\n", written.display())),
        "{said}"
    );
    let first = Results::read(&written).unwrap();
    assert_eq!((first.repeat, first.jobs), (1, 2));
    assert_eq!(first.measurements.len(), 3);
    assert!(first.measurements.iter().all(|one| one.ratio().is_some()));

    let named = scratch.path().join("named.json");
    let named_text = named.display().to_string();
    let filtered = [&run[..], &["--filter", "none", "--out", &named_text]].concat();
    let (status, said) = assay(&filtered, &environment);
    assert_eq!(status, Ok(0), "{said}");
    assert_eq!(Results::read(&named).unwrap().measurements, []);

    let mut slower = first.clone();
    for measurement in &mut slower.measurements {
        measurement.candidate = vec![measurement.candidate[0] * 2.0];
    }
    let slower_file = scratch.write("slower.json", slower.to_json());
    let (before, after) = (
        written.display().to_string(),
        slower_file.display().to_string(),
    );
    let (status, said) = assay(&["bench", "compare", &before, &after], &environment);
    assert_eq!(status, Ok(0));
    assert!(said.contains(" | +100.0% |\n"), "{said}");
    let gated = ["bench", "compare", &before, &after, "--threshold", "10%"];
    let (status, said) = assay(&gated, &environment);
    assert_eq!(status, Ok(1));
    assert!(
        said.ends_with("\noptimized builds slowed down by +100.0%, and +10.0% is allowed\n"),
        "{said}"
    );
    let loose = ["bench", "compare", &before, &after, "--threshold=150"];
    assert_eq!(assay(&loose, &environment).0, Ok(0));
    let unreadable = ["bench", "compare", &before, &after, "--threshold", "some"];
    assert_eq!(
        assay(&unreadable, &environment).0,
        Err("`--threshold` needs a number, not `some`".to_string())
    );
    let garbled = scratch.write("garbled.json", "not JSON");
    let garbled = garbled.display().to_string();
    let error = assay(&["bench", "compare", &before, &garbled], &environment).0;
    assert!(
        error
            .unwrap_err()
            .starts_with(&format!("cannot read `{garbled}`: ")),
    );
    let missing = assay(
        &["bench", "compare", "/nonexistent/a.json", &after],
        &environment,
    )
    .0;
    assert!(
        missing
            .unwrap_err()
            .starts_with("cannot read `/nonexistent/a.json`: ")
    );

    let tools = Scratch::new();
    let mut broken = environment.clone();
    broken.rustup = script(&tools, "rustup", "exit 1");
    let unfound = assay(&run, &broken).0.unwrap_err();
    assert!(unfound.starts_with("the reference toolchain "), "{unfound}");
    environment.crates_lock = Some(PathBuf::from("/nonexistent/lock"));
    assert!(assay(&run, &environment).0.is_err());
}

const NAMES: [&str; 4] = ["serde", "syn", "rand", "libc"];

fn any_samples() -> impl Strategy<Value = Vec<f64>> {
    proptest::collection::vec(0.01f64..1000.0, 1..6)
}

fn any_results() -> impl Strategy<Value = Results> {
    let keys: Vec<(&str, Profile)> = NAMES
        .iter()
        .flat_map(|name| Profile::ALL.map(|profile| (*name, profile)))
        .collect();
    let count = keys.len();
    let keys = proptest::sample::subsequence(keys, 0..=count);
    let measurement = |(name, profile): (&'static str, Profile)| {
        (any_samples(), any_samples(), any::<bool>()).prop_map(
            move |(reference, candidate, failed)| {
                let mut measurement = measured(name, profile, &reference, &candidate);
                measurement.failure =
                    ["", "the candidate did not finish"][usize::from(failed)].to_string();
                measurement
            },
        )
    };
    let measurements =
        keys.prop_flat_map(move |keys| keys.into_iter().map(measurement).collect::<Vec<_>>());
    (measurements, 1usize..20, 1usize..64).prop_map(|(measurements, repeat, jobs)| Results {
        repeat,
        jobs,
        ..results(measurements)
    })
}

proptest! {
    #[test]
    fn the_median_and_the_mean_lie_among_the_samples(
        samples in any_samples(),
        scale in 0.1f64..10.0,
    ) {
        let smallest = samples.iter().copied().fold(f64::INFINITY, f64::min);
        let largest = samples.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let median = bench::median(&samples).unwrap();
        prop_assert!(smallest <= median && median <= largest);
        let mut reversed = samples.clone();
        reversed.reverse();
        prop_assert_eq!(bench::median(&reversed), Some(median));
        let mean = bench::geometric_mean(&samples).unwrap();
        prop_assert!(smallest * 0.999_999 <= mean && mean <= largest * 1.000_001);
        let spread = bench::spread(&samples);
        prop_assert!((0.0..=(largest - smallest) / smallest).contains(&spread));
        prop_assert_eq!(bench::spread(&vec![samples[0]; samples.len()]), 0.0);
        let scaled: Vec<f64> = samples.iter().map(|sample| sample * scale).collect();
        let scaled_median = bench::median(&scaled).unwrap();
        prop_assert!((scaled_median / median / scale - 1.0).abs() < 1e-9);
        prop_assert!((bench::spread(&scaled) - spread).abs() < 1e-9);
        let scaled_mean = bench::geometric_mean(&scaled).unwrap();
        prop_assert!((scaled_mean / mean / scale - 1.0).abs() < 1e-9);
    }

    #[test]
    fn results_survive_being_written_and_read(results in any_results()) {
        let scratch = Scratch::new();
        let file = scratch.write("bench.json", results.to_json());
        prop_assert_eq!(&Results::read(&file).unwrap(), &results);
        let compared = results
            .measurements
            .iter()
            .filter(|measurement| measurement.failure.is_empty())
            .count();
        let counted: usize = Profile::ALL
            .iter()
            .map(|profile| results.ratios(*profile).len())
            .sum();
        prop_assert_eq!(counted, compared);
        let report = results.report();
        prop_assert_eq!(report.contains("\nNot compared:\n"), compared < results.measurements.len());
        for measurement in &results.measurements {
let row = format!(
                "| {} 1.0.0 | {} | ",
                measurement.name,
                measurement.profile.name()
            );
            prop_assert!(report.contains(&row));
        }
    }

    #[test]
    fn a_candidate_that_slows_down_everywhere_slows_every_kind_of_build(
        results in any_results(),
        factor in 1.01f64..8.0,
    ) {
        let same = bench::compare(&results, &results);
        prop_assert!(same.changes.iter().all(|change| change.growth() == 0.0));
        prop_assert_eq!(same.regressions(0.0), Vec::<String>::new());
        prop_assert!(!same.report().contains("Slowed down"));
        let compared: usize = Profile::ALL
            .iter()
            .map(|profile| results.ratios(*profile).len())
            .sum();
        prop_assert_eq!(same.pairs.len(), compared);
        let crates: usize = same.changes.iter().map(|change| change.crates).sum();
        prop_assert_eq!(crates, compared);

        let mut slower = results.clone();
        for measurement in &mut slower.measurements {
            measurement.candidate.iter_mut().for_each(|seconds| *seconds *= factor);
        }
        let slowed = bench::compare(&results, &slower);
        prop_assert_eq!(slowed.changes.len(), same.changes.len());
        for change in &slowed.changes {
            prop_assert!((change.growth() - (factor - 1.0)).abs() < 1e-6, "{change:?}");
        }
        prop_assert_eq!(slowed.regressions((factor - 1.0) / 2.0).len(), slowed.changes.len());
        prop_assert_eq!(slowed.regressions(factor), Vec::<String>::new());
        let growths: Vec<f64> = slowed.pairs.iter().map(|pair| pair.after / pair.before).collect();
        prop_assert!(growths.windows(2).all(|pair| pair[0] >= pair[1]));
        let faster = bench::compare(&slower, &results);
        prop_assert!(faster.changes.iter().all(|change| change.growth() < 0.0));
    }
}
