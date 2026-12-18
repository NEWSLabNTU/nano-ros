//! Zephyr on QEMU MPS2-AN385 (Cortex-M3) — the phase-337 W2 witness.
//!
//! **Bucket (phase-329 W4): matrix consumer.** These are Runtime cells of
//! `PlatformId::ZephyrQemuCortexM` in `matrix::CELLS` — the three pubsub cells
//! and the boot-report cell (issue 1036) — and nothing else.
//!
//! ## Why this platform exists at all
//!
//! Before phase-337 W2, "Zephyr" in this repo meant exactly one configuration:
//! `native_sim/native/64`. That build offloads sockets to the host
//! (`CONFIG_NET_SOCKETS_OFFLOAD=y`), so Zephyr's own IP stack never runs, no
//! ethernet driver is involved, and pointers are the host's 64 bits. RFC-0064
//! calls that a board, not a platform — and the gap is not theoretical. Bringing
//! this witness up cost five real defects, every one invisible to native_sim:
//! a 32-bit `size_t`/`uintptr_t` header conflict, an atomics feature gated on an
//! arch list (which said yes to a target that has native CAS), a Rust staticlib
//! with no allocator or panic handler off the std path, a cmake feature string
//! computed in two places, and a board with no entropy device.
//!
//! So what these tests assert is narrow and deliberate: an image built for a
//! 32-bit Cortex-M3, running Zephyr's IN-KERNEL IP stack over the `eth_smsc911x`
//! driver, opens a zenoh session through SLIRP to a router on the host and
//! publishes.
//!
//! ## Three pubsub cells, one per language
//!
//! C, C++ and Rust. This section used to say a Rust cell was impossible here:
//! the pinned `zephyr-lang-rust` could not compile the `zephyr` crate for any
//! board whose devicetree has gpio nodes — a five-argument `GpioPin::new`
//! against a six-argument signature (**issue 0432**), which an385 has and
//! native_sim does not. 0432 was resolved 2026-08-12 by phase-346 W2/W3, and
//! `matrix::CELLS` had declared the Rust cell `Runtime` since phase-346 W3 with
//! nothing running it — the kind of undeclared gap RFC-0051 exists to prevent.
//!
//! ## Prerequisites
//!
//! - `just zephyr build-fixtures` (the west leaves lane builds the
//!   `build-cortex-m-*` leaves — `scripts/build/zephyr-fixture-leaves.sh`)
//! - `qemu-system-arm` with `mps2-an385` machine support
//! - a zenoh router — ROS's `rmw_zenohd`, resolved by `ros_zenohd_path`
//!   (nano-ros ships none; RFC-0075). `just zenohd` starts one.
//!
//! Run with: `cargo nextest run -p nros-tests --test zephyr_cortex_m_qemu`

use nros_tests::{
    alloc::port_of,
    fixtures::{
        ManagedProcess, QemuProcess, RequireFixture, Rmw, XrceAgent, ZenohRouter,
        build_native_talker_rmw, build_zephyr_cortex_m_c_boot_report,
        build_zephyr_cortex_m_example, build_zephyr_cortex_m_idle_wake,
        build_zephyr_cortex_m_workspace_c_lifecycle_pair_xrce, is_qemu_available,
        is_xrce_agent_available, is_zenohd_available, qemu_monitor_command,
    },
    matrix::{Lang, PlatformId, Rmw as MatrixRmw, Workload},
    output::{
        ARRIVAL_LATENCY_PREFIX, IDLE_WAKE_ARMED_MARKER, IDLE_WAKE_RESULT_PREFIX,
        INT32_TALKER_LOG_PREFIX, PLATFORM_HEAP_EXHAUSTED, ROUTER_SESSION_LOG_FILTER,
        ROUTER_SESSION_MARKER, ZEPHYR_HEAP_PEAK, parse_arrival_latency, parse_idle_wake,
    },
    qemu::MPS2_AN385_ZEPHYR,
};
use std::{
    process::Command,
    time::{Duration, Instant},
};

/// The talker needs ~2 s for `net_config` to assign the static address, then a
/// TCP connect to the host router, then the publish loop. 90 s is the same
/// budget the FreeRTOS MPS2 lane uses on the identical machine and NIC.
const BOOT_BUDGET: Duration = Duration::from_secs(90);

/// Budget for a pub/sub cell to show BOTH the net line and its first publish.
///
/// Deliberately far below `BOOT_BUDGET`: the board reaches "Network ready" at
/// ~2.15 s and the talker's timer period is 500 ms, so a healthy image publishes
/// within a few seconds. Measured in the nros12 pairwise cover on the loaded
/// tier-2 runner: the three cells took 5.0 s, 5.6 s and 6.1 s end to end, QEMU
/// start included, so 15 s leaves 2.5x. Waiting 90 s for a line a HALTED image
/// will never print just converts a fast, legible failure into nextest's 60 s
/// per-test timeout, which reports "TIMEOUT" and hides the fault text in the
/// output.
const PUBLISH_BUDGET: Duration = Duration::from_secs(15);

/// Zephyr's `net_config` announcing the static address from
/// `packages/boards/nros-board-mps2-an385-zephyr/prj.conf`. This is the platform's distinguishing
/// evidence: it can only be printed by the in-kernel IP stack driving a real
/// ethernet controller, which is precisely what `native_sim`'s offloaded
/// sockets never do.
const NET_STACK_READY_MARKER: &str = "IPv4 address: 10.0.2.15";

/// Issue 1900 — every test here boots the Zephyr Cortex-M QEMU image, so the
/// lane is asked FIRST: a lane that selects no such coordinate deselects the
/// test before the emulator and router probes, whatever the host has.
fn require_cortex_m_in_lane(what: &str) {
    nros_tests::fixtures::lane::require_platform_in_lane(&[PlatformId::ZephyrQemuCortexM], what);
}

