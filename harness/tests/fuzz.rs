mod common;

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use assay::compiler::Compiler;
use assay::config;
use assay::corpus::record;
use assay::directives::Target;
use assay::fuzz::miri::{self, Miri};
use assay::fuzz::rustlantis::{self, Generator, Pin};
use assay::fuzz::{self, Examined, Finding, Fresh, Label, Mode, Session, reduce};
use assay::outcome::{Outcome, Record};
use assay::scratch::Scratch;
use common::{
    BROKEN_SEED, GENERATE_PATCH, OPAQUE_SEED, PROGRAM, Server, UNSOUND_SEED, fake_rustup,
    generator_tree, miscompiler, picky_miscompiler, program, reference, saboteur, script, serve,
    tarball,
};
use proptest::prelude::*;

const TINY: &str = r#"#![feature(custom_mir, core_intrinsics)]
#![allow(unused_parens, unused_assignments, overflowing_literals)]
extern crate core;
use core::intrinsics::mir::*;

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::LazyLock;

static mut H: LazyLock<DefaultHasher> = LazyLock::new(|| DefaultHasher::new());

#[inline(never)]
fn dump_var(
    val0: impl Hash,
    val1: impl Hash,
    val2: impl Hash,
    val3: impl Hash,
) {
    unsafe {
        val0.hash(LazyLock::force_mut(&mut H));
        val1.hash(LazyLock::force_mut(&mut H));
        val2.hash(LazyLock::force_mut(&mut H));
        val3.hash(LazyLock::force_mut(&mut H));
    }
}
#[custom_mir(dialect = "runtime", phase = "initial")]
pub fn fn0(mut _1: u64) -> u64 {
mir! {
type RET = u64;
let _2: u64;
let _3: ();
let _4: ();
{
_2 = _1 + 1_u64;
RET = _2;
Call(_3 = dump_var(Move(_2), _4, _4, _4), ReturnTo(bb1), UnwindUnreachable())
}
bb1 = {
Return()
}

}
}
pub fn main() {
    fn0(std::hint::black_box(7_u64));
    unsafe {
        println!("hash: {}", H.finish());
    }
}
"#;

const COMMIT: &str = "feedc0de";

struct Shared {
    server: Server,
    cache: Scratch,
    generator: Generator,
}

fn pin(url: &str) -> Pin {
    Pin {
        url: url.to_string(),
        commit: COMMIT.to_string(),
        patch: GENERATE_PATCH.to_string(),
    }
}

fn ensure(pin: &Pin, cache: &Path, offline: bool) -> (Result<Generator, String>, String) {
    let mut said = String::new();
    let mut progress = |line: &str| said.push_str(line);
    let rustup = Path::new("rustup");
    let release = config::pin().release;
    let found = rustlantis::ensure(pin, cache, rustup, &release, offline, &mut progress);
    (found, said)
}

fn shared() -> &'static Shared {
    static SHARED: OnceLock<Shared> = OnceLock::new();
    SHARED.get_or_init(|| {
        let server = serve();
        let top = format!("rustlantis-{COMMIT}");
        server.add(
            &format!("/{COMMIT}.tar.gz"),
            tarball(&generator_tree(false, &[]), &top),
        );
        let cache = Scratch::new();
        let (first, second) = std::thread::scope(|scope| {
            let first = scope.spawn(|| ensure(&pin(&server.url), cache.path(), false));
            let second = scope.spawn(|| ensure(&pin(&server.url), cache.path(), false));
            (first.join().unwrap(), second.join().unwrap())
        });
        let said = format!("{}{}", first.1, second.1);
        assert_eq!(said.matches("building Rustlantis").count(), 1, "{said}");
        assert_eq!(first.0, second.0);
        Shared {
            generator: first.0.unwrap(),
            server,
            cache,
        }
    })
}

fn capable(path: impl Into<PathBuf>) -> Compiler {
    let mut compiler = Compiler::new(path);
    compiler.capabilities.custom_mir = true;
    compiler
}

fn fake_miri(scratch: &Scratch) -> Option<Miri> {
    miri::find(
        &fake_rustup(scratch, true),
        "nightly",
        &scratch.path().join("cache"),
    )
}

fn session(scratch: &Scratch, candidate: Compiler, miri: Option<Miri>) -> Session {
    Session {
        reference: record::reference(&reference()),
        candidate,
        miri,
        check_all: false,
        findings: scratch.path().join("findings"),
        rustlantis: COMMIT.to_string(),
    }
}

fn outcomes(records: &[Record]) -> Vec<(String, Outcome)> {
    records
        .iter()
        .map(|record| (record.key(), record.outcome))
        .collect()
}

fn keyed(pairs: &[(&str, Outcome)]) -> Vec<(String, Outcome)> {
    pairs
        .iter()
        .map(|(key, outcome)| (key.to_string(), *outcome))
        .collect()
}

#[test]
fn the_pins_name_the_seeds_and_the_generator() {
    let pins = fuzz::pins();
    assert_eq!(pins.seeds.len(), 48);
    assert_eq!(pins.rustlantis.commit.len(), 40);
    assert!(pins.rustlantis.url.starts_with("https://"));
    let patched = assay::patch::parse(&pins.rustlantis.patch).unwrap();
    assert_eq!(patched.len(), 1);
    assert_eq!(fuzz::seed_name(7), "seed-7");
}

#[test]
fn a_program_becomes_two_tests() {
    let scratch = Scratch::new();
    let tests = fuzz::forms(scratch.path(), "seed-5", &program(5), &Target::host()).unwrap();
    let ids: Vec<&str> = tests.iter().map(|test| test.id.as_str()).collect();
    assert_eq!(ids, ["fuzz/seed-5/mir", "fuzz/seed-5/plain"]);
    assert!(tests[0].custom_mir && tests[0].nightly);
    assert!(!tests[1].custom_mir && !tests[1].nightly);
    assert!(tests.iter().all(|test| test.expected.is_empty()));
    let plain = std::fs::read_to_string(&tests[1].path).unwrap();
    assert!(plain.starts_with("//@ run-pass\n") && !plain.contains("custom_mir"));
    let error = fuzz::forms(
        scratch.path(),
        "bad",
        "fn main() { not a program }",
        &Target::host(),
    );
    let error = error.unwrap_err();
    assert!(
        error.starts_with("`unmir` cannot translate it: "),
        "{error}"
    );
}

