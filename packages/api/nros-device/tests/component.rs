//! A component opens a worker and a stage in `register`, receives each result
//! in `on_callback` under the stage's callback name, and submits by stage
//! name, through a real executor over a stub RMW backend registered by name:
//! no network, no router.

extern crate nros_platform_cffi as _;

use core::{
    ffi::{c_char, c_void},
    time::Duration,
};
use std::sync::{Mutex, Once};

use nros::{
    Callback, CallbackCtx, Component, ComponentSlotStorage, DeclarativeNode, EntityBounds,
    ExecutableNode, NodeContext, NodeDeclError, NodeOptions, NodeResult, TickCtx, TimerDuration,
};
use nros_device::{
    Capture, DeviceError, JobClass, PortCell, Raw, StageResult, WorkerHandle, WorkerPortOps,
    mock::{MockControl, MockMode, MockWorker},
    sys,
};
use nros_node::executor::{Executor, ExecutorConfig};
use nros_rmw_cffi::{
    EMPTY_VTABLE, NROS_RMW_READINESS_NOTIFY, NROS_RMW_RET_OK, NROS_RMW_RET_UNSUPPORTED,
    NrosRmwClient, NrosRmwNode, NrosRmwPublisher, NrosRmwQos, NrosRmwRet, NrosRmwService,
    NrosRmwSession, NrosRmwSessionOptions, NrosRmwSubscription, NrosRmwVtable,
    nros_rmw_cffi_register_named, rmw_session_t,
};

// ------------------------------------------------------------ stub backend

// The full stub set: registration refuses a vtable with a missing slot.
unsafe extern "C" fn stub_open(
    _: *const c_char,
    _: u8,
    _: u32,
    _: *const c_char,
    _: *const NrosRmwSessionOptions,
    out: *mut NrosRmwSession,
) -> NrosRmwRet {
    unsafe { (*out).backend_data = std::ptr::dangling_mut::<c_void>() };
    NROS_RMW_RET_OK
}
unsafe extern "C" fn stub_close(_: *mut NrosRmwSession) -> NrosRmwRet {
    NROS_RMW_RET_OK
}
unsafe extern "C" fn stub_drive_io(_: *mut NrosRmwSession, _: i32) -> NrosRmwRet {
    NROS_RMW_RET_OK
}
unsafe extern "C" fn stub_create_publisher(
    _: *const NrosRmwNode,
    _: *const nros_rmw_cffi::generated::rmw_message_type_support_t,
    _: *const c_char,
    _: u32,
    _: *const NrosRmwQos,
    _: *const nros_rmw_cffi::rmw_publisher_options_t,
    _: *mut NrosRmwPublisher,
) -> NrosRmwRet {
    NROS_RMW_RET_UNSUPPORTED
}
unsafe extern "C" fn stub_destroy_publisher(_: *mut NrosRmwPublisher) -> NrosRmwRet {
    NROS_RMW_RET_OK
}
unsafe extern "C" fn stub_publish_raw(
    _: *const NrosRmwPublisher,
    _: nros_rmw_cffi::generated::rmw_byte_span_t,
) -> NrosRmwRet {
    NROS_RMW_RET_UNSUPPORTED
}
unsafe extern "C" fn stub_create_subscription(
    _: *const NrosRmwNode,
    _: *const nros_rmw_cffi::generated::rmw_message_type_support_t,
    _: *const core::ffi::c_char,
    _: u32,
    _: *const NrosRmwQos,
    _: *const nros_rmw_cffi::rmw_subscription_options_t,
    _: *mut NrosRmwSubscription,
) -> NrosRmwRet {
    NROS_RMW_RET_UNSUPPORTED
}
unsafe extern "C" fn stub_destroy_subscription(_: *mut NrosRmwSubscription) -> NrosRmwRet {
    NROS_RMW_RET_OK
}
unsafe extern "C" fn stub_take(
    _: *const NrosRmwSubscription,
    _: *mut nros_rmw_cffi::generated::rmw_mut_byte_span_t,
    taken: *mut bool,
) -> NrosRmwRet {
    unsafe { *taken = false };
    NROS_RMW_RET_OK
}
unsafe extern "C" fn stub_has_data(
    _: *mut NrosRmwSubscription,
    out_has_data: *mut bool,
) -> NrosRmwRet {
    // Phase 376 W3.d step A — flag out, status returned.
    unsafe { *out_has_data = false };
    NROS_RMW_RET_OK
}
unsafe extern "C" fn stub_create_service(
    _: *const NrosRmwNode,
    _: *const nros_rmw_cffi::generated::rmw_service_type_support_t,
    _: *const core::ffi::c_char,
    _: u32,
    _: *const NrosRmwQos,
    _: *const nros_rmw_cffi::generated::rmw_service_options_t,
    _: *mut NrosRmwService,
) -> NrosRmwRet {
    NROS_RMW_RET_UNSUPPORTED
}
unsafe extern "C" fn stub_destroy_service(_: *mut NrosRmwService) -> NrosRmwRet {
    NROS_RMW_RET_OK
}
unsafe extern "C" fn stub_take_request(
    _: *const NrosRmwService,
    _: *mut nros_rmw_cffi::generated::rmw_mut_byte_span_t,
    _: *mut i64,
    taken: *mut bool,
) -> NrosRmwRet {
    unsafe { *taken = false };
    NROS_RMW_RET_OK
}
unsafe extern "C" fn stub_has_request(
    _: *mut NrosRmwService,
    out_has_request: *mut bool,
) -> NrosRmwRet {
    // Phase 376 W3.d step A — flag out, status returned.
    unsafe { *out_has_request = false };
    NROS_RMW_RET_OK
}
unsafe extern "C" fn stub_send_response(
    _: *const NrosRmwService,
    _: i64,
    _: nros_rmw_cffi::generated::rmw_byte_span_t,
) -> NrosRmwRet {
    NROS_RMW_RET_UNSUPPORTED
}
unsafe extern "C" fn stub_create_client(
    _: *const NrosRmwNode,
    _: *const nros_rmw_cffi::generated::rmw_service_type_support_t,
    _: *const c_char,
    _: u32,
    _: *const NrosRmwQos,
    _: *const nros_rmw_cffi::generated::rmw_client_options_t,
    out: *mut NrosRmwClient,
) -> NrosRmwRet {
    unsafe { (*out).backend_data = std::ptr::dangling_mut::<c_void>() };
    NROS_RMW_RET_OK
}
unsafe extern "C" fn stub_destroy_client(_: *mut NrosRmwClient) -> NrosRmwRet {
    NROS_RMW_RET_OK
}
/// The server is never visible, so the wait runs to its deadline.
unsafe extern "C" fn stub_server_available(
    _: *const NrosRmwClient,
    out_available: *mut bool,
) -> NrosRmwRet {
    unsafe { *out_available = false };
    NROS_RMW_RET_OK
}
/// The stub honours what the test asks for: RELIABLE, VOLATILE, KEEP_LAST, depth.
unsafe extern "C" fn stub_qos(_: *const rmw_session_t, out_mask: *mut u32) -> NrosRmwRet {
    unsafe { *out_mask = 0b1_1011 };
    NROS_RMW_RET_OK
}
unsafe extern "C" fn stub_readiness(
    _: *const rmw_session_t,
    out_kind: *mut u8,
    out_handle: *mut i32,
) -> NrosRmwRet {
    unsafe {
        *out_kind = NROS_RMW_READINESS_NOTIFY as u8;
        *out_handle = -1;
    }
    NROS_RMW_RET_OK
}

