//! FreeRTOS POSIX simulator end-to-end tests (phase-370 W3).
//!
//! The freertos family's first runtime lane with no emulator behind it. The
//! image is a host process running the FreeRTOS kernel's `ThirdParty/GCC/Posix`
//! port: tasks are pthreads, the tick is a host timer signal, and the network
//! stack is the HOST's — so the RMW is the same host CycloneDDS the native
//! cells use, and the whole cell costs a process spawn.
//!
//! Issue 2342 (phase-546) added the board's zenoh image: the same pair over
//! zenoh-pico's FreeRTOS host-socket arm, with a router this file starts on the
//! image's baked port.
//!
//! The board's Rust road (phase-581 W18) is the rust workspace's pair over
//! zenoh: a delivery case like the C one, and a case that boots it with the
//! identity variables set and unset, which is the lasting evidence that the
//! environment rung reaches a FreeRTOS Rust entry (`host_connect_facts.rs`
//! asks the same of `linux`).
//!
//! # Why these cells are not in `entry_e2e.rs`
//!
//! That file owns the RTOS `EntryPubsub` subset, and every cell in it is
//! ZENOH: it starts a `ZenohRouter` on the cell's port and dials a
//! `tcp/127.0.0.1:<port>` observer. CycloneDDS needs no router and has no
//! locator, so those two steps have nothing to do here. `consumer_of`
//! therefore leaves these cells unclaimed, which its own doc comment names as
//! the shape for "covered by a platform-e2e file".
//!
//! # What is asserted
//!
//! The bringup's default launch places a talker and a listener in ONE image, so
//! delivery is observable from the image's own output without a peer: the
//! listener's line proves a sample crossed a real CycloneDDS writer and reader
//! while running on FreeRTOS tasks. Both bounds are checked — the listener must
//! print, and it must print AFTER the talker, which is what distinguishes
//! delivery from a listener that logged its own startup.
//!
//! Prerequisites: `FREERTOS_DIR` (the kernel source). Deliberately NOT lwIP,
//! `arm-none-eabi-gcc`, or QEMU — that this lane needs none of the three is the
//! point of the board.
//!
//! Run with: `cargo nextest run -p nros-tests --test freertos_posix`

use nros_tests::{
    alloc::{domain_of, port_of},
    fixtures::{
        ManagedProcess, RequireFixture, ZenohRouter, build_freertos_posix_workspace_c_entry,
        build_freertos_posix_workspace_c_zenoh_entry, build_freertos_posix_workspace_cpp_entry,
        build_freertos_posix_workspace_rust_entry, freertos,
    },
    matrix::{Lang, PlatformId, Workload},
    output::{BOOT_CONFIG_LINE, LISTENER_LOG_PREFIX, TALKER_PAYLOAD_PREFIX},
};
use std::{path::PathBuf, process::Command, time::Duration};

/// Bounded spin so the image exits on its own rather than running until the
/// harness kills it — the same knob the ThreadX host sim takes in `entry_e2e`.
const SPIN_MS: &str = "8000";
const WINDOW: Duration = Duration::from_secs(30);

fn require_freertos() {
    // Issue 1900 — the lane first: a lane selecting no FreeRTOS POSIX
    // coordinate deselects these tests before the kernel-tree probe.
    nros_tests::fixtures::lane::require_platform_in_lane(
        &[PlatformId::FreertosPosix],
        "a FreeRTOS POSIX workspace entry",
    );
    if !freertos::is_freertos_available() {
        nros_tests::unmet!(
            "no FreeRTOS kernel tree provisioned — run `just freertos setup`, or set FREERTOS_DIR"
        );
    }
}

