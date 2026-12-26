// GitHub #7640.

//! The start/stop entry shape on the `linux` board.
//!
//! A host process owns `main` (ArduPilot SITL is the case that asked) and links
//! an image built with `[image.<id>] entry_shape = "start-stop"`. It calls only
//! `nros_app_start` and `nros_app_stop`; nano-ros runs its own sched-task
//! threads in between (RFC-0113 D1, Shape A). The fixture
//! (`fixtures/start_stop_entry_linux`, row `start_stop_entry_linux`) is a
//! talker on sched task `talk` and a listener on sched task `listen`, in one
//! image, and a C host that measures each thread of its own process over a
//! window and then stops the image.
//!
//! What this holds, against a router (in-image delivery with no router is
//! #7614):
//!
//! - the image starts, and the listener hears the talker: pub/sub works with
//!   the host never spinning (the host thread sleeps the whole window);
//! - D2.1, no busy-wait: every nano-ros thread's voluntary context switches
//!   over the window stay below [`WAKES_PER_S_BOUND`]. Measured 2026-12-24:
//!   4–10 per second per thread (the talker's 2 Hz timer, the listener's 2 Hz
//!   arrivals, the boot level's declared 500 ms cadence, the transport's own
//!   reads). The same image declaring a 1 ms `spin_period` measured 1,003 per
//!   second on the boot level, which wakes on that declared cadence, so the
//!   bound separates the two;
//! - D2.2, each sched task waits at its own priority: with real-time scheduling
//!   allowed, `nros-talk` runs SCHED_FIFO 20 and `nros-listen` SCHED_FIFO 10, as
//!   `system.toml` declares; without it the board says so and every thread is
//!   on the default policy (checked, and printed, either way);
//! - the session's transport executor thread is named `zpico_exec` (it took
//!   the boot level's name before), so each sched task's row is its own;
//! - stop joins cleanly: once `nros_app_stop` returns no nano-ros thread is
//!   alive (the sched tasks and the session's transport threads), a second stop
//!   is a no-op and a second start in the same process is refused (`-2`).
//!
//! A second image in the fixture (`host-idle`, `[image.idle]`) declares no
//! `[tasks.*]`: one listener nobody publishes to. It runs as a single
//! synthesized sched task with NO cadence, so idle it must not wake at all,
//! as the same image under the `main` shape does not. Measured 2026-12-24: 0
//! wakes on its sched-task thread in 5 s; with the 1 ms cadence it was first
//! given (issue #7648's default), 5,001.
//!
//! Run with: `cargo nextest run -p nros-tests --test linux_start_stop_entry`

use nros_tests::{
    fixtures::{RequireFixture, ZenohRouter, or_unmet, require_compile_check_bin},
    output::{
        START_STOP_HOST_ALIVE_AFTER_STOP, START_STOP_HOST_RESTART, START_STOP_HOST_START,
        START_STOP_HOST_STOPPED, START_STOP_HOST_THREAD, START_STOP_LISTENER_HEARD,
        START_STOP_TALKER_SHUTDOWN,
    },
};

/// The window, in seconds, the host measures its threads over (after a 2 s
/// settle).
const WINDOW_S: u64 = 5;
/// D2.1's bound on one nano-ros thread's voluntary context switches, per
/// second of the window: 2–5x the measured rate, and two orders of magnitude
/// under a 1 ms poll.
const WAKES_PER_S_BOUND: i64 = 20;

/// The idle task-less image's bound on its sched-task thread's wakes over the
/// whole window: a few for a stray deadline, against 5,000 at a 1 ms cadence.
const IDLE_WAKES_BOUND: i64 = 5;

struct ThreadRow {
    name: String,
    policy: i64,
    prio: i64,
    wakes: i64,
}

fn field<'a>(line: &'a str, key: &str) -> &'a str {
    line.split_whitespace()
        .find_map(|kv| kv.strip_prefix(key)?.strip_prefix('='))
        .unwrap_or_else(|| panic!("host line has no `{key}=` field: {line}"))
}

fn num(line: &str, key: &str) -> i64 {
    field(line, key)
        .parse()
        .unwrap_or_else(|e| panic!("host `{key}` is not a number ({e}): {line}"))
}

fn thread_rows(out: &str) -> Vec<ThreadRow> {
    out.lines()
        .filter(|l| l.starts_with(START_STOP_HOST_THREAD))
        .map(|l| ThreadRow {
            name: field(l, "name").trim_matches('`').to_string(),
            policy: num(l, "policy"),
            prio: num(l, "prio"),
            wakes: num(l, "wakes"),
        })
        .collect()
}

