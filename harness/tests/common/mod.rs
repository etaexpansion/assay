#![allow(dead_code)]

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use assay::compiler::Compiler;
use assay::directives::Target;
use assay::run::Environment;
use assay::scratch::Scratch;
use assay::suite::{self, Test};

pub fn reference() -> PathBuf {
    PathBuf::from(std::env::var("ASSAY_TEST_RUSTC").unwrap_or("rustc".to_string()))
}

pub fn identity() -> Compiler {
    Compiler::new(reference())
}

pub fn script(scratch: &Scratch, name: &str, body: &str) -> PathBuf {
    let path = scratch.write(name, format!("#!/bin/sh\n{body}\n"));
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

pub fn fake_gh(tools: &Scratch) -> PathBuf {
    let state = tools.path().display().to_string();
    script(
        tools,
        "gh",
        &format!(
            "echo \"$@\" >> {state}/log\ncase \"$1 $2\" in\n\"auth status\") [ ! -e {state}/signed-out ] ;;\n\"release view\") [ -e {state}/assets ] && cat {state}/assets ;;\n\"release create\") [ ! -e {state}/fail ] || {{ echo 'create refused' >&2; exit 1; }}; mkdir -p {state}/published; shift 7; cp \"$@\" {state}/published/ ;;\n\"release upload\") [ ! -e {state}/fail ] || {{ echo 'upload refused' >&2; exit 1; }} ;;\nesac"
        ),
    )
}

pub fn fake_docker(scratch: &Scratch) -> PathBuf {
    script(
        scratch,
        "docker",
        "echo \"$@\" >> \"$0.log\"\nwhile [ \"$1\" != image:tag ]; do\ncase \"$1\" in\n--env) export \"$2\"; shift;;\n--workdir) cd \"$2\"; shift;;\nesac\nshift\ndone\nshift 5\nexec \"$@\"",
    )
}

pub fn saboteur(scratch: &Scratch, name: &str, body: &str) -> Compiler {
    let mut compiler = Compiler::new(script(scratch, name, body));
    compiler.compile_timeout = Duration::from_secs(20);
    compiler
}

pub fn files(entries: &[(&str, &str)]) -> Scratch {
    let scratch = Scratch::new();
    for (name, contents) in entries {
        scratch.write(name, contents);
    }
    scratch
}

pub fn load(root: &Path) -> Vec<Test> {
    suite::load_stated(root, "basic", &Target::host()).unwrap()
}

pub fn find<'a>(tests: &'a [Test], id: &str) -> &'a Test {
    tests
        .iter()
        .find(|test| test.id == id)
        .unwrap_or_else(|| panic!("no test `{id}`"))
}

pub fn empty_corpus(scratch: &Scratch) -> PathBuf {
    scratch.write(
        "empty-corpus/manifest.json",
        r#"{"tag":"corpus-none-0","release":"none","upstream":"none","assay":"none","tests":[],"seeds":[]}"#,
    );
    let expectations = format!(
        "empty-corpus/expected/{}/expectations.jsonl",
        Target::host().triple
    );
    scratch.write(&expectations, "");
    scratch.path().join("empty-corpus")
}

pub fn environment(scratch: &Scratch, suite: &Path) -> Environment {
    Environment {
        cache: scratch.path().join("cache"),
        basic: Some(suite.to_path_buf()),
        corpus: Some(empty_corpus(scratch)),
        crates_lock: Some(scratch.write(
            "no-crates.lock.toml",
            "reference = \"1.100.1\"\nrefreshed = \"never\"\n",
        )),
        work: scratch.path().join("work"),
        rustup: PathBuf::from("rustup"),
        ..Environment::default()
    }
}

type Served = Vec<(String, Vec<u8>)>;

pub struct Server {
    pub url: String,
    pub files: Arc<Mutex<Served>>,
    pub hits: Arc<Mutex<Vec<String>>>,
}

impl Server {
    pub fn add(&self, path: &str, body: Vec<u8>) {
        self.files.lock().unwrap().push((path.to_string(), body));
    }

