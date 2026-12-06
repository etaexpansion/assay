//! `assay corpus build`: makes a corpus from an upstream release.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::PathBuf;

use crate::config::Pin;
use crate::corpus::import::{self, Rules};
use crate::corpus::record::{self, Recorded};
use crate::corpus::{self, Corpus, MARKER, Manifest, TESTS_ARCHIVE, publish};
use crate::directives::Target;
use crate::fuzz::{self, miri, rustlantis};
use crate::recipe::Recipes;
use crate::scratch::Scratch;
use crate::{archive, http, schedule, scratch};

/// Everything a corpus build needs to know.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Build {
    /// The reference release and the corpus revision.
    pub pin: Pin,
    /// The import rules.
    pub rules: Rules,
    /// The patches applied to upstream files, each with its name.
    pub patches: Vec<(String, String)>,
    /// The commit of Assay doing the build.
    pub assay: String,
    /// The directory the build works and leaves its results in.
    pub work: PathBuf,
    /// An upstream tree already on disk, used in place of a download.
    pub upstream: Option<PathBuf>,
    /// Where upstream source archives are downloaded from.
    pub upstream_url: String,
    /// Where published corpora are downloaded from.
    pub corpus_url: String,
    /// The reference compiler.
    pub reference: PathBuf,
    /// The target expectations are recorded for.
    pub target: Target,
    /// The number of worker threads.
    pub workers: usize,
    /// The `gh` program to publish with, when the corpus is to be published.
    pub publish: Option<PathBuf>,
    /// The fuzz seeds whose programs go into the corpus.
    pub seeds: Vec<u64>,
    /// The generator of those programs.
    pub rustlantis: rustlantis::Pin,
    /// The cache directory, where the generator is built.
    pub cache: PathBuf,
    /// The `rustup` program.
    pub rustup: PathBuf,
    /// Names that narrow the corpus to the tests, packages, and scripts
    /// whose identifier contains one or that carry one as a tag. None keeps
    /// everything.
    pub filters: Vec<String>,
}

fn upstream(build: &Build, progress: &mut dyn FnMut(&str)) -> Result<PathBuf, String> {
    if let Some(directory) = &build.upstream {
        return Ok(directory.clone());
    }
    let commit = &build.pin.commit;
    let home = build.work.join("upstream");
    let tree = home.join(commit);
    if tree.join(MARKER).exists() {
        return Ok(tree);
    }
    let archive = home.join(format!("{commit}.tar.gz"));
    let url = format!("{}/{commit}.tar.gz", build.upstream_url);
    progress(&format!("downloading {url}\n"));
    http::download(&url, &archive)?;
    let _ = std::fs::remove_dir_all(&tree);
    archive::unpack_source(&archive, &build.rules.prefixes(), &tree)?;
    scratch::write(&tree.join(MARKER), commit);
    let _ = std::fs::remove_file(&archive);
    Ok(tree)
}

fn generate(
    build: &Build,
    corpus: &Corpus,
    progress: &mut dyn FnMut(&str),
) -> Result<(Vec<u64>, Vec<String>), String> {
    if build.seeds.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let pin = &build.pin;
    let generator = rustlantis::ensure(
        &build.rustlantis,
        &build.cache,
        &build.rustup,
        &pin.release,
        false,
        progress,
    )?;
    let miri = miri::find(&build.rustup, &pin.miri_toolchain, &build.cache).ok_or_else(|| {
        format!(
            "the corpus build checks the fuzz seeds under Miri, and `{}` does not have it; `assay doctor` says how to install it",
            pin.miri_toolchain
        )
    })?;
    progress(&format!("generating {} fuzz seeds\n", build.seeds.len()));
    let one = |seed: &u64| {
        let mir = generator.generate(*seed)?;
        let plain = unmir::translate(&mir, &unmir::Options::default())
            .map_err(|error| format!("`unmir` cannot translate it: {error}"))?;
        for (form, text) in fuzz::FORMS.iter().zip([&mir, &plain]) {
            let ran = miri.run(text);
            ran.map_err(|said| format!("Miri rejects the {form} form: {said}"))?;
        }
        Ok(mir)
    };
    let results: Vec<Option<Result<String, String>>> =
        schedule::schedule(&build.seeds, build.workers, one, |_, _| true);
    let mut kept = Vec::new();
    let mut dropped = Vec::new();
    for (seed, result) in build.seeds.iter().zip(results.into_iter().flatten()) {
        match result {
            Ok(mir) => {
                scratch::write(&corpus.seed(*seed), mir);
                kept.push(*seed);
            }
            Err(reason) => {
                let reason = reason.lines().next().unwrap_or_default();
                dropped.push(format!("seed {seed}: {reason}"));
            }
        }
    }
    Ok((kept, dropped))
}

