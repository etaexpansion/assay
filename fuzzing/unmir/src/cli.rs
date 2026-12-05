//! The command line of the `unmir` program.

use std::io::{Read, Write};

use crate::{Options, VariantCheck, translate};

/// The text printed for `--help`.
pub const USAGE: &str = "\
Rewrites a Rustlantis custom MIR program as ordinary Rust.

Usage: unmir [OPTIONS] [INPUT]

Arguments:
  [INPUT]  File to read, or `-` for standard input [default: -]

Options:
  -o, --output <FILE>   File to write [default: standard output]
      --check-variants  Panic when an enum variant field is accessed while the
                        enum holds a different variant
  -h, --help            Print this help
";

/// Runs the command line.
///
/// `arguments` excludes the program name. Input is read from the named file,
/// or from `input` when no file or `-` is given. Output goes to the file named
/// by `--output`, or to `output`.
///
/// # Errors
///
/// Returns a message suitable for printing when the arguments are invalid, a
/// file cannot be read or written, or the program cannot be translated.
pub fn run(
    arguments: &[String],
    input: &mut dyn Read,
    output: &mut dyn Write,
) -> Result<(), String> {
    let mut options = Options::default();
    let mut source = None;
    let mut destination = None;
    let mut arguments = arguments.iter();
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "-h" | "--help" => return write(output, USAGE),
            "--check-variants" => options.variant_check = VariantCheck::Panic,
            "-o" | "--output" => {
                destination = Some(
                    arguments
                        .next()
                        .ok_or_else(|| format!("`{argument}` needs a file name"))?,
                );
            }
            flag if flag.starts_with('-') && flag != "-" => {
                return Err(format!("unknown option `{flag}`"));
            }
            _ if source.is_some() => return Err("more than one input given".to_string()),
            _ => source = Some(argument.as_str()),
        }
    }
    let mut text = String::new();
    match source {
        None | Some("-") => input
            .read_to_string(&mut text)
            .map(drop)
            .map_err(|error| format!("cannot read standard input: {error}"))?,
        Some(path) => {
            text = std::fs::read_to_string(path)
                .map_err(|error| format!("cannot read `{path}`: {error}"))?;
        }
    }
    let translated = translate(&text, &options).map_err(|error| error.to_string())?;
    match destination {
        None => write(output, &translated),
        Some(path) => std::fs::write(path, translated)
            .map_err(|error| format!("cannot write `{path}`: {error}")),
    }
}

fn write(output: &mut dyn Write, text: &str) -> Result<(), String> {
    output
        .write_all(text.as_bytes())
        .map_err(|error| format!("cannot write output: {error}"))
}
