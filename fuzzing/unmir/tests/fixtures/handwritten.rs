#![feature(custom_mir, core_intrinsics)]
#![allow(unused_parens, unused_assignments, overflowing_literals)]
extern crate core;
use core::intrinsics::mir::*;

#[inline(never)]
fn show(value: impl core::fmt::Debug) {
    println!("{value:?}");
}

#[derive(Debug)]
pub struct Adt0 {
    fld0: u8,
    fld1: (i16, f32),
    fld2: [u32; 3],
}

#[derive(Debug)]
pub enum Adt1 {
    Variant0 { fld0: bool, fld1: Adt0 },
    Variant1 { fld0: i64, fld1: *mut i64 },
}

#[custom_mir(dialect = "runtime", phase = "initial")]
pub fn fn0(mut _1: i32, mut _2: u8, mut _3: char, mut _4: bool, mut _5: f64) -> u64 {
    mir! {
        type RET = u64;
        let _6: Adt0;
        let _7: Adt1;
        let _8: *const i32;
        let _9: *mut i32;
        let _10: &'static i32;
        let _11: &'static mut i32;
        let _12: (i32, bool);
        let _13: [u32; 3];
        let _14: usize;
        let _15: ();
        let _16: i64;
        let _17: (u8, (i16, f32));
        let _18: f32;
        let _19: u32;
        let _20: isize;
        let _21: *const u32;
        let _22: [u8; 4];
        let _23: Adt1;
        let _24: i128;
        let _25: *mut i64;
        let _26: *mut i64;
        let _27: *const *mut i32;
        let _28: &'static mut i64;
        let _30: i8;
        let _31: (i16, f32);
        {
            StorageLive(_6);
            _1 = _1 + 2147483647_i32;
            _1 = _1 * 3_i32;
            _1 = _1 - (-5_i32);
            _2 = _2 << _1;
            _2 = _2 >> 250_u8;
            _12 = Checked(_1 + 2147483647_i32);
            _4 = _12.1;
            _1 = _12.0 ^ 255_i32;
            _12 = Checked(_1 - 7_i32);
            _12 = Checked(_12.0 * 65536_i32);
            _1 = -_12.0;
            _1 = !_1;
            _16 = _1 as i64;
            _5 = _5 * 1.5_f64;
            _5 = _5 + 0.25_f64;
            _5 = _5 - 1.0_f64;
            _18 = _5 as f32;
            _18 = -_18;
            _18 = _18 / 3.0_f32;
            _19 = _18 as u32;
            _19 = _19 | 12_u32;
            _31 = (7_i16, _18);
            _13 = [_19, 2_u32, 3_u32];
            _6 = Adt0 { fld0: _2, fld1: Move(_31), fld2: _13 };
            _13 = _6.fld2;
            _14 = 1_usize;
            _19 = _13[_14];
            _13[_14] = _19 + 4294967295_u32;
            _6.fld1.0 = 9_i16;
            _17 = (_6.fld0, Move(_6.fld1));
            _6.fld1 = (11_i16, 0.5_f32);
            _8 = core::ptr::addr_of!(_1);
            (*_8) = (*_8) | 16_i32;
            _9 = core::ptr::addr_of_mut!(_1);
            (*_9) = (*_9) & 65535_i32;
            _27 = core::ptr::addr_of!(_9);
            _9 = (*_27);
            (*_9) = (*_9) + 1_i32;
            _10 = &_1;
            _16 = (*_10) as i64;
            _11 = &mut _1;
            (*_11) = (*_11) % 1000_i32;
            (*_11) = (*_11) / 3_i32;
            _4 = (*_11) >= 100_i32;
            _4 = _4 ^ true;
            _30 = (-128_i8);
            _30 = -_30;
            Goto(bb1)
        }
        bb1 = {
            Call(_15 = show(_1), ReturnTo(bb2), UnwindUnreachable())
        }
        bb2 = {
            _25 = core::ptr::addr_of_mut!(_16);
            _7 = Adt1::Variant1 { fld0: _16, fld1: _25 };
            place!(Field::<i64>(Variant(_7, 1), 0)) = Field::<i64>(Variant(_7, 1), 0) + 1_i64;
            _25 = Field::<*mut i64>(Variant(_7, 1), 1);
            (*_25) = Field::<i64>(Variant(_7, 1), 0) * 2_i64;
            _26 = core::ptr::addr_of_mut!(place!(Field::<i64>(Variant(_7, 1), 0)));
            (*_26) = (*_26) - 3_i64;
            place!(Field::<i64>(Variant(_7, 1), 0)) = Field::<i64>(Variant(_7, 1), 0) + 5_i64;
            (*_26) = (*_26) + 1_i64;
            _28 = &mut place!(Field::<i64>(Variant(_7, 1), 0));
            (*_28) = (*_28) << 2_u8;
            _16 = _16 + Field::<i64>(Variant(_7, 1), 0);
            _23 = Adt1::Variant0 { fld0: _4, fld1: Move(_6) };
            _2 = Field::<Adt0>(Variant(_23, 0), 1).fld0;
            place!(Field::<Adt0>(Variant(_23, 0), 1)).fld2[_14] = 77_u32;
            _19 = Field::<Adt0>(Variant(_23, 0), 1).fld2[_14];
            _21 = core::ptr::addr_of!(place!(Field::<Adt0>(Variant(_23, 0), 1)).fld2[_14]);
            _19 = _19 + (*_21);
            _2 = _2 & 4_u8;
            match _2 {
                0 => bb3,
                4 => bb4,
                _ => bb5
            }
        }
        bb3 = {
            _20 = 0_isize;
            _24 = 1_i128;
            Goto(bb6)
        }
        bb4 = {
            _20 = 2_isize;
            _24 = (-1_i128);
            Goto(bb6)
        }
        bb5 = {
            Unreachable()
        }
        bb6 = {
            _24 = _24 * 3_i128;
            _20 = _20 + 1_isize;
            match _20 {
                5 => bb7,
                _ => bb6
            }
        }
        bb7 = {
            Call(_15 = show(_24), ReturnTo(bb8), UnwindUnreachable())
        }
        bb8 = {
            match _3 {
                'a' => bb9,
                _ => bb10
            }
        }
        bb9 = {
            _3 = 'z';
            _20 = (-1_isize);
            Goto(bb11)
        }
        bb10 = {
            _3 = 'q';
            _20 = (-2_isize);
            Goto(bb11)
        }
        bb11 = {
            match _20 {
                18446744073709551615 => bb12,
                18446744073709551614 => bb13,
                _ => bb5
            }
        }
        bb12 = {
            _19 = _19 + 1000_u32;
            Goto(bb13)
        }
        bb13 = {
            match _4 {
                false => bb14,
                _ => bb15
            }
        }
        bb14 = {
            _19 = _19 + 500000_u32;
            Goto(bb15)
        }
        bb15 = {
            Call(_19 = core::intrinsics::bswap(_19), ReturnTo(bb16), UnwindUnreachable())
        }
        bb16 = {
            Call(_22 = core::intrinsics::transmute(_19), ReturnTo(bb17), UnwindUnreachable())
        }
        bb17 = {
            Call(_5 = core::intrinsics::fmaf64(_5, 2.0_f64, 0.25_f64), ReturnTo(bb18), UnwindUnreachable())
        }
        bb18 = {
            _14 = 0_usize;
            _21 = core::ptr::addr_of!(_13[_14]);
            Call(_21 = core::intrinsics::arith_offset(_21, 2_isize), ReturnTo(bb19), UnwindUnreachable())
        }
        bb19 = {
            _19 = _19 ^ (*_21);
            Call(_17 = fn1(Move(_23), _17.0, _8), ReturnTo(bb20), UnwindUnreachable())
        }
        bb20 = {
            Call(_15 = show(Move(_17)), ReturnTo(bb21), UnwindUnreachable())
        }
        bb21 = {
            Call(_15 = show(_22), ReturnTo(bb22), UnwindUnreachable())
        }
        bb22 = {
            Call(_15 = show(_13), ReturnTo(bb23), UnwindUnreachable())
        }
        bb23 = {
            Call(_15 = show(_5), ReturnTo(bb24), UnwindUnreachable())
        }
        bb24 = {
            Call(_15 = show(_3), ReturnTo(bb25), UnwindUnreachable())
        }
        bb25 = {
            Call(_15 = show(Field::<i64>(Variant(_7, 1), 0)), ReturnTo(bb26), UnwindUnreachable())
        }
        bb26 = {
            Call(_15 = show(_30), ReturnTo(bb27), UnwindUnreachable())
        }
        bb27 = {
            StorageDead(_6);
            RET = _19 as u64;
            RET = RET + 18446744073709551615_u64;
            Return()
        }
    }
}

#[custom_mir(dialect = "runtime", phase = "initial")]
pub fn fn1(mut _1: Adt1, mut _2: u8, mut _3: *const i32) -> (u8, (i16, f32)) {
    mir! {
        type RET = (u8, (i16, f32));
        let _4: Adt0;
        let _5: i32;
        let _6: ();
        {
            _4 = Move(Field::<Adt0>(Variant(_1, 0), 1));
            _5 = (*_3);
            _5 = _5 >> 1_i32;
            RET.0 = _4.fld0 + _2;
            RET.1 = Move(_4.fld1);
            RET.1.0 = RET.1.0 * 300_i16;
            Call(_6 = show(_5), ReturnTo(bb1), UnwindUnreachable())
        }
        bb1 = {
            Call(_6 = show(Move(_4.fld2)), ReturnTo(bb2), UnwindUnreachable())
        }
        bb2 = {
            Return()
        }
    }
}

pub fn main() {
    show(fn0(
        std::hint::black_box(123456789_i32),
        std::hint::black_box(200_u8),
        std::hint::black_box('a'),
        std::hint::black_box(true),
        std::hint::black_box(2.5_f64),
    ));
}
