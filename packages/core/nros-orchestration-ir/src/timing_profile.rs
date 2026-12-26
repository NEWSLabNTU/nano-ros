//! A board's timing profile: the kernel facts the response-time analysis
//! needs about one board, under one build.
//!
//! These are facts about what runs on the board, not about what the board is,
//! so they live beside the execution-time profiles (`[wcet]`) and not in the
//! board descriptor. A project states them in `system.toml`:
//!
//! ```toml
//! [timing.profiles.an385-freertos-1khz]
//! board = "mps2-an385"
//! source = "stated"
//! tick_us = 1000
//! release_us = 4
//! scheduling_us = 2
//! context_switch_us = 3
//! tick_handler_us = 2
//! interrupt_us = 1
//! crpd_us = 0
//!
//! [timing.select]
//! talker = "an385-freertos-1khz"
//! ```
//!
//! The kernel's overheads are decomposed, one key per mechanism, because one
//! number per release cannot be checked against a measurement and hides which
//! mechanism costs what. [`crate::timing_profile::TimingProfile::overheads`]
//! hands them to the response-time analysis, which charges each where it
//! occurs ([`crate::rta`]). Every key is in microseconds:
//!
//! | Key | The cost of | Charged |
//! | --- | --- | --- |
//! | `tick_us` | (the tick period) | as release jitter on every timer |
//! | `release_us` | a timer or event making a job ready | once per job |
//! | `scheduling_us` | one scheduling decision | once per job, and once per preemption |
//! | `context_switch_us` | one context switch | once per job, and once per preemption |
//! | `tick_handler_us` | the tick handler | once per tick, above every level |
//! | `interrupt_us` | an interrupt's entry and exit | once per interrupt |
//! | `ipi_us` | an inter-processor interrupt | not yet: a gap on a multi-core image |
//! | `crpd_us` | reloading the cache after one preemption | once per preemption |
//!
//! A core without caches states `crpd_us = 0`.
//!
//! A board whose executor drives the RMW sessions itself (caller mode: zenoh
//! on ThreadX and bare metal, every XRCE image) states one session drain's
//! cost per backend: `frame_us`, the worst single `drive_io(0)` (the
//! backend's per-call budget of full reads, the timers due with them and any
//! output flush), and `idle_us`, one `drive_io(0)` with nothing to read. A drain polls every session the executor holds, so
//! one release costs the waking session's frame plus every other session's
//! idle poll; the analysis charges it per release at the link's frame rate. An image whose profile does not
//! state its backend's cost reports the `<backend>.drive_io_cost` gap:
//!
//! ```toml
//! [timing.profiles.an385-freertos-1khz.drive_io_cost_us]
//! zenoh = { frame_us = 40, idle_us = 6 }
//! ```
//!
//! A number taken on an emulator is entered in a `stated` profile, naming its
//! run, for the reason below.
//!
//! The board's interrupt sources are rows of the same profile. Each handler
//! is charged above every level, once per `min_interarrival_us`, at
//! `handler_us` plus `interrupt_us`; it is charged on every core of the image,
//! because nothing yet says which core a handler runs on. A board with none
//! states `interrupts = []`, and a profile without the key leaves interrupt
//! interference out of the bound, reported as a gap:
//!
//! ```toml
//! [[timing.profiles.an385-freertos-1khz.interrupts]]
//! name = "eth-rx"
//! handler_us = 6
//! min_interarrival_us = 100
//! ```
//!
//! A measured profile names its run and the conditions it was measured
//! under, because a measured overhead holds only under them:
//!
//! ```toml
//! [timing.profiles.an385-measured]
//! board = "mps2-an385"
//! source = "measured"
//! run = "an385-2026-12-13-a"
//! release_us = 5
//!
//! [timing.profiles.an385-measured.conditions]
//! runner = "hardware"
//! commit = "c0ffee"
//! build = "release"
//! load = "the suite alone"
//! clock_hz = 25000000
//! ```
//!
//! The timing suite's writer (`scripts/bench/timing-log-to-profile.py`)
//! writes such a table from a run on the board. A run on an emulator is
//! refused, by the writer and by
//! [`crate::timing_profile::TimingProfile::validate`] alike: the
//! emulator's timing is not the board's, so nothing it measures is claimed
//! as measured.
//!
//! Absent stays the default. A field nobody states is `None`, and the
//! analysis reports it as a gap; nothing fills it in from a kernel's usual
//! configuration, because a default that is wrong for the board is worse than
//! a fact reported missing.

// RFC-0151 D8, D9 and Q5 (ruled (b): a per-board profile beside the WCET
// profile); #6305 adds the tick.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Where a profile's facts come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TimingSource {
    /// Written by hand, from the kernel's configuration.
    Stated,
    /// Measured on the board by a run that `run` names.
    Measured,
}

// GitHub #7802.
/// `[timing.profiles.<name>.pass_chores]`: the executor's per-pass chores as
/// a line over its shape. Each coefficient bounds every measured sample from
/// above (rta-check reads costs as upper bounds), so a mean or a median fit
/// is not one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PassChores {
    /// An idle pass of an executor with no entry and no capacity, ns.
    pub base_ns: u64,
    /// Per registered entry, ns.
    pub per_entry_ns: u64,
    /// Per slot of capacity, used or not, ns.
    pub per_slot_ns: u64,
    /// The largest entry count the run measured: a larger executor gets no
    /// bound from this line.
    pub measured_entries: u64,
    /// The largest capacity the run measured.
    pub measured_capacity: u64,
}

