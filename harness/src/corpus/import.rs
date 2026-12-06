//! The import rules, and the step of a corpus build that applies them to an
//! upstream tree.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;

use crate::config::Pin;
use crate::corpus::{self, Entry, Kind, Manifest};
use crate::directives::{self, Target};
use crate::select::{self, Tier};
use crate::suite::{self, Test};
use crate::{archive, patch, recipe, scratch};

/// Which upstream tests a corpus takes, read from `oracles/import.toml`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Rules {
    /// The targets a corpus serves. A test for none of them is dropped.
    pub targets: Vec<String>,
    /// The upstream license files a corpus carries.
    pub licenses: Vec<String>,
    /// The extensions of snapshot files, which are not copied.
    pub snapshots: Vec<String>,
    /// Features of the compiler's own internals. A test that turns one on is
    /// dropped.
    pub internal_features: Vec<String>,
    /// Text that marks a test as observing the compiler's internals. A test
    /// that contains any is dropped.
    pub internals: Vec<String>,
    /// Text that marks a test as depending on unspecified behavior. A test
    /// that contains any is quarantined when expectations are recorded.
    pub unspecified: Vec<String>,
    /// The upstream directories tests come from.
    #[serde(default)]
    pub source: Vec<Source>,
    /// Tests left out by hand.
    #[serde(default)]
    pub exclude: Vec<Exclusion>,
    /// The upstream cargo packages of tests.
    #[serde(default)]
    pub package: Vec<Package>,
    /// The upstream `run-make` scripts.
    #[serde(default)]
    pub run_make: Option<RunMake>,
}

/// The upstream `run-make` scripts and the library they are written
/// against.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct RunMake {
    /// The upstream directory that holds one directory for each script.
    pub upstream: String,
    /// The package of the support library.
    pub support: Package,
    /// Text that marks a script as telling the compiler which linker to
    /// run, or how. A script that contains any needs the `external-linker`
    /// capability.
    #[serde(default)]
    pub external_linker: Vec<String>,
    /// The start of the name of each method whose calls are taken out of
    /// the scripts, before the drop rules look at them.
    #[serde(default)]
    pub strip: Vec<String>,
    /// The scripts that are dropped.
    #[serde(default)]
    pub drop: Vec<Marked>,
}

/// A rule that drops the scripts containing any of some texts.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Marked {
    /// Why such a script is dropped.
    pub reason: String,
    /// The texts.
    pub contains: Vec<String>,
}

/// One upstream cargo package of tests.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Package {
    /// The package's name.
    pub name: String,
    /// Its directory in the upstream tree.
    pub upstream: String,
    /// Other upstream directories and files its sources reach for.
    #[serde(default)]
    pub beside: Vec<String>,
    /// The upstream lock file that fixes what it depends on.
    pub lock: String,
    /// The packages it depends on directly, for a package that a patch
    /// creates and the upstream lock file therefore does not know.
    #[serde(default)]
    pub needs: Vec<String>,
}

/// One upstream directory of tests.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Source {
    /// Its directory in the corpus.
    pub name: String,
    /// Its path in the upstream tree.
    pub upstream: String,
    /// Text put at the top of each of its test files.
    #[serde(default)]
    pub prepend: String,
    /// How many tests of each of its subdirectories join the quick tier.
    #[serde(default)]
    pub quick_per_directory: usize,
}

/// A test left out by hand.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Exclusion {
    /// The file, relative to the corpus's `tests` directory.
    pub path: String,
    /// Why it is left out.
    pub reason: String,
}

impl Rules {
    /// Reads rules from the text of an `import.toml`.
    ///
    /// # Errors
    ///
    /// Returns a message when the text is not valid.
    pub fn parse(text: &str) -> Result<Rules, String> {
        toml::from_str(text).map_err(|error| format!("the import rules are not valid: {error}"))
    }

    /// The rules compiled into this binary.
    pub fn built_in() -> Rules {
        Rules::parse(include_str!("../../../oracles/import.toml")).expect("import.toml is valid")
    }