    pub fn hits(&self) -> Vec<String> {
        self.hits.lock().unwrap().clone()
    }
}

pub fn serve() -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let server = Server {
        url: format!("http://{}", listener.local_addr().unwrap()),
        files: Arc::default(),
        hits: Arc::default(),
    };
    let (files, hits) = (server.files.clone(), server.hits.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else {
                continue;
            };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request = String::new();
            if reader.read_line(&mut request).is_err() {
                continue;
            }
            let mut header = String::new();
            while reader.read_line(&mut header).is_ok_and(|read| read > 2) {
                header.clear();
            }
            let path = request
                .split_whitespace()
                .nth(1)
                .unwrap_or_default()
                .to_string();
            hits.lock().unwrap().push(path.clone());
            let files = files.lock().unwrap();
            let found = files.iter().find(|(name, _)| *name == path);
            let (status, body) = match found {
                Some((_, body)) => ("200 OK", body.as_slice()),
                None => ("404 Not Found", &[][..]),
            };
            let head = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(body);
        }
    });
    server
}

pub fn config(scratch: &Scratch, candidate: &Path, extra: &str) -> PathBuf {
    scratch.write(
        "assay.toml",
        format!(
            "[candidate]\npath = {:?}\n{extra}",
            candidate.display().to_string()
        ),
    )
}

pub fn words(line: &[&str]) -> Vec<String> {
    line.iter().map(|word| word.to_string()).collect()
}

