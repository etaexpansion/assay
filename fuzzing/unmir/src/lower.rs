use std::collections::HashMap;

use proc_macro2::{Ident, Literal, Span, TokenStream};
use quote::{ToTokens, format_ident, quote};
use syn::parse::{Parse, ParseStream};
use syn::{
    BinOp, Expr, ExprBinary, ExprCall, ExprMatch, ExprUnary, FnArg, ItemFn, Lit, LitInt, Macro,
    Member, Pat, ReturnType, Stmt, Token, Type, UnOp, parse_quote,
};

use crate::adt::{Definitions, Offset};
use crate::body::{Block, Body};
use crate::error::{unresolved, unsupported};
use crate::{Error, Options, VariantCheck, types};

#[derive(Clone, Copy)]
enum Access {
    Read,
    Write,
}

struct Lowering<'a> {
    locals: HashMap<String, Type>,
    labels: HashMap<String, usize>,
    definitions: &'a Definitions,
    options: &'a Options,
}

pub(crate) fn function(
    item: &ItemFn,
    definitions: &Definitions,
    options: &Options,
) -> Result<ItemFn, Error> {
    let body = match item.block.stmts.as_slice() {
        [Stmt::Macro(statement)] => body(&statement.mac),
        [Stmt::Expr(Expr::Macro(expression), _)] => body(&expression.mac),
        _ => Err(missing_body()),
    }?;
    let return_type: Type = match &item.sig.output {
        ReturnType::Default => parse_quote!(()),
        ReturnType::Type(_, ty) => (**ty).clone(),
    };
    let mut locals = HashMap::new();
    let mut slots = vec![uninitialized(&format_ident!("RET"), &return_type)];
    locals.insert("RET".to_string(), return_type);
    for argument in &item.sig.inputs {
        let (name, ty) = match argument {
            FnArg::Typed(typed) => match &*typed.pat {
                Pat::Ident(pattern) => Ok((&pattern.ident, &*typed.ty)),
                _ => Err(unsupported("argument", argument)),
            },
            FnArg::Receiver(_) => Err(unsupported("argument", argument)),
        }?;
        slots.push(quote!(let #name: *mut #ty = core::ptr::addr_of_mut!(#name);));
        locals.insert(name.to_string(), ty.clone());
    }
    for (name, ty) in &body.locals {
        slots.push(uninitialized(name, ty));
        locals.insert(name.to_string(), ty.clone());
    }
    let mut labels = HashMap::new();
    for (index, block) in body.blocks.iter().enumerate() {
        if let Some(label) = &block.label {
            labels.insert(label.to_string(), index);
        }
    }
    let lowering = Lowering {
        locals,
        labels,
        definitions,
        options,
    };
    let mut arms = Vec::new();
    for (index, block) in body.blocks.iter().enumerate() {
        let index = Literal::usize_unsuffixed(index);
        let code = lowering.block(block)?;
        arms.push(quote!(#index => { #code }));
    }
    let mut translated = item.clone();
    translated
        .attrs
        .retain(|attribute| !attribute.path().is_ident("custom_mir"));
    translated.block = parse_quote!({
        unsafe {
            #(#slots)*
            let mut __bb: usize = 0;
            loop {
                match __bb {
                    #(#arms)*
                    _ => core::hint::unreachable_unchecked(),
                }
            }
        }
    });
    Ok(translated)
}

fn body(mac: &Macro) -> Result<Body, Error> {
    if mac.path.is_ident("mir") {
        mac.parse_body().map_err(Error::syntax)
    } else {
        Err(missing_body())
    }
}

fn missing_body() -> Error {
    Error::Unsupported("custom MIR function without a single `mir!` body".to_string())
}

fn uninitialized(name: &Ident, ty: &Type) -> TokenStream {
    quote!(
        let mut #name = core::mem::MaybeUninit::<#ty>::uninit();
        let #name: *mut #ty = #name.as_mut_ptr();
    )
}

fn path_of(expr: &Expr) -> String {
    match expr {
        Expr::Path(path) => path
            .path
            .segments
            .iter()
            .map(|segment| segment.ident.to_string())
            .collect::<Vec<_>>()
            .join("::"),
        _ => String::new(),
    }
}

fn arguments(call: &ExprCall) -> Vec<&Expr> {
    call.args.iter().collect()
}

fn negative_literal(expr: &Expr) -> Option<&Lit> {
    match expr {
        Expr::Unary(ExprUnary {
            op: UnOp::Neg(_),
            expr,
            ..
        }) => match &**expr {
            Expr::Lit(literal) => Some(&literal.lit),
            _ => None,
        },
        _ => None,
    }
}

fn index_literal(expr: &Expr) -> Option<u128> {
    match expr {
        Expr::Lit(literal) => types::integer_value(&literal.lit),
        _ => None,
    }
}

struct FieldType(Type);

impl Parse for FieldType {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        if input.parse::<Ident>()? != "Field" {
            return Err(input.error("expected `Field`"));
        }
        input.parse::<Token![::]>()?;
        input.parse::<Token![<]>()?;
        let ty = input.parse()?;
        input.parse::<Token![>]>()?;
        Ok(FieldType(ty))
    }
}

fn intrinsic(name: &str, operands: &[(TokenStream, Type)]) -> Result<TokenStream, Error> {
    match (name, operands) {
        ("transmute", [(value, _)]) => Ok(quote!(core::mem::transmute(#value))),
        ("bswap", [(value, ty)]) => Ok(quote!(<#ty>::swap_bytes(#value))),
        ("fma" | "fmaf32" | "fmaf64", [(a, ty), (b, _), (c, _)]) => {
            Ok(quote!(<#ty>::mul_add(#a, #b, #c)))
        }
        ("arith_offset", [(pointer, ty), (count, _)]) => {
            Ok(quote!(<#ty>::wrapping_offset(#pointer, #count)))
        }
        _ => Err(Error::Unsupported(format!(
            "intrinsic `{name}` with {} arguments",
            operands.len()
        ))),
    }
}

impl Lowering<'_> {
    fn block(&self, block: &Block) -> Result<TokenStream, Error> {
        let mut code = TokenStream::new();
        for statement in &block.statements {
            code.extend(self.statement(statement.clone())?);
        }
        code.extend(self.terminator(block.terminator.clone())?);
        Ok(code)
    }

    fn statement(&self, tokens: TokenStream) -> Result<TokenStream, Error> {
        let expr: Expr = syn::parse2(tokens).map_err(Error::syntax)?;
        match &expr {
            Expr::Assign(assign) => {
                let value = self.rvalue(&assign.right)?;
                let (target, _) = self.place(&assign.left, Access::Write)?;
                Ok(quote!(#target = #value;))
            }
            Expr::Call(call)
                if matches!(
                    path_of(&call.func).as_str(),
                    "StorageLive" | "StorageDead" | "Retag" | "Deinit"
                ) =>
            {
                Ok(TokenStream::new())
            }
            other => Err(unsupported("statement", other)),
        }
    }

    fn terminator(&self, tokens: TokenStream) -> Result<TokenStream, Error> {
        let expr: Expr = syn::parse2(tokens).map_err(Error::syntax)?;
        match &expr {
            Expr::Match(switch) => self.switch(switch),
            Expr::Call(call) => match (path_of(&call.func).as_str(), arguments(call).as_slice()) {
                ("Goto", [label]) => {
                    let target = self.target(label)?;
                    Ok(quote!(__bb = #target;))
                }
                ("Return", []) => Ok(quote!(return core::ptr::read(RET);)),
                ("Unreachable", []) => Ok(quote!(core::hint::unreachable_unchecked())),
                ("Call", [Expr::Assign(assign), Expr::Call(next), ..]) => {
                    match (
                        &*assign.right,
                        path_of(&next.func).as_str(),
                        arguments(next).as_slice(),
                    ) {
                        (Expr::Call(invocation), "ReturnTo", [label]) => {
                            self.call(&assign.left, invocation, label)
                        }
                        _ => Err(unsupported("call syntax", call)),
                    }
                }
                _ => Err(unsupported("terminator", call)),
            },
            other => Err(unsupported("terminator", other)),
        }
    }

    fn target(&self, label: &Expr) -> Result<Literal, Error> {
        self.labels
            .get(&path_of(label))
            .map(|index| Literal::usize_unsuffixed(*index))
            .ok_or_else(|| unresolved("basic block", label))
    }

    fn switch(&self, switch: &ExprMatch) -> Result<TokenStream, Error> {
        let (value, ty) = self.operand(&switch.expr)?;
        let integer = types::switchable(&ty).ok_or_else(|| unsupported("switch on", &ty))?;
        let unsigned = format_ident!("{}", integer.unsigned);
        let mask = u128::MAX >> (128 - integer.bits);
        let mut arms = Vec::new();
        let mut otherwise = None;
        for arm in &switch.arms {
            let target = self.target(&arm.body)?;
            match &arm.pat {
                Pat::Lit(literal) => {
                    let bits = types::switch_value(&literal.lit)
                        .ok_or_else(|| unsupported("switch value", literal))?
                        & mask;
                    let value = LitInt::new(&format!("{bits}_{unsigned}"), Span::call_site());
                    arms.push(quote!(#value => #target,));
                }
                Pat::Wild(_) => otherwise = Some(target),
                other => return Err(unsupported("switch value", other)),
            }
        }
        let otherwise =
            otherwise.ok_or_else(|| unsupported("switch without a default arm", switch))?;
        Ok(quote!(
            __bb = match #value as #unsigned {
                #(#arms)*
                _ => #otherwise,
            };
        ))
    }

    fn call(
        &self,
        destination: &Expr,
        invocation: &ExprCall,
        label: &Expr,
    ) -> Result<TokenStream, Error> {
        let target = self.target(label)?;
        let (destination, _) = self.place(destination, Access::Write)?;
        let mut operands = Vec::new();
        for argument in &invocation.args {
            operands.push(self.operand(argument)?);
        }
        let value = match path_of(&invocation.func).strip_prefix("core::intrinsics::") {
            Some(name) => intrinsic(name, &operands)?,
            None => {
                let callee = &invocation.func;
                let values = operands.iter().map(|(value, _)| value);
                quote!(#callee(#(#values),*))
            }
        };
        Ok(quote!(
            {
                let __dest = core::ptr::addr_of_mut!(#destination);
                __dest.write(#value);
            }
            __bb = #target;
        ))
    }

    fn rvalue(&self, expr: &Expr) -> Result<TokenStream, Error> {
        match expr {
            Expr::Binary(binary) => self.binary(binary, false),
            Expr::Unary(unary) => match unary.op {
                UnOp::Not(_) => {
                    let (value, _) = self.operand(&unary.expr)?;
                    Ok(quote!(!#value))
                }
                UnOp::Neg(_) => {
                    let (value, ty) = self.operand(&unary.expr)?;
                    if types::integer(&ty).is_some() {
                        Ok(quote!(<#ty>::wrapping_neg(#value)))
                    } else {
                        Ok(quote!(-#value))
                    }
                }
                _ => Ok(self.operand(expr)?.0),
            },
            Expr::Cast(cast) => {
                let (value, _) = self.operand(&cast.expr)?;
                let ty = &cast.ty;
                Ok(quote!(#value as #ty))
            }
            Expr::Reference(reference) => {
                let mutability = &reference.mutability;
                let access = match mutability {
                    Some(_) => Access::Write,
                    None => Access::Read,
                };
                let (place, _) = self.place(&reference.expr, access)?;
                Ok(quote!(& #mutability #place))
            }
            Expr::Macro(address) if address.mac.path.segments.len() == 3 => {
                let path = &address.mac.path;
                let access = match path.segments[2].ident.to_string().as_str() {
                    "addr_of" => Ok(Access::Read),
                    "addr_of_mut" => Ok(Access::Write),
                    _ => Err(unsupported("macro", path)),
                }?;
                let inner: Expr = address.mac.parse_body().map_err(Error::syntax)?;
                let (place, _) = self.place(&inner, access)?;
                Ok(quote!(#path!(#place)))
            }
            Expr::Call(call) if path_of(&call.func) == "Checked" => {
                match arguments(call).as_slice() {
                    [Expr::Binary(binary)] => self.binary(binary, true),
                    _ => Err(unsupported("checked operation", call)),
                }
            }
            Expr::Array(array) => {
                let values = self.operands(array.elems.iter())?;
                Ok(quote!([#(#values),*]))
            }
            Expr::Tuple(tuple) => {
                let values = self.operands(tuple.elems.iter())?;
                Ok(quote!((#(#values,)*)))
            }
            Expr::Struct(aggregate) => {
                let path = &aggregate.path;
                let members = aggregate.fields.iter().map(|field| &field.member);
                let values = self.operands(aggregate.fields.iter().map(|field| &field.expr))?;
                Ok(quote!(#path { #(#members: #values),* }))
            }
            _ => Ok(self.operand(expr)?.0),
        }
    }

    fn operands<'e>(
        &self,
        exprs: impl Iterator<Item = &'e Expr>,
    ) -> Result<Vec<TokenStream>, Error> {
        let mut values = Vec::new();
        for expr in exprs {
            values.push(self.operand(expr)?.0);
        }
        Ok(values)
    }

    fn binary(&self, binary: &ExprBinary, checked: bool) -> Result<TokenStream, Error> {
        let (left, ty) = self.operand(&binary.left)?;
        let (right, _) = self.operand(&binary.right)?;
        let op = &binary.op;
        let method = |name: &str| {
            let method = format_ident!("{name}");
            Ok(quote!(<#ty>::#method(#left, #right)))
        };
        let shift = |name: &str| {
            let method = format_ident!("{name}");
            Ok(quote!(<#ty>::#method(#left, #right as u32)))
        };
        match (checked, types::integer(&ty).is_some(), op) {
            (true, true, BinOp::Add(_)) => method("overflowing_add"),
            (true, true, BinOp::Sub(_)) => method("overflowing_sub"),
            (true, true, BinOp::Mul(_)) => method("overflowing_mul"),
            (false, true, BinOp::Add(_)) => method("wrapping_add"),
            (false, true, BinOp::Sub(_)) => method("wrapping_sub"),
            (false, true, BinOp::Mul(_)) => method("wrapping_mul"),
            (false, true, BinOp::Shl(_)) => shift("wrapping_shl"),
            (false, true, BinOp::Shr(_)) => shift("wrapping_shr"),
            (
                false,
                _,
                BinOp::Add(_)
                | BinOp::Sub(_)
                | BinOp::Mul(_)
                | BinOp::Div(_)
                | BinOp::Rem(_)
                | BinOp::BitXor(_)
                | BinOp::BitAnd(_)
                | BinOp::BitOr(_)
                | BinOp::Eq(_)
                | BinOp::Lt(_)
                | BinOp::Le(_)
                | BinOp::Ne(_)
                | BinOp::Ge(_)
                | BinOp::Gt(_),
            ) => Ok(quote!(#left #op #right)),
            _ => Err(unsupported("operator", binary)),
        }
    }

    fn operand(&self, expr: &Expr) -> Result<(TokenStream, Type), Error> {
        match expr {
            Expr::Lit(literal) => constant(expr, &literal.lit),
            Expr::Paren(paren) => match negative_literal(&paren.expr) {
                Some(literal) => constant(expr, literal),
                None => self.place(expr, Access::Read),
            },
            Expr::Path(path) if path.path.segments.len() == 2 => {
                let owner = &path.path.segments[0].ident;
                Ok((expr.to_token_stream(), parse_quote!(#owner)))
            }
            Expr::Call(call) if path_of(&call.func) == "Move" => match arguments(call).as_slice() {
                [source] => {
                    let (place, ty) = self.place(source, Access::Read)?;
                    Ok((quote!(core::ptr::read(core::ptr::addr_of!(#place))), ty))
                }
                _ => Err(unsupported("move", call)),
            },
            _ => self.place(expr, Access::Read),
        }
    }

    fn place(&self, expr: &Expr, access: Access) -> Result<(TokenStream, Type), Error> {
        match expr {
            Expr::Paren(paren) => {
                let (place, ty) = self.place(&paren.expr, access)?;
                Ok((quote!((#place)), ty))
            }
            Expr::Path(path) => {
                let ty = self
                    .locals
                    .get(&path_of(expr))
                    .ok_or_else(|| unresolved("local", path))?;
                Ok((quote!((*#path)), ty.clone()))
            }
            Expr::Unary(ExprUnary {
                op: UnOp::Deref(_),
                expr: pointer,
                ..
            }) => {
                let (place, ty) = self.place(pointer, Access::Read)?;
                let target = types::pointee(&ty).ok_or_else(|| unresolved("pointee of", &ty))?;
                let pointer = match (access, &ty) {
                    (Access::Write, Type::Ptr(raw)) if raw.mutability.is_none() => {
                        quote!((#place as *mut #target))
                    }
                    (Access::Write, Type::Reference(reference))
                        if reference.mutability.is_none() =>
                    {
                        quote!((#place as *const #target as *mut #target))
                    }
                    _ => place,
                };
                Ok((quote!(*#pointer), target.clone()))
            }
            Expr::Field(field) => {
                let (place, ty) = self.place(&field.base, access)?;
                let member = &field.member;
                let found = match member {
                    Member::Named(name) => self.definitions.field(&ty, name),
                    Member::Unnamed(index) => types::tuple_field(&ty, index.index as usize),
                };
                let found = found.ok_or_else(|| unresolved("field", field))?;
                Ok((quote!(#place.#member), found.clone()))
            }
            Expr::Index(index) => {
                let (place, ty) = self.place(&index.expr, access)?;
                let position = match &*index.index {
                    Expr::Lit(literal) => literal.to_token_stream(),
                    other => self.operand(other)?.0,
                };
                let element = types::element(&ty).ok_or_else(|| unresolved("element of", &ty))?;
                Ok((quote!(#place[#position]), element.clone()))
            }
            Expr::Macro(wrapper) if wrapper.mac.path.is_ident("place") => {
                let inner: Expr = wrapper.mac.parse_body().map_err(Error::syntax)?;
                self.place(&inner, access)
            }
            Expr::Call(call) => self.variant_field(call, access),
            other => Err(unsupported("expression", other)),
        }
    }

    fn variant_field(&self, call: &ExprCall, access: Access) -> Result<(TokenStream, Type), Error> {
        let malformed = || unsupported("variant field", call);
        let FieldType(field_ty) = syn::parse2(call.func.to_token_stream())
            .map_err(|_| unsupported("expression", call))?;
        let [Expr::Call(downcast), field] = arguments(call)[..] else {
            return Err(malformed());
        };
        let [base, variant] = arguments(downcast)[..] else {
            return Err(malformed());
        };
        let field = format_ident!("fld{}", index_literal(field).ok_or_else(malformed)?);
        let variant = format_ident!("Variant{}", index_literal(variant).ok_or_else(malformed)?);
        let (place, ty) = self.place(base, access)?;
        let Offset { adt, function } = self.definitions.offset(&ty, &variant, &field)?;
        let base = match access {
            Access::Read => quote!(core::ptr::addr_of!(#place)),
            Access::Write => quote!(core::ptr::addr_of_mut!(#place)),
        };
        let pointer = quote!(#base.cast::<u8>().add(#function()).cast::<#field_ty>());
        let target = match self.options.variant_check {
            VariantCheck::Unchecked => quote!((*#pointer)),
            VariantCheck::Panic => quote!((*{
                match #place {
                    #adt::#variant { .. } => {}
                    _ => panic!("enum holds a different variant"),
                }
                #pointer
            })),
        };
        Ok((target, field_ty))
    }
}

fn constant(expr: &Expr, literal: &Lit) -> Result<(TokenStream, Type), Error> {
    let ty = types::literal(literal).ok_or_else(|| unresolved("type of literal", expr))?;
    Ok((expr.to_token_stream(), ty))
}