    /// The paths of the upstream tree a build reads.
    pub fn prefixes(&self) -> Vec<String> {
        let sources = self.source.iter().map(|source| source.upstream.clone());
        let scripts = self.run_make.iter();
        let packages = self.package.iter();
        let packages = packages.chain(scripts.clone().map(|scripts| &scripts.support));
        let packages = packages.flat_map(|package| {
            let own = [package.upstream.clone(), package.lock.clone()];
            own.into_iter().chain(package.beside.iter().cloned())
        });
        let scripts = scripts.map(|scripts| scripts.upstream.clone());
        let licenses = self.licenses.iter().cloned();
        let mut prefixes: Vec<String> = Vec::new();
        for prefix in sources.chain(packages).chain(scripts).chain(licenses) {
            if !prefixes.contains(&prefix) {
                prefixes.push(prefix);
            }
        }
        prefixes
    }
}

/// The patches compiled into this binary, each with its name. A patch names
/// files by their upstream paths.
pub fn patches() -> Vec<(String, String)> {
    let patches = [
        (
            "library-workspaces.patch",
            include_str!("../../../oracles/edits/library-workspaces.patch"),
        ),
        (
            "run-make-support-workspace.patch",
            include_str!("../../../oracles/edits/run-make-support-workspace.patch"),
        ),
        (
            "std-sync-feature.patch",
            include_str!("../../../oracles/edits/std-sync-feature.patch"),
        ),
        (
            "std-tests-package.patch",
            include_str!("../../../oracles/edits/std-tests-package.patch"),
        ),
    ];
    let owned = |(name, text): (&str, &str)| (name.to_string(), text.to_string());
    patches.into_iter().map(owned).collect()
}

fn field<'a>(block: &'a str, key: &str) -> &'a str {
    let line = block.lines().find_map(|line| line.strip_prefix(key));
    line.map_or("", |value| value.trim_matches('"'))
}

fn identity(block: &str) -> [&str; 3] {
    ["name = ", "version = ", "source = "].map(|key| field(block, key))
}

fn listed(block: &str) -> Option<(&str, &str, &str)> {
    let (head, rest) = block.split_once("dependencies = [\n")?;
    let (listed, tail) = rest.split_once(']')?;
    Some((head, listed, tail))
}

fn named(line: &str) -> Vec<&str> {
    let words = line.trim().trim_end_matches(',').trim_matches('"');
    let words = words.splitn(3, ' ');
    words.map(|word| word.trim_matches(['(', ')'])).collect()
}

fn fits(named: &[&str], block: &str) -> bool {
    block.starts_with("[[package]]") && named.iter().zip(identity(block)).all(|(a, b)| *a == b)
}