/// Boot the image and return everything it wrote.
///
/// Each cell gets its OWN DDS domain, from the matrix allocator that every
/// other cyclone pair uses (`domain_of(platform, lang, workload)`; CLAUDE.md:
/// "Cyclone fixture pairs bake distinct domains for parallel SPDP"). Without
/// it the C and C++ images sit on the default domain together, and since both
/// carry a talker AND a listener, each hears the other: the C listener can
/// print before its own talker does, and the ordering assertion below — the
/// part that makes this evidence of DELIVERY rather than of a startup log —
/// fails. It reproduced exactly that way, passing solo and failing in a pair.
///
/// `ROS_DOMAIN_ID` is the right knob because this image is a HOST process; the
/// hosted rung of the domain ladder reads it (`nros-c/src/support.rs`, #206).
fn run_entry(entry: &PathBuf, domain: u8, label: &str) -> String {
    let mut cmd = Command::new(entry);
    cmd.env("ROS_DOMAIN_ID", domain.to_string());
    cmd.env("NROS_ENTRY_SPIN_MS", SPIN_MS);
    let mut proc = ManagedProcess::spawn_image(cmd, label)
        .unwrap_or_else(|e| panic!("spawn the {label} image at {}: {e}", entry.display()));
    // stdout AND stderr: the board's assert and abort reports go to stderr.
    let out = proc
        .wait_for_all_output(WINDOW)
        .unwrap_or_else(|e| panic!("{label} produced no output within {WINDOW:?}: {e}"));
    // Issue 1769 — a host library's thread entering heap_3's scheduler bracket
    // killed this image on a FreeRTOS assert in 5 runs of 10, often AFTER the
    // listener had already printed. Delivery alone cannot see that, so the
    // image must also end cleanly.
    assert!(
        !out.contains(nros_tests::output::FREERTOS_ASSERT_FAILED),
        "{label}: a FreeRTOS assert fired (issue 1769):\n{out}"
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let status = loop {
        match proc.handle_mut().try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            _ => break None,
        }
    };
    if let Some(status) = status {
        assert!(
            status.success(),
            "{label}: the image ended with {status} (issue 1769):\n{out}"
        );
    }
    out
}

/// Assert the image delivered: the listener printed, and it printed after the
/// talker did.
///
/// Ordering is asserted rather than just presence because a listener line on
/// its own does not separate "a sample arrived" from "the listener logged
/// something at startup". Greps go through `nros_tests::output` constants, never
/// literals — the example banners get slimmed and a literal here would make a
/// green test into a timeout nobody could read (CLAUDE.md).
/// What the environment looked like, for a failure that does not reproduce.
///
/// issue 0737 reported both cells publishing and delivering nothing, on a tree
/// where they pass here — bare, under saturating load, and through the lane
/// recipe. An unreproducible red costs a second investigation unless the first
/// one leaves its evidence behind, so a failure prints the inputs that could
/// differ between hosts rather than only the output that did.
fn env_report(domain: u8) -> String {
    let show = |k: &str| std::env::var(k).unwrap_or_else(|_| "<unset>".into());
    format!(
        "  domain asked for (ROS_DOMAIN_ID)       : {domain}\n\
           ambient ROS_DOMAIN_ID                  : {}\n\
           ambient CYCLONEDDS_URI                 : {}\n\
           ambient RMW_IMPLEMENTATION             : {}\n\
         Both nodes live in ONE participant in this image, so delivery needs no\n\
         network — a total absence of a listener line points at the participant or\n\
         the domain, not the transport (issue 0737).",
        show("ROS_DOMAIN_ID"),
        show("CYCLONEDDS_URI"),
        show("RMW_IMPLEMENTATION"),
    )
}

fn assert_delivered(
    out: &str,
    talker_marker: &str,
    listener_marker: &str,
    domain: u8,
    label: &str,
) {
    let env = env_report(domain);
    let talked = out.find(talker_marker).unwrap_or_else(|| {
        panic!("{label}: no `{talker_marker}` line — the talker never published.\n{env}\n{out}")
    });
    let heard = out.find(listener_marker).unwrap_or_else(|| {
        panic!("{label}: no `{listener_marker}` line — nothing was delivered.\n{out}")
    });
    assert!(
        heard > talked,
        "{label}: the listener's first `{listener_marker}` precedes the talker's \
         first `{talker_marker}`, so it is not evidence of delivery.\n{env}\n{out}"
    );
}

#[test]
fn freertos_posix_c_entry_delivers_over_cyclonedds() {
    require_freertos();
    let entry = build_freertos_posix_workspace_c_entry().unwrap_or_else(|e| {
        nros_tests::unmet!(
            "freertos-posix C workspace entry not built \
             (just freertos build-fixtures): {e:?}"
        )
    });
    let domain = domain_of(PlatformId::FreertosPosix, Lang::C, Workload::EntryPubsub);
    // Issue 2221 — hold the baked domain so a native test steps past it.
    let _domain = nros_tests::hold_baked_domain(domain);
    let out = run_entry(&entry.to_path_buf(), domain, "freertos-posix-c");
    // The workspace pair is the ROS 2 tutorial pair (phase-535, RFC-0122
    // option B).
    assert_delivered(
        &out,
        TALKER_PAYLOAD_PREFIX,
        LISTENER_LOG_PREFIX,
        domain,
        "freertos-posix-c",
    );
}

