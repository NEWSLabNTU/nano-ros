// Phase 579 W4 (#5981) -- the device acceptance matrix's Rust halves.
//! The two Rust ends a C probe cannot write itself, exported so the probe
//! (`tests/run/device_acceptance.c`) can pair each with a C end:
//!
//! - a **Rust adapter**: a worker port written in Rust (`nros_device::mock`'s
//!   worker, which copies a job's input to its output), exported as the C
//!   operation table `nros_device_acceptance_rust_npu_ops`, for a C node;
//! - a **Rust node**: a node that opens a device by a C operation table with
//!   the Rust API (`WorkerHandle::from_c`, `Worker`, `Stage`), submits one job
//!   and keeps the result its stage receives, for a C adapter.
//!
//! Test-only: built under the `device-acceptance` feature, which no image
//! enables.

use core::{cell::UnsafeCell, mem::MaybeUninit, time::Duration};

use nros_device::{
    Capture, PortCell, Raw, Stage, Worker, WorkerHandle, WorkerPortOps,
    mock::{MockControl, MockMode, MockWorker},
    sys,
};
use portable_atomic::{AtomicU32, Ordering};

use crate::error::*;

// ---- The Rust adapter -------------------------------------------------------

static RUST_NPU_CONTROL: MockControl = MockControl::new(MockMode::Manual);
static RUST_NPU: PortCell<MockWorker> = PortCell::new(MockWorker::new(&RUST_NPU_CONTROL));

/// A worker port written in Rust, as the C table a C node names.
#[unsafe(no_mangle)]
pub static nros_device_acceptance_rust_npu_ops: WorkerPortOps = WorkerPortOps::of(&RUST_NPU);

/// The Rust device finishing its job (its interrupt handler's work).
#[unsafe(no_mangle)]
pub extern "C" fn nros_device_acceptance_rust_npu_finish() -> bool {
    RUST_NPU_CONTROL.finish()
}

/// How many jobs the Rust device has been given.
#[unsafe(no_mangle)]
pub extern "C" fn nros_device_acceptance_rust_npu_submitted() -> u32 {
    RUST_NPU_CONTROL.submitted()
}

// ---- The Rust node ------------------------------------------------------------

/// A `static` written once, before the first spin, on the probe's one thread.
struct Once<T>(UnsafeCell<MaybeUninit<T>>);

// SAFETY: written once on the probe's thread before anything reads it.
unsafe impl<T> Sync for Once<T> {}

impl<T> Once<T> {
    const fn new() -> Self {
        Self(UnsafeCell::new(MaybeUninit::uninit()))
    }
}

static NODE_DEVICE: Once<WorkerHandle<Raw>> = Once::new();
static NODE_STAGE: Once<Stage<Raw>> = Once::new();
static NODE_RESULTS: AtomicU32 = AtomicU32::new(0);
static NODE_LAST: Once<sys::nros_device_result_t> = Once::new();

/// The Rust node: open the C port `ops` on `executor` with the Rust API and
/// register a stage whose results it keeps.
///
/// # Safety
/// `executor` is an initialised executor and `ops` a port table valid for its
/// life. Called once, before the first spin.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_device_acceptance_rust_node_open(
    executor: *mut crate::executor::rclc_executor_t,
    ops: *const sys::nros_worker_port_ops_t,
) -> rcl_ret_t {
    validate_not_null!(executor, ops);
    // SAFETY: the caller's contract; written once, here.
    let device: &'static WorkerHandle<Raw> = unsafe {
        (*NODE_DEVICE.0.get()).write(WorkerHandle::from_c(&*ops));
        (*NODE_DEVICE.0.get()).assume_init_ref()
    };
    let mut rust_exec = unsafe { crate::executor::get_executor(executor) };
    let worker = match Worker::open(&mut rust_exec, device) {
        Ok(w) => w,
        Err(_) => return RCL_RET_ERROR,
    };
    let stage = match Stage::open(&mut rust_exec, worker, |r| {
        // SAFETY: the executor's thread, the only writer.
        unsafe { (*NODE_LAST.0.get()).write(*r.raw()) };
        NODE_RESULTS.fetch_add(1, Ordering::AcqRel);
    }) {
        Ok(s) => s,
        Err(_) => return RCL_RET_ERROR,
    };
    // SAFETY: written once, here.
    unsafe { (*NODE_STAGE.0.get()).write(stage) };
    unsafe { (*executor).handle_count += 1 };
    RCL_RET_OK
}

/// The Rust node submitting `job` through its stage, with its capture times.
///
/// # Safety
/// `nros_device_acceptance_rust_node_open` succeeded; `job` is valid and its
/// buffers stay valid until the result arrives.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_device_acceptance_rust_node_submit(
    job: *const sys::nros_device_job_t,
    captured_at_ns: i64,
    captured_stamp_ns: i64,
) -> rcl_ret_t {
    validate_not_null!(job);
    // SAFETY: `open` wrote it.
    let stage = unsafe { (*NODE_STAGE.0.get()).assume_init_ref() };
    let capture = Capture::new(
        Duration::from_nanos(captured_at_ns.max(0) as u64),
        captured_stamp_ns,
    );
    match stage.submit(unsafe { &*job }, capture) {
        Ok(()) => RCL_RET_OK,
        Err(_) => RCL_RET_ERROR,
    }
}

/// How many results the Rust node's stage has received, and the last one.
///
/// # Safety
/// `out` is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_device_acceptance_rust_node_results(
    out: *mut sys::nros_device_result_t,
) -> u32 {
    let n = NODE_RESULTS.load(Ordering::Acquire);
    if n > 0 && !out.is_null() {
        // SAFETY: written before the count was raised.
        unsafe { *out = (*NODE_LAST.0.get()).assume_init() };
    }
    n
}
