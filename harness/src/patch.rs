//! Patch files in the unified format, applied exactly: every line a patch
//! expects must be where the patch says it is.

use std::path::Path;

/// The changes a patch makes to one file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilePatch {
    /// The file, relative to the directory the patch applies to. `None`
    /// when the patch creates the file.
    pub old: Option<String>,
    /// The file after the patch. `None` when the patch deletes the file.
    pub new: Option<String>,
    /// The changes, in order.
    pub hunks: Vec<Hunk>,
}

/// One contiguous change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    /// The line of the old file the hunk starts at, counted from one.
    pub start: usize,
    /// The lines, each with its line ending.
    pub lines: Vec<(Line, String)>,
}

/// What a hunk says about a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line {
    /// It is in both files.
    Context,
    /// It is only in the old file.
    Removed,
    /// It is only in the new file.
    Added,
}

fn name(header: &str) -> Option<String> {
    let name = header.split('\t').next().unwrap_or_default().trim();
    let inner = name.split_once('/').map(|(_, inner)| inner.to_string());
    inner.filter(|_| name != "/dev/null")
}

/// Reads a patch. Text before the first file header is the patch's
/// explanation and is skipped.
///
/// # Errors
///
/// Returns a message when a hunk header cannot be read or a hunk comes
/// before any file header.
pub fn parse(text: &str) -> Result<Vec<FilePatch>, String> {
    let mut files: Vec<FilePatch> = Vec::new();
    let mut in_hunk = false;
    let mut lines = text.split_inclusive('\n').peekable();
    while let Some(line) = lines.next() {
        let body = line.strip_suffix('\n').unwrap_or(line);
        let headed = lines.peek().is_some_and(|next| next.starts_with("+++ "));
        if let (Some(old), true) = (body.strip_prefix("--- "), headed) {
            let new = lines.next().unwrap_or_default();
            files.push(FilePatch {
                old: name(old),
                new: name(new.trim_end().strip_prefix("+++ ").unwrap_or_default()),
                hunks: Vec::new(),
            });
            in_hunk = false;
        } else if let Some(header) = body.strip_prefix("@@ -") {
            let start = header.split([',', ' ']).next().unwrap_or_default();
            let start = start
                .parse()
                .map_err(|_| format!("`{body}` is not a hunk header"))?;
            let file = files
                .last_mut()
                .ok_or_else(|| format!("the hunk `{body}` names no file"))?;
            file.hunks.push(Hunk {
                start,
                lines: Vec::new(),
            });
            in_hunk = true;
        } else if let (true, Some(hunk)) = (
            in_hunk,
            files.last_mut().and_then(|file| file.hunks.last_mut()),
        ) {
            let kind = match line.chars().next() {
                Some(' ') => Line::Context,
                Some('-') => Line::Removed,
                Some('+') => Line::Added,
                Some('\\') => {
                    if let Some((_, last)) = hunk.lines.last_mut() {
                        last.pop();
                    }
                    continue;
                }
                _ => {
                    in_hunk = false;
                    continue;
                }
            };
            hunk.lines.push((kind, line[1..].to_string()));
        }
    }
    Ok(files)
}

/// Applies one file's hunks to its text.
///
/// # Errors
///
/// Returns a message naming the first line that is not what the patch
/// expects.
pub fn apply(original: &str, patch: &FilePatch) -> Result<String, String> {
    let old: Vec<&str> = original.split_inclusive('\n').collect();
    let mut result = String::new();
    let mut next = 0;
    for hunk in &patch.hunks {
        let start = hunk.start.saturating_sub(1).max(next).min(old.len());
        result.extend(old[next..start].iter().copied());
        next = start;
        for (kind, text) in &hunk.lines {
            if *kind != Line::Added {
                if old.get(next) != Some(&text.as_str()) {
                    return Err(format!(
                        "line {} is not `{}`",
                        next + 1,
                        text.trim_end_matches('\n')
                    ));
                }
                next += 1;
            }
            if *kind != Line::Removed {
                result.push_str(text);
            }
        }
    }
    result.extend(old[next..].iter().copied());
    Ok(result)
}

/// Applies a patch to the files under `directory` and returns the files it
/// changed, created, or deleted.
///
/// # Errors
///
/// Returns a message when the patch is not valid, names a file that is not
/// there, or expects a line that is not there.
///
/// # Panics
///
/// Panics when `directory` cannot be written.
pub fn apply_in(directory: &Path, text: &str) -> Result<Vec<String>, String> {
    let mut touched = Vec::new();
    for file in parse(text)? {
        let original = match &file.old {
            None => String::new(),
            Some(old) => std::fs::read_to_string(directory.join(old))
                .map_err(|error| format!("cannot read `{old}`: {error}"))?,
        };
        let shown = file.old.as_ref().or(file.new.as_ref());
        let shown = shown.cloned().unwrap_or_default();
        let patched = apply(&original, &file).map_err(|error| format!("`{shown}`: {error}"))?;
        if let Some(old) = file
            .old
            .as_ref()
            .filter(|old| file.new.as_ref() != Some(old))
        {
            let _ = std::fs::remove_file(directory.join(old));
        }
        if let Some(new) = &file.new {
            crate::scratch::write(&directory.join(new), patched);
        }
        touched.push(shown);
    }
    Ok(touched)
}
