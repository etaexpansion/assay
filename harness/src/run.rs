//! One run of the suites against a candidate.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::baseline::Baseline;
use crate::cargo::{Cargo, Project};
use crate::compiler::{self, Compiler};
use crate::corpus::{self, Corpus};
use crate::crates::{self, Lock, Suite, refresh};
use crate::fuzz::{Mode, mutate};
use crate::outcome::{Outcome, Record};
use crate::recipe::{self, Recipes, Script, Support};
use crate::sandbox::{self, Kind};
use crate::scratch::{self, Scratch};
use crate::select::{self, Job, Selection, Tier};
use crate::suite::Test;
use crate::{basic, config, fuzz, report, schedule};

const CORPUS_URL: &str = "https://github.com/etaexpansion/assay/releases/download";
const UPSTREAM_URL: &str = "https://github.com/rust-lang/rust/archive";
const CRATES_URL: &str = "https://static.crates.io/crates";

/// The suites `assay run` knows.
pub const SUITES: [&str; 4] = ["basic", "oracle", "fuzz", "crates"];

const FULL_BUDGET: Duration = Duration::from_secs(600);
const SOAK_BUDGET: Duration = Duration::from_secs(7200);

/// `path` as an absolute path, taken relative to the working directory.
pub fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or(path.to_path_buf())
}

/// What `assay` reads from its environment.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Environment {
    /// The cache directory.
    pub cache: PathBuf,
    /// A directory to load the basic suite from in place of the built-in
    /// copy.
    pub basic: Option<PathBuf>,
    /// An unpacked corpus to use in place of the cache's.
    pub corpus: Option<PathBuf>,
    /// Where published corpora are downloaded from.
    pub corpus_url: String,
    /// Where upstream source archives are downloaded from.
    pub upstream_url: String,
    /// The `gh` program.
    pub gh: PathBuf,
    /// The directory a corpus build works in, and where findings are kept.
    pub work: PathBuf,
    /// The `rustup` program.
    pub rustup: PathBuf,
    /// The directories programs are looked up in.
    pub path: Vec<PathBuf>,
    /// Where the source of Rustlantis is downloaded from, in place of the
    /// pinned address.
    pub rustlantis_url: Option<String>,
    /// The user's home directory, which crate code is kept out of.
    pub home: PathBuf,
    /// Where `rustup` keeps its toolchains.
    pub rustup_home: PathBuf,
    /// How crate code is confined.
    pub sandbox: Kind,
    /// The `docker` program.
    pub docker: PathBuf,
    /// The image a container sandbox runs.
    pub sandbox_image: String,
    /// Where crate packages are downloaded from.
    pub crates_url: String,
    /// A registry index to resolve crates from, in place of crates.io.
    pub crates_index: Option<String>,
    /// A lock file to use in place of the built-in one, and the one a
    /// refresh writes.
    pub crates_lock: Option<PathBuf>,
    /// The registry's interface, asked which crates are downloaded most and
    /// which versions each has.
    pub crates_api: String,
    /// Where the advisory database is downloaded from.
    pub advisories_url: String,
}

impl Environment {
    /// Reads the environment through `variable`.
    pub fn from(variable: impl Fn(&str) -> Option<String>) -> Environment {
        let or = |name: &str, default: &str| variable(name).unwrap_or(default.to_string());
        let directory = |name: &str| variable(name).map(|path| absolute(Path::new(&path)));
        let home = directory("HOME").unwrap_or_default();
        Environment {
            basic: directory("ASSAY_BASIC_DIR"),
            corpus: directory("ASSAY_CORPUS"),
            corpus_url: or("ASSAY_CORPUS_URL", CORPUS_URL),
            upstream_url: or("ASSAY_UPSTREAM_URL", UPSTREAM_URL),
            gh: PathBuf::from(or("GH_PATH", "gh")),
            rustup: PathBuf::from(or("ASSAY_RUSTUP", "rustup")),
            path: std::env::split_paths(&or("PATH", ""))
                .filter(|directory| directory.is_absolute())
                .collect(),
            rustlantis_url: variable("ASSAY_RUSTLANTIS_URL"),
            rustup_home: directory("RUSTUP_HOME").unwrap_or(home.join(".rustup")),
            home,
            sandbox: sandbox::HOST,
            docker: PathBuf::from(or("ASSAY_DOCKER", "docker")),
            sandbox_image: or("ASSAY_SANDBOX_IMAGE", sandbox::IMAGE),
            crates_url: or("ASSAY_CRATES_URL", CRATES_URL),
            crates_index: variable("ASSAY_CRATES_INDEX"),
            crates_lock: directory("ASSAY_CRATES_LOCK"),
            crates_api: or("ASSAY_CRATES_API", refresh::API),
            advisories_url: or("ASSAY_ADVISORIES_URL", refresh::ADVISORIES),
            work: absolute(Path::new(&or("ASSAY_WORK_DIR", ".assay"))),
            cache: absolute(&crate::cache::directory_from(variable)),
        }
    }

