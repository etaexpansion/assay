mod common;

use assay::patch::{self, FilePatch, Hunk, Line};
use proptest::prelude::*;

use common::files;

const EXAMPLE: &str = "Removes the assertion on the compiler's message.

diff --git a/src/one.txt b/src/one.txt
index 1111111..2222222 100644
--- a/src/one.txt\t2026-01-01
+++ b/src/one.txt\t2026-01-02
@@ -1,3 +1,3 @@ fn context()
 first
-second
+SECOND
 third
@@ -5 +5,2 @@
 fifth
+sixth
\\ No newline at end of file
trailing text that is not part of the hunk
--- /dev/null
+++ b/made.txt
@@ -0,0 +1,2 @@
+new
+file
--- a/gone.txt
+++ /dev/null
@@ -1 +0,0 @@
-going
--- a/old-name.txt
+++ b/new-name.txt
@@ -1 +1 @@
-before
+after
";

#[test]
fn a_patch_is_read() {
    let files = patch::parse(EXAMPLE).unwrap();
    assert_eq!(files.len(), 4);
    assert_eq!(files[0].old.as_deref(), Some("src/one.txt"));
    assert_eq!(files[0].new.as_deref(), Some("src/one.txt"));
    assert_eq!(
        files[0].hunks,
        [
            Hunk {
                start: 1,
                lines: vec![
                    (Line::Context, "first\n".to_string()),
                    (Line::Removed, "second\n".to_string()),
                    (Line::Added, "SECOND\n".to_string()),
                    (Line::Context, "third\n".to_string()),
                ],
            },
            Hunk {
                start: 5,
                lines: vec![
                    (Line::Context, "fifth\n".to_string()),
                    (Line::Added, "sixth".to_string()),
                ],
            },
        ]
    );
    assert_eq!(
        (files[1].old.as_deref(), files[1].new.as_deref()),
        (None, Some("made.txt"))
    );
    assert_eq!(
        (files[2].old.as_deref(), files[2].new.as_deref()),
        (Some("gone.txt"), None)
    );
    assert!(
        patch::parse("no patch here\n--- not a header\n")
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        patch::parse("@@ -1 +1 @@\n").unwrap_err(),
        "the hunk `@@ -1 +1 @@` names no file"
    );
    assert_eq!(
        patch::parse("--- a/x\n+++ b/x\n@@ -one +1 @@\n").unwrap_err(),
        "`@@ -one +1 @@` is not a hunk header"
    );
    let stray =
        patch::parse("--- a/x\n+++ b/x\n\\ nothing to attach to\n@@ -1 +1 @@\n\\ still nothing\n");
    assert!(stray.unwrap()[0].hunks[0].lines.is_empty());
}

#[test]
fn a_patch_changes_creates_deletes_and_renames() {
    let tree = files(&[
        ("src/one.txt", "first\nsecond\nthird\nfourth\nfifth\n"),
        ("gone.txt", "going\n"),
        ("old-name.txt", "before\n"),
    ]);
    let touched = patch::apply_in(tree.path(), EXAMPLE).unwrap();
    assert_eq!(
        touched,
        ["src/one.txt", "made.txt", "gone.txt", "old-name.txt"]
    );
    let read = |name: &str| std::fs::read_to_string(tree.path().join(name)).unwrap();
    assert_eq!(
        read("src/one.txt"),
        "first\nSECOND\nthird\nfourth\nfifth\nsixth"
    );
    assert_eq!(read("made.txt"), "new\nfile\n");
    assert_eq!(read("new-name.txt"), "after\n");
    assert!(!tree.path().join("gone.txt").exists());
    assert!(!tree.path().join("old-name.txt").exists());
}

