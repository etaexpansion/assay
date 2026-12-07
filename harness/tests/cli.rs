mod common;

use std::path::Path;
use std::process::Command;

use assay::archive;
use assay::basic;
use assay::cli;
use assay::config::pin;
use assay::run::Environment;
use assay::scratch::Scratch;

use common::{config, environment, fake_gh, files, reference, script, words};

const SUITE: &[(&str, &str)] = &[
    (
        "area/passes.rs",
        "//@ run-pass\nfn main() { println!(\"ok\"); }\n",
    ),
    ("area/passes.stdout", "ok\n"),
    (
        "area/accepts-rejected.rs",
        "fn main() {\n    let number: u8 = \"text\"; //~ ERROR\n}\n",
    ),
    (
        "area/accepts.rs",
        "//@ check-pass\n\nfn main() {\n    let number: u8 = 1;\n}\n",
    ),
    (
        "other/wrong.rs",
        "//@ run-pass\nfn main() { println!(\"actual\"); }\n",
    ),
    ("other/wrong.stdout", "expected\n"),
];

fn assay(arguments: &[&str], environment: &Environment) -> (Result<u8, String>, String) {
    let mut output = Vec::new();
    let status = cli::run(&words(arguments), environment, &mut output);
    (status, String::from_utf8(output).unwrap())
}

struct Project {
    scratch: Scratch,
    suite: Scratch,
    config: String,
}

impl Project {
    fn new(candidate: &Path) -> Project {
        let scratch = Scratch::new();
        let config = config(&scratch, candidate, "").display().to_string();
        Project {
            scratch,
            suite: files(SUITE),
            config,
        }
    }

    fn environment(&self) -> Environment {
        environment(&self.scratch, self.suite.path())
    }

    fn run(&self, arguments: &[&str]) -> (Result<u8, String>, String) {
        let mut all = arguments.to_vec();
        all.extend(["--config", &self.config]);
        assay(&all, &self.environment())
    }
}

#[test]
fn help_and_version_are_printed() {
    let environment = Environment::default();
    for arguments in [&[][..], &["--help"], &["-h"], &["help"]] {
        assert_eq!(
            assay(arguments, &environment),
            (Ok(0), cli::USAGE.to_string())
        );
    }
    let (status, version) = assay(&["--version"], &environment);
    assert_eq!(status, Ok(0));
    assert!(version.starts_with("assay 0."));
    let unknown = assay(&["frobnicate"], &environment).0.unwrap_err();
    assert_eq!(
        unknown,
        "`frobnicate` is not an assay command; see `assay --help`"
    );
}

#[test]
fn a_run_reports_regressions_and_ratchets() {
    let project = Project::new(&reference());
    let (status, report) = project.run(&["run", "--jobs", "2"]);
    assert_eq!(status, Ok(1));
    assert!(
        report.starts_with(
            "fail basic/other/wrong@opt0\nRegressions:\n\nFAIL basic/other/wrong@opt0\n"
        ),
        "{report}"
    );
    assert!(
        report.contains("| basic | 3 | 1 | 0 | 0 | 0 | 0 | 0 |"),
        "{report}"
    );
    assert!(report.ends_with("1 regressions, 0 known failures, 0 fixed, 0 harness errors\n"));
    let kept = report
        .lines()
        .find(|line| line.contains("reproduce:"))
        .unwrap();
    let program = kept.rsplit(' ').next().unwrap();
    assert!(Path::new(program).exists(), "{program}");
    std::fs::remove_dir_all(Path::new(program).parent().unwrap()).unwrap();

    let (status, updated) = project.run(&["baseline", "update"]);
    assert_eq!(status, Ok(0));
    assert!(
        updated.ends_with("assay-baseline.toml: 1 known failures, 0 recently fixed\n"),
        "{updated}"
    );
    let (status, report) = project.run(&["run", "basic", "--keep-going"]);
    assert_eq!(status, Ok(0));
    assert!(
        report.ends_with("0 regressions, 1 known failures, 0 fixed, 0 harness errors\n"),
        "{report}"
    );

    project.suite.write("other/wrong.stdout", "actual\n");
    let (status, report) = project.run(&["run", "--filter", "other"]);
    assert_eq!(status, Ok(0));
    assert!(
        report.contains(
            "Passing now, and listed in the baseline as failing:\n\n    basic/other/wrong@opt0\n"
        ),
        "{report}"
    );
    assert!(report.contains("| basic | 1 | 0 |"));
    let results = project.scratch.path().join("results");
    let out = results.display().to_string();
    let (status, json) = project.run(&[
        "run",
        "--format",
        "json",
        "--out",
        &out,
        "--shard",
        "1/1",
        "--sample",
        "100%",
        "--seed",
        "7",
        "--opt-level",
        "0",
    ]);
    assert_eq!(status, Ok(0));
    assert_eq!(json.lines().count(), 4);
    assert!(
        json.lines()
            .all(|line| line.starts_with("{\"suite\":\"basic\""))
    );
    assert!(results.join("results-1-of-1.jsonl").exists());
    let (_, updated) = project.run(&["baseline", "update", &out]);
    assert!(
        updated.ends_with("0 known failures, 1 recently fixed\n"),
        "{updated}"
    );
    project.run(&["run", "--out", &out]).0.unwrap();
    assert!(results.join("results.jsonl").exists());
}

