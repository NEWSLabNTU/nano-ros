//! The ONE QEMU ladder (issue 1851, phase-517 W14): which `qemu-system-<arch>`
//! runs an image, and the argument line each QEMU board boots under.
//!
//! Two consumers ask these questions and used to answer them separately: the
//! `nros` CLI (`nros_cli_core::orchestration::qemu_bin`, and the commands
//! `nros build` prints in `cmd::build_next`) and the test harness
//! (`nros_tests::qemu::qemu_system_path` and the `QemuProcess::start_*`
//! launchers). The CLI's NuttX arm `virt`, NuttX rv-virt and ThreadX riscv64
//! lines were copied out of the harness (phase-517 W6), and the copies had
//! already drifted in argument order and in the ThreadX MAC. Both now call
//! this crate; the shell twin is `nros_qemu_bin` (`scripts/lib/qemu-bin.sh`).
//!
//! # The ladder
//!
//!   1. `QEMU_SYSTEM_<ARCH>` — the developer override / CI pin;
//!   2. a checkout's project prefix `<build root>/qemu/` (made by
//!      `just qemu setup-qemu`), only when its `.nros-provenance` names the
//!      version the index pins (issue 0930);
//!   3. the `nros setup` store at the PINNED `[tool.qemu]` version.
//!
//! What happens past rung 3 is the CONSUMER's, and the two differ on purpose:
//!
//! * the CLI has no `$PATH` rung — it prints a command for a person to paste,
//!   and a `qemu-system-arm` from `$PATH` is the distro build without the
//!   LAN9118 flow-control patch the store carries (issues 0830/0917), so it
//!   reports [`QemuBin::Missing`] with the remedy;
//! * the test harness falls back to the bare name (`$PATH`), so a host that
//!   never ran setup produces the documented precondition report rather than
//!   an exec error.
//!
//! A target the store does not BUILD is answered [`QemuBin::Host`] before
//! rungs 2–3 (the store's target list is a fact of the index:
//! `[tool.qemu.source] configure`'s `--target-list`). A consumer with no index
//! to read passes `store_targets: None`, and every target is then assumed to
//! be the store's — which, for the harness, ends at `$PATH` either way.
//!
//! A STALE project prefix (its provenance names another version) is skipped
//! by the CLI, which says so in the note, and refused by the harness, which
//! must not run a test on an emulator nobody chose: [`StalePrefix`].

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

/// Where the QEMU came from, or why there is none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QemuBin {
    /// A rung answered.
    Found {
        path: PathBuf,
        /// Which rung (`env`, `project`, `store`) — for `--why`.
        rung: &'static str,
    },
    /// No rung answered; `why` says what was looked at and how to fix it.
    Missing { why: String },
    /// The store builds no QEMU for this target, so it is the host's own
    /// (resolved from `$PATH` when the command runs); `why` says so and where
    /// to install it.
    Host { why: String },
    /// The project prefix holds this binary but is not the pinned QEMU, and
    /// the caller asked for that to be refused ([`StalePrefix::Refuse`]).
    RefusedPrefix { path: PathBuf, why: String },
}

/// What a stale project prefix (rung 2) does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StalePrefix {
    /// Fall through to the store; the reason joins a later `Missing` note.
    Skip,
    /// Stop: answer [`QemuBin::RefusedPrefix`].
    Refuse,
}

/// The inputs the ladder reads, gathered by the caller so the ladder itself is
/// testable without an environment, a checkout or a store.
pub struct Ctx<'a> {
    /// Environment lookup (rung 1).
    pub getenv: &'a dyn Fn(&str) -> Option<OsString>,
    /// The checkout's QEMU project prefix, `<build root>/qemu` (rung 2);
    /// `None` when there is no checkout, or for a QEMU the prefix never holds
    /// (the Espressif fork).
    pub project_prefix: Option<PathBuf>,
    /// The version the tool's index row pins, when an index was readable.
    pub pin: Option<String>,
    /// The store's pinned tool ROOT, `<store>/sdk/<tool>/<pin>` (rung 3).
    pub store_dir: Option<PathBuf>,
    /// The `qemu-system-<arch>` arches the store's QEMU is configured for
    /// (`arm`, `riscv64`), read from the index; `None` when no index was
    /// readable (every target is then assumed to be the store's).
    pub store_targets: Option<Vec<String>>,
    /// What a stale project prefix does.
    pub stale_prefix: StalePrefix,
}

/// `QEMU_SYSTEM_ARM` for `qemu-system-arm` — the override's variable name,
/// shared with `nros_qemu_bin` — and `QEMU_USER_AARCH64` for user mode's
/// `qemu-aarch64`.
#[must_use]
pub fn env_var(exe: &str) -> String {
    let (kind, arch) = match exe.strip_prefix("qemu-system-") {
        Some(a) => ("SYSTEM", a),
        None => ("USER", exe.strip_prefix("qemu-").unwrap_or(exe)),
    };
    format!(
        "QEMU_{kind}_{}",
        arch.to_ascii_uppercase().replace('-', "_")
    )
}

