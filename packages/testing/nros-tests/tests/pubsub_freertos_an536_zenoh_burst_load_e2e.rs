//! A burst under CPU load never silences a zenoh-pico subscriber for good
//! (GitHub #7143).
//!
//! The mps3-an536 FreeRTOS Rust listener (QEMU, user-mode network) subscribes
//! to `/chatter` through the test router. A stock rclpy publisher on the host
//! (KEEP_LAST, so its samples are drop-mode on the router) sends, each cycle,
//! [`BURST`] samples back to back and then [`STEADY_S`] seconds at
//! [`STEADY_HZ`], tagging each `c<cycle>-<b|s>-<n>`. Every CPU of the host is
//! kept busy meanwhile, which is what made the router miss its drop deadline.
//!
//! The listener's ring is shallow, so a burst is expected to lose samples.
//! What must hold is that every cycle's STEADY phase still reaches it. With
//! `rmw_zenohd`'s default 1 ms drop deadline the router dropped a sample
//! toward the guest's session and then stopped writing to it for good: the
//! keep-alives went on, the session stayed open, and the guest heard nothing
//! from that cycle on. It did so in every loaded run measured (rmw_zenoh 0.1.9
//! and 0.1.11). The router the harness starts carries the shared router config
//! (`nros_zenoh_session_config::router_overrides`, a 200 ms deadline), and with
//! it every cycle arrived.
//!
//! The guest prints one line per sample, so its console is drained while the
//! publisher runs: an unread console pipe fills by the fifth cycle, QEMU then
//! blocks on the guest's UART and the listener stalls in its print, which
//! fails this cell exactly as the router's wedge does.
//!
//! Negative control (run by hand, 2026-12-20): with
//! `transport/link/tx/queue/congestion_control/drop/wait_before_drop=1000`
//! appended to the router's `ZENOH_CONFIG_OVERRIDE` in
//! `fixtures::zenohd_router` (the entries after the shared list win), this
//! cell failed 2 of 2 runs, losing cycles 2-7 and then all 8. The shared
//! 200 ms deadline passed 2 of 2.
//!
//! A live-peer cell: it needs ROS 2 with `rmw_zenoh_cpp`, QEMU and the
//! FreeRTOS fixture, and it saturates the host for about a minute.

