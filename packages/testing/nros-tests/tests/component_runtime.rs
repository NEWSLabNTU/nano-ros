//! Phase 212.M.5.a.2 — `ExecutorNodeRuntime` integration tests.
//!
//! Exercises the executor-backed component runtime added in
//! `packages/api/nros/src/component_runtime.rs`. The runtime binds
//! the [`Node`] / [`ExecutableNode`] traits to a live
//! [`nros::Executor`] — registering components materialises their
//! nodes / pubs / subs / timers on the real executor, and fired
//! callbacks dispatch back into the component's `on_callback` body.
//!
//! Unit tests need a real RMW backend (the in-tree `MockSession`
//! flips off when `rmw-cffi` is on; the runtime is `rmw-cffi`-gated),
//! so they ride the same `trigger-test` / `nros-rmw-zenoh` fixture as
//! the wake-latency suite.

#![cfg(feature = "component-runtime-test")]

// Force-link the zenoh-pico backend so its `.init_array` ctor
// registers the vtable before `Executor::open` runs (matches the
// `wake_latency` test).
use nros_rmw_zenoh as _;

use std::{
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};

use nros::{
    __macro::ExecutorNodeRuntime, Callback, CallbackCtx, CdrReader, CdrWriter, Component,
    DeclarativeNode, DeserError, Deserialize, ExecutableNode, Executor, ExecutorConfig,
    NodeContext, NodeDeclError, NodeOptions, NodeResult, SerError, Serialize,
};
use nros_tests::fixtures::{ZenohRouter, require_zenohd, zenohd_unique};
use rstest::rstest;

// =============================================================================
// Test message: a single i32 ("Int32"-equivalent without depending on
// the in-tree std_msgs codegen).
// =============================================================================

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct TestMsg {
    data: i32,
}

impl Serialize for TestMsg {
    fn serialize(&self, writer: &mut CdrWriter) -> Result<(), SerError> {
        writer.write_i32(self.data)
    }
}

impl Deserialize for TestMsg {
    fn deserialize(reader: &mut CdrReader) -> Result<Self, DeserError> {
        Ok(Self {
            data: reader.read_i32()?,
        })
    }
}

impl nros::RosMessage for TestMsg {
    const TYPE_NAME: &'static str = "test_msgs::msg::dds_::TestMsg_";
    const TYPE_HASH: &'static str =
        "RIHS01_0000000000000000000000000000000000000000000000000000000000000000";
}

// =============================================================================
// Components used across the unit tests.
// =============================================================================

/// `TimerOnly` — one node, one timer firing every 10 ms. The callback
/// bumps a static counter via the component `State`, which we then
/// read out post-spin.
struct TimerOnly;
impl Component for TimerOnly {
    const NAME: &'static str = "timer_only";
    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("timer_only"))?;
        let _t =
            node.create_timer_for_callback_name("on_tick", nros::TimerDuration::from_millis(10))?;
        Ok(())
    }
}
impl ExecutableNode for TimerOnly {
    /// Use an `Arc<AtomicU32>` so the test can observe the count even
    /// though the runtime never surfaces a typed slot borrow.
    type State = Arc<AtomicU32>;
    fn init() -> Self::State {
        timer_only_count().clone()
    }
    fn on_callback(state: &mut Self::State, callback: Callback<'_>, _ctx: &mut CallbackCtx<'_>) {
        if callback.as_str() == "on_tick" {
            state.fetch_add(1, Ordering::SeqCst);
        }
    }
}

fn timer_only_count() -> &'static Arc<AtomicU32> {
    static INIT: std::sync::OnceLock<Arc<AtomicU32>> = std::sync::OnceLock::new();
    INIT.get_or_init(|| Arc::new(AtomicU32::new(0)))
}

/// Talker: one node, one publisher on `/chatter`, one timer at 100 ms
/// that publishes `TestMsg { data: state }` then bumps state.
struct Talker;
impl Component for Talker {
    const NAME: &'static str = "talker";
    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("talker_node"))?;
        let _p = node.create_publisher_for_topic::<TestMsg>("/m5a2_chatter")?;
        let _t =
            node.create_timer_for_callback_name("on_tick", nros::TimerDuration::from_millis(100))?;
        Ok(())
    }
}
impl ExecutableNode for Talker {
    type State = i32;
    fn init() -> Self::State {
        0
    }
    fn on_callback(state: &mut i32, callback: Callback<'_>, ctx: &mut CallbackCtx<'_>) {
        if callback.as_str() == "on_tick" {
            let msg = TestMsg { data: *state };
            let r = ctx.publish_to_topic::<TestMsg, 64>("/m5a2_chatter", &msg);
            TALKER_FIRES.fetch_add(1, Ordering::SeqCst);
            if r.is_err() {
                TALKER_PUB_ERRORS.fetch_add(1, Ordering::SeqCst);
            }
            *state += 1;
        }
    }
}

static TALKER_FIRES: AtomicU32 = AtomicU32::new(0);
static TALKER_PUB_ERRORS: AtomicU32 = AtomicU32::new(0);