#[test]
fn a_candidate_is_tried_at_each_level_under_the_first_configuration_it_can_run() {
    let scratch = Scratch::new();
    let tests = fuzz::forms(scratch.path(), "seed-5", &program(5), &Target::host()).unwrap();
    let names = |compiler: &Compiler| -> Vec<&str> {
        let chosen = fuzz::configurations(compiler, &tests[1]);
        chosen
            .iter()
            .map(|configuration| configuration.name)
            .collect()
    };
    let mut compiler = Compiler::new(reference());
    assert_eq!(names(&compiler), ["opt0", "opt3"]);
    compiler.capabilities.unwind = false;
    assert_eq!(names(&compiler), ["opt0-abort", "opt3-abort"]);
}

#[test]
fn the_reference_settles_what_both_forms_expect() {
    let scratch = Scratch::new();
    let target = Target::host();
    let mut tests = fuzz::forms(scratch.path(), "seed-5", &program(5), &target).unwrap();
    let good = record::reference(&reference());
    let configurations = fuzz::configurations(&good, &tests[1]);
    fuzz::settle(&good, &mut tests, &configurations).unwrap();
    assert_eq!(tests[0].expected, tests[1].expected);
    assert_eq!(tests[0].expected.len(), 2);
    assert_eq!(tests[0].expected["opt0"], tests[0].expected["opt3"]);
    let shown = tests[0].expected["opt0"].to_string();
    assert!(
        shown.starts_with("ran, exit status 0, stdout \"hash: "),
        "{shown}"
    );

    let tools = Scratch::new();
    let fresh = || fuzz::forms(scratch.path(), "seed-5", &program(5), &target).unwrap();
    let rejecting = saboteur(&tools, "rejecting", "echo 'error: no' >&2; exit 1");
    let error = fuzz::settle(&capable(&rejecting.path), &mut fresh(), &configurations);
    assert_eq!(
        error.unwrap_err(),
        "the reference's verdict on `fuzz/seed-5/mir` under opt0: rejected"
    );
    let dying = saboteur(&tools, "dying", "exit 101");
    let error = fuzz::settle(&capable(&dying.path), &mut fresh(), &configurations);
    let error = error.unwrap_err();
    assert!(
        error.starts_with("the reference on `fuzz/seed-5/mir` under opt0: Crash("),
        "{error}"
    );
    let mut tests = fresh();
    let error = fuzz::settle(&capable(miscompiler(&tools)), &mut tests, &configurations);
    let error = error.unwrap_err();
    assert!(
        error.starts_with("the reference's results differ: ran, "),
        "{error}"
    );
    assert!(
        error.contains("on `fuzz/seed-5/mir` under opt3: ran, exit status 0, stdout \"hash: 0")
    );
    assert!(tests.iter().all(|test| test.expected.is_empty()));
}

#[test]
fn the_reference_as_candidate_passes_both_forms() {
    let scratch = Scratch::new();
    let session = session(&scratch, capable(reference()), None);
    let examined = session.examine("seed-5", &program(5));
    assert_eq!(examined.label, None);
    let expected = keyed(&[
        ("fuzz/seed-5/mir@opt0", Outcome::Pass),
        ("fuzz/seed-5/mir@opt3", Outcome::Pass),
        ("fuzz/seed-5/plain@opt0", Outcome::Pass),
        ("fuzz/seed-5/plain@opt3", Outcome::Pass),
    ]);
    assert_eq!(outcomes(&examined.records), expected);
    assert_eq!(session.save("seed-5", &program(5), &examined), None);
    assert!(!session.findings.exists());
}

#[test]
fn a_candidate_without_custom_mir_is_asked_only_for_the_plain_form() {
    let scratch = Scratch::new();
    let session = session(&scratch, Compiler::new(reference()), None);
    let examined = session.examine("seed-5", &program(5));
    let expected = keyed(&[
        ("fuzz/seed-5/mir@opt0", Outcome::Skip),
        ("fuzz/seed-5/mir@opt3", Outcome::Skip),
        ("fuzz/seed-5/plain@opt0", Outcome::Pass),
        ("fuzz/seed-5/plain@opt3", Outcome::Pass),
    ]);
    assert_eq!(outcomes(&examined.records), expected);
    assert_eq!(examined.label, None);
}

#[test]
fn a_miscompilation_is_found_in_both_forms_and_saved() {
    let scratch = Scratch::new();
    let miri = fake_miri(&scratch);
    assert!(miri.is_some());
    let session = session(&scratch, capable(miscompiler(&scratch)), miri);
    let examined = session.examine("seed-5", &program(5));
    assert_eq!(examined.label, Some(Label::Candidate));
    let expected = keyed(&[
        ("fuzz/seed-5/mir@opt0", Outcome::Pass),
        ("fuzz/seed-5/mir@opt3", Outcome::Fail),
        ("fuzz/seed-5/plain@opt0", Outcome::Pass),
        ("fuzz/seed-5/plain@opt3", Outcome::Fail),
    ]);
    assert_eq!(outcomes(&examined.records), expected);
    let home = session.save("seed-5", &program(5), &examined).unwrap();
    assert_eq!(home, session.findings.join("seed-5"));
    assert_eq!(
        std::fs::read_to_string(home.join("mir.rs")).unwrap(),
        program(5)
    );
    let plain = std::fs::read_to_string(home.join("plain.rs")).unwrap();
    assert!(plain.contains("fn main") && !plain.contains("custom_mir"));
    let saved = fuzz::saved(&session.findings);
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].name, "seed-5");
    assert_eq!(saved[0].rustlantis.as_deref(), Some(COMMIT));
    assert_eq!((saved[0].mode, &saved[0].base), (Mode::Run, &None));
    assert_eq!(saved[0].label, Label::Candidate);
    assert_eq!(saved[0].records, examined.records);
    assert_eq!(
        saved[0].signature(),
        "run Candidate: mir fail at opt3, plain fail at opt3"
    );
}

