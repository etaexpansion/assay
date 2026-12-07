//! The command line of the `assay` program.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::Duration;

use crate::baseline::Baseline;
use crate::compiler::Compiler;
use crate::corpus::build::Build;
use crate::corpus::import::Rules;
use crate::crates::refresh::{self, Refresh};
use crate::crates::{self, Class, Lock, Locked, Suite};
use crate::directives::Target;
use crate::fuzz::{Mode, mutate};
use crate::outcome::{Outcome, Record};
use crate::run::{Environment, Request};
use crate::select::{Selection, Tier};
use crate::{basic, bench, config, corpus, doctor, fuzz, report, run, schedule, scratch};

/// The text printed for `--help`.
pub const USAGE: &str = "\
A test suite for establishing the correctness of alternative Rust compilers.

Usage: assay <COMMAND>

Commands:
  doctor [--install]            Check that this machine has what assay needs
  run [SUITE]...                Run suites against the candidate in assay.toml
  report merge <DIR>            Merge results into JUnit XML and a summary
  corpus status                 Say which oracle corpus is used and where it is
  corpus fetch                  Download the oracle corpus into the cache
  corpus prune                  Remove other corpora from the cache
  corpus build                  Build the oracle corpus from the upstream release
  basic publish                 Publish the basic suite in `basic` as a release
  crates fetch                  Download the locked crates into the cache
  crates refresh                Choose the crates anew and write the lock file
  fuzz run                      Try fresh programs against the candidate
  fuzz replay <FINDING>         Examine a saved finding again
  fuzz reduce <FINDING>         Shrink a saved finding
  fuzz translate <FILE>         Print the plain form of a MIR-form program
  bench run                     Time the candidate building the locked crates
  bench compare <OLD> <NEW>     Say how build times changed between two results
  baseline update [RESULTS]     Record the last run's failures as known

Options for `run`:
      --tier <TIER>        quick, full, or soak [default: quick]
      --filter <TEXT>      Only tests whose id contains TEXT or with tag TEXT
      --opt-level <N>      Only configurations at this optimization level
      --sample <PERCENT>   Only this share of the tests, chosen by --seed
      --seed <N>           The seed for --sample [default: 0]
      --shard <N/M>        Only shard N of M
      --jobs <N>           Worker threads [default: one per core]
      --format <FORMAT>    terminal or json [default: terminal]
      --out <DIR>          Also write results to DIR as JSON lines
      --fail-fast          Stop at the first regression
      --offline            Never download; fail if the corpus is not cached
      --budget <TIME>      How long full and soak try fresh fuzz programs, as 90s,
                           30m, or 2h [default: 10m for full, 2h for soak]
      --keep-going         Run everything whatever fails [default]

Options for `corpus build`:
      --upstream <DIR>     Build from an upstream tree already on disk
      --publish            Publish the corpus as a GitHub release with `gh`
      --seeds <N>          Generate only the first N of the pinned fuzz seeds
      --filter <NAME>      Keep only what has NAME in its identifier or as a
                           tag. May be given more than once
      --jobs <N>           Worker threads [default: one per core]

Options for `fuzz run`:
      --mode <MODE>        run, crash, verdict, or metamorphic [default: run]
      --budget <TIME>      How long to keep starting programs [default: 10m]
      --seeds <N>          Stop after N programs
      --seed <N>           The first seed [default: from the clock]
      --miri               Check every program under Miri, not only findings
      --offline            Never download; fail if what is needed is not cached
      --jobs <N>           Worker threads [default: one per core]

Options for `fuzz replay` and `fuzz reduce`:
      --mode <MODE>        The mode of a program that is not in a finding's
                           directory [default: run]

Options for `bench run`:
      --repeat <N>         Time each build N times [default: 3]
      --filter <NAME>      Only crates whose name contains NAME
      --out <FILE>         Write the results to FILE [default: bench.json in
                           the work directory]
      --jobs <N>           Compilations at once [default: one per core]
      --offline            Never download; fail if a crate is not fetched

Options for `bench compare`:
      --threshold <PERCENT>  Fail when a kind of build slowed down by more