/// One cell's body. `lang` selects the example tree AND the router port — the
/// port comes from the matrix allocator rather than a literal, so a future
/// platform-index change moves the bake and the test together instead of
/// leaving one of them behind.
///
/// The cell waits until BOTH its lines are in the output, in either order: the
/// net line (the driver ran) and the first `Publishing:` (the talker ran).
/// Zephyr's logging subsystem flushes on its own schedule, so the console order
/// of the two is not fixed. Issue 3135: this used to wait on ONE of them
/// per language and assume the other had already been printed. The C cell
/// waited on the net line, assuming the first publish always came before it,
/// and in one run it did not: QEMU was killed right after the net line, with 0
/// publishes, on a healthy image.
fn run_pubsub_cell(lang: &str, matrix_lang: Lang) {
    require_cortex_m_in_lane("a Zephyr Cortex-M pubsub cell");
    if !is_qemu_available() {
        nros_tests::unmet!("qemu-system-arm not found");
    }
    if !is_zenohd_available() {
        nros_tests::unmet!("zenohd not found — run `just setup` / source ./activate.sh");
    }

    // issue 0807 — this used to `skip!` on ANY resolver error, with a message
    // that said "not prebuilt" whatever the cause. Two things were wrong with
    // that. Since issue 0584 an absent IN-LANE fixture is a hard failure, not a
    // skip: the run is gated, so the build already promised these exist.
    // And the resolver's other verdict is STALE, which the skip relabelled as
    // missing — so a stale image reported as "not prebuilt", was filtered out
    // as a setup condition, and the cell silently stopped running. It sat that
    // way through five consecutive stale verdicts (issue 0806).
    //
    // Out-of-lane is already handled INSIDE the resolver, which raises its own
    // `[SKIPPED]`, so anything that reaches this `Err` is a genuine failure and
    // must be loud.
    let binary = build_zephyr_cortex_m_example(lang, "talker", Rmw::Zenoh).unwrap_or_else(|e| {
        panic!(
            "zephyr/{lang}/talker for mps2_an385 did not resolve. The lane gate \
             already asserted this fixture is built, so this is a real failure, \
             not a setup condition — read the verdict before rebuilding: {e:?}"
        )
    });
    assert_registers_zenoh(&binary, lang);

    // Bind 0.0.0.0, not loopback: the guest reaches the host through SLIRP's
    // 10.0.2.2 gateway, and a loopback-only listener leaves those SYNs
    // unreachable. The image has the matching locator baked in at build time
    // (`CONFIG_NROS_LOCATOR`), because a Cortex-M image has no env to read
    // one from — so this port and the fixture's must agree, and both derive from
    // `port_of`.
    let port = port_of(PlatformId::ZephyrQemuCortexM, matrix_lang, Workload::Pubsub);
    let _router = ZenohRouter::start_slirp(port)
        .unwrap_or_else(|e| panic!("failed to start zenohd on {port} for the SLIRP guest: {e:?}"));

    let mut qemu = QemuProcess::start_zephyr_networked(MPS2_AN385_ZEPHYR, &binary)
        .expect("spawn Zephyr Cortex-M zenoh talker");

    // One wait for both lines, whichever the console prints first. A wait that
    // ends at either one alone kills the guest before the other may have been
    // flushed (issue 3135). A missing line panics with the wait's own error,
    // which names the line and carries the transcript. It must not become the
    // `output` asserted below: that error text quotes the very markers the
    // assertions look for, so they would pass on it.
    let groups = [
        vec![NET_STACK_READY_MARKER.to_string()],
        vec![nros_tests::output::TALKER_READY_MARKER.to_string()],
    ];
    let waited = qemu.wait_for_output_each(&groups, PUBLISH_BUDGET);
    qemu.kill();
    let output = waited.unwrap_or_else(|e| {
        panic!(
            "Zephyr mps2_an385 {lang} zenoh talker: {e}\n(a missing net line means the \
             eth_smsc911x driver did not come up; a missing `Publishing:` means the \
             talker never published)"
        )
    });

    eprintln!("Zephyr mps2_an385 {lang} zenoh talker output:\n{output}");

    // Asserted separately from the publishes on purpose: this line is the
    // evidence that Zephyr's OWN stack and the smsc911x driver ran — the whole
    // reason this platform is distinct from native_sim. A talker that published
    // without it would mean the witness had quietly stopped being one.
    assert!(
        output.contains(NET_STACK_READY_MARKER),
        "Zephyr's in-kernel net stack never assigned the static address — the \
         eth_smsc911x driver did not come up.\nOutput:\n{output}"
    );
    nros_tests::output::assert_talker(&output, 1);
}

#[test]
fn zephyr_cortex_m_c_zenoh_pubsub_e2e() {
    run_pubsub_cell("c", Lang::C);
}

#[test]
fn zephyr_cortex_m_cpp_zenoh_pubsub_e2e() {
    run_pubsub_cell("cpp", Lang::Cpp);
}

/// The Rust cell of this board, which `matrix::CELLS` has declared `Runtime`
/// since phase-346 W3 while no test ran it — a Runtime row nothing executes is
/// the lie RFC-0051 exists to prevent.
///
/// It is also the only way to CONFIRM issue 0531 today. That bug —
/// `k_cycle_get_64()` returning a silent permanent 0 below 60 MHz, so every
/// periodic callback dies while subscriptions keep working — was fixed by
/// RFC-0073 (`platform.c` now falls back to the tick clock) but never verified
/// on hardware, because verification needs a sub-60 MHz board and this is it at
/// 12 MHz. The talker publishes from a 500 ms `nros_cpp_timer_create`, so
/// `assert_talker` IS the clock assertion: a dead clock produces no publishes.
///
/// The C and C++ cells cannot supply that evidence — issue 0552 has both
/// branching to `PC=0` right after net init on this same board, which kills the
/// image before any timer runs. Rust is unaffected there, which is what makes
/// this cell the witness.
#[test]
fn zephyr_cortex_m_rust_zenoh_pubsub_e2e() {
    run_pubsub_cell("rust", Lang::Rust);
}

