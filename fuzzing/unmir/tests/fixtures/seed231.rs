#![recursion_limit = "1024"]
    #![feature(custom_mir, core_intrinsics)]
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
pub fn fn0(mut _1: bool,mut _2: char,mut _3: isize,mut _4: i8,mut _5: i16,mut _6: i32,mut _7: i64,mut _8: u128,mut _9: usize,mut _10: u8,mut _11: u16,mut _12: u64) -> f32 {
mir! {
type RET = f32;
let _13: char;
let _14: *const &'static *const &'static i32;
let _15: u8;
let _16: char;
let _17: *const [isize; 2];
let _18: ();
let _19: ();
{
_11 = !11100_u16;
_4 = 109721639401791367834503049592947170896_i128 as i8;
_8 = 100612976096056210982139850813969271862_u128 << _11;
_7 = _11 as i64;
_6 = (-1793213908_i32) + (-409513760_i32);
_5 = (-8640_i16) | 21039_i16;
_10 = 113_u8 >> _8;
_13 = '\u{1520e}';
_2 = _13;
_4 = -(-27_i8);
_7 = !5690337450680881548_i64;
_9 = 178369716810218982_usize;
RET = _6 as f32;
_8 = 3810598092_u32 as u128;
_15 = _10 << _10;
_13 = _2;
_5 = _13 as i16;
_7 = (-2453483555953501062_i64);
_12 = 9599035661233300600_u64;
_16 = _13;
_11 = 4859_u16;
_6 = true as i32;
_12 = 8746830131988445746_u64 & 4809948171352436399_u64;
RET = _6 as f32;
_1 = !true;
_3 = (-71_isize) | (-9223372036854775808_isize);
Goto(bb1)
}
bb1 = {
_3 = (-9223372036854775808_isize) - 9223372036854775807_isize;
RET = _15 as f32;
_10 = _15 * _15;
_15 = !_10;
_3 = 127_isize - (-9223372036854775808_isize);
RET = _10 as f32;
_2 = _13;
_2 = _16;
_13 = _2;
_2 = _16;
_3 = !(-9223372036854775808_isize);
_2 = _13;
_13 = _16;
_15 = _10;
_2 = _16;
_4 = -(-37_i8);
_1 = true | true;
_3 = (-6864692051032814800210950555115740992_i128) as isize;
_10 = _15;
_3 = _6 as isize;
_7 = -(-8064165602775493511_i64);
_4 = 37_i8 & 7_i8;
_7 = _3 as i64;
_3 = (-9223372036854775808_isize) + (-12_isize);
_16 = _2;
_9 = _5 as usize;
Goto(bb2)
}
bb2 = {
Call(_18 = dump_var(Move(_13), Move(_9), Move(_3), Move(_4)), ReturnTo(bb3), UnwindUnreachable())
}
bb3 = {
Call(_18 = dump_var(Move(_10), Move(_6), Move(_15), _19), ReturnTo(bb4), UnwindUnreachable())
}
bb4 = {
Return()
}

}
}
pub fn main() {
                fn0(std::hint::black_box(true), std::hint::black_box('\u{dfb15}'), std::hint::black_box((-9223372036854775808_isize)), std::hint::black_box(111_i8), std::hint::black_box((-17446_i16)), std::hint::black_box(1397231431_i32), std::hint::black_box((-1005285484243530266_i64)), std::hint::black_box(291221954345675754702386443567585781817_u128), std::hint::black_box(2_usize), std::hint::black_box(188_u8), std::hint::black_box(43461_u16), std::hint::black_box(15969985975897687093_u64));
                
                unsafe {
                    println!("hash: {}", H.finish());
                }
            
            }
#[derive(Debug)]
pub struct Adt20 {
fld0: u8,
fld1: u32,
fld2: i128,
fld3: i32,
}
#[derive(Debug)]
pub enum Adt25 {
Variant0{
fld0: u64,
fld1: char,
fld2: u128,
fld3: i8,
fld4: u8,
fld5: f32,
fld6: Adt20,
fld7: u32,

},
Variant1{
fld0: i128,
fld1: u128,
fld2: *mut i32,
fld3: usize,
fld4: u32,

},
Variant2{
fld0: isize,

},
Variant3{
fld0: bool,
fld1: u32,
fld2: *mut i32,
fld3: i8,
fld4: Adt20,
fld5: [u16; 8],

}}
#[derive(Debug)]
pub enum Adt26 {
Variant0{
fld0: u128,

},
Variant1{
fld0: u16,
fld1: i8,

}}
#[derive(Debug)]
pub enum Adt29 {
Variant0{
fld0: u8,
fld1: f64,

},
Variant1{
fld0: Adt26,
fld1: f64,
fld2: isize,
fld3: [u16; 8],
fld4: f32,

}}
#[derive(Debug)]
pub struct Adt45 {
fld0: [usize; 8],
fld1: i128,
fld2: (u32,),
fld3: [i16; 6],
fld4: u64,
fld5: u128,
fld6: f64,
}
#[derive(Debug)]
pub enum Adt67 {
Variant0{
fld0: [usize; 8],
fld1: *mut Adt26,
fld2: *const f64,

},
Variant1{
fld0: *const f64,
fld1: u32,
fld2: isize,

}}
#[derive(Debug)]
pub enum Adt71 {
Variant0{
fld0: bool,
fld1: Adt45,

},
Variant1{
fld0: *const bool,

},
Variant2{
fld0: (bool,),
fld1: u32,
fld2: *const bool,
fld3: (i32, f64),
fld4: [i8; 3],

},
Variant3{
fld0: [i8; 3],
fld1: [isize; 2],
fld2: u32,
fld3: (u32,),
fld4: Adt45,

}}
#[derive(Debug)]
pub enum Adt80 {
Variant0{
fld0: [i16; 6],
fld1: [i8; 3],
fld2: isize,
fld3: i8,
fld4: usize,
fld5: u8,
fld6: [u16; 8],
fld7: *const f64,

},
Variant1{
fld0: i16,
fld1: *mut i32,

}}

