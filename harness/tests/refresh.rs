mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use assay::compiler::Compiler;
use assay::config;
use assay::crates::refresh::{self, Published, Refresh};
use assay::crates::{Class, Lock, Skip, Suite};
use assay::run::Environment;
use assay::sandbox::Kind;
use assay::scratch::Scratch;
use proptest::prelude::*;
use semver::Version;
use sha2::{Digest, Sha256};

use common::{Server, fake_docker, reference, serve, tarball, words};

const OLD: &str = "2020-01-01T00:00:00.000000Z";
const NEW: &str = "2999-01-01T00:00:00.000000Z";
const TESTED: &str = "pub fn double(number: u32) -> u32 {\n    number * 2\n}\n\n#[test]\nfn doubles() {\n    assert_eq!(double(2), 4);\n}\n";
const PLAIN: &str = "pub fn nothing() {}\n";

#[derive(Default)]
struct Registry {
    index: BTreeMap<String, Vec<String>>,
    versions: BTreeMap<String, Vec<String>>,
    packages: Vec<(String, Vec<u8>)>,
    ranked: Vec<String>,
}

impl Registry {
    fn listed(&mut self, name: &str, version: &str, created: &str, extra: &str) {
        let described = format!("{{\"num\":\"{version}\",\"created_at\":\"{created}\"{extra}}}");
        self.versions
            .entry(name.to_string())
            .or_default()
            .push(described);
    }

    fn indexed(&mut self, name: &str, version: &str, needs: &[(&str, &str)], package: &[u8]) {
        let needed = |(name, range): &(&str, &str)| {
            format!(
                "{{\"name\":\"{name}\",\"req\":\"{range}\",\"features\":[],\"optional\":false,\"default_features\":true,\"target\":null,\"kind\":\"normal\"}}"
            )
        };
        let needs: Vec<String> = needs.iter().map(needed).collect();
        let sum: String = Sha256::digest(package)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let line = format!(
            "{{\"name\":\"{name}\",\"vers\":\"{version}\",\"deps\":[{}],\"cksum\":\"{sum}\",\"features\":{{}},\"yanked\":false}}",
            needs.join(",")
        );
        self.index.entry(name.to_string()).or_default().push(line);
    }

    fn published(&mut self, name: &str, version: &str, needs: &[(&str, &str)], source: &str) {
        let mut manifest = format!(
            "[package]\nname = \"{name}\"\nversion = \"{version}\"\nedition = \"2021\"\n\n[dependencies]\n"
        );
        for (name, range) in needs {
            manifest.push_str(&format!("{name} = \"{range}\"\n"));
        }
        let files = [
            ("Cargo.toml".to_string(), manifest),
            ("src/lib.rs".to_string(), source.to_string()),
        ];
        let package = tarball(&files, &format!("{name}-{version}"));
        self.indexed(name, version, needs, &package);
        self.listed(name, version, OLD, "");
        let path = format!("/dl/{name}/{name}-{version}.crate");
        self.packages.push((path, package));
    }

    fn serve(self, advisories: &[(&str, &str)]) -> Server {
        let server = serve();
        let settings = format!(
            "{{\"dl\":\"{}/dl/{{crate}}/{{crate}}-{{version}}.crate\"}}",
            server.url
        );
        server.add("/index/config.json", settings.into_bytes());
        for (name, lines) in self.index {
            let path = format!("/index/{}/{}/{name}", &name[..2], &name[2..4]);
            server.add(&path, (lines.join("\n") + "\n").into_bytes());
        }
        for (name, versions) in self.versions {
            let answer = format!("{{\"versions\":[{}]}}", versions.join(","));
            server.add(&format!("/api/crates/{name}/versions"), answer.into_bytes());
        }
        for (path, package) in self.packages {
            server.add(&path, package);
        }
        let names: Vec<String> = self
            .ranked
            .iter()
            .map(|name| format!("{{\"name\":\"{name}\"}}"))
            .collect();
        let first = format!("{{\"crates\":[{}]}}", names.join(","));
        let page =
            |number: usize| format!("/api/crates?page={number}&per_page=100&sort=recent-downloads");
        server.add(&page(1), first.into_bytes());
        server.add(&page(2), b"{\"crates\":[]}".to_vec());
        let advisories: Vec<(String, String)> = advisories
            .iter()
            .map(|(name, text)| (name.to_string(), text.to_string()))
            .collect();
        server.add(
            "/advisories.tar.gz",
            tarball(&advisories, "advisory-db-main"),
        );
        server.add("/garbled.tar.gz", b"not an archive".to_vec());
        server
    }
}

