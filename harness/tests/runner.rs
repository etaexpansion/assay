mod common;

use std::collections::BTreeMap;
use std::time::Duration;

use assay::compiler::{self, Capabilities, Compiler, Observation, Templates};
use assay::directives::Target;
use assay::outcome::{Outcome, Record, Verdict};
use assay::process::Exit;
use assay::run::run_job;
use assay::scratch::Scratch;
use assay::select::Job;
use assay::suite::{CONFIGURATIONS, Test};
use proptest::prelude::*;

use common::{FIXTURE, files, find, identity, load, reference, saboteur, words};

fn outcomes(compiler: &Compiler, tests: &[Test]) -> BTreeMap<String, Outcome> {
    tests
        .iter()
        .flat_map(|test| {
            test.configurations()
                .into_iter()
                .map(move |configuration| Job {
                    test,
                    configuration,
                })
        })
        .map(|job| run_job(compiler, &job))
        .map(|record| (record.key(), record.outcome))
        .collect()
}

fn one(compiler: &Compiler, tests: &[Test], id: &str) -> Record {
    let test = find(tests, id);
    run_job(
        compiler,
        &Job {
            test,
            configuration: &CONFIGURATIONS[0],
        },
    )
}

#[test]
fn the_reference_passes_every_test_it_can_run() {
    let suite = files(FIXTURE);
    let tests = load(suite.path());
    let results = outcomes(&identity(), &tests);
    let expected_skips = [
        "basic/skip/other-target",
        "basic/skip/nightly",
        "basic/skip/mir",
        "basic/skip/dylib",
    ];
    for (key, outcome) in &results {
        let skipped = expected_skips.iter().any(|skip| key.starts_with(skip));
        let broken = key.starts_with("basic/aux/broken") || key.starts_with("basic/aux/deep");
        let expected = match (skipped, broken) {
            (true, _) => Outcome::Skip,
            (_, true) => Outcome::Fail,
            _ => Outcome::Pass,
        };
        assert_eq!(*outcome, expected, "{key}");
    }
    assert!(results.contains_key("basic/run/pass@opt3-abort"));
    assert!(results.contains_key("basic/run/revisions#two@opt3"));
    assert!(!results.contains_key("basic/run/fail@opt0-abort"));
    assert!(!results.contains_key("basic/check/accept@opt3"));
    assert!(
        !results
            .keys()
            .any(|key| key.contains("support") || key.contains("project"))
    );
}

#[test]
fn capabilities_decide_what_is_skipped() {
    let suite = files(FIXTURE);
    let tests = load(suite.path());
    let mut compiler = identity();
    compiler.capabilities = Capabilities {
        reject: false,
        unwind: false,
        nightly_features: true,
        custom_mir: true,
        crate_types: vec!["bin".to_string(), "dylib".to_string()],
        ..Capabilities::default()
    };
    let results = outcomes(&compiler, &tests);
    let outcome = |key: &str| results[key];
    assert_eq!(outcome("basic/check/reject@opt0"), Outcome::Skip);
    assert_eq!(outcome("basic/run/fail@opt0"), Outcome::Skip);
    assert_eq!(outcome("basic/run/pass@opt0"), Outcome::Skip);
    assert_eq!(outcome("basic/run/pass@opt0-abort"), Outcome::Pass);
    assert_eq!(outcome("basic/skip/nightly@opt0-abort"), Outcome::Pass);
    assert_eq!(outcome("basic/skip/mir@opt3-abort"), Outcome::Pass);
    assert_eq!(outcome("basic/skip/dylib@opt0"), Outcome::Pass);
    assert_eq!(outcome("basic/aux/uses@opt0-abort"), Outcome::Skip);
    assert_eq!(outcome("basic/check/accept@opt0"), Outcome::Pass);
    let reason = |compiler: &Compiler, id: &str, configuration: usize| {
        compiler
            .skip_reason(find(&tests, id), &CONFIGURATIONS[configuration])
            .unwrap()
    };
    assert_eq!(
        reason(&compiler, "basic/check/reject", 0),
        "needs the `reject` capability"
    );
    assert_eq!(
        reason(&compiler, "basic/run/pass", 0),
        "needs the `unwind` capability"
    );
    assert_eq!(
        reason(&compiler, "basic/aux/uses", 2),
        "needs the crate type `proc-macro`"
    );
    assert_eq!(
        reason(&compiler, "basic/skip/other-target", 2),
        "is not for this target"
    );
    compiler.capabilities = Capabilities::default();
    assert_eq!(
        reason(&compiler, "basic/skip/nightly", 0),
        "needs the `nightly-features` capability"
    );
    assert_eq!(
        reason(&compiler, "basic/skip/mir", 0),
        "needs the `custom-mir` capability"
    );
    assert_eq!(
        reason(&compiler, "basic/skip/dylib", 0),
        "needs the crate type `dylib`"
    );
    compiler.capabilities.crate_types = vec!["proc-macro".to_string()];
    assert_eq!(
        reason(&compiler, "basic/aux/uses", 0),
        "needs the crate type `rlib`"
    );
}

