mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use assay::cargo::{self, Cargo, Project, Status};
use assay::compiler::Compiler;
use assay::config;
use assay::outcome::{Outcome, Record};
use assay::sandbox::{Kind, Sandbox};
use assay::scratch::Scratch;
use assay::select::{self, Selection, Tier};
use proptest::prelude::*;

use common::{environment, files, reference, script, words};

const OUTPUT: &str = "   Compiling demo v0.1.0 (/somewhere/demo)
test before any unit ... ok
    Finished `test` profile [unoptimized + debuginfo] target(s) in 0.54s
     Running unittests src/lib.rs (target/debug/build/demo/f5c2/out/demo-f5c2b31a1143b418)

running 4 tests
test tests::skipped ... ignored
test tests::adds ... ok
test tests::fails ... FAILED
test tests::panics - should panic ... ok
test tests::reasoned ... ignored, takes an hour

failures:

---- tests::fails stdout ----
noise

failures:
    tests::fails

test result: FAILED. 2 passed; 1 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.00s

error: test failed, to rerun pass `--lib`
     Running unittests src/main.rs (target/debug/deps/demo-5e29c5fa67e06bf7)

running 1 test
test in_main ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

     Running tests/custom.rs (target/debug/deps/custom-3a73ee0a8ad7bec0)
custom harness ran
error: test failed, to rerun pass `--test custom`

Caused by:
  process didn't exit successfully: `/somewhere/custom-3a73ee0a8ad7bec0` (exit status: 3)
     Running tests/plain.rs (plain)
     Running tests/aborted.rs (target/debug/deps/aborted-0123456789abcdef)

running 2 tests
test finishes ... ok
test dies ...
     Running not a unit
     Running nor this)
   Doc-tests demo

running 1 test
test src/lib.rs - add (line 3) ... ok

test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s

error: 2 targets failed:
    `--lib`
    `--test custom`
";

#[test]
fn test_results_are_read_from_the_output_of_cargo() {
    let expected = [
        ("demo:src/lib.rs::tests::skipped", Status::Ignored),
        ("demo:src/lib.rs::tests::adds", Status::Passed),
        ("demo:src/lib.rs::tests::fails", Status::Failed),
        (
            "demo:src/lib.rs::tests::panics - should panic",
            Status::Passed,
        ),
        ("demo:src/lib.rs::tests::reasoned", Status::Ignored),
        ("demo:src/main.rs::in_main", Status::Passed),
        ("custom:tests/custom.rs::main", Status::Failed),
        ("plain:tests/plain.rs::main", Status::Passed),
        ("aborted:tests/aborted.rs::finishes", Status::Passed),
        ("aborted:tests/aborted.rs::dies", Status::Failed),
        ("doc:demo::src/lib.rs - add (line 3)", Status::Passed),
    ];
    let expected: BTreeMap<String, Status> = expected
        .into_iter()
        .map(|(name, status)| (name.to_string(), status))
        .collect();
    assert_eq!(cargo::results(OUTPUT), expected);
    assert_eq!(cargo::results(""), BTreeMap::new());
}

const DEMO: &[(&str, &str)] = &[
    (
        "cargo/demo/Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[[test]]\nname = \"custom\"\nharness = false\n",
    ),
    (
        "cargo/demo/src/lib.rs",
        "/// Adds.\n///\n/// ```\n/// assert_eq!(demo::add(1, 2), 3);\n/// ```\npub fn add(a: u32, b: u32) -> u32 {\n    a + b\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn adds() {\n        assert_eq!(super::add(1, 2), 3);\n    }\n    #[test]\n    fn fails() {\n        assert_eq!(super::add(1, 2), 4);\n    }\n    #[test]\n    #[ignore]\n    fn skipped() {}\n}\n",
    ),
    (
        "cargo/demo/tests/custom.rs",
        "fn main() {\n    std::process::exit(3);\n}\n",
    ),
    (
        "cargo/demo/tests/integration.rs",
        "#[test]\nfn it_works() {\n    assert_eq!(demo::add(2, 2), 4);\n}\n",
    ),
    ("cargo/demo/target/debug/stale", "left by an earlier build"),
    (
        "cargo/demo/passing.txt",
        "demo:src/lib.rs::tests::adds\n\n  demo:src/lib.rs::tests::fails\ndemo:src/lib.rs::tests::skipped\ndemo:src/lib.rs::tests::absent\ncustom:tests/custom.rs::main\nintegration:tests/integration.rs::it_works\ndoc:demo::src/lib.rs - add (line 3)\n",
    ),
];

