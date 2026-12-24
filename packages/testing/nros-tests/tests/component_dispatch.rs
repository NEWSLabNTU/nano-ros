//! Phase 212.N.7 / 258 — component dispatch path integration.
//!
//! The Node-pkg-facing owned-spin entry point is `<pkg>::register(&mut
//! RuntimeCtx)`, emitted by `nros::node!()`. Phase 258 (Track 2) routed that
//! wrapper through the uniform `install_node_typed` seam: it reads the executor
//! handle from `RuntimeCtx::runtime.executor_handle()` and enrolls the
//! component into the executor's tick registry (the same seam the C/C++ typed
//! entries use), replacing the retired four-fn-ptr ~~`register_dispatch_slot_dyn`~~
//! bridge.
//!
//! This test covers that path end-to-end (callback fires + the publisher
//! resolver routes the dispatched publish): build a real `ExecutorNodeRuntime`,
//! wrap it in a `RuntimeCtx`, invoke the macro-emitted `register(runtime)`
//! wrapper, then spin.

#![cfg(feature = "component-runtime-test")]

use nros_rmw_zenoh as _;

use std::{
    sync::atomic::{AtomicU32, Ordering},
    time::Duration,
};

use nros::{
    __macro::ExecutorNodeRuntime, Callback, CallbackCtx, CdrReader, CdrWriter, Component,
    DeclarativeNode, DeserError, Deserialize, ExecutableNode, Executor, ExecutorConfig,
    NodeContext, NodeOptions, NodeResult, SerError, Serialize, TickCtx,
};
use nros_platform::RuntimeCtx;
use nros_tests::fixtures::{ZenohRouter, require_zenohd, zenohd_unique};
use rstest::rstest;

// =============================================================================
// Test message
// =============================================================================

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct TestMsg {
    data: i32,
}
impl Serialize for TestMsg {
    fn serialize(&self, w: &mut CdrWriter) -> Result<(), SerError> {
        w.write_i32(self.data)
    }
}
impl Deserialize for TestMsg {
    fn deserialize(r: &mut CdrReader) -> Result<Self, DeserError> {
        Ok(Self {
            data: r.read_i32()?,
        })
    }
}
impl nros::RosMessage for TestMsg {
    const TYPE_NAME: &'static str = "test_msgs::msg::dds_::TestMsg_";
    const TYPE_HASH: &'static str =
        "RIHS01_0000000000000000000000000000000000000000000000000000000000000000";
}

// =============================================================================
// Talker — one publisher + one 50 ms timer. The dispatched
// `on_callback` body mutates a shared counter and publishes through
// `CallbackCtx::publish` so we exercise both the state-erasure path
// AND the per-cell publisher resolver.
// =============================================================================

static TALKER_FIRES: AtomicU32 = AtomicU32::new(0);
static TALKER_PUB_ERRORS: AtomicU32 = AtomicU32::new(0);
/// Issue 1865 — callbacks handed in through `dispatch_callback`, the entry the
/// RTIC dispatch task forwards a signaled callback to.
static TALKER_SIGNALED: AtomicU32 = AtomicU32::new(0);

struct Talker;
impl Component for Talker {
    const NAME: &'static str = "m5a4_talker";

