//! The harness launches a target image the way a user does: `nros run --plan`
//! (phase-528 W5, RFC-0118).
//!
//! A test configures the image as it always has — a [`Command`] naming the
//! built executable, its arguments, its environment and its working directory
//! — and hands it to [`host_image`]. That writes a RunPlan for the image into a
//! private directory and returns the command that executes it,
//! `nros run --plan <file>`. The console is the verb's stdout, and the verdict
//! is the verb's exit code (RFC-0118 D2).
//!
//! What stays with the harness, and why:
//!
//! * **Port leases, ROS domain ids, DDS isolation.** They are the TEST's
//!   decisions. They reach the image as environment and arguments, which the
//!   plan carries (`passthrough`) or the `nros run` process passes on (its
//!   environment is the runner's, and the runner's is the image's). So
//!   `dds_isolation::apply_to_command` applies to the returned command
//!   unchanged.
//! * **Fixture freshness.** The fixture resolvers decided the artifact is
//!   current before the test got its path; the plan names that artifact, and
//!   `--plan` resolves and builds nothing (no compilation inside tests).
//!
//! The verb adds nothing of its own: `--router none`, because a test that
//! needs a router starts the one it leased.
//!
//! Two runners, two plan shapes (phase-528 W5, in two steps so a regression
//! is attributable to one): a host process ([`host_image`], the `native`
//! runner) and a QEMU guest ([`qemu_image`], the `qemu` runner). A QEMU boot
//! is stated as the plan's QEMU `args`, the keys the `qemu` runner renders
//! through `nros_qemu_ladder::plan_line`, so the harness never spells a QEMU
//! command line itself: the line it reports on failure is that renderer's,
//! the one the runner executes.
//!
//! Each launch gets its own directory, used as the verb's workspace, so the
//! run directory (`<ws>/build/nros/run/<image>/`, where the verb writes its
//! copy of the plan and the console log) is never shared between two cells
//! that run the same image at once. The directory lives as long as the
//! returned [`HostRun`].

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Command,
};

use crate::{TestError, TestResult};

/// Stop an `nros run` process the way the harness stops a direct child: at
/// once, with SIGKILL.
///
/// The verb owns a process group of its own (the runner and the image), and
/// the groups under the verb are killed first, then the verb. Since issue
/// 2307 a first-party runner ties its image to itself
/// (`nros_runner_lifetime`), so a SIGKILL to the verb alone leaves nothing
/// either (`tests/killed_run_verb.rs`). This order stays because it does not
/// depend on the runner: a runner from another package may tie nothing, and
/// killing the groups directly does not wait on a guard's teardown.
///
/// A verb with nothing under it yet (stopped in the instant before it started
/// its runner) is asked instead: SIGTERM, which it turns into a teardown, then
/// SIGKILL after [`crate::process::KILL_GRACE`]. That is also the path off
/// Linux, where the descendants cannot be listed.
pub fn stop(handle: &mut std::process::Child) {
    #[cfg(target_os = "linux")]
    {
        let verb = handle.id();
        // SAFETY: getpgid reads, kill signals; both on processes this
        // harness started (the verb's descendants).
        let verb_group = unsafe { libc::getpgid(verb as libc::pid_t) };
        let groups: std::collections::BTreeSet<libc::pid_t> = descendants(verb)
            .into_iter()
            .map(|p| unsafe { libc::getpgid(p as libc::pid_t) })
            .filter(|g| *g > 0 && *g != verb_group)
            .collect();
        if !groups.is_empty() {
            for g in groups {
                unsafe { libc::kill(-g, libc::SIGKILL) };
            }
            crate::process::kill_process_group(handle);
            return;
        }
    }
    #[cfg(unix)]
    crate::process::graceful_kill_process_group_within(handle, crate::process::KILL_GRACE);
    #[cfg(not(unix))]
    crate::process::kill_process_group(handle);
}

