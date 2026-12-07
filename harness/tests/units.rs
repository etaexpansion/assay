mod common;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use assay::baseline::Baseline;
use assay::basic;
use assay::cache;
use assay::compiler::Capabilities;
use assay::config;
use assay::outcome::{Outcome, Record, Verdict};
use assay::process::{self, CAPTURE_LIMIT, Exit, Spec};
use assay::report;
use assay::run::{self, Environment};
use assay::schedule::{default_workers, schedule};
use assay::scratch::{self, Scratch};
use assay::select::{self, Selection, Tier};
use assay::suite::{self, CONFIGURATIONS};
use proptest::prelude::*;

use common::{files, find, identity, load, script};

fn shell(command: &str) -> Spec {
    Spec::new("/bin/sh", ".").arguments(["-c", command])
}

fn record(test: &str, outcome: Outcome) -> Record {
    Record {
        suite: test.split('/').next().unwrap().to_string(),
        test: test.to_string(),
        configuration: "opt0".to_string(),
        outcome,
        detail: if outcome == Outcome::Pass {
            String::new()
        } else {
            "expected <this>\n   found \"that\" & more".to_string()
        },
        command: if outcome == Outcome::Skip {
            String::new()
        } else {
            "rustc test.rs".to_string()
        },
        seconds: 0.5,
    }
}

#[test]
fn a_child_reports_its_status_output_and_memory() {
    let output = process::run(&shell("printf out; printf err >&2; exit 3"));
    assert_eq!(output.exit, Exit::Code(3));
    assert_eq!(output.stdout, b"out");
    assert_eq!(output.stderr, b"err");
    assert!(!output.success());
    assert!(output.peak_kilobytes > 100 && output.peak_kilobytes < 1 << 22);
    assert!(process::run(&shell("true")).success());
}

#[test]
fn a_child_killed_by_a_signal_says_which() {
    let output = process::run(&shell("kill -TERM $$"));
    assert_eq!(output.exit, Exit::Signal(libc::SIGTERM));
}

#[test]
fn a_child_past_its_time_limit_is_killed_with_its_descendants() {
    let scratch = Scratch::new();
    let marker = scratch.path().join("survived");
    let command = format!("(sleep 2; touch {}) & sleep 600", marker.display());
    let started = std::time::Instant::now();
    let output = process::run(&shell(&command).timeout(Duration::from_millis(150)));
    assert_eq!(output.exit, Exit::Timeout);
    assert!(started.elapsed() < Duration::from_secs(2));
    std::thread::sleep(Duration::from_millis(2300));
    assert!(!marker.exists());
}

#[test]
fn a_program_that_does_not_exist_is_unstarted() {
    let output = process::run(&Spec::new("/nonexistent/program", "."));
    assert!(matches!(output.exit, Exit::Unstarted(_)));
    assert!(output.stdout.is_empty() && output.stderr.is_empty());
}

#[test]
fn output_past_the_limit_is_dropped() {
    let output = process::run(&shell("head -c 3000000 /dev/zero"));
    assert!(output.success());
    assert_eq!(output.stdout.len(), CAPTURE_LIMIT);
}

#[test]
fn a_child_gets_only_the_environment_it_is_given() {
    let spec = shell("echo \"$ONLY-$HOME-$OTHER\"")
        .variable("ONLY", "first")
        .variable("ONLY", "second")
        .variable("HOME", "nowhere");
    assert_eq!(
        spec.environment
            .iter()
            .filter(|(name, _)| name == "ONLY")
            .count(),
        1
    );
    assert_eq!(process::run(&spec).stdout, b"second-nowhere-\n");
    assert!(process::inherited().iter().any(|(name, _)| name == "PATH"));
    assert!(
        process::inherited()
            .iter()
            .all(|(name, _)| process::INHERITED.contains(&name.as_str()))
    );
}

#[test]
fn exits_are_written_and_read_as_text() {
    for (exit, text) in [
        (Exit::Code(0), "0"),
        (Exit::Code(-1), "-1"),
        (Exit::Signal(6), "signal 6"),
        (Exit::Timeout, "timeout"),
        (
            Exit::Unstarted("no such file".to_string()),
            "unstarted no such file",
        ),
    ] {
        assert_eq!(exit.to_string(), text);
        assert_eq!(Exit::try_from(text.to_string()), Ok(exit));
    }
    for text in ["", "abc", "signal x", "exit 1"] {
        assert_eq!(
            Exit::try_from(text.to_string()),
            Err(format!("`{text}` is not an exit status"))
        );
    }
}

#[test]
fn the_file_limit_can_be_raised() {
    process::raise_file_limit();
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) };
    assert!(limit.rlim_cur >= 256);
}

#[test]
fn scratch_directories_are_removed_unless_kept() {
    let scratch = Scratch::default();
    let path = scratch.path().to_path_buf();
    let file = scratch.write("deep/inside/file.txt", "text");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "text");
    drop(scratch);
    assert!(!path.exists());
    let parent = Scratch::new();
    let kept = Scratch::inside(parent.path()).keep();
    assert!(kept.is_dir());
}

