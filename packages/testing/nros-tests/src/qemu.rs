//! QEMU process fixture for embedded testing
//!
//! Provides managed QEMU guests for the FreeRTOS, NuttX, ThreadX and
//! bare-metal images.
//!
//! ## Launch convention — `nros run --plan` (phase-528 W5)
//!
//! A guest boots the way a user runs it: every `QemuProcess::start_*` builder
//! states a [`crate::run::QemuBoot`] — the RunPlan's QEMU `args` (READ from the
//! board descriptor's `[board.run.qemu]` through [`DescriptorBoard`] since
//! phase-544 W1, or a fixed ladder board) plus the words after the kernel — and
//! [`QemuProcess::start`] runs it through `nros run --plan` and the `qemu`
//! runner, which renders the line with `nros_qemu_ladder::plan_line`. No
//! builder here spells a QEMU command line or a descriptor board's fact, and
//! gate `check-harness-qemu-literals` keeps it that way.
//!
//! The emulator binary is still the harness's one ladder
//! ([`qemu_system_path`]), which the plan's `tools` carry. Consuming PREBUILT
//! ELFs (never building at run time) keeps the E1 no-compile rule: `--plan`
//! resolves and builds nothing.

use crate::{
    TestError, TestResult,
    process::{kill_process_group, set_new_process_group},
};
use std::{
    io::Read,
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

/// Issue 1851 — the ONE ladder for a QEMU system binary (`qemu-system-arm`,
/// `qemu-system-riscv64`, `qemu-system-aarch64`, …), the harness's spelling of
/// [`nros_qemu_ladder::locate`] (phase-517 W14 — the CLI's printed run commands
/// call the same function):
///
///   1. `QEMU_SYSTEM_<ARCH>` (e.g. `QEMU_SYSTEM_ARM`) — developer override /
///      CI pin.
///   2. The project-local prefix `<project_root>/build/qemu/bin/` (made by
///      `just qemu setup-qemu` / `just linux setup`); a prefix that is not the
///      pinned version PANICS here (issue 0930 — a test must not run on an
///      emulator nobody chose), where the CLI skips it.
///   3. The `nros setup` store, at the PINNED `[tool.qemu]` version.
///   4. `$PATH` — harness-only; the CLI has no such rung. So a host that never
///      ran setup still produces the documented precondition report rather
///      than an exec error.
///
/// Its shell twin is `nros_qemu_bin` (`scripts/lib/qemu-bin.sh`); the two must
/// answer alike, which is why neither the tests nor the recipes may launch a
/// `qemu-system-*` by bare name (gate `check-qemu-one-ladder`).
pub fn qemu_system_path(exe: &str) -> std::ffi::OsString {
    qemu_system_path_in(exe, "qemu", true)
}

/// [`qemu_system_path`] with the store row and the project-prefix rung named.
/// The ESP32 binary is a different QEMU (Espressif's fork, `[tool.esp32-qemu]`)
/// that the project prefix never holds, so it skips rung 2.
pub(crate) fn qemu_system_path_in(
    exe: &str,
    tool: &str,
    project_prefix: bool,
) -> std::ffi::OsString {
    let pin = nros_build_paths::sdk_pinned_version(tool);
    let getenv = |k: &str| std::env::var_os(k);
    let ctx = nros_qemu_ladder::Ctx {
        getenv: &getenv,
        // phase-334 W2.b step 2 — the Rust mirror of `nros_build_dir`.
        project_prefix: project_prefix.then(|| crate::build_dir(crate::kind::QEMU, &[])),
        store_dir: pin
            .as_ref()
            .map(|v| crate::store_root().join("sdk").join(tool).join(v)),
        pin,
        // Issue 2659 — what the store BUILDS, from the index, so a missing pin
        // for one of those targets is refused below instead of falling to
        // `$PATH`. `None` (no index, no `configure`) takes every target as the
        // store's, which refuses rather than guesses.
        store_targets: nros_build_paths::sdk_tool_source_configure(tool)
            .as_deref()
            .and_then(nros_qemu_ladder::targets_of_configure),
        stale_prefix: nros_qemu_ladder::StalePrefix::Refuse,
    };
    binary_for(nros_qemu_ladder::locate(exe, &ctx), exe, tool)
}

/// Issue 2659 — for a unit test that RENDERS a QEMU line and runs nothing:
/// answer rung 1 (`QEMU_SYSTEM_<ARCH>`) with a fixed path, so the test does
/// not depend on whether this host's store holds the pinned QEMU (the ladder
/// refuses a missing one, and a rendering test has no emulator to want).
#[cfg(test)]
pub(crate) fn pin_test_qemu(arch: &str) {
    let var = format!(
        "QEMU_SYSTEM_{}",
        arch.to_ascii_uppercase().replace('-', "_")
    );
    // SAFETY: nextest runs every test in its own process, so no other thread
    // reads the environment while this writes it.
    let exe = nros_qemu_ladder::system_exe(arch);
    unsafe { std::env::set_var(var, format!("/test/qemu/bin/{exe}")) };
}

/// The harness's policy over the ladder's answer: the binary a test runs, or a
/// refusal. Separate from [`qemu_system_path_in`] so each arm is unit-tested
/// without touching the host's store or `$PATH`.
fn binary_for(bin: nros_qemu_ladder::QemuBin, exe: &str, tool: &str) -> std::ffi::OsString {
    match bin {
        nros_qemu_ladder::QemuBin::Found { path, rung } => {
            if rung == "store" {
                // The store copy must also LOAD (`[tool.qemu] system`).
                if let Some(checked) = crate::nros_store_bin(tool, exe) {
                    return checked.into_os_string();
                }
            }
            path.into_os_string()
        }
        nros_qemu_ladder::QemuBin::RefusedPrefix { path, why } => panic!(
            "{} is not the QEMU the index pins: {why}. A test must not run on \
             an emulator nobody chose (issue 0930) -- re-provision it with \
             `just qemu setup-qemu`, or remove {} to use the store copy",
            path.display(),
            path.parent()
                .and_then(std::path::Path::parent)
                .unwrap_or(&path)
                .display()
        ),
        // Issue 2659 — the pinned QEMU is missing for a target the store builds.
        // Falling to `$PATH` ran the test on whatever QEMU the host had: on
        // 2026-11-16 a distro 6.2 HALTED a guest the pinned 11.0.0-nros8 ends
        // with `qemu: fatal: Lockup`, so a broken boot read green locally and
        // red in CI. Same rule as `RefusedPrefix` above: a test must not run
        // on an emulator nobody chose. Unmet, never a quiet substitute.
        nros_qemu_ladder::QemuBin::Missing { why } => crate::unmet!(
            "{why}. A test must not run on an emulator nobody chose (issue \
             2659): the store does not hold the pinned {exe}, and a {exe} on \
             $PATH is a different emulator, not a fallback"
        ),
        // A target the store does not build: the host's QEMU is the only one.
        nros_qemu_ladder::QemuBin::Host { .. } => std::ffi::OsString::from(exe),
    }
}

#[cfg(test)]
mod harness_policy_tests {
    use super::binary_for;

    /// GitHub #7144 -- a boot whose plan turns icount off is refused; the
    /// board's `shift=auto`, a fixed shift, and a ladder line (no `icount`
    /// key) are not.
    #[test]
    fn a_boot_with_icount_off_is_refused() {
        let boot = |v: Option<&str>| {
            let b = crate::run::QemuBoot::table("arm", "lm3s6965evb");
            match v {
                Some(v) => b.arg("icount", v),
                None => b,
            }
        };
        assert!(super::refuse_icount_off(&boot(Some("off"))).is_err());
        assert!(super::refuse_icount_off(&boot(Some("shift=auto"))).is_ok());
        assert!(super::refuse_icount_off(&boot(Some("shift=4"))).is_ok());
        assert!(super::refuse_icount_off(&boot(None)).is_ok());
    }
    use nros_qemu_ladder::{QemuBin, system_exe};

    /// Issue 2659: a missing pinned QEMU for a target the store builds is an
    /// unmet precondition, never the bare name (which `$PATH` would answer
    /// with whatever emulator the host has).
    #[test]
    #[should_panic(expected = "[UNMET PRECONDITION]")]
    fn a_missing_pin_is_unmet_not_path() {
        let _ = binary_for(
            QemuBin::Missing {
                why: format!("no {} (pinned 11.0.0-nros8)", system_exe("arm")),
            },
            &system_exe("arm"),
            "qemu",
        );
    }

    /// A target the store does not build is answered by the host's QEMU.
    #[test]
    fn a_target_the_store_does_not_build_uses_the_host() {
        let got = binary_for(
            QemuBin::Host {
                why: "the store builds arm, riscv64 only".into(),
            },
            &system_exe("x86_64"),
            "qemu",
        );
        assert_eq!(got, std::ffi::OsString::from(system_exe("x86_64")));
    }

    /// A rung that answered is run as found.
    #[test]
    fn a_found_binary_is_used_as_found() {
        let got = binary_for(
            QemuBin::Found {
                path: format!("/opt/q/bin/{}", system_exe("arm")).into(),
                rung: "env",
            },
            &system_exe("arm"),
            "qemu",
        );
        assert_eq!(
            got,
            std::ffi::OsString::from(format!("/opt/q/bin/{}", system_exe("arm")))
        );
    }
}

/// Issue 0930 — whether the project prefix holds the version `[tool.<tool>]`
/// pins ([`nros_qemu_ladder::prefix_matches_pin`] against this checkout's pin).
/// The ladder asks it itself; this spelling is for the unit test below.
#[cfg(test)]
pub(crate) fn project_prefix_matches_pin(prefix: &Path, tool: &str) -> Result<(), String> {
    nros_qemu_ladder::prefix_matches_pin(
        prefix,
        nros_build_paths::sdk_pinned_version(tool).as_deref(),
    )
}

/// The boot [`QemuProcess::start_nuttx_virt`] /[`QemuProcess::start_nuttx_riscv`]
/// state: the board's ladder line on user networking, or no NIC for a
/// boot-only image. The CLI's printed run command comes from the same line
/// (phase-517 W14).
pub fn nuttx_virt_boot(board: nros_qemu_ladder::Board, networking: bool) -> crate::run::QemuBoot {
    crate::run::QemuBoot::board(board).arg("net", if networking { "user" } else { "none" })
}

/// A fresh [`Command`] for [`qemu_system_path`]`(exe)`.
pub fn qemu_system_cmd(exe: &str) -> Command {
    Command::new(qemu_system_path(exe))
}

/// Whether [`qemu_system_path`]`(exe)` runs (`--version` succeeds).
pub fn qemu_system_available(exe: &str) -> bool {
    qemu_system_cmd(exe)
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Whether [`qemu_system_path`]`(exe)` runs and offers `machine`.
///
/// The question a precondition must ask is the one its BOOT needs: the binary
/// the boot helper will resolve, with the machine it will pass to `-M`.
pub fn qemu_system_has_machine(exe: &str, machine: &str) -> bool {
    let Ok(out) = qemu_system_cmd(exe).args(["-machine", "help"]).output() else {
        return false;
    };
    out.status.success()
        && String::from_utf8_lossy(&out.stdout)
            .lines()
            .any(|l| l.split_whitespace().next() == Some(machine))
}

/// Whether [`QemuProcess::start_nuttx_riscv`] can boot: its binary
/// (`qemu-system-riscv32` through [`qemu_system_path`]) with the `virt`
/// machine.
///
/// Issue 1884 — the NuttX riscv tests asked
/// ~~`crate::esp32::is_qemu_riscv32_available`~~ instead. That probe is for
/// ESP32-C3: it resolves the Espressif fork's store row and demands its
/// `esp32c3` machine, which a NuttX rv-virt image never uses. A stock
/// `qemu-system-riscv32` (apt `qemu-system-misc`, what the CI image installs)
/// boots the image and failed that probe, so the tier-2 `nuttx-riscv`
/// coordinate reported an unmet precondition on every host without the fork.
pub fn is_qemu_riscv32_virt_available() -> bool {
    qemu_system_has_machine(&nros_qemu_ladder::system_exe("riscv32"), "virt")
}

/// Whether the Zephyr `qemu_cortex_a53` SMP boot can run: its binary
/// (`qemu-system-aarch64` through [`qemu_system_path`]) with the `virt`
/// machine.
///
/// Issue 2113 — the `[tool.qemu]` store build targets arm and riscv64 only, so
/// this binary comes from the `qemu-system-aarch64` prereq (apt's
/// `qemu-system-arm` package ships it). Without one the boot used to die as a
/// bare ENOENT at spawn, naming no tool.
pub fn is_qemu_aarch64_virt_available() -> bool {
    qemu_system_has_machine(&nros_qemu_ladder::system_exe("aarch64"), "virt")
}

/// `qemu-system-arm` through [`qemu_system_path`].
pub fn qemu_system_arm_path() -> std::ffi::OsString {
    qemu_system_path(&nros_qemu_ladder::system_exe("arm"))
}

/// Convenience wrapper around [`qemu_system_arm_path`] that returns
/// a fresh [`Command`] preconfigured to invoke the resolved binary.
/// Prefer this over `Command::new("qemu-system-arm")` so future
/// `build/qemu/` patches propagate automatically (Phase 143).
pub fn qemu_system_arm_cmd() -> Command {
    Command::new(qemu_system_arm_path())
}

/// Best-effort discovery of the cargo workspace root by walking
/// Everything a guest prints, read off its pipes by one thread per stream
/// from the moment it is spawned (GitHub #7247).
///
/// The waits used to poll the pipes from the test's own thread, with a
/// 50 ms sleep when nothing was there. A test that stopped reading for a
/// while (between two phases, or a loaded host descheduling it) let the pipe
/// fill, and a full pipe is not harmless: under `-nographic` QEMU's stdout
/// is `O_NONBLOCK`, and a semihosting console writes it with a plain
/// `fwrite`, so the guest's lines were DROPPED (299 consecutive ones on
/// mps3-an536) while its timing stayed clean. A UART console blocks the
/// guest instead, which bends its timing. A reader that never stops makes
/// neither depend on what the test thread is doing.
///
/// Both streams are read: on bare-metal semihosting the log records go to
/// the guest's stderr (`hstderr()`), so a reader of stdout alone would see
/// a guest that logs as silent.
///
/// Bounded: what is read goes through [`crate::capture::append`], so a
/// guest that floods its console keeps a head, a marker saying how many
/// bytes were dropped, and a tail (issue 1697), never the host's memory.
struct ConsoleReader {
    shared: std::sync::Arc<ConsoleShared>,
}

struct ConsoleShared {
    state: std::sync::Mutex<ConsoleState>,
    changed: std::sync::Condvar,
}

#[derive(Default)]
struct ConsoleState {
    /// Read and not yet taken.
    pending: String,
    /// Streams still open.
    open: usize,
}

impl ConsoleReader {
    /// Take `child`'s stdout and stderr and start one reader thread for each.
    fn spawn(child: &mut Child) -> Self {
        let streams: [Option<Box<dyn Read + Send>>; 2] = [
            child
                .stdout
                .take()
                .map(|s| Box::new(s) as Box<dyn Read + Send>),
            child
                .stderr
                .take()
                .map(|s| Box::new(s) as Box<dyn Read + Send>),
        ];
        let streams: Vec<_> = streams.into_iter().flatten().collect();
        let shared = std::sync::Arc::new(ConsoleShared {
            state: std::sync::Mutex::new(ConsoleState {
                pending: String::new(),
                open: streams.len(),
            }),
            changed: std::sync::Condvar::new(),
        });
        for mut stream in streams {
            let shared = std::sync::Arc::clone(&shared);
            std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                loop {
                    let n = match stream.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    if let Ok(mut st) = shared.state.lock() {
                        crate::capture::append(&mut st.pending, &buf[..n]);
                    }
                    shared.changed.notify_all();
                }
                if let Ok(mut st) = shared.state.lock() {
                    st.open = st.open.saturating_sub(1);
                }
                shared.changed.notify_all();
            });
        }
        Self { shared }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ConsoleState> {
        // A reader thread holds the lock only to append; a poisoned lock
        // still holds everything read before the panic.
        self.shared
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Append everything read so far to `dst`, waiting up to `timeout` for
    /// something to arrive when nothing has. Returns whether anything was
    /// appended.
    fn take_into(&self, dst: &mut String, timeout: Duration) -> bool {
        let mut st = self.lock();
        if st.pending.is_empty() && st.open > 0 {
            st = self
                .shared
                .changed
                .wait_timeout_while(st, timeout, |s| s.pending.is_empty() && s.open > 0)
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
        if st.pending.is_empty() {
            return false;
        }
        dst.push_str(&std::mem::take(&mut st.pending));
        true
    }

    /// The process has exited: wait up to `grace` for its streams to close
    /// (whatever it wrote last is still in the pipe), then append the rest.
    fn finish_into(&self, dst: &mut String, grace: Duration) {
        let st = self.lock();
        let mut st = self
            .shared
            .changed
            .wait_timeout_while(st, grace, |s| s.open > 0)
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .0;
        dst.push_str(&std::mem::take(&mut st.pending));
    }
}

/// How long a wait gives a guest's streams to close once its process has
/// exited. A grandchild that still holds the pipe must not hang the wait.
const EXIT_DRAIN_GRACE: Duration = Duration::from_secs(2);

/// How long one turn of a wait loop blocks for new output before it checks
/// the process and its deadline again.
const WAIT_TURN: Duration = Duration::from_millis(50);

// phase-334 W2.b step 2 — the private `project_root()` walk-up that used to
// live here is GONE, not silenced. Its only caller was `qemu_system_arm_path`,
// and the root it recomputed is what `crate::build_dir` already derives. Two
// spellings of "where is the repo" is the R3 drift this step exists to remove;
// keeping it behind an `#[allow(dead_code)]` would have preserved the second
// spelling for the next caller to find.

/// Managed QEMU process for Cortex-M3 emulation
///
/// Starts QEMU with semihosting enabled and captures output.
/// Automatically kills the process on drop.
///
/// # Example
///
/// ```ignore
/// use nros_tests::fixtures::QemuProcess;
/// use std::path::Path;
///
/// let binary = Path::new("target/thumbv7m-none-eabi/release/my-test");
/// let mut qemu = QemuProcess::start_cortex_m3(binary).unwrap();
/// let output = qemu.wait_for_output(Duration::from_secs(30)).unwrap();
/// assert!(output.contains("[PASS]"));
/// ```
pub struct QemuProcess {
    /// The `nros run --plan` process (phase-528 W5): the verb, which runs the
    /// `qemu` runner, which runs QEMU.
    handle: Child,
    /// The QEMU line the runner executes — see [`QemuProcess::command_line`].
    cmdline: String,
    /// The plan directory, which must outlive the process.
    _run: Box<crate::run::HostRun>,
    /// What the guest prints, read as it prints it (GitHub #7247).
    console: ConsoleReader,
    /// Issue 2816 — output a satisfied wait read past what satisfied it,
    /// replayed at the start of every later read of this guest
    /// ([`crate::process::satisfied_prefix_len`]).
    carry: String,
}

/// Render a spawned command as a line a human can paste into a shell.
///
/// Issue 0877 — "run it by hand with the harness's own QEMU arguments" is only
/// a valid experiment if the hand run uses the harness's own QEMU BINARY, and
/// nothing here ever said which one that is. [`qemu_system_arm_path`] prefers
/// `build/qemu/bin/qemu-system-arm` (our LAN9118 flow-control patch, issues
/// 0830 / 0917) over the `qemu-system-arm` a shell resolves from `$PATH`, so
/// copying the ARGUMENTS alone silently swaps the emulated NIC's RX flow
/// control for a different implementation — the one component a delivery
/// failure is most likely to be about. Recording the resolved program next to
/// its arguments makes the two runs comparable.
///
/// Quoting is the conservative kind: anything outside a known-safe set is
/// single-quoted, so the line is pasteable rather than merely readable.
pub(crate) fn render_command(cmd: &Command) -> String {
    fn quote(word: &str) -> String {
        let safe = |c: char| c.is_ascii_alphanumeric() || "_-./=:,@%+".contains(c);
        if !word.is_empty() && word.chars().all(safe) {
            word.to_string()
        } else {
            format!("'{}'", word.replace('\'', r"'\''"))
        }
    }
    let mut out = quote(&cmd.get_program().to_string_lossy());
    for arg in cmd.get_args() {
        out.push(' ');
        out.push_str(&quote(&arg.to_string_lossy()));
    }
    out
}

impl QemuProcess {
    /// Boot `binary` as `boot` states it, through `nros run --plan` and the
    /// `qemu` runner (phase-528 W5), recording the QEMU line for failure
    /// messages.
    ///
    /// THE one spawn point for every `start_*` builder in this file, so a new
    /// builder cannot forget to record what it ran (issue 0877), and none
    /// spells a QEMU command line: each states the plan's QEMU args, which the
    /// runner renders.
    pub fn start(binary: &Path, boot: crate::run::QemuBoot) -> TestResult<Self> {
        if !binary.exists() {
            return Err(TestError::BuildFailed(format!(
                "Binary not found: {}",
                binary.display()
            )));
        }
        if let Some(zephyr_board) = boot.zephyr_board {
            refuse_image_of_the_other_kind(binary, zephyr_board)?;
        }
        refuse_icount_off(&boot)?;
        let mut run = crate::run::qemu_image(binary, &boot)?;
        let mut cmd = run.take_command();
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        // `nros run` owns a group of its own: `crate::run::stop` kills it
        // before the verb, and a dying test binary SIGTERMs the verb.
        #[cfg(unix)]
        crate::process::set_orphan_group_suicide(&mut cmd);
        let mut handle = cmd.spawn()?;
        let console = ConsoleReader::spawn(&mut handle);
        Ok(Self {
            handle,
            cmdline: run.image_line.clone(),
            _run: Box::new(run),
            console,
            carry: String::new(),
        })
    }

    /// The QEMU line this guest was started with, pasteable into a shell: the
    /// `qemu` runner's rendering of the plan, which is what it executed.
    ///
    /// Assertion messages that report "the guest did nothing" must carry this:
    /// the RTOS lanes run under `--failure-output never` (see the `just
    /// <platform> test` recipes), so anything printed with `eprintln!` is
    /// discarded and only the panic text survives. Issue 0877 is what that
    /// costs — a report whose central experiment was a hand run that could not
    /// have used the same emulator, with nothing in the failure output to say
    /// so.
    #[must_use]
    pub fn command_line(&self) -> &str {
        &self.cmdline
    }

    /// Start QEMU Cortex-M3 emulator with semihosting
    ///
    /// Uses the LM3S6965EVB machine which supports semihosting output.
    pub fn start_cortex_m3(binary: &Path) -> TestResult<Self> {
        Self::start(
            binary,
            crate::run::QemuBoot::table("arm", "lm3s6965evb")
                .arg("cpu", "cortex-m3")
                .arg(
                    "semihosting",
                    nros_orchestration_ir::target_exec::QEMU_SEMIHOSTING_CONFIG,
                ),
        )
    }

    /// Start QEMU with MPS2-AN385 machine (Cortex-M3 + LAN9118 Ethernet),
    /// no NIC configured: the board's boot as its descriptor states it
    /// ([`MPS2_AN385`]), with the NIC left off.
    pub fn start_mps2_an385(binary: &Path) -> TestResult<Self> {
        Self::start(binary, MPS2_AN385.boot()?)
    }

    /// Start QEMU with MPS2-AN385 machine + LAN9118 slirp networking
    ///
    /// Uses the MPS2-AN385 machine with a LAN9118 Ethernet controller in QEMU's
    /// user-mode (slirp) networking. Each QEMU instance gets its own fully
    /// isolated NAT stack — no TAP devices, no bridge, no sudo needed.
    ///
    /// The firmware connects to the host via slirp gateway `10.0.2.2`. The
    /// firmware's `config.toml` must use the `10.0.2.0/24` subnet with gateway
    /// `10.0.2.2` and a unique guest IP per instance.
    ///
    /// Uses `-icount shift=auto` to synchronize QEMU's virtual clock with
    /// wall-clock time. Without this, hardware timers (CMSDK Timer0) race ahead
    /// during WFI, causing zenoh-pico timeouts to expire before network I/O
    /// completes. See `book-internals/src/testing/qemu-icount.md`.
    pub fn start_mps2_an385_networked(binary: &Path) -> TestResult<Self> {
        Self::start(binary, mps2_an385_networked_boot()?)
    }

    /// [`Self::start_mps2_an385_networked`] at a fixed `-icount`
    /// ([`MPS2_AN385_CORE_ICOUNT`]), for a cell that asserts a bound on the
    /// guest's own clock: a busy guest's time is then its instruction count.
    /// An idle one (`wfi`) still advances at wall-clock speed (`sleep=on`,
    /// which the network needs), so a bound measured across an idle stretch
    /// carries the host's scheduling jitter.
    pub fn start_mps2_an385_networked_measured(
        binary: &Path,
    ) -> TestResult<crate::guest_time::MeasuredQemu> {
        crate::guest_time::MeasuredQemu::new(
            Self::start(
                binary,
                mps2_an385_networked_boot()?.arg("icount", MPS2_AN385_CORE_ICOUNT),
            )?,
            MPS2_AN385_CORE_ICOUNT,
        )
    }

    /// [`Self::start_mps2_an385_networked`] on the network the IMAGE states
    /// (RFC-0103 D10a, phase-497 W3): `nic` is the `-nic` value of its
    /// interface, from [`image_nic`] — QEMU's own user-mode network, a host
    /// bridge, or a TAP.
    pub fn start_mps2_an385_on(binary: &Path, nic: &str) -> TestResult<Self> {
        Self::start(binary, MPS2_AN385.boot()?.arg("nic", nic))
    }

    /// Boot a Zephyr image on QEMU's user network, from `board`'s descriptor,
    /// after holding the descriptor to the image's own west `run_qemu` line
    /// ([`crate::zephyr::west_qemu_boot`], issue 2379).
    pub fn start_zephyr_networked(board: DescriptorBoard, binary: &Path) -> TestResult<Self> {
        Self::start(binary, crate::zephyr::west_qemu_boot(board, binary)?)
    }

    /// [`Self::start_zephyr_networked`] on the Zephyr MPS2-AN385 board at a
    /// fixed `-icount` ([`MPS2_AN385_CORE_ICOUNT`]), for a cell that asserts a
    /// bound on the guest's own clock (issue 2252).
    pub fn start_zephyr_mps2_an385_networked_measured(
        binary: &Path,
    ) -> TestResult<crate::guest_time::MeasuredQemu> {
        crate::guest_time::MeasuredQemu::new(
            Self::start(
                binary,
                crate::zephyr::west_qemu_boot(MPS2_AN385_ZEPHYR, binary)?
                    .arg("icount", MPS2_AN385_CORE_ICOUNT),
            )?,
            MPS2_AN385_CORE_ICOUNT,
        )
    }

    /// [`Self::start_zephyr_networked`] on the Zephyr MPS2-AN385 board plus a
    /// QEMU human monitor on a unix socket (issue 1036).
    pub fn start_zephyr_mps2_an385_networked_with_monitor(
        binary: &Path,
        monitor_socket: &Path,
    ) -> TestResult<Self> {
        Self::start(
            binary,
            crate::zephyr::west_qemu_boot(MPS2_AN385_ZEPHYR, binary)?
                .then(monitor_args(monitor_socket)),
        )
    }

    // phase-484 W4b-2 (RFC-0103 D10) — the FreeRTOS QEMU boards sit on QEMU's
    // own SLIRP network like every other QEMU board, so they boot with
    // `start_mps2_an385_networked`, the one MPS2 launcher.

    /// Start QEMU `mps3-an536` (Cortex-R52) on a multicast-socket LAN.
    ///
    /// Issue 1624 — the FreeRTOS AN536 board's runner (its `nros-board.toml`)
    /// with a LAN9118 on a `-net socket,mcast` backend: no `sudo`, no tap, and
    /// unlike slirp it carries the SPDP multicast a CycloneDDS participant
    /// sends. A guest alone on the group still delivers to itself, which is
    /// what an in-image talker + listener needs.
    pub fn start_mps3_an536_mcast(binary: &Path, mcast_addr_port: &str) -> TestResult<Self> {
        let model = MPS3_AN536.nic_model()?;
        Self::start(
            binary,
            MPS3_AN536.boot()?.arg(
                "nic",
                &format!("socket,model={model},mcast={mcast_addr_port}"),
            ),
        )
    }

    /// Boot `built` the way `nros run <image>` would: the plan the CLI
    /// resolves for `image` in `workspace` (`nros run --dry-run --json`), its
    /// QEMU args as they are, so the harness spells no part of the line.
    /// The plan must name `built` as its kernel: a plan for some other build
    /// of the image is refused rather than booted with this one's ELF.
    ///
    /// GitHub #7116 -- what a guest's network needs (a Cyclone guest's
    /// forwarded ports, from its baked config and domain) is the CLI's to
    /// derive, so a test that typed them could pass while `nros run` could
    /// not reach the same image.
    pub fn start_as_nros_run(image: &str, workspace: &Path, built: &Path) -> TestResult<Self> {
        let nros = crate::run::nros_cli_path()?;
        let out = std::process::Command::new(&nros)
            .args(["run", image, "--dry-run", "--json", "--workspace"])
            .arg(workspace)
            .arg("--nano-ros-path")
            .arg(crate::project_root())
            .output()?;
        if !out.status.success() {
            return Err(TestError::ProcessFailed(format!(
                "`nros run {image} --dry-run --json` failed ({}):\n{}",
                out.status,
                String::from_utf8_lossy(&out.stderr)
            )));
        }
        let plan: serde_json::Value = serde_json::from_slice(&out.stdout).map_err(|e| {
            TestError::ProcessFailed(format!("`nros run {image} --dry-run --json`: {e}"))
        })?;
        let elf = plan
            .pointer("/artifacts/elf")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| {
                TestError::ProcessFailed(format!("the plan names no `elf`:\n{plan:#}"))
            })?;
        let same = std::fs::canonicalize(elf).ok() == std::fs::canonicalize(built).ok();
        if !same {
            return Err(TestError::ProcessFailed(format!(
                "`nros run {image}` would boot {elf}, not the fixture {}",
                built.display()
            )));
        }
        let args = plan["args"]
            .as_object()
            .map(|m| {
                m.iter()
                    .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                    .collect()
            })
            .unwrap_or_default();
        let passthrough = plan["passthrough"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        Self::start(
            built,
            crate::run::QemuBoot {
                args,
                passthrough,
                zephyr_board: None,
            },
        )
    }

    /// Start QEMU `mps3-an536` on user-mode networking with no forwarded
    /// port: a zenoh client only dials out, to the host at `10.0.2.2`, so
    /// nothing on the host has to reach the guest (issue #6315). Each guest gets
    /// its own user network, so two of them share no LAN and meet only at
    /// the host's router.
    pub fn start_mps3_an536_user(binary: &Path) -> TestResult<Self> {
        let model = MPS3_AN536.nic_model()?;
        Self::start(
            binary,
            MPS3_AN536
                .boot()?
                .arg("nic", &format!("user,model={model}")),
        )
    }

    /// [`Self::start_mps3_an536_user`], with the image asked to stream its
    /// callback trace to `trace` on the host over semihosting: the argument
    /// `nros run --trace` adds, from the same helper
    /// ([`nros_orchestration_ir::target_exec::with_trace_file`]).
    /// GitHub #7073.
    pub fn start_mps3_an536_user_traced(binary: &Path, trace: &Path) -> TestResult<Self> {
        let model = MPS3_AN536.nic_model()?;
        let mut boot = MPS3_AN536
            .boot()?
            .arg("nic", &format!("user,model={model}"));
        let asked = nros_orchestration_ir::target_exec::with_trace_file(
            &mut boot.args,
            &trace.display().to_string(),
        )
        .map_err(TestError::ProcessFailed)?;
        if !asked {
            return Err(TestError::ProcessFailed(format!(
                "{}: the board states no semihosting, so the image cannot write a trace file",
                MPS3_AN536.descriptor_path().display()
            )));
        }
        Self::start(binary, boot)
    }

    /// Start QEMU `mps3-an536` with its LAN9118 on a 100 Mbps
    /// [`crate::wire::WireLink`] whose far end is QEMU's user network with
    /// `hostfwd`, so a host peer reaches the guest exactly as through
    /// [`Self::start_as_nros_run`] on the slirp Cyclone image, but a burst reaches the NIC at line
    /// rate and a frame the NIC cannot take is lost (issue 0917).
    #[cfg(unix)]
    pub fn start_mps3_an536_wire(
        binary: &Path,
        wire: &crate::wire::WireLink,
        hostfwd: &str,
    ) -> TestResult<Self> {
        let model = MPS3_AN536.nic_model()?;
        Self::start(
            binary,
            MPS3_AN536.boot()?.then(wire.qemu_args(&model, hostfwd)),
        )
    }

    /// Start QEMU with MPS2-AN385 machine + external serial device
    ///
    /// Connects UART0 to the given serial device path (e.g., a socat PTY).
    /// `-monitor none` keeps QEMU's monitor off the console: with UART0 on the
    /// chardev, `-nographic` would otherwise put the monitor on stdio.
    /// Semihosting output goes to stdout via the ARM semihosting interface.
    ///
    /// `-icount shift=auto` synchronizes the virtual clock with wall-clock
    /// time. The firmware uses CMSDK Timer0 (hardware timer) for zenoh-pico
    /// timeouts. Without icount, WFI advances virtual time instantly, causing
    /// timeouts to fire before serial I/O through zenohd completes.
    ///
    /// # Arguments
    /// * `binary` - Path to the ARM ELF binary to run
    /// * `serial_path` - Host serial device path (e.g., `/tmp/serial-a`)
    pub fn start_mps2_an385_with_serial(binary: &Path, serial_path: &str) -> TestResult<Self> {
        Self::start(
            binary,
            MPS2_AN385.boot()?.then([
                "-chardev".to_string(),
                format!("serial,id=ser0,path={serial_path}"),
                "-serial".to_string(),
                "chardev:ser0".to_string(),
                "-monitor".to_string(),
                "none".to_string(),
            ]),
        )
    }

    /// Wait for QEMU to produce output and exit
    ///
    /// # Arguments
    /// * `timeout` - Maximum time to wait
    ///
    /// # Returns
    /// The combined stdout/stderr output
    ///
    /// **Drains (issue 2816).** It starts from what an earlier wait carried and
    /// returns everything up to the end, keeping nothing.
    pub fn wait_for_output(&mut self, timeout: Duration) -> TestResult<String> {
        let start = Instant::now();
        let mut output = std::mem::take(&mut self.carry);
        loop {
            if start.elapsed() > timeout {
                crate::run::stop(&mut self.handle);
                if output.is_empty() {
                    return Err(TestError::Timeout);
                }
                break;
            }

            match self.handle.try_wait() {
                Ok(Some(_status)) => {
                    self.console.finish_into(&mut output, EXIT_DRAIN_GRACE);
                    break;
                }
                Ok(None) => {
                    self.console.take_into(&mut output, WAIT_TURN);
                    // Check for test completion markers
                    if output.contains("All tests passed")
                        || output.contains("Benchmark complete")
                        || output.contains("TEST COMPLETE")
                        || output.contains("QEMU: Terminated")
                        || output.contains(crate::output::SERVICE_RESULT_PREFIX)
                        || output.contains(crate::output::ACTION_RESULT_PREFIX)
                    {
                        std::thread::sleep(Duration::from_millis(100));
                        crate::run::stop(&mut self.handle);
                        break;
                    }
                }
                Err(_) => break,
            }
        }

        Ok(output)
    }

    /// Wait until the output contains `pattern` — the STRICT wait. Kills the
    /// process on timeout.
    ///
    /// `Ok(output)` means the pattern appeared. `Err` means it did not, whether
    /// because the timeout elapsed or because QEMU exited first, and quotes the
    /// output collected so far.
    ///
    /// Issue 0471 was filed against [`crate::process::ManagedProcess`]; this is
    /// the same defect in the same shape, found by fixing the class rather than
    /// the reported site. Both types had TWO lenient returns — timeout with
    /// non-empty output, and process exit — and on an emulator target the exit
    /// path is the common one, so this copy mattered more.
    ///
    /// When a missing pattern is not itself the failure, use
    /// [`Self::collect_until`].
    ///
    /// **Carries (issue 2816).** It starts from what an earlier wait carried,
    /// returns output only through its satisfying line, and keeps the rest for
    /// the next wait on this process, so two markers printed in one write are
    /// two successful waits.
    pub fn wait_for_output_pattern(
        &mut self,
        pattern: &str,
        timeout: Duration,
    ) -> TestResult<String> {
        let out = self.collect_until_inner(pattern, timeout)?;
        if out.contains(pattern) {
            Ok(out)
        } else {
            Err(TestError::ProcessFailed(format!(
                "qemu did not print `{pattern}` within {timeout:?}. Output:\n{out}"
            )))
        }
    }

    /// Wait until EVERY pattern in `patterns` has appeared, then return the
    /// accumulated output. Errors naming the ones still missing at the
    /// deadline.
    ///
    /// issue 0636 — the wait to use when the rule is "each of these must
    /// report". [`Self::wait_for_output_pattern`] returns at the first match,
    /// which for a per-sched-task rule means the assertion runs against a log that
    /// was cut mid-boot; the failure then reads as a dropped dim rather than as
    /// a short read, which is the most expensive kind of wrong.
    /// Each GROUP must be satisfied by ANY of its alternatives — the shape a
    /// per-sched-task rule actually has, where a sched task may report either its accept
    /// marker or its loud-failure marker and both count as "it reported".
    /// A single-element group degenerates to "this must appear".
    ///
    /// **Drains (issue 2816).** It starts from what an earlier wait carried and
    /// returns EVERYTHING it read, keeping nothing: callers count what comes
    /// back, and "at least N" is how a test drains a free-running producer. So
    /// a pattern wait after it cannot see a line it already read.
    pub fn wait_for_output_each(
        &mut self,
        groups: &[Vec<String>],
        timeout: Duration,
    ) -> TestResult<String> {
        let satisfied = |o: &str, g: &Vec<String>| g.iter().any(|p| o.contains(p.as_str()));
        let out =
            self.collect_until_pred(|o| groups.iter().all(|g| satisfied(o, g)), false, timeout)?;
        let missing: Vec<String> = groups
            .iter()
            .filter(|g| !satisfied(&out, g))
            .map(|g| g.join(" | "))
            .collect();
        if missing.is_empty() {
            Ok(out)
        } else {
            Err(TestError::ProcessFailed(format!(
                "qemu did not print {} within {timeout:?}: {}. Output:\n{out}",
                if missing.len() == 1 { "this" } else { "these" },
                missing.join(", ")
            )))
        }
    }

    /// Collect output, stopping early once `pattern` appears — the LENIENT wait.
    ///
    /// Returns whatever QEMU printed, pattern or not. Correct for readiness
    /// waits and for tests that assert on the content themselves (and want the
    /// output in their own failure message). See
    /// [`crate::process::ManagedProcess::collect_until`].
    ///
    /// Returns `String`, not `TestResult`, to match `ManagedProcess` — callers
    /// use the value in their own assertion message. A harness-level failure
    /// (stdout already taken, or QEMU silent until the deadline) is rendered
    /// INTO the returned text rather than dropped, so the assertion that
    /// follows prints the reason instead of an empty diff.
    ///
    /// **Carries (issue 2816).** It starts from what an earlier wait carried,
    /// returns output only through its satisfying line, and keeps the rest for
    /// the next wait on this process, so two markers printed in one write are
    /// two successful waits.
    pub fn collect_until(&mut self, pattern: &str, timeout: Duration) -> String {
        match self.collect_until_inner(pattern, timeout) {
            Ok(out) => out,
            Err(e) => format!("<no output collected: {e}>"),
        }
    }

    fn collect_until_inner(&mut self, pattern: &str, timeout: Duration) -> TestResult<String> {
        // Issue 2286 — the line holding the match must be complete (or have
        // sat open for the grace), or a caller asserting on the rest of that
        // line reads half of it.
        let seen_open = std::cell::Cell::new(None);
        self.collect_until_pred(
            |out| crate::process::pattern_line_ready(out, pattern, &seen_open),
            true,
            timeout,
        )
    }

    /// Collect output, stopping early once `pattern` has appeared `expected`
    /// times — the COUNTING sibling of [`Self::collect_until`], lenient in
    /// exactly the same way.
    ///
    /// This is the wait for a FREE-RUNNING producer, which is the one shape
    /// [`Self::wait_for_output`] cannot serve: that call is run-to-completion
    /// (it kills the guest at the deadline), so pointing it at a node with no
    /// terminal state silently makes the timeout the node's LIFETIME —
    /// issue 1013, where a 15 s window ended a 1 Hz talker after twelve
    /// publishes and the cell still reported PASS. A count says what such a
    /// test actually means: "keep it alive until it has produced this much".
    ///
    /// Returns whatever was printed, count reached or not, so the caller can
    /// assert on the count itself and put the real transcript in its own
    /// failure message.
    ///
    /// **Drains (issue 2816).** It starts from what an earlier wait carried and
    /// returns EVERYTHING it read, keeping nothing: callers count what comes
    /// back, and "at least N" is how a test drains a free-running producer. So
    /// a pattern wait after it cannot see a line it already read.
    pub fn collect_until_count(
        &mut self,
        pattern: &str,
        expected: usize,
        timeout: Duration,
    ) -> String {
        match self.collect_until_pred(
            |out| out.matches(pattern).count() >= expected,
            false,
            timeout,
        ) {
            Ok(out) => out,
            Err(e) => format!("<no output collected: {e}>"),
        }
    }

    /// The general form: collect until `done` accepts the accumulated output,
    /// or the deadline passes.
    ///
    /// issue 0636 — [`Self::wait_for_output_pattern`] stops at the FIRST match
    /// and then the caller kills QEMU, so a test whose rule needs SEVERAL
    /// distinct markers only sees the later ones if they happened to land in
    /// the same buffer flush. That is a coin flip, not a wait: the multi-sched-task
    /// sched-dim cells assert one marker PER TIER, and the third tier's line
    /// went missing in 2 of 8 runs purely because the reader had already
    /// returned. Waiting on a predicate lets the caller say "all of them".
    ///
    /// `carry` (issue 2816): a single-pattern wait keeps what it read past its
    /// satisfying line for the next wait. A count or multi-group wait returns
    /// everything it read, because its callers count what came back: a
    /// "wait for at least N" is how a test drains what a producer printed.
    fn collect_until_pred(
        &mut self,
        done: impl Fn(&str) -> bool,
        carry: bool,
        timeout: Duration,
    ) -> TestResult<String> {
        let start = Instant::now();
        let mut output = std::mem::take(&mut self.carry);
        loop {
            if start.elapsed() > timeout {
                crate::run::stop(&mut self.handle);
                if output.is_empty() {
                    return Err(TestError::Timeout);
                }
                break;
            }

            match self.handle.try_wait() {
                Ok(Some(_)) => {
                    self.console.finish_into(&mut output, EXIT_DRAIN_GRACE);
                    break;
                }
                Ok(None) => {
                    self.console.take_into(&mut output, WAIT_TURN);
                    if done(&output) {
                        if carry {
                            let cut = crate::process::satisfied_prefix_len(&output, &done);
                            crate::process::keep_tail(&mut self.carry, &mut output, cut);
                        }
                        return Ok(output);
                    }
                }
                Err(_) => break,
            }
        }

        Ok(output)
    }

    /// Whatever the guest has printed since the last read, without waiting
    /// and without stopping it. Every `collect_until*` wait stops the guest at
    /// its deadline, so a test that needs to read between two phases of a
    /// running guest reads with this.
    ///
    /// **Drains (issue 2816).** It starts from what an earlier wait carried and
    /// returns everything up to the end, keeping nothing.
    pub fn read_pending(&mut self) -> String {
        let mut output = std::mem::take(&mut self.carry);
        self.console.take_into(&mut output, Duration::ZERO);
        output
    }

    /// Kill the QEMU process: the groups under `nros run`, then the verb
    /// ([`crate::run::stop`]).
    pub fn kill(&mut self) {
        crate::run::stop(&mut self.handle);
    }

    /// Check if QEMU is still running
    pub fn is_running(&mut self) -> bool {
        matches!(self.handle.try_wait(), Ok(None))
    }

    /// Wait up to `timeout` for QEMU to exit on its own and return its status,
    /// or `None` if it is still running then (the caller decides whether that
    /// is a failure — most images spin forever).
    ///
    /// Issue 1770 — an image that ENDS does so through semihosting, and QEMU's
    /// exit status is then the image's verdict. That is only worth reading if
    /// it carries the app's status: the FreeRTOS C/C++ entry used the A64
    /// `SYS_EXIT` block form on A32 and exited 1 whatever the app did.
    pub fn wait_exit(&mut self, timeout: Duration) -> Option<std::process::ExitStatus> {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            match self.handle.try_wait() {
                Ok(Some(status)) => return Some(status),
                Ok(None) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(100));
                }
                _ => return None,
            }
        }
    }

    pub fn start_nuttx_virt(binary: &Path, networking: bool) -> TestResult<Self> {
        // phase-517 W14 — the line is the ONE the CLI prints too (the
        // virtio-mmio NIC and `-icount` reasons live with it).
        Self::start(
            binary,
            nuttx_virt_boot(nros_qemu_ladder::Board::NuttxArmVirt, networking),
        )
    }

    /// [`Self::start_nuttx_virt`] for one peer of a two-image pair, on its
    /// own virtio-net MAC: peer 0 (talker / server) keeps QEMU's default,
    /// peer 1 (listener / client) gets the next one.
    ///
    /// Both images of a NuttX pair link the shared runtime at one layout and
    /// boot the same way under `-icount`, so nothing a guest reads before its
    /// first packet tells them apart, and they drew one zenoh session ZID in
    /// 4 of 10 measured runs -- the router then refused the second session.
    /// The zenoh shim folds `eth0`'s MAC into the ZID seed on NuttX, and the
    /// MAC is what this launcher makes distinct. Same scheme, and the same
    /// spelling, as the ThreadX riscv64 pair.
    pub fn start_nuttx_virt_peer(binary: &Path, peer_index: u8) -> TestResult<Self> {
        Self::start(
            binary,
            nuttx_virt_boot(nros_qemu_ladder::Board::NuttxArmVirt, true)
                .arg("mac", &nros_qemu_ladder::threadx_riscv64_mac(peer_index)),
        )
    }

    /// #165 — boot a riscv32 rv-virt NuttX kernel image (the riscv sibling of
    /// [`Self::start_nuttx_virt`]). The line mirrors the canonical rv-virt export
    /// `scripts/nuttx/build-nuttx.sh` emits: `-M virt -bios none` + a
    /// virtio-net-device on the MMIO transport (NuttX's rv-virt defconfig
    /// enables `CONFIG_DRIVERS_VIRTIO_MMIO`, so — as on arm-virt — the NIC must
    /// be `-device virtio-net-device`, not the PCI default `-nic user`).
    /// `-icount shift=auto` syncs the virtual clock to wall-clock so `sleep()` /
    /// timeouts run at real rates, matching `start_nuttx_virt`.
    pub fn start_nuttx_riscv(binary: &Path, networking: bool) -> TestResult<Self> {
        Self::start(
            binary,
            nuttx_virt_boot(nros_qemu_ladder::Board::NuttxRvVirt, networking),
        )
    }

    /// Phase 97.4.threadx-riscv64 — sibling-mcast variant. Two QEMU instances
    /// share `-netdev socket,mcast=…` so SPDP / SEDP / pubsub frames cross
    /// between them on the host's loopback / primary iface (no `localaddr` —
    /// same lesson as the FreeRTOS slice).
    pub fn start_riscv64_virt_mcast(
        binary: &Path,
        mcast_addr_port: &str,
        mac: &str,
    ) -> TestResult<Self> {
        Self::start(
            binary,
            crate::run::QemuBoot::board(nros_qemu_ladder::Board::ThreadxRiscv64)
                .arg("net", "mcast")
                .arg("net_mcast", mcast_addr_port)
                .arg("mac", mac),
        )
    }

    /// Phase 127.B.5 — QEMU 7.2+ `-netdev dgram,local.type=unix,…`
    /// peer pair for RV64 ThreadX. It avoids QEMU's broken cross-process
    /// `socket,mcast=` delivery by routing two QEMU processes at each
    /// other via an AF_UNIX SOCK_DGRAM pair, with no root, routes or IGMP.
    /// The caller picks two distinct per-pair paths and deletes stale files
    /// at them first (QEMU's bind fails on EADDRINUSE).
    pub fn start_riscv64_virt_dgram(
        binary: &Path,
        local_unix_path: &str,
        remote_unix_path: &str,
        mac: &str,
    ) -> TestResult<Self> {
        // Issue 2170 — the board's machine line from the shared ladder, the
        // pair link as its `Net::Dgram`.
        Self::start(
            binary,
            crate::run::QemuBoot::board(nros_qemu_ladder::Board::ThreadxRiscv64)
                .arg("net", "dgram")
                .arg("net_local", local_unix_path)
                .arg("net_remote", remote_unix_path)
                .arg("mac", mac),
        )
    }

    /// Start QEMU with RISC-V 64-bit virt machine + virtio-net slirp networking
    ///
    /// Used for ThreadX QEMU RISC-V tests. The virt machine provides a virtio-net
    /// MMIO interface using QEMU's user-mode (slirp) networking. Each instance
    /// gets its own isolated NAT stack — no TAP devices, no bridge, no sudo needed.
    ///
    /// The `peer_index` selects the MAC address:
    /// - 0: MAC 52:54:00:12:34:56 (talker/server)
    /// - 1: MAC 52:54:00:12:34:57 (listener/client)
    ///
    /// MAC addresses use the QEMU OUI range (52:54:00) with the last byte
    /// derived from the peer index (0x56 + index). These must match the
    /// firmware's `Config::default()` / `Config::listener()` presets in
    /// `nros-board-threadx-qemu-riscv64`.
    pub fn start_riscv64_virt(binary: &Path, peer_index: u8) -> TestResult<Self> {
        Self::start(
            binary,
            crate::run::QemuBoot::board(nros_qemu_ladder::Board::ThreadxRiscv64)
                .arg("mac", &nros_qemu_ladder::threadx_riscv64_mac(peer_index)),
        )
    }
}

