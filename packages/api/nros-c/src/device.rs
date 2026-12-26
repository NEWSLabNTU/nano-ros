// Phase 579 W3a; RFC-0139 D4 and W1b.
//! The device extension hook for C: register a device event source on an
//! executor and get the completion handle its port signals.
//!
//! This is the extension surface, not the ROS user API: it is declared in
//! `<nros/device_hook.h>`, never under `rclc/`, and the companion package's
//! worker and source registration build on it. It is deliberately left out
//! of the generated `rclc` header.

use core::ffi::c_void;

use crate::error::*;

/// `nros_completion_t` from `<nros/device_port.h>`: one opaque pointer, by
/// value. Mirrored here rather than imported, since this crate does not depend
/// on the RMW ABI crate; the layout check below and the C one keep it honest.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct nros_completion_t {
    pub _slot: *mut c_void,
}

const _: () = assert!(
    core::mem::size_of::<nros_completion_t>() == core::mem::size_of::<*mut c_void>()
        && core::mem::align_of::<nros_completion_t>() == core::mem::align_of::<*mut c_void>()
);

/// The continuation a device runs when its completion is signalled, with the
/// context it was registered with.
pub type nros_device_callback_t = Option<unsafe extern "C" fn(context: *mut c_void)>;

/// Register a device event source on `executor`.
///
/// Claims one callback slot, whose handle is written to `out_handle` (for
/// `rclc_executor_bind_handle_to_sched_context`), and writes the completion
/// handle the device's port signals to `out_done`. The handle stays valid for
/// the executor's life. Register before the first spin.
///
/// # Safety
/// `executor` must point to an initialised executor; `out_handle` and
/// `out_done` to writable storage. `callback` and `context` must stay valid
/// for the executor's life.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_executor_register_device(
    executor: *mut crate::executor::rclc_executor_t,
    callback: nros_device_callback_t,
    context: *mut c_void,
    out_handle: *mut usize,
    out_done: *mut nros_completion_t,
) -> rcl_ret_t {
    validate_not_null!(executor, out_handle, out_done);
    let Some(cb) = callback else {
        return RCL_RET_INVALID_ARGUMENT;
    };
    let exec = unsafe { &mut *executor };
    validate_state!(
        exec,
        crate::executor::rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED
    );
    if exec.handle_count >= exec.max_handles {
        return crate::executor::handles_full(exec, "nros_executor_register_device");
    }
    let mut rust_exec = unsafe { crate::executor::get_executor(executor) };
    // SAFETY: the caller keeps the callback and its context alive for the
    // executor's life; registration is one-way.
    let wrapper = move || unsafe { cb(context) };
    match rust_exec.register_device(wrapper) {
        Ok((handle_id, done)) => {
            // The census counts this slot in `register_device_on`, where it is
            // written (GitHub #7600), so this route records nothing.
            unsafe {
                *out_handle = handle_id.to_raw();
                *out_done = nros_completion_t { _slot: done.as_raw() };
            }
            exec.handle_count += 1;
            RCL_RET_OK
        }
        Err(e) => crate::support::report_node_refusal(
            "nros_executor_register_device",
            format_args!("device"),
            e,
        ),
    }
}

// ---------------------------------------------------------------------------
// Phase 579 W4 (#5981); RFC-0139 D7 -- the companion package's C surface,
// `<nros/device.h>`. Every call here is the Rust `nros-device` logic (worker
// claim, stage busy/capture bookkeeping, source draining), exported rather than
// written a second time in C: the C storage below holds the Rust objects.

use core::time::Duration;

use nros_device::{
    Capture, DeviceError, Raw, Source, SourceHandle, Stage, Worker, WorkerHandle, sys,
};

/// A buffer view of the slot `*slot` owns, `{NULL, 0}` for a null pointer or
/// an empty handle (which asserts in a debug build, as `nros_slot_data` does). The slot keeps ownership; the view is valid until it
/// is released.
///
/// The same two accessors `<nros/slot.h>` exports, so the view and the slot
/// API cannot disagree about a slot's bytes. Kept out of `<nros/slot.h>` so
/// that header never includes the device port ABI.
///
/// # Safety
/// `slot` is null or points to a slot handle.
// GitHub #5981, the slot view agreed with #5980.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_device_slot_view(
    slot: *const crate::slot::nros_slot_t,
) -> sys::nros_device_buffer_t {
    if slot.is_null() {
        return sys::nros_device_buffer_t {
            data: core::ptr::null_mut(),
            size: 0,
        };
    }
    // SAFETY: `slot` is non-null and points to a handle (the caller's
    // contract); both accessors take exactly that.
    unsafe {
        sys::nros_device_buffer_t {
            data: crate::slot::nros_slot_data(slot),
            size: crate::slot::nros_slot_size(slot),
        }
    }
}