#[test]
#[should_panic(expected = "cannot create")]
fn a_scratch_directory_that_cannot_be_made_panics() {
    let parent = Scratch::new();
    let file = parent.write("file", "");
    Scratch::inside(&file);
}

#[test]
#[should_panic(expected = "cannot write")]
fn a_file_that_cannot_be_written_panics() {
    let parent = Scratch::new();
    let file = parent.write("file", "");
    scratch::write(&file.join("below"), "");
}

#[test]
fn work_is_done_on_every_job_in_order() {
    let jobs: Vec<u32> = (0..50).collect();
    let mut seen = 0;
    let results = schedule(
        &jobs,
        4,
        |job| job * 2,
        |_, _| {
            seen += 1;
            true
        },
    );
    assert_eq!(seen, 50);
    assert_eq!(
        results,
        jobs.iter().map(|job| Some(job * 2)).collect::<Vec<_>>()
    );
    assert!(schedule(&[] as &[u32], 4, |job| *job, |_, _| true).is_empty());
    assert!(default_workers() >= 1);
}

#[test]
fn work_stops_when_asked_to() {
    let jobs: Vec<u32> = (0..200).collect();
    let work = |job: &u32| {
        std::thread::sleep(Duration::from_millis(2));
        *job
    };
    let results = schedule(&jobs, 2, work, |_, result| *result != 3);
    let finished = results.iter().flatten().count();
    assert!((4..200).contains(&finished), "{finished}");
}

#[test]
fn the_cache_directory_follows_the_environment() {
    let from = |pairs: &'static [(&'static str, &'static str)]| {
        cache::directory_from(|name| {
            pairs
                .iter()
                .find(|(known, _)| *known == name)
                .map(|(_, value)| value.to_string())
        })
    };
    assert_eq!(
        from(&[("ASSAY_CACHE_DIR", "/a"), ("XDG_CACHE_HOME", "/x")]),
        PathBuf::from("/a")
    );
    assert_eq!(
        from(&[("XDG_CACHE_HOME", "/x"), ("HOME", "/h")]),
        PathBuf::from("/x/assay")
    );
    let home = from(&[("HOME", "/h")]);
    assert!(home.starts_with("/h") && home.ends_with("assay"));
}

#[test]
fn the_pin_names_the_corpus() {
    let pin = config::pin();
    assert_eq!(pin.commit.len(), 40);
    assert_eq!(
        pin.corpus_tag(),
        format!("corpus-{}-{}", pin.release, pin.corpus_revision)
    );
    assert!(pin.miri_toolchain.starts_with("nightly-"));
    assert_eq!(pin.basic_tag(), format!("basic-{}", pin.basic_revision));
}

