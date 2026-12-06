//! Refreshing the lock file: choosing the crates, a version of each, and a
//! version of everything each depends on, then asking the reference what it
//! makes of them.
//!
//! A version qualifies when it was published more than a week ago, needs no
//! newer Rust than the reference, and has no advisory against it. The crates
//! the suite is made of must also be releases that were not yanked.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use semver::{Version, VersionReq};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::crates::{Class, LeftOut, Lock, Locked, Suite};
use crate::run::Environment;
use crate::{archive, corpus, http, process};

/// The registry's interface.
pub const API: &str = "https://crates.io/api/v1";
/// The advisory database.
pub const ADVISORIES: &str =
    "https://github.com/rustsec/advisory-db/archive/refs/heads/main.tar.gz";
/// How many of the most downloaded crates the suite is made of.
pub const COUNT: usize = 200;
/// How many days a version must have been published for.
pub const COOL_DOWN: i64 = 7;
/// How many crates the quick tier runs.
pub const QUICK: usize = 10;

const PAGE: usize = 100;
const OLDER: usize = 8;
const ROUNDS: usize = 50;
const PAUSE: Duration = Duration::from_secs(1);

/// The day `text` names, counted from 1970-01-01. `text` starts with a
/// date written as `2026-12-05`.
pub fn day(text: &str) -> Option<i64> {
    let parts = text.get(..10)?.split('-').map(str::parse::<i64>);
    let parts: Vec<i64> = parts.collect::<Result<_, _>>().ok()?;
    let [year, month, day] = parts[..] else {
        return None;
    };
    let year = year - i64::from(month <= 2);
    let shifted = (month + 9) % 12;
    let in_era = year.rem_euclid(400);
    let in_year = (153 * shifted + 2) / 5 + day - 1;
    let days = in_era * 365 + in_era / 4 - in_era / 100 + in_year;
    Some(year.div_euclid(400) * 146_097 + days - 719_468)
}

/// The date of a day counted from 1970-01-01, written as `2026-12-05`.
pub fn date(day: i64) -> String {
    let shifted = day + 719_468;
    let in_era = shifted.rem_euclid(146_097);
    let year = (in_era - in_era / 1460 + in_era / 36_524 - in_era / 146_096) / 365;
    let in_year = in_era - (365 * year + year / 4 - year / 100);
    let month = (5 * in_year + 2) / 153;
    let day = in_year - (153 * month + 2) / 5 + 1;
    let month = (month + 2) % 12 + 1;
    let year = year + shifted.div_euclid(146_097) * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Today, counted from 1970-01-01.
pub fn today() -> i64 {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH);
    elapsed.map_or(0, |elapsed| (elapsed.as_secs() / 86_400) as i64)
}

/// Whether the `reference` release is new enough for a crate that asks for
/// the Rust version `needed`.
pub fn supports(reference: &str, needed: Option<&str>) -> bool {
    let parts = |text: &str| {
        let parts = text.split('.').map(str::parse::<u64>);
        let mut parts: Vec<u64> = parts.collect::<Result<_, _>>().ok()?;
        parts.resize(3, 0);
        Some(parts)
    };
    needed.is_none_or(|needed| parts(needed).is_some_and(|needed| Some(needed) <= parts(reference)))
}

#[derive(Deserialize)]
struct Advisory {
    advisory: Notice,
    #[serde(default)]
    versions: Affected,
}

#[derive(Deserialize)]
struct Notice {
    informational: Option<toml::Value>,
    withdrawn: Option<toml::Value>,
}

#[derive(Default, Deserialize)]
struct Affected {
    #[serde(default)]
    patched: Vec<String>,
    #[serde(default)]
    unaffected: Vec<String>,
}