const RANGES: &str = "```toml\n[advisory]\nid = \"RUSTSEC-2024-0001\"\npackage = \"helper\"\n\n[versions]\npatched = [\">= 1.2.0\"]\nunaffected = [\"< 1.1.0\", \"not a range\"]\n```\n\n# A flaw\n";
const INFORMATIONAL: &str = "```toml\n[advisory]\nid = \"RUSTSEC-2024-0003\"\ninformational = \"unmaintained\"\n\n[versions]\npatched = []\n```\n";
const WITHDRAWN: &str =
    "```toml\n[advisory]\nid = \"RUSTSEC-2024-0004\"\nwithdrawn = \"2024-06-01\"\n```\n";

const ADVISORIES: [(&str, &str); 5] = [
    ("crates/helper/RUSTSEC-2024-0001.md", RANGES),
    ("crates/helper/RUSTSEC-2024-0003.md", INFORMATIONAL),
    ("crates/helper/RUSTSEC-2024-0004.md", WITHDRAWN),
    ("crates/risky/RUSTSEC-2024-0002.md", "# No front matter\n"),
    ("rust/std/RUSTSEC-2024-0005.md", "# Not about a crate\n"),
];

fn registry() -> Server {
    let mut registry = Registry::default();
    let ranked = [
        "tiny", "plain", "broken", "fresh", "risky", "skipped", "ghost", "garbled", "needy",
        "lonely", "haunted", "orphan", "stranger", "oddity", "empty", "solo",
    ];
    registry.ranked = ranked.map(str::to_string).to_vec();

    registry.listed("tiny", "2.0.0-beta.1", OLD, "");
    registry.listed("tiny", "1.3.0", OLD, ",\"rust_version\":\"1.999\"");
    registry.listed("tiny", "1.2.0", NEW, "");
    registry.listed("tiny", "1.1.0", OLD, ",\"yanked\":true");
    registry.listed("tiny", "weird", OLD, "");
    registry.published("tiny", "1.0.0", &[("helper", "1")], TESTED);
    registry.versions.get_mut("tiny").unwrap()[5] = format!(
        "{{\"num\":\"1.0.0\",\"created_at\":\"{OLD}\",\"rust_version\":\"1.60\",\"yanked\":false}}"
    );

    registry.indexed("helper", "1.2.0", &[], b"never fetched");
    registry.listed("helper", "1.2.0", NEW, "");
    registry.indexed("helper", "1.1.0", &[], b"never fetched");
    registry.listed("helper", "1.1.0", OLD, "");
    registry.published("helper", "1.0.0", &[], PLAIN);

    registry.published("plain", "0.1.0", &[], PLAIN);
    registry.published("solo", "1.0.0", &[], TESTED);
    registry.published(
        "broken",
        "0.2.0",
        &[],
        "compile_error!(\"never builds\");\n",
    );
    registry.listed("fresh", "0.1.0", NEW, "");
    registry.listed("risky", "1.0.0", OLD, "");
    registry.listed("skipped", "1.0.0", OLD, "");
    registry.listed("garbled", "0.1.0", OLD, "");
    registry.packages.push((
        "/dl/garbled/garbled-0.1.0.crate".to_string(),
        b"not an archive".to_vec(),
    ));
    registry.published("needy", "1.0.0", &[("helper", "=1.2.0")], PLAIN);
    registry.published("lonely", "1.0.0", &[("missing", "1")], PLAIN);
    registry.published("haunted", "1.0.0", &[("phantom", "1")], PLAIN);
    registry.indexed("phantom", "1.0.0", &[], b"never served");
    registry.listed("phantom", "1.0.0", OLD, "");
    registry.published("orphan", "1.0.0", &[("nameless", "1")], PLAIN);
    registry.indexed("nameless", "1.0.0", &[], b"never fetched");
    registry.published("stranger", "1.0.0", &[("unlisted", "1")], PLAIN);
    registry.indexed("unlisted", "1.0.0", &[], b"never fetched");
    registry.versions.insert("unlisted".to_string(), Vec::new());
    registry.versions.insert("empty".to_string(), Vec::new());

    let server = registry.serve(&ADVISORIES);
    server.add("/api/crates/oddity/versions", b"not JSON".to_vec());
    server
}

