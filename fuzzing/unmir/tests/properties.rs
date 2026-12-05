mod common;

use common::Ty;
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::{Index, select};
use unmir::{Options, VariantCheck, translate};

const FRAGMENTS: [&str; 40] = [
    "_1",
    "_2",
    "_3",
    "_9",
    "RET",
    "=",
    ";",
    "+",
    "-",
    "*",
    "<<",
    "!",
    "&",
    "&mut",
    "(",
    ")",
    "{",
    "}",
    "[",
    "]",
    ",",
    ".0",
    ".fld0",
    "as",
    "u8",
    "1_i32",
    "7",
    "Move",
    "Checked",
    "Field::<i32>",
    "Variant",
    "place!",
    "core::ptr::addr_of!",
    "Goto",
    "Return()",
    "bb1",
    "match",
    "=>",
    "_",
    "Call",
];

const PANICKING: Options = Options {
    variant_check: VariantCheck::Panic,
};

fn wrap(locals: &str, blocks: &str) -> String {
    format!(
        "pub struct Adt0 {{ fld0: i32 }}\n\
         pub enum Adt1 {{ Variant0 {{ fld0: i32 }}, Variant1 {{ fld0: i32 }} }}\n\
         #[custom_mir(dialect = \"runtime\", phase = \"initial\")]\n\
         fn fn0(mut _1: i32, mut _2: *const i32, mut _3: Adt1, mut _4: (i32, bool), \
         mut _5: [i32; 2], mut _6: Adt0, mut _7: &'static mut i32) -> i32 {{\n\
         mir! {{\ntype RET = i32;\n{locals}\n{blocks}\n}}\n}}\n"
    )
}

fn expression() -> impl Strategy<Value = String> {
    let leaf = select(vec![
        "_1", "_2", "_3", "_4", "_5", "_6", "_7", "_9", "RET", "1_i32", "(-2_i32)", "3", "true",
        "1.5_f32", "f32::NAN", "bb1",
    ])
    .prop_map(str::to_string);
    leaf.prop_recursive(4, 24, 3, |inner| {
        let operator = select(vec![
            "+", "-", "*", "/", "%", "^", "&", "|", "<<", ">>", "==", "<", "&&",
        ]);
        let intrinsic = select(vec![
            "transmute",
            "bswap",
            "fmaf64",
            "arith_offset",
            "ctpop",
        ]);
        prop_oneof![
            inner.clone().prop_map(|a| format!("(*{a})")),
            inner.clone().prop_map(|a| format!("{a}.0")),
            inner.clone().prop_map(|a| format!("{a}.fld0")),
            (inner.clone(), inner.clone()).prop_map(|(a, b)| format!("{a}[{b}]")),
            inner.clone().prop_map(|a| format!("Move({a})")),
            (inner.clone(), operator.clone(), inner.clone())
                .prop_map(|(a, op, b)| format!("Checked({a} {op} {b})")),
            (inner.clone(), operator, inner.clone()).prop_map(|(a, op, b)| format!("{a} {op} {b}")),
            inner.clone().prop_map(|a| format!("-{a}")),
            inner.clone().prop_map(|a| format!("!{a}")),
            inner.clone().prop_map(|a| format!("{a} as u8")),
            inner.clone().prop_map(|a| format!("&{a}")),
            inner.clone().prop_map(|a| format!("&mut {a}")),
            inner
                .clone()
                .prop_map(|a| format!("core::ptr::addr_of!({a})")),
            inner
                .clone()
                .prop_map(|a| format!("core::ptr::addr_of_mut!({a})")),
            inner.clone().prop_map(|a| format!("place!({a})")),
            (inner.clone(), 0u8..3, 0u8..2).prop_map(|(a, variant, field)| format!(
                "Field::<i32>(Variant({a}, {variant}), {field})"
            )),
            (inner.clone(), inner.clone()).prop_map(|(a, b)| format!("[{a}, {b}]")),
            (inner.clone(), inner.clone()).prop_map(|(a, b)| format!("({a}, {b})")),
            inner.clone().prop_map(|a| format!("Adt0 {{ fld0: {a} }}")),
            inner
                .clone()
                .prop_map(|a| format!("Adt1::Variant1 {{ fld0: {a} }}")),
            (intrinsic, vec(inner.clone(), 0..4)).prop_map(|(name, arguments)| format!(
                "core::intrinsics::{name}({})",
                arguments.join(", ")
            )),
            vec(inner, 0..3).prop_map(|arguments| format!("fn1({})", arguments.join(", "))),
        ]
    })
}

fn terminator() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("Return()".to_string()),
        Just("Unreachable()".to_string()),
        Just("Goto(bb1)".to_string()),
        expression().prop_map(|a| format!("Goto({a})")),
        (expression(), expression())
            .prop_map(|(a, b)| format!("match {a} {{ 0 => bb1, {b} => bb1, _ => bb1 }}")),
        (expression(), expression())
            .prop_map(|(a, b)| format!("Call({a} = {b}, ReturnTo(bb1), UnwindUnreachable())")),
        expression(),
    ]
}

