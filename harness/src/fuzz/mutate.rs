//! Mutation fuzzing: programs made from the corpus's tests.
//!
//! `tree-splicer` swaps subtrees between parsed tests, so most of what it
//! makes still gets past the parser, and [`edit`](super::edit) makes typed
//! edits. Such a mutant is only ever compiled. In crash mode the candidate
//! must reach a verdict on it, whatever the verdict is. In verdict mode the
//! candidate must reach the reference's verdict. A mutant the reference
//! itself dies or hangs on is set aside.
//!
//! In metamorphic mode a test is kept as it is and rewritten so that it
//! means the same, and the candidate must do with the rewrite what it does
//! with the test: build and run both to the same result, or reject both.
//! The reference is asked only when the candidate does not, to make sure
//! the rewrite kept the meaning.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

use tree_sitter::{Language, Node, Parser, Tree};
use tree_splicer::node_types::NodeTypes;
use tree_splicer::splice::{Config, Splicer};
use treereduce::{Check, Original};

use crate::compiler::{Compiler, Observation};
use crate::directives::{self, Target};
use crate::outcome::{Outcome, Record};
use crate::scratch::{self, Scratch};
use crate::select::{self, Job};
use crate::suite::{self, Configuration, Test};
use crate::{run, schedule};

use super::{Examined, Finding, Fresh, Label, Mode, SUITE, Session, aside, edit};

/// The file a finding keeps its program in.
pub const PROGRAM: &str = "program.rs";

/// The file a metamorphic finding keeps the rewrite of its program in.
pub const REWRITTEN: &str = "rewritten.rs";

/// The most tests one pool is drawn from.
pub const POOL: usize = 512;

/// The largest test, in bytes, that is spliced, and the size past which a
/// mutant is spliced no further.
pub const LARGEST: usize = 16 << 10;

/// The most splices that make one crash-mode mutant.
pub const SPLICES: u64 = 8;

const BATCH: u64 = 16;
const PASSES: usize = 8;
const REDUCERS: usize = 8;

static REDUCING: Mutex<()> = Mutex::new(());

fn language() -> Language {
    tree_sitter_rust::LANGUAGE.into()
}

pub(super) fn parse(text: &[u8]) -> Tree {
    let mut parser = Parser::new();
    parser
        .set_language(&language())
        .expect("the Rust grammar loads");
    parser
        .parse(text, None)
        .expect("a parser with a grammar parses")
}

pub(super) fn nodes(tree: &Tree) -> Vec<Node<'_>> {
    let mut found = vec![tree.root_node()];
    let mut at = 0;
    while at < found.len() {
        let node = found[at];
        found.extend(node.children(&mut node.walk()));
        at += 1;
    }
    found
}

/// The tests mutants are spliced from, parsed.
#[derive(Debug)]
pub struct Pool {
    files: HashMap<String, (Vec<u8>, Tree)>,
    bases: Vec<String>,
    plural: BTreeSet<&'static str>,
}

impl Pool {
    /// A pool of the named programs. A splice puts, in place of one piece
    /// of a program, a different piece of the same kind from anywhere in
    /// the pool, so a program can start a mutant only when it has a piece
    /// of a kind the pool has two of.
    ///
    /// Returns `None` when no program can.
    pub fn new(sources: &[(String, String)]) -> Option<Pool> {
        let parsed = |(name, text): &(String, String)| {
            let tree = parse(text.as_bytes());
            (name.clone(), (text.clone().into_bytes(), tree))
        };
        let files: HashMap<String, (Vec<u8>, Tree)> = sources.iter().map(parsed).collect();
        let mut seen: BTreeMap<&'static str, BTreeSet<&[u8]>> = BTreeMap::new();
        for (text, tree) in files.values() {
            for node in nodes(tree) {
                let texts = seen.entry(node.kind()).or_default();
                texts.insert(&text[node.byte_range()]);
            }
        }
        let plural = seen.into_iter().filter(|(_, texts)| texts.len() > 1);
        let plural: BTreeSet<&'static str> = plural.map(|(kind, _)| kind).collect();
        let mut pool = Pool {
            files,
            bases: Vec::new(),
            plural,
        };
        let starts = |(_, (_, tree)): &(&String, &(Vec<u8>, Tree))| pool.spliceable(tree);
        let mut bases: Vec<String> = pool.files.iter().filter(starts).map(named).collect();
        bases.sort();
        pool.bases = bases;
        (!pool.bases.is_empty()).then_some(pool)
    }