/// Every live descendant of `pid` (not `pid` itself), from
/// `/proc/<pid>/task/*/children`. Linux only; empty elsewhere.
#[must_use]
pub fn descendants(pid: u32) -> Vec<u32> {
    let mut out = Vec::new();
    #[cfg(target_os = "linux")]
    {
        // treewalk-exempt: a process tree under `/proc`, not a source tree.
        let mut stack = vec![pid];
        while let Some(p) = stack.pop() {
            if p != pid {
                out.push(p);
            }
            let Ok(tasks) = std::fs::read_dir(format!("/proc/{p}/task")) else {
                continue;
            };
            for t in tasks.flatten() {
                if let Ok(kids) = std::fs::read_to_string(t.path().join("children")) {
                    stack.extend(
                        kids.split_whitespace()
                            .filter_map(|k| k.parse::<u32>().ok()),
                    );
                }
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = pid;
    out
}

/// The pid of the image an `nros run` process (`verb_pid`) is running: the
/// descendant (verb -> runner -> image) whose executable is `exe`.
///
/// For a reader of the IMAGE's own process state (`/proc/<pid>/mem`, the
/// native_sim heap gate): the harness's child is the verb now, so its pid
/// names the wrong process. `None` when no such descendant is alive, and
/// always off Linux.
#[must_use]
pub fn image_pid(verb_pid: u32, exe: &Path) -> Option<u32> {
    let want = exe.canonicalize().ok()?;
    descendants(verb_pid).into_iter().find(|p| {
        std::fs::read_link(format!("/proc/{p}/exe")).ok().as_deref() == Some(want.as_path())
    })
}

/// Plan `args` that run a C image line-buffered, `stdbuf -oL -eL <image>`: a C
/// image's stdout is a pipe here, so without it a marker sits in a 4 KiB buffer
/// past the test's deadline.
pub const LINE_BUFFERED: &[(&str, &str)] = &[("prefix", "stdbuf -oL -eL")];

/// The runner package and name for a host process (RFC-0119 D8).
pub const NATIVE_RUNNER_PACKAGE: &str = "nros_runner_native";
/// The runner name the plan states for a host process.
pub const NATIVE_RUNNER: &str = "native";

/// An image launch through `nros run --plan`: the command to spawn and the
/// directory holding its plan, which must outlive the process.
#[derive(Debug)]
pub struct HostRun {
    /// `nros run --plan <file> …`, with the image's environment and working
    /// directory. Spawn it like any other command.
    pub command: Command,
    /// The image command as the test configured it, rendered, for failure
    /// messages: the plan file is gone once the test ends.
    pub image_line: String,
    dir: tempfile::TempDir,
}

impl HostRun {
    /// Move the command out to spawn it; the plan directory stays with `self`.
    pub fn take_command(&mut self) -> Command {
        std::mem::replace(&mut self.command, Command::new("true"))
    }

    /// The plan file the command executes.
    #[must_use]
    pub fn plan_path(&self) -> PathBuf {
        self.dir.path().join("plan.json")
    }
}

/// A failing test's run logs outlive its temporary run directory.
///
/// The directory is deleted with the [`HostRun`], so the console log of an
/// image that failed (`<ws>/build/nros/run/<image>/console.log`, and each
/// member's `<name>.log`) never left a CI runner: the junit carried only the
/// verb's one-line summary ("the target exited with code 1 after 0.1 s"), and
/// the evidence that would explain it was gone with the test. On a drop during
/// a panic the logs are copied into the build root, where the CI lanes'
/// report collection (`scripts/ci/fixture-tree.sh reports`) already uploads
/// every `*.log` a run wrote.
impl Drop for HostRun {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let cell = std::thread::current()
                .name()
                .unwrap_or("unnamed-test")
                .to_string();
            keep_failed_run_logs(
                self.dir.path(),
                &crate::build_dir(crate::kind::FAILED_RUN_LOGS, &[]),
                &cell,
            );
        }
    }
}

/// The most of one log a failing run keeps: its END, where an exit is.
pub const FAILED_RUN_LOG_CAP: usize = 256 * 1024;

/// Copy every `*.log` under `run_dir` into `dest`, each capped to its last
/// [`FAILED_RUN_LOG_CAP`] bytes, named `<cell>--<run dir>--<path>.log` so two
/// images of one cell (two `zephyr.exe`, say) and two cells never collide.
/// Best effort: a failing test is already failing, so a log that cannot be
/// kept is reported on stderr, never turned into a second panic.
pub fn keep_failed_run_logs(run_dir: &Path, dest: &Path, cell: &str) -> Vec<PathBuf> {
    let run_name = run_dir
        .file_name()
        .map_or_else(|| "run".to_string(), |n| n.to_string_lossy().into_owned());
    let mut kept = Vec::new();
    // treewalk-exempt: the walk is over one run's own temp workspace, and
    // `nros run` writes its logs under that workspace's `build/nros/run/`,
    // so build output is what it looks for; it never reaches a fixture tree.
    let mut todo = vec![run_dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                todo.push(p);
                continue;
            }
            if p.extension().is_none_or(|x| x != "log") {
                continue;
            }
            let rel = p
                .strip_prefix(run_dir)
                .unwrap_or(&p)
                .to_string_lossy()
                .into_owned();
            let out = dest.join(format!(
                "{}--{}--{}",
                flat(cell),
                flat(&run_name),
                flat(&rel)
            ));
            match keep_log_tail(&p, &out) {
                Ok(()) => kept.push(out),
                Err(e) => eprintln!("keeping run log {}: {e}", p.display()),
            }
        }
    }
    if !kept.is_empty() {
        eprintln!("run logs of the failing test kept in {}", dest.display());
    }
    kept
}