#[test]
fn a_config_is_read_relative_to_its_file() {
    let scratch = files(&[
        (
            "full/assay.toml",
            "[reference]\ntoolchain = \"1.100.1\"\npath = \"ref/rustc\"\n[candidate]\ndriver = \"rustc\"\npath = \"build/rustc\"\ncompile-timeout = 5\nrun-timeout = 6\n\
             [candidate.capabilities]\nreject = false\ncrate-types = [\"bin\"]\n[baseline]\npath = \"known.toml\"\n",
        ),
        ("bare/assay.toml", "[candidate]\npath = \"rustc\"\n"),
        ("here/assay.toml", "[candidate]\npath = \"compiler\"\n"),
        ("here/compiler", ""),
        (
            "wrong/assay.toml",
            "[reference]\ntoolchain = \"1.0.0\"\n[candidate]\npath = \"rustc\"\n",
        ),
        ("invalid/assay.toml", "[candidate]\nunknown = 1\n"),
        (
            "own/assay.toml",
            "[candidate]\ndriver = \"command\"\npath = \"bin/compiler\"\n[candidate.capabilities]\nerror-lines = true\nunwind = false\n\
             [candidate.command]\ncheck = [\"--check\", \"{source}\"]\nbuild = [\"{source}\", \"-o\", \"{output}\"]\ncrash-status = [70, 71]\n",
        ),
        (
            "tableless/assay.toml",
            "[candidate]\ndriver = \"command\"\npath = \"compiler\"\n",
        ),
        (
            "stray/assay.toml",
            "[candidate]\npath = \"rustc\"\n[candidate.command]\ncheck = [\"{source}\"]\nbuild = [\"{source}\", \"{output}\"]\n",
        ),
        (
            "holeless/assay.toml",
            "[candidate]\ndriver = \"command\"\npath = \"compiler\"\n[candidate.command]\ncheck = [\"{source}\"]\nbuild = [\"{source}\"]\n",
        ),
    ]);
    let at = |name: &str| scratch.path().join(name);
    let full = config::load(&at("full/assay.toml")).unwrap();
    assert_eq!(full.candidate.path, at("full/build/rustc"));
    assert_eq!(full.baseline.path, at("full/known.toml"));
    assert_eq!(full.reference.path, Some(at("full/ref/rustc")));
    assert_eq!(full.candidate.driver, config::Driver::Rustc);
    let compiler = full.compiler();
    assert_eq!(compiler.compile_timeout, Duration::from_secs(5));
    assert_eq!(compiler.run_timeout, Duration::from_secs(6));
    assert!(!compiler.capabilities.reject);
    assert_eq!(compiler.capabilities.crate_types, ["bin"]);
    let bare = config::load(&at("bare/assay.toml")).unwrap();
    assert_eq!(bare.candidate.path, PathBuf::from("rustc"));
    assert_eq!(bare.baseline.path, at("bare/assay-baseline.toml"));
    assert_eq!(bare.candidate.capabilities, Capabilities::default());
    assert_eq!(bare.compiler().compile_timeout, Duration::from_secs(120));
    assert_eq!(bare.compiler().run_timeout, Duration::from_secs(60));
    let here = config::load(&at("here/assay.toml")).unwrap();
    assert_eq!(here.candidate.path, at("here/compiler"));
    let wrong = config::load(&at("wrong/assay.toml")).unwrap_err();
    assert!(wrong.contains("asks for reference 1.0.0"), "{wrong}");
    assert!(
        config::load(&at("invalid/assay.toml"))
            .unwrap_err()
            .contains("unknown field")
    );
    assert!(
        config::load(&at("missing.toml"))
            .unwrap_err()
            .starts_with("cannot read")
    );
    assert_eq!(bare.compiler().templates, None);
    let own = config::load(&at("own/assay.toml")).unwrap();
    assert_eq!(own.candidate.driver, config::Driver::Command);
    let compiler = own.compiler();
    assert_eq!(compiler.path, at("own/bin/compiler"));
    let templates = compiler.templates.unwrap();
    assert_eq!(templates.check, ["--check", "{source}"]);
    assert_eq!(templates.build, ["{source}", "-o", "{output}"]);
    assert_eq!(templates.crash_status, [70, 71]);
    let capabilities = compiler.capabilities;
    assert!(!capabilities.cargo && !capabilities.error_lines && !capabilities.external_linker);
    assert!(capabilities.reject && !capabilities.unwind);
    assert_eq!(capabilities.crate_types, ["bin"]);
    let refused = |name: &str| {
        let file = at(&format!("{name}/assay.toml"));
        let error = config::load(&file).unwrap_err();
        error
            .strip_prefix(&format!("`{}`: ", file.display()))
            .map(str::to_string)
            .unwrap()
    };
    assert_eq!(
        refused("tableless"),
        "the `command` driver needs a `[candidate.command]` table"
    );
    assert_eq!(
        refused("stray"),
        "`[candidate.command]` is only for the `command` driver"
    );
    assert_eq!(refused("holeless"), "`build` needs `{output}`");
}

#[test]
fn a_baseline_sorts_results_and_ratchets() {
    let scratch = Scratch::new();
    let path = scratch.path().join("baseline.toml");
    assert_eq!(Baseline::load(&path).unwrap(), Baseline::default());
    let records = vec![
        record("basic/passes", Outcome::Pass),
        record("basic/fails", Outcome::Fail),
        record("basic/crashes", Outcome::Crash),
        record("basic/skipped", Outcome::Skip),
        record("basic/broken", Outcome::Infra),
    ];
    let empty = Baseline::default();
    let fresh = empty.compare(&records);
    assert_eq!(fresh.regressions.len(), 2);
    assert_eq!(fresh.infra.len(), 1);
    assert!(fresh.fixed.is_empty() && fresh.known.is_empty());
    let baseline = empty.updated(&records);
    assert_eq!(
        baseline.failures,
        BTreeSet::from([
            "basic/fails@opt0".to_string(),
            "basic/crashes@opt0".to_string()
        ])
    );
    assert!(baseline.recently_fixed.is_empty());
    let known = baseline.compare(&records);
    assert!(known.regressions.is_empty());
    assert_eq!(known.known.len(), 2);
    baseline.save(&path).unwrap();
    assert_eq!(Baseline::load(&path).unwrap(), baseline);
    let later = vec![
        record("basic/fails", Outcome::Pass),
        record("basic/other", Outcome::Timeout),
    ];
    assert_eq!(baseline.compare(&later).fixed.len(), 1);
    let tightened = baseline.updated(&later);
    assert_eq!(
        tightened.recently_fixed,
        BTreeSet::from(["basic/fails@opt0".to_string()])
    );
    assert!(tightened.failures.contains("basic/crashes@opt0"));
    assert!(tightened.failures.contains("basic/other@opt0"));
    assert_eq!(
        tightened.updated(&[]).recently_fixed,
        tightened.recently_fixed
    );
    std::fs::write(&path, "failures = 3").unwrap();
    assert!(
        Baseline::load(&path)
            .unwrap_err()
            .contains("is not a baseline")
    );
    assert!(
        baseline
            .save(scratch.path())
            .unwrap_err()
            .starts_with("cannot write")
    );
}

