//! Contract monitors on target, and the `/diagnostics` reporter they publish
//! through — ONE implementation for every language.
//!
//! A contracted image bakes monitor tables
//! (`min_rate_hz` / `max_latency_ms` per publisher, `max_latency_ms` / `max_outage_ms` per
//! subscriber), the executor checks them every spin and logs each violation at
//! detection (the floor every image keeps). A C or C++ image can also
//! PUBLISH each one as a `DiagnosticArray` on `/diagnostics`, through a
//! reporter `nros-cpp` armed when the tables were installed. The Rust entry
//! (`nros::main!`) installed no table at all, so it neither
//! monitored nor reported.
//!
//! This module is that reporter, moved up to the umbrella so the three
//! languages share it: [`DiagSink`] (one `/diagnostics` publisher and its two
//! counters) and its violation sink, used by `nros-cpp`'s
//! `nros_cpp_install_monitors` and by [`install_contract_monitors`], which the
//! `nros::main!` expansion calls before the first node is created. The mapping
//! from a violation to a report is `nros-diagnostics`'
//! (`DiagnosticReporter::report_violation`, streamed by
//! `write_violation_reports` so the report never sits on the spin thread's
//! stack as a value), so a violation reads the same from every road. The
//! executor hands the reporter its queued verdicts off the judged dispatch,
//! and one report carries as many as fit one message.

use core::{cell::UnsafeCell, ffi::c_void};

use nros_core::RosMessage;
use nros_diagnostics::DiagnosticArray;
use nros_node::executor::{
    Executor, NodeError,
    monitor::{AgeMonitorSpec, MonitorSpec, Violation},
};
use nros_rmw::Publisher as _;

use crate::internals::RmwPublisher;

/// The topic ROS 2's diagnostics tooling reads.
pub const DIAG_TOPIC: &str = "/diagnostics";

/// One report's CDR: one `DiagnosticStatus` (name <= 64, message <= 128,
/// hardware id <= 96) with one key/value (<= 32 + 64) and the array's header.
/// 512 covers that with room; a report that does not fit is counted, not sent
/// truncated.
const REPORT_BUF: usize = 512;

/// One executor's `/diagnostics` reporter: the publisher and two counters.
///
/// No rate-limit state: the rules are windowed and fire on transitions, so the
/// reporter is built per call with no interval (and this struct's size, which
/// `nros-build-helpers` adds to `CPP_EXECUTOR_OPAQUE_U64S`, stays the
/// publisher plus two words).
pub struct DiagSink {
    publisher: RmwPublisher,
    /// Reports published.
    pub published: u32,
    /// Reports that could not be (serialise or publish failed).
    pub failed: u32,
}

impl DiagSink {
    /// Create the `/diagnostics` publisher on `executor`'s PRIMARY node, in
    /// `domain_id` (the executor's own for a Rust entry; the C++ context
    /// keeps its domain beside the executor).
    ///
    /// An executor-level entity, so it is announced under the primary node
    /// (`Executor::create_executor_publisher`), as a stock ROS 2 node publishes its own diagnostics. It used to be a
    /// session publisher with no node, filed under the session's own name.
    pub fn create(executor: &mut Executor<'_>, domain_id: u32) -> Result<Self, NodeError> {
        // A backend that builds a type's descriptor at run time (Cyclone, on
        // the cargo road) builds it only for a type someone registers, and the
        // typed creators do that; this open is by NAME, so register the type
        // first. A no-op for a backend that needs no descriptor, and for a road
        // whose descriptors are generated into the image instead.
        nros_node::rmw_type_registry::register_type::<DiagnosticArray>()?;
        let publisher = executor.create_executor_publisher(
            DIAG_TOPIC,
            <DiagnosticArray as RosMessage>::TYPE_NAME,
            <DiagnosticArray as RosMessage>::TYPE_HASH,
            nros_rmw::QoSProfile::default(),
            domain_id,
        )?;
        Ok(Self {
            publisher,
            published: 0,
            failed: 0,
        })
    }

    /// Point `executor`'s violation sink at this reporter.
    ///
    /// # Safety
    /// `self` must not move, and must outlive every spin of `executor`, until
    /// the sink is removed (`set_violation_sink(None)`) or the executor is
    /// dropped — the executor keeps its address.
    pub unsafe fn hook(&mut self, executor: &mut Executor<'_>) {
        let ctx = self as *mut DiagSink as *mut c_void;
        unsafe { executor.set_violation_sink(Some((publish_violations as _, ctx))) };
    }
}