/// `NROS_DEVICE_OPAQUE_U64S` in `<nros/device.h>`.
pub const NROS_DEVICE_OPAQUE_U64S: usize = 16;
/// `NROS_STAGE_OPAQUE_U64S` in `<nros/device.h>`.
pub const NROS_STAGE_OPAQUE_U64S: usize = 8;
/// `NROS_SOURCE_OPAQUE_U64S` in `<nros/device.h>`.
pub const NROS_SOURCE_OPAQUE_U64S: usize = 16;

/// A worker device opened on an executor (`nros_device_t`). Caller-owned
/// storage, normally a file-scope `static`: the device's state lives in it for
/// the executor's life.
#[repr(C, align(8))]
pub struct nros_device_t {
    _opaque: [u64; NROS_DEVICE_OPAQUE_U64S],
}

/// A stage on a worker (`nros_stage_t`).
#[repr(C, align(8))]
pub struct nros_stage_t {
    _opaque: [u64; NROS_STAGE_OPAQUE_U64S],
}

/// A source device registered on an executor (`nros_source_t`).
#[repr(C, align(8))]
pub struct nros_source_t {
    _opaque: [u64; NROS_SOURCE_OPAQUE_U64S],
}

/// What `nros_device_t` holds.
struct DeviceState {
    handle: WorkerHandle<Raw>,
    worker: Worker<Raw>,
    executor: *mut crate::executor::rclc_executor_t,
}

/// What `nros_source_t` holds.
struct SourceState {
    handle: SourceHandle<Raw>,
    source: Source<Raw>,
}

// The storage the header states must hold the Rust objects on every target:
// a size that drifts past it is a compile error here, never a silent overrun.
const _: () = {
    use core::mem::{align_of, size_of};
    assert!(size_of::<DeviceState>() <= size_of::<nros_device_t>());
    assert!(align_of::<DeviceState>() <= align_of::<nros_device_t>());
    assert!(size_of::<Stage<Raw>>() <= size_of::<nros_stage_t>());
    assert!(align_of::<Stage<Raw>>() <= align_of::<nros_stage_t>());
    assert!(size_of::<SourceState>() <= size_of::<nros_source_t>());
    assert!(align_of::<SourceState>() <= align_of::<nros_source_t>());
};

/// A stage's result callback: the finished job's result, and the context the
/// stage was initialised with.
pub type nros_stage_callback_t =
    Option<unsafe extern "C" fn(result: *const sys::nros_device_result_t, context: *mut c_void)>;

/// A source's item callback: one item the device produced, and the context the
/// source was initialised with.
pub type nros_source_callback_t =
    Option<unsafe extern "C" fn(item: *const sys::nros_device_result_t, context: *mut c_void)>;

/// The C API's code for a device error (`rcl_ret_t`, like the rest of it).
fn device_ret(e: DeviceError) -> rcl_ret_t {
    match e {
        DeviceError::Rejected => RCLC_RET_REJECTED,
        DeviceError::Fault => RCL_RET_ERROR,
        DeviceError::Timeout => RCL_RET_TIMEOUT,
        DeviceError::Unsupported => RCL_RET_UNSUPPORTED,
        DeviceError::AbiMismatch => RCL_RET_INVALID_ARGUMENT,
        DeviceError::Busy => RCLC_RET_TRY_AGAIN,
        DeviceError::AlreadyClaimed => RCLC_RET_ALREADY_EXISTS,
        DeviceError::Registration => RCLC_RET_BAD_SEQUENCE,
        // The Rust component tier's refusals. The C stage and source here
        // never return them; mapped so a new one is a compile error, not a
        // silent catch-all.
        DeviceError::UnknownStage | DeviceError::WrongClass => RCL_RET_INVALID_ARGUMENT,
        DeviceError::NotAStageResult | DeviceError::NoComponent => RCLC_RET_BAD_SEQUENCE,
    }
}