#[test]
fn reports_cover_every_outcome() {
    let records: Vec<Record> = Outcome::ALL
        .iter()
        .map(|outcome| record(&format!("basic/{}", outcome.name()), *outcome))
        .chain([record("oracle/extra", Outcome::Pass)])
        .collect();
    let baseline = Baseline {
        failures: BTreeSet::from([
            "basic/pass@opt0".to_string(),
            "basic/timeout@opt0".to_string(),
        ]),
        recently_fixed: BTreeSet::new(),
    };
    let comparison = baseline.compare(&records);
    let table = report::table(&records);
    assert!(
        table.contains("| basic | 1 | 1 | 1 | 1 | 1 | 1 | 1 |"),
        "{table}"
    );
    assert!(
        table.contains("| oracle | 1 | 0 | 0 | 0 | 0 | 0 | 0 |"),
        "{table}"
    );
    let summary = report::summary(&records, &comparison);
    assert!(summary.contains("Regressions:\n\nFAIL basic/fail@opt0\n    expected <this>\n       found \"that\" & more\n    reproduce: rustc test.rs\n"), "{summary}");
    assert!(summary.contains("Harness errors:\n\nINFRA basic/infra@opt0"));
    assert!(summary.contains("    basic/pass@opt0\n\nTighten the baseline"));
    assert!(summary.ends_with("3 regressions, 1 known failures, 1 fixed, 1 harness errors\n"));
    let quiet = report::summary(&records[..1], &Baseline::default().compare(&records[..1]));
    assert!(quiet.starts_with("| suite |"), "{quiet}");
    assert_eq!(report::progress(&records[0]), "");
    assert_eq!(report::progress(&records[5]), "");
    assert_eq!(report::progress(&records[1]), "fail basic/fail@opt0\n");
    let markdown = report::markdown(&records, &comparison);
    assert!(markdown.contains("### Regressions\n\n- `basic/fail@opt0`: fail\n"));
    assert!(markdown.contains("### Fixed\n\n- `basic/pass@opt0`: pass\n"));
    assert!(
        !report::markdown(&records[..1], &Baseline::default().compare(&records[..1]))
            .contains("###")
    );
    let junit = report::junit(&records);
    assert!(junit.contains("<testsuite name=\"basic\" tests=\"7\" failures=\"4\" errors=\"1\" skipped=\"1\" time=\"3.500\">"), "{junit}");
    assert!(
        junit.contains("<testcase classname=\"basic\" name=\"basic/pass@opt0\" time=\"0.500\"/>")
    );
    assert!(junit.contains("<failure message=\"fail\">expected &lt;this&gt;\n   found &quot;that&quot; &amp; more\nrustc test.rs</failure>"));
    assert!(junit.contains("<skipped message=\"skip\">"));
    assert!(junit.contains("<error message=\"infra\">"));
    let mut odd = record("basic/odd", Outcome::Fail);
    odd.detail = "bell \u{7} tab \t".to_string();
    odd.command = String::new();
    let lone = report::summary(
        std::slice::from_ref(&odd),
        &Baseline::default().compare(std::slice::from_ref(&odd)),
    );
    assert!(
        lone.starts_with("Regressions:\n\nFAIL basic/odd@opt0\n    bell \u{7} tab \t\n\n| suite"),
        "{lone}"
    );
    assert!(report::junit(&[odd]).contains("bell ? tab \t"));
}

#[test]
fn results_are_read_from_a_file_or_a_directory() {
    let scratch = Scratch::new();
    let first = vec![record("basic/a", Outcome::Pass)];
    let second = vec![record("basic/b", Outcome::Fail)];
    let file = scratch.write("results/b.jsonl", report::to_jsonl(&second));
    scratch.write("results/a.jsonl", report::to_jsonl(&first) + "\n  \n");
    scratch.write("results/notes.txt", "not results");
    assert_eq!(report::read(&file).unwrap(), second);
    let all = report::read(&scratch.path().join("results")).unwrap();
    assert_eq!(all, [first, second].concat());
    assert!(
        report::read(&scratch.path().join("missing"))
            .unwrap_err()
            .starts_with("cannot read")
    );
    scratch.write("results/c.jsonl", "{not json}\n");
    assert!(
        report::read(&scratch.path().join("results"))
            .unwrap_err()
            .contains("is not a result")
    );
}

