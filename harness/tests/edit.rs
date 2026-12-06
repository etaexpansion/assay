mod common;

use assay::compiler::{Compiler, Observation};
use assay::corpus::record;
use assay::directives::Target;
use assay::fuzz::edit::{self, Change, Edit, Rewrite};
use assay::fuzz::mutate;
use assay::scratch::Scratch;
use proptest::prelude::*;

use common::reference;

const TYPED: &str = "struct Holder<'a> {
    field: &'a mut u8,
}

fn longest<'a>(mut left: &'a str, right: &str) -> &'a str {
    let total: u32 = 1;
    take(&left, total);
    let kept: Holder<'a>;
    let free: Holder<'_>;
    left
}
";

fn change(start: usize, end: usize, text: &str) -> Change {
    Change {
        start,
        end,
        text: text.to_string(),
    }
}

fn one(text: &str, start: usize, end: usize, replacement: &str) -> String {
    edit::apply(text, &[change(start, end, replacement)])
}

#[test]
fn changes_replace_stretches_of_text() {
    assert_eq!(edit::apply("abcdef", &[]), "abcdef");
    assert_eq!(one("abcdef", 2, 4, "XYZ"), "abXYZef");
    assert_eq!(one("abcdef", 3, 3, "-"), "abc-def");
    assert_eq!(one("abcdef", 0, 6, ""), "");
    let both = [change(4, 6, "!"), change(0, 1, "")];
    assert_eq!(edit::apply("abcdef", &both), "bcd!");
}

fn of(found: &[(Edit, Change)], kind: Edit, text: &str) -> Vec<String> {
    let of = found.iter().filter(|(edit, _)| *edit == kind);
    of.map(|(_, change)| edit::apply(text, std::slice::from_ref(change)))
        .collect()
}

#[test]
fn typed_edits_are_found_at_annotations_muts_lifetimes_and_borrows() {
    let found = edit::edits(TYPED, 7);
    let starts: Vec<usize> = found.iter().map(|(_, change)| change.start).collect();
    assert!(starts.is_sorted(), "{starts:?}");

    let muts = of(&found, Edit::Mut, TYPED);
    assert_eq!(muts.len(), 2);
    assert!(muts[0].contains("    field: &'a u8,\n"), "{}", muts[0]);
    assert!(
        muts[1].contains("fn longest<'a>(left: &'a str,"),
        "{}",
        muts[1]
    );

    let lifetimes = of(&found, Edit::Lifetime, TYPED);
    assert_eq!(lifetimes.len(), 4);
    assert!(lifetimes[0].contains("    field: &mut u8,\n"));
    assert!(lifetimes[1].contains("(mut left: &str, right: &str) -> &'a str"));
    assert!(lifetimes[2].contains("right: &str) -> &str {"));
    assert!(lifetimes[3].contains("    let kept: Holder<'_>;\n"));
    assert!(
        lifetimes
            .iter()
            .all(|text| text.contains("struct Holder<'a> {"))
    );
    assert!(
        lifetimes
            .iter()
            .all(|text| text.contains("fn longest<'a>("))
    );

    let borrows = of(&found, Edit::Borrow, TYPED);
    assert_eq!(borrows.len(), 2);
    assert!(borrows[0].contains("    take(left, total);\n"));
    assert!(borrows[1].contains("    take(&left, &total);\n"));

    let types: Vec<&Change> = found
        .iter()
        .filter(|(edit, _)| *edit == Edit::Type)
        .map(|(_, change)| change)
        .collect();
    let annotations: Vec<&str> = types
        .iter()
        .map(|change| &TYPED[change.start..change.end])
        .collect();
    assert_eq!(
        annotations,
        [
            "&'a mut u8",
            "&'a str",
            "&str",
            "&'a str",
            "u32",
            "Holder<'a>",
            "Holder<'_>"
        ]
    );
    let known = [
        "&'a mut u8",
        "&'a str",
        "&str",
        "u32",
        "Holder<'a>",
        "Holder<'_>",
        "u8",
        "i32",
        "u64",
        "f64",
        "bool",
        "char",
        "()",
    ];
    for change in &types {
        assert!(known.contains(&change.text.as_str()), "{change:?}");
        assert_ne!(change.text, TYPED[change.start..change.end]);
    }
    assert_eq!(edit::edits(TYPED, 7), found);
    let became = |pick: u64| {
        let found = edit::edits(TYPED, pick);
        let types = found.into_iter().filter(|(edit, _)| *edit == Edit::Type);
        types.map(|(_, change)| change.text).nth(4).unwrap()
    };
    let chosen: std::collections::BTreeSet<String> = (0..32).map(became).collect();
    assert!(chosen.len() > 4, "{chosen:?}");

    assert_eq!(edit::edits("fn main() {}\n", 0), []);
    assert_eq!(edit::edited("fn main() {}\n", 0), None);
    assert_eq!(edit::edited("", 3), None);
    let plain = "fn main() {\n    let mut count = 0;\n    count += 1;\n}\n";
    assert_eq!(
        edit::edited(plain, 5),
        Some((
            Edit::Mut,
            "fn main() {\n    let count = 0;\n    count += 1;\n}\n".to_string()
        ))
    );
}

