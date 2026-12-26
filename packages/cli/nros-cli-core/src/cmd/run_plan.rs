//! phase-528 W1 — the RunPlan resolver (RFC-0118 D3/D5), and `nros run`'s
//! `--dry-run` / `--why`.
//!
//! One function from (verb, image, invocation) to an
//! [`nros_extension::plan::RunPlan`]: [`resolve`]. Its three consumers are
//! `nros build`'s next step ([`crate::cmd::build_next::next_steps`] renders
//! the plan), the `nros run` / `nros flash` verbs, and the test harness
//! (phase-528 W5). None of them derives a launch of its own.
//!
//! # The ladder (RFC-0118 D5)
//!
//! Highest precedence first; every field the plan carries records the rung
//! that supplied it in `provenance`, under these words:
//!
//! | rung | word | source |
//! | --- | --- | --- |
//! | 1 | `invocation` | `--port`, `--probe`, `--runner`, arguments after `--` |
//! | 2 | `image` | `[image.<id>.run\|flash\|console]` over `[image_defaults]`'s, already merged key by key when `system.toml` was read |
//! | 3 | `bench` | `$NROS_HOME/bench.toml` and the attached devices ([`bench_for`], RFC-0118 D6), for a flash target |
//! | 4 | `board` | `[board.run]`, `[board.run.qemu]`, `[board.flash]`, `[board.console]` |
//! | 5 | `method` | the runner's own defaults, and what the board's platform and triple imply (never the target itself: a board states `[board.run]` or `[board.flash]`) |
//!
//! Tables merge KEY BY KEY across rungs: an image stating `[image.<id>.flash]
//! chip` keeps the board's `method` and `prepare`.
//!
//! # Runner choice (RFC-0119 D8)
//!
//! `run`: a host image is `nros_runner_native`; an emulator Zephyr's own build
//! runs ([`WEST_EMULATORS`]) on a west build is `nros_runner_west`; the FVP
//! is `nros_runner_fvp`; otherwise the emulator kind names it (`qemu`,
//! `renode`). A kind outside the descriptor vocabulary never gets here: the
//! descriptor refuses it at load. `flash`: a
//! `command` template is `nros_runner_command`, any other method is the runner
//! package of that name. The packages are W3's and phase-529's to write; the
//! plan names them now.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use nros_extension::plan::{
    Console, ConsoleKind as PlanConsoleKind, Link, LinkKind, PrepareStep as PlanStep, RunPlan,
    RunnerRef, Target, Verb,
};
use nros_orchestration_ir::target_exec::{ConsoleKind, ConsoleTable, FlashTable, over};

use crate::{
    cmd::build_next::BuildOutput,
    orchestration::board_descriptor::{BoardDescriptor, PlatformKind, triple_of_build_target},
};

/// Rung words, as `provenance` records them.
pub const INVOCATION: &str = "invocation";
/// See [`INVOCATION`].
pub const IMAGE: &str = "image";
/// See [`INVOCATION`]. The machine's bench ([`bench_for`]).
pub const BENCH: &str = "bench";
/// See [`INVOCATION`].
pub const BOARD: &str = "board";
/// See [`INVOCATION`].
pub const METHOD: &str = "method";
/// See [`INVOCATION`]. What the image's own build recorded (its west build's
/// CMake cache), not a ladder level the user states.
pub const BUILD: &str = "build";

/// What an image's `system.toml` says about how it is run, flashed and
/// observed — `[image.<id>.flash|console]` over `[image_defaults]`'s (merged
/// key by key at parse time), and its `locator` for the plan's link.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImageTables {
    pub flash: Option<FlashTable>,
    pub console: Option<ConsoleTable>,
    /// The image's `locator` (`tcp/10.0.2.2:7447`, `serial/…`).
    pub locator: Option<String>,
    /// The router an image on this board dials when it states no `locator`
    /// ([`board_default_locator`]): the plan's link below the image's, on the
    /// BOARD rung. Filled by the caller that has the board's descriptor file;
    /// the constructors leave it empty.
    pub board_locator: Option<String>,
    /// Where [`Self::board_locator`] was read when the board's rule answered
    /// nothing and the build's merged Kconfig did: the symbol and the file
    /// (`CONFIG_NROS_LOCATOR in <build>/zephyr/.config`), which `--why`
    /// names beside the rung (issue 2368). `None`: the board's own rule.
    pub board_locator_from: Option<String>,
    /// The image's resolved network as the build receives it (the
    /// `NROS_IMAGE_NET` text), which carries `[image.<id>.run] nic` and the
    /// MAC the firmware was built with. `None`: the image states no network.
    pub net: Option<String>,
    /// `[image.<id>.run] method` / `command`: the runner the image names,
    /// above the one its board's `[board.run]` implies (phase-527 W7).
    pub run_method: Option<String>,
    /// See [`Self::run_method`].
    pub run_command: Option<String>,
    /// The image's ROS edition, `[image]` > `[image_defaults]` > `[system]`
    /// (RFC-0056). `None` when no table states one. `nros run` compares it
    /// with the sourced ROS 2 (issue 2260).
    pub ros_edition: Option<String>,
    /// `[image.<id>.test]`: what the image's console must show to pass as a
    /// test. `None`: the image is not a test.
    pub test: Option<nros_orchestration_ir::image_test::ImageTest>,
    /// `[image.<id>.run] icount`: QEMU's instruction counting for this image,
    /// over the board's. `None`: the board's.
    // GitHub #7144.
    pub icount: Option<nros_orchestration_ir::target_exec::Icount>,
    /// The UDP ports the image receives DDS on, when its RMW file fixes them
    /// (a CycloneDDS participant with a fixed index). A QEMU user-mode
    /// network forwards each from the host to the guest: it carries no
    /// multicast, and the host cannot dial the guest any other way.
    // GitHub #7116.
    pub guest_udp_ports: Vec<u32>,
}

// Issue 3052's class -- the effective flash runner was read in two places
// (the order decision in `nros flash` and the post-build hint), and the hint
// read runners.yaml alone, so it named `jlink` for a board whose
// `[board.flash] runner` is `pyocd`. Every reader goes through here;
// `tests::nothing_else_reads_runners_yaml` holds it so.
/// The tool that programs the target, by its runner name: for `west`, the
/// plan's `runner` (`--runner`, else the image's or board's `[flash]
/// runner`), else the `flash-runner` the build's `zephyr/runners.yaml` names;
/// for any other method, the method itself. `None` for a `command` template,
/// which nros cannot see into, or a `west` plan with neither.
#[must_use]
pub fn flash_runner(plan: &RunPlan) -> Option<String> {
    match plan.target.flasher.as_deref()? {
        "command" => None,
        "west" => plan.args.get("runner").cloned().or_else(|| {
            let dir = plan.build_dir.as_ref()?;
            let yaml = std::fs::read_to_string(dir.join("zephyr").join("runners.yaml")).ok()?;
            nros_extension::flash_runner::parse_runners_yaml(&yaml).default
        }),
        method => Some(method.to_string()),
    }
}

/// Issue 2260 — the warning `nros run` prints when the image speaks one ROS
/// edition and the shell's ROS 2 (`$ROS_DISTRO`) is another. Peers on
/// different editions exchange nothing, with no error on either side: the
/// type hash in each key expression differs, so no subscription matches.
///
/// `None` when they agree, when nothing is sourced, or when the sourced
/// distro is not one nano-ros generates for (then no claim can be made).
#[must_use]
pub fn edition_mismatch_note(image_edition: &str, ros_distro: Option<&str>) -> Option<String> {
    let distro = ros_distro.map(str::trim).filter(|d| !d.is_empty())?;
    let sourced = rosidl_codegen::RosEdition::parse(distro)?;
    let image = rosidl_codegen::RosEdition::parse(image_edition)?;
    (sourced != image).then(|| {
        format!(
            "this image speaks ROS 2 {img}, and the shell's ROS 2 is {src} ($ROS_DISTRO): \
             a {src} node will see its topics and receive nothing, with no error on either \
             side. Set `ros_edition = \"{src}\"` in the bringup's system.toml (or the image's \
             [image.<id>]) to talk to it.",
            img = image.as_str(),
            src = sourced.as_str(),
        )
    })
}

impl ImageTables {
    /// From a workspace image (already overlaid on `[image_defaults]`) and
    /// its resolved network.
    #[must_use]
    pub fn from_block(
        b: &crate::orchestration::image::ImageBlock,
        net: Option<&crate::orchestration::image_net::ImageNet>,
    ) -> Self {
        Self {
            flash: b.flash.clone(),
            console: b.console.clone(),
            locator: b.locator.clone(),
            board_locator: None,
            board_locator_from: None,
            net: net.map(crate::orchestration::image_net::ImageNet::text),
            run_method: b.run.method.clone(),
            run_command: b.run.command.as_ref().map(|c| c.as_str().to_string()),
            ros_edition: b.ros_edition.clone(),
            test: b.test.clone(),
            icount: b.run.icount,
            guest_udp_ports: Vec::new(),
        }
    }

    /// From a leaf's `system.toml` and its resolved network.
    #[must_use]
    pub fn from_leaf(
        l: &nros_orchestration_ir::leaf_system::LeafSystem,
        net: Option<&crate::orchestration::image_net::ImageNet>,
    ) -> Self {
        Self {
            flash: l.network.flash.clone(),
            console: l.network.console.clone(),
            locator: l.network.locator.clone(),
            board_locator: None,
            board_locator_from: None,
            net: net.map(crate::orchestration::image_net::ImageNet::text),
            run_method: l.network.run.method.clone(),
            run_command: l
                .network
                .run
                .command
                .as_ref()
                .map(|c| c.as_str().to_string()),
            ros_edition: l.ros_edition.clone(),
            test: l.test.clone(),
            icount: l.network.run.icount,
            guest_udp_ports: Vec::new(),
        }
    }
}

/// The router an image on `board` dials when it states no `locator`:
/// `nros_board_build::board_net::default_locator_over`, the one rule the
/// board crates and the cmake entry-locator rung read too, over the board's
/// network with the image's own interface applied (`image_net`, the
/// `NROS_IMAGE_NET` text).
///
/// Where that rule answers nothing because the RTOS's configuration owns the
/// network (Zephyr, RFC-0109 D2), the same rung reads what the image was
/// built with: the merged Kconfig of its west build, `west_build`'s
/// `zephyr/.config` ([`west_build_locator`], issue 2301). `Ok(None)`: no
/// descriptor file and no built configuration, or neither states a locator.
///
/// # Errors
///
/// The descriptor's `[board.net]`, or the image network text, is malformed.
pub fn board_default_locator(
    descriptor: &BoardDescriptor,
    board: &str,
    nano_ros_root: Option<&Path>,
    image_net: Option<&str>,
    west_build: Option<&Path>,
) -> Result<Option<String>, String> {
    Ok(
        board_default_locator_from(descriptor, board, nano_ros_root, image_net, west_build)?
            .map(|(l, _)| l),
    )
}

/// [`board_default_locator`], with where the answer was read when the
/// build's `.config` gave it ([`west_build_locator_from`]'s text; `None` for
/// the board's own rule), for `--why` (issue 2368).
///
/// # Errors
///
/// As [`board_default_locator`].
pub fn board_default_locator_from(
    descriptor: &BoardDescriptor,
    board: &str,
    nano_ros_root: Option<&Path>,
    image_net: Option<&str>,
    west_build: Option<&Path>,
) -> Result<Option<(String, Option<String>)>, String> {
    if let Some(l) = board_net_locator(descriptor, board, nano_ros_root, image_net)? {
        return Ok(Some((l, None)));
    }
    Ok(west_build
        .and_then(west_build_locator_from)
        .map(|(l, from)| (l, Some(from))))
}

/// [`board_default_locator`]'s descriptor half.
fn board_net_locator(
    descriptor: &BoardDescriptor,
    board: &str,
    nano_ros_root: Option<&Path>,
    image_net: Option<&str>,
) -> Result<Option<String>, String> {
    use nros_board_build::board_net::{ResolvedNet, default_locator_over, resolve};
    let Some(file) = crate::cmd::build::board_descriptor_file(descriptor, nano_ros_root) else {
        return Ok(None);
    };
    let mut net = resolve(&file, Some(board), ResolvedNet::platform_default())
        .map_err(|e| format!("{}: {e}", file.display()))?;
    if let Some(t) = image_net.filter(|t| !t.is_empty())
        && let Some(i) =
            nros_board_facts::image_net::primary(t).map_err(|e| format!("image network: {e}"))?
    {
        net = net.with_interface(&i);
    }
    default_locator_over(&file, Some(board), &net).map_err(|e| format!("{}: {e}", file.display()))
}

/// The router a west-built image dials, from the merged Kconfig the build
/// wrote (`<build_dir>/zephyr/.config`): `CONFIG_NROS_LOCATOR`, else
/// the XRCE agent pair as `udp/<addr>:<port>` (issue 2301). Zephyr merges the
/// module default, the board's `prj.conf` and the image's fragment last-wins,
/// so only this file holds what the firmware dials; any other reader would
/// re-derive the merge. `None`: no such file (no evidence), or it states no
/// locator.
#[must_use]
pub fn west_build_locator(build_dir: &Path) -> Option<String> {
    west_build_locator_from(build_dir).map(|(l, _)| l)
}

/// [`west_build_locator`], with the symbol(s) and file it was read from
/// (`CONFIG_NROS_LOCATOR in <build_dir>/zephyr/.config`), so `--why`
/// names what a reader would change (issue 2368).
#[must_use]
pub fn west_build_locator_from(build_dir: &Path) -> Option<(String, String)> {
    let file = build_dir.join("zephyr").join(".config");
    let text = std::fs::read_to_string(&file).ok()?;
    let value = |key: &str| {
        text.lines().find_map(|l| {
            let v = l.strip_prefix(key)?.strip_prefix('=')?;
            let v = v.trim();
            let v = v
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .unwrap_or(v);
            (!v.is_empty()).then(|| v.to_string())
        })
    };
    if let Some(l) = value("CONFIG_NROS_LOCATOR") {
        return Some((l, format!("CONFIG_NROS_LOCATOR in {}", file.display())));
    }
    let addr = value("CONFIG_NROS_XRCE_AGENT_ADDR")?;
    let port = value("CONFIG_NROS_XRCE_AGENT_PORT")?;
    Some((
        format!("udp/{addr}:{port}"),
        format!(
            "CONFIG_NROS_XRCE_AGENT_ADDR + CONFIG_NROS_XRCE_AGENT_PORT in {}",
            file.display()
        ),
    ))
}

/// The Zephyr tree a west build was configured against: its CMake cache's
/// `ZEPHYR_BASE` (issue 2353). The run plan carries it as
/// `args.zephyr_base`, so the west runner finds the workspace `nros build`
/// used, whatever the caller's environment or working directory. `None`: no
/// cache, or it names none.
#[must_use]
pub fn west_build_zephyr_base(build_dir: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(build_dir.join("CMakeCache.txt")).ok()?;
    text.lines().find_map(|l| {
        let (key, value) = l.split_once('=')?;
        (key.split(':').next() == Some("ZEPHYR_BASE") && !value.trim().is_empty())
            .then(|| PathBuf::from(value.trim()))
    })
}

/// D5 rung 1: what the command line said.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Invocation {
    /// `--port`: the console (and, for a flasher, the target) device.
    pub port: Option<String>,
    /// `--probe`: a debug probe's serial.
    pub probe: Option<String>,
    /// `--runner`: passed to the method (`west flash --runner jlink`).
    pub runner: Option<String>,
    /// Arguments after `--`, unchanged.
    pub passthrough: Vec<String>,
    /// `--icount`: QEMU's instruction counting for this run, over the image's
    /// and the board's.
    // GitHub #7144.
    pub icount: Option<nros_orchestration_ir::target_exec::Icount>,
}

/// D5 rung 3: what THIS machine's bench says for the board — the port and
/// probe [`bench_for`] resolves from `$NROS_HOME/bench.toml` and the attached
/// devices (phase-529 W4, [`crate::cmd::bench`]). The resolver applies it to
/// a FLASH target only: an emulator's console is the emulator's, never a
/// device on this machine's bus. `Bench::default()` is "this machine adds
/// nothing", which is what `nros build`'s next step and `nros run` pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Bench {
    pub port: Option<String>,
    pub probe: Option<String>,
}

