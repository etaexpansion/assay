//! The baseline ratchet: a candidate's known failures, and what a run
//! changed about them.

use std::collections::BTreeSet;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::outcome::{Outcome, Record};

/// A candidate's checked-in list of known failures.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", default, deny_unknown_fields)]
pub struct Baseline {
    /// The results that are known not to pass.
    pub failures: BTreeSet<String>,
    /// The results the last update moved out of `failures`. The quick tier
    /// always runs them.
    pub recently_fixed: BTreeSet<String>,
}

/// A run measured against a baseline.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Comparison<'a> {
    /// Results that do not pass and are not in the baseline.
    pub regressions: Vec<&'a Record>,
    /// Results that pass and are in the baseline.
    pub fixed: Vec<&'a Record>,
    /// Results that do not pass and are in the baseline.
    pub known: Vec<&'a Record>,
    /// Results the harness could not produce.
    pub infra: Vec<&'a Record>,
}

impl Baseline {
    /// Reads a baseline. A missing file is an empty baseline.
    ///
    /// # Errors
    ///
    /// Returns a message when the file exists and is not a valid baseline.
    pub fn load(path: &Path) -> Result<Baseline, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text)
                .map_err(|error| format!("`{}` is not a baseline: {error}", path.display())),
            Err(_) => Ok(Baseline::default()),
        }
    }

    /// Writes the baseline.
    ///
    /// # Errors
    ///
    /// Returns a message when the file cannot be written.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = toml::to_string(self).expect("a baseline is valid TOML");
        std::fs::write(path, text)
            .map_err(|error| format!("cannot write `{}`: {error}", path.display()))
    }

    /// Sorts a run's results into regressions, fixes, and known failures.
    pub fn compare<'a>(&self, records: &'a [Record]) -> Comparison<'a> {
        let mut comparison = Comparison::default();
        for record in records {
            let known = self.failures.contains(&record.key());
            let list = match record.outcome {
                Outcome::Infra => &mut comparison.infra,
                Outcome::Pass if known => &mut comparison.fixed,
                Outcome::Pass | Outcome::Skip => continue,
                _ if known => &mut comparison.known,
                _ => &mut comparison.regressions,
            };
            list.push(record);
        }
        comparison
    }

    /// The baseline after a run: what failed in it is a known failure, what
    /// passed in it is not, and what it did not cover is unchanged.
    pub fn updated(&self, records: &[Record]) -> Baseline {
        let mut failures = self.failures.clone();
        let mut fixed = BTreeSet::new();
        for record in records {
            if record.outcome.is_failure() {
                failures.insert(record.key());
            } else if record.outcome == Outcome::Pass && failures.remove(&record.key()) {
                fixed.insert(record.key());
            }
        }
        let recently_fixed = if fixed.is_empty() {
            self.recently_fixed.clone()
        } else {
            fixed
        };
        Baseline {
            failures,
            recently_fixed,
        }
    }
}