/// Whether `exe` is QEMU user mode (`qemu-aarch64`), not a system emulator.
#[must_use]
pub fn is_user_mode(exe: &str) -> bool {
    exe.starts_with("qemu-") && !exe.starts_with("qemu-system-")
}

/// The `-softmmu` arches a QEMU `./configure` line's `--target-list` names.
#[must_use]
pub fn targets_of_configure(configure: &str) -> Option<Vec<String>> {
    let list = configure
        .split_whitespace()
        .find_map(|w| w.strip_prefix("--target-list="))?;
    Some(
        list.split(',')
            .filter_map(|t| t.strip_suffix("-softmmu"))
            .map(str::to_string)
            .collect(),
    )
}

/// The distro package that carries `exe`, for the install hint.
#[must_use]
pub fn distro_hint(exe: &str) -> &'static str {
    match exe {
        "qemu-system-arm" => "qemu-system-arm",
        "qemu-system-x86_64" | "qemu-system-i386" => "qemu-system-x86",
        _ => "qemu-system-misc",
    }
}

/// Resolve `exe` (`qemu-system-arm`, `qemu-system-riscv64`, …).
#[must_use]
pub fn locate(exe: &str, ctx: &Ctx<'_>) -> QemuBin {
    let var = env_var(exe);
    if let Some(v) = (ctx.getenv)(&var).filter(|v| !v.is_empty()) {
        return QemuBin::Found {
            path: PathBuf::from(v),
            rung: "env",
        };
    }
    let arch = exe.strip_prefix("qemu-system-").unwrap_or(exe);
    // `store_targets` lists the SYSTEM emulators the store builds. User mode
    // is the store's second build where the index has one
    // (`[tool.qemu.source.extra]`); whether it is there is answered by the
    // store's own `bin/`, and a caller with another source for it (`$PATH`)
    // falls back on `Missing`.
    if !is_user_mode(exe)
        && let Some(targets) = &ctx.store_targets
        && !targets.iter().any(|t| t == arch)
    {
        return QemuBin::Host {
            why: format!(
                "the nros store's QEMU is built for {} only, so `{exe}` is your host's: install \
                 it from your distribution (Debian/Ubuntu: `apt install {}`) or point ${var} \
                 at one",
                targets.join(", "),
                distro_hint(exe)
            ),
        };
    }
    let mut stale = None;
    if let Some(prefix) = &ctx.project_prefix {
        let cand = prefix.join("bin").join(exe);
        if cand.is_file() {
            match prefix_matches_pin(prefix, ctx.pin.as_deref()) {
                Ok(()) => {
                    return QemuBin::Found {
                        path: cand,
                        rung: "project",
                    };
                }
                Err(why) if ctx.stale_prefix == StalePrefix::Refuse => {
                    return QemuBin::RefusedPrefix { path: cand, why };
                }
                Err(why) => {
                    stale = Some(format!("{} is not the pinned QEMU: {why}", cand.display()))
                }
            }
        }
    }
    if let Some(dir) = &ctx.store_dir {
        let cand = dir.join("bin").join(exe);
        if cand.is_file() {
            return QemuBin::Found {
                path: cand,
                rung: "store",
            };
        }
    }
    let mut why = format!(
        "no {exe} from ${var}, the project prefix or the store{} — provision it with \
         `nros setup --tool qemu`",
        ctx.pin
            .as_deref()
            .map(|p| format!(" (pinned {p})"))
            .unwrap_or_default()
    );
    if let Some(s) = stale {
        why = format!("{s}; {why}");
    }
    QemuBin::Missing { why }
}

/// Issue 0930 — the project prefix is ONE directory across pin bumps, so it
/// counts only when its provenance marker names the pinned version. With no
/// pin to compare against, it is taken as chosen.
pub fn prefix_matches_pin(prefix: &Path, pin: Option<&str>) -> Result<(), String> {
    let Some(pin) = pin else {
        return Ok(());
    };
    let marker = prefix.join(".nros-provenance");
    let Ok(text) = std::fs::read_to_string(&marker) else {
        return Err(format!(
            "it has no {} (it was not installed by `nros setup`), so its version is \
             unknown; the index pins {pin}",
            marker.display()
        ));
    };
    let held = text.lines().find_map(|l| {
        let (k, v) = l.split_once('=')?;
        (k.trim() == "version").then(|| v.trim().trim_matches('"').to_string())
    });
    match held {
        Some(v) if v == pin => Ok(()),
        Some(v) => Err(format!("it holds {v}; the index pins {pin}")),
        None => Err(format!(
            "{} names no version; the index pins {pin}",
            marker.display()
        )),
    }
}