/// The bench rung for `board` under `verb`: its port by RFC-0118 D6's
/// ladder past the invocation (the bench file's entry found on the bus, else
/// exactly one device matching the console's USB id), and the entry's probe.
/// Nothing for `run`. `invocation.port` (`--port`, or `NROS_PORT` folded in by
/// the verb) answers first, so the bench is not consulted.
///
/// # Errors
///
/// Two candidate devices, or a recorded device that is not attached: a
/// refusal listing what was found (RFC-0118 D2 exit 3).
pub fn bench_for(
    verb: Verb,
    board: &str,
    descriptor: &BoardDescriptor,
    tables: &ImageTables,
    invocation: &Invocation,
    machine: &crate::cmd::bench::Machine,
) -> Result<Bench, ResolveError> {
    if verb == Verb::Run {
        return Ok(Bench::default());
    }
    let mut out = Bench {
        probe: machine.file.entry(board).and_then(|e| e.probe.clone()),
        ..Bench::default()
    };
    if invocation.port.is_some() {
        return Ok(out);
    }
    let usb = over(
        tables.console.as_ref(),
        descriptor.console.as_ref(),
        ConsoleTable::over,
    )
    .and_then(|c| c.usb)
    .map(|u| nros_extension::usb::UsbId {
        vid: u.vid,
        pid: u.pid,
    });
    out.port = crate::cmd::bench::resolve_port(None, None, machine, board, usb)
        .map_err(ResolveError::Unresolved)?
        .map(|(p, _)| p);
    Ok(out)
}

/// Everything [`resolve`] reads.
#[derive(Debug, Clone, Copy)]
pub struct Inputs<'a> {
    /// The image name the plan carries (`<bringup>:<image>`).
    pub image: &'a str,
    /// The board as the image names it, for messages.
    pub board: &'a str,
    pub descriptor: &'a BoardDescriptor,
    /// Where the build put its artifact — the planner's values.
    pub output: Option<&'a BuildOutput>,
    pub tables: &'a ImageTables,
    pub bench: &'a Bench,
    pub invocation: &'a Invocation,
    /// The program to run, when the image's owned entry builds several
    /// (phase-583 W2): `nros run --exec`, else the bringup launch's `exec`
    /// for the entry package. `None` everywhere else.
    pub exec: Option<&'a str>,
}

/// Why no plan resolved. Every arm is RFC-0118 D2's exit 3.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ResolveError {
    /// The verb does not fit the board (`run` on real silicon).
    #[error("{0}")]
    WrongVerb(String),
    /// Nothing on the ladder states what the plan needs.
    #[error("{0}")]
    Unresolved(String),
}

/// A field-by-field provenance recorder.
#[derive(Default)]
struct Prov(BTreeMap<String, String>);

impl Prov {
    fn set(&mut self, key: &str, rung: &str) {
        self.0.insert(key.to_string(), rung.to_string());
    }
}

/// Resolve the plan for `verb`.
///
/// # Errors
///
/// A [`ResolveError`]: the verb does not fit the board, or the ladder states
/// no launcher/flasher, or a `prepare` step the plan contract cannot carry.
pub fn resolve(verb: Verb, i: Inputs<'_>) -> Result<RunPlan, ResolveError> {
    match verb {
        Verb::Run => resolve_run(i),
        Verb::Flash => resolve_flash(i),
        Verb::Console => resolve_console(i),
    }
}

/// The console of a real board (`nros monitor`, and `nros flash --monitor`
/// after the flash): the board's flash target, observed through the `serial`
/// runner. It is the flash plan's resolution, so the port, baud, console
/// command and provenance are the ones the flash used, minus what only a
/// flash needs (the prepare steps, the flash command and chip).
fn resolve_console(i: Inputs<'_>) -> Result<RunPlan, ResolveError> {
    let mut plan = resolve_flash(i).map_err(|e| match e {
        ResolveError::WrongVerb(_) => ResolveError::WrongVerb(format!(
            "board `{}` is not real silicon: its console is the process or emulator `nros run` \
             starts, and `nros run` streams it",
            i.board
        )),
        other => other,
    })?;
    console_of(&mut plan);
    Ok(plan)
}

/// Turn a flash plan into the console plan of the same board: same target,
/// port, baud and console command, the `serial` runner, and none of what only
/// a flash needs. `nros flash --monitor` hands the flashed port on this way,
/// so the console opens the device the flash just wrote.
pub fn console_of(plan: &mut RunPlan) {
    plan.verb = Verb::Console;
    plan.runner = runner("nros_runner_serial", "serial");
    plan.prepare.clear();
    plan.args.remove("command");
    plan.args.remove("chip");
    for k in ["prepare", "args.command", "args.chip"] {
        plan.provenance.remove(k);
    }
    plan.provenance.insert("runner".into(), METHOD.into());
}

fn plan_shell(verb: Verb, i: &Inputs<'_>, runner: RunnerRef, target: Target) -> RunPlan {
    RunPlan {
        protocol: nros_extension::protocol::PROTOCOL,
        image: i.image.to_string(),
        artifacts: BTreeMap::new(),
        build_dir: None,
        verb,
        runner,
        target,
        console: Console {
            kind: PlanConsoleKind::Stdio,
            port: None,
            baud: None,
            command: None,
        },
        link: None,
        args: BTreeMap::new(),
        tools: BTreeMap::new(),
        passthrough: i.invocation.passthrough.clone(),
        prepare: Vec::new(),
        provenance: BTreeMap::new(),
    }
}

fn runner(package: &str, name: &str) -> RunnerRef {
    RunnerRef {
        package: package.to_string(),
        name: name.to_string(),
    }
}

/// The runner package a method word names (`probe-rs` →
/// `nros_runner_probe_rs`).
fn method_runner(method: &str) -> RunnerRef {
    runner(&format!("nros_runner_{}", method.replace('-', "_")), method)
}

/// The emulator kinds a Zephyr build runs itself: its board declares them and
/// the build emits a `run_<kind>` target, so a Zephyr image on one goes to
/// the `west` runner. (The FVP is Zephyr's `armfvp`, which has its own runner
/// for the model path.) Any other kind on a west build is not Zephyr's to
/// run, and is named by its own runner like on any other platform.
///
/// `renode` is NOT one (phase-524 W4b, measured): Zephyr 3.7's
/// `nucleo_f767zi` declares no `run_renode` target, so the `west` runner
/// refused the plan after the build, and a board that does declare one boots
/// Zephyr's own `.resc`, which puts no UART on a host pty for the router. A
/// Renode twin goes to `nros_runner_renode` on every road, which reads the
/// board's `[board.run.renode]` wiring.
pub const WEST_EMULATORS: &[&str] = &["qemu"];

/// The verb that starts an image built for `d`, from the board's facts alone:
/// [`Verb::Run`] for a host process or an emulator a runner drives,
/// [`Verb::Flash`] for silicon, `None` when the board states neither in a form
/// `nros` can act on. It is the board half of [`resolve`]'s choice, in its
/// order (`resolve_run`: host, then emulator; `resolve_flash`: `[board.flash]`, or a
/// Zephyr board's own west runner), for a caller that has no build to plan
/// against yet: `nros new`'s next steps (issue 2282).
/// `start_verb_agrees_with_the_resolver` holds the two together over the
/// catalog.
#[must_use]
pub fn start_verb(d: &BoardDescriptor) -> Option<Verb> {
    match d.run.as_ref() {
        Some(r) if r.host => return Some(Verb::Run),
        Some(r) if r.emulator_parts().is_some() => return Some(Verb::Run),
        _ => {}
    }
    let flashes = d
        .flash
        .as_ref()
        .is_some_and(|f| f.method.is_some() || f.command.is_some())
        || d.platform == PlatformKind::Zephyr;
    flashes.then_some(Verb::Flash)
}

fn is_west(i: &Inputs<'_>) -> bool {
    matches!(i.output, Some(BuildOutput::West { .. }))
}

/// The fixed `nros-qemu-ladder` board a platform + triple boots under, for a
/// board whose `[board.run]` names a QEMU emulator and no `[board.run.qemu]`
/// table (its virtio-mmio NIC varies per harness pair). Method defaults.
fn ladder_board(d: &BoardDescriptor) -> Option<(nros_qemu_ladder::Board, Option<String>)> {
    use nros_qemu_ladder::{Board, threadx_riscv64_mac};
    let triple = d
        .target
        .as_deref()
        .map(triple_of_build_target)
        .unwrap_or("");
    match d.platform {
        PlatformKind::Nuttx if triple.starts_with("armv7a") => Some((Board::NuttxArmVirt, None)),
        PlatformKind::Nuttx if triple.starts_with("riscv32") => Some((Board::NuttxRvVirt, None)),
        // Peer 0's MAC — the firmware's `Config::default()`.
        PlatformKind::ThreadxRiscv64 => Some((Board::ThreadxRiscv64, Some(threadx_riscv64_mac(0)))),
        _ => None,
    }
}

fn resolve_run(i: Inputs<'_>) -> Result<RunPlan, ResolveError> {
    let d = i.descriptor;
    let mut prov = Prov::default();
    let mut target = Target::default();
    match d.run.as_ref() {
        Some(r) if r.host => {
            target.host = true;
            prov.set("target.host", BOARD);
        }
        Some(r) if r.emulator.is_some() => {
            target.emulator = r.emulator.clone();
            prov.set("target.emulator", BOARD);
        }
        _ if d.flash.is_some() => {
            return Err(ResolveError::WrongVerb(format!(
                "board `{}` is real silicon (its descriptor states `[board.flash]` and no \
                 `[board.run]`): `nros run` launches host processes and emulators. To program \
                 it and watch its console, use `nros flash --monitor`.",
                i.board
            )));
        }
        // The descriptor is the one source of how a board runs (RFC-0118 D4):
        // nothing is guessed from a missing triple. The support registry
        // records whether a run was verified, never whether one exists.
        _ => {
            return Err(ResolveError::Unresolved(format!(
                "board `{}` states neither `[board.run]` nor `[board.flash]`, so nothing says how \
                 it runs. Add `[board.run]` to its nros-board.toml with `host = true` for a host \
                 process or `emulator = \"<kind>:<machine>\"` for an emulator, or `[board.flash]` \
                 for real silicon.",
                i.board
            )));
        }
    }

    let emu_kind = target
        .emulator
        .as_deref()
        .and_then(|e| e.split_once(':'))
        .map(|(k, _)| k);
    // phase-527 W7 — `[image.<id>.run] method|command` (the image rung)
    // names the runner above what the board's `[board.run]` implies. The
    // target stays the board's: the runner decides how to reach it.
    let r = match (&i.tables.run_method, &i.tables.run_command) {
        (_, Some(_)) => Some(runner("nros_runner_command", "command")),
        (Some(m), None) => Some(method_runner(m)),
        (None, None) => None,
    };
    let rung = if r.is_some() { IMAGE } else { METHOD };
    let r = r.unwrap_or_else(|| match (target.host, emu_kind) {
        (true, _) => runner("nros_runner_native", "native"),
        (false, Some("fvp")) => runner("nros_runner_fvp", "fvp"),
        (false, Some(k)) if is_west(&i) && WEST_EMULATORS.contains(&k) => {
            runner("nros_runner_west", "west")
        }
        // A package name holds no `-`, so `qemu-user` is `nros_runner_qemu_user`
        // (RFC-0118 D4b).
        (false, Some(k)) => runner(&format!("nros_runner_{}", k.replace('-', "_")), k),
        (false, None) => unreachable!("a target was set above"),
    });
    prov.set("runner", rung);
    let mut plan = plan_shell(Verb::Run, &i, r, target);
    if let Some(c) = &i.tables.run_command {
        plan.args.insert("command".into(), c.clone());
        prov.set("args.command", IMAGE);
    }

    // ---- args: the Renode twin's wiring (phase-524 W4b) ----------------------
    if plan.runner.name == "renode"
        && let Some(r) = d.run.as_ref().and_then(|r| r.renode.as_ref())
    {
        plan.args.insert("link".into(), r.link.clone());
        prov.set("args.link", BOARD);
        if let Some(c) = &r.console {
            plan.args.insert("console".into(), c.clone());
            prov.set("args.console", BOARD);
        }
        if let Some(o) = &r.platform_overrides {
            plan.args.insert("platform_overrides".into(), o.clone());
            prov.set("args.platform_overrides", BOARD);
        }
        if let Some(m) = r.mips {
            plan.args.insert("mips".into(), m.to_string());
            prov.set("args.mips", BOARD);
        }
    }

    // ---- args: the QEMU line's facts ----------------------------------------
    if plan.runner.name == "qemu" {
        let run = d.run.as_ref();
        if let Some(q) = run.and_then(|r| r.qemu.as_ref()) {
            // The board's facts, mapped by the one function the test harness
            // reads them with too (phase-544 W1).
            let facts = run.and_then(|r| r.qemu_plan_args()).unwrap_or_default();
            for (k, v) in facts {
                prov.set(&format!("args.{k}"), BOARD);
                plan.args.insert(k, v);
            }
            // GitHub #7144 -- the image's icount, then the run's, over the
            // board's; and always STATED, `off` included, so a reader of the
            // plan can tell "no icount" from "nobody said".
            use nros_orchestration_ir::target_exec::Icount;
            let (mode, rung) = match (i.invocation.icount, i.tables.icount) {
                (Some(m), _) => (Some(m), INVOCATION),
                (None, Some(m)) => (Some(m), IMAGE),
                (None, None) => (None, BOARD),
            };
            match mode {
                Some(m) => {
                    plan.args.insert("icount".into(), m.plan_arg());
                    prov.set("args.icount", rung);
                }
                None if !plan.args.contains_key("icount") => {
                    plan.args.insert("icount".into(), Icount::Off.plan_arg());
                    prov.set("args.icount", BOARD);
                }
                None => {}
            }
            if let Some(model) = &q.nic_model {
                // The image's network, when it states one, says how the NIC
                // attaches (`[image.<id>.run] nic`) and with which MAC; the
                // board says only the model.
                let (nic, rung) = match i.tables.net.as_deref() {
                    Some(text) => (
                        image_nic(text, model).map_err(|e| {
                            ResolveError::Unresolved(format!("image `{}`: {e}", i.image))
                        })?,
                        IMAGE,
                    ),
                    None => (nros_board_facts::image_net::slirp_nic(model), BOARD),
                };
                // GitHub #7116 -- a user-mode network has no multicast and
                // no route in from the host, so a DDS guest is reachable only
                // on ports forwarded to it: the ones its RMW file fixes.
                let nic = match user_forwards(&nic, &i.tables.guest_udp_ports) {
                    Some(n) => {
                        prov.set("args.nic.hostfwd", IMAGE);
                        n
                    }
                    None => nic,
                };
                plan.args.insert("nic".into(), nic);
                prov.set("args.nic", rung);
            }
        } else if let Some((board, mac)) = ladder_board(d) {
            plan.args.insert("board".into(), board.word().into());
            prov.set("args.board", METHOD);
            // The image's network, when it states one, names the MAC its
            // firmware answers to; the ladder's default is peer 0's.
            let stated = match i.tables.net.as_deref() {
                Some(text) => nros_board_facts::image_net::primary(text)
                    .map_err(|e| ResolveError::Unresolved(format!("image `{}`: {e}", i.image)))?
                    .map(|n| nros_board_facts::image_net::format_mac(n.mac)),
                None => None,
            };
            if let Some(mac) = stated {
                plan.args.insert("mac".into(), mac);
                prov.set("args.mac", IMAGE);
            } else if let Some(mac) = mac {
                plan.args.insert("mac".into(), mac);
                prov.set("args.mac", METHOD);
            }
        }
    }

    finish(&mut plan, &mut prov, &i, None)?;
    plan.provenance = prov.0;
    Ok(plan)
}