/// The executor's violation sink: the pending violations, coalesced into one
/// `DiagnosticArray` -- as many of them, oldest first, as fit [`REPORT_BUF`].
/// Returns how many it took (0 when even one could not be sent, which it
/// counts in `failed`).
///
/// phase-474 I7 -- the executor calls this off the judged dispatch, at the end
/// of a spin with slack, with every verdict queued since the last call. Each
/// status is the one a single report would carry; on the safety island's
/// 921,600-baud serial link one report cost 15-20 ms of spin, so one message
/// for several verdicts is the difference between one tick and several.
///
/// # Safety
/// `ctx` is the [`DiagSink`] [`DiagSink::hook`] installed.
unsafe fn publish_violations(ctx: *mut c_void, pending: &[Violation]) -> usize {
    let sink = unsafe { &mut *(ctx as *mut DiagSink) };
    // No rate limit: the rules themselves are windowed and fire on
    // transitions. phase-474 I7 -- the report is STREAMED into the buffer
    // (`write_violation_reports`, byte-identical to serializing the value
    // form). The value is a 5 KB `DiagnosticArray`, and building it on the
    // spin thread ran the safety island's 16 KiB main stack into the idle
    // thread's on its first stored violation. What stays on this frame is the
    // 512 B buffer and four borrowed tuples.
    let mut buf = [0u8; REPORT_BUF];
    let mut rows: [(&str, &str, u32, u32, &str); nros_node::executor::monitor::REPORT_QUEUE] =
        [("", "", 0, 0, ""); nros_node::executor::monitor::REPORT_QUEUE];
    let n_max = pending.len().min(rows.len());
    for (row, v) in rows.iter_mut().zip(pending.iter()) {
        *row = (v.rule, v.fqn, v.measured, v.declared, v.level);
    }
    // The most that fit one buffer: a status is 100-300 B, so two or three
    // usually do; whatever does not fit waits for the next slot.
    let mut n = n_max;
    while n > 0 {
        let Ok(mut w) = nros_core::CdrWriter::new_with_header(&mut buf) else {
            break;
        };
        if nros_diagnostics::write_violation_reports(&mut w, &rows[..n]).is_ok() {
            let len = w.position();
            return match sink.publisher.publish_raw(&buf[..len]) {
                Ok(()) => {
                    sink.published = sink.published.saturating_add(1);
                    n
                }
                Err(_) => {
                    sink.failed = sink.failed.saturating_add(1);
                    0
                }
            };
        }
        n -= 1;
    }
    sink.failed = sink.failed.saturating_add(1);
    0
}

/// Static storage for one executor's [`DiagSink`] — what a Rust entry owns in
/// place of the C++ context's `diag` field.
///
/// `nros::main!` emits one per executor that installs a non-empty table, as a
/// `static`. Filled once, by [`install_contract_monitors`], on the thread that
/// registers that executor's nodes; read afterwards only through the
/// executor's sink, on the thread that spins it.
pub struct ContractReporter {
    sink: UnsafeCell<Option<DiagSink>>,
}

// SAFETY: one `ContractReporter` serves one executor. It is written once,
// before that executor spins, and afterwards reached only from that
// executor's spin (through the sink pointer) — never from two threads at once.
unsafe impl Sync for ContractReporter {}

impl ContractReporter {
    /// An empty reporter.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            sink: UnsafeCell::new(None),
        }
    }
}

impl Default for ContractReporter {
    fn default() -> Self {
        Self::new()
    }
}

