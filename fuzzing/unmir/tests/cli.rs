use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};

use unmir::cli::{USAGE, run};
use unmir::{Options, VariantCheck, translate};

const PROGRAM: &str = "\
pub enum Adt1 { Variant0 { fld0: u8 }, Variant1 { fld0: i64 } }
#[custom_mir(dialect = \"runtime\", phase = \"initial\")]
pub fn fn0(mut _1: Adt1) -> u8 {
    mir! {
        type RET = u8;
        {
            RET = Field::<u8>(Variant(_1, 0), 0);
            Return()
        }
    }
}
";

struct Broken;

impl Read for Broken {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::other("no input"))
    }
}

impl Write for Broken {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::other("no output"))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn invoke(arguments: &[&str], input: &str) -> Result<String, String> {
    let arguments: Vec<String> = arguments.iter().map(ToString::to_string).collect();
    let mut output = Vec::new();
    run(&arguments, &mut input.as_bytes(), &mut output)?;
    Ok(String::from_utf8(output).unwrap())
}

fn scratch(name: &str) -> PathBuf {
    let directory = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("unmir-cli-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    directory
}

fn expected(variant_check: VariantCheck) -> String {
    translate(PROGRAM, &Options { variant_check }).unwrap()
}

#[test]
fn help_prints_usage() {
    assert_eq!(invoke(&["--help"], "").unwrap(), USAGE);
    assert_eq!(invoke(&["-h", "--unknown"], "").unwrap(), USAGE);
}

#[test]
fn reads_standard_input_by_default() {
    assert_eq!(
        invoke(&[], PROGRAM).unwrap(),
        expected(VariantCheck::Unchecked)
    );
    assert_eq!(
        invoke(&["-"], PROGRAM).unwrap(),
        expected(VariantCheck::Unchecked)
    );
}

#[test]
fn check_variants_flag_selects_panicking_accesses() {
    let output = invoke(&["--check-variants"], PROGRAM).unwrap();
    assert_eq!(output, expected(VariantCheck::Panic));
    assert_ne!(output, expected(VariantCheck::Unchecked));
}

#[test]
fn reads_and_writes_files() {
    let directory = scratch("files");
    let input = directory.join("input.rs");
    let short = directory.join("short.rs");
    let long = directory.join("long.rs");
    std::fs::write(&input, PROGRAM).unwrap();
    let input = input.to_str().unwrap();
    assert_eq!(
        invoke(&[input], "ignored").unwrap(),
        expected(VariantCheck::Unchecked)
    );
    assert_eq!(
        invoke(&["-o", short.to_str().unwrap(), input], "").unwrap(),
        ""
    );
    assert_eq!(
        invoke(&[input, "--output", long.to_str().unwrap()], "").unwrap(),
        ""
    );
    assert_eq!(
        std::fs::read_to_string(&short).unwrap(),
        expected(VariantCheck::Unchecked)
    );
    assert_eq!(
        std::fs::read_to_string(&long).unwrap(),
        expected(VariantCheck::Unchecked)
    );
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn rejects_bad_arguments() {
    assert_eq!(
        invoke(&["--nope"], "").unwrap_err(),
        "unknown option `--nope`"
    );
    assert_eq!(invoke(&["-o"], "").unwrap_err(), "`-o` needs a file name");
    assert_eq!(
        invoke(&["--output"], "").unwrap_err(),
        "`--output` needs a file name"
    );
    assert_eq!(
        invoke(&["a.rs", "b.rs"], "").unwrap_err(),
        "more than one input given"
    );
}

#[test]
fn reports_unreadable_input() {
    let directory = scratch("unreadable");
    let missing = directory.join("missing.rs");
    let error = invoke(&[missing.to_str().unwrap()], "").unwrap_err();
    assert!(error.starts_with(&format!("cannot read `{}`: ", missing.display())));
    let mut output = Vec::new();
    let error = run(&[], &mut Broken, &mut output).unwrap_err();
    assert_eq!(error, "cannot read standard input: no input");
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn reports_unwritable_output() {
    let directory = scratch("unwritable");
    let missing = directory.join("missing").join("output.rs");
    let error = invoke(&["-o", missing.to_str().unwrap()], PROGRAM).unwrap_err();
    assert!(error.starts_with(&format!("cannot write `{}`: ", missing.display())));
    let error = run(&[], &mut PROGRAM.as_bytes(), &mut Broken).unwrap_err();
    assert_eq!(error, "cannot write output: no output");
    let error = run(&["--help".to_string()], &mut "".as_bytes(), &mut Broken).unwrap_err();
    assert_eq!(error, "cannot write output: no output");
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn reports_translation_errors() {
    assert_eq!(
        invoke(&[], "fn").unwrap_err(),
        "syntax error: unexpected end of input, expected identifier"
    );
}

#[test]
fn binary_translates_standard_input() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_unmir"))
        .arg("--check-variants")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(PROGRAM.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        expected(VariantCheck::Panic)
    );
    assert!(output.stderr.is_empty());
}

#[test]
fn binary_reports_failure() {
    let output = Command::new(env!("CARGO_BIN_EXE_unmir"))
        .arg("--nope")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        "unmir: unknown option `--nope`\n"
    );
}