/// Issue 2038 — a component with two declared timers on the steady clock:
/// `on_info`, armed, whose callback records the activation's call info, and
/// `on_stopped`, declared with `autostart = false`, which must never fire.
struct TimerInfoComp;
impl Component for TimerInfoComp {
    const NAME: &'static str = "timer_info";
    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("timer_info"))?;
        let _armed = node.create_timer_for_callback_name_with_autostart(
            "on_info",
            nros::TimerDuration::from_millis(10),
            nros::TimerClockSource::Steady,
            true,
        )?;
        let _stopped = node.create_timer_for_callback_name_with_autostart(
            "on_stopped",
            nros::TimerDuration::from_millis(10),
            nros::TimerClockSource::Steady,
            false,
        )?;
        Ok(())
    }
}
impl ExecutableNode for TimerInfoComp {
    type State = ();
    fn init() -> Self::State {}
    fn on_callback(_s: &mut (), callback: Callback<'_>, ctx: &mut CallbackCtx<'_>) {
        match callback.as_str() {
            "on_info" => {
                TIMER_INFO_FIRES.fetch_add(1, Ordering::SeqCst);
                match ctx.timer_info() {
                    Some(info)
                        if info.actual_call_time >= info.expected_call_time
                            && info.expected_call_time > 0
                            && info.clock == nros::TimerClockSource::Steady =>
                    {
                        TIMER_INFO_GOOD.fetch_add(1, Ordering::SeqCst);
                    }
                    _ => {}
                }
            }
            "on_stopped" => {
                TIMER_STOPPED_FIRES.fetch_add(1, Ordering::SeqCst);
            }
            _ => {}
        }
    }
}

static TIMER_INFO_FIRES: AtomicU32 = AtomicU32::new(0);
static TIMER_INFO_GOOD: AtomicU32 = AtomicU32::new(0);
static TIMER_STOPPED_FIRES: AtomicU32 = AtomicU32::new(0);

/// Issue 2075 — a component that STARTS a timer it declared stopped, from
/// another callback, and stops timers through both contexts:
///
/// * `on_kick` (armed, 10 ms) resets `on_late` on its 3rd activation;
/// * `on_late` (declared with `autostart = false`) cancels itself on its 3rd;
/// * `tick` cancels `on_kick` once it has fired 6 times;
/// * an id the component never declared answers `UnknownTimer`.
struct TimerStartComp;
impl Component for TimerStartComp {
    const NAME: &'static str = "timer_start";
    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("timer_start"))?;
        let _kick = node.create_timer_for_callback_name_with_autostart(
            "on_kick",
            nros::TimerDuration::from_millis(10),
            nros::TimerClockSource::Steady,
            true,
        )?;
        let _late = node.create_timer_for_callback_name_with_autostart(
            "on_late",
            nros::TimerDuration::from_millis(10),
            nros::TimerClockSource::Steady,
            false,
        )?;
        Ok(())
    }
}
impl ExecutableNode for TimerStartComp {
    type State = ();
    fn init() -> Self::State {}
    fn on_callback(_s: &mut (), callback: Callback<'_>, ctx: &mut CallbackCtx<'_>) {
        match callback.as_str() {
            "on_kick" => {
                let n = START_KICKS.fetch_add(1, Ordering::SeqCst) + 1;
                if n == 3 {
                    START_LATE_AT_RESET.store(START_LATE.load(Ordering::SeqCst), Ordering::SeqCst);
                    if ctx.reset_timer(nros::EntityId::new("on_late")).is_ok() {
                        START_RESET_OK.store(1, Ordering::SeqCst);
                    }
                    if ctx.reset_timer(nros::EntityId::new("no_such_timer"))
                        == Err(NodeDeclError::UnknownTimer)
                    {
                        START_UNKNOWN_REFUSED.store(1, Ordering::SeqCst);
                    }
                }
            }
            "on_late" => {
                let n = START_LATE.fetch_add(1, Ordering::SeqCst) + 1;
                if n == 3 {
                    let _ = ctx.cancel_timer(nros::EntityId::new("on_late"));
                }
            }
            _ => {}
        }
    }
    fn tick(_s: &mut (), ctx: &mut nros::TickCtx<'_>) {
        if START_KICKS.load(Ordering::SeqCst) >= 6
            && START_TICK_CANCELLED.swap(1, Ordering::SeqCst) == 0
        {
            let _ = ctx.cancel_timer(nros::EntityId::new("on_kick"));
            START_KICKS_AT_CANCEL.store(START_KICKS.load(Ordering::SeqCst), Ordering::SeqCst);
        }
    }
}

static START_KICKS: AtomicU32 = AtomicU32::new(0);
static START_LATE: AtomicU32 = AtomicU32::new(0);
static START_LATE_AT_RESET: AtomicU32 = AtomicU32::new(u32::MAX);
static START_RESET_OK: AtomicU32 = AtomicU32::new(0);
static START_UNKNOWN_REFUSED: AtomicU32 = AtomicU32::new(0);
static START_TICK_CANCELLED: AtomicU32 = AtomicU32::new(0);
static START_KICKS_AT_CANCEL: AtomicU32 = AtomicU32::new(0);

/// Node whose declarative `register` always errors — used to
/// verify the runtime rolls back on init failure.
struct FailingComp;
impl Component for FailingComp {
    const NAME: &'static str = "failing";
    fn register(_ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        Err(NodeDeclError::Runtime)
    }
}
impl ExecutableNode for FailingComp {
    type State = ();
    fn init() -> Self::State {}
    fn on_callback(_s: &mut (), _cb: Callback<'_>, _ctx: &mut CallbackCtx<'_>) {}
}

// =============================================================================
// Unit-style tests (need real zenohd; tagged by the `component-runtime-test`
// required-features gate).
// =============================================================================

#[rstest]
fn runtime_registers_single_component_and_spins_once(zenohd_unique: ZenohRouter) {
    require_zenohd();
    timer_only_count().store(0, Ordering::SeqCst);

    let locator = zenohd_unique.locator();
    let config = ExecutorConfig::new(&locator)
        .node_name("m5a2_timer_only")
        .domain_id(174);
    let executor = Executor::open(&config).expect("Executor::open failed");
    let mut runtime = ExecutorNodeRuntime::from_executor(executor);
    let handle = runtime.register_node::<TimerOnly>().expect("register_node");
    assert_eq!(handle.slot(), 0);
    assert_eq!(runtime.component_count(), 1);

    // Spin for ~80 ms in 10 ms chunks. A 10 ms-period timer should
    // fire at least 3 times across that window. `spin_once` credits
    // real wall-clock — we need to actually elapse it.
    for _ in 0..8 {
        std::thread::sleep(Duration::from_millis(10));
        runtime
            .spin_once(Duration::from_millis(0))
            .expect("spin_once");
    }

    let fires = timer_only_count().load(Ordering::SeqCst);
    assert!(
        fires >= 3,
        "timer fired {fires} times under runtime — expected ≥ 3"
    );
}