fn templates() -> Templates {
    Templates {
        check: words(&["check", "{source}", "--edition={edition}"]),
        build: words(&["build", "{source}", "{output}", "{edition}", "{opt-level}"]),
        crash_status: vec![70],
    }
}

fn translator(scratch: &Scratch) -> Compiler {
    let rustc = reference().display().to_string();
    let body = format!(
        "mode=$1\nsource=$2\nshift 2\nif grep -q 'failure-status' \"$source\"; then exit 70; fi\nif grep -q abort \"$source\"; then exit 101; fi\ncase $mode in\ncheck) exec {rustc:?} \"$source\" --emit=metadata \"$1\";;\nbuild) exec {rustc:?} \"$source\" -o \"$1\" --edition \"$2\" -Copt-level=\"$3\";;\nesac"
    );
    let mut compiler = saboteur(scratch, "translator", &body);
    compiler.templates = Some(templates());
    compiler.capabilities.crate_types = vec!["bin".to_string()];
    compiler
}

#[test]
fn a_candidate_with_a_command_line_of_its_own_is_run_by_its_templates() {
    let suite = files(FIXTURE);
    let tests = load(suite.path());
    let scratch = Scratch::new();
    let compiler = translator(&scratch);
    let results = outcomes(&compiler, &tests);
    let outcome = |key: &str| results[key];
    assert_eq!(outcome("basic/run/pass@opt0"), Outcome::Pass);
    assert_eq!(outcome("basic/run/pass@opt3"), Outcome::Pass);
    assert_eq!(outcome("basic/run/pass@opt0-abort"), Outcome::Skip);
    assert_eq!(outcome("basic/run/fail@opt3"), Outcome::Pass);
    assert_eq!(outcome("basic/run/edition@opt0"), Outcome::Pass);
    assert_eq!(outcome("basic/run/bare-cfg@opt3"), Outcome::Pass);
    assert_eq!(outcome("basic/check/accept@opt0"), Outcome::Pass);
    assert_eq!(outcome("basic/check/reject@opt0"), Outcome::Pass);
    assert_eq!(outcome("basic/check/build-fail@opt0"), Outcome::Pass);
    assert_eq!(outcome("basic/run/status@opt0"), Outcome::Crash);
    assert_eq!(outcome("basic/run/crash@opt0"), Outcome::Fail);
    for skipped in [
        "basic/run/arguments@opt0",
        "basic/run/revisions#one@opt0",
        "basic/check/build-pass@opt0",
        "basic/aux/uses@opt0",
        "basic/skip/nightly@opt0",
    ] {
        assert_eq!(outcome(skipped), Outcome::Skip, "{skipped}");
    }
    let crashed = one(&compiler, &tests, "basic/run/status");
    assert_eq!(crashed.detail, "the compiler exited with status 70");
    let rejected = one(&compiler, &tests, "basic/run/crash");
    assert!(
        rejected.detail.ends_with("found: rejected"),
        "{}",
        rejected.detail
    );
    let passed = one(&compiler, &tests, "basic/run/edition");
    let program = "/program 2015 0 && ";
    assert!(passed.command.contains(" build "), "{}", passed.command);
    assert!(passed.command.contains(program), "{}", passed.command);
    let checked = one(&compiler, &tests, "basic/check/accept");
    assert!(
        checked.command.contains(" check ")
            && checked.command.ends_with("accept.rs --edition=2015"),
        "{}",
        checked.command
    );

    let reason = |compiler: &Compiler, id: &str, configuration: usize| {
        compiler.skip_reason(find(&tests, id), &CONFIGURATIONS[configuration])
    };
    let command_line = Some("needs rustc's command line".to_string());
    assert_eq!(reason(&compiler, "basic/run/arguments", 0), command_line);
    assert_eq!(
        reason(&compiler, "basic/run/revisions#one", 0),
        command_line
    );
    assert_eq!(reason(&compiler, "basic/check/build-pass", 0), command_line);
    assert_eq!(reason(&compiler, "basic/run/pass", 2), command_line);
    assert_eq!(reason(&compiler, "basic/run/pass", 1), None);
    assert_eq!(
        reason(&compiler, "basic/aux/uses", 0),
        Some("needs the crate type `proc-macro`".to_string())
    );
    let mut bare = compiler.clone();
    bare.templates = Some(Templates {
        check: words(&["check", "{source}"]),
        build: words(&["build", "{source}", "{output}"]),
        crash_status: vec![compiler::CRASH_STATUS],
    });
    assert_eq!(
        reason(&bare, "basic/run/edition", 0),
        Some("needs an edition, and the candidate's commands take none".to_string())
    );
    assert_eq!(
        reason(&bare, "basic/run/pass", 1),
        Some("needs an optimization level, and the candidate's commands take none".to_string())
    );
    assert_eq!(reason(&bare, "basic/run/pass", 0), None);
    assert_eq!(reason(&bare, "basic/check/accept", 0), None);
}

