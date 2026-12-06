use std::fmt::Write as _;
use std::path::{Path, PathBuf};

#[allow(dead_code)]
#[path = "src/archive.rs"]
mod archive;
#[allow(dead_code)]
#[path = "src/http.rs"]
mod http;

const RELEASES: &str = "https://github.com/etaexpansion/assay/releases/download";
const ARCHIVE: &str = "basic.tar.zst";

fn pinned(reference: &Path) -> String {
    let text = std::fs::read_to_string(reference).unwrap();
    let revision = text
        .lines()
        .find_map(|line| line.strip_prefix("basic-revision"))
        .map(|rest| rest.trim_start_matches([' ', '=']).trim())
        .expect("reference.toml pins `basic-revision`");
    format!("basic-{revision}")
}

fn fetch(root: &Path, tag: &str) -> Result<(), String> {
    let releases = std::env::var("ASSAY_BASIC_URL").unwrap_or(RELEASES.to_string());
    let url = format!("{releases}/{tag}/{ARCHIVE}");
    let downloaded = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join(ARCHIVE);
    let staging = root
        .with_file_name(".assay")
        .join(format!("{tag}-{}", std::process::id()));
    http::download(&url, &downloaded)?;
    let _ = std::fs::remove_dir_all(&staging);
    archive::unpack(&downloaded, &staging)?;
    std::fs::write(staging.join(".revision"), tag).map_err(|error| error.to_string())?;
    if std::fs::rename(&staging, root).is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    Ok(())
}

fn collect(directory: &Path, found: &mut Vec<PathBuf>) {
    println!("cargo:rerun-if-changed={}", directory.display());
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for path in entries.flatten().map(|entry| entry.path()) {
        if path.is_dir() {
            collect(&path, found);
        } else {
            found.push(path);
        }
    }
}

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let root = manifest.parent().unwrap().join("basic");
    let tag = pinned(&manifest.parent().unwrap().join("reference.toml"));
    println!("cargo:rerun-if-env-changed=ASSAY_BASIC_URL");
    if !root.exists() {
        fetch(&root, &tag).unwrap_or_else(|error| {
            panic!(
                "the basic suite is not in `{}` and cannot be fetched: {error}\nunpack `{ARCHIVE}` from the release `{tag}` into that directory",
                root.display()
            )
        });
    }
    let held = std::fs::read_to_string(root.join(".revision")).unwrap_or(tag.clone());
    if held.trim() != tag {
        println!(
            "cargo:warning=`basic/` holds {} and reference.toml pins {tag}; remove `basic/` to fetch it",
            held.trim()
        );
    }
    let mut files = Vec::new();
    collect(&root, &mut files);
    files.sort();
    let mut generated =
        String::from("/// Every file of the basic suite, by its path within the suite.\n");
    generated.push_str("pub static FILES: &[(&str, &[u8])] = &[\n");
    for file in files {
        let name = file
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if name
            .split('/')
            .any(|part| part == "target" || part.starts_with('.'))
        {
            continue;
        }
        writeln!(
            generated,
            "    ({name:?}, include_bytes!({:?})),",
            file.display().to_string()
        )
        .unwrap();
    }
    generated.push_str("];\n");
    let output = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("basic.rs");
    std::fs::write(output, generated).unwrap();
    println!(
        "cargo:rustc-env=ASSAY_TARGET={}",
        std::env::var("TARGET").unwrap()
    );
    println!("cargo:rerun-if-changed=../reference.toml");
    let commit = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
        .unwrap_or("unknown".to_string());
    println!("cargo:rustc-env=ASSAY_COMMIT={commit}");
    println!("cargo:rerun-if-changed=../.git/HEAD");
}