/// A cell, run or process name as one file-name component: anything but
/// `[A-Za-z0-9.-]` becomes `_`. One spelling for every kept failure log.
#[must_use]
pub fn flat(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Copy the last [`FAILED_RUN_LOG_CAP`] bytes of `src` to `out`, creating its
/// directory. The one rule every kept failure log follows (run logs here, a
/// router's log in `fixtures::zenohd_router`).
///
/// # Errors
///
/// `src` cannot be read, or `out` cannot be written.
pub fn keep_log_tail(src: &Path, out: &Path) -> std::io::Result<()> {
    let bytes = std::fs::read(src)?;
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(
        out,
        &bytes[bytes.len().saturating_sub(FAILED_RUN_LOG_CAP)..],
    )
}

/// Issue 2993 -- the host's load, as one line a failure log can carry:
/// `/proc/loadavg` and the runnable and blocked counts from `/proc/stat`, with
/// a UTC timestamp. A failure that only shows under load (B46) is placed
/// against this, not against a guess. `None` where `/proc` is not Linux's.
#[must_use]
pub fn host_load_sample() -> Option<String> {
    let loadavg = std::fs::read_to_string("/proc/loadavg").ok()?;
    let stat = std::fs::read_to_string("/proc/stat").unwrap_or_default();
    let field = |k: &str| {
        stat.lines()
            .find_map(|l| l.strip_prefix(k))
            .map_or("?".to_string(), |v| v.trim().to_string())
    };
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    Some(format!(
        "unix={secs} loadavg=\"{}\" procs_running={} procs_blocked={} cpus={}",
        loadavg.trim(),
        field("procs_running "),
        field("procs_blocked "),
        std::thread::available_parallelism().map_or(0, std::num::NonZero::get),
    ))
}

// Issue 2993.
/// The other side of a failed cell: a peer process the test started (a zenoh
/// router, an XRCE Agent) keeps its log's tail and a host load sample in
/// `dest` (`build/failed-run-logs`), beside the image's console log, as
/// `<cell>--<who>.log` and `<cell>--<who>--host-load.txt`. `load_at_start` is
/// the sample the fixture took when it started the peer, if it took one.
/// Called from the fixture's drop while the test panics; best effort, so a
/// file that cannot be kept is reported, never a second panic.
pub fn keep_peer_failure(
    dest: &Path,
    who: &str,
    log: &Path,
    launch: &str,
    load_at_start: Option<&str>,
) -> Vec<PathBuf> {
    let cell = flat(std::thread::current().name().unwrap_or("unnamed-test"));
    let who = flat(who);
    let mut kept = Vec::new();
    let log_out = dest.join(format!("{cell}--{who}.log"));
    match keep_log_tail(log, &log_out) {
        Ok(()) => kept.push(log_out),
        Err(e) => eprintln!("keeping {who}'s log {}: {e}", log.display()),
    }
    let load_out = dest.join(format!("{cell}--{who}--host-load.txt"));
    let text = format!(
        "{who}: {launch}\nat start:   {}\nat failure: {}\n",
        load_at_start.unwrap_or("not sampled"),
        host_load_sample().as_deref().unwrap_or("unavailable"),
    );
    match std::fs::create_dir_all(dest).and_then(|()| std::fs::write(&load_out, text)) {
        Ok(()) => kept.push(load_out),
        Err(e) => eprintln!("keeping the host load sample: {e}"),
    }
    if !kept.is_empty() {
        eprintln!("{who}'s log and the host load kept in {}", dest.display());
    }
    kept
}

/// The plan for a host image: what `nros run --dry-run --json` would print for
/// it, written by the harness instead of resolved from a workspace.
fn host_plan(exe: &Path, passthrough: &[String], plan_args: &[(&str, &str)]) -> serde_json::Value {
    let image = exe
        .file_name()
        .map_or_else(|| "image".to_string(), |n| n.to_string_lossy().into_owned());
    let mut args = serde_json::Map::new();
    for (k, v) in plan_args {
        args.insert((*k).to_string(), (*v).into());
    }
    serde_json::json!({
        "protocol": 1,
        "image": image,
        "artifacts": { "elf": exe },
        "verb": "run",
        "runner": { "package": NATIVE_RUNNER_PACKAGE, "name": NATIVE_RUNNER },
        "target": { "host": true },
        "console": { "kind": "stdio" },
        "args": args,
        "passthrough": passthrough,
        "provenance": { "runner": "nros-tests" },
    })
}

/// Rewrite a host image's command into `nros run --plan`.
///
/// `image` is the command the test would have spawned: the program is the
/// built executable, its arguments go into the plan's `passthrough`, and its
/// environment and working directory move onto the returned command.
/// `plan_args` are the plan's `args` (RFC-0118 D5), which the native runner
/// reads: `seed`, a Zephyr `native_sim` image's `--seed`, and `prefix`, a
/// command the image runs under (`stdbuf -oL -eL`), exactly what
/// `nros run --prefix` states.
///
/// # Errors
///
/// The `nros` CLI is not built, or the plan directory cannot be written.
pub fn host_image(image: &Command, plan_args: &[(&str, &str)]) -> TestResult<HostRun> {
    let nros = nros_cli()?;
    let program = PathBuf::from(image.get_program());
    let exe = std::path::absolute(&program).unwrap_or(program);
    let passthrough: Vec<String> = image
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();

    let (dir, mut command) = verb_command(nros, &host_plan(&exe, &passthrough, plan_args))?;
    for (k, v) in image.get_envs() {
        match v {
            Some(v) => command.env(k, v),
            None => command.env_remove(k),
        };
    }
    if let Some(cwd) = image.get_current_dir() {
        command.current_dir(cwd);
    }
    Ok(HostRun {
        command,
        image_line: crate::qemu::render_command(image),
        dir,
    })
}

/// Execute a plan `nros run` RESOLVED (its `--dry-run --json`), as written:
/// the run half of a resolve-then-run test, with nothing built.
///
/// # Errors
///
/// The `nros` CLI is not built, or the plan directory cannot be written.
pub fn resolved_plan(plan: &serde_json::Value) -> TestResult<HostRun> {
    let nros = nros_cli()?;
    let image_line = plan
        .pointer("/artifacts/elf")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("<no elf>")
        .to_string();
    let (dir, command) = verb_command(nros, plan)?;
    Ok(HostRun {
        command,
        image_line,
        dir,
    })
}

/// The `nros` CLI, as a path, for a test that drives a verb other than
/// `run --plan` (the resolve half of a resolve-then-run test).
///
/// # Errors
///
/// The `nros` CLI is not built.
pub fn nros_cli_path() -> TestResult<PathBuf> {
    nros_cli()
}

/// The `nros` CLI, or why no image can be run through `nros run --plan`.
fn nros_cli() -> TestResult<PathBuf> {
    crate::nros_cli_bin_path().ok_or_else(|| {
        TestError::ProcessFailed(
            "the `nros` CLI is not built, so no image can be run through `nros run --plan` \
             (run `just setup-cli`)"
                .into(),
        )
    })
}

/// Write `plan` into a fresh directory and return it with the command that
/// executes it: `nros run --plan <file> --workspace <dir> --nano-ros-path
/// <root> --router none`. The directory is the verb's workspace, so two cells
/// running the same image never share a run directory.
///
/// It is the command's working directory too, which the runner hands to the
/// image. Left unset, the image inherited the test binary's, the nextest crate
/// dir in the source tree, and whatever it wrote there stayed: a hosted Cyclone
/// image whose baked `cyclonedds.xml` turns tracing on opens its default
/// `<OutputFile>`, `cyclonedds.log`, in its working directory. Here the file
/// goes with the run, and a failing test keeps it ([`keep_failed_run_logs`]
/// copies every `*.log` in the directory). A test that sets the image's
/// directory still gets it ([`host_image`]).
fn verb_command(
    nros: PathBuf,
    plan: &serde_json::Value,
) -> TestResult<(tempfile::TempDir, Command)> {
    let dir = tempfile::Builder::new().prefix("nros-run-").tempdir()?;
    let file = dir.path().join("plan.json");
    let text = serde_json::to_string_pretty(plan)
        .map_err(|e| TestError::ProcessFailed(format!("serializing the run plan: {e}")))?;
    std::fs::write(&file, text)?;
    let mut command = Command::new(nros);
    command
        .arg("run")
        .arg("--plan")
        .arg(&file)
        .arg("--workspace")
        .arg(dir.path())
        .arg("--nano-ros-path")
        .arg(crate::project_root())
        .args(["--router", "none"])
        .current_dir(dir.path());
    Ok((dir, command))
}

/// The runner package and name for a QEMU guest (RFC-0119 D8).
pub const QEMU_RUNNER_PACKAGE: &str = "nros_runner_qemu";
/// The runner name the plan states for a QEMU guest.
pub const QEMU_RUNNER: &str = "qemu";

/// A QEMU boot as a RunPlan states it: the plan's QEMU `args`, which the
/// `qemu` runner renders through [`nros_qemu_ladder::plan_line`], and the
/// words that follow the kernel (`passthrough`).
///
/// The keys are the board descriptor's `[board.run.qemu]` facts (`system`,
/// `cpu`, `machine`, `icount`, `semihosting`, `nic`), or a fixed ladder board
/// (`board`, with `mac` and `net`). A board with a descriptor gets them FROM
/// it (`crate::qemu::DescriptorBoard::boot`, phase-544 W1); [`QemuBoot::table`]
/// is for a machine no descriptor states. A boot that needs a word those keys do
/// not state (`-smp`, a `-chardev`, a monitor socket) carries it in
/// `passthrough`, exactly as `nros run -- <args>` would.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QemuBoot {
    /// The plan's `args`.
    pub args: BTreeMap<String, String>,
    /// Words after the kernel image.
    pub passthrough: Vec<String>,
    /// Whether the descriptor this boot came from is a Zephyr board
    /// (`[[board]] platform = "zephyr"`), or `None` for a boot no descriptor
    /// states. [`crate::qemu::QemuProcess::start`] refuses an image of the
    /// other kind: a Zephyr image on the bare-metal mps2 descriptor boots, and
    /// even runs, with that board's semihosting and `-icount` (issue 2977).
    pub zephyr_board: Option<bool>,
}

