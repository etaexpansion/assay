use std::fmt;

use quote::ToTokens;

/// Why a program could not be rewritten.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The input is not syntactically valid Rust or not a well-formed `mir!` body.
    Syntax(String),
    /// The input uses a MIR construct that has no supported translation.
    Unsupported(String),
    /// A local, field, block label or literal type could not be determined.
    Unresolved(String),
}

impl Error {
    pub(crate) fn syntax(error: syn::Error) -> Self {
        Error::Syntax(error.to_string())
    }
}

pub(crate) fn unsupported(what: &str, tokens: &dyn ToTokens) -> Error {
    Error::Unsupported(format!("{what} `{}`", tokens.to_token_stream()))
}

pub(crate) fn unresolved(what: &str, tokens: &dyn ToTokens) -> Error {
    Error::Unresolved(format!("{what} `{}`", tokens.to_token_stream()))
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Syntax(message) => write!(formatter, "syntax error: {message}"),
            Error::Unsupported(message) => write!(formatter, "unsupported: {message}"),
            Error::Unresolved(message) => write!(formatter, "unresolved: {message}"),
        }
    }
}

impl std::error::Error for Error {}