Options for `report merge`:
      --junit <FILE>       Write JUnit XML to FILE
      --summary <FILE>     Write a Markdown summary to FILE

Options everywhere:
      --config <FILE>      The candidate's description [default: assay.toml]
  -h, --help               Print this help
      --version            Print the version
";

#[derive(Debug, Default)]
struct Options {
    positional: Vec<String>,
    values: Vec<(String, String)>,
    flags: Vec<String>,
}

impl Options {
    fn parse(arguments: &[String], valued: &[&str], flags: &[&str]) -> Result<Options, String> {
        let mut options = Options::default();
        let mut arguments = arguments.iter();
        while let Some(argument) = arguments.next() {
            let (name, inline) = match argument.split_once('=') {
                Some((name, value)) if name.starts_with("--") => (name, Some(value.to_string())),
                _ => (argument.as_str(), None),
            };
            if valued.contains(&name) {
                let value = inline
                    .or_else(|| arguments.next().cloned())
                    .ok_or_else(|| format!("`{name}` needs a value"))?;
                options.values.push((name.to_string(), value));
            } else if flags.contains(&name) && inline.is_none() {
                options.flags.push(name.to_string());
            } else if name.starts_with('-') {
                return Err(format!("unknown option `{argument}`"));
            } else {
                options.positional.push(argument.clone());
            }
        }
        Ok(options)
    }

    fn all(&self, name: &str) -> Vec<String> {
        let named = self.values.iter().filter(|(known, _)| known == name);
        named.map(|(_, value)| value.clone()).collect()
    }

    fn value(&self, name: &str) -> Option<String> {
        self.all(name).pop()
    }

    fn flag(&self, name: &str) -> bool {
        self.flags.iter().any(|flag| flag == name)
    }

    fn number<T: FromStr>(&self, name: &str) -> Result<Option<T>, String> {
        self.value(name)
            .map(|value| {
                let value = value.trim_end_matches('%');
                value
                    .parse()
                    .map_err(|_| format!("`{name}` needs a number, not `{value}`"))
            })
            .transpose()
    }

    fn config(&self) -> PathBuf {
        PathBuf::from(self.value("--config").unwrap_or("assay.toml".to_string()))
    }
}

fn emit(output: &mut dyn Write, text: &str) -> Result<(), String> {
    output
        .write_all(text.as_bytes())
        .map_err(|error| format!("cannot write output: {error}"))
}

fn save(path: &str, text: &str) -> Result<(), String> {
    std::fs::write(path, text).map_err(|error| format!("cannot write `{path}`: {error}"))
}

fn shard(text: &str) -> Result<(usize, usize), String> {
    let parts = text.split_once('/').and_then(|(shard, count)| {
        Some((shard.parse::<usize>().ok()?, count.parse::<usize>().ok()?))
    });
    parts
        .filter(|(shard, count)| (1..=*count).contains(shard))
        .ok_or_else(|| format!("`--shard` needs N/M with N from 1 to M, not `{text}`"))
}

fn run_suites(
    arguments: &[String],
    environment: &Environment,
    output: &mut dyn Write,
) -> Result<u8, String> {
    let valued = [
        "--tier",
        "--filter",
        "--opt-level",
        "--sample",
        "--seed",
        "--shard",
        "--jobs",
        "--format",
        "--out",
        "--budget",
        "--config",
    ];
    let flags = ["--fail-fast", "--keep-going", "--offline"];
    let options = Options::parse(arguments, &valued, &flags)?;
    let json = match options.value("--format").as_deref() {
        None | Some("terminal") => false,
        Some("json") => true,
        Some(other) => return Err(format!("`{other}` is not a format; use terminal or json")),
    };
    let sample = options
        .number::<f64>("--sample")?
        .map(|percent| ((percent * 100.0) as u64, 0));
    let seed = options.number::<u64>("--seed")?.unwrap_or(0);
    let request = Request {
        config: options.config(),
        suites: options.positional.clone(),
        selection: Selection {
            tier: Tier::parse(&options.value("--tier").unwrap_or("quick".to_string()))?,
            filters: options.all("--filter"),
            opt_level: options.number("--opt-level")?,
            sample: sample.map(|(kept, _)| (kept, seed)),
            shard: options
                .value("--shard")
                .map(|text| shard(&text))
                .transpose()?,
        },
        workers: options
            .number("--jobs")?
            .unwrap_or_else(schedule::default_workers),
        fail_fast: options.flag("--fail-fast"),
        offline: options.flag("--offline"),
        budget: options
            .value("--budget")
            .map(|text| fuzz::budget(&text))
            .transpose()?,
        out: options.value("--out").map(PathBuf::from),
    };
    let mut lines = Vec::new();
    let finished = run::run(&request, environment, &mut |line| {
        if !json {
            lines.push(line.to_string());
        }
    })?;
    let text = if json {
        report::to_jsonl(&finished.records)
    } else {
        lines.concat() + &finished.report
    };
    emit(output, &text)?;
    Ok(finished.status)
}