/// A guest whose console a test TYPES into: a NuttX NSH shell, driven over
/// QEMU's stdio (phase-581 W10, `tests/nuttx_nsh_env.rs`).
///
/// [`QemuProcess::start`] boots through `nros run`, which gives its runner no
/// stdin (the target is not in the terminal's foreground group, so it must not
/// read the terminal). A guest that must read what the test types is therefore
/// started here directly, on the SAME line `nros run` hands its runner: the
/// board's [`nros_qemu_ladder::plan_line`] for the boot, and the QEMU binary
/// [`qemu_system_path`] resolves. That line has `-nographic`, which puts the
/// first UART on stdio, so a line written to stdin is typed at the guest's
/// console and what the guest prints arrives on stdout.
pub struct GuestConsole {
    handle: Child,
    stdin: std::process::ChildStdin,
    /// What the guest printed that no [`Self::wait_for`] has returned yet,
    /// filled by the reader threads (bounded, `crate::capture::append`).
    console: ConsoleReader,
    /// What the waits returned, for a failure message (bounded too).
    seen: String,
    cmdline: String,
}

impl GuestConsole {
    /// Boot `binary` on `boot`'s line with a console the test can type into.
    pub fn start(binary: &Path, boot: &crate::run::QemuBoot) -> TestResult<Self> {
        if !binary.exists() {
            return Err(TestError::BuildFailed(format!(
                "Binary not found: {}",
                binary.display()
            )));
        }
        let line = nros_qemu_ladder::plan_line(&boot.args).map_err(TestError::ProcessFailed)?;
        let elf = std::path::absolute(binary).unwrap_or_else(|_| binary.to_path_buf());
        let mut cmd = qemu_system_cmd(&line.exe);
        cmd.args(line.argv(&elf.display().to_string()))
            .args(&boot.passthrough)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(unix)]
        crate::process::set_orphan_group_suicide(&mut cmd);
        let cmdline = render_command(&cmd);
        let mut handle = cmd.spawn()?;
        let stdin = handle
            .stdin
            .take()
            .ok_or_else(|| TestError::ProcessFailed("QEMU has no stdin".into()))?;
        let console = ConsoleReader::spawn(&mut handle);
        Ok(Self {
            handle,
            stdin,
            console,
            seen: String::new(),
            cmdline,
        })
    }

    /// The QEMU line this guest was started with, pasteable into a shell.
    #[must_use]
    pub fn command_line(&self) -> &str {
        &self.cmdline
    }

    /// Everything the guest has printed so far (bounded: a long run keeps
    /// its tail).
    #[must_use]
    pub fn transcript(&self) -> String {
        format!("{}{}", self.seen, self.console.lock().pending)
    }

    /// Wait until `pattern` appears in what the guest printed since the last
    /// wait, and return that stretch of output through the end of the line
    /// holding the match (or through the match, when the line is still open,
    /// as a prompt is). The next wait starts after it.
    ///
    /// # Errors
    ///
    /// [`TestError::Timeout`] when `pattern` does not appear within `timeout`,
    /// and [`TestError::ProcessFailed`] when QEMU exits first.
    pub fn wait_for(&mut self, pattern: &str, timeout: Duration) -> TestResult<String> {
        let deadline = Instant::now() + timeout;
        loop {
            {
                let mut st = self.console.lock();
                let fresh = &mut st.pending;
                if let Some(at) = fresh.find(pattern) {
                    let after = at + pattern.len();
                    let end = fresh[after..].find('\n').map_or(after, |i| after + i + 1);
                    let got: String = fresh.drain(..end).collect();
                    crate::capture::append(&mut self.seen, got.as_bytes());
                    return Ok(got);
                }
            }
            if let Ok(Some(status)) = self.handle.try_wait() {
                return Err(TestError::ProcessFailed(format!(
                    "QEMU exited ({status}) before printing {pattern:?}"
                )));
            }
            if Instant::now() >= deadline {
                return Err(TestError::Timeout);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Type `line` at the guest's console, followed by a newline.
    ///
    /// # Errors
    ///
    /// The write fails (QEMU has exited).
    pub fn send_line(&mut self, line: &str) -> TestResult<()> {
        use std::io::Write as _;
        self.stdin.write_all(line.as_bytes())?;
        self.stdin.write_all(b"\n")?;
        self.stdin.flush()?;
        Ok(())
    }
}

impl Drop for GuestConsole {
    fn drop(&mut self) {
        crate::run::stop(&mut self.handle);
    }
}

impl Drop for QemuProcess {
    fn drop(&mut self) {
        crate::run::stop(&mut self.handle);
    }
}

/// Parse test results from QEMU semihosting output
///
/// Looks for `[PASS]` and `[FAIL]` markers.
///
/// # Returns
/// (passed_count, failed_count)
pub fn parse_test_results(output: &str) -> (usize, usize) {
    let passed = output.matches("[PASS]").count();
    let failed = output.matches("[FAIL]").count();
    (passed, failed)
}

/// Check if the veth bridge network is available for ThreadX Linux simulation.
///
/// Verifies that the `qemu-br` bridge and at least `veth-tx0` + `veth-tx1`
/// interfaces exist. These are created by `sudo ./scripts/qemu/setup-network.sh`.
///
/// ThreadX Linux uses veth pairs (not TAP devices) because the NetX Duo Linux
/// network driver uses AF_PACKET/SOCK_RAW, which doesn't work correctly on TAP
/// devices with a bridge. veth pairs are purely kernel-side and route traffic
/// through the bridge correctly.
pub fn is_veth_bridge_available() -> bool {
    let bridge_exists = std::path::Path::new("/sys/class/net/qemu-br").exists();
    let veth0_exists = std::path::Path::new("/sys/class/net/veth-tx0").exists();
    let veth1_exists = std::path::Path::new("/sys/class/net/veth-tx1").exists();
    bridge_exists && veth0_exists && veth1_exists
}

/// Fail the test (`unmet!`) if veth bridge is not available for ThreadX Linux simulation
pub fn require_veth_bridge() {
    if !is_veth_bridge_available() {
        crate::unmet!(
            "veth bridge not available for ThreadX Linux \
             (setup: sudo ./scripts/qemu/setup-network.sh)"
        );
    }
}

/// Phase 127.B.5 — check whether the host has a route for the given
/// IPv4 multicast group via the loopback interface.
///
/// QEMU's `-netdev socket,mcast=…,localaddr=127.0.0.1` puts the mcast
/// egress on `lo`, but the kernel only loops the frame back to a
/// sibling QEMU's joined socket if a route for the group is present
/// on `lo`. Without that route the kernel still picks the default
/// route (a real LAN NIC), and cross-process delivery silently fails.
///
/// Returns `true` if `ip route show <group>` reports `dev lo`.
pub fn is_mcast_loopback_route_present(group: &str) -> bool {
    let group_only = group.split(':').next().unwrap_or(group);
    /* `ip route show <addr>` only matches an exact-destination route
     * entry; use `ip route get <addr>` so a prefix route like
     * `230.10.0.0/16 dev lo` is recognised when the test picks
     * `230.10.0.137` from inside it. */
    let out = Command::new("ip")
        .args(["route", "get", group_only])
        .output();
    match out {
        Ok(o) if o.status.success() => {
            let s = String::from_utf8_lossy(&o.stdout);
            s.contains(" dev lo ") || s.contains(" dev lo\n") || s.trim_end().ends_with(" dev lo")
        }
        _ => false,
    }
}

/// Phase 127.B.5 — fail with a clear hint (`nros_tests::unmet!`) when the
/// host lacks a loopback route for the test's multicast group.
pub fn require_mcast_loopback_route(group: &str) {
    let group_only = group.split(':').next().unwrap_or(group);
    if is_mcast_loopback_route_present(group_only) {
        return;
    }
    crate::unmet!(
        "host route for multicast group {group_only} not on lo.\n\
         QEMU `-netdev socket,mcast=…,localaddr=127.0.0.1` needs the kernel\n\
         to loop the egress back to the sibling QEMU; without a `dev lo`\n\
         route the default route picks a real LAN NIC and cross-process\n\
         delivery silently drops every peer's frame (Phase 127.B.5).\n\
         One-time host setup (root):\n\
         \n\
         sudo ip route add 230.10.0.0/16 dev lo\n\
         sudo ip route add 239.0.0.0/8   dev lo\n\
         \n\
         To make it survive a reboot, drop the same commands into a\n\
         `systemd-networkd` unit, NetworkManager dispatcher script, or\n\
         `/etc/network/if-up.d/`."
    );
}

/// Check if QEMU RISC-V 64-bit is available
pub fn is_qemu_riscv64_available() -> bool {
    qemu_system_available(&nros_qemu_ladder::system_exe("riscv64"))
}

/// Phase 127.B.5 — does the host's `qemu-system-arm` support
/// `-netdev dgram,local.type=unix,…` (the AF_UNIX peer-pair
/// netdev that replaces the lossy `socket,mcast=` cross-process
/// path)? `dgram` was added in QEMU 7.2.
pub fn qemu_supports_dgram_unix() -> bool {
    qemu_cmd_supports_dgram(qemu_system_arm_cmd())
}

/// `-netdev dgram` support for `qemu-system-riscv64` specifically. The
/// patched ARM binary (stable-11.0) always has it, but the RISC-V64 binary is
/// the unpatched system one — on this host QEMU 6.2, which predates `dgram`
/// (added in 7.2). Checking the ARM binary's help here would be wrong, so the
/// ThreadX-RV64 two-node test gates on this and falls back to `socket,mcast`.
pub fn qemu_riscv64_supports_dgram_unix() -> bool {
    qemu_cmd_supports_dgram(qemu_system_cmd(&nros_qemu_ladder::system_exe("riscv64")))
}

/// `-netdev help` lists backend types one per line; "dgram" appears iff
/// QEMU >= 7.2.
fn qemu_cmd_supports_dgram(mut cmd: Command) -> bool {
    match cmd.args(["-M", "virt", "-netdev", "help"]).output() {
        Ok(o) => {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .any(|l| l.trim() == "dgram")
                || String::from_utf8_lossy(&o.stderr)
                    .lines()
                    .any(|l| l.trim() == "dgram")
        }
        Err(_) => false,
    }
}

/// Check if QEMU ARM is available
pub fn is_qemu_available() -> bool {
    qemu_system_arm_cmd()
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Check if ARM toolchain is available
pub fn is_arm_toolchain_available() -> bool {
    Command::new("rustup")
        .args(["target", "list", "--installed"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains("thumbv7m-none-eabi"))
        .unwrap_or(false)
}

/// Check if zenoh-pico ARM library is available
///
/// The BSP examples require the zenoh-pico library to be cross-compiled for
/// ARM Cortex-M3.
///
/// Built by `just qemu build-zenoh-pico` (which runs
/// `scripts/qemu/build-zenoh-pico.sh`), or by `just qemu setup`, which calls it.
///
/// Issue 0483 — this used to say `just build-zenoh-pico-arm`, a recipe that has
/// never existed. All 16 `emulator.rs` tests skipped when the library was
/// absent (before issue 1758), so the suite reported a green that meant "did
/// not run" and the printed remedy could not be followed. `just qemu
/// build-fixtures` does NOT build it, which is how a developer reaches that
/// state without doing anything wrong. Measured after building it by hand: 0
/// passed/16 skipped in ~1 s became 16 passed/0 skipped in 116 s.
pub fn is_zenoh_pico_arm_available() -> bool {
    // Check if the library exists at the expected location relative to project root
    let lib_path = crate::build_dir(crate::kind::QEMU_ZENOH_PICO, &[]).join("libzenohpico.a");
    lib_path.exists()
}

/// Fail the test (`unmet!`) if zenoh-pico ARM library is not available
pub fn require_zenoh_pico_arm() {
    if !is_zenoh_pico_arm_available() {
        crate::unmet!(
            "libzenohpico.a not found — build with `just qemu build-zenoh-pico` \
             (or `just qemu setup`); `just qemu build-fixtures` does NOT build it (issue 0483)"
        );
    }
}

/// A socat-managed virtual serial pair (two linked PTYs).
///
/// Creates a bidirectional PTY pair via `socat`. Data written to one
/// end appears on the other. Both ends are exposed as symlinks for
/// stable paths.
///
/// Use this to wire QEMU's UART0 to zenohd's serial listener without
/// timing races: the PTY pair exists before either side starts, so
/// data is kernel-buffered.
///
/// # Example
///
/// ```ignore
/// let pair = SocatPtyPair::create("/tmp/serial-qemu", "/tmp/serial-zenohd")?;
/// // QEMU connects to /tmp/serial-qemu
/// // zenohd listens on /tmp/serial-zenohd
/// // pair is killed on drop
/// ```
pub struct SocatPtyPair {
    handle: Child,
    /// Path for the QEMU side
    pub qemu_path: String,
    /// Path for the zenohd side
    pub zenohd_path: String,
}

impl SocatPtyPair {
    /// Create a new PTY pair with symlinks at the given paths.
    ///
    /// Blocks until both symlinks exist (up to 5 seconds).
    pub fn create(qemu_link: &str, zenohd_link: &str) -> TestResult<Self> {
        // Remove stale symlinks from previous runs
        let _ = std::fs::remove_file(qemu_link);
        let _ = std::fs::remove_file(zenohd_link);

        let pty_a = format!("PTY,raw,echo=0,link={}", qemu_link);
        let pty_b = format!("PTY,raw,echo=0,link={}", zenohd_link);

        let mut cmd = Command::new("socat");
        cmd.args([&pty_a, &pty_b])
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(unix)]
        set_new_process_group(&mut cmd);
        let handle = cmd.spawn()?;

        // Wait for symlinks to appear
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            if Path::new(qemu_link).exists() && Path::new(zenohd_link).exists() {
                // Small delay for socat to finish setting up the PTY
                std::thread::sleep(Duration::from_millis(100));
                return Ok(Self {
                    handle,
                    qemu_path: qemu_link.to_string(),
                    zenohd_path: zenohd_link.to_string(),
                });
            }
            std::thread::sleep(Duration::from_millis(50));
        }

        Err(TestError::ProcessFailed(
            "Timeout waiting for socat PTY symlinks".to_string(),
        ))
    }
}

impl Drop for SocatPtyPair {
    fn drop(&mut self) {
        kill_process_group(&mut self.handle);
        let _ = std::fs::remove_file(&self.qemu_path);
        let _ = std::fs::remove_file(&self.zenohd_path);
    }
}

/// The `-nic` value of an image's interface (phase-497 W3), from the network
/// file `nros build` wrote for it (`<build>/nros/net/<image>.toml`):
/// `model` is the board's QEMU NIC model. A missing file is an error, not the
/// default network — the caller asked for an image that states one.
pub fn image_nic(net_file: &Path, model: &str) -> TestResult<String> {
    let raw = std::fs::read_to_string(net_file).map_err(|e| {
        TestError::BuildFailed(format!(
            "{}: {e} — the image's resolved network, written by `nros build`",
            net_file.display()
        ))
    })?;
    let doc: toml::Table = raw
        .parse()
        .map_err(|e| TestError::BuildFailed(format!("{}: {e}", net_file.display())))?;
    let text = doc
        .get("text")
        .and_then(|v| v.as_str())
        .ok_or_else(|| TestError::BuildFailed(format!("{}: no `text`", net_file.display())))?;
    let i = nros_board_facts::image_net::primary(text)
        .map_err(|e| TestError::BuildFailed(format!("{}: {e}", net_file.display())))?
        .ok_or_else(|| TestError::BuildFailed(format!("{}: no interface", net_file.display())))?;
    nros_board_facts::image_net::qemu_nic(&i, model).map_err(TestError::BuildFailed)
}

/// The `-icount` value for an MPS2-AN385 cell that asserts a bound on a
/// duration the GUEST measures (issue 2252): a fixed 2^5 = 32 ns per
/// instruction, the nearest power of two to the board's 25 MHz Cortex-M3 at
/// about one instruction a cycle (40 ns).
///
/// `shift=auto` is right for the session (it keeps virtual time near wall
/// time, which the host's network peers run on) and wrong for a measurement:
/// its shift is QEMU's response to how much the guest IDLES, not a property
/// of the code. Since QEMU 11.0.0-nros8 (issue 2209) a Cortex-M `wfi` really
/// halts, the idle guest falls behind wall time, and `icount_adjust` raises
/// the shift to its cap of 10 — 1024 ns per instruction. The XRCE
/// arrival→dispatch path is ~20,260 instructions in every run; under
/// `shift=auto` it read 1.3 to 20.7 ms (nros8) or 0.65 ms (nros7, whose busy
/// `wfi` held the shift at 5), and at a fixed shift it reads 2^shift x that
/// count, every run. Measured in issue 2252.
pub const MPS2_AN385_CORE_ICOUNT: &str = "shift=5";

/// Whether `binary` is a Zephyr image: its symbol table names `z_cstart`, the
/// kernel's C entry, which every Zephyr image links and no other image here
/// defines. A plain byte search, so it needs no ELF parser and also reads a
/// copied or renamed image.
///
/// # Errors
///
/// `binary` cannot be read.
pub fn is_zephyr_image(binary: &Path) -> std::io::Result<bool> {
    const MARKER: &[u8] = b"\0z_cstart\0";
    let bytes = std::fs::read(binary)?;
    Ok(bytes.windows(MARKER.len()).any(|w| w == MARKER))
}

/// Refuse a boot whose plan turns QEMU's instruction counting off
/// (GitHub #7144).
///
/// Every harness QEMU cell is written against a guest under `-icount`: the
/// board descriptors state `shift=auto`, and the measurement launchers a
/// fixed shift. Without it, WFI advances virtual time instantly, so a
/// timeout, a latency bound, an idle-wake bound or an RT-tier deadline
/// would be measured on a different clock and could pass or fail for that
/// reason alone. No descriptor states `off`: only an image's
/// `[image.<id>.run] icount` or `nros run --icount` can, and a plan that
/// carries one into the harness (a cell booting `nros run`'s own plan) is
/// refused here, at the one place every harness QEMU launch passes, rather
/// than in each cell. A ladder board line carries no `icount` key and keeps
/// its own rule.
fn refuse_icount_off(boot: &crate::run::QemuBoot) -> TestResult<()> {
    match boot.args.get("icount") {
        Some(v) if v == nros_orchestration_ir::target_exec::PLAN_ICOUNT_OFF => {
            Err(TestError::ProcessFailed(
                "the run plan turns QEMU's icount off; the harness's QEMU cells assert timing \
                 under -icount, so it refuses the plan. Run the image with `--icount auto` or a \
                 fixed shift (GitHub #7144)"
                    .to_string(),
            ))
        }
        _ => Ok(()),
    }
}

/// Refuse to boot `binary` on a descriptor of the other kind (issue 2977): a
/// Zephyr image on a non-Zephyr board, or the reverse. Both boot on the same
/// QEMU machine, so nothing else would notice. The image then runs under the
/// wrong board's line, its semihosting and `-icount` included.
fn refuse_image_of_the_other_kind(binary: &Path, zephyr_board: bool) -> TestResult<()> {
    let zephyr_image = is_zephyr_image(binary)
        .map_err(|e| TestError::ProcessFailed(format!("{}: {e}", binary.display())))?;
    if zephyr_image == zephyr_board {
        return Ok(());
    }
    let (image, board, use_instead) = if zephyr_image {
        (
            "a Zephyr image",
            "a non-Zephyr board descriptor",
            "`QemuProcess::start_zephyr_networked(MPS2_AN385_ZEPHYR, ..)` or \
             `start_zephyr_mps2_an385_networked_measured`",
        )
    } else {
        (
            "not a Zephyr image",
            "the Zephyr board descriptor",
            "the bare-metal/FreeRTOS launcher (`start_mps2_an385_networked` and its siblings)",
        )
    };
    Err(TestError::ProcessFailed(format!(
        "{} is {image} but was booted on {board} (issue 2977); use {use_instead}",
        binary.display()
    )))
}

/// A board whose QEMU boot the harness reads from its descriptor's
/// `[board.run.qemu]` (phase-544 W1, issue 2172): the package directory under
/// `packages/boards/` and one of its `[[board]]` `names`.
///
/// The board's facts (`system`, `cpu`, `machine`, `icount`, `semihosting`,
/// the NIC model) are the descriptor's, mapped onto plan args by
/// [`nros_orchestration_ir::target_exec::BoardRun::qemu_plan_args`], the
/// function `nros run`'s plan and the cargo `runner` use. A launcher adds only
/// what is its own: the network the NIC attaches to (QEMU's user network, a
/// multicast socket, `hostfwd` rules), a serial chardev, a monitor, or a
/// measurement's fixed `-icount`. Gate `check-harness-qemu-literals` refuses a
/// descriptor board's machine or NIC model spelled here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DescriptorBoard {
    /// The board package's directory under `packages/boards/`.
    pub package: &'static str,
    /// One of its `[[board]]` `names`.
    pub name: &'static str,
}

/// The MPS2-AN385 (Cortex-M3 + LAN9118) QEMU board. The bare-metal and
/// FreeRTOS packages state the same `[board.run.qemu]` (unit test
/// `boards_on_one_qemu_machine_state_one_boot`), so the launchers that boot
/// either read this one.
pub const MPS2_AN385: DescriptorBoard = DescriptorBoard {
    package: "nros-board-mps2-an385",
    name: "mps2-an385-baremetal",
};

/// The MPS3-AN536 (Cortex-R52 + LAN9118) QEMU board.
pub const MPS3_AN536: DescriptorBoard = DescriptorBoard {
    package: "nros-board-mps3-an536-freertos",
    name: "mps3-an536-freertos",
};

/// The Zephyr MPS2-AN385 board (`mps2/an385`), issue 2379. Same machine as
/// [`MPS2_AN385`], its own descriptor: a Zephyr image boots with no
/// semihosting. Booted through [`crate::zephyr::west_qemu_boot`], which holds
/// the descriptor to the image's own west `run_qemu` line.
pub const MPS2_AN385_ZEPHYR: DescriptorBoard = DescriptorBoard {
    package: "nros-board-mps2-an385-zephyr",
    name: "mps2-an385-zephyr",
};

/// The Zephyr `qemu_cortex_a53/qemu_cortex_a53/smp` board (two cores, an
/// e1000 NIC), issue 2379. Booted through [`crate::zephyr::west_qemu_boot`].
pub const QEMU_CORTEX_A53: DescriptorBoard = DescriptorBoard {
    package: "nros-board-qemu-cortex-a53",
    name: "qemu-cortex-a53",
};

/// Every board the harness reads a boot from. `boards_on_one_qemu_machine_state_one_boot`
/// holds every OTHER in-tree `[board.run.qemu]` to one of these.
pub const DESCRIPTOR_BOARDS: [DescriptorBoard; 4] =
    [MPS2_AN385, MPS3_AN536, MPS2_AN385_ZEPHYR, QEMU_CORTEX_A53];

impl DescriptorBoard {
    /// The descriptor file.
    #[must_use]
    pub fn descriptor_path(&self) -> std::path::PathBuf {
        crate::project_root()
            .join("packages/boards")
            .join(self.package)
            .join("nros-board.toml")
    }

    fn read(&self) -> TestResult<String> {
        let path = self.descriptor_path();
        std::fs::read_to_string(&path)
            .map_err(|e| TestError::ProcessFailed(format!("{}: {e}", path.display())))
    }

    /// The board's `[board.run]` in descriptor `text`, read with the shared
    /// reader ([`nros_orchestration_ir::target_exec::board_run_named`]).
    fn run_in(&self, text: &str) -> TestResult<nros_orchestration_ir::target_exec::BoardRun> {
        let fail = |why: String| {
            TestError::ProcessFailed(format!("{}: {why}", self.descriptor_path().display()))
        };
        nros_orchestration_ir::target_exec::board_run_named(text, self.name)
            .map_err(fail)?
            .ok_or_else(|| fail(format!("board `{}` states no `[board.run]`", self.name)))
    }

    /// The boot descriptor `text` states for this board, with no NIC.
    fn boot_in(&self, text: &str) -> TestResult<crate::run::QemuBoot> {
        let args = self.run_in(text)?.qemu_plan_args().ok_or_else(|| {
            TestError::ProcessFailed(format!(
                "{}: board `{}` states no `[board.run.qemu]`",
                self.descriptor_path().display(),
                self.name
            ))
        })?;
        Ok(crate::run::QemuBoot {
            args,
            passthrough: Vec::new(),
            zephyr_board: Some(self.platform_in(text)? == "zephyr"),
        })
    }

    /// This board's `[[board]] platform` in the descriptor `text`.
    fn platform_in(&self, text: &str) -> TestResult<String> {
        let fail = |why: String| {
            TestError::ProcessFailed(format!("{}: {why}", self.descriptor_path().display()))
        };
        let doc: toml::Table = text.parse().map_err(|e| fail(format!("not TOML: {e}")))?;
        doc.get("board")
            .and_then(toml::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(toml::Value::as_table)
            .find(|b| {
                b.get("names")
                    .and_then(toml::Value::as_array)
                    .is_some_and(|ns| ns.iter().any(|n| n.as_str() == Some(self.name)))
            })
            .and_then(|b| b.get("platform"))
            .and_then(toml::Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| fail(format!("board `{}` states no `platform`", self.name)))
    }

    /// The board's boot with no NIC: its `[board.run.qemu]` as plan args.
    ///
    /// # Errors
    ///
    /// The descriptor cannot be read, or states no `[board.run.qemu]`.
    pub fn boot(&self) -> TestResult<crate::run::QemuBoot> {
        self.boot_in(&self.read()?)
    }

    /// The board's boot with its NIC on QEMU's user network
    /// (`nros_board_facts::image_net::slirp_nic`): guest `10.0.2.15`, host
    /// `10.0.2.2`, no privileges.
    ///
    /// # Errors
    ///
    /// The descriptor cannot be read, or states no `[board.run.qemu]` or no
    /// NIC model.
    pub fn networked_boot(&self) -> TestResult<crate::run::QemuBoot> {
        let nic = nros_board_facts::image_net::slirp_nic(&self.nic_model()?);
        Ok(self.boot()?.arg("nic", &nic))
    }

    /// The board's `[board.run]`, read from its descriptor.
    ///
    /// # Errors
    ///
    /// The descriptor cannot be read, or states no `[board.run]`.
    pub fn run(&self) -> TestResult<nros_orchestration_ir::target_exec::BoardRun> {
        self.run_in(&self.read()?)
    }

    /// The board's NIC model (`[board.run.qemu] nic_model`).
    ///
    /// # Errors
    ///
    /// The descriptor cannot be read, or states no NIC model.
    pub fn nic_model(&self) -> TestResult<String> {
        self.run_in(&self.read()?)?
            .qemu
            .and_then(|q| q.nic_model)
            .ok_or_else(|| {
                TestError::ProcessFailed(format!(
                    "{}: board `{}` states no `[board.run.qemu] nic_model`",
                    self.descriptor_path().display(),
                    self.name
                ))
            })
    }
}

/// The boot [`QemuProcess::start_mps2_an385_networked`] runs: the MPS2-AN385
/// descriptor's boot (its `-icount shift=auto` keeps hardware timer-backed
/// clocks, CMSDK Timer0, aligned with slirp network I/O timing:
/// book-internals/src/testing/qemu-icount.md) with its NIC on QEMU's user
/// network.
fn mps2_an385_networked_boot() -> TestResult<crate::run::QemuBoot> {
    MPS2_AN385.networked_boot()
}

/// A QEMU human monitor on a unix socket, as the words after the kernel.
fn monitor_args(monitor_socket: &Path) -> [String; 2] {
    [
        "-monitor".to_string(),
        format!("unix:{},server=on,wait=off", monitor_socket.display()),
    ]
}

/// Run one command on a QEMU human monitor (`-monitor unix:<socket>,…`) and
/// return what it printed, without the echo and the trailing `(qemu)` prompt.
///
/// Connects per call, so a caller can poll without holding a session open
/// while the guest runs. Fails when the socket does not answer within
/// `timeout` — a QEMU that died, or one not yet listening.
#[cfg(unix)]
pub fn qemu_monitor_command(
    socket: &Path,
    command: &str,
    timeout: Duration,
) -> std::io::Result<String> {
    use std::{io::Write, os::unix::net::UnixStream};

    const PROMPT: &str = "(qemu) ";
    let deadline = Instant::now() + timeout;
    let mut stream = UnixStream::connect(socket)?;
    stream.set_read_timeout(Some(Duration::from_millis(200)))?;

    // Read until the n-th prompt: the banner ends in one, the reply in the next.
    let read_to_prompt = |stream: &mut UnixStream, n: usize| -> std::io::Result<String> {
        let mut text = String::new();
        let mut buf = [0u8; 4096];
        while text.matches(PROMPT).count() < n {
            if Instant::now() > deadline {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    format!("QEMU monitor gave no prompt; read so far: {text:?}"),
                ));
            }
            match stream.read(&mut buf) {
                Ok(0) => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::UnexpectedEof,
                        format!("QEMU monitor closed; read so far: {text:?}"),
                    ));
                }
                Ok(k) => crate::capture::append(&mut text, &buf[..k]),
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(text)
    };

    read_to_prompt(&mut stream, 1)?;
    stream.write_all(command.as_bytes())?;
    stream.write_all(b"\n")?;
    let reply = read_to_prompt(&mut stream, 1)?;
    // The monitor echoes the command line (with terminal escapes) before the
    // reply; keep what follows the last line that carries the command.
    let body = reply.trim_end_matches(PROMPT);
    let body = match body.rfind(command) {
        Some(at) => &body[at + command.len()..],
        None => body,
    };
    Ok(body.trim().to_string())
}