impl QemuBoot {
    /// A table-shaped boot: `qemu-system-<system> -machine <machine>`.
    #[must_use]
    pub fn table(system: &str, machine: &str) -> Self {
        Self::default()
            .arg("system", system)
            .arg("machine", machine)
    }

    /// A fixed ladder board's boot ([`nros_qemu_ladder::Board`]).
    #[must_use]
    pub fn board(board: nros_qemu_ladder::Board) -> Self {
        Self::default().arg("board", board.word())
    }

    /// Set one plan arg.
    #[must_use]
    pub fn arg(mut self, key: &str, value: &str) -> Self {
        self.args.insert(key.to_string(), value.to_string());
        self
    }

    /// Append words after the kernel.
    #[must_use]
    pub fn then<S: AsRef<str>>(mut self, words: impl IntoIterator<Item = S>) -> Self {
        self.passthrough
            .extend(words.into_iter().map(|w| w.as_ref().to_string()));
        self
    }

    /// The emulator the plan's target names: `qemu:<machine>`, or the board
    /// word for a fixed ladder board.
    fn emulator(&self) -> String {
        let m = self
            .args
            .get("machine")
            .or_else(|| self.args.get("board"))
            .map_or("unknown", String::as_str);
        format!("qemu:{m}")
    }

    /// The console the guest writes to: semihosting when the boot enables it
    /// (the runner then reads QEMU's stderr as console too), else QEMU's
    /// stdio.
    fn console_kind(&self) -> &'static str {
        if self.args.contains_key("semihosting") {
            "semihosting"
        } else {
            "stdio"
        }
    }
}

