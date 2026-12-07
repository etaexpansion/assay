mod common;

use std::path::{Path, PathBuf};
use std::time::Duration;

use assay::compiler::Compiler;
use assay::corpus::record;
use assay::corpus::{self, Entry, Expectation, Kind, Manifest};
use assay::directives::{self, Target};
use assay::fuzz::mutate::{self, Interest, Mutant, Pool};
use assay::fuzz::{self, Examined, Finding, Fresh, Label, Mode, Session, edit};
use assay::outcome::{Outcome, Record, Verdict};
use assay::scratch::Scratch;
use assay::select::{self, Tier};
use assay::suite::{self, Test};
use proptest::prelude::*;
use treereduce::Check;

use common::{fake_rustup, reference, saboteur};

const FIRST: &str =
    "// boom one\nfn boom() -> u32 {\n    1\n}\n\nfn main() {\n    assert_eq!(boom(), 1);\n}\n";

const SECOND: &str = "// boom two\nfn boom() -> u64 {\n    2\n}\n\nfn helper() {}\n\nfn main() {\n    helper();\n    assert_eq!(boom(), 2);\n}\n";

const THIRD: &str = "// boom three\nstruct Boom(u8);\n\nfn boom(input: Boom) -> u8 {\n    input.0\n}\n\nfn main() {\n    assert_eq!(boom(Boom(3)), 3);\n}\n";

const PLAIN: &str = "fn main() {}\n";

const RUNS: &str = "//@ run-pass\nfn double(input: u32) -> u32 {\n    input * 2\n}\n\nfn main() {\n    let total = double(20) + 2;\n    println!(\"{total}\");\n    assert_eq!(total, 42);\n}\n";

const LATE: &str = "//@ run-pass\nfn late(other: u8) -> u8 {\n    let value: u8;\n    value = other;\n    value\n}\n\nfn main() {\n    let _kept = late as fn(u8) -> u8;\n}\n";

const REJECTED: &str = "fn main() {\n    let odd: u32 = \"text\";\n}\n";

fn sources(programs: &[(&str, &str)]) -> Vec<(String, String)> {
    let owned = |(name, text): &(&str, &str)| (name.to_string(), text.to_string());
    programs.iter().map(owned).collect()
}

fn booms() -> Pool {
    Pool::new(&sources(&[
        ("first", FIRST),
        ("second", SECOND),
        ("third", THIRD),
    ]))
    .unwrap()
}

fn session(scratch: &Scratch, candidate: Compiler) -> Session {
    Session {
        reference: record::reference(&reference()),
        candidate,
        miri: None,
        check_all: false,
        findings: scratch.path().join("findings"),
        rustlantis: String::new(),
    }
}

fn identity() -> Compiler {
    Compiler::new(reference())
}

fn wrapper(scratch: &Scratch, name: &str, rule: &str) -> Compiler {
    let body = format!(
        "for argument; do\ncase \"$argument\" in *.rs) source=$argument;; esac\ndone\n{rule}\nexec {:?} \"$@\"",
        reference().display().to_string()
    );
    saboteur(scratch, name, &body)
}

fn dies(scratch: &Scratch) -> Compiler {
    wrapper(
        scratch,
        "dies",
        "if grep -q boom \"$source\"; then exit 101; fi",
    )
}

fn lenient(scratch: &Scratch) -> Compiler {
    wrapper(
        scratch,
        "lenient",
        "if grep -q odd \"$source\"; then exit 0; fi",
    )
}

fn once(scratch: &Scratch) -> Compiler {
    wrapper(
        scratch,
        "once",
        "if [ ! -e \"$0.done\" ]; then touch \"$0.done\"; exit 101; fi",
    )
}

fn opaque(scratch: &Scratch) -> Compiler {
    wrapper(
        scratch,
        "opaque",
        "if grep -q black_box \"$source\"; then exit 1; fi",
    )
}

fn outcome(examined: &Examined) -> (String, Outcome, Option<Label>) {
    assert_eq!(examined.records.len(), 1);
    let record = &examined.records[0];
    (record.key(), record.outcome, examined.label)
}

#[test]
fn modes_have_names_and_keep_their_programs_in_files() {
    assert_eq!(
        Mode::ALL.map(Mode::name),
        ["run", "crash", "verdict", "metamorphic"]
    );
    assert_eq!(
        Mode::ALL.map(Mode::file),
        ["mir.rs", "program.rs", "program.rs", "program.rs"]
    );
    assert_eq!(mutate::PROGRAM, "program.rs");
    assert_eq!(mutate::REWRITTEN, "rewritten.rs");
    assert_eq!(
        Mode::parse("melt").unwrap_err(),
        "`melt` is not a fuzzing mode; use run, crash, verdict, or metamorphic"
    );
    assert_eq!(
        serde_json::to_string(&Mode::Verdict).unwrap(),
        "\"verdict\""
    );
}