#[test]
fn templates_are_filled_in_and_checked_for_what_they_need() {
    let suite = files(FIXTURE);
    let tests = load(suite.path());
    let own = templates();
    assert_eq!(own.problem(), None);
    let edition = find(&tests, "basic/run/edition");
    let scratch = std::path::Path::new("/scratch");
    assert_eq!(
        own.arguments(edition, &CONFIGURATIONS[1], scratch),
        [
            "build",
            &edition.path.display().to_string(),
            "/scratch/program",
            "2015",
            "3"
        ]
    );
    let accept = find(&tests, "basic/check/accept");
    assert_eq!(
        own.arguments(accept, &CONFIGURATIONS[0], scratch),
        [
            "check",
            &accept.path.display().to_string(),
            "--edition=2015"
        ]
    );
    let lacking = |check: &[&str], build: &[&str]| {
        let templates = Templates {
            check: words(check),
            build: words(build),
            crash_status: Vec::new(),
        };
        templates.problem().unwrap()
    };
    let build = ["-o", "{output}", "{source}"];
    assert_eq!(lacking(&["--check"], &build), "`check` needs `{source}`");
    assert_eq!(
        lacking(&["{source}"], &["-o", "{output}"]),
        "`build` needs `{source}`"
    );
    assert_eq!(
        lacking(&["{source}"], &["--in={source}"]),
        "`build` needs `{output}`"
    );
    let read: Templates =
        toml::from_str("check = [\"{source}\"]\nbuild = [\"{source}\", \"{output}\"]\n").unwrap();
    assert_eq!(read.crash_status, [compiler::CRASH_STATUS]);
    assert_eq!(read.problem(), None);
}