#[test]
fn tests_are_found_and_described() {
    let suite = files(common::FIXTURE);
    let tests = load(suite.path());
    let revision = find(&tests, "basic/run/revisions#two");
    assert_eq!(revision.tags, ["basic", "run"]);
    assert_eq!(revision.revision.as_deref(), Some("two"));
    assert_eq!(
        revision.stated(),
        Verdict::Ran {
            exit: Exit::Code(0),
            stdout: b"two true\n".to_vec()
        }
    );
    assert_eq!(
        find(&tests, "basic/run/revisions#one").stated(),
        Verdict::Ran {
            exit: Exit::Code(0),
            stdout: b"one\n".to_vec()
        }
    );
    assert_eq!(
        find(&tests, "basic/run/edition").tags,
        ["basic", "run", "edition-2015"]
    );
    assert_eq!(
        find(&tests, "basic/run/status").stated(),
        Verdict::Ran {
            exit: Exit::Code(7),
            stdout: Vec::new()
        }
    );
    assert_eq!(
        find(&tests, "basic/run/fail").stated(),
        Verdict::Ran {
            exit: Exit::Code(101),
            stdout: b"first\n".to_vec()
        }
    );
    assert_eq!(
        find(&tests, "basic/run/crash").stated(),
        Verdict::Ran {
            exit: Exit::Signal(suite::ABORT_SIGNAL),
            stdout: Vec::new()
        }
    );
    assert_eq!(
        find(&tests, "basic/check/reject").stated(),
        Verdict::Rejected
    );
    assert_eq!(
        find(&tests, "basic/check/accept").stated(),
        Verdict::Accepted
    );
    assert!(find(&tests, "basic/skip/nightly").nightly);
    assert!(find(&tests, "basic/skip/mir").custom_mir);
    let names = |id: &str| -> Vec<&str> {
        find(&tests, id)
            .configurations()
            .iter()
            .map(|configuration| configuration.name)
            .collect()
    };
    assert_eq!(
        names("basic/run/pass"),
        ["opt0", "opt3", "opt0-abort", "opt3-abort"]
    );
    assert_eq!(names("basic/run/fail"), ["opt0", "opt3"]);
    assert_eq!(names("basic/check/accept"), ["opt0"]);
    assert_eq!(names("basic/check/build-pass"), ["opt0", "opt3"]);
    let pinned = files(&[
        (
            "level.rs",
            "//@ run-pass\n//@ compile-flags: -C opt-level=2\nfn main() {}\n",
        ),
        (
            "fast.rs",
            "//@ run-pass\n//@ compile-flags: -O -Cpanic=unwind\nfn main() {}\n",
        ),
    ]);
    let pinned = load(pinned.path());
    let configurations = |id: &str| find(&pinned, id).configurations().len();
    assert_eq!(configurations("basic/level"), 2);
    assert_eq!(configurations("basic/fast"), 1);
    assert!(
        suite::sources(Path::new("/nonexistent/suite"))
            .unwrap_err()
            .starts_with("cannot read")
    );
    let unsupported = files(&[("bad.rs", "//@ known-bug: #1\nfn main() {}\n")]);
    let error = suite::load_stated(unsupported.path(), "basic", &identity().target).unwrap_err();
    assert!(
        error.ends_with("uses the unsupported directive `known-bug`"),
        "{error}"
    );
    let invalid = Scratch::new();
    let path = invalid.write("bytes.rs", b"//@ run-pass\nfn main() {} // \xff\n");
    assert!(suite::text(&path).contains('\u{fffd}'));
    assert_eq!(suite::text(Path::new("/nonexistent/file.rs")), "");
}

fn keys(jobs: &[select::Job]) -> Vec<String> {
    jobs.iter().map(select::Job::key).collect()
}

#[test]
fn a_plan_follows_the_tier_and_the_filters() {
    let suite = files(common::FIXTURE);
    let mut tests = load(suite.path());
    let compiler = identity();
    let none = BTreeSet::new();
    let quick = select::plan(
        &tests,
        &Selection::tier(Tier::Quick),
        &compiler,
        &none,
        &none,
    );
    assert_eq!(quick.len(), tests.len());
    assert!(quick.iter().all(|job| job.configuration.name == "opt0"));
    let full = select::plan(
        &tests,
        &Selection::tier(Tier::Full),
        &compiler,
        &none,
        &none,
    );
    assert!(full.len() > quick.len());
    assert!(keys(&full).contains(&"basic/run/pass@opt3-abort".to_string()));
    let mut filtered = Selection::tier(Tier::Full);
    filtered.filters = vec!["check".to_string(), "revisions#two".to_string()];
    filtered.opt_level = Some(3);
    let jobs = select::plan(&tests, &filtered, &compiler, &none, &none);
    assert_eq!(
        keys(&jobs),
        [
            "basic/check/build-fail@opt3",
            "basic/check/build-pass@opt3",
            "basic/run/revisions#two@opt3",
            "basic/run/revisions#two@opt3-abort"
        ]
    );
    let mut tagged = Selection::tier(Tier::Quick);
    tagged.filters = vec!["edition-2015".to_string()];
    assert_eq!(
        keys(&select::plan(&tests, &tagged, &compiler, &none, &none)),
        ["basic/run/edition@opt0"]
    );
    let mut abort_only = identity();
    abort_only.capabilities.unwind = false;
    let jobs = select::plan(
        &tests,
        &Selection::tier(Tier::Quick),
        &abort_only,
        &none,
        &none,
    );
    assert!(keys(&jobs).contains(&"basic/run/pass@opt0-abort".to_string()));
    assert!(keys(&jobs).contains(&"basic/run/fail@opt0".to_string()));
    for test in &mut tests {
        test.tier = if test.id.contains("check") {
            Tier::Quick
        } else {
            Tier::Full
        };
    }
    let always = BTreeSet::from(["basic/run/pass@opt3".to_string()]);
    let jobs = select::plan(
        &tests,
        &Selection::tier(Tier::Quick),
        &compiler,
        &always,
        &none,
    );
    assert_eq!(jobs.len(), 5, "{:?}", keys(&jobs));
    assert!(keys(&jobs).contains(&"basic/run/pass@opt0".to_string()));
    let first = BTreeSet::from(["basic/check/reject@opt0".to_string()]);
    let jobs = select::plan(
        &tests,
        &Selection::tier(Tier::Quick),
        &compiler,
        &none,
        &first,
    );
    assert_eq!(keys(&jobs)[0], "basic/check/reject@opt0");
    for test in &mut tests {
        test.expected.remove("opt0");
    }
    let jobs = select::plan(
        &tests,
        &Selection::tier(Tier::Full),
        &compiler,
        &none,
        &none,
    );
    assert!(jobs.iter().all(|job| job.configuration.name != "opt0"));
    assert_eq!(Tier::parse("quick"), Ok(Tier::Quick));
    assert_eq!(Tier::parse("full"), Ok(Tier::Full));
    assert_eq!(Tier::parse("soak"), Ok(Tier::Soak));
    assert!(Tier::parse("slow").unwrap_err().contains("is not a tier"));
    assert_eq!(CONFIGURATIONS[0].name, "opt0");
}