/// Issue 2038 — a DECLARED timer's callback reads the activation's call info
/// through `CallbackCtx::timer_info` (expected <= actual, on the timer's own
/// clock), and a timer declared with `autostart = false` is registered
/// stopped: across the same window it never fires while its armed sibling
/// fires repeatedly.
#[rstest]
fn declared_timer_reports_call_info_and_honours_autostart(zenohd_unique: ZenohRouter) {
    require_zenohd();
    let locator = zenohd_unique.locator();
    let config = ExecutorConfig::new(&locator)
        .node_name("i2038_timer_info")
        .domain_id(175);
    let executor = Executor::open(&config).expect("Executor::open failed");
    let mut runtime = ExecutorNodeRuntime::from_executor(executor);
    runtime
        .register_node::<TimerInfoComp>()
        .expect("register_node");

    for _ in 0..8 {
        std::thread::sleep(Duration::from_millis(10));
        runtime
            .spin_once(Duration::from_millis(0))
            .expect("spin_once");
    }

    let fires = TIMER_INFO_FIRES.load(Ordering::SeqCst);
    let good = TIMER_INFO_GOOD.load(Ordering::SeqCst);
    let stopped = TIMER_STOPPED_FIRES.load(Ordering::SeqCst);
    assert!(
        fires >= 3,
        "armed declared timer fired {fires} times — expected >= 3"
    );
    assert_eq!(
        good, fires,
        "every activation must carry call info (expected <= actual, steady clock): {good} of {fires} did"
    );
    assert_eq!(
        stopped, 0,
        "a timer declared with autostart = false fired {stopped} times — it must stay stopped"
    );
}

/// Issue 2075 — `autostart = false` is useful: a component starts the
/// stopped timer from another callback (`CallbackCtx::reset_timer`), and it
/// then fires; a timer cancels itself (`CallbackCtx::cancel_timer`) and stops;
/// `tick` cancels the other (`TickCtx::cancel_timer`) and it stops; an
/// undeclared id answers `UnknownTimer`.
#[rstest]
fn a_declared_stopped_timer_is_started_from_another_callback(zenohd_unique: ZenohRouter) {
    require_zenohd();
    let locator = zenohd_unique.locator();
    let config = ExecutorConfig::new(&locator)
        .node_name("i2075_timer_start")
        .domain_id(176);
    let executor = Executor::open(&config).expect("Executor::open failed");
    let mut runtime = ExecutorNodeRuntime::from_executor(executor);
    runtime
        .register_node::<TimerStartComp>()
        .expect("register_node");

    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(10));
        runtime
            .spin_once(Duration::from_millis(0))
            .expect("spin_once");
    }

    let kicks = START_KICKS.load(Ordering::SeqCst);
    let late = START_LATE.load(Ordering::SeqCst);
    let late_at_reset = START_LATE_AT_RESET.load(Ordering::SeqCst);
    assert_eq!(
        START_RESET_OK.load(Ordering::SeqCst),
        1,
        "reset_timer on the declared timer must be accepted"
    );
    assert_eq!(
        late_at_reset, 0,
        "the autostart = false timer fired {late_at_reset} times BEFORE it was reset"
    );
    assert_eq!(
        late, 3,
        "the started timer must fire, then stop at 3 when it cancels itself: fired {late}"
    );
    assert_eq!(
        START_UNKNOWN_REFUSED.load(Ordering::SeqCst),
        1,
        "an undeclared timer id must answer UnknownTimer"
    );
    let at_cancel = START_KICKS_AT_CANCEL.load(Ordering::SeqCst);
    assert!(
        START_TICK_CANCELLED.load(Ordering::SeqCst) == 1 && at_cancel >= 6,
        "tick must have cancelled on_kick after 6 activations (at {at_cancel})"
    );
    assert_eq!(
        kicks, at_cancel,
        "on_kick fired {kicks} times; a cancel from tick must stop it at {at_cancel}"
    );
}

/// Verifies that a component's declared publisher materialises as a
/// real executor publisher and that the [`CallbackCtx::publish_raw`]
/// path resolves through the per-component resolver.
///
/// Note (Phase 212.M.5.a.2): a true round-trip pub→sub test sits in the
/// out-of-process suite (zenoh-pico has a documented "in-process pub/sub
/// doesn't work due to write filter limitations" caveat — see
/// `tests/trigger_conditions.rs` header). The runtime's dispatch path is
/// exercised by `runtime_registers_single_component_and_spins_once`
/// (timer-fire dispatch); this test seals the publisher half: a Talker
/// publish through the runtime's resolver returns `Ok` and surfaces no
/// runtime error even though no subscriber is matched.
#[rstest]
fn runtime_creates_publisher_for_declared_entity(zenohd_unique: ZenohRouter) {
    require_zenohd();
    TALKER_FIRES.store(0, Ordering::SeqCst);
    TALKER_PUB_ERRORS.store(0, Ordering::SeqCst);

    let locator = zenohd_unique.locator();
    let cfg = ExecutorConfig::new(&locator)
        .node_name("m5a2_pub_only")
        .domain_id(175);
    let executor = Executor::open(&cfg).expect("Executor::open failed");
    let mut runtime = ExecutorNodeRuntime::from_executor(executor);
    runtime.register_node::<Talker>().expect("register Talker");

    // Spin for ~250 ms; the talker's 100 ms timer should fire 2× and
    // each fire publishes via the resolver-backed `CallbackCtx::publish`.
    for _ in 0..15 {
        std::thread::sleep(Duration::from_millis(20));
        runtime
            .spin_once(Duration::from_millis(0))
            .expect("spin_once");
    }

    let fires = TALKER_FIRES.load(Ordering::SeqCst);
    let errs = TALKER_PUB_ERRORS.load(Ordering::SeqCst);
    assert!(
        fires >= 1,
        "talker timer should fire at least once across 300 ms (fires = {fires})"
    );
    assert_eq!(
        errs, 0,
        "CallbackCtx::publish must resolve through the runtime's publisher map (errs = {errs})"
    );
}

