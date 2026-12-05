use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};

use proc_macro2::{Ident, TokenStream};
use quote::{format_ident, quote};
use syn::{Fields, Item, ItemFn, Type, Variant, parse_quote};

use crate::error::{unresolved, unsupported};
use crate::{Error, types};

pub(crate) struct Definitions {
    structs: HashMap<String, Fields>,
    enums: HashMap<String, Vec<Variant>>,
    offsets: RefCell<BTreeMap<String, ItemFn>>,
}

pub(crate) struct Offset {
    pub(crate) adt: Ident,
    pub(crate) function: Ident,
}

impl Definitions {
    pub(crate) fn collect(items: &[Item]) -> Self {
        let mut structs = HashMap::new();
        let mut enums = HashMap::new();
        for item in items {
            match item {
                Item::Struct(definition) => {
                    structs.insert(definition.ident.to_string(), definition.fields.clone());
                }
                Item::Enum(definition) => {
                    let variants = definition.variants.iter().cloned().collect();
                    enums.insert(definition.ident.to_string(), variants);
                }
                _ => {}
            }
        }
        Definitions {
            structs,
            enums,
            offsets: RefCell::new(BTreeMap::new()),
        }
    }

    pub(crate) fn field(&self, ty: &Type, name: &Ident) -> Option<&Type> {
        named(self.structs.get(&types::name(ty)?)?, name)
    }

    pub(crate) fn offset(
        &self,
        ty: &Type,
        variant: &Ident,
        field: &Ident,
    ) -> Result<Offset, Error> {
        let name = types::name(ty).ok_or_else(|| unresolved("enum type", ty))?;
        let variants = self
            .enums
            .get(&name)
            .ok_or_else(|| unresolved("enum type", ty))?;
        let definition = variants
            .iter()
            .find(|candidate| candidate.ident == *variant)
            .ok_or_else(|| unresolved("variant", variant))?;
        let field_ty =
            named(&definition.fields, field).ok_or_else(|| unresolved("field", field))?;
        let adt = format_ident!("{name}");
        let function = format_ident!("__offset_{name}_{variant}_{field}");
        let key = function.to_string();
        if !self.offsets.borrow().contains_key(&key) {
            let value = self.construct(quote!(#adt::#variant), &definition.fields)?;
            let helper = parse_quote!(
                fn #function() -> usize {
                    let value = #value;
                    match &value {
                        #adt::#variant { #field: field, .. } => {
                            (field as *const #field_ty).addr() - core::ptr::addr_of!(value).addr()
                        }
                        _ => unreachable!(),
                    }
                }
            );
            self.offsets.borrow_mut().insert(key, helper);
        }
        Ok(Offset { adt, function })
    }

    pub(crate) fn helpers(self) -> impl Iterator<Item = Item> {
        self.offsets.into_inner().into_values().map(Item::Fn)
    }

    fn construct(&self, path: TokenStream, fields: &Fields) -> Result<TokenStream, Error> {
        let mut values = Vec::new();
        for field in fields {
            values.push(self.placeholder(&field.ty)?);
        }
        Ok(match fields {
            Fields::Named(named) => {
                let names = named.named.iter().map(|field| &field.ident);
                quote!(#path { #(#names: #values),* })
            }
            Fields::Unnamed(_) => quote!(#path(#(#values),*)),
            Fields::Unit => path,
        })
    }

    fn placeholder(&self, ty: &Type) -> Result<TokenStream, Error> {
        if types::integer(ty).is_some() {
            return Ok(quote!(0));
        }
        match ty {
            Type::Ptr(pointer) if pointer.mutability.is_some() => Ok(quote!(core::ptr::null_mut())),
            Type::Ptr(_) => Ok(quote!(core::ptr::null())),
            Type::Array(array) => {
                let element = self.placeholder(&array.elem)?;
                Ok(quote!(core::array::from_fn(|_| #element)))
            }
            Type::Tuple(tuple) => {
                let mut values = Vec::new();
                for element in &tuple.elems {
                    values.push(self.placeholder(element)?);
                }
                Ok(quote!((#(#values,)*)))
            }
            _ => match types::name(ty).as_deref() {
                Some("f32" | "f64") => Ok(quote!(0.0)),
                Some("bool") => Ok(quote!(false)),
                Some("char") => Ok(quote!('\0')),
                Some(name) => {
                    let adt = format_ident!("{name}");
                    if let Some(fields) = self.structs.get(name) {
                        self.construct(quote!(#adt), fields)
                    } else if let Some(first) = self.enums.get(name).and_then(|all| all.first()) {
                        let variant = &first.ident;
                        self.construct(quote!(#adt::#variant), &first.fields)
                    } else {
                        Err(unsupported("field type", ty))
                    }
                }
                None => Err(unsupported("field type", ty)),
            },
        }
    }
}

fn named<'a>(fields: &'a Fields, name: &Ident) -> Option<&'a Type> {
    fields
        .iter()
        .find(|field| field.ident.as_ref() == Some(name))
        .map(|field| &field.ty)
}
