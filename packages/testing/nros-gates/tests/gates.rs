//! Every gate as a nextest test (phase-543).
//!
//! nextest drives a `harness = false` binary through three calls, which is the
//! whole protocol this implements:
//!
//! * `--list --format terse` prints `<name>: test`, one line per test;
//! * `--list --format terse --ignored` prints the ignored subset: the tests
//!   out of the lane's scope (`NROS_GATE_LANE`, `.config/gate-lanes.toml`), so
//!   nextest shows them as not run, by name, and never counts them as passed;
//! * `<name> --exact --nocapture` runs one test.
//!
//! A test name is `<tier>::<just target>`, e.g. `fast::check::cli-old-spellings`,
//! or `<tier>::<just target>#<unit>` for one part of a `[group('units')]` gate
//! (`build::check::scaffold-builds#rust_project_talker`), which runs with
//! `NROS_GATE_UNIT=<unit>`. The rest after the tier IS the `just` target, so
//! running a test needs no second lookup and cannot disagree with the listing.
//! The listing comes from `scripts/check/check-gate-lists.py --list tests`, the
//! same derivation the old runner read (issue 1072).
//!
//! A gate runs as `just <target>` from the checkout root, with the environment
//! nextest set for THIS process removed: several build gates run their own
//! `cargo nextest`, and an inherited `NEXTEST_*` would steer it.
//!
//! A gate under this harness never passes by skipping (phase-543 W3). It gets
//! its own skip ledger (`NROS_GATE_SKIP_LEDGER`, written by
//! `scripts/build/check-skip.sh`) and `NROS_CHECK_SKIP_STRICT=1`; anything in
//! the ledger afterwards fails the test, even when the gate exited 0.

use std::{
    ffi::OsString,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, ExitCode, ExitStatus},
    sync::atomic::{AtomicI32, Ordering},
    time::{Duration, Instant},
};

/// The checkout this harness was built from: `packages/testing/nros-gates`
/// is three levels below its root.
fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("nros-gates sits three levels below the checkout root")
        .to_path_buf()
}

/// Every test with the reason it is out of the lane's scope (`None` = in
/// scope), from the one derivation. Unset `NROS_GATE_LANE` claims everything.
fn gates(root: &Path) -> Result<Vec<(String, Option<String>)>, String> {
    let mut cmd = Command::new("python3");
    cmd.arg("scripts/check/check-gate-lists.py")
        .args(["--list", "tests"])
        .current_dir(root);
    if let Ok(lane) = std::env::var("NROS_GATE_LANE")
        && !lane.is_empty()
    {
        cmd.args(["--lane", &lane]);
    }
    let out = cmd
        .output()
        .map_err(|e| format!("cannot run python3: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "check-gate-lists.py --list tests failed ({}):\n{}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    let text = String::from_utf8(out.stdout).map_err(|e| e.to_string())?;
    let mut v = Vec::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let (name, why) = match line.split_once('\t') {
            Some((n, w)) => (n, Some(w.to_string())),
            None => (line, None),
        };
        target_of(name).ok_or_else(|| format!("malformed test name `{name}`"))?;
        v.push((name.to_string(), why));
    }
    if v.is_empty() {
        // An empty list is a broken derivation, never "no gates": refuse
        // rather than let nextest report a green run over nothing.
        return Err("check-gate-lists.py listed no gates".into());
    }
    Ok(v)
}

/// `fast::check::x` -> (`check::x`, None); `build::check::x#u` -> (`check::x`,
/// Some(`u`)).
fn target_of(name: &str) -> Option<(&str, Option<&str>)> {
    let (tier, rest) = name.split_once("::")?;
    let (target, unit) = match rest.split_once('#') {
        Some((t, u)) if !u.is_empty() => (t, Some(u)),
        Some(_) => return None,
        None => (rest, None),
    };
    (!tier.is_empty() && !target.is_empty()).then_some((target, unit))
}

/// A red verdict, with its reason on stderr.
fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("nros-gates: {msg}");
    ExitCode::FAILURE
}

