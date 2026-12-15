//! Phase 88.15 — RTOS smoke fixtures + QEMU output capture.
//!
//! Each test boots a minimal `logging-smoke-<platform>` fixture binary
//! under QEMU and asserts the rendered `[TRACE]`/`[DEBUG]`/`[INFO]`/
//! `[WARN]`/`[ERROR]`/`[FATAL]` lines reach the captured UART or
//! semihosting output, plus one record through a CHILD logger whose dotted
//! name (`smoke.child`, phase-479 W6 / RFC-0102) must reach the same output.
//! The chain under test is:
//!
//! `nros-log` macro → `Logger::dispatch` → `PlatformSink` →
//! `nros_platform_log_write` (cffi) → per-platform writer.
//!
//! Fixtures must be prebuilt — run `just qemu build-fixtures` for the
//! bare-metal MPS2-AN385 slice.

use nros_tests::fixtures::RequireFixture;
use std::time::Duration;

use std::{
    process::{Command, Stdio},
    time::Instant,
};

use nros_tests::{
    assert_output_contains,
    fixtures::{
        ManagedProcess, QemuProcess, ZenohRouter, build_logging_smoke_freertos_c_mps2,
        build_logging_smoke_freertos_mps2, build_logging_smoke_freertos_mps2_compact,
        build_logging_smoke_mps2_baremetal, build_logging_smoke_nuttx_qemu_arm,
        build_logging_smoke_threadx_linux, build_logging_smoke_threadx_riscv64,
        build_logging_smoke_zephyr_native_sim, build_native_logging, is_arm_toolchain_available,
        is_qemu_available, is_qemu_riscv64_available, nuttx, threadx_linux,
    },
    output::LOGGING_SMOKE_CHILD_RECORD,
};

/// Lines the fixture must produce, in order. The mps2-an385
/// `PlatformLog` writer formats every record as
/// `[<LEVEL>] <name>: <message>\n` — see
/// `packages/platform/nros-platform-mps2-an385/src/lib.rs`. The
/// writer routes to `hstderr()`, which Phase 88.16.A teaches
/// `QemuProcess::wait_for_output` to drain alongside stdout.
const EXPECTED_LINES: &[&str] = &[
    "[TRACE] smoke: trace payload",
    "[DEBUG] smoke: debug payload",
    "[INFO] smoke: info payload",
    "[WARN] smoke: warn payload",
    "[ERROR] smoke: error payload",
    "[FATAL] smoke: fatal payload",
];