#[test]
fn a_pool_needs_a_program_with_a_piece_it_has_two_kinds_of() {
    assert!(Pool::new(&[]).is_none());
    assert!(Pool::new(&sources(&[("alone", PLAIN)])).is_none());
    assert!(Pool::new(&sources(&[("one", PLAIN), ("same", PLAIN)])).is_none());
    let alone = Pool::new(&sources(&[("alone", FIRST)])).unwrap();
    assert_eq!(alone.bases(), ["alone"]);
    assert!(Pool::new(&sources(&[("empty", ""), ("blank", " ")])).is_none());
    let mixed = Pool::new(&sources(&[
        ("second", SECOND),
        ("empty", ""),
        ("first", FIRST),
    ]));
    assert_eq!(mixed.unwrap().bases(), ["first", "second"]);
    let debugged = format!("{:?}", booms());
    assert!(debugged.starts_with("Pool {"), "{debugged}");
}

#[test]
fn a_program_past_the_largest_size_is_spliced_no_further() {
    let padding = "// padding\n".repeat(mutate::LARGEST / 8);
    let large = format!("{padding}{FIRST}");
    let larger = format!("{padding}{SECOND}");
    let pool = Pool::new(&sources(&[("large", &large), ("larger", &larger)])).unwrap();
    for mode in [Mode::Crash, Mode::Verdict, Mode::Metamorphic] {
        let mut splicing = pool.splicing(mode, 3);
        for index in 0..4 {
            let mutant = splicing.mutant();
            let base = [&large, &larger][usize::from(mutant.base == "larger")];
            let edited = mode == Mode::Verdict && index % 2 == 1;
            assert_eq!(&mutant.text != base, edited, "{mode:?} {index}");
        }
    }
}

#[test]
fn every_other_verdict_mutant_is_a_typed_edit_and_a_metamorphic_one_is_the_program() {
    let pool = booms();
    let text = |name: &str| {
        [FIRST, SECOND, THIRD][pool.bases().iter().position(|base| base == name).unwrap()]
    };
    let mut splicing = pool.splicing(Mode::Verdict, 5);
    let mut spliced = 0;
    for index in 0..12u64 {
        let mutant = splicing.mutant();
        let pick = select::stable_hash(5, &index.to_string());
        let (_, edited) = edit::edited(text(&mutant.base), pick >> 8).unwrap();
        if index % 2 == 1 {
            assert_eq!(mutant.text, edited, "{index}");
        }
        spliced += u32::from(mutant.text != edited);
    }
    assert!((1..=6).contains(&spliced), "{spliced}");
    let mut splicing = pool.splicing(Mode::Metamorphic, 5);
    for _ in 0..6 {
        let mutant = splicing.mutant();
        assert_eq!(mutant.text, text(&mutant.base));
    }
    let bare = Pool::new(&sources(&[("bare", "fn main() {}\nfn other() {}\n")])).unwrap();
    let mut splicing = bare.splicing(Mode::Verdict, 5);
    for _ in 0..4 {
        let mutant = splicing.mutant();
        assert!(mutant.text.contains("fn "), "{}", mutant.text);
    }
}

fn loaded(directory: &Path, name: &str, text: &str) -> Vec<Test> {
    let path = directory.join(format!("{name}.rs"));
    assay::scratch::write(&path, text);
    suite::load_file(directory, &path, "oracle", &Target::host())
}

#[test]
fn the_pool_is_drawn_from_single_files_the_candidate_can_compile() {
    let scratch = Scratch::new();
    let root = scratch.path();
    let large = format!("{}{FIRST}", "// padding\n".repeat(mutate::LARGEST / 8));
    let mut tests = Vec::new();
    tests.extend(loaded(root, "first", FIRST));
    tests.extend(loaded(root, "second", SECOND));
    tests.extend(loaded(
        root,
        "helped",
        &format!("//@ aux-build: helper.rs\n{THIRD}"),
    ));
    tests.extend(loaded(
        root,
        "named",
        &format!("//@ aux-crate: helper=helper.rs\n{THIRD}"),
    ));
    tests.extend(loaded(
        root,
        "derived",
        &format!("//@ proc-macro: helper.rs\n{THIRD}"),
    ));
    tests.extend(loaded(root, "large", &large));
    tests.extend(loaded(
        root,
        "unstable",
        &format!("#![feature(never_type)]\n{THIRD}"),
    ));
    tests.extend(loaded(
        root,
        "twice",
        &format!("//@ revisions: one two\n{THIRD}"),
    ));
    assert_eq!(tests.len(), 9);
    let candidate = identity();
    tests.extend(loaded(root, "runs", RUNS));
    tests.extend(loaded(
        root,
        "spawns",
        "//@ run-pass\nfn main() {\n    std::thread::spawn(|| println!(\"late\")).join().unwrap();\n}\n",
    ));
    tests.extend(loaded(
        root,
        "threaded",
        "//@ check-pass\n//@ needs-threads\nfn main() {\n    let _ = 1;\n}\n",
    ));
    let pool = mutate::pool(&tests, &candidate, 0, Mode::Verdict).unwrap();
    assert_eq!(
        pool.bases(),
        [
            "oracle/first",
            "oracle/runs",
            "oracle/second",
            "oracle/twice#one"
        ]
    );
    let run = mutate::pool(&tests, &candidate, 0, Mode::Metamorphic).unwrap();
    assert_eq!(run.bases(), ["oracle/runs"]);
    let mut nightly = identity();
    nightly.capabilities.nightly_features = true;
    let pool = mutate::pool(&tests, &nightly, 0, Mode::Crash).unwrap();
    assert_eq!(pool.bases().len(), 7);
    assert!(pool.bases().contains(&"oracle/spawns".to_string()));
    assert!(pool.bases().contains(&"oracle/threaded".to_string()));
    assert!(mutate::pool(&loaded(root, "plain", PLAIN), &candidate, 0, Mode::Crash).is_none());

    let mut many = Vec::new();
    for index in 0..mutate::POOL + 8 {
        let text = format!("fn main() {{\n    let _ = {index};\n}}\n");
        many.extend(loaded(root, &format!("many/n{index}"), &text));
    }
    let chosen = |seed| {
        mutate::pool(&many, &candidate, seed, Mode::Verdict)
            .unwrap()
            .bases()
            .to_vec()
    };
    assert_eq!(chosen(1).len(), mutate::POOL);
    assert_eq!(chosen(1), chosen(1));
    assert_ne!(chosen(1), chosen(2));
}