/// A `Cargo.lock` cut down to `package` and everything it depends on,
/// directly or through another package, written as cargo writes a lock file
/// that holds only those: an entry names each package it depends on by as
/// little as tells it apart from the others. A package the lock file does
/// not know gets an entry, at version `0.0.0`, that depends on `needs`.
pub fn prune(lock: &str, package: &str, needs: &[String]) -> String {
    let own = format!(
        "[[package]]\nname = \"{package}\"\nversion = \"0.0.0\"\ndependencies = [\n{}]",
        needs
            .iter()
            .map(|name| format!(" \"{name}\",\n"))
            .collect::<String>()
    );
    let mut blocks: Vec<&str> = lock.split("\n\n").map(str::trim_end).collect();
    if !needs.is_empty() && !blocks.iter().any(|block| fits(&[package], block)) {
        let after = |block: &&str| fits(&[], block) && field(block, "name = ") > package;
        let place = blocks.iter().position(after).unwrap_or(blocks.len());
        blocks.insert(place, &own);
    }
    let reached = |block: &str| {
        let lines = listed(block).map_or("", |(_, listed, _)| listed).lines();
        let lines: Vec<Vec<&str>> = lines.map(named).collect();
        let found = blocks.iter().enumerate();
        let found = found.filter(|(_, other)| lines.iter().any(|named| fits(named, other)));
        found.map(|(index, _)| index).collect::<Vec<usize>>()
    };
    let start = blocks.iter().enumerate();
    let start = start.filter(|(_, block)| fits(&[package], block));
    let mut kept: std::collections::BTreeSet<usize> = start.map(|(index, _)| index).collect();
    let mut size = usize::MAX;
    while kept.len() != size {
        size = kept.len();
        let found: Vec<usize> = kept
            .iter()
            .flat_map(|index| reached(blocks[*index]))
            .collect();
        kept.extend(found);
    }
    let kept: Vec<&str> = kept.into_iter().map(|index| blocks[index]).collect();
    let short = |line: &str| {
        let named = named(line);
        let found = kept.iter().find(|block| fits(&named, block));
        let [name, version, source] = found.map_or([""; 3], |block| identity(block));
        let same = |words: usize| {
            let alike = kept
                .iter()
                .filter(|block| fits(&[name, version][..words], block));
            alike.count() == 1
        };
        match found {
            None => format!("{line}\n"),
            Some(_) if same(1) => format!(" \"{name}\",\n"),
            Some(_) if same(2) => format!(" \"{name} {version}\",\n"),
            Some(_) => format!(" \"{name} {version} ({source})\",\n"),
        }
    };
    let written = |block: &str| match listed(block) {
        Some((head, listed, tail)) => {
            let lines: String = listed.lines().map(short).collect();
            format!("{head}dependencies = [\n{lines}]{tail}")
        }
        None => block.to_string(),
    };
    let wanted = |block: &&&str| !block.starts_with("[[package]]") || kept.contains(block);
    let pruned: Vec<String> = blocks
        .iter()
        .filter(wanted)
        .map(|block| written(block))
        .collect();
    format!("{}\n", pruned.join("\n\n").trim_end())
}

fn read(upstream: &Path, file: &str) -> Result<Vec<u8>, String> {
    std::fs::read(upstream.join(file))
        .map_err(|error| format!("cannot read `{file}` in `{}`: {error}", upstream.display()))
}

fn missing(upstream: &Path, directory: &str) -> String {
    format!(
        "the upstream tree `{}` has no `{directory}`",
        upstream.display()
    )
}

fn tree(upstream: &Path, path: &str) -> Vec<(String, Vec<u8>)> {
    let from = upstream.join(path);
    let inside = archive::files(&from).into_iter().map(|file| {
        let name = format!("{path}/{}", file.to_string_lossy().replace('\\', "/"));
        (name, from.join(file))
    });
    let alone = from.is_file().then(|| (path.to_string(), from.clone()));
    let read = |(name, file): (String, std::path::PathBuf)| {
        (
            name,
            std::fs::read(file).expect("a listed file can be read"),
        )
    };
    inside.chain(alone).map(read).collect()
}

fn packages(rules: &Rules, upstream: &Path, corpus: &Path) -> Result<Vec<corpus::Package>, String> {
    let root = corpus.join("packages");
    let mut entries = Vec::new();
    let support = rules
        .run_make
        .iter()
        .map(|scripts| (&scripts.support, false));
    let tested = rules.package.iter().map(|package| (package, true));
    for (package, listed) in tested.chain(support) {
        for path in [&package.upstream].into_iter().chain(&package.beside) {
            let files = tree(upstream, path);
            if files.is_empty() {
                return Err(missing(upstream, path));
            }
            for (name, contents) in files {
                scratch::write(&root.join(name), contents);
            }
        }
        let lock = read(upstream, &package.lock)?;
        let lock = String::from_utf8_lossy(&lock);
        let lock = prune(&lock, &package.name, &package.needs);
        scratch::write(&root.join(&package.upstream).join("Cargo.lock"), lock);
        entries.extend(listed.then(|| corpus::Package {
            id: format!("oracle/{}", package.upstream),
            path: package.upstream.clone(),
            tags: package.upstream.split('/').map(str::to_string).collect(),
            tier: Tier::Full,
        }));
    }
    Ok(entries)
}