#[test]
fn a_compiler_that_accepts_everything_fails() {
    let suite = files(FIXTURE);
    let tests = load(suite.path());
    let tools = Scratch::new();
    let compiler = saboteur(&tools, "accept", "exit 0");
    let rejected = one(&compiler, &tests, "basic/check/reject");
    assert_eq!(rejected.outcome, Outcome::Fail);
    assert_eq!(rejected.detail, "expected: rejected\n   found: accepted");
    assert!(rejected.command.contains("check/reject.rs"));
    assert_eq!(
        one(&compiler, &tests, "basic/check/accept").outcome,
        Outcome::Pass
    );
    let ran = one(&compiler, &tests, "basic/run/pass");
    assert_eq!(ran.outcome, Outcome::Fail);
    assert!(
        ran.detail.contains("found: ran, exit status unstarted"),
        "{}",
        ran.detail
    );
}

#[test]
fn a_compiler_that_rejects_everything_fails() {
    let suite = files(FIXTURE);
    let tests = load(suite.path());
    let tools = Scratch::new();
    let compiler = saboteur(&tools, "reject", "exit 1");
    assert_eq!(
        one(&compiler, &tests, "basic/check/reject").outcome,
        Outcome::Pass
    );
    assert_eq!(
        one(&compiler, &tests, "basic/check/accept").outcome,
        Outcome::Fail
    );
    let ran = one(&compiler, &tests, "basic/run/pass");
    assert_eq!(
        ran.detail,
        "expected: ran, exit status 0, stdout \"hello\\n\"\n   found: rejected"
    );
}

#[test]
fn a_compiler_that_dies_crashes() {
    let suite = files(FIXTURE);
    let tests = load(suite.path());
    let tools = Scratch::new();
    let panics = one(
        &saboteur(&tools, "ice", "exit 101"),
        &tests,
        "basic/check/reject",
    );
    assert_eq!(panics.outcome, Outcome::Crash);
    assert_eq!(panics.detail, "the compiler exited with status 101");
    let killed = one(
        &saboteur(&tools, "segv", "kill -SEGV $$"),
        &tests,
        "basic/check/accept",
    );
    assert_eq!(killed.outcome, Outcome::Crash);
    assert_eq!(
        killed.detail,
        format!("the compiler was killed by signal {}", libc::SIGSEGV)
    );
}

#[test]
fn a_compiler_that_hangs_times_out() {
    let suite = files(FIXTURE);
    let tests = load(suite.path());
    let tools = Scratch::new();
    let mut compiler = saboteur(&tools, "hang", "sleep 600");
    compiler.compile_timeout = Duration::from_millis(200);
    let hung = one(&compiler, &tests, "basic/check/accept");
    assert_eq!(hung.outcome, Outcome::Timeout);
    assert_eq!(hung.detail, "the compiler ran out of time");
}

#[test]
fn a_compiler_that_cannot_start_is_a_harness_error() {
    let suite = files(FIXTURE);
    let tests = load(suite.path());
    let missing = one(
        &Compiler::new("/nonexistent/compiler"),
        &tests,
        "basic/check/accept",
    );
    assert_eq!(missing.outcome, Outcome::Infra);
    assert!(
        missing
            .detail
            .starts_with("the compiler could not be started: ")
    );
}

#[test]
fn a_result_that_changes_on_rerun_is_flaky() {
    let suite = files(FIXTURE);
    let tests = load(suite.path());
    let tools = Scratch::new();
    let marker = tools.path().join("ran-before");
    let body = format!(
        "if [ -e {0} ]; then exit 0; fi\ntouch {0}\nexit 1",
        marker.display()
    );
    let flaky = one(
        &saboteur(&tools, "flaky", &body),
        &tests,
        "basic/check/accept",
    );
    assert_eq!(flaky.outcome, Outcome::Flaky);
    assert!(
        flaky.detail.starts_with("two runs disagreed"),
        "{}",
        flaky.detail
    );
}

#[test]
fn a_program_that_never_finishes_times_out() {
    let suite = files(&[(
        "spin.rs",
        "//@ run-pass\nfn main() { loop { std::hint::spin_loop(); } }\n",
    )]);
    let tests = load(suite.path());
    let mut compiler = identity();
    compiler.run_timeout = Duration::from_millis(300);
    let spun = one(&compiler, &tests, "basic/spin");
    assert_eq!(spun.outcome, Outcome::Timeout);
    assert_eq!(spun.detail, "the program ran out of time");
}