const WRITTEN: &str = "const LIMIT: u32 = 1 + 2;
static NAMES: [u8; 2 + 1] = [0; 3];

fn double(input: u32) -> u32 {
    input * 2
}

fn main() {
    let total = double(20) + LIMIT;
    let mut count = -1;
    count = total;
    count += double(1);
    println!(\"{count}\");
    match count {
        3 => {}
        _ => {}
    }
    let fixed = [double(2); 2];
    let sized: Vec<[u8; 4 + 4]> = Vec::new();
    if count > 4 {
        return finish(count, 'c', true, 1.5);
    }
    const {
        check(8);
    }
    finish(count)
}
";

fn made(found: &[(Rewrite, Change)], kind: Rewrite) -> Vec<(&'static str, String)> {
    let of = found.iter().filter(|(rewrite, _)| *rewrite == kind);
    of.map(|(_, change)| (&WRITTEN[change.start..change.end], change.text.clone()))
        .collect()
}

#[test]
fn rewrites_are_found_at_values_and_statements_outside_constants() {
    let found = edit::rewrites(WRITTEN);
    let opaque = made(&found, Rewrite::Opaque);
    let places: Vec<&str> = opaque.iter().map(|(place, _)| *place).collect();
    assert_eq!(
        places,
        [
            "2",
            "double(20)",
            "double(20) + LIMIT",
            "20",
            "double(1)",
            "1",
            "2",
            "Vec::new()",
            "4",
            "finish(count, 'c', true, 1.5)",
            "'c'",
            "true",
            "1.5",
        ]
    );
    for (place, text) in &opaque {
        assert_eq!(text, &format!("::std::hint::black_box({place})"));
    }
    let guards = made(&found, Rewrite::Guard);
    assert_eq!(
        guards,
        [
            (
                "count = total;",
                "if ::std::hint::black_box(true) { count = total; }".to_string()
            ),
            (
                "count += double(1);",
                "if ::std::hint::black_box(true) { count += double(1); }".to_string()
            ),
            (
                "println!(\"{count}\");",
                "if ::std::hint::black_box(true) { println!(\"{count}\"); }".to_string()
            ),
        ]
    );
    let starts: Vec<usize> = found.iter().map(|(_, change)| change.start).collect();
    assert!(starts.is_sorted());

    assert_eq!(edit::rewrites("fn main() {}\n"), []);
    assert_eq!(edit::rewritten("fn main() {}\n", 9), None);
    assert_eq!(edit::rewritten("", 9), None);
    let single = "fn main() {\n    helper();\n}\n";
    assert_eq!(
        edit::rewritten(single, 3).unwrap(),
        "fn main() {\n    if ::std::hint::black_box(true) { helper(); }\n}\n"
    );
    for pick in 0..64 {
        let rewritten = edit::rewritten(WRITTEN, pick).unwrap();
        let count = rewritten.matches("::std::hint::black_box(").count() as u64;
        assert!(
            (1..=1 + pick % edit::REWRITES).contains(&count),
            "{rewritten}"
        );
        assert_eq!(edit::rewritten(WRITTEN, pick).unwrap(), rewritten);
        let undone = rewritten
            .replace("if ::std::hint::black_box(true) { ", "")
            .replace("; }\n", ";\n")
            .replace("::std::hint::black_box(", "(");
        let bare = |text: &str| text.replace(['(', ')', ' '], "");
        assert_eq!(bare(&undone), bare(WRITTEN), "{rewritten}");
    }
    let most = (0..64).map(|pick| {
        let rewritten = edit::rewritten(WRITTEN, pick).unwrap();
        rewritten.matches("black_box").count() as u64
    });
    assert_eq!(most.max(), Some(edit::REWRITES));
}

const HEAD: &str = "//@ run-pass
fn mix(left: u64, right: u64) -> u64 {
    left.wrapping_mul(31).wrapping_add(right)
}

fn pick(flag: bool, yes: u64, no: u64) -> u64 {
    if flag { yes } else { no }
}

fn main() {
    let mut total: u64 = 7;
";

const STEPS: [&str; 8] = [
    "    total = mix(total, 3);\n",
    "    total += pick(total > 20, 5, 11);\n",
    "    let scaled = mix(total, 2) + 4 * 3;\n    total = scaled;\n",
    "    println!(\"{total}\");\n",
    "    total ^= 1.5f64.to_bits() >> 60;\n",
    "    if total % 2 == 0 {\n        total = mix(9, total);\n    }\n",
    "    total -= pick('a' < 'b', 1, 2);\n",
    "    for round in 0..3 {\n        total = mix(total, round);\n    }\n",
];

const TAIL: &str = "    println!(\"{total}\");\n    std::process::exit((total % 7) as i32);\n}\n";

fn program(steps: &[usize]) -> String {
    let body: String = steps.iter().map(|step| STEPS[*step]).collect();
    format!("{HEAD}{body}{TAIL}")
}

fn observed(compiler: &Compiler, name: &str, text: &str) -> Observation {
    let scratch = Scratch::new();
    let test = mutate::load(scratch.path(), name, text, &Target::host()).unwrap();
    let configuration = test.configurations()[0];
    let observed = compiler.observe(&test, configuration, Scratch::new().path());
    observed.observation
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(12))]

    #[test]
    fn a_rewritten_program_does_what_the_program_did(
        steps in prop::collection::vec(0usize..8, 1..6),
        pick in any::<u64>(),
    ) {
        let text = program(&steps);
        let rewritten = edit::rewritten(&text, pick).unwrap();
        prop_assert_ne!(&rewritten, &text);
        let compiler = record::reference(&reference());
        let before = observed(&compiler, "before", &text);
        prop_assert!(matches!(before, Observation::Verdict(_)), "{before:?}");
        prop_assert_eq!(observed(&compiler, "after", &rewritten), before, "{}", rewritten);
    }
}