/// One board's timing facts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimingProfile {
    /// The board these facts hold for. An image on another board may not
    /// select the profile.
    pub board: String,
    pub source: TimingSource,
    /// The measuring run: required when `source = "measured"`, so a verdict
    /// that rests on a measured fact can name it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    /// The conditions the facts were measured under: required when
    /// `source = "measured"`, because a measured overhead holds only under
    /// the build and the load it was measured with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conditions: Option<RunConditions>,
    /// The kernel's tick period in microseconds (a tickless kernel: its
    /// timer's resolution). A timer release is rounded to the tick, which adds
    /// up to one tick of release jitter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tick_us: Option<u64>,
    /// A release: from the timer or event to the job being ready.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_us: Option<u64>,
    /// One scheduling decision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduling_us: Option<u64>,
    /// One context switch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_switch_us: Option<u64>,
    /// The tick handler, once per tick.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tick_handler_us: Option<u64>,
    /// An interrupt's entry and exit, beside its handler.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interrupt_us: Option<u64>,
    /// An inter-processor interrupt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ipi_us: Option<u64>,
    /// The cache-related preemption delay: a bound on reloading the cache
    /// after one preemption.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crpd_us: Option<u64>,
    // RFC-0150 S8.R5r's C_check.
    /// The executor's contract-monitor check, run at the start of a pass
    /// before it dispatches: the cost the realized FTTI check charges a
    /// detection. Not a kernel overhead, and never charged to an ordinary
    /// task's response.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor_check_us: Option<u64>,
    /// The executor's chores under its lock at the end of a pass (timer
    /// overrun, jitter, stack and liveness checks, queued reports), once per
    /// hold, without the contract-monitor check (`monitor_check_us`). A more
    /// urgent level waiting for the lock waits for them, and every wake of a
    /// level runs them once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass_chores_us: Option<u64>,
    // GitHub #7802.
    /// The chores as a line over the executor's shape, with the shape it was
    /// measured at: `[timing.profiles.<name>.pass_chores]`. In place of
    /// `pass_chores_us`, which is read as this line's base with a measured
    /// shape of 0 (so it bounds no executor with an entry).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass_chores: Option<PassChores>,
    /// One idle poll of a service server under the executor's lock at the end
    /// of a pass; a hold polls each server its level serves once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_poll_us: Option<u64>,
    /// The board's interrupt sources, one `[[timing.profiles.<name>.interrupts]]`
    /// row each. `interrupts = []` states that the board has none; a profile
    /// without the key leaves interrupt interference out of the bound (a gap).
    /// Each source is charged on every core of the image, because nothing
    /// yet says which core its handler runs on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interrupts: Option<Vec<InterruptSource>>,
    // GitHub #6861.
    /// The cost of a session drain, per RMW backend (`zenoh`, `xrce`), on a
    /// board whose executor drives the sessions itself (caller mode). A drain
    /// runs `drive_io(0)` on EVERY session the executor holds: the one whose
    /// frame woke it takes the worst single such call (`frame_us`: the
    /// backend's per-call budget of full reads, the session timers due with
    /// them and any output flush) and each other session is polled with
    /// nothing to read (`idle_us`). Releases are still counted per frame. A backend's
    /// `[[rmw.realtime.rx]]` row names it as
    /// `{ board = "<backend>.drive_io_cost" }`; a backend the table does not
    /// list is a gap naming that fact. See [`Self::drain_cost`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drive_io_cost_us: Option<std::collections::BTreeMap<String, DriveIoCost>>,
    // GitHub #6761 -- RFC-0151 D9, D18.
    /// What this board states about an RMW backend's own work, per backend
    /// (`zenoh`, `xrce`): the target-measured costs of its tasks' parts, which
    /// replace the backend's host-measured ones for an image that selects this
    /// profile. The backend's `nros-rmw.toml` keeps the structure: which
    /// tasks, which parts, and when each is released.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rmw: Option<std::collections::BTreeMap<String, RmwBoardFacts>>,
}

// GitHub #6761.
/// One backend's facts as one board states them
/// (`[timing.profiles.<p>.rmw.<backend>]`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RmwBoardFacts {
    /// The costs of the backend's tasks on this board, one row per task, in
    /// the spelling of `[[rmw.facts.tasks]]` but with costs only: a release
    /// or a period is the backend's, not the board's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tasks: Vec<TaskCost>,
    // GitHub #6767.
    /// What a write under the backend's socket-writing lock does on this
    /// board (`[timing.profiles.<p>.rmw.<backend>.write]`). Stated in full,
    /// it bounds the lock's section; otherwise the lock stays one whose
    /// section rests on the network.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub write: Option<WriteSemantics>,
    // GitHub #7203.
    /// On a board whose executor drives the sessions itself, the cost of one
    /// session reopen attempt beyond the handshake wait the backend bounds
    /// from the build's knobs: the connect, the teardown of a failed attempt
    /// and the replay after a good one. The backend's
    /// `[rmw.realtime.reconnect]` names it as
    /// `{ board = "<backend>.reconnect_overhead" }`; unstated, it is a gap
    /// naming that fact. See [`TimingProfile::reconnect_overhead`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reconnect_overhead_us: Option<u64>,
}

// GitHub #6767.
/// A write under the backend's socket-writing lock, as one board states it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WriteSemantics {
    /// Whether a write can wait on the socket. Only `false` bounds the
    /// section.
    pub blocks: bool,
    /// What a write does when the socket's buffer is full.
    pub full_buffer: FullBuffer,
    /// The longest section a write holds the lock for, in microseconds.
    pub c_us: u64,
    /// How `c_us` was obtained; `measured` holds only under the profile's
    /// run record.
    pub evidence: crate::evidence::Evidence,
    /// With `deferred`: how long a deferred write waits before it is sent,
    /// in microseconds. A stated assumption about the link, which no
    /// measurement on the node can back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deferral_us: Option<u64>,
    /// With `deferred`: how many writes the deferral queue holds. A write
    /// that finds it full is dropped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue: Option<u32>,
    /// With `deferred`: the backend task that sends a deferred write, which
    /// takes the lock again for another section of `c_us`. Always a named
    /// task: a retry sent by no task's job has no bounded send time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_holder: Option<String>,
}

/// What a write does when the socket's buffer is full.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FullBuffer {
    /// The message is lost: a transport loss.
    Dropped,
    /// The message waits in a bounded queue and is sent later.
    Deferred,
}

impl WriteSemantics {
    /// Why the statement does not bound the section, `None` when it does:
    /// a blocking write, or a `deferred` one missing its deferral, its queue
    /// or its retry holder, or a `dropped` one stating any of them.
    #[must_use]
    pub fn incomplete(&self) -> Option<String> {
        if self.blocks {
            return Some("`blocks = true`: a write can wait on the socket".into());
        }
        let deferred_keys = [
            ("deferral_us", self.deferral_us.is_some()),
            ("queue", self.queue.is_some()),
            ("retry_holder", self.retry_holder.is_some()),
        ];
        match self.full_buffer {
            FullBuffer::Dropped => deferred_keys
                .iter()
                .find(|(_, set)| *set)
                .map(|(k, _)| format!("`{k}` is set, but a `dropped` write defers nothing")),
            FullBuffer::Deferred => {
                if let Some((k, _)) = deferred_keys.iter().find(|(_, set)| !*set) {
                    return Some(format!("a `deferred` write states no `{k}`"));
                }
                if self.queue == Some(0) {
                    return Some("`queue = 0` defers nothing".into());
                }
                None
            }
        }
    }
}

/// A backend task's costs on one board.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskCost {
    /// The task, as the backend names it (`zpico_exec`).
    pub name: String,
    /// How these costs were obtained. `measured` holds only under the
    /// profile's `run`, which a measured row therefore needs.
    pub evidence: crate::evidence::Evidence,
    /// The parts this board states, each by the backend's name for it.
    pub work: Vec<PartCost>,
}

/// One part of a backend task's work, as one board measures it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PartCost {
    /// The part, as the backend names it (`message`).
    pub name: String,
    /// Its worst-case cost per job, in microseconds.
    pub c_us: u64,
    /// Whether it waits mid-run; absent keeps the backend's statement.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "suspension_toml"
    )]
    pub suspension: Option<crate::rta::Suspension>,
}

/// [`crate::rta::Suspension`]'s TOML spelling (`"none"`, `"unbounded"`,
/// `{ s_us = N }`) for an optional field.
mod suspension_toml {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use crate::rta::Suspension;

