#![allow(dead_code)]

use std::fmt::Write as _;
use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use proptest::collection::vec;
use proptest::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Ty {
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    I64,
    U64,
    I128,
    U128,
    Isize,
    Usize,
}

impl Ty {
    pub const ALL: [Ty; 12] = [
        Ty::I8,
        Ty::U8,
        Ty::I16,
        Ty::U16,
        Ty::I32,
        Ty::U32,
        Ty::I64,
        Ty::U64,
        Ty::I128,
        Ty::U128,
        Ty::Isize,
        Ty::Usize,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Ty::I8 => "i8",
            Ty::U8 => "u8",
            Ty::I16 => "i16",
            Ty::U16 => "u16",
            Ty::I32 => "i32",
            Ty::U32 => "u32",
            Ty::I64 => "i64",
            Ty::U64 => "u64",
            Ty::I128 => "i128",
            Ty::U128 => "u128",
            Ty::Isize => "isize",
            Ty::Usize => "usize",
        }
    }

    pub fn bits(self) -> u32 {
        match self {
            Ty::I8 | Ty::U8 => 8,
            Ty::I16 | Ty::U16 => 16,
            Ty::I32 | Ty::U32 => 32,
            Ty::I64 | Ty::U64 | Ty::Isize | Ty::Usize => 64,
            Ty::I128 | Ty::U128 => 128,
        }
    }

    pub fn signed(self) -> bool {
        matches!(
            self,
            Ty::I8 | Ty::I16 | Ty::I32 | Ty::I64 | Ty::I128 | Ty::Isize
        )
    }

    pub fn mask(self) -> u128 {
        u128::MAX >> (128 - self.bits())
    }

    pub fn wrap(self, value: u128) -> u128 {
        value & self.mask()
    }

    pub fn signed_value(self, value: u128) -> i128 {
        let shift = 128 - self.bits();
        ((value << shift) as i128) >> shift
    }

    pub fn extend(self, value: u128) -> u128 {
        if self.signed() {
            self.signed_value(value) as u128
        } else {
            value
        }
    }

    pub fn literal(self, value: u128) -> String {
        let signed = self.signed_value(value);
        if self.signed() && signed < 0 {
            format!("(-{}_{})", signed.unsigned_abs(), self.name())
        } else {
            format!("{value}_{}", self.name())
        }
    }

    pub fn display(self, value: u128) -> String {
        if self.signed() {
            self.signed_value(value).to_string()
        } else {
            value.to_string()
        }
    }
}

#[derive(Clone, Debug)]
pub enum Operand {
    Local(usize),
    Constant(u128),
}

#[derive(Clone, Copy, Debug)]
pub enum Arithmetic {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    And,
    Or,
    Xor,
}

