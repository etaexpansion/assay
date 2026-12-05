use unmir::{Options, VariantCheck, translate};

const HEADER: &str = "\
#![feature(custom_mir, core_intrinsics)]
#![allow(unused_parens)]
extern crate core;
use core::intrinsics::mir::*;

pub struct Adt0 {
    fld0: u8,
    fld1: (i16, f32),
    fld2: [u32; 3],
}

pub enum Adt1 {
    Variant0 { fld0: bool, fld1: Adt0 },
    Variant1 { fld0: i64, fld1: *mut i64 },
}

pub struct Unit;

pub struct Pair(u8, u8);

#[inline(never)]
#[custom_mir(dialect = \"runtime\", phase = \"initial\")]
pub fn fn0(mut _1: i32, mut _2: u8, mut _3: f64, mut _4: bool) -> u64 {
    mir! {
        type RET = u64;
        let _5: Adt0;
        let _6: Adt1;
        let _7: *const i32;
        let _8: *mut i32;
        let _9: &'static i32;
        let _10: &'static mut i32;
        let _11: (i32, bool);
        let _12: [u32; 3];
        let _13: usize;
        let _14: ();
        let _15: char;
        let _16: isize;
        let _17: f32;
        let _18: u128;
        let _19: *const Adt1;
        let _20: [u8; 4];
        let _21: i64;
        let _22: i8;
        let _23: *const u32;
        let _24: u32;
";

fn compact(text: &str) -> String {
    let joined: String = text.split_whitespace().collect();
    joined
        .replace(",)", ")")
        .replace(",}", "}")
        .replace(",]", "]")
}

fn lower_with(blocks: &str, options: &Options) -> String {
    compact(&translate(&format!("{HEADER}{blocks}\n}}\n}}\n"), options).unwrap())
}

fn lower(blocks: &str) -> String {
    lower_with(blocks, &Options::default())
}

#[track_caller]
fn assert_statement(statement: &str, expected: &str) {
    let output = lower(&format!("{{ {statement}; Return() }}"));
    let expected = compact(&format!(
        "0 => {{ {expected} return core::ptr::read(RET); }}"
    ));
    assert!(
        output.contains(&expected),
        "expected `{expected}` in `{output}`"
    );
}

#[track_caller]
fn assert_terminator(blocks: &str, expected: &str) {
    let output = lower(blocks);
    let expected = compact(expected);
    assert!(
        output.contains(&expected),
        "expected `{expected}` in `{output}`"
    );
}

#[test]
fn file_without_custom_mir_is_only_reformatted() {
    let output = translate("fn  main( ) { }", &Options::default()).unwrap();
    assert_eq!(output, "fn main() {}\n");
}

#[test]
fn feature_attribute_and_mir_import_are_removed() {
    let output = lower("{ Return() }");
    assert!(!output.contains("feature"));
    assert!(!output.contains("intrinsics"));
    assert!(!output.contains("custom_mir"));
    assert!(!output.contains("mir!"));
    assert!(output.contains("#![allow(unused_parens)]"));
    assert!(output.contains("externcratecore;"));
    assert!(output.contains("pubstructUnit;"));
    assert!(output.contains("pubstructPair(u8,u8);"));
    assert!(output.contains(
        "#![allow(arithmetic_overflow,invalid_reference_casting,non_snake_case,static_mut_refs,\
         unconditional_panic,unnecessary_transmutes,unreachable_patterns,unused_mut,unused_unsafe,\
         unused_variables)]"
    ));
}

#[test]
fn other_imports_are_kept() {
    let output = translate(
        "use core::intrinsics::mir::*;\nuse std::hash::Hash;\nuse core::intrinsics::mir;\n",
        &Options::default(),
    )
    .unwrap();
    assert_eq!(output, "use std::hash::Hash;\nuse core::intrinsics::mir;\n");
}

#[test]
fn function_becomes_a_dispatch_loop_over_blocks() {
    let output = translate(
        "#[inline(never)]\n#[custom_mir(dialect = \"runtime\", phase = \"initial\")]\n\
         fn fn1(mut _1: u8) -> u8 { mir! { type RET = u8; let _2: bool; \
         { Goto(bb1) } bb1 = { Return() } } }",
        &Options::default(),
    )
    .unwrap();
    let expected = "\
#![allow(
    arithmetic_overflow,
    invalid_reference_casting,
    non_snake_case,
    static_mut_refs,
    unconditional_panic,
    unnecessary_transmutes,
    unreachable_patterns,
    unused_mut,
    unused_unsafe,
    unused_variables
)]
#[inline(never)]
fn fn1(mut _1: u8) -> u8 {
    unsafe {
        let mut RET = core::mem::MaybeUninit::<u8>::uninit();
        let RET: *mut u8 = RET.as_mut_ptr();
        let _1: *mut u8 = core::ptr::addr_of_mut!(_1);
        let mut _2 = core::mem::MaybeUninit::<bool>::uninit();
        let _2: *mut bool = _2.as_mut_ptr();
        let mut __bb: usize = 0;
        loop {
            match __bb {
                0 => {
                    __bb = 1;
                }
                1 => {
                    return core::ptr::read(RET);
                }
                _ => core::hint::unreachable_unchecked(),
            }
        }
    }
}
";
    assert_eq!(output, expected);
}