fn merge(arguments: &[String], output: &mut dyn Write) -> Result<u8, String> {
    let options = Options::parse(arguments, &["--junit", "--summary", "--config"], &[])?;
    let [_, directory] = options.positional.as_slice() else {
        return Err("usage: assay report merge <DIR> [--junit FILE] [--summary FILE]".to_string());
    };
    let records = report::read(Path::new(directory))?;
    let baseline = config::load(&options.config())
        .map(|config| config.baseline.path)
        .map_or_else(|_| Ok(Baseline::default()), |path| Baseline::load(&path))?;
    let comparison = baseline.compare(&records);
    if let Some(path) = options.value("--junit") {
        save(&path, &report::junit(&records))?;
    }
    if let Some(path) = options.value("--summary") {
        save(&path, &report::markdown(&records, &comparison))?;
    }
    emit(output, &report::summary(&records, &comparison))?;
    Ok(u8::from(!comparison.regressions.is_empty()))
}

fn update_baseline(
    arguments: &[String],
    environment: &Environment,
    output: &mut dyn Write,
) -> Result<u8, String> {
    let options = Options::parse(arguments, &["--config"], &[])?;
    let results = match options.positional.as_slice() {
        [_] => environment.last_run(),
        [_, results] => PathBuf::from(results),
        _ => return Err("usage: assay baseline update [RESULTS]".to_string()),
    };
    let path = config::load(&options.config())?.baseline.path;
    let updated = Baseline::load(&path)?.updated(&report::read(&results)?);
    updated.save(&path)?;
    let text = format!(
        "{}: {} known failures, {} recently fixed\n",
        path.display(),
        updated.failures.len(),
        updated.recently_fixed.len()
    );
    emit(output, &text)?;
    Ok(0)
}

