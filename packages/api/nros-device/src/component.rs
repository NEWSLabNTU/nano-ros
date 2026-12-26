// RFC-0139 R2: the component tier, over the extension seam (Q2).
//! A component's devices: open a worker and a stage in `register`, read each
//! result in `on_callback` under the stage's callback name, and submit by
//! stage name from a callback or from `tick`.

use core::{
    any::TypeId,
    hash::{Hash, Hasher},
};

use nros::{
    CallbackCtx, NodeContext, NodeDeclError, NodeResult,
    extension::{ENTRY_BYTES, HasCall, KIND_DEVICE_RESULT, Payload},
};
use nros_node::executor::HandleId;

use crate::{
    Completion, DeviceError,
    handle::WorkerHandle,
    port::JobClass,
    runtime::{Capture, Stage, StageResult, Worker},
};

/// Open `device` for the component's stages.
///
/// Call it from [`Component::register`](nros::Component::register). Under
/// the metadata probe it opens nothing (the probe runs no device) and returns
/// a worker [`stage`] only records.
///
/// A device has one owner: a second open is refused.
///
/// ```ignore
/// fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
///     ctx.create_node(NodeOptions::new("detector_node"))?;
///     let npu = nros_device::worker(ctx, &NPU0)?;
///     nros_device::stage::<Raw>(ctx, npu, "detector", "on_result")
/// }
/// ```
pub fn worker<C: JobClass>(
    ctx: &mut NodeContext<'_>,
    device: &'static WorkerHandle<C>,
) -> NodeResult<Worker<C>> {
    let mut reg = ctx.__extension();
    match reg.executor() {
        Some(executor) => Worker::open(executor, device).map_err(|e| refused("worker", "", e)),
        None => {
            device.check().map_err(|e| refused("worker", "", e))?;
            Ok(Worker { handle: device })
        }
    }
}

/// Open a stage named `name` on `worker`. Each finished job runs the
/// component's `on_callback` under the callback name `on_result`, where
/// [`result`] reads it; [`submit_for_name`] submits to it by `name`.
///
/// Call it from [`Component::register`](nros::Component::register), after the
/// component creates its node: the stage belongs to the node the component
/// created last. The class must state room for its stages in
/// its bounds, `ENTITY_BOUNDS` with `.with_extensions(n)` (one per stage):
/// the default is none, and a stage past it is refused. The class must also
/// be installed through `nros::node!`; the dynamic runtime refuses a stage.
///
/// Refused at registration, before anything is opened: an empty name or
/// callback name, one longer than an entity id may be, one another entity of
/// the component already uses, and a second stage of the same name. The
/// metadata probe records the stage as a device callback and opens nothing.
///
/// A refused stage leaves `worker` open and claimed (a device has one owner),
/// so `register` should return the error rather than carry on.
///
/// A result the component never reads (its `on_callback` matches no such
/// name) is reported: logged once for the stage, naming it, and counted. So is
/// one dropped because the component was running another callback when it
/// arrived (a spin from inside a callback); one count holds both, and the
/// stage's one line is the first of either.
///
/// ```ignore
/// fn on_callback(state: &mut State, cb: Callback<'_>, ctx: &mut CallbackCtx<'_>) {
///     if cb.is_named("on_result") {
///         if let Ok(r) = nros_device::result::<Raw>(ctx) {
///             // r.status(), r.output(), r.length(), r.capture(), r.stamp()
///         }
///         let _ = nros_device::submit_for_name::<Raw>(ctx, "detector", &state.job, capture);
///     }
/// }
/// ```
pub fn stage<C: JobClass>(
    ctx: &mut NodeContext<'_>,
    worker: Worker<C>,
    name: &str,
    on_result: &str,
) -> NodeResult<()> {
    let mut reg = ctx.__extension();
    // Checks both names and the node; the probe records the stage here.
    reg.declare_device_callback(name, on_result)?;
    if reg.executor().is_none() {
        return Ok(());
    }
    // Refuses a runtime that cannot dispatch and a second stage of this name,
    // before the stage registers its event source.
    let dispatcher = reg.dispatcher(name, on_result)?;
    let executor = reg.executor().ok_or(NodeDeclError::Runtime)?;
    let stage = Stage::open(executor, worker, move |result| {
        let delivery = Delivery {
            class: TypeId::of::<C>(),
            result,
        };
        let payload = Payload {
            kind: KIND_DEVICE_RESULT,
            ptr: (&raw const delivery).cast(),
        };
        // An unread or dropped result is logged and counted by the dispatch.
        // SAFETY: this closure is registered on the executor
        // `Registrar::executor` returned when the dispatcher was made, and
        // the executor runs it only from its own spin, so the executor lives
        // and the component cell it drops has not been dropped. The payload
        // is a `KIND_DEVICE_RESULT` pointing at `delivery`, the `Delivery`
        // that kind is reserved for, which lives until this closure returns.
        let _ = unsafe { dispatcher.dispatch(payload) };
    })
    .map_err(|e| refused("stage", name, e))?;
    // Cannot be refused: the dispatcher made the entity's row and found it
    // empty.
    reg.file(name, Record::of(&stage).encode())
}