/// Whether the advisory written in `text` is a vulnerability in `version`.
///
/// An informational notice and a withdrawn advisory are not. An advisory
/// that cannot be read is taken to cover every version.
pub fn vulnerable(text: &str, version: &Version) -> bool {
    let front = text.split_once("```toml").map_or("", |(_, rest)| rest);
    let front = front.split_once("```").map_or("", |(front, _)| front);
    let Ok(advisory) = toml::from_str::<Advisory>(front) else {
        return true;
    };
    let safe = |range: &String| VersionReq::parse(range).is_ok_and(|range| range.matches(version));
    let ranges = &advisory.versions;
    let noted = advisory.advisory.informational.is_some() || advisory.advisory.withdrawn.is_some();
    !noted && !ranges.patched.iter().chain(&ranges.unaffected).any(safe)
}

#[derive(Default, Deserialize)]
struct Resolved {
    #[serde(default)]
    package: Vec<Package>,
}

#[derive(Deserialize)]
struct Package {
    name: String,
    version: String,
    source: Option<String>,
}

/// The name and version of every package a `Cargo.lock` takes from a
/// registry.
pub fn packages(lock: &str) -> Vec<(String, String)> {
    let resolved: Resolved = toml::from_str(lock).unwrap_or_default();
    let registry = |package: &Package| {
        let source = package.source.as_deref().unwrap_or_default();
        source.starts_with("registry+") || source.starts_with("sparse+")
    };
    let packages = resolved.package.into_iter().filter(registry);
    packages
        .map(|package| (package.name, package.version))
        .collect()
}

/// One version of a crate, as the registry describes it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Published {
    /// The version.
    pub num: String,
    /// Whether it was yanked.
    #[serde(default)]
    pub yanked: bool,
    /// When it was published.
    pub created_at: String,
    /// The Rust version it asks for.
    pub rust_version: Option<String>,
}

#[derive(Deserialize)]
struct Listing {
    crates: Vec<Listed>,
}

#[derive(Deserialize)]
struct Listed {
    name: String,
}

#[derive(Deserialize)]
struct Versions {
    versions: Vec<Published>,
}

/// A refresh of the lock file.
#[derive(Clone, Debug)]
pub struct Refresh {
    /// The suite, which fetches the crates and asks the reference about
    /// them.
    pub suite: Suite,
    /// The reference release.
    pub reference: String,
    /// The registry's interface.
    pub api: String,
    /// Where the advisory database is downloaded from.
    pub advisories: String,
    /// How many of the most downloaded crates to take.
    pub count: usize,
    /// Today, counted from 1970-01-01.
    pub today: i64,
    /// How long to wait before each question to the registry.
    pub pause: Duration,
    /// How many dependencies of one crate may be replaced by an older
    /// version.
    pub rounds: usize,
    known: BTreeMap<String, Vec<(Version, Published)>>,
}

impl Refresh {
    /// A refresh as `environment` describes it. crates.io is asked one
    /// question a second, and a registry in its place is not kept waiting.
    pub fn new(environment: &Environment, suite: Suite, reference: &str) -> Refresh {
        let pause = if environment.crates_api == API {
            PAUSE
        } else {
            Duration::ZERO
        };
        Refresh {
            suite,
            reference: reference.to_string(),
            api: environment.crates_api.clone(),
            advisories: environment.advisories_url.clone(),
            count: COUNT,
            today: today(),
            pause,
            rounds: ROUNDS,
            known: BTreeMap::new(),
        }
    }

    fn ask<T: DeserializeOwned>(&self, question: &str) -> Result<T, String> {
        std::thread::sleep(self.pause);
        let url = format!("{}{question}", self.api);
        let answer = http::get(&url)?;
        serde_json::from_slice(&answer)
            .map_err(|error| format!("`{url}` did not answer as expected: {error}"))
    }

    /// The names of the most downloaded crates, the most downloaded first.
    ///
    /// # Errors
    ///
    /// Returns a message when the registry cannot be asked.
    pub fn top(&self) -> Result<Vec<String>, String> {
        let mut names: Vec<String> = Vec::new();
        let mut page = 1;
        loop {
            let question = format!("/crates?page={page}&per_page={PAGE}&sort=recent-downloads");
            let listing: Listing = self.ask(&question)?;
            let more = !listing.crates.is_empty();
            names.extend(listing.crates.into_iter().map(|listed| listed.name));
            if !more || names.len() >= self.count {
                names.truncate(self.count);
                return Ok(names);
            }
            page += 1;
        }
    }

