//! Verdicts, outcomes, and the record kept for each test that ran.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::process::Exit;

/// What a compiler made of a test.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    /// The compiler reported an error.
    Rejected,
    /// The compiler accepted the program.
    Accepted,
    /// The program was built and run.
    Ran {
        /// How the program ended.
        exit: Exit,
        /// What it wrote to standard output.
        #[serde(with = "bytes")]
        stdout: Vec<u8>,
    },
}

impl fmt::Display for Verdict {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Verdict::Rejected => write!(formatter, "rejected"),
            Verdict::Accepted => write!(formatter, "accepted"),
            Verdict::Ran { exit, stdout } => write!(
                formatter,
                "ran, exit status {exit}, stdout {:?}",
                String::from_utf8_lossy(stdout)
            ),
        }
    }
}

mod bytes {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    #[serde(untagged)]
    enum Stored {
        Text(String),
        Raw(Vec<u8>),
    }

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        match std::str::from_utf8(bytes) {
            Ok(text) => Stored::Text(text.to_string()),
            Err(_) => Stored::Raw(bytes.to_vec()),
        }
        .serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        Ok(match Stored::deserialize(deserializer)? {
            Stored::Text(text) => text.into_bytes(),
            Stored::Raw(bytes) => bytes,
        })
    }
}

/// The result of one test under one configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    /// The candidate's verdict matches the reference's.
    Pass,
    /// The candidate's verdict differs.
    Fail,
    /// The candidate compiler died.
    Crash,
    /// The candidate compiler or the compiled program ran out of time.
    Timeout,
    /// The result changed on a rerun.
    Flaky,
    /// The test needs something the candidate lacks, or is not for this host.
    Skip,
    /// The harness could not run the test.
    Infra,
}

impl Outcome {
    /// Every outcome, in the order reports list them.
    pub const ALL: [Outcome; 7] = [
        Outcome::Pass,
        Outcome::Fail,
        Outcome::Crash,
        Outcome::Timeout,
        Outcome::Flaky,
        Outcome::Skip,
        Outcome::Infra,
    ];

    /// The outcome's name as reports print it.
    pub fn name(self) -> &'static str {
        match self {
            Outcome::Pass => "pass",
            Outcome::Fail => "fail",
            Outcome::Crash => "crash",
            Outcome::Timeout => "timeout",
            Outcome::Flaky => "flaky",
            Outcome::Skip => "skip",
            Outcome::Infra => "infra",
        }
    }

    /// Whether the outcome counts against the candidate.
    pub fn is_failure(self) -> bool {
        matches!(
            self,
            Outcome::Fail | Outcome::Crash | Outcome::Timeout | Outcome::Flaky
        )
    }
}

/// One line of a run's results.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Record {
    /// The suite the test belongs to.
    pub suite: String,
    /// The test's identifier.
    pub test: String,
    /// The configuration it ran under.
    pub configuration: String,
    /// How it came out.
    pub outcome: Outcome,
    /// Why, for anything but a pass.
    pub detail: String,
    /// A command line that reproduces the result.
    pub command: String,
    /// How long it took.
    pub seconds: f64,
}

impl Record {
    /// The name that identifies this result in baselines and reports.
    pub fn key(&self) -> String {
        format!("{}@{}", self.test, self.configuration)
    }
}