// =============================================================================
// Per-board argument lines
// =============================================================================

/// A QEMU board whose image has no build-system runner, so its boot line is
/// ours to state (the platforms `nros_tests::qemu` launches by hand, RFC-0051
/// §4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Board {
    /// NuttX on `qemu-system-arm -M virt -cpu cortex-a7`.
    NuttxArmVirt,
    /// NuttX rv-virt on `qemu-system-riscv32 -M virt`.
    NuttxRvVirt,
    /// ThreadX on `qemu-system-riscv64 -M virt`.
    ThreadxRiscv64,
}

/// How the board's NIC is attached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Net<'a> {
    /// QEMU user-mode (slirp) networking on a virtio-net MMIO device; `mac`
    /// pins the device's address when the firmware expects one.
    User { mac: Option<&'a str> },
    /// A point-to-point AF_UNIX datagram link to ONE sibling QEMU
    /// (`-netdev dgram,local.type=unix,…`, QEMU 7.2+): frames sent to `remote`
    /// arrive at the peer's `local`, with no root, routes or IGMP. The test
    /// harness's two-guest pairs use it; the CLI never prints it. Issue 2170:
    /// the pair launchers restated their board's machine line by hand until
    /// this existed.
    Dgram {
        local: &'a str,
        remote: &'a str,
        mac: &'a str,
    },
    /// A `-netdev socket,mcast=<group>` LAN shared by every QEMU on the same
    /// group (the ThreadX riscv64 sibling-mcast pair, phase 97.4). The line's
    /// `-icount` stays as the board states it.
    Mcast { group: &'a str, mac: &'a str },
    /// No NIC at all (boot-only images).
    None,
}

/// One board's boot line around its kernel image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// The `qemu-system-<arch>` this board needs — resolve it with [`locate`].
    pub exe: &'static str,
    /// Arguments up to and including `-kernel`.
    pub before_kernel: Vec<String>,
    /// Arguments after the kernel image.
    pub after_kernel: Vec<String>,
}

impl Line {
    /// The whole argument vector (without the executable) for `kernel`.
    #[must_use]
    pub fn argv(&self, kernel: &str) -> Vec<String> {
        let mut v = self.before_kernel.clone();
        v.push(kernel.to_string());
        v.extend(self.after_kernel.iter().cloned());
        v
    }
}

/// A board's boot line built from a RunPlan's QEMU `args` (phase-528 W1,
/// RFC-0118 D3): the ONE renderer both the `nros build` next step and the
/// qemu runner package (phase-528 W3) execute, so the printed line is the
/// executed one.
///
/// It lives here, not in `nros-extension`: this crate already owns "each QEMU
/// board's argument line" for the CLI and the harness, takes a plain string
/// map (a plan's `args`), and has no dependencies, so a runner package can
/// path-depend on it without pulling the CLI in.
///
/// Two shapes, by which keys are present:
///
/// * `board` = one of [`Board::word`] (and optionally `mac`): the
///   [`board_line`] of that board — the NuttX and ThreadX riscv64 lines, whose
///   virtio-mmio NIC the harness varies per pair. `net` picks the [`Net`]:
///   `user` (the default), `none`, `dgram` (with `net_local`, `net_remote`
///   and `mac`) or `mcast` (with `net_mcast` and `mac`).
/// * otherwise the board descriptor's `[board.run.qemu]` facts, rendered in
///   one fixed order: `qemu-system-<system> [-cpu <cpu>] -machine <machine>
///   <console> [-icount <icount>] [-semihosting-config <semihosting>]
///   [-nic <nic>] [-smp <smp>] -kernel`. `system` and `machine` are required.
///   `<console>` is `-display none` when the plan states `semihosting` and
///   `-nographic` otherwise ([`console_args`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanLine {
    /// `qemu-system-<arch>`.
    pub exe: String,
    /// Arguments up to and including `-kernel`.
    pub before_kernel: Vec<String>,
    /// Arguments after the kernel image.
    pub after_kernel: Vec<String>,
}

impl PlanLine {
    /// The whole argument vector (without the executable) for `kernel`.
    #[must_use]
    pub fn argv(&self, kernel: &str) -> Vec<String> {
        let mut v = self.before_kernel.clone();
        v.push(kernel.to_string());
        v.extend(self.after_kernel.iter().cloned());
        v
    }
}

impl From<Line> for PlanLine {
    fn from(l: Line) -> Self {
        Self {
            exe: l.exe.to_string(),
            before_kernel: l.before_kernel,
            after_kernel: l.after_kernel,
        }
    }
}

impl Board {
    /// Every board with a fixed line.
    pub const ALL: [Board; 3] = [
        Board::NuttxArmVirt,
        Board::NuttxRvVirt,
        Board::ThreadxRiscv64,
    ];