/// Install a contracted Rust image's monitor tables on one executor, and arm
/// its `/diagnostics` reporter.
///
/// The Rust spelling of `nros_cpp_install_monitors`. Call BEFORE any node is
/// created on the executor: a publisher attaches its counter cell by exact
/// topic match at create time, so a table installed later monitors nothing.
/// `nros::main!` emits this ahead of the parameter services and the node
/// registrations on every executor it builds (the single one, and each
/// sched task's).
///
/// The tables are refused, not truncated, when they exceed the executor's
/// `MAX_MONITORS` / `MAX_AGE_MONITORS` (the baked tables also carry a
/// compile-time assert naming the knob). Empty tables install nothing and arm
/// no reporter — an uncontracted image carries none of this. A reporter is
/// armed once per `reporter`; a second install keeps the first.
///
/// The `/diagnostics` publisher opens on the primary node when that node is
/// registered, and a failure to open it fails that registration (both roads,
/// through [`arm_reporter`]; a census run arms none). Returns `Err` only for
/// a refused table.
///
/// # Safety
/// `executor` must be the live `*mut Executor<'static>` handle a
/// `RuntimeCtx` hands out (`runtime.executor_handle()`), or NULL, and nothing
/// else may hold a reference into that executor for the call.
pub unsafe fn install_contract_monitors(
    executor: *mut c_void,
    monitors: &'static [MonitorSpec],
    ages: &'static [AgeMonitorSpec],
    reporter: &'static ContractReporter,
) -> Result<(), &'static str> {
    // Issue 1535 — the one handle check every seam in this crate makes.
    let executor = match unsafe {
        crate::executor_handle::executor_from_handle(executor, "install_contract_monitors")
    } {
        Ok(executor) => executor,
        Err(crate::executor_handle::HandleRefusal::Null) => {
            return Err("the runtime hands out no executor to install the contract monitors on");
        }
        Err(crate::executor_handle::HandleRefusal::CppContext) => {
            return Err("the contract monitors were handed an nros-cpp context, not an executor");
        }
    };
    if let Err(full) = executor.try_set_monitor_tables(monitors, ages) {
        nros_log::log_error!(
            nros_log::get_logger("nros.contract"),
            "install_contract_monitors: {}",
            full
        );
        return Err("the contract's monitor tables exceed the executor's monitor capacity");
    }
    if monitors.is_empty() && ages.is_empty() {
        return Ok(());
    }
    // SAFETY: see `ContractReporter`'s `Sync` — this is the one write, made
    // before the executor spins.
    let slot = unsafe { &mut *reporter.sink.get() };
    let domain_id = executor.domain_id();
    // SAFETY: `slot` lives in a `'static` reporter and never moves.
    unsafe { arm_reporter(executor, domain_id, slot) };
    Ok(())
}

/// Install a contracted Rust image's hazard table on one
/// executor, after [`install_contract_monitors`] (each hazard's guards index
/// the two tables that call installs). `nros::main!` emits this only for an
/// executor whose tables observe a hazard; the observer then reports
/// `hazard-detected`, `hazard-reaction` and `hazard-recovered` through the
/// reporter that call armed.
///
/// A NULL or non-executor handle installs nothing: the monitor install it
/// follows has already refused that handle, and said so.
///
/// # Safety
/// As for [`install_contract_monitors`].
pub unsafe fn install_contract_hazards(
    executor: *mut c_void,
    hazards: &'static [nros_node::executor::monitor::HazardSpec],
) {
    if let Ok(executor) = unsafe {
        crate::executor_handle::executor_from_handle(executor, "install_contract_hazards")
    } {
        executor.set_hazard_table(hazards);
    }
}

/// Install a contracted Rust image's miss windows on one executor: the
/// weakly-hard callbacks of the nodes it builds, each counted over its window
/// (`miss-window-runtime`, `miss-consecutive-runtime`; report only).
/// `nros::main!` emits this, before any node exists, only for a model that
/// states a callback's misses.
///
/// # Errors
///
/// A row the executor cannot judge, which the bake already leaves out, so
/// this is a corrupted image; a NULL or non-executor handle, as
/// [`install_contract_monitors`] reports it.
///
/// # Safety
/// As for [`install_contract_monitors`].
pub unsafe fn install_contract_miss_windows(
    executor: *mut c_void,
    table: &'static [nros_node::executor::monitor::MissWindowSpec],
) -> Result<(), &'static str> {
    let executor = unsafe {
        crate::executor_handle::executor_from_handle(executor, "install_contract_miss_windows")
    }
    .map_err(|_| "install_contract_miss_windows: not an executor handle")?;
    executor.set_miss_window_table(table).map_err(|refused| {
        nros_log::log_error!(
            nros_log::get_logger("nros.contract"),
            "install_contract_miss_windows: {}",
            refused
        );
        "a baked miss window cannot be judged by this executor (re-run the bake)"
    })
}

/// Install a contracted Rust image's MODE variants of the two
/// monitor tables on one executor, after [`install_contract_monitors`] (entry
/// 0 of `modes` is that call's base tables). `nros::main!` emits this only
/// for a model that declares modes; `nros::monitor::request_mode` then
/// switches every executor at its next spin.
///
/// # Errors
///
/// A variant whose tables are not the base's length, which the bake already
/// refuses, so this is a corrupted image; a NULL or non-executor handle, as
/// [`install_contract_monitors`] reports it.
///
/// # Safety
/// As for [`install_contract_monitors`].
pub unsafe fn install_contract_modes(
    executor: *mut c_void,
    modes: &'static [nros_node::executor::monitor::ModeTables],
) -> Result<(), &'static str> {
    let executor =
        unsafe { crate::executor_handle::executor_from_handle(executor, "install_contract_modes") }
            .map_err(|_| "install_contract_modes: not an executor handle")?;
    executor
        .set_mode_tables(modes)
        .map_err(|_| "a contract mode's tables are not the base tables' shape (re-run the bake)")
}