    #[allow(clippy::ref_option)]
    pub fn serialize<S: Serializer>(v: &Option<Suspension>, s: S) -> Result<S::Ok, S::Error> {
        v.map(Suspension::to_toml).serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Suspension>, D::Error> {
        Option::<toml::Value>::deserialize(d)?
            .map(|v| Suspension::from_toml(&v, "suspension").map_err(serde::de::Error::custom))
            .transpose()
    }
}

/// One interrupt source of the board: the work its handler does and how
/// often it can fire. Charged above every level, as sporadic work released
/// at most once per `min_interarrival_us`.
///
/// A row carries the profile's evidence: in a measured profile its numbers
/// read as measured by the profile's run, so a row nobody measured belongs in
/// a stated profile.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InterruptSource {
    /// The source, as a verdict names it (`eth-rx`).
    pub name: String,
    /// The handler's worst-case execution time, in microseconds; its entry
    /// and exit are the profile's `interrupt_us`.
    pub handler_us: u64,
    /// The least time between two of its interrupts, in microseconds.
    pub min_interarrival_us: u64,
}

// GitHub #6861.
/// One backend's session-drive costs, in microseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DriveIoCost {
    /// The worst single `drive_io(0)` on the session whose frame woke the
    /// drain: the backend's per-call budget of reads at full size (zenoh:
    /// `ZPICO_SPIN_BUDGET` steps; XRCE: one transport message), the session
    /// timers due with them and any output flush.
    pub frame_us: u64,
    /// `drive_io(0)` on a session with nothing to read.
    pub idle_us: u64,
}

/// What ran the measurement.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunnerKind {
    /// The board itself.
    Hardware,
    /// An emulator or simulator (QEMU, Renode, an FVP). Its timing is the
    /// emulator's, not the board's, so nothing it measures is a fact about
    /// the board.
    Emulator,
}

/// The conditions a measuring run held: what a reader needs in order to ask
/// whether the facts still describe a deployment.
// RFC-0151 D9: a measured overhead holds only under the conditions it was
// measured in, so the profile records them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunConditions {
    /// What ran the suite.
    pub runner: RunnerKind,
    /// The commit the suite was built from.
    pub commit: String,
    /// The build profile the suite was built with.
    pub build: String,
    /// The load the board carried while the suite ran. An overhead measured
    /// under one load holds under that load; nothing proves a deployment's
    /// load is no worse, so the premise is written down where a reviewer can
    /// read it.
    pub load: String,
    /// The kernel and its configuration, as the suite reported them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kernel: Option<String>,
    /// The CPU, as the suite reported it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu: Option<String>,
    /// The clock the suite's cycle counts were converted with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock_hz: Option<u64>,
}

/// Why a timing profile cannot be believed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TimingError {
    /// `source = "measured"` with no `run`.
    MeasuredWithoutRun,
    // GitHub #7802.
    /// Both `pass_chores_us` and a `[pass_chores]` table.
    PassChoresTwice,
    /// `source = "measured"` with no `[conditions]`.
    MeasuredWithoutConditions,
    /// `source = "measured"` from a run on an emulator.
    MeasuredOnEmulator,
    /// `tick_us = 0`: a tickless kernel states its timer's resolution.
    ZeroTick,
    /// An interrupt source with `min_interarrival_us = 0`: no bound.
    ZeroInterarrival(String),
    /// Two interrupt sources of one name.
    DuplicateInterrupt(String),
    /// A `drive_io_cost_us` key that is not a backend name (empty, or
    /// dotted as the fact it would resolve is).
    DriveIoCostBackend(String),
    /// A backend whose idle poll is stated above its frame drive, which
    /// includes a poll.
    DriveIoIdleAboveFrame(String),
    /// An `rmw` key that is not a backend name (empty, or dotted).
    RmwBackend(String),
    /// A task cost at `measured` evidence in a profile with no run record
    /// (`source = "measured"`, a `run`, hardware `conditions`): a measured
    /// number holds only under the run that measured it.
    MeasuredTaskCostWithoutRunRecord { backend: String, task: String },
    /// One task, or one part of a task, stated twice for one backend.
    DuplicateTaskCost { backend: String, what: String },
    /// A `write` table that does not bound the lock's section.
    WriteIncomplete { backend: String, why: String },
    /// A `write` cost at `measured` evidence in a profile with no run record.
    MeasuredWriteWithoutRunRecord { backend: String },
    /// A backend task's part is stated to cost nothing.
    // GitHub #7192: every window count assumes a job takes at least 1 µs.
    ZeroTaskCost {
        backend: String,
        task: String,
        part: String,
    },
}

impl std::fmt::Display for TimingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MeasuredWithoutRun => write!(
                f,
                "`source = \"measured\"` names no `run`; say which measuring run the facts \
                 come from, or state them with `source = \"stated\"`"
            ),
            Self::MeasuredWithoutConditions => write!(
                f,
                "`source = \"measured\"` records no `conditions`; a measured overhead holds \
                 only under the build and load it was measured with, so say which (runner, \
                 commit, build, load)"
            ),
            Self::MeasuredOnEmulator => write!(
                f,
                "`source = \"measured\"` from a run on an emulator; an emulator's timing is \
                 not the board's, so measure on the board or state the facts with \
                 `source = \"stated\"`"
            ),
            Self::PassChoresTwice => write!(
                f,
                "the profile states both `pass_chores_us` and a `[pass_chores]` table; state \
                 the table alone"
            ),
            Self::ZeroTick => write!(
                f,
                "`tick_us = 0` is not a tick period; a tickless kernel states its timer's \
                 resolution"
            ),
            Self::ZeroInterarrival(name) => write!(
                f,
                "interrupt `{name}` states `min_interarrival_us = 0`, which bounds nothing; \
                 state the least time between two of its interrupts"
            ),
            Self::DuplicateInterrupt(name) => write!(
                f,
                "interrupt `{name}` is stated twice; give each source one row"
            ),
            Self::DriveIoCostBackend(key) => write!(
                f,
                "`drive_io_cost_us` key `{key}` is not an RMW backend name; key each drain \
                 cost by its backend (`zenoh = 40`), as the `<backend>.drive_io_cost` fact \
                 a `[[rmw.realtime.rx]]` row names"
            ),
            Self::DriveIoIdleAboveFrame(backend) => write!(
                f,
                "`drive_io_cost_us.{backend}` states `idle_us` above `frame_us`; a drive that \
                 handles a frame includes the poll, so `frame_us` is at least `idle_us`"
            ),
            Self::RmwBackend(key) => write!(
                f,
                "`rmw` key `{key}` is not an RMW backend name; key each backend's facts by its \
                 name (`[timing.profiles.<p>.rmw.zenoh]`)"
            ),
            Self::MeasuredTaskCostWithoutRunRecord { backend, task } => write!(
                f,
                "`rmw.{backend}` states the costs of backend task `{task}` at `measured` \
                 evidence, but the profile has no run record; a measured cost holds only under \
                 the run that measured it, so give the profile `source = \"measured\"`, its \
                 `run` and the `conditions` of a run on the board, or state the costs at \
                 `declared` evidence"
            ),
            Self::WriteIncomplete { backend, why } => write!(
                f,
                "`rmw.{backend}.write` does not bound a write's section: {why}; state \
                 `blocks = false`, `full_buffer` and `c_us`, and for `deferred` also \
                 `deferral_us`, `queue` and `retry_holder`, or leave the table out"
            ),
            Self::MeasuredWriteWithoutRunRecord { backend } => write!(
                f,
                "`rmw.{backend}.write` states its `c_us` at `measured` evidence, but the \
                 profile has no run record; give the profile `source = \"measured\"`, its \
                 `run` and the `conditions` of a run on the board, or state it at `declared` \
                 evidence"
            ),
            Self::DuplicateTaskCost { backend, what } => write!(
                f,
                "`rmw.{backend}` states {what} twice; give each task, and each of its parts, \
                 one row"
            ),
            Self::ZeroTaskCost {
                backend,
                task,
                part,
            } => write!(
                f,
                "`rmw.{backend}` states that the `{part}` work of task `{task}` costs 0 µs; an \
                 execution time is at least 1 µs, and an unknown one is left out"
            ),
        }
    }
}