#[rstest]
fn runtime_propagates_init_failure(zenohd_unique: ZenohRouter) {
    require_zenohd();

    let locator = zenohd_unique.locator();
    let config = ExecutorConfig::new(&locator)
        .node_name("m5a2_failing")
        .domain_id(176);
    let executor = Executor::open(&config).expect("Executor::open failed");
    let mut runtime = ExecutorNodeRuntime::from_executor(executor);

    let r = runtime.register_node::<FailingComp>();
    assert!(matches!(r, Err(NodeDeclError::Runtime)));
    assert_eq!(
        runtime.component_count(),
        0,
        "runtime should roll back the failed component slot"
    );
}

// =============================================================================
// GitHub #6820 -- the runtime's own component ticks, on a level runner.
// =============================================================================

/// A recursive lock that serves its waiters in turn, standing in for the
/// port's priority-inheriting mutex.
#[derive(Default)]
struct FairLock {
    /// Owner thread, depth, the next ticket and the one whose turn it is.
    state: std::sync::Mutex<(usize, u32, u64, u64)>,
    cv: std::sync::Condvar,
}

static TICK_LOCK: std::sync::OnceLock<FairLock> = std::sync::OnceLock::new();
static TICK_LOG: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());

unsafe extern "C" fn tick_thread_id() -> usize {
    std::thread_local!(static ID: u8 = const { 0 });
    ID.with(|x| x as *const u8 as usize)
}

unsafe extern "C" fn tick_lock(_: *mut core::ffi::c_void) -> i8 {
    let l = TICK_LOCK.get_or_init(FairLock::default);
    // SAFETY: callable from any thread.
    let me = unsafe { tick_thread_id() };
    let mut g = l.state.lock().unwrap();
    if g.1 == 0 || g.0 != me {
        let mine = g.2;
        g.2 += 1;
        while g.3 != mine {
            g = l.cv.wait(g).unwrap();
        }
        g.0 = me;
    }
    g.1 += 1;
    0
}

unsafe extern "C" fn tick_unlock(_: *mut core::ffi::c_void) -> i8 {
    let l = TICK_LOCK.get_or_init(FairLock::default);
    let mut g = l.state.lock().unwrap();
    g.1 -= 1;
    if g.1 == 0 {
        g.3 += 1;
        l.cv.notify_all();
    }
    0
}

/// Wait for `done`, 10 s at most.
fn tick_wait(what: &str, mut done: impl FnMut() -> bool) {
    let t = std::time::Instant::now();
    while !done() {
        assert!(t.elapsed() < Duration::from_secs(10), "{what}");
        std::thread::yield_now();
    }
}

/// Log this tick and, the first time, hold on until another thread waits for
/// the lock the tick runs under.
fn slow_tick(name: &'static str) {
    if TICK_LOG.lock().unwrap().contains(&name) {
        return;
    }
    TICK_LOG.lock().unwrap().push(name);
    tick_wait("nobody asked for the lock", || {
        let g = TICK_LOCK.get().unwrap().state.lock().unwrap();
        g.1 > 0 && g.2 > g.3 + 1
    });
}

macro_rules! slow_component {
    ($ty:ident, $name:literal) => {
        struct $ty;
        impl Component for $ty {
            const NAME: &'static str = $name;
            fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
                ctx.create_node(NodeOptions::new($name)).map(|_| ())
            }
        }
        impl ExecutableNode for $ty {
            type State = ();
            fn init() -> Self::State {}
            fn on_callback(_s: &mut (), _cb: Callback<'_>, _ctx: &mut CallbackCtx<'_>) {}
            fn tick(_s: &mut (), _ctx: &mut nros::TickCtx<'_>) {
                slow_tick($name);
            }
        }
    };
}
slow_component!(SlowOne, "slow_one");
slow_component!(SlowTwo, "slow_two");

/// Two components tick at the end of the boot level's pass, and another level
/// asks for the executor during the first. It gets it before the second.
#[rstest]
fn a_level_gets_the_executor_between_two_component_ticks(zenohd_unique: ZenohRouter) {
    require_zenohd();
    let locator = zenohd_unique.locator();
    let config = ExecutorConfig::new(&locator)
        .node_name("tick_hold")
        .domain_id(178);
    let executor = Executor::open(&config).expect("Executor::open failed");
    let mut runtime = ExecutorNodeRuntime::from_executor(executor);
    runtime.register_node::<SlowOne>().expect("register_node");
    runtime.register_node::<SlowTwo>().expect("register_node");
    // SAFETY: no other thread reaches the runtime yet; the lock is a static,
    // its context unused; a thread-local's address tells live threads apart.
    let core = unsafe {
        nros::levels::LevelCore::new(
            runtime,
            2,
            1,
            core::ptr::NonNull::<u8>::dangling().as_ptr().cast(),
            tick_lock,
            tick_unlock,
            tick_thread_id,
        )
    }
    .expect("a two-level core");
    std::thread::scope(|sc| {
        sc.spawn(|| {
            tick_wait("no component ticked", || {
                !TICK_LOG.lock().unwrap().is_empty()
            });
            for _ in 0..2 {
                // SAFETY: nothing borrowed leaves the closure.
                unsafe { core.with_runtime(|_| TICK_LOG.lock().unwrap().push("level")) };
                tick_wait("the second component never ticked", || {
                    TICK_LOG.lock().unwrap().contains(&"slow_two")
                });
            }
        });
        // SAFETY: this is the boot level's thread.
        let _ = unsafe { core.spin_boot_once(Duration::from_millis(10)) };
    });
    assert_eq!(
        *TICK_LOG.lock().unwrap(),
        ["slow_one", "level", "slow_two", "level"]
    );
}