#[test]
fn function_without_return_type_returns_unit() {
    let output = translate(
        "#[custom_mir(dialect = \"runtime\", phase = \"initial\")]\n\
         fn fn1() { mir! { { Return() } } }",
        &Options::default(),
    )
    .unwrap();
    assert!(compact(&output).contains("letRET:*mut()=RET.as_mut_ptr();"));
}

#[test]
fn body_may_be_written_with_parentheses() {
    let output = translate(
        "#[custom_mir(dialect = \"runtime\", phase = \"initial\")]\n\
         fn fn1() { mir!({ Return() }) }",
        &Options::default(),
    )
    .unwrap();
    assert!(compact(&output).contains("0=>{returncore::ptr::read(RET);}"));
}

#[test]
fn first_block_may_be_labelled() {
    assert_terminator(
        "start = { Goto(next) } next = { Goto(start) }",
        "0 => { __bb = 1; } 1 => { __bb = 0; }",
    );
}

#[test]
fn integer_arithmetic_wraps() {
    assert_statement(
        "_1 = _1 + 5_i32",
        "(*_1) = <i32>::wrapping_add((*_1), 5_i32);",
    );
    assert_statement(
        "_1 = 7_i32 - _1",
        "(*_1) = <i32>::wrapping_sub(7_i32, (*_1));",
    );
    assert_statement("_2 = _2 * _2", "(*_2) = <u8>::wrapping_mul((*_2), (*_2));");
    assert_statement(
        "_1 = (-5_i32) + _1",
        "(*_1) = <i32>::wrapping_add((-5_i32), (*_1));",
    );
}

#[test]
fn shifts_mask_the_amount() {
    assert_statement(
        "_2 = _2 << _1",
        "(*_2) = <u8>::wrapping_shl((*_2), (*_1) as u32);",
    );
    assert_statement(
        "_18 = _18 >> _18",
        "(*_18) = <u128>::wrapping_shr((*_18), (*_18) as u32);",
    );
}

#[test]
fn other_integer_operators_are_kept() {
    for operator in ["/", "%", "^", "&", "|"] {
        assert_statement(
            &format!("_1 = _1 {operator} 3_i32"),
            &format!("(*_1) = (*_1) {operator} 3_i32;"),
        );
    }
    for operator in ["==", "!=", "<", "<=", ">", ">="] {
        assert_statement(
            &format!("_4 = _1 {operator} 3_i32"),
            &format!("(*_4) = (*_1) {operator} 3_i32;"),
        );
    }
}

#[test]
fn float_arithmetic_is_kept() {
    for operator in ["+", "-", "*", "/", "%"] {
        assert_statement(
            &format!("_3 = _3 {operator} 1.5_f64"),
            &format!("(*_3) = (*_3) {operator} 1.5_f64;"),
        );
    }
    assert_statement("_17 = f32::MAX - _17", "(*_17) = f32::MAX - (*_17);");
    assert_statement("_17 = f32::NAN", "(*_17) = f32::NAN;");
}