#[test]
fn samples_and_shards_partition_a_plan() {
    let suite = files(common::FIXTURE);
    let tests = load(suite.path());
    let compiler = identity();
    let none = BTreeSet::new();
    let everything = keys(&select::plan(
        &tests,
        &Selection::tier(Tier::Full),
        &compiler,
        &none,
        &none,
    ));
    let mut union = Vec::new();
    for shard in 1..=3 {
        let mut selection = Selection::tier(Tier::Full);
        selection.shard = Some((shard, 3));
        let jobs = keys(&select::plan(&tests, &selection, &compiler, &none, &none));
        assert!(jobs.len() >= everything.len() / 3 - 1 && jobs.len() <= everything.len() / 3 + 1);
        union.extend(jobs);
    }
    union.sort();
    let mut sorted = everything.clone();
    sorted.sort();
    assert_eq!(union, sorted);
    let sampled = |kept: u64, seed: u64| {
        let mut selection = Selection::tier(Tier::Full);
        selection.sample = Some((kept, seed));
        keys(&select::plan(&tests, &selection, &compiler, &none, &none))
    };
    assert!(sampled(0, 1).is_empty());
    assert_eq!(sampled(10_000, 1), everything);
    let half = sampled(5_000, 1);
    assert!(half.len() > 2 && half.len() < everything.len() - 2);
    assert_eq!(half, sampled(5_000, 1));
    assert_ne!(half, sampled(5_000, 2));
    assert!(sampled(2_000, 1).iter().all(|key| half.contains(key)));
}

#[test]
fn a_start_that_finds_the_program_busy_is_tried_again() {
    let busy = || std::io::Error::from_raw_os_error(libc::ETXTBSY);
    let mut calls = 0;
    let started = process::unless_busy(|| {
        calls += 1;
        if calls < 3 { Err(busy()) } else { Ok(calls) }
    });
    assert_eq!(started.unwrap(), 3);
    let mut calls = 0;
    let started: std::io::Result<()> = process::unless_busy(|| {
        calls += 1;
        Err(busy())
    });
    assert_eq!(started.unwrap_err().raw_os_error(), Some(libc::ETXTBSY));
    assert_eq!(calls, process::BUSY_TRIES + 1);
    let mut calls = 0;
    let started: std::io::Result<()> = process::unless_busy(|| {
        calls += 1;
        Err(std::io::Error::from_raw_os_error(libc::ENOENT))
    });
    assert_eq!(started.unwrap_err().raw_os_error(), Some(libc::ENOENT));
    assert_eq!(calls, 1);
}