// =============================================================================
// GitHub #6833 -- a service call in a tick, on a level runner.
// =============================================================================

struct TestSrv;
impl nros::RosService for TestSrv {
    type Request = TestMsg;
    type Reply = TestMsg;
    const SERVICE_NAME: &'static str = "test_msgs::srv::dds_::TestSrv_";
    const SERVICE_HASH: &'static str = "RIHS01_0000";
}

static CALL_SERVED: AtomicU32 = AtomicU32::new(0);
/// 0 until the call returns, then 1 with the right reply or 2 without.
static CALL_ANSWER: AtomicU32 = AtomicU32::new(0);

/// Answers a request with its value plus one.
struct Increment;
impl Component for Increment {
    const NAME: &'static str = "increment";
    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("increment"))?;
        node.create_service_server_for_name::<TestSrv>("/tick_call")
            .map(|_| ())
    }
}
impl ExecutableNode for Increment {
    type State = ();
    const HAS_TICK: bool = false;
    fn init() -> Self::State {}
    fn on_callback(_s: &mut (), _cb: Callback<'_>, ctx: &mut CallbackCtx<'_>) {
        let Ok(req) = ctx.message::<TestMsg>() else {
            return;
        };
        CALL_SERVED.fetch_add(1, Ordering::SeqCst);
        let _ = ctx.reply::<TestMsg, 64>(&TestMsg { data: req.data + 1 });
    }
}

/// Calls the service once, from its tick, when its server is there.
struct Caller;
impl Component for Caller {
    const NAME: &'static str = "caller";
    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("caller"))?;
        node.create_service_client_for_name::<TestSrv>("/tick_call")
            .map(|_| ())
    }
}
impl ExecutableNode for Caller {
    type State = ();
    fn init() -> Self::State {}
    fn on_callback(_s: &mut (), _cb: Callback<'_>, _ctx: &mut CallbackCtx<'_>) {}
    fn tick(_s: &mut (), ctx: &mut nros::TickCtx<'_>) {
        if CALL_ANSWER.load(Ordering::SeqCst) != 0
            || !matches!(ctx.service_is_ready_for_name("/tick_call"), Ok(true))
        {
            return;
        }
        let r = ctx.call_for_name::<TestMsg, TestMsg, 64, 64>("/tick_call", &TestMsg { data: 41 });
        let right = matches!(r, Ok(TestMsg { data: 42 }));
        CALL_ANSWER.store(if right { 1 } else { 2 }, Ordering::SeqCst);
    }
}

/// The client is on the boot level and its server on the more urgent one, in
/// one image. The server's level runs while the call waits, so it answers.
#[rstest]
fn a_call_in_a_tick_is_answered_by_another_level_of_the_image(zenohd_unique: ZenohRouter) {
    require_zenohd();
    let locator = zenohd_unique.locator();
    let config = ExecutorConfig::new(&locator)
        .node_name("tick_call")
        .domain_id(179);
    let executor = Executor::open(&config).expect("Executor::open failed");
    let runtime = ExecutorNodeRuntime::from_executor(executor);
    // SAFETY: as the test above.
    let core = unsafe {
        nros::levels::LevelCore::new(
            runtime,
            2,
            1,
            core::ptr::NonNull::<u8>::dangling().as_ptr().cast(),
            tick_lock,
            tick_unlock,
            tick_thread_id,
        )
    }
    .expect("a two-level core");
    // SAFETY: nothing borrowed leaves the closure.
    unsafe { core.with_runtime(|rt| rt.register_node::<Caller>().map(|_| ())) }
        .expect("register the caller");
    let done = || CALL_ANSWER.load(Ordering::SeqCst) != 0;
    std::thread::scope(|sc| {
        sc.spawn(|| {
            // SAFETY: this is level 0's thread.
            let worker = unsafe { core.open_level(0) }.expect("level 0");
            // SAFETY: as above.
            unsafe { core.with_runtime(|rt| rt.register_node::<Increment>().map(|_| ())) }
                .expect("register the server");
            while !done() {
                // SAFETY: `worker` is this thread's.
                let _ = unsafe { core.spin_level_once(worker, Duration::from_millis(1)) };
            }
        });
        tick_wait("the call never returned", || {
            // SAFETY: this is the boot level's thread.
            let _ = unsafe { core.spin_boot_once(Duration::from_millis(10)) };
            done()
        });
    });
    assert_eq!(CALL_SERVED.load(Ordering::SeqCst), 1, "requests served");
    assert_eq!(CALL_ANSWER.load(Ordering::SeqCst), 1, "the call's reply");
}

static OWN_LEVEL_ANSWER: std::sync::Mutex<Option<(NodeResult<TestMsg>, Duration)>> =
    std::sync::Mutex::new(None);