#[test]
fn wrong_output_and_wrong_exit_status_fail() {
    let suite = files(&[
        (
            "output.rs",
            "//@ run-pass\nfn main() { println!(\"actual\"); }\n",
        ),
        ("output.stdout", "expected\n"),
        (
            "status.rs",
            "//@ run-pass\nfn main() { std::process::exit(3); }\n",
        ),
    ]);
    let tests = load(suite.path());
    let output = one(&identity(), &tests, "basic/output");
    assert_eq!(output.outcome, Outcome::Fail);
    assert_eq!(
        output.detail,
        "expected: ran, exit status 0, stdout \"expected\\n\"\n   found: ran, exit status 0, stdout \"actual\\n\""
    );
    assert_eq!(
        one(&identity(), &tests, "basic/status").outcome,
        Outcome::Fail
    );
}

#[test]
fn error_lines_must_match_an_annotation() {
    let suite = files(&[
        (
            "marked.rs",
            "fn main() {\n    let number: u8 = \"text\"; //~ ERROR\n}\n",
        ),
        (
            "elsewhere.rs",
            "fn main() {\n    let number: u8 = \"text\";\n    let fine = 1; //~ ERROR\n}\n",
        ),
        (
            "unmarked.rs",
            "fn main() {\n    let number: u8 = \"text\";\n}\n",
        ),
    ]);
    let tests = load(suite.path());
    let mut compiler = identity();
    compiler.capabilities.error_lines = true;
    assert_eq!(
        one(&compiler, &tests, "basic/marked").outcome,
        Outcome::Pass
    );
    let elsewhere = one(&compiler, &tests, "basic/elsewhere");
    assert_eq!(elsewhere.outcome, Outcome::Fail);
    assert_eq!(
        elsewhere.detail,
        "rejected, but with no error on an annotated line"
    );
    assert!(elsewhere.command.contains("--error-format=json"));
    assert_eq!(
        one(&compiler, &tests, "basic/unmarked").outcome,
        Outcome::Pass
    );
    assert_eq!(
        one(&identity(), &tests, "basic/elsewhere").outcome,
        Outcome::Pass
    );
}

#[test]
fn error_lines_are_read_from_json_diagnostics() {
    let stderr = concat!(
        "not json\n",
        "{\"level\":\"warning\",\"spans\":[{\"is_primary\":true,\"line_start\":1}]}\n",
        "{\"level\":\"error\",\"spans\":[{\"is_primary\":false,\"line_start\":2},{\"is_primary\":true,\"line_start\":3}]}\n",
        "{\"level\":\"error\"}\n",
        "{\"level\":\"error\",\"spans\":[{\"is_primary\":true}]}\n",
        "{\"level\":\"error\",\"spans\":[{\"is_primary\":true,\"line_start\":40,\"expansion\":",
        "{\"span\":{\"line_start\":9,\"expansion\":{\"span\":{\"line_start\":7,\"expansion\":null}}}}}]}\n",
    );
    assert_eq!(compiler::error_lines(stderr.as_bytes()), vec![3, 40, 9, 7]);
}

#[test]
fn judging_covers_every_observation() {
    let ran = |text: &str| Verdict::Ran {
        exit: Exit::Code(0),
        stdout: text.as_bytes().to_vec(),
    };
    let judge = |observation| compiler::judge(&ran("a"), &observation);
    assert_eq!(
        judge(Observation::Verdict(ran("a"))),
        (Outcome::Pass, String::new())
    );
    assert_eq!(judge(Observation::Verdict(ran("b"))).0, Outcome::Fail);
    assert_eq!(judge(Observation::Unmarked).0, Outcome::Fail);
    assert_eq!(
        judge(Observation::Crash("x".to_string())),
        (Outcome::Crash, "x".to_string())
    );
    assert_eq!(
        judge(Observation::Timeout("y".to_string())),
        (Outcome::Timeout, "y".to_string())
    );
    assert_eq!(
        judge(Observation::Infra("z".to_string())),
        (Outcome::Infra, "z".to_string())
    );
    assert_eq!(Verdict::Rejected.to_string(), "rejected");
    assert_eq!(Verdict::Accepted.to_string(), "accepted");
}