/// phase-584 W3 -- the harness's own test of [`precondition_in`], listed in
/// every lane as [`SELF_TEST`] so the negative control runs on every run: no
/// directory, no record, and a failed record are each red, and only a
/// recorded 0 passes.
const SELF_TEST: &str = "self::precondition-verdicts";

fn self_test() -> ExitCode {
    let dir = std::env::temp_dir().join(format!("nros-gates-selftest-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return fail(format_args!(
            "{SELF_TEST}: cannot make {}: {e}",
            dir.display()
        ));
    }
    let n = "precondition::check::p";
    let t = "check::p";
    let red = |c: ExitCode| c != ExitCode::SUCCESS;
    let unread = shared_state_sites_without_host_tmpdir(&repo_root());
    let unread_msg = format!(
        "a shared-state dir is spelled where NROS_HOST_TMPDIR is never read, so \
         under a per-gate TMPDIR it stops being shared: {}",
        unread.join(", ")
    );
    let mut bad = Vec::new();
    if !red(precondition_in(n, t, None)) {
        bad.push("no NROS_GATE_PRECONDITIONS passed");
    }
    if !red(precondition_in(n, t, Some(dir.clone().into()))) {
        bad.push("no record passed");
    }
    let _ = std::fs::write(dir.join("p.rc"), "3\n");
    if !red(precondition_in(n, t, Some(dir.clone().into()))) {
        bad.push("a failed record (rc=3) passed");
    }
    let _ = std::fs::write(dir.join("p.rc"), "0\n");
    if red(precondition_in(n, t, Some(dir.clone().into()))) {
        bad.push("a recorded 0 failed");
    }
    // The TMPDIR guard: an empty dir is clean, and a leftover is reported with
    // the line that spells its prefix.
    let tmp = dir.join("tmp");
    let _ = std::fs::create_dir_all(&tmp);
    let root = repo_root();
    if !leftovers(&root, &tmp).is_empty() {
        bad.push("an empty TMPDIR reported a leftover");
    }
    // Split so this file does not spell the whole name: the guard tries the
    // whole name first, and would then credit this line instead.
    let _ = std::fs::create_dir_all(tmp.join(concat!("phase-status-", "selftest-k3j9q")));
    let left = leftovers(&root, &tmp);
    if left.len() != 1 || !left[0].contains("scripts/check-phase-item-status.py:") {
        bad.push("a leftover was not reported with the line that made it");
    }
    if !unread.is_empty() {
        bad.push(unread_msg.as_str());
    }
    let _ = std::fs::remove_dir_all(&dir);
    if bad.is_empty() {
        ExitCode::SUCCESS
    } else {
        fail(format_args!("{SELF_TEST}: {}", bad.join("; ")))
    }
}

/// phase-584 W3 (RFC-0131 D3) -- a lane precondition's test. The lane wrapper
/// (`scripts/build/gate-lane.sh`) ran `just <target>` before nextest started
/// and recorded `<name>.rc` and `<name>.log` in `NROS_GATE_PRECONDITIONS`, a
/// directory of that run. This reports the record and never runs the recipe,
/// so a precondition runs once and races no gate. No directory, or no record,
/// is red: a precondition nobody ran never reads as a pass.
fn precondition(name: &str, target: &str) -> ExitCode {
    precondition_in(name, target, std::env::var_os("NROS_GATE_PRECONDITIONS"))
}

fn precondition_in(name: &str, target: &str, dir: Option<OsString>) -> ExitCode {
    let Some(dir) = dir else {
        return fail(format_args!(
            "`{name}` reports a lane precondition, and NROS_GATE_PRECONDITIONS is unset: \
             run the lane through its wrapper (`just check lane <lane>`), which runs it"
        ));
    };
    let gate = target.strip_prefix("check::").unwrap_or(target);
    let dir = PathBuf::from(dir);
    let rc = match std::fs::read_to_string(dir.join(format!("{gate}.rc"))) {
        Ok(rc) => rc,
        Err(e) => {
            return fail(format_args!(
                "`{name}`: no verdict recorded in {} ({e}); the wrapper did not run it",
                dir.display()
            ));
        }
    };
    let log = std::fs::read_to_string(dir.join(format!("{gate}.log"))).unwrap_or_default();
    print!("{log}");
    match rc.trim() {
        "0" => ExitCode::SUCCESS,
        other => fail(format_args!("precondition `{target}` failed (rc={other})")),
    }
}