#[test]
fn a_finding_is_unchecked_without_miri_and_dismissed_when_miri_rejects_the_program() {
    let scratch = Scratch::new();
    let candidate = capable(miscompiler(&scratch));
    let unchecked = session(&scratch, candidate.clone(), None).examine("seed-5", &program(5));
    assert_eq!(unchecked.label, Some(Label::Unchecked));
    let failed: Vec<&Record> = unchecked
        .records
        .iter()
        .filter(|record| record.outcome == Outcome::Fail)
        .collect();
    assert_eq!(failed.len(), 2);
    assert!(
        failed
            .iter()
            .all(|record| record.detail.ends_with("\nnot checked under Miri"))
    );

    let with_miri = session(&scratch, candidate, fake_miri(&scratch));
    let dismissed = with_miri.examine("seed-4", &program(UNSOUND_SEED));
    assert_eq!(dismissed.label, Some(Label::Program));
    let expected = keyed(&[
        ("fuzz/seed-4/mir@opt0", Outcome::Pass),
        ("fuzz/seed-4/mir@opt3", Outcome::Skip),
        ("fuzz/seed-4/plain@opt0", Outcome::Pass),
        ("fuzz/seed-4/plain@opt3", Outcome::Skip),
    ]);
    assert_eq!(outcomes(&dismissed.records), expected);
    let detail = &dismissed.records[1].detail;
    assert_eq!(
        detail,
        "Miri rejects the mir form, so the program is not a test\nMiri (status 1): error: Undefined Behavior: made up"
    );
}

#[test]
fn checking_every_program_sets_aside_the_ones_miri_rejects_before_the_candidate_sees_them() {
    let scratch = Scratch::new();
    let mut session = session(&scratch, capable(reference()), fake_miri(&scratch));
    session.check_all = true;
    let rejected = session.examine("seed-4", &program(UNSOUND_SEED));
    assert_eq!(rejected.label, Some(Label::Program));
    assert_eq!(
        outcomes(&rejected.records),
        keyed(&[("fuzz/seed-4@all", Outcome::Skip)])
    );
    let accepted = session.examine("seed-5", &program(5));
    assert_eq!(accepted.label, None);
    assert_eq!(accepted.records.len(), 4);
    session.candidate = capable(miscompiler(&scratch));
    assert_eq!(
        session.examine("seed-5", &program(5)).label,
        Some(Label::Candidate)
    );
}

#[test]
fn a_program_the_reference_does_not_agree_with_itself_on_is_set_aside() {
    let scratch = Scratch::new();
    let mut session = session(&scratch, capable(reference()), None);
    session.reference = capable(miscompiler(&scratch));
    let examined = session.examine("seed-5", &program(5));
    assert_eq!(examined.label, Some(Label::Reference));
    assert_eq!(
        outcomes(&examined.records),
        keyed(&[("fuzz/seed-5@all", Outcome::Skip)])
    );
    assert!(
        examined.records[0]
            .detail
            .starts_with("the reference's results differ")
    );
    let home = session.save("seed-5", &program(5), &examined).unwrap();
    let finding: Finding =
        serde_json::from_str(&std::fs::read_to_string(home.join("finding.json")).unwrap()).unwrap();
    assert_eq!(finding.signature(), "run Reference: ");

    let opaque = session.examine("opaque", "fn main() { not a program }");
    assert_eq!(opaque.label, None);
    assert_eq!(
        outcomes(&opaque.records),
        keyed(&[("fuzz/opaque@all", Outcome::Skip)])
    );
}

#[test]
fn findings_are_listed_by_kind() {
    let scratch = Scratch::new();
    let session = session(&scratch, capable(reference()), None);
    let record = |test: &str, outcome| Record {
        suite: "fuzz".to_string(),
        test: test.to_string(),
        configuration: "opt3".to_string(),
        outcome,
        detail: String::new(),
        command: String::new(),
        seconds: 0.0,
    };
    let failing = |name: &str| Examined {
        records: vec![
            record(&format!("fuzz/{name}/plain"), Outcome::Fail),
            record(&format!("fuzz/{name}/plain"), Outcome::Pass),
        ],
        label: Some(Label::Candidate),
    };
    session.save("seed-2", "two", &failing("seed-2"));
    session.save("seed-1", "one", &failing("seed-1"));
    let crashing = Examined {
        records: vec![record("fuzz/seed-3/mir", Outcome::Crash)],
        label: Some(Label::Unchecked),
    };
    session.save("seed-3", "three", &crashing);
    scratch.write("findings/stray/finding.json", "not json");
    scratch.write("findings/notes.txt", "");
    let saved = fuzz::saved(&session.findings);
    let names: Vec<&str> = saved.iter().map(|finding| finding.name.as_str()).collect();
    assert_eq!(names, ["seed-1", "seed-2", "seed-3"]);
    assert_eq!(
        fuzz::summary(&saved),
        "3 saved, 2 kinds\n  run Candidate: plain fail at opt3: seed-1, seed-2\n  run Unchecked: mir crash at opt3: seed-3\n"
    );
    assert_eq!(fuzz::summary(&[]), "0 saved, 0 kinds\n");
    assert!(fuzz::saved(&scratch.path().join("nowhere")).is_empty());
}

#[test]
fn rustlantis_is_fetched_patched_and_built_once() {
    let shared = shared();
    assert_eq!(
        shared.generator.directory,
        shared.cache.path().join("rustlantis").join(COMMIT)
    );
    let settings = std::fs::read_to_string(shared.generator.directory.join("config.toml"));
    assert_eq!(settings.unwrap(), "bb_max_len = 32\n");
    assert_eq!(shared.generator.generate(5), Ok(program(5)));
    assert_eq!(
        shared.generator.generate(BROKEN_SEED),
        Err("Rustlantis failed on seed 2 (status 1)".to_string())
    );
    let hits = shared.server.hits().len();
    let unreachable = pin("http://127.0.0.1:9");
    let (again, said) = ensure(&unreachable, shared.cache.path(), true);
    assert_eq!(again.as_ref(), Ok(&shared.generator));
    assert_eq!(said, "");
    assert_eq!(shared.server.hits().len(), hits);
}

