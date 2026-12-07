mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use assay::cargo::{Status, Tested};
use assay::compiler::Compiler;
use assay::config;
use assay::crates::{self, Class, Expected, Extra, LeftOut, Lock, Locked, Overrides, Skip, Suite};
use assay::outcome::{Outcome, Record};
use assay::process::Exit;
use assay::run::Environment;
use assay::sandbox::Kind;
use assay::scratch::Scratch;
use assay::select::Tier;
use proptest::prelude::*;

use common::{Server, fake_docker, reference, script, serve, tarball, words};

fn installed() -> PathBuf {
    config::reference(None, Path::new("rustup")).unwrap()
}

fn manifest(name: &str, version: &str) -> String {
    format!("[package]\nname = \"{name}\"\nversion = \"{version}\"\nedition = \"2021\"\n")
}

fn cargo_lock(name: &str, version: &str) -> String {
    format!("version = 4\n\n[[package]]\nname = \"{name}\"\nversion = \"{version}\"\n")
}

const TINY: &str = "/// Doubles.
///
/// ```
/// assert_eq!(tiny::double(21), 42);
/// ```
pub fn double(number: u32) -> u32 {
    number * 2
}

#[cfg(test)]
mod tests {
    #[test]
    fn doubles() {
        assert_eq!(super::double(2), 4);
    }