/// The plan for a QEMU guest: what `nros run --dry-run --json` would print for
/// it, written by the harness. `qemu` is the resolved emulator binary, which
/// the plan's `tools` carry (the runner never searches `PATH`).
fn qemu_plan(elf: &Path, boot: &QemuBoot, exe: &str, qemu: &Path) -> serde_json::Value {
    let image = elf
        .file_name()
        .map_or_else(|| "image".to_string(), |n| n.to_string_lossy().into_owned());
    serde_json::json!({
        "protocol": 1,
        "image": image,
        "artifacts": { "elf": elf },
        "verb": "run",
        "runner": { "package": QEMU_RUNNER_PACKAGE, "name": QEMU_RUNNER },
        "target": { "emulator": boot.emulator() },
        "console": { "kind": boot.console_kind() },
        "args": boot.args,
        "tools": { exe: qemu },
        "passthrough": boot.passthrough,
        "provenance": { "runner": "nros-tests" },
    })
}

/// Boot `elf` under QEMU through `nros run --plan`, the `qemu` runner.
///
/// The emulator binary is the harness's one ladder
/// ([`crate::qemu::qemu_system_path`]), written into the plan's `tools`. The
/// returned [`HostRun::image_line`] is the QEMU line the runner executes,
/// rendered by the same function, pasteable into a shell (issue 0877).
///
/// # Errors
///
/// The args name no QEMU line, the `nros` CLI is not built, or the plan
/// directory cannot be written.
pub fn qemu_image(elf: &Path, boot: &QemuBoot) -> TestResult<HostRun> {
    let line = nros_qemu_ladder::plan_line(&boot.args).map_err(TestError::ProcessFailed)?;
    let nros = nros_cli()?;
    let elf = std::path::absolute(elf).unwrap_or_else(|_| elf.to_path_buf());
    let qemu = PathBuf::from(crate::qemu::qemu_system_path(&line.exe));
    let mut shown = Command::new(&qemu);
    shown
        .args(line.argv(&elf.display().to_string()))
        .args(&boot.passthrough);
    let (dir, command) = verb_command(nros, &qemu_plan(&elf, boot, &line.exe, &qemu))?;
    Ok(HostRun {
        command,
        image_line: crate::qemu::render_command(&shown),
        dir,
    })
}

/// The runner package and name for a Renode twin (RFC-0119 D8).
pub const RENODE_RUNNER_PACKAGE: &str = "nros_runner_renode";
/// The runner name the plan states for a Renode twin.
pub const RENODE_RUNNER: &str = "renode";