impl Arithmetic {
    fn symbol(self) -> &'static str {
        match self {
            Arithmetic::Add => "+",
            Arithmetic::Sub => "-",
            Arithmetic::Mul => "*",
            Arithmetic::Div => "/",
            Arithmetic::Rem => "%",
            Arithmetic::And => "&",
            Arithmetic::Or => "|",
            Arithmetic::Xor => "^",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Comparison {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

impl Comparison {
    fn symbol(self) -> &'static str {
        match self {
            Comparison::Eq => "==",
            Comparison::Ne => "!=",
            Comparison::Lt => "<",
            Comparison::Le => "<=",
            Comparison::Gt => ">",
            Comparison::Ge => ">=",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Overflowing {
    Add,
    Sub,
    Mul,
}

impl Overflowing {
    fn symbol(self) -> &'static str {
        match self {
            Overflowing::Add => "+",
            Overflowing::Sub => "-",
            Overflowing::Mul => "*",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Via {
    ConstPointer,
    MutPointer,
    MutReference,
}

#[derive(Clone, Debug)]
pub enum Statement {
    Arithmetic {
        dest: usize,
        op: Arithmetic,
        left: Operand,
        right: Operand,
    },
    Shift {
        dest: usize,
        left: Operand,
        amount: usize,
        leftward: bool,
    },
    Not {
        dest: usize,
        value: Operand,
    },
    Negate {
        dest: usize,
        value: Operand,
    },
    Cast {
        dest: usize,
        source: usize,
    },
    Compare {
        dest: usize,
        op: Comparison,
        like: usize,
        left: Operand,
        right: Operand,
    },
    Flip {
        dest: usize,
        source: usize,
    },
    Widen {
        dest: usize,
        source: usize,
    },
    Checked {
        dest: usize,
        flag: usize,
        op: Overflowing,
        left: Operand,
        right: Operand,
    },
    Through {
        dest: usize,
        via: Via,
        value: Operand,
    },
    Element {
        dest: usize,
        elements: [Operand; 3],
        index: usize,
    },
    Variant {
        dest: usize,
        first: Operand,
        second: Operand,
    },
}

#[derive(Clone, Debug)]
pub enum Terminator {
    Goto {
        target: usize,
    },
    Switch {
        on: usize,
        high: bool,
        arms: Vec<(u8, usize)>,
        otherwise: usize,
    },
    Branch {
        on: usize,
        when: bool,
        target: usize,
        otherwise: usize,
    },
    Call {
        dest: usize,
        callee: usize,
        arguments: Vec<Operand>,
        target: usize,
    },
    Return,
}

#[derive(Clone, Debug)]
pub struct Block {
    pub statements: Vec<Statement>,
    pub terminator: Terminator,
}

#[derive(Clone, Debug)]
pub struct Function {
    pub parameters: usize,
    pub integers: Vec<(Ty, u128)>,
    pub booleans: Vec<bool>,
    pub result: usize,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Debug)]
pub struct Program {
    pub functions: Vec<Function>,
    pub arguments: [u128; 6],
}

#[derive(Clone, Copy)]
enum Resolved {
    Local(usize),
    Constant(u128),
}

impl Resolved {
    fn print(self, ty: Ty) -> String {
        match self {
            Resolved::Local(index) => format!("x{index}"),
            Resolved::Constant(value) => ty.literal(value),
        }
    }

    fn value(self, integers: &[u128]) -> u128 {
        match self {
            Resolved::Local(index) => integers[index],
            Resolved::Constant(value) => value,
        }
    }
}

enum Flow {
    Goto(usize),
    Switch {
        on: usize,
        pattern: u128,
        high: bool,
        arms: Vec<(u128, usize)>,
        otherwise: usize,
    },
    Branch {
        on: usize,
        when: bool,
        target: usize,
        otherwise: usize,
    },
    Call {
        dest: usize,
        callee: usize,
        arguments: Vec<Resolved>,
        target: usize,
    },
    Return,
}

impl Function {
    fn parameters(&self) -> usize {
        self.parameters % (self.integers.len() + 1)
    }

    fn integer(&self, pick: usize) -> usize {
        pick % self.integers.len()
    }

    fn boolean(&self, pick: usize) -> usize {
        pick % self.booleans.len()
    }

    fn ty(&self, pick: usize) -> Ty {
        self.integers[self.integer(pick)].0
    }

    fn result(&self) -> usize {
        self.integer(self.result)
    }

    fn typed(&self, ty: Ty, pick: usize) -> Option<usize> {
        let matching: Vec<usize> = (0..self.integers.len())
            .filter(|index| self.integers[*index].0 == ty)
            .collect();
        matching.get(pick % matching.len().max(1)).copied()
    }

    fn operand(&self, ty: Ty, operand: &Operand) -> Resolved {
        match operand {
            Operand::Local(pick) => match self.typed(ty, *pick) {
                Some(index) => Resolved::Local(index),
                None => Resolved::Constant(ty.wrap(*pick as u128)),
            },
            Operand::Constant(value) => Resolved::Constant(ty.wrap(*value)),
        }
    }

    fn types(&self) -> Vec<Ty> {
        let mut types: Vec<Ty> = self.integers.iter().map(|(ty, _)| *ty).collect();
        types.sort();
        types.dedup();
        types
    }
}

impl Program {
    fn flow(&self, function: usize, block: usize) -> Flow {
        let current = &self.functions[function];
        let count = current.blocks.len();
        if block + 1 == count {
            return Flow::Return;
        }
        let forward = |pick: usize| block + 1 + pick % (count - block - 1);
        let anywhere = |pick: usize| 1 + pick % (count - 1);
        match &current.blocks[block].terminator {
            Terminator::Goto { target } => Flow::Goto(forward(*target)),
            Terminator::Switch {
                on,
                high,
                arms,
                otherwise,
            } => {
                let ty = current.ty(*on);
                let mut resolved: Vec<(u128, usize)> = Vec::new();
                for (code, target) in arms {
                    let value = if *code < 4 {
                        u128::from(*code)
                    } else {
                        ty.mask() - u128::from(*code - 4)
                    };
                    if resolved.iter().all(|(existing, _)| *existing != value) {
                        resolved.push((value, anywhere(*target)));
                    }
                }
                Flow::Switch {
                    on: current.integer(*on),
                    pattern: if *high { ty.mask() - 3 } else { 3 },
                    high: *high,
                    arms: resolved,
                    otherwise: forward(*otherwise),
                }
            }
            Terminator::Branch {
                on,
                when,
                target,
                otherwise,
            } => Flow::Branch {
                on: current.boolean(*on),
                when: *when,
                target: anywhere(*target),
                otherwise: forward(*otherwise),
            },
            Terminator::Call {
                dest,
                callee,
                arguments,
                target,
            } => {
                let later = self.functions.len() - function - 1;
                if later == 0 {
                    return Flow::Goto(forward(*target));
                }
                let callee = function + 1 + callee % later;
                let signature = &self.functions[callee];
                let Some(dest) = current.typed(signature.ty(signature.result), *dest) else {
                    return Flow::Goto(forward(*target));
                };
                let arguments = (0..signature.parameters())
                    .map(|index| {
                        let operand = arguments.get(index).unwrap_or(&Operand::Constant(7));
                        current.operand(signature.integers[index].0, operand)
                    })
                    .collect();
                Flow::Call {
                    dest,
                    callee,
                    arguments,
                    target: forward(*target),
                }
            }
            Terminator::Return => Flow::Return,
        }
    }

    pub fn source(&self) -> String {
        let mut text = String::from(
            "#![feature(custom_mir, core_intrinsics)]\n\
             #![allow(unused_parens, unused_assignments, overflowing_literals)]\n\
             extern crate core;\n\
             use core::intrinsics::mir::*;\n\n\
             #[inline(never)]\n\
             fn show(value: impl core::fmt::Debug) {\n    println!(\"{value:?}\");\n}\n\n",
        );
        for ty in Ty::ALL {
            let name = ty.name();
            writeln!(
                text,
                "pub enum Adt_{name} {{\n    Variant0 {{ fld0: bool }},\n    \
                 Variant1 {{ fld0: {name}, fld1: u8 }},\n}}\n"
            )
            .unwrap();
        }
        for index in 0..self.functions.len() {
            self.print_function(&mut text, index);
        }
        let entry = &self.functions[0];
        let arguments: Vec<String> = (0..entry.parameters())
            .map(|index| {
                let ty = entry.integers[index].0;
                format!(
                    "std::hint::black_box({})",
                    ty.literal(ty.wrap(self.arguments[index]))
                )
            })
            .collect();
        writeln!(
            text,
            "pub fn main() {{\n    show(fn0({}));\n}}",
            arguments.join(", ")
        )
        .unwrap();
        text
    }

    fn print_function(&self, text: &mut String, index: usize) {
        let function = &self.functions[index];
        let parameters: Vec<String> = (0..function.parameters())
            .map(|local| format!("mut x{local}: {}", function.integers[local].0.name()))
            .collect();
        let result = function.ty(function.result).name();
        writeln!(
            text,
            "#[custom_mir(dialect = \"runtime\", phase = \"initial\")]\n\
             pub fn fn{index}({}) -> {result} {{\nmir! {{\ntype RET = {result};",
            parameters.join(", ")
        )
        .unwrap();
        let declared = function.integers.iter().enumerate();
        for (local, (ty, _)) in declared.skip(function.parameters()) {
            writeln!(text, "let x{local}: {};", ty.name()).unwrap();
        }
        for local in 0..function.booleans.len() {
            writeln!(text, "let b{local}: bool;").unwrap();
        }
        for ty in function.types() {
            let name = ty.name();
            writeln!(
                text,
                "let c_{name}: ({name}, bool);\nlet p_{name}: *const {name};\n\
                 let q_{name}: *mut {name};\nlet r_{name}: &'static mut {name};\n\
                 let a_{name}: [{name}; 3];\nlet d_{name}: {name};\n\
                 let e_{name}: Adt_{name};\nlet f_{name}: *mut {name};"
            )
            .unwrap();
        }
        writeln!(text, "let i: usize;\nlet u: ();").unwrap();
        for block in 0..function.blocks.len() {
            if block == 0 {
                writeln!(text, "{{").unwrap();
                let declared = function.integers.iter().enumerate();
                for (local, (ty, initial)) in declared.skip(function.parameters()) {
                    writeln!(text, "x{local} = {};", ty.literal(ty.wrap(*initial))).unwrap();
                }
                for (local, initial) in function.booleans.iter().enumerate() {
                    writeln!(text, "b{local} = {initial};").unwrap();
                }
            } else {
                writeln!(text, "bb{block} = {{").unwrap();
            }
            for statement in &function.blocks[block].statements {
                print_statement(text, function, statement);
            }
            self.print_flow(text, index, block);
            writeln!(text, "}}").unwrap();
        }
        let mut exit = 0;
        for local in 0..function.integers.len() {
            writeln!(
                text,
                "exit{exit} = {{\nCall(u = show(x{local}), ReturnTo(exit{}), UnwindUnreachable())\n}}",
                exit + 1
            )
            .unwrap();
            exit += 1;
        }
        for local in 0..function.booleans.len() {
            writeln!(
                text,
                "exit{exit} = {{\nCall(u = show(b{local}), ReturnTo(exit{}), UnwindUnreachable())\n}}",
                exit + 1
            )
            .unwrap();
            exit += 1;
        }
        writeln!(
            text,
            "exit{exit} = {{\nRET = x{};\nReturn()\n}}\n}}\n}}\n",
            function.result()
        )
        .unwrap();
    }

    fn print_flow(&self, text: &mut String, function: usize, block: usize) {
        let current = &self.functions[function];
        match self.flow(function, block) {
            Flow::Goto(target) => writeln!(text, "Goto(bb{target})").unwrap(),
            Flow::Switch {
                on,
                pattern,
                high,
                arms,
                otherwise,
            } => {
                let ty = current.integers[on].0;
                let name = ty.name();
                let operator = if high { "|" } else { "&" };
                writeln!(text, "d_{name} = x{on} {operator} {};", ty.literal(pattern)).unwrap();
                writeln!(text, "match d_{name} {{").unwrap();
                for (value, target) in arms {
                    writeln!(text, "{value} => bb{target},").unwrap();
                }
                writeln!(text, "_ => bb{otherwise}\n}}").unwrap();
            }
            Flow::Branch {
                on,
                when,
                target,
                otherwise,
            } => writeln!(
                text,
                "match b{on} {{\n{when} => bb{target},\n_ => bb{otherwise}\n}}"
            )
            .unwrap(),
            Flow::Call {
                dest,
                callee,
                arguments,
                target,
            } => {
                let signature = &self.functions[callee];
                let arguments: Vec<String> = arguments
                    .iter()
                    .enumerate()
                    .map(|(index, argument)| argument.print(signature.integers[index].0))
                    .collect();
                writeln!(
                    text,
                    "Call(x{dest} = fn{callee}({}), ReturnTo(bb{target}), UnwindUnreachable())",
                    arguments.join(", ")
                )
                .unwrap();
            }
            Flow::Return => writeln!(text, "Goto(exit0)").unwrap(),
        }
    }

    pub fn expected(&self) -> Option<String> {
        let entry = &self.functions[0];
        let arguments = (0..entry.parameters())
            .map(|index| entry.integers[index].0.wrap(self.arguments[index]))
            .collect();
        let mut output = String::new();
        let mut fuel = 2000;
        let result = self.run(0, arguments, &mut output, &mut fuel)?;
        writeln!(output, "{}", entry.ty(entry.result).display(result)).unwrap();
        Some(output)
    }

    fn run(
        &self,
        index: usize,
        arguments: Vec<u128>,
        output: &mut String,
        fuel: &mut u32,
    ) -> Option<u128> {
        let function = &self.functions[index];
        let mut integers: Vec<u128> = function
            .integers
            .iter()
            .enumerate()
            .map(|(local, (ty, initial))| match arguments.get(local) {
                Some(argument) => *argument,
                None => ty.wrap(*initial),
            })
            .collect();
        let mut booleans = function.booleans.clone();
        let mut block = 0;
        loop {
            *fuel = fuel.checked_sub(1)?;
            for statement in &function.blocks[block].statements {
                execute(function, statement, &mut integers, &mut booleans)?;
            }
            block = match self.flow(index, block) {
                Flow::Goto(target) => target,
                Flow::Switch {
                    on,
                    pattern,
                    high,
                    arms,
                    otherwise,
                } => {
                    let value = if high {
                        integers[on] | pattern
                    } else {
                        integers[on] & pattern
                    };
                    arms.iter()
                        .find(|(arm, _)| *arm == value)
                        .map_or(otherwise, |(_, target)| *target)
                }
                Flow::Branch {
                    on,
                    when,
                    target,
                    otherwise,
                } => {
                    if booleans[on] == when {
                        target
                    } else {
                        otherwise
                    }
                }
                Flow::Call {
                    dest,
                    callee,
                    arguments,
                    target,
                } => {
                    let values = arguments
                        .iter()
                        .map(|argument| argument.value(&integers))
                        .collect();
                    integers[dest] = self.run(callee, values, output, fuel)?;
                    target
                }
                Flow::Return => break,
            };
        }
        for (local, (ty, _)) in function.integers.iter().enumerate() {
            writeln!(output, "{}", ty.display(integers[local])).unwrap();
        }
        for value in &booleans {
            writeln!(output, "{value}").unwrap();
        }
        Some(integers[function.result()])
    }
}

fn print_statement(text: &mut String, function: &Function, statement: &Statement) {
    match statement {
        Statement::Arithmetic {
            dest,
            op,
            left,
            right,
        } => {
            let dest = function.integer(*dest);
            let ty = function.integers[dest].0;
            writeln!(
                text,
                "x{dest} = {} {} {};",
                function.operand(ty, left).print(ty),
                op.symbol(),
                function.operand(ty, right).print(ty)
            )
        }
        Statement::Shift {
            dest,
            left,
            amount,
            leftward,
        } => {
            let dest = function.integer(*dest);
            let ty = function.integers[dest].0;
            writeln!(
                text,
                "x{dest} = {} {} x{};",
                function.operand(ty, left).print(ty),
                if *leftward { "<<" } else { ">>" },
                function.integer(*amount)
            )
        }
        Statement::Not { dest, value } => {
            let dest = function.integer(*dest);
            let ty = function.integers[dest].0;
            writeln!(
                text,
                "x{dest} = !{};",
                function.operand(ty, value).print(ty)
            )
        }
        Statement::Negate { dest, value } => {
            let dest = function.integer(*dest);
            let ty = function.integers[dest].0;
            let operator = if ty.signed() { "-" } else { "!" };
            writeln!(
                text,
                "x{dest} = {operator}{};",
                function.operand(ty, value).print(ty)
            )
        }
        Statement::Cast { dest, source } => {
            let dest = function.integer(*dest);
            let source = function.integer(*source);
            let ty = function.integers[dest].0;
            if function.integers[source].0 == ty {
                writeln!(text, "x{dest} = x{source};")
            } else {
                writeln!(text, "x{dest} = x{source} as {};", ty.name())
            }
        }
        Statement::Compare {
            dest,
            op,
            like,
            left,
            right,
        } => {
            let ty = function.ty(*like);
            writeln!(
                text,
                "b{} = {} {} {};",
                function.boolean(*dest),
                function.operand(ty, left).print(ty),
                op.symbol(),
                function.operand(ty, right).print(ty)
            )
        }
        Statement::Flip { dest, source } => writeln!(
            text,
            "b{} = !b{};",
            function.boolean(*dest),
            function.boolean(*source)
        ),
        Statement::Widen { dest, source } => {
            let dest = function.integer(*dest);
            writeln!(
                text,
                "x{dest} = b{} as {};",
                function.boolean(*source),
                function.integers[dest].0.name()
            )
        }
        Statement::Checked {
            dest,
            flag,
            op,
            left,
            right,
        } => {
            let dest = function.integer(*dest);
            let ty = function.integers[dest].0;
            let name = ty.name();
            writeln!(
                text,
                "c_{name} = Checked({} {} {});\nx{dest} = c_{name}.0;\nb{} = c_{name}.1;",
                function.operand(ty, left).print(ty),
                op.symbol(),
                function.operand(ty, right).print(ty),
                function.boolean(*flag)
            )
        }
        Statement::Through { dest, via, value } => {
            let dest = function.integer(*dest);
            let ty = function.integers[dest].0;
            let name = ty.name();
            let value = function.operand(ty, value).print(ty);
            match via {
                Via::ConstPointer => writeln!(
                    text,
                    "p_{name} = core::ptr::addr_of!(x{dest});\n(*p_{name}) = {value};"
                ),
                Via::MutPointer => writeln!(
                    text,
                    "q_{name} = core::ptr::addr_of_mut!(x{dest});\n(*q_{name}) = {value};"
                ),
                Via::MutReference => {
                    writeln!(text, "r_{name} = &mut x{dest};\n(*r_{name}) = {value};")
                }
            }
        }
        Statement::Element {
            dest,
            elements,
            index,
        } => {
            let dest = function.integer(*dest);
            let ty = function.integers[dest].0;
            let name = ty.name();
            let elements: Vec<String> = elements
                .iter()
                .map(|element| function.operand(ty, element).print(ty))
                .collect();
            writeln!(
                text,
                "a_{name} = [{}];\ni = {}_usize;\nx{dest} = a_{name}[i];",
                elements.join(", "),
                index % 3
            )
        }
        Statement::Variant {
            dest,
            first,
            second,
        } => {
            let dest = function.integer(*dest);
            let ty = function.integers[dest].0;
            let name = ty.name();
            let field = format!("Field::<{name}>(Variant(e_{name}, 1), 0)");
            writeln!(
                text,
                "e_{name} = Adt_{name}::Variant1 {{ fld0: {}, fld1: 7_u8 }};\n\
                 f_{name} = core::ptr::addr_of_mut!(place!({field}));\n\
                 place!({field}) = {};\n(*f_{name}) = {field};\nx{dest} = (*f_{name});",
                function.operand(ty, first).print(ty),
                function.operand(ty, second).print(ty)
            )
        }
    }
    .unwrap();
}

fn execute(
    function: &Function,
    statement: &Statement,
    integers: &mut [u128],
    booleans: &mut [bool],
) -> Option<()> {
    match statement {
        Statement::Arithmetic {
            dest,
            op,
            left,
            right,
        } => {
            let dest = function.integer(*dest);
            let ty = function.integers[dest].0;
            let left = function.operand(ty, left).value(integers);
            let right = function.operand(ty, right).value(integers);
            integers[dest] = arithmetic(ty, *op, left, right)?;
        }
        Statement::Shift {
            dest,
            left,
            amount,
            leftward,
        } => {
            let dest = function.integer(*dest);
            let ty = function.integers[dest].0;
            let left = function.operand(ty, left).value(integers);
            let amount = (integers[function.integer(*amount)] as u32) % ty.bits();
            integers[dest] = ty.wrap(if *leftward {
                left << amount
            } else if ty.signed() {
                (ty.signed_value(left) >> amount) as u128
            } else {
                left >> amount
            });
        }
        Statement::Not { dest, value } => {
            let dest = function.integer(*dest);
            let ty = function.integers[dest].0;
            integers[dest] = ty.wrap(!function.operand(ty, value).value(integers));
        }
        Statement::Negate { dest, value } => {
            let dest = function.integer(*dest);
            let ty = function.integers[dest].0;
            let value = function.operand(ty, value).value(integers);
            integers[dest] = ty.wrap(if ty.signed() {
                value.wrapping_neg()
            } else {
                !value
            });
        }
        Statement::Cast { dest, source } => {
            let dest = function.integer(*dest);
            let source = function.integer(*source);
            integers[dest] = function.integers[dest]
                .0
                .wrap(function.integers[source].0.extend(integers[source]));
        }
        Statement::Compare {
            dest,
            op,
            like,
            left,
            right,
        } => {
            let ty = function.ty(*like);
            let left = function.operand(ty, left).value(integers);
            let right = function.operand(ty, right).value(integers);
            let ordering = if ty.signed() {
                ty.signed_value(left).cmp(&ty.signed_value(right))
            } else {
                left.cmp(&right)
            };
            booleans[function.boolean(*dest)] = match op {
                Comparison::Eq => ordering.is_eq(),
                Comparison::Ne => ordering.is_ne(),
                Comparison::Lt => ordering.is_lt(),
                Comparison::Le => ordering.is_le(),
                Comparison::Gt => ordering.is_gt(),
                Comparison::Ge => ordering.is_ge(),
            };
        }
        Statement::Flip { dest, source } => {
            booleans[function.boolean(*dest)] = !booleans[function.boolean(*source)];
        }
        Statement::Widen { dest, source } => {
            integers[function.integer(*dest)] = u128::from(booleans[function.boolean(*source)]);
        }
        Statement::Checked {
            dest,
            flag,
            op,
            left,
            right,
        } => {
            let dest = function.integer(*dest);
            let ty = function.integers[dest].0;
            let left = function.operand(ty, left).value(integers);
            let right = function.operand(ty, right).value(integers);
            let (value, overflow) = overflowing(ty, *op, left, right);
            integers[dest] = value;
            booleans[function.boolean(*flag)] = overflow;
        }
        Statement::Through { dest, value, .. } => {
            let dest = function.integer(*dest);
            let ty = function.integers[dest].0;
            integers[dest] = function.operand(ty, value).value(integers);
        }
        Statement::Element {
            dest,
            elements,
            index,
        } => {
            let dest = function.integer(*dest);
            let ty = function.integers[dest].0;
            integers[dest] = function.operand(ty, &elements[index % 3]).value(integers);
        }
        Statement::Variant { dest, second, .. } => {
            let dest = function.integer(*dest);
            let ty = function.integers[dest].0;
            integers[dest] = function.operand(ty, second).value(integers);
        }
    }
    Some(())
}

fn arithmetic(ty: Ty, op: Arithmetic, left: u128, right: u128) -> Option<u128> {
    let value = match op {
        Arithmetic::Add => left.wrapping_add(right),
        Arithmetic::Sub => left.wrapping_sub(right),
        Arithmetic::Mul => left.wrapping_mul(right),
        Arithmetic::And => left & right,
        Arithmetic::Or => left | right,
        Arithmetic::Xor => left ^ right,
        Arithmetic::Div | Arithmetic::Rem if ty.signed() => {
            let (left, right) = (ty.signed_value(left), ty.signed_value(right));
            let minimum = ty.signed_value(1 << (ty.bits() - 1));
            if right == 0 || (right == -1 && left == minimum) {
                return None;
            }
            (if matches!(op, Arithmetic::Div) {
                left / right
            } else {
                left % right
            }) as u128
        }
        Arithmetic::Div => left.checked_div(right)?,
        Arithmetic::Rem => left.checked_rem(right)?,
    };
    Some(ty.wrap(value))
}

fn overflowing(ty: Ty, op: Overflowing, left: u128, right: u128) -> (u128, bool) {
    if ty.signed() {
        let (left, right) = (ty.signed_value(left), ty.signed_value(right));
        let (wide, overflow) = match op {
            Overflowing::Add => left.overflowing_add(right),
            Overflowing::Sub => left.overflowing_sub(right),
            Overflowing::Mul => left.overflowing_mul(right),
        };
        let value = ty.wrap(wide as u128);
        (value, overflow || ty.signed_value(value) != wide)
    } else {
        let (wide, overflow) = match op {
            Overflowing::Add => left.overflowing_add(right),
            Overflowing::Sub => left.overflowing_sub(right),
            Overflowing::Mul => left.overflowing_mul(right),
        };
        let value = ty.wrap(wide);
        (value, overflow || value != wide)
    }
}

fn pick() -> impl Strategy<Value = usize> {
    0usize..24
}

fn operand() -> impl Strategy<Value = Operand> {
    prop_oneof![
        3 => pick().prop_map(Operand::Local),
        1 => any::<u128>().prop_map(Operand::Constant),
        1 => (0u128..5).prop_map(Operand::Constant),
        1 => (0u128..5).prop_map(|distance| Operand::Constant(u128::MAX - distance)),
    ]
}

fn statement() -> impl Strategy<Value = Statement> {
    let arithmetic = prop_oneof![
        Just(Arithmetic::Add),
        Just(Arithmetic::Sub),
        Just(Arithmetic::Mul),
        Just(Arithmetic::Div),
        Just(Arithmetic::Rem),
        Just(Arithmetic::And),
        Just(Arithmetic::Or),
        Just(Arithmetic::Xor),
    ];
    let comparison = prop_oneof![
        Just(Comparison::Eq),
        Just(Comparison::Ne),
        Just(Comparison::Lt),
        Just(Comparison::Le),
        Just(Comparison::Gt),
        Just(Comparison::Ge),
    ];
    let overflowing = prop_oneof![
        Just(Overflowing::Add),
        Just(Overflowing::Sub),
        Just(Overflowing::Mul),
    ];
    let via = prop_oneof![
        Just(Via::ConstPointer),
        Just(Via::MutPointer),
        Just(Via::MutReference),
    ];
    prop_oneof![
        4 => (pick(), arithmetic, operand(), operand()).prop_map(|(dest, op, left, right)| {
            Statement::Arithmetic { dest, op, left, right }
        }),
        2 => (pick(), operand(), pick(), any::<bool>()).prop_map(
            |(dest, left, amount, leftward)| Statement::Shift { dest, left, amount, leftward }
        ),
        1 => (pick(), operand()).prop_map(|(dest, value)| Statement::Not { dest, value }),
        1 => (pick(), operand()).prop_map(|(dest, value)| Statement::Negate { dest, value }),
        2 => (pick(), pick()).prop_map(|(dest, source)| Statement::Cast { dest, source }),
        2 => (pick(), comparison, pick(), operand(), operand()).prop_map(
            |(dest, op, like, left, right)| Statement::Compare { dest, op, like, left, right }
        ),
        1 => (pick(), pick()).prop_map(|(dest, source)| Statement::Flip { dest, source }),
        1 => (pick(), pick()).prop_map(|(dest, source)| Statement::Widen { dest, source }),
        2 => (pick(), pick(), overflowing, operand(), operand()).prop_map(
            |(dest, flag, op, left, right)| Statement::Checked { dest, flag, op, left, right }
        ),
        2 => (pick(), via, operand()).prop_map(|(dest, via, value)| {
            Statement::Through { dest, via, value }
        }),
        1 => (pick(), [operand(), operand(), operand()], pick()).prop_map(
            |(dest, elements, index)| Statement::Element { dest, elements, index }
        ),
        2 => (pick(), operand(), operand()).prop_map(|(dest, first, second)| {
            Statement::Variant { dest, first, second }
        }),
    ]
}

fn terminator() -> impl Strategy<Value = Terminator> {
    prop_oneof![
        2 => pick().prop_map(|target| Terminator::Goto { target }),
        3 => (pick(), any::<bool>(), vec((0u8..8, pick()), 1..4), pick()).prop_map(
            |(on, high, arms, otherwise)| Terminator::Switch { on, high, arms, otherwise }
        ),
        2 => (pick(), any::<bool>(), pick(), pick()).prop_map(
            |(on, when, target, otherwise)| Terminator::Branch { on, when, target, otherwise }
        ),
        3 => (pick(), pick(), vec(operand(), 0..6), pick()).prop_map(
            |(dest, callee, arguments, target)| Terminator::Call {
                dest,
                callee,
                arguments,
                target
            }
        ),
        1 => Just(Terminator::Return),
    ]
}

fn function() -> impl Strategy<Value = Function> {
    let block = (vec(statement(), 0..5), terminator()).prop_map(|(statements, terminator)| Block {
        statements,
        terminator,
    });
    (
        pick(),
        vec(
            (proptest::sample::select(Ty::ALL.to_vec()), any::<u128>()),
            1..6,
        ),
        vec(any::<bool>(), 1..3),
        pick(),
        vec(block, 1..6),
    )
        .prop_map(
            |(parameters, integers, booleans, result, blocks)| Function {
                parameters,
                integers,
                booleans,
                result,
                blocks,
            },
        )
}

pub fn program() -> impl Strategy<Value = Program> {
    (vec(function(), 1..4), any::<[u128; 6]>()).prop_map(|(functions, arguments)| Program {
        functions,
        arguments,
    })
}

pub fn defined_program() -> impl Strategy<Value = (Program, String)> {
    program().prop_filter_map("undefined behavior or no termination", |program| {
        let expected = program.expected()?;
        Some((program, expected))
    })
}

pub fn cases(variable: &str, default: u32) -> u32 {
    std::env::var(variable)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

static COUNTER: AtomicUsize = AtomicUsize::new(0);

pub fn compile_and_run(source: &str, optimize: bool, unstable: bool) -> String {
    let directory = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "unmir-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&directory).unwrap();
    let input = directory.join("main.rs");
    let binary = directory.join("main");
    std::fs::write(&input, source).unwrap();
    let rustc = std::env::var_os("UNMIR_RUSTC").unwrap_or_else(|| "rustc".into());
    let mut compiler = Command::new(rustc);
    compiler.args(["-A", "warnings", "-o"]);
    compiler.arg(&binary).arg(&input);
    if optimize {
        compiler.args(["-C", "opt-level=3"]);
    }
    if unstable {
        compiler.env("RUSTC_BOOTSTRAP", "1");
    } else {
        compiler.env_remove("RUSTC_BOOTSTRAP");
    }
    let compiled = compiler.output().unwrap();
    assert!(
        compiled.status.success(),
        "compilation failed:\n{}\n{source}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let ran = Command::new(&binary).output().unwrap();
    assert!(
        ran.status.success(),
        "program failed:\n{}\n{source}",
        String::from_utf8_lossy(&ran.stderr)
    );
    std::fs::remove_dir_all(&directory).unwrap();
    String::from_utf8(ran.stdout).unwrap()
}

pub const MIRI_TOOLCHAIN: &str = "nightly-2026-12-04";

static MIRI_SYSROOT: OnceLock<String> = OnceLock::new();

fn nightly(toolchain: &str, program: &str) -> Command {
    let mut command = Command::new("rustup");
    command.args(["run", toolchain, program]);
    for variable in ["RUSTFLAGS", "CARGO_TARGET_DIR", "LLVM_PROFILE_FILE"] {
        command.env_remove(variable);
    }
    command
}

pub fn run_under_miri(source: &str) -> String {
    let toolchain =
        std::env::var("UNMIR_MIRI_TOOLCHAIN").unwrap_or_else(|_| MIRI_TOOLCHAIN.to_string());
    let sysroot = MIRI_SYSROOT.get_or_init(|| {
        let setup = nightly(&toolchain, "cargo")
            .args(["miri", "setup", "--print-sysroot"])
            .output()
            .unwrap();
        assert!(
            setup.status.success(),
            "Miri is not available in `{toolchain}`:\n{}",
            String::from_utf8_lossy(&setup.stderr)
        );
        String::from_utf8(setup.stdout).unwrap().trim().to_string()
    });
    let directory = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "unmir-miri-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&directory).unwrap();
    let input = directory.join("main.rs");
    let source = source
        .replace("intrinsics::fmaf32", "intrinsics::fma")
        .replace("intrinsics::fmaf64", "intrinsics::fma");
    std::fs::write(&input, &source).unwrap();
    let ran = nightly(&toolchain, "miri")
        .args([
            "--sysroot",
            sysroot,
            "-A",
            "warnings",
            "-Zmiri-tree-borrows",
        ])
        .arg(&input)
        .current_dir(&directory)
        .output()
        .unwrap();
    assert!(
        ran.status.success(),
        "Miri rejected the program:\n{}\n{source}",
        String::from_utf8_lossy(&ran.stderr)
    );
    std::fs::remove_dir_all(&directory).unwrap();
    String::from_utf8(ran.stdout).unwrap()
}