/// As [`Caller`], without waiting for the server to be discovered.
struct EagerCaller;
impl Component for EagerCaller {
    const NAME: &'static str = "eager_caller";
    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        Caller::register(ctx)
    }
}
impl ExecutableNode for EagerCaller {
    type State = ();
    fn init() -> Self::State {}
    fn on_callback(_s: &mut (), _cb: Callback<'_>, _ctx: &mut CallbackCtx<'_>) {}
    fn tick(_s: &mut (), ctx: &mut nros::TickCtx<'_>) {
        let mut answer = OWN_LEVEL_ANSWER.lock().unwrap();
        if answer.is_none() {
            let t = std::time::Instant::now();
            let r =
                ctx.call_for_name::<TestMsg, TestMsg, 64, 64>("/tick_call", &TestMsg { data: 41 });
            *answer = Some((r, t.elapsed()));
        }
    }
}

/// On the server's own level the call could only time out, so it is refused
/// at once, by name, and no request is sent.
#[rstest]
fn a_call_in_a_tick_to_a_server_on_its_own_level_is_refused_at_once(zenohd_unique: ZenohRouter) {
    require_zenohd();
    let locator = zenohd_unique.locator();
    let config = ExecutorConfig::new(&locator)
        .node_name("tick_own_level")
        .domain_id(180);
    let executor = Executor::open(&config).expect("Executor::open failed");
    let runtime = ExecutorNodeRuntime::from_executor(executor);
    // SAFETY: as the test above.
    let core = unsafe {
        nros::levels::LevelCore::new(
            runtime,
            2,
            1,
            core::ptr::NonNull::<u8>::dangling().as_ptr().cast(),
            tick_lock,
            tick_unlock,
            tick_thread_id,
        )
    }
    .expect("a two-level core");
    // SAFETY: nothing borrowed leaves the closure.
    unsafe {
        core.with_runtime(|rt| {
            rt.register_node::<Increment>().expect("the server");
            rt.register_node::<EagerCaller>().expect("the caller");
        })
    };
    let served = CALL_SERVED.load(Ordering::SeqCst);
    for _ in 0..20 {
        // SAFETY: this is the boot level's thread.
        let _ = unsafe { core.spin_boot_once(Duration::from_millis(5)) };
    }
    let (answer, took) = OWN_LEVEL_ANSWER.lock().unwrap().expect("the tick ran");
    assert_eq!(answer, Err(NodeDeclError::ServerOnOwnLevel));
    assert!(took < Duration::from_millis(500), "refused after {took:?}");
    assert_eq!(
        CALL_SERVED.load(Ordering::SeqCst),
        served,
        "no request was sent"
    );
}

// =============================================================================
// GitHub #7091 -- a service client whose reply arrives in a callback.
// =============================================================================

/// What the async client saw. One test at a time writes it: each registers its
/// own component types.
#[derive(Default)]
struct AsyncLog {
    sent: bool,
    second_send: Option<NodeResult<()>>,
    blocking: Option<NodeResult<TestMsg>>,
    replies: Vec<(bool, NodeResult<TestMsg>)>,
}

/// Answers `/async_call` with the request's value plus one.
struct AsyncIncrement;
impl Component for AsyncIncrement {
    const NAME: &'static str = "async_increment";
    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("async_increment"))?;
        node.create_service_server_for_name::<TestSrv>("/async_call")
            .map(|_| ())
    }
}
impl ExecutableNode for AsyncIncrement {
    type State = ();
    const HAS_TICK: bool = false;
    fn init() -> Self::State {}
    fn on_callback(_s: &mut (), _cb: Callback<'_>, ctx: &mut CallbackCtx<'_>) {
        let Ok(req) = ctx.message::<TestMsg>() else {
            return;
        };
        let _ = ctx.reply::<TestMsg, 64>(&TestMsg { data: req.data + 1 });
    }
}

static OWN_LEVEL_LOG: std::sync::Mutex<Option<AsyncLog>> = std::sync::Mutex::new(None);

/// Sends once, from its tick, to a server on its own level.
struct AsyncCaller;
impl Component for AsyncCaller {
    const NAME: &'static str = "async_caller";
    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("async_caller"))?;
        node.create_service_client_for_name::<TestSrv>("/no_callback")?;
        node.create_service_client_with_callback_for_name::<TestSrv>("/async_call", "on_sum")
            .map(|_| ())
    }
}
impl ExecutableNode for AsyncCaller {
    type State = ();
    fn init() -> Self::State {}
    fn on_callback(_s: &mut (), cb: Callback<'_>, ctx: &mut CallbackCtx<'_>) {
        assert_eq!(cb.as_str(), "on_sum");
        let mut log = OWN_LEVEL_LOG.lock().unwrap();
        log.get_or_insert_default()
            .replies
            .push((ctx.reply_timed_out(), ctx.message::<TestMsg>()));
    }
    fn tick(_s: &mut (), ctx: &mut nros::TickCtx<'_>) {
        let mut log = OWN_LEVEL_LOG.lock().unwrap();
        let log = log.get_or_insert_default();
        if log.sent || !matches!(ctx.service_is_ready_for_name("/async_call"), Ok(true)) {
            return;
        }
        assert_eq!(
            ctx.send_request_for_name::<TestMsg, 64>("/no_callback", &TestMsg { data: 1 }),
            Err(NodeDeclError::NoReplyCallback)
        );
        ctx.send_request_for_name::<TestMsg, 64>("/async_call", &TestMsg { data: 41 })
            .expect("the first send");
        log.sent = true;
        // In flight: a second send, and a blocking call, leave it alone.
        log.second_send =
            Some(ctx.send_request_for_name::<TestMsg, 64>("/async_call", &TestMsg { data: 1 }));
        log.blocking = Some(
            ctx.call_for_name::<TestMsg, TestMsg, 64, 64>("/async_call", &TestMsg { data: 1 }),
        );
    }
}

