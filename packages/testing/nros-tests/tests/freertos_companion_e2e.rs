//! E2E companion frames on a FreeRTOS image: a refused frame and a judged one
//! each reach the image-wide fault hook.
//!
//! The image is the `safety` workspace's `freertos_companion` (QEMU
//! MPS2-AN385, zenoh over slirp). Its companion table comes from the contract
//! (`companion.contract.yaml`, Data ID 0x0101 on /chatter) and the freertos
//! realization (`companion.system.freertos.yaml`); no source names a Data ID.
//! Its Rust node installs the fault hook, which prints one `[E2E-SINK]` line
//! per frame that is not valid.
//!
//! The host `e2e-fault-talker companion` stands in for a stock ROS 2 publisher
//! with the companion library: it breaks the frames for data 10, 12, 14 and 16
//! four ways and sends frame 17 again, byte for byte, as data 18.
// GitHub #7719.

use nros_tests::{
    alloc::port_of,
    fixtures::{
        ManagedProcess, QemuProcess, RequireFixture, ZenohRouter,
        build_freertos_workspace_companion_entry, build_native_e2e_fault_talker, is_qemu_available,
        require_zenohd,
    },
    matrix::{Lang, PlatformId, Workload},
    output::SAFETY_LISTENER_READY_MARKER,
};
use std::time::Duration;

/// The router port the image bakes (`[image.freertos_companion] locator` in
/// the workspace's `system.toml`).
const PORT: u16 = port_of(PlatformId::FreertosMps2, Lang::Mixed, Workload::Safety);

#[test]
fn a_freertos_image_reports_refused_and_judged_companion_frames_to_its_hook() {
    nros_tests::fixtures::lane::require_platform_in_lane(
        &[PlatformId::FreertosMps2],
        "the FreeRTOS companion image",
    );
    if !is_qemu_available() {
        nros_tests::unmet!("qemu-system-arm not available");
    }
    require_zenohd();
    let image = build_freertos_workspace_companion_entry()
        .require("the freertos_companion image (workspace-safety-companion-freertos)");
    let talker = build_native_e2e_fault_talker().require("e2e fault talker");

    let _router = nros_tests::fixtures::or_unmet(ZenohRouter::start_slirp(PORT));
    let mut qemu = QemuProcess::start_mps2_an385_networked(image)
        .expect("start QEMU for the freertos_companion image");
    let boot = qemu.collect_until(SAFETY_LISTENER_READY_MARKER, Duration::from_secs(60));
    assert!(
        boot.contains(SAFETY_LISTENER_READY_MARKER),
        "the image's companion subscription was never created:\n{boot}"
    );

    let mut talker_cmd = std::process::Command::new(talker);
    talker_cmd
        .arg("companion")
        .env("NROS_LOCATOR", format!("tcp/127.0.0.1:{PORT}"))
        .env("RUST_LOG", "info");
    let _talker = ManagedProcess::spawn_image(talker_cmd, "e2e-companion-talker")
        .expect("start the companion talker");

    let output = qemu.collect_until(
        "[E2E-SINK] topic=/chatter data_id=257 judged",
        Duration::from_secs(90),
    );
    let sink: Vec<&str> = output
        .lines()
        .filter_map(|l| l.find("[E2E-SINK]").map(|i| l[i..].trim()))
        .collect();
    let refused = |reason: &str| {
        sink.iter().any(|l| {
            l.starts_with("[E2E-SINK] topic=/chatter data_id=257 refused") && l.contains(reason)
        })
    };
    assert!(
        refused("reason=ShortHeader { received: 5 }"),
        "the cut frame reached the hook as refused:\n{output}"
    );
    assert!(
        refused("reason=CrcMismatch"),
        "the corrupted frame reached the hook as refused:\n{output}"
    );
    // The Data ID the image checks is the contract's (0x0101): a frame for
    // another interface is refused against it.
    assert!(
        refused("reason=WrongDataId { carried: 258, expected: 257 }"),
        "the frame for another interface reached the hook as refused against the \
         contract's Data ID:\n{output}"
    );
    assert!(
        sink.contains(
            &"[E2E-SINK] topic=/chatter data_id=257 judged lost=0 repeated=true late=false \
              publisher_changed=false withheld=false reported=5"
        ),
        "the replay of frame 17 reached the hook once as judged repeated, after the four \
         refusals:\n{output}"
    );
}