/// `output` with the platform clock's `[sssss.uuuuuu] ` prefix removed from each
/// record (`[INFO] smoke: [    2.001019] info payload` -> `[INFO] smoke: info
/// payload`), so [`EXPECTED_LINES`] asks about the level, the name and the
/// message whether or not the image renders a timestamp.
///
/// Whether it does is a property of the image, not of this test: `nros-log`
/// stamps a record when the platform declares `[capabilities] clock` (issue
/// 1037, #503), which it learns from the image's build settings. Issue 1305
/// moved these fixtures onto their selection package and build settings file,
/// which name the platform, so the FreeRTOS and NuttX images now stamp their
/// records like every other image on those platforms.
fn strip_clock(output: &str) -> String {
    output
        .lines()
        .map(|line| {
            let Some(at) = line.find(": [") else {
                return line.to_string();
            };
            let rest = &line[at + 3..];
            let Some(close) = rest.find("] ") else {
                return line.to_string();
            };
            let stamp = &rest[..close];
            if !stamp.is_empty()
                && stamp
                    .chars()
                    .all(|c| c == ' ' || c == '.' || c.is_ascii_digit())
            {
                format!("{}: {}", &line[..at], &rest[close + 2..])
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Phase 88.15.a — bare-metal MPS2-AN385 over QEMU semihosting.
///
/// issue 0422 — the `qemu` in the NAME is load-bearing, for the reason spelled
/// out on `logging_smoke_threadx_linux_captures_stderr` below. The token must
/// come from the `PlatformId` variant's LEADING word, which for this fixture is
/// `QemuBaremetal` -> `qemu`. It was named ~~`mps2_baremetal`~~, and neither `mps2`
/// nor `baremetal` is a token: `FreertosMps2` contributes `freertos`, so `mps2`
/// never enters the set at all. Tier 1 therefore selected this test and failed
/// it on a fixture only `just qemu build-fixtures` produces.
#[test]
fn logging_smoke_qemu_baremetal_mps2_emits_every_severity() {
    // Issue 1900 — the scope check comes BEFORE any host probe, so a lane
    // that does not select this platform deselects it on every host.
    nros_tests::fixtures::lane::require_platform_in_lane(
        &[nros_tests::matrix::PlatformId::QemuBaremetal],
        "the bare-metal MPS2 logging image",
    );
    if !is_qemu_available() {
        nros_tests::unmet!("qemu-system-arm not available");
    }
    if !is_arm_toolchain_available() {
        nros_tests::unmet!("thumbv7m-none-eabi target not installed");
    }

    let binary = build_logging_smoke_mps2_baremetal()
        .require("logging-smoke-mps2-baremetal — run `just qemu build-fixtures`");

    let mut qemu = QemuProcess::start_mps2_an385(binary).expect("failed to start QEMU");
    let output = qemu
        .wait_for_output(Duration::from_secs(15))
        .expect("QEMU timed out waiting for log output");

    assert_output_contains(&strip_clock(&output), EXPECTED_LINES);
    assert_output_contains(&strip_clock(&output), &[LOGGING_SMOKE_CHILD_RECORD]);
}

/// Phase 88.15.b — MPS2-AN385 + FreeRTOS + lwIP over QEMU
/// semihosting. The board crate's `run()` registers a semihosting
/// writer with `nros-platform-freertos`'s fn-ptr slot (Phase 88.11)
/// before the user closure fires; the closure then drives every
/// severity through `nros-log`.
#[test]
fn logging_smoke_freertos_mps2_emits_every_severity() {
    // Issue 1900 — the scope check comes BEFORE any host probe, so a lane
    // that does not select this platform deselects it on every host.
    nros_tests::fixtures::lane::require_platform_in_lane(
        &[nros_tests::matrix::PlatformId::FreertosMps2],
        "the FreeRTOS MPS2 logging image",
    );
    if !is_qemu_available() {
        nros_tests::unmet!("qemu-system-arm not available");
    }
    if !is_arm_toolchain_available() {
        nros_tests::unmet!("thumbv7m-none-eabi target not installed");
    }

    let binary = build_logging_smoke_freertos_mps2()
        .require("logging-smoke-freertos-mps2 — run `just freertos build-fixtures`");

    let mut qemu = QemuProcess::start_mps2_an385_networked(binary)
        .expect("failed to start QEMU (networked slirp)");
    let output = qemu
        .wait_for_output(Duration::from_secs(30))
        .expect("QEMU timed out waiting for log output");

    assert_output_contains(&strip_clock(&output), EXPECTED_LINES);
    assert_output_contains(&strip_clock(&output), &[LOGGING_SMOKE_CHILD_RECORD]);
}

/// RFC-0145 — the same FreeRTOS MPS2 logging program built in the compact log
/// format. The board prints each record as an index into its ELF's
/// `.nros_log` section plus the raw arguments, so its format strings must be
/// in that section and in no section the board loads; decoded against the ELF
/// (`nros run` boots it and decodes with `nros_log_wire`, and any line it left
/// encoded is decoded here), the console must read exactly as the text
/// image's does.
#[test]
fn logging_smoke_freertos_mps2_compact_decodes_to_every_severity() {
    nros_tests::fixtures::lane::require_platform_in_lane(
        &[nros_tests::matrix::PlatformId::FreertosMps2],
        "the FreeRTOS MPS2 compact logging image",
    );
    if !is_qemu_available() {
        nros_tests::unmet!("qemu-system-arm not available");
    }
    if !is_arm_toolchain_available() {
        nros_tests::unmet!("thumbv7m-none-eabi target not installed");
    }

    let binary = build_logging_smoke_freertos_mps2_compact()
        .require("freertos-logging-smoke-mps2-compact — run `just freertos build-fixtures`");
    let table = nros_tests::compact_log::table(binary).expect("read the image's log table");
    let loaded = nros_tests::compact_log::loaded_bytes(binary).expect("read the loaded sections");
    for line in EXPECTED_LINES {
        let message = line.rsplit(": ").next().unwrap_or(line);
        assert!(
            contains(&table.section, message.as_bytes()),
            "`{message}` is not in the image's .nros_log section"
        );
        // A text image keeps it here; the point of the format is that this
        // one does not.
        assert!(
            !contains(&loaded, message.as_bytes()),
            "`{message}` is still in a section the board loads"
        );
    }

    let mut qemu = QemuProcess::start_mps2_an385_networked(binary)
        .expect("failed to start QEMU (networked slirp)");
    let output = qemu
        .wait_for_output(Duration::from_secs(30))
        .expect("QEMU timed out waiting for log output");

    let (decoded, _) = nros_tests::compact_log::decode(&output, &table);
    assert!(
        !decoded.contains("[compact log") && !decoded.contains(nros_log_wire::LINE_MARKER),
        "a record did not decode:\n{decoded}"
    );
    assert_output_contains(&strip_clock(&decoded), EXPECTED_LINES);
    assert_output_contains(&strip_clock(&decoded), &[LOGGING_SMOKE_CHILD_RECORD]);
}

/// The finished text of the C image's records, arguments included.
const C_EXPECTED_LINES: &[&str] = &[
    "[TRACE] smoke_c: trace payload",
    "[DEBUG] smoke_c: debug payload -7",
    "[INFO] smoke_c: info payload text argument",
    "[WARN] smoke_c: warn payload 3 of 40000",
    "[ERROR] smoke_c: error payload 0x0000beef",
    "[FATAL] smoke_c: fatal payload z%",
];

/// A compact image built by CMake from a C component: its `RCLC_LOG_*` calls
/// send raw arguments, and the host formats them with the strings in the ELF.
/// It also holds the CMake road's link: without a build-id no record could
/// name this ELF, and the linker script refuses the image.
#[test]
fn logging_smoke_freertos_c_mps2_compact_decodes_its_arguments() {
    nros_tests::fixtures::lane::require_platform_in_lane(
        &[nros_tests::matrix::PlatformId::FreertosMps2],
        "the FreeRTOS MPS2 compact C logging image",
    );
    let binary = build_logging_smoke_freertos_c_mps2()
        .require("freertos-c-logging-smoke-mps2-compact — run `just freertos build-fixtures`");
    let table = nros_tests::compact_log::table(binary).expect("read the image's log table");
    assert!(
        table.build_id.is_some(),
        "the image has no build-id, so no record can name its ELF"
    );
    assert!(
        contains(&table.section, b"error payload 0x%08lx"),
        "the C call sites are not in the image's .nros_log section"
    );

    let port = nros_tests::alloc::FREERTOS_C_LOGGING_PORT;
    let _router = nros_tests::fixtures::or_unmet(ZenohRouter::start_slirp(port));
    assert!(
        nros_tests::wait_for_port(port, Duration::from_secs(5)),
        "the router is not reachable on the C logging port"
    );
    let mut qemu = QemuProcess::start_mps2_an385_networked(binary)
        .expect("failed to start QEMU (networked slirp)");
    let output = qemu.collect_until("[FATAL] smoke_c: ", Duration::from_secs(60));
    qemu.kill();

    let (decoded, _) = nros_tests::compact_log::decode(&output, &table);
    assert!(
        !decoded.contains("[compact log") && !decoded.contains(nros_log_wire::LINE_MARKER),
        "a record did not decode:\n{decoded}"
    );
    assert_output_contains(&strip_clock(&decoded), C_EXPECTED_LINES);
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// Phase 88.15.c — NuttX QEMU ARM virt. NuttX uses the POSIX C
/// platform port (`nros-platform-posix`, shared via the
/// `nros-platform-nuttx` shim); on NuttX that writer routes records
/// through syslog to the configured UART. The harness waits for the
/// final nros-log record itself so the test fails if QEMU capture misses
/// the log path.
#[test]
fn logging_smoke_nuttx_qemu_arm_emits_every_severity() {
    // Issue 1900 — the scope check comes BEFORE any host probe, so a lane
    // that does not select this platform deselects it on every host.
    nros_tests::fixtures::lane::require_platform_in_lane(
        &[nros_tests::matrix::PlatformId::NuttxArm],
        "the NuttX ARM logging image",
    );
    if !nuttx::is_nuttx_available() {
        nros_tests::unmet!("NuttX source tree not found");
    }
    if !nuttx::is_nuttx_configured() {
        nros_tests::unmet!("NuttX not configured");
    }
    if !nuttx::is_arm_gcc_available() {
        nros_tests::unmet!("arm-none-eabi-gcc not on PATH");
    }
    // Issue 0743 — this is the `_nuttx_qemu_arm` lane, so ask for the ARM
    // kernel. The old `.is_none()` check was satisfied by a riscv image.
    if let Err(why) = nuttx::nuttx_kernel_path_for(nuttx::NuttxArch::Arm) {
        nros_tests::unmet!("{why}");
    }

    let binary = build_logging_smoke_nuttx_qemu_arm()
        .require("logging-smoke-nuttx-qemu-arm — run `just nuttx build-fixtures`");

    // No networking — fixture skips `Executor::open` so no zenoh
    // session is needed. `init_hardware` still runs (5s sleep +
    // ioctl) but the slirp interface is harmless.
    let mut qemu =
        QemuProcess::start_nuttx_virt(binary, true).expect("failed to start QEMU (nuttx-virt)");
    let output = qemu
        .wait_for_output_pattern("fatal payload", Duration::from_secs(45))
        .expect("QEMU timed out waiting for log output");

    assert_output_contains(&strip_clock(&output), EXPECTED_LINES);
    assert_output_contains(&strip_clock(&output), &[LOGGING_SMOKE_CHILD_RECORD]);
}

/// Phase 88.15.d — ThreadX + NetX Duo on QEMU RISC-V `virt`. The
/// board crate's `run()` registers a UART writer with
/// `nros-platform-threadx`'s fn-ptr slot (Phase 88.11) before the
/// user closure fires; the closure drives every severity and exits
/// through the QEMU `test-finisher` MMIO device.
#[test]
fn logging_smoke_threadx_riscv64_emits_every_severity() {
    // Issue 1685 — deselect before the emulator probe.
    nros_tests::fixtures::lane::require_platform_in_lane(
        &[nros_tests::matrix::PlatformId::ThreadxRiscv64],
        "the ThreadX riscv64 logging image",
    );
    if !is_qemu_riscv64_available() {
        nros_tests::unmet!("qemu-system-riscv64 not available");
    }

    let binary = build_logging_smoke_threadx_riscv64()
        .require("logging-smoke-threadx-riscv64 — run `just threadx_riscv64 build-fixtures`");

    let mut qemu =
        QemuProcess::start_riscv64_virt(binary, 99).expect("failed to start QEMU (riscv64-virt)");
    let output = qemu
        .wait_for_output(Duration::from_secs(30))
        .expect("QEMU timed out waiting for log output");

    assert_output_contains(&strip_clock(&output), EXPECTED_LINES);
    assert_output_contains(&strip_clock(&output), &[LOGGING_SMOKE_CHILD_RECORD]);
}

/// ThreadX Linux runs as a host process but uses the ThreadX platform
/// log writer registered by `nros-board-threadx-linux::run()`. The
/// unified host-process harness must drain stderr as well as stdout:
/// `nros-log` records are written to stderr, and this test fails if
/// `ManagedProcess::wait_for_all_output` misses the success pattern.
/// Verifies the ThreadX Linux logging harness captures nano-ros log stderr.
///
/// issue 0407 — the `threadx_linux` token in the NAME is load-bearing, not
/// decoration. `scripts/test/lane-filter.sh` excludes a platform's cases from
/// another lane by matching platform tokens in the binary AND test names
/// (issue 0357), and every sibling here carries one (freertos_mps2,
/// nuttx_qemu_arm, `threadx_riscv64`, qemu_baremetal_mps2).
///
/// That list was wrong when first written: it counted the bare-metal test as
/// tokenised on the strength of `mps2`, which is NOT a token — `FreertosMps2`
/// contributes only `freertos`. It leaked into tier 1 for exactly the reason
/// documented here, and is renamed above (issue 0422). Check a name against
/// `scripts/test/lane-filter.sh linux`, not against what looks platform-ish.
///
/// This one lost its token
/// to the phase-221 naming audit — reasonable then, since the token-based
/// filter did not exist yet — and tier 1 has been selecting a threadx-linux
/// test ever since, whose fixture `lane=linux` never builds. Do not shorten it
/// back.
///
/// Issue 1900 — the name no longer SCOPES anything: no run is narrowed by
/// `lane-filter.sh` any more, and every test here asks the lane
/// (`require_platform_in_lane`) before it probes. The token still matters, one
/// level down: `check-out-of-lane-deselected.py` selects the tests it checks by
/// it, so a token-less name escapes that check.
#[test]
fn logging_smoke_threadx_linux_captures_stderr() {
    // Issue 1900 — the scope check comes BEFORE any host probe, so a lane
    // that does not select this platform deselects it on every host.
    nros_tests::fixtures::lane::require_platform_in_lane(
        &[nros_tests::matrix::PlatformId::ThreadxLinux],
        "the ThreadX Linux logging image",
    );
    if !threadx_linux::is_threadx_available() {
        nros_tests::unmet!("no ThreadX kernel tree provisioned");
    }
    if !threadx_linux::is_nsos_netx_available() {
        nros_tests::unmet!("nsos-netx not found at packages/drivers/net/nsos-netx/");
    }

    let binary = build_logging_smoke_threadx_linux()
        .require("logging-smoke-threadx-linux - run `just threadx_linux build-fixtures`");

    let mut proc = ManagedProcess::spawn(binary, &[], "logging-smoke-threadx-linux")
        .expect("failed to spawn ThreadX Linux logging smoke fixture");
    let output = proc
        .wait_for_all_output(Duration::from_secs(15))
        .expect("ThreadX Linux logging smoke timed out waiting for output");

    assert_output_contains(&strip_clock(&output), EXPECTED_LINES);
    assert_output_contains(&strip_clock(&output), &[LOGGING_SMOKE_CHILD_RECORD]);
    assert_output_contains(&output, &["Application completed successfully."]);
}

/// Phase 88.15.e — Zephyr `native_sim/native/64` running as a Linux
/// process. The platform's `PlatformLog` impl
/// (`nros-platform-zephyr::nros_platform_log_write`) routes each
/// nros record through Zephyr's `LOG_INF` / `LOG_WRN` / `LOG_ERR`
/// macros. Zephyr's runtime LOG filter blocks `LOG_DBG` records
/// below `CONFIG_LOG_DEFAULT_LEVEL`, so the smoke checks only the
/// four severities that survive the standard logging level.
#[test]
fn logging_smoke_zephyr_native_sim_emits_every_severity() {
    let binary = build_logging_smoke_zephyr_native_sim()
        .require("logging-smoke-zephyr-native-sim — run `just zephyr build-fixtures`");

    let mut child = Command::new(binary)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn native_sim binary");

    // Drain both fds in parallel — Zephyr LOG backend may pick
    // either stream depending on the native_sim console driver.
    use std::io::Read;
    let mut stdout = child.stdout.take().expect("no stdout");
    let mut stderr = child.stderr.take().expect("no stderr");
    let mut output = String::new();
    let start = Instant::now();
    let mut buf = [0u8; 4096];
    let deadline = Duration::from_secs(15);
    while start.elapsed() < deadline {
        if let Ok(Some(_)) = child.try_wait() {
            let _ = stdout.read_to_string(&mut output);
            let _ = stderr.read_to_string(&mut output);
            break;
        }
        if let Ok(n) = stdout.read(&mut buf)
            && n > 0
        {
            nros_tests::capture::append(&mut output, &buf[..n]);
        }
        if let Ok(n) = stderr.read(&mut buf)
            && n > 0
        {
            nros_tests::capture::append(&mut output, &buf[..n]);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();

    // The Zephyr LOG default filter drops DBG records below the
    // configured CONFIG_LOG_DEFAULT_LEVEL, so the platform impl's
    // TRACE / DEBUG -> LOG_DBG mapping doesn't surface unless the
    // user bumps CONFIG_LOG_MAX_LEVEL. Check the four severities
    // that pass the runtime gate.
    assert_output_contains(
        &output,
        &[
            "info payload",
            "warn payload",
            "error payload",
            "fatal payload",
            LOGGING_SMOKE_CHILD_RECORD,
        ],
    );
}

/// #102 H3 — the `linux/rust/logging` EXAMPLE (host process), covering behavior
/// the `logging-smoke-*` bins do not: a runtime threshold RAISE. It fires every
/// severity in round 1, raises the logger level to `Warn`, then fires them again
/// in round 2 — so trace/debug/info must appear for round 1 but be SUPPRESSED for
/// round 2 while warn/error/fatal survive. Proves `Logger::set_level` filters at
/// dispatch time, end-to-end through the real cffi PlatformSink → stderr chain.
#[test]
fn native_rust_logging_example_threshold_raise_filters_round_two() {
    let binary =
        build_native_logging().require("linux/rust/logging — run `just build-test-fixtures`");

    let mut proc = ManagedProcess::spawn(binary, &[], "native-rs-logging")
        .expect("failed to spawn linux/rust/logging example");
    let output = proc
        .wait_for_all_output(Duration::from_secs(15))
        .expect("linux/rust/logging timed out waiting for output");
    // The workspace image's build settings name the platform, which declares
    // `[capabilities] clock`, so its records carry a timestamp (phase-535 W6).
    let output = strip_clock(&output);

    // Round 1 — every severity fires (level = Trace).
    assert_output_contains(
        &output,
        &[
            "[TRACE] demo: round 1",
            "[DEBUG] demo: round 1",
            "[INFO] demo: round 1",
            "[WARN] demo: round 1",
            "[ERROR] demo: round 1",
            "[FATAL] demo: round 1",
            "-- threshold raised to Warn --",
        ],
    );
    // Round 2 — level = Warn: warn/error/fatal survive.
    assert_output_contains(
        &output,
        &[
            "[WARN] demo: round 2",
            "[ERROR] demo: round 2",
            "[FATAL] demo: round 2",
        ],
    );
    // Round 2 — trace/debug/info MUST be filtered out (the point of the demo).
    for suppressed in [
        "[TRACE] demo: round 2",
        "[DEBUG] demo: round 2",
        "[INFO] demo: round 2",
    ] {
        assert!(
            !output.contains(suppressed),
            "round-2 threshold raise to Warn failed to suppress `{suppressed}`:\n{output}"
        );
    }
}

/// RFC-0051 §7c (phase-511) — the cases this file runs are exactly the
/// Runtime cells `matrix::consumer_of` assigns to it. Fixture-free: a cell
/// added, retiered or reassigned without this list moving is a red here.
#[test]
fn cases_bound_to_matrix_cells() {
    use nros_tests::matrix::{
        Consumer, Kind as K, Lang as L, PlatformId as P, Rmw as R, Workload as W,
        assert_consumer_cases,
    };
    assert_consumer_cases(
        Consumer::LoggingSmoke,
        &[
            (P::Linux, L::Rust, R::Zenoh, W::Logging, K::Example),
            (P::QemuBaremetal, L::Rust, R::Zenoh, W::Logging, K::Example),
            (P::FreertosMps2, L::Rust, R::Zenoh, W::Logging, K::Example),
            (P::NuttxArm, L::Rust, R::Zenoh, W::Logging, K::Example),
            (P::ThreadxLinux, L::Rust, R::Zenoh, W::Logging, K::Example),
            (P::ThreadxRiscv64, L::Rust, R::Zenoh, W::Logging, K::Example),
            (
                P::ZephyrNativeSim,
                L::Rust,
                R::Zenoh,
                W::Logging,
                K::Example,
            ),
        ],
    );
}