/// The server is on the client's own level of a two-level image, where a
/// blocking call is refused. Nothing waits here, so the reply comes, through
/// the callback, exactly once.
#[rstest]
fn a_request_to_a_server_on_the_callers_own_level_is_answered_in_a_callback(
    zenohd_unique: ZenohRouter,
) {
    require_zenohd();
    let locator = zenohd_unique.locator();
    let config = ExecutorConfig::new(&locator)
        .node_name("async_own_level")
        .domain_id(181);
    let executor = Executor::open(&config).expect("Executor::open failed");
    let runtime = ExecutorNodeRuntime::from_executor(executor);
    // SAFETY: as the tests above.
    let core = unsafe {
        nros::levels::LevelCore::new(
            runtime,
            2,
            1,
            core::ptr::NonNull::<u8>::dangling().as_ptr().cast(),
            tick_lock,
            tick_unlock,
            tick_thread_id,
        )
    }
    .expect("a two-level core");
    // SAFETY: nothing borrowed leaves the closure.
    unsafe {
        core.with_runtime(|rt| {
            rt.register_node::<AsyncIncrement>().expect("the server");
            rt.register_node::<AsyncCaller>().expect("the caller");
        })
    };
    tick_wait("no reply callback ran", || {
        // SAFETY: this is the boot level's thread.
        let _ = unsafe { core.spin_boot_once(Duration::from_millis(5)) };
        OWN_LEVEL_LOG
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|l| !l.replies.is_empty())
    });
    for _ in 0..20 {
        // SAFETY: as above.
        let _ = unsafe { core.spin_boot_once(Duration::from_millis(5)) };
    }
    let log = OWN_LEVEL_LOG.lock().unwrap().take().unwrap();
    assert_eq!(log.replies, [(false, Ok(TestMsg { data: 42 }))]);
    assert_eq!(log.second_send, Some(Err(NodeDeclError::Busy)));
    assert_eq!(log.blocking, Some(Err(NodeDeclError::Busy)));
}

static HELD_LOG: std::sync::Mutex<Option<AsyncLog>> = std::sync::Mutex::new(None);

/// Sends through one client, then blocks on another in the same tick.
struct HeldCaller;
impl Component for HeldCaller {
    const NAME: &'static str = "held_caller";
    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("held_caller"))?;
        node.create_service_client_with_callback_for_name::<TestSrv>("/async_call", "on_sum")?;
        node.create_service_client_for_name::<TestSrv>("/mute")
            .map(|_| ())
    }
}
impl ExecutableNode for HeldCaller {
    type State = ();
    fn init() -> Self::State {}
    fn on_callback(_s: &mut (), _cb: Callback<'_>, ctx: &mut CallbackCtx<'_>) {
        let mut log = HELD_LOG.lock().unwrap();
        log.get_or_insert_default()
            .replies
            .push((ctx.reply_timed_out(), ctx.message::<TestMsg>()));
    }
    fn tick(_s: &mut (), ctx: &mut nros::TickCtx<'_>) {
        if HELD_LOG.lock().unwrap().is_some()
            || !matches!(ctx.service_is_ready_for_name("/async_call"), Ok(true))
            || !matches!(ctx.service_is_ready_for_name("/mute"), Ok(true))
        {
            return;
        }
        ctx.send_request_for_name::<TestMsg, 64>("/async_call", &TestMsg { data: 41 })
            .expect("the send");
        let t = std::time::Instant::now();
        // Spins for its whole wait, so the reply above arrives during it.
        let blocking = ctx.call_for_name::<TestMsg, TestMsg, 64, 64>("/mute", &TestMsg { data: 1 });
        let mut log = HELD_LOG.lock().unwrap();
        let log = log.get_or_insert_default();
        assert!(log.replies.is_empty(), "a callback ran inside the tick");
        assert!(
            t.elapsed() >= Duration::from_millis(1900),
            "the blocking call must outlast the reply, and took {:?}",
            t.elapsed()
        );
        log.blocking = Some(blocking);
    }
}

/// A reply that arrives while the component's own tick is blocked in another
/// call is not lost: its callback runs once the tick is over.
#[rstest]
fn a_reply_that_arrives_during_a_blocking_call_is_kept_for_its_callback(
    zenohd_unique: ZenohRouter,
) {
    require_zenohd();
    let locator = zenohd_unique.locator();
    let config = ExecutorConfig::new(&locator)
        .node_name("async_held")
        .domain_id(182);
    let mut executor = Executor::open(&config).expect("Executor::open failed");
    // A server that is there and never answers: nothing polls it. A call to a
    // service nobody serves would fail at once instead of waiting.
    let _mute = executor
        .create_node("mute")
        .expect("a node")
        .create_polling_service::<TestSrv>("/mute")
        .expect("the mute server");
    let mut runtime = ExecutorNodeRuntime::from_executor(executor);
    runtime
        .register_node::<AsyncIncrement>()
        .expect("the server");
    runtime.register_node::<HeldCaller>().expect("the caller");
    tick_wait("the held reply never reached its callback", || {
        let _ = runtime.spin_once(Duration::from_millis(5));
        HELD_LOG
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|l| !l.replies.is_empty())
    });
    let log = HELD_LOG.lock().unwrap().take().unwrap();
    assert_eq!(log.replies, [(false, Ok(TestMsg { data: 42 }))]);
    assert_eq!(log.blocking, Some(Err(NodeDeclError::Runtime)));
}