    /// The word a plan's `args.board` names this board by.
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Board::NuttxArmVirt => "nuttx-arm-virt",
            Board::NuttxRvVirt => "nuttx-rv-virt",
            Board::ThreadxRiscv64 => "threadx-riscv64",
        }
    }

    /// The board a word names.
    #[must_use]
    pub fn from_word(w: &str) -> Option<Board> {
        Board::ALL.into_iter().find(|b| b.word() == w)
    }
}

/// How a plan line connects the guest's console to the host.
///
/// A semihosting console (`semihosting` stated) gets `-display none`: no
/// stdio chardev, so QEMU never touches its stdout. The guest's `:tt` writes
/// are a plain `write(1, ..)` in QEMU's semihosting layer, and `-nographic`'s stdio
/// mux makes fd 1 `O_NONBLOCK`, so a write that met a full pipe failed with
/// `EAGAIN` and the guest dropped the line and ran on. With fd 1 left
/// blocking, a full pipe stalls the guest instead, and nothing is lost. The
/// UART is unused on such a board: with no display, QEMU's default serial port
/// is `null`, and a `-serial` the caller adds still becomes `serial0`.
///
/// Any other board keeps `-nographic`, whose stdio mux IS its console.
#[must_use]
pub fn console_args(semihosting: bool) -> &'static [&'static str] {
    if semihosting {
        &["-display", "none"]
    } else {
        &["-nographic"]
    }
}

/// [`PlanLine`] from a plan's `args`, or why the args name no line.
///
/// # Errors
///
/// An unknown `board` word, or a table line missing `system` or `machine`.
pub fn plan_line(args: &std::collections::BTreeMap<String, String>) -> Result<PlanLine, String> {
    let mut line = plan_line_unmonitored(args)?;
    // GitHub #7073 -- `args.monitor` moves QEMU's human monitor off the
    // multiplexed stdio onto what it names (`unix:<path>,server,nowait`), where
    // `nros run --trace-from memory` reads the trace ring with `pmemsave`.
    // Every line takes it, so it is applied here, once.
    // `before_kernel` ends with `-kernel`, whose value the caller appends, so
    // the flag goes in front of it, or after the kernel when a line has none.
    if let Some(m) = args.get("monitor") {
        let flag = ["-monitor".to_string(), m.clone()];
        if line.before_kernel.last().map(String::as_str) == Some("-kernel") {
            let at = line.before_kernel.len() - 1;
            line.before_kernel.splice(at..at, flag);
        } else {
            line.after_kernel.extend(flag);
        }
    }
    Ok(line)
}

fn plan_line_unmonitored(
    args: &std::collections::BTreeMap<String, String>,
) -> Result<PlanLine, String> {
    if let Some(w) = args.get("board") {
        let board = Board::from_word(w).ok_or_else(|| {
            format!(
                "`args.board = {w:?}` names no QEMU board line (known: {})",
                Board::ALL.map(Board::word).join(", ")
            )
        })?;
        let mac = args.get("mac").map(String::as_str);
        let need = |k: &str| {
            args.get(k)
                .map(String::as_str)
                .ok_or_else(|| format!("`args.net = {:?}` needs `args.{k}`", args.get("net")))
        };
        let net = match args.get("net").map(String::as_str) {
            None | Some("user") => Net::User { mac },
            Some("none") => Net::None,
            Some("dgram") => Net::Dgram {
                local: need("net_local")?,
                remote: need("net_remote")?,
                mac: need("mac")?,
            },
            Some("mcast") => Net::Mcast {
                group: need("net_mcast")?,
                mac: need("mac")?,
            },
            Some(other) => {
                return Err(format!(
                    "`args.net = {other:?}` names no network (known: user, none, dgram, mcast)"
                ));
            }
        };
        return Ok(board_line(board, net).into());
    }
    let need = |k: &str| {
        args.get(k)
            .cloned()
            .ok_or_else(|| format!("the plan's QEMU args state no `{k}`"))
    };
    let system = need("system")?;
    let machine = need("machine")?;
    let mut v = Vec::new();
    if let Some(cpu) = args.get("cpu") {
        v.extend(["-cpu".to_string(), cpu.clone()]);
    }
    v.extend(["-machine".to_string(), machine]);
    v.extend(
        console_args(args.contains_key("semihosting"))
            .iter()
            .map(|a| (*a).to_string()),
    );
    for (key, flag) in [
        ("icount", "-icount"),
        ("semihosting", "-semihosting-config"),
        ("nic", "-nic"),
        ("smp", "-smp"),
    ] {
        // GitHub #7144 -- the plan states `icount = "off"` rather than
        // dropping the key, so "off" is never read as "unset".
        if key == "icount" && args.get(key).map(String::as_str) == Some("off") {
            continue;
        }
        if let Some(val) = args.get(key) {
            v.extend([flag.to_string(), val.clone()]);
        }
    }
    v.push("-kernel".to_string());
    Ok(PlanLine {
        exe: system_exe(&system),
        before_kernel: v,
        after_kernel: Vec::new(),
    })
}

