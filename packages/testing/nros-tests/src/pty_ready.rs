//! Readiness of the processes a serial test wires together: a `socat` PTY
//! bridge, and the agent or router that opens one end of it.
//!
//! GitHub #7539. Each of these used to be a fixed sleep after the spawn
//! ("give the Agent time to open PTYs"), so on a slow host the emulated board
//! talked to a port nobody had open yet. Nothing reported it: the board's
//! requests went unanswered, each one ran into its own timeout, and the test
//! failed a minute later saying the board never published. A process that
//! holds a device has an open descriptor for it, so the wait asks
//! `/proc/<pid>/fd` instead of guessing.
//!
//! Outside Linux there is no `/proc/<pid>/fd` to ask, so the waits fall back
//! to the sleep they replace and say so in their doc.

use std::{
    path::{Path, PathBuf},
    process::Child,
    time::{Duration, Instant},
};

use crate::TestError;

/// How often the waits look again.
const POLL: Duration = Duration::from_millis(20);

/// Wait until `child` holds every device `ptys` names, or fail saying which
/// one it never opened, or that it exited first.
///
/// Each of `ptys` is the symlink `socat` made (`link=`), and it is resolved
/// to the `/dev/pts/N` it points at. `what` names the process in the error.
///
/// Off Linux this sleeps 500 ms, the guess it replaces.
pub fn wait_until_holds(
    child: &mut Child,
    ptys: &[&Path],
    what: &str,
    timeout: Duration,
) -> Result<(), TestError> {
    #[cfg(target_os = "linux")]
    {
        let devices: Vec<PathBuf> = ptys
            .iter()
            .map(|p| {
                std::fs::canonicalize(p).map_err(|e| {
                    TestError::ProcessFailed(format!(
                        "{what}: cannot resolve PTY link {}: {e}",
                        p.display()
                    ))
                })
            })
            .collect::<Result<_, _>>()?;
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(status) = child.try_wait().map_err(|e| {
                TestError::ProcessFailed(format!("{what}: cannot poll the process: {e}"))
            })? {
                return Err(TestError::ProcessFailed(format!(
                    "{what} exited ({status}) before it opened {}",
                    list(&devices)
                )));
            }
            let held = open_fd_targets(child.id());
            let missing: Vec<&PathBuf> = devices.iter().filter(|d| !held.contains(d)).collect();
            if missing.is_empty() {
                return Ok(());
            }
            if Instant::now() > deadline {
                return Err(TestError::ProcessFailed(format!(
                    "{what} (pid {}) is running but did not open {} within {:?}; a board \
                     started now would talk to a port nobody reads",
                    child.id(),
                    list_refs(&missing),
                    timeout
                )));
            }
            std::thread::sleep(POLL);
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (child, ptys, what, timeout);
        std::thread::sleep(Duration::from_millis(500));
        Ok(())
    }
}

/// Wait until a `socat` PTY bridge is ready: every link in `links` exists and
/// `socat` holds a pseudo-terminal master for each, or fail saying which.
///
/// `socat` makes a link once its PTY exists, so the links alone show the
/// slaves; the masters show that `socat` itself is still there to copy bytes
/// between them.
///
/// Off Linux this waits for the links and then sleeps 100 ms, the guess it
/// replaces.
pub fn wait_until_bridge_ready(
    socat: &mut Child,
    links: &[&Path],
    timeout: Duration,
) -> Result<(), TestError> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = socat
            .try_wait()
            .map_err(|e| TestError::ProcessFailed(format!("socat: cannot poll the process: {e}")))?
        {
            return Err(TestError::ProcessFailed(format!(
                "socat exited ({status}) before it bridged {}",
                list_paths(links)
            )));
        }
        let links_made = links.iter().all(|l| l.exists());
        #[cfg(target_os = "linux")]
        let ready = links_made && pty_masters_held(socat.id()) >= links.len();
        #[cfg(not(target_os = "linux"))]
        let ready = links_made;
        if ready {
            #[cfg(not(target_os = "linux"))]
            std::thread::sleep(Duration::from_millis(100));
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err(TestError::ProcessFailed(format!(
                "socat (pid {}) did not bridge {} within {:?} (links made: {links_made})",
                socat.id(),
                list_paths(links),
                timeout
            )));
        }
        std::thread::sleep(POLL);
    }
}

