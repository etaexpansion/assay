//! Reports on a run: for people, for machines, and for CI test views.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

use crate::baseline::Comparison;
use crate::outcome::{Outcome, Record};

/// The number of results with each outcome, per suite.
pub fn counts(records: &[Record]) -> BTreeMap<String, [usize; 7]> {
    let mut counts: BTreeMap<String, [usize; 7]> = BTreeMap::new();
    for record in records {
        counts.entry(record.suite.clone()).or_default()[record.outcome as usize] += 1;
    }
    counts
}

/// A Markdown table of outcomes per suite.
pub fn table(records: &[Record]) -> String {
    let names: Vec<&str> = Outcome::ALL.iter().map(|outcome| outcome.name()).collect();
    let mut table = format!("| suite | {} |\n", names.join(" | "));
    table.push_str(&format!("|---|{}\n", "---:|".repeat(names.len())));
    for (suite, row) in counts(records) {
        let cells: Vec<String> = row.iter().map(usize::to_string).collect();
        let _ = writeln!(table, "| {suite} | {} |", cells.join(" | "));
    }
    table
}

fn entry(record: &Record) -> String {
    let mut entry = format!(
        "{} {}\n",
        record.outcome.name().to_uppercase(),
        record.key()
    );
    for line in record.detail.lines() {
        let _ = writeln!(entry, "    {line}");
    }
    if !record.command.is_empty() {
        let _ = writeln!(entry, "    reproduce: {}", record.command);
    }
    entry
}

/// The one-line progress note for a result, or nothing for a pass or skip.
pub fn progress(record: &Record) -> String {
    if record.outcome == Outcome::Pass || record.outcome == Outcome::Skip {
        String::new()
    } else {
        format!("{} {}\n", record.outcome.name(), record.key())
    }
}

/// The report printed at the end of a run.
pub fn summary(records: &[Record], comparison: &Comparison) -> String {
    let mut report = String::new();
    let sections = [
        ("Regressions", &comparison.regressions),
        ("Harness errors", &comparison.infra),
    ];
    for (title, list) in sections {
        if !list.is_empty() {
            let _ = writeln!(report, "{title}:\n");
            for record in list {
                report.push_str(&entry(record));
            }
            report.push('\n');
        }
    }
    if !comparison.fixed.is_empty() {
        report.push_str("Passing now, and listed in the baseline as failing:\n\n");
        for record in &comparison.fixed {
            let _ = writeln!(report, "    {}", record.key());
        }
        report.push_str("\nTighten the baseline with `assay baseline update`.\n\n");
    }
    report.push_str(&table(records));
    let _ = writeln!(
        report,
        "\n{} regressions, {} known failures, {} fixed, {} harness errors",
        comparison.regressions.len(),
        comparison.known.len(),
        comparison.fixed.len(),
        comparison.infra.len()
    );
    report
}

/// Results as JSON lines.
pub fn to_jsonl(records: &[Record]) -> String {
    records
        .iter()
        .map(|record| serde_json::to_string(record).expect("a record is valid JSON") + "\n")
        .collect()
}

/// Reads results from JSON lines.
///
/// # Errors
///
/// Returns a message naming the first line that is not a result.
pub fn from_jsonl(text: &str) -> Result<Vec<Record>, String> {
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            serde_json::from_str(line).map_err(|error| format!("`{line}` is not a result: {error}"))
        })
        .collect()
}

/// Reads every `.jsonl` file in a directory, in name order. A single file
/// is read as it is.
///
/// # Errors
///
/// Returns a message when the path cannot be read or holds a line that is
/// not a result.
pub fn read(path: &Path) -> Result<Vec<Record>, String> {
    let unreadable = |error| format!("cannot read `{}`: {error}", path.display());
    if let Ok(text) = std::fs::read_to_string(path) {
        return from_jsonl(&text);
    }
    let mut files: Vec<_> = std::fs::read_dir(path)
        .map_err(unreadable)?
        .flatten()
        .map(|entry| entry.path())
        .filter(|file| {
            file.extension()
                .is_some_and(|extension| extension == "jsonl")
        })
        .collect();
    files.sort();
    let mut records = Vec::new();
    for file in files {
        records.extend(from_jsonl(
            &std::fs::read_to_string(file).unwrap_or_default(),
        )?);
    }
    Ok(records)
}

fn escape(text: &str) -> String {
    text.chars()
        .map(|character| match character {
            '&' => "&amp;".to_string(),
            '<' => "&lt;".to_string(),
            '>' => "&gt;".to_string(),
            '"' => "&quot;".to_string(),
            '\n' | '\t' => character.to_string(),
            control if control.is_control() => "?".to_string(),
            other => other.to_string(),
        })
        .collect()
}

/// Results as JUnit XML, one test suite per suite.
pub fn junit(records: &[Record]) -> String {
    let mut xml = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<testsuites>\n");
    for (suite, row) in counts(records) {
        let of = |outcome: Outcome| row[outcome as usize];
        let failures =
            of(Outcome::Fail) + of(Outcome::Crash) + of(Outcome::Timeout) + of(Outcome::Flaky);
        let members = records.iter().filter(|record| record.suite == suite);
        let time: f64 = members.clone().map(|record| record.seconds).sum();
        let _ = writeln!(
            xml,
            "  <testsuite name=\"{}\" tests=\"{}\" failures=\"{failures}\" errors=\"{}\" skipped=\"{}\" time=\"{time:.3}\">",
            escape(&suite),
            row.iter().sum::<usize>(),
            of(Outcome::Infra),
            of(Outcome::Skip),
        );
        for record in members {
            let _ = write!(
                xml,
                "    <testcase classname=\"{}\" name=\"{}\" time=\"{:.3}\"",
                escape(&suite),
                escape(&record.key()),
                record.seconds
            );
            let body = escape(&format!("{}\n{}", record.detail, record.command));
            let element = match record.outcome {
                Outcome::Pass => None,
                Outcome::Skip => Some("skipped"),
                Outcome::Infra => Some("error"),
                _ => Some("failure"),
            };
            match element {
                None => xml.push_str("/>\n"),
                Some(element) => {
                    let _ = writeln!(
                        xml,
                        ">\n      <{element} message=\"{}\">{body}</{element}>\n    </testcase>",
                        record.outcome.name()
                    );
                }
            }
        }
        xml.push_str("  </testsuite>\n");
    }
    xml.push_str("</testsuites>\n");
    xml
}

/// A Markdown summary of a run, for a pull request or a CI job page.
pub fn markdown(records: &[Record], comparison: &Comparison) -> String {
    let mut text = String::from("## Assay results\n\n");
    text.push_str(&table(records));
    let sections = [
        ("Regressions", &comparison.regressions),
        ("Harness errors", &comparison.infra),
        ("Fixed", &comparison.fixed),
    ];
    for (title, list) in sections {
        if !list.is_empty() {
            let _ = writeln!(text, "\n### {title}\n");
            for record in list {
                let _ = writeln!(text, "- `{}`: {}", record.key(), record.outcome.name());
            }
        }
    }
    text
}