#[test]
fn a_full_run_with_a_baseline_passes_known_failures() {
    let project = Project::new(&reference());
    assert_eq!(project.run(&["run", "--tier=full", "--budget=0s"]).0, Ok(1));
    project.run(&["baseline", "update"]).0.unwrap();
    let (status, report) = project.run(&["run", "--tier", "full", "--budget", "0s"]);
    assert_eq!(status, Ok(0));
    assert!(
        report.contains("0 regressions, 4 known failures, 0 fixed"),
        "{report}"
    );
    let first = report.lines().next().unwrap();
    assert!(first.starts_with("fail basic/other/wrong@"), "{first}");
}

#[test]
fn a_run_can_stop_at_the_first_regression() {
    let tools = Scratch::new();
    let rejects = script(&tools, "reject", "sleep 0.05; exit 1");
    let project = Project::new(&rejects);
    let (status, report) = project.run(&["run", "--fail-fast", "--jobs", "1"]);
    assert_eq!(status, Ok(1));
    assert!(!report.contains("3 regressions"), "{report}");
    let (status, report) = project.run(&["run", "--jobs", "1"]);
    assert_eq!(status, Ok(1));
    assert!(report.contains("3 regressions"), "{report}");
}

#[test]
fn a_harness_error_exits_with_status_two() {
    let project = Project::new(Path::new("/nonexistent/compiler"));
    let (status, report) = project.run(&["run"]);
    assert_eq!(status, Ok(2));
    assert!(
        report.contains("Harness errors:\n\nINFRA basic/area/accepts"),
        "{report}"
    );
    assert!(report.contains("4 harness errors"));
}

#[test]
fn bad_arguments_are_explained() {
    let project = Project::new(&reference());
    let error = |arguments: &[&str]| project.run(arguments).0.unwrap_err();
    assert_eq!(
        error(&["run", "--tier", "slow"]),
        "`slow` is not a tier; use quick, full, or soak"
    );
    assert_eq!(
        error(&["run", "--format", "xml"]),
        "`xml` is not a format; use terminal or json"
    );
    assert_eq!(
        error(&["run", "--frobnicate"]),
        "unknown option `--frobnicate`"
    );
    assert_eq!(
        error(&["run", "--fail-fast=yes"]),
        "unknown option `--fail-fast=yes`"
    );
    assert_eq!(
        error(&["run", "--jobs", "many"]),
        "`--jobs` needs a number, not `many`"
    );
    assert_eq!(
        error(&["run", "--sample", "half"]),
        "`--sample` needs a number, not `half`"
    );
    assert_eq!(
        error(&["run", "--seed", "x"]),
        "`--seed` needs a number, not `x`"
    );
    assert_eq!(
        error(&["run", "--opt-level", "fast"]),
        "`--opt-level` needs a number, not `fast`"
    );
    for shard in ["3", "0/2", "3/2", "a/b", "1/b"] {
        assert_eq!(
            error(&["run", "--shard", shard]),
            format!("`--shard` needs N/M with N from 1 to M, not `{shard}`")
        );
    }
    assert_eq!(
        error(&["run", "oracles"]),
        "`oracles` is not a suite; the suites are basic, oracle, fuzz, crates"
    );
    assert_eq!(
        error(&["report", "merge"]),
        "usage: assay report merge <DIR> [--junit FILE] [--summary FILE]"
    );
    let unfinished = assay(&["report", "merge", "--junit"], &project.environment())
        .0
        .unwrap_err();
    assert_eq!(unfinished, "`--junit` needs a value");
    assert_eq!(
        error(&["baseline", "update", "a", "b"]),
        "usage: assay baseline update [RESULTS]"
    );
    assert_eq!(
        error(&["baseline", "update", "--bad"]),
        "unknown option `--bad`"
    );
    assert!(error(&["baseline", "update"]).starts_with("cannot read"));
    assert!(error(&["report", "merge", "/nonexistent/results"]).starts_with("cannot read"));
    assert_eq!(error(&["doctor", "--bad"]), "unknown option `--bad`");
    let environment = Environment::default();
    let missing = assay(
        &["run", "--config", "/nonexistent/assay.toml"],
        &environment,
    )
    .0
    .unwrap_err();
    assert!(
        missing.starts_with("cannot read `/nonexistent/assay.toml`"),
        "{missing}"
    );
    let missing = assay(
        &["baseline", "update", "--config", "/nonexistent/assay.toml"],
        &environment,
    )
    .0
    .unwrap_err();
    assert!(
        missing.starts_with("cannot read `/nonexistent/assay.toml`"),
        "{missing}"
    );
}

