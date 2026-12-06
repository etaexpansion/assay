//! Benchmarks: how long the candidate takes to build each locked crate, as a
//! ratio to how long the reference takes on the same machine.
//!
//! A benchmark says nothing about whether the candidate is correct.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::cargo::{Cargo, Project};
use crate::config;
use crate::crates::{Class, Locked, Suite};

/// How many times each build is timed unless another number is asked for.
pub const REPEAT: usize = 3;

/// The file results are written to, in the work directory, unless another
/// is named.
pub const FILE: &str = "bench.json";

const SLOWED: usize = 5;

/// A kind of build that is timed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Profile {
    /// `cargo check`: everything short of generating code.
    Check,
    /// `cargo build`: an unoptimized build.
    Debug,
    /// `cargo build --release`: an optimized build.
    Optimized,
}

impl Profile {
    /// Every kind of build, in the order they are timed and reported.
    pub const ALL: [Profile; 3] = [Profile::Check, Profile::Debug, Profile::Optimized];

    /// The name results and reports use.
    pub fn name(self) -> &'static str {
        match self {
            Profile::Check => "check",
            Profile::Debug => "debug",
            Profile::Optimized => "optimized",
        }
    }

    /// The cargo command that does the build.
    pub fn arguments(self) -> &'static [&'static str] {
        match self {
            Profile::Check => &["check"],
            Profile::Debug => &["build"],
            Profile::Optimized => &["build", "--release"],
        }
    }
}

/// The middle sample: half of the others are below it and half above.
/// `None` when there are no samples.
pub fn median(samples: &[f64]) -> Option<f64> {
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    let upper = *sorted.get(sorted.len() / 2)?;
    let lower = sorted[(sorted.len() - 1) / 2];
    Some((lower + upper) / 2.0)
}

/// How far the samples lie apart: half the distance between the smallest and
/// the largest, as a share of the median. Zero when there are no samples or
/// the median is not positive.
pub fn spread(samples: &[f64]) -> f64 {
    let middle = median(samples).unwrap_or_default();
    let smallest = samples.iter().copied().fold(f64::INFINITY, f64::min);
    let largest = samples.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if middle > 0.0 {
        (largest - smallest) / 2.0 / middle
    } else {
        0.0
    }
}

/// The geometric mean of `ratios`. `None` when there are none.
pub fn geometric_mean(ratios: &[f64]) -> Option<f64> {
    let logarithms: f64 = ratios.iter().map(|ratio| ratio.ln()).sum();
    (!ratios.is_empty()).then(|| (logarithms / ratios.len() as f64).exp())
}

/// How long one crate took to build one way, under each compiler.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Measurement {
    /// The crate's name.
    #[serde(rename = "crate")]
    pub name: String,
    /// The crate's version.
    pub version: String,
    /// The kind of build.
    pub profile: Profile,
    /// The seconds each build with the reference took.
    pub reference: Vec<f64>,
    /// The seconds each build with the candidate took.
    pub candidate: Vec<f64>,
    /// Why the two cannot be compared, when a build did not finish or the
    /// candidate cannot build the crate at all.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub failure: String,
}

impl Measurement {
    /// The candidate's median time over the reference's. `None` when the
    /// two cannot be compared.
    pub fn ratio(&self) -> Option<f64> {
        let reference = median(&self.reference)?;
        let candidate = median(&self.candidate)?;
        (self.failure.is_empty() && reference > 0.0).then(|| candidate / reference)
    }

    /// The crate, its version and the kind of build, which together say
    /// what was measured.
    pub fn key(&self) -> String {
        format!("{} {} {}", self.name, self.version, self.profile.name())
    }
}

fn sample(cargo: &Cargo, who: &str, project: &Project, profile: Profile) -> Result<f64, String> {
    let output = cargo.build(project, profile.arguments());
    if output.success() {
        Ok(output.seconds)
    } else {
        Err(format!(
            "the {who} did not finish `cargo {}` (status {})",
            profile.arguments().join(" "),
            output.exit
        ))
    }
}

fn rounds(
    drivers: &(Cargo, Cargo),
    project: &Project,
    repeat: usize,
    measurement: &mut Measurement,
) -> Result<(), String> {
    for round in 0..repeat {
        let reference_first = round % 2 == 0;
        for candidate in [!reference_first, reference_first] {
            if candidate {
                let seconds = sample(&drivers.1, "candidate", project, measurement.profile)?;
                measurement.candidate.push(seconds);
            } else {
                let seconds = sample(&drivers.0, "reference", project, measurement.profile)?;
                measurement.reference.push(seconds);
            }
        }
    }
    Ok(())
}

