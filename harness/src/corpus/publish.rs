//! Publishing a corpus as a GitHub release, through the `gh` command line.

use std::path::Path;
use std::time::Duration;

use crate::process::{self, Output, Spec};

const SIGN_IN: [&str; 5] = [
    "GH_TOKEN",
    "GITHUB_TOKEN",
    "GH_HOST",
    "GH_REPO",
    "GH_CONFIG_DIR",
];

fn gh(program: &Path, arguments: &[&str]) -> Output {
    let mut spec = Spec::new(program, ".")
        .arguments(arguments.iter().copied())
        .timeout(Duration::from_secs(3600));
    spec.environment.extend(process::variables(&SIGN_IN));
    process::run(&spec)
}

fn done(output: &Output, what: &str) -> Result<(), String> {
    if output.success() {
        Ok(())
    } else {
        let said = String::from_utf8_lossy(&output.stderr);
        Err(format!(
            "`gh {what}` failed ({}): {}",
            output.exit,
            said.trim()
        ))
    }
}

/// Checks that `gh` is installed and signed in.
///
/// # Errors
///
/// Returns a message that says how to install it and sign in.
pub fn signed_in(program: &Path) -> Result<(), String> {
    done(&gh(program, &["auth", "status"]), "auth status").map_err(|error| {
        format!(
            "publishing needs the GitHub command line, signed in: install `gh` and run `gh auth login`, or set `GH_PATH`; {error}"
        )
    })
}

/// The names of the assets of the release tagged `tag`, or `None` when
/// there is no such release.
pub fn assets(program: &Path, tag: &str) -> Option<Vec<String>> {
    let query = [
        "release",
        "view",
        tag,
        "--json",
        "assets",
        "--jq",
        ".assets[].name",
    ];
    let output = gh(program, &query);
    let names = String::from_utf8_lossy(&output.stdout);
    output
        .success()
        .then(|| names.lines().map(str::to_string).collect())
}

/// Creates the release tagged `tag` with `files` as its assets and the
/// contents of `notes` as its description.
///
/// # Errors
///
/// Returns what `gh` said when it fails.
pub fn create(program: &Path, tag: &str, notes: &Path, files: &[&Path]) -> Result<(), String> {
    let notes = notes.display().to_string();
    let files: Vec<String> = files
        .iter()
        .map(|file| file.display().to_string())
        .collect();
    let mut arguments = vec![
        "release",
        "create",
        tag,
        "--title",
        tag,
        "--notes-file",
        &notes,
    ];
    arguments.extend(files.iter().map(String::as_str));
    done(&gh(program, &arguments), "release create")
}

/// Adds `file` to the release tagged `tag`. An asset of the same name is
/// never replaced.
///
/// # Errors
///
/// Returns what `gh` said when it fails.
pub fn upload(program: &Path, tag: &str, file: &Path) -> Result<(), String> {
    let file = file.display().to_string();
    done(
        &gh(program, &["release", "upload", tag, &file]),
        "release upload",
    )
}