#[test]
fn boolean_operators_are_kept() {
    assert_statement("_4 = _4 ^ true", "(*_4) = (*_4) ^ true;");
    assert_statement("_4 = !_4", "(*_4) = !(*_4);");
    assert_statement("_15 = 'x'", "(*_15) = 'x';");
}

#[test]
fn unary_operators() {
    assert_statement("_1 = -_1", "(*_1) = <i32>::wrapping_neg((*_1));");
    assert_statement("_3 = -_3", "(*_3) = -(*_3);");
    assert_statement("_1 = !_1", "(*_1) = !(*_1);");
    assert_statement("_1 = (-5_i32)", "(*_1) = (-5_i32);");
    assert_statement("_1 = -(-5_i32)", "(*_1) = <i32>::wrapping_neg((-5_i32));");
}

#[test]
fn casts_are_kept() {
    assert_statement("_3 = _1 as f64", "(*_3) = (*_1) as f64;");
    assert_statement("_2 = 300_i32 as u8", "(*_2) = 300_i32 as u8;");
    assert_statement("_13 = _15 as usize", "(*_13) = (*_15) as usize;");
}

#[test]
fn checked_arithmetic_reports_overflow() {
    assert_statement(
        "_11 = Checked(_1 + 1_i32)",
        "(*_11) = <i32>::overflowing_add((*_1), 1_i32);",
    );
    assert_statement(
        "_11 = Checked(_1 - 1_i32)",
        "(*_11) = <i32>::overflowing_sub((*_1), 1_i32);",
    );
    assert_statement(
        "_11 = Checked(_1 * 1_i32)",
        "(*_11) = <i32>::overflowing_mul((*_1), 1_i32);",
    );
}

#[test]
fn addresses_and_references_go_through_the_slot() {
    assert_statement(
        "_7 = core::ptr::addr_of!(_1)",
        "(*_7) = core::ptr::addr_of!((*_1));",
    );
    assert_statement(
        "_8 = core::ptr::addr_of_mut!(_1)",
        "(*_8) = core::ptr::addr_of_mut!((*_1));",
    );
    assert_statement("_9 = &_1", "(*_9) = &(*_1);");
    assert_statement("_10 = &mut _1", "(*_10) = &mut (*_1);");
    assert_statement(
        "_23 = core::ptr::addr_of!(_12[_13])",
        "(*_23) = core::ptr::addr_of!((*_12)[(*_13)]);",
    );
}

#[test]
fn dereferences_read_the_pointer_from_its_slot() {
    assert_statement("_1 = (*_7)", "(*_1) = (*(*_7));");
    assert_statement("_1 = *_7", "(*_1) = *(*_7);");
    assert_statement(
        "_1 = (*_9) + (*_10)",
        "(*_1) = <i32>::wrapping_add((*(*_9)), (*(*_10)));",
    );
}

#[test]
fn writes_through_mutable_pointers_are_direct() {
    assert_statement("(*_8) = 3_i32", "(*(*_8)) = 3_i32;");
    assert_statement("(*_10) = 3_i32", "(*(*_10)) = 3_i32;");
}

#[test]
fn writes_through_shared_pointers_cast_away_constness() {
    assert_statement("(*_7) = 3_i32", "(*((*_7) as *mut i32)) = 3_i32;");
    assert_statement(
        "(*_9) = 3_i32",
        "(*((*_9) as *const i32 as *mut i32)) = 3_i32;",
    );
    assert_statement(
        "_8 = core::ptr::addr_of_mut!((*_7))",
        "(*_8) = core::ptr::addr_of_mut!((*((*_7) as *mut i32)));",
    );
    assert_statement(
        "_10 = &mut (*_9)",
        "(*_10) = &mut (*((*_9) as *const i32 as *mut i32));",
    );
    assert_statement(
        "_7 = core::ptr::addr_of!((*_9))",
        "(*_7) = core::ptr::addr_of!((*(*_9)));",
    );
}

