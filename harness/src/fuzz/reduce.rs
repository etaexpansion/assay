//! The reducer for Rustlantis programs. It works on the MIR form, line by
//! line: it turns calls into jumps, drops statements, and drops the
//! functions, types, and locals nothing mentions any more, for as long as the
//! program stays interesting.

use std::ops::Range;

enum Edit {
    Drop(Range<usize>),
    Replace(usize, String),
}

struct Item {
    name: String,
    lines: Range<usize>,
    function: bool,
}

fn word(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

fn mentions(line: &str, name: &str) -> bool {
    line.match_indices(name)
        .any(|(at, _)| !line[..at].ends_with(word) && !line[at + name.len()..].starts_with(word))
}

fn depths(lines: &[&str]) -> Vec<usize> {
    let mut depth = 0usize;
    let mut before = Vec::new();
    for line in lines {
        before.push(depth);
        let opened = line.matches('{').count();
        let closed = line.matches('}').count();
        depth = (depth + opened).saturating_sub(closed);
    }
    before.push(depth);
    before
}

fn items(lines: &[&str], depths: &[usize]) -> Vec<Item> {
    let mut found = Vec::new();
    for (start, line) in lines.iter().enumerate() {
        let function = line.trim().starts_with("#[custom_mir");
        if depths[start] != 0 || !(function || line.trim().starts_with("#[derive")) {
            continue;
        }
        let closes = |line: &usize| depths[line + 1] == 0 && lines[*line].contains('}');
        let last = (start + 1..lines.len()).find(closes);
        let end = last.map_or(lines.len(), |last| last + 1);
        let header = lines.get(start + 1).copied().unwrap_or_default();
        let keywords = ["struct ", "enum ", "fn "];
        let named = keywords
            .iter()
            .find_map(|keyword| header.split_once(keyword));
        let name = named.map_or("", |(_, rest)| {
            rest.split(|c| !word(c)).next().unwrap_or("")
        });
        found.push(Item {
            name: name.to_string(),
            lines: start..end,
            function,
        });
    }
    found
}

fn calls(lines: &[&str]) -> Vec<Edit> {
    let depths = depths(lines);
    let mut edits = Vec::new();
    for item in items(lines, &depths).iter().filter(|item| item.function) {
        for line in item.lines.clone() {
            let text = lines[line].trim();
            let target = text.split_once("ReturnTo(").map(|(_, rest)| rest);
            let target = target.and_then(|rest| rest.split(')').next());
            if let (3, true, Some(target)) = (depths[line], text.starts_with("Call("), target) {
                edits.push(Edit::Replace(line, format!("Goto({target})")));
            }
        }
    }
    edits
}

fn statements(lines: &[&str]) -> Vec<Edit> {
    let depths = depths(lines);
    let mut edits = Vec::new();
    for item in items(lines, &depths).iter().filter(|item| item.function) {
        let body = item.lines.clone();
        let statement = |line: &usize| depths[*line] == 3 && lines[*line].trim().ends_with(';');
        edits.extend(
            body.filter(statement)
                .map(|line| Edit::Drop(line..line + 1)),
        );
    }
    edits
}

fn unused(lines: &[&str]) -> Vec<Edit> {
    let depths = depths(lines);
    let items = items(lines, &depths);
    let mut edits = Vec::new();
    for item in &items {
        let outside = (0..lines.len()).filter(|line| !item.lines.contains(line));
        if !item.name.is_empty()
            && !outside
                .into_iter()
                .any(|line| mentions(lines[line], &item.name))
        {
            edits.push(Edit::Drop(item.lines.clone()));
        }
        for line in item.lines.clone().filter(|_| item.function) {
            let declared = lines[line].trim().strip_prefix("let ");
            let local = declared.and_then(|rest| rest.split(':').next());
            let elsewhere =
                |other: usize| other != line && mentions(lines[other], local.unwrap_or(""));
            if depths[line] == 2 && local.is_some() && !item.lines.clone().any(elsewhere) {
                edits.push(Edit::Drop(line..line + 1));
            }
        }
    }
    edits
}

fn render(lines: &[&str], edits: &[Edit], applied: &[bool]) -> String {
    let mut kept: Vec<Option<&str>> = lines.iter().copied().map(Some).collect();
    for (edit, _) in edits.iter().zip(applied).filter(|(_, applied)| **applied) {
        match edit {
            Edit::Drop(range) => kept[range.clone()].fill(None),
            Edit::Replace(line, text) => kept[*line] = kept[*line].map(|_| text.as_str()),
        }
    }
    kept.into_iter()
        .flatten()
        .flat_map(|line| [line, "\n"])
        .collect()
}

fn apply_most(lines: &[&str], edits: &[Edit], interesting: &mut dyn FnMut(&str) -> bool) -> String {
    let mut applied = vec![false; edits.len()];
    let mut size = edits.len();
    while size > 0 {
        for start in (0..edits.len()).step_by(size) {
            let end = (start + size).min(edits.len());
            let mut trial = applied.clone();
            trial[start..end].fill(true);
            if trial != applied && interesting(&render(lines, edits, &trial)) {
                applied = trial;
            }
        }
        size /= 2;
    }
    render(lines, edits, &applied)
}

/// Shrinks the MIR-form program `source` while `interesting` stays true of
/// it, and returns the smallest program found. `interesting` must be true of
/// `source` itself.
///
/// The result is a fixed point: no single call can be turned into a jump,
/// and no single statement, unused item, or unused local dropped, without
/// losing what makes it interesting.
pub fn reduce(source: &str, interesting: &mut dyn FnMut(&str) -> bool) -> String {
    let passes = [calls, statements, unused];
    let lines: Vec<&str> = source.lines().collect();
    let mut current = render(&lines, &[], &[]);
    loop {
        let before = current.len();
        for pass in passes {
            let lines: Vec<&str> = current.lines().collect();
            current = apply_most(&lines, &pass(&lines), interesting);
        }
        if current.len() == before {
            return current;
        }
    }
}
