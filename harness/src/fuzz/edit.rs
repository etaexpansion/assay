//! Small changes to a program's text, placed by parsing it.
//!
//! A typed edit changes what a program says in a way that sits near the
//! line between programs a compiler accepts and programs it rejects: a type
//! annotation becomes another type, a `mut` goes, a lifetime goes, a borrow
//! becomes a move or a move a borrow. Verdict mode puts such programs to
//! both compilers.
//!
//! A rewrite changes how a program is written and not what it does: a value
//! is passed through `black_box`, so the compiler computes at run time what
//! it would have folded, or a statement is put under a condition the
//! compiler cannot see is always true. Metamorphic mode holds the candidate
//! to doing the same thing before and after.

use std::collections::BTreeSet;

use tree_sitter::Node;

use crate::select;

use super::mutate::{nodes, parse};

/// The most rewrites one program is given at once.
pub const REWRITES: u64 = 4;

const PRIMITIVES: [&str; 8] = ["u8", "i32", "u64", "f64", "bool", "char", "&str", "()"];
const ANNOTATED: [&str; 5] = [
    "let_declaration",
    "parameter",
    "field_declaration",
    "const_item",
    "static_item",
];
const VALUES: [&str; 6] = [
    "integer_literal",
    "float_literal",
    "boolean_literal",
    "char_literal",
    "binary_expression",
    "call_expression",
];
const CONSTANT: [&str; 9] = [
    "const_item",
    "static_item",
    "const_block",
    "enum_variant",
    "array_type",
    "type_arguments",
    "attribute_item",
    "inner_attribute_item",
    "match_pattern",
];
const GUARDED: [&str; 4] = [
    "call_expression",
    "assignment_expression",
    "compound_assignment_expr",
    "macro_invocation",
];
const OPAQUE: &str = "::std::hint::black_box";

/// One stretch of a program's text and what goes in its place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    /// The byte the stretch starts at.
    pub start: usize,
    /// The byte just past its end.
    pub end: usize,
    /// The text that replaces it.
    pub text: String,
}

/// The program with `changes` made. The changes must not overlap.
pub fn apply(text: &str, changes: &[Change]) -> String {
    let mut ordered: Vec<&Change> = changes.iter().collect();
    ordered.sort_by_key(|change| change.start);
    let source = text.as_bytes();
    let mut made = Vec::with_capacity(source.len());
    let mut at = 0;
    for change in ordered {
        made.extend_from_slice(&source[at..change.start]);
        made.extend_from_slice(change.text.as_bytes());
        at = change.end;
    }
    made.extend_from_slice(&source[at..]);
    String::from_utf8_lossy(&made).into_owned()
}

/// A kind of typed edit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Edit {
    /// A type annotation becomes another type.
    Type,
    /// A `mut` is removed.
    Mut,
    /// A lifetime is removed from a reference, or elided where a type takes
    /// it as an argument.
    Lifetime,
    /// A borrow becomes a move, or an argument that is moved is borrowed.
    Borrow,
}

fn field<'tree>(node: Node<'tree>, name: &str) -> Option<Node<'tree>> {
    node.child_by_field_name(name)
}

fn through_spaces(source: &[u8], end: usize) -> usize {
    let spaces = source[end..].iter().take_while(|byte| **byte == b' ');
    end + spaces.count()
}