#[test]
fn a_mutant_is_a_test_that_is_compiled_and_never_run() {
    let scratch = Scratch::new();
    let target = Target::host();
    let load = |name: &str, text: &str| mutate::test(scratch.path(), name, text, &target);
    let checked = load("checked", FIRST).unwrap();
    assert_eq!(checked.id, "fuzz/checked");
    assert_eq!(checked.suite, "fuzz");
    assert_eq!(checked.props.mode, directives::Mode::CheckPass);
    assert_eq!(checked.path, scratch.path().join("checked.rs"));
    let annotated = format!(
        "//@ run-pass\n//@ aux-build: helper.rs\n//@ aux-crate: other=other.rs\n//@ proc-macro: derive.rs\n//@ revisions: one two\n{REJECTED}//~^ ERROR mismatched\n"
    );
    let built = load("built", &annotated).unwrap();
    assert_eq!(built.id, "fuzz/built");
    assert_eq!(built.props.mode, directives::Mode::BuildPass);
    assert!(built.props.error_lines.is_empty());
    assert!(built.props.aux_builds.is_empty());
    assert!(built.props.aux_crates.is_empty());
    assert!(built.props.proc_macros.is_empty());
    assert!(load("support", "//@ ignore-auxiliary\nfn main() {}\n").is_none());
    let kept = mutate::load(scratch.path(), "kept", &annotated, &target).unwrap();
    assert_eq!(kept.id, "fuzz/kept");
    assert_eq!(kept.props.mode, directives::Mode::RunPass);
    assert!(kept.props.error_lines.is_empty() && kept.props.aux_builds.is_empty());
    assert!(kept.props.aux_crates.is_empty() && kept.props.proc_macros.is_empty());
}

#[test]
fn metamorphic_mode_holds_the_candidate_to_what_it_did_before_the_rewrite() {
    let scratch = Scratch::new();
    let same = session(&scratch, identity());
    assert_eq!(mutate::rewritten("steady", PLAIN), None);
    let rewrite = mutate::rewritten("steady", RUNS).unwrap();
    assert!(rewrite.contains("::std::hint::black_box("), "{rewrite}");
    assert_eq!(mutate::rewritten("steady", RUNS).unwrap(), rewrite);
    let examined = mutate::examine(&same, Mode::Metamorphic, "steady", RUNS);
    let (key, found, label) = outcome(&examined);
    assert!(key.starts_with("fuzz/steady@opt"), "{key}");
    assert_eq!((found, label), (Outcome::Pass, None));
    assert!(examined.records[0].command.contains("rewritten.rs"));
    let configurations: std::collections::BTreeSet<String> = (0..24)
        .map(|index| {
            let name = format!("steady-{index}");
            let examined = mutate::examine(&same, Mode::Metamorphic, &name, RUNS);
            assert_eq!(examined.records[0].outcome, Outcome::Pass);
            examined.records[0].configuration.clone()
        })
        .collect();
    assert!(configurations.len() > 1, "{configurations:?}");

    let blind = session(&scratch, opaque(&scratch));
    let examined = mutate::examine(&blind, Mode::Metamorphic, "steady", RUNS);
    let (key, found, label) = outcome(&examined);
    assert!(key.starts_with("fuzz/steady@opt"), "{key}");
    assert_eq!((found, label), (Outcome::Fail, Some(Label::Candidate)));
    assert_eq!(
        examined.records[0].detail,
        "expected: ran, exit status 0, stdout \"42\\n\"\n   found: rejected"
    );

    let unsteady = wrapper(
        &scratch,
        "unsteady",
        "if grep -q black_box \"$source\" && [ ! -e \"$0.done\" ]; then touch \"$0.done\"; exit 1; fi",
    );
    let unsteady = session(&scratch, unsteady);
    let examined = mutate::examine(&unsteady, Mode::Metamorphic, "steady", RUNS);
    assert_eq!(examined.records[0].outcome, Outcome::Flaky);
    assert_eq!(examined.label, None);

    let skipped = |session: &Session, name: &str, text: &str| {
        let examined = mutate::examine(session, Mode::Metamorphic, name, text);
        assert_eq!(
            outcome(&examined),
            (format!("fuzz/{name}@all"), Outcome::Skip, None)
        );
        examined.records[0].detail.clone()
    };
    assert_eq!(skipped(&same, "plain", PLAIN), "it has nothing to rewrite");
    assert_eq!(
        skipped(&same, "support", &format!("//@ ignore-auxiliary\n{RUNS}")),
        "it is marked as support code, so it is not a test"
    );
    let unstable = format!("#![feature(never_type)]\n{RUNS}");
    let detail = skipped(&same, "unstable", &unstable);
    assert!(detail.contains("nightly-features"), "{detail}");
    let dying = session(&scratch, dies(&scratch));
    let boom = format!("{RUNS}// boom\n");
    let detail = skipped(&dying, "boom", &boom);
    assert!(
        detail.starts_with("the candidate reached no verdict on it as it was: Crash("),
        "{detail}"
    );

    assert_eq!(
        mutate::rewritten("late", LATE).unwrap(),
        LATE.replace(
            "value = other;",
            "if ::std::hint::black_box(true) { value = other; }"
        )
    );
    let detail = skipped(&same, "late", LATE);
    assert!(
        detail
            .starts_with("the rewrite changes what the reference makes of it, from Verdict(Ran {")
            && detail.ends_with(" to Verdict(Rejected)"),
        "{detail}"
    );
    let mut lost = session(&scratch, opaque(&scratch));
    lost.reference = dies(&scratch);
    let detail = skipped(&lost, "boom", &boom);
    assert!(
        detail.starts_with("the rewrite changes what the reference makes of it, from Crash("),
        "{detail}"
    );
}