#[test]
fn rustlantis_that_cannot_be_had_is_an_error() {
    let server = serve();
    let cache = Scratch::new();
    let (offline, _) = ensure(&pin(&server.url), cache.path(), true);
    assert_eq!(
        offline.unwrap_err(),
        format!(
            "Rustlantis is not built and `--offline` was given; fresh fuzz seeds need `{}/feedc0de.tar.gz`",
            server.url
        )
    );
    let (missing, said) = ensure(&pin(&server.url), cache.path(), false);
    assert!(missing.unwrap_err().starts_with("cannot download `"));
    assert!(said.starts_with("downloading "));

    let top = format!("rustlantis-{COMMIT}");
    server.add(
        &format!("/{COMMIT}.tar.gz"),
        tarball(&generator_tree(true, &[]), &top),
    );
    let (unpatched, _) = ensure(&pin(&server.url), cache.path(), false);
    let unpatched = unpatched.unwrap_err();
    assert!(
        unpatched.starts_with(
            "the patch for Rustlantis does not apply: `generate/src/main.rs`: line 2 is not"
        ),
        "{unpatched}"
    );

    let garbled = serve();
    garbled.add(&format!("/{COMMIT}.tar.gz"), b"not an archive".to_vec());
    let (unreadable, _) = ensure(&pin(&garbled.url), Scratch::new().path(), false);
    let unreadable = unreadable.unwrap_err();
    assert!(unreadable.starts_with("cannot unpack `"), "{unreadable}");

    let broken = serve();
    let mut tree = generator_tree(false, &[]);
    tree.retain(|(name, _)| name != "generate/Cargo.toml");
    broken.add(&format!("/{COMMIT}.tar.gz"), tarball(&tree, &top));
    let (unbuilt, _) = ensure(&pin(&broken.url), Scratch::new().path(), false);
    let unbuilt = unbuilt.unwrap_err();
    assert!(
        unbuilt.starts_with("Rustlantis did not build (status 101):\n"),
        "{unbuilt}"
    );
}

#[test]
fn a_seed_is_generated_examined_and_saved() {
    let scratch = Scratch::new();
    let generator = &shared().generator;
    let good = session(&scratch, capable(reference()), None);
    assert_eq!(good.seed(generator, 5).len(), 4);
    assert_eq!(
        outcomes(&good.seed(generator, BROKEN_SEED)),
        keyed(&[("fuzz/seed-2@all", Outcome::Infra)])
    );
    assert_eq!(
        outcomes(&good.seed(generator, OPAQUE_SEED)),
        keyed(&[("fuzz/seed-3@all", Outcome::Skip)])
    );
    assert!(!good.findings.exists());
    let bad = session(&scratch, capable(miscompiler(&scratch)), None);
    let records = bad.seed(generator, 6);
    assert_eq!(
        records
            .iter()
            .filter(|record| record.outcome == Outcome::Fail)
            .count(),
        2
    );
    assert!(bad.findings.join("seed-6/finding.json").exists());
}

#[test]
fn fresh_seeds_stop_at_the_count_or_the_budget() {
    let scratch = Scratch::new();
    let generator = &shared().generator;
    let session = session(&scratch, Compiler::new(reference()), None);
    let mut seen = Vec::new();
    let three = Fresh {
        first: 20,
        seeds: 3,
        budget: Duration::MAX,
        workers: 2,
    };
    let records = fuzz::fresh(&session, generator, &three, &mut |record| {
        seen.push(record.clone())
    });
    assert_eq!(records.len(), 12);
    assert_eq!(seen.len(), 12);
    let mut names: Vec<&str> = records.iter().map(|record| record.test.as_str()).collect();
    names.dedup();
    assert_eq!(
        names,
        [
            "fuzz/seed-20/mir",
            "fuzz/seed-20/plain",
            "fuzz/seed-21/mir",
            "fuzz/seed-21/plain",
            "fuzz/seed-22/mir",
            "fuzz/seed-22/plain"
        ]
    );
    let timed = Fresh {
        first: u64::MAX,
        seeds: u64::MAX,
        budget: Duration::from_millis(1),
        workers: 0,
    };
    let records = fuzz::fresh(&session, generator, &timed, &mut |_| {});
    assert_eq!(records.len(), 4);
    assert_eq!(records[0].test, format!("fuzz/seed-{}/mir", u64::MAX));
    let none = Fresh {
        budget: Duration::ZERO,
        ..timed
    };
    assert!(fuzz::fresh(&session, generator, &none, &mut |_| {}).is_empty());
}

#[test]
fn a_finding_is_replayed_from_its_directory_or_its_file() {
    let scratch = Scratch::new();
    let bad = session(&scratch, Compiler::new(miscompiler(&scratch)), None);
    let examined = bad.examine("seed-5", &program(5));
    let home = bad.save("seed-5", &program(5), &examined).unwrap();
    assert_eq!(
        outcomes(&fuzz::replay(&bad, &home).unwrap()),
        outcomes(&examined.records)
    );
    let copy = scratch.write("copy.rs", program(5));
    let replayed = fuzz::replay(&bad, &copy).unwrap();
    assert_eq!(replayed[3].key(), "fuzz/copy/plain@opt3");
    assert_eq!(replayed[3].outcome, Outcome::Fail);
    let good = session(&scratch, Compiler::new(reference()), None);
    let fixed = fuzz::replay(&good, &home).unwrap();
    assert!(fixed.iter().all(|record| !record.outcome.is_failure()));
    let missing = fuzz::replay(&good, &scratch.path().join("nowhere")).unwrap_err();
    assert!(missing.starts_with("cannot read `"), "{missing}");
}

#[test]
fn a_finding_is_reduced_while_it_keeps_failing_the_same_way() {
    let scratch = Scratch::new();
    let bad = session(
        &scratch,
        Compiler::new(miscompiler(&scratch)),
        fake_miri(&scratch),
    );
    let examined = bad.examine("tiny", TINY);
    let home = bad.save("tiny", TINY, &examined).unwrap();
    let mut said = String::new();
    let reduced = fuzz::reduce(&bad, &home, &mut |line| said.push_str(line)).unwrap();
    assert_eq!(reduced, home.join("reduced.rs"));
    let text = std::fs::read_to_string(&reduced).unwrap();
    assert!(text.len() < TINY.len());
    assert!(!text.contains("_2") && !text.contains("Call("), "{text}");
    assert!(text.contains("Goto(bb1)"));
    let first = format!(
        "reducing {} bytes that give fuzz/tiny/plain@opt3\n",
        TINY.len()
    );
    assert!(said.starts_with(&first), "{said}");
    assert!(said.ends_with(&format!("{} bytes\n", text.len())), "{said}");
    let plain = std::fs::read_to_string(home.join("reduced-plain.rs")).unwrap();
    assert!(plain.contains("fn fn0"));
    let replayed = fuzz::replay(&bad, &reduced).unwrap();
    assert_eq!(replayed[3].key(), "fuzz/reduced/plain@opt3");
    assert_eq!(replayed[3].outcome, Outcome::Fail);

    let picky = session(
        &scratch,
        Compiler::new(picky_miscompiler(&scratch, "1_u64")),
        fake_miri(&scratch),
    );
    let examined = picky.examine("picky", TINY);
    let kept = picky.save("picky", TINY, &examined).unwrap();
    let needed = fuzz::reduce(&picky, &kept, &mut |_| {}).unwrap();
    let needed = std::fs::read_to_string(needed).unwrap();
    assert!(needed.contains("_2 = _1 + 1_u64;"), "{needed}");
    assert!(!needed.contains("Call("), "{needed}");

    let good = session(&scratch, Compiler::new(reference()), None);
    let nothing = fuzz::reduce(&good, &home, &mut |_| {}).unwrap_err();
    assert!(
        nothing.starts_with("the candidate does not fail `"),
        "{nothing}"
    );
    assert!(nothing.ends_with("mir.rs`, so there is nothing to reduce"));
    assert!(fuzz::reduce(&good, &scratch.path().join("nowhere"), &mut |_| {}).is_err());
}

