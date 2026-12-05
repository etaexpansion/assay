use syn::{Lit, Type};

pub(crate) struct Integer {
    pub(crate) bits: u32,
    pub(crate) unsigned: &'static str,
}

pub(crate) fn name(ty: &Type) -> Option<String> {
    match ty {
        Type::Path(path) => path.path.get_ident().map(ToString::to_string),
        _ => None,
    }
}

pub(crate) fn integer(ty: &Type) -> Option<Integer> {
    let (bits, unsigned) = match name(ty)?.as_str() {
        "i8" | "u8" => (8, "u8"),
        "i16" | "u16" => (16, "u16"),
        "i32" | "u32" => (32, "u32"),
        "i64" | "u64" => (64, "u64"),
        "i128" | "u128" => (128, "u128"),
        "isize" | "usize" => (64, "usize"),
        _ => return None,
    };
    Some(Integer { bits, unsigned })
}

pub(crate) fn switchable(ty: &Type) -> Option<Integer> {
    match name(ty)?.as_str() {
        "bool" => Some(Integer {
            bits: 8,
            unsigned: "u8",
        }),
        "char" => Some(Integer {
            bits: 32,
            unsigned: "u32",
        }),
        _ => integer(ty),
    }
}

pub(crate) fn pointee(ty: &Type) -> Option<&Type> {
    match ty {
        Type::Ptr(pointer) => Some(&pointer.elem),
        Type::Reference(reference) => Some(&reference.elem),
        _ => None,
    }
}

pub(crate) fn tuple_field(ty: &Type, index: usize) -> Option<&Type> {
    match ty {
        Type::Tuple(tuple) => tuple.elems.iter().nth(index),
        _ => None,
    }
}

pub(crate) fn element(ty: &Type) -> Option<&Type> {
    match ty {
        Type::Array(array) => Some(&array.elem),
        _ => None,
    }
}

pub(crate) fn literal(lit: &Lit) -> Option<Type> {
    let name = match lit {
        Lit::Int(int) => int.suffix(),
        Lit::Float(float) => float.suffix(),
        Lit::Bool(_) => "bool",
        Lit::Char(_) => "char",
        _ => "",
    };
    syn::parse_str(name).ok()
}

pub(crate) fn integer_value(lit: &Lit) -> Option<u128> {
    match lit {
        Lit::Int(int) => int.base10_parse().ok(),
        _ => None,
    }
}

pub(crate) fn switch_value(lit: &Lit) -> Option<u128> {
    match lit {
        Lit::Bool(boolean) => Some(u128::from(boolean.value)),
        Lit::Char(character) => Some(u128::from(u32::from(character.value()))),
        other => integer_value(other),
    }
}