// =============================================================================
// Note on absent e2e pub→sub test
// =============================================================================
//
// The task RFC names an executor_component_runtime_drives_talker_listener_e2e
// integration test. zenoh-pico has a "write filter" caveat documented inline
// at `tests/trigger_conditions.rs:5`: in-process zenoh pub/sub doesn't work
// regardless of whether the endpoints share a session or run in distinct
// `Executor`s within the same OS process. The companion `loan_e2e` test
// (which IS designed around two-executor-one-zenohd) currently link-fails on
// `main` for a separate reason (rust-lld undefined `nros_platform_*` symbols
// — pre-existing, not introduced here). A true e2e Talker / Listener
// exchange therefore needs an out-of-process fixture pair, which the runtime
// API supports the same way the existing `examples/linux/rust/{talker,
// listener}` consume `Executor::open` directly — the runtime adds the
// wrap-each-binary-in-`ExecutorNodeRuntime` step without changing the
// pub/sub data path. See the M.5.a.3 BSP baker wave for that lifecycle test.
//
// What this file does prove for M.5.a.2:
// * `runtime_registers_single_component_and_spins_once` — the
//   `ExecutableNode::on_callback` dispatch fires for a real
//   live-executor timer.
// * `runtime_creates_publisher_for_declared_entity` — the publisher
//   resolver path is materialised and `CallbackCtx::publish` resolves
//   without error.
// * `runtime_propagates_init_failure` — the runtime rolls back a failed
//   component registration cleanly.

// =============================================================================
// GitHub #7437 -- a request sent from a callback, by a component with no tick.
// =============================================================================

#[derive(Default)]
struct CallbackSendLog {
    sends: u32,
    no_callback: Option<NodeResult<()>>,
    second_send: Option<NodeResult<()>>,
    replies: Vec<(bool, bool, NodeResult<TestMsg>)>,
}

static CALLBACK_SEND_LOG: std::sync::Mutex<Option<CallbackSendLog>> = std::sync::Mutex::new(None);

/// No tick: it sends from its timer's callback, and resends from the next one
/// only after a call ended without a reply (the server not yet discovered).
struct CallbackCaller;
impl Component for CallbackCaller {
    const NAME: &'static str = "callback_caller";
    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let mut node = ctx.create_node(NodeOptions::new("callback_caller"))?;
        node.create_timer_for_callback_name("on_tick", nros::TimerDuration::from_millis(10))?;
        node.create_service_client_for_name::<TestSrv>("/cb_no_callback")?;
        node.create_service_client_with_callback_for_name::<TestSrv>("/async_call", "on_sum")
            .map(|_| ())
    }
}
impl ExecutableNode for CallbackCaller {
    type State = ();
    const HAS_TICK: bool = false;
    fn init() -> Self::State {}
    fn on_callback(_s: &mut (), cb: Callback<'_>, ctx: &mut CallbackCtx<'_>) {
        let mut log = CALLBACK_SEND_LOG.lock().unwrap();
        let log = log.get_or_insert_default();
        match cb.as_str() {
            "on_sum" => log.replies.push((
                ctx.reply_timed_out(),
                ctx.send_failed(),
                ctx.message::<TestMsg>(),
            )),
            "on_tick" => {
                if log.replies.iter().any(|r| r.2.is_ok()) {
                    return;
                }
                // Busy while a request is queued or waits for its reply.
                if ctx
                    .send_request_for_name::<TestMsg, 64>("/async_call", &TestMsg { data: 41 })
                    .is_err()
                {
                    return;
                }
                log.sends += 1;
                log.second_send.get_or_insert(
                    ctx.send_request_for_name::<TestMsg, 64>("/async_call", &TestMsg { data: 1 }),
                );
                log.no_callback.get_or_insert(
                    ctx.send_request_for_name::<TestMsg, 64>(
                        "/cb_no_callback",
                        &TestMsg { data: 1 },
                    ),
                );
            }
            other => panic!("unexpected callback {other}"),
        }
    }
}

/// A component with no tick sends from a callback, to a server on its own
/// executor, and gets the reply in its reply callback. A second send while the
/// first is queued answers `Busy` at the call.
#[rstest]
fn a_component_with_no_tick_sends_from_a_callback_and_gets_its_reply(zenohd_unique: ZenohRouter) {
    require_zenohd();
    let locator = zenohd_unique.locator();
    let config = ExecutorConfig::new(&locator)
        .node_name("callback_send")
        .domain_id(183);
    let executor = Executor::open(&config).expect("Executor::open failed");
    let runtime = ExecutorNodeRuntime::from_executor(executor);
    // SAFETY: as the tests above.
    let core = unsafe {
        nros::levels::LevelCore::new(
            runtime,
            2,
            1,
            core::ptr::NonNull::<u8>::dangling().as_ptr().cast(),
            tick_lock,
            tick_unlock,
            tick_thread_id,
        )
    }
    .expect("a two-level core");
    // SAFETY: nothing borrowed leaves the closure.
    unsafe {
        core.with_runtime(|rt| {
            rt.register_node::<AsyncIncrement>().expect("the server");
            rt.register_node::<CallbackCaller>().expect("the caller");
        })
    };
    tick_wait("no reply reached the callback", || {
        // SAFETY: this is the boot level's thread.
        let _ = unsafe { core.spin_boot_once(Duration::from_millis(5)) };
        CALLBACK_SEND_LOG
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|l| l.replies.iter().any(|r| r.2.is_ok()))
    });
    let log = CALLBACK_SEND_LOG.lock().unwrap().take().unwrap();
    assert_eq!(log.second_send, Some(Err(NodeDeclError::Busy)));
    assert_eq!(log.no_callback, Some(Err(NodeDeclError::NoReplyCallback)));
    let answered: Vec<_> = log.replies.iter().filter(|r| r.2.is_ok()).collect();
    assert_eq!(answered, [&(false, false, Ok(TestMsg { data: 42 }))]);
    // Every call ends in the reply callback: one per send.
    assert_eq!(log.replies.len() as u32, log.sends, "{:?}", log.replies);
    assert!(
        log.replies.iter().all(|r| !r.1),
        "no send failed: {:?}",
        log.replies
    );
}