/// A board's Renode twin as its descriptor states it: `[board.run] emulator`
/// (`renode:<machine>`) and `[board.run.renode]`'s `link` and `console`
/// UARTs. Read from `packages/boards/<package>/nros-board.toml`, the file
/// `nros run` reads, so the harness restates no board fact.
fn renode_twin_facts(board_package: &str) -> TestResult<(String, serde_json::Value)> {
    let path = crate::project_root()
        .join("packages/boards")
        .join(board_package)
        .join("nros-board.toml");
    let text = std::fs::read_to_string(&path)?;
    let doc: toml::Table = toml::from_str(&text)
        .map_err(|e| TestError::ProcessFailed(format!("{}: {e}", path.display())))?;
    // `[[board]]`: the package's one board entry.
    let run = doc
        .get("board")
        .and_then(|b| b.as_array())
        .and_then(|b| b.first())
        .and_then(|b| b.get("run"))
        .ok_or_else(|| TestError::ProcessFailed(format!("{}: no [board.run]", path.display())))?;
    let emulator = run
        .get("emulator")
        .and_then(|e| e.as_str())
        .filter(|e| e.starts_with("renode:"))
        .ok_or_else(|| {
            TestError::ProcessFailed(format!(
                "{}: [board.run] emulator is not a `renode:<machine>`",
                path.display()
            ))
        })?
        .to_string();
    let mut args = serde_json::Map::new();
    if let Some(r) = run.get("renode").and_then(|r| r.as_table()) {
        for key in ["link", "console"] {
            if let Some(v) = r.get(key).and_then(|v| v.as_str()) {
                args.insert(key.into(), v.into());
            }
        }
    }
    Ok((emulator, serde_json::Value::Object(args)))
}