fn environment(scratch: &Scratch, server: &Server) -> Environment {
    Environment {
        cache: scratch.path().join("cache"),
        work: scratch.path().join("work"),
        rustup: PathBuf::from("rustup"),
        home: scratch.path().join("home"),
        rustup_home: scratch.path().join("home/.rustup"),
        sandbox: Kind::Docker,
        docker: fake_docker(scratch),
        sandbox_image: "image:tag".to_string(),
        crates_url: format!("{}/dl", server.url),
        crates_index: Some(format!("sparse+{}/index/", server.url)),
        crates_api: format!("{}/api", server.url),
        advisories_url: format!("{}/advisories.tar.gz", server.url),
        ..Environment::default()
    }
}

fn refresh(environment: &Environment) -> Refresh {
    let installed = config::reference(None, Path::new("rustup")).unwrap();
    let itself = Compiler::new(&installed);
    let suite = Suite::new(environment, Lock::default(), &installed, &itself, 4);
    let mut refresh = Refresh::new(environment, suite, &config::pin().release);
    refresh.today = refresh::day("2026-12-05").unwrap();
    refresh
}

#[test]
fn a_refresh_locks_what_qualifies_and_says_why_the_rest_is_left_out() {
    let scratch = Scratch::new();
    let server = registry();
    let environment = environment(&scratch, &server);
    let mut refresh = refresh(&environment);
    assert_eq!(refresh.pause, Duration::ZERO);
    assert_eq!((refresh.count, refresh.rounds), (200, 50));
    refresh.suite.overrides.skip = vec![Skip {
        name: "skipped".to_string(),
        reason: "it hangs".to_string(),
    }];
    let mut said = String::new();
    let lock = refresh.refresh(&mut |line| said.push_str(line)).unwrap();
    assert!(
        said.starts_with("locking tiny\nfetching tiny-1.0.0\nlocking plain\n"),
        "{said}"
    );
    assert_eq!(lock.reference, config::pin().release);
    assert_eq!(lock.refreshed, "2026-12-05");

    let locked: Vec<(&str, &str, Class, bool)> = lock
        .crates
        .iter()
        .map(|locked| {
            (
                locked.name.as_str(),
                locked.version.as_str(),
                locked.class,
                locked.quick,
            )
        })
        .collect();
    assert_eq!(
        locked,
        [
            ("tiny", "1.0.0", Class::Tested, true),
            ("plain", "0.1.0", Class::BuildOnly, false),
            ("broken", "0.2.0", Class::Broken, false),
            ("solo", "1.0.0", Class::Tested, true),
        ]
    );
    let tiny = &lock.crates[0];
    assert_eq!(
        refresh::packages(&tiny.lock),
        [("helper".to_string(), "1.0.0".to_string())]
    );
    assert!(tiny.seconds > 0.0 && tiny.reason.is_empty());
    assert!(
        lock.crates[2]
            .reason
            .starts_with("`cargo build` did not finish")
    );

    let left_out: BTreeMap<&str, &str> = lock
        .left_out
        .iter()
        .map(|left| (left.name.as_str(), left.reason.as_str()))
        .collect();
    assert_eq!(left_out.len(), 12);
    assert_eq!(
        left_out["fresh"],
        "no version qualifies; 0.1.0 was published less than 7 days ago"
    );
    assert_eq!(
        left_out["risky"],
        "no version qualifies; 1.0.0 has the advisory RUSTSEC-2024-0002"
    );
    assert_eq!(left_out["skipped"], "the overrides skip it: it hangs");
    assert!(
        left_out["ghost"].starts_with("cannot download `"),
        "{}",
        left_out["ghost"]
    );
    assert!(
        left_out["garbled"].starts_with("cannot unpack `"),
        "{}",
        left_out["garbled"]
    );
    assert_eq!(
        left_out["needy"],
        "it depends on `helper-1.2.0`, which was published less than 7 days ago, and no older version fits"
    );
    assert!(
        left_out["lonely"].starts_with("what it depends on cannot be resolved (status 101):\n"),
        "{}",
        left_out["lonely"]
    );
    assert!(
        left_out["haunted"].starts_with("cannot fetch what `haunted-1.0.0` depends on"),
        "{}",
        left_out["haunted"]
    );
    assert!(
        left_out["orphan"].starts_with("cannot download `"),
        "{}",
        left_out["orphan"]
    );
    assert_eq!(
        left_out["stranger"],
        "it depends on `unlisted-1.0.0`, which is not in the registry, and no older version fits"
    );
    assert!(
        left_out["oddity"].ends_with("/api/crates/oddity/versions` did not answer as expected: expected ident at line 1 column 2"),
        "{}",
        left_out["oddity"]
    );
    assert_eq!(left_out["empty"], "no version qualifies");

    let home = &refresh.suite.home;
    assert!(
        home.join("advisories/crates/helper/RUSTSEC-2024-0001.md")
            .exists()
    );
    assert!(!home.join("advisories/rust").exists());
    assert!(home.join("src/tiny-1.0.0.complete").exists());
    let asked = |path: &str| server.hits().iter().filter(|hit| *hit == path).count();
    assert_eq!(asked("/api/crates/helper/versions"), 1);
    assert_eq!(
        asked("/api/crates?page=2&per_page=100&sort=recent-downloads"),
        1
    );

    let read: Lock = toml::from_str(&lock.to_toml()).unwrap();
    assert_eq!(read, lock);
}