/// How long the boot-report cell waits for the record to name the exhaustion.
/// The image fails during its FIRST registration, right after the session
/// opens (~2 s of `net_config`, then a TCP connect). Below nextest's 60 s
/// kill on purpose (`.config/nextest.toml` default profile), so a record that
/// never names the exhaustion fails with the last decode rather than a bare
/// TIMEOUT.
const BOOT_REPORT_BUDGET: Duration = Duration::from_secs(40);

/// Issue 1036 — the (ZephyrQemuCortexM, C, BootReport) cell: the boot report
/// is the only witness on a board with no console, and this reads it the way
/// an operator does on the MR-CANHUBK344.
///
/// The image is `examples/zephyr/c/talker` with
/// `fixtures/zephyr-boot-report/arena-exhausted.conf`: no console, no log, the
/// boot report on, arena exhaustion fatal, and a 32-byte executor arena that
/// the talker's first registration (48 B) cannot fit. Nothing is printed. The
/// record is dumped from guest RAM with the QEMU monitor's `pmemsave` — the
/// emulator's `savemem` — at the address and length
/// `scripts/read-boot-report.py --addr-only` resolves from the ELF, and the
/// same script decodes it. So every step a board run takes is exercised here
/// except the probe itself: the symbol resolution, the dump length, the
/// decode, the operator's verdict, and the absence of any console.
///
/// It also asserts the image HALTED in the fatal path rather than running on
/// with the entity missing — the `CONFIG_NROS_ARENA_EXHAUSTION_IS_FATAL`
/// half, which is what keeps the record from being overwritten on a board.
/// Past the negotiated lease (60 s, issue 0906) plus a margin for the router's
/// 30 s keep-alive cadence.
const PAST_THE_LEASE: Duration = Duration::from_secs(75);

/// The talker holds ONE router session past the lease.
///
/// Issue 2105 -- zenoh-pico 1.10 runs the lease and keep-alive as timers on the
/// executor thread, and that thread checks them only when its socket receive
/// returns. Zephyr honours `SO_RCVTIMEO` only under
/// `CONFIG_NET_CONTEXT_RCVTIMEO`, which this image did not have, so the receive
/// blocked until the router spoke. Measured here: the keep-alive and lease ran
/// at +4 s and +64 s and nothing between, and the router opened a second
/// session. native_sim never showed it: its offloaded host sockets time out
/// without the option. The pub/sub cell above stops at the first publish, long
/// before any lease, so this is the cell that sees it.
#[test]
fn zephyr_cortex_m_talker_keeps_one_session_past_the_lease() {
    require_cortex_m_in_lane("the Zephyr Cortex-M session-continuity cell");
    if !is_qemu_available() {
        nros_tests::unmet!("qemu-system-arm not found");
    }
    if !is_zenohd_available() {
        nros_tests::unmet!("zenohd not found — run `just setup` / source ./activate.sh");
    }
    let binary = build_zephyr_cortex_m_example("c", "talker", Rmw::Zenoh)
        .require("zephyr/c/talker for mps2_an385");
    let port = port_of(PlatformId::ZephyrQemuCortexM, Lang::C, Workload::Pubsub);
    let router = ZenohRouter::start_slirp_with_log_filter(port, Some(ROUTER_SESSION_LOG_FILTER))
        .unwrap_or_else(|e| panic!("failed to start zenohd on {port} for the SLIRP guest: {e:?}"));
    let mut qemu = QemuProcess::start_zephyr_networked(MPS2_AN385_ZEPHYR, &binary)
        .expect("spawn Zephyr Cortex-M zenoh talker");
    let output = qemu.collect_until("\u{0}never printed\u{0}", PAST_THE_LEASE);
    qemu.kill();

    nros_tests::output::assert_talker(&output, 1);
    let log_path = nros_tests::fixtures::fixture_log_path(&format!("zenohd-{port}"));
    let log = std::fs::read_to_string(&log_path).unwrap_or_else(|e| {
        panic!(
            "cannot read the router log at {} ({e}); this cell asserts on it",
            log_path.display()
        )
    });
    let sessions = nros_tests::count_pattern(&log, ROUTER_SESSION_MARKER);
    assert!(
        sessions >= 1,
        "the router log has no `{ROUTER_SESSION_MARKER}` line although the talker \
         published, so this cell measured nothing. Log: {}",
        log_path.display()
    );
    assert_eq!(
        sessions,
        1,
        "the talker opened {sessions} router sessions in {PAST_THE_LEASE:?}. Past the \
         first, each is a session that expired and re-dialled; issue 2105 was the \
         executor's receive never timing out, so its lease and keep-alive ran only \
         when the router spoke.\nRouter: {}\nOutput:\n{output}",
        router.launch_line(),
    );
}