static VTABLE: NrosRmwVtable = NrosRmwVtable {
    create_session: Some(stub_open),
    destroy_session: Some(stub_close),
    drive_io: Some(stub_drive_io),
    create_publisher: Some(stub_create_publisher),
    destroy_publisher: Some(stub_destroy_publisher),
    publish: Some(stub_publish_raw),
    create_subscription: Some(stub_create_subscription),
    destroy_subscription: Some(stub_destroy_subscription),
    take: Some(stub_take),
    has_data: Some(stub_has_data),
    create_service: Some(stub_create_service),
    destroy_service: Some(stub_destroy_service),
    take_request: Some(stub_take_request),
    has_request: Some(stub_has_request),
    send_response: Some(stub_send_response),
    create_client: Some(stub_create_client),
    destroy_client: Some(stub_destroy_client),
    service_server_is_available: Some(stub_server_available),
    readiness_source: Some(stub_readiness),
    supported_qos_policies: Some(stub_qos),
    ..EMPTY_VTABLE
};

fn executor() -> Executor<'static> {
    static REGISTER: Once = Once::new();
    REGISTER.call_once(|| {
        // SAFETY: a NUL-terminated name and a vtable that lives for the process.
        let ret = unsafe { nros_rmw_cffi_register_named(c"device_stub".as_ptr(), &VTABLE) };
        assert_eq!(ret, NROS_RMW_RET_OK, "register the stub backend");
    });
    Executor::open(&ExecutorConfig::new("stub/0")).expect("an executor over the stub")
}

fn job(input: &'static [u8]) -> sys::nros_device_job_t {
    let output: &'static mut [u8] = Box::leak(vec![0u8; input.len()].into_boxed_slice());
    sys::nros_device_job_t {
        op: core::ptr::null(),
        input: sys::nros_device_buffer_t {
            data: input.as_ptr() as *mut c_void,
            size: input.len(),
        },
        output: sys::nros_device_buffer_t {
            data: output.as_mut_ptr().cast(),
            size: output.len(),
        },
    }
}

/// Spin until `done` holds, or fail after a generous bound.
fn spin_until(executor: &mut Executor<'static>, what: &str, done: impl Fn() -> bool) {
    for _ in 0..2000 {
        executor.spin_once(Duration::ZERO);
        if done() {
            return;
        }
        std::thread::sleep(Duration::from_micros(500));
    }
    panic!("timed out waiting for {what}: {}", dump());
}

/// A few more spins, for a test that checks nothing more arrives.
fn spin_some(executor: &mut Executor<'static>) {
    for _ in 0..20 {
        executor.spin_once(Duration::ZERO);
        std::thread::sleep(Duration::from_micros(200));
    }
}

// ------------------------------------------------------------ the component

const CAPTURE: Capture = Capture::new(Duration::from_millis(7), 1_700_000_000_123_456_789);