#[test]
fn unreadable_inputs_are_explained() {
    let project = Project::new(&reference());
    project
        .scratch
        .write("assay-baseline.toml", "failures = 1\n");
    assert!(
        project
            .run(&["run"])
            .0
            .unwrap_err()
            .contains("is not a baseline")
    );
    assert!(
        project
            .run(&["baseline", "update"])
            .0
            .unwrap_err()
            .contains("is not a baseline")
    );
    let results = project.scratch.write("results.jsonl", "");
    let results = results.display().to_string();
    assert!(
        project
            .run(&["report", "merge", &results])
            .0
            .unwrap_err()
            .contains("is not a baseline")
    );
    assert!(
        project
            .run(&["baseline", "update", &results])
            .0
            .unwrap_err()
            .contains("is not a baseline")
    );
    std::fs::remove_file(project.scratch.path().join("assay-baseline.toml")).unwrap();
    std::fs::create_dir(project.scratch.path().join("assay-baseline.toml")).unwrap();
    assert!(
        project
            .run(&["baseline", "update", &results])
            .0
            .unwrap_err()
            .starts_with("cannot write")
    );
    std::fs::remove_dir(project.scratch.path().join("assay-baseline.toml")).unwrap();
    let blocked = project.scratch.write("blocked", "");
    let below = blocked.join("out").display().to_string();
    assert!(
        project
            .run(&["run", "--out", &below])
            .0
            .unwrap_err()
            .starts_with("cannot write")
    );
    assert!(
        project
            .run(&["report", "merge", &results, "--junit", &below])
            .0
            .unwrap_err()
            .starts_with("cannot write")
    );
    assert!(
        project
            .run(&["report", "merge", &results, "--summary", &below])
            .0
            .unwrap_err()
            .starts_with("cannot write")
    );
    let mut environment = project.environment();
    environment.basic = Some("/nonexistent/suite".into());
    let error = assay(&["run", "--config", &project.config], &environment)
        .0
        .unwrap_err();
    assert!(
        error.starts_with("cannot read `/nonexistent/suite`"),
        "{error}"
    );
}

#[test]
fn results_are_merged_into_reports() {
    let project = Project::new(&reference());
    let results = project.scratch.path().join("results");
    let out = results.display().to_string();
    for shard in ["1/2", "2/2"] {
        project
            .run(&["run", "--out", &out, "--shard", shard])
            .0
            .unwrap();
    }
    let junit = project.scratch.path().join("out.xml").display().to_string();
    let summary = project.scratch.path().join("out.md").display().to_string();
    let (status, report) = project.run(&[
        "report",
        "merge",
        &out,
        "--junit",
        &junit,
        "--summary",
        &summary,
    ]);
    assert_eq!(status, Ok(1));
    assert!(report.contains("| basic | 3 | 1 |"), "{report}");
    assert!(
        std::fs::read_to_string(&junit)
            .unwrap()
            .contains("tests=\"4\" failures=\"1\"")
    );
    assert!(
        std::fs::read_to_string(&summary)
            .unwrap()
            .starts_with("## Assay results\n")
    );
    let (status, _) = assay(
        &[
            "report",
            "merge",
            &out,
            "--config",
            "/nonexistent/assay.toml",
        ],
        &project.environment(),
    );
    assert_eq!(status, Ok(1));
    project.run(&["baseline", "update", &out]).0.unwrap();
    assert_eq!(project.run(&["report", "merge", &out]).0, Ok(0));
}

