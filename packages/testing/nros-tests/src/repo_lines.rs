//! The lines of the checkout's files that contain a needle, read without a
//! seek per file.
//!
//! A test that reads every tracked file from the worktree costs one disk seek
//! per file when the page cache is cold. On a spinning disk that is the whole
//! cost: `runtime_env_names` read 4744 files in 38.5 s cold and 0.51 s warm,
//! with the same 0.45 s of CPU, so it ran anywhere from a fraction of a second
//! to past nextest's 60 s timeout depending on what the host had done before.
//! A threaded `git grep` over the worktree did not change that (33.7 s cold):
//! the seeks are the cost, not the scanning.
//!
//! Git already holds the same content packed. `git grep --cached` reads the
//! blobs from the pack files, which is sequential I/O: 2.3 s cold and 0.08 s
//! warm over the same files. The index is the committed-or-staged content, so
//! the worktree's own edits are read from disk on top: every tracked file the
//! worktree has modified or deleted (`git diff --name-only`, a stat-only
//! comparison) and every untracked, non-ignored file (`git ls-files --others
//! --exclude-standard`). The result is the worktree's content, as a direct
//! read of every file would see it, and only the files that differ from the
//! index are read one at a time.

use std::{path::Path, process::Command};

/// One file's lines that contain the needle, 1-based, in file order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileLines {
    pub path: String,
    pub lines: Vec<(usize, String)>,
}

/// Every line of the files `pathspecs` selects under `root` (git pathspec
/// syntax, e.g. `*.rs`, `:(exclude)docs/`) that contains `needle`, as the
/// worktree holds them. Sorted by path. Binary files are skipped, as
/// `git grep -I` skips them.
pub fn lines_containing(
    root: &Path,
    needle: &str,
    pathspecs: &[&str],
) -> Result<Vec<FileLines>, String> {
    let on_disk = worktree_changes(root, pathspecs)?;
    let mut out: std::collections::BTreeMap<String, Vec<(usize, String)>> = Default::default();

    // The index content, from the packs. Exit 1 is "no match", not an error.
    let grep = git(root)
        .args([
            "grep", "--cached", "-z", "-n", "-I", "-F", "-e", needle, "--",
        ])
        .args(pathspecs)
        .output()
        .map_err(|e| format!("git grep: {e}"))?;
    match grep.status.code() {
        Some(0) | Some(1) => {}
        _ => {
            return Err(format!(
                "git grep --cached failed: {}",
                String::from_utf8_lossy(&grep.stderr)
            ));
        }
    }
    for record in grep.stdout.split(|b| *b == b'\n').filter(|r| !r.is_empty()) {
        let mut parts = record.splitn(3, |b| *b == 0);
        let (Some(path), Some(no), Some(text)) = (parts.next(), parts.next(), parts.next()) else {
            return Err(format!(
                "git grep: unexpected record {:?}",
                String::from_utf8_lossy(record)
            ));
        };
        let path = String::from_utf8_lossy(path).into_owned();
        if on_disk.contains(&path) {
            continue;
        }
        let no: usize = String::from_utf8_lossy(no)
            .parse()
            .map_err(|e| format!("git grep: line number in {path}: {e}"))?;
        out.entry(path)
            .or_default()
            .push((no, String::from_utf8_lossy(text).into_owned()));
    }

    // The worktree's own edits, read from disk. A deleted file reads as
    // nothing, which is what the worktree holds.
    for path in &on_disk {
        let Ok(bytes) = std::fs::read(root.join(path)) else {
            continue;
        };
        if bytes.contains(&0) {
            continue; // binary, as `-I` skips it
        }
        let text = String::from_utf8_lossy(&bytes);
        let lines: Vec<(usize, String)> = text
            .lines()
            .enumerate()
            .filter(|(_, l)| l.contains(needle))
            .map(|(i, l)| (i + 1, l.to_string()))
            .collect();
        if !lines.is_empty() {
            out.insert(path.clone(), lines);
        }
    }

    Ok(out
        .into_iter()
        .map(|(path, lines)| FileLines { path, lines })
        .collect())
}