#[test]
fn freertos_posix_cpp_entry_delivers_over_cyclonedds() {
    require_freertos();
    let entry = build_freertos_posix_workspace_cpp_entry().unwrap_or_else(|e| {
        nros_tests::unmet!(
            "freertos-posix C++ workspace entry not built \
             (just freertos build-fixtures): {e:?}"
        )
    });
    let domain = domain_of(PlatformId::FreertosPosix, Lang::Cpp, Workload::EntryPubsub);
    // Issue 2221 — hold the baked domain so a native test steps past it.
    let _domain = nros_tests::hold_baked_domain(domain);
    let out = run_entry(&entry.to_path_buf(), domain, "freertos-posix-cpp");
    assert_delivered(
        &out,
        TALKER_PAYLOAD_PREFIX,
        LISTENER_LOG_PREFIX,
        domain,
        "freertos-posix-cpp",
    );
}

/// issue 2342 (phase-546) — the same in-image talker/listener pair over ZENOH,
/// through zenoh-pico's FreeRTOS host-socket arm. Zenoh routes through a
/// router, so the cell starts one on the port the image bakes
/// (`tcp/127.0.0.1:<port_of>`, its `system.toml`); the listener line after the
/// talker's is then a sample that left the image over a host socket, crossed
/// the router and came back, with the read and the app on FreeRTOS tasks.
#[test]
fn freertos_posix_c_entry_delivers_over_zenoh() {
    require_freertos();
    let entry = build_freertos_posix_workspace_c_zenoh_entry()
        .require("freertos-posix C zenoh workspace entry (just freertos build-fixtures)");
    let port = port_of(PlatformId::FreertosPosix, Lang::C, Workload::EntryPubsub);
    // Bound to `_router`, not `_`: dropping the guard kills the router.
    let _router = ZenohRouter::start_on("127.0.0.1", port)
        .unwrap_or_else(|e| nros_tests::unmet!("zenohd failed to start on {port}: {e}"));
    let domain = domain_of(PlatformId::FreertosPosix, Lang::C, Workload::EntryPubsub);
    let out = run_entry(&entry.to_path_buf(), domain, "freertos-posix-c-zenoh");
    assert_delivered(
        &out,
        TALKER_PAYLOAD_PREFIX,
        LISTENER_LOG_PREFIX,
        domain,
        "freertos-posix-c-zenoh",
    );
}

/// The board's Rust road over zenoh: the rust workspace's in-image pair, the
/// listener's line after the talker's, through a router on the baked port.
#[test]
fn freertos_posix_rust_entry_delivers_over_zenoh() {
    require_freertos();
    let entry = build_freertos_posix_workspace_rust_entry()
        .require("freertos-posix Rust workspace entry (just freertos build-fixtures)");
    let port = port_of(PlatformId::FreertosPosix, Lang::Rust, Workload::EntryPubsub);
    // Bound to `_router`, not `_`: dropping the guard kills the router.
    let _router = ZenohRouter::start_on("127.0.0.1", port)
        .unwrap_or_else(|e| nros_tests::unmet!("zenohd failed to start on {port}: {e}"));
    let domain = domain_of(PlatformId::FreertosPosix, Lang::Rust, Workload::EntryPubsub);
    // A Rust entry has no bounded spin (`NROS_ENTRY_SPIN_MS` is the C and C++
    // entries'), so it is read up to its first listener line and then dropped,
    // which kills it; `run_entry`'s clean-exit check does not apply.
    let mut cmd = Command::new(entry);
    cmd.env("ROS_DOMAIN_ID", domain.to_string());
    let label = "freertos-posix-rust-zenoh";
    let mut proc = ManagedProcess::spawn_image(cmd, label)
        .unwrap_or_else(|e| panic!("spawn the {label} image at {}: {e}", entry.display()));
    let out = proc
        .wait_for_output_pattern(LISTENER_LOG_PREFIX, WINDOW)
        .unwrap_or_else(|e| panic!("{label}: nothing was delivered: {e}"));
    assert!(
        !out.contains(nros_tests::output::FREERTOS_ASSERT_FAILED),
        "{label}: a FreeRTOS assert fired (issue 1769):\n{out}"
    );
    assert_delivered(
        &out,
        TALKER_PAYLOAD_PREFIX,
        LISTENER_LOG_PREFIX,
        domain,
        "freertos-posix-rust-zenoh",
    );
}

