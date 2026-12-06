//! Which tests a run covers: tiers, filters, sampling, sharding, and the
//! order they run in.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::cargo::Project;
use crate::compiler::Compiler;
use crate::recipe::Script;
use crate::suite::{Configuration, Test};

/// How much of each suite a run covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    /// The end-to-end sanity pass.
    Quick,
    /// Everything.
    Full,
    /// Everything, and what only pays off over hours.
    Soak,
}

impl Tier {
    /// Reads a tier's name.
    ///
    /// # Errors
    ///
    /// Returns a message when the name is not a tier.
    pub fn parse(name: &str) -> Result<Tier, String> {
        match name {
            "quick" => Ok(Tier::Quick),
            "full" => Ok(Tier::Full),
            "soak" => Ok(Tier::Soak),
            _ => Err(format!("`{name}` is not a tier; use quick, full, or soak")),
        }
    }
}

/// What the user asked a run to cover.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    /// The tier.
    pub tier: Tier,
    /// Keep tests whose identifier contains, or one of whose tags equals,
    /// any of these. Empty keeps everything.
    pub filters: Vec<String>,
    /// Keep only configurations at this optimization level.
    pub opt_level: Option<u8>,
    /// Keep this many of every ten thousand tests, chosen by this seed.
    pub sample: Option<(u64, u64)>,
    /// Keep this shard, counted from one, of this many.
    pub shard: Option<(usize, usize)>,
}

impl Selection {
    /// Everything a tier covers.
    pub fn tier(tier: Tier) -> Selection {
        Selection {
            tier,
            filters: Vec::new(),
            opt_level: None,
            sample: None,
            shard: None,
        }
    }
}

/// One test under one configuration.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Job<'a> {
    /// The test.
    pub test: &'a Test,
    /// The configuration.
    pub configuration: &'static Configuration,
}

impl Job<'_> {
    /// The name that identifies this job's result.
    pub fn key(&self) -> String {
        format!("{}@{}", self.test.id, self.configuration.name)
    }
}

/// A hash of a seed and a name that is the same on every machine.
pub fn stable_hash(seed: u64, name: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325 ^ seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    for byte in name.bytes() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash ^= hash >> 33;
    hash = hash.wrapping_mul(0xff51_afd7_ed55_8ccd);
    hash ^ (hash >> 33)
}

/// Splits weighted names across `count` shards so the weights balance, and
/// returns the shard of each, counted from zero. The split depends only on
/// the names and weights, not on their order.
pub fn shards(items: &[(String, f64)], count: usize) -> Vec<usize> {
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by(|&left, &right| {
        let (left, right) = (&items[left], &items[right]);
        right
            .1
            .total_cmp(&left.1)
            .then_with(|| left.0.cmp(&right.0))
    });
    let mut loads = vec![0.0f64; count.max(1)];
    let mut assigned = vec![0; items.len()];
    for index in order {
        let lightest = (0..loads.len())
            .min_by(|&left, &right| loads[left].total_cmp(&loads[right]))
            .unwrap_or(0);
        loads[lightest] += items[index].1.max(0.001);
        assigned[index] = lightest;
    }
    assigned
}

/// The jobs a selection covers, in the order they should run.
///
/// A tier runs the tests of that tier and of the smaller ones, and each test
/// named in `always`. The quick tier runs each under the first configuration
/// the compiler does not skip. The other tiers run each under every
/// configuration it has an expectation for. Jobs whose keys are in `first`
/// are moved to the front.
pub fn plan<'a>(
    tests: &'a [Test],
    selection: &Selection,
    compiler: &Compiler,
    always: &BTreeSet<String>,
    first: &BTreeSet<String>,
) -> Vec<Job<'a>> {
    let mut jobs = Vec::new();
    for test in tests {
        let matches = selection.filters.is_empty()
            || selection.filters.iter().any(|filter| {
                test.id.contains(filter.as_str()) || test.tags.iter().any(|tag| tag == filter)
            });
        if !matches {
            continue;
        }
        let mut candidates: Vec<Job> = test
            .configurations()
            .into_iter()
            .filter(|configuration| test.expected.contains_key(configuration.name))
            .filter(|configuration| {
                selection
                    .opt_level
                    .is_none_or(|level| level == configuration.opt_level)
            })
            .map(|configuration| Job {
                test,
                configuration,
            })
            .collect();
        let named = candidates.iter().any(|job| always.contains(&job.key()));
        if test.tier > selection.tier && !named {
            continue;
        }
        if selection.tier == Tier::Quick {
            let runnable = candidates
                .iter()
                .position(|job| compiler.skip_reason(test, job.configuration).is_none());
            candidates = candidates
                .into_iter()
                .skip(runnable.unwrap_or(0))
                .take(1)
                .collect();
        }
        jobs.extend(candidates);
    }
    if let Some((kept, seed)) = selection.sample {
        jobs.retain(|job| stable_hash(seed, &job.key()) % 10_000 < kept);
    }
    if let Some((shard, count)) = selection.shard {
        let weighted: Vec<(String, f64)> = jobs
            .iter()
            .map(|job| (job.key(), job.test.seconds))
            .collect();
        let assigned = shards(&weighted, count);
        let mut assigned = assigned.into_iter();
        jobs.retain(|_| assigned.next() == Some(shard - 1));
    }
    jobs.sort_by_key(|job| !first.contains(&job.key()));
    jobs
}

/// Something a selection takes or leaves whole, which sets its own
/// optimization level: a cargo project or a `run-make` script.
pub trait Whole {
    /// Its identifier, the names it can be selected by, the smallest tier
    /// that runs it, the name of its own result, and how long the reference
    /// took over it.
    fn selected_by(&self) -> (&str, &[String], Tier, String, f64);
}

impl Whole for Project {
    fn selected_by(&self) -> (&str, &[String], Tier, String, f64) {
        (&self.id, &self.tags, self.tier, self.key(), self.seconds)
    }
}

impl Whole for Script {
    fn selected_by(&self) -> (&str, &[String], Tier, String, f64) {
        (&self.id, &self.tags, self.tier, self.key(), self.seconds)
    }
}

/// The cargo projects or scripts a selection covers.
///
/// A tier runs the ones of that tier and of the smaller ones, and each one
/// whose own result is named in `always`. They choose their own
/// optimization levels, so asking for a level other than zero leaves none.
pub fn projects<'a, W: Whole>(
    projects: &'a [W],
    selection: &Selection,
    always: &BTreeSet<String>,
) -> Vec<&'a W> {
    let mut kept: Vec<&W> = projects
        .iter()
        .filter(|project| {
            let (id, tags, _, _, _) = project.selected_by();
            selection.filters.is_empty()
                || selection
                    .filters
                    .iter()
                    .any(|filter| id.contains(filter.as_str()) || tags.contains(filter))
        })
        .filter(|_| selection.opt_level.is_none_or(|level| level == 0))
        .filter(|project| {
            let (_, _, tier, key, _) = project.selected_by();
            tier <= selection.tier || always.contains(&key)
        })
        .collect();
    let key = |project: &&W| project.selected_by().3;
    if let Some((share, seed)) = selection.sample {
        kept.retain(|project| stable_hash(seed, &key(project)) % 10_000 < share);
    }
    if let Some((shard, count)) = selection.shard {
        let weighted: Vec<(String, f64)> = kept
            .iter()
            .map(|project| (key(project), project.selected_by().4))
            .collect();
        let mut assigned = shards(&weighted, count).into_iter();
        kept.retain(|_| assigned.next() == Some(shard - 1));
    }
    kept
}