#[test]
fn a_metamorphic_finding_keeps_its_rewrite_and_is_replayed_and_reduced() {
    let scratch = Scratch::new();
    let blind = session(&scratch, opaque(&scratch));
    let same = session(&scratch, identity());
    let pool = Pool::new(&sources(&[("runs", RUNS)])).unwrap();
    let records = mutate::fresh(
        &blind,
        &pool,
        Mode::Metamorphic,
        &fresh(3, Duration::MAX),
        &mut |_| {},
    );
    assert_eq!(records.len(), 3);
    assert!(records.iter().all(|record| record.outcome == Outcome::Fail));
    let saved = fuzz::saved(&blind.findings);
    assert_eq!(saved.len(), 3);
    let finding = &saved[0];
    assert_eq!(finding.mode, Mode::Metamorphic);
    assert_eq!(finding.base.as_deref(), Some("runs"));
    assert!(
        finding
            .signature()
            .starts_with("metamorphic Candidate: fail at opt"),
        "{}",
        finding.signature()
    );
    let home = blind.findings.join(&finding.name);
    assert_eq!(fuzz::mode(&home), Some(Mode::Metamorphic));
    assert_eq!(
        std::fs::read_to_string(home.join("program.rs")).unwrap(),
        RUNS
    );
    assert_eq!(
        std::fs::read_to_string(home.join("rewritten.rs")).unwrap(),
        mutate::rewritten(&finding.name, RUNS).unwrap()
    );
    let mutant = Mutant {
        name: "spliced".to_string(),
        base: "runs".to_string(),
        text: RUNS.to_string(),
    };
    let labelled = Examined {
        records: records.clone(),
        label: Some(Label::Candidate),
    };
    let spliced = mutate::save(&blind, Mode::Verdict, &mutant, &labelled).unwrap();
    assert!(!spliced.join("rewritten.rs").exists());

    let replayed = mutate::replay(&blind, Mode::Metamorphic, &home).unwrap();
    assert_eq!(replayed[0].key(), saved[0].records[0].key());
    assert_eq!(replayed[0].outcome, Outcome::Fail);
    let replayed = mutate::replay(&same, Mode::Metamorphic, &home).unwrap();
    assert_eq!(replayed[0].outcome, Outcome::Pass);

    let reduced = mutate::reduce(&blind, Mode::Metamorphic, &home, &mut |_| {}).unwrap();
    assert_eq!(reduced, home.join("reduced.rs"));
    let text = std::fs::read_to_string(&reduced).unwrap();
    assert!(
        text.len() < RUNS.len() && text.contains("fn main()"),
        "{text}"
    );
    let again = mutate::examine(&blind, Mode::Metamorphic, &finding.name, &text);
    assert_eq!(again.records[0].outcome, Outcome::Fail);
    assert_eq!(again.label, Some(Label::Candidate));
}