fn installed() -> PathBuf {
    config::reference(None, Path::new("rustup")).unwrap()
}

fn driver(candidate: impl Into<PathBuf>) -> Cargo {
    let mut cargo = Cargo::beside(&installed(), &Compiler::new(candidate));
    cargo.jobs = 4;
    cargo
}

fn only(root: &Path) -> Project {
    let mut projects = cargo::projects(root, "basic");
    assert_eq!(projects.len(), 1);
    projects.remove(0)
}

fn outcomes(records: &[Record]) -> Vec<(&str, Outcome, &str)> {
    records
        .iter()
        .map(|record| (record.test.as_str(), record.outcome, record.detail.as_str()))
        .collect()
}

#[test]
fn projects_are_the_directories_with_a_manifest_and_a_list() {
    let suite = files(DEMO);
    suite.write("area/passing.txt", "not a project\n");
    suite.write(
        "cargo/demo/inner/Cargo.toml",
        "[package]\nname = \"inner\"\n\n[lib]\nproc-macro = true\n",
    );
    suite.write(
        "cargo/demo/outputs/Cargo.toml",
        "[lib]\ncrate-type = [\"cdylib\", \"rlib\"]\n",
    );
    suite.write("cargo/demo/broken/Cargo.toml", "this is not TOML");
    let project = only(suite.path());
    assert_eq!(project.suite, "basic");
    assert_eq!(project.id, "basic/cargo/demo");
    assert_eq!(project.key(), "basic/cargo/demo@dev");
    assert_eq!(project.directory, suite.path().join("cargo/demo"));
    assert_eq!(project.tags, ["basic", "cargo", "demo"]);
    assert_eq!(project.tier, Tier::Quick);
    assert_eq!(project.passing.len(), 7);
    assert_eq!(project.passing[1], "demo:src/lib.rs::tests::fails");
    assert_eq!(project.crate_types, ["cdylib", "proc-macro", "rlib"]);
    assert_eq!(cargo::projects(Path::new("/nonexistent"), "basic"), []);
}

#[test]
fn each_listed_test_is_judged_once_the_package_builds() {
    let suite = files(DEMO);
    let project = only(suite.path());
    let cargo = driver(reference());
    let records = cargo.run(&project);
    let failed = "the test fails";
    assert_eq!(
        outcomes(&records),
        [
            ("basic/cargo/demo", Outcome::Pass, ""),
            (
                "basic/cargo/demo::demo:src/lib.rs::tests::adds",
                Outcome::Pass,
                ""
            ),
            (
                "basic/cargo/demo::demo:src/lib.rs::tests::fails",
                Outcome::Fail,
                failed
            ),
            (
                "basic/cargo/demo::demo:src/lib.rs::tests::skipped",
                Outcome::Fail,
                "the test is ignored"
            ),
            (
                "basic/cargo/demo::demo:src/lib.rs::tests::absent",
                Outcome::Fail,
                "the test did not run"
            ),
            (
                "basic/cargo/demo::custom:tests/custom.rs::main",
                Outcome::Fail,
                failed
            ),
            (
                "basic/cargo/demo::integration:tests/integration.rs::it_works",
                Outcome::Pass,
                ""
            ),
        ]
    );
    let first = &records[0];
    assert_eq!(
        (first.suite.as_str(), first.configuration.as_str()),
        ("basic", "dev")
    );
    assert!(first.seconds > 0.0);
    let reproduce = format!(
        "cd {} && RUSTC=rustc {} test --workspace --offline",
        project.directory.display(),
        cargo.program.display()
    );
    assert_eq!(first.command, reproduce);
    assert!(!project.directory.join("Cargo.lock").exists());

    let mut documented = driver(installed());
    documented.doc_tests = true;
    let records = documented.run(&project);
    assert_eq!(records.len(), 8);
    assert_eq!(
        outcomes(&records)[7],
        (
            "basic/cargo/demo::doc:demo::src/lib.rs - add (line 3)",
            Outcome::Pass,
            ""
        )
    );
    assert!(
        records[0]
            .command
            .contains(&format!("RUSTC={} ", installed().display()))
    );
}