/// A second job class, to show a stage refuses the wrong one.
enum Other {}
impl JobClass for Other {
    type Job = sys::nros_device_job_t;
    unsafe fn view(raw: &sys::nros_device_job_t) -> &Self::Job {
        raw
    }
    fn to_raw(job: &Self::Job) -> sys::nros_device_job_t {
        *job
    }
}

/// What a stage result looked like when the component read it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Got {
    status: Result<(), DeviceError>,
    length: usize,
    output: usize,
    bytes: [u8; 4],
    capture: Capture,
    sec: i32,
    nanosec: u32,
}

fn got(r: StageResult) -> Got {
    let mut bytes = [0u8; 4];
    let n = r.length().min(4);
    if n > 0 {
        // SAFETY: the leaked output buffer the mock wrote `length` bytes of.
        let src = unsafe { std::slice::from_raw_parts(r.output().data as *const u8, n) };
        bytes[..n].copy_from_slice(src);
    }
    Got {
        status: r.status(),
        length: r.length(),
        output: r.output().data as usize,
        bytes,
        capture: r.capture(),
        sec: r.stamp().sec,
        nanosec: r.stamp().nanosec,
    }
}

/// Where the component submits its first job.
#[derive(Clone, Copy, PartialEq)]
enum First {
    /// From its first tick (`TickCtx`).
    Tick,
    /// From a 1 ms timer's first call (`CallbackCtx`).
    Timer,
    /// Nowhere: the timer reads `result` instead.
    TimerReadsResult,
    /// From each tick until two jobs are accepted (a busy stage refuses the
    /// rest, and those are not kept).
    TwoFromTicks,
}

/// What the component does with a stage result.
#[derive(Clone, Copy, PartialEq)]
enum OnResult {
    /// Read it.
    Read,
    /// Read it; after the first, submit the next job from inside the callback.
    Resubmit,
    /// Read it; after the first, submit twice in a row.
    SubmitTwice,
    /// Read it as the wrong class, and submit to the stage as the wrong class.
    WrongClass,
    /// Read it, then submit to a stage name that does not exist.
    UnknownName,
}

#[derive(Clone, Copy)]
struct Plan {
    device: &'static WorkerHandle<Raw>,
    /// The input of every job the component submits to `detector`.
    input: &'static [u8],
    /// The callback name the `detector` stage is bound to.
    callback: &'static str,
    first: First,
    on_result: OnResult,
    /// Open `detector` a second time.
    twice: bool,
    /// A second stage, `tracker`, of class `Other`.
    other: Option<&'static WorkerHandle<Other>>,
}

/// What one test component saw. Indexed by the component's `ID`.
#[derive(Default)]
struct Seen {
    callbacks: Vec<String>,
    results: Vec<Result<Got, DeviceError>>,
    submits: Vec<Result<(), DeviceError>>,
    timer_result: Option<Result<Got, DeviceError>>,
    second_stage: Option<NodeResult<()>>,
    unread: usize,
}

static PLANS: [Mutex<Option<Plan>>; 16] = [const { Mutex::new(None) }; 16];
static SEEN: [Mutex<Option<Seen>>; 16] = [const { Mutex::new(None) }; 16];

fn plan(id: usize) -> Plan {
    PLANS[id].lock().unwrap().expect("the test sets a plan")
}

fn seen<R>(id: usize, f: impl FnOnce(&mut Seen) -> R) -> R {
    let mut row = SEEN[id].lock().unwrap();
    f(row.get_or_insert_with(Seen::default))
}

const M: usize = nros::config::MAX_CELL_ENTITIES;
const EXT_ROWS: usize = 4;
type Store<C> = ComponentSlotStorage<C, 1, M, M, M, M, M, M, EXT_ROWS>;

/// Install `$t` on `$ex` the way `nros::node!` does: its cell placed in
/// static storage.
macro_rules! install {
    ($ex:ident, $t:ty) => {{
        static STORE: Store<$t> = Store::<$t>::new();
        // SAFETY: the test's live executor, valid for the call.
        unsafe { nros::__macro::install_node_typed_in((&raw mut $ex).cast::<c_void>(), &STORE) }
    }};
}

struct Comp<const ID: usize>;

impl<const ID: usize> Component for Comp<ID> {
    const NAME: &'static str = "stage_probe";
    const ENTITY_BOUNDS: EntityBounds = EntityBounds::knob_caps().with_extensions(EXT_ROWS);

    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        let plan = plan(ID);
        {
            let mut node = ctx.create_node(NodeOptions::new("stage_probe"))?;
            // Every component has a timer: the executor skips the component
            // ticks on a pass its trigger refuses (an idle device slot alone),
            // and a due timer passes it.
            // GitHub #7872: remove once the single executor ticks components on idle spins.
            node.create_timer_for_callback_name("on_timer", TimerDuration::from_millis(1))?;
        }
        let worker = nros_device::worker(ctx, plan.device)?;
        nros_device::stage::<Raw>(ctx, worker, "detector", plan.callback)?;
        if plan.twice {
            let again = nros_device::stage::<Raw>(ctx, worker, "detector", "on_again");
            seen(ID, |s| s.second_stage = Some(again));
        }
        if let Some(device) = plan.other {
            let worker = nros_device::worker(ctx, device)?;
            nros_device::stage::<Other>(ctx, worker, "tracker", "on_track")?;
        }
        Ok(())
    }
}