/// Refuse a registration on an executor that is not initialised or is full,
/// as `nros_executor_register_device` does, before any device state is
/// touched.
fn executor_ready(exec: &crate::executor::rclc_executor_t, what: &str) -> Result<(), rcl_ret_t> {
    if exec.state != crate::executor::rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED {
        return Err(RCL_RET_NOT_INIT);
    }
    if exec.handle_count >= exec.max_handles {
        return Err(crate::executor::handles_full(exec, what));
    }
    Ok(())
}

/// Open the worker whose port is `ops` on `executor`, into `device`. Stages
/// are then initialised on `device`. A device has one owner: a table opened
/// twice is refused the second time.
///
/// # Safety
/// `executor` must point to an initialised executor, `ops` to a port table
/// and `device` to storage that all stay valid (and unmoved) for the
/// executor's life.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_device_register_worker(
    executor: *mut crate::executor::rclc_executor_t,
    ops: *const sys::nros_worker_port_ops_t,
    device: *mut nros_device_t,
) -> rcl_ret_t {
    validate_not_null!(executor, ops, device);
    let exec = unsafe { &mut *executor };
    if exec.state != crate::executor::rclc_executor_state_t::RCLC_EXECUTOR_STATE_INITIALIZED {
        return RCL_RET_NOT_INIT;
    }
    let state = device as *mut DeviceState;
    // SAFETY: the caller keeps `ops` and `device` alive and unmoved for the
    // executor's life, which is what `'static` stands for here.
    let handle: &'static WorkerHandle<Raw> = unsafe {
        core::ptr::addr_of_mut!((*state).handle).write(WorkerHandle::from_c(&*ops));
        &*core::ptr::addr_of!((*state).handle)
    };
    let worker = {
        let mut rust_exec = unsafe { crate::executor::get_executor(executor) };
        match Worker::open(&mut rust_exec, handle) {
            Ok(w) => w,
            Err(e) => return device_ret(e),
        }
    };
    unsafe {
        core::ptr::addr_of_mut!((*state).worker).write(worker);
        core::ptr::addr_of_mut!((*state).executor).write(executor);
    }
    RCL_RET_OK
}

/// Initialise `stage` on an opened worker: each finished job's result runs
/// `callback` on the worker's executor, at the priority of the sched context
/// the stage's handle is bound to. Claims one callback slot. Before the first
/// spin.
///
/// # Safety
/// `stage` must be storage valid and unmoved for the executor's life, and
/// `device` a worker opened with `nros_device_register_worker`. `callback`
/// and `context` must stay valid for the executor's life.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_stage_init(
    stage: *mut nros_stage_t,
    device: *mut nros_device_t,
    callback: nros_stage_callback_t,
    context: *mut c_void,
) -> rcl_ret_t {
    validate_not_null!(stage, device);
    let Some(cb) = callback else {
        return RCL_RET_INVALID_ARGUMENT;
    };
    let state = unsafe { &*(device as *const DeviceState) };
    let executor = state.executor;
    if executor.is_null() {
        return RCL_RET_NOT_INIT;
    }
    if let Err(r) = executor_ready(unsafe { &*executor }, "nros_stage_init") {
        return r;
    }
    let opened = {
        let mut rust_exec = unsafe { crate::executor::get_executor(executor) };
        // SAFETY: the caller keeps the callback and its context alive for the
        // executor's life; the result is valid for the call.
        Stage::open(&mut rust_exec, state.worker, move |r| unsafe {
            cb(r.raw(), context)
        })
    };
    match opened {
        Ok(s) => {
            unsafe {
                (stage as *mut Stage<Raw>).write(s);
                (*executor).handle_count += 1;
            }
            RCL_RET_OK
        }
        Err(e) => device_ret(e),
    }
}