/// `nic` with a `hostfwd` clause for each of `ports`, when `nic` is a
/// user-mode network and there are ports; else `None`. The guest is the one
/// the network names (`guest=`), else user mode's default address.
// GitHub #7116.
fn user_forwards(nic: &str, ports: &[u32]) -> Option<String> {
    if ports.is_empty() || !(nic == "user" || nic.starts_with("user,")) {
        return None;
    }
    let guest = nic
        .split(',')
        .find_map(|o| o.strip_prefix("guest="))
        .unwrap_or(nros_orchestration_ir::target_exec::QEMU_USER_GUEST);
    Some(format!(
        "{nic},{}",
        nros_orchestration_ir::target_exec::udp_host_forwards(ports, guest)
    ))
}

/// QEMU's `-nic` value for the primary interface of an image's resolved
/// network (`text`), on a NIC of `model`.
fn image_nic(text: &str, model: &str) -> Result<String, String> {
    use nros_board_facts::image_net;
    let primary = image_net::primary(text)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "its network resolved no interface".to_string())?;
    image_net::qemu_nic(&primary, model)
}

fn resolve_flash(i: Inputs<'_>) -> Result<RunPlan, ResolveError> {
    let d = i.descriptor;
    let mut prov = Prov::default();
    let board_t = d.flash.as_ref();
    let image_t = i.tables.flash.as_ref();
    // Key by key: what the image states wins, the rest is the board's.
    let who = |img: bool| if img { IMAGE } else { BOARD };
    let merged = over(image_t, board_t, FlashTable::over);
    let img_how = image_t.is_some_and(|t| t.method.is_some() || t.command.is_some());
    let (method, command) = match &merged {
        Some(f) if f.method.is_some() || f.command.is_some() => {
            (f.method.clone(), f.command.clone())
        }
        // Zephyr's own board definition names the flash runner
        // (`runners.yaml`), so a Zephyr board flashes through west unless it
        // says otherwise.
        _ if d.platform == PlatformKind::Zephyr => (Some("west".to_string()), None),
        _ if d.run.is_some() => {
            return Err(ResolveError::WrongVerb(format!(
                "board `{}` states no `[board.flash]`; it runs under {}: use `nros run`",
                i.board,
                d.run
                    .as_ref()
                    .and_then(|r| r.emulator.clone())
                    .map_or_else(|| "the host".to_string(), |e| format!("`{e}`")),
            )));
        }
        _ => {
            return Err(ResolveError::Unresolved(format!(
                "board `{}` states no `[board.flash]` (a flasher `method` or a `command`), and \
                 its image no `[image.<id>.flash]`",
                i.board
            )));
        }
    };
    let how_rung = if merged
        .as_ref()
        .is_some_and(|f| f.method.is_some() || f.command.is_some())
    {
        who(img_how)
    } else {
        METHOD
    };
    let (r, flasher) = match (&method, &command) {
        (_, Some(_)) => (
            runner("nros_runner_command", "command"),
            "command".to_string(),
        ),
        (Some(m), None) => (method_runner(m), m.clone()),
        (None, None) => unreachable!("one is set above"),
    };
    let mut plan = plan_shell(
        Verb::Flash,
        &i,
        r,
        Target {
            flasher: Some(flasher),
            ..Target::default()
        },
    );
    prov.set("target.flasher", how_rung);
    prov.set("runner", how_rung);
    if let Some(c) = &command {
        plan.args.insert("command".into(), c.as_str().to_string());
        prov.set("args.command", how_rung);
    }
    if let Some(f) = &merged {
        if let Some(chip) = &f.chip {
            plan.args.insert("chip".into(), chip.clone());
            prov.set("args.chip", who(image_t.is_some_and(|t| t.chip.is_some())));
        }
        // Issue 3052 -- the method's own runner (`west flash --runner`), the
        // image's over the board's; `--runner` replaces it in `finish`.
        if let Some(r) = &f.runner {
            plan.args.insert("runner".into(), r.clone());
            prov.set(
                "args.runner",
                who(image_t.is_some_and(|t| t.runner.is_some())),
            );
        }
        let steps_from_image = image_t.is_some_and(|t| !t.prepare.is_empty());
        for s in &f.prepare {
            // The table's step and the plan's step have one JSON form
            // (RFC-0118 D7), held equal in both directions by
            // `tests/prepare_step_wire_agreement.rs`, so the step crosses
            // unchanged: `run` and the `say` + `wait_for` pair included.
            let step: PlanStep = serde_json::to_value(s)
                .and_then(serde_json::from_value)
                .map_err(|e| {
                    ResolveError::Unresolved(format!(
                        "a `prepare` step does not carry onto the plan: {e}"
                    ))
                })?;
            plan.prepare.push(step);
        }
        if !f.prepare.is_empty() {
            prov.set("prepare", who(steps_from_image));
        }
    }
    finish(&mut plan, &mut prov, &i, Some(PlanConsoleKind::Serial))?;
    plan.provenance = prov.0;
    Ok(plan)
}

/// The fields every verb fills the same way: console, link, artifacts,
/// invocation args. `console_default` is the method's console kind when the
/// ladder states none (`None`: stdio, the process's or the emulator's).
fn finish(
    plan: &mut RunPlan,
    prov: &mut Prov,
    i: &Inputs<'_>,
    console_default: Option<PlanConsoleKind>,
) -> Result<(), ResolveError> {
    // ---- console: invocation > image > bench > board > method ---------------
    let board_c = i.descriptor.console.as_ref();
    let image_c = i.tables.console.as_ref();
    let merged = over(image_c, board_c, ConsoleTable::over).unwrap_or_default();
    let rung = |img: Option<bool>, brd: bool| match (img, brd) {
        (Some(true), _) => IMAGE,
        (_, true) => BOARD,
        _ => METHOD,
    };
    plan.console.kind = match merged.kind {
        Some(k) => {
            prov.set(
                "console.kind",
                rung(
                    image_c.map(|c| c.kind.is_some()),
                    board_c.is_some_and(|c| c.kind.is_some()),
                ),
            );
            match k {
                ConsoleKind::Stdio => PlanConsoleKind::Stdio,
                ConsoleKind::Serial => PlanConsoleKind::Serial,
                ConsoleKind::Rtt => PlanConsoleKind::Rtt,
                ConsoleKind::Semihosting => PlanConsoleKind::Semihosting,
            }
        }
        None => {
            prov.set("console.kind", METHOD);
            console_default.unwrap_or(PlanConsoleKind::Stdio)
        }
    };
    if let Some(b) = merged.baud {
        plan.console.baud = Some(b);
        prov.set(
            "console.baud",
            rung(
                image_c.map(|c| c.baud.is_some()),
                board_c.is_some_and(|c| c.baud.is_some()),
            ),
        );
    }
    if let Some(c) = &merged.command {
        plan.console.command = Some(c.as_str().to_string());
        prov.set(
            "console.command",
            rung(
                image_c.map(|c| c.command.is_some()),
                board_c.is_some_and(|c| c.command.is_some()),
            ),
        );
    }
    if let Some(p) = &i.invocation.port {
        plan.console.port = Some(p.clone());
        prov.set("console.port", INVOCATION);
    } else if let Some(p) = i
        .bench
        .port
        .as_ref()
        .filter(|_| plan.target.flasher.is_some())
    {
        plan.console.port = Some(p.clone());
        prov.set("console.port", BENCH);
    }
    if let Some(u) = merged.usb {
        plan.args.insert("usb".into(), u.to_string());
        prov.set(
            "args.usb",
            rung(
                image_c.map(|c| c.usb.is_some()),
                board_c.is_some_and(|c| c.usb.is_some()),
            ),
        );
    }
    let bench_probe = i
        .bench
        .probe
        .as_ref()
        .filter(|_| plan.target.flasher.is_some());
    if let Some(p) = i.invocation.probe.as_ref().or(bench_probe) {
        plan.args.insert("probe".into(), p.clone());
        prov.set(
            "args.probe",
            if i.invocation.probe.is_some() {
                INVOCATION
            } else {
                BENCH
            },
        );
    }
    if let Some(r) = &i.invocation.runner {
        plan.args.insert("runner".into(), r.clone());
        prov.set("args.runner", INVOCATION);
    }
    if !plan.passthrough.is_empty() {
        prov.set("passthrough", INVOCATION);
    }

    // ---- link: the image's locator (RFC-0109 D6), else the board's default ---
    //
    // A host PROCESS takes none from the board: `run_exec::decorate` gives it
    // the zenoh default at run time, honouring `$NROS_LOCATOR` the way the
    // host image itself does. A west-built host target (Zephyr native_sim)
    // is not that: its locator was baked from the merged Kconfig and nothing
    // reads the environment at run time, so it takes the rung the build's
    // `.config` answered, like an emulated Zephyr board (issue 2367).
    let baked = matches!(i.output, Some(BuildOutput::West { .. }));
    let (locator, rung) = match (&i.tables.locator, &i.tables.board_locator) {
        (Some(l), _) => (Some(l), IMAGE),
        (None, Some(l)) if !plan.target.host || baked => (Some(l), BOARD),
        _ => (None, IMAGE),
    };
    if let Some(loc) = locator {
        let kind = match loc.split(['/', ':']).next() {
            Some("tcp") => Some(LinkKind::Tcp),
            Some("udp") => Some(LinkKind::Udp),
            Some("serial") => Some(LinkKind::Serial),
            _ => None,
        };
        if let Some(kind) = kind {
            plan.link = Some(Link {
                kind,
                locator: loc.clone(),
                rmw: None,
                host_peer: None,
            });
            match (rung, &i.tables.board_locator_from) {
                (BOARD, Some(from)) => prov.set("link", &format!("{BOARD} ({from})")),
                _ => prov.set("link", rung),
            }
        }
    }

    // ---- artifacts: the planner's values, never a second derivation ---------
    match i.output {
        Some(
            o @ BuildOutput::West {
                build_dir: Some(_), ..
            },
        ) => {
            // #6000 -- a sysbuild build of several programs: the chosen
            // program's image dir, so every west verb (run, flash, monitor)
            // acts on that ONE image, never on every image of the build.
            let dir = o
                .west_image_dir(i.exec)
                .map_err(|e| ResolveError::Unresolved(format!("image `{}`: {e}", i.image)))?
                .unwrap_or_default();
            let dir = &dir;
            plan.build_dir = Some(dir.clone());
            // Issue 2353 -- the Zephyr the build used, for the west runner.
            if let Some(base) = west_build_zephyr_base(dir) {
                plan.args
                    .insert("zephyr_base".into(), base.display().to_string());
                prov.set("args.zephyr_base", BUILD);
            }
        }
        Some(BuildOutput::CMake { build_dir, .. }) => {
            plan.build_dir = Some(build_dir.clone());
        }
        _ => {}
    }
    // Issue 2795 -- where the build's stack-floor walk wrote its reports, by
    // the road's own rule, so a reader (the drift lane) never globs for one.
    if let Some(dir) = i.output.and_then(BuildOutput::stack_floor_dir) {
        plan.artifacts.insert("stack_floor".into(), dir);
    }
    // A named owned entry's program is read back from CMake; when it cannot
    // be, say why rather than run a plan with no `elf`.
    if let Some(o) = i.output
        && let Some(elf) = build_elf(o, plan.target.host, i.exec)
            .map_err(|e| ResolveError::Unresolved(format!("image `{}`: {e}", i.image)))?
    {
        plan.artifacts.insert("elf".into(), elf);
    }
    plan.validate()
        .map_err(|e| ResolveError::Unresolved(e.to_string()))
}

// ── `nros run` ──────────────────────────────────────────────────────────

/// `nros run` — launch a host process or an emulator. `--dry-run` prints the
/// plan; otherwise [`crate::cmd::run_exec`] executes it.
// RFC-0118 D2; resolving is phase-528 W1, executing is W4.
#[derive(clap::Args, Debug, Clone)]
pub struct Args {
    /// The image to run (`<image>` or `<bringup>:<image>`), as `nros build`
    /// names it. Omitted: the workspace's one image.
    #[arg(add = clap_complete::ArgValueCandidates::new(crate::cmd::complete::images))]
    pub image: Option<String>,
    /// Workspace root (auto-detected from cwd if omitted).
    #[arg(long)]
    pub workspace: Option<PathBuf>,
    /// nano-ros checkout (auto-detected if omitted).
    #[arg(long)]
    pub nano_ros_path: Option<PathBuf>,
    /// Print the resolved plan and run nothing.
    #[arg(long)]
    pub dry_run: bool,
    /// Add the ladder rung that supplied each field.
    #[arg(long)]
    pub why: bool,
    /// Also print the build's detail: the notes a correct build keeps quiet
    /// (as `nros build -v`).
    #[arg(short, long)]
    pub verbose: bool,
    /// The console device.
    // RFC-0118 D5 rung 1.
    #[arg(long)]
    pub port: Option<String>,
    /// Print the plan as the JSON a runner is handed (`--plan`), not TOML.
    #[arg(long)]
    pub json: bool,
    /// The program to run, when the image's entry builds several, as in
    /// `ros2 run <pkg> <exe>`. Omitted: the one the bringup's launch file
    /// names for the entry package, or the entry's only program.
    #[arg(long = "exec", value_name = "NAME")]
    pub program: Option<String>,
    /// The Zephyr workspace the implicit `nros build` of a stale image uses,
    /// as `nros build --zephyr-workspace` takes it (and resolves it: the flag,
    /// then `$NROS_ZEPHYR_WORKSPACE`, then the project's and the store's).
    // Issue 2863.
    #[arg(long, value_name = "DIR")]
    pub zephyr_workspace: Option<PathBuf>,
    /// QEMU's instruction counting for this run: `auto`, `off`, or a fixed
    /// shift from 0 to 10 (a guest instruction is 2^shift ns, whatever the
    /// host's load). Over the image's `[image.<id>.run] icount` and the
    /// board's default. Ignored for a target that is not QEMU.
    // GitHub #7144.
    #[arg(long, value_name = "auto|off|SHIFT")]
    pub icount: Option<nros_orchestration_ir::target_exec::Icount>,
    /// Arguments for the target, after `--`.
    #[arg(last = true)]
    pub passthrough: Vec<String>,
    #[command(flatten)]
    pub exec: crate::cmd::run_exec::ExecArgs,
}

/// `nros run`.
///
/// # Errors
///
/// Planning the build failed. A plan that cannot resolve exits 3 (RFC-0118
/// D2); otherwise the process exits with the code the execution gives.
pub fn run(args: Args) -> eyre::Result<()> {
    crate::build_notes::enter_driver(args.verbose);
    if let Some(file) = &args.exec.plan {
        return crate::cmd::run_exec::run_plan_file(&args, file);
    }
    let Planned { plan, root } = match prepare(&args)? {
        Ok(p) => p,
        Err(u) => {
            eprintln!("nros run: {}", u.message);
            let _ = std::io::Write::flush(&mut std::io::stdout());
            std::process::exit(i32::from(u.code));
        }
    };
    if args.dry_run {
        print!("{}", render_plan_text(&plan, args.why, args.json));
        // `--why` also names the package that answers the runner name, and
        // what it overrides (RFC-0119 D4): the plan names the runner, the
        // provider search path decides who it is.
        if args.why && !args.json {
            let ws = args
                .workspace
                .clone()
                .or_else(|| std::env::current_dir().ok())
                .unwrap_or_default();
            let located = crate::cmd::run_exec::locate_runner(
                &ws,
                root.as_deref(),
                &plan.runner.name,
                &args.exec.allow_overriding,
                &args.exec.sources.base_paths,
            );
            print!(
                "{}",
                crate::cmd::run_exec::why_runner(&located, &plan.runner.name)
            );
            print!(
                "{}",
                crate::cmd::run_exec::why_source_roots(&ws, &args.exec.sources.base_paths)
            );
        }
        return Ok(());
    }
    crate::cmd::run_exec::execute_built(&args, &plan)
}

// RFC-0118 D2's codes.
/// Why `nros run`'s plan could not be made: the verb's exit code (3 for a
/// plan that does not resolve, 2 for a build that failed) and the message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unresolved {
    /// The verb's exit code.
    pub code: u8,
    /// What to say, without the `nros run:` prefix.
    pub message: String,
}