#[test]
fn a_test_is_nightly_when_an_auxiliary_crate_turns_on_a_feature() {
    let suite = files(&[
        (
            "uses.rs",
            "//@ run-pass\n//@ aux-build: outer.rs\n//@ aux-build: inner.rs\n//@ aux-crate: named=plain.rs\n\
             extern crate outer;\nfn main() { println!(\"{} {}\", outer::one(), named::two()); }\n",
        ),
        ("uses.stdout", "1 2\n"),
        (
            "auxiliary/outer.rs",
            "//@ aux-build: inner.rs\nextern crate inner;\npub fn one() -> u32 { inner::one() }\n",
        ),
        (
            "auxiliary/inner.rs",
            "#![feature(never_type)]\npub fn one() -> u32 { let _: Option<!> = None; 1 }\n",
        ),
        ("auxiliary/plain.rs", "pub fn two() -> u32 { 2 }\n"),
        (
            "stable.rs",
            "//@ run-pass\n//@ aux-build: plain.rs\n//@ proc-macro: missing.rs\nfn main() {}\n",
        ),
    ]);
    let tests = load(suite.path());
    let uses = find(&tests, "basic/uses");
    assert!(uses.nightly);
    assert!(!find(&tests, "basic/stable").nightly);
    let support = assay::suite::support(&uses.path, &uses.props, &Target::host());
    assert!(support.contains("inner::one()") && support.contains("never_type"));
    assert_eq!(support.matches("never_type").count(), 1);
    let skipped = one(&identity(), &tests, "basic/uses");
    assert_eq!(skipped.outcome, Outcome::Skip);
    assert_eq!(skipped.detail, "needs the `nightly-features` capability");
    let mut nightly = identity();
    nightly.capabilities.nightly_features = true;
    assert_eq!(one(&nightly, &tests, "basic/uses").outcome, Outcome::Pass);
}

#[test]
fn the_time_a_test_harness_took_is_left_out() {
    let printed = b"\nrunning 1 test\ntest one ... ok\n\ntest result: ok. 1 passed; finished in 0.01s\n\ntest result: FAILED. 0 passed; finished in 12.50s";
    assert_eq!(
        String::from_utf8(compiler::untimed(printed)).unwrap(),
        "\nrunning 1 test\ntest one ... ok\n\ntest result: ok. 1 passed\n\ntest result: FAILED. 0 passed"
    );
    let other = b"it; finished in 3s\ntest result: unfinished\n";
    assert_eq!(compiler::untimed(other), other);
}

proptest! {
    #[test]
    fn only_summary_lines_lose_their_time(
        lines in prop::collection::vec(("(test result: )?", "[a-z .;]{0,12}", "(; finished in [0-9]\\.[0-9]{2}s)?"), 0..6),
        ends in any::<bool>(),
    ) {
        let whole = |(summary, text, time): &(String, String, String)| format!("{summary}{text}{time}");
        let timed: Vec<String> = lines.iter().map(whole).collect();
        let mut printed = timed.join("\n");
        if ends {
            printed.push('\n');
        }
        let untimed = compiler::untimed(printed.as_bytes());
        let untimed = String::from_utf8(untimed).unwrap();
        prop_assert_eq!(compiler::untimed(untimed.as_bytes()), untimed.as_bytes());
        prop_assert_eq!(untimed.lines().count(), printed.lines().count());
        prop_assert_eq!(untimed.ends_with('\n'), printed.ends_with('\n'));
        for (after, before) in untimed.lines().zip(printed.lines()) {
            prop_assert!(before.starts_with(after));
            if before.starts_with("test result: ") {
                prop_assert!(!after.contains("; finished in "));
            } else {
                prop_assert_eq!(after, before);
            }
        }
    }
}