/// Times every kind of build of the fetched crate in `directory`, `repeat`
/// times under each compiler. Each build starts from nothing, in a copy of
/// its own. The compilers take turns, and which goes first alternates, so
/// that neither is favored by what the other left warm.
pub fn measure(
    suite: &Suite,
    locked: &Locked,
    directory: &Path,
    repeat: usize,
) -> Vec<Measurement> {
    let project = locked.project(directory);
    let drivers = suite.drivers(&locked.name);
    let refused = drivers.1.skip_reason(&project);
    let measure = |profile: &Profile| {
        let mut measurement = Measurement {
            name: locked.name.clone(),
            version: locked.version.clone(),
            profile: *profile,
            reference: Vec::new(),
            candidate: Vec::new(),
            failure: String::new(),
        };
        let timed = match &refused {
            Some(reason) => Err(reason.clone()),
            None => rounds(&drivers, &project, repeat, &mut measurement),
        };
        measurement.failure = timed.err().unwrap_or_default();
        measurement
    };
    Profile::ALL.iter().map(measure).collect()
}

/// What a benchmark run measured.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Results {
    /// The reference release.
    pub reference: String,
    /// The target triple of the machine.
    pub target: String,
    /// How many times each build was timed.
    pub repeat: usize,
    /// How many compilations cargo ran at once.
    pub jobs: usize,
    /// Every measurement.
    pub measurements: Vec<Measurement>,
}

/// Times the candidate and the reference building the crates of the lock
/// file whose names contain one of `filters`, or all of them when there are
/// no filters. Crates the overrides skip and crates the reference does not
/// build are left out. `progress` is told about each crate.
///
/// # Errors
///
/// Returns a message when a crate cannot be fetched.
pub fn run(
    suite: &Suite,
    filters: &[String],
    repeat: usize,
    offline: bool,
    progress: &mut dyn FnMut(&str),
) -> Result<Results, String> {
    let skipped = |name: &str| suite.overrides.skip.iter().any(|skip| skip.name == name);
    let wanted = |locked: &&Locked| {
        locked.class != Class::Broken
            && !skipped(&locked.name)
            && (filters.is_empty() || filters.iter().any(|filter| locked.name.contains(filter)))
    };
    let mut measurements = Vec::new();
    for locked in suite.lock.crates.iter().filter(wanted) {
        let directory = suite.fetch(locked, offline, progress)?;
        progress(&format!("timing {}-{}\n", locked.name, locked.version));
        measurements.extend(measure(suite, locked, &directory, repeat));
    }
    Ok(Results {
        reference: config::pin().release,
        target: suite.triple.clone(),
        repeat,
        jobs: suite.candidate.jobs,
        measurements,
    })
}

fn timing(samples: &[f64]) -> String {
    format!(
        "{:.2} s ±{:.0}%",
        median(samples).unwrap_or_default(),
        spread(samples) * 100.0
    )
}

impl Results {
    /// The results as JSON.
    pub fn to_json(&self) -> String {
        let text = serde_json::to_string_pretty(self).expect("results are valid JSON");
        text + "\n"
    }

    /// Reads results from a file.
    ///
    /// # Errors
    ///
    /// Returns a message when the file cannot be read or does not hold
    /// results.
    pub fn read(path: &Path) -> Result<Results, String> {
        std::fs::read_to_string(path)
            .map_err(|error| error.to_string())
            .and_then(|text| serde_json::from_str(&text).map_err(|error| error.to_string()))
            .map_err(|error| format!("cannot read `{}`: {error}", path.display()))
    }

    /// The measurements of one kind of build that can be compared, each
    /// with its ratio.
    pub fn ratios(&self, profile: Profile) -> Vec<(&Measurement, f64)> {
        let of = self.measurements.iter();
        let of = of.filter(|measurement| measurement.profile == profile);
        of.filter_map(|measurement| Some((measurement, measurement.ratio()?)))
            .collect()
    }

    /// The report for people, as Markdown: the geometric mean of the ratios
    /// for each kind of build, then every measurement, then what could not
    /// be compared.
    pub fn report(&self) -> String {
        let mut text = format!(
            "Build times with the candidate over those with reference {} on {}: the median of {} with {} jobs.\n\n",
            self.reference, self.target, self.repeat, self.jobs
        );
        text += "| Build | Crates | Candidate / reference | Slowest |\n|---|---|---|---|\n";
        for profile in Profile::ALL {
            let timed = self.ratios(profile);
            let ratios: Vec<f64> = timed.iter().map(|(_, ratio)| *ratio).collect();
            let mean = geometric_mean(&ratios).map(|mean| format!("{mean:.2}"));
            let slowest = timed.iter().max_by(|one, other| one.1.total_cmp(&other.1));
            let slowest = slowest.map(|(measurement, ratio)| {
                format!("{ratio:.2} ({} {})", measurement.name, measurement.version)
            });
            text += &format!(
                "| {} | {} | {} | {} |\n",
                profile.name(),
                timed.len(),
                mean.unwrap_or("-".to_string()),
                slowest.unwrap_or("-".to_string())
            );
        }
        text += "\n| Crate | Build | Reference | Candidate | Ratio |\n|---|---|---|---|---|\n";
        for measurement in &self.measurements {
            let ratio = measurement.ratio().map(|ratio| format!("{ratio:.2}"));
            text += &format!(
                "| {} {} | {} | {} | {} | {} |\n",
                measurement.name,
                measurement.version,
                measurement.profile.name(),
                timing(&measurement.reference),
                timing(&measurement.candidate),
                ratio.unwrap_or("-".to_string())
            );
        }
        let failed = self.measurements.iter();
        let failed: Vec<&Measurement> = failed
            .filter(|measurement| !measurement.failure.is_empty())
            .collect();
        if !failed.is_empty() {
            text += "\nNot compared:\n\n";
        }
        for measurement in failed {
            text += &format!("- {}: {}\n", measurement.key(), measurement.failure);
        }
        text
    }
}