fn run(root: &Path, name: &str, target: &str, unit: Option<&str>) -> ExitCode {
    let ledger = std::env::temp_dir().join(format!(
        "nros-gate-skips-{}-{}",
        std::process::id(),
        name.replace([':', '/', '#', '@'], "_")
    ));
    let _ = std::fs::remove_file(&ledger);
    let tmp = gate_tmpdir();
    let mut cmd = Command::new("just");
    cmd.arg(target)
        .current_dir(root)
        // Every gate gets its own empty TMPDIR, and anything left in it fails
        // the gate (`leftovers`): a scratch dir nobody removes is a leak that
        // repeats on every push on every host.
        .env("TMPDIR", &tmp)
        // State that must be SHARED across concurrent processes (the test
        // domain claims, the build-guard locks) cannot live in a private
        // TMPDIR, or two gates would each see an empty claim dir and pick
        // the same domain. Those sites read the host's temp dir from here.
        .env("NROS_HOST_TMPDIR", host_tmpdir())
        .env_remove("NROS_GATE_LIST_UNITS")
        // The usage records are this run's; a gate that runs a nested gate
        // lane (pristine-checkout) gives that lane its own directory.
        .env_remove("NROS_GATE_RUSAGE_DIR")
        .env("NROS_GATE_SKIP_LEDGER", &ledger)
        // The ledger and strict mode belong to THIS checkout's gates; a gate's
        // nested subject in a scratch checkout keeps its own
        // (`scripts/build/check-skip.sh`, `_nros_check_skip_nested`).
        .env("NROS_GATE_SKIP_ROOT", root)
        .env("NROS_CHECK_SKIP_STRICT", "1")
        // phase-489 W13: every process below this gate carries its test name,
        // so the lane's load sampler (`scripts/build/run-load-sampler.py`) can
        // name a gate that runs more processes than its weight.
        .env("NROS_GATE_TEST", name);
    match unit {
        Some(u) => cmd.env("NROS_GATE_UNIT", u),
        None => cmd.env_remove("NROS_GATE_UNIT"),
    };
    let inherited: Vec<OsString> = std::env::vars_os()
        .map(|(k, _)| k)
        .filter(|k| k.to_string_lossy().starts_with("NEXTEST"))
        .collect();
    for k in inherited {
        cmd.env_remove(k);
    }
    let cpu_before = children_cpu_ms();
    let started = Instant::now();
    let (status, terminated) = run_own_group(cmd, name);
    record_usage(
        name,
        started.elapsed().as_millis(),
        children_cpu_ms().saturating_sub(cpu_before),
    );
    let left = leftovers(root, &tmp);
    let _ = std::fs::remove_dir_all(&tmp);
    let skipped = std::fs::read_to_string(&ledger).unwrap_or_default();
    let _ = std::fs::remove_file(&ledger);
    if let Some(sig) = terminated {
        return fail(format_args!(
            "gate `{target}` was stopped by signal {sig} (nextest's timeout, or an \
             interrupt); the harness killed its process group. A build killed this way \
             cannot return the jobserver tokens it held, so the lane's pool ends short \
             by what it held; the lane's last lines name this gate.{}",
            leak_note(&left)
        ));
    }
    if !skipped.trim().is_empty() {
        return fail(format_args!(
            "[UNMET PRECONDITION] `{name}` skipped instead of running:\n{}\n  A skip is \
             never a pass. Provision what it needs, or declare it on the recipe with \
             `[group('needs:<cap>')]` so a lane that lacks it leaves the gate out of \
             scope (.config/gate-lanes.toml).",
            skipped.trim_end()
        ));
    }
    match status {
        Ok(s) if s.success() && left.is_empty() => ExitCode::SUCCESS,
        Ok(s) if s.success() => fail(format_args!(
            "gate `{target}` passed and left {} entr{} in its TMPDIR:\n{}\n  A scratch \
             directory must be removed by whoever made it: a `TemporaryDirectory` or a \
             `trap ... EXIT`, or for a per-process root in a Rust test binary \
             `nros_launcher::test_support::remove_at_exit`. One host collected 44,920 \
             of these and ran out of filesystem metadata.",
            left.len(),
            if left.len() == 1 { "y" } else { "ies" },
            left.join("\n")
        )),
        Ok(s) => fail(format_args!(
            "gate `{target}` failed: {s}{}",
            leak_note(&left)
        )),
        Err(e) => fail(format_args!("cannot run `just {target}`: {e}")),
    }
}

