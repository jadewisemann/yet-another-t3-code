//! A turn diff split into files, with line numbers, for the review panel: the panel lists
//! the files and shows one at a time.

use crate::protocol::{DiffLineKind, diff_file_path};

#[derive(Clone, Debug, PartialEq)]
pub struct DiffRow {
    pub kind: DiffLineKind,
    /// Line numbers in the old and the new file, where the line has one.
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReviewFile {
    /// The folder the file is in when the diff covers several ("Thread folder",
    /// "Worktree fix/x · /path").
    pub workspace: Option<String>,
    pub path: String,
    pub added: usize,
    pub removed: usize,
    /// Hunk headers and lines; the file's `diff --git` and meta lines are left out.
    pub rows: Vec<DiffRow>,
}

/// Reads `@@ -12,7 +12,9 @@` as the first old and new line numbers.
fn hunk_start(line: &str) -> Option<(u32, u32)> {
    let mut parts = line.split_whitespace().skip(1);
    let old = parts.next()?.strip_prefix('-')?;
    let new = parts.next()?.strip_prefix('+')?;
    let first = |s: &str| s.split(',').next()?.parse::<u32>().ok();
    Some((first(old)?, first(new)?))
}

pub fn split_files(lines: &[(DiffLineKind, impl AsRef<str>)]) -> Vec<ReviewFile> {
    let mut files: Vec<ReviewFile> = Vec::new();
    let mut workspace: Option<String> = None;
    let (mut old, mut new) = (0u32, 0u32);
    for (kind, text) in lines {
        let text = text.as_ref();
        match kind {
            DiffLineKind::Workspace => workspace = Some(text.to_string()),
            DiffLineKind::File => files.push(ReviewFile {
                workspace: workspace.clone(),
                path: diff_file_path(text).to_string(),
                added: 0,
                removed: 0,
                rows: Vec::new(),
            }),
            DiffLineKind::Meta => {
                // A rename names the new path here when the header did not.
                if let (Some(file), Some(to)) = (files.last_mut(), text.strip_prefix("rename to "))
                {
                    file.path = to.to_string();
                }
            }
            DiffLineKind::Hunk => {
                if let Some((o, n)) = hunk_start(text) {
                    (old, new) = (o, n);
                }
                if let Some(file) = files.last_mut() {
                    file.rows.push(DiffRow {
                        kind: *kind,
                        old: None,
                        new: None,
                        text: text.to_string(),
                    });
                }
            }
            DiffLineKind::Added | DiffLineKind::Removed | DiffLineKind::Context => {
                let Some(file) = files.last_mut() else {
                    continue;
                };
                let (o, n) = match kind {
                    DiffLineKind::Added => {
                        file.added += 1;
                        new += 1;
                        (None, Some(new - 1))
                    }
                    DiffLineKind::Removed => {
                        file.removed += 1;
                        old += 1;
                        (Some(old - 1), None)
                    }
                    _ => {
                        old += 1;
                        new += 1;
                        (Some(old - 1), Some(new - 1))
                    }
                };
                file.rows.push(DiffRow {
                    kind: *kind,
                    old: o,
                    new: n,
                    text: text.to_string(),
                });
            }
        }
    }
    files
}

/// Lines added and removed over all files.
pub fn totals(files: &[ReviewFile]) -> (usize, usize) {
    files
        .iter()
        .fold((0, 0), |(a, r), f| (a + f.added, r + f.removed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::diff_lines;

    #[test]
    fn splits_and_numbers() {
        let diff = "diff --git a/src/a.rs b/src/a.rs\nindex 1..2 100644\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -10,3 +10,4 @@ fn x\n ctx\n-old\n+new\n+more\n ctx2\ndiff --git a/b.txt b/b.txt\nnew file mode 100644\n--- /dev/null\n+++ b/b.txt\n@@ -0,0 +1 @@\n+hi\n";
        let files = split_files(&diff_lines(diff));
        assert_eq!(files.len(), 2);
        let a = &files[0];
        assert_eq!((a.path.as_str(), a.added, a.removed), ("src/a.rs", 2, 1));
        let numbered: Vec<_> = a.rows.iter().map(|r| (r.old, r.new)).collect();
        assert_eq!(
            numbered,
            vec![
                (None, None),
                (Some(10), Some(10)),
                (Some(11), None),
                (None, Some(11)),
                (None, Some(12)),
                (Some(12), Some(13)),
            ]
        );
        assert_eq!(files[1].rows[1].new, Some(1));
        assert_eq!(totals(&files), (3, 1));
    }
}
