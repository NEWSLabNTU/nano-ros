//! phase-569 W4 (RFC-0133 D7) — completion through the real shell glue.
//!
//! bash sources what `COMPLETE=bash nros` prints, exactly as the line
//! `nros completions bash` prints does, then runs the completion function it
//! registered the way bash runs it on a `<Tab>`. So the test covers the glue,
//! the binary's completion engine and the completer behind the argument.
#![cfg(unix)]

use std::{path::PathBuf, process::Command};

fn nros() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_nros"))
}

/// The SDK root this test's binary reads its board catalog from.
fn sdk_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// What bash offers for `words` with the cursor on the last one.
fn bash_complete(words: &[&str]) -> Vec<String> {
    let bin = nros();
    let dir = bin.parent().unwrap();
    let quoted: Vec<String> = words.iter().map(|w| format!("'{w}'")).collect();
    let script = format!(
        "source <(COMPLETE=bash nros)\n\
         COMP_WORDS=({words}); COMP_CWORD={cword}; COMP_TYPE=9\n\
         _clap_complete_nros nros '{cur}' '{prev}'\n\
         printf '%s\\n' \"${{COMPREPLY[@]}}\"\n",
        words = quoted.join(" "),
        cword = words.len() - 1,
        cur = words[words.len() - 1],
        prev = words[words.len() - 2],
    );
    let out = Command::new("bash")
        .arg("-c")
        .arg(script)
        .env(
            "PATH",
            format!("{}:{}", dir.display(), std::env::var("PATH").unwrap()),
        )
        .env("NROS_WORKSPACE_ROOT", sdk_root())
        .output()
        .expect("bash runs");
    assert!(
        out.status.success(),
        "bash failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::to_string)
        .filter(|l| !l.is_empty())
        .collect()
}

#[test]
fn bash_completes_board_show_with_board_keys() {
    let got = bash_complete(&["nros", "board", "show", ""]);
    assert!(
        got.iter().any(|c| c == "mps2-an385-freertos"),
        "no board key offered: {got:?}"
    );
}

#[test]
fn bash_completes_a_prefix_to_the_names_it_starts() {
    let got = bash_complete(&["nros", "rmw", "show", "zen"]);
    assert_eq!(got, ["zenoh"], "offered: {got:?}");
}

#[test]
fn the_registration_line_is_the_one_bash_sources() {
    let out = Command::new(nros())
        .args(["completions", "bash"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.lines().any(|l| l == "source <(COMPLETE=bash nros)"),
        "{text}"
    );
}

/// Every completer answers within RFC-0133 D7's budget of 100 ms a `<Tab>`,
/// run as the shell runs it, from the repo's own workspace.
///
/// Issue #6410: the budget is on the completer's own CPU time (user + system,
/// read from `wait4`'s rusage for that one child), not on wall time. Wall time
/// on a shared host measures the host: under a full `ci quick` at load 30 a
/// completion took 244 ms of wall clock and passed solo at 0.13 s. What D7
/// guards is the work a `<Tab>` costs, and CPU time is that work whatever else
/// the host runs. A completer that BLOCKS (a network call, a lock, a sleep)
/// spends no CPU, so a wall bound stays too, set where only a stall crosses it
/// (2 s, 20x the budget), never where load does.
///
/// The binary is run once first, and each completion keeps its best of three
/// tries: the first exec of a just-linked debug binary pages tens of MiB in
/// (5 s measured on a loaded host right after a build), which is the build,
/// not the completer.
#[test]
fn every_completer_answers_within_the_budget() {
    use std::{
        os::unix::process::ExitStatusExt,
        process::Stdio,
        time::{Duration, Instant},
    };

    const CPU_BUDGET: Duration = Duration::from_millis(100);
    const STALL: Duration = Duration::from_secs(2);

    /// Run one completion; (exit status, CPU time, wall time) of that child.
    // The child IS reaped, by `wait4` below, which is the only call that hands
    // back its rusage. `Child::wait` would reap it first and lose that, and
    // clippy cannot see a reap through libc.
    #[allow(clippy::zombie_processes)]
    fn run(words: &[&str]) -> (std::process::ExitStatus, Duration, Duration) {
        let start = Instant::now();
        let child = Command::new(nros())
            .env("COMPLETE", "fish")
            .env("NROS_WORKSPACE_ROOT", sdk_root())
            .current_dir(sdk_root())
            .arg("--")
            .args(words)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id() as libc::pid_t;
        let mut status: libc::c_int = 0;
        // SAFETY: an all-zero `rusage` is a valid value for wait4 to fill.
        let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
        // SAFETY: `pid` is our own unreaped child, and both out-pointers are
        // valid for the call. Reaping it here means `child` is never waited on.
        let rc = unsafe { libc::wait4(pid, &mut status, 0, &mut ru) };
        let wall = start.elapsed();
        assert_eq!(rc, pid, "wait4: {}", std::io::Error::last_os_error());
        let tv = |t: libc::timeval| {
            Duration::from_secs(t.tv_sec as u64) + Duration::from_micros(t.tv_usec as u64)
        };
        (
            std::process::ExitStatus::from_raw(status),
            tv(ru.ru_utime) + tv(ru.ru_stime),
            wall,
        )
    }

    Command::new(nros()).arg("--version").output().unwrap();
    let lines: [&[&str]; 7] = [
        &["nros", "board", "show", ""],
        &["nros", "rmw", "show", ""],
        &["nros", "knob", "show", ""],
        &["nros", "build", ""],
        &["nros", "setup", "--rmw", ""],
        &["nros", "new", "--board", ""],
        &["nros", ""],
    ];
    for words in lines {
        let (mut cpu, mut wall) = (Duration::MAX, Duration::MAX);
        for _ in 0..3 {
            let (status, c, w) = run(words);
            assert!(status.success(), "{words:?}: exited {status}");
            cpu = cpu.min(c);
            wall = wall.min(w);
        }
        assert!(
            cpu < CPU_BUDGET,
            "{words:?} used {cpu:?} of CPU, over the {CPU_BUDGET:?} budget (wall {wall:?})"
        );
        assert!(
            wall < STALL,
            "{words:?} took {wall:?} of wall time on {cpu:?} of CPU: it blocks, \
             which no CPU budget can see"
        );
    }
}