#[test]
fn verdict_mode_holds_the_candidate_to_the_reference_s_verdict() {
    let scratch = Scratch::new();
    let same = session(&scratch, identity());
    for (name, text) in [("valid", FIRST), ("invalid", REJECTED)] {
        let examined = mutate::examine(&same, Mode::Verdict, name, text);
        let key = format!("fuzz/{name}@opt0");
        assert_eq!(outcome(&examined), (key, Outcome::Pass, None));
    }
    let built = format!("//@ build-pass\n{FIRST}");
    let examined = mutate::examine(&same, Mode::Verdict, "built", &built);
    assert_eq!(examined.records[0].outcome, Outcome::Pass);

    let loose = session(&scratch, lenient(&scratch));
    let examined = mutate::examine(&loose, Mode::Verdict, "odd", REJECTED);
    assert_eq!(
        outcome(&examined),
        (
            "fuzz/odd@opt0".to_string(),
            Outcome::Fail,
            Some(Label::Candidate)
        )
    );
    assert_eq!(
        examined.records[0].detail,
        "expected: rejected\n   found: accepted"
    );
    let dying = session(&scratch, dies(&scratch));
    let examined = mutate::examine(&dying, Mode::Verdict, "boom", FIRST);
    assert_eq!(
        outcome(&examined),
        (
            "fuzz/boom@opt0".to_string(),
            Outcome::Crash,
            Some(Label::Candidate)
        )
    );

    let mut broken = session(&scratch, identity());
    broken.reference = dies(&scratch);
    let examined = mutate::examine(&broken, Mode::Verdict, "boom", FIRST);
    assert_eq!(
        outcome(&examined),
        ("fuzz/boom@all".to_string(), Outcome::Skip, None)
    );
    let detail = &examined.records[0].detail;
    assert!(
        detail.starts_with("the reference reached no verdict on it: Crash("),
        "{detail}"
    );

    let support = mutate::examine(&same, Mode::Verdict, "support", "//@ ignore-auxiliary\n");
    assert_eq!(support.records[0].outcome, Outcome::Skip);
    assert_eq!(
        support.records[0].detail,
        "it is marked as support code, so it is not a test"
    );
    let unstable = format!("#![feature(never_type)]\n{FIRST}");
    let unstable = mutate::examine(&same, Mode::Verdict, "unstable", &unstable);
    assert_eq!(unstable.records[0].outcome, Outcome::Skip);
    assert_eq!(unstable.label, None);
    let detail = &unstable.records[0].detail;
    assert!(detail.contains("nightly-features"), "{detail}");
}

#[test]
fn crash_mode_asks_only_that_the_candidate_reaches_a_verdict() {
    let scratch = Scratch::new();
    let same = session(&scratch, identity());
    for (name, text) in [("valid", FIRST), ("invalid", REJECTED)] {
        let examined = mutate::examine(&same, Mode::Crash, name, text);
        let key = format!("fuzz/{name}@opt0");
        assert_eq!(outcome(&examined), (key, Outcome::Pass, None));
        let record = &examined.records[0];
        assert!(record.command.contains(&format!("{name}.rs")));
        assert!(record.detail.is_empty() && record.suite == "fuzz");
    }
    let loose = session(&scratch, lenient(&scratch));
    let examined = mutate::examine(&loose, Mode::Crash, "odd", REJECTED);
    assert_eq!(examined.records[0].outcome, Outcome::Pass);

    let dying = session(&scratch, dies(&scratch));
    let examined = mutate::examine(&dying, Mode::Crash, "boom", FIRST);
    assert_eq!(
        outcome(&examined),
        (
            "fuzz/boom@opt0".to_string(),
            Outcome::Crash,
            Some(Label::Candidate)
        )
    );
    let quiet = mutate::examine(&dying, Mode::Crash, "quiet", REJECTED);
    assert_eq!(quiet.records[0].outcome, Outcome::Pass);

    let unsteady = session(&scratch, once(&scratch));
    let examined = mutate::examine(&unsteady, Mode::Crash, "once", FIRST);
    assert_eq!(
        outcome(&examined),
        ("fuzz/once@opt0".to_string(), Outcome::Flaky, None)
    );
    let detail = &examined.records[0].detail;
    assert!(
        detail.starts_with("the candidate reached no verdict the first time: Crash("),
        "{detail}"
    );

    let mut both = session(&scratch, dies(&scratch));
    both.reference = dies(&scratch);
    let examined = mutate::examine(&both, Mode::Crash, "boom", FIRST);
    assert_eq!(
        outcome(&examined),
        ("fuzz/boom@all".to_string(), Outcome::Skip, None)
    );
}

fn fresh(seeds: u64, budget: Duration) -> Fresh {
    Fresh {
        first: 11,
        seeds,
        budget,
        workers: 2,
    }
}