#[test]
fn the_built_in_suite_runs_when_no_directory_is_given() {
    let project = Project::new(&reference());
    let mut environment = project.environment();
    environment.basic = None;
    let (status, report) = assay(
        &[
            "run",
            "--filter",
            "integers/wrapping-add",
            "--config",
            &project.config,
        ],
        &environment,
    );
    assert_eq!(status, Ok(0));
    assert!(report.contains("| basic | 1 | 0 |"), "{report}");
}

#[test]
fn the_built_in_suite_is_kept_for_reproducing_failures() {
    let tools = Scratch::new();
    let project = Project::new(&script(&tools, "reject", "exit 1"));
    let mut environment = project.environment();
    environment.basic = None;
    let arguments = [
        "run",
        "--filter",
        "integers/wrapping-add",
        "--config",
        &project.config,
    ];
    let (status, report) = assay(&arguments, &environment);
    assert_eq!(status, Ok(1));
    let line = report
        .lines()
        .find(|line| line.contains("reproduce:"))
        .unwrap();
    let source = line
        .split(' ')
        .find(|word| word.ends_with("wrapping-add.rs"))
        .unwrap();
    assert!(Path::new(source).exists(), "{source}");
    let root = Path::new(source).parent().unwrap().parent().unwrap();
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn the_suite_rules_are_enforced() {
    let project = Project::new(&reference());
    let rule = |entries: &[(&str, &str)]| {
        let suite = files(entries);
        let environment = environment(&project.scratch, suite.path());
        assay(&["run", "--config", &project.config], &environment).0
    };
    let accepted = (
        "thing.rs",
        "//@ check-pass\nfn main() {\n    let number: u8 = 1;\n}\n",
    );
    let rejected = "fn main() {\n    let number: u8 = \"text\"; //~ ERROR\n}\n";
    assert_eq!(rule(&[accepted, ("thing-rejected.rs", rejected)]), Ok(0));
    let unmarked = rule(&[
        accepted,
        (
            "thing-rejected.rs",
            "fn main() {\n    let number: u8 = \"text\";\n}\n",
        ),
    ])
    .unwrap_err();
    assert!(
        unmarked.ends_with("thing-rejected.rs` must mark exactly one line with `//~ ERROR`"),
        "{unmarked}"
    );
    let needs_twin = "must be named `<name>-rejected.rs` beside an accepted `<name>.rs` that differs only on the marked line";
    for entries in [
        &[("thing-rejected.rs", rejected)][..],
        &[accepted, ("other.rs", rejected)],
        &[
            accepted,
            (
                "thing-rejected.rs",
                "fn main() {\n    let number: u8 = \"text\"; //~ ERROR\n    more();\n}\n",
            ),
        ],
        &[
            accepted,
            (
                "thing-rejected.rs",
                "fn other() {\n    let number: u8 = \"text\"; //~ ERROR\n}\n",
            ),
        ],
        &[("thing.rs", rejected), ("thing-rejected.rs", rejected)],
    ] {
        assert!(
            rule(entries).unwrap_err().ends_with(needs_twin),
            "{entries:?}"
        );
    }
    let revisions = "//@ revisions: old new\n//@[old] check-pass\n//@[old] edition: 2015\n//@[new] edition: 2018\nfn main() {\n    let async = 1; //[new]~ ERROR\n}\n";
    assert_eq!(rule(&[("keyword.rs", revisions)]), Ok(0));
}

#[test]
fn the_basic_suite_is_published_as_a_release() {
    let project = Project::new(&reference());
    let tools = Scratch::new();
    let tag = pin().basic_tag();
    let mut environment = project.environment();
    environment.gh = fake_gh(&tools);
    let publish = |environment: &Environment| assay(&["basic", "publish"], environment);
    let usage = Err("usage: assay basic publish".to_string());
    assert_eq!(assay(&["basic"], &environment).0, usage);
    assert_eq!(assay(&["basic", "publish", "twice"], &environment).0, usage);
    let mut elsewhere = project.environment();
    elsewhere.basic = None;
    let missing = publish(&elsewhere).0.unwrap_err();
    assert!(missing.starts_with("cannot read `"), "{missing}");
    assert!(missing.contains("/basic`"), "{missing}");
    let empty = Scratch::new();
    elsewhere.basic = Some(empty.path().to_path_buf());
    assert_eq!(
        publish(&elsewhere).0,
        Err(format!("`{}` holds no tests", empty.path().display()))
    );
    tools.write("signed-out", "");
    let signed_out = publish(&environment).0.unwrap_err();
    assert!(signed_out.contains("run `gh auth login`"), "{signed_out}");
    std::fs::remove_file(tools.path().join("signed-out")).unwrap();
    tools.write("assets", "basic.tar.zst\n");
    assert_eq!(
        publish(&environment).0,
        Err(format!(
            "the release `{tag}` exists, and a published suite is never replaced; raise `basic-revision` in reference.toml"
        ))
    );
    std::fs::remove_file(tools.path().join("assets")).unwrap();
    tools.write("fail", "");
    assert_eq!(
        publish(&environment).0,
        Err("`gh release create` failed (1): create refused".to_string())
    );
    assert!(!project.suite.path().join(basic::REVISION).exists());
    std::fs::remove_file(tools.path().join("fail")).unwrap();
    project.suite.write(".DS_Store", "hidden");
    project
        .suite
        .write("cargo/demo/target/debug/built", "output");
    let (status, said) = publish(&environment);
    assert_eq!(status, Ok(0));
    assert_eq!(
        said,
        format!(
            "publishing {tag}\n# {tag}\n\nThe basic suite of Assay: 4 tests and 0 cargo projects in 6 files.\n"
        )
    );
    let held = std::fs::read_to_string(project.suite.path().join(basic::REVISION)).unwrap();
    assert_eq!(held, tag);
    let unpacked = Scratch::new();
    let published = tools.path().join("published").join(basic::ARCHIVE);
    archive::unpack(&published, unpacked.path()).unwrap();
    let names = archive::files(unpacked.path());
    assert_eq!(names, basic::files(project.suite.path()));
    assert_eq!(names.len(), SUITE.len());
    for (name, contents) in SUITE {
        let file = std::fs::read_to_string(unpacked.path().join(name)).unwrap();
        assert_eq!(&file, contents);
    }
    let logged = std::fs::read_to_string(tools.path().join("log")).unwrap();
    assert!(
        logged.contains(&format!("release create {tag} --title {tag} --notes-file ")),
        "{logged}"
    );
}

#[test]
fn the_environment_is_read_from_variables() {
    let environment = Environment::from(|name| match name {
        "ASSAY_BASIC_DIR" => Some("/suite".to_string()),
        "ASSAY_CACHE_DIR" => Some("/cache".to_string()),
        "ASSAY_CORPUS" => Some("corpus".to_string()),
        "GH_PATH" => Some("/tools/gh".to_string()),
        "PATH" => Some("/first::relative:/second".to_string()),
        _ => None,
    });
    assert_eq!(
        environment.path,
        [Path::new("/first"), Path::new("/second")]
    );
    assert_eq!(environment.basic.as_deref(), Some(Path::new("/suite")));
    assert_eq!(environment.last_run(), Path::new("/cache/last-run.jsonl"));
    let here = std::env::current_dir().unwrap();
    assert_eq!(environment.corpus, Some(here.join("corpus")));
    assert_eq!(environment.work, here.join(".assay"));
    assert_eq!(environment.gh, Path::new("/tools/gh"));
    assert_eq!(
        environment.corpus_url,
        "https://github.com/etaexpansion/assay/releases/download"
    );
    assert_eq!(
        environment.upstream_url,
        "https://github.com/rust-lang/rust/archive"
    );
    let defaults = Environment::from(|name| (name == "ASSAY_CORPUS_URL").then(|| "x".to_string()));
    assert_eq!(defaults.corpus_url, "x");
    assert_eq!((defaults.corpus, defaults.basic), (None, None));
    assert_eq!(defaults.gh, Path::new("gh"));
    assert!(defaults.path.is_empty());
}

#[test]
fn the_doctor_reports_what_is_missing() {
    let project = Project::new(&reference());
    let (status, report) = project.run(&["doctor"]);
    assert_eq!(status, Ok(0));
    assert!(report.contains("ok       reference toolchain"), "{report}");
    assert!(
        report.contains("ok       reference object-file tools"),
        "{report}"
    );
    assert!(report.contains("ok       candidate compiler"), "{report}");
    let broken = Project::new(Path::new("/nonexistent/compiler"));
    let (status, report) = broken.run(&["doctor"]);
    assert_eq!(status, Ok(2));
    assert!(
        report.contains("missing  candidate compiler\n         set `path` under `[candidate]`"),
        "{report}"
    );
    let (status, report) = assay(
        &["doctor", "--config", "/nonexistent/assay.toml"],
        &Environment::default(),
    );
    assert_eq!(status, Ok(0));
    assert!(!report.contains("candidate compiler"));

    let own = Scratch::new();
    let command = "driver = \"command\"\n[candidate.command]\ncheck = [\"{source}\"]\nbuild = [\"{source}\", \"{output}\"]\n";
    let quiet = script(&own, "quiet", "exit 1");
    let found = config(&own, &quiet, command).display().to_string();
    let (status, report) = assay(&["doctor", "--config", &found], &Environment::default());
    assert_eq!(status, Ok(0), "{report}");
    assert!(report.contains("ok       candidate compiler"), "{report}");
    let lost = Scratch::new();
    let nowhere = config(&lost, Path::new("/nonexistent/compiler"), command);
    let nowhere = nowhere.display().to_string();
    let (status, report) = assay(&["doctor", "--config", &nowhere], &Environment::default());
    assert_eq!(status, Ok(2));
    assert!(report.contains("missing  candidate compiler\n"), "{report}");
}

#[test]
fn the_doctor_can_install_the_reference() {
    let tools = Scratch::new();
    let log = tools.path().join("log");
    script(
        &tools,
        "bin/rustup",
        &format!("echo \"$@\" >> {}\n[ \"$1\" = which ]", log.display()),
    );
    script(&tools, "bin/cc", "exit 0");
    let binary = env!("CARGO_BIN_EXE_assay");
    let run = |path: &Path| {
        Command::new(binary)
            .args(["doctor", "--install", "--config", "/nonexistent/assay.toml"])
            .env("PATH", path)
            .output()
            .unwrap()
    };
    let output = run(&tools.path().join("bin"));
    let report = String::from_utf8(output.stdout).unwrap();
    assert!(
        report.starts_with(
            "could not install the reference toolchain: 1\nok       reference toolchain"
        ),
        "{report}"
    );
    assert!(
        report.contains("absent   GitHub command line\n         install `gh`"),
        "{report}"
    );
    assert!(
        report.contains(
            "absent   reference object-file tools\n         run `rustup component add llvm-tools --toolchain 1.100.1`"
        ),
        "{report}"
    );
    assert_eq!(output.status.code(), Some(0));
    let logged = std::fs::read_to_string(&log).unwrap();
    assert!(
        logged.starts_with(
            "toolchain install 1.100.1 --component llvm-tools\nwhich rustc --toolchain 1.100.1\n"
        ),
        "{logged}"
    );
    script(&tools, "works/rustup", "exit 0");
    let output = run(&tools.path().join("works"));
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .starts_with("ok       reference toolchain")
    );
    let output = run(&tools.path().join("empty"));
    assert_eq!(output.status.code(), Some(2));
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .contains("missing  C compiler")
    );
}

#[test]
fn the_program_prints_errors_and_exits_with_status_two() {
    let binary = env!("CARGO_BIN_EXE_assay");
    let output = Command::new(binary).arg("frobnicate").output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        "assay: `frobnicate` is not an assay command; see `assay --help`\n"
    );
    let output = Command::new(binary).arg("--help").output().unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8(output.stdout).unwrap(), cli::USAGE);
}

#[test]
fn a_closed_output_is_an_error() {
    struct Closed;
    impl std::io::Write for Closed {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("closed"))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let project = Project::new(&reference());
    let environment = project.environment();
    let mut all: Vec<Vec<&str>> = vec![
        vec!["--help"],
        vec!["--version"],
        vec!["doctor"],
        vec!["run"],
        vec!["run", "--format", "json"],
        vec!["baseline", "update"],
    ];
    let results = project
        .scratch
        .write("results.jsonl", "")
        .display()
        .to_string();
    all.push(vec!["report", "merge", &results]);
    for mut arguments in all {
        arguments.extend(["--config", &project.config]);
        let error = cli::run(&words(&arguments), &environment, &mut Closed).unwrap_err();
        assert_eq!(error, "cannot write output: closed", "{arguments:?}");
    }
}