impl TimingProfile {
    /// Every reason the profile cannot be believed; empty when it can.
    #[must_use]
    pub fn validate(&self) -> Vec<TimingError> {
        let mut errors = Vec::new();
        if self.source == TimingSource::Measured && self.run.is_none() {
            errors.push(TimingError::MeasuredWithoutRun);
        }
        if self.source == TimingSource::Measured {
            match &self.conditions {
                None => errors.push(TimingError::MeasuredWithoutConditions),
                Some(c) if c.runner == RunnerKind::Emulator => {
                    errors.push(TimingError::MeasuredOnEmulator);
                }
                Some(_) => {}
            }
        }
        if self.tick_us == Some(0) {
            errors.push(TimingError::ZeroTick);
        }
        if self.pass_chores_us.is_some() && self.pass_chores.is_some() {
            errors.push(TimingError::PassChoresTwice);
        }
        let mut seen = std::collections::BTreeSet::new();
        for i in self.interrupts.iter().flatten() {
            if i.min_interarrival_us == 0 {
                errors.push(TimingError::ZeroInterarrival(i.name.clone()));
            }
            if !seen.insert(i.name.as_str()) {
                errors.push(TimingError::DuplicateInterrupt(i.name.clone()));
            }
        }
        for (backend, cost) in self.drive_io_cost_us.iter().flatten() {
            if backend.is_empty() || backend.contains('.') {
                errors.push(TimingError::DriveIoCostBackend(backend.clone()));
            }
            if cost.idle_us > cost.frame_us {
                errors.push(TimingError::DriveIoIdleAboveFrame(backend.clone()));
            }
        }
        // GitHub #6761 -- RFC-0151 D9: a measured term holds only under its
        // run's record, the backend's task costs as every other.
        for (backend, facts) in self.rmw.iter().flatten() {
            if backend.is_empty() || backend.contains('.') {
                errors.push(TimingError::RmwBackend(backend.clone()));
            }
            // GitHub #6767.
            if let Some(w) = &facts.write {
                if let Some(why) = w.incomplete() {
                    errors.push(TimingError::WriteIncomplete {
                        backend: backend.clone(),
                        why,
                    });
                }
                if w.evidence == crate::evidence::Evidence::Measured
                    && self.measured_run().is_none()
                {
                    errors.push(TimingError::MeasuredWriteWithoutRunRecord {
                        backend: backend.clone(),
                    });
                }
            }
            let mut tasks = std::collections::BTreeSet::new();
            for t in &facts.tasks {
                if !tasks.insert(t.name.as_str()) {
                    errors.push(TimingError::DuplicateTaskCost {
                        backend: backend.clone(),
                        what: format!("task `{}`", t.name),
                    });
                }
                if t.evidence == crate::evidence::Evidence::Measured
                    && self.measured_run().is_none()
                {
                    errors.push(TimingError::MeasuredTaskCostWithoutRunRecord {
                        backend: backend.clone(),
                        task: t.name.clone(),
                    });
                }
                let mut parts = std::collections::BTreeSet::new();
                for w in &t.work {
                    if !parts.insert(w.name.as_str()) {
                        errors.push(TimingError::DuplicateTaskCost {
                            backend: backend.clone(),
                            what: format!("part `{}` of task `{}`", w.name, t.name),
                        });
                    }
                    if w.c_us == 0 {
                        errors.push(TimingError::ZeroTaskCost {
                            backend: backend.clone(),
                            task: t.name.clone(),
                            part: w.name.clone(),
                        });
                    }
                }
            }
        }
        errors
    }

    // GitHub #6861.
    /// The cost of one drain release over `sessions`, the board fact
    /// (`<backend>.drive_io_cost`) of each session the executor drives, with
    /// the profile's evidence as [`Self::overheads`] carries it. Whichever
    /// session's frame wakes the drain, every other session is polled idle,
    /// so the bound is the largest `frame_us + Σ idle_us of the others`
    /// over the choice of waking session; with one session it is that
    /// session's `frame_us`. `None` when `sessions` is empty, a fact is not
    /// a drive cost, or the profile does not state one for its backend.
    #[must_use]
    pub fn drain_cost(&self, sessions: &[&str]) -> Option<crate::rta::Term> {
        let table = self.drive_io_cost_us.as_ref()?;
        let costs = sessions
            .iter()
            .map(|fact| table.get(fact.strip_suffix(".drive_io_cost")?).copied())
            .collect::<Option<Vec<DriveIoCost>>>()?;
        let idle: u64 = costs.iter().map(|c| c.idle_us).sum();
        let us = costs.iter().map(|c| idle - c.idle_us + c.frame_us).max()?;
        Some(crate::rta::Term {
            us,
            evidence: self.term_evidence(),
        })
    }

    // GitHub #7203.
    /// The overhead of one session reopen attempt the board fact `fact`
    /// (`<backend>.reconnect_overhead`) names, from
    /// [`RmwBoardFacts::reconnect_overhead_us`], with the profile's evidence.
    /// `None` when `fact` is not such a fact or the profile does not state it.
    #[must_use]
    pub fn reconnect_overhead(&self, fact: &str) -> Option<crate::rta::Term> {
        let backend = fact.strip_suffix(".reconnect_overhead")?;
        let us = self.rmw.as_ref()?.get(backend)?.reconnect_overhead_us?;
        Some(crate::rta::Term {
            us,
            evidence: self.term_evidence(),
        })
    }

    /// The run a measured fact of this profile holds under: its run record
    /// (`source = "measured"`, a `run`, and `conditions` from a hardware
    /// runner). `None` when any part is missing: then nothing in the profile
    /// counts as measured, its kernel terms and its backend task costs alike.
    #[must_use]
    pub fn measured_run(&self) -> Option<&str> {
        match (&self.source, &self.run, &self.conditions) {
            (TimingSource::Measured, Some(run), Some(c)) if c.runner == RunnerKind::Hardware => {
                Some(run)
            }
            _ => None,
        }
    }