#[test]
#[ignore = "parked: on the workspace road the image's entities are declared, so the arena oracle refuses the short arena at compile time (issue 2362)"]
fn zephyr_cortex_m_c_boot_report_names_arena_exhaustion() {
    require_cortex_m_in_lane("the Zephyr Cortex-M boot-report image");
    if !is_qemu_available() {
        nros_tests::unmet!("qemu-system-arm not found");
    }
    if !is_zenohd_available() {
        nros_tests::unmet!("zenohd not found — run `just setup` / source ./activate.sh");
    }

    let binary = build_zephyr_cortex_m_c_boot_report()
        .require("zephyr/c/talker for mps2_an385, console-less with an exhausted arena");
    let root = nros_tests::project_root();
    let decoder = root.join("scripts/read-boot-report.py");

    // Where the record is, from the image's own symbol table — the same line
    // an operator pastes into `savemem`.
    let addr_only = Command::new("python3")
        .arg(&decoder)
        .arg("--addr-only")
        .arg(&binary)
        .output()
        .expect("run read-boot-report.py --addr-only");
    let addr_line = String::from_utf8_lossy(&addr_only.stdout)
        .trim()
        .to_string();
    assert!(
        addr_only.status.success(),
        "read-boot-report.py --addr-only failed on {}:\n{}",
        binary.display(),
        String::from_utf8_lossy(&addr_only.stderr)
    );
    let (addr, len) = addr_line
        .split_once(' ')
        .unwrap_or_else(|| panic!("--addr-only printed `{addr_line}`, not `<addr> <len>`"));

    // The image opens its session before it registers anything, so without a
    // router it fails at stage 2 (transport) and never reaches the arena.
    let port = port_of(PlatformId::ZephyrQemuCortexM, Lang::C, Workload::BootReport);
    let _router = ZenohRouter::start_slirp(port)
        .unwrap_or_else(|e| panic!("failed to start zenohd on {port} for the SLIRP guest: {e:?}"));

    let scratch = tempfile::tempdir().expect("scratch dir for the monitor socket and dump");
    let socket = scratch.path().join("monitor.sock");
    let dump = scratch.path().join("report.bin");
    let mut qemu = QemuProcess::start_zephyr_mps2_an385_networked_with_monitor(&binary, &socket)
        .expect("spawn the console-less Zephyr Cortex-M image");

    // Poll: dump, decode, until the decoder names the exhaustion. The decoder
    // exits non-zero on ANY failure verdict, so its status is not the signal;
    // its text is.
    let deadline = Instant::now() + BOOT_REPORT_BUDGET;
    let monitor = |cmd: &str| qemu_monitor_command(&socket, cmd, Duration::from_secs(5));
    let mut verdict = String::new();
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(500));
        let save = format!("pmemsave {addr} {len} \"{}\"", dump.display());
        if monitor(&save).is_err() {
            continue; // QEMU not listening yet
        }
        let decoded = Command::new("python3")
            .arg(&decoder)
            .arg(&binary)
            .arg(&dump)
            .output()
            .expect("run read-boot-report.py");
        verdict = format!(
            "{}{}",
            String::from_utf8_lossy(&decoded.stdout),
            String::from_utf8_lossy(&decoded.stderr)
        );
        if verdict.contains(nros_tests::output::BOOT_REPORT_ARENA_EXHAUSTED) {
            break;
        }
    }

    // Halted, and in the fatal path: the program counter sits inside one of
    // the symbols that path ends in, and stays there.
    let fatal = fatal_path_ranges(&binary);
    let pc_reads: Vec<Option<u32>> = (0..2)
        .map(|i| {
            if i > 0 {
                std::thread::sleep(Duration::from_millis(500));
            }
            monitor("info registers")
                .ok()
                .and_then(|r| program_counter(&r))
        })
        .collect();
    let cmdline = qemu.command_line().to_string();
    qemu.kill();
    eprintln!("boot report of the halted guest (PC {pc_reads:x?}):\n{verdict}");

    assert!(
        verdict.contains(nros_tests::output::BOOT_REPORT_ARENA_EXHAUSTED),
        "the boot report never named the arena exhaustion within {BOOT_REPORT_BUDGET:?}.\n\
         QEMU: {cmdline}\nlast decode:\n{verdict}"
    );
    // The record names the place, the shortfall and the knob — the three
    // things an operator needs.
    //
    // Issue 1877 — checked as ARITHMETIC, not as the numbers one build
    // printed. The literals here were `short by 16 bytes` / `>= 48`, i.e. the
    // size of the first entity's arena claim on the day they were recorded,
    // and they went red the day that entity grew to 56 bytes with the decoder
    // still exactly right. What must hold whatever the claim's size: the
    // shortfall is the claim minus the arena's capacity, and the knob the
    // report tells you to set is at least the claim.
    assert!(
        verdict.contains("RegisteringEntities"),
        "the decode does not name the stage.\nDecode:\n{verdict}"
    );
    let number_after = |key: &str| -> Option<u64> {
        let rest = &verdict[verdict.find(key)? + key.len()..];
        rest.trim_start()
            .split(|c: char| !c.is_ascii_digit())
            .next()?
            .parse()
            .ok()
    };
    let claim = number_after("an allocation of")
        .unwrap_or_else(|| panic!("the decode names no allocation size.\nDecode:\n{verdict}"));
    let capacity = number_after("arena capacity")
        .unwrap_or_else(|| panic!("the decode names no arena capacity.\nDecode:\n{verdict}"));
    let short = number_after("short by")
        .unwrap_or_else(|| panic!("the decode names no shortfall.\nDecode:\n{verdict}"));
    let knob = number_after("set NROS_EXECUTOR_ARENA_BYTES >=")
        .unwrap_or_else(|| panic!("the decode names no knob value.\nDecode:\n{verdict}"));
    assert!(
        claim > capacity,
        "a claim of {claim} B fits a {capacity} B arena; that is no exhaustion.\nDecode:\n{verdict}"
    );
    assert_eq!(
        short,
        claim - capacity,
        "the shortfall is not the claim minus the capacity.\nDecode:\n{verdict}"
    );
    assert_eq!(
        knob, claim,
        "the knob the report names is not the claim that failed.\nDecode:\n{verdict}"
    );
    for (i, pc) in pc_reads.iter().enumerate() {
        let pc = pc.unwrap_or_else(|| {
            panic!("could not read the program counter (read {i}) over the QEMU monitor")
        });
        assert!(
            fatal.iter().any(|(_, lo, hi)| (*lo..*hi).contains(&pc)),
            "after the exhaustion the guest is at PC {pc:#x}, outside the fatal path \
             {fatal:#x?} — the image ran on instead of halting \
             (CONFIG_NROS_ARENA_EXHAUSTION_IS_FATAL).\nDecode:\n{verdict}"
        );
    }
}