#[test]
fn aggregates_are_built_from_operands() {
    assert_statement(
        "_12 = [1_u32, _24, 3_u32]",
        "(*_12) = [1_u32, (*_24), 3_u32];",
    );
    assert_statement("_11 = (_1, _4)", "(*_11) = ((*_1), (*_4));");
    assert_statement("_14 = ()", "(*_14) = ();");
    assert_statement(
        "_5 = Adt0 { fld0: _2, fld1: Move(_5.fld1), fld2: _12 }",
        "(*_5) = Adt0 { fld0: (*_2), fld1: core::ptr::read(core::ptr::addr_of!((*_5).fld1)), \
         fld2: (*_12) };",
    );
    assert_statement(
        "_6 = Adt1::Variant0 { fld0: _4, fld1: Move(_5) }",
        "(*_6) = Adt1::Variant0 { fld0: (*_4), fld1: core::ptr::read(core::ptr::addr_of!((*_5))) };",
    );
}

#[test]
fn fields_and_elements_are_projected_from_the_slot() {
    assert_statement("_2 = _5.fld0", "(*_2) = (*_5).fld0;");
    assert_statement("_4 = _11.1", "(*_4) = (*_11).1;");
    assert_statement("_5.fld1.0 = 3_i16", "(*_5).fld1.0 = 3_i16;");
    assert_statement("_12[_13] = 1_u32", "(*_12)[(*_13)] = 1_u32;");
    assert_statement("_24 = _12[2]", "(*_24) = (*_12)[2];");
    assert_statement(
        "_24 = _5.fld2[_13] + _24",
        "(*_24) = <u32>::wrapping_add((*_5).fld2[(*_13)], (*_24));",
    );
}

#[test]
fn moves_read_the_place_bitwise() {
    assert_statement(
        "_5 = Move(_5)",
        "(*_5) = core::ptr::read(core::ptr::addr_of!((*_5)));",
    );
    assert_statement(
        "_11 = Move(_11)",
        "(*_11) = core::ptr::read(core::ptr::addr_of!((*_11)));",
    );
}

#[test]
fn variant_fields_are_read_at_an_offset_from_the_enum() {
    assert_statement(
        "_21 = Field::<i64>(Variant(_6, 1), 0)",
        "(*_21) = (*core::ptr::addr_of!((*_6)).cast::<u8>()\
         .add(__offset_Adt1_Variant1_fld0()).cast::<i64>());",
    );
    assert_statement(
        "_2 = Field::<Adt0>(Variant((*_19), 0), 1).fld0",
        "(*_2) = (*core::ptr::addr_of!((*(*_19))).cast::<u8>()\
         .add(__offset_Adt1_Variant0_fld1()).cast::<Adt0>()).fld0;",
    );
}

#[test]
fn variant_fields_are_written_at_an_offset_from_the_enum() {
    assert_statement(
        "place!(Field::<i64>(Variant(_6, 1), 0)) = 3_i64",
        "(*core::ptr::addr_of_mut!((*_6)).cast::<u8>()\
         .add(__offset_Adt1_Variant1_fld0()).cast::<i64>()) = 3_i64;",
    );
    assert_statement(
        "place!(Field::<Adt0>(Variant((*_19), 0), 1)).fld2[_13] = 3_u32",
        "(*core::ptr::addr_of_mut!((*((*_19) as *mut Adt1))).cast::<u8>()\
         .add(__offset_Adt1_Variant0_fld1()).cast::<Adt0>()).fld2[(*_13)] = 3_u32;",
    );
}

#[test]
fn variant_field_access_creates_no_reference_to_the_enum() {
    let output = lower(
        "{ _21 = Field::<i64>(Variant(_6, 1), 0); \
         place!(Field::<i64>(Variant(_6, 1), 0)) = _21; \
         _2 = Field::<Adt0>(Variant(_6, 0), 1).fld0; Return() }",
    );
    let start = output.find("letmut__bb").unwrap();
    let body = &output[start..output.find("fn__offset_").unwrap()];
    assert!(!body.contains("match(*_6)"));
    assert!(!body.contains("ref"));
    assert!(!body.contains('&'));
    assert_eq!(
        output
            .matches("fn__offset_Adt1_Variant1_fld0()->usize{")
            .count(),
        1
    );
    assert_eq!(
        output
            .matches("fn__offset_Adt1_Variant0_fld1()->usize{")
            .count(),
        1
    );
    assert_eq!(output.matches("fn__offset_").count(), 2);
}