    /// The evidence a term of this profile carries: measured only under its
    /// run record ([`Self::measured_run`]), stated otherwise.
    fn term_evidence(&self) -> crate::rta::TermEvidence {
        use crate::rta::TermEvidence;
        match self.measured_run() {
            Some(run) => TermEvidence::Measured {
                run: run.to_string(),
            },
            // A measured profile with no run, no conditions or an emulator
            // run does not validate; nothing measured is claimed for it.
            None => TermEvidence::Stated,
        }
    }

    /// The kernel's facts as the response-time analysis charges them, each
    /// term carrying the profile's evidence: a measured profile's run is
    /// named on every verdict that charges one of its terms.
    #[must_use]
    pub fn overheads(&self) -> crate::rta::Overheads {
        use crate::rta::{Term, TermEvidence};
        let evidence = self.term_evidence();
        let irq_evidence = match evidence {
            TermEvidence::Measured { .. } => crate::evidence::Evidence::Measured,
            TermEvidence::Stated => crate::evidence::Evidence::Declared,
        };
        let term = |v: Option<u64>| {
            v.map(|us| Term {
                us,
                evidence: evidence.clone(),
            })
        };
        crate::rta::Overheads {
            tick: term(self.tick_us),
            release: term(self.release_us),
            scheduling: term(self.scheduling_us),
            context_switch: term(self.context_switch_us),
            tick_handler: term(self.tick_handler_us),
            interrupt: term(self.interrupt_us),
            ipi: term(self.ipi_us),
            crpd: term(self.crpd_us),
            monitor_check: term(self.monitor_check_us),
            // GitHub #7802 -- the base, rounded up, and the line over the
            // executor's shape; a bare `pass_chores_us` was measured at no
            // shape at all.
            pass_chores: term(
                self.pass_chores
                    .as_ref()
                    .map(|t| t.base_ns.div_ceil(1_000))
                    .or(self.pass_chores_us),
            ),
            pass_chores_shape: match (&self.pass_chores, self.pass_chores_us) {
                (Some(t), _) => Some(crate::rta::ChoresShape {
                    per_entry_ns: t.per_entry_ns,
                    per_slot_ns: t.per_slot_ns,
                    measured_entries: t.measured_entries,
                    measured_capacity: t.measured_capacity,
                }),
                (None, Some(_)) => Some(crate::rta::ChoresShape {
                    per_entry_ns: 0,
                    per_slot_ns: 0,
                    measured_entries: 0,
                    measured_capacity: 0,
                }),
                (None, None) => None,
            },
            idle_poll: term(self.idle_poll_us),
            interrupts: self.interrupts.as_ref().map(|sources| {
                sources
                    .iter()
                    .map(|i| crate::rta::IrqSource {
                        name: i.name.clone(),
                        c_us: i.handler_us,
                        evidence: irq_evidence,
                        arrival: Some(crate::rta::Arrival {
                            period_us: i.min_interarrival_us,
                            jitter_us: 0,
                        }),
                    })
                    .collect()
            }),
        }
    }
}

/// `[timing]`: board timing profiles, stored as `[wcet]` stores execution
/// times. An image with no `[timing.select]` entry has no stated tick, which
/// the analysis reports as a gap.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemTiming {
    /// `[timing.profiles.<name>]`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub profiles: BTreeMap<String, TimingProfile>,
    /// `[timing.select]`: image id to profile name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub select: BTreeMap<String, String>,
}

/// Why a `[timing]` selection could not be resolved for an image. Each is an
/// error, never a silent `None`: a selection that resolves to nothing would
/// read as "this board states no tick".
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TimingSelectionError {
    /// `[timing.select]` names a profile `[timing.profiles]` does not define.
    UnknownProfile { image: String, profile: String },
    /// The selected profile cannot be believed.
    InvalidProfile {
        image: String,
        profile: String,
        errors: Vec<TimingError>,
    },
    /// The selected profile is another board's.
    OtherBoard {
        image: String,
        profile: String,
        profile_board: String,
        image_board: String,
    },
}

impl std::fmt::Display for TimingSelectionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownProfile { image, profile } => write!(
                f,
                "[timing.select] {image} = \"{profile}\" names no profile under \
                 [timing.profiles]"
            ),
            Self::InvalidProfile {
                image,
                profile,
                errors,
            } => {
                write!(
                    f,
                    "[timing.profiles.{profile}] (selected by {image}) cannot be believed:"
                )?;
                for e in errors {
                    write!(f, "\n  - {e}")?;
                }
                Ok(())
            }
            Self::OtherBoard {
                image,
                profile,
                profile_board,
                image_board,
            } => write!(
                f,
                "[timing.select] {image} = \"{profile}\" selects a profile for board \
                 `{profile_board}`, but `{image}` is built for `{image_board}`; a kernel \
                 fact measured or stated for one board does not hold on another. Select a \
                 profile whose `board` is `{image_board}`."
            ),
        }
    }
}

impl SystemTiming {
    /// The timing profile `image` selects, validated against the image's
    /// `board`. `Ok(None)`: no `[timing]` section, or no `[timing.select]`
    /// entry for the image.
    pub fn profile_for_image(
        &self,
        image: &str,
        board: &str,
    ) -> Result<Option<&TimingProfile>, TimingSelectionError> {
        let timing = self;
        let Some(name) = timing.select.get(image) else {
            return Ok(None);
        };
        let profile =
            timing
                .profiles
                .get(name)
                .ok_or_else(|| TimingSelectionError::UnknownProfile {
                    image: image.to_string(),
                    profile: name.clone(),
                })?;
        let errors = profile.validate();
        if !errors.is_empty() {
            return Err(TimingSelectionError::InvalidProfile {
                image: image.to_string(),
                profile: name.clone(),
                errors,
            });
        }
        if profile.board != board {
            return Err(TimingSelectionError::OtherBoard {
                image: image.to_string(),
                profile: name.clone(),
                profile_board: profile.board.clone(),
                image_board: board.to_string(),
            });
        }
        Ok(Some(profile))
    }
}