#[test]
fn a_refresh_stops_when_it_cannot_start() {
    let scratch = Scratch::new();
    let server = registry();
    let environment = environment(&scratch, &server);
    let mut few = refresh(&environment);
    few.count = 1;
    few.rounds = 1;
    let lock = few.refresh(&mut |_| {}).unwrap();
    assert!(lock.crates.is_empty());
    assert_eq!(lock.left_out.len(), 1);
    assert_eq!(
        lock.left_out[0].reason,
        "what it depends on still does not qualify after 1 replacements"
    );
    assert_eq!(few.top(), Ok(vec!["tiny".to_string()]));

    let mut unlisted = refresh(&environment);
    unlisted.api = format!("{}/nowhere", server.url);
    let error = unlisted.refresh(&mut |_| {}).unwrap_err();
    assert!(error.starts_with("cannot download `"), "{error}");
    let mut unadvised = refresh(&environment);
    unadvised.advisories = format!("{}/nowhere.tar.gz", server.url);
    let error = unadvised.refresh(&mut |_| {}).unwrap_err();
    assert!(error.starts_with("cannot download `"), "{error}");
    unadvised.advisories = format!("{}/garbled.tar.gz", server.url);
    let error = unadvised.refresh(&mut |_| {}).unwrap_err();
    assert!(error.starts_with("cannot unpack `"), "{error}");

    let mut real = environment.clone();
    real.crates_api = refresh::API.to_string();
    assert_eq!(refresh(&real).pause, Duration::from_secs(1));
    assert!(refresh::today() > refresh::day("2026-01-01").unwrap());
}

fn published(version: &str, created: &str) -> Published {
    Published {
        num: version.to_string(),
        yanked: false,
        created_at: created.to_string(),
        rust_version: None,
    }
}