#[test]
fn offsets_are_measured_on_a_placeholder_value() {
    let output = translate(
        "pub struct Adt0 { fld0: u8, fld1: (i16, f32), fld2: [u32; 3] }\n\
         pub struct Unit;\n\
         pub struct Pair(bool, char);\n\
         pub enum Adt1 { Variant0, Variant1 { fld0: i64 } }\n\
         pub enum Adt2 { Variant0(u8), Variant1 { fld0: f64 } }\n\
         pub enum Adt3 {\n\
             Variant0 { fld0: bool },\n\
             Variant1 {\n\
                 fld0: i64, fld1: *mut i64, fld2: *const u8, fld3: Adt0, fld4: Unit, fld5: Pair,\n\
                 fld6: Adt1, fld7: Adt2, fld8: [(char, Adt1); 2], fld9: (), fld10: usize,\n\
             },\n\
         }\n\
         #[custom_mir(dialect = \"runtime\", phase = \"initial\")]\n\
         fn fn0(mut _1: Adt3) -> i64 { mir! { type RET = i64; \
         { RET = Field::<i64>(Variant(_1, 1), 0); Return() } } }",
        &Options::default(),
    )
    .unwrap();
    let expected = "\
fn __offset_Adt3_Variant1_fld0() -> usize {
    let value = Adt3::Variant1 {
        fld0: 0,
        fld1: core::ptr::null_mut(),
        fld2: core::ptr::null(),
        fld3: Adt0 {
            fld0: 0,
            fld1: (0, 0.0),
            fld2: core::array::from_fn(|_| 0),
        },
        fld4: Unit,
        fld5: Pair(false, '\\0'),
        fld6: Adt1::Variant0,
        fld7: Adt2::Variant0(0),
        fld8: core::array::from_fn(|_| ('\\0', Adt1::Variant0)),
        fld9: (),
        fld10: 0,
    };
    match &value {
        Adt3::Variant1 { fld0: field, .. } => {
            (field as *const i64).addr() - core::ptr::addr_of!(value).addr()
        }
        _ => unreachable!(),
    }
}
";
    assert!(output.ends_with(expected), "{output}");
}

#[test]
fn variant_mismatch_can_panic_instead() {
    let options = Options {
        variant_check: VariantCheck::Panic,
    };
    let output = lower_with(
        "{ _21 = Field::<i64>(Variant(_6, 1), 0); Return() }",
        &options,
    );
    let expected = compact(
        "(*_21) = (*{ match (*_6) { Adt1::Variant1 { .. } => {} \
         _ => panic!(\"enum holds a different variant\") } \
         core::ptr::addr_of!((*_6)).cast::<u8>()\
         .add(__offset_Adt1_Variant1_fld0()).cast::<i64>() });",
    );
    assert!(output.contains(&expected), "{output}");
    assert_eq!(VariantCheck::default(), VariantCheck::Unchecked);
    assert_ne!(options, Options::default());
    assert_eq!(
        format!("{:?}", options.clone()),
        "Options { variant_check: Panic }"
    );
}

#[test]
fn storage_and_retag_statements_are_dropped() {
    assert_statement("StorageLive(_5)", "");
    assert_statement("StorageDead(_5)", "");
    assert_statement("Retag(_9)", "");
    assert_statement("Deinit(_5)", "");
}

#[test]
fn unreachable_terminator() {
    assert_terminator(
        "{ Unreachable() }",
        "0 => core::hint::unreachable_unchecked(),",
    );
}

#[test]
fn switch_compares_bit_patterns() {
    assert_terminator(
        "{ match _1 { 4294967295 => bb1, 0 => bb1, _ => bb2 } } bb1 = { Return() } bb2 = { Return() }",
        "0 => { __bb = match (*_1) as u32 { 4294967295_u32 => 1, 0_u32 => 1, _ => 2 }; }",
    );
    assert_terminator(
        "{ match _22 { 255 => bb1, 511 => bb1, _ => bb1 } } bb1 = { Return() }",
        "__bb = match (*_22) as u8 { 255_u8 => 1, 255_u8 => 1, _ => 1 };",
    );
    assert_terminator(
        "{ match _16 { 18446744073709551615 => bb1, _ => bb1 } } bb1 = { Return() }",
        "__bb = match (*_16) as usize { 18446744073709551615_usize => 1, _ => 1 };",
    );
    assert_terminator(
        "{ match _18 { 340282366920938463463374607431768211455 => bb1, _ => bb1 } } bb1 = { Return() }",
        "__bb = match (*_18) as u128 { 340282366920938463463374607431768211455_u128 => 1, _ => 1 };",
    );
    assert_terminator(
        "{ match _21 { 1 => bb1, _ => bb1 } } bb1 = { Return() }",
        "__bb = match (*_21) as u64 { 1_u64 => 1, _ => 1 };",
    );
}