/// The executable name of QEMU's `<system>` emulator, `qemu-system-<system>`
/// (`arm`, `riscv64`, `aarch64`, the Zephyr SDK's `xilinx-aarch64`). The one
/// spelling of the name, so a consumer names the system and never the binary.
#[must_use]
pub fn system_exe(system: &str) -> String {
    format!("qemu-system-{system}")
}

/// The MAC a ThreadX riscv64 image expects for `peer_index` — `52:54:00:12:34:56`
/// for 0 (talker/server), `…:57` for 1 (listener/client). It must match the
/// firmware's `Config::default()` / `Config::listener()` presets in
/// `nros-board-threadx-qemu-riscv64`; peer 0's is also QEMU's own default for
/// a first NIC.
#[must_use]
pub fn threadx_riscv64_mac(peer_index: u8) -> String {
    format!("52:54:00:12:34:{:02x}", 0x56u8.wrapping_add(peer_index))
}

fn words(s: &[&str]) -> Vec<String> {
    s.iter().map(|w| (*w).to_string()).collect()
}

/// The boot line for `board` with its NIC attached per `net`.
///
/// NuttX's defconfigs enable `CONFIG_DRIVERS_VIRTIO_MMIO`, so on both NuttX
/// boards the NIC is a `virtio-net-device` on the MMIO transport, never the
/// PCI device `-nic user` would add on `virt`. `-icount shift=auto` keeps
/// NuttX's virtual clock on wall-clock so `sleep()` and timeouts run at real
/// rates. ThreadX riscv64 needs the non-legacy virtio-mmio transport and its
/// NIC on the first MMIO bus.
#[must_use]
pub fn board_line(board: Board, net: Net<'_>) -> Line {
    let (exe, before) = match board {
        Board::NuttxArmVirt => (
            "qemu-system-arm",
            words(&[
                "-M",
                "virt",
                "-cpu",
                "cortex-a7",
                "-nographic",
                "-icount",
                "shift=auto",
                "-kernel",
            ]),
        ),
        Board::NuttxRvVirt => (
            "qemu-system-riscv32",
            words(&[
                "-M",
                "virt",
                "-bios",
                "none",
                "-nographic",
                "-icount",
                "shift=auto",
                "-kernel",
            ]),
        ),
        Board::ThreadxRiscv64 => (
            "qemu-system-riscv64",
            words(&[
                "-M",
                "virt",
                "-m",
                "256M",
                "-bios",
                "none",
                "-nographic",
                "-global",
                "virtio-mmio.force-legacy=false",
                "-kernel",
            ]),
        ),
    };
    let device = |mac: Option<&str>| {
        let mut device = String::from("virtio-net-device,netdev=net0");
        if board == Board::ThreadxRiscv64 {
            device.push_str(",bus=virtio-mmio-bus.0");
        }
        if let Some(mac) = mac {
            device.push_str(",mac=");
            device.push_str(mac);
        }
        device
    };
    let mut before = before;
    let after = match net {
        Net::None => words(&["-nic", "none"]),
        Net::User { mac } => vec![
            "-netdev".to_string(),
            "user,id=net0".to_string(),
            "-device".to_string(),
            device(mac),
        ],
        Net::Mcast { group, mac } => vec![
            "-netdev".to_string(),
            format!("socket,id=net0,mcast={group}"),
            "-device".to_string(),
            device(Some(mac)),
        ],
        Net::Dgram { local, remote, mac } => {
            // `-icount shift=auto` keeps a timer aligned with SLIRP's host I/O
            // during WFI. A dgram link has no SLIRP, and under icount a burst of
            // RTPS traffic advances virtual time by milliseconds per wall
            // second, so a 1 Hz publish timer fired about once per 30 s
            // (phase-160.K, measured on NuttX virt). Wall-clock it is.
            if let Some(i) = before.iter().position(|a| a == "-icount") {
                before.drain(i..i + 2);
            }
            vec![
                "-netdev".to_string(),
                format!(
                    "dgram,id=net0,local.type=unix,local.path={local},\
                     remote.type=unix,remote.path={remote}"
                ),
                "-device".to_string(),
                device(Some(mac)),
            ]
        }
    };
    Line {
        exe,
        before_kernel: before,
        after_kernel: after,
    }
}

#[cfg(test)]
mod tests {

