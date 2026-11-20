//! A NuttX task reads `ROS_DOMAIN_ID` from the environment NSH gave it
//! (phase-581 W10, RFC-0140 D11 and Decision 9).
//!
//! The `nuttx_env_probe` fixture is a NuttX QEMU arm-virt kernel built on the
//! make road in its own kernel tree (`fixtures/nuttx-env-probe/build.sh`): it
//! boots to the NSH prompt, and its one nano-ros builtin, `nros_env_probe`,
//! resolves `ROS_DOMAIN_ID` through nano-ros' run-time reader (`nros-env`,
//! through `<nros/env.h>`) and prints what it got. NSH's `set` writes the
//! shell's environment, and a task NSH starts inherits it, so typing
//!
//! ```text
//! nsh> set ROS_DOMAIN_ID 42      -> nros_env_probe: domain_id=42 (env)
//! nsh> unset ROS_DOMAIN_ID       -> nros_env_probe: domain_id=0 (default)
//! nsh> set ROS_DOMAIN_ID abc     -> nros_env_probe: refused ROS_DOMAIN_ID=abc: ...
//! ```
//!
//! before each run proves the variable reaches the reader, an unset one leaves
//! the default, and a malformed one is refused rather than read as 0.
//!
//! In a lane that holds no nuttx coordinate the fixture resolver lane-skips.
//! A missing kernel, or a QEMU without the `virt` machine, is an
//! `[UNMET PRECONDITION]` red. The fixture is built by
//! `just build-test-fixtures` (its compile-check stage) and by
//! `just nuttx build-fixtures-arm`; the test never compiles anything.

use std::time::Duration;

use nros_tests::{
    fixtures::{RequireFixture, require_compile_check_bin},
    output,
    qemu::{GuestConsole, nuttx_virt_boot, qemu_system_has_machine},
    unmet,
};

/// Cold boot to the first prompt under `-icount shift=auto`.
const BOOT_TIMEOUT: Duration = Duration::from_secs(90);
/// One NSH command and its answer.
const STEP_TIMEOUT: Duration = Duration::from_secs(20);

/// Type `command` and return what the guest printed up to the next prompt.
fn run(console: &mut GuestConsole, command: &str) -> String {
    console
        .send_line(command)
        .unwrap_or_else(|e| panic!("typing `{command}` at NSH: {e}"));
    console
        .wait_for(output::NUTTX_NSH_PROMPT, STEP_TIMEOUT)
        .unwrap_or_else(|e| {
            panic!(
                "no NSH prompt after `{command}` ({e}); QEMU: {}\ntranscript:\n{}",
                console.command_line(),
                console.transcript()
            )
        })
}

/// Run the probe and return its one line.
fn probe(console: &mut GuestConsole) -> String {
    let out = run(console, "nros_env_probe");
    output::parse_nuttx_env_probe(&out)
        .unwrap_or_else(|| {
            panic!(
                "nros_env_probe printed no `{}` line; QEMU: {}\nits output:\n{out}",
                output::NUTTX_ENV_PROBE_PREFIX,
                console.command_line()
            )
        })
        .to_string()
}

#[test]
fn nuttx_nsh_ros_domain_id_from_env() {
    // The lane check comes first, inside the resolver: out of lane, this
    // skips before any probe of the host.
    let kernel =
        require_compile_check_bin("nuttx_env_probe", "nuttx").require("NuttX NSH env-probe kernel");
    let qemu = nros_qemu_ladder::system_exe("arm");
    if !qemu_system_has_machine(&qemu, "virt") {
        unmet!("`{qemu}` with the `virt` machine is not available (`nros setup --tool qemu`)");
    }

    let boot = nuttx_virt_boot(nros_qemu_ladder::Board::NuttxArmVirt, false);
    let mut console = GuestConsole::start(&kernel, &boot)
        .unwrap_or_else(|e| panic!("starting QEMU on {}: {e}", kernel.display()));
    if let Err(e) = console.wait_for(output::NUTTX_NSH_PROMPT, BOOT_TIMEOUT) {
        panic!(
            "the kernel printed no NSH prompt ({e}); QEMU: {}\ntranscript:\n{}",
            console.command_line(),
            console.transcript()
        );
    }

    run(&mut console, "set ROS_DOMAIN_ID 42");
    assert_eq!(
        probe(&mut console),
        output::nuttx_env_probe_env_line(42),
        "ROS_DOMAIN_ID set by NSH did not reach the reader"
    );

    run(&mut console, "unset ROS_DOMAIN_ID");
    assert_eq!(
        probe(&mut console),
        output::nuttx_env_probe_default_line(),
        "with ROS_DOMAIN_ID unset, the reader did not leave the default"
    );

    run(&mut console, "set ROS_DOMAIN_ID abc");
    assert_eq!(
        probe(&mut console),
        output::nuttx_env_probe_refusal_line("abc"),
        "a ROS_DOMAIN_ID that is not a number was not refused"
    );
}