    // issue 0857 — the cell registries this class fills, exactly: (publishers,
    // service servers, service clients, action clients, action servers). Undeclared
    // means `NROS_RUNTIME_MAX_CELL_ENTITIES` per kind, in `.bss`, twice over.
    const ENTITY_BOUNDS: nros::EntityBounds = nros::EntityBounds::exact(1, 0, 0, 0, 0);

    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("m5a4_talker_node"))?;
        let _p = node.create_publisher_for_topic::<TestMsg>("/m5a4_chatter")?;
        let _t =
            node.create_timer_for_callback_name("on_tick", nros::TimerDuration::from_millis(50))?;
        Ok(())
    }
}
impl ExecutableNode for Talker {
    type State = i32;
    fn init() -> Self::State {
        0
    }
    fn on_callback(state: &mut i32, cb: Callback<'_>, ctx: &mut CallbackCtx<'_>) {
        if cb.as_str() == "on_tick" {
            let msg = TestMsg { data: *state };
            let r = ctx.publish_to_topic::<TestMsg, 64>("/m5a4_chatter", &msg);
            TALKER_FIRES.fetch_add(1, Ordering::SeqCst);
            if r.is_err() {
                TALKER_PUB_ERRORS.fetch_add(1, Ordering::SeqCst);
            }
            *state += 1;
        } else if cb.as_str() == "on_signal" {
            TALKER_SIGNALED.fetch_add(1, Ordering::SeqCst);
        }
    }
    fn tick(_state: &mut Self::State, _ctx: &mut TickCtx<'_>) {}
    // phase-521 W6 — no tick work, so the entry may park past 10 ms.
    const HAS_TICK: bool = false;
}

// Phase 212.N.7 step-3.4 — the macro emits a single `pub fn register`
// wrapper at this file's scope. Bind it to a distinct local name so we
// can call it without conflicting with `Node::register` (the
// declarative-side method bound on the `Talker` type above).
nros::node!(Talker);
use self::register as talker_register;

// =============================================================================
// Tests
// =============================================================================

#[rstest]
fn dispatch_fires_timer_callback(zenohd_unique: ZenohRouter) {
    require_zenohd();
    TALKER_FIRES.store(0, Ordering::SeqCst);
    TALKER_PUB_ERRORS.store(0, Ordering::SeqCst);

    let locator = zenohd_unique.locator();
    let cfg = ExecutorConfig::new(&locator)
        .node_name("m5a4_dispatch")
        .domain_id(180);
    let executor = Executor::open(&cfg).expect("Executor::open failed");
    let mut runtime = ExecutorNodeRuntime::from_executor(executor);

    // Phase 258 (Track 2) — register through the `pub fn register(runtime)`
    // wrapper emitted by `nros::node!(Talker)`. The wrapper now installs via
    // the uniform `install_node_typed` seam: it pulls the executor handle from
    // `RuntimeCtx::runtime.executor_handle()` and enrolls the component into
    // the EXECUTOR's component-tick registry (not the runtime's `components`
    // Vec). So the slot count lives on the executor, not `component_count()`.
    {
        let mut ctx = RuntimeCtx::with_runtime(&mut runtime);
        talker_register(&mut ctx).expect("component register");
    }

    assert_eq!(runtime.executor().component_slot_count(), 1);

    // Spin for ~300 ms. The 50 ms-period timer must fire ≥ 2× and the
    // dispatched body must run.
    for _ in 0..15 {
        std::thread::sleep(Duration::from_millis(20));
        runtime
            .spin_once(Duration::from_millis(0))
            .expect("spin_once");
    }

    let fires = TALKER_FIRES.load(Ordering::SeqCst);
    let errs = TALKER_PUB_ERRORS.load(Ordering::SeqCst);
    assert!(
        fires >= 2,
        "on_callback fired {fires} times — expected ≥ 2 over 300 ms"
    );
    assert_eq!(
        errs, 0,
        "CallbackCtx::publish must resolve through the cell resolver (errs = {errs})"
    );
}

#[rstest]
fn dispatch_routes_publisher_resolver(zenohd_unique: ZenohRouter) {
    require_zenohd();
    TALKER_FIRES.store(0, Ordering::SeqCst);
    TALKER_PUB_ERRORS.store(0, Ordering::SeqCst);

    let locator = zenohd_unique.locator();
    let cfg = ExecutorConfig::new(&locator)
        .node_name("m5a4_pub_resolver")
        .domain_id(181);
    let executor = Executor::open(&cfg).expect("Executor::open failed");
    let mut runtime = ExecutorNodeRuntime::from_executor(executor);

    {
        let mut ctx = RuntimeCtx::with_runtime(&mut runtime);
        talker_register(&mut ctx).expect("component register");
    }

    // Drive the spin long enough for at least one timer fire.
    for _ in 0..10 {
        std::thread::sleep(Duration::from_millis(20));
        runtime
            .spin_once(Duration::from_millis(0))
            .expect("spin_once");
    }

    let errs = TALKER_PUB_ERRORS.load(Ordering::SeqCst);
    let fires = TALKER_FIRES.load(Ordering::SeqCst);
    assert!(fires >= 1, "expected ≥ 1 timer fire (got {fires})");
    assert_eq!(
        errs, 0,
        "publisher resolver must route the dispatched publish (errs = {errs})"
    );
}

/// Issue 1865 — a signaled callback reaches a component installed through the
/// `register(runtime)` seam.
///
/// That seam ENROLLS the component in the executor and never pushes it to the
/// runtime's own `components` list, and `dispatch_callback` used to scan that
/// list alone. So every callback an RTIC dispatch task forwarded —
/// the board's queue drained into `dispatch_callback` — reached no component,
/// and the RTIC run-plan image (`just qemu test-rtic-main-e2e`), which exits
/// from its first such callback, never exited.
#[rstest]
fn signaled_callback_reaches_an_installed_component(zenohd_unique: ZenohRouter) {
    require_zenohd();
    TALKER_SIGNALED.store(0, Ordering::SeqCst);

    let locator = zenohd_unique.locator();
    let cfg = ExecutorConfig::new(&locator)
        .node_name("m5a4_signaled")
        .domain_id(182);
    let executor = Executor::open(&cfg).expect("Executor::open failed");
    let mut runtime = ExecutorNodeRuntime::from_executor(executor);
    {
        let mut ctx = RuntimeCtx::with_runtime(&mut runtime);
        talker_register(&mut ctx).expect("component register");
    }
    // The install seam's population, not the runtime's: what the fix must reach.
    assert_eq!(runtime.executor().component_slot_count(), 1);
    assert_eq!(runtime.component_count(), 0);

    struct NoPublishers;
    impl nros::__macro::PublisherResolver for NoPublishers {
        fn publish_raw(&self, _entity_id: &str, _data: &[u8]) -> NodeResult<()> {
            Ok(())
        }
    }
    let resolver = NoPublishers;
    let mut ctx = CallbackCtx::new(&[], &resolver);
    runtime.dispatch_callback("on_signal", &mut ctx);

    assert_eq!(
        TALKER_SIGNALED.load(Ordering::SeqCst),
        1,
        "dispatch_callback must reach the component the register(runtime) seam installed"
    );
}

// =============================================================================
// `ExecutableNode::on_shutdown` — runs once, before the session closes, on
// both paths a component reaches the executor by.
// =============================================================================

/// What `Finisher::on_shutdown` publishes, so the peer can tell it apart.
const FINAL_STATUS: i32 = 4242;

mod finisher {
    use super::*;