    fn spliceable(&self, tree: &Tree) -> bool {
        let inside = nodes(tree).into_iter().skip(1);
        inside
            .into_iter()
            .any(|node| self.plural.contains(node.kind()))
    }

    /// The names of the programs a mutant can start as, in order.
    pub fn bases(&self) -> &[String] {
        &self.bases
    }

    /// A source of mutants for `mode`. Mutants are named after `seed` and
    /// counted from zero. The seed does not fix what they are.
    ///
    /// # Panics
    ///
    /// Panics when the grammar's own description of its nodes is not valid.
    pub fn splicing(&self, mode: Mode, seed: u64) -> Splicing<'_> {
        let node_types = NodeTypes::new(tree_sitter_rust::NODE_TYPES);
        let config = Config {
            chaos: [0, 10][usize::from(mode == Mode::Crash)],
            deletions: 5,
            language: language(),
            inter_splices: 2,
            max_size: usize::MAX,
            node_types: node_types.expect("the grammar describes its nodes"),
            reparse: 1,
            seed,
        };
        let splicer = Splicer::new(config, &self.files);
        Splicing {
            pool: self,
            splicer: splicer.expect("a pool has a program with pieces"),
            mode,
            seed,
            made: 0,
        }
    }
}

fn named((name, _): (&String, &(Vec<u8>, Tree))) -> String {
    name.clone()
}

/// A program made from a test.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mutant {
    /// Its name.
    pub name: String,
    /// The name of the program it started as.
    pub base: String,
    /// Its text.
    pub text: String,
}

/// A source of mutants.
pub struct Splicing<'a> {
    pool: &'a Pool,
    splicer: Splicer<'a>,
    mode: Mode,
    seed: u64,
    made: u64,
}

impl Splicing<'_> {
    /// The next mutant, made from a program of the pool. In crash mode it
    /// is up to [`SPLICES`] splices away, and one splice in ten ignores the
    /// kind of the piece it replaces. In verdict mode it is one splice away
    /// or, every other time, one typed edit away when the program allows
    /// one. In metamorphic mode it is the program itself, whose rewrite is
    /// made when it is examined.
    pub fn mutant(&mut self) -> Mutant {
        let index = self.made;
        self.made += 1;
        let pick = select::stable_hash(self.seed, &index.to_string());
        let bases = &self.pool.bases;
        let base = &bases[usize::try_from(pick % bases.len() as u64).unwrap_or_default()];
        let (text, tree) = &self.pool.files[base];
        let mut text = text.clone();
        let mut tree = tree.clone();
        let more = (pick >> 32) % SPLICES;
        let typed = (self.mode == Mode::Verdict && index % 2 == 1)
            .then(|| edit::edited(&String::from_utf8_lossy(&text), pick >> 8))
            .flatten();
        let splices = match (self.mode, &typed) {
            (Mode::Metamorphic, _) | (_, Some(_)) => 0,
            (Mode::Crash, None) => 1 + more,
            _ => 1,
        };
        if let Some((_, edited)) = typed {
            text = edited.into_bytes();
        }
        for _ in 0..splices {
            if text.len() > LARGEST || !self.pool.spliceable(&tree) {
                break;
            }
            let spliced = self.splicer.splice_tree(&text, tree.clone());
            text = spliced.unwrap_or_default();
            tree = parse(&text);
        }
        Mutant {
            name: format!("mutant-{}-{index}", self.seed),
            base: base.clone(),
            text: String::from_utf8_lossy(&text).into_owned(),
        }
    }
}