#[test]
fn fresh_mutants_are_examined_and_the_failures_saved() {
    let scratch = Scratch::new();
    let pool = booms();
    let same = session(&scratch, identity());
    let mut seen = Vec::new();
    let mut each = |record: &Record| seen.push(record.key());
    let records = mutate::fresh(
        &same,
        &pool,
        Mode::Crash,
        &fresh(5, Duration::MAX),
        &mut each,
    );
    assert_eq!(records.len(), 5);
    seen.sort();
    let mut keys: Vec<String> = records.iter().map(Record::key).collect();
    keys.sort();
    assert_eq!(seen, keys);
    assert!(keys[0].starts_with("fuzz/mutant-11-0@"), "{keys:?}");
    assert!(records.iter().all(|record| record.outcome == Outcome::Pass));
    assert!(fuzz::saved(&same.findings).is_empty());
    let none = mutate::fresh(
        &same,
        &pool,
        Mode::Crash,
        &fresh(5, Duration::ZERO),
        &mut |_| {},
    );
    assert!(none.is_empty());
    let timed = fresh(u64::MAX, Duration::from_millis(1));
    let some = mutate::fresh(&same, &pool, Mode::Verdict, &timed, &mut |_| {});
    assert_eq!(some.len(), 32);

    let dying = session(&scratch, dies(&scratch));
    let many = fresh(40, Duration::MAX);
    let records = mutate::fresh(&dying, &pool, Mode::Verdict, &many, &mut |_| {});
    assert_eq!(records.len(), 40);
    let crashed = |record: &&Record| record.outcome == Outcome::Crash;
    let crashes = records.iter().filter(crashed).count();
    assert!(crashes >= 20, "{crashes}");
    let saved = fuzz::saved(&dying.findings);
    assert_eq!(saved.len(), crashes);
    let finding = &saved[0];
    assert_eq!(finding.mode, Mode::Verdict);
    assert_eq!(finding.label, Label::Candidate);
    assert_eq!(finding.rustlantis, None);
    assert!(pool.bases().contains(finding.base.as_ref().unwrap()));
    assert_eq!(finding.signature(), "verdict Candidate: crash at opt0");
    let home = dying.findings.join(&finding.name);
    assert_eq!(fuzz::mode(&home), Some(Mode::Verdict));
    let program = std::fs::read_to_string(home.join("program.rs")).unwrap();
    assert!(program.contains("boom"));
    let text = std::fs::read_to_string(home.join("finding.json")).unwrap();
    assert!(!text.contains("rustlantis") && text.contains("\"mode\": \"verdict\""));
    let summary = fuzz::summary(&saved);
    let first = format!("{crashes} saved, 1 kinds\n  verdict Candidate: crash at opt0: mutant-11-");
    assert!(summary.starts_with(&first), "{summary}");

    assert_eq!(fuzz::mode(&scratch.path().join("nowhere")), None);
    scratch.write("stray/finding.json", "not json");
    assert_eq!(fuzz::mode(&scratch.path().join("stray")), None);
    let unlabelled = Examined {
        records: records.clone(),
        label: None,
    };
    let mutant = Mutant {
        name: "kept".to_string(),
        base: "first".to_string(),
        text: FIRST.to_string(),
    };
    assert_eq!(
        mutate::save(&dying, Mode::Crash, &mutant, &unlabelled),
        None
    );
    let labelled = Examined {
        records,
        label: Some(Label::Candidate),
    };
    let home = mutate::save(&dying, Mode::Crash, &mutant, &labelled).unwrap();
    assert_eq!(home, dying.findings.join("kept"));
    let text = std::fs::read_to_string(home.join("finding.json")).unwrap();
    let finding: Finding = serde_json::from_str(&text).unwrap();
    assert_eq!(finding.mode, Mode::Crash);
    assert_eq!(finding.base.as_deref(), Some("first"));
}

#[test]
fn a_saved_mutant_is_replayed_and_reduced() {
    let scratch = Scratch::new();
    let dying = session(&scratch, dies(&scratch));
    let same = session(&scratch, identity());
    let home = scratch.path().join("findings/mutant-4-2");
    scratch.write("findings/mutant-4-2/program.rs", THIRD);
    let (file, name, text) = mutate::program(&home).unwrap();
    assert_eq!(file, home.join("program.rs"));
    assert_eq!((name.as_str(), text.as_str()), ("mutant-4-2", THIRD));
    let loose = scratch.write("loose.rs", THIRD);
    assert_eq!(mutate::program(&loose).unwrap().1, "loose");
    let error = mutate::program(&scratch.path().join("nowhere")).unwrap_err();
    assert!(error.starts_with("cannot read `"), "{error}");

    let replayed = mutate::replay(&dying, Mode::Crash, &home).unwrap();
    assert_eq!(replayed.len(), 1);
    assert_eq!(replayed[0].key(), "fuzz/mutant-4-2@opt0");
    assert_eq!(replayed[0].outcome, Outcome::Crash);
    let replayed = mutate::replay(&same, Mode::Verdict, &loose).unwrap();
    assert_eq!(replayed[0].key(), "fuzz/loose@opt0");
    assert_eq!(replayed[0].outcome, Outcome::Pass);
    assert!(mutate::replay(&same, Mode::Crash, &scratch.path().join("nowhere")).is_err());

    let interest = Interest {
        session: dying.clone(),
        mode: Mode::Crash,
        name: "mutant-4-2".to_string(),
        wanted: ("fuzz/mutant-4-2@opt0".to_string(), Outcome::Crash),
    };
    assert!(interest.holds(THIRD) && !interest.holds(REJECTED));
    assert!(interest.interesting(b"fn boom() {}").unwrap());
    assert!(!interest.start(b"fn main() {}").unwrap());
    assert!(interest.wait(true).unwrap() && !interest.wait(false).unwrap());
    assert_eq!(interest.try_wait(&mut true).unwrap(), Some(true));
    interest.cancel(true).unwrap();
    assert!(format!("{:?}", interest.clone()).starts_with("Interest {"));

    let mut said = String::new();
    let mut progress = |line: &str| said.push_str(line);
    let reduced = mutate::reduce(&dying, Mode::Crash, &home, &mut progress).unwrap();
    assert_eq!(reduced, home.join("reduced.rs"));
    let text = std::fs::read_to_string(&reduced).unwrap();
    assert!(
        text.contains("boom") && text.len() < THIRD.len() / 2,
        "{text}"
    );
    assert!(interest.holds(&text));
    let first = format!(
        "reducing {} bytes that give fuzz/mutant-4-2@opt0\n",
        THIRD.len()
    );
    assert_eq!(said, format!("{first}{} bytes\n", text.len()));

    let error = mutate::reduce(&same, Mode::Verdict, &home, &mut |_| {}).unwrap_err();
    assert_eq!(
        error,
        format!(
            "the candidate does not fail `{}`, so there is nothing to reduce",
            home.join("program.rs").display()
        )
    );
    let nowhere = scratch.path().join("nowhere");
    assert!(mutate::reduce(&same, Mode::Verdict, &nowhere, &mut |_| {}).is_err());
}