/// Issue 2664 — the registration family's LINK half lives here now. An image
/// registers its RMW backend through `nros_app_register_backends` (C/C++) and
/// the backend's own `nros_rmw_<rmw>_register`; a link with `--gc-sections`
/// drops either one when nothing reaches it, and the image boots with an empty
/// RMW registry (phase-531 W6). native_sim's relocatable pre-link no longer
/// garbage-collects (it left an `.eh_frame` ld could not index), so its images
/// keep everything their archives hold and `zephyr.rs`'s
/// `assert_registers_cyclonedds` sees only the ARCHIVE half (rustc's staticlib
/// dead-code elimination). This image is one garbage-collected link, the way a
/// real board's is, so this is where an unreferenced register entry shows.
/// (`nm` reads the prebuilt artifact; nothing is compiled here.)
fn assert_registers_zenoh(elf: &std::path::Path, lang: &str) {
    let out = ["nm", "arm-zephyr-eabi-nm", "arm-none-eabi-nm", "llvm-nm"]
        .iter()
        .find_map(|tool| {
            Command::new(tool)
                .arg("--defined-only")
                .arg(elf)
                .output()
                .ok()
                .filter(|o| o.status.success())
        })
        .unwrap_or_else(|| {
            nros_tests::unmet!(
                "no usable `nm` (tried nm, arm-zephyr-eabi-nm, arm-none-eabi-nm, llvm-nm)"
            )
        });
    let table = String::from_utf8_lossy(&out.stdout);
    // The C hook and the backend's exported entry are the C and C++ images'.
    // A Rust image calls its backend's registration directly and the linker
    // inlines it (measured: neither name is in the mps2 Rust talker), so its
    // evidence is the registry insertion itself: `nros_rmw_cffi_register_named`
    // has no caller but a registration, and goes with it when the link drops
    // one.
    let wanted: &[&str] = if lang == "rust" {
        &["nros_rmw_cffi_register_named"]
    } else {
        &["nros_app_register_backends", "nros_rmw_zenoh_register"]
    };
    for sym in wanted {
        assert!(
            table
                .lines()
                .any(|l| l.split_whitespace().last() == Some(*sym)),
            "{} defines no `{sym}`: the link dropped the image's backend registration, \
             so it would boot with an empty RMW registry",
            elf.display()
        );
    }
}

/// Address ranges of the symbols Zephyr's fatal path ends in, from the ELF.
fn fatal_path_ranges(elf: &std::path::Path) -> Vec<(String, u32, u32)> {
    const FATAL_PATH: &[&str] = &["k_sys_fatal_error_handler", "arch_system_halt"];
    let out = ["nm", "arm-zephyr-eabi-nm", "arm-none-eabi-nm", "llvm-nm"]
        .iter()
        .find_map(|tool| {
            Command::new(tool)
                .args(["-S", "--defined-only"])
                .arg(elf)
                .output()
                .ok()
                .filter(|o| o.status.success())
        })
        .expect("no usable `nm` (tried nm, arm-zephyr-eabi-nm, arm-none-eabi-nm, llvm-nm)");
    let ranges: Vec<(String, u32, u32)> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let parts: Vec<&str> = line.split_whitespace().collect();
            let [addr, size, _, name] = parts[..] else {
                return None;
            };
            if !FATAL_PATH.contains(&name) {
                return None;
            }
            // Thumb: clear the interworking bit nm may carry on a function.
            let lo = u32::from_str_radix(addr, 16).ok()? & !1;
            let hi = lo + u32::from_str_radix(size, 16).ok()?;
            Some((name.to_string(), lo, hi))
        })
        .collect();
    assert!(
        !ranges.is_empty(),
        "{} defines none of {FATAL_PATH:?}, so the halt cannot be located",
        elf.display()
    );
    ranges
}

/// `R15` out of the QEMU monitor's `info registers` for an Arm M-profile CPU.
fn program_counter(registers: &str) -> Option<u32> {
    let at = registers.find("R15=")?;
    let hex: String = registers[at + 4..]
        .chars()
        .take_while(char::is_ascii_hexdigit)
        .collect();
    u32::from_str_radix(&hex, 16).ok()
}

/// The receive interrupts an idle cell's session may take per timer period:
/// three times the most measured (XRCE, 6 over 5 periods; zenoh 2), so a
/// retransmission or two under load passes and a frame storm does not.
// GitHub #7150.
const RX_IRQS_PER_PERIOD: u32 = 4;