/// The pool for a candidate: up to [`POOL`] of `tests`, chosen by `seed`,
/// each a single file of at most [`LARGEST`] bytes that the candidate has
/// the capabilities to compile. The pool for metamorphic mode holds only
/// tests that are run. Only the pool for crash mode holds tests that start
/// threads, because what such a program prints can depend on the scheduler.
pub fn pool(tests: &[Test], candidate: &Compiler, seed: u64, mode: Mode) -> Option<Pool> {
    let mut paths = BTreeSet::new();
    let mut sources = Vec::new();
    for test in tests {
        let props = &test.props;
        let alone = props.aux_builds.is_empty()
            && props.aux_crates.is_empty()
            && props.proc_macros.is_empty();
        let runs =
            |configuration: &&Configuration| candidate.skip_reason(test, configuration).is_none();
        let suits = mode != Mode::Metamorphic || props.mode.runs();
        if alone && suits && test.configurations().iter().any(runs) && paths.insert(&test.path) {
            let text = suite::text(&test.path);
            let threads = text.contains("thread::") || text.contains("needs-threads");
            if text.len() <= LARGEST && (mode == Mode::Crash || !threads) {
                sources.push((test.id.clone(), text));
            }
        }
    }
    sources.sort_by_key(|(name, _)| (select::stable_hash(seed, name), name.clone()));
    sources.truncate(POOL);
    Pool::new(&sources)
}

/// Writes a program under `directory` and loads it as the test
/// `fuzz/<name>`, with the mode its directives give it. It builds no
/// auxiliary crates and expects errors on no particular lines. Returns
/// `None` for text that marks itself as support code.
///
/// # Panics
///
/// Panics when `directory` cannot be written.
pub fn load(directory: &Path, name: &str, text: &str, target: &Target) -> Option<Test> {
    let path = directory.join(format!("{name}.rs"));
    scratch::write(&path, text);
    let mut test = suite::load_file(directory, &path, SUITE, target)
        .into_iter()
        .next()?;
    test.id = format!("{SUITE}/{name}");
    let props = &mut test.props;
    props.error_lines.clear();
    props.aux_builds.clear();
    props.aux_crates.clear();
    props.proc_macros.clear();
    Some(test)
}

/// Writes a mutant under `directory` and loads it as the test
/// `fuzz/<name>`: compiled as its directives say, as far as type checking
/// when they ask for no more and through a full build otherwise, and never
/// run. Returns `None` for text that marks itself as support code.
///
/// # Panics
///
/// Panics when `directory` cannot be written.
pub fn test(directory: &Path, name: &str, text: &str, target: &Target) -> Option<Test> {
    let mut test = load(directory, name, text, target)?;
    let props = &mut test.props;
    props.mode = if props.mode.checks_only() {
        directives::Mode::CheckPass
    } else {
        directives::Mode::BuildPass
    };
    Some(test)
}

/// The rewrite metamorphic mode makes of the program `text` when it goes by
/// `name`. The name decides which rewrites are made, so examining a finding
/// again under its name makes the same ones. `None` when the program allows
/// no rewrite.
pub fn rewritten(name: &str, text: &str) -> Option<String> {
    edit::rewritten(text, select::stable_hash(0, name))
}

fn set_aside(name: &str, detail: String) -> Examined {
    Examined {
        records: aside(name, Outcome::Skip, detail),
        label: None,
    }
}

fn unskipped(candidate: &Compiler, test: &Test) -> Result<Vec<&'static Configuration>, String> {
    let all = test.configurations();
    let reason =
        |configuration: &&'static Configuration| candidate.skip_reason(test, configuration);
    let first = all.iter().find_map(reason);
    let run: Vec<&'static Configuration> = all
        .into_iter()
        .filter(|configuration| reason(configuration).is_none())
        .collect();
    if run.is_empty() {
        Err(first.unwrap_or_default())
    } else {
        Ok(run)
    }
}

