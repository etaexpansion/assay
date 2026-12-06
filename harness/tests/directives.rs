use assay::directives::{self, Mode, Props, Target, flags_allowed, parse, split_flags};
use proptest::prelude::*;

fn mac() -> Target {
    Target {
        triple: "aarch64-apple-darwin".to_string(),
    }
}

fn linux() -> Target {
    Target {
        triple: "x86_64-unknown-linux-gnu".to_string(),
    }
}

fn props(source: &str) -> Props {
    parse(source, None, &mac())
}

#[test]
fn a_file_with_no_mode_must_fail_type_checking() {
    let props = props("fn main() {}\n");
    assert_eq!(props.mode, Mode::CheckFail);
    assert!(props.applicable);
    assert!(props.unsupported.is_empty());
}

#[test]
fn every_mode_is_read() {
    let modes = [
        ("check-fail", Mode::CheckFail, false, true, true),
        ("build-fail", Mode::BuildFail, false, false, true),
        ("check-pass", Mode::CheckPass, false, true, false),
        ("build-pass", Mode::BuildPass, false, false, false),
        ("run-pass", Mode::RunPass, true, false, false),
        ("run-fail", Mode::RunFail, true, false, false),
        ("run-crash", Mode::RunCrash, true, false, false),
    ];
    for (name, mode, runs, checks_only, rejects) in modes {
        let props = props(&format!("  //@ {name}\n"));
        assert_eq!(props.mode, mode);
        assert_eq!(mode.runs(), runs);
        assert_eq!(mode.checks_only(), checks_only);
        assert_eq!(mode.rejects(), rejects);
    }
}

#[test]
fn values_are_read_with_or_without_a_space() {
    let props = props(concat!(
        "//@ edition:2021\n",
        "//@ compile-flags: -O --cfg 'feature=\"a b\"'\n",
        "//@compile-flags: -Copt-level=2\n",
        "//@ run-flags: one  two\n",
        "//@ exec-env: A=1\n",
        "//@ rustc-env: B = 2\n",
        "//@ aux-build: helper.rs\n",
        "//@ aux-crate: name=file.rs\n",
        "//@ proc-macro: derive.rs\n",
        "//@ failure-status: 3\n",
        "//@ no-prefer-dynamic\n",
        "//@ no-auto-check-cfg\n",
        "//@ needs-unwind\n",
        "//@ needs-crate-type: dylib, cdylib\n",
        "//@ revisions: a b\n",
    ));
    assert_eq!(props.edition.as_deref(), Some("2021"));
    assert_eq!(
        props.compile_flags,
        ["-O", "--cfg", "feature=\"a b\"", "-Copt-level=2"]
    );
    assert_eq!(props.run_flags, ["one", "two"]);
    assert_eq!(props.exec_env, [("A".to_string(), "1".to_string())]);
    assert_eq!(props.rustc_env, [("B".to_string(), "2".to_string())]);
    assert_eq!(props.aux_builds, ["helper.rs"]);
    assert_eq!(
        props.aux_crates,
        [("name".to_string(), "file.rs".to_string())]
    );
    assert_eq!(props.proc_macros, ["derive.rs"]);
    assert_eq!(props.failure_status, Some(3));
    assert!(props.no_prefer_dynamic && props.no_auto_check_cfg && props.needs_unwind);
    assert_eq!(props.crate_types, ["dylib", "cdylib"]);
    assert_eq!(props.revisions, ["a", "b"]);
    assert!(props.unsupported.is_empty());
    assert!(props.pins("opt-level"));
    assert!(!props.pins("panic"));
}

#[test]
fn an_edition_range_means_its_lower_bound() {
    assert_eq!(
        props("//@ edition: 2018..2024\n").edition.as_deref(),
        Some("2018")
    );
    assert_eq!(
        props("//@ edition: 2021..\n").edition.as_deref(),
        Some("2021")
    );
}

#[test]
fn directives_about_messages_are_ignored() {
    let props = props(concat!(
        "//@ run-rustfix\n//@ error-pattern: something\n//@ normalize-stderr: \"a\" -> \"b\"\n",
        "//@ dont-require-annotations: NOTE\n//@ check-run-results\n//@ reference: items.fn\n",
        "//@ ignore-pass\n//@ min-llvm-version: 20\n",
    ));
    assert!(props.unsupported.is_empty());
    assert!(props.applicable);
}