#[test]
fn a_patch_that_does_not_fit_is_refused() {
    let tree = files(&[("src/one.txt", "first\nsecond changed\nthird\n")]);
    assert_eq!(
        patch::apply_in(tree.path(), EXAMPLE).unwrap_err(),
        "`src/one.txt`: line 2 is not `second`"
    );
    let short = files(&[("src/one.txt", "first\n")]);
    assert_eq!(
        patch::apply_in(short.path(), EXAMPLE).unwrap_err(),
        "`src/one.txt`: line 2 is not `second`"
    );
    let empty = files(&[]);
    let missing = patch::apply_in(empty.path(), EXAMPLE).unwrap_err();
    assert!(
        missing.starts_with("cannot read `src/one.txt`: "),
        "{missing}"
    );
    assert!(patch::apply_in(empty.path(), "@@ -1 +1 @@\n").is_err());
}

fn diff(old: &[String], new: &[String], context: usize) -> String {
    let mut table = vec![vec![0usize; new.len() + 1]; old.len() + 1];
    for left in (0..old.len()).rev() {
        for right in (0..new.len()).rev() {
            table[left][right] = if old[left] == new[right] {
                table[left + 1][right + 1] + 1
            } else {
                table[left + 1][right].max(table[left][right + 1])
            };
        }
    }
    let mut script = Vec::new();
    let (mut left, mut right) = (0, 0);
    while left < old.len() || right < new.len() {
        if left < old.len() && right < new.len() && old[left] == new[right] {
            script.push((' ', old[left].clone(), left));
            left += 1;
            right += 1;
        } else if right < new.len()
            && (left == old.len() || table[left][right + 1] >= table[left + 1][right])
        {
            script.push(('+', new[right].clone(), left));
            right += 1;
        } else {
            script.push(('-', old[left].clone(), left));
            left += 1;
        }
    }
    let changed: Vec<usize> = (0..script.len())
        .filter(|index| script[*index].0 != ' ')
        .collect();
    let mut text = String::from("--- a/file\n+++ b/file\n");
    let mut index = 0;
    while index < changed.len() {
        let first = changed[index].saturating_sub(context);
        let mut last = changed[index];
        while index + 1 < changed.len() && changed[index + 1] <= last + 2 * context + 1 {
            index += 1;
            last = changed[index];
        }
        let end = (last + context + 1).min(script.len());
        text += &format!("@@ -{} +0 @@\n", script[first].2 + 1);
        for (kind, line, _) in &script[first..end] {
            text += &format!("{kind}{line}");
            if !line.ends_with('\n') {
                text += "\n\\ No newline at end of file\n";
            }
        }
        index += 1;
    }
    text
}

fn lines(text: &str) -> Vec<String> {
    text.split_inclusive('\n').map(str::to_string).collect()
}

fn document() -> impl Strategy<Value = String> {
    (proptest::collection::vec("[ab]{0,2}", 0..12), any::<bool>()).prop_map(|(lines, closed)| {
        let mut text = lines.join("\n");
        if closed && !text.is_empty() {
            text.push('\n');
        }
        text
    })
}

proptest! {
    #[test]
    fn applying_a_difference_gives_the_new_text(old in document(), new in document(), context in 0usize..4) {
        let text = diff(&lines(&old), &lines(&new), context);
        let files = patch::parse(&text).unwrap();
        prop_assert_eq!(files.len(), 1);
        prop_assert_eq!(patch::apply(&old, &files[0]), Ok(new));
    }

    #[test]
    fn a_changed_line_the_patch_expects_is_noticed(old in document(), new in document(), at in any::<prop::sample::Index>()) {
        let text = diff(&lines(&old), &lines(&new), 3);
        let file: FilePatch = patch::parse(&text).unwrap().remove(0);
        let expected: Vec<usize> = file
            .hunks
            .iter()
            .flat_map(|hunk| {
                let kept = hunk.lines.iter().filter(|(kind, _)| *kind != Line::Added);
                (hunk.start - 1..).zip(kept).map(|(line, _)| line)
            })
            .collect();
        prop_assume!(!expected.is_empty());
        let target = expected[at.index(expected.len())];
        let mut changed = lines(&old);
        changed[target] = format!("changed {}", changed[target]);
        prop_assert!(patch::apply(&changed.concat(), &file).is_err());
    }
}