    /// Where the results of the last run are kept.
    pub fn last_run(&self) -> PathBuf {
        self.cache.join("last-run.jsonl")
    }
}

/// The candidate `config` names. A bare program name is replaced by the
/// program it stands for on this machine, so that the candidate is the same
/// wherever it is started from.
pub fn candidate(config: &config::Config, environment: &Environment) -> Compiler {
    let mut compiler = config.compiler();
    compiler.path = config::located(&compiler.path, &environment.path, &environment.rustup);
    compiler
}

/// Everything `assay run` was asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    /// The `assay.toml` to read.
    pub config: PathBuf,
    /// The suites to run. Empty means all of them.
    pub suites: Vec<String>,
    /// What to cover.
    pub selection: Selection,
    /// The number of worker threads.
    pub workers: usize,
    /// Whether to stop at the first regression.
    pub fail_fast: bool,
    /// Whether downloading is forbidden.
    pub offline: bool,
    /// How long the full and soak tiers try fresh fuzz seeds, in place of
    /// the tier's own budget.
    pub budget: Option<Duration>,
    /// A directory to write the results to as JSON lines.
    pub out: Option<PathBuf>,
}

/// What a run found.
#[derive(Clone, Debug, PartialEq)]
pub struct Finished {
    /// Every result.
    pub records: Vec<Record>,
    /// The report for people.
    pub report: String,
    /// The process exit status: 0 when nothing regressed, 1 when something
    /// did, 2 when the harness itself failed.
    pub status: u8,
}

/// Runs one job: skips it, or puts the test to the compiler and judges the
/// result, running it again when it does not pass to see whether it is
/// stable.
pub fn run_job(compiler: &Compiler, job: &Job) -> Record {
    let Job {
        test,
        configuration,
    } = *job;
    let record = |outcome, detail: String, command: String, seconds| Record {
        suite: test.suite.clone(),
        test: test.id.clone(),
        configuration: configuration.name.to_string(),
        outcome,
        detail,
        command,
        seconds,
    };
    if let Some(reason) = compiler.skip_reason(test, configuration) {
        return record(Outcome::Skip, reason, String::new(), 0.0);
    }
    let started = std::time::Instant::now();
    let expected = &test.expected[configuration.name];
    let scratch = Scratch::new();
    let first = compiler.observe(test, configuration, scratch.path());
    let (mut outcome, mut detail) = compiler::judge(expected, &first.observation);
    if outcome.is_failure() {
        let second = compiler.observe(test, configuration, Scratch::new().path());
        if second.observation != first.observation {
            outcome = Outcome::Flaky;
            detail = format!(
                "two runs disagreed\n first: {:?}\nsecond: {:?}",
                first.observation, second.observation
            );
        }
        scratch.keep();
    }
    record(
        outcome,
        detail,
        first.command,
        started.elapsed().as_secs_f64(),
    )
}

#[derive(Default)]
struct Loaded {
    tests: Vec<Test>,
    projects: Vec<Project>,
    crates: Vec<Project>,
    packages: Vec<Project>,
    scripts: Vec<Script>,
    support: Option<Support>,
    lock: Option<Lock>,
    kept: Vec<Scratch>,
}

