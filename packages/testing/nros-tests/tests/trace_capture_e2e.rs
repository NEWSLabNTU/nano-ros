//! The callback trace, captured and decoded (GitHub #7073's acceptance).
//!
//! One image, `packages/testing/fixtures/trace-capture`: a 1 s timer whose
//! callback publishes, emits application marker 3 (its argument is the tick
//! number), then logs. It is built with `trace.callbacks` on, so it links the
//! timestamped trace ring and streams it to a host file:
//! - on FreeRTOS on POSIX, a host process, to the file `NROS_TRACE_OUT` names;
//! - on MPS3-AN536 under QEMU, over semihosting, to the file the
//!   `nros-trace=<path>` guest argument names (the argument `nros run --trace`
//!   adds, from the same helper).
//!
//! Each test runs the prebuilt image, then decodes the capture with the
//! in-tree CLI's `nros trace show --json`, and asserts the decoded SEQUENCE:
//! the timer registers once, under its name, before anything runs; then every
//! tick is start, marker 3, end, in that order, with the marker's argument
//! counting 1, 2, 3, …; nothing is lost; every run has a duration. A capture
//! that only exists, or only holds events, passes none of that.
//!
//! The third test reads the ring out of guest memory instead
//! (`nros run --trace-from memory`), on an image whose ring holds 8 records:
//! with a short poll period the reader keeps up and the sequence is whole;
//! with a period the ring outruns, the capture states exactly what it lost,
//! and `written = recorded + lost` holds.

use nros_tests::{
    fixtures::{
        ManagedProcess, QemuProcess, RequireFixture, ZenohRouter, build_trace_capture_an536,
        build_trace_capture_an536_small_ring, build_trace_capture_freertos_posix, freertos,
        is_qemu_available, or_unmet,
    },
    matrix::PlatformId,
    wait_for_port,
};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

/// The application marker the fixture's callback emits after each publish.
const EGRESS_MARKER: u64 = 3;
/// Ticks a run must capture, at least.
const TICKS: usize = 3;
/// The fixture's timer, as the executor names it in the trace: by period
/// (the decoded name of a 1 s timer).
const TIMER: &str = "timer@1000000us";

/// A per-test directory for the capture, under the build tree.
fn capture_path(name: &str) -> PathBuf {
    let dir = nros_tests::project_root()
        .join("build/test-output/trace-capture")
        .join(name);
    std::fs::create_dir_all(&dir).expect("create the capture directory");
    let file = dir.join("capture.trace");
    let _ = std::fs::remove_file(&file);
    file
}