use std::{
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use nros_tests::{
    fixtures::{
        ManagedProcess, QemuProcess, RequireFixture, ZenohRouter,
        build_freertos_rust_an536_listener, freertos, is_qemu_available, or_unmet,
    },
    matrix::PlatformId,
    ros2::{DEFAULT_ROS_DISTRO, require_ros2, ros2_env_setup_with_locator},
    unmet, wait_for_port,
};

/// Samples each burst sends back to back.
const BURST: u32 = 200;
/// The steady phase after each burst.
const STEADY_HZ: u32 = 100;
const STEADY_S: u32 = 5;
/// Cycles of burst + steady. The wedge came within the first few cycles of
/// every loaded run.
const CYCLES: u32 = 8;

/// The host publisher: [`CYCLES`] x ([`BURST`] back to back, then
/// [`STEADY_S`] s at [`STEADY_HZ`]), KEEP_LAST depth 10.
fn burst_publisher_script() -> String {
    format!(
        "import rclpy, time\n\
         from std_msgs.msg import String\n\
         rclpy.init()\n\
         n = rclpy.create_node('nros_burst_load_pub')\n\
         p = n.create_publisher(String, '/chatter', 10)\n\
         time.sleep(3.0)\n\
         for c in range({CYCLES}):\n\
         \x20   for i in range({BURST}):\n\
         \x20       p.publish(String(data='c%d-b-%d' % (c, i)))\n\
         \x20   end = time.monotonic() + {STEADY_S}\n\
         \x20   i = 0\n\
         \x20   while time.monotonic() < end:\n\
         \x20       p.publish(String(data='c%d-s-%d' % (c, i)))\n\
         \x20       i += 1\n\
         \x20       time.sleep(1.0 / {STEADY_HZ})\n\
         \x20   print('cycle %d done' % c, flush=True)\n\
         print('publisher done', flush=True)\n"
    )
}

/// One busy loop per CPU, killed on drop.
struct Load(Vec<Child>);

impl Load {
    fn every_cpu() -> Self {
        let n = std::thread::available_parallelism().map_or(4, |n| n.get());
        let children = (0..n)
            .map(|_| {
                Command::new("sh")
                    .args(["-c", "while :; do :; done"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .expect("spawn a busy loop")
            })
            .collect();
        Self(children)
    }
}

impl Drop for Load {
    fn drop(&mut self) {
        for c in &mut self.0 {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

/// Cycles whose steady phase reached the listener at least once.
fn steady_cycles_heard(console: &str) -> Vec<u32> {
    let mut cycles: Vec<u32> = console
        .lines()
        .filter_map(|l| {
            l.split_once(nros_tests::output::LISTENER_LOG_PREFIX)
                .map(|(_, r)| r)
        })
        .filter_map(|r| r.trim_start().strip_prefix("[c"))
        .filter_map(|r| {
            let (cycle, rest) = r.split_once('-')?;
            rest.starts_with("s-").then(|| cycle.parse().ok())?
        })
        .collect();
    cycles.sort_unstable();
    cycles.dedup();
    cycles
}

#[test]
fn an536_zenoh_listener_hears_every_cycle_after_bursts_under_load() {
    nros_tests::fixtures::lane::require_platform_in_lane(
        &[PlatformId::FreertosMps2],
        "the mps3-an536 zenoh burst-under-load cell",
    );
    require_ros2();
    if !freertos::is_freertos_available() {
        unmet!(
            "no FreeRTOS kernel tree provisioned — run `just freertos setup`, or set FREERTOS_DIR"
        );
    }
    if !freertos::is_lwip_available() {
        unmet!("no lwIP tree provisioned — run `just freertos setup`, or set LWIP_DIR");
    }
    if !freertos::is_arm_gcc_available() {
        unmet!("arm-none-eabi-gcc not found — `nros setup --tool arm-none-eabi-gcc`");
    }
    if !is_qemu_available() {
        unmet!("qemu-system-arm not found");
    }
    let listener = build_freertos_rust_an536_listener().require("mps3-an536 Rust listener");
    let port = nros_tests::alloc::FREERTOS_AN536_PUBSUB_PORT;
    let _router = or_unmet(ZenohRouter::start_slirp(port));
    assert!(
        wait_for_port(port, Duration::from_secs(5)),
        "zenohd not reachable on the AN536 pub/sub port {port}"
    );

    let mut guest = QemuProcess::start_mps3_an536_user(listener).expect("spawn the AN536 listener");
    let boot = guest.collect_until(
        nros_tests::output::LISTENER_READY_MARKER,
        Duration::from_secs(60),
    );
    assert!(
        boot.contains(nros_tests::output::LISTENER_READY_MARKER),
        "the AN536 listener never subscribed.\n{boot}"
    );

    let (setup, _config) =
        ros2_env_setup_with_locator(DEFAULT_ROS_DISTRO, &format!("tcp/127.0.0.1:{port}"));
    let mut pub_cmd = Command::new("bash");
    pub_cmd.args(["-c"]).arg(format!(
        "{setup} && exec python3 -c \"$NROS_BURST_PUB\" < /dev/null"
    ));
    pub_cmd.env("NROS_BURST_PUB", burst_publisher_script());

    let load = Load::every_cpu();
    let mut publisher = ManagedProcess::spawn_command(pub_cmd, "an536-burst-load-pub")
        .expect("spawn the rclpy burst publisher");
    let budget = Duration::from_secs(u64::from(CYCLES * (STEADY_S + 10) + 30));
    // The guest prints a line per sample, about 130 KB by the fifth cycle. Its
    // console is a pipe: left unread while the publisher runs, it fills, QEMU
    // blocks writing the guest's UART, and the listener stalls in its print --
    // which reads exactly like a router that stopped delivering. So the console
    // is drained the whole time, without stopping the guest.
    let pumping = AtomicBool::new(true);
    let (published, mut console) = std::thread::scope(|s| {
        let pump = s.spawn(|| {
            let mut seen = String::new();
            while pumping.load(Ordering::Relaxed) {
                seen.push_str(&guest.read_pending());
                std::thread::sleep(Duration::from_millis(50));
            }
            seen
        });
        let published = publisher.collect_until("publisher done", budget);
        pumping.store(false, Ordering::Relaxed);
        (published, pump.join().expect("the console pump"))
    });
    drop(load);
    // The last cycle's steady samples are still in flight when the publisher
    // ends; give the guest a moment to print them.
    const SENTINEL: &str = "\u{1}nros-hold-sentinel";
    console.push_str(&guest.collect_until(SENTINEL, Duration::from_secs(3)));
    let cmdline = guest.command_line().to_string();
    guest.kill();
    publisher.kill();

    let done = published.matches("cycle ").count() as u32;
    assert_eq!(
        done, CYCLES,
        "the host publisher finished {done} of {CYCLES} cycles.\n--- publisher ---\n{published}"
    );
    let heard = steady_cycles_heard(&console);
    let missing: Vec<u32> = (0..CYCLES).filter(|c| !heard.contains(c)).collect();
    assert!(
        missing.is_empty(),
        "under load, cycle(s) {missing:?} of {CYCLES} never reached the AN536 listener after \
         their burst: the router stopped writing to the guest's session (GitHub #7143). The \
         router this harness starts should carry the shared drop deadline \
         (`nros_zenoh_session_config::router_overrides`).\nqemu: {cmdline}\n\
         --- guest console ---\n{console}\n--- publisher ---\n{published}"
    );
    eprintln!("burst under load: every one of {CYCLES} cycles reached the AN536 listener");
}

/// Binds this binary's case to its `interop::CELLS` row.
#[test]
fn cases_bound_to_interop_cells() {
    #[allow(unused_imports)]
    use nros_tests::matrix::{Lang::*, PlatformId::*, Rmw::*, Workload::*};
    nros_tests::interop::assert_test_bound(
        "pubsub_freertos_an536_zenoh_burst_load_e2e",
        &[(FreertosMps2, Rust, Zenoh, EntryPubsub)],
    );
}