fn written(scratch: &Scratch, programs: &[(&str, &str)]) -> PathBuf {
    let mut tests = Vec::new();
    let mut expectations = Vec::new();
    for (name, text) in programs {
        scratch.write(&format!("corpus/tests/ui/{name}.rs"), text);
        let id = format!("oracle/ui/{name}");
        tests.push(Entry {
            id: id.clone(),
            path: format!("ui/{name}.rs"),
            kind: Kind::Reject,
            tags: Vec::new(),
            tier: Tier::Quick,
        });
        expectations.push(Expectation {
            test: id,
            configuration: "opt0".to_string(),
            verdict: Verdict::Rejected,
            seconds: 0.0,
        });
    }
    let manifest = Manifest {
        tag: "corpus-test-1".to_string(),
        release: "none".to_string(),
        upstream: "none".to_string(),
        assay: "none".to_string(),
        tests,
        seeds: Vec::new(),
        packages: Vec::new(),
        scripts: Vec::new(),
        support: None,
    };
    scratch.write(
        "corpus/manifest.json",
        serde_json::to_string(&manifest).unwrap(),
    );
    let expected = format!(
        "corpus/expected/{}/expectations.jsonl",
        Target::host().triple
    );
    scratch.write(&expected, corpus::to_lines(&expectations));
    scratch.path().join("corpus")
}

fn assay(
    arguments: &[&str],
    environment: &assay::run::Environment,
) -> (Result<u8, String>, String) {
    let mut output = Vec::new();
    let status = assay::cli::run(&common::words(arguments), environment, &mut output);
    (status, String::from_utf8(output).unwrap())
}