fn metamorphic(session: &Session, name: &str, text: &str) -> Examined {
    let scratch = Scratch::new();
    let candidate = &session.candidate;
    let Some(rewrite) = rewritten(name, text) else {
        return set_aside(name, "it has nothing to rewrite".to_string());
    };
    let Some(original) = load(scratch.path(), name, text, &candidate.target) else {
        let reason = "it is marked as support code, so it is not a test";
        return set_aside(name, reason.to_string());
    };
    let mut variant = original.clone();
    variant.path = scratch.write(REWRITTEN, rewrite);
    let configurations = match unskipped(candidate, &original) {
        Ok(configurations) => configurations,
        Err(reason) => return set_aside(name, reason),
    };
    let pick = select::stable_hash(1, name) % configurations.len() as u64;
    let configuration = configurations[usize::try_from(pick).unwrap_or_default()];
    let before = candidate.observe(&original, configuration, Scratch::new().path());
    let Observation::Verdict(verdict) = before.observation else {
        return set_aside(
            name,
            format!(
                "the candidate reached no verdict on it as it was: {:?}",
                before.observation
            ),
        );
    };
    variant
        .expected
        .insert(configuration.name.to_string(), verdict);
    let job = Job {
        test: &variant,
        configuration,
    };
    let record = run::run_job(candidate, &job);
    if !record.outcome.is_failure() || record.outcome == Outcome::Flaky {
        return Examined {
            records: vec![record],
            label: None,
        };
    }
    let asked = |test: &Test| {
        let observed = session
            .reference
            .observe(test, configuration, Scratch::new().path());
        observed.observation
    };
    let (was, became) = (asked(&original), asked(&variant));
    if was != became || !matches!(was, Observation::Verdict(_)) {
        return set_aside(
            name,
            format!(
                "the rewrite changes what the reference makes of it, from {was:?} to {became:?}"
            ),
        );
    }
    Examined {
        records: vec![record],
        label: Some(Label::Candidate),
    }
}

/// Examines the program `text`.
///
/// In crash mode a mutant the candidate reaches a verdict on passes there
/// and then. Otherwise, and in verdict mode, the reference is asked, its
/// verdict becomes what is expected, and the candidate is judged against
/// it, twice when it fails, as any test is.
///
/// In metamorphic mode the program is rewritten as [`rewritten`] says, the
/// candidate's verdict on the program becomes what is expected of the
/// rewrite, under one of the configurations the candidate runs, and the
/// candidate is judged on the rewrite. When it fails, the reference is put
/// to both, and the program is set aside unless the reference reaches one
/// verdict on the two.
pub fn examine(session: &Session, mode: Mode, name: &str, text: &str) -> Examined {
    if mode == Mode::Metamorphic {
        return metamorphic(session, name, text);
    }
    let scratch = Scratch::new();
    let candidate = &session.candidate;
    let set_aside = |detail: String| set_aside(name, detail);
    let Some(mut test) = test(scratch.path(), name, text, &candidate.target) else {
        return set_aside("it is marked as support code, so it is not a test".to_string());
    };
    let configuration = match unskipped(candidate, &test) {
        Ok(configurations) => configurations[0],
        Err(reason) => return set_aside(reason),
    };
    let mut unsettled = None;
    if mode == Mode::Crash {
        let started = Instant::now();
        let first = candidate.observe(&test, configuration, Scratch::new().path());
        if let Observation::Verdict(_) = first.observation {
            let record = Record {
                suite: SUITE.to_string(),
                test: test.id,
                configuration: configuration.name.to_string(),
                outcome: Outcome::Pass,
                detail: String::new(),
                command: first.command,
                seconds: started.elapsed().as_secs_f64(),
            };
            return Examined {
                records: vec![record],
                label: None,
            };
        }
        unsettled = Some(first.observation);
    }
    let reference = session
        .reference
        .observe(&test, configuration, Scratch::new().path());
    let Observation::Verdict(verdict) = reference.observation else {
        return set_aside(format!(
            "the reference reached no verdict on it: {:?}",
            reference.observation
        ));
    };
    test.expected
        .insert(configuration.name.to_string(), verdict);
    let job = Job {
        test: &test,
        configuration,
    };
    let mut record = run::run_job(candidate, &job);
    if let (Some(first), Outcome::Pass) = (unsettled, record.outcome) {
        record.outcome = Outcome::Flaky;
        record.detail = format!("the candidate reached no verdict the first time: {first:?}");
    }
    let confirmed = record.outcome.is_failure() && record.outcome != Outcome::Flaky;
    Examined {
        records: vec![record],
        label: confirmed.then_some(Label::Candidate),
    }
}

