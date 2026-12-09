//! The Zephyr patch set a west workspace carries, and keeping a store
//! workspace on the one this release ships.
//!
//! A line's patch set (`scripts/zephyr/patches/<line>.sh` and the scripts it
//! runs) edits the west workspace: zephyr-lang-rust, the NSOS shims and so on.
//! It is idempotent and adds only what is missing. Applying it used to be a
//! step someone ran (`nros setup board`, a checkout's `just zephyr setup`), so
//! when a release grew a hunk, every existing workspace stayed on the old set
//! until a build refused.
//!
//! Each application now leaves a record in the workspace: the line, a digest
//! of the patch set that was applied, and the release that applied it. `nros
//! build` compares the digest with the one this release ships and, for the
//! store's own workspace, re-applies the set and says so.
//!
//! The store keeps one workspace per line, and every nano-ros release on that
//! host shares it. So a newer release's set is also applied under an older
//! pinned one. That is safe only while patch sets are ADDITIVE across
//! releases: a later set may add hunks but never removes or rewrites one an
//! earlier release checks for. `check-zephyr-patch-markers` holds the marker
//! lines to that rule.

// Issue 3090, user ruling 2026-12-02 (D2).

use std::path::{Path, PathBuf};

use eyre::{Result, WrapErr, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The record a workspace carries, at its top directory.
pub const RECORD_FILE: &str = ".nros-zephyr-patchset.toml";

/// What a workspace records about the patch set applied to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// The Zephyr line the set was for (`3.7`, `4.4`).
    pub line: String,
    /// [`digest`] of the set that was applied.
    pub digest: String,
    /// The nano-ros release (or checkout) that applied it, for the report.
    pub release: String,
}

/// The line's patch-set script under the nano-ros root `root`.
#[must_use]
pub fn script(root: &Path, line: &str) -> PathBuf {
    root.join("scripts/zephyr/patches")
        .join(format!("{line}.sh"))
}

/// A digest of everything a line's patch set can run: every file under
/// `scripts/zephyr/` except the OTHER lines' `patches/<line>.sh`, plus
/// `scripts/lib/zephyr-patchset.sh`. Each contributes its path relative to
/// `root` and its bytes, in sorted path order, so the digest moves exactly
/// when a script the set may run changes. It is deliberately wide: a change
/// to a script the set does not run costs one idempotent re-application,
/// while a narrow list that missed one would leave a workspace behind.
pub fn digest(root: &Path, line: &str) -> Result<String> {
    let zephyr = root.join("scripts/zephyr");
    let own = script(root, line);
    if !own.is_file() {
        bail!(
            "no Zephyr patch set for line `{line}` at {} (the lines nano-ros \
             patches: {})",
            own.display(),
            known_lines(root).join(", ")
        );
    }
    let mut files = Vec::new();
    collect(&zephyr, &mut files)?;
    let patches = zephyr.join("patches");
    files.retain(|f| {
        f.parent() != Some(patches.as_path())
            || f.extension().is_none_or(|e| e != "sh")
            || *f == own
    });
    files.push(root.join("scripts/lib/zephyr-patchset.sh"));
    files.sort();
    let mut h = Sha256::new();
    for f in &files {
        let rel = f.strip_prefix(root).unwrap_or(f);
        h.update(rel.to_string_lossy().as_bytes());
        h.update([0]);
        let bytes = std::fs::read(f).wrap_err_with(|| format!("reading {}", f.display()))?;
        h.update(bytes.len().to_le_bytes());
        h.update(&bytes);
    }
    let out = h.finalize();
    Ok(out.iter().take(8).map(|b| format!("{b:02x}")).collect())
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    for e in std::fs::read_dir(dir).wrap_err_with(|| format!("reading {}", dir.display()))? {
        let p = e?.path();
        if p.is_dir() {
            collect(&p, out)?;
        } else if p.is_file() {
            out.push(p);
        }
    }
    Ok(())
}

fn known_lines(root: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(root.join("scripts/zephyr/patches"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if p.extension()? != "sh" {
                return None;
            }
            Some(p.file_stem()?.to_string_lossy().into_owned())
        })
        .collect();
    v.sort();
    v
}

/// The record `ws` carries, if any. An unreadable or malformed record reads
/// as none, so the set is applied again rather than trusted.
#[must_use]
pub fn read_record(ws: &Path) -> Option<Record> {
    let text = std::fs::read_to_string(ws.join(RECORD_FILE)).ok()?;
    toml::from_str(&text).ok()
}

/// Write `record` into `ws`, atomically.
pub fn write_record(ws: &Path, record: &Record) -> Result<()> {
    let path = ws.join(RECORD_FILE);
    let text = format!(
        "# Written by nros: the Zephyr patch set applied to this west workspace.\n{}",
        toml::to_string(record)?
    );
    crate::atomic_file::atomic_write(&path, &text)
        .wrap_err_with(|| format!("writing {}", path.display()))
}

/// Run `root`'s patch set for `line` on the workspace `ws`, then record it.
pub fn apply(root: &Path, ws: &Path, line: &str, release: &str) -> Result<Record> {
    let digest = digest(root, line)?;
    let script = script(root, line);
    let status = crate::builder::handoff::build_tool_command("bash")
        .arg(&script)
        .arg(ws)
        .status()
        .wrap_err_with(|| format!("running {}", script.display()))?;
    if !status.success() {
        bail!(
            "the Zephyr {line} patch set ({}) exited {status} on {}",
            script.display(),
            ws.display()
        );
    }
    let record = Record {
        line: line.to_string(),
        digest,
        release: release.to_string(),
    };
    write_record(ws, &record)?;
    Ok(record)
}