fn unsigned(ty: Ty) -> String {
    match ty {
        Ty::Isize | Ty::Usize => "usize".to_string(),
        other => format!("u{}", other.bits()),
    }
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: common::cases("UNMIR_PROPERTY_CASES", 256),
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    #[test]
    fn arbitrary_text_never_panics(text in ".*") {
        let _ = translate(&text, &Options::default());
    }

    #[test]
    fn arbitrary_fragments_never_panic(fragments in vec(select(FRAGMENTS.to_vec()), 0..30)) {
        let source = wrap("", &format!("{{ {} }}", fragments.join(" ")));
        if let Ok(output) = translate(&source, &Options::default()) {
            prop_assert!(syn::parse_file(&output).is_ok());
        }
    }

    #[test]
    fn arbitrary_bodies_translate_to_rust_or_fail_cleanly(
        statements in vec((expression(), expression()), 0..4),
        last in terminator(),
        check in any::<bool>(),
    ) {
        let statements: String = statements
            .iter()
            .map(|(place, value)| format!("{place} = {value};\n"))
            .collect();
        let source = wrap(
            "let _8: ();",
            &format!("{{\n{statements}{last}\n}}\nbb1 = {{\nReturn()\n}}"),
        );
        let options = if check { PANICKING } else { Options::default() };
        if let Ok(output) = translate(&source, &options) {
            prop_assert!(syn::parse_file(&output).is_ok(), "{}", output);
            prop_assert_eq!(translate(&output, &options).unwrap(), output);
        }
    }

    #[test]
    fn generated_programs_translate_to_plain_rust(program in common::program()) {
        let source = program.source();
        let output = translate(&source, &Options::default()).unwrap();
        prop_assert!(syn::parse_file(&output).is_ok());
        prop_assert!(!output.contains("mir!"));
        prop_assert!(!output.contains("custom_mir"));
        prop_assert!(!output.contains("intrinsics"));
        prop_assert!(!output.contains("feature"));
        prop_assert_eq!(output.matches("let mut __bb: usize = 0;").count(), program.functions.len());
        prop_assert_eq!(
            output.matches("core::hint::unreachable_unchecked()").count(),
            program.functions.len()
        );
        prop_assert_eq!(translate(&source, &Options::default()).unwrap(), output.clone());
        prop_assert!(syn::parse_file(&translate(&source, &PANICKING).unwrap()).is_ok());
        prop_assert_eq!(translate(&output, &Options::default()).unwrap(), output);
    }

    #[test]
    fn every_block_becomes_one_arm(program in common::program()) {
        let output = translate(&program.source(), &Options::default()).unwrap();
        for (index, function) in program.functions.iter().enumerate() {
            let start = output.find(&format!("pub fn fn{index}(")).unwrap();
            let end = output[start..]
                .find("_ => core::hint::unreachable_unchecked()")
                .unwrap();
            let body = &output[start..start + end];
            let blocks = function.blocks.len() + function.integers.len() + function.booleans.len() + 1;
            let arm = |block: usize| format!("\n                {block} => {{");
            for block in 0..blocks {
                prop_assert!(body.contains(&arm(block)));
            }
            prop_assert!(!body.contains(&arm(blocks)));
        }
    }

    #[test]
    fn damaged_programs_never_panic(
        program in common::program(),
        start in any::<Index>(),
        length in 0usize..16,
        inserted in select(FRAGMENTS.to_vec()),
    ) {
        let source: Vec<char> = program.source().chars().collect();
        let begin = start.index(source.len());
        let end = (begin + length).min(source.len());
        let damaged: String = source[..begin]
            .iter()
            .copied()
            .chain(inserted.chars())
            .chain(source[end..].iter().copied())
            .collect();
        if let Ok(output) = translate(&damaged, &Options::default()) {
            prop_assert!(syn::parse_file(&output).is_ok());
        }
    }

    #[test]
    fn switch_arms_are_masked_to_the_width_of_the_value(
        ty in select(Ty::ALL.to_vec()),
        value in any::<u128>(),
    ) {
        let source = format!(
            "#[custom_mir(dialect = \"runtime\", phase = \"initial\")]\n\
             fn fn0(mut x: {}) {{ mir! {{ {{ match x {{ {value} => bb1, _ => bb1 }} }} \
             bb1 = {{ Return() }} }} }}",
            ty.name()
        );
        let output = translate(&source, &Options::default()).unwrap();
        let name = unsigned(ty);
        let expected = format!("match (*x) as {name} {{");
        prop_assert!(output.contains(&expected), "{}", output);
        let expected = format!("{}_{name} => 1,", ty.wrap(value));
        prop_assert!(output.contains(&expected), "{}", output);
    }

    #[test]
    fn integer_arithmetic_never_uses_a_panicking_operator(
        ty in select(Ty::ALL.to_vec()),
        operator in select(vec![("+", "wrapping_add"), ("-", "wrapping_sub"), ("*", "wrapping_mul")]),
        left in any::<u128>(),
        right in any::<u128>(),
    ) {
        let (symbol, method) = operator;
        let (left, right) = (ty.literal(ty.wrap(left)), ty.literal(ty.wrap(right)));
        let source = format!(
            "#[custom_mir(dialect = \"runtime\", phase = \"initial\")]\n\
             fn fn0() -> {name} {{ mir! {{ type RET = {name}; let c: ({name}, bool); \
             {{ RET = {left} {symbol} {right}; c = Checked({left} {symbol} {right}); Return() }} }} }}",
            name = ty.name()
        );
        let output: String = translate(&source, &Options::default())
            .unwrap()
            .split_whitespace()
            .collect();
        let output = output.replace(",)", ")");
        let name = ty.name();
        let expected = format!("(*RET)=<{name}>::{method}({left},{right});");
        prop_assert!(output.contains(&expected), "{}", output);
        let method = method.replace("wrapping", "overflowing");
        let expected = format!("(*c)=<{name}>::{method}({left},{right});");
        prop_assert!(output.contains(&expected), "{}", output);
    }
}