fn load(
    suites: &[String],
    environment: &Environment,
    compiler: &Compiler,
    offline: bool,
    progress: &mut dyn FnMut(&str),
) -> Result<Loaded, String> {
    let mut all = Loaded::default();
    for suite in suites {
        match suite.as_str() {
            "basic" => {
                let loaded = basic::load(environment.basic.as_deref(), &compiler.target)?;
                all.tests.extend(loaded.tests);
                all.projects.extend(loaded.projects);
                all.kept.extend(loaded.scratch);
            }
            crates::SUITE => {
                let lock = Lock::load(environment)?;
                all.crates = lock.projects();
                all.lock = Some(lock);
            }
            "oracle" => {
                let tag = config::pin().corpus_tag();
                let triple = &compiler.target.triple;
                let root = corpus::resolve(environment, &tag, triple, offline, progress)?;
                let corpus = Corpus::open(&root)?;
                all.tests.extend(corpus.tests(&compiler.target)?);
                all.packages = corpus.packages(triple);
                all.scripts = corpus.scripts(&compiler.target);
                all.support = corpus.support(&environment.cache, true, offline);
            }
            fuzz::SUITE => {
                let tag = config::pin().corpus_tag();
                let triple = &compiler.target.triple;
                let root = corpus::resolve(environment, &tag, triple, offline, progress)?;
                let programs = Scratch::new();
                all.tests
                    .extend(Corpus::open(&root)?.seeds(&compiler.target, programs.path())?);
                all.kept.push(programs);
            }
            other => {
                return Err(format!(
                    "`{other}` is not a suite; the suites are {}",
                    SUITES.join(", ")
                ));
            }
        }
    }
    Ok(all)
}