impl Unresolved {
    fn plan(message: impl Into<String>) -> Self {
        Self {
            code: nros_extension::exit::PLAN_UNRESOLVED,
            message: message.into(),
        }
    }
}

/// `nros run`'s plan, made and ready to execute.
#[derive(Debug, Clone)]
pub struct Planned {
    /// The plan.
    pub plan: RunPlan,
    /// The nano-ros checkout it was resolved against.
    pub root: Option<PathBuf>,
}

/// Everything `nros run` does before executing: configure, name and select
/// the target, build it (not under `--dry-run`), and resolve its plan. A
/// failure is returned, never an exit, so a caller running several images
/// (`nros test`) can report it and go on.
///
/// # Errors
///
/// The outer error is a configure that failed; the inner one is a plan that
/// does not resolve or a build that failed, with the verb's exit code.
pub fn prepare(args: &Args) -> eyre::Result<Result<Planned, Unresolved>> {
    // RFC-0120 D3 -- configure implicitly first, as `nros build` does; never
    // from inside planning, which configure itself runs under its lock. The
    // configure takes the RUN's `--dry-run` (R43: a dry run writes nothing),
    // never the planning arguments' own, which are always dry: a fresh
    // project's `nros run` configures, then plans.
    //
    // The target word is named FIRST (RFC-0121 D5), so a node name reaches
    // configure as the image it names.
    // The rung is the one that named the USER's word; planning re-reads the
    // rewritten `<bringup>:<image>`, which is rung 1 by construction.
    let (named, rung) = match name_target(&Selection::from(args)) {
        Ok(n) => n,
        Err(e) => return Ok(Err(Unresolved::plan(e))),
    };
    let mut bargs = selection_build_args(&named).map_err(|e| eyre::eyre!(e))?;
    bargs.dry_run = args.dry_run;
    // Issue 2350 -- a dry run that would have configured plans past a model
    // that configure would re-resolve, and says so.
    let (_, stale) = crate::cmd::build::configure_implicitly(&bargs, "run")?;
    let one = match select_target_with(&named, "run", stale) {
        Ok(one) => one,
        Err(e) => return Ok(Err(Unresolved::plan(e))),
    };
    if args.why && !args.dry_run {
        eprintln!("nros run: target `{}`: {}", one.qualified, rung.describe());
    }
    // Issue 2260 — an edition mismatch with the sourced ROS 2 is silent at
    // runtime, so say it before the run, where it can still be fixed.
    let edition = one
        .run_tables
        .ros_edition
        .as_deref()
        .unwrap_or(rosidl_codegen::DEFAULT_ROS_EDITION);
    if let Some(note) = edition_mismatch_note(edition, std::env::var("ROS_DISTRO").ok().as_deref())
    {
        eprintln!("nros run: warning: {note}");
    }
    let one = &one;
    // Build BEFORE planning: the plan reads facts only the build writes (the
    // locator the firmware dials, from the west build's `zephyr/.config`, and
    // the Zephyr tree the west runner needs). Planning first read a build dir
    // that a first `nros run` had not made yet, so the image got no link and
    // no router was started, silently. `--dry-run` builds nothing, as before.
    if !args.dry_run
        && let Err(e) = crate::cmd::run_exec::build_image(&Selection::from(args), &one.qualified)
    {
        return Ok(Err(Unresolved {
            code: nros_extension::exit::RUNNER_FAILED,
            message: e,
        }));
    }
    let descriptor = one.descriptor.as_ref().expect("select_target checked it");
    let invocation = Invocation {
        // RFC-0118 D6: `--port`, then `NROS_PORT` — both the invocation rung.
        port: args
            .port
            .clone()
            .or_else(|| std::env::var("NROS_PORT").ok().filter(|p| !p.is_empty())),
        passthrough: args.passthrough.clone(),
        icount: args.icount,
        ..Invocation::default()
    };
    // A `run` target is a host process or an emulator: this machine's bench
    // adds nothing to it (`bench_for` answers empty for `run`).
    let bench = Bench::default();
    let root = crate::orchestration::nano_ros_root::resolve(
        args.nano_ros_path.clone(),
        &std::env::current_dir().unwrap_or_default(),
    );
    let mut tables = one.run_tables.clone();
    if tables.locator.is_none() {
        let west_build = match one.output.as_ref() {
            Some(BuildOutput::West { build_dir, .. }) => build_dir.as_deref(),
            _ => None,
        };
        (tables.board_locator, tables.board_locator_from) = match board_default_locator_from(
            descriptor,
            &one.board,
            root.as_deref(),
            tables.net.as_deref(),
            west_build,
        ) {
            Ok(Some((l, from))) => (Some(l), from),
            Ok(None) => (None, None),
            Err(e) => return Ok(Err(Unresolved::plan(e))),
        };
    }
    let mut plan = match resolve(
        Verb::Run,
        Inputs {
            image: &one.qualified,
            board: &one.board,
            descriptor,
            output: one.output.as_ref(),
            tables: &tables,
            bench: &bench,
            invocation: &invocation,
            exec: args.program.as_deref().or(one.launch_exec.as_deref()),
        },
    ) {
        Ok(p) => p,
        Err(e) => return Ok(Err(Unresolved::plan(e.to_string()))),
    };
    // The emulator executable the runner is handed, through the QEMU ladder.
    // Attached before the dry-run prints, so the printed plan is the run one.
    let ctx = crate::orchestration::qemu_bin::for_sdk(root.as_deref());
    let renode = || -> Result<PathBuf, String> {
        let (_, index) = crate::cmd::setup::load_resolved_index(Path::new("nros-sdk-index.toml"))
            .map_err(|e| format!("{e:#}"))?;
        crate::cmd::locate::renode_bin(&index, &|k| std::env::var_os(k)).map(|(p, _)| p)
    };
    for note in attach_tools(
        &mut plan,
        &|exe| crate::orchestration::qemu_bin::locate(exe, &ctx),
        &renode,
    ) {
        eprintln!("nros run: {note}");
    }
    attach_ld_prefix(&mut plan, one.sysroot.as_ref());
    // Issue 2381 -- what the RMW needs on the host side is its descriptor's
    // fact, resolved here so `--dry-run --why` shows it and the plan carries it.
    let ws = args
        .workspace
        .clone()
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_default();
    let peer = crate::cmd::run_exec::declared_host_peer(&ws, one.rmw.as_deref());
    crate::cmd::run_exec::decorate(&mut plan, one.rmw.as_deref(), &peer, &args.exec);
    // `--why` names the target rung too (RFC-0121 D5).
    plan.provenance.insert("image".into(), rung.describe());
    Ok(Ok(Planned { plan, root }))
}

/// Which image a target verb acts on: the workspace, the nano-ros checkout
/// and the image as the user named them.
#[derive(Debug, Clone, Default)]
pub struct Selection {
    /// `--workspace`.
    pub workspace: Option<PathBuf>,
    /// `--nano-ros-path`.
    pub nano_ros_path: Option<PathBuf>,
    /// The positional image (`<image>` or `<bringup>:<image>`).
    pub image: Option<String>,
    /// `--base-paths`, handed to the planning and the implicit build as
    /// `nros build` takes it (phase-527 W2d).
    pub base_paths: Vec<PathBuf>,
    /// `--zephyr-workspace`, handed to `nros build` as it takes it (issue
    /// 2863): the build resolves it, this only carries it.
    pub zephyr_workspace: Option<PathBuf>,
}

impl From<&Args> for Selection {
    fn from(a: &Args) -> Self {
        Self {
            workspace: a.workspace.clone(),
            nano_ros_path: a.nano_ros_path.clone(),
            image: a.image.clone(),
            base_paths: a.exec.sources.base_paths.clone(),
            zephyr_workspace: a.zephyr_workspace.clone(),
        }
    }
}

impl Selection {
    /// The `nros build` arguments this selection stands for, after the verb:
    /// what `select_target` plans with and what the implicit build runs, so
    /// the two cannot see different workspaces.
    #[must_use]
    pub fn build_args(&self) -> Vec<String> {
        let mut v = Vec::new();
        if let Some(w) = &self.workspace {
            v.extend(["--workspace".into(), w.display().to_string()]);
        }
        if let Some(n) = &self.nano_ros_path {
            v.extend(["--nano-ros-path".into(), n.display().to_string()]);
        }
        if let Some(z) = &self.zephyr_workspace {
            v.extend(["--zephyr-workspace".into(), z.display().to_string()]);
        }
        // One `--base-paths=<path>` per path. `--base-paths` takes several
        // values, so `--base-paths a b <image>` read the image as one more
        // path (issue 2753); the `=` form ends each value where it starts.
        for p in &self.base_paths {
            v.push(format!("--base-paths={}", p.display()));
        }
        if let Some(i) = &self.image {
            v.push(i.clone());
        }
        v
    }
}

/// The dry `nros build` arguments a selection plans with: one spelling for
/// [`select_target`] and for `nros run`'s implicit configure before it.
fn selection_build_args(sel: &Selection) -> Result<crate::cmd::build::Args, String> {
    let mut build_argv = vec!["build".to_string(), "--dry-run".to_string()];
    build_argv.extend(sel.build_args());
    <crate::cmd::build::Args as clap::Parser>::try_parse_from(build_argv).map_err(|e| e.to_string())
}

/// THE target resolution of `nros run`, `nros flash` and `nros monitor`: the
/// one image `sel` names (or the workspace's only one), with its board
/// descriptor. Every rung of "which image" lives here and nowhere else.
///
/// # Errors
///
/// No image, more than one, or one with no board descriptor: a message for
/// RFC-0118 D2's exit 3. `verb` is the user's word (`run`, `flash`) for it.
pub fn select_target(
    sel: &Selection,
    verb: &str,
) -> Result<crate::cmd::build::ResolvedBuild, String> {
    select_target_with(sel, verb, crate::model_gate::StaleModel::Refuse)
}

/// [`select_target`] with the model door's policy for a stale model (issue
/// 2350), which only a front door that ran the implicit configure can answer.
///
/// # Errors
///
/// As [`select_target`].
pub(crate) fn select_target_with(
    sel: &Selection,
    verb: &str,
    stale: crate::model_gate::StaleModel,
) -> Result<crate::cmd::build::ResolvedBuild, String> {
    select_target_why_with(sel, verb, stale).map(|(one, _)| one)
}

/// RFC-0121 D5 — the selection with its target word rewritten to the
/// `<bringup>:<image>` it names, and the rung that named it. Everything that
/// builds or configures for a target verb uses the rewritten selection, so a
/// node name never reaches `nros build` or `nros configure` as an image.
///
/// A directory that is not a workspace of bringups (a single-package leaf, or
/// nothing to discover) is left to [`select_target`]'s planning to answer.
///
/// # Errors
///
/// The word names no image alone: the message lists the spellings that would.
pub fn name_target(
    sel: &Selection,
) -> Result<(Selection, crate::builder::plan::TargetRung), String> {
    use crate::builder::plan::TargetRung;
    let as_given = |sel: &Selection| {
        let rung = match &sel.image {
            None => TargetRung::Sole,
            Some(_) => TargetRung::Qualified,
        };
        (sel.clone(), rung)
    };
    let Some(root) = sel
        .workspace
        .clone()
        .or_else(|| std::env::current_dir().ok())
    else {
        return Ok(as_given(sel));
    };
    let root = std::fs::canonicalize(&root).unwrap_or(root);
    if nros_orchestration_ir::leaf_system::is_package_dir(&root) {
        return Ok(as_given(sel));
    }
    let Ok(named) = crate::cmd::build::name_workspace_target(&root, sel.image.as_deref()) else {
        return Ok(as_given(sel));
    };
    let (image, rung) = named?;
    let mut out = sel.clone();
    if image.is_some() {
        out.image = image;
    }
    Ok((out, rung))
}

/// [`select_target`], also answering the rung that named the image (`--why`).
///
/// # Errors
///
/// As [`select_target`].
pub fn select_target_why(
    sel: &Selection,
    verb: &str,
) -> Result<
    (
        crate::cmd::build::ResolvedBuild,
        crate::builder::plan::TargetRung,
    ),
    String,
> {
    select_target_why_with(sel, verb, crate::model_gate::StaleModel::Refuse)
}

fn select_target_why_with(
    sel: &Selection,
    verb: &str,
    stale: crate::model_gate::StaleModel,
) -> Result<
    (
        crate::cmd::build::ResolvedBuild,
        crate::builder::plan::TargetRung,
    ),
    String,