fn table(header: &str, rows: &BTreeMap<String, usize>) -> String {
    let mut text = format!("| {header} | Tests |\n|---|---|\n");
    for (name, count) in rows {
        let _ = writeln!(text, "| {name} | {count} |");
    }
    text
}

/// The summary of a build, in Markdown: tests by source and kind, tests
/// dropped by each rule, fuzz seeds kept and dropped, tests quarantined by
/// each reason, and what changed since the manifest of the revision before.
pub fn summary(
    manifest: &Manifest,
    dropped: Option<&BTreeMap<String, usize>>,
    seeds: &[String],
    recorded: &Recorded,
    triple: &str,
    previous: Option<&Manifest>,
) -> String {
    let mut text = format!(
        "# {}\n\nBuilt from rust-lang/rust `{}` by assay `{}`.\n\n",
        manifest.tag, manifest.upstream, manifest.assay
    );
    let mut sources: BTreeMap<&str, [usize; 3]> = BTreeMap::new();
    for test in &manifest.tests {
        let source = test.path.split('/').next().unwrap_or_default();
        sources.entry(source).or_default()[test.kind as usize] += 1;
    }
    text += "| Source | Reject | Accept | Run | Total |\n|---|---|---|---|---|\n";
    for (source, [reject, accept, run]) in sources {
        let total = reject + accept + run;
        let _ = writeln!(text, "| {source} | {reject} | {accept} | {run} | {total} |");
    }
    if let Some(dropped) = dropped {
        text += "\n## Dropped\n\n";
        text += &table("Rule", dropped);
    }
    let _ = write!(
        text,
        "\n## Fuzz seeds\n\n{} seeds have programs in the corpus.\n",
        manifest.seeds.len()
    );
    for seed in seeds {
        let _ = writeln!(text, "- Dropped {seed}");
    }
    let expected: BTreeSet<&str> = recorded
        .expectations
        .iter()
        .map(|expectation| expectation.test.as_str())
        .collect();
    let mut reasons = BTreeMap::new();
    for entry in &recorded.quarantine {
        let scope = match entry.configuration {
            Some(_) => " (one configuration)",
            None => "",
        };
        *reasons
            .entry(format!("{}{scope}", entry.reason))
            .or_insert(0) += 1;
    }
    let passing: usize = recorded
        .packages
        .iter()
        .map(|entry| entry.tests.len())
        .sum();
    let _ = write!(
        text,
        "\n## Recorded on {triple}\n\n{} tests have expectations.\n{} cargo packages have {passing} tests that pass.\n{} of {} `run-make` scripts pass.\n\n",
        expected.len(),
        recorded.packages.len(),
        recorded.scripts.len(),
        manifest.scripts.len()
    );
    text += &table("Quarantined because", &reasons);
    if let Some(previous) = previous {
        let ids = |manifest: &Manifest| -> BTreeSet<String> {
            manifest.tests.iter().map(|test| test.id.clone()).collect()
        };
        let (old, new) = (ids(previous), ids(manifest));
        let _ = write!(
            text,
            "\n## Since {}\n\n{} tests added, {} removed.\n",
            previous.tag,
            new.difference(&old).count(),
            old.difference(&new).count()
        );
    }
    text
}