/// Runs the requested suites and reports on them. `progress` is given a line
/// for each result that is not a pass, as it arrives.
///
/// In the full and soak tiers the fuzz suite goes on, after the seeds from
/// the corpus, to try fresh programs until its time budget runs out: half of
/// it on generated programs, and a sixth each on crash-mode mutants, on
/// verdict-mode mutants, and on metamorphic rewrites. The first fresh seed
/// comes from the clock, and each of those three modes names its mutants
/// after a seed of its own: that one and the two after it.
///
/// # Errors
///
/// Returns a message when the configuration, the baseline, or a suite cannot
/// be loaded, or the results cannot be written.
pub fn run(
    request: &Request,
    environment: &Environment,
    progress: &mut dyn FnMut(&str),
) -> Result<Finished, String> {
    let config = config::load(&request.config)?;
    let compiler = candidate(&config, environment);
    let baseline = Baseline::load(&config.baseline.path)?;
    let all: Vec<String> = SUITES.iter().map(|suite| suite.to_string()).collect();
    let suites = if request.suites.is_empty() {
        &all
    } else {
        &request.suites
    };
    let Loaded {
        tests,
        projects,
        crates,
        packages,
        scripts,
        support,
        lock,
        kept,
    } = load(suites, environment, &compiler, request.offline, progress)?;
    let selection = &request.selection;
    let projects = select::projects(&projects, selection, &baseline.recently_fixed);
    let crates = select::projects(&crates, selection, &baseline.recently_fixed);
    let packages = select::projects(&packages, selection, &baseline.recently_fixed);
    let scripts = select::projects(&scripts, selection, &baseline.recently_fixed);
    let cargo = projects.first().or(crates.first()).or(packages.first());
    let reference = match cargo.map(|_| ()).or(scripts.first().map(|_| ())) {
        Some(()) => {
            let reference = config.reference.path.clone();
            Some(config::reference(reference, &environment.rustup)?)
        }
        None => None,
    };
    let failed_last: BTreeSet<String> = report::read(&environment.last_run())
        .unwrap_or_default()
        .iter()
        .filter(|record| record.outcome.is_failure())
        .map(Record::key)
        .collect();
    let jobs = select::plan(
        &tests,
        &request.selection,
        &compiler,
        &baseline.recently_fixed,
        &failed_last,
    );
    let results = schedule::schedule(
        &jobs,
        request.workers,
        |job| run_job(&compiler, job),
        |_, record: &Record| {
            progress(&report::progress(record));
            let regressed =
                record.outcome.is_failure() && !baseline.failures.contains(&record.key());
            !(request.fail_fast && regressed)
        },
    );
    let mut records: Vec<Record> = results.into_iter().flatten().collect();
    let regressed = |records: &[Record]| {
        let known = |record: &Record| baseline.failures.contains(&record.key());
        let mut failures = records.iter().filter(|record| record.outcome.is_failure());
        failures.any(|record| !known(record))
    };
    let soak = selection.tier == Tier::Soak;
    if let (Some(reference), Some(support), false) = (&reference, &support, scripts.is_empty()) {
        let recipes = Recipes::prepare(reference, &compiler, support);
        let found = schedule::schedule(
            &scripts,
            request.workers,
            |script| recipe::judge(&recipes, &compiler, script),
            |_, record: &Record| {
                progress(&report::progress(record));
                !(request.fail_fast && regressed(std::slice::from_ref(record)))
            },
        );
        records.extend(found.into_iter().flatten());
    }
    if let Some(reference) = &reference {
        let mut cargo = Cargo::beside(reference, &compiler);
        cargo.jobs = request.workers;
        cargo.doc_tests = selection.tier >= Tier::Full;
        let lock = lock.clone().unwrap_or_else(Lock::built_in);
        let mut suite = Suite::new(environment, lock, reference, &compiler, request.workers);
        suite.candidate.doc_tests = cargo.doc_tests;
        let mut library = Corpus::driver(reference, &compiler, &environment.cache, request.offline);
        library.jobs = request.workers;
        let own = projects.iter().map(|project| (project, &cargo));
        let own = own.chain(packages.iter().map(|project| (project, &library)));
        let own = own.map(|(project, cargo)| (project, Some(cargo)));
        for (project, cargo) in own.chain(crates.iter().map(|project| (project, None))) {
            if request.fail_fast && regressed(&records) {
                break;
            }
            let found = match cargo {
                Some(cargo) => cargo.run(project),
                None => suite.run(project, request.offline, soak, progress),
            };
            found
                .iter()
                .for_each(|record| progress(&report::progress(record)));
            records.extend(found);
        }
    }
    let budget = request
        .budget
        .unwrap_or(if soak { SOAK_BUDGET } else { FULL_BUDGET });
    let named = |name: &String| name == fuzz::SUITE;
    if suites.iter().any(named)
        && selection.tier >= Tier::Full
        && (selection.filters.is_empty() || selection.filters.iter().any(named))
        && !budget.is_zero()
    {
        let session = fuzz::session(&config, environment, soak)?;
        let generator = fuzz::generator(environment, request.offline, progress)?;
        let first = fuzz::clock();
        let mut pool = |mode: Mode| {
            let pool = fuzz::pool(
                &session,
                environment,
                request.offline,
                first,
                mode,
                progress,
            );
            pool.unwrap_or_default()
        };
        let pools = [pool(Mode::Crash), pool(Mode::Metamorphic)];
        let fresh = |share: u32, first: u64| fuzz::Fresh {
            first,
            seeds: u64::MAX,
            budget: budget / share,
            workers: request.workers,
        };
        let mut each = |record: &Record| progress(&report::progress(record));
        records.extend(fuzz::fresh(
            &session,
            &generator,
            &fresh(2, first),
            &mut each,
        ));
        let modes = [Mode::Crash, Mode::Verdict, Mode::Metamorphic];
        for (mode, seed) in modes.into_iter().zip(first..) {
            let pool = &pools[usize::from(mode == Mode::Metamorphic)];
            let fresh = fresh(6, seed);
            let found = pool
                .iter()
                .flat_map(|pool| mutate::fresh(&session, pool, mode, &fresh, &mut each));
            records.extend(found.collect::<Vec<Record>>());
        }
    }
    scratch::write(&environment.last_run(), report::to_jsonl(&records));
    if let Some(directory) = &request.out {
        let name = match request.selection.shard {
            Some((shard, count)) => format!("results-{shard}-of-{count}.jsonl"),
            None => "results.jsonl".to_string(),
        };
        let file = directory.join(name);
        std::fs::create_dir_all(directory)
            .and_then(|()| std::fs::write(&file, report::to_jsonl(&records)))
            .map_err(|error| format!("cannot write `{}`: {error}", file.display()))?;
    }
    let comparison = baseline.compare(&records);
    if records.iter().any(|record| record.outcome.is_failure()) {
        kept.into_iter().for_each(|scratch| drop(scratch.keep()));
    }
    let status = if !comparison.infra.is_empty() {
        2
    } else {
        u8::from(!comparison.regressions.is_empty())
    };
    Ok(Finished {
        report: report::summary(&records, &comparison),
        records,
        status,
    })
}