proptest! {
    #[test]
    fn the_suite_is_its_files_without_hidden_ones_and_build_output(
        paths in prop::collection::btree_set(
            (prop::collection::vec(prop::sample::select(vec!["area", "nested", ".git", "target"]), 0..3),
             prop::sample::select(vec!["one.rs", "two.stdout", ".hidden"])),
            0..12,
        )
    ) {
        let suite = Scratch::new();
        let mut kept = Vec::new();
        for (directories, file) in &paths {
            let path: PathBuf = directories.iter().chain([file]).collect();
            suite.write(&path.display().to_string(), "contents");
            if !path.display().to_string().split('/').any(|part| part == "target" || part.starts_with('.')) {
                kept.push(path);
            }
        }
        kept.sort();
        prop_assert_eq!(basic::files(suite.path()), kept);
    }

    #[test]
    fn exits_survive_a_round_trip(code in any::<i32>(), signal in 1..64i32, reason in "[a-zA-Z /.:-]{0,24}") {
        for exit in [Exit::Code(code), Exit::Signal(signal), Exit::Timeout, Exit::Unstarted(reason.clone())] {
            prop_assert_eq!(Exit::try_from(exit.to_string()), Ok(exit));
        }
    }

    #[test]
    fn stdout_that_is_not_text_or_bytes_is_refused(junk in "(true|null|1.5|\\{\\}|\\[\"a\"\\])") {
        let json = format!("{{\"ran\":{{\"exit\":\"0\",\"stdout\":{junk}}}}}");
        prop_assert!(serde_json::from_str::<Verdict>(&json).is_err());
    }

    #[test]
    fn verdicts_survive_json(stdout in proptest::collection::vec(any::<u8>(), 0..64), code in any::<i32>()) {
        for verdict in [Verdict::Rejected, Verdict::Accepted, Verdict::Ran { exit: Exit::Code(code), stdout: stdout.clone() }] {
            let json = serde_json::to_string(&verdict).unwrap();
            prop_assert_eq!(serde_json::from_str::<Verdict>(&json).unwrap(), verdict);
        }
    }

    #[test]
    fn records_survive_json_lines(
        entries in proptest::collection::vec(("[a-z/#]{1,12}", 0..7usize, "\\PC{0,20}", 0.0..100.0f64), 0..12),
    ) {
        let records: Vec<Record> = entries
            .into_iter()
            .map(|(test, outcome, detail, seconds)| Record {
                suite: "basic".to_string(),
                test,
                configuration: "opt0".to_string(),
                outcome: Outcome::ALL[outcome],
                detail,
                command: String::new(),
                seconds,
            })
            .collect();
        let read = report::from_jsonl(&report::to_jsonl(&records)).unwrap();
        prop_assert_eq!(read.len(), records.len());
        for (read, written) in read.iter().zip(&records) {
            prop_assert_eq!(read.key(), written.key());
            prop_assert_eq!(read.outcome, written.outcome);
            prop_assert_eq!(&read.detail, &written.detail);
        }
        let counted: usize = report::counts(&records).values().flatten().sum();
        prop_assert_eq!(counted, records.len());
        let junit = report::junit(&records);
        prop_assert_eq!(junit.matches("<testcase ").count(), records.len());
    }

    #[test]
    fn quoted_words_reach_a_shell_intact(words in proptest::collection::vec("[ -~]{0,12}", 1..5)) {
        let line: Vec<String> = words.iter().map(|word| process::quote(word)).collect();
        let command = format!("for word in {}; do printf '%s\\n' \"$word\"; done", line.join(" "));
        let output = process::run(&shell(&command));
        let expected: String = words.iter().map(|word| format!("{word}\n")).collect();
        prop_assert_eq!(String::from_utf8(output.stdout).unwrap(), expected);
    }

    #[test]
    fn a_command_line_reproduces_its_arguments(arguments in proptest::collection::vec("[ -~]{0,10}", 0..4)) {
        let scratch = Scratch::new();
        let echo = script(&scratch, "echo arguments", "for word in \"$@\"; do printf '%s\\n' \"$word\"; done");
        let spec = Spec::new(&echo, scratch.path()).arguments(arguments);
        let direct = process::run(&spec);
        let through_shell = process::run(&shell(&spec.display()));
        prop_assert!(direct.success());
        prop_assert_eq!(direct.stdout, through_shell.stdout);
    }

    #[test]
    fn shards_cover_everything_and_balance(
        weights in proptest::collection::vec(0.0..30.0f64, 0..40),
        count in 1..8usize,
        rotation in 0..40usize,
    ) {
        let items: Vec<(String, f64)> = weights.iter().enumerate().map(|(index, weight)| (format!("test-{index}"), *weight)).collect();
        let assigned = select::shards(&items, count);
        prop_assert_eq!(assigned.len(), items.len());
        prop_assert!(assigned.iter().all(|shard| *shard < count));
        let mut loads = vec![0.0; count];
        for (item, shard) in items.iter().zip(&assigned) {
            loads[*shard] += item.1.max(0.001);
        }
        let heaviest = weights.iter().copied().fold(0.001, f64::max);
        let spread = loads.iter().copied().fold(0.0, f64::max) - loads.iter().copied().fold(f64::MAX, f64::min);
        prop_assert!(items.is_empty() || spread <= heaviest + 1e-9);
        let mut rotated = items.clone();
        rotated.rotate_left(rotation.min(items.len()));
        let again = select::shards(&rotated, count);
        for (item, shard) in rotated.iter().zip(&again) {
            let original = items.iter().position(|known| known.0 == item.0).unwrap();
            prop_assert_eq!(assigned[original], *shard);
        }
    }

    #[test]
    fn a_baseline_update_leaves_no_regressions(
        before in proptest::collection::btree_set("[a-e]", 0..5),
        results in proptest::collection::btree_map("[a-h]", 0..7usize, 0..8),
    ) {
        let baseline = Baseline {
            failures: before.iter().map(|test| format!("{test}@opt0")).collect(),
            recently_fixed: BTreeSet::new(),
        };
        let records: Vec<Record> = results.iter().map(|(test, outcome)| record(test, Outcome::ALL[*outcome])).collect();
        let updated = baseline.updated(&records);
        let comparison = updated.compare(&records);
        prop_assert!(comparison.regressions.is_empty());
        prop_assert!(comparison.fixed.is_empty());
        for test in &before {
            let key = format!("{test}@opt0");
            let passed = results.get(test).is_some_and(|outcome| Outcome::ALL[*outcome] == Outcome::Pass);
            prop_assert_eq!(updated.failures.contains(&key), !passed);
            prop_assert_eq!(updated.recently_fixed.contains(&key), passed);
        }
        let text = toml::to_string(&updated).unwrap();
        prop_assert_eq!(toml::from_str::<Baseline>(&text).unwrap(), updated);
    }

    #[test]
    fn the_stable_hash_spreads_names(seed in any::<u64>(), names in proptest::collection::btree_set("[a-z/]{4,12}", 64..65)) {
        let low = names.iter().filter(|name| select::stable_hash(seed, name) % 2 == 0).count();
        prop_assert!((12..=52).contains(&low), "{low}");
    }

    #[test]
    fn a_schedule_matches_a_plain_loop(jobs in proptest::collection::vec(any::<u16>(), 0..40), workers in 0..9usize) {
        let results = schedule(&jobs, workers, |job| u32::from(*job) + 1, |_, _| true);
        let expected: Vec<Option<u32>> = jobs.iter().map(|job| Some(u32::from(*job) + 1)).collect();
        prop_assert_eq!(results, expected);
    }
}