/// Saves a mutant triage gave a label, as [`PROGRAM`] and `finding.json` in
/// a directory named after it, and returns the directory. A metamorphic
/// finding also keeps its rewrite, as [`REWRITTEN`].
///
/// # Panics
///
/// Panics when the findings directory cannot be written.
pub fn save(
    session: &Session,
    mode: Mode,
    mutant: &Mutant,
    examined: &Examined,
) -> Option<PathBuf> {
    let label = examined.label?;
    let home = session.findings.join(&mutant.name);
    let finding = Finding {
        name: mutant.name.clone(),
        mode,
        rustlantis: None,
        base: Some(mutant.base.clone()),
        label,
        records: examined.records.clone(),
    };
    let text = serde_json::to_string_pretty(&finding).expect("a finding is valid JSON");
    scratch::write(&home.join(PROGRAM), &mutant.text);
    let rewrite = rewritten(&mutant.name, &mutant.text).filter(|_| mode == Mode::Metamorphic);
    if let Some(rewrite) = rewrite {
        scratch::write(&home.join(REWRITTEN), rewrite);
    }
    scratch::write(&home.join("finding.json"), text);
    Some(home)
}

/// Makes mutants from `pool` and examines them until the count or the time
/// in `fresh` runs out, saving the ones worth keeping, and returns every
/// result. `each` is given every record as it arrives.
pub fn fresh(
    session: &Session,
    pool: &Pool,
    mode: Mode,
    fresh: &Fresh,
    each: &mut dyn FnMut(&Record),
) -> Vec<Record> {
    let batch = (fresh.workers.max(1) as u64).saturating_mul(BATCH);
    let mut splicing = pool.splicing(mode, fresh.first);
    let started = Instant::now();
    let mut records = Vec::new();
    let mut done = 0;
    while done < fresh.seeds && started.elapsed() < fresh.budget {
        let count = (fresh.seeds - done).min(batch);
        let mutants: Vec<Mutant> = (0..count).map(|_| splicing.mutant()).collect();
        let results = schedule::schedule(
            &mutants,
            fresh.workers,
            |mutant| {
                let examined = examine(session, mode, &mutant.name, &mutant.text);
                save(session, mode, mutant, &examined);
                examined.records
            },
            |_, result: &Vec<Record>| {
                result.iter().for_each(&mut *each);
                true
            },
        );
        records.extend(results.into_iter().flatten().flatten());
        done += count;
    }
    records
}

/// The program a finding holds: [`PROGRAM`] in a finding's directory, or
/// the file itself. Returns the name it goes by and its text.
///
/// # Errors
///
/// Returns a message when it cannot be read.
pub fn program(finding: &Path) -> Result<(PathBuf, String, String), String> {
    let file = if finding.is_dir() {
        finding.join(PROGRAM)
    } else {
        finding.to_path_buf()
    };
    let text = std::fs::read_to_string(&file)
        .map_err(|error| format!("cannot read `{}`: {error}", file.display()))?;
    let name = super::stem(&file);
    Ok((file, name, text))
}