fn patched(rules: &Rules, patches: &[(String, String)], corpus: &Path) -> Result<(), String> {
    let scripts = rules.run_make.is_some();
    let packages = scripts || !rules.package.is_empty();
    for (name, text) in patches {
        let files = patch::parse(text).unwrap_or_default();
        let first = files.first();
        let first = first.and_then(|file| file.old.as_ref().or(file.new.as_ref()));
        let tests = first.is_some_and(|path| path.starts_with("tests/"));
        if [packages, scripts][usize::from(tests)] {
            let root = corpus.join(["packages", ""][usize::from(tests)]);
            patch::apply_in(&root, text)
                .map_err(|error| format!("the patch `{name}` does not apply: {error}"))?;
        }
    }
    Ok(())
}

fn comment(rest: &[u8]) -> usize {
    let mut depth = 0usize;
    let mut at = 0;
    while at < rest.len() {
        if rest[at..].starts_with(b"/*") {
            depth += 1;
            at += 2;
        } else if rest[at..].starts_with(b"*/") {
            depth -= 1;
            at += 2;
            if depth == 0 {
                break;
            }
        } else {
            at += 1;
        }
    }
    at
}

fn string(rest: &[u8]) -> usize {
    let mut at = 1;
    while at < rest.len() && rest[at] != b'"' {
        at += 1 + usize::from(rest[at] == b'\\');
    }
    (at + 1).min(rest.len())
}

fn character(rest: &[u8]) -> usize {
    let lead = rest.get(1).copied().unwrap_or(0);
    if lead == b'\\' {
        let close = rest.iter().skip(3).position(|byte| *byte == b'\'');
        return close.map_or(rest.len(), |close| close + 4);
    }
    let width = (lead.leading_ones() as usize).max(1);
    if rest.get(1 + width) == Some(&b'\'') {
        width + 2
    } else {
        1
    }
}

fn word(rest: &[u8]) -> usize {
    let named = |byte: &u8| byte.is_ascii_alphanumeric() || *byte == b'_';
    rest.iter().take_while(|byte| named(byte)).count()
}

fn hashes(rest: &[u8]) -> usize {
    rest.iter().take_while(|byte| **byte == b'#').count()
}

fn raw(rest: &[u8]) -> Option<usize> {
    let name = word(rest);
    let fence = hashes(&rest[name..]);
    let open = name + fence;
    let raw = matches!(&rest[..name], b"r" | b"br" | b"cr") && rest.get(open) == Some(&b'"');
    if !raw {
        return None;
    }
    let closes = |at: &usize| rest[*at] == b'"' && hashes(&rest[at + 1..]) >= fence;
    let close = (open + 1..rest.len()).find(closes);
    Some(close.map_or(rest.len(), |close| close + 1 + fence))
}

fn token(rest: &[u8]) -> usize {
    if rest.starts_with(b"//") {
        let end = rest.iter().position(|byte| *byte == b'\n');
        end.unwrap_or(rest.len())
    } else if rest.starts_with(b"/*") {
        comment(rest)
    } else if rest[0] == b'"' {
        string(rest)
    } else if rest[0] == b'\'' {
        character(rest)
    } else {
        raw(rest).unwrap_or_else(|| word(rest).max(1))
    }
}

fn blank(rest: &[u8]) -> usize {
    rest.iter()
        .take_while(|byte| byte.is_ascii_whitespace())
        .count()
}

fn call(script: &str, at: usize, methods: &[String]) -> Option<usize> {
    let text = script.as_bytes();
    if text.get(at) != Some(&b'.') {
        return None;
    }
    let name = at + 1 + word(&text[at + 1..]);
    let stripped = |method: &String| script[at + 1..name].starts_with(method.as_str());
    if text.get(name) != Some(&b'(') || !methods.iter().any(stripped) {
        return None;
    }
    let mut depth = 0usize;
    let mut at = name;
    while at < text.len() {
        depth += usize::from(text[at] == b'(');
        depth -= usize::from(text[at] == b')');
        at += token(&text[at..]);
        if depth == 0 {
            return Some(at);
        }
    }
    None
}