/// How one kind of build changed between two results, over the measurements
/// both of them compare.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    /// The kind of build.
    pub profile: Profile,
    /// How many crates both results compare.
    pub crates: usize,
    /// The geometric mean of the ratios in the first results.
    pub before: f64,
    /// The geometric mean of the ratios in the second results.
    pub after: f64,
}

impl Change {
    /// How much the ratio grew, as a share of what it was: `0.1` when the
    /// candidate lost a tenth against the reference.
    pub fn growth(&self) -> f64 {
        self.after / self.before - 1.0
    }
}

/// One measurement that both results compare.
#[derive(Clone, Debug, PartialEq)]
pub struct Pair {
    /// What was measured, as [`Measurement::key`] names it.
    pub key: String,
    /// The ratio in the first results.
    pub before: f64,
    /// The ratio in the second results.
    pub after: f64,
}

/// Two results side by side.
#[derive(Clone, Debug, PartialEq)]
pub struct Comparison {
    /// One change for each kind of build both results compare.
    pub changes: Vec<Change>,
    /// Every measurement both results compare, the one whose ratio grew
    /// the most first.
    pub pairs: Vec<Pair>,
}

/// Compares two results on the measurements both of them have a ratio for:
/// the same crate at the same version, built the same way.
pub fn compare(before: &Results, after: &Results) -> Comparison {
    let mut changes = Vec::new();
    let mut pairs = Vec::new();
    for profile in Profile::ALL {
        let earlier: BTreeMap<String, f64> =
            before.ratios(profile).into_iter().map(keyed).collect();
        let later = after.ratios(profile).into_iter().map(keyed);
        let both: Vec<Pair> = later
            .filter_map(|(key, after)| {
                let before = *earlier.get(&key)?;
                Some(Pair { key, before, after })
            })
            .collect();
        let mean = |ratio: fn(&Pair) -> f64| {
            geometric_mean(&both.iter().map(ratio).collect::<Vec<f64>>()).unwrap_or_default()
        };
        if !both.is_empty() {
            changes.push(Change {
                profile,
                crates: both.len(),
                before: mean(|pair| pair.before),
                after: mean(|pair| pair.after),
            });
        }
        pairs.extend(both);
    }
    let growth = |pair: &Pair| pair.after / pair.before;
    pairs.sort_by(|one, other| growth(other).total_cmp(&growth(one)));
    Comparison { changes, pairs }
}

fn keyed((measurement, ratio): (&Measurement, f64)) -> (String, f64) {
    (measurement.key(), ratio)
}

fn percent(growth: f64) -> String {
    format!("{:+.1}%", growth * 100.0)
}

impl Comparison {
    /// The report for people, as Markdown: how each kind of build changed,
    /// then the measurements that slowed down the most.
    pub fn report(&self) -> String {
        if self.changes.is_empty() {
            return "The two results compare no build in common.\n".to_string();
        }
        let mut text =
            "| Build | Crates | Before | After | Change |\n|---|---|---|---|---|\n".to_string();
        for change in &self.changes {
            text += &format!(
                "| {} | {} | {:.2} | {:.2} | {} |\n",
                change.profile.name(),
                change.crates,
                change.before,
                change.after,
                percent(change.growth())
            );
        }
        let slowed = self.pairs.iter().filter(|pair| pair.after > pair.before);
        let slowed: Vec<&Pair> = slowed.take(SLOWED).collect();
        if !slowed.is_empty() {
            text += "\nSlowed down the most:\n\n";
        }
        for pair in slowed {
            text += &format!(
                "- {}: {:.2} to {:.2} ({})\n",
                pair.key,
                pair.before,
                pair.after,
                percent(pair.after / pair.before - 1.0)
            );
        }
        text
    }

    /// One line for each kind of build whose ratio grew by more than
    /// `threshold`, a share: `0.1` allows a tenth.
    pub fn regressions(&self, threshold: f64) -> Vec<String> {
        let over = self.changes.iter();
        let over = over.filter(|change| change.growth() > threshold);
        over.map(|change| {
            format!(
                "{} builds slowed down by {}, and {} is allowed",
                change.profile.name(),
                percent(change.growth()),
                percent(threshold)
            )
        })
        .collect()
    }
}