#[cfg(test)]
mod tests {
    /// GitHub #7247: the guest's pipes are emptied while the test thread is
    /// not reading. The child writes far more than a pipe holds and exits;
    /// the test only waits for it. A reader that ran only inside a wait
    /// would leave the child blocked on a full pipe (QEMU under `-nographic`
    /// drops the write instead), and it would never exit.
    #[test]
    #[cfg(unix)]
    fn a_guest_console_is_read_while_the_test_is_not_reading() {
        const LINES: usize = 20_000;
        let script = format!(
            "import sys\n\
             for i in range({LINES}):\n\
             \x20   sys.stdout.write('[urgent] tick=%d padding-padding-padding\\n' % i)\n"
        );
        let mut child = std::process::Command::new("python3")
            .args(["-I", "-c", &script])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("spawn python3");
        let console = ConsoleReader::spawn(&mut child);
        let deadline = Instant::now() + Duration::from_secs(60);
        let status = loop {
            if let Some(status) = child.try_wait().expect("try_wait") {
                break status;
            }
            if Instant::now() > deadline {
                let _ = child.kill();
                panic!("the child never finished writing ~0.9 MB: nothing read its pipe");
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(status.success(), "the writer failed: {status}");
        let mut out = String::new();
        console.finish_into(&mut out, EXIT_DRAIN_GRACE);
        let lines = out
            .lines()
            .filter(|l| l.starts_with("[urgent] tick="))
            .count();
        assert_eq!(lines, LINES, "every line the child wrote is read");
    }

    /// Issue 2977: the launcher refuses a Zephyr image on a non-Zephyr
    /// descriptor and the reverse, by the `z_cstart` symbol name, and passes
    /// each kind on its own board.
    #[test]
    fn a_launch_refuses_an_image_of_the_other_kind() {
        let dir = tempfile::tempdir().expect("tempdir");
        let zephyr = dir.path().join("zephyr.elf");
        let freertos = dir.path().join("freertos.elf");
        std::fs::write(&zephyr, b"\x7fELF..\0main\0z_cstart\0k_sleep\0").unwrap();
        std::fs::write(&freertos, b"\x7fELF..\0main\0vTaskStartScheduler\0").unwrap();
        assert!(is_zephyr_image(&zephyr).unwrap());
        assert!(!is_zephyr_image(&freertos).unwrap());
        refuse_image_of_the_other_kind(&zephyr, true).expect("Zephyr on Zephyr");
        refuse_image_of_the_other_kind(&freertos, false).expect("FreeRTOS on bare metal");
        let err = format!(
            "{:?}",
            refuse_image_of_the_other_kind(&zephyr, false).unwrap_err()
        );
        assert!(
            err.contains("is a Zephyr image") && err.contains("2977"),
            "{err}"
        );
        let err = format!(
            "{:?}",
            refuse_image_of_the_other_kind(&freertos, true).unwrap_err()
        );
        assert!(err.contains("not a Zephyr image"), "{err}");
    }

    /// The descriptors the mps2 launchers read state the kind the guard
    /// checks: the bare-metal one (which FreeRTOS images share) is not a
    /// Zephyr board, the Zephyr one is.
    #[test]
    fn the_mps2_descriptors_state_their_image_kind() {
        assert_eq!(MPS2_AN385.boot().unwrap().zephyr_board, Some(false));
        assert_eq!(MPS2_AN385_ZEPHYR.boot().unwrap().zephyr_board, Some(true));
    }

    use super::*;

    #[test]
    fn test_parse_results() {
        let output = "[PASS] test1\n[PASS] test2\n[FAIL] test3\n[PASS] test4";
        let (passed, failed) = parse_test_results(output);
        assert_eq!(passed, 3);
        assert_eq!(failed, 1);
    }

    /// Issue 0930 — the project prefix answers only when its marker names the
    /// version the index pins; a stale or undated one is refused, naming both.
    #[test]
    fn the_project_prefix_must_hold_the_pinned_qemu() {
        let pin = nros_build_paths::sdk_pinned_version("qemu").expect("[tool.qemu] is pinned");
        let d = tempfile::tempdir().unwrap();
        let why = project_prefix_matches_pin(d.path(), "qemu").unwrap_err();
        assert!(
            why.contains("version is unknown") && why.contains(&pin),
            "{why}"
        );
        let mark = |v: &str| {
            std::fs::write(
                d.path().join(".nros-provenance"),
                format!("kind = \"prebuilt\"\nversion = \"{v}\"\n"),
            )
            .unwrap()
        };
        mark("11.0.0-nros0");
        let why = project_prefix_matches_pin(d.path(), "qemu").unwrap_err();
        assert!(
            why.contains("holds 11.0.0-nros0") && why.contains(&pin),
            "{why}"
        );
        mark(&pin);
        assert_eq!(project_prefix_matches_pin(d.path(), "qemu"), Ok(()));
    }

    /// phase-517 W14 — the launchers' plans render exactly the line the shared
    /// crate states (the CLI's printed run command asserts the same against
    /// it in `nros-cli-core`'s `cmd::build_next`). Since phase-528 W5 they
    /// state plan args, which the `qemu` runner renders through
    /// `nros_qemu_ladder::plan_line`.
    #[test]
    fn launchers_boot_the_shared_board_lines() {
        use nros_qemu_ladder::{Board, Net, PlanLine, board_line, plan_line, threadx_riscv64_mac};
        let rendered = |boot: crate::run::QemuBoot| plan_line(&boot.args).unwrap();
        let user = Net::User { mac: None };
        assert_eq!(
            rendered(nuttx_virt_boot(Board::NuttxArmVirt, true)),
            PlanLine::from(board_line(Board::NuttxArmVirt, user))
        );
        assert_eq!(
            rendered(nuttx_virt_boot(Board::NuttxRvVirt, true)),
            PlanLine::from(board_line(Board::NuttxRvVirt, user))
        );
        assert_eq!(
            rendered(nuttx_virt_boot(Board::NuttxRvVirt, false)),
            PlanLine::from(board_line(Board::NuttxRvVirt, Net::None))
        );
        let mac = threadx_riscv64_mac(0);
        assert_eq!(
            rendered(crate::run::QemuBoot::board(Board::ThreadxRiscv64).arg("mac", &mac)),
            PlanLine::from(board_line(
                Board::ThreadxRiscv64,
                Net::User { mac: Some(&mac) }
            ))
        );
    }

    /// phase-544 W1 acceptance: the MPS launchers' boots are the board
    /// descriptors' `[board.run.qemu]`, and an edit to a descriptor reaches the
    /// rendered line (what [`QemuProcess::command_line`] reports: the runner's
    /// `plan_line` rendering of these args, issue 0877).
    #[test]
    fn the_mps_boots_are_the_descriptors_and_follow_an_edit() {
        use nros_qemu_ladder::plan_line;
        for board in [MPS2_AN385, MPS3_AN536] {
            let text = board.read().unwrap();
            let run = board.run_in(&text).unwrap();
            let q = run.qemu.as_ref().expect("[board.run.qemu]");
            let line = plan_line(&board.boot().unwrap().args).unwrap();
            assert_eq!(line.exe, nros_qemu_ladder::system_exe(&q.system));
            let argv = line.argv("K").join(" ");
            let (_, machine) = run.emulator_parts().unwrap();
            assert!(argv.contains(&format!("-machine {machine} ")), "{argv}");
            if let Some(cpu) = &q.cpu {
                assert!(argv.contains(&format!("-cpu {cpu} ")), "{argv}");
            }
            // The networked launchers keep `-icount shift=auto` (qemu-icount.md).
            assert_eq!(q.icount.as_deref(), Some("shift=auto"), "{}", board.package);
            assert!(argv.contains("-icount shift=auto "), "{argv}");
            assert!(q.nic_model.is_some(), "{}", board.package);

            // An edit to the descriptor changes the boot.
            let edited = text.replacen("icount = \"shift=auto\"", "icount = \"shift=7\"", 1);
            assert_ne!(edited, text, "{}: no icount line to edit", board.package);
            let line = plan_line(&board.boot_in(&edited).unwrap().args).unwrap();
            assert!(
                line.argv("K").join(" ").contains("-icount shift=7 "),
                "{}: the edit did not reach the boot",
                board.package
            );
        }
        let nic = mps2_an385_networked_boot().unwrap();
        let model = MPS2_AN385.nic_model().unwrap();
        assert_eq!(
            nic.args.get("nic"),
            Some(&nros_board_facts::image_net::slirp_nic(&model))
        );
    }

    /// The harness reads a boot from [`DESCRIPTOR_BOARDS`] only
    /// ([`MPS2_AN385`] serves the bare-metal and FreeRTOS MPS2 images alike),
    /// which is only right while every OTHER board states the boot of one the
    /// harness reads on the same emulator. So: every in-tree descriptor that
    /// states a `[board.run.qemu]` is one of [`DESCRIPTOR_BOARDS`] or agrees
    /// with one on its emulator, and each board the harness reads is found.
    /// (The Zephyr MPS2 board is read on its own: a Zephyr image boots with no
    /// semihosting, issue 2379.)
    #[test]
    fn boards_on_one_qemu_machine_state_one_boot() {
        use std::collections::BTreeMap;
        let boards = crate::project_root().join("packages/boards");
        let mut by_emulator: BTreeMap<String, Vec<(String, crate::run::QemuBoot)>> =
            BTreeMap::new();
        let mut read: BTreeMap<String, Vec<(String, crate::run::QemuBoot)>> = BTreeMap::new();
        for entry in std::fs::read_dir(&boards).unwrap().flatten() {
            let path = entry.path().join("nros-board.toml");
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let doc: toml::Table = text.parse().unwrap();
            let Some(toml::Value::Array(list)) = doc.get("board") else {
                continue;
            };
            for b in list {
                let Some(name) = b
                    .get("names")
                    .and_then(|n| n.as_array())
                    .and_then(|n| n.first())
                    .and_then(|n| n.as_str())
                else {
                    continue;
                };
                let run = nros_orchestration_ir::target_exec::board_run_named(&text, name)
                    .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                if let Some(run) = run
                    && let Some(args) = run.qemu_plan_args()
                {
                    let nic = run.qemu.and_then(|q| q.nic_model).unwrap_or_default();
                    let boot = crate::run::QemuBoot {
                        args,
                        passthrough: Vec::new(),
                        zephyr_board: None,
                    }
                    .arg("nic_model", &nic);
                    let package = entry.file_name().to_string_lossy().into_owned();
                    let is_read = DESCRIPTOR_BOARDS
                        .iter()
                        .any(|d| d.package == package && d.name == name);
                    let who = format!("{}:{name}", path.display());
                    let emulator = run.emulator.unwrap_or_default();
                    if is_read {
                        read.entry(emulator).or_default().push((who, boot));
                    } else {
                        by_emulator.entry(emulator).or_default().push((who, boot));
                    }
                }
            }
        }
        for (emulator, boots) in &by_emulator {
            let readers = read.get(emulator).map(Vec::as_slice).unwrap_or_default();
            for (who, boot) in boots {
                assert!(
                    readers.iter().any(|(_, r)| r == boot),
                    "{emulator}: {who} states a `[board.run.qemu]` no board the harness \
                     reads states ({readers:?})"
                );
            }
        }
        let found: usize = read.values().map(Vec::len).sum();
        assert_eq!(found, DESCRIPTOR_BOARDS.len(), "{read:?}");
    }

    #[test]
    fn test_parse_results_empty() {
        let (passed, failed) = parse_test_results("");
        assert_eq!(passed, 0);
        assert_eq!(failed, 0);
    }

    /// Issue 0877 — the recorded line must name the RESOLVED program, because
    /// that is the half a hand run gets wrong. Asserting only on the arguments
    /// would reproduce the mistake the record exists to prevent.
    #[test]
    fn recorded_command_names_the_resolved_program_not_the_bare_name() {
        // Issue 2659 — what is rendered, not which emulator the host holds: a
        // host without the pinned QEMU is refused by the ladder, so name one.
        crate::qemu::pin_test_qemu("arm");
        let mut cmd = qemu_system_arm_cmd();
        cmd.args(["-machine", "virt"]);
        let rendered = render_command(&cmd);
        let resolved = qemu_system_arm_path();
        let resolved = resolved.to_string_lossy();
        assert!(
            rendered.starts_with(resolved.as_ref()),
            "recorded line must start with the resolved program `{resolved}`, got: {rendered}"
        );
        assert!(rendered.ends_with("-machine virt"), "{rendered}");
    }

    /// A pasteable line, not merely a readable one: anything a shell would
    /// re-interpret has to come back quoted.
    #[test]
    fn recorded_command_quotes_arguments_a_shell_would_split() {
        let mut cmd = Command::new(format!("/usr/bin/{}", nros_qemu_ladder::system_exe("arm")));
        cmd.args([
            "-nic",
            "user,model=virtio-net-pci,net=10.0.2.0/24,host=10.0.2.2",
            "-semihosting-config",
            "enable=on,target=native",
            "-append",
            "two words",
        ]);
        let rendered = render_command(&cmd);
        // Commas, slashes and `=` are safe — quoting them would make the line
        // harder to read for no gain.
        assert!(
            rendered.contains("-nic user,model=virtio-net-pci,net=10.0.2.0/24,host=10.0.2.2"),
            "{rendered}"
        );
        assert!(rendered.contains("'two words'"), "{rendered}");
    }
}