fn calls(script: &str, at: usize, methods: &[String]) -> Option<usize> {
    let text = script.as_bytes();
    let mut end = call(script, at, methods)?;
    while let Some(next) = call(script, end + blank(&text[end..]), methods) {
        end = next;
    }
    Some(end)
}

/// Takes out of a `run-make` script every call to a method whose name
/// starts with one of `methods`, with its arguments. A statement that is
/// left as a lone name goes too, since it would move the value out of
/// reach of the statements after it. Text in comments, strings and
/// character literals is left alone, and so is a call whose arguments
/// never close.
#[must_use]
pub fn strip(script: &str, methods: &[String]) -> String {
    let text = script.as_bytes();
    let named = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    let mut kept = String::new();
    let mut from = 0;
    let mut at = 0;
    let mut last = [b';'; 2];
    let mut receiver = 0;
    while at < text.len() {
        if let Some(end) = calls(script, at, methods) {
            let close = end + blank(&text[end..]);
            let starts = matches!(last[0], b';' | b'{' | b'}') && receiver >= from;
            let alone = starts && named(last[1]) && text.get(close) == Some(&b';');
            let (start, end) = if alone {
                last = [b';'; 2];
                (receiver, close + 1)
            } else {
                (at, end)
            };
            kept.push_str(&script[from..start]);
            from = end;
            at = end;
        } else {
            let rest = &text[at..];
            if blank(&rest[..1]) == 0 && !rest.starts_with(b"//") && !rest.starts_with(b"/*") {
                last = [last[1], rest[0]];
                receiver = at;
            }
            at += token(rest);
        }
    }
    kept.push_str(&script[from..]);
    kept
}

fn copy_scripts(rules: &RunMake, upstream: &Path, corpus: &Path) -> Result<(), String> {
    let files = tree(upstream, &rules.upstream);
    if files.is_empty() {
        return Err(missing(upstream, &rules.upstream));
    }
    for (name, contents) in files {
        scratch::write(&corpus.join(name), contents);
    }
    Ok(())
}

fn scripts(
    rules: &Rules,
    targets: &[Target],
    corpus: &Path,
    dropped_by: &mut BTreeMap<String, usize>,
) -> Vec<corpus::Script> {
    let mut entries = Vec::new();
    let Some(scripts) = &rules.run_make else {
        return entries;
    };
    let root = corpus.join(&scripts.upstream);
    let found = std::fs::read_dir(&root).into_iter().flatten().flatten();
    let mut found: Vec<String> = found
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    found.sort();
    for name in found {
        let directory = root.join(&name);
        let written = suite::text(&directory.join(recipe::SCRIPT));
        let script = strip(&written, &scripts.strip);
        if script != written {
            scratch::write(&directory.join(recipe::SCRIPT), &script);
        }
        let sources = archive::files(&directory);
        let sources = sources
            .iter()
            .filter(|file| file.extension().is_some_and(|rs| rs == "rs"));
        let sources: String = sources
            .map(|file| suite::text(&directory.join(file)))
            .collect();
        let props: Vec<directives::Props> = targets
            .iter()
            .map(|target| directives::parse(&script, None, target))
            .collect();
        let unsupported = props.iter().find_map(|props| props.unsupported.first());
        let features = directives::features(&sources);
        let internal = |feature: &String| rules.internal_features.contains(feature);
        let marked = |rule: &&Marked| {
            rule.contains
                .iter()
                .any(|text| script.contains(text.as_str()))
        };
        let reason = if let Some(directive) = unsupported {
            Some(format!("uses the directive `{directive}`"))
        } else if !props.iter().any(|props| props.applicable) {
            Some("is for other targets".to_string())
        } else if features.iter().any(internal) {
            Some("turns on an internal feature".to_string())
        } else {
            scripts
                .drop
                .iter()
                .find(marked)
                .map(|rule| rule.reason.clone())
        };
        let dropped = reason.is_some() || script.is_empty();
        for reason in reason.into_iter().filter(|_| !script.is_empty()) {
            *dropped_by.entry(reason).or_insert(0) += 1;
        }
        if dropped {
            let _ = std::fs::remove_dir_all(&directory);
            let _ = std::fs::remove_file(&directory);
            continue;
        }
        let linker = scripts.external_linker.iter();
        entries.push(corpus::Script {
            id: format!("oracle/run-make/{name}"),
            path: format!("{}/{name}", scripts.upstream),
            nightly: !features.is_empty(),
            external_linker: linker.clone().any(|text| script.contains(text.as_str())),
            crate_types: recipe::crate_types(&sources),
            tags: vec!["run-make".to_string(), name],
            tier: Tier::Full,
        });
    }
    entries
}

