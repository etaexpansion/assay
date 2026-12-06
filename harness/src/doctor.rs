//! `assay doctor`: what is installed, what is missing, and how to get it.

use std::fmt::Write as _;
use std::path::Path;
use std::time::Duration;

use crate::config::{self, Driver, Pin};
use crate::process::{self, Spec};

#[cfg(target_os = "macos")]
const SANDBOX: (&str, &[&str], &str) = (
    "sandbox-exec",
    &[
        "-p",
        "(version 1)(allow default)(deny network*)",
        "/usr/bin/true",
    ],
    "it ships with macOS",
);
#[cfg(not(target_os = "macos"))]
const SANDBOX: (&str, &[&str], &str) = (
    "docker",
    &["--version"],
    "install Docker, which the crates suite uses to run crate code without a network",
);

struct Check {
    name: String,
    required: bool,
    program: String,
    arguments: Vec<String>,
    advice: String,
}

fn checks(pin: &Pin, candidate: Option<(&Path, Driver)>) -> Vec<Check> {
    let check = |name: &str, required, program: &str, arguments: &[&str], advice: &str| Check {
        name: name.to_string(),
        required,
        program: program.to_string(),
        arguments: arguments
            .iter()
            .map(|argument| argument.to_string())
            .collect(),
        advice: advice.to_string(),
    };
    let release = pin.release.as_str();
    let nightly = pin.miri_toolchain.as_str();
    let mut checks = vec![
        check(
            &format!("reference toolchain {release}"),
            true,
            "rustup",
            &["which", "rustc", "--toolchain", release],
            &format!(
                "run `assay doctor --install`, or `rustup toolchain install {release} --component llvm-tools`"
            ),
        ),
        check(
            "reference object-file tools",
            false,
            "sh",
            &[
                "-c",
                "rustup component list --installed --toolchain \"$0\" | grep -q llvm-tools",
                release,
            ],
            &format!(
                "run `rustup component add llvm-tools --toolchain {release}`; the `run-make` scripts use them"
            ),
        ),
        check(
            "C compiler",
            true,
            "cc",
            &["--version"],
            "install the Xcode Command Line Tools on macOS, or gcc or clang on Linux",
        ),
        check(
            &format!("Miri on {nightly}"),
            false,
            "rustup",
            &["which", "miri", "--toolchain", nightly],
            &format!(
                "run `rustup toolchain install {nightly} --profile minimal --component miri --component rust-src` to check fuzz findings for undefined behavior"
            ),
        ),
        check(
            "GitHub command line",
            false,
            "gh",
            &["--version"],
            "install `gh` and run `gh auth login`; only publishing a corpus or the basic suite needs it",
        ),
        check("sandbox", false, SANDBOX.0, SANDBOX.1, SANDBOX.2),
    ];
    if let Some((candidate, driver)) = candidate {
        let candidate = candidate.display().to_string();
        let advice = "set `path` under `[candidate]` in assay.toml to the compiler";
        checks.push(match driver {
            Driver::Rustc => check(
                "candidate compiler",
                true,
                &candidate,
                &["--version"],
                advice,
            ),
            Driver::Command => check(
                "candidate compiler",
                true,
                "sh",
                &["-c", "command -v \"$0\"", &candidate],
                advice,
            ),
        });
    }
    checks
}

/// Checks the machine and returns the report and whether everything that is
/// required is there. With `install`, the reference toolchain is installed
/// first. The candidate is checked when `config` names a readable
/// `assay.toml`.
pub fn doctor(config: &Path, install: bool) -> (String, bool) {
    let pin = config::pin();
    let here = Path::new(".");
    let mut report = String::new();
    if install {
        let arguments = [
            "toolchain",
            "install",
            &pin.release,
            "--component",
            "llvm-tools",
        ];
        let installed = process::run(&Spec::new("rustup", here).arguments(arguments));
        if !installed.success() {
            let _ = writeln!(
                report,
                "could not install the reference toolchain: {}",
                installed.exit
            );
        }
    }
    let candidate = config::load(config)
        .ok()
        .map(|config| (config.candidate.path, config.candidate.driver));
    let candidate = candidate
        .as_ref()
        .map(|(path, driver)| (path.as_path(), *driver));
    let mut healthy = true;
    for check in checks(&pin, candidate) {
        let spec = Spec::new(&check.program, here)
            .arguments(check.arguments)
            .timeout(Duration::from_secs(60));
        let found = process::run(&spec).success();
        healthy &= found || !check.required;
        let state = match (found, check.required) {
            (true, _) => "ok",
            (false, true) => "missing",
            (false, false) => "absent",
        };
        let _ = writeln!(report, "{state:8} {}", check.name);
        if !found {
            let _ = writeln!(report, "         {}", check.advice);
        }
    }
    (report, healthy)
}