/// Run fixture host `rel` against a fresh router; its whole output.
fn run_host(rel: &str) -> String {
    let host = require_compile_check_bin("start_stop_entry_linux", rel)
        .require("the start/stop entry fixture's host");
    let router = or_unmet(ZenohRouter::start_unique());
    let domain = nros_tests::unique_ros_domain_id();
    let out = nros_tests::process::deadline_command(WINDOW_S + 30, &host)
        .arg(WINDOW_S.to_string())
        .env("NROS_LOCATOR", router.locator())
        .env("ROS_DOMAIN_ID", domain.to_string())
        .output()
        .unwrap_or_else(|e| panic!("spawn {}: {e}", host.display()));
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

#[test]
fn a_host_process_starts_and_stops_a_start_stop_image() {
    let out = run_host("host");

    let start = out
        .lines()
        .find_map(|l| l.strip_prefix(START_STOP_HOST_START))
        .unwrap_or_else(|| panic!("the host printed no start line:\n{out}"));
    assert_eq!(start.trim(), "0", "nros_app_start failed:\n{out}");

    let heard = out.matches(START_STOP_LISTENER_HEARD).count();
    assert!(
        heard >= 3,
        "the listener heard {heard} sample(s) from the talker in one start/stop image:\n{out}"
    );

    let rows = thread_rows(&out);
    // On the record for a passing run too: the per-thread figures are the D2
    // evidence.
    for l in out
        .lines()
        .filter(|l| l.starts_with(START_STOP_HOST_THREAD))
    {
        eprintln!("{l}");
    }
    // The sched tasks' threads, and the transport's executor thread, which
    // carries its own name rather than its creator's (the boot level's).
    let nros: Vec<&ThreadRow> = rows
        .iter()
        .filter(|r| r.name.starts_with("nros-") || r.name == "zpico_exec")
        .collect();
    for name in ["nros-talk", "nros-listen", "zpico_exec"] {
        assert_eq!(
            nros.iter().filter(|r| r.name == name).count(),
            1,
            "expected exactly one `{name}` thread while the image ran:\n{out}"
        );
    }
    let host_row = rows
        .iter()
        .find(|r| r.name == "host")
        .unwrap_or_else(|| panic!("no row for the host's own thread:\n{out}"));
    assert!(
        host_row.wakes <= 2,
        "the host thread woke {} times in the window: it should only sleep, never spin:\n{out}",
        host_row.wakes
    );

    // D2.1.
    let bound = WAKES_PER_S_BOUND * WINDOW_S as i64;
    for r in &nros {
        assert!(
            r.wakes <= bound,
            "`{}` woke {} times in {WINDOW_S} s (bound {bound}): a nano-ros thread is \
             polling:\n{out}",
            r.name,
            r.wakes
        );
    }

    // D2.2.
    let refused = out.contains("SCHED_FIFO is REFUSED");
    for (name, declared) in [("nros-talk", 20), ("nros-listen", 10)] {
        if refused {
            assert!(
                nros.iter()
                    .filter(|r| r.name == name)
                    .all(|r| r.policy == 0),
                "real-time scheduling was refused, yet `{name}` is not on the default \
                 policy:\n{out}"
            );
        } else {
            assert!(
                nros.iter()
                    .any(|r| r.name == name && r.policy == 1 && r.prio == declared),
                "`{name}` is not at SCHED_FIFO {declared}, as system.toml declares:\n{out}"
            );
        }
    }
    if refused {
        eprintln!(
            "note: real-time scheduling is not allowed for this process; the priority check \
             asserted the board's refusal (grant CAP_SYS_NICE or RLIMIT_RTPRIO to see \
             SCHED_FIFO 20/10)"
        );
    }

    assert!(
        out.contains(START_STOP_HOST_STOPPED),
        "nros_app_stop did not return:\n{out}"
    );
    // GitHub #7659 -- the stop is a clean shutdown: the talker's `on_shutdown`
    // runs, census feature and all.
    assert!(
        out.contains(START_STOP_TALKER_SHUTDOWN),
        "nros_app_stop returned, but the talker's on_shutdown never ran:\n{out}"
    );
    let restart = out
        .lines()
        .find_map(|l| l.strip_prefix(START_STOP_HOST_RESTART))
        .unwrap_or_else(|| panic!("the host printed no second-start line:\n{out}"));
    assert_eq!(
        restart.trim(),
        "-2",
        "a second start in one process must be refused:\n{out}"
    );
    let alive: Vec<&str> = out
        .lines()
        .filter_map(|l| l.strip_prefix(START_STOP_HOST_ALIVE_AFTER_STOP))
        .filter(|n| *n != "`host`")
        .collect();
    assert!(
        alive.is_empty(),
        "threads still alive after nros_app_stop returned: {alive:?}\n{out}"
    );
}

#[test]
fn an_idle_task_less_start_stop_image_does_not_wake() {
    let out = run_host("host-idle");
    let start = out
        .lines()
        .find_map(|l| l.strip_prefix(START_STOP_HOST_START))
        .unwrap_or_else(|| panic!("the host printed no start line:\n{out}"));
    assert_eq!(start.trim(), "0", "nros_app_start failed:\n{out}");
    for l in out
        .lines()
        .filter(|l| l.starts_with(START_STOP_HOST_THREAD))
    {
        eprintln!("{l}");
    }
    let rows = thread_rows(&out);
    let tasks: Vec<&ThreadRow> = rows.iter().filter(|r| r.name == "nros-default").collect();
    assert_eq!(
        tasks.len(),
        1,
        "expected exactly one `nros-default` sched-task thread (the transport's executor \
         thread is `zpico_exec`):\n{out}"
    );
    let task = tasks[0];
    assert!(
        task.wakes <= IDLE_WAKES_BOUND,
        "the idle task-less image's sched task woke {} times in {WINDOW_S} s (bound \
         {IDLE_WAKES_BOUND}): it carries a cadence it never declared:\n{out}",
        task.wakes
    );
    assert!(
        out.contains(START_STOP_HOST_STOPPED),
        "nros_app_stop did not return:\n{out}"
    );
    let alive: Vec<&str> = out
        .lines()
        .filter_map(|l| l.strip_prefix(START_STOP_HOST_ALIVE_AFTER_STOP))
        .filter(|n| n.starts_with("`nros"))
        .collect();
    assert!(
        alive.is_empty(),
        "threads still alive after nros_app_stop returned: {alive:?}\n{out}"
    );
}