fn fuzz_command(
    arguments: &[String],
    environment: &Environment,
    output: &mut dyn Write,
) -> Result<u8, String> {
    let valued = [
        "--mode", "--budget", "--seeds", "--seed", "--jobs", "--config",
    ];
    let options = Options::parse(arguments, &valued, &["--miri", "--offline"])?;
    let words: Vec<&str> = options.positional.iter().map(String::as_str).collect();
    let status = |records: &[Record]| {
        let failed = records.iter().any(|record| record.outcome.is_failure());
        let broken = records
            .iter()
            .any(|record| record.outcome == Outcome::Infra);
        if broken { 2 } else { u8::from(failed) }
    };
    if let ["translate", file] = words.as_slice() {
        let (_, mir) = fuzz::program(Path::new(file))?;
        let plain = unmir::translate(&mir, &unmir::Options::default())
            .map_err(|error| format!("`{file}`: {error}"))?;
        return emit(output, &plain).map(|()| 0);
    }
    let config = config::load(&options.config())?;
    let session = fuzz::session(&config, environment, options.flag("--miri"))?;
    let asked = options.value("--mode").map(|name| Mode::parse(&name));
    let asked = asked.transpose()?;
    let workers = options
        .number("--jobs")?
        .unwrap_or_else(schedule::default_workers);
    let saved = |finding: &str| asked.or(fuzz::mode(Path::new(finding)));
    match words.as_slice() {
        ["run"] => {
            let seeds: Option<u64> = options.number("--seeds")?;
            let budget = options.value("--budget").map(|text| fuzz::budget(&text));
            let unbounded = seeds.map(|_| Duration::MAX);
            let fresh = fuzz::Fresh {
                first: options.number("--seed")?.unwrap_or_else(fuzz::clock),
                seeds: seeds.unwrap_or(u64::MAX),
                budget: budget
                    .transpose()?
                    .or(unbounded)
                    .unwrap_or(Duration::from_secs(600)),
                workers,
            };
            let offline = options.flag("--offline");
            let mut lines = String::new();
            let mut progress = |line: &str| lines.push_str(line);
            let records = match asked.unwrap_or(Mode::Run) {
                Mode::Run => {
                    let generator = fuzz::generator(environment, offline, &mut progress)?;
                    let mut each = |record: &Record| lines.push_str(&report::progress(record));
                    fuzz::fresh(&session, &generator, &fresh, &mut each)
                }
                mode => {
                    let first = fresh.first;
                    let pool =
                        fuzz::pool(&session, environment, offline, first, mode, &mut progress)?;
                    let pool = pool.ok_or("the corpus has too few tests to splice")?;
                    let mut each = |record: &Record| lines.push_str(&report::progress(record));
                    mutate::fresh(&session, &pool, mode, &fresh, &mut each)
                }
            };
            let findings = fuzz::summary(&fuzz::saved(&session.findings));
            let table = report::table(&records);
            emit(
                output,
                &format!(
                    "{lines}{table}\nfindings in {}: {findings}",
                    session.findings.display()
                ),
            )
            .map(|()| status(&records))
        }
        ["replay", finding] => {
            let records = match saved(finding).unwrap_or(Mode::Run) {
                Mode::Run => fuzz::replay(&session, Path::new(finding))?,
                mode => mutate::replay(&session, mode, Path::new(finding))?,
            };
            let lines: String = records.iter().map(report::progress).collect();
            emit(output, &format!("{lines}{}", report::table(&records))).map(|()| status(&records))
        }
        ["reduce", finding] => {
            let mut progress = |line: &str| drop(emit(output, line));
            let reduced = match saved(finding).unwrap_or(Mode::Run) {
                Mode::Run => fuzz::reduce(&session, Path::new(finding), &mut progress)?,
                mode => mutate::reduce(&session, mode, Path::new(finding), &mut progress)?,
            };
            emit(output, &format!("{}\n", reduced.display())).map(|()| 0)
        }
        _ => Err(
            "usage: assay fuzz run|replay <FINDING>|reduce <FINDING>|translate <FILE>".to_string(),
        ),
    }
}

fn corpus_command(
    arguments: &[String],
    environment: &Environment,
    output: &mut dyn Write,
) -> Result<u8, String> {
    let valued = ["--upstream", "--jobs", "--seeds", "--filter", "--config"];
    let options = Options::parse(arguments, &valued, &["--publish", "--offline"])?;
    let pin = config::pin();
    let tag = pin.corpus_tag();
    let target = Target::host();
    let words: Vec<&str> = options.positional.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["status"] => emit(output, &corpus::status(environment, &tag, &target)),
        ["fetch"] => {
            let mut lines = String::new();
            let offline = options.flag("--offline");
            let mut progress = |line: &str| lines.push_str(line);
            let root = corpus::resolve(environment, &tag, &target.triple, offline, &mut progress)?;
            emit(output, &format!("{lines}{}\n", root.display()))
        }
        ["prune"] => {
            let removed = corpus::prune(environment, &tag);
            let lines = removed
                .iter()
                .map(|path| format!("removed {}\n", path.display()));
            emit(output, &lines.collect::<String>())
        }
        ["build"] => {
            let upstream = options.value("--upstream");
            let upstream = upstream.map(|path| run::absolute(Path::new(&path)));
            let publish = options.flag("--publish");
            let seeds: Option<usize> = options.number("--seeds")?;
            let filters = options.all("--filter");
            if publish && (upstream.is_some() || seeds.is_some() || !filters.is_empty()) {
                let message =
                    "`--upstream`, `--seeds`, and `--filter` cannot be combined with `--publish`";
                return Err(message.to_string());
            }
            let mut pinned = fuzz::pins().seeds;
            pinned.truncate(seeds.unwrap_or(usize::MAX));
            let configured = config::load(&options.config()).ok();
            let configured = configured.and_then(|config| config.reference.path);
            let build = Build {
                pin,
                rules: Rules::built_in(),
                patches: corpus::import::patches(),
                assay: env!("ASSAY_COMMIT").to_string(),
                work: environment.work.clone(),
                upstream,
                upstream_url: environment.upstream_url.clone(),
                corpus_url: environment.corpus_url.clone(),
                reference: config::reference(configured, &environment.rustup)?,
                target,
                workers: options
                    .number("--jobs")?
                    .unwrap_or_else(schedule::default_workers),
                publish: publish.then(|| environment.gh.clone()),
                seeds: pinned,
                rustlantis: fuzz::pinned(environment),
                cache: environment.cache.clone(),
                rustup: environment.rustup.clone(),
                filters,
            };
            let mut progress = |line: &str| drop(emit(output, line));
            let summary = corpus::build::build(&build, &mut progress)?;
            emit(output, &summary)
        }
        _ => Err("usage: assay corpus status|fetch|prune|build".to_string()),
    }
    .map(|()| 0)
}

