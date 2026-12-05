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
pub fn fn0(mut _1: usize,mut _2: u32,mut _3: u16,mut _4: i32,mut _5: i64) -> [isize; 7] {
mir! {
type RET = [isize; 7];
let _6: i32;
let _7: i32;
let _8: &'static mut [u16; 2];
let _9: ((&'static i128,), &'static mut *const &'static mut char, Adt40);
let _10: f64;
let _11: u8;
let _12: &'static Adt40;
let _13: &'static mut &'static mut u128;
let _14: isize;
let _15: [i16; 1];
let _16: bool;
let _17: *const *mut (isize, &'static i128);
let _18: bool;
let _19: u64;
let _20: ();
let _21: ();
{
_5 = (-32849399778174007068748179039957775007_i128) as i64;
_4 = -1410998277_i32;
_3 = 38575944531783399102987852371732815878_i128 as u16;
_1 = 3177866693586768337_usize | 16018402973307922566_usize;
_4 = (-315393694_i32) - (-1176497928_i32);
_2 = 2376522622_u32 ^ 2024784932_u32;
_6 = 85652736771978853132028457818330941452_i128 as i32;
_6 = (-112895104558577946755526841758240206454_i128) as i32;
_9.2 = Adt40::Variant1 { fld0: 18_i8,fld1: 15_isize };
RET = [(-9223372036854775808_isize),(-113_isize),9223372036854775807_isize,104_isize,120_isize,(-9223372036854775808_isize),(-77_isize)];
place!(Field::<i8>(Variant(_9.2, 1), 0)) = (-74_i8) * (-13_i8);
place!(Field::<i8>(Variant(_9.2, 1), 0)) = 88_i8;
place!(Field::<isize>(Variant(_9.2, 1), 1)) = (-9223372036854775808_isize);
_6 = _3 as i32;
_1 = _4 as usize;
_11 = 123448436329473928532699564143706601504_u128 as u8;
_3 = !43290_u16;
Goto(bb1)
}
bb1 = {
_11 = 172_u8 | 251_u8;
_7 = _4;
_2 = 2875228415_u32;
place!(Field::<i8>(Variant(_9.2, 1), 0)) = (-28_i8) * 15_i8;
_3 = !33350_u16;
_6 = !_7;
_5 = 7157153812033971435_i64;
_7 = _4 << _6;
_10 = 2226_i16 as f64;
_10 = 10051_i16 as f64;
_2 = 1046810977_u32 ^ 1062926019_u32;
_9.2 = Adt40::Variant0 { fld0: _4 };
place!(Field::<i32>(Variant(_9.2, 0), 0)) = true as i32;
_9.2 = Adt40::Variant0 { fld0: _6 };
place!(Field::<i32>(Variant(_9.2, 0), 0)) = _7 & _6;
_1 = !9590225707653573251_usize;
_5 = (-4928731833427335945_i64) ^ 4157729742562165033_i64;
_7 = Field::<i32>(Variant(_9.2, 0), 0);
_12 = &_9.2;
_1 = 3_usize;
Call(RET[_1] = fn1(Field::<i32>(Variant((*_12), 0), 0), Field::<i32>(Variant((*_12), 0), 0), Field::<i32>(Variant((*_12), 0), 0), Move(_12), _1, Field::<i32>(Variant((*_12), 0), 0)), ReturnTo(bb2), UnwindUnreachable())
}
bb2 = {
_4 = _7;
_2 = 3946534634_u32 ^ 3763082189_u32;
_15 = [(-11570_i16)];
_6 = _4 - Field::<i32>(Variant(_9.2, 0), 0);
_10 = 227707055747877916708733385120094759158_u128 as f64;
_9.2 = Adt40::Variant0 { fld0: _7 };
_14 = (-9223372036854775808_isize) >> _7;
_16 = true ^ false;
_3 = 40511_u16;
place!(Field::<i32>(Variant(_9.2, 0), 0)) = _7;
_15 = [9286_i16];
_2 = !285982688_u32;
_15 = [(-17110_i16)];
_11 = _3 as u8;
_12 = &_9.2;
_14 = (-47_isize);
place!(Field::<i32>(Variant(_9.2, 0), 0)) = _6 | _7;
_11 = 38_u8;
Goto(bb3)
}
bb3 = {
Call(_20 = dump_var(Move(_11), Move(_2), Move(_3), Move(_4)), ReturnTo(bb4), UnwindUnreachable())
}
bb4 = {
Call(_20 = dump_var(Move(_15), _21, _21, _21), ReturnTo(bb5), UnwindUnreachable())
}
bb5 = {
Return()
}

}
}
#[custom_mir(dialect = "runtime", phase = "initial")]
fn fn1(mut _1: i32,mut _2: i32,mut _3: i32,mut _4: &'static Adt40,mut _5: usize,mut _6: i32) -> isize {
mir! {
type RET = isize;
let _7: i32;
let _8: &'static Adt40;
let _9: *const &'static mut &'static mut (i32,);
let _10: *const Adt25;
let _11: u128;
let _12: f64;
let _13: *const *mut (isize, &'static i128);
let _14: f32;
let _15: i32;
let _16: isize;
let _17: u32;
let _18: isize;
let _19: i64;
let _20: &'static [isize; 7];
let _21: f64;
let _22: u32;
let _23: char;
let _24: bool;
let _25: char;
let _26: [i128; 6];
let _27: bool;
let _28: (&'static mut (u64,), [u64; 8], &'static mut &'static mut (i32,), isize);
let _29: bool;
let _30: (i32,);
let _31: (([u64; 8], Adt44, Adt38), &'static mut &'static mut u128);
let _32: ();
let _33: ();
{
RET = (-94_isize);
RET = 30685_i16 as isize;
_6 = _2 * _1;
_2 = _3 << _6;
_3 = (-111_i8) as i32;
_6 = !_2;
_5 = (-2047947988188099637_i64) as usize;
_3 = -_1;
_2 = _5 as i32;
_5 = 5695703718354306971_usize * 4334808840493046880_usize;
_2 = _6 * _6;
_3 = _2 + _2;
_5 = 3682350925293637774_u64 as usize;
_3 = !_2;
Goto(bb1)
}
bb1 = {
_1 = -_6;
_6 = !_3;
RET = 9223372036854775807_isize ^ (-9223372036854775808_isize);
_7 = _1 * _2;
_1 = _6 << _6;
_1 = _7 | _7;
RET = 74_isize;
_1 = _3 & _7;
Goto(bb2)
}
bb2 = {
_2 = _1;
_3 = _7 & _6;
_11 = !23200529492123860678460793445298201428_u128;
_5 = 2113196604602427073_usize + 4_usize;
_7 = _1 & _2;
_1 = _3;
_1 = _2 >> _7;
_11 = 226190282872721902173291621132855580821_u128 | 13923188806855168454964223303946635728_u128;
_1 = _3 - _2;
_2 = _3;
Goto(bb3)
}
bb3 = {
_7 = _3 | _3;
_3 = _1 * _1;
_11 = 183836625611608386128234355634505572948_u128 | 7101880362448479713988007954167321800_u128;
Call(_3 = fn2(RET, RET, RET, _2, _6, _1), ReturnTo(bb4), UnwindUnreachable())
}
bb4 = {
_7 = _2 & _1;
_11 = 211_u8 as u128;
_11 = 138700331331970961912105453715085649627_u128;
_2 = (-9_i8) as i32;
_12 = 151196022999970752084237982646900968219_i128 as f64;
_2 = _1;
_12 = _11 as f64;
_2 = _1 ^ _3;
_7 = _11 as i32;
_5 = 18273306844072928726_usize;
_5 = 1402849243441779310_usize + 4102782037876869950_usize;
_14 = _11 as f32;
_3 = _1 << _6;
_11 = _12 as u128;
_7 = _2 | _1;
_5 = 2_usize & 1_usize;
_7 = _1 | _3;
_15 = _2 >> _7;
_12 = 23842_i16 as f64;
_11 = 338293102670231452826344873270228124578_u128 | 333388003215441660028812661544217569067_u128;
Goto(bb5)
}
bb5 = {
_1 = _15;
_11 = (-28664_i16) as u128;
_11 = 338672273819281630878982700833966583248_u128;
_16 = RET;
_1 = _3 * _15;
_2 = -_1;
_18 = RET + _16;
_7 = _3;
_6 = _2 & _3;
_6 = -_2;
_18 = !_16;
_11 = !17682930674255886785912725991906466345_u128;
_2 = -_6;
_21 = RET as f64;
_7 = _2 + _3;
_1 = _5 as i32;
_7 = !_3;
_19 = -(-6114017392572232360_i64);
_7 = _6 + _15;
_19 = (-8467572313027646805_i64) & 866991681316961511_i64;
_15 = _6;
_5 = 7_usize;
_15 = _6 - _3;
_18 = RET & RET;
match _16 {
0 => bb1,
1 => bb2,
2 => bb4,
3 => bb6,
74 => bb8,
_ => bb7
}
}
bb6 = {
_2 = _1;
_3 = _7 & _6;
_11 = !23200529492123860678460793445298201428_u128;
_5 = 2113196604602427073_usize + 4_usize;
_7 = _1 & _2;
_1 = _3;
_1 = _2 >> _7;
_11 = 226190282872721902173291621132855580821_u128 | 13923188806855168454964223303946635728_u128;
_1 = _3 - _2;
_2 = _3;
Goto(bb3)
}
bb7 = {
_1 = -_6;
_6 = !_3;
RET = 9223372036854775807_isize ^ (-9223372036854775808_isize);
_7 = _1 * _2;
_1 = _6 << _6;
_1 = _7 | _7;
RET = 74_isize;
_1 = _3 & _7;
Goto(bb2)
}
bb8 = {
_18 = _16;
RET = _16 >> _15;
_7 = _15;
_22 = 2366424277_u32 * 3659546401_u32;
_17 = _22 | _22;
_2 = _15 >> _3;
_3 = _15 * _2;
_21 = -_12;
_17 = _22;
_11 = 122589896513711284463244840925654537029_u128;
_14 = (-26800_i16) as f32;
_18 = RET - RET;
Goto(bb9)
}
bb9 = {
Call(_32 = dump_var(Move(_17), Move(_16), Move(_11), Move(_5)), ReturnTo(bb10), UnwindUnreachable())
}
bb10 = {
Call(_32 = dump_var(Move(_19), Move(_22), _33, _33), ReturnTo(bb11), UnwindUnreachable())
}
bb11 = {
Return()
}

}
}
#[custom_mir(dialect = "runtime", phase = "initial")]
pub fn fn2(mut _1: isize,mut _2: isize,mut _3: isize,mut _4: i32,mut _5: i32,mut _6: i32) -> i32 {
mir! {
type RET = i32;
let _7: &'static mut Adt25;
let _8: i64;
let _9: i64;
let _10: i128;
let _11: char;
let _12: ();
let _13: ();
{
_1 = !_2;
_6 = _3 as i32;
RET = 5_usize as i32;
Goto(bb1)
}
bb1 = {
_4 = _5 ^ RET;
_6 = _4 * _4;
_4 = _6;
_4 = _5;
_5 = !_4;
RET = _4 | _4;
_8 = 4499830534449491500_i64 - (-2683435221492411976_i64);
_10 = (-27474753954334372677816501411474671139_i128) + 12901313921411989465029413465841668404_i128;
_6 = RET;
_1 = '\u{100420}' as isize;
_8 = 6517561190181913327_i64 ^ 7106839951059625106_i64;
_9 = _8 + _8;
RET = _5;
RET = 58116_u16 as i32;
Call(_5 = core::intrinsics::transmute(_4), ReturnTo(bb2), UnwindUnreachable())
}
bb2 = {
_2 = 14890680244450249626_usize as isize;
_3 = !_1;
RET = _6;
_3 = _6 as isize;
_9 = _8 ^ _8;
_8 = !_9;
_10 = 15937633884043113731969288669550707146_i128 - (-107084380464584440338721233810983860489_i128);
_10 = _3 as i128;
_8 = 1374858188_u32 as i64;
_10 = -(-97245826467861905487265100588882616936_i128);
_4 = !_6;
_2 = _3 + _3;
_8 = 234674223569588476262406293002785509516_u128 as i64;
_4 = RET << _2;
_9 = _8;
_2 = _3 >> _3;
Goto(bb3)
}
bb3 = {
Call(_12 = dump_var(Move(_5), Move(_10), Move(_3), Move(_8)), ReturnTo(bb4), UnwindUnreachable())
}
bb4 = {
Return()
}

}
}
pub fn main() {
                fn0(std::hint::black_box(2_usize), std::hint::black_box(3386265072_u32), std::hint::black_box(20482_u16), std::hint::black_box((-433021639_i32)), std::hint::black_box(5758083051335713939_i64));
                
                unsafe {
                    println!("hash: {}", H.finish());
                }
            
            }
#[derive(Debug)]
pub enum Adt25 {
Variant0{
fld0: u8,
fld1: f32,
fld2: i32,
fld3: i8,
fld4: u64,

},
Variant1{
fld0: u16,
fld1: u64,
fld2: u8,
fld3: (i32,),
fld4: i16,
fld5: i32,
fld6: f32,
fld7: i128,

},
Variant2{
fld0: i8,

}}
#[derive(Debug,Copy,Clone)]
pub struct Adt29 {
fld0: bool,
fld1: f32,
fld2: usize,
fld3: [isize; 7],
}
#[derive(Debug)]
pub enum Adt38 {
Variant0{
fld0: f64,
fld1: [i32; 7],

},
Variant1{
fld0: usize,
fld1: char,
fld2: isize,
fld3: *mut f32,

},
Variant2{
fld0: [i32; 7],
fld1: char,
fld2: isize,
fld3: i8,
fld4: u8,
fld5: Adt29,
fld6: [u64; 2],

}}
#[derive(Debug)]
pub enum Adt40 {
Variant0{
fld0: i32,

},
Variant1{
fld0: i8,
fld1: isize,

},
Variant2{
fld0: [isize; 7],
fld1: char,
fld2: Adt29,
fld3: usize,
fld4: f64,
fld5: [i32; 4],
fld6: Adt25,
fld7: [i32; 7],

}}
#[derive(Debug,Copy,Clone)]
pub struct Adt44 {
fld0: i16,
fld1: f64,
fld2: (i32,),
}
#[derive(Debug)]
pub struct Adt64 {
fld0: [u16; 2],
fld1: *mut u8,
fld2: f64,
fld3: u8,
}
#[derive(Debug)]
pub struct Adt76 {
fld0: [u64; 8],
fld1: [i128; 6],
fld2: u16,
fld3: [i32; 7],
}
#[derive(Debug)]
pub enum Adt81 {
Variant0{
fld0: *const u64,
fld1: Adt38,

},
Variant1{
fld0: u64,

},
Variant2{
fld0: (u64,),
fld1: [u16; 2],

},
Variant3{
fld0: u64,
fld1: char,
fld2: [u32; 5],
fld3: u32,
fld4: Adt44,
fld5: u16,
fld6: i64,
fld7: u128,

}}