#[test]
fn the_command_line_splices_replays_and_reduces() {
    let scratch = Scratch::new();
    let tools = Scratch::new();
    let root = written(
        &scratch,
        &[
            ("first", FIRST),
            ("second", SECOND),
            ("third", THIRD),
            ("runs", RUNS),
        ],
    );
    let mut environment = assay::run::Environment {
        cache: scratch.path().join("cache"),
        work: scratch.path().join("work"),
        corpus: Some(root),
        corpus_url: "http://127.0.0.1:9".to_string(),
        rustup: fake_rustup(&scratch, false),
        ..Default::default()
    };
    let same = common::config(&scratch, &reference(), "");
    let same = same.display().to_string();
    let dying = common::config(&tools, &dies(&tools).path, "");
    let dying = dying.display().to_string();
    let findings = environment.work.join("findings");

    let verdict = [
        "fuzz",
        "run",
        "--mode=verdict",
        "--seeds=3",
        "--seed=9",
        "--jobs=2",
        "--config",
        &same,
    ];
    let (status, text) = assay(&verdict, &environment);
    assert_eq!(status, Ok(0), "{text}");
    assert!(
        text.starts_with("| suite |") && text.contains("| fuzz | 3 | 0 | 0 | 0 | 0 | 0 | 0 |"),
        "{text}"
    );
    assert!(
        text.ends_with(&format!(
            "findings in {}: 0 saved, 0 kinds\n",
            findings.display()
        )),
        "{text}"
    );

    let crash = [
        "fuzz",
        "run",
        "--mode=crash",
        "--seeds=24",
        "--seed=9",
        "--offline",
        "--config",
        &dying,
    ];
    let (status, text) = assay(&crash, &environment);
    assert_eq!(status, Ok(1), "{text}");
    assert!(text.contains("crash fuzz/mutant-9-"), "{text}");
    assert!(
        text.contains(" kinds\n  crash Candidate: crash at opt0: mutant-9-"),
        "{text}"
    );
    let saved = fuzz::saved(&findings);
    let finding = findings.join(&saved[0].name).display().to_string();
    let (status, text) = assay(
        &["fuzz", "replay", &finding, "--config", &dying],
        &environment,
    );
    assert_eq!(status, Ok(1), "{text}");
    assert!(text.starts_with("crash fuzz/mutant-9-"), "{text}");
    let (status, text) = assay(
        &["fuzz", "replay", &finding, "--config", &same],
        &environment,
    );
    assert_eq!(status, Ok(0), "{text}");
    assert!(text.contains("| fuzz | 1 | 0 |"), "{text}");

    let metamorphic = [
        "fuzz",
        "run",
        "--mode=metamorphic",
        "--seeds=2",
        "--seed=9",
        "--config",
        &same,
    ];
    let (status, text) = assay(&metamorphic, &environment);
    assert_eq!(status, Ok(0), "{text}");
    assert!(
        text.contains("| fuzz | 2 | 0 | 0 | 0 | 0 | 0 | 0 |"),
        "{text}"
    );

    let loose = scratch.write("loose/program.rs", THIRD);
    let loose = loose.display().to_string();
    let by_file = ["fuzz", "replay", &loose, "--mode=crash", "--config", &dying];
    let (status, text) = assay(&by_file, &environment);
    assert_eq!(status, Ok(1), "{text}");
    assert!(text.starts_with("crash fuzz/loose@opt0"), "{text}");

    let reduce = ["fuzz", "reduce", &finding, "--config", &dying];
    let (status, text) = assay(&reduce, &environment);
    assert_eq!(status, Ok(0), "{text}");
    let reduced = findings.join(&saved[0].name).join("reduced.rs");
    assert!(text.starts_with("reducing "), "{text}");
    assert!(
        text.ends_with(&format!(" bytes\n{}\n", reduced.display())),
        "{text}"
    );
    assert!(std::fs::read_to_string(&reduced).unwrap().contains("boom"));
    let by_file = [
        "fuzz",
        "reduce",
        &loose,
        "--mode=verdict",
        "--config",
        &dying,
    ];
    let (status, text) = assay(&by_file, &environment);
    assert_eq!(status, Ok(0), "{text}");
    assert!(scratch.path().join("loose/reduced.rs").exists());

    let error = |arguments: &[&str], environment: &assay::run::Environment| {
        assay(arguments, environment).0.unwrap_err()
    };
    assert_eq!(
        error(
            &["fuzz", "run", "--mode=melt", "--config", &same],
            &environment
        ),
        "`melt` is not a fuzzing mode; use run, crash, verdict, or metamorphic"
    );
    assert!(
        error(
            &["fuzz", "reduce", &finding, "--jobs=x", "--config", &dying],
            &environment
        )
        .contains("needs a number")
    );
    assert!(
        error(
            &[
                "fuzz",
                "replay",
                "/nonexistent",
                "--mode=crash",
                "--config",
                &same
            ],
            &environment
        )
        .starts_with("cannot read `")
    );
    assert!(
        error(
            &[
                "fuzz",
                "reduce",
                "/nonexistent",
                "--mode=crash",
                "--config",
                &same
            ],
            &environment
        )
        .starts_with("cannot read `")
    );

    let lone = Scratch::new();
    environment.corpus = Some(written(&lone, &[("first", PLAIN)]));
    assert_eq!(
        error(&crash, &environment),
        "the corpus has too few tests to splice"
    );
    let partial = Scratch::new();
    environment.corpus = Some(partial.path().to_path_buf());
    assert!(assay(&crash, &environment).0.is_err());
    std::fs::copy(
        lone.path().join("corpus/manifest.json"),
        partial.path().join("manifest.json"),
    )
    .unwrap();
    let said = error(&crash, &environment);
    assert!(said.contains("has no expectations for `"), "{said}");
    environment.corpus = None;
    let said = error(&crash, &environment);
    assert!(said.contains("`--offline` was given"), "{said}");
}

const PIECES: [&str; 8] = [
    "fn one() -> u8 {\n    1\n}\n",
    "fn two(input: u16) -> u16 {\n    input + 2\n}\n",
    "struct Three {\n    field: u32,\n}\n",
    "// a remark\n",
    "const FOUR: u64 = 4;\n",
    "fn five() {\n    let text = \"five\";\n    println!(\"{text}\");\n}\n",
    "enum Six {\n    Left,\n    Right(i8),\n}\n",
    "fn main() {}\n",
];

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]

    #[test]
    fn every_mode_is_read_back_from_its_name(index in 0usize..4, other in "[a-z]{0,11}") {
        let mode = Mode::ALL[index];
        prop_assert_eq!(Mode::parse(mode.name()), Ok(mode));
        let known = Mode::ALL.iter().any(|mode| mode.name() == other);
        prop_assert_eq!(Mode::parse(&other).is_ok(), known);
    }

    #[test]
    fn mutants_are_numbered_in_order_and_start_as_programs_of_the_pool(
        programs in prop::collection::vec(prop::collection::vec(0usize..8, 1..5), 2..5),
        seed in any::<u64>(),
        crash in 0usize..3,
    ) {
        let texts: Vec<(String, String)> = programs
            .iter()
            .enumerate()
            .map(|(index, pieces)| {
                let text: String = pieces.iter().map(|piece| PIECES[*piece]).collect();
                (format!("program-{index}"), text)
            })
            .collect();
        let mode = [Mode::Verdict, Mode::Crash, Mode::Metamorphic][crash];
        let target = Target::host();
        let scratch = Scratch::new();
        if let Some(pool) = Pool::new(&texts) {
            let mut splicing = pool.splicing(mode, seed);
            for index in 0..6 {
                let mutant = splicing.mutant();
                prop_assert_eq!(&mutant.name, &format!("mutant-{seed}-{index}"));
                prop_assert!(pool.bases().contains(&mutant.base));
                let test = mutate::test(scratch.path(), &mutant.name, &mutant.text, &target);
                let test = test.unwrap();
                prop_assert_eq!(test.props.mode, directives::Mode::CheckPass);
                prop_assert_eq!(suite::text(&test.path), mutant.text);
            }
        }
    }
}