pub const FIXTURE: &[(&str, &str)] = &[
    (
        "run/pass.rs",
        "//@ run-pass\nfn main() { println!(\"hello\"); }\n",
    ),
    ("run/pass.stdout", "hello\n"),
    (
        "run/fail.rs",
        "//@ run-fail\n//@ needs-unwind\nfn main() { println!(\"first\"); panic!(\"stop\"); }\n",
    ),
    ("run/fail.stdout", "first\n"),
    (
        "run/status.rs",
        "//@ run-fail\n//@ failure-status: 7\nfn main() { std::process::exit(7); }\n",
    ),
    (
        "run/crash.rs",
        "//@ run-crash\nfn main() { std::process::abort(); }\n",
    ),
    (
        "run/arguments.rs",
        "//@ run-pass\n//@ run-flags: one 'two words'\n//@ exec-env: GREETING=hi\n//@ rustc-env: BUILT=yes\n\
         fn main() {\n    let arguments: Vec<String> = std::env::args().skip(1).collect();\n    \
         println!(\"{arguments:?} {} {}\", std::env::var(\"GREETING\").unwrap(), env!(\"BUILT\"));\n}\n",
    ),
    ("run/arguments.stdout", "[\"one\", \"two words\"] hi yes\n"),
    (
        "run/revisions.rs",
        "//@ run-pass\n//@ revisions: one two\n//@[two] compile-flags: --cfg extra\n\
         fn main() {\n    if cfg!(one) { println!(\"one\"); }\n    if cfg!(two) { println!(\"two {}\", cfg!(extra)); }\n}\n",
    ),
    ("run/revisions.stdout", "one\n"),
    ("run/revisions.two.stdout", "two true\n"),
    (
        "run/edition.rs",
        "//@ run-pass\n//@ edition: 2015\nfn main() { let async = 1; println!(\"{}\", async); }\n",
    ),
    ("run/edition.stdout", "1\n"),
    (
        "check/reject.rs",
        "fn main() {\n    let number: u8 = \"text\"; //~ ERROR mismatched\n}\n",
    ),
    (
        "check/accept.rs",
        "//@ check-pass\nfn main() {\n    let number: u8 = 1;\n}\n",
    ),
    (
        "check/build-fail.rs",
        "//@ build-fail\nfn main() {\n    let number: u8 = \"text\";\n    //~^ ERROR mismatched\n}\n",
    ),
    (
        "check/build-pass.rs",
        "//@ build-pass\n//@ compile-flags: --crate-type lib\npub fn double(number: u32) -> u32 { number * 2 }\n",
    ),
    (
        "aux/uses.rs",
        "//@ run-pass\n//@ aux-build: helper.rs\n//@ aux-crate: renamed=other-helper.rs\n//@ proc-macro: answer.rs\n\
         extern crate helper;\nfn main() { println!(\"{} {} {}\", helper::one(), renamed::two(), answer::answer!()); }\n",
    ),
    ("aux/uses.stdout", "1 2 42\n"),
    (
        "aux/auxiliary/helper.rs",
        "//@ aux-build: inner.rs\n//@ edition: 2021\nextern crate inner;\npub fn one() -> u32 { inner::one() }\n",
    ),
    ("aux/auxiliary/inner.rs", "pub fn one() -> u32 { 1 }\n"),
    (
        "aux/auxiliary/other-helper.rs",
        "//@ no-prefer-dynamic\n#![crate_type = \"rlib\"]\npub fn two() -> u32 { 2 }\n",
    ),
    (
        "aux/auxiliary/answer.rs",
        "extern crate proc_macro;\nuse proc_macro::TokenStream;\n\
         #[proc_macro]\npub fn answer(_: TokenStream) -> TokenStream { \"42\".parse().unwrap() }\n",
    ),
    (
        "run/bare-cfg.rs",
        "//@ run-pass\n//@ no-auto-check-cfg\nfn main() {}\n",
    ),
    (
        "aux/deep.rs",
        "//@ run-pass\n//@ aux-build: outer.rs\nfn main() {}\n",
    ),
    (
        "aux/auxiliary/outer.rs",
        "//@ aux-build: broken.rs\npub fn outer() {}\n",
    ),
    (
        "aux/broken.rs",
        "//@ run-pass\n//@ aux-build: broken.rs\nfn main() {}\n",
    ),
    (
        "aux/auxiliary/broken.rs",
        "pub fn broken() -> u32 { \"text\" }\n",
    ),
    (
        "skip/other-target.rs",
        "//@ run-pass\n//@ only-windows\nfn main() {}\n",
    ),
    (
        "skip/nightly.rs",
        "//@ run-pass\n#![feature(never_type)]\nfn main() { let _: Option<!> = None; }\n",
    ),
    (
        "skip/mir.rs",
        "//@ run-pass\n#![feature(custom_mir, core_intrinsics)]\nextern crate core;\nuse core::intrinsics::mir::*;\n\
         #[custom_mir(dialect = \"runtime\", phase = \"initial\")]\nfn one() -> u32 {\n    mir! {\n        {\n            RET = 1_u32;\n            Return()\n        }\n    }\n}\n\
         fn main() { println!(\"{}\", one()); }\n",
    ),
    ("skip/mir.stdout", "1\n"),
    (
        "skip/dylib.rs",
        "//@ build-pass\n//@ needs-crate-type: dylib\n//@ compile-flags: --crate-type dylib\npub fn nothing() {}\n",
    ),
    (
        "support/module.rs",
        "//@ ignore-auxiliary\npub fn included() {}\n",
    ),
    ("project/Cargo.toml", "[package]\nname = \"project\"\n"),
    ("project/src/lib.rs", "pub fn not_a_test() {}\n"),
];

pub fn tarball(entries: &[(String, String)], top: &str) -> Vec<u8> {
    let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut builder = tar::Builder::new(encoder);
    for (name, contents) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_size(contents.len() as u64);
        header.set_mode(0o644);
        builder
            .append_data(&mut header, format!("{top}/{name}"), contents.as_bytes())
            .unwrap();
    }
    builder.into_inner().unwrap().finish().unwrap()
}

pub const PROGRAM: &str = r#"#![recursion_limit = "1024"]
    #![feature(custom_mir, core_intrinsics)]
    #![allow(unused_parens, unused_assignments, overflowing_literals)]
    extern crate core;
    use core::intrinsics::mir::*;

    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    use std::sync::LazyLock;

    static mut H: LazyLock<DefaultHasher> = LazyLock::new(|| DefaultHasher::new());

    #[inline(never)]
    fn dump_var(
        val0: impl Hash,
        val1: impl Hash,
        val2: impl Hash,
        val3: impl Hash,
    ) {
        unsafe {
            val0.hash(LazyLock::force_mut(&mut H));
            val1.hash(LazyLock::force_mut(&mut H));
            val2.hash(LazyLock::force_mut(&mut H));
            val3.hash(LazyLock::force_mut(&mut H));
        }
    }
    #[custom_mir(dialect = "runtime", phase = "initial")]