/// The signal nextest sent this harness (SIGTERM at a gate's timeout, SIGINT
/// on an interrupt), 0 while none has arrived.
static SIGNALLED: AtomicI32 = AtomicI32::new(0);

// The C library's own calls, which std already links: this crate depends on
// nothing (see Cargo.toml), so no `libc` crate.
unsafe extern "C" {
    fn signal(signum: i32, handler: usize) -> usize;
    fn kill(pid: i32, sig: i32) -> i32;
    fn getrusage(who: i32, usage: *mut RUsage) -> i32;
}

/// `struct rusage` on Linux (glibc and musl, 64-bit and 32-bit time alike up
/// to the two `timeval`s this reads): `ru_utime`, `ru_stime`, then fourteen
/// `long`s. Declared at full size so the kernel's write stays in bounds.
#[repr(C)]
struct RUsage {
    utime: TimeVal,
    stime: TimeVal,
    rest: [core::ffi::c_long; 14],
}

#[repr(C)]
struct TimeVal {
    sec: core::ffi::c_long,
    usec: core::ffi::c_long,
}

const RUSAGE_CHILDREN: i32 = -1;

/// User + system CPU, in ms, of every child this process has WAITED for.
/// The harness runs one gate per process (nextest's protocol), so the
/// difference across `run_own_group` is that gate's CPU, whatever else the
/// host was doing at the time. A grandchild that daemonized away from the
/// gate's tree is not counted; nothing the gate waits for is missed.
fn children_cpu_ms() -> u128 {
    let mut u = RUsage {
        utime: TimeVal { sec: 0, usec: 0 },
        stime: TimeVal { sec: 0, usec: 0 },
        rest: [0; 14],
    };
    // SAFETY: `u` is a writable `struct rusage`-sized buffer for the call.
    if unsafe { getrusage(RUSAGE_CHILDREN, &mut u) } != 0 {
        return 0;
    }
    let ms = |t: &TimeVal| t.sec as u128 * 1000 + t.usec as u128 / 1000;
    ms(&u.utime) + ms(&u.stime)
}

/// One `name\twall_ms\tcpu_ms` line per gate in `NROS_GATE_RUSAGE_DIR`, which
/// `just check nextest-gates` sets to a fresh directory per run and reads
/// back for the time budget (`scripts/check/check-gate-time-budget.py`,
/// GitHub #7128). Unset (one gate run by hand): nothing to write.
fn record_usage(name: &str, wall_ms: u128, cpu_ms: u128) {
    let Some(dir) = std::env::var_os("NROS_GATE_RUSAGE_DIR") else {
        return;
    };
    let file = PathBuf::from(dir).join(name.replace([':', '/', '#', '@'], "_"));
    let _ = std::fs::write(file, format!("{name}\t{wall_ms}\t{cpu_ms}\n"));
}
const SIGHUP: i32 = 1;
const SIGINT: i32 = 2;
const SIGKILL: i32 = 9;
const SIGTERM: i32 = 15;

extern "C" fn on_signal(sig: i32) {
    SIGNALLED.store(sig, Ordering::SeqCst);
}