/// Boot a Zephyr `elf` in `board_package`'s Renode twin through `nros run
/// --plan`, the `renode` runner (issue 2375), with the image's serial link on
/// a pty the runner reports (`--router none`: nothing is started on the other
/// end, and the twin runs regardless).
///
/// Renode is the harness's one ladder ([`crate::renode::require_renode`],
/// `nros locate tool renode`), written into the plan's `tools`.
///
/// # Errors
///
/// The descriptor names no Renode twin, the `nros` CLI is not built, or the
/// plan directory cannot be written.
pub fn renode_image(elf: &Path, board_package: &str) -> TestResult<HostRun> {
    let (emulator, args) = renode_twin_facts(board_package)?;
    let nros = nros_cli()?;
    let renode = crate::renode::require_renode();
    let elf = std::path::absolute(elf).unwrap_or_else(|_| elf.to_path_buf());
    let image = elf
        .file_name()
        .map_or_else(|| "image".to_string(), |n| n.to_string_lossy().into_owned());
    let plan = serde_json::json!({
        "protocol": 1,
        "image": image,
        "artifacts": { "elf": elf },
        "verb": "run",
        "runner": { "package": RENODE_RUNNER_PACKAGE, "name": RENODE_RUNNER },
        "target": { "emulator": emulator },
        "console": { "kind": "serial" },
        "link": { "kind": "serial", "locator": "serial/renode-twin-pty", "rmw": "zenoh" },
        "args": args,
        "tools": { "renode": renode },
        "provenance": { "runner": "nros-tests" },
    });
    let (dir, command) = verb_command(nros, &plan)?;
    Ok(HostRun {
        command,
        image_line: format!("{} ({emulator}, {})", renode.display(), elf.display()),
        dir,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A failing run's logs are kept: every `*.log` under the run dir, each
    /// cut to its LAST `FAILED_RUN_LOG_CAP` bytes, named for the cell and the
    /// run dir so two images of one cell do not overwrite each other.
    #[test]
    fn a_failing_run_keeps_each_log_tail_under_a_cell_name() {
        let run = tempfile::Builder::new()
            .prefix("nros-run-")
            .tempdir()
            .unwrap();
        let image = run.path().join("build/nros/run/zephyr.exe");
        std::fs::create_dir_all(&image).unwrap();
        let mut big = vec![b'a'; FAILED_RUN_LOG_CAP];
        big.extend_from_slice(b"the last line\n");
        std::fs::write(image.join("console.log"), &big).unwrap();
        std::fs::write(image.join("plan.json"), "{}").unwrap();
        let dest = tempfile::tempdir().unwrap();

        let kept = keep_failed_run_logs(run.path(), dest.path(), "example_e2e::case_24");

        assert_eq!(
            kept.len(),
            1,
            "only the .log is kept, not plan.json: {kept:?}"
        );
        let name = kept[0].file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            name.starts_with("example_e2e__case_24--nros-run-"),
            "{name}"
        );
        assert!(
            name.ends_with("build_nros_run_zephyr.exe_console.log"),
            "{name}"
        );
        let text = std::fs::read(&kept[0]).unwrap();
        assert_eq!(text.len(), FAILED_RUN_LOG_CAP, "capped");
        assert!(
            text.ends_with(b"the last line\n"),
            "the END is kept, where an exit is"
        );
    }

    /// The drop keeps logs only while unwinding: a passing test leaves no
    /// trace in the build root.
    #[test]
    fn a_run_dropped_while_panicking_keeps_its_logs_and_a_passing_one_does_not() {
        let dest = crate::build_dir(crate::kind::FAILED_RUN_LOGS, &[]);
        let make = || {
            let (dir, command) = (
                tempfile::Builder::new()
                    .prefix("nros-run-")
                    .tempdir()
                    .unwrap(),
                Command::new("true"),
            );
            std::fs::write(dir.path().join("console.log"), "booted, then exit 1\n").unwrap();
            HostRun {
                command,
                image_line: String::new(),
                dir,
            }
        };
        let ours = |cell: &str| -> Vec<PathBuf> {
            std::fs::read_dir(&dest)
                .map(|it| {
                    it.flatten()
                        .map(|e| e.path())
                        .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with(cell))
                        .collect()
                })
                .unwrap_or_default()
        };

        let passing = "keep-logs-selftest-passing";
        std::thread::Builder::new()
            .name(passing.into())
            .spawn(move || drop(make()))
            .unwrap()
            .join()
            .unwrap();
        assert!(ours(passing).is_empty(), "a passing run kept logs");

        let failing = "keep-logs-selftest-failing";
        let joined = std::thread::Builder::new()
            .name(failing.into())
            .spawn(move || {
                let _run = make();
                panic!("the cell failed");
            })
            .unwrap()
            .join();
        assert!(joined.is_err());
        let kept = ours(failing);
        for p in &kept {
            let _ = std::fs::remove_file(p);
        }
        assert_eq!(kept.len(), 1, "a failing run kept {kept:?}");
    }

    /// The Nucleo's twin facts come from its descriptor, the file `nros run`
    /// reads (issue 2375).
    #[test]
    fn the_nucleo_twin_facts_come_from_its_descriptor() {
        let (emulator, args) = renode_twin_facts("nros-board-nucleo-f767zi-zephyr").unwrap();
        assert_eq!(emulator, "renode:nucleo_f767zi");
        assert_eq!(args["link"], "usart3");
        assert_eq!(args["console"], "usart6");
    }

    #[test]
    fn a_qemu_plan_names_the_qemu_runner_and_its_tool() {
        let boot = QemuBoot::table("arm", "lm3s6965evb")
            .arg("cpu", "cortex-m3")
            .arg("semihosting", "enable=on,target=native")
            .then(["-monitor", "none"]);
        let exe = nros_qemu_ladder::system_exe("arm");
        let path = format!("/q/bin/{exe}");
        let p = qemu_plan(Path::new("/b/app"), &boot, &exe, Path::new(&path));
        assert_eq!(p["runner"]["package"], QEMU_RUNNER_PACKAGE);
        assert_eq!(p["runner"]["name"], QEMU_RUNNER);
        assert_eq!(p["target"]["emulator"], "qemu:lm3s6965evb");
        assert_eq!(p["console"]["kind"], "semihosting");
        assert_eq!(p["tools"][exe.as_str()], path.as_str());
        assert_eq!(p["args"]["cpu"], "cortex-m3");
        assert_eq!(p["passthrough"][1], "none");
        let b = QemuBoot::board(nros_qemu_ladder::Board::NuttxArmVirt).arg("net", "none");
        assert_eq!(b.emulator(), "qemu:nuttx-arm-virt");
        assert_eq!(b.console_kind(), "stdio");
    }

    /// The line a failure reports is the ladder's rendering of the plan's
    /// args, plus the passthrough: the line the runner executes.
    #[test]
    fn a_qemu_runs_failure_line_is_the_runners_line() {
        if crate::nros_cli_bin_path().is_none() {
            crate::unmet!("nros CLI not built");
        }
        // Issue 2659 — a rendering test: name the QEMU so a host without the
        // pinned one is not refused for a line this test never runs.
        crate::qemu::pin_test_qemu("arm");
        let boot = QemuBoot::table("arm", "lm3s6965evb").then(["-smp", "cpus=1"]);
        let run = qemu_image(Path::new("/b/app"), &boot).unwrap();
        let want = nros_qemu_ladder::plan_line(&boot.args)
            .unwrap()
            .argv("/b/app")
            .join(" ");
        assert!(
            run.image_line.contains(&format!("{want} -smp cpus=1")),
            "{}",
            run.image_line
        );
        let plan: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(run.plan_path()).unwrap()).unwrap();
        assert_eq!(plan["artifacts"]["elf"], "/b/app");
        assert!(qemu_image(Path::new("/b/app"), &QemuBoot::default()).is_err());
    }

    #[test]
    fn the_plan_names_the_native_runner_and_carries_the_arguments() {
        let p = host_plan(
            Path::new("/b/talker"),
            &["--tcp".into(), "127.0.0.1:7447".into()],
            &[],
        );
        assert_eq!(p["runner"]["name"], NATIVE_RUNNER);
        assert_eq!(p["runner"]["package"], NATIVE_RUNNER_PACKAGE);
        assert_eq!(p["target"]["host"], true);
        assert_eq!(p["artifacts"]["elf"], "/b/talker");
        assert_eq!(p["image"], "talker");
        assert_eq!(p["passthrough"][1], "127.0.0.1:7447");
        assert!(p["args"].get("seed").is_none());
        let s = host_plan(
            Path::new("/native-sim-image/zephyr.exe"),
            &[],
            &[("seed", "42")],
        );
        assert_eq!(s["args"]["seed"], "42");
    }

    /// The image under `nros run` is found by walking the verb's descendants;
    /// a shell standing in for verb and runner shows the walk reaches a
    /// grandchild and matches it by executable.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_image_pid_is_the_descendant_running_the_image() {
        let sleep = std::path::PathBuf::from("/bin/sleep")
            .canonicalize()
            .unwrap();
        let mut verb = Command::new("sh")
            .args(["-c", "sh -c 'sleep 30; true' & wait"])
            .spawn()
            .unwrap();
        let mut found = None;
        for _ in 0..100 {
            found = image_pid(verb.id(), &sleep);
            if found.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let pid = found.expect("the grandchild sleep is found");
        assert_ne!(pid, verb.id());
        assert_eq!(
            std::fs::read_link(format!("/proc/{pid}/exe")).unwrap(),
            sleep
        );
        // SAFETY: signals the process this test spawned.
        unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
        let _ = verb.kill();
        let _ = verb.wait();
        assert_eq!(image_pid(verb.id(), &sleep), None);
    }

    /// `stop` takes down a group the verb started under it, which a SIGKILL to
    /// the verb's own group misses: a shell that `setsid`s a child stands in
    /// for `nros run` and its runner's group.
    #[cfg(target_os = "linux")]
    #[test]
    fn stop_kills_the_group_under_the_verb() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "setsid sleep 30 & wait"]);
        crate::process::set_new_process_group(&mut cmd);
        let mut verb = cmd.spawn().unwrap();
        let sleep = std::path::PathBuf::from("/bin/sleep")
            .canonicalize()
            .unwrap();
        let mut child = None;
        for _ in 0..100 {
            child = image_pid(verb.id(), &sleep);
            if child.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let child = child.expect("the setsid child is found");
        stop(&mut verb);
        let mut gone = false;
        for _ in 0..100 {
            // A zombie still answers kill(0); its state is what tells.
            let stat = std::fs::read_to_string(format!("/proc/{child}/stat")).unwrap_or_default();
            if stat.is_empty() || stat.split_whitespace().nth(2) == Some("Z") {
                gone = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(gone, "the child in its own group outlived stop()");
    }

    #[test]
    fn an_image_with_no_directory_runs_in_its_own_run_directory() {
        if crate::nros_cli_bin_path().is_none() {
            crate::unmet!("nros CLI not built");
        }
        // #5565: never the test binary's directory, which is in the
        // source tree; the run directory, which goes with the run.
        let run = host_image(&Command::new("/b/talker"), &[]).unwrap();
        let cwd = run.command.get_current_dir().expect("a working directory");
        assert_eq!(Some(cwd), run.plan_path().parent());
        assert_ne!(Some(cwd), std::env::current_dir().ok().as_deref());
        let plan = serde_json::json!({ "protocol": 1, "verb": "run" });
        let resolved = resolved_plan(&plan).unwrap();
        assert_eq!(
            resolved.command.get_current_dir(),
            resolved.plan_path().parent()
        );
    }

    #[test]
    fn the_command_keeps_the_image_environment_and_directory() {
        if crate::nros_cli_bin_path().is_none() {
            crate::unmet!("nros CLI not built");
        }
        let mut image = Command::new("/b/talker");
        image
            .arg("-x")
            .env("NROS_LOCATOR", "tcp/127.0.0.1:7447")
            .env_remove("ROS_DOMAIN_ID")
            .current_dir("/tmp");
        let run = host_image(&image, &[]).unwrap();
        let envs: Vec<_> = run.command.get_envs().collect();
        assert!(envs.contains(&(
            std::ffi::OsStr::new("NROS_LOCATOR"),
            Some(std::ffi::OsStr::new("tcp/127.0.0.1:7447"))
        )));
        assert!(envs.contains(&(std::ffi::OsStr::new("ROS_DOMAIN_ID"), None)));
        assert_eq!(run.command.get_current_dir(), Some(Path::new("/tmp")));
        let args: Vec<_> = run
            .command
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args[..3],
            ["run", "--plan", &run.plan_path().display().to_string()]
        );
        assert!(args.windows(2).any(|w| w == ["--router", "none"]));
        let plan: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(run.plan_path()).unwrap()).unwrap();
        assert_eq!(plan["passthrough"][0], "-x");
    }
}