/// Submit `job` to the stage's worker, with the monotonic time (`captured_at_ns`)
/// and the wall-clock time read at the same instant (`captured_stamp_ns`) its
/// input was captured. Returns at once; the result reaches the stage's
/// callback carrying both times. The job's buffers must stay valid until then.
/// `RCLC_RET_TRY_AGAIN` while the worker is running a job.
///
/// # Safety
/// `stage` must be initialised and `job` valid for the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_stage_submit(
    stage: *const nros_stage_t,
    job: *const sys::nros_device_job_t,
    captured_at_ns: i64,
    captured_stamp_ns: i64,
) -> rcl_ret_t {
    validate_not_null!(stage, job);
    let s = unsafe { &*(stage as *const Stage<Raw>) };
    let capture = Capture::new(
        Duration::from_nanos(captured_at_ns.max(0) as u64),
        captured_stamp_ns,
    );
    match s.submit(unsafe { &*job }, capture) {
        Ok(()) => RCL_RET_OK,
        Err(e) => device_ret(e),
    }
}

/// The stage's callback slot, for `rclc_executor_bind_handle_to_sched_context`.
///
/// # Safety
/// `stage` must be initialised.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_stage_handle(stage: *const nros_stage_t) -> usize {
    if stage.is_null() {
        return usize::MAX;
    }
    unsafe { &*(stage as *const Stage<Raw>) }.handle().to_raw()
}

/// Register the source whose port is `ops` on `executor`, into `source`, and
/// start it: each item it produces runs `callback` on the executor. Claims one
/// callback slot. Before the first spin.
///
/// # Safety
/// `executor` must point to an initialised executor; `ops`, `source`,
/// `callback` and `context` must stay valid (and `source` unmoved) for the
/// executor's life.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_source_init(
    source: *mut nros_source_t,
    executor: *mut crate::executor::rclc_executor_t,
    ops: *const sys::nros_source_port_ops_t,
    callback: nros_source_callback_t,
    context: *mut c_void,
) -> rcl_ret_t {
    validate_not_null!(source, executor, ops);
    let Some(cb) = callback else {
        return RCL_RET_INVALID_ARGUMENT;
    };
    if let Err(r) = executor_ready(unsafe { &*executor }, "nros_source_init") {
        return r;
    }
    let state = source as *mut SourceState;
    // SAFETY: as `nros_device_register_worker`.
    let handle: &'static SourceHandle<Raw> = unsafe {
        core::ptr::addr_of_mut!((*state).handle).write(SourceHandle::from_c(&*ops));
        &*core::ptr::addr_of!((*state).handle)
    };
    let opened = {
        let mut rust_exec = unsafe { crate::executor::get_executor(executor) };
        // SAFETY: the caller keeps the callback and its context alive.
        Source::open(&mut rust_exec, handle, move |item| unsafe {
            cb(item.raw(), context)
        })
    };
    match opened {
        Ok(src) => {
            unsafe {
                core::ptr::addr_of_mut!((*state).source).write(src);
                (*executor).handle_count += 1;
            }
            RCL_RET_OK
        }
        Err(e) => device_ret(e),
    }
}

/// Stop the source producing.
///
/// # Safety
/// `source` must be initialised.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_source_stop(source: *const nros_source_t) -> rcl_ret_t {
    validate_not_null!(source);
    unsafe { &*(source as *const SourceState) }.source.stop();
    RCL_RET_OK
}

/// The source's callback slot, for `rclc_executor_bind_handle_to_sched_context`.
///
/// # Safety
/// `source` must be initialised.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn nros_source_handle(source: *const nros_source_t) -> usize {
    if source.is_null() {
        return usize::MAX;
    }
    unsafe { &*(source as *const SourceState) }.source.handle().to_raw()
}

#[cfg(test)]
mod storage_tests {
    /// The header states the storage sizes C allocates; the Rust constants are
    /// what the `const` assertions above check the objects against. They are
    /// one fact, stated twice, so this holds them together.
    #[test]
    fn the_header_states_the_storage_sizes_rust_checks() {
        let header = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("include/nros/device.h"),
        )
        .expect("read <nros/device.h>");
        for (name, value) in [
            ("NROS_DEVICE_OPAQUE_U64S", super::NROS_DEVICE_OPAQUE_U64S),
            ("NROS_STAGE_OPAQUE_U64S", super::NROS_STAGE_OPAQUE_U64S),
            ("NROS_SOURCE_OPAQUE_U64S", super::NROS_SOURCE_OPAQUE_U64S),
        ] {
            let line = std::format!("#define {name} {value}\n");
            assert!(header.contains(&line), "<nros/device.h> must state `{}`", line.trim());
        }
    }
}