#[test]
fn the_reducer_keeps_only_what_the_property_needs() {
    let needed = "_3 = _1 * 6364136223846793005_u64;";
    let mut tried = 0;
    let reduced = reduce::reduce(PROGRAM, &mut |text| {
        tried += 1;
        text.contains(needed)
    });
    assert!(tried > 3);
    let statements: Vec<&str> = reduced.lines().filter(|line| line.ends_with(';')).collect();
    assert!(statements.contains(&needed));
    assert!(
        !reduced.contains("fn1") && !reduced.contains("Adt2"),
        "{reduced}"
    );
    assert!(!reduced.contains("Call("));
    assert!(reduced.contains("let _3: u64;") && !reduced.contains("let _4"));
    assert!(reduced.contains("Goto(bb2)") && reduced.contains("Goto(bb3)"));
    assert!(reduced.contains("fn dump_var") && reduced.contains("pub fn main"));
    assert_eq!(
        reduce::reduce(&reduced, &mut |text| text.contains(needed)),
        reduced
    );

    let whole = reduce::reduce(PROGRAM, &mut |text| text == PROGRAM);
    assert_eq!(whole, PROGRAM);
    let cut = "#[derive(Debug)]\npub struct Adt1 {\nfld0: u8,";
    assert_eq!(reduce::reduce(cut, &mut |_| true), "");
    assert_eq!(
        reduce::reduce("#[derive(Debug)]", &mut |_| true),
        "#[derive(Debug)]\n"
    );
    assert_eq!(reduce::reduce("", &mut |_| true), "");
}

#[test]
fn time_budgets_are_read() {
    assert_eq!(fuzz::budget("90s"), Ok(Duration::from_secs(90)));
    assert_eq!(fuzz::budget("30m"), Ok(Duration::from_secs(1800)));
    assert_eq!(fuzz::budget("2h"), Ok(Duration::from_secs(7200)));
    assert_eq!(fuzz::budget("45"), Ok(Duration::from_secs(45)));
    for bad in ["", "m", "soon", "1.5h", "-3s"] {
        assert_eq!(
            fuzz::budget(bad),
            Err(format!(
                "`{bad}` is not a time budget; use a number followed by s, m, or h"
            ))
        );
    }
    assert!(fuzz::clock() > 1_700_000_000);
}

#[test]
fn miri_is_found_and_run_through_rustup() {
    let scratch = Scratch::new();
    let rustup = fake_rustup(&scratch, true);
    let cache = scratch.path().join("cache");
    let miri = miri::find(&rustup, "nightly", &cache).unwrap();
    assert_eq!(
        miri.sysroot,
        cache.join("miri/nightly").display().to_string()
    );
    assert_eq!(miri.toolchain, "nightly");
    assert_eq!(miri.run(&program(5)), Ok(b"checked\n".to_vec()));
    let said = miri.run(&program(UNSOUND_SEED)).unwrap_err();
    assert_eq!(said, "Miri (status 1): error: Undefined Behavior: made up");
    assert_eq!(
        miri::find(&fake_rustup(&scratch, false), "nightly", &cache),
        None
    );
    let silent = script(&scratch, "silent", "exit 0");
    assert_eq!(miri::find(&silent, "nightly", &cache), None);
    assert_eq!(
        miri::find(Path::new("/nonexistent/rustup"), "nightly", &cache),
        None
    );
}

#[test]
fn the_pinned_miri_accepts_both_forms_and_rejects_undefined_behavior() {
    let miri = miri::find(
        Path::new("rustup"),
        &config::pin().miri_toolchain,
        &assay::cache::directory_from(|name| std::env::var(name).ok()),
    )
    .unwrap();
    let scratch = Scratch::new();
    let tests = fuzz::forms(scratch.path(), "seed-5", &program(5), &Target::host()).unwrap();
    let mir = miri
        .run(&std::fs::read_to_string(&tests[0].path).unwrap())
        .unwrap();
    let plain = miri
        .run(&std::fs::read_to_string(&tests[1].path).unwrap())
        .unwrap();
    assert_eq!(mir, plain);
    assert!(mir.starts_with(b"hash: "));
    let unsound = "fn main() { let slot: u8 = unsafe { std::mem::MaybeUninit::uninit().assume_init() }; println!(\"{slot}\"); }";
    let said = miri.run(unsound).unwrap_err();
    assert!(
        said.starts_with("Miri (status 1): error: Undefined Behavior: "),
        "{said}"
    );
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn reduction_keeps_exactly_the_statements_the_property_needs(
        kept in proptest::collection::btree_set(0usize..10, 0..6),
        calls in proptest::collection::btree_set(0usize..3, 0..3),
    ) {
        let statements: Vec<&str> = PROGRAM
            .lines()
            .filter(|line| line.ends_with(';') && (line.starts_with('_') || line.starts_with("RET")))
            .collect();
        prop_assert_eq!(statements.len(), 10);
        let terminators: Vec<&str> = PROGRAM.lines().filter(|line| line.starts_with("Call(")).collect();
        prop_assert_eq!(terminators.len(), 3);
        let mut needed: Vec<&str> = kept.iter().map(|index| statements[*index]).collect();
        needed.extend(calls.iter().map(|index| terminators[*index]));
        let has = |text: &str, line: &str| text.lines().any(|other| other == line);
        let mut interesting = |text: &str| needed.iter().all(|line| has(text, line));
        let reduced = reduce::reduce(PROGRAM, &mut interesting);
        prop_assert!(interesting(&reduced));
        for (index, statement) in statements.iter().enumerate() {
            prop_assert_eq!(has(&reduced, statement), kept.contains(&index), "{}", statement);
        }
        for (index, terminator) in terminators.iter().enumerate() {
            prop_assert_eq!(has(&reduced, terminator), calls.contains(&index), "{}", terminator);
        }
        let inside = calls.contains(&2) || kept.contains(&8) || kept.contains(&9);
        prop_assert_eq!(reduced.contains("pub fn fn1"), calls.contains(&0) || inside);
        prop_assert!(reduced.len() <= PROGRAM.len());
        let again = reduce::reduce(&reduced, &mut interesting);
        prop_assert_eq!(again, reduced);
    }

    #[test]
    fn budgets_scale_by_their_unit(number in 0u64..100_000, unit in 0usize..4) {
        let (suffix, scale) = [("", 1), ("s", 1), ("m", 60), ("h", 3600)][unit];
        let read = fuzz::budget(&format!("{number}{suffix}"));
        prop_assert_eq!(read, Ok(Duration::from_secs(number * scale)));
    }
}

