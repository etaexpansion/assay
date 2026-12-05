mod common;

use proptest::prelude::*;
use unmir::{Options, VariantCheck, translate};

fn agrees(source: &str) -> String {
    let plain = translate(source, &Options::default()).unwrap();
    let checked = translate(
        source,
        &Options {
            variant_check: VariantCheck::Panic,
        },
    )
    .unwrap();
    let reference = common::compile_and_run(source, false, true);
    assert_eq!(common::compile_and_run(source, true, true), reference);
    assert_eq!(common::compile_and_run(&plain, false, false), reference);
    assert_eq!(common::compile_and_run(&plain, true, false), reference);
    assert_eq!(common::compile_and_run(&checked, true, false), reference);
    reference
}

#[test]
fn handwritten_program_prints_the_same_in_both_forms() {
    let output = agrees(include_str!("fixtures/handwritten.rs"));
    assert_eq!(
        output,
        "178\n-27\n89\n[12, 77, 3]\n(72, (3300, 0.5))\n[0, 7, 165, 162]\n[12, 1, 3]\n6.25\n'z'\n262160\n-128\n2728724226\n"
    );
}

#[test]
fn smallest_generated_seed_prints_the_same_in_both_forms() {
    assert_eq!(
        agrees(include_str!("fixtures/seed231.rs")),
        "hash: 7387424860142476132\n"
    );
}

#[test]
fn generated_seed_with_switches_prints_the_same_in_both_forms() {
    assert!(agrees(include_str!("fixtures/seed300.rs")).starts_with("hash: "));
}

#[test]
fn generated_seed_with_enums_and_calls_prints_the_same_in_both_forms() {
    assert!(agrees(include_str!("fixtures/seed318.rs")).starts_with("hash: "));
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: common::cases("UNMIR_SEMANTIC_CASES", 16),
        max_shrink_iters: 24,
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    #[test]
    fn generated_programs_behave_as_the_interpreter_predicts(
        (program, expected) in common::defined_program(),
        optimize in any::<bool>(),
    ) {
        let source = program.source();
        let plain = translate(&source, &Options::default()).unwrap();
        prop_assert_eq!(common::compile_and_run(&plain, optimize, false), expected.clone());
        prop_assert_eq!(common::compile_and_run(&source, optimize, true), expected);
    }
}