#[test]
fn a_bare_program_name_is_replaced_by_the_program_it_stands_for() {
    let tools = Scratch::new();
    let [empty, plain, proxies] = ["empty", "plain", "proxies"].map(|name| tools.path().join(name));
    script(&tools, "plain/candidate", "exit 0");
    script(&tools, "proxies/candidate", "exit 0");
    std::fs::create_dir_all(empty.join("candidate")).unwrap();
    let rustup = script(
        &tools,
        "proxies/rustup",
        "[ \"$1 $2\" = 'which candidate' ] && echo /toolchain/bin/candidate",
    );
    let name = Path::new("candidate");
    let plain_first = [empty.clone(), plain.clone(), proxies.clone()];
    assert_eq!(
        config::located(name, &plain_first, &rustup),
        plain.join("candidate")
    );
    let proxies_first = [empty, proxies.clone(), plain.clone()];
    assert_eq!(
        config::located(name, &proxies_first, &rustup),
        Path::new("/toolchain/bin/candidate")
    );
    let silent = script(&tools, "silent", "exit 0");
    let failing = script(&tools, "failing", "echo /somewhere/candidate; exit 1");
    for rustup in [silent, failing, PathBuf::from("/nonexistent/rustup")] {
        assert_eq!(
            config::located(name, &proxies_first, &rustup),
            proxies.join("candidate")
        );
    }
    assert_eq!(config::located(name, &[], &rustup), name);
    let absent = Path::new("absent");
    assert_eq!(config::located(absent, &proxies_first, &rustup), absent);

    let file = tools.write("project/assay.toml", "[candidate]\npath = \"candidate\"\n");
    let config = config::load(&file).unwrap();
    let mut environment = Environment::default();
    assert_eq!(run::candidate(&config, &environment).path, name);
    environment.path = vec![plain.clone()];
    assert_eq!(
        run::candidate(&config, &environment).path,
        plain.join("candidate")
    );
}

proptest! {
    #[test]
    fn a_path_to_a_program_is_left_as_it_is(
        directory in "d[a-z]{0,6}",
        name in "n[a-z]{0,6}",
        rooted in any::<bool>(),
    ) {
        let tools = Scratch::new();
        script(&tools, &name, "exit 0");
        script(&tools, &format!("{directory}/{name}"), "exit 0");
        let directories = [tools.path().to_path_buf(), tools.path().join(&directory)];
        let root = if rooted { tools.path().display().to_string() } else { ".".to_string() };
        let path = PathBuf::from(format!("{root}/{directory}/{name}"));
        let rustup = Path::new("/nonexistent/rustup");
        prop_assert_eq!(config::located(&path, &directories, rustup), path);
        let bare = config::located(Path::new(&name), &directories, rustup);
        prop_assert_eq!(bare, tools.path().join(&name));
    }
}

#[test]
fn the_reference_is_found_through_rustup_unless_a_project_names_it() {
    let named = config::reference(
        Some(PathBuf::from("/opt/rustc")),
        Path::new("/nonexistent/rustup"),
    );
    assert_eq!(named, Ok(PathBuf::from("/opt/rustc")));
    let found = config::reference(None, Path::new("rustup")).unwrap();
    assert!(found.ends_with("bin/rustc"), "{}", found.display());
    let tools = Scratch::new();
    let silent = script(&tools, "silent", "exit 0");
    let failing = script(&tools, "failing", "echo /somewhere/rustc; exit 1");
    for rustup in [silent, failing, PathBuf::from("/nonexistent/rustup")] {
        let error = config::reference(None, &rustup).unwrap_err();
        assert_eq!(
            error,
            "the reference toolchain 1.100.1 is not installed; run `assay doctor --install`"
        );
    }
}