fn crates_command(
    arguments: &[String],
    environment: &Environment,
    output: &mut dyn Write,
) -> Result<u8, String> {
    let options = Options::parse(arguments, &["--filter", "--config", "--count"], &[])?;
    let words: Vec<&str> = options.positional.iter().map(String::as_str).collect();
    let refreshing = match words.as_slice() {
        ["fetch"] => false,
        ["refresh"] => true,
        _ => return Err("usage: assay crates fetch|refresh".to_string()),
    };
    let configured = config::load(&options.config()).ok();
    let configured = configured.and_then(|config| config.reference.path);
    let reference = config::reference(configured, &environment.rustup)?;
    let itself = Compiler::new(&reference);
    let mut progress = |line: &str| drop(emit(output, line));
    let said = if refreshing {
        let workers = schedule::default_workers();
        let suite = Suite::new(environment, Lock::default(), &reference, &itself, workers);
        let mut refresh = Refresh::new(environment, suite, &config::pin().release);
        refresh.count = options.number("--count")?.unwrap_or(refresh::COUNT);
        let file = environment.crates_lock.clone();
        let file = file.unwrap_or_else(|| run::absolute(Path::new(crates::LOCK_FILE)));
        let lock = refresh.refresh(&mut progress)?;
        scratch::write(&file, lock.to_toml());
        let of = |class| {
            lock.crates
                .iter()
                .filter(move |locked| locked.class == class)
        };
        format!(
            "{} crates are tested, {} only build, {} are broken and {} are left out\nwrote {}\n",
            of(Class::Tested).count(),
            of(Class::BuildOnly).count(),
            of(Class::Broken).count(),
            lock.left_out.len(),
            file.display()
        )
    } else {
        let suite = Suite::new(
            environment,
            Lock::load(environment)?,
            &reference,
            &itself,
            1,
        );
        let filters = options.all("--filter");
        let wanted = |locked: &&Locked| {
            filters.is_empty() || filters.iter().any(|filter| locked.name.contains(filter))
        };
        let mut fetched = 0;
        for locked in suite.lock.crates.iter().filter(wanted) {
            suite.fetch(locked, false, &mut progress)?;
            fetched += 1;
        }
        format!("{fetched} crates are in {}\n", suite.home.display())
    };
    emit(output, &said).map(|()| 0)
}

fn basic_command(
    arguments: &[String],
    environment: &Environment,
    output: &mut dyn Write,
) -> Result<u8, String> {
    let words: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let ["publish"] = words.as_slice() else {
        return Err("usage: assay basic publish".to_string());
    };
    let directory = environment.basic.clone();
    let directory = directory.unwrap_or_else(|| run::absolute(Path::new("basic")));
    let tag = config::pin().basic_tag();
    let mut progress = |line: &str| drop(emit(output, line));
    let host = Target::host();
    let summary = basic::publish(&directory, &tag, &environment.gh, &host, &mut progress)?;
    emit(output, &summary).map(|()| 0)
}