/// Examines a saved mutant again and returns the results.
///
/// # Errors
///
/// Returns a message when the finding cannot be read.
pub fn replay(session: &Session, mode: Mode, finding: &Path) -> Result<Vec<Record>, String> {
    let (_, name, text) = program(finding)?;
    Ok(examine(session, mode, &name, &text).records)
}

/// Whether a program still fails the way a finding did.
#[derive(Clone, Debug)]
pub struct Interest {
    /// The session the finding is examined in.
    pub session: Session,
    /// The mode it is examined in.
    pub mode: Mode,
    /// The finding's name.
    pub name: String,
    /// The result that makes a program interesting: its key and its
    /// outcome.
    pub wanted: (String, Outcome),
}

impl Interest {
    /// Whether examining `text` gives the wanted result.
    pub fn holds(&self, text: &str) -> bool {
        let records = examine(&self.session, self.mode, &self.name, text).records;
        let wanted = |record: &Record| (record.key(), record.outcome) == self.wanted;
        records.iter().any(wanted)
    }
}

impl Check for Interest {
    type State = bool;

    fn start(&self, stdin: &[u8]) -> io::Result<bool> {
        Ok(self.holds(&String::from_utf8_lossy(stdin)))
    }

    fn cancel(&self, _state: bool) -> io::Result<()> {
        Ok(())
    }

    fn try_wait(&self, state: &mut bool) -> io::Result<Option<bool>> {
        Ok(Some(*state))
    }

    fn wait(&self, state: bool) -> io::Result<bool> {
        Ok(state)
    }
}

/// Reduces a saved mutant with `treereduce`: deletes pieces of it for as
/// long as the candidate keeps failing it under the same configuration with
/// the same outcome. For a metamorphic finding the program is what shrinks,
/// and each smaller program is rewritten anew. Writes `reduced.rs` beside the program and returns its
/// path. One reduction runs at a time, since the reducer keeps the state of
/// its threads in one place for the whole process.
///
/// # Errors
///
/// Returns a message when the finding cannot be read or does not fail.
///
/// # Panics
///
/// Panics when the finding's directory cannot be written, or when the
/// reducer stops with an error.
pub fn reduce(
    session: &Session,
    mode: Mode,
    finding: &Path,
    progress: &mut dyn FnMut(&str),
) -> Result<PathBuf, String> {
    let (file, name, text) = program(finding)?;
    let records = examine(session, mode, &name, &text).records;
    let failed = records.iter().find(|record| record.outcome.is_failure());
    let wanted = failed.map(|record| (record.key(), record.outcome));
    let wanted = wanted.ok_or_else(|| {
        format!(
            "the candidate does not fail `{}`, so there is nothing to reduce",
            file.display()
        )
    })?;
    progress(&format!(
        "reducing {} bytes that give {}\n",
        text.len(),
        wanted.0
    ));
    let config = treereduce::Config {
        check: Interest {
            session: session.clone(),
            mode,
            name,
            wanted,
        },
        delete_non_optional: true,
        jobs: schedule::default_workers().min(REDUCERS),
        min_reduction: 2,
        replacements: HashMap::new(),
    };
    let node_types = treereduce::NodeTypes::new(tree_sitter_rust::NODE_TYPES);
    let node_types = node_types.expect("the grammar describes its nodes");
    let original = Original::new(parse(text.as_bytes()), text.into_bytes());
    let _one_at_a_time = REDUCING.lock();
    let reduced =
        treereduce::treereduce_multi_pass(language(), &node_types, original, &config, Some(PASSES));
    let (reduced, _) = reduced.expect("the reducer finishes");
    progress(&format!("{} bytes\n", reduced.text.len()));
    let written = file.parent().unwrap_or(Path::new(".")).join("reduced.rs");
    scratch::write(&written, reduced.text);
    Ok(written)
}
