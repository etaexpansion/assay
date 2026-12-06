//! The sandbox that code from crates.io is built and run in: no network
//! beyond the machine itself, and no access to the user's home directory.

use std::path::{Path, PathBuf};

use crate::process::Spec;

/// The mechanism that confines a process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `sandbox-exec`, on macOS.
    Seatbelt,
    /// A Docker container with no network, on Linux.
    Docker,
}

/// The mechanism this platform uses.
#[cfg(target_os = "macos")]
pub const HOST: Kind = Kind::Seatbelt;
/// The mechanism this platform uses.
#[cfg(not(target_os = "macos"))]
pub const HOST: Kind = Kind::Docker;

/// The image a Docker sandbox runs, unless another is named.
pub const IMAGE: &str = "buildpack-deps:noble";

/// What a confined process may touch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sandbox {
    /// The mechanism.
    pub kind: Kind,
    /// The user's home directory, which the process cannot read, except for
    /// the directories named below.
    pub home: PathBuf,
    /// Directories the process may read.
    pub read: Vec<PathBuf>,
    /// Directories the process may read and write.
    pub write: Vec<PathBuf>,
    /// The `docker` program.
    pub docker: PathBuf,
    /// The container image.
    pub image: String,
    /// The user and group the process runs as in a container.
    pub user: (u32, u32),
}

fn canonical(path: &Path) -> String {
    let path = std::fs::canonicalize(path).unwrap_or(path.to_path_buf());
    path.display().to_string()
}

fn quoted(path: &Path) -> String {
    let path = canonical(path).replace('\\', "\\\\").replace('"', "\\\"");
    format!("(subpath \"{path}\")")
}

impl Default for Kind {
    fn default() -> Kind {
        HOST
    }
}

impl Sandbox {
    /// A sandbox of this platform's kind that hides `home`, for this user.
    pub fn hiding(home: &Path) -> Sandbox {
        Sandbox {
            kind: HOST,
            home: home.to_path_buf(),
            read: Vec::new(),
            write: Vec::new(),
            docker: PathBuf::from("docker"),
            image: IMAGE.to_string(),
            user: unsafe { (libc::getuid(), libc::getgid()) },
        }
    }

    /// The `sandbox-exec` profile: everything is allowed but the network
    /// beyond this machine and the home directory, and inside the home
    /// directory the named directories are allowed again.
    pub fn profile(&self) -> String {
        let all = |paths: &[PathBuf]| paths.iter().map(|path| quoted(path)).collect::<String>();
        let home = quoted(&self.home);
        let mut profile = String::from("(version 1)\n(allow default)\n(deny network*)\n");
        profile += "(allow network-bind network-inbound (local ip \"localhost:*\"))\n";
        profile += "(allow network-outbound (remote ip \"localhost:*\") (remote unix-socket))\n";
        profile += &format!("(deny file-read* file-write* {home})\n");
        profile += &format!("(allow file-read-metadata {home})\n");
        if !(self.read.is_empty() && self.write.is_empty()) {
            let (read, write) = (all(&self.read), all(&self.write));
            profile += &format!("(allow file-read* {read}{write})\n");
        }
        if !self.write.is_empty() {
            profile += &format!("(allow file-write* {})\n", all(&self.write));
        }
        profile
    }

    /// `spec`, changed to run inside the sandbox. In a container the
    /// process sees only the named directories, at the paths they have
    /// outside, and is killed when its time runs out.
    pub fn wrap(&self, spec: Spec) -> Spec {
        let mut wrapped = spec.clone();
        let program = spec.program.display().to_string();
        let mut arguments = match self.kind {
            Kind::Seatbelt => {
                wrapped.program = PathBuf::from("sandbox-exec");
                vec!["-p".to_string(), self.profile()]
            }
            Kind::Docker => {
                wrapped.program = self.docker.clone();
                let mut arguments: Vec<String> = ["run", "--rm", "--network", "none", "--user"]
                    .map(str::to_string)
                    .to_vec();
                arguments.push(format!("{}:{}", self.user.0, self.user.1));
                arguments.extend(["--workdir".to_string(), canonical(&spec.directory)]);
                for (name, value) in &spec.environment {
                    arguments.extend(["--env".to_string(), format!("{name}={value}")]);
                }
                let mounts = self.read.iter().map(|path| (path, ":ro"));
                for (path, mode) in mounts.chain(self.write.iter().map(|path| (path, ""))) {
                    let path = canonical(path);
                    arguments.extend(["--volume".to_string(), format!("{path}:{path}{mode}")]);
                }
                let seconds = spec.timeout.as_secs().max(1).to_string();
                let limit = ["timeout", "--signal", "KILL", &seconds];
                arguments.push(self.image.clone());
                arguments.extend(limit.map(str::to_string));
                arguments
            }
        };
        arguments.push(program);
        arguments.extend(spec.arguments);
        wrapped.arguments = arguments;
        wrapped
    }
}