/// One line for a failure message: whether `child` is alive and which of
/// `ptys` it holds. What the next red needs to tell a deaf agent from a dead
/// bridge.
pub fn describe(child: &mut Child, ptys: &[&Path], what: &str) -> String {
    let alive = match child.try_wait() {
        Ok(None) => "running".to_string(),
        Ok(Some(status)) => format!("exited ({status})"),
        Err(e) => format!("unknown ({e})"),
    };
    #[cfg(target_os = "linux")]
    {
        let held = open_fd_targets(child.id());
        let holds: Vec<String> = ptys
            .iter()
            .map(|p| {
                let yes = std::fs::canonicalize(p).is_ok_and(|d| held.contains(&d));
                format!("{}: {}", p.display(), if yes { "open" } else { "not open" })
            })
            .collect();
        format!(
            "{what} (pid {}) {alive}; {}; pty masters held: {}",
            child.id(),
            holds.join(", "),
            pty_masters_held(child.id())
        )
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = ptys;
        format!("{what} (pid {}) {alive}", child.id())
    }
}

/// What every open descriptor of `pid` points at. Empty when the process is
/// gone or `/proc` cannot be read.
#[cfg(target_os = "linux")]
fn open_fd_targets(pid: u32) -> Vec<PathBuf> {
    let Ok(dir) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
        return Vec::new();
    };
    dir.filter_map(|e| std::fs::read_link(e.ok()?.path()).ok())
        .collect()
}

/// How many pseudo-terminal masters `pid` holds (`/dev/ptmx`, which some
/// kernels report as `/dev/pts/ptmx`).
#[cfg(target_os = "linux")]
fn pty_masters_held(pid: u32) -> usize {
    open_fd_targets(pid)
        .iter()
        .filter(|t| *t == Path::new("/dev/ptmx") || *t == Path::new("/dev/pts/ptmx"))
        .count()
}

fn list(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

fn list_refs(paths: &[&PathBuf]) -> String {
    paths
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

fn list_paths(paths: &[&Path]) -> String {
    paths
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    fn socat_available() -> bool {
        Command::new("socat")
            .arg("-V")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    /// A bridge is ready only once both links exist and socat holds both
    /// masters; a process is ready only once it holds the slave. Before the
    /// consumer opens its end, the wait does not pass; after, it does.
    #[test]
    fn a_consumer_is_ready_only_once_it_holds_its_pty() {
        if !socat_available() {
            crate::unmet!("socat is not installed");
        }
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.pty");
        let b = dir.path().join("b.pty");
        let mut socat = Command::new("socat")
            .args([
                format!("pty,raw,echo=0,link={}", a.display()),
                format!("pty,raw,echo=0,link={}", b.display()),
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        wait_until_bridge_ready(&mut socat, &[&a, &b], Duration::from_secs(5))
            .expect("socat bridges its pair");

        // A process that never opens the PTY is reported, not waited out
        // forever: the error names the device.
        let mut idle = Command::new("sleep").arg("5").spawn().unwrap();
        let err = wait_until_holds(&mut idle, &[&a], "idle", Duration::from_millis(200))
            .expect_err("a process holding nothing is not ready");
        assert!(format!("{err:?}").contains("did not open"), "{err:?}");
        assert!(describe(&mut idle, &[&a], "idle").contains("not open"));
        let _ = idle.kill();

        // One that holds it (the slave on its stdin) is.
        let mut holder = Command::new("sleep")
            .arg("5")
            .stdin(std::fs::File::open(&a).unwrap())
            .spawn()
            .unwrap();
        wait_until_holds(&mut holder, &[&a], "holder", Duration::from_secs(2))
            .expect("a process holding the PTY is ready");
        assert!(describe(&mut holder, &[&a], "holder").contains(": open"));

        // One that exits first is reported as exited.
        let mut gone = Command::new("true").spawn().unwrap();
        std::thread::sleep(Duration::from_millis(100));
        let err = wait_until_holds(&mut gone, &[&a], "gone", Duration::from_secs(2))
            .expect_err("an exited process is not ready");
        assert!(format!("{err:?}").contains("exited"), "{err:?}");

        let _ = holder.kill();
        let _ = socat.kill();
        let _ = holder.wait();
        let _ = socat.wait();
    }
}