    /// Every version of the crate `name` that has a version number, the
    /// newest first. The registry is asked once for each crate.
    ///
    /// # Errors
    ///
    /// Returns a message when the registry cannot be asked.
    pub fn versions(&mut self, name: &str) -> Result<Vec<(Version, Published)>, String> {
        if let Some(known) = self.known.get(name) {
            return Ok(known.clone());
        }
        let found: Versions = self.ask(&format!("/crates/{name}/versions"))?;
        let numbered = |published: Published| {
            let version = Version::parse(&published.num).ok();
            version.map(|version| (version, published))
        };
        let mut versions: Vec<_> = found.versions.into_iter().filter_map(numbered).collect();
        versions.sort_by(|one, other| other.0.cmp(&one.0));
        self.known.insert(name.to_string(), versions.clone());
        Ok(versions)
    }

    fn advisory(&self, name: &str, version: &Version) -> Option<String> {
        let directory = self.suite.home.join("advisories/crates").join(name);
        let files = archive::files(&directory);
        let against = |file: &PathBuf| {
            let text = std::fs::read_to_string(directory.join(file)).unwrap_or_default();
            vulnerable(&text, version)
        };
        let found = files.into_iter().find(against);
        found.map(|file| file.with_extension("").display().to_string())
    }

    /// Why `version` of the crate `name` does not qualify, or `None` when
    /// it does. `own` says the crate is one the suite is made of, not one
    /// that such a crate depends on.
    pub fn refusal(
        &self,
        name: &str,
        version: &Version,
        published: &Published,
        own: bool,
    ) -> Option<String> {
        let age = day(&published.created_at).map(|day| self.today - day);
        let needed = published.rust_version.as_deref();
        let reasons = [
            (own && published.yanked, "was yanked".to_string()),
            (
                own && !version.pre.is_empty(),
                "is a pre-release".to_string(),
            ),
            (
                age.is_none_or(|age| age <= COOL_DOWN),
                format!("was published less than {COOL_DOWN} days ago"),
            ),
            (
                !supports(&self.reference, needed),
                format!("needs Rust {}", needed.unwrap_or_default()),
            ),
        ];
        let refused = reasons.into_iter().find(|(applies, _)| *applies);
        refused.map(|(_, reason)| reason).or_else(|| {
            let advisory = self.advisory(name, version);
            advisory.map(|advisory| format!("has the advisory {advisory}"))
        })
    }

    /// The newest version of the crate `name` that qualifies.
    ///
    /// # Errors
    ///
    /// Returns a message when the registry cannot be asked, and when no
    /// version qualifies.
    pub fn choose(&mut self, name: &str) -> Result<String, String> {
        let versions = self.versions(name)?;
        let refused = |(version, published): &(Version, Published)| {
            let refusal = self.refusal(name, version, published, true);
            refusal.map(|reason| format!("; {} {reason}", published.num))
        };
        let chosen = versions.iter().find(|entry| refused(entry).is_none());
        chosen
            .map(|(_, published)| published.num.clone())
            .ok_or_else(|| {
                let newest = versions.first().and_then(refused);
                format!("no version qualifies{}", newest.unwrap_or_default())
            })
    }

    fn unfit(&mut self, lock: &str) -> Result<Option<(String, Version, String)>, String> {
        for (name, version) in packages(lock) {
            let versions = self.versions(&name)?;
            let found = versions.iter().find(|entry| entry.1.num == version);
            let refusal = match found {
                Some((version, published)) => self.refusal(&name, version, published, false),
                None => Some("is not in the registry".to_string()),
            };
            let version = Version::parse(&version).ok();
            if let Some((version, refusal)) = version.zip(refusal) {
                return Ok(Some((name, version, refusal)));
            }
        }
        Ok(None)
    }