fn expectation(test: &str, configuration: &str, stdout: &str) -> assay::corpus::Expectation {
    assay::corpus::Expectation {
        test: test.to_string(),
        configuration: configuration.to_string(),
        verdict: assay::outcome::Verdict::Ran {
            exit: assay::process::Exit::Code(0),
            stdout: stdout.as_bytes().to_vec(),
        },
        seconds: 0.5,
    }
}

#[test]
fn a_seed_keeps_its_expectations_only_when_its_forms_agree() {
    let mut recorded = record::Recorded {
        expectations: vec![
            expectation("oracle/ui/other", "opt0", "other"),
            expectation("fuzz/seed-1/mir", "opt0", "one"),
            expectation("fuzz/seed-1/mir", "opt3", "one"),
            expectation("fuzz/seed-1/plain", "opt0", "one"),
            expectation("fuzz/seed-1/plain", "opt3", "one"),
            expectation("fuzz/seed-2/mir", "opt0", "two"),
            expectation("fuzz/seed-2/plain", "opt0", "not two"),
            expectation("fuzz/seed-3/plain", "opt0", "three"),
            expectation("fuzz/seed-4/mir", "opt0", "four"),
            expectation("fuzz/seed-4/mir", "opt3", "more"),
            expectation("fuzz/seed-4/plain", "opt0", "four"),
            expectation("fuzz/seed-4/plain", "opt3", "more"),
        ],
        quarantine: Vec::new(),
        packages: Vec::new(),
        scripts: Vec::new(),
    };
    record::agree(&mut recorded, &[1, 2, 3, 4, 5]);
    let kept: Vec<&str> = recorded
        .expectations
        .iter()
        .map(|expectation| expectation.test.as_str())
        .collect();
    assert_eq!(
        kept,
        [
            "oracle/ui/other",
            "fuzz/seed-1/mir",
            "fuzz/seed-1/mir",
            "fuzz/seed-1/plain",
            "fuzz/seed-1/plain"
        ]
    );
    let set_aside: Vec<(&str, &str)> = recorded
        .quarantine
        .iter()
        .map(|entry| (entry.test.as_str(), entry.reason.as_str()))
        .collect();
    assert_eq!(
        set_aside,
        [
            ("fuzz/seed-2/mir", record::FORMS),
            ("fuzz/seed-2/plain", record::FORMS),
            ("fuzz/seed-3/plain", record::FORMS),
            ("fuzz/seed-4/mir", record::FORMS),
            ("fuzz/seed-4/plain", record::FORMS),
        ]
    );
    assert!(
        recorded
            .quarantine
            .iter()
            .all(|entry| entry.configuration.is_none())
    );
}

const UPSTREAM: &[(&str, &str)] = &[
    ("COPYRIGHT", "copyright\n"),
    ("LICENSE-APACHE", "apache\n"),
    ("LICENSE-MIT", "mit\n"),
    (
        "tests/ui/alpha/run.rs",
        "//@ run-pass\nfn main() { println!(\"alpha\"); }\n",
    ),
    (
        "src/tools/miri/tests/pass/simple.rs",
        "fn main() { println!(\"simple\"); }\n",
    ),
];

fn pinned_server() -> Server {
    let pins = fuzz::pins().rustlantis;
    let server = serve();
    let tree = generator_tree(true, &common::preimage(&pins.patch));
    let top = format!("rustlantis-{}", pins.commit);
    server.add(&format!("/{}.tar.gz", pins.commit), tarball(&tree, &top));
    server
}

fn environment(scratch: &Scratch, server: &Server, miri: bool) -> assay::run::Environment {
    assay::run::Environment {
        cache: scratch.path().join("cache"),
        work: scratch.path().join("work"),
        corpus_url: "http://127.0.0.1:9".to_string(),
        upstream_url: "http://127.0.0.1:9".to_string(),
        rustup: fake_rustup(scratch, miri),
        rustlantis_url: Some(server.url.clone()),
        ..Default::default()
    }
}

fn assay(
    arguments: &[&str],
    environment: &assay::run::Environment,
) -> (Result<u8, String>, String) {
    let mut output = Vec::new();
    let status = assay::cli::run(&common::words(arguments), environment, &mut output);
    (status, String::from_utf8(output).unwrap())
}

fn passes(report: &str) -> usize {
    let row = report.lines().find(|line| line.starts_with("| fuzz |"));
    let row = row.unwrap_or_else(|| panic!("no fuzz row in {report}"));
    row.split('|').nth(2).unwrap().trim().parse().unwrap()
}