/// `nros trace show --json <file>`, parsed.
fn decode(file: &Path) -> Value {
    let nros = nros_tests::run::nros_cli_path().require("the in-tree `nros` CLI");
    let out = Command::new(&nros)
        .args(["trace", "show", "--json"])
        .arg(file)
        .output()
        .unwrap_or_else(|e| panic!("run {} trace show: {e}", nros.display()));
    assert!(
        out.status.success(),
        "`nros trace show {}` failed:\n{}",
        file.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value =
        serde_json::from_slice(&out.stdout).expect("`nros trace show --json` prints JSON");
    v["capture"].clone()
}

/// The acceptance assertions over a decoded capture.
fn assert_sequence(d: &Value, label: &str) {
    let events = d["events"].as_array().expect("events");
    let kinds: Vec<&str> = events
        .iter()
        .map(|e| e["event"].as_str().unwrap_or("?"))
        .collect();
    let dump = || serde_json::to_string_pretty(d).unwrap_or_default();

    assert_eq!(
        d["lost"],
        0,
        "{label}: the capture lost events:\n{}",
        dump()
    );
    assert_eq!(
        kinds.first(),
        Some(&"register"),
        "{label}: the first event is not the timer's registration:\n{}",
        dump()
    );
    assert_eq!(
        kinds.iter().filter(|k| **k == "register").count(),
        1,
        "{label}: the image registers one callback:\n{}",
        dump()
    );
    let cbs = d["callbacks"].as_array().expect("callbacks");
    assert_eq!(cbs.len(), 1, "{label}: one callback:\n{}", dump());
    assert_eq!(cbs[0]["kind"], "timer", "{label}:\n{}", dump());
    assert_eq!(cbs[0]["name"], TIMER, "{label}:\n{}", dump());

    // Every tick, in order: start, marker 3 with the tick number, end with a
    // duration. A capture may end inside a tick, so only complete triples
    // count, and the tail after the last one may hold a start alone.
    let body = &events[1..];
    let mut ticks = 0usize;
    let mut i = 0usize;
    while i + 2 < body.len() {
        let (s, m, e) = (&body[i], &body[i + 1], &body[i + 2]);
        assert_eq!(
            (
                s["event"].as_str(),
                m["event"].as_str(),
                e["event"].as_str()
            ),
            (Some("start"), Some("marker"), Some("end")),
            "{label}: tick {} is not start, marker, end:\n{}",
            ticks + 1,
            dump()
        );
        assert_eq!(m["id"], EGRESS_MARKER, "{label}:\n{}", dump());
        assert_eq!(
            m["arg"],
            (ticks + 1) as u64,
            "{label}: the marker's tick number:\n{}",
            dump()
        );
        assert!(
            e["duration_ns"].is_u64(),
            "{label}: an end with no duration:\n{}",
            dump()
        );
        let (ts, tm, te) = (s["t_ns"].as_u64(), m["t_ns"].as_u64(), e["t_ns"].as_u64());
        assert!(
            ts <= tm && tm <= te,
            "{label}: times out of order in tick {}:\n{}",
            ticks + 1,
            dump()
        );
        ticks += 1;
        i += 3;
    }
    // The capture may stop inside a tick: what is left is a start, or a start
    // and its marker, and nothing else.
    let tail: Vec<&str> = body[i..]
        .iter()
        .map(|e| e["event"].as_str().unwrap_or("?"))
        .collect();
    assert!(
        matches!(tail.as_slice(), [] | ["start"] | ["start", "marker"]),
        "{label}: the capture ends with {tail:?}, not a tick in progress:\n{}",
        dump()
    );
    assert!(
        ticks >= TICKS,
        "{label}: {ticks} complete tick(s), want >= {TICKS}:\n{}",
        dump()
    );
    assert_eq!(cbs[0]["runs"], ticks as u64, "{label}:\n{}", dump());
}

/// FreeRTOS on POSIX: the image writes the file `NROS_TRACE_OUT` names.
#[test]
fn freertos_posix_capture_decodes_to_the_timer_sequence() {
    nros_tests::fixtures::lane::require_platform_in_lane(
        &[PlatformId::FreertosPosix],
        "the trace-capture image on FreeRTOS on POSIX",
    );
    if !freertos::is_freertos_available() {
        nros_tests::unmet!("no FreeRTOS kernel tree provisioned — run `just freertos setup`");
    }
    let entry = build_trace_capture_freertos_posix().require("trace-capture FreeRTOS POSIX image");
    let port = nros_tests::alloc::TRACE_CAPTURE_FREERTOS_POSIX_PORT;
    let _zenohd = or_unmet(ZenohRouter::start(port));
    assert!(
        wait_for_port(port, Duration::from_secs(5)),
        "zenohd not reachable on {port}"
    );

    let file = capture_path("freertos-posix");
    let mut cmd = Command::new(entry);
    cmd.env("NROS_TRACE_OUT", &file);
    cmd.env("NROS_ENTRY_SPIN_MS", "4500");
    let mut proc = ManagedProcess::spawn_image(cmd, "trace-capture").expect("spawn the image");
    let out = proc
        .wait_for_all_output(Duration::from_secs(30))
        .unwrap_or_else(|e| panic!("the image produced no output: {e}"));
    assert!(
        file.exists(),
        "the image wrote no capture at {}:\n{out}",
        file.display()
    );
    assert_sequence(&decode(&file), "freertos-posix");
}

/// MPS3-AN536 under QEMU: the image writes the host file over semihosting.
#[test]
fn an536_capture_decodes_to_the_timer_sequence() {
    nros_tests::fixtures::lane::require_platform_in_lane(
        &[PlatformId::FreertosMps2],
        "the trace-capture image on MPS3-AN536",
    );
    if !is_qemu_available() {
        nros_tests::unmet!("qemu-system-arm not found");
    }
    let image = build_trace_capture_an536().require("trace-capture MPS3-AN536 image");
    let port = nros_tests::alloc::TRACE_CAPTURE_AN536_PORT;
    let _zenohd = or_unmet(ZenohRouter::start_slirp(port));
    assert!(
        wait_for_port(port, Duration::from_secs(5)),
        "zenohd not reachable on {port}"
    );

    let file = capture_path("an536");
    let mut q = QemuProcess::start_mps3_an536_user_traced(image, &file).expect("spawn QEMU");
    let out = q.collect_until_count(
        nros_tests::output::TALKER_LOG_PREFIX,
        TICKS + 1,
        Duration::from_secs(90),
    );
    // The drain task flushes every 100 ms; give it two periods past the last
    // tick before stopping the guest.
    std::thread::sleep(Duration::from_millis(300));
    let cmd = q.command_line().to_string();
    q.kill();
    assert!(
        file.exists(),
        "the guest wrote no capture at {}.\nqemu: {cmd}\n{out}",
        file.display()
    );
    assert_sequence(&decode(&file), "an536");
}

/// The capture read from guest memory: `nros run --plan <plan> --trace
/// --trace-from memory`, the plan being the one the CLI resolves for the
/// small-ring image with the fixture's ELF as its kernel. Returns the decoded
/// capture and `nros run`'s own count: (written, recorded, lost).
fn memory_capture(label: &str, poll_ms: u64, seconds: u64) -> (Value, (u64, u64, u64)) {
    let image =
        build_trace_capture_an536_small_ring().require("trace-capture MPS3-AN536 small-ring image");
    let nros = nros_tests::run::nros_cli_path().require("the in-tree `nros` CLI");
    let root = nros_tests::project_root();
    let file = capture_path(label);
    let dir = file.parent().expect("capture dir").to_path_buf();
    let out = Command::new(&nros)
        .args([
            "run",
            "demo_bringup:an536_small_ring",
            "--dry-run",
            "--json",
            "--workspace",
        ])
        .arg(root.join("packages/testing/fixtures/trace-capture"))
        .arg("--nano-ros-path")
        .arg(&root)
        .output()
        .expect("run nros run --dry-run");
    assert!(
        out.status.success(),
        "`nros run --dry-run` failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mut plan: Value = serde_json::from_slice(&out.stdout).expect("the plan is JSON");
    // The fixture's build of the image, not the CLI's own: the QEMU line is
    // the plan's, untouched.
    plan["artifacts"]["elf"] = Value::String(image.display().to_string());
    let plan_file = dir.join("plan.json");
    std::fs::write(&plan_file, serde_json::to_vec_pretty(&plan).unwrap()).expect("write plan");
    let run = Command::new(&nros)
        .args(["run", "--plan"])
        .arg(&plan_file)
        .args(["--router", "none", "--trace"])
        .arg(&file)
        .args(["--trace-from", "memory", "--trace-poll-ms"])
        .arg(poll_ms.to_string())
        .args(["--timeout", &seconds.to_string()])
        .output()
        .expect("run nros run --trace-from memory");
    let err = String::from_utf8_lossy(&run.stderr).to_string();
    let line = err
        .lines()
        .find(|l| l.contains("trace read from guest memory:"))
        .unwrap_or_else(|| panic!("{label}: `nros run` reported no memory read:\n{err}"));
    let nums: Vec<u64> = line
        .split_whitespace()
        .filter_map(|w| w.trim_end_matches(',').parse().ok())
        .collect();
    assert_eq!(nums.len(), 3, "{label}: {line}");
    assert!(
        file.exists(),
        "{label}: no capture at {}:\n{err}",
        file.display()
    );
    (decode(&file), (nums[0], nums[1], nums[2]))
}

/// GitHub #7073 -- MPS3-AN536 under QEMU, the ring read out of guest memory
/// by `nros run --trace-from memory`: nothing in the image drains it. An
/// 8-record ring polled every 100 ms keeps up with three events a second, so
/// the sequence is whole and nothing is lost. Polled every 10 s, the ring is
/// lapped before the first read, and the capture says by exactly how much.
#[test]
fn an536_memory_capture_keeps_up_or_states_its_loss() {
    nros_tests::fixtures::lane::require_platform_in_lane(
        &[PlatformId::FreertosMps2],
        "the trace-capture image on MPS3-AN536",
    );
    if !is_qemu_available() {
        nros_tests::unmet!("qemu-system-arm not found");
    }
    let port = nros_tests::alloc::TRACE_CAPTURE_AN536_SMALL_RING_PORT;
    let _zenohd = or_unmet(ZenohRouter::start_slirp(port));
    assert!(
        wait_for_port(port, Duration::from_secs(5)),
        "zenohd not reachable on {port}"
    );

    let (d, (written, recorded, lost)) = memory_capture("an536-memory-short", 100, 8);
    assert_sequence(&d, "an536 memory, 100 ms poll");
    assert_eq!(
        (written, recorded, lost),
        (written, written, 0),
        "an536 memory, 100 ms poll: written, recorded, lost"
    );

    let (d, (written, recorded, lost)) = memory_capture("an536-memory-long", 10_000, 13);
    let dump = || serde_json::to_string_pretty(&d).unwrap_or_default();
    assert!(
        lost > 0,
        "a 10 s poll of an 8-record ring lost nothing:\n{}",
        dump()
    );
    assert_eq!(
        written,
        recorded + lost,
        "every event written is recorded or stated lost:\n{}",
        dump()
    );
    assert_eq!(
        d["lost"],
        lost,
        "the decoder's loss is the reader's:\n{}",
        dump()
    );
    let gaps = d["events"]
        .as_array()
        .expect("events")
        .iter()
        .filter(|e| e["event"] == "gap")
        .count();
    assert!(
        gaps > 0,
        "the loss is in the timeline as a gap:\n{}",
        dump()
    );
}
