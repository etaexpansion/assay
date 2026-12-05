use unmir::{Error, Options, translate};

const HEADER: &str = "\
pub struct Adt0 {
    fld0: u8,
}

pub enum Adt1 {
    Variant0 { fld0: bool },
    Variant1 { fld0: i64 },
}

#[custom_mir(dialect = \"runtime\", phase = \"initial\")]
pub fn fn0(mut _1: i32, mut _2: u8, mut _3: f64, mut _4: bool) -> u64 {
    mir! {
        type RET = u64;
        let _5: Adt0;
        let _6: Adt1;
        let _7: *const i32;
        let _11: (i32, bool);
        let _12: [u32; 3];
        let _13: usize;
";

fn failure(blocks: &str) -> Error {
    translate(&format!("{HEADER}{blocks}\n}}\n}}\n"), &Options::default()).unwrap_err()
}

fn statement_failure(statement: &str) -> Error {
    failure(&format!("{{ {statement}; Return() }}"))
}

fn function_failure(function: &str) -> Error {
    translate(
        &format!("#[custom_mir(dialect = \"runtime\", phase = \"initial\")]\n{function}"),
        &Options::default(),
    )
    .unwrap_err()
}

#[track_caller]
fn assert_unsupported(error: Error, fragment: &str) {
    match &error {
        Error::Unsupported(message) if message.contains(fragment) => {}
        other => panic!("expected an unsupported `{fragment}`, found {other:?}"),
    }
}

#[track_caller]
fn assert_unresolved(error: Error, fragment: &str) {
    match &error {
        Error::Unresolved(message) if message.contains(fragment) => {}
        other => panic!("expected an unresolved `{fragment}`, found {other:?}"),
    }
}

#[track_caller]
fn assert_syntax(error: Error) {
    assert!(matches!(error, Error::Syntax(_)), "found {error:?}");
}

#[test]
fn errors_describe_themselves() {
    assert_eq!(
        Error::Syntax("a".to_string()).to_string(),
        "syntax error: a"
    );
    assert_eq!(
        Error::Unsupported("b".to_string()).to_string(),
        "unsupported: b"
    );
    assert_eq!(
        Error::Unresolved("c".to_string()).to_string(),
        "unresolved: c"
    );
    let error: Box<dyn std::error::Error> = Box::new(Error::Syntax("a".to_string()));
    assert_eq!(error.to_string(), "syntax error: a");
    assert_eq!(
        Error::Syntax("a".to_string()).clone(),
        Error::Syntax("a".to_string())
    );
}

#[test]
fn input_must_be_rust() {
    assert_syntax(translate("fn main( {", &Options::default()).unwrap_err());
    assert_eq!(
        translate("fn", &Options::default()).unwrap_err(),
        Error::Syntax("unexpected end of input, expected identifier".to_string())
    );
}

#[test]
fn function_needs_a_single_mir_body() {
    for function in [
        "fn fn1() {}",
        "fn fn1() { let a = 1; }",
        "fn fn1() { other! { { Return() } } }",
        "fn fn1() { mir! { { Return() } } mir! { { Return() } } }",
        "fn fn1() { (mir! { { Return() } }) }",
    ] {
        assert_unsupported(function_failure(function), "without a single `mir!` body");
    }
}

#[test]
fn mir_body_must_be_well_formed() {
    for function in [
        "fn fn1() { mir! { } }",
        "fn fn1() { mir! { type RET = (); } }",
        "fn fn1() { mir! { type RET; { Return() } } }",
        "fn fn1() { mir! { type = (); { Return() } } }",
        "fn fn1() { mir! { type RET: (); { Return() } } }",
        "fn fn1() { mir! { type RET = !!; { Return() } } }",
        "fn fn1() { mir! { type RET = ; { Return() } } }",
        "fn fn1() { mir! { type RET = () { Return() } } }",
        "fn fn1() { mir! { let; { Return() } } }",
        "fn fn1() { mir! { let _1 = u8; { Return() } } }",
        "fn fn1() { mir! { let _1: ; { Return() } } }",
        "fn fn1() { mir! { let _1: u8 { Return() } } }",
        "fn fn1() { mir! { { Return() } bb1 { Return() } } }",
        "fn fn1() { mir! { { Return() } 7 = { Return() } } }",
        "fn fn1() { mir! { { Return() } bb1 = ( Return() ) } }",
        "fn fn1() { mir! { { Return() } bb1 = } }",
    ] {
        assert_syntax(function_failure(function));
    }
}

#[test]
fn arguments_must_be_plain_names() {
    assert_unsupported(
        function_failure("fn fn1((a, b): (u8, u8)) { mir! { { Return() } } }"),
        "argument",
    );
    assert_unsupported(
        function_failure("fn fn1(self) { mir! { { Return() } } }"),
        "argument",
    );
}

#[test]
fn statements_must_be_assignments() {
    assert_unsupported(statement_failure("SetDiscriminant(_6, 1)"), "statement");
    assert_unsupported(statement_failure("(StorageLive)(_5)"), "statement");
    assert_unsupported(statement_failure("_1 += 1_i32"), "statement");
    assert_unsupported(statement_failure("_1"), "statement");
    assert_syntax(statement_failure("_1 = "));
    assert_syntax(statement_failure(""));
}

#[test]
fn terminators_must_be_known() {
    assert_syntax(failure("{ _1 = 1_i32; }"));
    assert_unsupported(failure("{ _1 }"), "terminator");
    assert_unsupported(failure("{ Return(_1) }"), "terminator");
    assert_unsupported(failure("{ Goto() }"), "terminator");
    assert_unsupported(failure("{ Unreachable(_1) }"), "terminator");
    assert_unsupported(
        failure("{ Drop(_5, ReturnTo(bb1), UnwindContinue()) } bb1 = { Return() }"),
        "terminator",
    );
    assert_unsupported(
        failure("{ Call(_1, bb1, fn1()) } bb1 = { Return() }"),
        "terminator",
    );
    assert_unsupported(failure("{ Call(_1 = fn1()) }"), "terminator");
}

#[test]
fn calls_must_use_the_return_to_syntax() {
    assert_unsupported(
        failure("{ Call(_1 = _1, ReturnTo(bb1), UnwindUnreachable()) } bb1 = { Return() }"),
        "call syntax",
    );
    assert_unsupported(
        failure("{ Call(_1 = fn1(), Other(bb1), UnwindUnreachable()) } bb1 = { Return() }"),
        "call syntax",
    );
    assert_unsupported(
        failure("{ Call(_1 = fn1(), ReturnTo(), UnwindUnreachable()) } bb1 = { Return() }"),
        "call syntax",
    );
}

#[test]
fn call_parts_must_resolve() {
    assert_unresolved(
        failure("{ Call(_1 = fn1(), ReturnTo(bb9), UnwindUnreachable()) }"),
        "basic block",
    );
    assert_unresolved(
        failure("{ Call(_99 = fn1(), ReturnTo(bb1), UnwindUnreachable()) } bb1 = { Return() }"),
        "local",
    );
    assert_unresolved(
        failure("{ Call(_1 = fn1(_99), ReturnTo(bb1), UnwindUnreachable()) } bb1 = { Return() }"),
        "local",
    );
}

#[test]
fn intrinsics_must_be_known() {
    let call = |invocation: &str| {
        failure(&format!(
            "{{ Call(_1 = core::intrinsics::{invocation}, ReturnTo(bb1), UnwindUnreachable()) }} \
             bb1 = {{ Return() }}"
        ))
    };
    assert_unsupported(call("ctpop(_1)"), "intrinsic `ctpop` with 1 arguments");
    assert_unsupported(call("bswap(_1, _1)"), "intrinsic `bswap` with 2 arguments");
    assert_unsupported(
        call("transmute()"),
        "intrinsic `transmute` with 0 arguments",
    );
    assert_unsupported(call("fmaf64(_3)"), "intrinsic `fmaf64` with 1 arguments");
    assert_unsupported(
        call("arith_offset(_7)"),
        "intrinsic `arith_offset` with 1 arguments",
    );
}

#[test]
fn jump_targets_must_exist() {
    assert_unresolved(failure("{ Goto(bb9) }"), "basic block `bb9`");
    assert_unresolved(failure("{ Goto(1) }"), "basic block `1`");
    assert_unresolved(
        failure("{ match _1 { 0 => bb9, _ => bb9 } }"),
        "basic block",
    );
}

#[test]
fn switches_must_be_over_integers_with_a_default() {
    assert_unsupported(
        failure("{ match _3 { 0 => bb1, _ => bb1 } } bb1 = { Return() }"),
        "switch on",
    );
    assert_unsupported(
        failure("{ match _5 { 0 => bb1, _ => bb1 } } bb1 = { Return() }"),
        "switch on",
    );
    assert_unsupported(
        failure("{ match _11 { 0 => bb1, _ => bb1 } } bb1 = { Return() }"),
        "switch on",
    );
    assert_unsupported(
        failure("{ match _1 { 0 => bb1 } } bb1 = { Return() }"),
        "switch without a default arm",
    );
    assert_unsupported(
        failure("{ match _1 { \"a\" => bb1, _ => bb1 } } bb1 = { Return() }"),
        "switch value",
    );
    assert_unsupported(
        failure("{ match _1 { 1.5 => bb1, _ => bb1 } } bb1 = { Return() }"),
        "switch value",
    );
    assert_unsupported(
        failure("{ match _1 { other => bb1, _ => bb1 } } bb1 = { Return() }"),
        "switch value",
    );
    assert_unsupported(
        failure("{ match _1 { 0..=4 => bb1, _ => bb1 } } bb1 = { Return() }"),
        "switch value",
    );
    assert_unresolved(
        failure("{ match _99 { 0 => bb1, _ => bb1 } } bb1 = { Return() }"),
        "local",
    );
}

#[test]
fn operators_must_be_supported() {
    assert_unsupported(statement_failure("_4 = _4 && _4"), "operator");
    assert_unsupported(statement_failure("_3 = _3 << _1"), "operator");
    assert_unsupported(statement_failure("_3 = _3 >> _1"), "operator");
    assert_unsupported(statement_failure("_11 = Checked(_1 / 2_i32)"), "operator");
    assert_unsupported(statement_failure("_11 = Checked(_1 << 2_i32)"), "operator");
    assert_unsupported(statement_failure("_11 = Checked(_3 + _3)"), "operator");
    assert_unsupported(statement_failure("_11 = Checked(_1)"), "checked operation");
    assert_unsupported(
        statement_failure("_11 = Checked(_1 + _1, _1)"),
        "checked operation",
    );
    assert_unresolved(statement_failure("_1 = _99 + _1"), "local");
    assert_unresolved(statement_failure("_1 = _1 + _99"), "local");
    assert_unresolved(statement_failure("_1 = !_99"), "local");
    assert_unresolved(statement_failure("_1 = -_99"), "local");
    assert_unresolved(statement_failure("_1 = _99 as i32"), "local");
}

#[test]
fn address_macros_must_be_known() {
    assert_unsupported(statement_failure("_7 = core::ptr::other!(_1)"), "macro");
    assert_unsupported(statement_failure("_7 = other!(_1)"), "expression");
    assert_syntax(statement_failure("_7 = core::ptr::addr_of!(=)"));
    assert_syntax(statement_failure("_1 = place!(=)"));
    assert_unresolved(statement_failure("_7 = core::ptr::addr_of!(_99)"), "local");
    assert_unresolved(statement_failure("_7 = &_99"), "local");
}

#[test]
fn operands_must_be_typed() {
    assert_unresolved(statement_failure("_1 = 5"), "type of literal `5`");
    assert_unresolved(statement_failure("_1 = (-5)"), "type of literal `(- 5)`");
    assert_unresolved(statement_failure("_1 = \"text\""), "type of literal");
    assert_unresolved(statement_failure("_3 = 1.5"), "type of literal");
    assert_unresolved(statement_failure("_1 = _99"), "local `_99`");
    assert_unresolved(statement_failure("_12 = [_99, _99, _99]"), "local");
    assert_unresolved(statement_failure("_11 = (_99, _4)"), "local");
    assert_unresolved(statement_failure("_5 = Adt0 { fld0: _99 }"), "local");
    assert_unsupported(statement_failure("_1 = Move()"), "move");
    assert_unsupported(statement_failure("_1 = Move(_1, _1)"), "move");
    assert_unresolved(statement_failure("_1 = Move(_99)"), "local");
    assert_unsupported(statement_failure("_1 = (-_1)"), "expression");
    assert_unsupported(statement_failure("_1 = (!_1)"), "expression");
    assert_unsupported(statement_failure("_1 = || 1"), "expression");
    assert_unsupported(statement_failure("_1 = other(_1)"), "expression");
    assert_unresolved(statement_failure("_1 = a::b::c"), "local");
}

#[test]
fn places_must_resolve() {
    assert_unresolved(statement_failure("_99 = 1_i32"), "local `_99`");
    assert_unresolved(statement_failure("_1 = (*_1)"), "pointee of `i32`");
    assert_unresolved(statement_failure("_1 = (*_99)"), "local");
    assert_unresolved(statement_failure("_1 = *_99"), "local");
    assert_unresolved(statement_failure("_1 = _1.fld0"), "field");
    assert_unresolved(statement_failure("_1 = _5.fld9"), "field");
    assert_unresolved(statement_failure("_1 = _11.5"), "field");
    assert_unresolved(statement_failure("_1 = _1.0"), "field");
    assert_unresolved(statement_failure("_1 = _11.fld0"), "field");
    assert_unresolved(statement_failure("_1 = _7.fld0"), "field");
    assert_unresolved(statement_failure("_1 = _99.0"), "local");
    assert_unresolved(statement_failure("_1 = _1[_13]"), "element of `i32`");
    assert_unresolved(statement_failure("_1 = _99[_13]"), "local");
    assert_unresolved(statement_failure("_1 = _12[_99]"), "local");
}

#[test]
fn variant_fields_must_be_well_formed() {
    for place in [
        "Field(Variant(_6, 1), 0)",
        "Field::other(Variant(_6, 1), 0)",
        "Field::<>(Variant(_6, 1), 0)",
        "Field::<i64, u8>(Variant(_6, 1), 0)",
        "Other::<i64>(Variant(_6, 1), 0)",
        "(Field::<i64>)(Variant(_6, 1), 0)",
    ] {
        assert_unsupported(statement_failure(&format!("_1 = {place}")), "expression");
    }
    for place in [
        "Field::<i64>(Variant(_6, 1))",
        "Field::<i64>(_6, 0)",
        "Field::<i64>(Variant(_6), 0)",
        "Field::<i64>(Variant(_6, 1), _1)",
        "Field::<i64>(Variant(_6, _1), 0)",
        "Field::<i64>(Variant(_6, 1), 1.5)",
    ] {
        assert_unsupported(statement_failure(&format!("_1 = {place}")), "variant field");
    }
    assert_unresolved(
        statement_failure("_1 = Field::<i32>(Variant(_11, 0), 0)"),
        "enum type",
    );
    assert_unresolved(
        statement_failure("_1 = Field::<i32>(Variant(_99, 0), 0)"),
        "local",
    );
    assert_unresolved(
        statement_failure("_2 = Field::<u8>(Variant(_5, 0), 0)"),
        "enum type `Adt0`",
    );
    assert_unresolved(
        statement_failure("_1 = Field::<i64>(Variant(_6, 7), 0)"),
        "variant `Variant7`",
    );
    assert_unresolved(
        statement_failure("_1 = Field::<i64>(Variant(_6, 1), 9)"),
        "field `fld9`",
    );
}

#[test]
fn variant_fields_need_a_placeholder_for_every_field_type() {
    for field_type in [
        "&'static i32",
        "Unknown",
        "std::string::String",
        "Never",
        "fn()",
        "[Unknown; 2]",
        "(u8, Unknown)",
        "Holder",
        "Other",
    ] {
        let error = translate(
            &format!(
                "pub enum Never {{}}\n\
                 pub struct Holder {{ fld0: Unknown }}\n\
                 pub enum Other {{ Variant0(Unknown) }}\n\
                 pub enum Adt1 {{ Variant0 {{ fld0: u8, fld1: {field_type} }} }}\n\
                 #[custom_mir(dialect = \"runtime\", phase = \"initial\")]\n\
                 fn fn0(mut _1: Adt1) -> u8 {{ mir! {{ type RET = u8; \
                 {{ RET = Field::<u8>(Variant(_1, 0), 0); Return() }} }} }}"
            ),
            &Options::default(),
        )
        .unwrap_err();
        assert_unsupported(error, "field type");
    }
}