#[cfg(test)]
mod tests {
    // GitHub #7203.
    #[test]
    fn a_reopen_attempts_overhead_is_the_boards_per_backend() {
        let p = profile(&format!(
            "{BOARD}[rmw.zenoh]\nreconnect_overhead_us = 48000\n"
        ))
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            p.reconnect_overhead("zenoh.reconnect_overhead")
                .map(|t| t.us),
            Some(48_000)
        );
        assert_eq!(p.reconnect_overhead("xrce.reconnect_overhead"), None);
        assert_eq!(p.reconnect_overhead("zenoh.drive_io_cost"), None);
    }
    use super::*;

    fn profile(toml_body: &str) -> Result<TimingProfile, toml::de::Error> {
        toml::from_str(toml_body)
    }

    /// A hardware run's conditions, as a `[conditions]` table.
    const ON_HARDWARE: &str = "[conditions]\nrunner = \"hardware\"\ncommit = \"c0ffee\"\n\
                               build = \"release\"\nload = \"the suite alone\"\n";

    #[test]
    fn a_stated_tick_parses_and_validates() {
        let p = profile("board = \"mps2-an385\"\nsource = \"stated\"\ntick_us = 1000\n").unwrap();
        assert_eq!(p.tick_us, Some(1000));
        assert_eq!(p.validate(), []);
    }

    // GitHub #7802.
    #[test]
    fn the_chores_table_is_a_line_with_its_measured_shape() {
        let p = profile(
            "board = \"b\"\nsource = \"stated\"\n[pass_chores]\nbase_ns = 600\n\
             per_entry_ns = 95\nper_slot_ns = 4\nmeasured_entries = 64\n\
             measured_capacity = 64\n",
        )
        .unwrap();
        assert_eq!(p.validate(), []);
        let o = p.overheads();
        assert_eq!(o.pass_chores.map(|t| t.us), Some(1), "600 ns, rounded up");
        assert_eq!(
            o.pass_chores_shape,
            Some(crate::rta::ChoresShape {
                per_entry_ns: 95,
                per_slot_ns: 4,
                measured_entries: 64,
                measured_capacity: 64,
            })
        );
    }

    // GitHub #7802.
    #[test]
    fn a_bare_chores_number_was_measured_at_no_shape() {
        let p = profile("board = \"b\"\nsource = \"stated\"\npass_chores_us = 6\n").unwrap();
        assert_eq!(p.validate(), []);
        let o = p.overheads();
        assert_eq!(o.pass_chores.map(|t| t.us), Some(6));
        let shape = o.pass_chores_shape.expect("a shape");
        assert_eq!((shape.measured_entries, shape.measured_capacity), (0, 0));
        let both = profile(
            "board = \"b\"\nsource = \"stated\"\npass_chores_us = 6\n[pass_chores]\n\
             base_ns = 600\nper_entry_ns = 95\nper_slot_ns = 4\nmeasured_entries = 64\n\
             measured_capacity = 64\n",
        )
        .unwrap();
        assert_eq!(both.validate(), [TimingError::PassChoresTwice]);
    }

    #[test]
    fn an_absent_tick_stays_absent() {
        let p = profile("board = \"b\"\nsource = \"stated\"\n").unwrap();
        assert_eq!(p.tick_us, None);
        assert_eq!(p.validate(), []);
    }

    #[test]
    fn a_measured_profile_names_its_run_and_a_tick_is_not_zero() {
        let p = profile("board = \"b\"\nsource = \"measured\"\ntick_us = 0\n").unwrap();
        assert_eq!(
            p.validate(),
            [
                TimingError::MeasuredWithoutRun,
                TimingError::MeasuredWithoutConditions,
                TimingError::ZeroTick
            ]
        );
        let p = profile(&format!(
            "board = \"b\"\nsource = \"measured\"\nrun = \"r1\"\n{ON_HARDWARE}"
        ))
        .unwrap();
        assert_eq!(p.validate(), []);
    }

    /// RFC-0151 D9 -- a measured overhead holds only under its conditions, and
    /// an emulator's timing is not the board's: a measured profile records
    /// its conditions, and one from an emulator run is refused and claims
    /// nothing measured.
    #[test]
    fn a_measured_profile_records_its_conditions_and_never_comes_from_an_emulator() {
        use crate::rta::TermEvidence;
        let bare = "board = \"b\"\nsource = \"measured\"\nrun = \"r1\"\nrelease_us = 4\n";
        let p = profile(bare).unwrap();
        assert_eq!(p.validate(), [TimingError::MeasuredWithoutConditions]);
        assert_eq!(
            p.overheads().release.unwrap().evidence,
            TermEvidence::Stated
        );

        let emulated = format!("{bare}{}", ON_HARDWARE.replace("hardware", "emulator"));
        let p = profile(&emulated).unwrap();
        assert_eq!(p.validate(), [TimingError::MeasuredOnEmulator]);
        assert_eq!(
            p.overheads().release.unwrap().evidence,
            TermEvidence::Stated,
            "an emulator run claims nothing measured"
        );

        let p = profile(&format!("{bare}{ON_HARDWARE}")).unwrap();
        assert_eq!(
            p.overheads().release.unwrap().evidence,
            TermEvidence::Measured { run: "r1".into() }
        );
        let c = p.conditions.unwrap();
        assert_eq!(
            (c.runner, c.load.as_str()),
            (RunnerKind::Hardware, "the suite alone")
        );

        // Each condition the premise rests on is required, and an unknown
        // one is refused.
        for drop in ["commit", "build", "load", "runner"] {
            let t: String = ON_HARDWARE
                .lines()
                .filter(|l| !l.starts_with(drop))
                .map(|l| format!("{l}\n"))
                .collect();
            assert!(profile(&format!("{bare}{t}")).is_err(), "without `{drop}`");
        }
        assert!(profile(&format!("{bare}{ON_HARDWARE}temperature = 40\n")).is_err());
    }

    #[test]
    fn each_overhead_is_its_own_term_with_the_profiles_evidence() {
        use crate::rta::{Term, TermEvidence};
        let p = profile(&format!(
            "board = \"b\"\nsource = \"measured\"\nrun = \"r7\"\nrelease_us = 4\n\
             context_switch_us = 3\ncrpd_us = 0\n{ON_HARDWARE}"
        ))
        .unwrap();
        let o = p.overheads();
        let measured = |us| {
            Some(Term {
                us,
                evidence: TermEvidence::Measured { run: "r7".into() },
            })
        };
        assert_eq!(o.release, measured(4));
        assert_eq!(o.context_switch, measured(3));
        assert_eq!(o.crpd, measured(0), "a stated zero is not an absent term");
        assert_eq!(o.scheduling, None);
        assert_eq!(o.tick, None);

        let p = profile("board = \"b\"\nsource = \"stated\"\ntick_us = 1000\n").unwrap();
        assert_eq!(
            p.overheads().tick,
            Some(Term {
                us: 1000,
                evidence: TermEvidence::Stated
            })
        );
    }

    /// #6328 E1 -- the profile the timing suite's writer
    /// (`scripts/bench/timing-log-to-profile.py`) writes is one this type
    /// reads and believes. The writer's self-test writes the same file byte
    /// for byte, so the two cannot drift apart.
    #[test]
    fn the_writers_profile_parses_validates_and_names_its_run() {
        use crate::rta::TermEvidence;
        let text = include_str!("../tests/data/timing-profile-measured.toml");
        let doc: toml::Table = text.parse().unwrap();
        let p: TimingProfile = doc["timing"]["profiles"]["an385-measured"]
            .clone()
            .try_into()
            .unwrap();
        assert_eq!(p.validate(), []);
        assert_eq!(p.release_us, Some(5));
        assert_eq!(
            p.overheads().release.unwrap().evidence,
            TermEvidence::Measured {
                run: "an385-2026-12-13-a".into()
            }
        );
        assert_eq!(p.conditions.unwrap().clock_hz, Some(25_000_000));
    }

    // GitHub #7830.
    /// The writer's profile for a run of the executor's own probe
    /// (`nros-node`'s `pass-timing-probe`): its `[pass_chores]` line parses,
    /// validates and bounds the shapes the run measured.
    #[test]
    fn the_writers_probe_profile_states_the_chores_line() {
        let text = include_str!("../tests/data/timing-profile-measured-probe.toml");
        let doc: toml::Table = text.parse().unwrap();
        let p: TimingProfile = doc["timing"]["profiles"]["probe"]
            .clone()
            .try_into()
            .unwrap();
        assert_eq!(p.validate(), []);
        assert_eq!(p.monitor_check_us, Some(3));
        let c = p.pass_chores.unwrap();
        assert_eq!((c.measured_entries, c.measured_capacity), (6, 16));
        // The writer's self-test log measured 3000 ns at (2, 4) and 7001 ns
        // at (6, 16); the line is at or above both.
        for (e, cap, ns) in [(2u64, 4u64, 3000u64), (6, 16, 7001)] {
            assert!(c.base_ns + c.per_entry_ns * e + c.per_slot_ns * cap >= ns);
        }
    }

    #[test]
    fn an_unknown_key_is_refused() {
        assert!(profile("board = \"b\"\nsource = \"stated\"\ntick_hz = 1000\n").is_err());
    }

    const BOARD: &str = "board = \"mps2-an385\"\nsource = \"stated\"\n";

    #[test]
    fn interrupt_sources_become_sporadic_work_and_none_is_a_fact() {
        let p = profile(&format!(
            "{BOARD}[[interrupts]]\nname = \"eth-rx\"\nhandler_us = 6\n\
             min_interarrival_us = 100\n"
        ))
        .unwrap();
        assert_eq!(p.validate(), []);
        let irqs = p.overheads().interrupts.unwrap();
        assert_eq!(
            irqs,
            [crate::rta::IrqSource {
                name: "eth-rx".into(),
                c_us: 6,
                evidence: crate::evidence::Evidence::Declared,
                arrival: Some(crate::rta::Arrival {
                    period_us: 100,
                    jitter_us: 0,
                }),
            }]
        );
        let none = profile(&format!("{BOARD}interrupts = []\n")).unwrap();
        assert_eq!(none.overheads().interrupts, Some(vec![]));
        assert_eq!(profile(BOARD).unwrap().overheads().interrupts, None);
    }

    #[test]
    fn an_interrupt_row_refuses_what_it_does_not_read_and_what_bounds_nothing() {
        // Room for a burst count later: today it is refused, not ignored.
        let burst = profile(&format!(
            "{BOARD}[[interrupts]]\nname = \"can\"\nhandler_us = 2\n\
             min_interarrival_us = 50\nburst = 4\n"
        ))
        .unwrap_err();
        assert!(burst.to_string().contains("burst"), "{burst}");
        let no_rate = profile(&format!(
            "{BOARD}[[interrupts]]\nname = \"can\"\nhandler_us = 2\n"
        ))
        .unwrap_err();
        assert!(
            no_rate.to_string().contains("min_interarrival_us"),
            "{no_rate}"
        );
        let p = profile(&format!(
            "{BOARD}[[interrupts]]\nname = \"can\"\nhandler_us = 2\nmin_interarrival_us = 0\n\
             [[interrupts]]\nname = \"can\"\nhandler_us = 2\nmin_interarrival_us = 9\n"
        ))
        .unwrap();
        assert_eq!(
            p.validate(),
            [
                TimingError::ZeroInterarrival("can".into()),
                TimingError::DuplicateInterrupt("can".into())
            ]
        );
    }

    // GitHub #6861.
    #[test]
    fn a_drain_costs_the_waking_frame_plus_every_other_sessions_idle_poll() {
        use crate::rta::TermEvidence;
        let stated = profile(&format!(
            "{BOARD}[drive_io_cost_us]\nzenoh = {{ frame_us = 40, idle_us = 6 }}\n\
             xrce = {{ frame_us = 30, idle_us = 15 }}\n"
        ))
        .unwrap();
        assert!(stated.validate().is_empty(), "{:?}", stated.validate());
        let z = "zenoh.drive_io_cost";
        let x = "xrce.drive_io_cost";
        let cost = |s: &[&str]| stated.drain_cost(s).map(|t| t.us);
        // One session: its frame.
        assert_eq!(cost(&[z]), Some(40));
        // Two zenoh sessions: one frame, one idle poll.
        assert_eq!(cost(&[z, z]), Some(46));
        // Mixed: whichever session wakes it, the worst is the largest
        // frame-plus-others: zenoh waking (40 + 15) beats xrce (30 + 6).
        assert_eq!(cost(&[z, x]), Some(55));
        assert_eq!(
            stated.drain_cost(&[z]).map(|t| t.evidence),
            Some(TermEvidence::Stated)
        );
        // A backend the profile does not state, a fact that is not a drive
        // cost, or no session at all: a gap, never a partial sum.
        let other = profile(&format!(
            "{BOARD}drive_io_cost_us = {{ zenoh = {{ frame_us = 40, idle_us = 6 }} }}\n"
        ))
        .unwrap();
        assert_eq!(other.drain_cost(&[z, x]), None);
        assert_eq!(other.drain_cost(&["zenoh.tick"]), None);
        assert_eq!(other.drain_cost(&[]), None);

        let measured = profile(&format!(
            "board = \"mps2-an385\"\nsource = \"measured\"\nrun = \"r1\"\n\
             {ON_HARDWARE}[drive_io_cost_us]\nxrce = {{ frame_us = 31, idle_us = 4 }}\n"
        ))
        .unwrap();
        assert!(measured.validate().is_empty(), "{:?}", measured.validate());
        assert_eq!(
            measured.drain_cost(&[x]).map(|t| t.evidence),
            Some(TermEvidence::Measured { run: "r1".into() })
        );
    }

    // GitHub #6761 -- a board's costs for a backend's tasks.
    const ZENOH_COSTS: &str = "[[rmw.zenoh.tasks]]\nname = \"zpico_exec\"\n\
                               evidence = \"measured\"\nwork = [\n\
                               { name = \"message\", c_us = 35, suspension = \"none\" },\n\
                               { name = \"keep-alive\", c_us = 12 },\n]\n";

    #[test]
    fn a_boards_backend_task_costs_parse_and_a_measured_one_needs_the_run() {
        let measured = profile(&format!(
            "board = \"mps2-an385\"\nsource = \"measured\"\nrun = \"r1\"\n\
             {ON_HARDWARE}{ZENOH_COSTS}"
        ))
        .unwrap();
        assert!(measured.validate().is_empty(), "{:?}", measured.validate());
        let task = &measured.rmw.as_ref().unwrap()["zenoh"].tasks[0];
        assert_eq!(
            (task.name.as_str(), task.evidence, task.work.len()),
            ("zpico_exec", crate::evidence::Evidence::Measured, 2)
        );
        assert_eq!(task.work[0].suspension, Some(crate::rta::Suspension::None));
        assert_eq!(task.work[1].suspension, None, "absent keeps the backend's");
        // RFC-0151 D9 (142's rule 7): a measured cost holds only under the
        // profile's run record, the same predicate its kernel terms are
        // measured under. No run, a declared profile that names a run, and a
        // measured profile run on an emulator each refuse it.
        let refused = [TimingError::MeasuredTaskCostWithoutRunRecord {
            backend: "zenoh".into(),
            task: "zpico_exec".into(),
        }];
        let no_run = profile(&format!("{BOARD}{ZENOH_COSTS}")).unwrap();
        assert_eq!(no_run.validate(), refused);
        let stated_with_run = profile(&format!(
            "board = \"mps2-an385\"\nsource = \"stated\"\nrun = \"r1\"\n{ZENOH_COSTS}"
        ))
        .unwrap();
        assert_eq!(stated_with_run.measured_run(), None);
        assert_eq!(stated_with_run.validate(), refused);
        let on_emulator = profile(&format!(
            "board = \"mps2-an385\"\nsource = \"measured\"\nrun = \"r1\"\n\
             [conditions]\nrunner = \"emulator\"\ncommit = \"c0ffee\"\n\
             build = \"release\"\nload = \"the suite alone\"\n{ZENOH_COSTS}"
        ))
        .unwrap();
        assert_eq!(on_emulator.measured_run(), None);
        assert!(
            on_emulator.validate().contains(&refused[0]),
            "{:?}",
            on_emulator.validate()
        );
        assert_eq!(measured.measured_run(), Some("r1"));
    }

    // GitHub #6767 -- a write table bounds the lock only when complete.
    #[test]
    fn a_write_table_is_refused_unless_it_bounds_the_section() {
        let write = |body: &str| {
            profile(&format!(
                "board = \"mps2-an385\"\nsource = \"measured\"\nrun = \"r1\"\n\
                 {ON_HARDWARE}[rmw.zenoh.write]\n{body}"
            ))
            .unwrap()
            .validate()
        };
        let dropped =
            "blocks = false\nfull_buffer = \"dropped\"\nc_us = 4\nevidence = \"measured\"\n";
        assert_eq!(write(dropped), []);
        let deferred = "blocks = false\nfull_buffer = \"deferred\"\nc_us = 4\n\
                        evidence = \"measured\"\ndeferral_us = 500\nqueue = 2\n\
                        retry_holder = \"zpico_flush\"\n";
        assert_eq!(write(deferred), []);
        let why = |body: &str| match write(body).as_slice() {
            [TimingError::WriteIncomplete { why, .. }] => why.clone(),
            other => panic!("{other:?}"),
        };
        assert!(why(&dropped.replace("false", "true")).contains("`blocks = true`"));
        assert!(why(&format!("{dropped}queue = 2\n")).contains("`queue` is set"));
        assert!(why(&deferred.replace("queue = 2\n", "")).contains("no `queue`"));
        assert!(why(&deferred.replace("queue = 2", "queue = 0")).contains("`queue = 0`"));
        // A key it does not read, and a missing cost, do not parse.
        assert!(
            profile(&format!(
                "{BOARD}[rmw.zenoh.write]\n{dropped}lossy = true\n"
            ))
            .is_err()
        );
        assert!(profile(&format!("{BOARD}[rmw.zenoh.write]\nblocks = false\nfull_buffer = \"dropped\"\nevidence = \"declared\"\n")).is_err());
        // A measured cost needs the run record.
        let unrun = profile(&format!("{BOARD}[rmw.zenoh.write]\n{dropped}")).unwrap();
        assert_eq!(
            unrun.validate(),
            [TimingError::MeasuredWriteWithoutRunRecord {
                backend: "zenoh".into()
            }]
        );
    }

    // GitHub #7192: a job takes at least 1 µs. Every window count in the
    // analysis rests on that (a sample leaves at its job's start, at least
    // C before the window ends), so a stated cost of 0 is refused, as a
    // callback's is.
    #[test]
    fn a_boards_task_cost_of_zero_is_refused() {
        let zero = profile(&format!(
            "{BOARD}[[rmw.zenoh.tasks]]\nname = \"zpico_exec\"\nevidence = \"declared\"\n\
             work = [{{ name = \"message\", c_us = 0 }}]\n"
        ))
        .unwrap();
        assert_eq!(
            zero.validate(),
            [TimingError::ZeroTaskCost {
                backend: "zenoh".into(),
                task: "zpico_exec".into(),
                part: "message".into(),
            }]
        );
    }

    // A release or a period is the backend's structure, never the board's;
    // a part stated twice, or a dotted backend key, is refused.
    #[test]
    fn a_boards_task_cost_refuses_a_release_a_repeat_and_a_dotted_backend() {
        let release = profile(&format!(
            "{BOARD}[[rmw.zenoh.tasks]]\nname = \"zpico_exec\"\nevidence = \"declared\"\n\
             work = [{{ name = \"keep-alive\", c_us = 5, release = \"periodic\" }}]\n"
        ))
        .unwrap_err()
        .to_string();
        assert!(release.contains("unknown field `release`"), "{release}");
        let twice = profile(&format!(
            "{BOARD}[[rmw.\"zenoh.x\".tasks]]\nname = \"t\"\nevidence = \"declared\"\n\
             work = [{{ name = \"m\", c_us = 1 }}, {{ name = \"m\", c_us = 2 }}]\n"
        ))
        .unwrap();
        assert_eq!(
            twice.validate(),
            [
                TimingError::RmwBackend("zenoh.x".into()),
                TimingError::DuplicateTaskCost {
                    backend: "zenoh.x".into(),
                    what: "part `m` of task `t`".into(),
                },
            ]
        );
    }

    #[test]
    fn a_drive_cost_keyed_by_anything_but_a_backend_or_cheaper_with_a_frame_is_refused() {
        let p = profile(&format!(
            "{BOARD}[drive_io_cost_us]\n\"zenoh.drive_io_cost\" = {{ frame_us = 4, idle_us = 1 }}\n\
             \"\" = {{ frame_us = 4, idle_us = 1 }}\nxrce = {{ frame_us = 2, idle_us = 3 }}\n"
        ))
        .unwrap();
        assert_eq!(
            p.validate(),
            [
                TimingError::DriveIoCostBackend(String::new()),
                TimingError::DriveIoIdleAboveFrame("xrce".into()),
                TimingError::DriveIoCostBackend("zenoh.drive_io_cost".into()),
            ]
        );
        // One number per backend is the old shape: refused, not guessed.
        assert!(profile(&format!("{BOARD}drive_io_cost_us = {{ zenoh = 40 }}\n")).is_err());
    }
}