#[test]
fn the_corpus_carries_the_fixed_seeds_and_the_fuzz_suite_runs_them() {
    let server = pinned_server();
    let scratch = Scratch::new();
    let tools = Scratch::new();
    let upstream = common::files(UPSTREAM);
    common::library(&upstream);
    let upstream = upstream.path().display().to_string();
    let capabilities = "[candidate.capabilities]\ncustom-mir = true\n";
    let identity = common::config(&scratch, &reference(), capabilities);
    let identity = identity.display().to_string();
    let wrong = common::config(&tools, &miscompiler(&tools), capabilities);
    let wrong = wrong.display().to_string();
    let build = [
        "corpus",
        "build",
        "--upstream",
        &upstream,
        "--seeds=5",
        "--jobs=8",
        "--config",
        &identity,
    ];
    let nowhere = Scratch::new();
    let mut unreachable = environment(&nowhere, &server, true);
    unreachable.rustlantis_url = Some("http://127.0.0.1:9".to_string());
    let error = assay(&build, &unreachable).0.unwrap_err();
    assert!(
        error.starts_with("cannot download `http://127.0.0.1:9/"),
        "{error}"
    );
    let without_miri = environment(&scratch, &server, false);
    let error = assay(&build, &without_miri).0.unwrap_err();
    assert!(
        error.starts_with("the corpus build checks the fuzz seeds under Miri, and `nightly-"),
        "{error}"
    );
    let hits = server.hits().len();
    assert_eq!(hits, 1);

    let mut environment = environment(&scratch, &server, true);
    let (status, text) = assay(&build, &environment);
    assert_eq!(status, Ok(0), "{text}");
    assert_eq!(server.hits().len(), hits);
    assert!(
        text.contains("generating 5 fuzz seeds\nrecording 6 tests with the reference\n"),
        "{text}"
    );
    let seeds = text.split("## Fuzz seeds\n\n").nth(1).unwrap();
    let seeds = seeds.split("\n## ").next().unwrap();
    let dropped: Vec<&str> = seeds.lines().collect();
    assert_eq!(dropped[0], "2 seeds have programs in the corpus.");
    assert_eq!(
        dropped[1],
        "- Dropped seed 2: Rustlantis failed on seed 2 (status 1)"
    );
    assert!(
        dropped[2].starts_with("- Dropped seed 3: `unmir` cannot translate it: "),
        "{seeds}"
    );
    assert_eq!(
        dropped[3],
        "- Dropped seed 4: Miri rejects the mir form: Miri (status 1): error: Undefined Behavior: made up"
    );
    assert_eq!(dropped.len(), 4);

    let tag = config::pin().corpus_tag();
    let root = environment.work.join("corpus").join(&tag);
    let corpus = assay::corpus::Corpus::open(&root).unwrap();
    assert_eq!(corpus.manifest.seeds, vec![1, 5]);
    assert_eq!(std::fs::read_to_string(corpus.seed(5)).unwrap(), program(5));
    assert!(!corpus.seed(2).exists());
    let programs = Scratch::new();
    let tests = corpus.seeds(&Target::host(), programs.path()).unwrap();
    assert_eq!(tests.len(), 4);
    assert_eq!(tests[0].id, "fuzz/seed-1/mir");
    assert_eq!(tests[0].expected.len(), 4);
    assert_eq!(tests[0].expected, tests[1].expected);
    assert_ne!(tests[0].expected, tests[2].expected);
    let unpacked = Scratch::new();
    let assets = environment
        .work
        .join("corpus")
        .join(format!("{tag}-assets"));
    assay::archive::unpack(&assets.join("tests.tar.zst"), unpacked.path()).unwrap();
    assert!(unpacked.path().join("fuzz/seed-5.rs").exists());

    environment.corpus = Some(root);
    let (status, report) = assay(&["run", "fuzz", "--config", &identity], &environment);
    assert_eq!(status, Ok(0), "{report}");
    assert_eq!(passes(&report), 4);
    let all = [
        "run",
        "fuzz",
        "--tier=full",
        "--budget=0s",
        "--jobs=8",
        "--config",
        &wrong,
    ];
    let (status, report) = assay(&all, &environment);
    assert_eq!(status, Ok(1), "{report}");
    assert!(
        report.contains("FAIL fuzz/seed-5/mir@opt3-abort"),
        "{report}"
    );
    assert!(report.contains("FAIL fuzz/seed-5/plain@opt3"), "{report}");
    assert!(report.contains("| fuzz | 8 | 8 |"), "{report}");

    let one = [
        "run",
        "fuzz",
        "--tier=full",
        "--filter=seed-1/",
        "--config",
        &identity,
    ];
    let (status, report) = assay(&one, &environment);
    assert_eq!(status, Ok(0), "{report}");
    assert_eq!(passes(&report), 8);
    let fresh = [
        "run",
        "fuzz",
        "--tier=full",
        "--filter=fuzz",
        "--opt-level=0",
        "--budget=1s",
        "--jobs=4",
        "--config",
        &identity,
    ];
    let (status, report) = assay(&fresh, &environment);
    assert_eq!(status, Ok(0), "{report}");
    let fresh_passes = passes(&report) - 8;
    assert!(fresh_passes >= 16 && fresh_passes % 16 == 0, "{report}");

    let soak = [
        "run",
        "fuzz",
        "--tier=soak",
        "--filter=seed-1/mir",
        "--filter=fuzz",
        "--budget=1s",
        "--jobs=1",
        "--config",
        &identity,
    ];
    let (status, report) = assay(&soak, &environment);
    assert_eq!(status, Ok(0), "{report}");
    assert!(passes(&report) >= 8, "{report}");
    environment.rustup = fake_rustup(&scratch, false);
    let error = assay(&soak, &environment).0.unwrap_err();
    assert!(
        error.starts_with("every seed is to be checked under Miri, and `nightly-"),
        "{error}"
    );
    environment.cache = scratch.path().join("another-cache");
    let offline = [
        "run",
        "fuzz",
        "--tier=full",
        "--offline",
        "--filter=seed-1/mir",
        "--filter=fuzz",
        "--config",
        &identity,
    ];
    let error = assay(&offline, &environment).0.unwrap_err();
    assert!(
        error.starts_with("Rustlantis is not built and `--offline` was given"),
        "{error}"
    );
    let error = assay(
        &["run", "fuzz", "--budget=soon", "--config", &identity],
        &environment,
    );
    assert_eq!(
        error.0.unwrap_err(),
        "`soon` is not a time budget; use a number followed by s, m, or h"
    );

    let seeds = ["run", "fuzz", "--offline", "--config", &identity];
    let manifest = environment.corpus.take().unwrap().join("manifest.json");
    let error = assay(&seeds, &environment).0.unwrap_err();
    assert!(error.contains("`--offline` was given"), "{error}");
    let partial = Scratch::new();
    environment.corpus = Some(partial.path().to_path_buf());
    assert!(assay(&seeds, &environment).0.is_err());
    std::fs::copy(manifest, partial.path().join("manifest.json")).unwrap();
    let error = assay(&seeds, &environment).0.unwrap_err();
    assert!(error.contains("has no expectations for `"), "{error}");
}