#[test]
fn a_package_that_does_not_build_has_one_result() {
    let suite = files(DEMO);
    let project = only(suite.path());
    let tools = Scratch::new();
    let refuses = driver(script(&tools, "refuses", "exit 1"));
    let records = refuses.run(&project);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].outcome, Outcome::Fail);
    assert!(
        records[0]
            .detail
            .starts_with("`cargo build` did not finish (status 101)\n"),
        "{}",
        records[0].detail
    );

    suite.write(
        "cargo/demo/tests/integration.rs",
        "compile_error!(\"this test does not build\");\n",
    );
    let records = driver(reference()).run(&project);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].outcome, Outcome::Fail);
    let detail = &records[0].detail;
    assert!(
        detail.starts_with("`cargo test --no-run` did not finish (status 101)\n"),
        "{detail}"
    );
    assert!(detail.lines().count() <= 41, "{detail}");

    suite.write(
        "cargo/demo/tests/integration.rs",
        "#[test]\nfn stops_cargo() {\n    let kill = \"kill -9 $(ps -o ppid= -p $PPID)\";\n    std::process::Command::new(\"sh\").args([\"-c\", kill]).status().unwrap();\n    std::thread::sleep(std::time::Duration::from_secs(1));\n}\n",
    );
    let records = driver(reference()).run(&project);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].outcome, Outcome::Fail);
    assert!(
        records[0]
            .detail
            .starts_with("`cargo test` did not finish (status signal 9)\n"),
        "{}",
        records[0].detail
    );

    let mut slow = driver(script(&tools, "hangs", "sleep 30"));
    slow.timeout = Duration::from_secs(1);
    let records = slow.run(&project);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].outcome, Outcome::Timeout);
    assert!(
        records[0]
            .detail
            .starts_with("`cargo build` did not finish (status timeout)"),
        "{}",
        records[0].detail
    );
}

#[test]
fn a_project_the_candidate_cannot_take_is_skipped_and_a_missing_one_is_a_harness_error() {
    let suite = files(DEMO);
    let mut project = only(suite.path());
    let mut cargo = driver(reference());
    cargo.candidate.capabilities.cargo = false;
    assert_eq!(
        outcomes(&cargo.run(&project)),
        [(
            "basic/cargo/demo",
            Outcome::Skip,
            "needs the `cargo` capability"
        )]
    );
    cargo.candidate.capabilities.cargo = true;
    project.crate_types = vec!["rlib".to_string(), "dylib".to_string()];
    assert_eq!(
        outcomes(&cargo.run(&project)),
        [(
            "basic/cargo/demo",
            Outcome::Skip,
            "needs the `dylib` crate type"
        )]
    );
    project.crate_types.clear();
    project.directory = PathBuf::from("/nonexistent/project");
    assert_eq!(
        outcomes(&cargo.run(&project)),
        [(
            "basic/cargo/demo",
            Outcome::Infra,
            "`/nonexistent/project/Cargo.toml` does not exist"
        )]
    );
    cargo.program = PathBuf::from("/nonexistent/cargo");
    assert_eq!(
        outcomes(&cargo.run(&project)),
        [(
            "basic/cargo/demo",
            Outcome::Infra,
            "`/nonexistent/cargo` does not exist"
        )]
    );
}