fn parent_kind(node: Node<'_>) -> &'static str {
    node.parent().map_or("", |parent| parent.kind())
}

/// Every typed edit `text` allows, in the order of the places they change.
/// `pick` chooses the type each annotation would become: another annotation
/// of the program, or a primitive type.
pub fn edits(text: &str, pick: u64) -> Vec<(Edit, Change)> {
    let source = text.as_bytes();
    let tree = parse(source);
    let all = nodes(&tree);
    let written = |node: Node<'_>| String::from_utf8_lossy(&source[node.byte_range()]).into_owned();
    let annotations: Vec<Node<'_>> = all
        .iter()
        .flat_map(|node| {
            let typed = ANNOTATED.contains(&node.kind());
            let own = field(*node, "type").filter(|_| typed);
            own.into_iter().chain(field(*node, "return_type"))
        })
        .collect();
    let mut types: BTreeSet<String> = annotations.iter().map(|node| written(*node)).collect();
    types.extend(PRIMITIVES.map(str::to_string));
    let mut found = Vec::new();
    for (index, node) in annotations.iter().enumerate() {
        let own = written(*node);
        let others: Vec<&String> = types.iter().filter(|other| **other != own).collect();
        let chosen = select::stable_hash(pick, &index.to_string()) % others.len() as u64;
        let change = Change {
            start: node.start_byte(),
            end: node.end_byte(),
            text: others[usize::try_from(chosen).unwrap_or_default()].clone(),
        };
        found.push((Edit::Type, change));
    }
    for node in all {
        let removed = Change {
            start: node.start_byte(),
            end: through_spaces(source, node.end_byte()),
            text: String::new(),
        };
        let replaced = |text: String| Change {
            start: node.start_byte(),
            end: node.end_byte(),
            text,
        };
        match (node.kind(), parent_kind(node)) {
            ("mutable_specifier", _) => found.push((Edit::Mut, removed)),
            ("lifetime", "reference_type") => found.push((Edit::Lifetime, removed)),
            ("lifetime", "type_arguments") if written(node) != "'_" => {
                found.push((Edit::Lifetime, replaced("'_".to_string())));
            }
            ("reference_expression", _) => {
                let value = field(node, "value").map(written);
                found.push((Edit::Borrow, replaced(value.unwrap_or_default())));
            }
            ("identifier", "arguments") => {
                found.push((Edit::Borrow, replaced(format!("&{}", written(node)))));
            }
            _ => {}
        }
    }
    found.sort_by_key(|(_, change)| change.start);
    found
}

/// `text` with one typed edit, chosen by `pick`: first the kind of edit,
/// among the kinds the program allows, then the place. `None` when the
/// program allows none.
pub fn edited(text: &str, pick: u64) -> Option<(Edit, String)> {
    let found = edits(text, pick);
    let kinds: BTreeSet<Edit> = found.iter().map(|(edit, _)| *edit).collect();
    let kinds: Vec<Edit> = kinds.into_iter().collect();
    let kind = *kinds.get(usize::try_from(pick % kinds.len().max(1) as u64).unwrap_or_default())?;
    let places = found.iter().filter(|(edit, _)| *edit == kind);
    let places: Vec<&Change> = places.map(|(_, change)| change).collect();
    let place = (pick >> 20) % places.len() as u64;
    let change = places[usize::try_from(place).unwrap_or_default()].clone();
    Some((kind, apply(text, &[change])))
}

/// A kind of rewrite.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rewrite {
    /// A value is passed through `black_box`.
    Opaque,
    /// A statement is put under `if black_box(true)`.
    Guard,
}

fn constant(node: Node<'_>) -> bool {
    let mut above = node.parent();
    while let Some(ancestor) = above {
        if CONSTANT.contains(&ancestor.kind()) {
            return true;
        }
        above = ancestor.parent();
    }
    false
}

fn operand(node: Node<'_>) -> bool {
    let is = |name: &str| node.parent().and_then(|parent| field(parent, name)) == Some(node);
    match parent_kind(node) {
        "arguments" | "binary_expression" | "return_expression" => true,
        "let_declaration" => is("value"),
        "assignment_expression" | "compound_assignment_expr" => is("right"),
        _ => false,
    }
}

fn guarded(node: Node<'_>) -> bool {
    let count = node.child_count();
    let first = node.child(0).map_or("", |child| child.kind());
    let last = node
        .child(count.saturating_sub(1))
        .map_or("", |child| child.kind());
    node.kind() == "expression_statement"
        && parent_kind(node) == "block"
        && GUARDED.contains(&first)
        && last == ";"
}

/// Every rewrite `text` allows, in the order of the places they change.
/// Rewrites of pieces that lie inside one another are all listed.
pub fn rewrites(text: &str) -> Vec<(Rewrite, Change)> {
    let source = text.as_bytes();
    let tree = parse(source);
    let mut found = Vec::new();
    for node in nodes(&tree) {
        let written = String::from_utf8_lossy(&source[node.byte_range()]);
        let replaced = |text: String| Change {
            start: node.start_byte(),
            end: node.end_byte(),
            text,
        };
        if VALUES.contains(&node.kind()) && operand(node) && !constant(node) {
            found.push((Rewrite::Opaque, replaced(format!("{OPAQUE}({written})"))));
        }
        if guarded(node) && !constant(node) {
            let guard = format!("if {OPAQUE}(true) {{ {written} }}");
            found.push((Rewrite::Guard, replaced(guard)));
        }
    }
    found.sort_by_key(|(_, change)| (change.start, change.end));
    found
}

/// `text` with up to [`REWRITES`] rewrites that do not touch one another,
/// chosen by `pick`. `None` when the program allows none.
pub fn rewritten(text: &str, pick: u64) -> Option<String> {
    let mut found: Vec<(usize, Change)> = rewrites(text)
        .into_iter()
        .map(|(_, change)| change)
        .enumerate()
        .collect();
    found.sort_by_key(|(index, _)| select::stable_hash(pick, &index.to_string()));
    let wanted = 1 + pick % REWRITES;
    let mut chosen: Vec<Change> = Vec::new();
    for (_, change) in found {
        let apart = |other: &Change| change.end <= other.start || other.end <= change.start;
        if (chosen.len() as u64) < wanted && chosen.iter().all(apart) {
            chosen.push(change);
        }
    }
    (!chosen.is_empty()).then(|| apply(text, &chosen))
}