    /// GitHub #7073 -- `args.monitor` puts the human monitor on a socket, on
    /// a generic line and a fixed board line alike, never between `-kernel`
    /// and its image.
    #[test]
    fn a_monitor_arg_moves_the_monitor_and_keeps_the_kernel_flag_whole() {
        let mut args = std::collections::BTreeMap::new();
        for (k, v) in [
            ("system", "arm"),
            ("machine", "mps3-an536"),
            ("monitor", "unix:/r/m.sock,server,nowait"),
        ] {
            args.insert(k.to_string(), v.to_string());
        }
        let argv = plan_line(&args).unwrap().argv("K").join(" ");
        assert!(
            argv.ends_with("-monitor unix:/r/m.sock,server,nowait -kernel K"),
            "{argv}"
        );
        let mut board = std::collections::BTreeMap::new();
        board.insert("board".to_string(), Board::ALL[0].word().to_string());
        let plain = plan_line(&board).unwrap().argv("K");
        board.insert("monitor".to_string(), "unix:/m,server,nowait".to_string());
        let with = plan_line(&board).unwrap().argv("K");
        assert_eq!(with.len(), plain.len() + 2);
        let k = with.iter().position(|a| a == "-kernel").unwrap();
        assert_eq!(with[k + 1], "K");
        assert!(
            with.windows(2)
                .any(|w| w[0] == "-monitor" && w[1] == "unix:/m,server,nowait")
        );
    }