const LOCK: &str = "# This file is automatically @generated by Cargo.\n# It is not intended for manual editing.\nversion = 4\n\n[[package]]\nname = \"demo\"\nversion = \"0.1.0\"\n";

const SURROUNDINGS: &str = "#[test]
fn the_surroundings_are_as_asked() {
    let variable = |name: &str| std::env::var(name).unwrap_or_default();
    assert_eq!(variable(\"DEMO_VARIABLE\"), \"set\");
    assert!(variable(\"CARGO_HOME\").ends_with(\"/cargo-home\"));
    let secret = variable(\"DEMO_SECRET\");
    assert!(secret.is_empty() || std::fs::read(&secret).is_err());
    let confined = variable(\"DEMO_CONFINED\") == \"yes\";
    assert!(!confined || variable(\"HOME\").ends_with(\"/home\"));
    assert!(!confined || variable(\"TMPDIR\").ends_with(\"/tmp\"));
    std::fs::write(\"written-by-the-test\", \"\").unwrap();
}
";

fn surrounded() -> (Scratch, Project) {
    let suite = files(DEMO);
    suite.write("cargo/demo/tests/surroundings.rs", SURROUNDINGS);
    suite.write(
        "cargo/demo/passing.txt",
        "surroundings:tests/surroundings.rs::the_surroundings_are_as_asked\n",
    );
    let project = only(suite.path());
    (suite, project)
}

fn passes(records: &[Record]) -> Vec<bool> {
    let passed = |record: &Record| record.outcome == Outcome::Pass;
    records.iter().map(passed).collect()
}

#[test]
fn cargo_can_be_held_to_a_lock_file_and_given_a_home_and_variables() {
    let (suite, project) = surrounded();
    let mut cargo = driver(reference());
    cargo.home = Some(suite.path().join("cargo-home"));
    cargo.environment = vec![("DEMO_VARIABLE".to_string(), "set".to_string())];
    assert_eq!(passes(&cargo.run(&project)), [true, true]);
    cargo.locked = true;
    let unlocked = cargo.run(&project);
    assert_eq!(unlocked.len(), 1);
    assert!(
        unlocked[0]
            .detail
            .starts_with("`cargo build` did not finish (status 101)\n"),
        "{}",
        unlocked[0].detail
    );
    suite.write("cargo/demo/Cargo.lock", LOCK);
    assert_eq!(passes(&cargo.run(&project)), [true, true]);
}

fn confined(suite: &Scratch, sandbox: Sandbox) -> Cargo {
    let mut cargo = driver(installed());
    cargo.home = Some(suite.path().join("cargo-home"));
    cargo.environment = vec![
        ("DEMO_VARIABLE".to_string(), "set".to_string()),
        ("DEMO_CONFINED".to_string(), "yes".to_string()),
    ];
    cargo.sandbox = Some(sandbox);
    cargo
}

#[test]
fn cargo_runs_inside_a_container_when_the_sandbox_is_one() {
    let (suite, project) = surrounded();
    let tools = Scratch::new();
    let docker = script(
        &tools,
        "docker",
        "echo \"$@\" >> \"$0.log\"\nwhile [ \"$1\" != image:tag ]; do\ncase \"$1\" in\n--env) export \"$2\"; shift;;\n--workdir) cd \"$2\"; shift;;\nesac\nshift\ndone\nshift 5\nexec \"$@\"",
    );
    let mut sandbox = Sandbox::hiding(Path::new("/nonexistent/home"));
    sandbox.kind = Kind::Docker;
    sandbox.docker = docker.clone();
    sandbox.image = "image:tag".to_string();
    sandbox.read = vec![PathBuf::from("/nonexistent/home/toolchain")];
    let cargo = confined(&suite, sandbox);
    assert_eq!(passes(&cargo.run(&project)), [true, true]);
    let log = std::fs::read_to_string(docker.with_extension("log")).unwrap();
    let first = log.lines().next().unwrap();
    assert!(
        first.starts_with("run --rm --network none --user "),
        "{first}"
    );
    assert!(first.contains(" --env RUSTC="), "{first}");
    assert!(
        first.contains(" --volume /nonexistent/home/toolchain:/nonexistent/home/toolchain:ro "),
        "{first}"
    );
    assert!(
        first.contains(" image:tag timeout --signal KILL 1800 sh -c "),
        "{first}"
    );
    assert_eq!(log.lines().count(), 3);
}

#[cfg(target_os = "macos")]
#[test]
fn cargo_runs_inside_the_sandbox_of_this_machine() {
    let (suite, project) = surrounded();
    let hidden = Scratch::new();
    let secret = hidden.write("secret", "hidden");
    let sandbox = Sandbox::hiding(hidden.path());
    assert_eq!(sandbox.kind, Kind::Seatbelt);
    let mut cargo = confined(&suite, sandbox);
    cargo
        .environment
        .push(("DEMO_SECRET".to_string(), secret.display().to_string()));
    assert_eq!(passes(&cargo.run(&project)), [true, true]);
    cargo.sandbox = None;
    assert_eq!(passes(&cargo.run(&project)), [true, false]);
}

fn project(id: &str, tier: Tier, seconds: f64) -> Project {
    Project {
        suite: "basic".to_string(),
        id: id.to_string(),
        directory: PathBuf::from(id),
        root: PathBuf::from(id),
        passing: Vec::new(),
        crate_types: Vec::new(),
        tags: id.split('/').map(str::to_string).collect(),
        tier,
        seconds,
        nightly: false,
        release: false,
    }
}

const WIDE: &[(&str, &str)] = &[
    (
        "wide/package/Cargo.toml",
        "[package]\nname = \"wide\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    ),
    (
        "wide/package/Cargo.lock",
        "# This file is automatically @generated by Cargo.\n# It is not intended for manual editing.\nversion = 4\n\n[[package]]\nname = \"wide\"\nversion = \"0.1.0\"\n",
    ),
    (
        "wide/package/src/lib.rs",
        "#![feature(never_type)]\n\n#[path = \"../../shared/helper.rs\"]\nmod helper;\n\n#[test]\nfn reaches_beside_itself() {\n    let never: Option<!> = None;\n    assert!(never.is_none());\n    assert_eq!(helper::value(), 7);\n    assert!(!cfg!(debug_assertions));\n}\n",
    ),
    (
        "wide/shared/helper.rs",
        "pub fn value() -> u32 {\n    7\n}\n",
    ),
];

#[test]
fn a_package_can_reach_beside_itself_use_nightly_features_and_be_optimized() {
    let suite = files(WIDE);
    let mut project = project("oracle/wide", Tier::Full, 0.0);
    project.root = suite.path().join("wide");
    project.directory = project.root.join("package");
    project.passing = vec!["wide:src/lib.rs::reaches_beside_itself".to_string()];
    project.nightly = true;
    project.release = true;
    assert_eq!(project.key(), "oracle/wide@release");
    let mut cargo = driver(reference());
    cargo.locked = true;
    cargo.fetches = true;
    let skipped = cargo.run(&project);
    assert_eq!(
        outcomes(&skipped),
        [(
            "oracle/wide",
            Outcome::Skip,
            "needs the `nightly-features` capability"
        )]
    );
    cargo.candidate.capabilities.nightly_features = true;
    for offline in [false, true] {
        cargo.offline = offline;
        let records = cargo.run(&project);
        assert_eq!(passes(&records), [true, true], "{records:?}");
        assert_eq!(records[1].configuration, "release");
        assert!(records[0].command.contains(" && RUSTC_BOOTSTRAP=1 RUSTC="));
        assert!(
            records[0]
                .command
                .ends_with(" test --workspace --offline --release")
        );
    }
    suite.write("wide/package/Cargo.lock", "this is not a lock file");
    let unfetched = cargo.run(&project);
    assert_eq!(unfetched.len(), 1);
    assert_eq!(unfetched[0].outcome, Outcome::Infra);
    assert!(
        unfetched[0]
            .detail
            .starts_with("`cargo fetch` did not finish (status 101)\n"),
        "{}",
        unfetched[0].detail
    );
}

fn chosen(projects: &[Project], selection: &Selection, always: &[&str]) -> Vec<String> {
    let always: BTreeSet<String> = always.iter().map(|name| name.to_string()).collect();
    let kept = select::projects(projects, selection, &always);
    kept.into_iter().map(|project| project.id.clone()).collect()
}

#[test]
fn projects_are_selected_like_tests() {
    let projects = [
        project("basic/cargo/library", Tier::Quick, 1.0),
        project("basic/cargo/workspace", Tier::Quick, 1.0),
        project("crates/itoa", Tier::Full, 9.0),
    ];
    let quick = Selection::tier(Tier::Quick);
    assert_eq!(
        chosen(&projects, &quick, &[]),
        ["basic/cargo/library", "basic/cargo/workspace"]
    );
    assert_eq!(chosen(&projects, &quick, &["crates/itoa@dev"]).len(), 3);
    let full = Selection::tier(Tier::Full);
    assert_eq!(chosen(&projects, &full, &[]).len(), 3);
    let mut filtered = full.clone();
    filtered.filters = vec!["work".to_string(), "itoa".to_string()];
    assert_eq!(
        chosen(&projects, &filtered, &[]),
        ["basic/cargo/workspace", "crates/itoa"]
    );
    filtered.filters = vec!["cargo".to_string()];
    assert_eq!(chosen(&projects, &filtered, &[]).len(), 2);
    filtered.filters = vec!["carg".to_string(), "toa".to_string()];
    assert_eq!(chosen(&projects, &filtered, &[]).len(), 3);
    filtered.filters = vec!["nothing".to_string()];
    assert_eq!(chosen(&projects, &filtered, &[]).len(), 0);
    let mut leveled = full.clone();
    leveled.opt_level = Some(0);
    assert_eq!(chosen(&projects, &leveled, &[]).len(), 3);
    leveled.opt_level = Some(3);
    assert_eq!(chosen(&projects, &leveled, &[]).len(), 0);
    let mut sampled = full.clone();
    sampled.sample = Some((10_000, 7));
    assert_eq!(chosen(&projects, &sampled, &[]).len(), 3);
    sampled.sample = Some((0, 7));
    assert_eq!(chosen(&projects, &sampled, &[]).len(), 0);
    let mut sharded = full.clone();
    sharded.shard = Some((1, 2));
    assert_eq!(chosen(&projects, &sharded, &[]), ["crates/itoa"]);
    sharded.shard = Some((2, 2));
    assert_eq!(chosen(&projects, &sharded, &[]).len(), 2);
}

fn assay(
    arguments: &[&str],
    environment: &assay::run::Environment,
) -> (Result<u8, String>, String) {
    let mut output = Vec::new();
    let status = assay::cli::run(&words(arguments), environment, &mut output);
    (status, String::from_utf8(output).unwrap())
}

fn row(report: &str) -> Vec<String> {
    let row = report.lines().find(|line| line.starts_with("| basic |"));
    let row = row.unwrap_or_else(|| panic!("no basic row in {report}"));
    let cells = row.split('|').skip(2).take(2);
    cells.map(|cell| cell.trim().to_string()).collect()
}

#[test]
fn a_run_drives_the_cargo_projects_of_the_basic_suite() {
    let suite = files(DEMO);
    suite.write(
        "cargo/demo/passing.txt",
        "demo:src/lib.rs::tests::adds\ndoc:demo::src/lib.rs - add (line 3)\n",
    );
    suite.write(
        "area/wrong.rs",
        "//@ run-pass\nfn main() { println!(\"actual\"); }\n",
    );
    suite.write("area/wrong.stdout", "expected\n");
    let scratch = Scratch::new();
    let config = common::config(&scratch, &reference(), "");
    let config = config.display().to_string();
    let mut environment = environment(&scratch, suite.path());
    let run = |extra: &[&str], environment: &assay::run::Environment| {
        let mut arguments = vec!["run", "basic", "--config", &config];
        arguments.extend(extra);
        assay(&arguments, environment)
    };
    let (status, report) = run(&[], &environment);
    assert_eq!(status, Ok(1), "{report}");
    assert_eq!(row(&report), ["2", "1"], "{report}");
    let (status, report) = run(&["--fail-fast"], &environment);
    assert_eq!(status, Ok(1), "{report}");
    assert_eq!(row(&report), ["0", "1"], "{report}");
    let (status, report) = run(&["--filter=cargo", "--tier=full"], &environment);
    assert_eq!(status, Ok(0), "{report}");
    assert_eq!(row(&report), ["3", "0"], "{report}");
    let (status, report) = run(&["--filter=cargo", "--opt-level=3"], &environment);
    assert_eq!(status, Ok(0), "{report}");
    assert!(!report.contains("| basic |"), "{report}");

    let tools = Scratch::new();
    environment.rustup = script(&tools, "rustup", "exit 1");
    let (status, _) = run(&["--filter=cargo"], &environment);
    assert_eq!(
        status,
        Err(format!(
            "the reference toolchain {} is not installed; run `assay doctor --install`",
            config::pin().release
        ))
    );
}

fn rendered(units: &[(String, bool, BTreeMap<String, Status>)]) -> String {
    let mut output = String::from("   Compiling demo v0.1.0\n");
    for (unit, unittests, tests) in units {
        let (stem, source) = unit.split_once(':').unwrap();
        let kind = if *unittests { "unittests " } else { "" };
        output += &format!("     Running {kind}{source} (target/debug/deps/{stem}-0123abcd)\n\n");
        output += &format!("running {} tests\n", tests.len());
        for (name, status) in tests {
            let word = match status {
                Status::Passed => "ok",
                Status::Failed => "FAILED",
                Status::Ignored => "ignored",
            };
            output += &format!("test {name} ... {word}\n");
        }
        output += "\ntest result: ok. 0 passed; 0 failed; 0 ignored\n\n";
    }
    output
}

proptest! {
    #[test]
    fn every_test_cargo_prints_is_read_back(
        units in prop::collection::btree_map(
            ("[a-z]{1,6}", "(src|tests)/[a-z]{1,5}\\.rs"),
            (
                any::<bool>(),
                prop::collection::btree_map(
                    "[a-z][a-z_:]{0,9}( - should panic)?",
                    prop::sample::select(vec![Status::Passed, Status::Failed, Status::Ignored]),
                    0..5,
                ),
            ),
            0..5,
        )
    ) {
        let units: Vec<(String, bool, BTreeMap<String, Status>)> = units
            .into_iter()
            .map(|((stem, source), (unittests, tests))| (format!("{stem}:{source}"), unittests, tests))
            .collect();
        let mut expected = BTreeMap::new();
        for (unit, _, tests) in &units {
            for (name, status) in tests {
                expected.insert(format!("{unit}::{name}"), *status);
            }
        }
        prop_assert_eq!(cargo::results(&rendered(&units)), expected);
    }

    #[test]
    fn shards_split_the_projects_without_losing_or_repeating_one(
        seconds in prop::collection::vec(0.0f64..100.0, 0..12),
        count in 1usize..5,
    ) {
        let projects: Vec<Project> = seconds
            .iter()
            .enumerate()
            .map(|(index, seconds)| project(&format!("crates/crate-{index}"), Tier::Quick, *seconds))
            .collect();
        let mut seen = Vec::new();
        for shard in 1..=count {
            let mut selection = Selection::tier(Tier::Quick);
            selection.shard = Some((shard, count));
            seen.extend(chosen(&projects, &selection, &[]));
        }
        seen.sort();
        let mut all: Vec<String> = projects.iter().map(|project| project.id.clone()).collect();
        all.sort();
        prop_assert_eq!(seen, all);
    }
}
