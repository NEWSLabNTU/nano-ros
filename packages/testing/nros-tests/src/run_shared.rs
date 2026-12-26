//! A command's output, computed once per nextest RUN instead of once per test.
//!
//! nextest runs every test in its own process, so a `OnceLock` caches for ONE
//! test. The fixture-table readers (`fixtures-manifest.py coords`,
//! `west-leaves`, `fixture-groups`, `row`, …, and `nros source-stamp`) were
//! each cached that way, and about 25 tests that reach them start in the same
//! window: on a 4-core runner that is ~16 CPU-seconds of identical Python
//! parsing, which a cold or loaded CI host turned into 46–69 s per test and
//! two 60 s timeouts in the merge queue.
//!
//! [`output`] shares one answer across every test process of a run: the first
//! process to ask runs the command under an exclusive `flock` and stores what
//! it printed; the others wait on the lock and read the stored copy.
//!
//! What makes this safe to share:
//! - The scope is the run, from `NEXTEST_RUN_ID`, so nothing outlives the run
//!   and no input can move between the answer and its readers that could not
//!   already move inside one test process.
//! - The key is the whole invocation: program, arguments, working directory,
//!   the command's own env overrides, and this process's environment (less the
//!   `NEXTEST_*` names that differ per test). A test that changes any input
//!   it can see gets its own answer.
//! - Only an answer that SUCCEEDED is stored. A failure may be transient (a
//!   killed process, a full disk, a lock held elsewhere), and a stored failure
//!   would fail every test of the run that needs the answer. So a failing
//!   caller gets its own failure, and the next caller runs the command again.
//!
//! Outside nextest (`cargo test`, a single binary run by hand) there is no run
//! to share with, and [`output`] is `Command::output`.

use std::{
    collections::hash_map::DefaultHasher,
    ffi::OsString,
    hash::{Hash, Hasher},
    io,
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Output},
};

/// GitHub #7903 -- a phase of a test's fixture resolution that took longer
/// than this is reported on stderr ([`SLOW_PHASE`]), so a test that times out
/// says what it was waiting on. Two of them timed out at 60 s in a loaded
/// gate while each takes under a second alone and beside a 52-runnable load,
/// and only the fixture-resolving tests of that run stretched.
pub const SLOW_PHASE_AFTER: std::time::Duration = std::time::Duration::from_secs(5);

/// The prefix of a slow-phase line, for whoever greps a lane log for them.
pub const SLOW_PHASE: &str = "nros-tests: slow phase:";

/// Report `phase` on stderr when it took longer than [`SLOW_PHASE_AFTER`].
pub fn note_slow_phase(phase: &str, took: std::time::Duration, detail: impl FnOnce() -> String) {
    if took >= SLOW_PHASE_AFTER {
        eprintln!(
            "{SLOW_PHASE} {phase} took {:.1} s (pid {}): {}",
            took.as_secs_f64(),
            std::process::id(),
            detail()
        );
    }
}

/// The invocation, short, for a slow-phase line.
fn describe(cmd: &Command) -> String {
    let mut out = cmd.get_program().to_string_lossy().into_owned();
    for a in cmd.get_args() {
        out.push(' ');
        out.push_str(&a.to_string_lossy());
    }
    out
}

/// Run dirs older than this are a previous run's, and are removed.
const STALE_AFTER: std::time::Duration = std::time::Duration::from_secs(24 * 3600);

/// `cmd`'s output, shared with every other test process of this nextest run
/// that runs the same invocation. See the module docs.
pub fn output(cmd: &mut Command) -> io::Result<Output> {
    let Some(run) = std::env::var_os("NEXTEST_RUN_ID").filter(|v| !v.is_empty()) else {
        return cmd.output();
    };
    let base = base_dir();
    let dir = base.join(&run);
    if std::fs::create_dir_all(&dir).is_err() {
        return cmd.output();
    }
    prune_old_runs(&base, &dir);
    shared(cmd, &dir)
}

