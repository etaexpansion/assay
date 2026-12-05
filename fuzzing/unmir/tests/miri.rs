mod common;

use proptest::prelude::*;
use unmir::{Options, translate};

fn defined(source: &str) -> String {
    let plain = translate(source, &Options::default()).unwrap();
    let reference = common::run_under_miri(source);
    assert_eq!(common::run_under_miri(&plain), reference);
    reference
}

#[test]
#[ignore = "needs the nightly toolchain with Miri that setup.sh installs"]
fn handwritten_program_has_no_undefined_behavior() {
    assert_eq!(
        defined(include_str!("fixtures/handwritten.rs")),
        "178\n-27\n89\n[12, 77, 3]\n(72, (3300, 0.5))\n[0, 7, 165, 162]\n[12, 1, 3]\n6.25\n'z'\n262160\n-128\n2728724226\n"
    );
}

#[test]
#[ignore = "needs the nightly toolchain with Miri that setup.sh installs"]
fn generated_seeds_have_no_undefined_behavior() {
    assert_eq!(
        defined(include_str!("fixtures/seed231.rs")),
        "hash: 7387424860142476132\n"
    );
    assert_eq!(
        defined(include_str!("fixtures/seed300.rs")),
        "hash: 17844901133842572608\n"
    );
    assert_eq!(
        defined(include_str!("fixtures/seed318.rs")),
        "hash: 12656261063622766668\n"
    );
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: common::cases("UNMIR_MIRI_CASES", 16),
        max_shrink_iters: 24,
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    #[test]
    #[ignore = "needs the nightly toolchain with Miri that setup.sh installs"]
    fn generated_programs_have_no_undefined_behavior(
        (program, expected) in common::defined_program(),
    ) {
        let source = program.source();
        let plain = translate(&source, &Options::default()).unwrap();
        prop_assert_eq!(common::run_under_miri(&plain), expected.clone());
        prop_assert_eq!(common::run_under_miri(&source), expected);
    }
}
