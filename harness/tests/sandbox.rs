mod common;

use std::path::{Path, PathBuf};
use std::time::Duration;

use assay::process::{self, Spec};
use assay::sandbox::{self, Kind, Sandbox};
#[cfg(target_os = "macos")]
use assay::scratch::Scratch;
use proptest::prelude::*;

fn sandbox(kind: Kind) -> Sandbox {
    Sandbox {
        kind,
        home: PathBuf::from("/nonexistent/home"),
        read: vec![PathBuf::from("/nonexistent/home/tool\"chain")],
        write: vec![PathBuf::from("/nonexistent/home/work")],
        docker: PathBuf::from("docker"),
        image: "image:tag".to_string(),
        user: (501, 20),
    }
}

fn spec() -> Spec {
    let mut spec = Spec::new("cargo", "/nonexistent/home/work/package")
        .arguments(["test", "--offline"])
        .timeout(Duration::from_secs(90));
    spec.environment = vec![("RUSTC".to_string(), "/candidate/rustc".to_string())];
    spec
}

#[test]
fn the_profile_hides_the_home_directory_and_the_network() {
    let mut sandbox = sandbox(Kind::Seatbelt);
    let profile = sandbox.profile();
    let lines: Vec<&str> = profile.lines().collect();
    assert_eq!(
        lines,
        [
            "(version 1)",
            "(allow default)",
            "(deny network*)",
            "(allow network-bind network-inbound (local ip \"localhost:*\"))",
            "(allow network-outbound (remote ip \"localhost:*\") (remote unix-socket))",
            "(deny file-read* file-write* (subpath \"/nonexistent/home\"))",
            "(allow file-read-metadata (subpath \"/nonexistent/home\"))",
            "(allow file-read* (subpath \"/nonexistent/home/tool\\\"chain\")(subpath \"/nonexistent/home/work\"))",
            "(allow file-write* (subpath \"/nonexistent/home/work\"))",
        ]
    );
    sandbox.write.clear();
    assert_eq!(sandbox.profile().lines().count(), 8);
    sandbox.read.clear();
    assert_eq!(sandbox.profile().lines().count(), 7);
    sandbox.write = vec![PathBuf::from("/w")];
    assert_eq!(sandbox.profile().lines().count(), 9);
}

#[test]
fn a_command_is_wrapped_for_each_kind_of_sandbox() {
    let seatbelt = sandbox(Kind::Seatbelt);
    let wrapped = seatbelt.wrap(spec());
    assert_eq!(wrapped.program, Path::new("sandbox-exec"));
    assert_eq!(
        wrapped.arguments,
        ["-p", &seatbelt.profile(), "cargo", "test", "--offline"]
    );
    assert_eq!(wrapped.environment, spec().environment);
    assert_eq!(wrapped.directory, spec().directory);
    assert_eq!(wrapped.timeout, spec().timeout);

    let docker = sandbox(Kind::Docker);
    let wrapped = docker.wrap(spec());
    assert_eq!(wrapped.program, Path::new("docker"));
    assert_eq!(
        wrapped.arguments,
        [
            "run",
            "--rm",
            "--network",
            "none",
            "--user",
            "501:20",
            "--workdir",
            "/nonexistent/home/work/package",
            "--env",
            "RUSTC=/candidate/rustc",
            "--volume",
            "/nonexistent/home/tool\"chain:/nonexistent/home/tool\"chain:ro",
            "--volume",
            "/nonexistent/home/work:/nonexistent/home/work",
            "image:tag",
            "timeout",
            "--signal",
            "KILL",
            "90",
            "cargo",
            "test",
            "--offline",
        ]
    );
}

#[test]
fn a_sandbox_for_this_machine_runs_as_this_user() {
    let sandbox = Sandbox::hiding(Path::new("/home/someone"));
    assert_eq!(sandbox.kind, sandbox::HOST);
    assert_eq!(sandbox.home, Path::new("/home/someone"));
    assert_eq!(sandbox.image, sandbox::IMAGE);
    assert_eq!(sandbox.docker, Path::new("docker"));
    assert!(sandbox.read.is_empty() && sandbox.write.is_empty());
    let id = process::run(&Spec::new("id", ".").arguments(["-u"]));
    let id = String::from_utf8(id.stdout).unwrap();
    assert_eq!(sandbox.user.0.to_string(), id.trim());
}

#[cfg(target_os = "macos")]
#[test]
fn a_confined_process_cannot_read_the_home_directory_or_reach_the_network() {
    let home = Scratch::new();
    home.write("secret", "hidden");
    home.write("tools/tool", "readable");
    home.write("work/input", "writable");
    let mut sandbox = Sandbox::hiding(home.path());
    sandbox.read = vec![home.path().join("tools")];
    sandbox.write = vec![home.path().join("work")];
    let run = |script: &str| {
        let spec = Spec::new("sh", home.path().join("work")).arguments(["-c", script]);
        let output = process::run(&sandbox.wrap(spec));
        (
            output.success(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
        )
    };
    assert_eq!(run("cat ../tools/tool"), (true, "readable".to_string()));
    assert_eq!(
        run("cat input && echo more > output && cat output").1,
        "writablemore\n"
    );
    assert!(!run("cat ../secret").0);
    assert!(!run("ls ..").0);
    assert!(!run("echo changed > ../tools/tool").0);
    assert!(!run("echo new > ../created").0);
    assert!(!home.path().join("created").exists());
    assert!(!run("curl --silent --max-time 5 https://example.com").0);
    let loopback = "import socket\nserver = socket.create_server(('127.0.0.1', 0))\nclient = socket.create_connection(server.getsockname())\nclient.sendall(b'reached')\nprint(server.accept()[0].recv(7).decode())\n";
    home.write("work/loopback.py", loopback);
    assert_eq!(run("python3 loopback.py"), (true, "reached\n".to_string()));
}

proptest! {
    #[test]
    fn wrapping_keeps_the_command_at_the_end(
        arguments in prop::collection::vec("[a-z=/.-]{1,8}", 0..6),
        docker in any::<bool>(),
        seconds in 0u64..10_000,
    ) {
        let kind = if docker { Kind::Docker } else { Kind::Seatbelt };
        let spec = Spec::new("program", "/somewhere")
            .arguments(arguments.clone())
            .timeout(Duration::from_secs(seconds));
        let wrapped = sandbox(kind).wrap(spec);
        let mut tail = vec!["program".to_string()];
        tail.extend(arguments);
        prop_assert!(wrapped.arguments.ends_with(&tail));
        let limited = wrapped.arguments.contains(&seconds.max(1).to_string());
        prop_assert_eq!(limited, docker);
    }
}