fn base_dir() -> PathBuf {
    std::env::var_os("NROS_HOST_TMPDIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("nros-tests-run-shared")
}

/// The invocation's key. `DefaultHasher::new()` has fixed keys, so every
/// process of one run (one toolchain) derives the same value.
fn key(cmd: &Command) -> String {
    let mut h = DefaultHasher::new();
    cmd.get_program().hash(&mut h);
    for a in cmd.get_args() {
        a.hash(&mut h);
    }
    cmd.get_current_dir().hash(&mut h);
    for (k, v) in cmd.get_envs() {
        (k, v).hash(&mut h);
    }
    let mut env: Vec<(OsString, OsString)> = std::env::vars_os()
        .filter(|(k, _)| !k.to_string_lossy().starts_with("NEXTEST_"))
        .collect();
    env.sort();
    env.hash(&mut h);
    format!("{:016x}", h.finish())
}

#[cfg(unix)]
fn shared(cmd: &mut Command, dir: &Path) -> io::Result<Output> {
    let key = key(cmd);
    let stored = dir.join(format!("{key}.out"));
    let Ok(lock) = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(format!("{key}.lock")))
    else {
        return cmd.output();
    };
    let holder_path = dir.join(format!("{key}.holder"));
    let Some((waited, holder)) = acquire(&lock, &holder_path) else {
        return cmd.output();
    };
    note_slow_phase("run_shared wait", waited, || {
        format!(
            "key {key} held by {} for `{}`",
            holder
                .as_deref()
                .map_or_else(|| "an unknown process".to_string(), |h| format!("pid {h}")),
            describe(cmd)
        )
    });
    let _ = std::fs::write(&holder_path, format!("{}\n", std::process::id()));
    if let Some(out) = std::fs::read(&stored).ok().and_then(|b| decode(&b)) {
        return Ok(out);
    }
    let ran = std::time::Instant::now();
    let out = cmd.output()?;
    note_slow_phase("run_shared command", ran.elapsed(), || {
        format!(
            "key {key}: `{}` (exit {:?})",
            describe(cmd),
            out.status.code()
        )
    });
    if out.status.success() {
        let tmp = dir.join(format!("{key}.{}.tmp", std::process::id()));
        if std::fs::write(&tmp, encode(&out)).is_ok() {
            let _ = std::fs::rename(&tmp, &stored);
        }
    }
    Ok(out)
}

/// Take `lock` exclusively: how long it took, and which process held it
/// when this one had to wait (GitHub #7903). The holder writes its pid to
/// `holder_path` once it has the lock; it is read BEFORE the blocking wait,
/// so a slow wait names the process it waited on. `None` when the lock cannot
/// be taken at all.
#[cfg(unix)]
fn acquire(
    lock: &std::fs::File,
    holder_path: &Path,
) -> Option<(std::time::Duration, Option<String>)> {
    use std::os::unix::io::AsRawFd;
    let start = std::time::Instant::now();
    // SAFETY: flock(2) on a descriptor the caller owns.
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        return Some((start.elapsed(), None));
    }
    let holder = std::fs::read_to_string(holder_path)
        .ok()
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty());
    // `std::fs::File::lock` would do, but it is stable since 1.89 and this
    // crate's MSRV is 1.87; the same `flock(2)` call `claim_domain` makes.
    loop {
        // SAFETY: flock(2) on a descriptor the caller owns; the kernel
        // releases it when the file is dropped, however the process ends.
        let rc = unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) };
        if rc == 0 {
            return Some((start.elapsed(), holder));
        }
        if io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            return None;
        }
    }
}

#[cfg(not(unix))]
fn shared(cmd: &mut Command, _dir: &Path) -> io::Result<Output> {
    cmd.output()
}