/// The result the running callback was dispatched with, read as class `C`.
///
/// `Err(NotAStageResult)` in a callback that is not a stage result (a timer,
/// a subscription), and in a context with no component behind it;
/// `Err(WrongClass)` when the stage is of another class. Only a read that
/// returns `Ok` marks the result read: a refused one leaves it reported as
/// unhandled, once for the stage, and counted.
pub fn result<C: JobClass>(ctx: &mut CallbackCtx<'_>) -> Result<StageResult, DeviceError> {
    let mut call = ctx.__extension();
    let payload = call.peek().ok_or(DeviceError::NotAStageResult)?;
    if payload.kind != KIND_DEVICE_RESULT || payload.ptr.is_null() {
        return Err(DeviceError::NotAStageResult);
    }
    // SAFETY: `Dispatcher::dispatch`'s contract reserves `KIND_DEVICE_RESULT`
    // for this crate's `Delivery` and requires the pointer to stay valid for
    // the whole dispatch, which this callback runs inside; the only such
    // dispatch is the closure `stage` registers, pointing at its `Delivery`.
    let delivery = unsafe { &*payload.ptr.cast::<Delivery>() };
    if delivery.class != TypeId::of::<C>() {
        return Err(DeviceError::WrongClass);
    }
    call.mark_read();
    Ok(delivery.result)
}

/// Submit `job` to the stage named `name`, with its input's capture time.
///
/// Serves both a callback ([`CallbackCtx`]) and a tick
/// ([`TickCtx`](nros::TickCtx)). Returns at once; the result arrives at the
/// stage's callback. The job's buffers must stay valid until then. The stage
/// is free again before its result callback runs, so that callback may submit
/// the next job.
///
/// Refused at once, as a [`DeviceError`]: `Busy` while the stage's last job
/// runs, the port's own refusal, `UnknownStage` for a name the component has
/// no stage of, `WrongClass` for a stage of another class, and `NoComponent`
/// in a context with no component behind it.
pub fn submit_for_name<C: JobClass>(
    ctx: &mut impl HasCall,
    name: &str,
    job: &C::Job,
    capture: Capture,
) -> Result<(), DeviceError> {
    let call = ctx.__extension();
    if !call.has_component() {
        return Err(DeviceError::NoComponent);
    }
    let entry = call.entry(name).ok_or(DeviceError::UnknownStage)?;
    let record = Record::decode(&entry);
    if record.class != class_key::<C>() {
        return Err(DeviceError::WrongClass);
    }
    record.stage::<C>().submit(job, capture)
}

/// Results the component has left unread so far, over all its stages:
/// those its `on_callback` did not read and those dropped because it was
/// busy.
#[doc(hidden)]
pub fn __unread_results(ctx: &mut impl HasCall) -> usize {
    ctx.__extension().unread()
}

/// What a stage dispatch points at: the result, and the class it is of.
struct Delivery {
    class: TypeId,
    result: StageResult,
}

/// A stage as filed under its name: the worker, its completion and slot, and
/// a key for its class. Encoded field by field, so the entry holds no padding
/// and no type that needs a particular bit pattern.
struct Record {
    class: u64,
    worker: usize,
    done: usize,
    handle: usize,
}

const RECORD_BYTES: usize = 32;
const _: () = assert!(RECORD_BYTES <= ENTRY_BYTES, "a stage record fits an entry");

impl Record {
    fn of<C: JobClass>(stage: &Stage<C>) -> Self {
        Self {
            class: class_key::<C>(),
            worker: core::ptr::from_ref(stage.worker) as usize,
            done: stage.done.as_raw() as usize,
            handle: stage.handle.to_raw(),
        }
    }

    fn encode(&self) -> [u8; ENTRY_BYTES] {
        let mut out = [0u8; ENTRY_BYTES];
        let words = [
            self.class,
            self.worker as u64,
            self.done as u64,
            self.handle as u64,
        ];
        for (chunk, word) in out[..RECORD_BYTES].chunks_exact_mut(8).zip(words) {
            chunk.copy_from_slice(&word.to_ne_bytes());
        }
        out
    }

    fn decode(entry: &[u8; ENTRY_BYTES]) -> Self {
        let word = |i: usize| {
            let mut b = [0u8; 8];
            b.copy_from_slice(&entry[i * 8..i * 8 + 8]);
            u64::from_ne_bytes(b)
        };
        Self {
            class: word(0),
            worker: word(1) as usize,
            done: word(2) as usize,
            handle: word(3) as usize,
        }
    }

    /// The stage again, once its class key has matched `C`.
    fn stage<C: JobClass>(&self) -> Stage<C> {
        // SAFETY: `worker` is the address of the `&'static WorkerHandle<C>`
        // that `stage` opened, filed by `Record::of` under this stage's name
        // (the only entry that name can hold) and matched to `C` by its class
        // key; the handle is a `static`, so it is still there.
        let worker = unsafe { &*(self.worker as *const WorkerHandle<C>) };
        // SAFETY: the stage's completion, made by the executor this
        // component runs on; a callback or tick context exists only while
        // that executor spins, so it is alive.
        let done = unsafe { Completion::from_raw(self.done as *mut core::ffi::c_void) };
        Stage {
            worker,
            done,
            handle: HandleId::from_raw(self.handle),
        }
    }
}

/// A 64-bit key for class `C`: its `TypeId`, hashed (FNV-1a), because a
/// `TypeId` has no stable byte form to file. The key only tells classes
/// apart; a stage's port is type-erased either way.
fn class_key<C: 'static>() -> u64 {
    struct Fnv(u64);
    impl Hasher for Fnv {
        fn finish(&self) -> u64 {
            self.0
        }
        fn write(&mut self, bytes: &[u8]) {
            for b in bytes {
                self.0 = (self.0 ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
    }
    let mut h = Fnv(0xcbf2_9ce4_8422_2325);
    TypeId::of::<C>().hash(&mut h);
    h.finish()
}

/// A device refusal at registration, logged and turned into a registration
/// error.
fn refused(what: &str, name: &str, e: DeviceError) -> NodeDeclError {
    nros_log::log_error!(
        nros_log::get_logger("nros_device"),
        "the {} `{}` could not be opened: {:?}",
        what,
        name,
        e
    );
    match e {
        DeviceError::Registration => NodeDeclError::ExecutorFull,
        _ => NodeDeclError::Runtime,
    }
}