    fn replace(
        &self,
        directory: &Path,
        name: &str,
        version: &Version,
        refusal: &str,
    ) -> Result<(), String> {
        let versions = self.known.get(name).cloned().unwrap_or_default();
        let fits = |(older, published): &&(Version, Published)| {
            older < version && self.refusal(name, older, published, false).is_none()
        };
        let package = format!("{name}@{version}");
        let replaced = versions.iter().filter(fits).take(OLDER).any(|(older, _)| {
            let older = older.to_string();
            let arguments = ["update", "--package", &package, "--precise", &older];
            process::run(&self.suite.cargo(directory, &arguments)).success()
        });
        replaced.then_some(()).ok_or_else(|| {
            format!("it depends on `{name}-{version}`, which {refusal}, and no older version fits")
        })
    }

    fn resolve(&mut self, directory: &Path) -> Result<String, String> {
        let file = directory.join("Cargo.lock");
        let _ = std::fs::remove_file(&file);
        let resolved = process::run(&self.suite.cargo(directory, &["generate-lockfile"]));
        if !resolved.success() {
            let said = String::from_utf8_lossy(&resolved.stderr);
            return Err(format!(
                "what it depends on cannot be resolved (status {}):\n{}",
                resolved.exit,
                said.trim()
            ));
        }
        for _ in 0..self.rounds {
            let lock = std::fs::read_to_string(&file).unwrap_or_default();
            let Some((name, version, refusal)) = self.unfit(&lock)? else {
                return Ok(lock);
            };
            self.replace(directory, &name, &version, &refusal)?;
        }
        Err(format!(
            "what it depends on still does not qualify after {} replacements",
            self.rounds
        ))
    }

    fn lock(&mut self, name: &str, progress: &mut dyn FnMut(&str)) -> Result<Locked, String> {
        let skips = self.suite.overrides.skip.iter();
        if let Some(skip) = skips.into_iter().find(|skip| skip.name == name) {
            return Err(format!("the overrides skip it: {}", skip.reason));
        }
        let mut locked = Locked {
            name: name.to_string(),
            version: self.choose(name)?,
            class: Class::Broken,
            reason: String::new(),
            quick: false,
            seconds: 0.0,
            lock: String::new(),
        };
        let directory = self.suite.unpack(&locked, progress)?;
        locked.lock = self.resolve(&directory)?;
        self.suite.complete(&locked)?;
        let expected = self.suite.expected(&locked, &directory, true);
        locked.class = expected.class;
        locked.reason = expected.reason;
        locked.seconds = expected.seconds;
        Ok(locked)
    }

    /// Writes a new lock file's contents: the most downloaded crates, each
    /// at its newest version that qualifies, with everything it depends on
    /// held to versions that qualify, and with what the reference makes of
    /// it. A crate that cannot be locked is left out, and the lock file
    /// says why. The quick tier gets the tested crates that depend on the
    /// fewest others. `progress` is told about each crate.
    ///
    /// # Errors
    ///
    /// Returns a message when the advisory database or the list of crates
    /// cannot be had.
    ///
    /// # Panics
    ///
    /// Panics when the cache directory cannot be written.
    pub fn refresh(&mut self, progress: &mut dyn FnMut(&str)) -> Result<Lock, String> {
        let home = self.suite.home.clone();
        let _lock = corpus::lock(&home.join("fetch.lock"));
        let archive = home.join("downloads/advisories.tar.gz");
        http::download(&self.advisories, &archive)?;
        let _ = std::fs::remove_dir_all(home.join("advisories"));
        archive::unpack_source(&archive, &["crates".to_string()], &home.join("advisories"))?;
        let mut lock = Lock {
            reference: self.reference.clone(),
            refreshed: date(self.today),
            crates: Vec::new(),
            left_out: Vec::new(),
        };
        for name in self.top()? {
            progress(&format!("locking {name}\n"));
            match self.lock(&name, progress) {
                Ok(locked) => lock.crates.push(locked),
                Err(reason) => lock.left_out.push(LeftOut { name, reason }),
            }
        }
        let tested = lock.crates.iter_mut();
        let mut tested: Vec<_> = tested
            .filter(|locked| locked.class == Class::Tested)
            .collect();
        tested.sort_by_key(|locked| packages(&locked.lock).len());
        for locked in tested.into_iter().take(QUICK) {
            locked.quick = true;
        }
        Ok(lock)
    }
}