/// What [`ensure`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ensured {
    /// The workspace already carries this release's set.
    Current,
    /// The set was applied; `was` is the record it replaced, if any.
    Applied { was: Option<Record>, now: Record },
}

impl Ensured {
    /// One line for the user, or `None` when nothing was done.
    #[must_use]
    pub fn report(&self, ws: &Path) -> Option<String> {
        match self {
            Ensured::Current => None,
            Ensured::Applied { was, now } => Some(match was {
                Some(w) => format!(
                    "nros: applied the Zephyr {} patch set {} to {} (it carried {}, from {}); \
                     the set only adds what is missing",
                    now.line,
                    now.digest,
                    ws.display(),
                    w.digest,
                    w.release
                ),
                None => format!(
                    "nros: applied the Zephyr {} patch set {} to {} (it recorded none); \
                     the set only adds what is missing",
                    now.line,
                    now.digest,
                    ws.display()
                ),
            }),
        }
    }
}

/// Apply `root`'s patch set for `line` to `ws` unless the workspace already
/// records this release's digest for that line.
pub fn ensure(root: &Path, ws: &Path, line: &str, release: &str) -> Result<Ensured> {
    let want = digest(root, line)?;
    let was = read_record(ws);
    if was
        .as_ref()
        .is_some_and(|r| r.line == line && r.digest == want)
    {
        return Ok(Ensured::Current);
    }
    let now = apply(root, ws, line, release)?;
    Ok(Ensured::Applied { was, now })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake nano-ros root with two lines' patch sets. The `4.4` set appends a
    /// marker to `<ws>/applied` each time it runs.
    fn fake_root() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let p = t.path();
        std::fs::create_dir_all(p.join("scripts/zephyr/patches")).unwrap();
        std::fs::create_dir_all(p.join("scripts/lib")).unwrap();
        std::fs::write(p.join("scripts/lib/zephyr-patchset.sh"), "# lib\n").unwrap();
        std::fs::write(
            p.join("scripts/zephyr/patches/4.4.sh"),
            "#!/bin/sh\necho run >> \"$1/applied\"\n",
        )
        .unwrap();
        std::fs::write(
            p.join("scripts/zephyr/patches/3.7.sh"),
            "#!/bin/sh\nexit 0\n",
        )
        .unwrap();
        std::fs::write(p.join("scripts/zephyr/helper.sh"), "# helper v1\n").unwrap();
        t
    }

    fn runs(ws: &Path) -> usize {
        std::fs::read_to_string(ws.join("applied"))
            .unwrap_or_default()
            .lines()
            .count()
    }

    #[test]
    fn a_workspace_gets_the_set_once_and_again_only_when_it_changes() {
        let root = fake_root();
        let ws = tempfile::tempdir().unwrap();
        // Nothing recorded: applied, and recorded.
        let first = ensure(root.path(), ws.path(), "4.4", "0.6.0-nros12").unwrap();
        assert!(
            matches!(first, Ensured::Applied { was: None, .. }),
            "{first:?}"
        );
        assert_eq!(runs(ws.path()), 1);
        assert!(first.report(ws.path()).unwrap().contains("recorded none"));
        // Same set: nothing to do.
        assert_eq!(
            ensure(root.path(), ws.path(), "4.4", "0.6.0-nros12").unwrap(),
            Ensured::Current
        );
        assert_eq!(runs(ws.path()), 1);
        // A script the set may run changed: applied again, naming what it had.
        std::fs::write(
            root.path().join("scripts/zephyr/helper.sh"),
            "# helper v2\n",
        )
        .unwrap();
        let again = ensure(root.path(), ws.path(), "4.4", "0.6.0-nros13").unwrap();
        let Ensured::Applied {
            was: Some(was),
            now,
        } = &again
        else {
            panic!("{again:?}");
        };
        assert_ne!(was.digest, now.digest);
        assert_eq!(was.release, "0.6.0-nros12");
        assert_eq!(runs(ws.path()), 2);
        assert!(again.report(ws.path()).unwrap().contains("0.6.0-nros12"));
    }

    #[test]
    fn another_lines_set_does_not_move_this_lines_digest() {
        let root = fake_root();
        let before = digest(root.path(), "4.4").unwrap();
        std::fs::write(
            root.path().join("scripts/zephyr/patches/3.7.sh"),
            "# changed\n",
        )
        .unwrap();
        assert_eq!(digest(root.path(), "4.4").unwrap(), before);
        assert_ne!(digest(root.path(), "3.7").unwrap(), "");
    }

    #[test]
    fn a_line_with_no_set_is_refused_by_name() {
        let root = fake_root();
        let err = format!("{:#}", digest(root.path(), "9.9").unwrap_err());
        assert!(err.contains("`9.9`") && err.contains("3.7, 4.4"), "{err}");
    }

    #[test]
    fn a_failing_set_records_nothing() {
        let root = fake_root();
        std::fs::write(
            root.path().join("scripts/zephyr/patches/4.4.sh"),
            "#!/bin/sh\nexit 3\n",
        )
        .unwrap();
        let ws = tempfile::tempdir().unwrap();
        assert!(ensure(root.path(), ws.path(), "4.4", "x").is_err());
        assert!(read_record(ws.path()).is_none());
    }
}
