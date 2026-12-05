use proc_macro2::{Ident, TokenStream, TokenTree};
use syn::parse::{Parse, ParseStream};
use syn::{Token, Type, braced, token};

pub(crate) struct Body {
    pub(crate) locals: Vec<(Ident, Type)>,
    pub(crate) blocks: Vec<Block>,
}

pub(crate) struct Block {
    pub(crate) label: Option<Ident>,
    pub(crate) statements: Vec<TokenStream>,
    pub(crate) terminator: TokenStream,
}

impl Parse for Body {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        if input.parse::<Token![type]>().is_ok() {
            input.parse::<Ident>()?;
            input.parse::<Token![=]>()?;
            input.parse::<Type>()?;
            input.parse::<Token![;]>()?;
        }
        let mut locals = Vec::new();
        while input.parse::<Token![let]>().is_ok() {
            let name = input.parse::<Ident>()?;
            input.parse::<Token![:]>()?;
            let ty = input.parse::<Type>()?;
            input.parse::<Token![;]>()?;
            locals.push((name, ty));
        }
        let mut blocks = Vec::new();
        while !input.is_empty() || blocks.is_empty() {
            let label = if input.peek(token::Brace) {
                None
            } else {
                let label = input.parse::<Ident>()?;
                input.parse::<Token![=]>()?;
                Some(label)
            };
            let content;
            braced!(content in input);
            blocks.push(Block::split(label, content.parse().unwrap_or_default()));
        }
        Ok(Body { locals, blocks })
    }
}

impl Block {
    fn split(label: Option<Ident>, tokens: TokenStream) -> Self {
        let mut statements = Vec::new();
        let mut current = TokenStream::new();
        for tree in tokens {
            match tree {
                TokenTree::Punct(punct) if punct.as_char() == ';' => {
                    statements.push(std::mem::take(&mut current));
                }
                other => current.extend([other]),
            }
        }
        Block {
            label,
            statements,
            terminator: current,
        }
    }
}