    pub static SHUTDOWN_RUNS: AtomicU32 = AtomicU32::new(0);
    pub static SHUTDOWN_PUB_ERRORS: AtomicU32 = AtomicU32::new(0);

    /// One publisher and no callbacks: everything it does is in `on_shutdown`.
    pub struct Finisher;
    impl Component for Finisher {
        const NAME: &'static str = "finisher";
        const ENTITY_BOUNDS: nros::EntityBounds = nros::EntityBounds::exact(1, 0, 0, 0, 0);

        fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
            let mut node = ctx.create_node(NodeOptions::new("finisher_node"))?;
            let _p = node.create_publisher_for_topic::<TestMsg>("/final_status")?;
            Ok(())
        }
    }
    impl ExecutableNode for Finisher {
        type State = ();
        const HAS_TICK: bool = false;
        fn init() -> Self::State {}
        fn on_callback(_state: &mut (), _cb: Callback<'_>, _ctx: &mut CallbackCtx<'_>) {}
        fn on_shutdown(_state: &mut (), ctx: &mut TickCtx<'_>) {
            SHUTDOWN_RUNS.fetch_add(1, Ordering::SeqCst);
            let msg = TestMsg { data: FINAL_STATUS };
            if ctx
                .publish_to_topic::<TestMsg, 64>("/final_status", &msg)
                .is_err()
            {
                SHUTDOWN_PUB_ERRORS.fetch_add(1, Ordering::SeqCst);
            }
        }
    }
}

/// How the test ends the component's executor.
#[derive(Debug, Clone, Copy)]
enum Stop {
    /// `ExecutorNodeRuntime::close`, then the drop.
    Close,
    /// Drop the runtime without closing it.
    Drop,
}

/// How the component reached the executor.
#[derive(Debug, Clone, Copy)]
enum Path {
    /// The typed install seam the generated entry uses (`nros::node!`'s
    /// wrapper calls it): enrolled on the executor.
    Installed,
    /// `ExecutorNodeRuntime::register_node`: held by the runtime.
    Owned,
}

/// Set in the environment of the child process that plays the peer: the
/// router locator it connects to.
const PEER_LOCATOR_ENV: &str = "NROS_TEST_FINAL_STATUS_PEER_LOCATOR";
/// What the peer prints once its subscription exists.
const PEER_READY: &str = "FINAL_STATUS_PEER_READY";
/// What the peer prints for each status it receives, followed by the value.
const PEER_GOT: &str = "FINAL_STATUS_PEER_GOT ";

/// The peer half, run in a child process: a zenoh image opens one session per
/// process, so the subscriber cannot share the component's. Subscribes, says
/// so, prints what arrives, and exits.
fn run_final_status_peer(locator: &str) -> ! {
    let cfg = ExecutorConfig::new(locator).node_name("final_status_peer");
    let mut peer = Executor::open(&cfg).expect("peer Executor::open");
    let node = peer
        .node_builder("final_status_peer")
        .build()
        .expect("peer node");
    peer.node_mut(node)
        .create_subscription::<TestMsg, _>("/final_status", |m: &TestMsg| {
            println!("{PEER_GOT}{}", m.data);
        })
        .expect("peer subscription");
    println!("{PEER_READY}");
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while std::time::Instant::now() < deadline {
        let _ = peer.spin_once(Duration::from_millis(20));
    }
    std::process::exit(0);
}