#[test]
fn the_command_line_fuzzes_replays_reduces_and_translates() {
    let server = pinned_server();
    let scratch = Scratch::new();
    let tools = Scratch::new();
    let environment = environment(&scratch, &server, true);
    let identity = common::config(&scratch, &reference(), "");
    let identity = identity.display().to_string();
    let wrong = common::config(&tools, &miscompiler(&tools), "");
    let wrong = wrong.display().to_string();
    let findings = environment.work.join("findings");

    let (status, text) = assay(
        &["fuzz", "run", "--seeds=1", "--config", &identity],
        &environment,
    );
    assert_eq!(status, Ok(0), "{text}");
    assert!(text.starts_with("downloading http://127.0.0.1:"), "{text}");
    assert!(text.contains("building Rustlantis\n| suite |"), "{text}");
    assert_eq!(passes(&text), 2);
    assert!(
        text.ends_with(&format!(
            "findings in {}: 0 saved, 0 kinds\n",
            findings.display()
        )),
        "{text}"
    );

    let found = [
        "fuzz",
        "run",
        "--seeds=2",
        "--seed=30",
        "--jobs=2",
        "--mode=run",
        "--config",
        &wrong,
    ];
    let (status, text) = assay(&found, &environment);
    assert_eq!(status, Ok(1), "{text}");
    assert!(text.contains("fail fuzz/seed-30/plain@opt3\n"), "{text}");
    assert!(text.contains("fail fuzz/seed-31/plain@opt3\n"), "{text}");
    assert!(
        text.ends_with("2 saved, 1 kinds\n  run Candidate: plain fail at opt3: seed-30, seed-31\n"),
        "{text}"
    );
    let broken = [
        "fuzz",
        "run",
        "--seeds=1",
        "--seed=2",
        "--miri",
        "--offline",
        "--config",
        &identity,
    ];
    let (status, text) = assay(&broken, &environment);
    assert_eq!(status, Ok(2), "{text}");
    assert!(
        text.contains("| fuzz | 0 | 0 | 0 | 0 | 0 | 0 | 1 |"),
        "{text}"
    );
    let none = ["fuzz", "run", "--budget=0s", "--config", &identity];
    let (status, text) = assay(&none, &environment);
    assert_eq!(status, Ok(0), "{text}");
    assert!(!text.contains("| fuzz |"), "{text}");

    let finding = findings.join("seed-30").display().to_string();
    let (status, text) = assay(
        &["fuzz", "replay", &finding, "--config", &wrong],
        &environment,
    );
    assert_eq!(status, Ok(1), "{text}");
    assert!(text.starts_with("fail fuzz/seed-30/plain@opt3\n"), "{text}");
    assert!(
        text.contains("| fuzz | 1 | 1 | 0 | 0 | 0 | 2 | 0 |"),
        "{text}"
    );
    let (status, text) = assay(
        &["fuzz", "replay", &finding, "--config", &identity],
        &environment,
    );
    assert_eq!(status, Ok(0), "{text}");

    let tiny = scratch.write("tiny/mir.rs", TINY).display().to_string();
    let (status, text) = assay(&["fuzz", "reduce", &tiny, "--config", &wrong], &environment);
    assert_eq!(status, Ok(0), "{text}");
    let reduced = scratch.path().join("tiny/reduced.rs");
    assert!(text.starts_with("reducing "), "{text}");
    assert!(
        text.ends_with(&format!(" bytes\n{}\n", reduced.display())),
        "{text}"
    );
    assert!(reduced.exists());

    let (status, text) = assay(&["fuzz", "translate", &tiny], &environment);
    assert_eq!(status, Ok(0));
    assert!(
        text.contains("fn fn0") && !text.contains("custom_mir"),
        "{text}"
    );

    let error = |arguments: &[&str]| assay(arguments, &environment).0.unwrap_err();
    let opaque = scratch.write("opaque.rs", "fn main() { not a program }");
    let opaque = opaque.display().to_string();
    assert!(error(&["fuzz", "translate", &opaque]).starts_with(&format!("`{opaque}`: ")));
    assert!(error(&["fuzz", "translate", "/nonexistent.rs"]).starts_with("cannot read `"));
    assert_eq!(
        error(&["fuzz", "--config", &identity]),
        "usage: assay fuzz run|replay <FINDING>|reduce <FINDING>|translate <FILE>"
    );
    assert_eq!(
        error(&["fuzz", "run", "--mode=melt", "--config", &identity]),
        "`melt` is not a fuzzing mode; use run, crash, verdict, or metamorphic"
    );
    assert!(
        error(&["fuzz", "run", "--budget=soon", "--config", &identity]).contains("time budget")
    );
    assert!(
        error(&["fuzz", "run", "--seeds=few", "--config", &identity]).contains("needs a number")
    );
    assert!(error(&["fuzz", "run", "--seed=x", "--config", &identity]).contains("needs a number"));
    assert!(error(&["fuzz", "run", "--jobs=x", "--config", &identity]).contains("needs a number"));
    assert!(error(&["fuzz", "run", "--bad"]).contains("unknown option"));
    assert!(error(&["fuzz", "run", "--config", "/nonexistent.toml"]).starts_with("cannot read `"));
    assert!(
        error(&["fuzz", "replay", "/nonexistent", "--config", &identity])
            .starts_with("cannot read `")
    );
    assert!(
        error(&["fuzz", "reduce", "/nonexistent", "--config", &identity])
            .starts_with("cannot read `")
    );
    let mut bare = environment.clone();
    bare.rustup = fake_rustup(&scratch, false);
    let error = assay(&["fuzz", "run", "--miri", "--config", &identity], &bare)
        .0
        .unwrap_err();
    assert!(
        error.starts_with("every seed is to be checked under Miri"),
        "{error}"
    );
    bare.cache = scratch.path().join("another-cache");
    let offline = ["fuzz", "run", "--offline", "--config", &identity];
    assert!(
        assay(&offline, &bare)
            .0
            .unwrap_err()
            .starts_with("Rustlantis is not built")
    );
    bare.rustup = PathBuf::from("/nonexistent/rustup");
    let error = assay(&["fuzz", "run", "--config", &identity], &bare)
        .0
        .unwrap_err();
    assert!(error.starts_with("the reference toolchain"), "{error}");
}