/// phase-521 W7 (RFC-0113 D2) — the RTOS idle-wake witness: an idle image
/// on Zephyr's own IP stack wakes only for its deadlines, and on them.
///
/// The image (`bins/idle-wake-zephyr-mps2`) holds one subscription nobody
/// publishes to and one 1 s timer. Over five timer periods it counts how often
/// the thread running its executor was switched in (Zephyr's user tracing
/// hook) and how far each expiry's dispatch landed from its deadline, and
/// prints both. One wake per expiry is the promise; the receive-blocking wait
/// phase-521 W6 deleted woke on a 10 ms slice, ~500 times in this window.
///
/// The bounds leave room for what is not an idle wake of the executor: a
/// preemption while a callback runs returns the thread through a switch-in
/// too. Lateness is bounded at 50 ms, the Linux witness's margin; earliness at
/// one 1 ms tick.
fn run_idle_wake_cell(rmw: Rmw) {
    require_cortex_m_in_lane("a Zephyr Cortex-M idle-wake cell");
    if !is_qemu_available() {
        nros_tests::unmet!("qemu-system-arm not found");
    }
    let binary = build_zephyr_cortex_m_idle_wake(rmw).require("the mps2_an385 idle-wake witness");

    // The peer the image opens its session against, on the port its fixture
    // row bakes (`alloc::{port_of, xrce_agent_port_of}`). Bound to every
    // interface: the guest reaches the host through QEMU's 10.0.2.2 gateway.
    let (_router, _agent) = match rmw {
        Rmw::Zenoh => {
            if !is_zenohd_available() {
                nros_tests::unmet!("zenohd not found — run `just setup` / source ./activate.sh");
            }
            let port = port_of(PlatformId::ZephyrQemuCortexM, Lang::C, Workload::IdleWake);
            let router = ZenohRouter::start_slirp(port).unwrap_or_else(|e| {
                panic!("failed to start zenohd on {port} for the SLIRP guest: {e:?}")
            });
            (Some(router), None)
        }
        Rmw::Xrce => {
            if !is_xrce_agent_available() {
                nros_tests::unmet!("the Micro-XRCE-DDS agent was not found — run `just setup`");
            }
            let port = nros_tests::alloc::xrce_agent_port_of(
                PlatformId::ZephyrQemuCortexM,
                Lang::C,
                Workload::IdleWake,
            );
            let agent = XrceAgent::start(port)
                .unwrap_or_else(|e| panic!("failed to start the XRCE agent on {port}: {e:?}"));
            (None, Some(agent))
        }
        other => panic!("no idle-wake row for {other:?}"),
    };

    let mut qemu = QemuProcess::start_zephyr_mps2_an385_networked_measured(&binary)
        .expect("spawn the idle-wake witness");
    // Boot, session, the first expiry, then five 1 s periods.
    let output = qemu.collect_until(IDLE_WAKE_RESULT_PREFIX, BOOT_BUDGET);
    qemu.kill();
    eprintln!("Zephyr mps2_an385 idle-wake witness ({rmw:?}) output:\n{output}");

    let r = parse_idle_wake(&output).unwrap_or_else(|| {
        panic!(
            "the witness printed no result line (`{IDLE_WAKE_RESULT_PREFIX}`).\nOutput:\n{output}"
        )
    });
    // RFC-0113 D2.3 bounds WAKES: switch-ins after the thread blocked. A
    // switch-in alone also counts a preemption, or a reschedule pass where
    // nothing else ran, while the executor is dispatching. Issue 2666 measured
    // 15 switch-ins and exactly 5 wakes over 5 periods on the XRCE image, so
    // the switch-in total is printed and not bounded.
    //
    // GitHub #7150 -- a frame of the session's own link traffic wakes the
    // parked thread (on XRCE, whose readiness is the socket), and 0-1 do in
    // most windows: a cause on the link, not a stray wake. The witness counts
    // the wakes with a receive interrupt since the previous wake (`rx_wakes`):
    // since the previous wake and not since the block, because Zephyr's
    // network RX thread hands a frame to the socket after its interrupt, so a
    // frame that lands while the executor runs can wake it after it blocks.
    // The bound holds the REST to one per expiry. A frame can be credited to
    // a wake the timer caused (its interrupt came while the executor ran and
    // it drained the frame then), so the rest can read below `fires`, and in
    // effect the bound is `wakes <= fires + rx_wakes`, at most `fires` plus
    // the receive interrupts. The defect this cell exists for, a sliced wait,
    // reads ~500 wakes here. Measured 2026-12-19, 10 runs on XRCE and 5 on
    // zenoh: XRCE 5-6 wakes, 3 credited to frames, 6 receive interrupts;
    // zenoh 5 wakes, 1 credited, 2 receive interrupts.
    //
    // The rx side is bounded too. One interrupt explains one wake at most (the
    // witness clears its flag at every wake), so a thread that spins or
    // re-wakes on one frame wakes again with no new interrupt, and that wake
    // counts as stray. What the stray bound cannot see is the link's own rate
    // growing, so receive interrupts are held to RX_IRQS_PER_PERIOD per
    // expiry, three times XRCE's measured rate. A frame storm fails here.
    let stray = r.wakes.saturating_sub(r.rx_wakes);
    eprintln!(
        "idle-wake ({rmw:?}): {} wakes ({} with a frame on the link, {} without), {} \
         receive interrupts, {} switch-ins, {} expiries",
        r.wakes, r.rx_wakes, stray, r.rx_irqs, r.switch_ins, r.fires
    );
    assert!(
        r.rx_wakes <= r.rx_irqs,
        "the witness counted {} wakes with a frame on the link but only {} receive interrupts: \
         its rx counter is not counting interrupts. Output:\n{output}",
        r.rx_wakes,
        r.rx_irqs
    );
    assert!(
        r.rx_irqs <= RX_IRQS_PER_PERIOD * r.fires,
        "the link delivered {} frames over {} timer periods, over the {} a period this idle \
         session sends: its own traffic grew. Output:\n{output}",
        r.rx_irqs,
        r.fires,
        RX_IRQS_PER_PERIOD
    );
    assert!(
        stray <= r.fires,
        "the executor's thread woke {} times over {} timer periods ({} ms) with no frame on the \
         link, {} more than its deadlines: it is waking on something other than its deadlines \
         and its link (RFC-0113 D2). Output:\n{output}",
        stray,
        r.fires,
        r.window_ms,
        stray - r.fires
    );
    assert!(
        r.wakes >= r.fires,
        "the executor's thread woke {} times for {} expiries: the counter is not counting the \
         thread that dispatches. Output:\n{output}",
        r.wakes,
        r.fires
    );
    assert!(
        r.max_late_us <= 50_000 && r.max_early_us <= 1_000,
        "an expiry was dispatched {} us late / {} us early. Output:\n{output}",
        r.max_late_us,
        r.max_early_us
    );
}