fn submit<X: nros::extension::HasCall>(id: usize, ctx: &mut X, name: &str) {
    let r = nros_device::submit_for_name::<Raw>(ctx, name, &job(plan(id).input), CAPTURE);
    seen(id, |s| s.submits.push(r));
}

impl<const ID: usize> ExecutableNode for Comp<ID> {
    /// Ticks so far.
    type State = u32;

    fn init() -> Self::State {
        0
    }

    fn tick(ticks: &mut u32, ctx: &mut TickCtx<'_>) {
        *ticks += 1;
        let plan = plan(ID);
        if *ticks == 1 && plan.first == First::Tick {
            submit(ID, ctx, "detector");
        }
        if plan.first == First::TwoFromTicks && seen(ID, |s| s.submits.len()) < 2 {
            let r = nros_device::submit_for_name::<Raw>(ctx, "detector", &job(plan.input), CAPTURE);
            if r != Err(DeviceError::Busy) {
                seen(ID, |s| s.submits.push(r));
            }
        }
        let unread = nros_device::__unread_results(ctx);
        seen(ID, |s| s.unread = unread);
    }

    fn on_callback(_: &mut u32, cb: Callback<'_>, ctx: &mut CallbackCtx<'_>) {
        let plan = plan(ID);
        let first_call = seen(ID, |s| {
            let first = !s.callbacks.iter().any(|c| c == cb.as_str());
            s.callbacks.push(cb.as_str().into());
            first
        });
        match cb.as_str() {
            "on_timer" if first_call => match plan.first {
                First::Timer => submit(ID, ctx, "detector"),
                First::TimerReadsResult => {
                    let r = nros_device::result::<Raw>(ctx).map(got);
                    seen(ID, |s| s.timer_result = Some(r));
                }
                First::Tick | First::TwoFromTicks => {}
            },
            "on_result" => {
                if plan.on_result == OnResult::WrongClass {
                    let r = nros_device::result::<Other>(ctx).map(got);
                    seen(ID, |s| s.results.push(r));
                    let r = nros_device::submit_for_name::<Other>(
                        ctx,
                        "detector",
                        &job(b"abcd"),
                        CAPTURE,
                    );
                    seen(ID, |s| s.submits.push(r));
                    return;
                }
                let r = nros_device::result::<Raw>(ctx).map(got);
                let n = seen(ID, |s| {
                    s.results.push(r);
                    s.results.len()
                });
                match plan.on_result {
                    OnResult::Resubmit if n == 1 => submit(ID, ctx, "detector"),
                    OnResult::SubmitTwice if n == 1 => {
                        submit(ID, ctx, "detector");
                        submit(ID, ctx, "detector");
                    }
                    OnResult::UnknownName => submit(ID, ctx, "nope"),
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

/// Everything every component saw, for a timeout's message.
fn dump() -> String {
    let mut out = String::new();
    for (id, row) in SEEN.iter().enumerate() {
        if let Some(s) = row.lock().unwrap().as_ref() {
            out += &format!(
                "\n[{id}] callbacks {:?} submits {:?} results {:?} unread {}",
                s.callbacks, s.submits, s.results, s.unread
            );
        }
    }
    out
}

fn start<const ID: usize>(plan: Plan) {
    *PLANS[ID].lock().unwrap() = Some(plan);
}

fn results(id: usize) -> Vec<Result<Got, DeviceError>> {
    seen(id, |s| s.results.clone())
}

fn submits(id: usize) -> Vec<Result<(), DeviceError>> {
    seen(id, |s| s.submits.clone())
}

fn expected(status: Result<(), DeviceError>) -> Got {
    Got {
        status,
        length: 4,
        output: 0,
        bytes: *b"abcd",
        capture: CAPTURE,
        sec: 1_700_000_000,
        nanosec: 123_456_789,
    }
}

/// `got` without the output address, which each job leaks afresh.
fn sans_output(r: &Result<Got, DeviceError>) -> Result<Got, DeviceError> {
    r.map(|g| Got { output: 0, ..g })
}

// ------------------------------------------------------------ tests

/// A job submitted from a timer callback: its result runs `on_callback` under
/// the stage's callback name, and `result` hands the whole `StageResult`.
#[test]
fn a_stage_result_reaches_on_callback_under_its_name() {
    static CTRL: MockControl = MockControl::new(MockMode::Immediate);
    static NPU: PortCell<MockWorker> = PortCell::new(MockWorker::new(&CTRL));
    static NPU0: WorkerHandle<Raw> = WorkerHandle::new(&NPU);
    start::<0>(Plan {
        device: &NPU0,
        input: b"abcd",
        callback: "on_result",
        first: First::Timer,
        on_result: OnResult::Read,
        twice: false,
        other: None,
    });
    let mut ex = executor();
    assert_eq!(install!(ex, Comp<0>), 0, "install the component");
    spin_until(&mut ex, "the result", || !results(0).is_empty());

    assert_eq!(submits(0), [Ok(())]);
    let got = results(0);
    assert_eq!(got.len(), 1);
    assert_eq!(sans_output(&got[0]), Ok(expected(Ok(()))));
    assert_ne!(got[0].unwrap().output, 0, "the job's own output buffer");
    assert!(seen(0, |s| s.callbacks.iter().any(|c| c == "on_result")));
    assert_eq!(CTRL.submitted(), 1);
}

/// The stage is free again before its result callback runs, so the callback
/// can submit the next job; that job's result arrives too.
#[test]
fn submit_from_inside_the_result_callback_is_accepted() {
    static CTRL: MockControl = MockControl::new(MockMode::Immediate);
    static NPU: PortCell<MockWorker> = PortCell::new(MockWorker::new(&CTRL));
    static NPU0: WorkerHandle<Raw> = WorkerHandle::new(&NPU);
    start::<1>(Plan {
        device: &NPU0,
        input: b"abcd",
        callback: "on_result",
        first: First::Tick,
        on_result: OnResult::Resubmit,
        twice: false,
        other: None,
    });
    let mut ex = executor();
    assert_eq!(install!(ex, Comp<1>), 0, "install the component");
    spin_until(&mut ex, "two results", || results(1).len() >= 2);

    assert_eq!(submits(1), [Ok(()), Ok(())], "the resubmit is accepted");
    let got = results(1);
    assert_eq!(got.len(), 2);
    for r in &got {
        assert_eq!(sans_output(r), Ok(expected(Ok(()))));
    }
    assert_eq!(CTRL.submitted(), 2);
}

/// A result whose status is an error still frees the stage: the callback that
/// reads it can submit again.
#[test]
fn submit_from_a_failed_result_is_accepted() {
    static CTRL: MockControl = MockControl::new(MockMode::Immediate);
    static NPU: PortCell<MockWorker> = PortCell::new(MockWorker::new(&CTRL));
    static NPU0: WorkerHandle<Raw> = WorkerHandle::new(&NPU);
    start::<2>(Plan {
        device: &NPU0,
        input: b"abcd",
        callback: "on_result",
        first: First::Tick,
        on_result: OnResult::Resubmit,
        twice: false,
        other: None,
    });
    CTRL.fail_next(DeviceError::Rejected);
    let mut ex = executor();
    assert_eq!(install!(ex, Comp<2>), 0, "install the component");
    spin_until(&mut ex, "two results", || results(2).len() >= 2);

    assert_eq!(submits(2), [Ok(()), Ok(())]);
    let got = results(2);
    assert_eq!(
        got[0].map(|g| g.status),
        Ok(Err(DeviceError::Rejected)),
        "the device's refusal is the first result's status"
    );
    assert_eq!(sans_output(&got[1]), Ok(expected(Ok(()))));
}

/// One job at a time: a second submit while the first runs is refused at
/// once, as a `DeviceError`, and never reaches the port.
#[test]
fn a_busy_stage_refuses_at_once() {
    static CTRL: MockControl = MockControl::new(MockMode::Immediate);
    static NPU: PortCell<MockWorker> = PortCell::new(MockWorker::new(&CTRL));
    static NPU0: WorkerHandle<Raw> = WorkerHandle::new(&NPU);
    start::<3>(Plan {
        device: &NPU0,
        input: b"abcd",
        callback: "on_result",
        first: First::Tick,
        on_result: OnResult::SubmitTwice,
        twice: false,
        other: None,
    });
    let mut ex = executor();
    assert_eq!(install!(ex, Comp<3>), 0, "install the component");
    spin_until(&mut ex, "two results", || results(3).len() >= 2);
    spin_some(&mut ex);

    assert_eq!(
        submits(3),
        [Ok(()), Ok(()), Err(DeviceError::Busy)],
        "the second submit in one callback is refused"
    );
    assert_eq!(results(3).len(), 2, "the refused job has no result");
    assert_eq!(
        CTRL.submitted(),
        2,
        "the refused job never reached the port"
    );
}

/// A stage name the component never opened is an error, not a silent no-op.
#[test]
fn an_unknown_stage_name_is_an_error() {
    static CTRL: MockControl = MockControl::new(MockMode::Immediate);
    static NPU: PortCell<MockWorker> = PortCell::new(MockWorker::new(&CTRL));
    static NPU0: WorkerHandle<Raw> = WorkerHandle::new(&NPU);
    start::<4>(Plan {
        device: &NPU0,
        input: b"abcd",
        callback: "on_result",
        first: First::Tick,
        on_result: OnResult::UnknownName,
        twice: false,
        other: None,
    });
    let mut ex = executor();
    assert_eq!(install!(ex, Comp<4>), 0, "install the component");
    spin_until(&mut ex, "the result", || !results(4).is_empty());

    assert_eq!(submits(4), [Ok(()), Err(DeviceError::UnknownStage)]);
    assert_eq!(CTRL.submitted(), 1);
}

/// The first job submitted from the component's `tick`: the same
/// `submit_for_name` serves `TickCtx` and `CallbackCtx`.
#[test]
fn submit_from_tick_is_accepted() {
    static CTRL: MockControl = MockControl::new(MockMode::Immediate);
    static NPU: PortCell<MockWorker> = PortCell::new(MockWorker::new(&CTRL));
    static NPU0: WorkerHandle<Raw> = WorkerHandle::new(&NPU);
    start::<5>(Plan {
        device: &NPU0,
        input: b"abcd",
        callback: "on_result",
        first: First::Tick,
        on_result: OnResult::Read,
        twice: false,
        other: None,
    });
    let mut ex = executor();
    assert_eq!(install!(ex, Comp<5>), 0, "install the component");
    spin_until(&mut ex, "the result", || !results(5).is_empty());

    assert_eq!(submits(5), [Ok(())]);
    assert_eq!(sans_output(&results(5)[0]), Ok(expected(Ok(()))));
}

/// `result` in a callback that is not a stage result (a timer) is refused.
#[test]
fn result_outside_a_stage_dispatch_is_refused() {
    static CTRL: MockControl = MockControl::new(MockMode::Immediate);
    static NPU: PortCell<MockWorker> = PortCell::new(MockWorker::new(&CTRL));
    static NPU0: WorkerHandle<Raw> = WorkerHandle::new(&NPU);
    start::<6>(Plan {
        device: &NPU0,
        input: b"abcd",
        callback: "on_result",
        first: First::TimerReadsResult,
        on_result: OnResult::Read,
        twice: false,
        other: None,
    });
    let mut ex = executor();
    assert_eq!(install!(ex, Comp<6>), 0, "install the component");
    spin_until(&mut ex, "the timer", || {
        seen(6, |s| s.timer_result.is_some())
    });

    assert_eq!(
        seen(6, |s| s.timer_result),
        Some(Err(DeviceError::NotAStageResult))
    );
}

/// A result read as another class, and a submit to a stage of another class,
/// are refused; the refused read leaves the result unread, so it is counted
/// and its stage named in one log line.
#[test]
fn result_with_the_wrong_class_is_refused() {
    capture_lines();
    static CTRL: MockControl = MockControl::new(MockMode::Immediate);
    static NPU: PortCell<MockWorker> = PortCell::new(MockWorker::new(&CTRL));
    static NPU0: WorkerHandle<Raw> = WorkerHandle::new(&NPU);
    static CTRL2: MockControl = MockControl::new(MockMode::Immediate);
    static NPU2: PortCell<MockWorker> = PortCell::new(MockWorker::new(&CTRL2));
    static OPS2: WorkerPortOps = WorkerPortOps::of(&NPU2);
    // SAFETY: a complete operation table that lives for the process; the
    // class is only a marker here (`Other`'s job is the ABI job).
    static TRK0: WorkerHandle<Other> = unsafe { WorkerHandle::from_c(OPS2.raw()) };
    start::<7>(Plan {
        device: &NPU0,
        input: b"abcd",
        callback: "on_result",
        first: First::Tick,
        on_result: OnResult::WrongClass,
        twice: false,
        other: Some(&TRK0),
    });
    let mut ex = executor();
    assert_eq!(install!(ex, Comp<7>), 0, "install the component");
    spin_until(&mut ex, "the result", || !results(7).is_empty());

    spin_until(&mut ex, "the unread count", || seen(7, |s| s.unread) == 1);
    spin_some(&mut ex);

    assert_eq!(results(7), [Err(DeviceError::WrongClass)]);
    assert_eq!(submits(7), [Ok(()), Err(DeviceError::WrongClass)]);
    assert_eq!(CTRL2.submitted(), 0);
    assert_eq!(seen(7, |s| s.unread), 1, "the refused read left it unread");
    // No other test leaves a `detector` result unread under `on_result`.
    let naming = lines_naming("`detector`", "`on_result`");
    assert_eq!(naming.len(), 1, "one line names the stage: {naming:?}");
}

/// Two stages under one name: the second is refused at registration.
#[test]
fn a_second_stage_with_the_same_name_is_refused() {
    static CTRL: MockControl = MockControl::new(MockMode::Immediate);
    static NPU: PortCell<MockWorker> = PortCell::new(MockWorker::new(&CTRL));
    static NPU0: WorkerHandle<Raw> = WorkerHandle::new(&NPU);
    start::<8>(Plan {
        device: &NPU0,
        input: b"abcd",
        callback: "on_result",
        first: First::Tick,
        on_result: OnResult::Read,
        twice: true,
        other: None,
    });
    let mut ex = executor();
    assert_eq!(install!(ex, Comp<8>), 0, "install the component");
    let again = seen(8, |s| s.second_stage);
    assert!(matches!(again, Some(Err(_))), "{again:?}");

    // The refused stage registered nothing: the executor's next slot is the
    // one a component that opens the stage once leaves.
    static CTRL1: MockControl = MockControl::new(MockMode::Immediate);
    static NPU1: PortCell<MockWorker> = PortCell::new(MockWorker::new(&CTRL1));
    static NPU10: WorkerHandle<Raw> = WorkerHandle::new(&NPU1);
    start::<10>(Plan {
        device: &NPU10,
        input: b"abcd",
        twice: false,
        ..plan(8)
    });
    let mut once = executor();
    assert_eq!(install!(once, Comp<10>), 0, "install the baseline");
    let next = |ex: &mut Executor<'static>| ex.register_device(|| {}).unwrap().0.slot();
    assert_eq!(
        next(&mut ex),
        next(&mut once),
        "no slot for the refused stage"
    );

    // The first stage still works.
    spin_until(&mut ex, "the result", || !results(8).is_empty());
    spin_some(&mut ex);
    assert_eq!(results(8).len(), 1);
    assert!(seen(8, |s| !s.callbacks.iter().any(|c| c == "on_again")));
}

/// Every log line, so a test can find the one naming its stage.
struct Lines(Mutex<Vec<String>>);
impl nros_log::LogSink for Lines {
    fn log(&self, record: &nros_log::Record<'_>) {
        self.0.lock().unwrap().push(record.message.into());
    }
}
static LINES: Lines = Lines(Mutex::new(Vec::new()));

/// Install the capturing sink, once per process: under nextest each test is
/// its own process, under `cargo test` they share one.
fn capture_lines() {
    static INSTALLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let installed = *INSTALLED.get_or_init(|| nros_log::add_sink(&LINES));
    assert!(installed, "install the capturing sink");
}

/// Log lines that name both `a` and `b`.
fn lines_naming(a: &str, b: &str) -> Vec<String> {
    LINES
        .0
        .lock()
        .unwrap()
        .iter()
        .filter(|l| l.contains(a) && l.contains(b))
        .cloned()
        .collect()
}

/// A stage bound to a callback name the component does not handle: each of
/// its results is reported and counted, not dropped silently, and the stage is
/// named in one log line however many results go unread.
#[test]
fn a_misspelt_callback_name_reports_the_result() {
    capture_lines();
    static CTRL: MockControl = MockControl::new(MockMode::Immediate);
    static NPU: PortCell<MockWorker> = PortCell::new(MockWorker::new(&CTRL));
    static NPU0: WorkerHandle<Raw> = WorkerHandle::new(&NPU);
    start::<9>(Plan {
        device: &NPU0,
        input: b"abcd",
        callback: "on_reslt",
        first: First::TwoFromTicks,
        on_result: OnResult::Read,
        twice: false,
        other: None,
    });
    let mut ex = executor();
    assert_eq!(install!(ex, Comp<9>), 0, "install the component");
    spin_until(&mut ex, "two unread results", || seen(9, |s| s.unread) == 2);
    spin_some(&mut ex);

    assert_eq!(submits(9), [Ok(()), Ok(())], "two jobs ran");
    assert!(results(9).is_empty(), "the handler never matched");
    assert_eq!(
        seen(9, |s| s
            .callbacks
            .iter()
            .filter(|c| *c == "on_reslt")
            .count()),
        2,
        "each result ran on_callback under the misspelt name"
    );
    assert_eq!(seen(9, |s| s.unread), 2, "both results are counted");
    let naming = lines_naming("`detector`", "`on_reslt`");
    assert_eq!(naming.len(), 1, "one line names the stage: {naming:?}");
}

/// Two stages, each bound to a callback name the component does not handle,
/// each flooded with results: one line per stage, and every result counted.
#[test]
fn two_misspelt_stages_each_get_one_line() {
    capture_lines();
    static CTRL_A: MockControl = MockControl::new(MockMode::Immediate);
    static NPU_A: PortCell<MockWorker> = PortCell::new(MockWorker::new(&CTRL_A));
    static DEV_A: WorkerHandle<Raw> = WorkerHandle::new(&NPU_A);
    static CTRL_B: MockControl = MockControl::new(MockMode::Immediate);
    static NPU_B: PortCell<MockWorker> = PortCell::new(MockWorker::new(&CTRL_B));
    static DEV_B: WorkerHandle<Raw> = WorkerHandle::new(&NPU_B);
    static ACCEPTED: Mutex<[usize; 2]> = Mutex::new([0; 2]);
    static UNREAD: Mutex<usize> = Mutex::new(0);
    const STAGES: [&str; 2] = ["flood_a", "flood_b"];

    struct Flood;
    impl Component for Flood {
        const NAME: &'static str = "flood";
        const ENTITY_BOUNDS: EntityBounds = EntityBounds::knob_caps().with_extensions(EXT_ROWS);
        fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
            {
                let mut node = ctx.create_node(NodeOptions::new("flood"))?;
                // GitHub #7872: remove once the single executor ticks components on idle spins.
                node.create_timer_for_callback_name("on_timer", TimerDuration::from_millis(1))?;
            }
            let a = nros_device::worker(ctx, &DEV_A)?;
            nros_device::stage::<Raw>(ctx, a, STAGES[0], "on_flood_a_typo")?;
            let b = nros_device::worker(ctx, &DEV_B)?;
            nros_device::stage::<Raw>(ctx, b, STAGES[1], "on_flood_b_typo")
        }
    }
    impl ExecutableNode for Flood {
        type State = ();
        fn init() -> Self::State {}
        fn tick(_: &mut (), ctx: &mut TickCtx<'_>) {
            for (i, name) in STAGES.iter().enumerate() {
                if ACCEPTED.lock().unwrap()[i] < 2
                    && nros_device::submit_for_name::<Raw>(ctx, name, &job(b"abcd"), CAPTURE)
                        .is_ok()
                {
                    ACCEPTED.lock().unwrap()[i] += 1;
                }
            }
            *UNREAD.lock().unwrap() = nros_device::__unread_results(ctx);
        }
        fn on_callback(_: &mut (), _: Callback<'_>, _: &mut CallbackCtx<'_>) {}
    }

    let mut ex = executor();
    assert_eq!(install!(ex, Flood), 0, "install the component");
    spin_until(&mut ex, "four unread results", || {
        *UNREAD.lock().unwrap() == 4
    });
    spin_some(&mut ex);

    assert_eq!(*ACCEPTED.lock().unwrap(), [2, 2], "two jobs per stage ran");
    assert_eq!(*UNREAD.lock().unwrap(), 4, "every result is counted");
    for name in STAGES {
        let naming = lines_naming(&format!("`{name}`"), "result");
        assert_eq!(naming.len(), 1, "one line names `{name}`: {naming:?}");
    }
}

/// A context with no component behind it cannot serve a call: a typed error,
/// never a panic.
#[test]
fn a_context_without_a_component_is_refused() {
    struct NoCell;
    impl nros::__macro::PublisherResolver for NoCell {
        fn publish_raw(&self, _: &str, _: &[u8]) -> NodeResult<()> {
            Err(NodeDeclError::Runtime)
        }
    }
    let resolver = NoCell;
    let mut ctx = CallbackCtx::new(&[], &resolver);
    assert_eq!(
        nros_device::submit_for_name::<Raw>(&mut ctx, "detector", &job(b"ab"), CAPTURE),
        Err(DeviceError::NoComponent)
    );
    assert_eq!(
        nros_device::result::<Raw>(&mut ctx).map(got),
        Err(DeviceError::NotAStageResult)
    );
    assert_eq!(nros_device::__unread_results(&mut ctx), 0);
}

// ------------------------------------------------------------ a C adapter

unsafe extern "C" {
    /// The operation table of `tests/c/fake_adapter.c`, linked through the
    /// `nros-device-c-fixture` dev-dependency.
    static nros_device_fake_adapter_ops: sys::nros_worker_port_ops_t;
}

extern crate nros_device_c_fixture as _;

/// A Rust component drives a worker port written in C, through the same
/// stage: the adapter answers a 12-byte job with status OK and the input's
/// length, and `result` hands that over whole.
#[test]
fn a_rust_component_drives_a_c_adapter() {
    // SAFETY: a complete operation table, defined in C for the process.
    static FAKE0: WorkerHandle<Raw> =
        unsafe { WorkerHandle::from_c(&nros_device_fake_adapter_ops) };
    start::<11>(Plan {
        device: &FAKE0,
        input: b"twelve bytes",
        callback: "on_result",
        first: First::Tick,
        on_result: OnResult::Read,
        twice: false,
        other: None,
    });
    let mut ex = executor();
    assert_eq!(install!(ex, Comp<11>), 0, "install the component");
    spin_until(&mut ex, "the result", || !results(11).is_empty());
    spin_some(&mut ex);

    assert_eq!(submits(11), [Ok(())]);
    let got = results(11);
    assert_eq!(got.len(), 1, "one job, one result");
    assert_eq!(
        sans_output(&got[0]),
        Ok(Got {
            length: 12,
            bytes: *b"twel",
            ..expected(Ok(()))
        }),
        "status OK, the input's length, the input copied, the job's capture"
    );
    assert_ne!(got[0].unwrap().output, 0, "the job's own output buffer");
}

// ------------------------------------------------------------ the metadata probe

/// Under the metadata probe, `register` records the stage as a device
/// callback (the entity `detector`, called back as `on_result`) and opens
/// nothing: the device is still free for the live install that follows.
#[test]
fn the_metadata_probe_records_the_stage_as_a_device_callback() {
    use nros::node_metadata::{EntityKind, MetadataRecorder, TimerKind};

    static CTRL: MockControl = MockControl::new(MockMode::Immediate);
    static NPU: PortCell<MockWorker> = PortCell::new(MockWorker::new(&CTRL));
    static NPU0: WorkerHandle<Raw> = WorkerHandle::new(&NPU);
    start::<12>(Plan {
        device: &NPU0,
        input: b"abcd",
        callback: "on_result",
        first: First::Tick,
        on_result: OnResult::Read,
        twice: false,
        other: None,
    });

    let mut recorder: MetadataRecorder = MetadataRecorder::new();
    let mut probe = executor();
    nros::__macro::record_node_metadata::<Comp<12>>(&mut recorder, &mut probe)
        .expect("the probe records the component");

    let devices: Vec<_> = recorder
        .entities()
        .iter()
        .filter(|e| e.timer_kind == TimerKind::Device)
        .collect();
    assert_eq!(
        devices.len(),
        1,
        "one device callback: {:?}",
        recorder.entities()
    );
    let row = devices[0];
    assert_eq!(row.id.as_str(), "detector");
    assert_eq!(row.kind, EntityKind::Timer);
    assert_eq!(row.node_id.as_str(), "stage_probe");
    assert_eq!(
        row.callback_id.as_ref().map(|c| c.as_str()),
        Some("on_result")
    );
    assert_eq!(row.period_ms, None, "a device callback has no period");
    assert_eq!(CTRL.submitted(), 0, "the probe runs no device");

    // The probe opened no worker: the live install opens the same device and
    // its stage runs.
    let mut ex = executor();
    assert_eq!(install!(ex, Comp<12>), 0, "install the component");
    spin_until(&mut ex, "the result", || !results(12).is_empty());
    assert_eq!(sans_output(&results(12)[0]), Ok(expected(Ok(()))));
}
