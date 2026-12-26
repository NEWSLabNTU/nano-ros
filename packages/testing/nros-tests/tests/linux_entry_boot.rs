//! The canonical Phase 212.N Entry-pkg shape (`nros::main!()` →
//! `<LinuxBoard as BoardEntry>::run`) builds and boots through the
//! BoardEntry lifecycle.
//!
//! `packages/testing/nros-tests/bins/entry-poc/` is a one-package workspace
//! (phase-531 W7 step-3 prep): its node package `src/entry-poc` holds the
//! component, and the image's GENERATED entry (`linux_entry`) writes the
//! one-line `main` the leaf used to carry:
//!
//! ```ignore
//! nros::main!(...);   // → `<LinuxBoard as BoardEntry>::run(...)`
//! ```
//!
//! The **compile** proof is the build of that image as a workspace fixture
//! (`examples/fixtures.toml`, row `linux-rust-zenoh-entry-poc`), built by
//! `build-test-fixtures`. If the `nros::main!()` proc-macro expansion didn't
//! compile, the fixture build fails in the build stage. Both tests here consume
//! the prebuilt artifact rather than running `cargo build` at run time — see
//! issue 0034 and AGENTS.md "No compilation inside tests".
//!
//! The boot test runs the prebuilt binary with no zenoh router present: it must
//! reach `BoardEntry::run`'s setup closure, dispatch into the pkg's
//! `register()`, and surface the upstream `NodeRegister`/`Executor::open`
//! failure verbatim. That error path IS the lifecycle proof — it means the
//! proc-macro emission + `Board::run` path executed end-to-end without a
//! separate `nros generate-rust` step.

use std::process::Command;

#[test]
fn entry_poc_compiles_via_nros_main_macro() -> nros_tests::TestResult<()> {
    let bin = nros_tests::fixtures::build_entry_poc()?;
    assert!(
        bin.exists(),
        "entry-poc fixture binary does not exist: {}",
        bin.display()
    );
    Ok(())
}

#[test]
fn entry_poc_boots_through_board_entry_run() -> nros_tests::TestResult<()> {
    let bin = nros_tests::fixtures::build_entry_poc()?;

    // A generated hosted entry spins until stopped; bound it (issue 1310's
    // `NROS_ENTRY_SPIN_MS`) so a reachable router ends the run instead of
    // holding it open forever. With no router the open fails first, as before.
    let output = Command::new(bin)
        .env("NROS_ENTRY_SPIN_MS", "1")
        .output()
        .expect("spawn entry-poc binary");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let combined = format!("{stdout}{stderr}");

    // Lifecycle proof: `main()` reached `BoardEntry::run`'s setup closure, which
    // dispatched into the pkg's `register()`. Any of three needles proves the
    // proc-macro emission + Board::run path executed end-to-end, independent of
    // whether a zenoh router happened to be reachable on the host:
    //   * `application complete` — connected to a router and ran to completion;
    //   * `Executor::open failed` / `application error: NodeRegister` — no router
    //     reachable, so register() surfaced the upstream failure verbatim.
    // (Router presence is environmental — an orphaned/other-user zenohd must not
    // flip this test, so success is an accepted outcome too.)
    let reached_lifecycle = combined.contains("application complete")
        || combined.contains("Executor::open failed")
        || combined.contains("application error: NodeRegister");
    assert!(
        reached_lifecycle,
        "entry-poc did not reach the BoardEntry::run lifecycle path.\nstdout:\n{stdout}\nstderr:\n{stderr}",
    );
    Ok(())
}

// GitHub #7659 -- a component's `on_shutdown` runs in a GENERATED host image.
// Every such image is built with the board's `census` feature (it is its own
// census producer, issue 1419), which turns on `nros/metadata-mode`, and the
// hook used to be skipped under that feature, so no generated image ever ran
// it. The entry-poc component logs `ENTRY_POC_SHUTDOWN_MARKER` from its
// `on_shutdown`; every way a hosted run ends cleanly must print it: SIGINT,
// SIGTERM (what a service manager sends) and a bounded run's end.
#[rstest::rstest]
#[case::on_sigint(Some(libc::SIGINT))]
#[case::on_sigterm(Some(libc::SIGTERM))]
#[case::at_a_bounded_runs_end(None)]
fn entry_poc_runs_on_shutdown_at_a_clean_stop(
    #[case] signal: Option<libc::c_int>,
) -> nros_tests::TestResult<()> {
    use std::{
        io::Read as _,
        time::{Duration, Instant},
    };

    nros_tests::fixtures::require_zenohd();
    let bin = nros_tests::fixtures::build_entry_poc()?;
    let domain = nros_tests::unique_ros_domain_id();
    let port = 17_600u16 + u16::from(domain);
    let router = nros_tests::fixtures::or_unmet(nros_tests::fixtures::ZenohRouter::start(port));

    let mut cmd = Command::new(bin);
    cmd.env("NROS_LOCATOR", router.locator())
        .env("ROS_DOMAIN_ID", domain.to_string())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    if signal.is_none() {
        cmd.env("NROS_ENTRY_SPIN_MS", "300");
    }
    let mut child = cmd.spawn().expect("spawn entry-poc binary");
    if let Some(sig) = signal {
        // The termination guard is installed before the session opens, so the
        // signal ends the spin whenever it lands after boot starts.
        std::thread::sleep(Duration::from_millis(1500));
        // SAFETY: a termination signal to the child this test started.
        unsafe { libc::kill(child.id() as libc::pid_t, sig) };
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(s) = child.try_wait().expect("wait on entry-poc") {
            break s;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            panic!("entry-poc did not exit within 10 s of its stop");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let mut combined = String::new();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut combined)
        .unwrap();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut combined)
        .unwrap();

    assert!(
        combined.contains(nros_tests::output::ENTRY_COMPLETE_MARKER),
        "entry-poc did not run to a clean stop ({status}), so the shutdown path was never \
         reached.\noutput:\n{combined}"
    );
    assert!(
        combined.contains(nros_tests::output::ENTRY_POC_SHUTDOWN_MARKER),
        "entry-poc stopped cleanly but its component's on_shutdown never ran.\noutput:\n{combined}"
    );
    Ok(())
}