/// phase-521 W7 (a) (RFC-0113 D2.4) — arrival→dispatch on Zephyr's own IP
/// stack, against the port's granularity.
///
/// The same witness image, now with a host talker publishing on `/chatter`
/// at 1 Hz through the cell's router or agent. The image stamps the last
/// LAN9118 receive interrupt and the callback's dispatch on the 25 MHz cycle
/// counter, and prints min/mean/max over five samples.
///
/// The bound is the port's: an arrival ends the executor's park through its
/// wake object, not on a tick, so dispatch must land within one Zephyr tick
/// (1 ms, `CONFIG_SYS_CLOCK_TICKS_PER_SEC=1000`) plus the receive path (the IP
/// stack's and the RMW's threads), stated here as 5 ms. The lower bound is the
/// sanity check: a dispatch at its interrupt's own cycle means the stamp is
/// not measuring this path.
fn run_arrival_latency_cell(rmw: Rmw) {
    require_cortex_m_in_lane("a Zephyr Cortex-M arrival-latency cell");
    if !is_qemu_available() {
        nros_tests::unmet!("qemu-system-arm not found");
    }
    let binary = build_zephyr_cortex_m_idle_wake(rmw).require("the mps2_an385 idle-wake witness");
    let talker = build_native_talker_rmw(rmw).require("the native Rust talker (the host peer)");

    let (_router, _agent, locator) = match rmw {
        Rmw::Zenoh => {
            if !is_zenohd_available() {
                nros_tests::unmet!("zenohd not found — run `just setup` / source ./activate.sh");
            }
            let port = port_of(PlatformId::ZephyrQemuCortexM, Lang::C, Workload::IdleWake);
            let router = ZenohRouter::start_slirp(port).unwrap_or_else(|e| {
                panic!("failed to start zenohd on {port} for the SLIRP guest: {e:?}")
            });
            (Some(router), None, format!("tcp/127.0.0.1:{port}"))
        }
        Rmw::Xrce => {
            if !is_xrce_agent_available() {
                nros_tests::unmet!("the Micro-XRCE-DDS agent was not found — run `just setup`");
            }
            let port = nros_tests::alloc::xrce_agent_port_of(
                PlatformId::ZephyrQemuCortexM,
                Lang::C,
                Workload::IdleWake,
            );
            let agent = XrceAgent::start(port)
                .unwrap_or_else(|e| panic!("failed to start the XRCE agent on {port}: {e:?}"));
            (None, Some(agent), format!("127.0.0.1:{port}"))
        }
        other => panic!("no arrival-latency row for {other:?}"),
    };

    let mut qemu = QemuProcess::start_zephyr_mps2_an385_networked_measured(&binary)
        .expect("spawn the idle-wake witness");
    let booted = qemu.collect_until(IDLE_WAKE_ARMED_MARKER, BOOT_BUDGET);
    assert!(
        booted.contains(IDLE_WAKE_ARMED_MARKER),
        "the witness never armed its subscription.\nOutput:\n{booted}"
    );
    // The image bakes the cell's allocated domain (its fixture row's
    // `west_cyclone_domain`), so the peer joins the same one. Issue 2221 —
    // per RMW: an XRCE cell's Agent puts it on the RTPS bus, so it takes the
    // XRCE domain, apart from every other baked DDS cell.
    let matrix_rmw = match rmw {
        Rmw::Zenoh => MatrixRmw::Zenoh,
        Rmw::Xrce => MatrixRmw::Xrce,
        Rmw::Cyclonedds => MatrixRmw::Cyclonedds,
    };
    let domain = nros_tests::alloc::dds_domain_of(
        PlatformId::ZephyrQemuCortexM,
        Lang::C,
        Workload::IdleWake,
        matrix_rmw,
    );
    let mut cmd = Command::new(talker);
    cmd.env("NROS_LOCATOR", &locator)
        .env("XRCE_AGENT_ADDR", &locator)
        .env("ROS_DOMAIN_ID", domain.to_string());
    let mut peer =
        ManagedProcess::spawn_image(cmd, "arrival-latency-talker").expect("spawn the host talker");
    let rest = qemu.collect_until(ARRIVAL_LATENCY_PREFIX, Duration::from_secs(60));
    qemu.kill();
    peer.kill();
    let output = format!("{booted}{rest}");
    eprintln!("Zephyr mps2_an385 arrival-latency witness ({rmw:?}) output:\n{output}");

    let r = parse_arrival_latency(&output).unwrap_or_else(|| {
        panic!("the witness printed no `{ARRIVAL_LATENCY_PREFIX}` line.\nOutput:\n{output}")
    });
    assert!(r.n >= 5, "{r:?}");
    assert!(
        r.max_us <= 5_000,
        "an arrival was dispatched {} us after its receive interrupt: beyond one 1 ms tick \
         plus the receive path (RFC-0113 D2.4). Output:\n{output}",
        r.max_us
    );
    assert!(
        r.min_us >= 1,
        "a dispatch landed {} us after its receive interrupt: the stamp is not measuring the \
         receive path. Output:\n{output}",
        r.min_us
    );
}

#[test]
fn zephyr_cortex_m_zenoh_arrival_is_dispatched_within_the_port_bound() {
    run_arrival_latency_cell(Rmw::Zenoh);
}

#[test]
fn zephyr_cortex_m_xrce_arrival_is_dispatched_within_the_port_bound() {
    run_arrival_latency_cell(Rmw::Xrce);
}

#[test]
fn zephyr_cortex_m_idle_zenoh_image_wakes_only_for_its_deadlines() {
    run_idle_wake_cell(Rmw::Zenoh);
}

#[test]
fn zephyr_cortex_m_idle_xrce_image_wakes_only_for_its_deadlines() {
    run_idle_wake_cell(Rmw::Xrce);
}