#[test]
fn a_version_qualifies_by_its_age_its_needs_and_its_advisories() {
    let scratch = Scratch::new();
    let server = serve();
    let refresh = refresh(&environment(&scratch, &server));
    let refusal = |published: &Published, own: bool| {
        let version = Version::parse(&published.num).unwrap();
        refresh.refusal("helper", &version, published, own)
    };
    assert_eq!(
        refusal(&published("1.0.0", "2026-11-27T23:59:59Z"), true),
        None
    );
    let young = Some("was published less than 7 days ago".to_string());
    assert_eq!(
        refusal(&published("1.0.0", "2026-11-28T00:00:00Z"), true),
        young
    );
    assert_eq!(refusal(&published("1.0.0", "soon"), false), young);
    let mut yanked = published("1.0.0", OLD);
    yanked.yanked = true;
    assert_eq!(refusal(&yanked, true), Some("was yanked".to_string()));
    assert_eq!(refusal(&yanked, false), None);
    let early = published("1.0.0-rc.1", OLD);
    assert_eq!(refusal(&early, true), Some("is a pre-release".to_string()));
    assert_eq!(refusal(&early, false), None);
    let mut demanding = published("1.0.0", OLD);
    demanding.rust_version = Some("1.200".to_string());
    assert_eq!(
        refusal(&demanding, false),
        Some("needs Rust 1.200".to_string())
    );
    demanding.rust_version = Some(config::pin().release);
    assert_eq!(refusal(&demanding, true), None);
}

#[test]
fn rust_versions_are_compared_part_by_part() {
    assert!(refresh::supports("1.100.1", None));
    assert!(refresh::supports("1.100.1", Some("1.100")));
    assert!(refresh::supports("1.100.1", Some("1.100.1")));
    assert!(refresh::supports("1.100.1", Some("1")));
    assert!(!refresh::supports("1.100.1", Some("1.100.2")));
    assert!(!refresh::supports("1.100.1", Some("1.101")));
    assert!(!refresh::supports("1.100.1", Some("nightly")));
    assert!(!refresh::supports("unknown", Some("1.0")));
}

#[test]
fn dates_are_days_since_1970() {
    assert_eq!(refresh::day("1970-01-01"), Some(0));
    assert_eq!(refresh::day("2026-12-05T10:00:00Z"), Some(20_792));
    assert_eq!(refresh::day("2024-02-29"), Some(19_782));
    assert_eq!(refresh::date(19_783), "2024-03-01");
    assert_eq!(refresh::date(-1), "1969-12-31");
    for unreadable in [
        "2026",
        "2026-12-xx",
        "2026-12345",
        "2026012345",
        "二〇二六年十二月",
    ] {
        assert_eq!(refresh::day(unreadable), None, "{unreadable}");
    }
}

#[test]
fn an_advisory_covers_the_versions_it_does_not_clear() {
    let version = |text: &str| Version::parse(text).unwrap();
    assert!(refresh::vulnerable(RANGES, &version("1.1.0")));
    assert!(refresh::vulnerable(RANGES, &version("1.1.9")));
    assert!(!refresh::vulnerable(RANGES, &version("1.0.9")));
    assert!(!refresh::vulnerable(RANGES, &version("1.2.0")));
    assert!(!refresh::vulnerable(INFORMATIONAL, &version("1.0.0")));
    assert!(!refresh::vulnerable(WITHDRAWN, &version("1.0.0")));
    assert!(refresh::vulnerable(
        "# No front matter\n",
        &version("1.0.0")
    ));
    assert!(refresh::vulnerable(
        "```toml\nunfinished",
        &version("1.0.0")
    ));
    let everything = "```toml\n[advisory]\nid = \"RUSTSEC-2024-0006\"\n```\n";
    assert!(refresh::vulnerable(everything, &version("1.0.0")));
}

#[test]
fn only_registry_packages_are_read_from_a_lock_file() {
    let lock = "version = 4\n\n[[package]]\nname = \"own\"\nversion = \"0.1.0\"\ndependencies = [\"one\"]\n\n[[package]]\nname = \"one\"\nversion = \"1.0.0\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n\n[[package]]\nname = \"two\"\nversion = \"2.0.0\"\nsource = \"sparse+https://example.invalid/index/\"\n\n[[package]]\nname = \"three\"\nversion = \"3.0.0\"\nsource = \"git+https://example.invalid/three\"\n";
    let pair = |name: &str, version: &str| (name.to_string(), version.to_string());
    assert_eq!(
        refresh::packages(lock),
        [pair("one", "1.0.0"), pair("two", "2.0.0")]
    );
    assert!(refresh::packages("not a lock file").is_empty());
    assert!(refresh::packages("version = 4\n").is_empty());
}

fn assay(arguments: &[&str], environment: &Environment) -> (Result<u8, String>, String) {
    let mut output = Vec::new();
    let status = assay::cli::run(&words(arguments), environment, &mut output);
    (status, String::from_utf8(output).unwrap())
}