/// What converting an upstream tree produced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Converted {
    /// The manifest, which is also written into the corpus.
    pub manifest: Manifest,
    /// How many tests each rule dropped.
    pub dropped: BTreeMap<String, usize>,
}

/// Why the rules drop a test, if they do. `source` is the text of the test
/// and of its auxiliary crates, and `revisions` holds the same revision of
/// the same file as read for each target the corpus serves.
pub fn dropped(rules: &Rules, path: &str, source: &str, revisions: &[&Test]) -> Option<String> {
    let unsupported = revisions
        .iter()
        .find_map(|test| test.props.unsupported.first());
    let features = directives::features(source);
    if rules.exclude.iter().any(|exclusion| exclusion.path == path) {
        Some("left out by hand".to_string())
    } else if let Some(directive) = unsupported {
        Some(format!("uses the directive `{directive}`"))
    } else if !revisions.iter().any(|test| test.props.applicable) {
        Some("is for other targets".to_string())
    } else if features
        .iter()
        .any(|feature| rules.internal_features.contains(feature))
    {
        Some("turns on an internal feature".to_string())
    } else if rules
        .internals
        .iter()
        .any(|marker| source.contains(marker.as_str()))
    {
        Some("observes the compiler's internals".to_string())
    } else {
        None
    }
}

fn entry(path: &str, source: &str, test: &Test) -> Entry {
    let mode = test.props.mode;
    let kind = match (mode.rejects(), mode.runs()) {
        (true, _) => Kind::Reject,
        (false, true) => Kind::Run,
        (false, false) => Kind::Accept,
    };
    let mut tags = test.tags.clone();
    let features = directives::features(source);
    tags.extend(test.nightly.then(|| "nightly".to_string()));
    tags.extend(features.iter().map(|feature| format!("feature-{feature}")));
    Entry {
        id: test.id.clone(),
        path: path.to_string(),
        kind,
        tags,
        tier: if test.nightly { Tier::Soak } else { Tier::Full },
    }
}

fn copy(rules: &Rules, source: &Source, upstream: &Path, tests: &Path) -> Result<(), String> {
    let from = upstream.join(&source.upstream);
    let files = archive::files(&from);
    if files.is_empty() {
        return Err(missing(upstream, &source.upstream));
    }
    for file in files {
        let extension = file.extension().unwrap_or_default().to_string_lossy();
        if rules
            .snapshots
            .iter()
            .any(|snapshot| *snapshot == extension)
        {
            continue;
        }
        let support = file
            .components()
            .any(|component| component.as_os_str() == "auxiliary");
        let mut contents = Vec::new();
        if extension == "rs" && !support {
            contents.extend(source.prepend.bytes());
        }
        contents.extend(std::fs::read(from.join(&file)).expect("a listed file can be read"));
        scratch::write(&tests.join(&source.name).join(file), contents);
    }
    Ok(())
}

