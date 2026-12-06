//! The basic suite: Assay's own tests, published as a release of their own
//! and compiled into the binary.

use std::path::{Path, PathBuf};

use crate::archive;
use crate::cargo::{self, Project};
use crate::corpus::publish;
use crate::directives::Target;
use crate::scratch::{self, Scratch};
use crate::suite::{self, Test};

/// The name of the one asset of a release of the basic suite.
pub const ARCHIVE: &str = "basic.tar.zst";

/// The name of the file in a suite directory that says which release the
/// directory holds.
pub const REVISION: &str = ".revision";

include!(concat!(env!("OUT_DIR"), "/basic.rs"));

/// The basic suite, loaded and ready to run.
#[derive(Debug)]
pub struct Loaded {
    /// The single-file tests.
    pub tests: Vec<Test>,
    /// The cargo contract projects.
    pub projects: Vec<Project>,
    /// The directory the embedded files were written to, kept until the run
    /// is over.
    pub scratch: Option<Scratch>,
}

fn code(path: &Path) -> Vec<(usize, String)> {
    let text = suite::text(path);
    let lines = text.lines().enumerate();
    lines
        .filter(|(_, line)| !line.trim_start().starts_with("//@"))
        .skip_while(|(_, line)| line.trim().is_empty())
        .map(|(index, line)| (index + 1, line.to_string()))
        .collect()
}

fn differs_only_on(rejected: &Path, accepted: &Path, marked: usize) -> bool {
    let (rejected, accepted) = (code(rejected), code(accepted));
    rejected.len() == accepted.len()
        && rejected
            .iter()
            .zip(&accepted)
            .all(|((number, left), (_, right))| left == right || *number == marked)
}

/// What is wrong with a set of basic tests, by the suite's own rules: a test
/// that must be rejected marks exactly one line with `//~ ERROR`, and either
/// another revision of its file is accepted, or it is named
/// `<name>-rejected.rs` and sits beside an accepted `<name>.rs` that differs
/// only on the marked line.
pub fn problems(tests: &[Test]) -> Vec<String> {
    let mut problems = Vec::new();
    let accepted = |path: &Path| {
        tests
            .iter()
            .any(|other| other.path == path && !other.props.mode.rejects())
    };
    for test in tests.iter().filter(|test| test.props.mode.rejects()) {
        let name = test.path.display();
        let [marked] = test.props.error_lines.as_slice() else {
            problems.push(format!(
                "`{name}` must mark exactly one line with `//~ ERROR`"
            ));
            continue;
        };
        let stem = test.path.file_stem().unwrap_or_default().to_string_lossy();
        let twin = stem
            .strip_suffix("-rejected")
            .map(|stem| test.path.with_file_name(format!("{stem}.rs")))
            .filter(|twin| accepted(twin) && differs_only_on(&test.path, twin, *marked));
        if twin.is_none() && !accepted(&test.path) {
            problems.push(format!(
                "`{name}` must be named `<name>-rejected.rs` beside an accepted `<name>.rs` that differs only on the marked line"
            ));
        }
    }
    problems
}

/// Loads the basic suite from `directory`, or from the copy compiled into
/// the binary when there is none.
///
/// # Errors
///
/// Returns a message when `directory` cannot be read, holds a test with a
/// directive `assay` does not honor, or breaks one of the suite's rules.
///
/// # Panics
///
/// Panics when the embedded copy cannot be written to temporary storage.
pub fn load(directory: Option<&Path>, target: &Target) -> Result<Loaded, String> {
    let scratch = directory.is_none().then(|| {
        let scratch = Scratch::new();
        for (name, contents) in FILES {
            scratch.write(name, contents);
        }
        scratch
    });
    let root = scratch.as_ref().map(Scratch::path).or(directory);
    let root = root.expect("there is a directory");
    let tests = suite::load_stated(root, "basic", target)?;
    let projects = cargo::projects(root, "basic");
    let problems = problems(&tests);
    if !problems.is_empty() {
        return Err(problems.join("\n"));
    }
    Ok(Loaded {
        tests,
        projects,
        scratch,
    })
}

/// The files of the suite in `directory`, as sorted paths relative to it:
/// everything but hidden files and build output.
pub fn files(directory: &Path) -> Vec<PathBuf> {
    let part = |part: std::path::Component| {
        let name = part.as_os_str().to_string_lossy();
        name != "target" && !name.starts_with('.')
    };
    let mut files = archive::files(directory);
    files.retain(|file| file.components().all(part));
    files
}

/// Publishes the suite in `directory` as the GitHub release tagged `tag`,
/// through the `gh` program, and returns the release's description.
/// `progress` is told when the upload starts.
///
/// # Errors
///
/// Returns a message when the directory cannot be read, holds no tests, or
/// breaks one of the suite's rules, when `gh` is not signed in or fails, and
/// when the release exists already.
///
/// # Panics
///
/// Panics when temporary storage or `directory` cannot be written.
pub fn publish(
    directory: &Path,
    tag: &str,
    gh: &Path,
    target: &Target,
    progress: &mut dyn FnMut(&str),
) -> Result<String, String> {
    let loaded = load(Some(directory), target)?;
    if loaded.tests.is_empty() && loaded.projects.is_empty() {
        return Err(format!("`{}` holds no tests", directory.display()));
    }
    publish::signed_in(gh)?;
    if publish::assets(gh, tag).is_some() {
        return Err(format!(
            "the release `{tag}` exists, and a published suite is never replaced; raise `basic-revision` in reference.toml"
        ));
    }
    let names: Vec<String> = files(directory)
        .iter()
        .map(|file| file.display().to_string())
        .collect();
    let entries: Vec<&str> = names.iter().map(String::as_str).collect();
    let assets = Scratch::new();
    let packed = assets.path().join(ARCHIVE);
    archive::pack(directory, &entries, &packed).expect("the suite was just read");
    let summary = format!(
        "# {tag}\n\nThe basic suite of Assay: {} tests and {} cargo projects in {} files.\n",
        loaded.tests.len(),
        loaded.projects.len(),
        names.len()
    );
    let notes = assets.write("summary.md", &summary);
    progress(&format!("publishing {tag}\n"));
    publish::create(gh, tag, &notes, &[packed.as_path()])?;
    scratch::write(&directory.join(REVISION), tag);
    Ok(summary)
}