fn bench_command(
    arguments: &[String],
    environment: &Environment,
    output: &mut dyn Write,
) -> Result<u8, String> {
    let valued = [
        "--repeat",
        "--filter",
        "--out",
        "--jobs",
        "--threshold",
        "--config",
    ];
    let options = Options::parse(arguments, &valued, &["--offline"])?;
    let words: Vec<&str> = options.positional.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["run"] => {
            let config = config::load(&options.config())?;
            let reference = config.reference.path.clone();
            let reference = config::reference(reference, &environment.rustup)?;
            let jobs = options
                .number("--jobs")?
                .unwrap_or_else(schedule::default_workers);
            let lock = Lock::load(environment)?;
            let candidate = run::candidate(&config, environment);
            let suite = Suite::new(environment, lock, &reference, &candidate, jobs);
            let repeat = options.number("--repeat")?.unwrap_or(bench::REPEAT);
            let filters = options.all("--filter");
            let offline = options.flag("--offline");
            let mut progress = |line: &str| drop(emit(output, line));
            let results = bench::run(&suite, &filters, repeat.max(1), offline, &mut progress)?;
            let file = options.value("--out").map(PathBuf::from);
            let file = file.unwrap_or(environment.work.join(bench::FILE));
            scratch::write(&file, results.to_json());
            let said = format!("\n{}\nwrote {}\n", results.report(), file.display());
            emit(output, &said).map(|()| 0)
        }
        ["compare", before, after] => {
            let before = bench::Results::read(Path::new(before))?;
            let after = bench::Results::read(Path::new(after))?;
            let comparison = bench::compare(&before, &after);
            let threshold: Option<f64> = options.number("--threshold")?;
            let allowed = threshold.map_or(f64::INFINITY, |percent| percent / 100.0);
            let regressions = comparison.regressions(allowed);
            let mut said = comparison.report();
            for regression in &regressions {
                said += &format!("\n{regression}\n");
            }
            emit(output, &said).map(|()| u8::from(!regressions.is_empty()))
        }
        _ => Err("usage: assay bench run|compare <OLD> <NEW>".to_string()),
    }
}

/// Runs the command line and returns the process exit status.
///
/// `arguments` excludes the program name.
///
/// # Errors
///
/// Returns a message suitable for printing when the arguments are invalid or
/// the command could not do its work.
pub fn run(
    arguments: &[String],
    environment: &Environment,
    output: &mut dyn Write,
) -> Result<u8, String> {
    let words: Vec<&str> = arguments.iter().map(String::as_str).collect();
    match words.as_slice() {
        [] | ["-h" | "--help" | "help", ..] => emit(output, USAGE).map(|()| 0),
        ["--version", ..] => {
            emit(output, concat!("assay ", env!("CARGO_PKG_VERSION"), "\n")).map(|()| 0)
        }
        ["doctor", ..] => {
            let options = Options::parse(&arguments[1..], &["--config"], &["--install"])?;
            let (text, healthy) = doctor::doctor(&options.config(), options.flag("--install"));
            emit(output, &text)?;
            Ok(if healthy { 0 } else { 2 })
        }
        ["run", ..] => run_suites(&arguments[1..], environment, output),
        ["report", "merge", ..] => merge(&arguments[1..], output),
        ["corpus", ..] => corpus_command(&arguments[1..], environment, output),
        ["basic", ..] => basic_command(&arguments[1..], environment, output),
        ["crates", ..] => crates_command(&arguments[1..], environment, output),
        ["fuzz", ..] => fuzz_command(&arguments[1..], environment, output),
        ["bench", ..] => bench_command(&arguments[1..], environment, output),
        ["baseline", "update", ..] => update_baseline(&arguments[1..], environment, output),
        [other, ..] => Err(format!(
            "`{other}` is not an assay command; see `assay --help`"
        )),
    }
}