#[test]
fn directives_assay_does_not_honor_are_listed() {
    let props = props(concat!(
        "//@ known-bug: #1\n//@ incremental\n//@ failure-status: many\n//@ exec-env: NOVALUE\n",
        "//@ aux-crate: priv:name=file.rs\n//@ compile-flags: -Zunstable\n//@ aux-crate: novalue\n",
    ));
    assert_eq!(
        props.unsupported,
        [
            "known-bug",
            "incremental",
            "failure-status",
            "exec-env",
            "aux-crate",
            "aux-crate",
            "compile-flags"
        ]
    );
}

#[test]
fn conditions_follow_the_target() {
    let applicable = |directive: &str, target: &Target| {
        parse(&format!("//@ {directive}\n"), None, target).applicable
    };
    for (directive, on_mac, on_linux) in [
        ("only-macos", true, false),
        ("only-apple", true, false),
        ("only-linux", false, true),
        ("only-elf", false, true),
        ("only-aarch64", true, false),
        ("only-x86_64", false, true),
        ("only-64bit", true, true),
        ("only-unix", true, true),
        ("only-windows", false, false),
        ("only-x86_64-unknown-linux-gnu", false, true),
        ("only-gnu", false, true),
        ("ignore-macos", false, true),
        ("ignore-windows", true, true),
        ("ignore-wasm32 no threads", true, true),
        ("ignore-test: broken", false, false),
        ("ignore-cross-compile", true, true),
        ("ignore-backends: gcc", true, true),
        ("ignore-nightly", true, true),
        ("only-nightly", false, false),
        ("only-stable", true, true),
        ("needs-threads", true, true),
        ("needs-subprocess", true, true),
        ("needs-target-has-atomic: 64", true, true),
        ("needs-sanitizer-address", false, false),
        ("needs-llvm-components: arm", false, false),
    ] {
        assert_eq!(
            applicable(directive, &mac()),
            on_mac,
            "{directive} on macOS"
        );
        assert_eq!(
            applicable(directive, &linux()),
            on_linux,
            "{directive} on Linux"
        );
    }
    assert!(Target::host().triple.contains('-'));
}

#[test]
fn revisions_select_their_own_directives() {
    let source = concat!(
        "//@ revisions: one two\n//@[one] run-pass\n//@[two] compile-flags: --cfg x\n",
        "//@ [one,two] edition: 2021\n//@[broken edition: 2015\n",
        "fn main() {\n    wrong(); //[two]~ ERROR\n    other(); //[one]~ ERROR\n}\n",
    );
    let shared = parse(source, None, &mac());
    assert_eq!(shared.revisions, ["one", "two"]);
    assert_eq!(shared.mode, Mode::CheckFail);
    assert_eq!(shared.edition, None);
    assert!(shared.error_lines.is_empty());
    let one = parse(source, Some("one"), &mac());
    assert_eq!(one.mode, Mode::RunPass);
    assert_eq!(one.edition.as_deref(), Some("2021"));
    assert!(one.compile_flags.is_empty());
    assert_eq!(one.error_lines, [8]);
    let two = parse(source, Some("two"), &mac());
    assert_eq!(two.mode, Mode::CheckFail);
    assert_eq!(two.compile_flags, ["--cfg", "x"]);
    assert_eq!(two.error_lines, [7]);
}

#[test]
fn annotations_name_the_lines_that_carry_errors() {
    let props = props(concat!(
        "fn main() {\n",
        "    one(); //~ ERROR here\n",
        "    two();\n",
        "    //~^ ERROR above\n",
        "    //~| ERROR same line as the last\n",
        "    //~| NOTE a note\n",
        "    //~v ERROR below\n",
        "    three();\n",
        "    four(); //~ WARN not an error\n",
        "    //~? ERROR somewhere\n",
        "    //~^^^^^ ERROR far above\n",
        "    five(); // a comment //~ ERROR after another comment\n",
        "    //~| ERROR again\n",
        "    // [not a revision] and //[x]~ ERROR for another revision\n",
        "    //~^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^ ERROR above the top\n",
        "}\n",
    ));
    assert_eq!(props.error_lines, [2, 3, 8, 6, 12]);
}

#[test]
fn a_list_of_targets_is_matched_against_the_triple() {
    let applicable = |directive: &str, target: &Target| {
        parse(&format!("//@{directive}\n"), None, target).applicable
    };
    for (directive, on_mac, on_linux) in [
        ("ignore-target: windows", true, true),
        ("ignore-target: apple windows", false, true),
        ("only-target: linux", false, true),
        ("only-target: darwin linux", true, true),
        ("only-target: x86_64-unknown-linux", false, true),
    ] {
        assert_eq!(applicable(directive, &mac()), on_mac, "{directive}");
        assert_eq!(applicable(directive, &linux()), on_linux, "{directive}");
    }
}