/// The selected files whose worktree content may differ from the index:
/// modified or deleted tracked files, and untracked files that are not
/// ignored. Both lists come from stat data and the index, not from reading the
/// files.
fn worktree_changes(
    root: &Path,
    pathspecs: &[&str],
) -> Result<std::collections::BTreeSet<String>, String> {
    let mut set = std::collections::BTreeSet::new();
    for args in [
        &["diff", "--name-only", "-z", "--"][..],
        &["ls-files", "--others", "--exclude-standard", "-z", "--"][..],
    ] {
        let out = git(root)
            .args(args)
            .args(pathspecs)
            .output()
            .map_err(|e| format!("git {}: {e}", args[0]))?;
        if !out.status.success() {
            return Err(format!(
                "git {} failed: {}",
                args[0],
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        set.extend(
            out.stdout
                .split(|b| *b == 0)
                .filter(|p| !p.is_empty())
                .map(|p| String::from_utf8_lossy(p).into_owned()),
        );
    }
    Ok(set)
}

fn git(root: &Path) -> Command {
    let mut c = Command::new("git");
    c.current_dir(root);
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A repository this test builds, with the inherited git environment
    /// cleared so nothing reaches the caller's repository.
    fn repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("tempdir");
        let run = |args: &[&str]| {
            let st = git_clean(dir.path()).args(args).output().expect("git");
            assert!(
                st.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&st.stderr)
            );
        };
        run(&["init", "-q"]);
        run(&["config", "user.email", "t@example.invalid"]);
        run(&["config", "user.name", "t"]);
        std::fs::write(dir.path().join(".gitignore"), "ignored.rs\n").unwrap();
        std::fs::write(dir.path().join("committed.rs"), "a\nNEEDLE one\nb\n").unwrap();
        std::fs::write(dir.path().join("edited.rs"), "NEEDLE old\n").unwrap();
        std::fs::write(dir.path().join("deleted.rs"), "NEEDLE gone\n").unwrap();
        std::fs::write(dir.path().join("other.txt"), "NEEDLE not selected\n").unwrap();
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "base"]);
        std::fs::write(dir.path().join("edited.rs"), "x\nNEEDLE new\n").unwrap();
        std::fs::remove_file(dir.path().join("deleted.rs")).unwrap();
        std::fs::write(dir.path().join("untracked.rs"), "NEEDLE fresh\n").unwrap();
        std::fs::write(dir.path().join("ignored.rs"), "NEEDLE ignored\n").unwrap();
        dir
    }

    fn git_clean(root: &Path) -> Command {
        let mut c = git(root);
        for v in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GIT_COMMON_DIR",
            "GIT_PREFIX",
        ] {
            c.env_remove(v);
        }
        c
    }

    /// The worktree's content, not the index's: an edit is seen at its new
    /// line, a deleted file is gone, a new untracked file is seen, and an
    /// ignored one and an unselected one are not.
    #[test]
    fn the_worktree_is_what_is_read() {
        let r = repo();
        // The helper's own git calls must reach this repo, not the caller's.
        let saved: Vec<_> = ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"]
            .iter()
            .filter_map(|v| std::env::var_os(v).map(|x| (*v, x)))
            .collect();
        assert!(
            saved.is_empty(),
            "an inherited {saved:?} would point git at another repository"
        );
        let got = lines_containing(r.path(), "NEEDLE", &["*.rs"]).expect("lines");
        let want = vec![
            FileLines {
                path: "committed.rs".into(),
                lines: vec![(2, "NEEDLE one".into())],
            },
            FileLines {
                path: "edited.rs".into(),
                lines: vec![(2, "NEEDLE new".into())],
            },
            FileLines {
                path: "untracked.rs".into(),
                lines: vec![(1, "NEEDLE fresh".into())],
            },
        ];
        assert_eq!(got, want);
    }
}