/// Builds the corpus the pin names and returns the summary.
///
/// The unpacked corpus is left in `<work>/corpus/<tag>`, and its archives
/// and summary in `<work>/corpus/<tag>-assets`. With `publish`, they are
/// then published. When the release already exists, its tests are
/// downloaded and only this target's expectations are recorded and added.
///
/// # Errors
///
/// Returns a message when the upstream tree or the published tests cannot
/// be fetched, the upstream tree lacks what the rules name, the generator of
/// the fuzz seeds cannot be built, Miri is not installed, the library the
/// `run-make` scripts are written against does not build, this target's
/// expectations are already published, or publishing fails.
///
/// # Panics
///
/// Panics when the work directory cannot be written.
pub fn build(build: &Build, progress: &mut dyn FnMut(&str)) -> Result<String, String> {
    let tag = build.pin.corpus_tag();
    let triple = &build.target.triple;
    let expectations = corpus::expectations_archive(triple);
    let mut published = None;
    if let Some(gh) = &build.publish {
        publish::signed_in(gh)?;
        published = publish::assets(gh, &tag);
        if published
            .iter()
            .flatten()
            .any(|asset| *asset == expectations)
        {
            return Err(format!(
                "the corpus `{tag}` already has expectations for `{triple}`, and a published asset is never replaced"
            ));
        }
    }
    let home = build.work.join("corpus");
    let root = home.join(&tag);
    let assets = home.join(format!("{tag}-assets"));
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&assets);
    let tests_archive = assets.join(TESTS_ARCHIVE);
    let expectations_archive = assets.join(&expectations);
    let mut dropped_seeds = Vec::new();
    let dropped = if published.is_some() {
        let url = format!("{}/{tag}/{TESTS_ARCHIVE}", build.corpus_url);
        progress(&format!("downloading {url}\n"));
        http::download(&url, &tests_archive)?;
        archive::unpack(&tests_archive, &root)?;
        None
    } else {
        let tree = upstream(build, progress)?;
        progress("converting the upstream tests\n");
        let converted = import::convert(
            &build.rules,
            &build.patches,
            &build.pin,
            &build.assay,
            &tree,
            &root,
        )?;
        let mut corpus = Corpus::open(&root).expect("the corpus was just written");
        let named = |id: &str, tags: &[String]| {
            let names = |filter: &String| id.contains(filter.as_str()) || tags.contains(filter);
            build.filters.is_empty() || build.filters.iter().any(names)
        };
        let manifest = &mut corpus.manifest;
        manifest.tests.retain(|test| named(&test.id, &test.tags));
        manifest
            .packages
            .retain(|package| named(&package.id, &package.tags));
        manifest
            .scripts
            .retain(|script| named(&script.id, &script.tags));
        (corpus.manifest.seeds, dropped_seeds) = generate(build, &corpus, progress)?;
        let manifest = serde_json::to_string_pretty(&corpus.manifest);
        scratch::write(
            &root.join("manifest.json"),
            manifest.expect("a manifest is valid JSON"),
        );
        Some(converted.dropped)
    };
    let corpus = Corpus::open(&root)?;
    let programs = Scratch::new();
    let mut tests = corpus.sources(&build.target);
    tests.extend(corpus.seed_sources(&build.target, programs.path()));
    progress(&format!(
        "recording {} tests with the reference\n",
        tests.len()
    ));
    let reference = record::reference(&build.reference);
    let unspecified = &build.rules.unspecified;
    let mut recorded = record::record(&reference, &tests, unspecified, build.workers, progress);
    record::agree(&mut recorded, &corpus.manifest.seeds);
    let packages = corpus.package_sources();
    progress(&format!(
        "recording {} packages with the reference\n",
        packages.len()
    ));
    let mut cargo = Corpus::driver(&build.reference, &reference, &build.cache, false);
    cargo.jobs = build.workers;
    for project in &packages {
        match record::record_package(&cargo, project) {
            Ok(passing) => recorded.packages.push(passing),
            Err(quarantine) => recorded.quarantine.push(quarantine),
        }
    }
    let scripts = corpus.script_sources(&build.target);
    progress(&format!(
        "recording {} scripts with the reference\n",
        scripts.len()
    ));
    if let Some(support) = corpus.support(&build.cache, false, false) {
        let recipes = Recipes::prepare(&build.reference, &reference, &support)?;
        let found = schedule::schedule(
            &scripts,
            build.workers,
            |script| record::record_script(&recipes, script),
            |_, _| true,
        );
        for found in found.into_iter().flatten() {
            match found {
                Ok(passed) => recorded.scripts.push(passed),
                Err(quarantine) => recorded.quarantine.push(quarantine),
            }
        }
    }
    let expected = corpus.expected(triple);
    scratch::write(
        &expected.join("scripts.jsonl"),
        corpus::to_lines(&recorded.scripts),
    );
    scratch::write(
        &expected.join("packages.jsonl"),
        corpus::to_lines(&recorded.packages),
    );
    scratch::write(
        &expected.join("expectations.jsonl"),
        corpus::to_lines(&recorded.expectations),
    );
    scratch::write(
        &expected.join("quarantine.jsonl"),
        corpus::to_lines(&recorded.quarantine),
    );
    let previous = build
        .pin
        .corpus_revision
        .checked_sub(1)
        .and_then(|revision| {
            let tag = format!("corpus-{}-{revision}", build.pin.release);
            Corpus::open(&home.join(tag)).ok()
        });
    let previous = previous.as_ref().map(|corpus| &corpus.manifest);
    let summary = summary(
        &corpus.manifest,
        dropped.as_ref(),
        &dropped_seeds,
        &recorded,
        triple,
        previous,
    );
    let notes = assets.join("summary.md");
    scratch::write(&notes, &summary);
    progress("packing the archives\n");
    let writable = "the work directory can be written";
    if published.is_none() {
        let entries = ["manifest.json", "tests", "licenses", "fuzz", "packages"];
        let present: Vec<&str> = entries
            .into_iter()
            .filter(|entry| root.join(entry).exists())
            .collect();
        archive::pack(&root, &present, &tests_archive).expect(writable);
    }
    let inside = format!("expected/{triple}");
    archive::pack(&root, &[inside.as_str()], &expectations_archive).expect(writable);
    if let Some(gh) = &build.publish {
        progress(&format!("publishing {tag}\n"));
        match published {
            Some(_) => publish::upload(gh, &tag, &expectations_archive)?,
            None => {
                let files = [tests_archive.as_path(), expectations_archive.as_path()];
                publish::create(gh, &tag, &notes, &files)?;
            }
        }
    }
    Ok(summary)
}