#[test]
fn features_are_listed() {
    let source = "#![feature(never_type)]\n  #![feature(\n    let_chains,\n    try_blocks,\n)]\n// #![feature(commented)]\nfn main() {} #![feature(trailing)]\n#![feature(unclosed";
    assert_eq!(
        directives::features(source),
        ["never_type", "let_chains", "try_blocks", "unclosed"]
    );
    assert!(directives::features("fn main() {}\n").is_empty());
    let gated = "#![cfg_attr(full, feature(adt_const_params, generic_const_exprs))]\n\
                 #![cfg_attr(feature = \"extra\", allow(unused))]\n\
                 #![cfg_attr(any(a, b), my_feature(no), feature(yes))]\n\
                 #![allow(feature(not_a_gate))]\n\
                 #![doc = \"[link] to feature(text)\"]\n\
                 #![feature(last)]\n";
    assert_eq!(
        directives::features(gated),
        ["adt_const_params", "generic_const_exprs", "yes", "last"]
    );
}

#[test]
fn features_are_noticed() {
    assert!(Props::uses_features(
        "  #![feature(never_type)]\nfn main() {}\n"
    ));
    assert!(!Props::uses_features(
        "// #![feature(never_type)]\nfn main() {}\n"
    ));
}

#[test]
fn flags_are_checked_against_the_allowed_list() {
    let allowed = |text: &str| flags_allowed(&split_flags(text));
    for flags in [
        "",
        "-O -g --test",
        "--edition 2021 --edition=2018",
        "--cfg x --check-cfg cfg(x)",
        "-A unused -Wunused -D warnings -Fwarnings --cap-lints allow --force-warn=dead_code",
        "-C opt-level=3 -Cpanic=abort -C debug-assertions -Coverflow-checks=yes -Cprefer-dynamic",
        "--crate-type lib --crate-name=x",
    ] {
        assert!(allowed(flags), "{flags}");
    }
    for flags in [
        "-Zthreads=1",
        "--target x86_64-unknown-linux-gnu",
        "-C linker=cc",
        "-Clink-arg=-s",
        "-C",
        "--cfg",
        "--error-format=json",
        "-A",
        "--emit=asm",
        "-l dylib=c",
    ] {
        assert!(!allowed(flags), "{flags}");
    }
}

#[test]
fn single_quotes_group_words() {
    assert_eq!(split_flags("a 'b c'  d''e '' "), ["a", "b c", "de", ""]);
    assert!(split_flags("   ").is_empty());
}

fn word() -> impl Strategy<Value = String> {
    "[a-zA-Z0-9=\"_,() -]{0,12}"
}

proptest! {
    #[test]
    fn quoted_words_survive_splitting(words in proptest::collection::vec(word(), 0..6)) {
        let line: Vec<String> = words.iter().map(|word| format!("'{word}'")).collect();
        prop_assert_eq!(split_flags(&line.join(" ")), words);
    }

    #[test]
    fn parsing_accepts_any_text(
        source in "(//@|//~|//\\[|\\]|~|\\^|v|\\||\\?|ERROR|[a-z:= \\n-]){0,40}",
        revision in proptest::option::of("[a-z]{1,3}"),
    ) {
        let props = parse(&source, revision.as_deref(), &directives::Target::host());
        let lines = source.lines().count();
        prop_assert!(props.error_lines.iter().all(|line| *line <= 2 * lines.max(1) + 40));
    }

    #[test]
    fn listed_features_are_found(names in proptest::collection::vec("[a-z_]{1,10}", 1..5), split in any::<bool>()) {
        let source = if split {
            names.iter().map(|name| format!("#![feature({name})]\n")).collect::<String>()
        } else {
            format!("#![feature({})]\nfn main() {{}}\n", names.join(", "))
        };
        prop_assert_eq!(directives::features(&source), names);
        prop_assert!(Props::uses_features(&source));
    }

    #[test]
    fn allowed_lint_flags_stay_allowed(
        lints in proptest::collection::vec(("-[AWDF]", "[a-z_]{1,10}", any::<bool>()), 0..8),
    ) {
        let flags: Vec<String> = lints
            .into_iter()
            .flat_map(|(flag, lint, attached)| {
                if attached { vec![format!("{flag}{lint}")] } else { vec![flag, lint] }
            })
            .collect();
        prop_assert!(flags_allowed(&flags));
    }

    #[test]
    fn a_condition_and_its_opposite_disagree(name in "[a-z0-9_]{1,12}") {
        let only = parse(&format!("//@ only-{name}\n"), None, &mac()).applicable;
        let ignore = parse(&format!("//@ ignore-{name}\n"), None, &mac()).applicable;
        prop_assert_ne!(only, ignore);
    }
}