pub fn fn0(mut _1: u64,mut _2: i32) -> u64 {
mir! {
type RET = u64;
let _3: u64;
let _4: i32;
let _5: Adt20;
let _6: ();
let _7: ();
let _8: u8;
{
_3 = _1 * 6364136223846793005_u64;
_4 = _2 + 7_i32;
_8 = 3_u8;
_3 = _3 ^ 1442695040888963407_u64;
_5 = Adt20 { fld0: 9_u8,fld1: _3 };
Goto(bb1)
}
bb1 = {
_4 = _4 * 3_i32;
_8 = _8 + _5.fld0;
Call(_3 = fn1(_5.fld1, _4), ReturnTo(bb2), UnwindUnreachable())
}
bb2 = {
RET = _3 >> 3_u8;
Call(_6 = dump_var(Move(_3), Move(_4), Move(_8), _7), ReturnTo(bb3), UnwindUnreachable())
}
bb3 = {
Return()
}

}
}
    #[custom_mir(dialect = "runtime", phase = "initial")]
pub fn fn1(mut _1: u64,mut _2: i32) -> u64 {
mir! {
type RET = u64;
let _3: u64;
let _4: ();
let _5: ();
{
_3 = _2 as u64;
RET = _1 + _3;
Call(_4 = dump_var(Move(_1), Move(_2), _5, _5), ReturnTo(bb1), UnwindUnreachable())
}
bb1 = {
Return()
}

}
}
pub fn main() {
                fn0(std::hint::black_box(SEED_u64), std::hint::black_box(11_i32));
                
                unsafe {
                    println!("hash: {}", H.finish());
                }
            
            }
#[derive(Debug)]
pub struct Adt20 {
fld0: u8,
fld1: u64,
}
#[derive(Debug)]
pub struct Adt21 {
fld0: u8,
}
"#;

pub fn program(seed: u64) -> String {
    PROGRAM.replace("SEED", &seed.to_string())
}

pub const BROKEN_SEED: u64 = 2;
pub const OPAQUE_SEED: u64 = 3;
pub const UNSOUND_SEED: u64 = 4;

const GENERATE: &str = r#"fn fill(text: &str, seed: &str) -> String {
    text.replace("SEED", WHICH)
}

fn main() {
    let seed = std::env::args().nth(1).unwrap();
    match seed.as_str() {
        "2" => std::process::exit(1),
        "3" => println!("fn main() {{ this is not a program }}"),
        _ => print!("{}", fill(include_str!("program.rs"), &seed)),
    }
}
"#;

pub const GENERATE_PATCH: &str = "The generator has to put the seed in.\n\
--- a/generate/src/main.rs\n+++ b/generate/src/main.rs\n@@ -1,3 +1,3 @@\n fn fill(text: &str, seed: &str) -> String {\n\
-    text.replace(\"SEED\", \"wrong\")\n+    text.replace(\"SEED\", seed)\n }\n";