/// Builds the tests of a corpus in `corpus` from the upstream tree at
/// `upstream`: copies the files the rules take, the license texts, the
/// cargo packages and the `run-make` scripts, applies `patches` to the
/// packages and the scripts, and writes the manifest. A patch whose first
/// file is under `tests/` applies to the scripts, and any other to the
/// packages. A patch for something the rules do not take is left out.
///
/// # Errors
///
/// Returns a message when the upstream tree lacks a directory, a lock file
/// or a license the rules name, and when a patch does not apply.
///
/// # Panics
///
/// Panics when `corpus` cannot be written.
pub fn convert(
    rules: &Rules,
    patches: &[(String, String)],
    pin: &Pin,
    assay: &str,
    upstream: &Path,
    corpus: &Path,
) -> Result<Converted, String> {
    let tests = corpus.join("tests");
    for license in &rules.licenses {
        let text = read(upstream, license)?;
        scratch::write(&corpus.join("licenses").join(license), text);
    }
    let packages = packages(rules, upstream, corpus)?;
    if let Some(scripts) = &rules.run_make {
        copy_scripts(scripts, upstream, corpus)?;
    }
    patched(rules, patches, corpus)?;
    let targets: Vec<Target> = rules
        .targets
        .iter()
        .map(|triple| Target {
            triple: triple.clone(),
        })
        .collect();
    let mut entries = Vec::new();
    let mut dropped_by = BTreeMap::new();
    for source in &rules.source {
        copy(rules, source, upstream, &tests)?;
        let root = tests.join(&source.name);
        let mut everywhere = Vec::new();
        let first = entries.len();
        for path in suite::sources(&root).expect("the copied tests can be read") {
            let text = suite::text(&path);
            let relative = path.strip_prefix(&tests).unwrap_or(&path);
            let relative = relative.to_string_lossy().replace('\\', "/");
            let per_target: Vec<Vec<Test>> = targets
                .iter()
                .map(|target| suite::load_file(&tests, &path, "oracle", target))
                .collect();
            let count = per_target.first().map_or(0, Vec::len);
            for index in 0..count {
                let revisions: Vec<&Test> = per_target.iter().map(|tests| &tests[index]).collect();
                let support = suite::support(&path, &revisions[0].props, &targets[0]);
                let text = format!("{text}\n{support}");
                let entry = entry(&relative, &text, revisions[0]);
                match dropped(rules, &entry.path, &text, &revisions) {
                    Some(rule) => *dropped_by.entry(rule).or_insert(0) += 1,
                    None => {
                        everywhere.push(revisions.iter().all(|test| test.props.applicable));
                        entries.push(entry);
                    }
                }
            }
        }
        let mut strata: BTreeMap<String, Vec<(u64, usize)>> = BTreeMap::new();
        for (index, entry) in entries.iter().enumerate().skip(first) {
            let mut parts = entry.path.split('/').skip(1);
            let stratum = match (parts.next(), parts.next()) {
                (Some(directory), Some(_)) => directory,
                _ => "",
            };
            if entry.tier == Tier::Full && everywhere[index - first] {
                let hash = select::stable_hash(0, &entry.id);
                strata
                    .entry(stratum.to_string())
                    .or_default()
                    .push((hash, index));
            }
        }
        for mut stratum in strata.into_values() {
            stratum.sort();
            for (_, index) in stratum.into_iter().take(source.quick_per_directory) {
                entries[index].tier = Tier::Quick;
            }
        }
    }
    let scripts = scripts(rules, &targets, corpus, &mut dropped_by);
    let support = rules.run_make.as_ref();
    let manifest = Manifest {
        tag: pin.corpus_tag(),
        release: pin.release.clone(),
        upstream: pin.commit.clone(),
        assay: assay.to_string(),
        tests: entries,
        seeds: Vec::new(),
        packages,
        scripts,
        support: support.map(|scripts| scripts.support.upstream.clone()),
    };
    let text = serde_json::to_string_pretty(&manifest).expect("a manifest is valid JSON");
    scratch::write(&corpus.join("manifest.json"), text);
    Ok(Converted {
        manifest,
        dropped: dropped_by,
    })
}