    /// GitHub #7144 -- `icount = "off"` renders as no `-icount`, and a shift
    /// as itself.
    #[test]
    fn an_icount_of_off_renders_no_flag() {
        let mut args: std::collections::BTreeMap<String, String> = [
            ("system", "arm"),
            ("machine", "mps3-an536"),
            ("icount", "off"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let off = plan_line(&args).unwrap().argv("K").join(" ");
        assert!(!off.contains("-icount"), "{off}");
        args.insert("icount".into(), "shift=4".into());
        let on = plan_line(&args).unwrap().argv("K").join(" ");
        assert!(on.contains("-icount shift=4"), "{on}");
    }

    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("nros-qemu-ladder-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn touch(p: &Path) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "").unwrap();
    }

    #[test]
    fn the_ladder_is_env_then_current_prefix_then_store_and_never_path() {
        let d = tmp("ladder");
        let store = d.join("store/qemu/11.0");
        touch(&store.join("bin/qemu-system-arm"));
        let none = |_: &str| None;
        let ctx = Ctx {
            getenv: &none,
            project_prefix: Some(d.join("build/qemu")),
            pin: Some("11.0".into()),
            store_dir: Some(store.clone()),
            store_targets: None,
            stale_prefix: StalePrefix::Skip,
        };
        // No prefix: the store answers.
        assert_eq!(
            locate("qemu-system-arm", &ctx),
            QemuBin::Found {
                path: store.join("bin/qemu-system-arm"),
                rung: "store"
            }
        );
        // A STALE prefix is skipped, not taken…
        touch(&d.join("build/qemu/bin/qemu-system-arm"));
        std::fs::write(d.join("build/qemu/.nros-provenance"), "version = \"9.0\"\n").unwrap();
        assert!(matches!(
            locate("qemu-system-arm", &ctx),
            QemuBin::Found { rung: "store", .. }
        ));
        // …or refused, when the caller says so.
        let refusing = Ctx {
            stale_prefix: StalePrefix::Refuse,
            getenv: &none,
            project_prefix: ctx.project_prefix.clone(),
            pin: ctx.pin.clone(),
            store_dir: ctx.store_dir.clone(),
            store_targets: None,
        };
        match locate("qemu-system-arm", &refusing) {
            QemuBin::RefusedPrefix { why, .. } => assert!(why.contains("holds 9.0"), "{why}"),
            other => panic!("{other:?}"),
        }
        // A current one wins over the store.
        std::fs::write(
            d.join("build/qemu/.nros-provenance"),
            "version = \"11.0\"\n",
        )
        .unwrap();
        assert!(matches!(
            locate("qemu-system-arm", &ctx),
            QemuBin::Found {
                rung: "project",
                ..
            }
        ));
        // The env override beats both.
        let env = |k: &str| (k == "QEMU_SYSTEM_ARM").then(|| OsString::from("/opt/q"));
        let ctx_env = Ctx {
            getenv: &env,
            ..ctx
        };
        assert_eq!(
            locate("qemu-system-arm", &ctx_env),
            QemuBin::Found {
                path: "/opt/q".into(),
                rung: "env"
            }
        );
        // Nothing provisioned for riscv64: missing, naming the remedy — never PATH.
        match locate("qemu-system-riscv64", &ctx_env) {
            QemuBin::Missing { why } => assert!(why.contains("nros setup --tool qemu"), "{why}"),
            other => panic!("{other:?}"),
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A target the store does not build is the host's — never `nros setup
    /// --tool qemu`, which would provision a QEMU without it — unless the env
    /// override names one.
    #[test]
    fn a_target_the_store_does_not_build_is_the_hosts() {
        assert_eq!(
            targets_of_configure(
                "./configure --prefix={prefix} --target-list=arm-softmmu,riscv64-softmmu --x"
            ),
            Some(vec!["arm".to_string(), "riscv64".to_string()])
        );
        let none = |_: &str| None;
        let ctx = Ctx {
            getenv: &none,
            project_prefix: None,
            pin: None,
            store_dir: None,
            store_targets: Some(vec!["arm".into(), "riscv64".into()]),
            stale_prefix: StalePrefix::Skip,
        };
        match locate("qemu-system-riscv32", &ctx) {
            QemuBin::Host { why } => {
                assert!(why.contains("apt install qemu-system-misc"), "{why}");
                assert!(!why.contains("nros setup"), "{why}");
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            locate("qemu-system-arm", &ctx),
            QemuBin::Missing { .. }
        ));
        let env = |k: &str| (k == "QEMU_SYSTEM_RISCV32").then(|| OsString::from("/opt/rv32"));
        let ctx = Ctx {
            getenv: &env,
            ..ctx
        };
        assert!(matches!(
            locate("qemu-system-riscv32", &ctx),
            QemuBin::Found { rung: "env", .. }
        ));
    }

    /// The three lines, spelled out once. Both consumers' tests compare what
    /// they launch or print against [`board_line`]; this pins the line itself,
    /// so a change to it is a reviewed diff here and not a silent move in both.
    #[test]
    fn the_board_lines() {
        let user = Net::User { mac: None };
        assert_eq!(
            board_line(Board::NuttxArmVirt, user).argv("K").join(" "),
            "-M virt -cpu cortex-a7 -nographic -icount shift=auto -kernel K \
             -netdev user,id=net0 -device virtio-net-device,netdev=net0"
        );
        assert_eq!(board_line(Board::NuttxArmVirt, user).exe, "qemu-system-arm");
        assert_eq!(
            board_line(Board::NuttxRvVirt, Net::None)
                .argv("K")
                .join(" "),
            "-M virt -bios none -nographic -icount shift=auto -kernel K -nic none"
        );
        assert_eq!(
            board_line(Board::NuttxRvVirt, user).exe,
            "qemu-system-riscv32"
        );
        let mac = threadx_riscv64_mac(1);
        assert_eq!(mac, "52:54:00:12:34:57");
        assert_eq!(
            board_line(Board::ThreadxRiscv64, Net::User { mac: Some(&mac) })
                .argv("K")
                .join(" "),
            "-M virt -m 256M -bios none -nographic -global virtio-mmio.force-legacy=false \
             -kernel K -netdev user,id=net0 \
             -device virtio-net-device,netdev=net0,bus=virtio-mmio-bus.0,mac=52:54:00:12:34:57"
        );
        assert_eq!(
            board_line(Board::ThreadxRiscv64, user).exe,
            "qemu-system-riscv64"
        );
    }

    /// Issue 2170 — the two-guest dgram link: the board's own machine line,
    /// the AF_UNIX pair after the kernel, and no `-icount` (no SLIRP to align
    /// with). The ThreadX pair's line is byte-for-byte what its launcher
    /// spelled by hand before.
    #[test]
    fn a_dgram_pair_shares_the_boards_machine_line() {
        let dgram = Net::Dgram {
            local: "/t/a.sock",
            remote: "/t/b.sock",
            mac: "52:54:00:12:34:56",
        };
        assert_eq!(
            board_line(Board::ThreadxRiscv64, dgram).argv("K").join(" "),
            "-M virt -m 256M -bios none -nographic -global virtio-mmio.force-legacy=false \
             -kernel K -netdev dgram,id=net0,local.type=unix,local.path=/t/a.sock,\
             remote.type=unix,remote.path=/t/b.sock \
             -device virtio-net-device,netdev=net0,bus=virtio-mmio-bus.0,mac=52:54:00:12:34:56"
        );
        let nuttx = board_line(Board::NuttxArmVirt, dgram).argv("K");
        assert!(!nuttx.iter().any(|a| a == "-icount"), "{nuttx:?}");
        assert!(
            nuttx
                .join(" ")
                .starts_with("-M virt -cpu cortex-a7 -nographic -kernel K")
        );
    }

    #[test]
    fn a_plan_line_renders_the_table_order_and_the_fixed_boards() {
        use std::collections::BTreeMap;
        let args: BTreeMap<String, String> = [
            ("system", "arm"),
            ("cpu", "cortex-m3"),
            ("machine", "mps2-an385"),
            ("icount", "shift=auto"),
            ("semihosting", "enable=on,target=native"),
            ("nic", "user,model=lan9118"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let l = plan_line(&args).unwrap();
        assert_eq!(l.exe, "qemu-system-arm");
        assert_eq!(
            l.argv("k").join(" "),
            "-cpu cortex-m3 -machine mps2-an385 -display none -icount shift=auto \
             -semihosting-config enable=on,target=native -nic user,model=lan9118 -kernel k"
        );
        // Issue 2379 -- a multi-core board's `-smp` (qemu_cortex_a53 smp),
        // after the NIC, as Zephyr's own run line places it.
        let mut smp = args.clone();
        smp.insert("smp".to_string(), "cpus=2".to_string());
        assert!(
            plan_line(&smp)
                .unwrap()
                .argv("k")
                .join(" ")
                .ends_with("-nic user,model=lan9118 -smp cpus=2 -kernel k")
        );
        for b in Board::ALL {
            let mut a = BTreeMap::new();
            a.insert("board".to_string(), b.word().to_string());
            assert_eq!(
                plan_line(&a).unwrap(),
                PlanLine::from(board_line(b, Net::User { mac: None }))
            );
        }
        let threadx = |kv: &[(&str, &str)]| -> BTreeMap<String, String> {
            [("board", "threadx-riscv64")]
                .iter()
                .chain(kv)
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect()
        };
        let mac = "52:54:00:12:34:56";
        assert_eq!(
            plan_line(&threadx(&[
                ("net", "dgram"),
                ("net_local", "/a"),
                ("net_remote", "/b"),
                ("mac", mac)
            ]))
            .unwrap(),
            PlanLine::from(board_line(
                Board::ThreadxRiscv64,
                Net::Dgram {
                    local: "/a",
                    remote: "/b",
                    mac
                }
            ))
        );
        assert_eq!(
            plan_line(&threadx(&[
                ("net", "mcast"),
                ("net_mcast", "230.0.0.1:1"),
                ("mac", mac)
            ]))
            .unwrap()
            .argv("K")
            .join(" "),
            "-M virt -m 256M -bios none -nographic -global virtio-mmio.force-legacy=false \
             -kernel K -netdev socket,id=net0,mcast=230.0.0.1:1 \
             -device virtio-net-device,netdev=net0,bus=virtio-mmio-bus.0,mac=52:54:00:12:34:56"
        );
        assert_eq!(
            plan_line(&threadx(&[("net", "none")])).unwrap(),
            PlanLine::from(board_line(Board::ThreadxRiscv64, Net::None))
        );
        assert!(plan_line(&threadx(&[("net", "dgram")])).is_err());
        assert!(plan_line(&threadx(&[("net", "tap")])).is_err());
        assert_eq!(system_exe("aarch64"), "qemu-system-aarch64");
        assert!(plan_line(&BTreeMap::from([("system".into(), "arm".into())])).is_err());
        assert!(plan_line(&BTreeMap::from([("board".into(), "x".into())])).is_err());
    }

    /// User mode is on the same ladder: its own variable, and the store's
    /// `bin/` answers whether the store holds it, whatever the system target
    /// list says.
    #[test]
    fn user_mode_is_on_the_same_ladder() {
        assert_eq!(env_var("qemu-aarch64"), "QEMU_USER_AARCH64");
        assert_eq!(env_var("qemu-system-arm"), "QEMU_SYSTEM_ARM");
        assert!(is_user_mode("qemu-aarch64") && !is_user_mode("qemu-system-arm"));
        let d = std::env::temp_dir().join(format!("nros-ladder-user-{}", std::process::id()));
        std::fs::create_dir_all(d.join("bin")).unwrap();
        let none = |_: &str| None;
        let ctx = |store: Option<PathBuf>| Ctx {
            getenv: &none,
            project_prefix: None,
            pin: Some("11.0.0-nros9".into()),
            store_dir: store,
            store_targets: Some(vec!["arm".into(), "riscv64".into()]),
            stale_prefix: StalePrefix::Skip,
        };
        // Not in the store: missing (the caller may try `$PATH`), never `Host`.
        assert!(matches!(
            locate("qemu-aarch64", &ctx(Some(d.clone()))),
            QemuBin::Missing { .. }
        ));
        std::fs::write(d.join("bin/qemu-aarch64"), "").unwrap();
        assert_eq!(
            locate("qemu-aarch64", &ctx(Some(d.clone()))),
            QemuBin::Found {
                path: d.join("bin/qemu-aarch64"),
                rung: "store"
            }
        );
        let env =
            |k: &str| (k == "QEMU_USER_AARCH64").then(|| OsString::from("/opt/q/qemu-aarch64"));
        let c = Ctx {
            getenv: &env,
            ..ctx(Some(d.clone()))
        };
        assert!(matches!(
            locate("qemu-aarch64", &c),
            QemuBin::Found { rung: "env", .. }
        ));
        let _ = std::fs::remove_dir_all(&d);
    }
}