> {
    let (sel, rung) = name_target(sel)?;
    let sel = &sel;
    let bargs = selection_build_args(sel)?;
    let mut plans =
        crate::cmd::build::plan_builds_with(&bargs, stale).map_err(|e| format!("{e:#}"))?;
    let one = match plans.len() {
        1 => plans.remove(0),
        0 => return Err(format!("no image to {verb}: the workspace declares none")),
        _ => {
            return Err(format!(
                "`nros {verb}` acts on one image; name it — one of: {}",
                plans
                    .iter()
                    .map(|p| p.qualified.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    };
    if one.descriptor.is_none() {
        return Err(format!(
            "`{}` resolved to no board descriptor, so there is nothing to {verb}",
            one.qualified
        ));
    }
    Ok((one, rung))
}

/// The plan as `nros run --dry-run` prints it: TOML for a person (RFC-0118
/// D3's form), JSON for a runner; provenance only with `--why`.
#[must_use]
pub fn render_plan_text(plan: &RunPlan, why: bool, json: bool) -> String {
    let mut p = plan.clone();
    if !why {
        p.provenance.clear();
    }
    if json {
        return p.to_json() + "\n";
    }
    // Serialised from the struct, so the fields keep the contract's order;
    // empty tables and lists are dropped from the human form.
    let text = toml::to_string(&p).expect("a RunPlan is TOML-shaped");
    let mut doc: toml_edit::DocumentMut = text.parse().expect("toml reads its own output");
    let empty: Vec<String> = doc
        .iter()
        .filter(|(_, v)| match v {
            toml_edit::Item::Table(t) => t.is_empty(),
            toml_edit::Item::Value(toml_edit::Value::Array(a)) => a.is_empty(),
            toml_edit::Item::Value(toml_edit::Value::InlineTable(t)) => t.is_empty(),
            _ => false,
        })
        .map(|(k, _)| k.to_string())
        .collect();
    for k in empty {
        doc.remove(&k);
    }
    doc.to_string()
}

/// The QEMU line of a `qemu`-runner plan up to the kernel, through the ONE
/// renderer the qemu runner executes ([`nros_qemu_ladder::plan_line`]).
///
/// # Errors
///
/// The plan's args name no line.
pub fn qemu_line(plan: &RunPlan) -> Result<nros_qemu_ladder::PlanLine, String> {
    nros_qemu_ladder::plan_line(&plan.args)
}

/// Put the plan's emulator executable in `plan.tools`, where its runner reads
/// it (RFC-0118 D5: a tool is resolved by nros, never from the runner's
/// `PATH`). For a `qemu` plan that is `qemu-system-<arch>` through the ONE
/// QEMU ladder (`qemu`, [`crate::orchestration::qemu_bin`]): a rung's answer
/// is used as is, and a target the store does not build
/// ([`QemuBin::Host`](nros_qemu_ladder::QemuBin::Host)) is the host's own,
/// looked up on `PATH` HERE, by the ladder's policy, so the plan still names
/// an absolute path. For a `renode` plan it is `renode`, through `renode`
/// ([`crate::cmd::locate::renode_bin`], the answer `nros locate tool renode`
/// prints). Returns the notes for what could not be resolved; the plan is
/// then left without the tool and the runner refuses, naming it.
pub fn attach_tools(
    plan: &mut RunPlan,
    qemu: &dyn Fn(&str) -> nros_qemu_ladder::QemuBin,
    renode: &dyn Fn() -> Result<PathBuf, String>,
) -> Vec<String> {
    use nros_qemu_ladder::QemuBin;
    let mut notes = Vec::new();
    if plan.runner.name == "renode" {
        match renode() {
            Ok(path) => {
                plan.tools.insert("renode".into(), path);
                plan.provenance
                    .insert("tools.renode".into(), METHOD.to_string());
            }
            Err(why) => notes.push(why),
        }
        return notes;
    }
    if plan.runner.name == "qemu-user" {
        if let Some(note) = attach_qemu_user(plan, qemu, std::env::var_os("PATH").as_deref()) {
            notes.push(note);
        }
        return notes;
    }
    if plan.runner.name != "qemu" {
        return notes;
    }
    let Ok(line) = qemu_line(plan) else {
        return notes;
    };
    let found = match qemu(&line.exe) {
        QemuBin::Found { path, .. } => Some(path),
        QemuBin::Host { why } => {
            let on_path = std::env::var_os("PATH").and_then(|p| {
                std::env::split_paths(&p)
                    .map(|d| d.join(&line.exe))
                    .find(|c| c.is_file())
            });
            if on_path.is_none() {
                notes.push(why);
            }
            on_path
        }
        QemuBin::Missing { why } | QemuBin::RefusedPrefix { why, .. } => {
            notes.push(why);
            None
        }
    };
    if let Some(path) = found {
        plan.tools.insert(line.exe.clone(), path);
        plan.provenance
            .insert(format!("tools.{}", line.exe), METHOD.to_string());
    }
    notes
}

/// Where a `{tool:<name>}` of a command template is looked up when it names a
/// script nano-ros ships rather than an emulator: `scripts/runners/<name>`
/// under the nano-ros checkout or installed SDK.
pub const SCRIPT_TOOLS_DIR: &str = "scripts/runners";

/// Put the scripts a `command` plan's template names as `{tool:<name>}` in
/// `plan.tools`, from [`SCRIPT_TOOLS_DIR`] under `root` (the nano-ros
/// checkout or SDK). A name already resolved (an emulator, by
/// [`attach_tools`]) is left alone. Returns a note for each name that is not
/// there; the plan is then left without it and expanding the template
/// refuses, naming it.
/// GitHub #5490.
pub fn attach_script_tools(plan: &mut RunPlan, root: Option<&Path>) -> Vec<String> {
    let Some(template) = plan.args.get("command").cloned() else {
        return Vec::new();
    };
    let mut notes = Vec::new();
    let mut rest = template.as_str();
    while let Some(at) = rest.find("{tool:") {
        let after = &rest[at + "{tool:".len()..];
        let Some(end) = after.find('}') else { break };
        let name = &after[..end];
        rest = &after[end..];
        if name.is_empty() || plan.tools.contains_key(name) {
            continue;
        }
        let found = root
            .map(|r| r.join(SCRIPT_TOOLS_DIR).join(name))
            .filter(|p| p.is_file());
        match found {
            Some(path) => {
                plan.tools.insert(name.to_string(), path);
                plan.provenance
                    .insert(format!("tools.{name}"), METHOD.to_string());
            }
            None => notes.push(format!(
                "the command's `{{tool:{name}}}` is not under {SCRIPT_TOOLS_DIR}/ of {}",
                root.map_or_else(
                    || "the nano-ros checkout (none found)".to_string(),
                    |r| r.display().to_string()
                )
            )),
        }
    }
    notes
}

/// RFC-0144 D4 -- a dynamic image under QEMU's user mode needs the device's
/// loader and libraries, which are under its sysroot: the plan carries the
/// sysroot the build located as `args["ld_prefix"]`, with the rung that
/// answered in `provenance`, and the runner hands it to qemu as `-L`. A static
/// image, or any other runner, gets nothing.
pub fn attach_ld_prefix(plan: &mut RunPlan, sysroot: Option<&crate::cmd::link_check::Sysroot>) {
    let Some(s) = sysroot.filter(|_| plan.runner.name == "qemu-user") else {
        return;
    };
    plan.args
        .insert("ld_prefix".into(), s.path.display().to_string());
    plan.provenance
        .insert("args.ld_prefix".into(), s.rung.to_string());
}

// Issue 2852's follow-up -- the host's own qemu-user was the only source, and
// an LTS distro's (Ubuntu 22.04: 6.2) is below what the runner accepts, so a
// fresh host could not run the musl board at all.
/// The QEMU user-mode program a `qemu-user:<arch>` plan runs under (RFC-0118
/// D4b), named in `tools` as `qemu-user`: `qemu-<arch>` through the ONE QEMU
/// ladder (`qemu`: `QEMU_USER_<ARCH>`, the project prefix, the store, whose
/// QEMU carries user mode on the hosts the index builds it for), else the
/// host's own from `path` (`qemu-<arch>`, the distro's `qemu-user`, or
/// `qemu-<arch>-static`), resolved here so the plan names it absolutely.
/// Returns why none was found; the plan then carries none, and the runner
/// refuses.
fn attach_qemu_user(
    plan: &mut RunPlan,
    qemu: &dyn Fn(&str) -> nros_qemu_ladder::QemuBin,
    path: Option<&std::ffi::OsStr>,
) -> Option<String> {
    let arch = plan
        .target
        .emulator
        .as_deref()
        .and_then(|e| e.split_once(':'))
        .map(|(_, a)| a.to_string())?;
    let names = qemu_user_programs(&arch);
    if let nros_qemu_ladder::QemuBin::Found { path: p, rung } = qemu(&names[0]) {
        plan.tools.insert("qemu-user".into(), p);
        plan.provenance
            .insert("tools.qemu-user".into(), format!("{METHOD} ({rung})"));
        return None;
    }
    // An empty entry (or an unset PATH) searches nothing, never the cwd.
    let found = names.iter().find_map(|n| {
        path.into_iter()
            .flat_map(std::env::split_paths)
            .filter(|d| d.is_absolute())
            .map(|d| d.join(n))
            .find(|c| c.is_file())
    });
    match found {
        Some(p) => {
            plan.tools.insert("qemu-user".into(), p);
            plan.provenance
                .insert("tools.qemu-user".into(), METHOD.to_string());
            None
        }
        None => Some(format!(
            "QEMU user mode for `{arch}` is not installed: no ${}, none in the nros store, and \
             none of {} on PATH. Provision it with `nros setup --tool qemu` (the store's QEMU \
             carries it on x86_64 Linux), or install the distro's `qemu-user-static` package.",
            nros_qemu_ladder::env_var(&names[0]),
            names.join(", ")
        )),
    }
}

/// The program names QEMU user mode for `arch` goes by, in preference order.
#[must_use]
pub fn qemu_user_programs(arch: &str) -> [String; 2] {
    [format!("qemu-{arch}"), format!("qemu-{arch}-static")]
}

/// The program an image's build produces, from the build's own output: the
/// planner's values, never a second derivation. `host` is the board's `[board.run]
/// host`: a host image on a west build is native_sim's `zephyr.exe`. `nros run`
/// hands it to the runner as `elf`, and `nros image check` reads it. `exec`
/// picks the program when a named owned entry builds several (phase-583 W2).
///
/// # Errors
///
/// A CMake build's named owned entry whose program CMake cannot name, or an
/// `exec` naming none of its programs.
pub fn build_elf(
    output: &BuildOutput,
    host: bool,
    exec: Option<&str>,
) -> Result<Option<PathBuf>, String> {
    match output {
        BuildOutput::West {
            build_dir: Some(_), ..
        } => {
            let Some(dir) = output.west_image_dir(exec)? else {
                return Ok(None);
            };
            let z = dir.join("zephyr");
            Ok(Some(if host {
                z.join("zephyr.exe")
            } else {
                z.join("zephyr.elf")
            }))
        }
        BuildOutput::CMake { .. } => output.resolve_artifact_for(exec),
        // GitHub #7649 -- an archive a host process links is no program:
        // there is nothing to run or to read as one.
        BuildOutput::CargoStaticlib { .. } => Ok(None),
        o => Ok(o.artifact()),
    }
}

/// The `elf` artifact of a plan, when it has one.
#[must_use]
pub fn elf(plan: &RunPlan) -> Option<&Path> {
    plan.artifacts.get("elf").map(PathBuf::as_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orchestration::board_descriptor::BoardCatalog;
    use nros_orchestration_ir::target_exec::{CommandTemplate, PrepareStep};

    /// Issue 2260 — a humble image under a sourced jazzy names both editions
    /// and the fix; agreement, nothing sourced, or a distro nano-ros does not
    /// generate for say nothing.
    // RFC-0144 D4.
    #[test]
    fn a_dynamic_images_sysroot_is_the_qemu_user_loader_prefix() {
        let s = crate::cmd::link_check::Sysroot {
            path: PathBuf::from("/vendor/sysroot"),
            rung: "project",
        };
        let mut p = RunPlan::from_json(
            r#"{"image":"i","verb":"run","runner":{"package":"nros_runner_qemu_user","name":"qemu-user"},
            "target":{"emulator":"qemu-user:aarch64"},"console":{"kind":"stdio"}}"#,
        )
        .unwrap();
        attach_ld_prefix(&mut p, None);
        assert!(!p.args.contains_key("ld_prefix"));
        attach_ld_prefix(&mut p, Some(&s));
        assert_eq!(p.args["ld_prefix"], "/vendor/sysroot");
        assert_eq!(p.provenance["args.ld_prefix"], "project");
        // Another runner never gets one.
        let mut native = RunPlan::from_json(
            r#"{"image":"i","verb":"run","runner":{"package":"nros_runner_native","name":"native"},
            "target":{"host":true},"console":{"kind":"stdio"}}"#,
        )
        .unwrap();
        attach_ld_prefix(&mut native, Some(&s));
        assert!(!native.args.contains_key("ld_prefix"));
    }

    #[test]
    fn edition_mismatch_note_speaks_only_for_a_known_disagreement() {
        let note = edition_mismatch_note("humble", Some("jazzy")).expect("mismatch");
        assert!(
            note.contains("ROS 2 humble") && note.contains("ROS 2 is jazzy"),
            "{note}"
        );
        assert!(note.contains("ros_edition = \"jazzy\""), "{note}");
        assert_eq!(edition_mismatch_note("jazzy", Some("jazzy")), None);
        assert_eq!(edition_mismatch_note("humble", None), None);
        assert_eq!(edition_mismatch_note("humble", Some("")), None);
        assert_eq!(edition_mismatch_note("humble", Some("rolling")), None);
    }

    /// Issue 2863 -- `--zephyr-workspace` reaches the implicit `nros build`
    /// and the dry plan's parse of it as `nros build` takes it; on main
    /// `nros run` refused the flag.
    #[test]
    fn a_selection_carries_the_zephyr_workspace_to_the_build() {
        let sel = Selection {
            image: Some("unit_test_bringup:fvp-aemv8r-smp".into()),
            zephyr_workspace: Some(PathBuf::from("/zws")),
            ..Default::default()
        };
        let argv = sel.build_args();
        let at = argv
            .iter()
            .position(|a| a == "--zephyr-workspace")
            .expect("the flag is carried");
        assert_eq!(argv[at + 1], "/zws");
        assert_eq!(
            argv.last().map(String::as_str),
            Some("unit_test_bringup:fvp-aemv8r-smp")
        );
        let dry = selection_build_args(&sel).expect("the dry plan parses it as `nros build`");
        assert_eq!(dry.zephyr_workspace, Some(PathBuf::from("/zws")));
        assert!(dry.dry_run);

        let run = <crate::cmd::dev::tests::Cli as clap::Parser>::try_parse_from([
            "nros",
            "run",
            "unit_test_bringup:fvp-aemv8r-smp",
            "--zephyr-workspace",
            "/zws",
        ]);
        assert!(run.is_ok(), "{:?}", run.err());
    }

    /// Issue 2863 -- the grading flags `nros run`, `nros flash --monitor`
    /// and `nros monitor` share: `--settle` needs an expectation, and a bad
    /// `--forbid-regex` is a usage error, at parse time, on every verb.
    #[test]
    fn the_shared_grading_flags_parse_alike_on_every_verb() {
        let parse =
            |argv: &[&str]| <crate::cmd::dev::tests::Cli as clap::Parser>::try_parse_from(argv);
        for verb in [&["run"][..], &["monitor"][..], &["flash", "--monitor"][..]] {
            let with = |extra: &[&str]| {
                let mut v = vec!["nros"];
                v.extend_from_slice(verb);
                v.extend_from_slice(extra);
                parse(&v)
            };
            assert!(
                with(&[
                    "--expect",
                    "ok",
                    "--forbid",
                    "FATAL",
                    "--forbid-regex",
                    "pan.c",
                    "--settle",
                    "15"
                ])
                .is_ok(),
                "{verb:?}"
            );
            assert!(
                with(&["--forbid", "FATAL"]).is_ok(),
                "{verb:?}: --forbid alone"
            );
            let e = with(&["--settle", "15"]).expect_err("--settle needs an expectation");
            assert_eq!(
                e.kind(),
                clap::error::ErrorKind::MissingRequiredArgument,
                "{verb:?}: {e}"
            );
            let e = with(&["--forbid-regex", "("]).expect_err("a bad regex is a usage error");
            assert_eq!(
                e.kind(),
                clap::error::ErrorKind::ValueValidation,
                "{verb:?}: {e}"
            );
        }
    }

    /// Issue 2753 -- a selection with base paths and an image reaches
    /// `nros build` with both: the paths as paths, the image as the image.
    /// The old spelling (`--base-paths a b <image>`) is the control: clap
    /// reads the image as one more base path.
    #[test]
    fn a_selection_with_base_paths_keeps_its_image() {
        let sel = Selection {
            workspace: None,
            nano_ros_path: None,
            image: Some("test_bringup:unit_test-freertos-posix".into()),
            base_paths: vec![
                PathBuf::from("src/test_bringup"),
                PathBuf::from("src/asi_tests"),
            ],
            zephyr_workspace: None,
        };
        let args = selection_build_args(&sel).expect("the selection parses as `nros build`");
        assert_eq!(
            args.images,
            vec!["test_bringup:unit_test-freertos-posix".to_string()]
        );
        assert_eq!(
            args.selection.sources.base_paths,
            vec![
                PathBuf::from("src/test_bringup"),
                PathBuf::from("src/asi_tests")
            ]
        );

        let old = <crate::cmd::build::Args as clap::Parser>::try_parse_from([
            "build",
            "--dry-run",
            "--base-paths",
            "src/test_bringup",
            "src/asi_tests",
            "test_bringup:unit_test-freertos-posix",
        ])
        .expect("parses");
        assert!(
            old.images.is_empty(),
            "control: the old spelling loses the image"
        );
        assert_eq!(old.selection.sources.base_paths.len(), 3);
    }

    fn repo_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .unwrap()
            .to_path_buf()
    }

    fn board(cat: &BoardCatalog, name: &str) -> BoardDescriptor {
        cat.descriptors()
            .iter()
            .find(|d| d.names.iter().any(|n| n == name))
            .unwrap_or_else(|| panic!("{name}"))
            .clone()
    }

    fn cargo_out(triple: Option<&str>) -> BuildOutput {
        BuildOutput::Cargo {
            target_dir: "/ws/target".into(),
            triple: triple.map(str::to_string),
            profile_dir: "debug".into(),
            bin: Some("app".into()),
        }
    }

    fn go(
        verb: Verb,
        d: &BoardDescriptor,
        out: &BuildOutput,
        tables: &ImageTables,
        inv: &Invocation,
    ) -> Result<RunPlan, ResolveError> {
        resolve(
            verb,
            Inputs {
                image: "b:img",
                board: d.names[0].as_str(),
                descriptor: d,
                output: Some(out),
                tables,
                bench: &Bench::default(),
                invocation: inv,
                exec: None,
            },
        )
    }

    /// Issue 2282 -- [`start_verb`] is [`resolve`]'s choice, read off the
    /// board alone: for every board in the catalog, the verb it names
    /// resolves, `run` is refused where it names `flash`, and a board it gives
    /// no verb resolves neither.
    #[test]
    fn start_verb_agrees_with_the_resolver() {
        let cat = BoardCatalog::load(&repo_root()).unwrap();
        let tables = ImageTables::default();
        let inv = Invocation::default();
        let (mut run, mut flash, mut none) = (0, 0, 0);
        for d in cat.descriptors() {
            let out = if d.platform == PlatformKind::Zephyr {
                BuildOutput::West {
                    build_dir: Some("/ws/build/b_west".into()),
                    programs: Vec::new(),
                }
            } else {
                cargo_out(d.target.as_deref().map(triple_of_build_target))
            };
            let name = &d.names[0];
            let r = go(Verb::Run, d, &out, &tables, &inv);
            let f = go(Verb::Flash, d, &out, &tables, &inv);
            match start_verb(d) {
                Some(Verb::Run) => {
                    run += 1;
                    assert!(r.is_ok(), "{name}: start_verb says run, resolve: {r:?}");
                }
                Some(Verb::Flash) => {
                    flash += 1;
                    assert!(r.is_err(), "{name}: start_verb says flash, run resolved");
                    assert!(f.is_ok(), "{name}: start_verb says flash, resolve: {f:?}");
                }
                None => {
                    none += 1;
                    assert!(
                        r.is_err() && f.is_err(),
                        "{name}: no verb, yet one resolved"
                    );
                }
                Some(other) => panic!("{name}: {other:?}"),
            }
        }
        assert!(
            run > 0 && flash > 0,
            "run {run}, flash {flash}, none {none}"
        );
        // The reported shape: a Renode twin runs; a hardware-only board (the
        // Pico W, RFC-0115 Amendment 1) is flashed.
        assert_eq!(
            start_verb(&board(&cat, "nucleo-f767zi-zephyr")),
            Some(Verb::Run)
        );
        assert_eq!(
            start_verb(&board(&cat, "rpi-pico-w-zephyr")),
            Some(Verb::Flash)
        );
    }

    /// phase-527 W7 — `[image.<id>.run] method` beats the runner the board's
    /// `[board.run]` implies, keeps the board's target, and `--why` names the
    /// image rung; a `command` goes to the `command` runner with its template.
    #[test]
    fn an_image_run_method_beats_the_boards() {
        let cat = BoardCatalog::load(&repo_root()).unwrap();
        let d = board(&cat, "linux");
        let out = cargo_out(None);
        let p = go(
            Verb::Run,
            &d,
            &out,
            &ImageTables::default(),
            &Invocation::default(),
        )
        .unwrap();
        assert_eq!(p.runner.name, "native");
        assert_eq!(p.provenance.get("runner").map(String::as_str), Some(METHOD));

        let tables = ImageTables {
            run_method: Some("acme".into()),
            ..ImageTables::default()
        };
        let p = go(Verb::Run, &d, &out, &tables, &Invocation::default()).unwrap();
        assert_eq!(p.runner.name, "acme");
        assert_eq!(p.runner.package, "nros_runner_acme");
        assert!(p.target.host, "the target is still the board's");
        assert_eq!(p.provenance.get("runner").map(String::as_str), Some(IMAGE));

        let tables = ImageTables {
            run_command: Some("my-launcher {elf}".into()),
            ..ImageTables::default()
        };
        let p = go(Verb::Run, &d, &out, &tables, &Invocation::default()).unwrap();
        assert_eq!(p.runner.name, "command");
        assert_eq!(
            p.args.get("command").map(String::as_str),
            Some("my-launcher {elf}")
        );
    }

    /// The icount mode: the board's, then the image's, then the run's, each
    /// recorded; and `off` stated, rendered as no `-icount`.
    // GitHub #7144.
    #[test]
    fn the_icount_mode_is_the_runs_then_the_images_then_the_boards() {
        use nros_orchestration_ir::target_exec::Icount;
        let cat = BoardCatalog::load(&repo_root()).unwrap();
        let d = board(&cat, "mps3-an536-freertos");
        let out = cargo_out(Some("armv8r-none-eabihf"));
        let p = go(
            Verb::Run,
            &d,
            &out,
            &ImageTables::default(),
            &Invocation::default(),
        )
        .unwrap();
        assert_eq!(p.args["icount"], "shift=auto");
        assert_eq!(p.provenance["args.icount"], BOARD);

        let image = ImageTables {
            icount: Some(Icount::Shift(4)),
            ..ImageTables::default()
        };
        let p = go(Verb::Run, &d, &out, &image, &Invocation::default()).unwrap();
        assert_eq!(p.args["icount"], "shift=4");
        assert_eq!(p.provenance["args.icount"], IMAGE);

        let run = Invocation {
            icount: Some(Icount::Off),
            ..Invocation::default()
        };
        let p = go(Verb::Run, &d, &out, &image, &run).unwrap();
        assert_eq!(p.args["icount"], "off");
        assert_eq!(p.provenance["args.icount"], INVOCATION);
        let line = qemu_line(&p).unwrap().argv("K").join(" ");
        assert!(!line.contains("-icount"), "{line}");
    }

    /// A DDS guest on a user-mode network gets its fixed ports forwarded
    /// from the host, to the address its network names; with no fixed ports,
    /// or on a network that is not user mode, the NIC is left alone.
    // GitHub #7116.
    #[test]
    fn a_dds_guest_on_a_user_network_has_its_ports_forwarded() {
        let cat = BoardCatalog::load(&repo_root()).unwrap();
        let d = board(&cat, "mps3-an536-freertos");
        let tables = ImageTables {
            guest_udp_ports: vec![21146, 21147],
            ..ImageTables::default()
        };
        let out = cargo_out(Some("armv8r-none-eabihf"));
        let p = go(Verb::Run, &d, &out, &tables, &Invocation::default()).unwrap();
        assert_eq!(
            p.args["nic"],
            "user,model=lan9118,hostfwd=udp::21146-10.0.2.15:21146,\
             hostfwd=udp::21147-10.0.2.15:21147"
        );
        assert_eq!(p.provenance["args.nic.hostfwd"], IMAGE);

        let p = go(
            Verb::Run,
            &d,
            &out,
            &ImageTables::default(),
            &Invocation::default(),
        )
        .unwrap();
        assert_eq!(p.args["nic"], "user,model=lan9118");

        assert_eq!(
            user_forwards("socket,model=lan9118,mcast=230.0.0.1:1234", &[1]),
            None
        );
        assert_eq!(
            user_forwards("user,model=lan9118,net=10.9.0.0/24,guest=10.9.0.7", &[5]).as_deref(),
            Some("user,model=lan9118,net=10.9.0.0/24,guest=10.9.0.7,hostfwd=udp::5-10.9.0.7:5")
        );
    }

    /// The board rung: `[board.run]` and `[board.run.qemu]` give the target,
    /// the runner and every QEMU arg, each recorded as `board`.
    #[test]
    fn the_board_rung_states_an_mps2_qemu_plan() {
        let cat = BoardCatalog::load(&repo_root()).unwrap();
        let d = board(&cat, "mps2-an385-baremetal");
        let p = go(
            Verb::Run,
            &d,
            &cargo_out(Some("thumbv7m-none-eabi")),
            &ImageTables::default(),
            &Invocation::default(),
        )
        .unwrap();
        assert_eq!(p.target.emulator.as_deref(), Some("qemu:mps2-an385"));
        assert_eq!(p.runner.package, "nros_runner_qemu");
        assert_eq!(p.args["nic"], "user,model=lan9118");
        assert_eq!(p.console.kind, PlanConsoleKind::Semihosting);
        for k in [
            "target.emulator",
            "args.system",
            "args.machine",
            "args.nic",
            "console.kind",
        ] {
            assert_eq!(p.provenance[k], BOARD, "{k}");
        }
        assert_eq!(p.provenance["runner"], METHOD);
        assert_eq!(
            qemu_line(&p).unwrap().argv("K").join(" "),
            "-cpu cortex-m3 -machine mps2-an385 -display none -icount shift=auto \
             -semihosting-config enable=on,target=native -nic user,model=lan9118 -kernel K"
        );
    }

    /// The image rung's NIC: an image with a resolved network gets the `-nic`
    /// its `[image.<id>.run] nic` and MAC say, on the board's NIC model; one
    /// on a physical-only network refuses rather than booting on no network.
    #[test]
    fn the_image_network_states_the_emulator_nic() {
        let cat = BoardCatalog::load(&repo_root()).unwrap();
        let d = board(&cat, "mps2-an385-baremetal");
        let out = cargo_out(Some("thumbv7m-none-eabi"));
        let inv = Invocation::default();
        let with = |net: &str| ImageTables {
            net: Some(net.into()),
            ..ImageTables::default()
        };
        let p = go(
            Verb::Run,
            &d,
            &out,
            &with("eth0,ethernet,lab,192.168.50.10,24,-,02:00:00:00:00:0a,tap=tap0"),
            &inv,
        )
        .unwrap();
        assert_eq!(
            p.args["nic"],
            "tap,ifname=tap0,script=no,downscript=no,model=lan9118,mac=02:00:00:00:00:0a"
        );
        assert_eq!(p.provenance["args.nic"], IMAGE);
        let line = qemu_line(&p).unwrap().argv("K").join(" ");
        assert!(line.contains("-nic tap,ifname=tap0"), "{line}");

        let p = go(
            Verb::Run,
            &d,
            &out,
            &with("eth0,ethernet,qemu,10.0.2.15,24,10.0.2.2,02:00:00:00:00:0b,slirp"),
            &inv,
        )
        .unwrap();
        assert_eq!(p.args["nic"], "user,model=lan9118,mac=02:00:00:00:00:0b");

        let e = go(
            Verb::Run,
            &d,
            &out,
            &with("eth0,ethernet,lab,192.168.50.10,24,-,02:00:00:00:00:0a,-"),
            &inv,
        )
        .unwrap_err();
        assert!(e.to_string().contains("physical-only"), "{e}");
    }

    /// A fixed-ladder board (ThreadX riscv64) boots an image with the MAC its
    /// network states, so the second QEMU of a pair is not given peer 0's;
    /// with no network it keeps the ladder's peer-0 default.
    #[test]
    fn a_ladder_board_takes_the_image_networks_mac() {
        let cat = BoardCatalog::load(&repo_root()).unwrap();
        let d = board(&cat, "rv-virt-threadx");
        let out = cargo_out(Some("riscv64gc-unknown-none-elf"));
        let inv = Invocation::default();
        let p = go(Verb::Run, &d, &out, &ImageTables::default(), &inv).unwrap();
        assert_eq!(p.args["mac"], nros_qemu_ladder::threadx_riscv64_mac(0));
        assert_eq!(p.provenance["args.mac"], METHOD);

        let tables = ImageTables {
            net: Some("eth0,ethernet,qemu,10.0.2.41,24,10.0.2.2,52:54:00:12:34:57,slirp".into()),
            ..ImageTables::default()
        };
        let p = go(Verb::Run, &d, &out, &tables, &inv).unwrap();
        assert_eq!(p.args["mac"], "52:54:00:12:34:57");
        assert_eq!(p.provenance["args.mac"], IMAGE);
        let line = qemu_line(&p).unwrap().argv("K").join(" ");
        assert!(line.contains("mac=52:54:00:12:34:57"), "{line}");
    }

    /// A console attached through a command template reaches the plan, key by
    /// key over the board's console like every other console fact.
    #[test]
    fn a_console_command_reaches_the_plan() {
        let cat = BoardCatalog::load(&repo_root()).unwrap();
        let mut d = board(&cat, "nucleo-f767zi-zephyr");
        d.console = Some(ConsoleTable {
            kind: Some(ConsoleKind::Serial),
            baud: Some(115_200),
            command: Some(
                CommandTemplate::try_from("picocom -b {baud} {port}".to_string()).unwrap(),
            ),
            ..ConsoleTable::default()
        });
        let out = BuildOutput::West {
            build_dir: Some("/b".into()),
            programs: Vec::new(),
        };
        let inv = Invocation {
            port: Some("/dev/ttyACM0".into()),
            ..Invocation::default()
        };
        let p = go(Verb::Flash, &d, &out, &ImageTables::default(), &inv).unwrap();
        assert_eq!(
            p.console.command.as_deref(),
            Some("picocom -b {baud} {port}")
        );
        assert_eq!(p.provenance["console.command"], BOARD);
        assert_eq!(
            p.expand(p.console.command.as_deref().unwrap()).unwrap(),
            "picocom -b 115200 /dev/ttyACM0"
        );

        let tables = ImageTables {
            console: Some(ConsoleTable {
                command: Some(CommandTemplate::try_from("minicom -D {port}".to_string()).unwrap()),
                ..ConsoleTable::default()
            }),
            ..ImageTables::default()
        };
        let p = go(Verb::Flash, &d, &out, &tables, &inv).unwrap();
        assert_eq!(p.console.command.as_deref(), Some("minicom -D {port}"));
        assert_eq!(p.provenance["console.command"], IMAGE);
        assert_eq!(p.console.baud, Some(115_200), "the board's baud survives");
    }

    /// The method rung fills the console kind and the NuttX board's line
    /// (the ladder's, keyed on platform + triple), but never the target: a
    /// board stating neither `[board.run]` nor `[board.flash]` is refused,
    /// naming both tables, rather than guessed onto the host from a missing
    /// triple.
    #[test]
    fn the_method_rung_fills_what_the_board_leaves_out() {
        let cat = BoardCatalog::load(&repo_root()).unwrap();
        let mut linux = board(&cat, "linux");
        linux.console = None;
        let p = go(
            Verb::Run,
            &linux,
            &cargo_out(None),
            &ImageTables::default(),
            &Invocation::default(),
        )
        .unwrap();
        assert!(p.target.host);
        assert_eq!(p.provenance["target.host"], BOARD);
        assert_eq!(p.provenance["console.kind"], METHOD);
        assert_eq!(p.runner.name, "native");

        linux.run = None;
        assert!(linux.target.is_none(), "the case the retired guess covered");
        let e = go(
            Verb::Run,
            &linux,
            &cargo_out(None),
            &ImageTables::default(),
            &Invocation::default(),
        )
        .unwrap_err();
        assert!(matches!(e, ResolveError::Unresolved(_)), "{e:?}");
        let msg = e.to_string();
        for t in ["[board.run]", "host = true", "emulator = ", "[board.flash]"] {
            assert!(msg.contains(t), "the refusal names `{t}`: {msg}");
        }

        let nuttx = board(&cat, "nuttx");
        let p = go(
            Verb::Run,
            &nuttx,
            &cargo_out(nuttx.target.as_deref()),
            &ImageTables::default(),
            &Invocation::default(),
        )
        .unwrap();
        assert_eq!(p.args["board"], "nuttx-arm-virt");
        assert_eq!(p.provenance["args.board"], METHOD);
        assert_eq!(p.provenance["target.emulator"], BOARD);
    }

    /// The image and invocation rungs, key by key over the board's tables.
    #[test]
    fn the_image_and_invocation_rungs_override_key_by_key() {
        let cat = BoardCatalog::load(&repo_root()).unwrap();
        let mut d = board(&cat, "nucleo-f767zi-zephyr");
        d.flash = Some(FlashTable {
            method: Some("probe-rs".into()),
            chip: Some("STM32F767ZITx".into()),
            ..FlashTable::default()
        });
        let tables = ImageTables {
            flash: Some(FlashTable {
                chip: Some("STM32F767ZI".into()),
                prepare: vec![
                    PrepareStep::Run("./relay.sh 3".into()),
                    PrepareStep::SayThenWait {
                        say: "Press RESET".into(),
                        wait_for: "usb:0483:374b".parse().unwrap(),
                    },
                ],
                ..FlashTable::default()
            }),
            console: Some(ConsoleTable {
                baud: Some(921_600),
                ..ConsoleTable::default()
            }),
            locator: Some("serial/serial@40004800#baudrate=115200".into()),
            net: None,
            ..ImageTables::default()
        };
        let inv = Invocation {
            port: Some("/dev/ttyACM0".into()),
            probe: Some("0670FF".into()),
            ..Invocation::default()
        };
        let out = BuildOutput::West {
            build_dir: Some("/b".into()),
            programs: Vec::new(),
        };
        let p = go(Verb::Flash, &d, &out, &tables, &inv).unwrap();
        assert_eq!(p.target.flasher.as_deref(), Some("probe-rs"));
        assert_eq!(p.runner.package, "nros_runner_probe_rs");
        assert_eq!(
            p.provenance["target.flasher"], BOARD,
            "the image did not restate the method"
        );
        assert_eq!(p.args["chip"], "STM32F767ZI");
        assert_eq!(p.provenance["args.chip"], IMAGE);
        assert_eq!(
            p.prepare,
            vec![
                PlanStep::Run("./relay.sh 3".into()),
                PlanStep::SayThenWait {
                    say: "Press RESET".into(),
                    wait_for: "usb:0483:374b".parse().unwrap(),
                },
            ]
        );
        assert_eq!(p.provenance["prepare"], IMAGE);
        assert_eq!(p.console.kind, PlanConsoleKind::Serial);
        assert_eq!(p.provenance["console.kind"], BOARD);
        assert_eq!(p.console.baud, Some(921_600));
        assert_eq!(p.provenance["console.baud"], IMAGE);
        assert_eq!(p.console.port.as_deref(), Some("/dev/ttyACM0"));
        assert_eq!(p.provenance["console.port"], INVOCATION);
        assert_eq!(p.provenance["args.probe"], INVOCATION);
        assert_eq!(p.link.as_ref().map(|l| l.kind), Some(LinkKind::Serial));
        assert_eq!(p.artifacts["elf"], PathBuf::from("/b/zephyr/zephyr.elf"));

        // An image `command` replaces the board's method: the command runner.
        let tables = ImageTables {
            flash: Some(FlashTable {
                command: Some(CommandTemplate::try_from("pyocd flash {hex}".to_string()).unwrap()),
                ..FlashTable::default()
            }),
            ..ImageTables::default()
        };
        let p = go(Verb::Flash, &d, &out, &tables, &Invocation::default()).unwrap();
        assert_eq!(p.runner.name, "command");
        assert_eq!(p.args["command"], "pyocd flash {hex}");
        assert_eq!(p.provenance["runner"], IMAGE);
        assert_eq!(p.args["chip"], "STM32F767ZITx", "the board's chip survives");
        assert_eq!(p.provenance["args.chip"], BOARD);
    }

    /// Issue 3052 -- `[board.flash] runner` reaches the plan as
    /// `args.runner` (what the west runner passes as `west flash -r`), the
    /// image's over the board's, and `--runner` over both.
    #[test]
    fn the_flash_runner_comes_from_the_tables_then_the_invocation() {
        let cat = BoardCatalog::load(&repo_root()).unwrap();
        let mut d = board(&cat, "nucleo-f767zi-zephyr");
        d.flash = Some(FlashTable {
            method: Some("west".into()),
            runner: Some("jlink".into()),
            ..FlashTable::default()
        });
        let out = BuildOutput::West {
            build_dir: Some("/b".into()),
            programs: Vec::new(),
        };
        let p = go(
            Verb::Flash,
            &d,
            &out,
            &ImageTables::default(),
            &Invocation::default(),
        )
        .unwrap();
        assert_eq!(p.args["runner"], "jlink");
        assert_eq!(p.provenance["args.runner"], BOARD);
        let tables = ImageTables {
            flash: Some(FlashTable {
                runner: Some("pyocd".into()),
                ..FlashTable::default()
            }),
            ..ImageTables::default()
        };
        let p = go(Verb::Flash, &d, &out, &tables, &Invocation::default()).unwrap();
        assert_eq!(p.args["runner"], "pyocd");
        assert_eq!(p.provenance["args.runner"], IMAGE);
        let inv = Invocation {
            runner: Some("linkserver".into()),
            ..Invocation::default()
        };
        let p = go(Verb::Flash, &d, &out, &tables, &inv).unwrap();
        assert_eq!(p.args["runner"], "linkserver");
        assert_eq!(p.provenance["args.runner"], INVOCATION);
    }

    /// Issue 2379 ruling: a Zephyr QEMU board's `[board.run.qemu]` does not
    /// change `nros run` on the west road. A west build of `mps2-an385-zephyr`
    /// or `qemu-cortex-a53` still goes to the `west` runner (Zephyr's own
    /// `run_qemu` line) with none of the table's facts as args; an image that
    /// names the `qemu` runner itself gets the board's facts, `-smp` included.
    #[test]
    fn a_zephyr_qemu_table_leaves_the_west_road_alone() {
        let cat = BoardCatalog::load(&repo_root()).unwrap();
        let out = BuildOutput::West {
            build_dir: Some("/b".into()),
            programs: Vec::new(),
        };
        for name in ["mps2-an385-zephyr", "qemu-cortex-a53"] {
            let d = board(&cat, name);
            assert!(
                d.run.as_ref().is_some_and(|r| r.qemu.is_some()),
                "{name}: states [board.run.qemu]"
            );
            let p = go(
                Verb::Run,
                &d,
                &out,
                &ImageTables::default(),
                &Invocation::default(),
            )
            .unwrap();
            assert_eq!(p.runner.name, "west", "{name}");
            for k in ["system", "machine", "cpu", "icount", "smp", "nic"] {
                assert!(!p.args.contains_key(k), "{name}: west plan carries `{k}`");
            }
            let tables = ImageTables {
                run_method: Some("qemu".into()),
                ..ImageTables::default()
            };
            let p = go(Verb::Run, &d, &out, &tables, &Invocation::default()).unwrap();
            assert_eq!(p.runner.name, "qemu", "{name}");
            assert_eq!(
                p.args["system"],
                d.run.as_ref().unwrap().qemu.as_ref().unwrap().system
            );
            assert_eq!(p.provenance["args.machine"], BOARD);
        }
        let d = board(&cat, "qemu-cortex-a53");
        let tables = ImageTables {
            run_method: Some("qemu".into()),
            ..ImageTables::default()
        };
        let p = go(Verb::Run, &d, &out, &tables, &Invocation::default()).unwrap();
        assert_eq!(p.args["machine"], "virt,gic-version=3");
        assert_eq!(p.args["smp"], "cpus=2");
        assert_eq!(p.args["nic"], "user,model=e1000");
    }

    /// RFC-0118 D4b: a `qemu-user:<arch>` plan names the host's QEMU user-mode
    /// program as its `qemu-user` tool, preferring `qemu-<arch>` over the
    /// `-static` build, and names the package to install when neither is on
    /// `PATH`.
    #[test]
    fn a_qemu_user_plan_names_the_hosts_user_mode_qemu() {
        let dir = crate::test_support::scratch_dir("qemu_user_tool");
        let plan = || {
            RunPlan::from_json(
                r#"{"image":"i","verb":"run","runner":{"package":"nros_runner_qemu_user","name":"qemu-user"},
                "target":{"emulator":"qemu-user:aarch64"},"console":{"kind":"stdio"},
                "artifacts":{"elf":"/b/talker"}}"#,
            )
            .unwrap()
        };
        use nros_qemu_ladder::QemuBin;
        let missing = |_: &str| QemuBin::Missing { why: "none".into() };
        let mut p = plan();
        let why = attach_qemu_user(&mut p, &missing, Some(dir.as_os_str())).unwrap();
        assert!(
            why.contains("qemu-aarch64")
                && why.contains("qemu-user-static")
                && why.contains("QEMU_USER_AARCH64")
                && why.contains("nros setup --tool qemu"),
            "{why}"
        );
        assert!(!p.tools.contains_key("qemu-user"));

        std::fs::write(dir.join("qemu-aarch64-static"), "").unwrap();
        let mut p = plan();
        assert_eq!(
            attach_qemu_user(&mut p, &missing, Some(dir.as_os_str())),
            None
        );
        assert_eq!(p.tools["qemu-user"], dir.join("qemu-aarch64-static"));
        assert_eq!(p.provenance["tools.qemu-user"], METHOD);

        std::fs::write(dir.join("qemu-aarch64"), "").unwrap();
        let mut p = plan();
        assert_eq!(
            attach_qemu_user(&mut p, &missing, Some(dir.as_os_str())),
            None
        );
        assert_eq!(p.tools["qemu-user"], dir.join("qemu-aarch64"));

        // The ladder's answer (env, project prefix or store) comes before
        // `PATH`, and is asked for `qemu-aarch64`.
        let store = |exe: &str| {
            assert_eq!(exe, "qemu-aarch64");
            QemuBin::Found {
                path: "/store/qemu/11.0.0-nros9/bin/qemu-aarch64".into(),
                rung: "store",
            }
        };
        let mut p = plan();
        assert_eq!(
            attach_qemu_user(&mut p, &store, Some(dir.as_os_str())),
            None
        );
        assert_eq!(
            p.tools["qemu-user"],
            Path::new("/store/qemu/11.0.0-nros9/bin/qemu-aarch64")
        );
        assert_eq!(p.provenance["tools.qemu-user"], format!("{METHOD} (store)"));
    }

    /// The verb picks the target: the Nucleo's `run` is its Renode twin through
    /// the Renode runner (never west, which declares no `run_renode` for it:
    /// phase-524 W4b), carrying the board's `[board.run.renode]` wiring; its
    /// `flash` is the silicon through west; real silicon
    /// with no twin refuses `run`, naming `nros flash --monitor`.
    #[test]
    fn the_verb_picks_the_target() {
        let cat = BoardCatalog::load(&repo_root()).unwrap();
        let d = board(&cat, "nucleo-f767zi-zephyr");
        let out = BuildOutput::West {
            build_dir: Some("/b".into()),
            programs: Vec::new(),
        };
        let none = ImageTables::default();
        let inv = Invocation::default();
        let run = go(Verb::Run, &d, &out, &none, &inv).unwrap();
        assert_eq!(run.target.emulator.as_deref(), Some("renode:nucleo_f767zi"));
        assert_eq!(run.runner.name, "renode");
        assert_eq!(run.runner.package, "nros_runner_renode");
        assert_eq!(run.args["link"], "usart3");
        assert_eq!(run.args["console"], "usart6");
        assert_eq!(run.provenance["args.link"], BOARD);
        assert_eq!(run.artifacts["elf"], PathBuf::from("/b/zephyr/zephyr.elf"));
        let flash = go(Verb::Flash, &d, &out, &none, &inv).unwrap();
        assert_eq!(flash.target.flasher.as_deref(), Some("west"));
        assert_eq!(flash.provenance["target.flasher"], BOARD);

        let mut silicon = d.clone();
        silicon.run = None;
        let e = go(Verb::Run, &silicon, &out, &none, &inv).unwrap_err();
        assert!(e.to_string().contains("nros flash --monitor"), "{e}");

        // A Zephyr board that states no flasher flashes through west (method).
        let z = board(&cat, "mps2-an385-zephyr");
        let p = go(Verb::Flash, &z, &out, &none, &inv).unwrap();
        assert_eq!(p.provenance["target.flasher"], METHOD);

        // A host board has no flasher.
        let linux = board(&cat, "linux");
        assert!(go(Verb::Flash, &linux, &cargo_out(None), &none, &inv).is_err());

        // The Pico W is hardware-only (RFC-0115 Amendment 1: a twin is free
        // and open source, so Wokwi is none): `nros run` gives the ordinary
        // answer for silicon, pointing at `nros flash`, and its silicon
        // flashes through west.
        let pico = board(&cat, "rpi-pico-w-zephyr");
        assert!(pico.run.is_none(), "{:?}", pico.run);
        let e = go(Verb::Run, &pico, &out, &none, &inv).unwrap_err();
        assert!(matches!(e, ResolveError::WrongVerb(_)), "{e:?}");
        assert!(e.to_string().contains("nros flash --monitor"), "{e}");
        let p = go(Verb::Flash, &pico, &out, &none, &inv).unwrap();
        assert_eq!(p.runner.name, "west");
    }

    /// The link's two rungs: the image's `locator`, else the board's derived
    /// default (`board_default_locator`, the BOARD rung), which an emulator
    /// board's `nros run` starts a router for. A host target takes none from
    /// the board (`run_exec::decorate` gives it one at run time), and a Zephyr
    /// board's descriptor has none to give: its Kconfig owns it, so the rung
    /// reads the build's `.config` instead
    /// (`a_zephyr_image_links_to_the_locator_its_build_baked`).
    #[test]
    fn the_link_is_the_images_locator_else_the_boards_default() {
        let root = repo_root();
        let cat = BoardCatalog::load(&root).unwrap();
        let inv = Invocation::default();
        let out = cargo_out(Some("thumbv7m-none-eabi"));
        let fr = board(&cat, "mps2-an385-freertos");
        let derived = board_default_locator(&fr, "mps2-an385-freertos", Some(&root), None, None)
            .unwrap()
            .unwrap();
        assert_eq!(derived, "tcp/10.0.2.2:7447");
        let by_board = ImageTables {
            board_locator: Some(derived.clone()),
            ..ImageTables::default()
        };
        let p = go(Verb::Run, &fr, &out, &by_board, &inv).unwrap();
        assert_eq!(
            p.link.as_ref().map(|l| l.locator.as_str()),
            Some("tcp/10.0.2.2:7447")
        );
        assert_eq!(p.provenance["link"], BOARD);
        let by_image = ImageTables {
            locator: Some("tcp/10.0.2.2:7500".into()),
            board_locator: Some(derived),
            ..ImageTables::default()
        };
        let p = go(Verb::Run, &fr, &out, &by_image, &inv).unwrap();
        assert_eq!(
            p.link.as_ref().map(|l| l.locator.as_str()),
            Some("tcp/10.0.2.2:7500")
        );
        assert_eq!(p.provenance["link"], IMAGE);

        let linux = board(&cat, "linux");
        let host = ImageTables {
            board_locator: board_default_locator(&linux, "linux", Some(&root), None, None).unwrap(),
            ..ImageTables::default()
        };
        assert_eq!(host.board_locator.as_deref(), Some("tcp/127.0.0.1:7447"));
        let p = go(Verb::Run, &linux, &cargo_out(None), &host, &inv).unwrap();
        assert!(p.link.is_none(), "{:?}", p.link);

        let z = board(&cat, "zephyr");
        assert_eq!(
            board_default_locator(&z, "zephyr", Some(&root), None, None).unwrap(),
            None
        );
    }

    /// Issues 2301 + 2353 -- a Zephyr board's descriptor states no network
    /// (RFC-0109 D2), so the BOARD rung reads the locator the image was built
    /// with from its west build's merged `.config`, and the plan carries the
    /// Zephyr tree from the build's CMake cache for the west runner. On
    /// mps2-an385-zephyr that link is the guest's `tcp/10.0.2.2:7447`, so
    /// `--router auto` starts a router on this host's port 7447 (or reuses
    /// one there). A build with no `.config` is no evidence: no link.
    #[test]
    fn a_zephyr_image_links_to_the_locator_its_build_baked() {
        use crate::cmd::run_exec::{
            HostSide, PortHolder, RouterMode, RouterStart, host_side, plan_router_with,
            router_listen_endpoints,
        };
        let root = repo_root();
        let cat = BoardCatalog::load(&root).unwrap();
        let inv = Invocation::default();
        let d = board(&cat, "mps2-an385-zephyr");
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("b_west");
        std::fs::create_dir_all(dir.join("zephyr")).unwrap();

        // No `.config` yet: no evidence, no link.
        assert_eq!(
            board_default_locator(&d, "mps2-an385-zephyr", Some(&root), None, Some(&dir)).unwrap(),
            None
        );

        std::fs::write(
            dir.join("zephyr/.config"),
            "CONFIG_NROS_RMW_ZENOH=y\n# CONFIG_NROS_ZENOH_LINK_SERIAL is not set\n\
             CONFIG_NROS_LOCATOR=\"tcp/10.0.2.2:7447\"\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("CMakeCache.txt"),
            "WEST_PYTHON:UNINITIALIZED=/usr/bin/python3\n\
             ZEPHYR_BASE:PATH=/zws/zephyr\n",
        )
        .unwrap();
        let baked =
            board_default_locator(&d, "mps2-an385-zephyr", Some(&root), None, Some(&dir)).unwrap();
        assert_eq!(baked.as_deref(), Some("tcp/10.0.2.2:7447"));

        let tables = ImageTables {
            board_locator: baked,
            ..ImageTables::default()
        };
        let out = BuildOutput::West {
            build_dir: Some(dir.clone()),
            programs: Vec::new(),
        };
        let mut p = go(Verb::Run, &d, &out, &tables, &inv).unwrap();
        assert_eq!(p.runner.package, "nros_runner_west");
        assert_eq!(
            p.link.as_ref().map(|l| l.locator.as_str()),
            Some("tcp/10.0.2.2:7447")
        );
        assert_eq!(p.provenance["link"], BOARD);
        assert_eq!(p.args["zephyr_base"], "/zws/zephyr");
        assert_eq!(p.provenance["args.zephyr_base"], BUILD);

        // The router decision: the guest's 10.0.2.2 is this host's loopback
        // through QEMU's user network, so the router listens on 7447 here.
        crate::cmd::run_exec::decorate(
            &mut p,
            Some("zenoh"),
            &Ok((
                nros_extension::plan::HostPeer::ZenohRouter,
                "rmw `zenoh`".into(),
            )),
            &Default::default(),
        );
        let HostSide::ZenohListen(listen) = host_side(&p, &RouterMode::Auto) else {
            panic!("{:?}", host_side(&p, &RouterMode::Auto));
        };
        assert_eq!(listen, "tcp/127.0.0.1:7447");
        // A free port (stated through the probe seam) starts one; a zenoh
        // router already there is reused (issue 2315).
        assert_eq!(
            plan_router_with(router_listen_endpoints(&listen), |_| PortHolder::Free).unwrap(),
            RouterStart::Start {
                listen: vec!["tcp/127.0.0.1:7447".to_string()],
                connect: vec![],
            }
        );
        assert_eq!(
            plan_router_with(router_listen_endpoints(&listen), |_| {
                PortHolder::ZenohRouter
            })
            .unwrap(),
            RouterStart::Reuse("tcp/127.0.0.1:7447".to_string())
        );

        // An XRCE image's agent pair is the same rung's other spelling.
        std::fs::write(
            dir.join("zephyr/.config"),
            "CONFIG_NROS_RMW_XRCE=y\nCONFIG_NROS_XRCE_AGENT_ADDR=\"10.0.2.2\"\n\
             CONFIG_NROS_XRCE_AGENT_PORT=2018\n",
        )
        .unwrap();
        assert_eq!(
            west_build_locator(&dir).as_deref(),
            Some("udp/10.0.2.2:2018")
        );
        // The image's own `locator` still outranks what the board baked.
        let by_image = ImageTables {
            locator: Some("tcp/10.0.2.2:7500".into()),
            board_locator: west_build_locator(&dir),
            ..ImageTables::default()
        };
        let p = go(Verb::Run, &d, &out, &by_image, &inv).unwrap();
        assert_eq!(p.provenance["link"], IMAGE);
    }

    /// Issue 2367 -- a native_sim image is a host target, but its locator was
    /// baked from the merged Kconfig and nothing reads `$NROS_LOCATOR` at run
    /// time, so the plan links to what its west build's `.config` says, not
    /// to the zenoh default `decorate` gives a host process. With no
    /// `.config` there is no evidence, and `decorate`'s default stands.
    #[test]
    fn a_native_sim_image_links_to_the_locator_its_build_baked() {
        use crate::cmd::run_exec::{
            HostSide, RouterMode, ZENOH_DEFAULT_LOCATOR, decorate, host_side,
        };
        use nros_extension::plan::HostPeer;
        let root = repo_root();
        let cat = BoardCatalog::load(&root).unwrap();
        let inv = Invocation::default();
        let z = board(&cat, "zephyr");
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("b_west");
        std::fs::create_dir_all(dir.join("zephyr")).unwrap();
        let out = BuildOutput::West {
            build_dir: Some(dir.clone()),
            programs: Vec::new(),
        };
        let zenoh = Ok((HostPeer::ZenohRouter, "rmw `zenoh`".into()));
        let plan = |tables: &ImageTables| {
            let mut p = go(Verb::Run, &z, &out, tables, &inv).unwrap();
            assert!(p.target.host, "native_sim is a host target");
            decorate(&mut p, Some("zenoh"), &zenoh, &Default::default());
            p
        };

        // No `.config`: the host default.
        let none = ImageTables {
            board_locator: board_default_locator(&z, "zephyr", Some(&root), None, Some(&dir))
                .unwrap(),
            ..ImageTables::default()
        };
        assert_eq!(none.board_locator, None);
        let p = plan(&none);
        assert_eq!(
            p.link.as_ref().map(|l| l.locator.as_str()),
            Some(ZENOH_DEFAULT_LOCATOR)
        );

        // A build that baked another port: the router goes where the image dials.
        std::fs::write(
            dir.join("zephyr/.config"),
            "CONFIG_NROS_RMW_ZENOH=y\nCONFIG_NROS_LOCATOR=\"tcp/127.0.0.1:9100\"\n",
        )
        .unwrap();
        let baked = ImageTables {
            board_locator: board_default_locator(&z, "zephyr", Some(&root), None, Some(&dir))
                .unwrap(),
            ..ImageTables::default()
        };
        let p = plan(&baked);
        assert_eq!(
            p.link.as_ref().map(|l| l.locator.as_str()),
            Some("tcp/127.0.0.1:9100")
        );
        assert_eq!(p.provenance["link"], BOARD);
        assert_eq!(
            host_side(&p, &RouterMode::Auto),
            HostSide::ZenohListen("tcp/127.0.0.1:9100".into())
        );
    }

    /// Issue 2368 -- a link read from the build's `.config` is on the board
    /// rung, and `--why` names the file and the symbol a reader would change.
    /// The board's own rule keeps the bare rung word.
    #[test]
    fn why_names_the_config_file_a_baked_locator_came_from() {
        let root = repo_root();
        let cat = BoardCatalog::load(&root).unwrap();
        let inv = Invocation::default();
        let z = board(&cat, "zephyr");
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("b_west");
        std::fs::create_dir_all(dir.join("zephyr")).unwrap();
        let out = BuildOutput::West {
            build_dir: Some(dir.clone()),
            programs: Vec::new(),
        };
        let file = dir.join("zephyr/.config");
        let link_why = || {
            let (l, from) = board_default_locator_from(&z, "zephyr", Some(&root), None, Some(&dir))
                .unwrap()
                .unwrap();
            let tables = ImageTables {
                board_locator: Some(l),
                board_locator_from: from,
                ..ImageTables::default()
            };
            let p = go(Verb::Run, &z, &out, &tables, &inv).unwrap();
            let text = render_plan_text(&p, true, false);
            assert!(text.contains(&p.provenance["link"]), "{text}");
            p.provenance["link"].clone()
        };

        std::fs::write(&file, "CONFIG_NROS_LOCATOR=\"tcp/127.0.0.1:9100\"\n").unwrap();
        assert_eq!(
            link_why(),
            format!("board (CONFIG_NROS_LOCATOR in {})", file.display())
        );

        std::fs::write(
            &file,
            "CONFIG_NROS_XRCE_AGENT_ADDR=\"127.0.0.1\"\nCONFIG_NROS_XRCE_AGENT_PORT=2018\n",
        )
        .unwrap();
        assert_eq!(
            link_why(),
            format!(
                "board (CONFIG_NROS_XRCE_AGENT_ADDR + CONFIG_NROS_XRCE_AGENT_PORT in {})",
                file.display()
            )
        );

        // The board's own rule names no file.
        let fr = board(&cat, "mps2-an385-freertos");
        let (l, from) =
            board_default_locator_from(&fr, "mps2-an385-freertos", Some(&root), None, None)
                .unwrap()
                .unwrap();
        assert_eq!(from, None);
        let tables = ImageTables {
            board_locator: Some(l),
            board_locator_from: from,
            ..ImageTables::default()
        };
        let p = go(
            Verb::Run,
            &fr,
            &cargo_out(Some("thumbv7m-none-eabi")),
            &tables,
            &inv,
        )
        .unwrap();
        assert_eq!(p.provenance["link"], BOARD);
    }

    /// The `--dry-run --why` snapshots: mps2-an385 bare metal, linux, and
    /// Zephyr native_sim. The text is the human (TOML) form.
    #[test]
    fn dry_run_why_snapshots() {
        let cat = BoardCatalog::load(&repo_root()).unwrap();
        let none = ImageTables {
            locator: Some("tcp/10.0.2.2:7447".into()),
            ..ImageTables::default()
        };
        let inv = Invocation::default();
        let mps2 = go(
            Verb::Run,
            &board(&cat, "mps2-an385-baremetal"),
            &cargo_out(Some("thumbv7m-none-eabi")),
            &none,
            &inv,
        )
        .unwrap();
        assert_eq!(
            render_plan_text(&mps2, true, false),
            r#"protocol = 1
image = "b:img"
verb = "run"

[artifacts]
elf = "/ws/target/thumbv7m-none-eabi/debug/app"
stack_floor = "/ws/target/nros-stack-floor/thumbv7m-none-eabi/debug/app"

[runner]
package = "nros_runner_qemu"
name = "qemu"

[target]
emulator = "qemu:mps2-an385"

[console]
kind = "semihosting"

[link]
kind = "tcp"
locator = "tcp/10.0.2.2:7447"

[args]
cpu = "cortex-m3"
icount = "shift=auto"
machine = "mps2-an385"
nic = "user,model=lan9118"
semihosting = "enable=on,target=native"
system = "arm"

[provenance]
"args.cpu" = "board"
"args.icount" = "board"
"args.machine" = "board"
"args.nic" = "board"
"args.semihosting" = "board"
"args.system" = "board"
"console.kind" = "board"
link = "image"
runner = "method"
"target.emulator" = "board"
"#
        );
        let linux = go(
            Verb::Run,
            &board(&cat, "linux"),
            &cargo_out(None),
            &ImageTables::default(),
            &inv,
        )
        .unwrap();
        assert_eq!(
            render_plan_text(&linux, true, false),
            r#"protocol = 1
image = "b:img"
verb = "run"

[artifacts]
elf = "/ws/target/debug/app"
stack_floor = "/ws/target/nros-stack-floor/host/debug/app"

[runner]
package = "nros_runner_native"
name = "native"

[target]
host = true

[console]
kind = "stdio"

[provenance]
"console.kind" = "board"
runner = "method"
"target.host" = "board"
"#
        );
        let sim = go(
            Verb::Run,
            &board(&cat, "zephyr"),
            &BuildOutput::West {
                build_dir: Some("/ws/build/z".into()),
                programs: Vec::new(),
            },
            &ImageTables::default(),
            &inv,
        )
        .unwrap();
        assert_eq!(
            render_plan_text(&sim, true, false),
            r#"protocol = 1
image = "b:img"
build_dir = "/ws/build/z"
verb = "run"

[artifacts]
elf = "/ws/build/z/zephyr/zephyr.exe"
stack_floor = "/ws/build/z/nros/stack-floor"

[runner]
package = "nros_runner_native"
name = "native"

[target]
host = true

[console]
kind = "stdio"

[provenance]
"console.kind" = "board"
runner = "method"
"target.host" = "board"
"#
        );
        // Without `--why`, no provenance; `--json` is the runner contract's.
        assert!(!render_plan_text(&sim, false, false).contains("provenance"));
        assert!(
            RunPlan::from_json(&render_plan_text(&sim, true, true)).is_ok(),
            "the JSON form is a plan a runner reads"
        );
    }

    /// The qemu runner reads its executable from `plan.tools`: a ladder
    /// answer lands there under the line's own name; no answer leaves the
    /// tool out and says why; a non-QEMU plan is untouched.
    #[test]
    fn attach_tools_hands_the_runner_the_ladders_qemu() {
        use nros_qemu_ladder::QemuBin;
        let cat = BoardCatalog::load(&repo_root()).unwrap();
        let d = board(&cat, "mps2-an385-baremetal");
        let none = ImageTables::default();
        let inv = Invocation::default();
        let mut p = go(
            Verb::Run,
            &d,
            &cargo_out(Some("thumbv7m-none-eabi")),
            &none,
            &inv,
        )
        .unwrap();
        let found = |exe: &str| QemuBin::Found {
            path: PathBuf::from(format!("/store/qemu/bin/{exe}")),
            rung: "store",
        };
        let no_renode = || -> Result<PathBuf, String> { unreachable!() };
        assert!(attach_tools(&mut p, &found, &no_renode).is_empty());
        assert_eq!(
            p.tools["qemu-system-arm"],
            PathBuf::from("/store/qemu/bin/qemu-system-arm")
        );
        assert_eq!(p.provenance["tools.qemu-system-arm"], METHOD);

        p.tools.clear();
        let missing = |_: &str| QemuBin::Missing {
            why: "provision it".into(),
        };
        assert_eq!(
            attach_tools(&mut p, &missing, &no_renode),
            vec!["provision it".to_string()]
        );
        assert!(p.tools.is_empty());

        let mut linux = board(&cat, "linux");
        linux.console = None;
        let mut host = go(Verb::Run, &linux, &cargo_out(None), &none, &inv).unwrap();
        assert!(
            attach_tools(
                &mut host,
                &|_: &str| -> QemuBin { unreachable!() },
                &no_renode
            )
            .is_empty()
        );
        assert!(host.tools.is_empty());

        // phase-524 W4b: a Renode twin's plan gets `renode` from its ladder.
        let nucleo = board(&cat, "nucleo-f767zi-zephyr");
        let west = BuildOutput::West {
            build_dir: Some("/b".into()),
            programs: Vec::new(),
        };
        let mut twin = go(Verb::Run, &nucleo, &west, &none, &inv).unwrap();
        let qemu_unused = |_: &str| -> QemuBin { unreachable!() };
        let renode = || -> Result<PathBuf, String> { Ok("/store/renode/renode".into()) };
        assert!(attach_tools(&mut twin, &qemu_unused, &renode).is_empty());
        assert_eq!(twin.tools["renode"], PathBuf::from("/store/renode/renode"));
        assert_eq!(twin.provenance["tools.renode"], METHOD);
        twin.tools.clear();
        let gone = || -> Result<PathBuf, String> { Err("install it".into()) };
        assert_eq!(
            attach_tools(&mut twin, &qemu_unused, &gone),
            vec!["install it".to_string()]
        );
        assert!(twin.tools.is_empty());
    }

    /// GitHub #5490 -- a command template's `{tool:<name>}` resolves to the
    /// script nano-ros ships under `scripts/runners/`; a missing one is a note.
    #[test]
    fn a_command_templates_tool_resolves_to_a_shipped_script() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join(SCRIPT_TOOLS_DIR);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("load-it"), "#!/bin/sh\n").unwrap();
        let mut p = crate::cmd::monitor::bare_plan("/dev/null");
        p.args.insert(
            "command".into(),
            "{tool:load-it} {elf} {probe} {tool:gone}".into(),
        );
        let notes = attach_script_tools(&mut p, Some(root.path()));
        assert_eq!(p.tools["load-it"], dir.join("load-it"));
        assert_eq!(p.provenance["tools.load-it"], METHOD);
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains("{tool:gone}"), "{notes:?}");
        assert!(!p.tools.contains_key("gone"));

        let mut bare = crate::cmd::monitor::bare_plan("/dev/null");
        assert!(attach_script_tools(&mut bare, Some(root.path())).is_empty());
    }

    /// The flash runner has one reader in nros, [`flash_runner`]: no other
    /// source file of this crate opens a build's `runners.yaml` or parses it,
    /// so a hint, a log or an order decision cannot name another runner than
    /// the one `nros flash` uses (issue 3052's class).
    #[test]
    fn nothing_else_reads_runners_yaml() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut stack = vec![src.clone()];
        let mut offenders = Vec::new();
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(&dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                    continue;
                }
                if p.ends_with("cmd/run_plan.rs") {
                    continue;
                }
                // Every file under src/, whatever it holds: an unreadable
                // (non-text) one cannot read runners.yaml either.
                let Ok(text) = std::fs::read_to_string(&p) else {
                    continue;
                };
                for (n, line) in text.lines().enumerate() {
                    let reads = line.contains("runners.yaml")
                        && (line.contains("read_to_string") || line.contains("File::open"));
                    if reads
                        || line.contains("parse_runners_yaml")
                        || line.contains("\"flash-runner:\"")
                    {
                        offenders.push(format!(
                            "{}:{}: {}",
                            p.strip_prefix(&src).unwrap().display(),
                            n + 1,
                            line.trim()
                        ));
                    }
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "read the flash runner through run_plan::flash_runner, not here:\n{}",
            offenders.join("\n")
        );
    }
}