/// RFC-0051 §7c (phase-510 W3) — the cases this file runs are exactly the
/// Issue 2780's lifecycle term -- two managed C nodes on XRCE, on
/// the heap the configure DERIVES for them.
///
/// What this cell proves: the image BOOTS on whatever heap the build derives
/// for it, with no heap stated. Both nodes come up and publish.
///
/// What it does NOT prove is the derivation's arithmetic. That is checked
/// statically, on the real cmake functions, by `check-zephyr-heap-param-floor`
/// and `check-rtos-service-heap`. This cell used to prove it indirectly: a
/// managed node's five servers were one 44,200-byte allocation on XRCE, so
/// with Kconfig's flat 196,608-byte arm back the second machine's
/// `LifecycleServiceServers::try_new_boxed` failed at boot (`HEAP EXHAUSTED`).
/// Since issue 2919 sized those buffers for the lifecycle messages, a machine
/// costs about 5 KB and that margin no longer says anything. Each server also
/// takes a slot in `xrce_session_state_t`.
///
/// Both nodes autostart to Active (`[lifecycle] autostart = "active"`), so a
/// healthy image publishes from both within a few periods.
#[test]
fn zephyr_cortex_m_two_managed_xrce_nodes_boot_on_the_derived_heap() {
    require_cortex_m_in_lane("the Zephyr Cortex-M lifecycle-pair cell");
    if !is_qemu_available() {
        nros_tests::unmet!("qemu-system-arm not found");
    }
    // The port the row bakes must be the one the Agent starts on, checked
    // before booting: a mismatch reads as a networking fault (issue 2780).
    lifecycle_pair_row_dials_its_agent_port();
    let binary = build_zephyr_cortex_m_workspace_c_lifecycle_pair_xrce()
        .require("the mps2_an385 two-managed-node XRCE image");
    if !is_xrce_agent_available() {
        nros_tests::unmet!("the Micro-XRCE-DDS agent was not found — run `just setup`");
    }
    // The port the row bakes (`west_xrce_agent_port`), from the allocator.
    let port = nros_tests::alloc::xrce_agent_port_of(
        PlatformId::ZephyrQemuCortexM,
        Lang::C,
        Workload::Lifecycle,
    );
    let _agent = XrceAgent::start(port)
        .unwrap_or_else(|e| panic!("failed to start the XRCE agent on {port}: {e:?}"));

    let mut qemu = QemuProcess::start_zephyr_mps2_an385_networked_measured(&binary)
        .expect("spawn the lifecycle-pair image");
    // Two talkers at 1 Hz: four publishes is both nodes active, twice.
    let output = qemu.collect_until_count(INT32_TALKER_LOG_PREFIX, 4, BOOT_BUDGET);
    qemu.kill();
    eprintln!("Zephyr mps2_an385 lifecycle-pair (XRCE) output:\n{output}");

    assert!(
        !output.contains(PLATFORM_HEAP_EXHAUSTED),
        "the platform heap ran out while the image registered its two lifecycle machines: the \
         derived NROS_MEMORY_HEAP_BYTES does not price the second machine (issue 2780). \
         Output:\n{output}"
    );
    let published = output.matches(INT32_TALKER_LOG_PREFIX).count();
    assert!(
        published >= 4,
        "the two managed talkers published {published} times, expected at least 4: both nodes \
         should reach Active and publish. Output:\n{output}"
    );
    // Issue 3021 -- a node that comes up without its services still publishes,
    // so the count above cannot see a service the image dropped. The Zephyr
    // west road derived 16 XRCE service-server slots for the 22 servers two
    // managed parameter nodes register (2 x 5 lifecycle + 2 x 6 parameter), and
    // `/talker2` ran with no parameter services while this test stayed green.
    // Every server of both nodes must exist: no refused slot, no refused family.
    assert!(
        !output.contains(nros_tests::output::XRCE_SERVICE_SERVER_SLOT_REFUSED),
        "a service server found no XRCE slot: the derived NROS_XRCE_MAX_SERVICE_SERVERS \
         does not count every node's parameter and lifecycle servers (issue 3021). \
         Output:\n{output}"
    );
    assert!(
        !output.contains(nros_tests::output::PARAM_SERVICES_REFUSED),
        "a node came up without its parameter services (issue 3021). Output:\n{output}"
    );
    // Issue 3023 -- both talkers are the SAME C component, and its macro used
    // to hand both nodes one static instance: the second configure overwrote
    // the first, one timer ran, and four publishes from it satisfied the count
    // above. Each instance counts from 0, so two first samples means two
    // instances running.
    let firsts = output
        .lines()
        .filter_map(|l| l.split_once(INT32_TALKER_LOG_PREFIX))
        .filter(|(_, n)| n.trim() == "0")
        .count();
    assert!(
        firsts >= 2,
        "only {firsts} talker(s) published their first sample: the two nodes of one C \
         component must run as two instances (issue 3023). Output:\n{output}"
    );
    // The peak, for whoever re-prices the floor (issue 2780: every heap default
    // is sized from these lines).
    if let Some(peak) = output.lines().rfind(|l| l.contains(ZEPHYR_HEAP_PEAK)) {
        eprintln!("lifecycle-pair (XRCE): {}", peak.trim());
    }
}

/// Issue 2780 -- the lifecycle-pair row bakes its cell's Agent port. Static:
/// reads the manifest, needs no fixture, so a wrong port is red in every lane
/// rather than only in the one that boots the image.
#[test]
fn lifecycle_pair_row_dials_its_agent_port() {
    nros_tests::fixtures::baked_locator::assert_row_dials_agent_port(
        "workspace-zephyr-cortex-m-c-lifecycle-pair-xrce",
        nros_tests::alloc::xrce_agent_port_of(
            PlatformId::ZephyrQemuCortexM,
            Lang::C,
            Workload::Lifecycle,
        ),
    );
}

/// Runtime cells `matrix::consumer_of` assigns to it. Fixture-free: a cell
/// added, retiered or reassigned without this list moving is a red here.
#[test]
fn cases_bound_to_matrix_cells() {
    use nros_tests::matrix::{
        Consumer, Kind as K, Lang as L, PlatformId as P, Rmw as R, Workload as W,
        assert_consumer_cases,
    };
    assert_consumer_cases(
        Consumer::ZephyrCortexM,
        &[
            (
                P::ZephyrQemuCortexM,
                L::C,
                R::Zenoh,
                W::BootReport,
                K::Example,
            ),
            (P::ZephyrQemuCortexM, L::C, R::Zenoh, W::Pubsub, K::Example),
            (
                P::ZephyrQemuCortexM,
                L::C,
                R::Zenoh,
                W::IdleWake,
                K::Example,
            ),
            (P::ZephyrQemuCortexM, L::C, R::Xrce, W::IdleWake, K::Example),
            (
                P::ZephyrQemuCortexM,
                L::C,
                R::Xrce,
                W::Lifecycle,
                K::Workspace,
            ),
            (
                P::ZephyrQemuCortexM,
                L::Cpp,
                R::Zenoh,
                W::Pubsub,
                K::Example,
            ),
            (
                P::ZephyrQemuCortexM,
                L::Rust,
                R::Zenoh,
                W::Pubsub,
                K::Example,
            ),
        ],
    );
}