#[test]
fn the_command_line_refreshes_the_lock_file() {
    let scratch = Scratch::new();
    let server = registry();
    let mut environment = environment(&scratch, &server);
    let config = common::config(&scratch, &reference(), "");
    let config = config.display().to_string();
    let bad = ["crates", "refresh", "--count=many"];
    assert_eq!(
        assay(&bad, &environment).0,
        Err("`--count` needs a number, not `many`".to_string())
    );
    let mut unadvised = environment.clone();
    unadvised.advisories_url = format!("{}/nowhere.tar.gz", server.url);
    assert!(assay(&["crates", "refresh"], &unadvised).0.is_err());

    let file = scratch.path().join("written/crates.lock.toml");
    environment.crates_lock = Some(file.clone());
    let arguments = ["crates", "refresh", "--count", "2", "--config", &config];
    let (status, said) = assay(&arguments, &environment);
    assert_eq!(status, Ok(0), "{said}");
    assert_eq!(
        said,
        format!(
            "locking tiny\nfetching tiny-1.0.0\nlocking plain\nfetching plain-0.1.0\n1 crates are tested, 1 only build, 0 are broken and 0 are left out\nwrote {}\n",
            file.display()
        )
    );
    let lock = Lock::read(&file).unwrap();
    assert_eq!(lock.crates.len(), 2);
    assert_eq!(lock.refreshed, refresh::date(refresh::today()));
    let run = [
        "run",
        "crates",
        "--tier=full",
        "--offline",
        "--config",
        &config,
    ];
    let (status, report) = assay(&run, &environment);
    assert_eq!(status, Ok(0), "{report}");
    assert!(report.contains("| crates | 3 | 0 |"), "{report}");
}

proptest! {
    #[test]
    fn a_day_survives_being_written_as_a_date(day in -700_000i64..2_900_000) {
        let date = refresh::date(day);
        prop_assert_eq!(date.len(), 10);
        prop_assert_eq!(refresh::day(&date), Some(day));
        prop_assert!(refresh::date(day + 1) > date);
    }

    #[test]
    fn a_reference_supports_the_versions_up_to_its_own(
        reference in (0u64..3, 0u64..120, 0u64..5),
        needed in (0u64..3, 0u64..120, 0u64..5),
        short in any::<bool>(),
    ) {
        let written = |(major, minor, patch): (u64, u64, u64)| format!("{major}.{minor}.{patch}");
        let (needed, text) = if short {
            ((needed.0, needed.1, 0), format!("{}.{}", needed.0, needed.1))
        } else {
            (needed, written(needed))
        };
        prop_assert_eq!(
            refresh::supports(&written(reference), Some(&text)),
            needed <= reference
        );
    }

    #[test]
    fn a_patched_range_clears_the_versions_inside_it(
        fixed in (0u64..4, 0u64..4, 0u64..4),
        version in (0u64..4, 0u64..4, 0u64..4),
    ) {
        let advisory = format!(
            "```toml\n[advisory]\nid = \"RUSTSEC-2024-0007\"\n\n[versions]\npatched = [\">= {}.{}.{}\"]\n```\n",
            fixed.0, fixed.1, fixed.2
        );
        let found = Version::new(version.0, version.1, version.2);
        prop_assert_eq!(refresh::vulnerable(&advisory, &found), version < fixed);
    }

    #[test]
    fn every_registry_package_of_a_lock_file_is_found(
        packages in prop::collection::vec(("[a-z]{1,8}", 0u64..9, any::<bool>()), 0..6),
    ) {
        let mut lock = "version = 4\n".to_string();
        for (name, major, registry) in &packages {
            lock.push_str(&format!("\n[[package]]\nname = \"{name}\"\nversion = \"{major}.0.0\"\n"));
            if *registry {
                lock.push_str("source = \"registry+https://github.com/rust-lang/crates.io-index\"\n");
            }
        }
        let expected: Vec<(String, String)> = packages
            .iter()
            .filter(|package| package.2)
            .map(|(name, major, _)| (name.clone(), format!("{major}.0.0")))
            .collect();
        prop_assert_eq!(refresh::packages(&lock), expected);
    }
}