    #[test]
    fn needs_a_variable() {
        assert_eq!(std::env::var(\"TINY_VARIABLE\").as_deref(), Ok(\"set\"));
    }
}
";

fn package(name: &str, version: &str, source: &str) -> Vec<u8> {
    let files = [
        ("Cargo.toml".to_string(), manifest(name, version)),
        ("src/lib.rs".to_string(), source.to_string()),
    ];
    tarball(&files, &format!("{name}-{version}"))
}

fn registry() -> Server {
    let server = serve();
    server.add("/tiny/tiny-1.0.0.crate", package("tiny", "1.0.0", TINY));
    server.add(
        "/plain/plain-0.1.0.crate",
        package("plain", "0.1.0", "pub fn nothing() {}\n"),
    );
    server.add(
        "/broken/broken-0.2.0.crate",
        package("broken", "0.2.0", "compile_error!(\"never builds\");\n"),
    );
    server.add("/garbled/garbled-0.1.0.crate", b"not an archive".to_vec());
    server
}

fn locked(name: &str, version: &str) -> Locked {
    Locked {
        name: name.to_string(),
        version: version.to_string(),
        class: Class::Tested,
        reason: String::new(),
        quick: false,
        seconds: 0.0,
        lock: cargo_lock(name, version),
    }
}

fn lock() -> Lock {
    let mut tiny = locked("tiny", "1.0.0");
    tiny.quick = true;
    tiny.seconds = 2.5;
    let mut refused = locked("refused", "3.0.0");
    refused.class = Class::Broken;
    refused.reason = "it needs a system library".to_string();
    Lock {
        reference: config::pin().release,
        refreshed: "2026-12-05".to_string(),
        crates: vec![
            tiny,
            locked("plain", "0.1.0"),
            locked("broken", "0.2.0"),
            refused,
            locked("garbled", "0.1.0"),
            locked("absent", "9.9.9"),
        ],
        left_out: vec![LeftOut {
            name: "fresh".to_string(),
            reason: "no version is old enough".to_string(),
        }],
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

fn quiet(suite: &Suite, name: &str, offline: bool) -> Result<PathBuf, String> {
    let locked = suite.lock.crates.iter().find(|locked| locked.name == name);
    suite.fetch(locked.unwrap(), offline, &mut |_| {})
}

#[test]
fn the_lock_file_is_read_written_and_turned_into_projects() {
    let built_in = Lock::built_in();
    assert_eq!(built_in.reference, config::pin().release);
    assert_eq!(Overrides::built_in(), Overrides::default());
    let scratch = Scratch::new();
    let lock = lock();
    let file = scratch.write("crates.lock.toml", lock.to_toml());
    assert_eq!(Lock::read(&file), Ok(lock.clone()));
    let mut environment = Environment::default();
    assert_eq!(Lock::load(&environment), Ok(built_in));
    environment.crates_lock = Some(file);
    assert_eq!(Lock::load(&environment), Ok(lock.clone()));
    let missing = Lock::read(Path::new("/nonexistent/lock")).unwrap_err();
    assert!(
        missing.starts_with("cannot read `/nonexistent/lock`: "),
        "{missing}"
    );
    let invalid = scratch.write("invalid.toml", "reference = 1\n");
    let invalid = Lock::read(&invalid).unwrap_err();
    assert!(invalid.contains("invalid.toml`: "), "{invalid}");

    let projects = lock.projects();
    assert_eq!(projects.len(), 6);
    let first = &projects[0];
    assert_eq!(
        (first.suite.as_str(), first.id.as_str()),
        ("crates", "crates/tiny")
    );
    assert_eq!(first.tags, ["crates", "tiny"]);
    assert_eq!((first.tier, first.seconds), (Tier::Quick, 2.5));
    assert_eq!(projects[1].tier, Tier::Full);
    assert!(first.passing.is_empty() && first.crate_types.is_empty());
}

#[test]
fn a_crate_is_fetched_once_with_everything_its_lock_file_names() {
    let scratch = Scratch::new();
    let server = registry();
    let mut suite = suite(&scratch, &server, reference());
    let offline = quiet(&suite, "tiny", true).unwrap_err();
    assert_eq!(
        offline,
        format!(
            "`tiny-1.0.0` is not fetched and `--offline` was given; `assay crates fetch` downloads it from {}/tiny/tiny-1.0.0.crate",
            server.url
        )
    );
    let absent = quiet(&suite, "absent", false).unwrap_err();
    assert!(absent.starts_with("cannot download `"), "{absent}");
    let garbled = quiet(&suite, "garbled", false).unwrap_err();
    assert!(garbled.starts_with("cannot unpack `"), "{garbled}");

    suite.lock.crates[0].lock = "this is not a lock file".to_string();
    let unlocked = quiet(&suite, "tiny", false).unwrap_err();
    assert!(
        unlocked.starts_with("cannot fetch what `tiny-1.0.0` depends on (status 101):\n"),
        "{unlocked}"
    );
    let settings = suite.home.join("cargo-home/config.toml");
    assert_eq!(std::fs::read_to_string(&settings).unwrap(), "");

    suite.lock.crates[0].lock = cargo_lock("tiny", "1.0.0");
    suite.index = Some("sparse+https://example.invalid/index/".to_string());
    let mut said = String::new();
    let tiny = suite.lock.crates[0].clone();
    let directory = suite.fetch(&tiny, false, &mut |line| said.push_str(line));
    let directory = directory.unwrap();
    assert_eq!(said, "fetching tiny-1.0.0\n");
    assert_eq!(directory, suite.source(&tiny));
    assert_eq!(directory, suite.home.join("src/tiny-1.0.0"));
    assert_eq!(
        std::fs::read_to_string(directory.join("src/lib.rs")).unwrap(),
        TINY
    );
    assert_eq!(
        std::fs::read_to_string(directory.join("Cargo.toml")).unwrap(),
        format!("{}\n[workspace]\n", manifest("tiny", "1.0.0"))
    );
    assert_eq!(
        std::fs::read_to_string(directory.join("Cargo.lock")).unwrap(),
        tiny.lock
    );
    assert_eq!(
        std::fs::read_to_string(&settings).unwrap(),
        "[source.crates-io]\nreplace-with = \"mirror\"\n\n[source.mirror]\nregistry = \"sparse+https://example.invalid/index/\"\n"
    );
    assert!(suite.home.join("src/tiny-1.0.0.complete").exists());
    let hits = server.hits().len();
    assert_eq!(quiet(&suite, "tiny", true), Ok(directory));
    assert_eq!(server.hits().len(), hits);
}

proptest! {
    #[test]
    fn a_manifest_made_to_stand_alone_is_the_root_of_one_workspace(
        name in "[a-z]{1,8}",
        rooted in any::<bool>(),
        resolver in 1u8..4,
    ) {
        let package = format!("[package]\nname = \"{name}\"\nversion = \"1.0.0\"\n");
        let written = if rooted {
            format!("{package}\n[workspace]\nresolver = \"{resolver}\"\n")
        } else {
            package.clone()
        };
        let alone = crates::standing_alone(&written);
        prop_assert!(alone.starts_with(&written));
        prop_assert_eq!(alone == written, rooted);
        let table: toml::Table = toml::from_str(&alone).unwrap();
        prop_assert!(table.contains_key("workspace"));
        prop_assert_eq!(table["package"]["name"].as_str(), Some(name.as_str()));
        prop_assert_eq!(crates::standing_alone(&alone), alone.clone());
    }
}

#[test]
fn a_manifest_that_cannot_be_read_still_gets_its_own_workspace() {
    assert_eq!(crates::standing_alone("= no"), "= no\n[workspace]\n");
    assert_eq!(crates::standing_alone(""), "\n[workspace]\n");
}

fn tested(stopped: Option<(&'static str, Exit)>, tests: &[(&str, Status)], log: &str) -> Tested {
    Tested {
        stopped,
        tests: tests
            .iter()
            .map(|(name, status)| (name.to_string(), *status))
            .collect(),
        log: log.to_string(),
    }
}

#[test]
fn a_crate_is_classified_by_what_the_reference_makes_of_it() {
    let both = [("a::passes", Status::Passed), ("a::fails", Status::Failed)];
    let with_tests = crates::classify(&tested(None, &both, ""), 1.5);
    let expected = Expected {
        class: Class::Tested,
        reason: String::new(),
        passing: vec!["a::passes".to_string()],
        seconds: 1.5,
    };
    assert_eq!(with_tests, expected);
    let failing = [
        ("a::fails", Status::Failed),
        ("a::skipped", Status::Ignored),
    ];
    let without = crates::classify(&tested(None, &failing, ""), 0.0);
    assert_eq!(
        (without.class, without.passing.len()),
        (Class::BuildOnly, 0)
    );
    let log: String = (0..30).map(|line| format!("line {line}\n")).collect();
    let stopped = tested(Some(("cargo build", Exit::Code(101))), &[], &log);
    let broken = crates::classify(&stopped, 0.0);
    assert_eq!(broken.class, Class::Broken);
    let reason: Vec<&str> = broken.reason.lines().collect();
    assert_eq!(reason[0], "`cargo build` did not finish (status 101)");
    assert_eq!((reason[1], reason.len()), ("line 10", 21));
}

#[test]
fn what_the_reference_makes_of_a_crate_is_kept_until_asked_for_again() {
    let scratch = Scratch::new();
    let server = registry();
    let suite = suite(&scratch, &server, reference());
    let tiny = suite.lock.crates[0].clone();
    let directory = quiet(&suite, "tiny", false).unwrap();
    let first = suite.expected(&tiny, &directory, false);
    assert_eq!(first.class, Class::Tested);
    assert_eq!(
        first.passing,
        [
            "doc:tiny::src/lib.rs - double (line 3)",
            "tiny:src/lib.rs::tests::doubles"
        ]
    );
    assert!(first.seconds > 0.0);
    let triple = &Compiler::new("rustc").target.triple;
    let kept = suite
        .home
        .join(format!("expected/tiny-1.0.0/{triple}.json"));
    let mut changed = first.clone();
    changed.passing.pop();
    std::fs::write(&kept, serde_json::to_string(&changed).unwrap()).unwrap();
    assert_eq!(suite.expected(&tiny, &directory, false), changed);
    assert_eq!(
        suite.expected(&tiny, &directory, true).passing,
        first.passing
    );
    std::fs::write(&kept, "not JSON").unwrap();
    assert_eq!(
        suite.expected(&tiny, &directory, false).passing,
        first.passing
    );
    let log = std::fs::read_to_string(scratch.path().join("docker.log")).unwrap();
    assert!(log.contains(" --locked"), "{log}");
    assert!(log.contains(&format!(
        " --volume {0}:{0}:ro ",
        suite.home.join("cargo-home").display()
    )));
}

fn outcomes(records: &[Record]) -> Vec<(&str, Outcome)> {
    records
        .iter()
        .map(|record| (record.test.as_str(), record.outcome))
        .collect()
}

fn run(suite: &Suite, name: &str, offline: bool) -> Vec<Record> {
    let projects = suite.lock.projects();
    let project = projects.iter().find(|project| project.tags[1] == name);
    suite.run(project.unwrap(), offline, false, &mut |_| {})
}

#[test]
fn a_crate_is_run_against_the_candidate_on_the_tests_the_reference_passes() {
    let scratch = Scratch::new();
    let server = registry();
    let mut suite = suite(&scratch, &server, reference());
    let offline = run(&suite, "tiny", true);
    assert_eq!(outcomes(&offline), [("crates/tiny", Outcome::Infra)]);
    assert!(offline[0].detail.contains("`--offline` was given"));
    assert_eq!(
        (offline[0].suite.as_str(), offline[0].configuration.as_str()),
        ("crates", "dev")
    );

    assert_eq!(
        outcomes(&run(&suite, "tiny", false)),
        [
            ("crates/tiny", Outcome::Pass),
            (
                "crates/tiny::tiny:src/lib.rs::tests::doubles",
                Outcome::Pass
            ),
        ]
    );
    suite.candidate.doc_tests = true;
    assert_eq!(run(&suite, "tiny", true).len(), 3);
    assert_eq!(
        outcomes(&run(&suite, "plain", false)),
        [("crates/plain", Outcome::Pass)]
    );

    let refused = run(&suite, "refused", false);
    assert_eq!(outcomes(&refused), [("crates/refused", Outcome::Skip)]);
    assert_eq!(
        refused[0].detail,
        "the reference does not build or test it: it needs a system library"
    );
    let broken = run(&suite, "broken", false);
    assert_eq!(outcomes(&broken), [("crates/broken", Outcome::Skip)]);
    assert!(
        broken[0].detail.starts_with(
            "the reference does not build or test it here: `cargo build` did not finish (status 101)\n"
        ),
        "{}",
        broken[0].detail
    );

    suite.overrides.skip = vec![Skip {
        name: "plain".to_string(),
        reason: "it has nothing to test".to_string(),
    }];
    let skipped = run(&suite, "plain", false);
    assert_eq!(outcomes(&skipped), [("crates/plain", Outcome::Skip)]);
    assert_eq!(skipped[0].detail, "it has nothing to test");

    let variables = BTreeMap::from([("TINY_VARIABLE".to_string(), "set".to_string())]);
    suite.overrides.environment = vec![
        Extra {
            name: "tiny".to_string(),
            variables,
        },
        Extra {
            name: "plain".to_string(),
            variables: BTreeMap::from([("TINY_VARIABLE".to_string(), "unset".to_string())]),
        },
    ];
    let projects = suite.lock.projects();
    let with_variable = suite.run(&projects[0], true, true, &mut |_| {});
    assert_eq!(
        outcomes(&with_variable)[3],
        (
            "crates/tiny::tiny:src/lib.rs::tests::needs_a_variable",
            Outcome::Pass
        )
    );

    let tools = Scratch::new();
    let refuses = script(&tools, "refuses", "exit 1");
    suite.candidate.candidate = Compiler::new(refuses);
    let failed = run(&suite, "tiny", true);
    assert_eq!(outcomes(&failed), [("crates/tiny", Outcome::Fail)]);
}

#[test]
fn the_sandbox_lets_crate_code_read_only_the_toolchains_and_the_fetched_sources() {
    let scratch = Scratch::new();
    let server = serve();
    let environment = environment(&scratch, &server);
    let reference = Path::new("/toolchains/reference/bin/rustc");
    let cargo_home = Path::new("/cache/crates/cargo-home");
    let found = crates::sandbox(&environment, reference, Path::new("rustc"), cargo_home);
    assert_eq!(found.kind, Kind::Docker);
    assert_eq!(found.home, environment.home);
    assert_eq!(found.docker, environment.docker);
    assert_eq!(found.image, "image:tag");
    assert_eq!(
        found.read,
        [
            PathBuf::from("/toolchains/reference"),
            environment.rustup_home.clone(),
            cargo_home.to_path_buf()
        ]
    );
    let built = Path::new("/candidate/build/bin/rustc");
    let found = crates::sandbox(&environment, Path::new("rustc"), built, cargo_home);
    assert_eq!(
        found.read,
        [
            environment.rustup_home.clone(),
            PathBuf::from("/candidate/build"),
            cargo_home.to_path_buf()
        ]
    );
}

fn assay(arguments: &[&str], environment: &Environment) -> (Result<u8, String>, String) {
    let mut output = Vec::new();
    let status = assay::cli::run(&words(arguments), environment, &mut output);
    (status, String::from_utf8(output).unwrap())
}

#[test]
fn the_command_line_fetches_and_runs_the_locked_crates() {
    let scratch = Scratch::new();
    let server = registry();
    let mut environment = environment(&scratch, &server);
    let mut lock = lock();
    lock.crates.truncate(2);
    environment.crates_lock = Some(scratch.write("crates.lock.toml", lock.to_toml()));
    let config = common::config(&scratch, &reference(), "");
    let config = config.display().to_string();

    assert_eq!(
        assay(&["crates"], &environment).0,
        Err("usage: assay crates fetch|refresh".to_string())
    );
    assert!(
        assay(&["crates", "fetch", "--unknown"], &environment)
            .0
            .is_err()
    );
    let (status, said) = assay(&["crates", "fetch", "--filter", "tin"], &environment);
    assert_eq!(status, Ok(0));
    let home = environment.cache.join("crates");
    assert_eq!(
        said,
        format!("fetching tiny-1.0.0\n1 crates are in {}\n", home.display())
    );
    let (status, said) = assay(&["crates", "fetch", "--config", &config], &environment);
    assert_eq!(status, Ok(0));
    assert!(
        said.starts_with("fetching plain-0.1.0\n2 crates are in "),
        "{said}"
    );

    let quick = ["run", "crates", "--offline", "--config", &config];
    let (status, report) = assay(&quick, &environment);
    assert_eq!(status, Ok(0), "{report}");
    assert!(report.contains("| crates | 2 | 0 |"), "{report}");
    let full = [
        "run",
        "crates",
        "--tier=full",
        "--fail-fast",
        "--config",
        &config,
    ];
    let (status, report) = assay(&full, &environment);
    assert_eq!(status, Ok(0), "{report}");
    assert!(report.contains("| crates | 4 | 0 |"), "{report}");

    let tools = Scratch::new();
    let mut broken = environment.clone();
    broken.rustup = script(&tools, "rustup", "exit 1");
    let missing = assay(&["crates", "fetch"], &broken).0.unwrap_err();
    assert!(missing.starts_with("the reference toolchain "), "{missing}");
    environment.crates_url = "http://127.0.0.1:9".to_string();
    environment.cache = scratch.path().join("empty-cache");
    let unreachable = assay(&["crates", "fetch"], &environment).0.unwrap_err();
    assert!(
        unreachable.starts_with("cannot download `"),
        "{unreachable}"
    );
    environment.crates_lock = Some(PathBuf::from("/nonexistent/lock"));
    assert!(assay(&["crates", "fetch"], &environment).0.is_err());
    assert!(assay(&quick, &environment).0.is_err());
}

fn any_locked() -> impl Strategy<Value = Locked> {
    let class = prop::sample::select(vec![Class::Tested, Class::BuildOnly, Class::Broken]);
    (
        "[a-z][a-z0-9_-]{0,8}",
        "[0-9]\\.[0-9]\\.[0-9]",
        class,
        "[ -~]{0,12}",
        any::<bool>(),
        0u32..10_000,
        "[ -~\n]{0,40}",
    )
        .prop_map(
            |(name, version, class, reason, quick, seconds, lock)| Locked {
                name,
                version,
                class,
                reason,
                quick,
                seconds: f64::from(seconds) / 8.0,
                lock,
            },
        )
}

proptest! {
    #[test]
    fn a_lock_file_survives_being_written_and_read(
        crates in prop::collection::vec(any_locked(), 0..4),
        left_out in prop::collection::vec(("[a-z]{1,6}", "[ -~]{0,20}"), 0..3),
    ) {
        let lock = Lock {
            reference: "1.100.1".to_string(),
            refreshed: "2026-12-05".to_string(),
            crates,
            left_out: left_out
                .into_iter()
                .map(|(name, reason)| LeftOut { name, reason })
                .collect(),
        };
        let read: Lock = toml::from_str(&lock.to_toml()).unwrap();
        prop_assert_eq!(read, lock);
    }
}