/// Remove this module's run dirs that are a day old: each run writes a few
/// hundred KiB, and a gate host runs many.
///
/// `base` is ALWAYS [`base_dir`], this module's own namespace, never a
/// caller's directory: pruning the parent of whatever directory a caller
/// passed would remove unrelated directories beside it. Only an entry whose
/// name is a nextest run id (a UUID) is a candidate.
fn prune_old_runs(base: &Path, this_run: &Path) {
    debug_assert_eq!(base, base_dir());
    let Ok(entries) = std::fs::read_dir(base) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p == this_run || !is_run_id(&e.file_name().to_string_lossy()) {
            continue;
        }
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > STALE_AFTER);
        if old {
            let _ = std::fs::remove_dir_all(&p);
        }
    }
}

/// `8-4-4-4-12` lowercase hex, the shape of `NEXTEST_RUN_ID`.
fn is_run_id(name: &str) -> bool {
    let groups: Vec<&str> = name.split('-').collect();
    groups.len() == 5
        && groups
            .iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(g, n)| g.len() == n && g.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// `<code>\n<stdout len>\n<stderr len>\n<stdout><stderr>`.
fn encode(out: &Output) -> Vec<u8> {
    let code = out.status.code().unwrap_or(-1);
    let mut b = format!("{code}\n{}\n{}\n", out.stdout.len(), out.stderr.len()).into_bytes();
    b.extend_from_slice(&out.stdout);
    b.extend_from_slice(&out.stderr);
    b
}

fn decode(b: &[u8]) -> Option<Output> {
    let mut rest = b;
    let mut field = || {
        let nl = rest.iter().position(|&c| c == b'\n')?;
        let v: i64 = std::str::from_utf8(&rest[..nl]).ok()?.parse().ok()?;
        rest = &rest[nl + 1..];
        Some(v)
    };
    let code = i32::try_from(field()?).ok()?;
    let (n_out, n_err) = (
        usize::try_from(field()?).ok()?,
        usize::try_from(field()?).ok()?,
    );
    if rest.len() != n_out + n_err {
        return None;
    }
    Some(Output {
        status: exit_status(code),
        stdout: rest[..n_out].to_vec(),
        stderr: rest[n_out..].to_vec(),
    })
}

#[cfg(unix)]
fn exit_status(code: i32) -> ExitStatus {
    use std::os::unix::process::ExitStatusExt;
    ExitStatus::from_raw((code & 0xff) << 8)
}

#[cfg(not(unix))]
fn exit_status(code: i32) -> ExitStatus {
    use std::os::windows::process::ExitStatusExt;
    ExitStatus::from_raw(code as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(script: &str) -> Command {
        let mut c = Command::new("sh");
        c.arg("-c").arg(script);
        c
    }

    #[test]
    fn only_a_run_id_is_a_prune_candidate() {
        assert!(is_run_id("0b4c2f7e-1d2a-4c55-9e1f-3a2b1c0d9e8f"));
        for name in [
            "p547",
            "sccache",
            ".tmpAbc123",
            "tmp4m9jnpct",
            "",
            "0b4c2f7e",
        ] {
            assert!(!is_run_id(name), "{name:?}");
        }
    }

    /// GitHub #7903 -- a process that waits on a held key learns who holds
    /// it, and the holder is recorded beside the lock once it has it.
    #[test]
    fn a_waiter_names_the_holder_and_the_holder_records_itself() {
        use std::os::unix::io::AsRawFd;
        let dir = tempfile::tempdir().unwrap();
        let open = || {
            std::fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(dir.path().join("k.lock"))
                .unwrap()
        };
        let holder_path = dir.path().join("k.holder");
        let held = open();
        // SAFETY: flock(2) on a descriptor this test owns.
        assert_eq!(unsafe { libc::flock(held.as_raw_fd(), libc::LOCK_EX) }, 0);
        std::fs::write(&holder_path, "4242\n").unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            drop(held);
        });
        let (waited, holder) = acquire(&open(), &holder_path).expect("acquired");
        release.join().unwrap();
        assert_eq!(holder.as_deref(), Some("4242"), "names the holder");
        assert!(
            waited >= std::time::Duration::from_millis(150),
            "{waited:?}"
        );
        let (_, none) = acquire(&open(), &holder_path).expect("free");
        assert_eq!(none, None, "a free lock waited on nobody");

        let script = "echo answer";
        shared(&mut sh(script), dir.path()).unwrap();
        let key = key(&sh(script));
        assert_eq!(
            std::fs::read_to_string(dir.path().join(format!("{key}.holder")))
                .unwrap()
                .trim(),
            std::process::id().to_string(),
            "the holder records its pid"
        );
    }

    #[test]
    fn a_stored_answer_round_trips_exactly() {
        let out = sh("printf 'a\\nb'; printf 'err' >&2; exit 3")
            .output()
            .unwrap();
        let back = decode(&encode(&out)).expect("decodes");
        assert_eq!(back.status.code(), Some(3));
        assert_eq!(back.stdout, b"a\nb");
        assert_eq!(back.stderr, b"err");
    }

    #[test]
    fn a_truncated_store_is_not_an_answer() {
        let out = sh("printf hello").output().unwrap();
        let b = encode(&out);
        assert!(decode(&b[..b.len() - 1]).is_none());
    }

    #[test]
    fn the_second_asker_reads_the_first_answer_and_runs_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let count = dir.path().join("ran");
        let script = format!("echo x >> {}; echo answer", count.display());
        let a = shared(&mut sh(&script), dir.path()).unwrap();
        let b = shared(&mut sh(&script), dir.path()).unwrap();
        assert_eq!(a.stdout, b"answer\n");
        assert_eq!(b.stdout, a.stdout);
        let runs = std::fs::read_to_string(&count).unwrap();
        assert_eq!(runs.lines().count(), 1, "the command ran {runs:?}");
    }

    #[test]
    fn a_different_invocation_gets_its_own_answer() {
        let dir = tempfile::tempdir().unwrap();
        let a = shared(&mut sh("echo one"), dir.path()).unwrap();
        let b = shared(&mut sh("echo two"), dir.path()).unwrap();
        let mut in_c = sh("pwd");
        in_c.current_dir("/");
        let c = shared(&mut in_c, dir.path()).unwrap();
        let mut with_env = sh("echo $NROS_RUN_SHARED_PROBE");
        with_env.env("NROS_RUN_SHARED_PROBE", "three");
        let d = shared(&mut with_env, dir.path()).unwrap();
        assert_eq!(a.stdout, b"one\n");
        assert_eq!(b.stdout, b"two\n");
        assert_eq!(c.stdout, b"/\n");
        assert_eq!(d.stdout, b"three\n");
    }

    #[test]
    fn a_failure_is_not_stored_and_the_next_caller_runs_again() {
        // A failure may be transient; storing it would fail every test of the
        // run. The first two callers fail and each runs the command; the third
        // succeeds, and only then does a fourth read a stored answer.
        let dir = tempfile::tempdir().unwrap();
        let count = dir.path().join("ran");
        let script = format!(
            "echo x >> {c}; n=$(wc -l < {c}); [ $n -ge 3 ] && echo ok && exit 0; \
             echo boom >&2; exit 2",
            c = count.display()
        );
        let runs = || std::fs::read_to_string(&count).unwrap().lines().count();
        let a = shared(&mut sh(&script), dir.path()).unwrap();
        assert_eq!(a.status.code(), Some(2));
        let b = shared(&mut sh(&script), dir.path()).unwrap();
        assert_eq!(b.status.code(), Some(2));
        assert_eq!(runs(), 2, "a failure was served from the store");
        let c = shared(&mut sh(&script), dir.path()).unwrap();
        assert_eq!(c.stdout, b"ok\n");
        let d = shared(&mut sh(&script), dir.path()).unwrap();
        assert_eq!(d.stdout, b"ok\n");
        assert_eq!(runs(), 3, "a success was not stored");
    }

    #[test]
    fn an_answer_killed_by_a_signal_is_not_stored() {
        let dir = tempfile::tempdir().unwrap();
        let out = shared(&mut sh("kill -9 $$"), dir.path()).unwrap();
        assert!(out.status.code().is_none());
        let stored: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "out"))
            .collect();
        assert!(stored.is_empty(), "stored {stored:?}");
    }
}