/// Arm one executor's `/diagnostics` reporter in `slot`, and point the
/// executor's violation sink at it — THE arming step, shared by
/// [`install_contract_monitors`] (Rust) and `nros-cpp`'s
/// `nros_cpp_install_monitors` (C and C++).
///
/// * Idempotent: a slot already holding a reporter keeps it.
/// * A CENSUS run arms nothing ([`crate::census_hooks::recording_run`]): it
///   never spins, so the reporter could never publish, and the recorder has no
///   node open yet to attribute it to — it refused the publisher, and the
///   C/C++ road turned that refusal into a failed setup that recorded nothing.
/// * The publisher opens on the image's PRIMARY node. Armed
///   before any node exists -- the usual case, since the tables must precede
///   every entity -- it opens when the primary node is registered, and a
///   failure then fails that registration (the node's `build()` returns it).
///   The one exception is a backend that cannot carry `DiagnosticArray` at
///   all (`Unsupported`): that is logged, the node registers, and violations
///   reach the log only (`Executor::optional_executor_entity`).
///   An image that registers no node opens it at its first spin instead, and
///   `spin` returns the failure (a temporary path; see
///   `Executor::open_pending_on_configured_name`).
/// * Armed after a node exists, it opens now, and a publisher that cannot be
///   created is REPORTED here, not fatal: the tables stay installed and every
///   violation still reaches the log (the floor).
///
/// Returns whether a reporter is armed (or waiting for the primary node)
/// after the call.
///
/// # Safety
/// `slot` must not move, and must outlive every spin of `executor`, until the
/// sink is removed (`set_violation_sink(None)`) or the executor is dropped —
/// [`DiagSink::hook`]'s contract.
pub unsafe fn arm_reporter(
    executor: &mut Executor<'_>,
    domain_id: u32,
    slot: &mut Option<DiagSink>,
) -> bool {
    if slot.is_some() || executor.primary_node_open_pending() {
        return true;
    }
    if crate::census_hooks::recording_run() {
        return false;
    }
    // RFC-0128 D8 (phase-554 W3 slice B) -- the publisher belongs to the
    // primary node, and the reporter is armed BEFORE any node exists (the
    // tables must precede every entity). So the open is handed to the
    // executor, which runs it the moment the primary node is registered: a
    // failure then fails that node's registration, loudly. When a node is
    // already registered it runs now, and a failure is reported here.
    let ctx = slot as *mut Option<DiagSink> as *mut c_void;
    // SAFETY: `slot` outlives the executor's spins (this fn's contract), so
    // it is valid when the hook runs.
    match unsafe { executor.open_on_primary_node(open_reporter, ctx, domain_id) } {
        Ok(()) => true,
        Err(e) => {
            // issues 1635/1676
            nros_log::log_error!(
                nros_log::get_logger("nros.contract"),
                "contract monitors installed, but the {} publisher could not be created \
                 ({:?}); violations stay in the log only",
                DIAG_TOPIC,
                e
            );
            false
        }
    }
}

/// The executor-run half of [`arm_reporter`]: open the publisher on the
/// primary node, fill `slot`, and point the violation sink at it.
///
/// # Safety
/// `ctx` is the `*mut Option<DiagSink>` [`arm_reporter`] installed, under its
/// contract.
unsafe fn open_reporter(
    ctx: *mut c_void,
    domain_id: u32,
    executor: &mut Executor<'_>,
) -> Result<(), NodeError> {
    let slot = unsafe { &mut *(ctx as *mut Option<DiagSink>) };
    if slot.is_some() {
        return Ok(());
    }
    // A backend that cannot carry the report's type (a DDS image with no
    // descriptor linked for it) leaves the monitors running and their
    // violations in the log: the node registers, as it did before the open
    // moved to registration. Every other failure still fails it.
    let Some(sink) = Executor::optional_executor_entity(DiagSink::create(executor, domain_id))?
    else {
        nros_log::log_error!(
            nros_log::get_logger("nros.contract"),
            "contract monitors installed, but the {} publisher is unavailable: this image's \
             RMW cannot carry diagnostic_msgs/msg/DiagnosticArray (a DDS backend needs the \
             diagnostic_msgs type linked); violations stay in the log only",
            DIAG_TOPIC
        );
        return Ok(());
    };
    let sink = slot.insert(sink);
    // SAFETY: `slot` does not move and outlives the executor's spins
    // (`arm_reporter`'s contract).
    unsafe { sink.hook(executor) };
    Ok(())
}