#[test]
fn switch_on_booleans_and_characters() {
    assert_terminator(
        "{ match _4 { false => bb1, true => bb1, 0 => bb1, _ => bb1 } } bb1 = { Return() }",
        "__bb = match (*_4) as u8 { 0_u8 => 1, 1_u8 => 1, 0_u8 => 1, _ => 1 };",
    );
    assert_terminator(
        "{ match _15 { 'a' => bb1, 98 => bb1, _ => bb1 } } bb1 = { Return() }",
        "__bb = match (*_15) as u32 { 97_u32 => 1, 98_u32 => 1, _ => 1 };",
    );
}

#[test]
fn switch_on_a_projection() {
    assert_terminator(
        "{ match _11.0 { 1 => bb1, _ => bb1 } } bb1 = { Return() }",
        "__bb = match (*_11).0 as u32 { 1_u32 => 1, _ => 1 };",
    );
}

#[test]
fn calls_write_through_the_destination_address() {
    assert_terminator(
        "{ Call(_1 = fn1(_2, Move(_5), 3_u8), ReturnTo(bb1), UnwindUnreachable()) } bb1 = { Return() }",
        "0 => { { let __dest = core::ptr::addr_of_mut!((*_1)); \
         __dest.write(fn1((*_2), core::ptr::read(core::ptr::addr_of!((*_5))), 3_u8)); } __bb = 1; }",
    );
    assert_terminator(
        "{ Call(place!(Field::<i64>(Variant(_6, 1), 0)) = fn1(), ReturnTo(bb1), UnwindUnreachable()) } \
         bb1 = { Return() }",
        "let __dest = core::ptr::addr_of_mut!((*core::ptr::addr_of_mut!((*_6)).cast::<u8>()\
         .add(__offset_Adt1_Variant1_fld0()).cast::<i64>())); __dest.write(fn1());",
    );
    assert_terminator(
        "{ Call((*_7) = fn1(), ReturnTo(bb1), UnwindUnreachable()) } bb1 = { Return() }",
        "let __dest = core::ptr::addr_of_mut!((*((*_7) as *mut i32))); __dest.write(fn1());",
    );
}

#[test]
fn intrinsics_become_stable_functions() {
    let call = |invocation: &str| {
        format!("{{ Call({invocation}, ReturnTo(bb1), UnwindUnreachable()) }} bb1 = {{ Return() }}")
    };
    assert_terminator(
        &call("_20 = core::intrinsics::transmute(_24)"),
        "__dest.write(core::mem::transmute((*_24)));",
    );
    assert_terminator(
        &call("_24 = core::intrinsics::bswap(_24)"),
        "__dest.write(<u32>::swap_bytes((*_24)));",
    );
    assert_terminator(
        &call("_3 = core::intrinsics::fmaf64(_3, 2.0_f64, _3)"),
        "__dest.write(<f64>::mul_add((*_3), 2.0_f64, (*_3)));",
    );
    assert_terminator(
        &call("_17 = core::intrinsics::fmaf32(_17, _17, _17)"),
        "__dest.write(<f32>::mul_add((*_17), (*_17), (*_17)));",
    );
    assert_terminator(
        &call("_3 = core::intrinsics::fma(_3, _3, _3)"),
        "__dest.write(<f64>::mul_add((*_3), (*_3), (*_3)));",
    );
    assert_terminator(
        &call("_7 = core::intrinsics::arith_offset(_7, 2_isize)"),
        "__dest.write(<*const i32>::wrapping_offset((*_7), 2_isize));",
    );
}