/// How long the gate's process group gets to exit on SIGTERM before SIGKILL.
/// nextest's own grace before it SIGKILLs this harness is 10 s, so this has to
/// end well inside that, with time left to write the record.
const GROUP_GRACE: Duration = Duration::from_secs(4);

/// Runs the gate in a process group of its own, so the signal nextest sends
/// to THIS process's group at a timeout reaches the harness alone. The harness
/// then stops the gate's whole tree itself, records the gate as terminated,
/// and only then exits. Before, the signal killed the harness together with
/// the gate, and nothing was left to say which gate a lost jobserver token
/// went with: a cargo or rustc killed mid-build keeps the tokens it held, and
/// the lane's pool owner only reports the total when the lane ends.
///
/// Returns the gate's status and, when it was stopped this way, the signal.
fn run_own_group(mut cmd: Command, name: &str) -> (std::io::Result<ExitStatus>, Option<i32>) {
    // SAFETY: `on_signal` only stores to an atomic, which is async-signal-safe.
    unsafe {
        for sig in [SIGHUP, SIGINT, SIGTERM] {
            signal(sig, on_signal as extern "C" fn(i32) as usize);
        }
    }
    cmd.process_group(0);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return (Err(e), None),
    };
    let group = child.id() as i32;
    loop {
        match child.try_wait() {
            Ok(Some(s)) => return (Ok(s), None),
            Ok(None) => {}
            Err(e) => return (Err(e), None),
        }
        let sig = SIGNALLED.load(Ordering::SeqCst);
        if sig != 0 {
            // SAFETY: plain syscalls on a process group this harness created.
            unsafe { kill(-group, SIGTERM) };
            let deadline = Instant::now() + GROUP_GRACE;
            while Instant::now() < deadline && matches!(child.try_wait(), Ok(None)) {
                std::thread::sleep(Duration::from_millis(50));
            }
            // Whatever is left of the group, `just` itself included.
            unsafe { kill(-group, SIGKILL) };
            let status = child.wait();
            record_terminated(name, sig);
            return (status, Some(sig));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// One file per terminated gate in `NROS_GATE_TERMINATED_DIR`, which the lane
/// wrapper (`scripts/build/gate-lane.sh`) sets and reads back at the lane's
/// end, next to the count of tokens the pool did not get back. Unset (a gate
/// run outside a lane): nothing to write.
fn record_terminated(name: &str, sig: i32) {
    let Some(dir) = std::env::var_os("NROS_GATE_TERMINATED_DIR") else {
        return;
    };
    let dir = PathBuf::from(dir);
    let _ = std::fs::create_dir_all(&dir);
    let file = dir.join(name.replace([':', '/', '#', '@'], "_"));
    let _ = std::fs::write(file, format!("{name}\tsignal {sig}\n"));
}

/// Names (or name prefixes) of what concurrent processes must SHARE under
/// the host's temp dir: the test domain claims, the build-guard locks and
/// the header-regeneration lockfiles. Every file that spells one must also
/// read `NROS_HOST_TMPDIR`, or a gate's private TMPDIR would give it a
/// private copy. Add a name here when a new one appears.
const SHARED_STATE_DIRS: &[&str] = &[
    "nros-test-domain-claims",
    "nros-build-guards",
    "nros-cbindgen-header-",
];

/// Files that spell a [`SHARED_STATE_DIRS`] name or prefix and never mention
/// `NROS_HOST_TMPDIR`.
fn shared_state_sites_without_host_tmpdir(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for name in SHARED_STATE_DIRS {
        let Ok(o) = Command::new("git")
            .args(["grep", "-l", "-F", "-e", name, "--"])
            .args([
                "*.rs", "*.sh", "*.h", "*.hpp", "*.c", "*.cpp", "*.py", "*.just",
            ])
            .current_dir(root)
            .output()
        else {
            out.push(format!("(git grep failed for {name})"));
            continue;
        };
        for f in String::from_utf8_lossy(&o.stdout).lines() {
            let text = std::fs::read_to_string(root.join(f)).unwrap_or_default();
            if !text.contains("NROS_HOST_TMPDIR") && !out.iter().any(|x| x == f) {
                out.push(f.to_string());
            }
        }
    }
    out
}

/// The temp dir this harness inherited, which every concurrent process
/// shares: `NROS_HOST_TMPDIR` if a caller already set it, else `temp_dir()`.
fn host_tmpdir() -> PathBuf {
    std::env::var_os("NROS_HOST_TMPDIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}

/// This gate's private TMPDIR, created empty. It sits under the TMPDIR the
/// harness itself was given, so it lands on the same filesystem the gate
/// would have used. nextest runs one gate per process, so the pid alone is
/// unique; the gate's name stays OUT of the path, because a gate that greps
/// its own output for a word (`cmake-retired-names` refuses "retired") then
/// finds it in every path it prints.
fn gate_tmpdir() -> PathBuf {
    let dir = host_tmpdir().join(format!("nros-gate-tmp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// One line per entry the gate left in its TMPDIR, each naming the code that
/// made it when its name carries a prefix the tree spells literally.
fn leftovers(root: &Path, tmp: &Path) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(tmp) else {
        return Vec::new();
    };
    let mut names: Vec<String> = rd
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
        .iter()
        .map(|n| format!("    {n}  <- {}", creator(root, n)))
        .collect()
}

/// The source line that spells this entry's name prefix: the whole name, or
/// else the longest prefix cut at a `-`, `_` or `.`, that `git grep` finds in
/// at most three places.
/// A bare `tmp.XXXX` from `mktemp -d` has no prefix to trace and says so.
fn creator(root: &Path, entry: &str) -> String {
    // The whole name first: a fixed name (`nros-test-domain-claims`) has no
    // separator after it to cut at.
    let mut cuts: Vec<usize> = entry
        .char_indices()
        .filter(|(_, c)| matches!(c, '-' | '_' | '.'))
        .map(|(i, _)| i + 1)
        .collect();
    cuts.push(entry.len());
    for &end in cuts.iter().rev() {
        let prefix = &entry[..end];
        if prefix.len() < 6 {
            break;
        }
        let out = Command::new("git")
            .args([
                "grep", "-n", "-F", "-e", prefix, "--", "*.rs", "*.py", "*.sh", "*.just",
            ])
            .current_dir(root)
            .output();
        let Ok(out) = out else { break };
        let hits: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(|l| l.splitn(3, ':').take(2).collect::<Vec<_>>().join(":"))
            .collect();
        if !hits.is_empty() && hits.len() <= 3 {
            return hits.join(", ");
        }
    }
    "no prefix the tree spells (a bare `mktemp -d` or `mkdtemp()`?)".to_string()
}

fn leak_note(left: &[String]) -> String {
    if left.is_empty() {
        String::new()
    } else {
        format!("; it also left in its TMPDIR:\n{}", left.join("\n"))
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |f: &str| args.iter().any(|a| a == f);
    let root = repo_root();

    if has("--list") {
        let ignored = has("--ignored");
        return match gates(&root) {
            Ok(v) => {
                for (name, why) in v {
                    if !ignored || why.is_some() {
                        println!("{name}: test");
                    }
                }
                if !ignored {
                    println!("{SELF_TEST}: test");
                }
                ExitCode::SUCCESS
            }
            Err(e) => fail(e),
        };
    }

    // nextest runs one test per process: `<name> --exact --nocapture`.
    let names: Vec<&String> = args.iter().filter(|a| !a.starts_with('-')).collect();
    match (has("--exact"), names.as_slice()) {
        (true, [name]) if name.as_str() == SELF_TEST => self_test(),
        (true, [name]) => match target_of(name) {
            Some((target, None)) if name.starts_with("precondition::") => {
                precondition(name, target)
            }
            Some((target, unit)) => run(&root, name, target, unit),
            None => fail(format_args!("`{name}` is not <tier>::<just target>")),
        },
        _ => {
            eprintln!(
                "nros-gates: run under nextest (`just check nextest-gates`), or one gate \
                 with `<tier>::<target> --exact`"
            );
            ExitCode::from(2)
        }
    }
}