proptest! {
    #[test]
    fn changes_are_made_wherever_they_are_and_in_any_order(
        text in "[a-z]{0,40}",
        cuts in prop::collection::btree_set(0usize..41, 0..8),
        fill in "[A-Z]{0,3}",
        reversed in any::<bool>(),
    ) {
        let cuts: Vec<usize> = cuts.into_iter().filter(|cut| *cut <= text.len()).collect();
        let mut changes: Vec<Change> = cuts
            .chunks_exact(2)
            .map(|pair| change(pair[0], pair[1], &fill))
            .collect();
        let mut expected = String::new();
        let mut at = 0;
        for change in &changes {
            expected += &text[at..change.start];
            expected += &fill;
            at = change.end;
        }
        expected += &text[at..];
        if reversed {
            changes.reverse();
        }
        prop_assert_eq!(edit::apply(&text, &changes), expected);
    }

    #[test]
    fn a_typed_edit_changes_one_place_of_a_program(
        steps in prop::collection::vec(0usize..8, 0..6),
        pick in any::<u64>(),
    ) {
        let text = program(&steps);
        let found = edit::edits(&text, pick);
        for (kind, change) in &found {
            let edited = edit::apply(&text, std::slice::from_ref(change));
            prop_assert_ne!(&edited, &text);
            prop_assert_eq!(&edited[..change.start], &text[..change.start]);
            prop_assert!(edited.ends_with(&text[change.end..]));
            let removed = &text[change.start..change.end];
            match kind {
                Edit::Mut => prop_assert_eq!(removed, "mut "),
                Edit::Lifetime => prop_assert!(removed.starts_with('\'')),
                Edit::Borrow => prop_assert!(removed.starts_with('&') || change.text.starts_with('&')),
                Edit::Type => prop_assert_ne!(removed, &change.text),
            }
        }
        let (kind, edited) = edit::edited(&text, pick).unwrap();
        let of = found.iter().filter(|(edit, _)| *edit == kind);
        let mut possible = of.map(|(_, change)| edit::apply(&text, std::slice::from_ref(change)));
        prop_assert!(possible.any(|text| text == edited));
        prop_assert_eq!(edit::edited(&text, pick), Some((kind, edited)));
    }
}