/// `on_shutdown` runs exactly once whichever way the executor ends, and a
/// publish from it reaches a peer in another process: it ran while the
/// session was still open.
///
/// The peer is this same test case, re-run as a child with
/// [`PEER_LOCATOR_ENV`] set (see [`run_final_status_peer`]).
#[rstest]
#[case::installed_close(Path::Installed, Stop::Close)]
#[case::installed_drop(Path::Installed, Stop::Drop)]
#[case::owned_close(Path::Owned, Stop::Close)]
#[case::owned_drop(Path::Owned, Stop::Drop)]
fn on_shutdown_runs_once_and_its_publish_reaches_a_peer(#[case] path: Path, #[case] stop: Stop) {
    if let Ok(locator) = std::env::var(PEER_LOCATOR_ENV) {
        run_final_status_peer(&locator);
    }
    require_zenohd();
    let router = zenohd_unique::default();
    let locator = router.locator();
    finisher::SHUTDOWN_RUNS.store(0, Ordering::SeqCst);
    finisher::SHUTDOWN_PUB_ERRORS.store(0, Ordering::SeqCst);

    // The peer: this test case again, in its own process.
    let case = std::thread::current()
        .name()
        .expect("libtest names the test thread")
        .to_owned();
    let mut child = std::process::Command::new(std::env::current_exe().expect("current_exe"))
        .args([case.as_str(), "--exact", "--nocapture", "--test-threads=1"])
        .env(PEER_LOCATOR_ENV, &locator)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::inherit())
        .spawn()
        .expect("spawn the peer");
    let stdout = child.stdout.take().expect("peer stdout");
    /// Kills the peer however the test ends, a failed assertion included.
    struct KillOnDrop(std::process::Child);
    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let _child = KillOnDrop(child);
    let (lines_tx, lines) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        use std::io::BufRead as _;
        for line in std::io::BufReader::new(stdout)
            .lines()
            .map_while(Result::ok)
        {
            if lines_tx.send(line).is_err() {
                break;
            }
        }
    });
    let wait_for = |want: &str, within: Duration| -> Option<String> {
        let deadline = std::time::Instant::now() + within;
        while let Some(left) = deadline.checked_duration_since(std::time::Instant::now()) {
            match lines.recv_timeout(left) {
                // A marker can share its line with libtest's `test <name> ... `.
                Ok(line) if line.contains(want) => {
                    return line.split_once(want).map(|(_, rest)| rest.to_owned());
                }
                Ok(_) => {}
                Err(_) => return None,
            }
        }
        None
    };
    assert!(
        wait_for(PEER_READY, Duration::from_secs(10)).is_some(),
        "the peer never subscribed"
    );

    let cfg = ExecutorConfig::new(&locator).node_name("finisher_host");
    let executor = Executor::open(&cfg).expect("Executor::open");
    let mut runtime = ExecutorNodeRuntime::from_executor(executor);
    match path {
        Path::Installed => {
            let handle = runtime.executor_mut() as *mut Executor<'static> as *mut core::ffi::c_void;
            // SAFETY: a live executor, valid for the call.
            let rc = unsafe { nros::__macro::install_node_typed::<finisher::Finisher>(handle) };
            assert_eq!(rc, 0, "install_node_typed");
            assert_eq!(runtime.executor().component_slot_count(), 1);
        }
        Path::Owned => {
            runtime
                .register_node::<finisher::Finisher>()
                .expect("register_node");
        }
    }

    // Let the publisher's declaration reach the router while spinning.
    for _ in 0..25 {
        std::thread::sleep(Duration::from_millis(20));
        runtime
            .spin_once(Duration::from_millis(0))
            .expect("spin_once");
    }
    assert_eq!(
        finisher::SHUTDOWN_RUNS.load(Ordering::SeqCst),
        0,
        "on_shutdown must not run while the executor is spinning"
    );

    match stop {
        Stop::Close => {
            runtime.close().expect("close");
            assert_eq!(finisher::SHUTDOWN_RUNS.load(Ordering::SeqCst), 1);
            drop(runtime);
        }
        Stop::Drop => drop(runtime),
    }
    assert_eq!(
        finisher::SHUTDOWN_RUNS.load(Ordering::SeqCst),
        1,
        "on_shutdown must run exactly once ({path:?}, {stop:?})"
    );
    assert_eq!(
        finisher::SHUTDOWN_PUB_ERRORS.load(Ordering::SeqCst),
        0,
        "the publish from on_shutdown must be accepted: the session is still open"
    );

    let got = wait_for(PEER_GOT, Duration::from_secs(10));
    let got = got.unwrap_or_else(|| {
        panic!("the peer received nothing on_shutdown published ({path:?}, {stop:?})")
    });
    assert_eq!(
        got.trim(),
        FINAL_STATUS.to_string(),
        "the peer must receive the status on_shutdown published"
    );
}