/// One boot, read up to its `boot config:` line: (domain, its source,
/// locator, its source), plus everything printed by then.
fn boot_config(
    entry: &std::path::Path,
    env: Option<(&str, &str)>,
    label: &str,
) -> (String, String, String, String, String) {
    let mut cmd = Command::new(entry);
    match env {
        Some((domain, locator)) => {
            cmd.env("ROS_DOMAIN_ID", domain)
                .env("NROS_LOCATOR", locator);
        }
        None => {
            cmd.env_remove("ROS_DOMAIN_ID").env_remove("NROS_LOCATOR");
        }
    }
    cmd.env("NROS_ENTRY_SPIN_MS", "500");
    let mut proc = ManagedProcess::spawn_image(cmd, label)
        .unwrap_or_else(|e| panic!("spawn the {label} image at {}: {e}", entry.display()));
    // No router on purpose: the boot line prints before the session opens,
    // and the open's refusal then names the locator the transport dialed.
    let out = proc
        .wait_for_all_output(Duration::from_secs(20))
        .unwrap_or_else(|e| panic!("{label} produced no output: {e}"));
    let line = out
        .lines()
        .find(|l| l.contains(BOOT_CONFIG_LINE))
        .unwrap_or_else(|| panic!("{label}: no `{BOOT_CONFIG_LINE}` line in:\n{out}"));
    // `boot config: domain <n> (<src>), locator <l> (<src>), rmw …`
    let rest = &line[line.find(BOOT_CONFIG_LINE).unwrap() + BOOT_CONFIG_LINE.len()..];
    let mut parts = rest.split(", ");
    let mut pair = |what: &str| -> (String, String) {
        let p = parts
            .next()
            .unwrap_or_else(|| panic!("{label}: no {what} in {line:?}"));
        let p = p.strip_prefix(what).unwrap_or(p);
        let (v, src) = p
            .rsplit_once(" (")
            .unwrap_or_else(|| panic!("{label}: no source on {what} in {line:?}"));
        (v.trim().to_string(), src.trim_end_matches(')').to_string())
    };
    let (d, d_src) = pair("");
    let (l, l_src) = pair("locator ");
    (d, d_src, l, l_src, out)
}

/// The identity rows over the environment on this board's Rust road: unset,
/// the image's baked domain and locator; set, the environment's, and the
/// transport dials the environment's locator (W12 section 6, now a test).
#[test]
fn freertos_posix_rust_entry_takes_its_connect_facts_from_the_environment() {
    require_freertos();
    let entry = build_freertos_posix_workspace_rust_entry()
        .require("freertos-posix Rust workspace entry (just freertos build-fixtures)");
    let baked = format!(
        "tcp/127.0.0.1:{}",
        port_of(PlatformId::FreertosPosix, Lang::Rust, Workload::EntryPubsub)
    );

    let (d, d_src, l, l_src, out) = boot_config(entry, None, "freertos-posix-rust-unset");
    assert_eq!(
        d_src, "baked",
        "unset: domain {d} should be the baked one:\n{out}"
    );
    assert_eq!(
        (l.as_str(), l_src.as_str()),
        (baked.as_str(), "baked"),
        "unset: the locator should be the baked one:\n{out}"
    );

    // A port nothing listens on, so the refusal names what was dialed.
    let env_domain = if d == "7" { "8" } else { "7" };
    let env_locator = "tcp/127.0.0.1:19";
    let (d, d_src, l, l_src, out) = boot_config(
        entry,
        Some((env_domain, env_locator)),
        "freertos-posix-rust-env",
    );
    assert_eq!(
        (d.as_str(), d_src.as_str()),
        (env_domain, "env"),
        "set: ROS_DOMAIN_ID should win:\n{out}"
    );
    assert_eq!(
        (l.as_str(), l_src.as_str()),
        (env_locator, "env"),
        "set: NROS_LOCATOR should win:\n{out}"
    );
    let after_boot = &out[out.find(BOOT_CONFIG_LINE).unwrap()..];
    assert!(
        after_boot.contains(env_locator) && !after_boot.contains(&baked),
        "set: the session should dial {env_locator}, never the baked {baked}:\n{out}"
    );
}

/// RFC-0051 §7c (phase-510 W3) — the cases this file runs are exactly the
/// Runtime cells `matrix::consumer_of` assigns to it. Fixture-free: a cell
/// added, retiered or reassigned without this list moving is a red here.
#[test]
fn cases_bound_to_matrix_cells() {
    use nros_tests::matrix::{
        Consumer, Kind as K, Lang as L, PlatformId as P, Rmw as R, Workload as W,
        assert_consumer_cases,
    };
    assert_consumer_cases(
        Consumer::FreertosPosix,
        &[
            (
                P::FreertosPosix,
                L::C,
                R::Cyclonedds,
                W::EntryPubsub,
                K::Workspace,
            ),
            (
                P::FreertosPosix,
                L::Cpp,
                R::Cyclonedds,
                W::EntryPubsub,
                K::Workspace,
            ),
            (
                P::FreertosPosix,
                L::C,
                R::Zenoh,
                W::EntryPubsub,
                K::Workspace,
            ),
            (
                P::FreertosPosix,
                L::Rust,
                R::Zenoh,
                W::EntryPubsub,
                K::Workspace,
            ),
        ],
    );
}
