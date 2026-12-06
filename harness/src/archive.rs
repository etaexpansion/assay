//! Archives: the compressed tar files a corpus is published as, and the
//! source archive of an upstream release.

use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

const COMPRESSION_LEVEL: i32 = 19;

/// Every file under `root`, as sorted paths relative to it. A directory that
/// cannot be read contributes nothing.
pub fn files(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        let entries = std::fs::read_dir(&directory).into_iter().flatten();
        for path in entries.flatten().map(|entry| entry.path()) {
            if path.is_dir() {
                pending.push(path);
            } else {
                found.push(path.strip_prefix(root).unwrap_or(&path).to_path_buf());
            }
        }
    }
    found.sort();
    found
}

/// Writes each of `entries`, which are files or directories named relative
/// to `directory`, into a compressed archive. The archive depends only on the
/// names and contents of the files.
///
/// # Errors
///
/// Returns a message when a file cannot be read or the archive cannot be
/// written.
pub fn pack(directory: &Path, entries: &[&str], archive: &Path) -> Result<(), String> {
    let names = entries.iter().flat_map(|entry| {
        let inside = files(&directory.join(entry));
        let nested: Vec<PathBuf> = inside
            .into_iter()
            .map(|file| Path::new(entry).join(file))
            .collect();
        if nested.is_empty() {
            vec![PathBuf::from(entry)]
        } else {
            nested
        }
    });
    let names: Vec<PathBuf> = names.collect();
    let written = File::create(archive)
        .and_then(|file| zstd::stream::write::Encoder::new(file, COMPRESSION_LEVEL))
        .and_then(|encoder| {
            let mut builder = tar::Builder::new(encoder);
            let appended = names.iter().try_for_each(|name| {
                std::fs::read(directory.join(name)).and_then(|contents| {
                    let mut header = tar::Header::new_gnu();
                    header.set_size(contents.len() as u64);
                    header.set_mode(0o644);
                    header.set_mtime(0);
                    builder.append_data(&mut header, name, contents.as_slice())
                })
            });
            appended.and_then(|()| builder.into_inner())
        })
        .and_then(|encoder| encoder.finish());
    written
        .map(drop)
        .map_err(|error| format!("cannot write `{}`: {error}", archive.display()))
}

/// Unpacks a compressed archive made by [`pack`] into `directory`.
///
/// # Errors
///
/// Returns a message when the archive cannot be read or is not valid.
pub fn unpack(archive: &Path, directory: &Path) -> Result<(), String> {
    File::open(archive)
        .and_then(zstd::stream::read::Decoder::new)
        .and_then(|decoder| tar::Archive::new(decoder).unpack(directory))
        .map_err(|error| format!("cannot unpack `{}`: {error}", archive.display()))
}

fn plain(path: &Path) -> bool {
    path.components()
        .all(|component| matches!(component, Component::Normal(_)))
}

/// Unpacks the files of a gzip-compressed source archive whose paths,
/// without the single top-level directory the archive wraps everything in,
/// start with one of `prefixes`.
///
/// # Errors
///
/// Returns a message when the archive cannot be read or is not valid.
pub fn unpack_source(archive: &Path, prefixes: &[String], directory: &Path) -> Result<(), String> {
    let wanted = |path: &Path| {
        plain(path)
            && prefixes
                .iter()
                .any(|prefix| path.starts_with(Path::new(prefix)))
    };
    let extract = |reader: &mut dyn Read| {
        tar::Archive::new(reader).entries().and_then(|entries| {
            entries.into_iter().try_for_each(|entry| {
                entry.and_then(|mut entry| {
                    let path = entry.path().map(|path| path.into_owned());
                    path.and_then(|path| {
                        let inner: PathBuf = path.components().skip(1).collect();
                        if !entry.header().entry_type().is_file() || !wanted(&inner) {
                            return Ok(());
                        }
                        let destination = directory.join(inner);
                        let parent = destination.parent().unwrap_or(directory);
                        std::fs::create_dir_all(parent)
                            .and_then(|()| entry.unpack(&destination))
                            .map(drop)
                    })
                })
            })
        })
    };
    File::open(archive)
        .and_then(|file| extract(&mut flate2::read::GzDecoder::new(file)))
        .map_err(|error| format!("cannot unpack `{}`: {error}", archive.display()))
}