pub fn generator_tree(patched: bool, extra: &[(String, String)]) -> Vec<(String, String)> {
    let which = if patched { "seed" } else { "\"wrong\"" };
    let own = |name: &str, contents: &str| (name.to_string(), contents.to_string());
    let mut tree = vec![
        own(
            "Cargo.toml",
            "[workspace]\nmembers = [\"generate\"]\nresolver = \"2\"\n",
        ),
        own(
            "generate/Cargo.toml",
            "[package]\nname = \"generate\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        own("generate/src/main.rs", &GENERATE.replace("WHICH", which)),
        own("generate/src/program.rs", PROGRAM),
        own("config.toml.example", "bb_max_len = 32\n"),
    ];
    tree.extend(extra.iter().cloned());
    tree
}

pub fn preimage(patch: &str) -> Vec<(String, String)> {
    let files = assay::patch::parse(patch).unwrap();
    let old = |file: &assay::patch::FilePatch| {
        let mut lines: Vec<String> = Vec::new();
        for hunk in &file.hunks {
            while lines.len() + 1 < hunk.start {
                lines.push("\n".to_string());
            }
            let kept = hunk
                .lines
                .iter()
                .filter(|(kind, _)| *kind != assay::patch::Line::Added);
            lines.extend(kept.map(|(_, text)| text.clone()));
        }
        (file.old.clone().unwrap(), lines.concat())
    };
    files.iter().map(old).collect()
}

pub fn fake_rustup(scratch: &Scratch, miri: bool) -> PathBuf {
    let setup = if miri {
        "echo \"$MIRI_SYSROOT\"; exit 0"
    } else {
        "exit 1"
    };
    let body = format!(
        "case \"$*\" in\n\
         *\"cargo miri setup\"*) {setup};;\n\
         *\" miri --sysroot \"*)\n\
         for last; do :; done\n\
         if grep -q 'black_box(4_u64)' \"$last\"; then echo 'error: Undefined Behavior: made up' >&2; exit 1; fi\n\
         echo checked; exit 0;;\n\
         esac\n\
         exec rustup \"$@\""
    );
    script(
        scratch,
        if miri {
            "rustup-with-miri"
        } else {
            "rustup-without-miri"
        },
        &body,
    )
}

pub fn miscompiler(scratch: &Scratch) -> PathBuf {
    picky_miscompiler(scratch, "")
}

pub fn picky_miscompiler(scratch: &Scratch, token: &str) -> PathBuf {
    let body = format!(
        "{:?} \"$@\" || exit $?\n\
         case \"$*\" in *opt-level=3*) ;; *) exit 0;; esac\n\
         for argument; do\n\
         case \"$argument\" in *.rs) grep -q '{token}' \"$argument\" || exit 0;; esac\n\
         done\n\
         previous=\n\
         for argument; do\n\
         if [ \"$previous\" = -o ]; then printf '#!/bin/sh\\necho \"hash: 0\"\\n' > \"$argument\"; fi\n\
         previous=$argument\n\
         done",
        reference().display().to_string()
    );
    script(scratch, &format!("miscompiler-{}", token.len()), &body)
}

pub fn library(upstream: &Scratch) {
    let manifest = |name: &str, line: usize, settings: &str| {
        let head = format!(
            "[package]\nname = \"{name}\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\n[lints.rust.unexpected_cfgs]\nlevel = \"warn\"\ncheck-cfg = [\n"
        );
        let padding = "    'cfg(padding)',\n".repeat(line - 1 - head.lines().count());
        format!("{head}{padding}{settings}]\n")
    };
    upstream.write(
        "library/coretests/Cargo.toml",
        manifest(
            "coretests",
            37,
            "    'cfg(target_has_reliable_f128)',\n    'cfg(target_has_reliable_f128_math)',\n",
        ),
    );
    upstream.write(
        "library/coretests/src/lib.rs",
        "#![feature(never_type)]\n\n#[test]\nfn never() {\n    let never: Option<!> = None;\n    assert!(never.is_none());\n}\n",
    );
    upstream.write(
        "library/alloctests/Cargo.toml",
        manifest(
            "alloctests",
            48,
            "    'cfg(no_sync)',\n    'cfg(randomized_layouts)',\n",
        ),
    );
    upstream.write(
        "library/alloctests/src/lib.rs",
        "#[path = \"../../alloc/src/shared.rs\"]\nmod shared;\n\n#[test]\nfn shares() {\n    assert_eq!(shared::value(), 7);\n}\n",
    );
    upstream.write(
        "library/alloc/src/shared.rs",
        "pub fn value() -> u32 {\n    7\n}\n",
    );
    let registry =
        "source = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"aa\"\n";
    upstream.write(
        "library/Cargo.lock",
        format!(
            "# This file is automatically @generated by Cargo.\n# It is not intended for manual editing.\nversion = 4\n\n[[package]]\nname = \"alloctests\"\nversion = \"0.0.0\"\n\n[[package]]\nname = \"coretests\"\nversion = \"0.0.0\"\n\n[[package]]\nname = \"rand\"\nversion = \"0.9.5\"\n{registry}\n[[package]]\nname = \"rand_xorshift\"\nversion = \"0.4.0\"\n{registry}"
        ),
    );
    let patches = assay::corpus::import::patches();
    let package = patches
        .iter()
        .find(|(name, _)| name == "std-tests-package.patch");
    let targets = package.unwrap().1.lines();
    for path in targets.filter_map(|line| line.strip_prefix("+path = \"")) {
        let path = path.trim_end_matches('"');
        let file = format!("library/std/tests/{path}");
        match path {
            "lib.rs" => {}
            "pipe_subprocess.rs" => drop(upstream.write(&file, "fn main() {}\n")),
            "sync/lib.rs" => {
                let features = "#![feature(reentrant_lock)]\n#![feature(std_internals)]\n#![feature(sync_nonpoison)]\n#![feature(nonpoison_condvar)]\n#![feature(nonpoison_mutex)]\n#![feature(nonpoison_rwlock)]\n";
                let text = format!(
                    "{}{features}#![allow(internal_features)]\n\n#[test]\nfn poisons() {{\n    let lock = std::sync::Mutex::new(1);\n    let guard: std::sync::poison::MutexGuard<'_, i32> = lock.lock().unwrap();\n    assert_eq!(*guard, 1);\n}}\n",
                    "\n".repeat(7)
                );
                drop(upstream.write(&file, text));
            }
            _ => drop(upstream.write(&file, "")),
        }
    }
    upstream.write(
        "library/std/tests/.cargo/config.toml",
        "[source.crates-io]\nreplace-with = \"vendored\"\n\n[source.vendored]\ndirectory = \"vendor\"\n",
    );
    let padding = "#\n".repeat(23);
    upstream.write(
        "src/tools/run-make-support/Cargo.toml",
        format!(
            "[package]\nname = \"run_make_support\"\nversion = \"0.0.0\"\nedition = \"2024\"\n{padding}\n[lib]\ncrate-type = [\"lib\", \"dylib\"]\n"
        ),
    );
    upstream.write(
        "src/tools/run-make-support/src/lib.rs",
        "pub fn rustc() -> std::process::Command {\n    std::process::Command::new(std::env::var(\"RUSTC\").unwrap())\n}\n",
    );
    upstream.write("src/build_helper/README.md", "");
    upstream.write("src/rustdoc-json-types/README.md", "");
    upstream.write("src/stage0", "");
    upstream.write(
        "Cargo.lock",
        "# This file is automatically @generated by Cargo.\n# It is not intended for manual editing.\nversion = 4\n\n[[package]]\nname = \"run_make_support\"\nversion = \"0.0.0\"\n",
    );
    upstream.write(
        "tests/run-make/hello/rmake.rs",
        "use run_make_support::rustc;\n\nfn main() {\n    assert!(rustc().args([\"hello.rs\", \"-o\", \"hello\"]).status().unwrap().success());\n    let output = std::process::Command::new(\"./hello\").output().unwrap();\n    assert_eq!(output.stdout, b\"hello\\n\");\n}\n",
    );
    upstream.write(
        "tests/run-make/hello/hello.rs",
        "fn main() {\n    println!(\"hello\");\n}\n",
    );
    for (name, version) in [("rand", "0.9.5"), ("rand_xorshift", "0.4.0")] {
        let directory = format!("library/std/tests/vendor/{name}");
        upstream.write(
            &format!("{directory}/Cargo.toml"),
            format!(
                "[package]\nname = \"{name}\"\nversion = \"{version}\"\nedition = \"2021\"\n\n[features]\nalloc = []\n"
            ),
        );
        upstream.write(&format!("{directory}/src/lib.rs"), "");
        upstream.write(
            &format!("{directory}/.cargo-checksum.json"),
            "{\"files\":{},\"package\":\"aa\"}",
        );
    }
}
