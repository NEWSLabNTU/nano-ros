// RFC-0150 S7 (phase-601 W7): S7.R1, S7.R2, S7.R2b (#6155), S7.R3's
// placeholder, S7.R4 and S7.R5. The chain rules (S7.R6, S7.R7), the miss and
// drop rules (S7.R8, S7.R9) and the fixed point with S3 build on this.

//! Response-time analysis for one core: a verdict per callback.
//!
//! The scheduling model: levels are scheduled by fixed priority with
//! preemption between them; inside a level, one worker runs its callbacks to
//! completion in rank order. That is fixed-priority scheduling with
//! preemption thresholds (Wang and Saksena 1999). Every job of the level-i
//! busy period is examined, not only the first, because the first-job-only
//! analysis of non-preemptive work is optimistic (Davis, Burns, Bril and
//! Lukkien 2007).
//!
//! A callback's interference:
//!
//! - **blocking**: one callback that cannot be preempted by it and is less
//!   urgent (a less urgent member of its own level, or one the caller names
//!   as non-preemptive with it), already started;
//! - **before its job starts**: every job released so far of every callback
//!   of a more urgent level, and of its own level at an equal or more urgent
//!   rank (run to completion, first in, first out at equal rank);
//! - **once it runs**: only callbacks of more urgent levels;
//! - **backend tasks** of the RMW above its level, like any more urgent
//!   callback;
//! - **kernel overheads**, each charged where it occurs ([`Overheads`]).
//!
//! The kernel overheads are decomposed, not one number per release. On one
//! core under fixed priority with preemption between levels and run to
//! completion inside one:
//!
//! - every job counted (its own, each interferer's, the blocking one, a
//!   member of its pass, a backend task's, a server's period) is made ready
//!   by the kernel once, costs one scheduling decision, and is switched to at
//!   most once to start: release + scheduling decision + context switch;
//! - a preemption happens only when a job of a more urgent level (or a
//!   backend task above it) becomes ready while a less urgent one runs, and
//!   each such job causes at most one: a preemption by an even more urgent
//!   job is charged to that job. Its switch in is its own context switch
//!   above; on completion it costs one more scheduling decision, one more
//!   context switch back, and the cache-related preemption delay of the job
//!   it preempted. So each job of a more urgent level is charged a second
//!   decision, a second switch and the CRPD, and a job of the same level,
//!   which never preempts, is not;
//! - an interrupt costs its entry and exit beside its handler's C, and
//!   preempts without a context switch; a release it makes is charged to the
//!   job it releases;
//! - the tick handler is an interrupt at the tick period, above every level.
//!
//! The CRPD is a stated bound on any one preemption's reload: which cache
//! lines a preemption evicts is not analysed. The inter-processor interrupt
//! is recorded and not charged: it needs the releases that cross cores, so on
//! a core of a multi-core image it is a gap. So is what the other cores cost
//! this one through the hardware they share (`core-interference`): it is not
//! bounded, and every verdict of a multi-core image says so. Each term the timing profile
//! does not state is left out and named in the `kernel-overhead` gap, and a
//! verdict that charges a measured term names its run ([`Verdict::runs`]).
//!
//! A releasing callback's arrivals in a window of length `t` are at most
//! `⌈(t + J) / T⌉`. A callback behind the kernel's own server is the
//! periodic task (Q, P) to the others. A callback behind the executor's
//! cooperative server is (Q, P) plus one carried-in job of its full C,
//! because the server lets the one dispatch that crosses the budget finish
//! and repays it as debt.
//!
//! No bound is computed from an absent number: a missing C, release or
//! deadline makes the verdict [`Outcome::Unbounded`], naming every fact that
//! would give one. A construct the analysis has no rule for (an EDF level, a
//! wait with no bound, a stated value that is not valid) makes it
//! [`Outcome::Refused`]: stating more does not help. An unstated backend or kernel
//! overhead term is left out of the bound and reported on the verdict as a gap,
//! so a `Meets` with gaps is not shown: whoever reads the verdict for a
//! safety image treats it as unanalysed.
//!
//! A gap is typed by its dimension ([`Gap::dim`]), so a reader can hold a
//! safety image to a gap it would accept on a plain one. On a plain image a
//! `Meets` with a gap is not a guarantee.
//!
//! Locks: the executor's own lock is held for one callback at a time
//! (P-lock), except across the work a pass runs after its callbacks (its
//! tail: component ticks, parameter and lifecycle requests), whose hold
//! blocks every more urgent level as the executor states it holds the lock
//! there ([`PassTail`]). Locks inside the RMW library are stated on the
//! [`Core`] with the protocol that realizes each ([`RmwLock`]). Unstated,
//! they are a gap; a stated lock with no protocol has no bound on the
//! inversion it allows. P-group is still the caller's precondition.

use serde::Serialize;

pub use crate::evidence::Evidence;

/// A release: at most `⌈(t + jitter) / period⌉` releases in any window `t`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Arrival {
    pub period_us: u64,
    pub jitter_us: u64,
}

impl Arrival {
    /// η(t): the most releases in any window of length `t`.
    pub fn eta(&self, t: u64) -> u64 {
        (t + self.jitter_us).div_ceil(self.period_us)
    }

    /// The releases at or before `t` of a busy period that starts with one:
    /// `⌊(t + J) / T⌋ + 1`, the closed window `[0, t]`.
    #[must_use]
    pub fn released_by(&self, t: u64) -> u64 {
        (t + self.jitter_us) / self.period_us + 1
    }
}

/// What serves a callback.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Service {
    /// It runs on each release.
    Direct,
    /// The kernel's own server, budget `q` per period `p` (realized Native).
    KernelServer { q: u64, p: u64 },
    /// The executor's cooperative server, budget `q` per period `p`
    /// (realized Backfill): an overrun becomes debt repaid from later
    /// periods.
    ExecutorServer { q: u64, p: u64 },
}

/// How a level dispatches its ready callbacks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LevelOrder {
    /// By rank, first in first out at equal rank.
    FixedPriority,
    /// By absolute deadline.
    Edf,
}

/// Whether a callback waits in the middle of its run (a synchronous service
/// or action call, a blocking read, socket I/O).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Suspension {
    /// It never waits mid-run.
    None,
    /// It waits at most this long in all, per job.
    Bounded { s_us: u64 },
    /// It can wait without a bound.
    Unbounded,
}

impl Suspension {
    /// Its spelling in a TOML file a project writes: `"none"`,
    /// `"unbounded"` or `{ s_us = N }`.
    #[must_use]
    pub fn to_toml(self) -> toml::Value {
        match self {
            Self::None => "none".into(),
            Self::Unbounded => "unbounded".into(),
            Self::Bounded { s_us } => {
                let mut b = toml::Table::new();
                b.insert(
                    "s_us".into(),
                    toml::Value::Integer(i64::try_from(s_us).unwrap_or(i64::MAX)),
                );
                b.into()
            }
        }
    }

    /// Read [`Self::to_toml`]'s spelling; `at` names the key in an error.
    ///
    /// # Errors
    ///
    /// Anything other than the three spellings, named at `at`.
    pub fn from_toml(v: &toml::Value, at: &str) -> Result<Self, String> {
        match (v.as_str(), v.as_table()) {
            (Some("none"), _) => Ok(Self::None),
            (Some("unbounded"), _) => Ok(Self::Unbounded),
            (None, Some(b)) if b.len() == 1 => Ok(Self::Bounded {
                s_us: b
                    .get("s_us")
                    .and_then(toml::Value::as_integer)
                    .and_then(|n| u64::try_from(n).ok())
                    .ok_or_else(|| format!("`{at}.s_us` is not a non-negative integer"))?,
            }),
            _ => Err(format!(
                "`{at}` is not `none`, `unbounded` or {{ s_us = N }}"
            )),
        }
    }

    /// The suspension of a callback that runs several pieces of code one
    /// after another, from each piece's: unbounded when any can wait without
    /// a bound, unstated when any states nothing, otherwise their waits
    /// added. `None` for no pieces.
    #[must_use]
    pub fn sum(parts: impl IntoIterator<Item = Option<Self>>) -> Option<Self> {
        let mut any = false;
        let mut unstated = false;
        let mut total = 0u64;
        for p in parts {
            any = true;
            match p {
                Some(Self::Unbounded) => return Some(Self::Unbounded),
                None => unstated = true,
                Some(Self::None) => {}
                Some(Self::Bounded { s_us }) => total = total.saturating_add(s_us),
            }
        }
        match (any, unstated, total) {
            (false, _, _) | (_, true, _) => None,
            (true, false, 0) => Some(Self::None),
            (true, false, s_us) => Some(Self::Bounded { s_us }),
        }
    }
}

/// Serde for a stated [`Suspension`] in a file a project writes, spelled as
/// [`Suspension::to_toml`] spells it; absent is unstated.
pub mod stated_suspension {
    use super::Suspension;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    /// # Errors
    ///
    /// The serializer's.
    #[allow(clippy::ref_option)]
    pub fn serialize<S: Serializer>(v: &Option<Suspension>, s: S) -> Result<S::Ok, S::Error> {
        v.map(Suspension::to_toml).serialize(s)
    }

    /// # Errors
    ///
    /// Anything other than the three spellings.
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Suspension>, D::Error> {
        let v = Option::<toml::Value>::deserialize(d)?;
        v.map(|v| Suspension::from_toml(&v, "suspension"))
            .transpose()
            .map_err(serde::de::Error::custom)
    }
}

/// The queue a callback reads its samples from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Queue {
    /// It reads no sample queue (a timer, a one-shot path).
    NotAQueue,
    /// A KEEP_LAST queue of this depth: a sample that arrives when it is
    /// full overwrites the oldest unread one.
    KeepLast { depth: u32 },
    /// A subscription whose depth nobody states (a gap).
    Unstated,
    /// A KEEP_LAST queue of this depth that `streams` publishers' arrivals
    /// fill together, held by one task per stream: no one stream's backlog
    /// bounds it (a gap).
    Shared { depth: u32, streams: u32 },
}

/// A miss pattern a contract tolerates on κ's deadline (S7.R8-wh): at most
/// `m` misses in any `K` consecutive jobs (the contract's `tolerate: "m / K"`,
/// Bernat, Burns and Llamosí 2001), and at most `consecutive` misses in a row.
/// Either may be absent; with both absent the deadline is hard.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct MissTolerance {
    /// `(m, K)`.
    pub in_window: Option<(u32, u32)>,
    pub consecutive: Option<u32>,
}

/// One callback on the core, every parameter resolved. `None` is a fact
/// nobody stated.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Task {
    pub name: String,
    /// Its level, 0 the most urgent.
    pub level: usize,
    /// Its rank inside the level, 0 the most urgent; equal ranks are FIFO.
    pub rank: usize,
    /// C, the worst-case execution time.
    pub c_us: Option<u64>,
    /// Whether it waits mid-run; `None` when nobody states it (a gap).
    pub suspension: Option<Suspension>,
    /// The queue it reads from, held to S3.R7.
    pub queue: Queue,
    pub evidence: Evidence,
    /// Its release; `None` when no release is stated (the gap is `unbounded`).
    pub arrival: Option<Arrival>,
    /// D, relative to the release.
    pub d_us: Option<u64>,
    /// The misses its requirement tolerates; `None`: D is hard.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub miss: Option<MissTolerance>,
    pub service: Service,
    /// The missing fact that leaves its release, and so its own response,
    /// unbounded, when one does. Its load on the others is still charged.
    pub unbounded: Option<Gap>,
    /// A construct the analysis has no rule for in this callback's own
    /// terms, so its verdict is refused whatever else is stated. Its load on
    /// the others is still charged as [`Task::unbounded`] says.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refused: Option<TaskRefusal>,
    /// Less urgent callbacks of OTHER levels it cannot preempt (S2's NP
    /// relation, from exclusive groups). Members of its own level are always
    /// non-preemptive with it.
    pub np_with: Vec<String>,
    // GitHub #7428.
    /// A release of it can never join the pass that is running, so every job
    /// can wait for the rest of that pass (`OwnLevel::waiting_jobs`): a timer or a guard
    /// condition (the executor looks at them once, at the front of a pass),
    /// a slot of an RMW that cannot attribute an arrival (XRCE, uORB),
    /// logical-execution-time semantics, a slot gated by a budget, the
    /// session drain. A callback that can join waits only where its slot has
    /// already run in the pass, which the analysis decides from its own
    /// numbers (`OwnLevel::reruns`), so `false` is not "never waits".
    pub extra_pass: bool,
    // GitHub #7449.
    /// One dispatch runs it once for every message that waits (a
    /// subscription), so a burst of its messages is one uninterrupted run
    /// inside its level.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub bursts: bool,
    /// Its release is a kernel timer, so the kernel rounds it to its tick:
    /// up to one tick of release jitter beyond `arrival.jitter_us`
    /// ([`Overheads::tick`]).
    pub tick_released: bool,
    /// Why C is unstated when what is missing is not the callback's own
    /// bound (the reaction hook it calls after it runs); `None` otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub c_unstated: Option<Gap>,
}

/// Work of the RMW backend on this core, at a level's priority.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BackendTask {
    pub name: String,
    /// The level it runs at or above, 0 the most urgent: it interferes with
    /// every callback of a level numbered at or after it.
    pub level: usize,
    pub c_us: u64,
    pub evidence: Evidence,
    // GitHub #6761.
    /// The measuring run a `measured` board cost of it holds under.
    pub run: Option<String>,
    /// The task and part, as a verdict names them when this is its weakest
    /// evidence.
    pub source: Weakest,
    pub arrival: Arrival,
    // 241's ruling of 2026-12-26 (format 5).
    /// Released on a timer of its own (a keep-alive, a lease check): its
    /// releases are a fact of the image's configuration. Work released per
    /// received message is not, whatever period it states.
    pub periodic: bool,
}

// 241's ruling of 2026-12-26 (format 5's `releases`).
/// What a task's release premise rests on, for the proved check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReleaseBasis {
    /// A fact of this image's own configuration or hardware: a timer, the
    /// tick, a backend's own periodic work.
    Proved,
    /// A rate set outside the image (a publisher's, an interrupt's) that a
    /// run-time check watches: `unproved`, and taken as proved only in the
    /// result labelled "assuming the monitored publisher and interrupt
    /// rates". Nothing earns it yet: the executor's rate rows watch a
    /// publisher's floor, and no in-image check watches the ceiling a
    /// release bound needs (the arrival-ceiling check is its own work item).
    Monitored,
    /// A rate nothing in the image bounds or watches: an interrupt from
    /// outside, a service request, link traffic. `unproved` in both results.
    Unproved,
}

impl ReleaseBasis {
    /// A callback's: proved when a timer releases it. A subscription's rate
    /// is another node's, and no in-image check watches its ceiling, so it is
    /// unproved like any other.
    pub(crate) fn of(t: &Task) -> Self {
        if t.tick_released {
            Self::Proved
        } else {
            Self::Unproved
        }
    }

    /// The weakest of several (a load released by any of them).
    pub(crate) fn weakest(it: impl IntoIterator<Item = Self>) -> Option<Self> {
        it.into_iter().max_by_key(|b| match b {
            Self::Proved => 0,
            Self::Monitored => 1,
            Self::Unproved => 2,
        })
    }
}

/// An interrupt source on the core (Ethernet or CAN receive, DMA
/// completion, the timer tick): top-priority sporadic work, above every
/// level.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct IrqSource {
    pub name: String,
    /// Its handler's worst-case execution time.
    pub c_us: u64,
    pub evidence: Evidence,
    /// Its minimum inter-arrival, with jitter; `None` when nobody states its
    /// rate (a receive interrupt whose rate follows the wire): no bound.
    pub arrival: Option<Arrival>,
}

/// Where a kernel fact comes from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TermEvidence {
    /// Written by hand, from the kernel's configuration.
    Stated,
    /// Measured on the board by the named run.
    Measured { run: String },
}

/// One kernel fact: a cost or a period in µs, and where it comes from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct Term {
    pub us: u64,
    pub evidence: TermEvidence,
}

/// The kernel's facts on one core, each term `None` when the board's timing
/// profile does not state it. How each is charged: the module documentation.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Overheads {
    /// The tick period. A timer release is rounded to the tick, so each
    /// [`Task::tick_released`] task gains up to one tick of release jitter.
    pub tick: Option<Term>,
    /// A release: from the timer or event to the job being ready.
    pub release: Option<Term>,
    /// One scheduling decision.
    pub scheduling: Option<Term>,
    /// One context switch.
    pub context_switch: Option<Term>,
    /// The tick handler, run once per tick.
    pub tick_handler: Option<Term>,
    /// An interrupt's entry and exit, beside its handler.
    pub interrupt: Option<Term>,
    /// An inter-processor interrupt: recorded, not charged.
    pub ipi: Option<Term>,
    /// The cache-related preemption delay: a bound on one preemption's
    /// reload (zero on a core without caches).
    pub crpd: Option<Term>,
    // RFC-0150 S8.R5r's C_check.
    /// The executor's contract-monitor check at the start of a pass. Read by
    /// the realized FTTI check, and charged in the boot level's pass-tail hold
    /// beside [`Self::pass_chores`], which does not include it; no task's own
    /// response pays it.
    pub monitor_check: Option<Term>,
    /// The executor's chores under its lock at the end of a pass (timer
    /// overrun, jitter, stack and liveness checks, queued reports), once per
    /// hold. It excludes the contract-monitor check ([`Self::monitor_check`]),
    /// which the hold charges on its own. Charged only in the pass-tail
    /// blocking; unstated there, a missing fact.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pass_chores: Option<Term>,
    // GitHub #7802.
    /// How [`Self::pass_chores`] grows with the executor it runs on: it is
    /// then that executor's base, and each pass also costs this line over
    /// the executor's entries and capacity (charged per pass by the analysis). A profile
    /// always states one; `None` is a flat cost, for a core built without a
    /// profile.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pass_chores_shape: Option<ChoresShape>,
    /// One idle poll of a service server under the executor's lock at the end
    /// of a pass, charged once per server the level polls in each hold.
    /// Unstated where the hold is charged, a missing fact.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub idle_poll: Option<Term>,
    /// The board's interrupt sources, from the same profile; `None` when it
    /// states none (a gap). An empty list states that the board has none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interrupts: Option<Vec<IrqSource>>,
}

impl Overheads {
    /// The charged terms, each with the profile key that states it.
    fn charged(&self) -> [(&'static str, &Option<Term>); 7] {
        [
            ("tick_us", &self.tick),
            ("release_us", &self.release),
            ("scheduling_us", &self.scheduling),
            ("context_switch_us", &self.context_switch),
            ("tick_handler_us", &self.tick_handler),
            ("interrupt_us", &self.interrupt),
            ("crpd_us", &self.crpd),
        ]
    }

    /// Every cost term stated at zero: a kernel that costs nothing.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn zero() -> Self {
        let z = || {
            Some(Term {
                us: 0,
                evidence: TermEvidence::Stated,
            })
        };
        Self {
            tick: None,
            release: z(),
            scheduling: z(),
            context_switch: z(),
            tick_handler: z(),
            interrupt: z(),
            ipi: z(),
            crpd: z(),
            monitor_check: z(),
            pass_chores: z(),
            pass_chores_shape: None,
            idle_poll: z(),
            interrupts: None,
        }
    }

    /// What every job counted costs: release, decision, switch in.
    fn per_job(&self) -> u64 {
        us(&self.release) + us(&self.scheduling) + us(&self.context_switch)
    }

    /// What a job of a more urgent level adds for the preemption it causes:
    /// one more decision, the switch back and the preempted job's CRPD.
    fn per_preemption(&self) -> u64 {
        us(&self.scheduling) + us(&self.context_switch) + us(&self.crpd)
    }

    /// What one lock hand-off adds to a blocking critical section: the
    /// holder's resume and the blocked job's resume, each a preemption's
    /// cost ([`Self::per_preemption`]).
    fn per_handoff(&self) -> u64 {
        // GitHub #6883. A job blocks on a lock its less urgent holder took
        // before being preempted by it. Inside the blocked job's response:
        // - the holder resumes: a scheduling decision, a switch to it, and
        //   the CRPD of the reload its preemption caused;
        // - the holder releases the lock: a scheduling decision and a switch
        //   back to the blocked job, which ran up to the lock and now reloads
        //   what the holder's section evicted, so its CRPD too.
        // Each is one preemption's charge. Nothing else charges them: the
        // blocked job's own release, decision and switch in are `per_job`,
        // and a preemption by a more urgent job is charged to that job.
        2 * self.per_preemption()
    }

    /// One tick's cost: its handler with the interrupt's entry and exit.
    /// Zero when the handler is stated zero: a kernel with no periodic tick
    /// interrupt (GitHub #6894).
    fn tick_cost(&self) -> u64 {
        match us(&self.tick_handler) {
            0 => 0,
            h => h + us(&self.interrupt),
        }
    }

    /// The tick handler as an interrupt at the tick period; `None` when no
    /// tick is stated, or nothing of its cost is.
    fn tick_load(&self) -> Option<(u64, Arrival)> {
        let period = self.tick.as_ref()?.us;
        let c = self.tick_cost();
        (period > 0 && c > 0).then_some((
            c,
            Arrival {
                period_us: period,
                jitter_us: 0,
            },
        ))
    }

    /// The profile keys of the cost terms not stated (the tick has a gap of
    /// its own, and only where a timer runs).
    fn unstated_costs(&self) -> Vec<&'static str> {
        self.charged()
            .into_iter()
            .skip(1)
            .filter(|(_, t)| t.is_none())
            .map(|(k, _)| k)
            .collect()
    }

    /// The measuring runs of the charged terms, each once.
    fn runs(&self) -> Vec<String> {
        let mut runs: Vec<String> = self
            .charged()
            .into_iter()
            .filter_map(|(_, t)| match t {
                Some(Term {
                    evidence: TermEvidence::Measured { run },
                    ..
                }) => Some(run.clone()),
                _ => None,
            })
            .collect();
        runs.sort();
        runs.dedup();
        runs
    }
}

/// A term's cost; an absent one is left out (and reported as a gap).
fn us(t: &Option<Term>) -> u64 {
    t.as_ref().map_or(0, |t| t.us)
}

// GitHub #7802.
/// How an executor's per-pass chores grow with its shape, as the timing
/// profile measured them: each coefficient bounds every sample from above.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ChoresShape {
    /// Per registered entry (a callback slot in use), ns.
    pub per_entry_ns: u64,
    /// Per slot of capacity (`executor.max_cbs`), used or not, ns.
    pub per_slot_ns: u64,
    /// The largest entry count the measurement ran.
    pub measured_entries: u64,
    /// The largest capacity the measurement ran.
    pub measured_capacity: u64,
}

// GitHub #7802.
/// The executor's chores in one pass of `core`'s executor, µs:
/// [`Overheads::pass_chores`] plus its [`ChoresShape`] line over the
/// executor's entries and capacity, rounded up. `Err` with the gap when the
/// executor is larger than the shape the profile was measured at (a line
/// is never extrapolated) and `Ok(None)` when no chores are stated.
pub(crate) fn pass_chores_us(core: &Core) -> Result<Option<u64>, Gap> {
    let Some(base) = &core.overheads.pass_chores else {
        return Ok(None);
    };
    let Some(shape) = core.overheads.pass_chores_shape else {
        return Ok(Some(base.us));
    };
    let entries = executor_entries(core);
    let capacity = core
        .executor_capacity
        .unwrap_or(DERIVED_CAPACITY_FLOOR)
        .max(entries);
    if entries > shape.measured_entries || capacity > shape.measured_capacity {
        return Err(gap(
            "pass-chores-shape",
            &format!(
                "the executor has {entries} entries (capacity {capacity}), and the timing \
                 profile's `pass_chores` was measured up to {} entries (capacity {}); re-run the \
                 timing suite with a larger executor, or state a profile measured at this shape",
                shape.measured_entries, shape.measured_capacity
            ),
        ));
    }
    let ns = u128::from(shape.per_entry_ns) * u128::from(entries)
        + u128::from(shape.per_slot_ns) * u128::from(capacity);
    let line = u64::try_from(ns.div_ceil(1_000)).unwrap_or(u64::MAX);
    Ok(Some(base.us.saturating_add(line)))
}

// GitHub #7802.
/// The capacity an image that derives `executor.max_cbs` is built with when
/// its inventory states fewer slots: nros-node's build default.
const DERIVED_CAPACITY_FLOOR: u64 = 4;

// GitHub #7802.
/// The entries `core`'s executor registers: its callbacks, without the
/// analysis's own tasks (the session drain and reconnect, the monitor
/// check), which are not slots.
fn executor_entries(core: &Core) -> u64 {
    core.tasks
        .iter()
        .filter(|t| {
            // `check_response` names the monitor check's task this way.
            t.name != DRAIN && t.name != RECONNECT && !is_monitor_check(t)
        })
        .count() as u64
}

/// One core's work, resolved.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Core {
    pub tasks: Vec<Task>,
    /// The order of each level, by index; a level not listed is
    /// fixed-priority.
    pub level_order: Vec<LevelOrder>,
    /// The backend's tasks; `None` when the RMW has no profile yet (a gap).
    pub backend: Option<Vec<BackendTask>>,
    /// Why `backend` is `None` although the RMW states its tasks: the part
    /// the bound cannot charge ([`apply_backend`]). `None` when it states
    /// none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backend_unstated: Option<String>,
    /// The kernel's facts, each term charged where it occurs; an unstated
    /// term is a gap.
    pub overheads: Overheads,
    /// The core is one of several in the image, so a release can come from
    /// another core through an inter-processor interrupt, which is not
    /// charged: a gap. So is the delay the other cores add through shared
    /// hardware.
    pub spans_cores: bool,
    /// Whether an arrival can wait one more pass of its level, per level:
    /// the levels whose executor's settings (logical execution time, a
    /// narrow trigger) are not stated, each with why, and stated for every
    /// other level. The levels of a core share its one executor, so
    /// `apply_executor_facts` gives them all one answer; the map stays per
    /// level for a gap's text. `None` when nobody states them. An
    /// unstated level is a gap, because a `false` `extra_pass` that should be
    /// `true` turns a miss into a meet.
    pub pass_facts: Option<std::collections::BTreeMap<usize, String>>,
    // GitHub #7443.
    /// Why no callback of the core has a bound, whatever else is stated: what
    /// its one executor was seen to do that no term charges (a trigger that
    /// holds ready callbacks back, a wake source of the application's own).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pass_unbounded: Vec<String>,
    /// Whether the RMW's slots make an arrival wait a pass is not stated
    /// (the caller does not know the image's RMW): a gap.
    pub slot_rmw_unstated: bool,
    /// The locks inside the RMW library; `None` when nobody states them (a
    /// gap: blocking through them is not in the bound).
    pub rmw_locks: Option<Vec<RmwLock>>,
    /// The interrupt sources on this core; `None` when the board states none
    /// (a gap: interrupt interference is not in the bound).
    pub interrupts: Option<Vec<IrqSource>>,
    /// How the core's executor holds its lock across a pass's tail; `None`
    /// when it states nothing (a missing fact wherever a tail can block).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pass_tail: Option<PassTail>,
    // GitHub #6820.
    /// A node on the core runs an image built for measurement
    /// (`executor.measure_whole_tail`), whose pass tail is not the one the
    /// executor states: a tail that can block is refused, never bounded.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub pass_tail_measured: bool,
    // GitHub #7802.
    /// The executor's capacity (`executor.max_cbs`) when the image states
    /// one; `None` when it derives it from what it registers, so the
    /// capacity is the entry count, and at least nros-node's build default
    /// (the shape the chores are charged at).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub executor_capacity: Option<u64>,
    /// The pieces each level's pass runs after its callbacks under the
    /// executor's lock ([`tail_pieces`]); a piece nobody observed absent is
    /// listed.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tail_pieces: Vec<LevelPiece>,
    /// The level whose pass serves the parameter and lifecycle requests;
    /// `None` when not known, which counts those pieces on every level.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub boot_level: Option<usize>,
    // GitHub #6832.
    /// The sources of wakes that release no member, as the core's executor
    /// states them ([`PassWake`]); `None` when it states none, which charges
    /// nothing for them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pass_wake: Option<PassWake>,
    /// The session drain's link, recorded by [`charge_drain`] for the link
    /// wake sources; `None` when no drain is charged on the core.
    #[serde(skip)]
    pub drain_link: Option<DrainLink>,
    /// The contract monitors' reaction hook: its cost, and the calls each
    /// place the executor calls it from can make ([`reaction_hook`]).
    #[serde(skip_serializing_if = "ReactionHook::is_quiet")]
    pub reaction_hook: ReactionHook,
}

/// The protocol that realizes a lock, which decides its blocking term.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LockProtocol {
    /// Priority inheritance: blocked at most once per lock, by its longest
    /// less urgent critical section and the hand-off's kernel cost.
    Inheritance,
    /// A ceiling protocol (immediate or original ceiling, or the stack
    /// resource policy for run-to-completion work): blocked at most once in
    /// all, by the longest less urgent critical section of a lock whose
    /// ceiling reaches its level, and one hand-off's kernel cost. Under the
    /// original ceiling a job can preempt a holder inside its section and
    /// then block on the lock, so the holder resumes inside its response;
    /// under an immediate ceiling it cannot, and the same charge covers the
    /// extra scheduling decision at the release of the lock.
    Ceiling,
    // RFC-0151 D13 (#6327): the two protocols a resource of the dispatch
    // level also names. `None` (no protocol) stays `Option::None`.
    /// Every holder runs at one level of one core, so the level's own
    /// run-to-completion blocking already covers the lock and it adds
    /// nothing. Premise: no holder is at another level. A holder at a less
    /// urgent level makes the claim false, and the analysis refuses it
    /// rather than counting the lock as free.
    SameLevel,
    /// The multiprocessor resource sharing protocol: holders on several
    /// cores; on each core a holder runs its critical section at the lock's
    /// ceiling, so a callback is blocked locally as under [`Self::Ceiling`];
    /// a holder waiting for a remote one spins. Premise: the spin is bounded
    /// by the contending cores times the section. The local charge is the
    /// holder's own critical section WITHOUT that spin, so it is not a
    /// complete bound: a callback the spin can delay is refused until a rule
    /// charges it, never given a bound that leaves it out.
    #[serde(rename = "mrsp")]
    MrsP,
}

/// One holder of an RMW lock: a callback or a backend task, by name, and its
/// longest critical section on that lock.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LockUse {
    pub holder: String,
    pub cs_us: u64,
}

/// A lock inside the RMW library (a session mutex, a DDS internal lock),
/// taken by callbacks and backend tasks that may run at different levels.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RmwLock {
    pub name: String,
    /// `None`: nobody stated how it is realized (a plain mutex, say), so the
    /// inversion it allows has no bound.
    pub protocol: Option<LockProtocol>,
    /// A holder's critical section contains a socket write, so how long it
    /// lasts is decided by the network, and no hold time bounds it: neither
    /// a holder's own execution time nor the blocking it causes (the typed
    /// gap `rmw-lock-io`).
    pub io: bool,
    /// Whether a holder takes another RMW lock while it holds this one.
    /// `Some(false)` is the premise that lets the analysis charge the lock's
    /// own sections alone: with nesting, a job waits on this lock for a
    /// holder that waits on another, so blocking is transitive. `None`:
    /// nobody stated it (a gap).
    pub nests: Option<bool>,
    /// How the critical sections were obtained.
    pub evidence: Evidence,
    pub users: Vec<LockUse>,
}

// GitHub #6456 (RFC-0151 D18, fact 3) -- the locks as a backend STATES them,
// before they meet a core: a holder is a class of callbacks or a backend
// task by name, expanded against the core's tasks in `core_from_levels`.
/// A class of callbacks that hold an RMW lock.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CallbackClass {
    /// Every callback on the core. It over-approximates: a callback that
    /// only takes a sample is counted as a holder too, until the callback
    /// records say which paths publish, reply or request.
    Callbacks,
}

/// Who holds an RMW lock, as stated.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Holder {
    /// Every callback of the class on the core.
    Callbacks { class: CallbackClass },
    /// A backend task, by name ([`BackendTask::name`]).
    Task { name: String },
}

/// One stated holder of an RMW lock and its longest critical section.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HolderUse {
    pub holder: Holder,
    pub cs_us: u64,
}

/// A lock inside the RMW library as its backend states it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RmwLockFact {
    pub name: String,
    pub protocol: Option<LockProtocol>,
    /// See [`RmwLock::io`].
    pub io: bool,
    /// See [`RmwLock::nests`].
    pub nests: Option<bool>,
    pub evidence: Evidence,
    pub users: Vec<HolderUse>,
}

impl RmwLockFact {
    /// The rows of `[[rmw.facts.locks]]` in a backend's `nros-rmw.toml`, or of
    /// `rmw_locks` in an image-facts file: one spelling, read here only. A
    /// row is a table:
    ///
    /// ```toml
    /// name = "zp.tx"
    /// protocol = "inheritance"   # "ceiling", "same_level", "mrsp"; absent: none stated
    /// io = true                  # a holder writes to a socket under it
    /// nests = false              # no holder takes another RMW lock under it;
    ///                            # absent: not stated
    /// evidence = "declared"      # how `cs_us` was obtained
    /// users = [
    ///     { holder = { kind = "callbacks", class = "callbacks" }, cs_us = 0 },
    ///     { holder = { kind = "task", name = "zpico_exec" }, cs_us = 0 },
    /// ]
    /// ```
    ///
    /// An unknown key is refused: a lock fact a reader drops would leave
    /// blocking out of the bound unseen.
    pub fn parse_rows(v: &toml::Value, at: &str) -> Result<Vec<RmwLockFact>, String> {
        let rows = v
            .as_array()
            .ok_or_else(|| format!("`{at}` is not an array of lock rows"))?;
        rows.iter()
            .enumerate()
            .map(|(i, row)| Self::parse_row(row, &format!("{at}[{i}]")))
            .collect()
    }

    fn parse_row(v: &toml::Value, at: &str) -> Result<RmwLockFact, String> {
        let t = v
            .as_table()
            .ok_or_else(|| format!("`{at}` is not a table"))?;
        for k in t.keys() {
            if !["name", "protocol", "io", "nests", "evidence", "users"].contains(&k.as_str()) {
                return Err(format!("`{at}.{k}` is not a lock fact"));
            }
        }
        let str_of = |k: &str| -> Result<&str, String> {
            t.get(k)
                .and_then(toml::Value::as_str)
                .ok_or_else(|| format!("`{at}.{k}` is not a string"))
        };
        let name = str_of("name")?.to_string();
        let protocol = match t.get("protocol") {
            None => None,
            Some(_) => Some(match str_of("protocol")? {
                "inheritance" => LockProtocol::Inheritance,
                "ceiling" => LockProtocol::Ceiling,
                "same_level" => LockProtocol::SameLevel,
                "mrsp" => LockProtocol::MrsP,
                other => {
                    return Err(format!(
                        "`{at}.protocol` is `{other}`, expected `inheritance`, `ceiling`, \
                         `same_level` or `mrsp`"
                    ));
                }
            }),
        };
        let io = match t.get("io") {
            None => false,
            Some(v) => v
                .as_bool()
                .ok_or_else(|| format!("`{at}.io` is not a boolean"))?,
        };
        let nests = match t.get("nests") {
            None => None,
            Some(v) => Some(
                v.as_bool()
                    .ok_or_else(|| format!("`{at}.nests` is not a boolean"))?,
            ),
        };
        let e = str_of("evidence")?;
        let evidence = Evidence::ALL
            .into_iter()
            .find(|l| l.name() == e)
            .ok_or_else(|| format!("`{at}.evidence` is `{e}`, not an evidence level"))?;
        let users = t
            .get("users")
            .and_then(toml::Value::as_array)
            .ok_or_else(|| format!("`{at}.users` is not an array"))?
            .iter()
            .enumerate()
            .map(|(j, u)| {
                let at = format!("{at}.users[{j}]");
                let u = u
                    .as_table()
                    .ok_or_else(|| format!("`{at}` is not a table"))?;
                for k in u.keys() {
                    if k != "holder" && k != "cs_us" {
                        return Err(format!("`{at}.{k}` is not a holder fact"));
                    }
                }
                let cs_us = u
                    .get("cs_us")
                    .and_then(toml::Value::as_integer)
                    .and_then(|n| u64::try_from(n).ok())
                    .ok_or_else(|| format!("`{at}.cs_us` is not a non-negative integer"))?;
                let h = u
                    .get("holder")
                    .and_then(toml::Value::as_table)
                    .ok_or_else(|| format!("`{at}.holder` is not a table"))?;
                let field = |k: &str| h.get(k).and_then(toml::Value::as_str);
                let holder = match field("kind") {
                    Some("callbacks") => match field("class") {
                        Some("callbacks") => Holder::Callbacks {
                            class: CallbackClass::Callbacks,
                        },
                        other => {
                            return Err(format!(
                                "`{at}.holder.class` is {other:?}, expected `callbacks`"
                            ));
                        }
                    },
                    Some("task") => Holder::Task {
                        name: field("name")
                            .ok_or_else(|| format!("`{at}.holder.name` is not a string"))?
                            .to_string(),
                    },
                    other => {
                        return Err(format!(
                            "`{at}.holder.kind` is {other:?}, expected `callbacks` or `task`"
                        ));
                    }
                };
                Ok(HolderUse { holder, cs_us })
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok(RmwLockFact {
            name,
            protocol,
            io,
            nests,
            evidence,
            users,
        })
    }

    /// The rows as one TOML value, in the spelling [`Self::parse_rows`] reads.
    pub fn render_rows(rows: &[RmwLockFact]) -> toml::Value {
        let row = |f: &RmwLockFact| {
            let mut t = toml::Table::new();
            t.insert("name".into(), f.name.clone().into());
            if let Some(p) = f.protocol {
                let p = match p {
                    LockProtocol::Inheritance => "inheritance",
                    LockProtocol::Ceiling => "ceiling",
                    LockProtocol::SameLevel => "same_level",
                    LockProtocol::MrsP => "mrsp",
                };
                t.insert("protocol".into(), p.into());
            }
            t.insert("io".into(), f.io.into());
            if let Some(n) = f.nests {
                t.insert("nests".into(), n.into());
            }
            t.insert("evidence".into(), f.evidence.name().into());
            let users = f
                .users
                .iter()
                .map(|u| {
                    let mut h = toml::Table::new();
                    match &u.holder {
                        Holder::Callbacks {
                            class: CallbackClass::Callbacks,
                        } => {
                            h.insert("kind".into(), "callbacks".into());
                            h.insert("class".into(), "callbacks".into());
                        }
                        Holder::Task { name } => {
                            h.insert("kind".into(), "task".into());
                            h.insert("name".into(), name.clone().into());
                        }
                    }
                    let mut ut = toml::Table::new();
                    ut.insert("holder".into(), h.into());
                    // A critical section past i64::MAX µs is not a fact anyone states.
                    ut.insert(
                        "cs_us".into(),
                        i64::try_from(u.cs_us).unwrap_or(i64::MAX).into(),
                    );
                    toml::Value::Table(ut)
                })
                .collect::<Vec<_>>();
            t.insert("users".into(), users.into());
            toml::Value::Table(t)
        };
        toml::Value::Array(rows.iter().map(row).collect())
    }
}

/// The stated locks against one core: a class names every task on it, a
/// backend task its own row. While the core states no backend tasks, a task
/// holder is left out: its level is unknown and the backend's work is
/// already a gap of its own (`rmw-backend`). Once it states them, a task
/// holder is kept by name, so one no task carries refuses the verdict.
pub fn expand_rmw_locks(core: &Core, facts: &[RmwLockFact]) -> Vec<RmwLock> {
    facts
        .iter()
        .map(|f| RmwLock {
            name: f.name.clone(),
            protocol: f.protocol,
            io: f.io,
            nests: f.nests,
            evidence: f.evidence,
            users: f
                .users
                .iter()
                .flat_map(|u| -> Vec<LockUse> {
                    match &u.holder {
                        Holder::Callbacks {
                            class: CallbackClass::Callbacks,
                        } => core
                            .tasks
                            .iter()
                            .map(|t| LockUse {
                                holder: t.name.clone(),
                                cs_us: section_within_c(u.cs_us, t),
                            })
                            .collect(),
                        // Unstated backend: the holder's level is unknown,
                        // and the backend's work is its own gap. Stated: the
                        // holder is kept by name even when no task carries
                        // it, so a misnamed one refuses as "not on this
                        // core" instead of losing its blocking.
                        Holder::Task { name } => match &core.backend {
                            None => Vec::new(),
                            Some(_) => vec![LockUse {
                                holder: name.clone(),
                                cs_us: u.cs_us,
                            }],
                        },
                    }
                })
                .collect(),
        })
        .collect()
}

/// A loss the analysis found, keyed by its dimension like a gap: unlike a
/// gap it is not a missing fact but a shown consequence (a queue that
/// overwrites unread samples).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Finding {
    pub dim: &'static str,
    pub reason: String,
}

/// A fact the bound left out because nobody stated it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Gap {
    /// Which fact: one name per kind of gap, so each can be held to its own
    /// level (warn on a plain image, deny on a safety one).
    pub dim: &'static str,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Outcome {
    /// R ≤ D (S7.R4).
    Meets { r_us: u64 },
    /// R > D, or no bound because the work at or above it never lets up
    /// (`r_us = None`).
    Misses { r_us: Option<u64>, why: String },
    /// R > D, and the misses stay within what κ's requirement tolerates
    /// (S7.R8-wh): `misses_in_k` is the bound (m̂, K) on misses in any K
    /// consecutive jobs, `consecutive` the bound on misses in a row, each
    /// where the requirement states one. A met requirement, never a hard
    /// guarantee: some jobs miss.
    MeetsWeaklyHard {
        r_us: u64,
        misses_in_k: Option<(u32, u32)>,
        consecutive: Option<u32>,
    },
    /// No bound until the facts in `missing` are stated (S7.R5): stating
    /// them, and changing nothing already stated, lets the analysis give one.
    Unbounded { missing: Vec<Gap> },
    /// No bound, because the analysis has no rule for what is stated: stating
    /// more does not give one. `construct` is what it refuses, `rule` the rule
    /// or assumption that does not cover it.
    Refused {
        construct: String,
        rule: &'static str,
        /// The facts the analysis also found unstated, listed under the
        /// refusal: stating them does not lift it, but each is still needed
        /// once it is lifted. Each is among the verdict's gaps too.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        also_missing: Vec<Gap>,
    },
}

impl Outcome {
    /// Why there is no bound, naming each missing fact by its dimension and
    /// never by its reason, and a refusal by its rule and its construct: the
    /// form a fixed point carries from one round to the next. A reason can quote another callback's verdict, so carrying
    /// reasons would quote the round before's on every round, compounding
    /// across callbacks that load each other, and would never compare equal
    /// to it, so the fixed point would run out its rounds instead of
    /// settling. [`Outcome::no_bound`] is the full text, for a report.
    // GitHub #7174: the text multiplied about N-fold a round and reached 477 MB.
    #[must_use]
    pub fn no_bound_facts(&self) -> Option<String> {
        let dims = |gaps: &[Gap]| {
            let mut d: Vec<&str> = gaps.iter().map(|g| g.dim).collect();
            d.sort_unstable();
            d.dedup();
            d.join(", ")
        };
        match self {
            Outcome::Unbounded { missing } => Some(format!(
                "it has no bound until these are stated: {}",
                dims(missing)
            )),
            // A construct is built from names (a callback, a lock, an
            // operation), never from another verdict's reason, so it is the
            // same in every round and is carried (142's ruling on #7174).
            Outcome::Refused {
                construct,
                rule,
                also_missing,
            } if also_missing.is_empty() => Some(format!(
                "the analysis has no rule for it: {rule} ({construct})"
            )),
            Outcome::Refused {
                construct,
                rule,
                also_missing,
            } => Some(format!(
                "the analysis has no rule for it: {rule} ({construct}); also missing: {}",
                dims(also_missing)
            )),
            o => o.no_bound(),
        }
    }

    /// Why it gives no bound, rendered from its fields, for a reader that
    /// shows a sentence; `None` when it gives one.
    #[must_use]
    pub fn no_bound(&self) -> Option<String> {
        match self {
            Outcome::Unbounded { missing } => Some(format!(
                "it has no bound until these are stated: {}",
                missing
                    .iter()
                    .map(|g| g.reason.as_str())
                    .collect::<Vec<_>>()
                    .join("; ")
            )),
            Outcome::Refused {
                construct,
                rule,
                also_missing,
            } => {
                let mut why = format!("the analysis has no rule for {construct}: {rule}");
                if !also_missing.is_empty() {
                    why.push_str("; also missing: ");
                    why.push_str(
                        &also_missing
                            .iter()
                            .map(|g| g.reason.as_str())
                            .collect::<Vec<_>>()
                            .join("; "),
                    );
                }
                Some(why)
            }
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Verdict {
    pub callback: String,
    /// The rule that gave the bound.
    pub rule: &'static str,
    pub outcome: Outcome,
    /// The weakest evidence among the execution times the bound used.
    pub evidence: Evidence,
    /// Facts the bound left out because nobody stated them.
    pub gaps: Vec<Gap>,
    /// Losses the analysis shows (S3.R7's queue overwrite).
    pub findings: Vec<Finding>,
    /// The measuring runs of the kernel facts the bound charges: a measured
    /// overhead holds only under the conditions its run measured it in.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub runs: Vec<String>,
    // GitHub #6761.
    /// What the weakest evidence came from, when it is not the callback's
    /// own execution time: a backend task's part, an interferer, an
    /// interrupt handler, a lock. A reader names it in the weak-evidence
    /// premise, so the remedy points at the fact to strengthen.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub weakest: Option<Weakest>,
}

// GitHub #6761.
/// What a verdict's weakest evidence came from.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Weakest {
    /// One part of a backend task's work: a board can state its measured
    /// cost in place of the backend's.
    BackendTask { task: String, part: String },
    /// Another charged term, as a reader names it.
    Term { what: String },
    /// Nothing named it (a test row).
    #[default]
    Unnamed,
}

impl std::fmt::Display for Weakest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BackendTask { task, part } => {
                write!(f, "backend task `{task}` (its `{part}` work)")
            }
            Self::Term { what } => f.write_str(what),
            Self::Unnamed => f.write_str("an unnamed term"),
        }
    }
}

// GitHub #6689 -- the backend's own tasks: their facts, the interference
// they cause, and their verdicts.
// GitHub #6878.
/// Small cores for tests outside this crate (the schedule simulator):
/// the builders this module's own tests use, so a second copy cannot drift.
#[cfg(any(test, feature = "test-support"))]
pub mod test_support {
    use super::{Arrival, Core, Evidence, Overheads, Queue, Service, Suspension, Task};

    /// A periodic callback with no jitter, measured C, deadline `d`, served
    /// directly, with every other fact stated empty.
    #[must_use]
    pub fn task(name: &str, level: usize, rank: usize, c: u64, t: u64, d: u64) -> Task {
        Task {
            refused: None,
            name: name.into(),
            level,
            rank,
            c_us: Some(c),
            suspension: Some(Suspension::None),
            queue: Queue::NotAQueue,
            evidence: Evidence::Measured,
            arrival: Some(Arrival {
                period_us: t,
                jitter_us: 0,
            }),
            d_us: Some(d),
            miss: None,
            service: Service::Direct,
            unbounded: None,
            np_with: vec![],
            extra_pass: false,
            bursts: false,
            tick_released: false,
            c_unstated: None,
        }
    }

    /// A core of `tasks` with every other fact stated empty and a kernel
    /// that costs nothing ([`Overheads::zero`]).
    #[must_use]
    pub fn core(tasks: Vec<Task>) -> Core {
        Core {
            tasks,
            level_order: vec![],
            backend: Some(vec![]),
            backend_unstated: None,
            overheads: Overheads::zero(),
            spans_cores: false,
            pass_facts: Some(std::collections::BTreeMap::new()),
            pass_unbounded: Vec::new(),
            slot_rmw_unstated: false,
            rmw_locks: Some(vec![]),
            interrupts: Some(vec![]),
            pass_tail: None,
            pass_tail_measured: false,
            executor_capacity: None,
            tail_pieces: Vec::new(),
            boot_level: None,
            drain_link: None,
            pass_wake: None,
            reaction_hook: super::ReactionHook::default(),
        }
    }
}

mod backend;
mod executors;
mod proved;
mod reaction;
mod tail;
mod wake;
pub use backend::{
    BackendTaskFact, BackendWork, WorkRelease, apply_backend, backend_rows, backend_verdicts,
    message_streams,
};
pub use executors::{
    ExecutorFacts, ExecutorPass, apply_executor_facts, component_key, executors_by_node,
    port_handoff_applies, with_port_handoff,
};
pub use proved::{
    ASSUMING_MONITORED_RATE, AssumedCheck, PROVED_SUMMARY_HEADER, ProvedCause, ProvedCheck,
    ProvedRow, proved_summary,
};
use proved::{
    Claim, DirectTerms, NOT_CHECKED_EXECUTOR_SERVER, NOT_CHECKED_KERNEL_SERVER,
    NOT_CHECKED_NO_BOUND, NOT_CHECKED_WAITING, direct_claim, rmw_locks_unaccounted, suspends_of,
};
pub use reaction::{ReactionHook, reaction_hook};
#[cfg(test)]
pub(crate) use tail::stated;
pub use tail::{
    Handoff, LevelPiece, PassTail, PieceKind, PieceRequests, TailLock, TailPiece, apply_tail_costs,
    tail_pieces,
};
pub use wake::{DrainLink, PassWake, PerRow, WakeEffect, WakeLevel, WakeSource, resolve_rows};

/// What separates a callback's id from the index of one of its extra arrival
/// streams, in records a caller splits per stream (one per publisher of the
/// callback's topic). Never part of a name a reader sees: [`shown_callback`]
/// renders it.
pub const STREAM: &str = "\u{0}stream ";

/// A record's callback id as a reader names it, quoted: the callback alone, or
/// the callback and the index of its stream for a split record.
#[must_use]
pub fn shown_callback(id: &str) -> String {
    match id.split_once(STREAM) {
        Some((callback, k)) => format!("`{callback}` (stream {k})"),
        None => format!("`{id}`"),
    }
}

/// Most jobs of one busy period examined before the analysis calls it
/// unbounded.
const MAX_JOBS: u64 = 100_000;
/// The largest window the analysis iterates in, in µs (one hour).
const HORIZON_US: u64 = 3_600_000_000;

/// An interfering stream: `c` per release of `arrival`, plus `carry_in`
/// once (an executor server's carried-in job).
#[derive(Clone, Debug)]
struct Load {
    c: u64,
    arrival: Arrival,
    carry_in: u64,
}

impl Load {
    fn in_window(&self, t: u64) -> u64 {
        self.arrival.eta(t) * self.c + self.carry_in
    }
    fn released_by(&self, t: u64) -> u64 {
        self.arrival.released_by(t) * self.c + self.carry_in
    }
}

// GitHub #6923: the fixed-point steps taken, so a test bounds how much
// work an answer cost rather than how long it took.
#[cfg(test)]
thread_local! {
    static FIXED_POINT_STEPS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

fn fixed_point_step() {
    #[cfg(test)]
    FIXED_POINT_STEPS.with(|n| n.set(n.get() + 1));
}

// GitHub #6923.
/// Whether the window `W(t) = base + Σ η_i(t)·c_i + carry_i` of `loads` can
/// never reach `W(t) = t`, so a fixed-point iteration over it would only
/// climb to the horizon. Exact: `U = Σ c_i / T_i` in integers.
///
/// - `U > 1`: the demand outgrows any window.
/// - `U = 1`: `η_i(t) ≥ (t + J_i) / T_i`, so `W(t) ≥ t + base + Σ carry_i +
///   Σ J_i·c_i / T_i`. With any of those positive, `W(t) > t` for every
///   `t`; with none, it can close (at the hyperperiod at the latest), so it
///   is iterated.
///
/// `false` when the exact sum does not fit in `u128`: the iteration then
/// decides, as before, only slower.
fn never_closes(base: u64, loads: &[Load]) -> bool {
    fn gcd(mut a: u128, mut b: u128) -> u128 {
        while b != 0 {
            (a, b) = (b, a % b);
        }
        a
    }
    // U = num / den, kept reduced.
    let (mut num, mut den) = (0u128, 1u128);
    for l in loads.iter().filter(|l| l.c > 0) {
        let (c, t) = (u128::from(l.c), u128::from(l.arrival.period_us));
        let Some((n, d)) = num
            .checked_mul(t)
            .and_then(|a| a.checked_add(c.checked_mul(den)?))
            .zip(den.checked_mul(t))
        else {
            return false;
        };
        let g = gcd(n, d);
        (num, den) = (n / g, d / g);
    }
    match num.cmp(&den) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Equal => {
            base > 0
                || loads
                    .iter()
                    .any(|l| l.carry_in > 0 || (l.c > 0 && l.arrival.jitter_us > 0))
        }
        std::cmp::Ordering::Less => false,
    }
}

/// Why one callback's own verdict is refused before its response is
/// analysed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskRefusal {
    /// A service client's response whose issuers are bounded: its arrivals
    /// are their releases after the request, the server's response and the
    /// reply, which nothing derives yet.
    ClientResponseNotDerived,
    /// A cost boundary that names both the callback and a path of its node,
    /// so the cost it states belongs to neither: the construct it names.
    AmbiguousCostBoundary(String),
    // GitHub #7564.
    /// A level where several arrival streams share one
    /// dispatch slot that takes one message per dispatch: the callback whose
    /// streams they are. The proved count of passes assumes a job behind a
    /// waiting one starts only after that one's own task started in the pass,
    /// and a slot serving a sibling's message breaks it, for every callback
    /// of the level.
    SharedSlotUnproved(String),
}

impl TaskRefusal {
    /// The rule of the verdict it refuses.
    fn verdict_rule(&self) -> &'static str {
        match self {
            TaskRefusal::ClientResponseNotDerived => "S1.R7",
            TaskRefusal::AmbiguousCostBoundary(_) => "S1",
            TaskRefusal::SharedSlotUnproved(_) => "S7.R1",
        }
    }

    fn refusal(&self, name: &str) -> Refusal {
        match self {
            // GitHub #6813, #6814.
            TaskRefusal::ClientResponseNotDerived => Refusal {
                construct: format!("the response arrivals of the service client `{name}`"),
                rule: CLIENT_RESPONSE_RULE,
            },
            // GitHub #6788.
            TaskRefusal::AmbiguousCostBoundary(construct) => Refusal {
                construct: construct.clone(),
                rule: "a cost boundary names one callback or one path",
            },
            // GitHub #7564.
            TaskRefusal::SharedSlotUnproved(slot) => Refusal {
                construct: format!(
                    "a level where the arrival streams of {} share its queue and it takes \
                     one message per dispatch",
                    shown_callback(slot)
                ),
                rule: SHARED_SLOT_RULE,
            },
        }
    }
}

// GitHub #7564.
/// The rule a level with a shared one-message slot is refused under.
pub const SHARED_SLOT_RULE: &str = "a callback's arrival streams that share one queue are bounded only when one \
     dispatch takes every message that waited; one message per dispatch makes each queued message \
     ahead cost a whole pass, which the count of passes does not yet cover";

/// The rule a service client's response is refused under.
pub const CLIENT_RESPONSE_RULE: &str = "a service client's response arrivals are not derived yet: they follow its issuers' \
     releases after the request, the server's response and the reply";

/// What the analysis has no rule for, and the rule that does not cover it.
#[derive(Clone, Debug)]
struct Refusal {
    construct: String,
    rule: &'static str,
}

/// Why a term has no bound: a fact to state, or a construct refused.
#[derive(Clone, Debug)]
enum Stop {
    Missing(Gap),
    Refused(Refusal),
}

/// The validity rule a period or a minimum inter-arrival time breaks.
const PERIOD_RULE: &str = "a period or a minimum inter-arrival time is greater than 0";
/// The same rule, where an earlier stage refuses the value first: the timing
/// level derives no zero period for a callback, and a backend task's row is
/// refused when it states one. Reaching it here is a backstop.
const PERIOD_BACKSTOP_RULE: &str = "a period is greater than 0, which the stage that read it \
                                    should have refused before the analysis";
/// The validity rule a server budget breaks.
const BUDGET_RULE: &str = "a server's budget Q per period P has 0 < Q <= P";

/// A stated value that breaks its validity rule: no further statement fixes
/// it, so it is refused, never a missing fact (GitHub #6711).
fn invalid(field: String, rule: &'static str) -> Refusal {
    Refusal {
        construct: format!("an invalid fact: {field}"),
        rule,
    }
}

/// A server budget `q` per `p` that is one: `0 < q <= p`.
fn bad_budget(q: u64, p: u64) -> Option<String> {
    (q == 0 || p == 0 || q > p).then(|| format!("the server's budget {q} µs per {p} µs"))
}

/// The missing C of `t`.
fn unstated_c(t: &Task) -> Gap {
    // GitHub #6852: the drain's cost is a board fact, which its gap names.
    if t.name == DRAIN
        && let Some(g) = &t.unbounded
    {
        return g.clone();
    }
    t.c_unstated.clone().unwrap_or_else(|| {
        gap(
            "execution-time",
            &format!("`{}` states no execution time (C)", t.name),
        )
    })
}

/// What a task costs the others, with the kernel's overheads each of its
/// jobs is charged.
/// `Err` says why it cannot be counted.
/// A callback's C with its suspension counted as computation
/// (suspension-oblivious, which the review of self-suspension analyses
/// confirms as safe: Chen, Nelissen et al., Real-Time Systems 55(1), 2019,
/// doi:10.1007/s11241-018-9316-9). A tighter analysis is adopted only where
/// that review confirms it.
/// `Ok(None)` when no C is stated; `Err` when it is stated to wait without a
/// bound.
fn effective_c(t: &Task) -> Result<Option<u64>, Refusal> {
    match t.suspension {
        Some(Suspension::Unbounded) => Err(Refusal {
            construct: format!("`{}` waits mid-run with no bound on the wait", t.name),
            rule: "a wait mid-run is charged as execution time, so it needs a bound",
        }),
        Some(Suspension::Bounded { s_us }) => Ok(t.c_us.map(|c| c + s_us)),
        Some(Suspension::None) | None => Ok(t.c_us),
    }
}

fn load_of(t: &Task, os: u64) -> Result<Load, Stop> {
    let c = effective_c(t)
        .map_err(Stop::Refused)?
        .ok_or_else(|| Stop::Missing(unstated_c(t)))?;
    match t.service {
        Service::Direct => {
            let arrival = t.arrival.ok_or_else(|| {
                Stop::Missing(t.unbounded.clone().unwrap_or_else(|| {
                    gap(
                        "release",
                        &format!("`{}` interferes and states no release", t.name),
                    )
                }))
            })?;
            if arrival.period_us == 0 {
                return Err(Stop::Refused(invalid(
                    format!("the period of `{}`", t.name),
                    PERIOD_BACKSTOP_RULE,
                )));
            }
            Ok(Load {
                c: c + os,
                arrival,
                carry_in: 0,
            })
        }
        Service::KernelServer { q, p } | Service::ExecutorServer { q, p } => {
            if let Some(what) = bad_budget(q, p) {
                return Err(Stop::Refused(invalid(
                    format!("{what} of `{}`", t.name),
                    BUDGET_RULE,
                )));
            }
            Ok(Load {
                c: q + os,
                arrival: Arrival {
                    period_us: p,
                    jitter_us: 0,
                },
                // S7.R2b: in any k periods at most k·Q + C.
                carry_in: if matches!(t.service, Service::ExecutorServer { .. }) {
                    c
                } else {
                    0
                },
            })
        }
    }
}

/// S7's input for one core, built from that core's levels (S5) and the
/// callbacks of M1 (S7.R1). The one way to build it: placement and S7's own
/// wiring both read it.
///
/// - One `Task` per callback of every member of every level; a one-shot
///   callback is out of the steady-state analysis (S1.R9), and an
///   unanalysable one is kept with its gap, so the analysis reports it.
/// - Every callback of a node shares the node's rank (first in, first out).
/// - A served callback is `KernelServer` where S6 realized its level's budget
///   natively (`budget_native(level index)`), `ExecutorServer` otherwise.
/// - `slot_rmw`: whether the image's RMW dispatches from slots an arrival
///   cannot join mid-pass (XRCE, uORB); `Some(true)` sets `extra_pass` on
///   every callback. `None` (the caller does not know the RMW) and the other
///   reasons to wait a pass, which M1 does not carry, are a gap, as is the
///   backend's work.
/// - `overheads`: the kernel's facts from the board's timing profile
///   ([`crate::timing_profile::TimingProfile::overheads`]); each unstated
///   term is a gap.
pub(crate) fn core_from_levels(
    plan: &crate::levels::LevelPlan,
    m1: &[crate::callback_record::CallbackRecord],
    budget_native: &dyn Fn(usize) -> bool,
    slot_rmw: Option<bool>,
    overheads: Overheads,
) -> Core {
    use crate::callback_record::ReleaseKind;
    let mut tasks = Vec::new();
    for level in &plan.levels {
        for m in &level.members {
            for r in m1.iter().filter(|r| r.node == m.node) {
                let mut unbounded = None;
                let (arrival, service) = match r.release {
                    ReleaseKind::OneShot => continue,
                    // GitHub #6812 -- a release derived later is charged as
                    // unbounded by an analysis that runs before the fixed
                    // point (the placement trial, the monitor check): the
                    // record states no number that would not under-bound it.
                    ReleaseKind::Unanalysable if r.release_derived_later() => {
                        unbounded = Some(gap(
                            "release",
                            &format!(
                                "`{}` has no bounded release before the realized-level \
                                 analysis, which derives its arrivals from {}",
                                r.callback,
                                r.derived_from()
                            ),
                        ));
                        (None, Service::Direct)
                    }
                    ReleaseKind::Unanalysable => {
                        unbounded = Some(gap(
                            "release",
                            &format!(
                                "`{}` has no bounded release: {}",
                                r.callback,
                                r.reason.as_deref().unwrap_or("nothing states one")
                            ),
                        ));
                        (None, Service::Direct)
                    }
                    // GitHub #6786: a timer's unstated jitter is unknown,
                    // never 0, as on the chain path. The tick is charged
                    // later, by `with_tick_jitter`.
                    ReleaseKind::Periodic | ReleaseKind::Sporadic => match stated_jitter_us(r) {
                        None => {
                            unbounded = Some(gap(
                                "release",
                                &format!(
                                    "`{}` states no release jitter (`timer_jitter_ms`)",
                                    r.callback
                                ),
                            ));
                            (None, Service::Direct)
                        }
                        Some(jitter_us) => (
                            r.period_us.map(|t| Arrival {
                                period_us: t,
                                jitter_us,
                            }),
                            Service::Direct,
                        ),
                    },
                    ReleaseKind::Served => match (r.budget_us, r.budget_period_us) {
                        (Some(q), Some(p)) if budget_native(level.index) => {
                            (None, Service::KernelServer { q, p })
                        }
                        (Some(q), Some(p)) => (None, Service::ExecutorServer { q, p }),
                        (q, _) => {
                            let key = if q.is_none() { "Q" } else { "P" };
                            unbounded = Some(gap(
                                "server-budget",
                                &format!("`{}` is served and states no {key}", r.callback),
                            ));
                            (None, Service::Direct)
                        }
                    },
                };
                tasks.push(Task {
                    name: r.callback.clone(),
                    level: level.index,
                    rank: usize::from(m.rank),
                    c_us: r.exec_us,
                    // From the execution-time declaration of the paths it
                    // runs; unstated there is a gap here.
                    suspension: r.suspension,
                    // GitHub #6764 -- a subscription's queue is the KEEP_LAST
                    // depth its contract states; unstated, it is a gap.
                    // A copy split per publisher never judges the whole
                    // queue against its own stream alone.
                    queue: match (r.kind, r.queue_depth, r.queue_shared_by) {
                        (
                            crate::callback_record::CallbackKind::Subscription,
                            Some(depth),
                            Some(streams),
                        ) if streams > 1 => Queue::Shared { depth, streams },
                        (crate::callback_record::CallbackKind::Subscription, Some(depth), _) => {
                            Queue::KeepLast { depth }
                        }
                        (crate::callback_record::CallbackKind::Subscription, None, _) => {
                            Queue::Unstated
                        }
                        _ => Queue::NotAQueue,
                    },
                    // An unstated level is the weakest: stated by hand.
                    evidence: r.exec_evidence.unwrap_or(Evidence::Declared),
                    arrival,
                    d_us: r.deadline_us,
                    miss: r.miss,
                    service,
                    unbounded,
                    // GitHub #6788 -- an ambiguous cost boundary is a
                    // contradiction, not a missing fact: refused. GitHub #6813
                    // -- an unanalysable client response whose issuers are
                    // bounded (S1.R7) is refused: no fact the user states
                    // bounds it until its arrivals are derived.
                    refused: r
                        .exec_refused
                        .clone()
                        .map(TaskRefusal::AmbiguousCostBoundary)
                        .or_else(|| {
                            (r.release == ReleaseKind::Unanalysable
                                && r.source == crate::callback_record::ReleaseSource::Request)
                                .then_some(TaskRefusal::ClientResponseNotDerived)
                        }),
                    np_with: Vec::new(),
                    // GitHub #7428 -- the executor looks at a timer and at a
                    // guard condition once, at the front of a pass, and holds
                    // a slot gated by its budget for the next one.
                    extra_pass: slot_rmw == Some(true)
                        || r.release == ReleaseKind::Periodic
                        || matches!(
                            r.kind,
                            crate::callback_record::CallbackKind::Timer
                                | crate::callback_record::CallbackKind::External
                        )
                        || matches!(service, Service::ExecutorServer { .. }),
                    bursts: r.kind == crate::callback_record::CallbackKind::Subscription,
                    // A timer path is released by the kernel's timer.
                    tick_released: r.tick_released(),
                    c_unstated: None,
                });
            }
        }
    }
    let overheads_interrupts = overheads.interrupts.clone();
    Core {
        tasks,
        level_order: Vec::new(),
        backend: None,
        backend_unstated: None,
        overheads,
        spans_cores: false,
        pass_facts: None,
        pass_unbounded: Vec::new(),
        slot_rmw_unstated: slot_rmw.is_none(),
        rmw_locks: None,
        // Every source the board states, on every core: nothing yet says
        // which core a handler runs on, and charging it everywhere is the
        // safe direction.
        interrupts: overheads_interrupts,
        pass_tail: None,
        pass_tail_measured: false,
        executor_capacity: None,
        // GitHub #6820 -- every member's pieces, present until observed
        // absent (R4), their costs from `apply_tail_costs`.
        tail_pieces: tail::plan_pieces(plan, m1),
        boot_level: None,
        drain_link: None,
        pass_wake: None,
        reaction_hook: ReactionHook::default(),
    }
}

/// Give `core` the contract monitors' reaction hook: its calls after a
/// callback join that callback's C, and its calls at the head of the boot
/// level's pass join that level's hold ([`reaction_hook`]).
pub fn apply_reaction_hook(core: &mut Core, hook: &ReactionHook) {
    core.reaction_hook = hook.clone();
    reaction::apply_after_callbacks(core);
}

/// The analysis of every callback on one core.
/// The verdicts of one core's analysis.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CoreVerdicts {
    /// The core, or `None` on an image whose work is not placed on a core.
    pub core: Option<u32>,
    /// One verdict per analysed callback, in the order the core lists them.
    pub verdicts: Vec<Verdict>,
    /// One verdict per task the RMW backend states, named for the task
    /// ([`backend_verdicts`]); empty when it states none. Kept apart from
    /// `verdicts`, which every consumer reads as callbacks.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub backend: Vec<Verdict>,
}

/// What the image's RMW states about its own library for the analysis: its
/// locks (`[[rmw.facts.locks]]`) and its tasks (`[[rmw.facts.tasks]]`).
/// Each `None` is unstated, a gap on every verdict.
#[derive(Clone, Copy, Debug, Default)]
pub struct RmwFacts<'a> {
    pub locks: Option<&'a [RmwLockFact]>,
    pub tasks: Option<&'a [BackendTaskFact]>,
}

impl RmwFacts<'_> {
    /// Fill `core`'s backend, then its locks: a lock's task holder is kept
    /// only once the backend is stated ([`expand_rmw_locks`]).
    pub fn apply(&self, core: &mut Core, records: &[crate::callback_record::CallbackRecord]) {
        apply_backend(core, self.tasks, records);
        core.rmw_locks = self.locks.map(|f| expand_rmw_locks(core, f));
    }

    /// The verdicts of the stated tasks against `core` ([`backend_verdicts`]).
    pub fn verdicts(
        &self,
        core: &Core,
        records: &[crate::callback_record::CallbackRecord],
    ) -> Vec<Verdict> {
        self.tasks
            .map(|t| backend_verdicts(core, t, records, self.locks))
            .unwrap_or_default()
    }
}

/// Analyse every core of a derived schedule: each level plan becomes one
/// core's task set, with one task per callback of its members, and is
/// analysed ([`analyse`]).
///
/// - `kernel_budget`: whether the kernel realizes a budget natively, so a
///   served callback is a kernel server rather than an executor one.
/// - `arrival_waits_a_pass`: the image's RMW dispatches from slots an
///   arrival cannot join mid-pass; `None` when nobody states it (a gap).
/// - `overheads`: the board's kernel facts; each unstated term is a gap.
/// - `n_cores`: on more than one core a release can come from another core,
///   so its inter-processor interrupt is a gap on every verdict, and so is
///   the interference through shared hardware.
/// - `rmw`: what the image's RMW states about its locks and tasks; each
///   unstated part is a gap. Each stated task gets a verdict of its own.
/// - `executors`: what each node's code set on its executor
///   ([`apply_executor_facts`]); a level nobody states is a gap.
/// - `tail`: the cost of each node's pass-tail pieces ([`tail_pieces`]); a
///   piece it does not list keeps its cost unstated.
/// - `hook`: the contract monitors' reaction hook ([`reaction_hook`]).
#[allow(clippy::too_many_arguments)]
pub fn analyse_levels(
    plans: &[crate::levels::LevelPlan],
    records: &[crate::callback_record::CallbackRecord],
    kernel_budget: bool,
    arrival_waits_a_pass: Option<bool>,
    overheads: &Overheads,
    n_cores: u16,
    rmw: RmwFacts<'_>,
    executors: Option<&ExecutorFacts>,
    tail: &[TailPiece],
    hook: &ReactionHook,
) -> Vec<CoreVerdicts> {
    analyse_levels_charged(
        plans,
        records,
        kernel_budget,
        arrival_waits_a_pass,
        overheads,
        n_cores,
        rmw,
        executors,
        tail,
        hook,
        &std::collections::BTreeMap::new(),
    )
}

// GitHub #6852.
/// [`analyse_levels`] with each plan's session drain charged on its core
/// ([`charge_drain`]), keyed by plan index. The drain's own verdict is
/// [`drain_response`]'s, so it is not among a core's verdicts.
#[allow(clippy::too_many_arguments)]
pub fn analyse_levels_charged(
    plans: &[crate::levels::LevelPlan],
    records: &[crate::callback_record::CallbackRecord],
    kernel_budget: bool,
    arrival_waits_a_pass: Option<bool>,
    overheads: &Overheads,
    n_cores: u16,
    rmw: RmwFacts<'_>,
    executors: Option<&ExecutorFacts>,
    tail: &[TailPiece],
    hook: &ReactionHook,
    drains: &std::collections::BTreeMap<usize, Drain>,
) -> Vec<CoreVerdicts> {
    cores_charged(
        plans,
        records,
        kernel_budget,
        arrival_waits_a_pass,
        overheads,
        n_cores,
        rmw,
        executors,
        tail,
        hook,
        drains,
    )
    .into_iter()
    .map(|(plan_core, core)| CoreVerdicts {
        core: plan_core,
        verdicts: analyse(&core)
            .into_iter()
            .filter(|v| v.callback != DRAIN)
            .collect(),
        backend: rmw.verdicts(&core, records),
    })
    .collect()
}

// GitHub #6330 (RFC-0151 M6): the sensitivity view analyses the same cores.
/// Per core of [`analyse_levels_charged`], how far each stated C can grow
/// before a verdict that holds is lost ([`crate::sensitivity::sensitivity`]),
/// on exactly the task set the verdicts were analysed on.
#[allow(clippy::too_many_arguments)]
pub fn sensitivity_levels_charged(
    plans: &[crate::levels::LevelPlan],
    records: &[crate::callback_record::CallbackRecord],
    kernel_budget: bool,
    arrival_waits_a_pass: Option<bool>,
    overheads: &Overheads,
    n_cores: u16,
    rmw: RmwFacts<'_>,
    executors: Option<&ExecutorFacts>,
    tail: &[TailPiece],
    hook: &ReactionHook,
    drains: &std::collections::BTreeMap<usize, Drain>,
) -> Vec<crate::sensitivity::CoreHeadroom> {
    cores_charged(
        plans,
        records,
        kernel_budget,
        arrival_waits_a_pass,
        overheads,
        n_cores,
        rmw,
        executors,
        tail,
        hook,
        drains,
    )
    .into_iter()
    .map(|(plan_core, core)| crate::sensitivity::CoreHeadroom {
        core: plan_core,
        rows: crate::sensitivity::sensitivity(&core)
            .into_iter()
            .filter(|h| h.callback != DRAIN)
            .collect(),
    })
    .collect()
}

/// The task set of each plan, as [`analyse_levels_charged`] analyses it,
/// with the plan's core.
#[allow(clippy::too_many_arguments)]
fn cores_charged(
    plans: &[crate::levels::LevelPlan],
    records: &[crate::callback_record::CallbackRecord],
    kernel_budget: bool,
    arrival_waits_a_pass: Option<bool>,
    overheads: &Overheads,
    n_cores: u16,
    rmw: RmwFacts<'_>,
    executors: Option<&ExecutorFacts>,
    tail: &[TailPiece],
    hook: &ReactionHook,
    drains: &std::collections::BTreeMap<usize, Drain>,
) -> Vec<(Option<u32>, Core)> {
    plans
        .iter()
        .enumerate()
        .map(|(pi, plan)| {
            let mut core = core_from_levels(
                plan,
                records,
                &|_| kernel_budget,
                arrival_waits_a_pass,
                overheads.clone(),
            );
            core.spans_cores = n_cores > 1;
            rmw.apply(&mut core, records);
            apply_executor_facts(&mut core, records, executors);
            apply_tail_costs(&mut core, tail);
            if let (Some(d), Some(boot)) =
                (drains.get(&pi), plan.levels.iter().map(|l| l.index).max())
            {
                charge_drain(&mut core, boot, d);
            }
            apply_reaction_hook(&mut core, hook);
            (plan.core, core)
        })
        .collect()
}

/// The plan and level that run `node`: the level whose members include it.
/// `None` when no level plan places it.
fn level_of<'p>(
    plans: &'p [crate::levels::LevelPlan],
    node: &str,
) -> Option<(&'p crate::levels::LevelPlan, &'p crate::levels::Level)> {
    plans.iter().find_map(|p| {
        p.levels
            .iter()
            .find(|l| l.members.iter().any(|m| m.node == node))
            .map(|l| (p, l))
    })
}

// RFC-0150 S8.R5r's R_take is a maximum over exactly this set.
/// Every callback the level that runs `node` dispatches, in record order;
/// `None` when no level plan places it. A pass of that level ends after the
/// last of them.
pub fn level_callbacks(
    plans: &[crate::levels::LevelPlan],
    records: &[crate::callback_record::CallbackRecord],
    node: &str,
) -> Option<Vec<String>> {
    let (_, level) = level_of(plans, node)?;
    Some(
        records
            .iter()
            .filter(|r| level.members.iter().any(|m| m.node == r.node))
            .map(|r| r.callback.clone())
            .collect(),
    )
}

// GitHub #7796.
/// How [`check_response`] names the contract-monitor check's task. A callback
/// name is a ROS name, which holds no space or backtick, so no callback can
/// carry it.
const MONITOR_CHECK_TASK: &str = "monitor check of ";

/// Whether `t` is the contract-monitor check's own task ([`check_response`]):
/// the head of its pass, never a job that waits for that head.
fn is_monitor_check(t: &Task) -> bool {
    t.name.starts_with(MONITOR_CHECK_TASK)
}

// RFC-0150 S8.R5r's R_mon.
/// The response time of the contract-monitor check
/// on `node`'s executor (named for `row`, the monitor row it judges), as one
/// more job of the level that runs `node`, analysed with that level's task set ([`analyse`]).
///
/// The check is released when the monitor window closes (`window_us` is its
/// least spacing: a window closes at most once a window) and is made ready at
/// the next tick, so it is tick-released: the tick's jitter is inside the
/// response, and an unstated tick is the analysis's own `tick` gap. It runs
/// first in its pass, so it takes the level's most urgent rank, and only
/// there, so a window that closes during a pass waits for the rest of it.
/// Its cost is the profile's `monitor_check`; unstated, the
/// verdict is unbounded. `None` when no level plan places `node`.
#[allow(clippy::too_many_arguments)]
pub fn check_response(
    plans: &[crate::levels::LevelPlan],
    records: &[crate::callback_record::CallbackRecord],
    kernel_budget: bool,
    arrival_waits_a_pass: Option<bool>,
    overheads: &Overheads,
    n_cores: u16,
    rmw: RmwFacts<'_>,
    executors: Option<&ExecutorFacts>,
    tail: &[TailPiece],
    hook: &ReactionHook,
    node: &str,
    row: &str,
    window_us: u64,
) -> Option<Verdict> {
    let (plan, level) = level_of(plans, node)?;
    let mut core = core_from_levels(
        plan,
        records,
        &|_| kernel_budget,
        arrival_waits_a_pass,
        overheads.clone(),
    );
    core.spans_cores = n_cores > 1;
    // The check takes no RMW lock, so the stated holders are the level's
    // callbacks alone.
    rmw.apply(&mut core, records);
    apply_executor_facts(&mut core, records, executors);
    apply_tail_costs(&mut core, tail);
    apply_reaction_hook(&mut core, hook);
    let name = format!("{MONITOR_CHECK_TASK}`{row}`");
    let check = overheads.monitor_check.as_ref();
    core.tasks.push(Task {
        refused: None,
        name: name.clone(),
        level: level.index,
        rank: 0,
        c_us: check.map(|t| t.us),
        // The check is nano-ros's own code, the same on every board: atomic
        // loads and stores, and a push into a fixed ring (the spin's
        // `run_contract_monitors` and `check_route_deadlines`, and nros-node's
        // `executor/monitor.rs`, whose `check_never_waits` test keeps it so).
        // It also reads the board's clock hook, and that the hook never waits
        // is the board's premise, not this code's. The reaction hook a miss
        // calls runs after the detection, so it is not in the check's own
        // response; it lengthens the boot level's hold (GitHub #6820 R6).
        suspension: Some(Suspension::None),
        queue: Queue::NotAQueue,
        evidence: match check.map(|t| &t.evidence) {
            Some(TermEvidence::Measured { .. }) => Evidence::Measured,
            _ => Evidence::Declared,
        },
        arrival: Some(Arrival {
            period_us: window_us.max(1),
            jitter_us: 0,
        }),
        d_us: Some(window_us.max(1)),
        miss: None,
        service: Service::Direct,
        unbounded: check.is_none().then(|| {
            gap(
                "monitor-check-cost",
                "the timing profile states no `monitor_check_us`",
            )
        }),
        np_with: Vec::new(),
        extra_pass: true,
        bursts: false,
        tick_released: true,
        c_unstated: None,
    });
    analyse(&core).into_iter().find(|v| v.callback == name)
}

// GitHub #6852 (RFC-0150 S7.R1, "Session drain").
/// Who reads the image's RMW sessions, as the backend's descriptor states it
/// for the image's build (its `[[rmw.realtime.rx]]` server row).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SessionDrive {
    /// A task of the backend's own reads the sessions and hands each arrival
    /// to the level that takes it: no drain on any executor level.
    Task,
    /// The executor's boot worker reads them, in a drain at the front of its
    /// pass (zenoh in caller mode, XRCE): an arrival for another level waits
    /// for that drain.
    Caller {
        /// One drain release's cost: the worst single `drive_io(0)` call
        /// (the backend's per-call step budget of full reads, the timers then
        /// due and the output flush) on the session a frame woke, with an
        /// idle poll of each other session. Releases are still counted per
        /// frame. `None` when the board's timing profile does not state it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        c: Option<Term>,
        /// The board fact that states the cost (`zenoh.drive_io_cost`).
        fact: String,
        /// Each session the executor drives, with its link's least frame
        /// distance. Empty when the image's sessions are not known.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        sessions: Vec<SessionLink>,
        // GitHub #6832.
        /// Whether the backend accepts the executor's link callback
        /// (`[rmw.realtime] link_callback`); `None` when its descriptor
        /// states nothing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        link_callback: Option<bool>,
        /// The least time, µs, between two of a session's own deadlines
        /// (`[rmw.realtime] session_deadline`); `None` when its descriptor
        /// states nothing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_deadline_us: Option<u64>,
        /// A part of a session's own deadlines its descriptor cannot rate,
        /// named (`[rmw.realtime] session_deadline_unrated`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_deadline_unrated: Option<String>,
        // GitHub #7203.
        /// How a session reopens a lost link inside the drain
        /// (`[rmw.realtime.reconnect]`); `None` when its descriptor states
        /// nothing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reconnect: Option<SessionReconnect>,
    },
}

// GitHub #7203 (RFC-0150 S7.R1, "Session drain").
/// How a caller-driven session reopens a lost link, as the backend's
/// descriptor states it for the image's build (`[rmw.realtime.reconnect]`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SessionReconnect {
    /// The build never reopens a session by itself.
    Off,
    /// One reopen attempt per wake of its own, run inside the boot worker's
    /// drain and not preemptible there: a sporadic job of the boot level.
    /// Nothing states when a link is lost, so it is charged in every mode.
    Attempt {
        /// The bound of one attempt before the board's overhead, µs, from
        /// the build's own knobs (its socket timeout): the handshake waits
        /// at most its budget plus one receive already started.
        base_us: u64,
        /// The board's cost of the rest of one attempt (the connect, the
        /// teardown of a failed one, the replay after a good one), with its
        /// evidence; `None` when the board does not state it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        overhead: Option<Term>,
        /// The board fact that states the overhead
        /// (`zenoh.reconnect_overhead`).
        fact: String,
        /// The least time, µs, between two attempts. The next attempt is
        /// armed when one ends, so this is a safe minimum inter-arrival.
        rearm_us: u64,
    },
}

// GitHub #6852.
/// One RMW session the executor's boot worker drives, and how often its link
/// can deliver a frame.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct SessionLink {
    /// The session, as the image names it.
    pub session: String,
    /// The board fact that states one `drive_io` of it
    /// (`zenoh.drive_io_cost`): its backend's.
    pub fact: String,
    /// The least distance, µs, between two frames its link can deliver:
    /// `floor(wire_bytes(smallest frame) × 1e6 / byte_rate)` of the link the
    /// session's locator uses, so the frame rate it gives errs high. The
    /// smallest frame is the transport's (a keepalive) over the link's
    /// headers. `None` when the link's bandwidth or MTU is not stated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_frame_gap_us: Option<u64>,
    // GitHub #6861.
    /// Why [`Self::min_frame_gap_us`] is `None`: the fact that would state
    /// it, for the gap the drain reports.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unknown: Option<String>,
}

// GitHub #6861.
/// Why a drain over `sessions` has no release distance
/// ([`drain_period_us`] is `None`): each session's reason, or that no
/// session is known.
#[must_use]
pub fn drain_period_unknown(sessions: &[SessionLink]) -> String {
    if sessions.is_empty() {
        return "the road names no session the boot level drives, so no link bounds how \
                often a frame wakes the drain"
            .into();
    }
    let why: Vec<String> = sessions
        .iter()
        .filter(|s| s.min_frame_gap_us.is_none())
        .map(|s| {
            format!(
                "session `{}`: {}",
                s.session,
                s.unknown
                    .as_deref()
                    .unwrap_or("its link states no bandwidth and MTU (`[net.<name>]`)")
            )
        })
        .collect();
    format!(
        "no link bounds how often a frame wakes the drain ({})",
        why.join("; ")
    )
}

// GitHub #6852.
/// The least release distance of a drain over `sessions`: one release per
/// frame of any of them, so `floor(1 / Σ 1/gap)`. `None` when no session is
/// known or one states no frame distance. Exact over the gaps' least common
/// multiple; past `u128`, `min gap / n`, which is never above it.
#[must_use]
pub fn drain_period_us(sessions: &[SessionLink]) -> Option<u64> {
    if sessions.is_empty() {
        return None;
    }
    let gaps = sessions
        .iter()
        .map(|s| s.min_frame_gap_us.map(|g| u128::from(g.max(1))))
        .collect::<Option<Vec<u128>>>()?;
    let gcd = |mut a: u128, mut b: u128| {
        while b != 0 {
            (a, b) = (b, a % b);
        }
        a
    };
    let exact = gaps
        .iter()
        .try_fold(1u128, |l, g| (l / gcd(l, *g)).checked_mul(*g));
    let p = match exact {
        Some(l) => {
            let releases: u128 = gaps.iter().map(|g| l / g).sum();
            l / releases
        }
        None => gaps.iter().min().copied().unwrap_or(1) / gaps.len() as u128,
    };
    Some(u64::try_from(p).unwrap_or(u64::MAX).max(1))
}

// GitHub #6852.
/// The response time of one session drain on `plan`'s boot level, as one
/// more job of that level analysed with its task set ([`analyse`]), the way
/// [`check_response`] analyses the monitor check.
///
/// The boot worker is the least urgent level's: every board boots its least
/// urgent sched task (`nros_platform::boot_sched_task_index`, and
/// `sched_tasks[0]` on ThreadX and Zephyr, whose order makes it the least
/// urgent). The drain runs first in its pass, so it takes the level's most
/// urgent rank, and only there, so a frame that arrives during a pass waits
/// for the rest of it. It is released by an arrival, at
/// most once every `drain.period_us`, and must be done before the next. Its
/// cost is `drain.c`; unstated, the verdict is unbounded and names
/// `drain.fact`, the board fact that would state it. The level's pass is
/// charged as [`analyse_levels_charged`] charges it: `tail` its pieces'
/// costs and `hook` the reaction hook's calls. `None` when the plan has no
/// level.
#[allow(clippy::too_many_arguments)]
pub fn drain_response(
    plan: &crate::levels::LevelPlan,
    records: &[crate::callback_record::CallbackRecord],
    kernel_budget: bool,
    arrival_waits_a_pass: Option<bool>,
    overheads: &Overheads,
    n_cores: u16,
    rmw: RmwFacts<'_>,
    executors: Option<&ExecutorFacts>,
    tail: &[TailPiece],
    hook: &ReactionHook,
    drain: &Drain,
) -> Option<Verdict> {
    let boot = plan.levels.iter().map(|l| l.index).max()?;
    let mut core = core_from_levels(
        plan,
        records,
        &|_| kernel_budget,
        arrival_waits_a_pass,
        overheads.clone(),
    );
    core.spans_cores = n_cores > 1;
    rmw.apply(&mut core, records);
    apply_executor_facts(&mut core, records, executors);
    apply_tail_costs(&mut core, tail);
    charge_drain(&mut core, boot, drain);
    apply_reaction_hook(&mut core, hook);
    analyse(&core).into_iter().find(|v| v.callback == DRAIN)
}

// GitHub #6852.
/// One plan's session drain: what [`drain_response`] bounds and
/// [`charge_drain`] charges.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drain {
    /// One drain's cost, with its evidence; `None` when the board does not
    /// state it.
    pub c: Option<Term>,
    /// The board fact that would state it (`zenoh.drive_io_cost`).
    pub fact: String,
    /// Its least release distance: one release per link frame of any session
    /// it drives ([`drain_period_us`]). `None` when a session's link rate is
    /// not stated.
    pub period_us: Option<u64>,
    /// Why `period_us` is `None` ([`drain_period_unknown`]), for the gap.
    pub period_unknown: String,
    // GitHub #6832.
    /// Whether the backend accepts the executor's link callback, so link
    /// traffic is this drain and no pass ([`PassWake`]); `None` when its
    /// descriptor states nothing.
    pub link_callback: Option<bool>,
    /// The least time, µs, between two of a session's own deadlines, each a
    /// drain of its own ([`PassWake`]); `None` when its descriptor states
    /// nothing.
    pub session_deadline_us: Option<u64>,
    /// A part of those deadlines its descriptor cannot rate, named.
    pub session_deadline_unrated: Option<String>,
    // GitHub #7203.
    /// How a session reopens a lost link inside the drain; `None` when its
    /// descriptor states nothing.
    pub reconnect: Option<SessionReconnect>,
}

// GitHub #6852.
/// Charge `drain` on `core`, whose boot (least urgent) level is `boot`.
///
/// The drain is one more job of the boot level at its most urgent rank, so
/// each of that level's callbacks is charged one drain per drain release
/// (interference, at the drain's rate). It runs at the front of the boot
/// pass under the executor's hold, so a callback of a more urgent level on
/// this executor waits for one drain already started (blocking, the most
/// of one job's cost, beside any other less urgent job it cannot preempt).
/// An unstated cost leaves every callback it is charged to unbounded,
/// naming `drain.fact`.
/// An unstated release distance leaves them unbounded too, naming the
/// link's bandwidth and MTU.
pub fn charge_drain(core: &mut Core, boot: usize, drain: &Drain) {
    let unbounded = match (&drain.c, drain.period_us) {
        (None, _) => Some(gap(
            "session-drain",
            &format!(
                "the boot level drives the RMW sessions, and the board states no \
                 `{}`, the cost of one drain",
                drain.fact
            ),
        )),
        (Some(_), None) => Some(gap(
            "wake-rate",
            &format!(
                "the boot level drives the RMW sessions, and {}",
                drain.period_unknown
            ),
        )),
        (Some(_), Some(_)) => None,
    };
    core.tasks.push(Task {
        refused: None,
        name: DRAIN.to_string(),
        level: boot,
        rank: 0,
        c_us: drain.c.as_ref().map(|t| t.us),
        // Whether a session read waits is the board's fact, not stated yet.
        suspension: None,
        queue: Queue::NotAQueue,
        evidence: match drain.c.as_ref().map(|t| &t.evidence) {
            Some(TermEvidence::Measured { .. }) => Evidence::Measured,
            _ => Evidence::Declared,
        },
        arrival: drain.period_us.map(|p| Arrival {
            period_us: p.max(1),
            jitter_us: 0,
        }),
        d_us: drain.period_us.map(|p| p.max(1)),
        miss: None,
        service: Service::Direct,
        unbounded,
        np_with: Vec::new(),
        extra_pass: true,
        bursts: false,
        tick_released: false,
        c_unstated: None,
    });
    for t in core.tasks.iter_mut() {
        if t.level < boot {
            t.np_with.push(DRAIN.to_string());
        } else {
            // GitHub #7428 -- its message is read by the drain, at the front
            // of a pass, so one that reaches the link during a pass waits for
            // the rest of it. What the callback takes says nothing here about
            // where its release comes from, so all of the level is charged.
            t.extra_pass = true;
        }
    }
    charge_reconnect(core, boot, drain.reconnect.as_ref());
    core.drain_link = Some(DrainLink {
        link_callback: drain.link_callback,
        period_us: drain.period_us,
        session_deadline_us: drain.session_deadline_us,
        session_deadline_unrated: drain.session_deadline_unrated.clone(),
        c_us: drain.c.as_ref().map(|t| t.us),
        level: boot,
    });
}

/// The name [`drain_response`] gives the drain's verdict.
pub const DRAIN: &str = "session drain";

// GitHub #7203.
/// The name of a session's reopen attempt, the drain's sporadic job.
pub const RECONNECT: &str = "session reconnect";

// GitHub #7203 (RFC-0150 S7.R1).
/// Charge a session's reopen attempt on `core`, whose boot level is `boot`.
///
/// An attempt is a sporadic job of the boot level at its most urgent rank
/// (C one attempt, T its re-arm), so each of that level's callbacks is
/// charged it as interference. It runs inside the drain under the
/// executor's hold, so a callback of a more urgent level on this executor
/// can wait for one attempt already started (blocking: the most of the
/// non-preemptive jobs it waits for, not their sum). The attempt's wait on
/// its socket is counted in its C, as execution.
///
/// A build that never reopens a session charges nothing. A descriptor that
/// states no reconnect, or a board that states no overhead, leaves every
/// callback it is charged to unbounded, naming what is missing.
fn charge_reconnect(core: &mut Core, boot: usize, reconnect: Option<&SessionReconnect>) {
    let (c, rearm_us, unbounded) = match reconnect {
        Some(SessionReconnect::Off) => return,
        None => (
            None,
            None,
            Some(gap(
                "session-reconnect",
                "the boot level drives the RMW sessions, and the backend's descriptor \
                 states no `[rmw.realtime.reconnect]`: how long reopening a lost link holds \
                 the drain, and how often",
            )),
        ),
        Some(SessionReconnect::Attempt {
            base_us,
            overhead,
            fact,
            rearm_us,
        }) => match overhead {
            Some(t) => (
                Some(Term {
                    us: base_us + t.us,
                    evidence: TermEvidence::Stated,
                }),
                Some(*rearm_us),
                None,
            ),
            None => (
                None,
                Some(*rearm_us),
                Some(gap(
                    "session-reconnect",
                    &format!(
                        "the boot level reopens a lost RMW session inside its drain, and \
                         the board states no `{fact}`, the overhead of one attempt"
                    ),
                )),
            ),
        },
    };
    core.tasks.push(Task {
        refused: None,
        name: RECONNECT.to_string(),
        level: boot,
        rank: 0,
        c_us: c.as_ref().map(|t| t.us),
        suspension: Some(Suspension::None),
        queue: Queue::NotAQueue,
        // C is the derived bound plus the board's overhead, and a sum is as
        // strong as its weakest term: the bound is declared, so C is too.
        evidence: Evidence::Declared,
        arrival: rearm_us.map(|p| Arrival {
            period_us: p.max(1),
            jitter_us: 0,
        }),
        d_us: rearm_us.map(|p| p.max(1)),
        miss: None,
        service: Service::Direct,
        // Its missing C is the row or the board fact the gap names.
        c_unstated: c.is_none().then(|| unbounded.clone()).flatten(),
        unbounded,
        np_with: Vec::new(),
        // It runs inside the drain, so only at the front of a pass.
        extra_pass: true,
        bursts: false,
        tick_released: false,
    });
    for t in core.tasks.iter_mut().filter(|t| t.level < boot) {
        t.np_with.push(RECONNECT.to_string());
    }
}

pub fn analyse(core: &Core) -> Vec<Verdict> {
    analyse_proved(core).0
}

/// [`analyse`], and for each callback a row of the proved check
/// ([`crate::rta_check`]) of the bound its last round gave: report only, the
/// verdicts are [`analyse`]'s, unchanged. [`proved_summary`] counts the rows.
pub fn analyse_proved(core: &Core) -> (Vec<Verdict>, Vec<ProvedRow>) {
    let core = &with_tick_jitter(core);
    let core = &shared_slots_refused(core);
    let judge = |known: &Responses| -> (Vec<Verdict>, Vec<Claim>) {
        core.tasks
            .iter()
            .map(|t| verdict_and_claim(core, t, known))
            .unzip()
    };
    let (mut verdicts, mut claims) = judge(&Responses::new());
    // GitHub #7428 -- a member's own bound says how late one of its jobs can
    // still be running, so how much of it a waiting callback can meet
    // ([`Member::within`]). Every round's bounds hold, whatever round they
    // come from, so stopping early is safe; most cores settle in the second.
    for _ in 0..MEMBER_ROUNDS {
        let known = responses(&verdicts);
        let (next, next_claims) = judge(&known);
        let settled = responses(&next) == known;
        verdicts = next;
        claims = next_claims;
        if settled {
            break;
        }
    }
    bursts_leave_no_bound(core, &mut verdicts);
    for (t, v) in core.tasks.iter().zip(&mut verdicts) {
        queue_holds_its_backlog(t, v);
    }
    // A shared queue needs every copy's response, so it is judged once all
    // of them are known, and before a loss it finds voids a tolerance.
    shared_queues_hold_their_backlog(&core.tasks, &mut verdicts);
    for v in &mut verdicts {
        losses_void_tolerance(v);
    }
    let rows = verdicts
        .iter()
        .zip(claims)
        .map(|(v, c)| proved::row(v, c))
        .collect();
    (verdicts, rows)
}

/// The core with the kernel tick in every tick-released task's release
/// jitter. A timer release falls due between ticks and is made ready at the
/// next one, so it is late by less than one tick period: a jitter `J` becomes
/// at most `J + tick`. Both uses of the jitter take it from here, the
/// interference a task causes (η) and the response it is measured with from
/// its nominal release. An unstated tick widens nothing; `verdict_of` reports
/// the gap.
fn with_tick_jitter(core: &Core) -> Core {
    let mut c = core.clone();
    for t in c.tasks.iter_mut().filter(|t| t.tick_released) {
        if let Some(a) = t.arrival.as_mut() {
            a.jitter_us = tick_charged(a.jitter_us, &core.overheads);
        }
    }
    c
}

/// `jitter_us` of a tick-released release with the kernel tick in it: the
/// release falls due between ticks and is made ready at the next one.
/// Unchanged when `overheads` states no tick: rta reports that gap itself,
/// while [`release_jitter_us`] makes it a missing fact.
// GitHub #6786: the charge rta and the chain path both make.
fn tick_charged(jitter_us: u64, overheads: &Overheads) -> u64 {
    overheads
        .tick
        .as_ref()
        .map_or(jitter_us, |t| jitter_us.saturating_add(t.us))
}

/// The release jitter, µs, that `r` states, before the kernel tick is
/// charged ([`release_jitter_us`] charges it). `None` when a tick-released
/// record states no jitter: unknown, never 0. Any other record's unstated
/// jitter is 0, as it has none.
// GitHub #6786: the one reader of a record's jitter; every other site goes
// through it (gate `record-jitter-through-helper`).
pub fn stated_jitter_us(r: &crate::callback_record::CallbackRecord) -> Option<u64> {
    if r.tick_released() {
        r.jitter_us
    } else {
        Some(r.jitter_us.unwrap_or(0))
    }
}

/// The release jitter, µs, that `r` is released with on a kernel with
/// `overheads`: its stated jitter, plus one tick when the kernel's timer
/// releases it ([`CallbackRecord::tick_released`]). It is the jitter
/// [`analyse`] charges the record's task, so every model of a record's
/// release built from it agrees with the response-time analysis. Any other
/// record's unstated jitter is 0, as it has none.
///
/// A tick-released record whose jitter, or whose kernel's tick, is not
/// stated has no bound: [`ReleaseUnstated`] names which, never 0. (rta itself
/// analyses such a task without the tick and reports the tick as its own
/// gap; outside rta a missing tick is a missing fact.)
///
/// [`CallbackRecord::tick_released`]: crate::callback_record::CallbackRecord::tick_released
// GitHub #6786, 241's review of #6793: an unstated tick is never charged as 0.
pub fn release_jitter_us(
    r: &crate::callback_record::CallbackRecord,
    overheads: &Overheads,
) -> Result<u64, ReleaseUnstated> {
    let j = stated_jitter_us(r).ok_or(ReleaseUnstated::Jitter)?;
    if !r.tick_released() {
        return Ok(j);
    }
    tick_released_jitter_us(j, overheads.tick.as_ref().map(|t| t.us))
}

// GitHub #6791 -- the one rule, shared with the contract monitor's `min_rate`
// tolerance so the monitor and the analysis cannot disagree.
/// The release jitter, µs, of a release the kernel's timer makes, whose
/// stated jitter is `stated_us`, on a kernel whose tick is `tick_us`: the
/// stated jitter plus one tick, since the kernel makes the timer ready at the
/// next tick. [`ReleaseUnstated::Tick`] when the tick is not stated: no tick
/// is invented.
pub fn tick_released_jitter_us(
    stated_us: u64,
    tick_us: Option<u64>,
) -> Result<u64, ReleaseUnstated> {
    let tick = tick_us.ok_or(ReleaseUnstated::Tick)?;
    Ok(stated_us.saturating_add(tick))
}

/// The fact a tick-released record's release is missing: its release has no
/// bound, and a model of it names the fact ([`ReleaseUnstated::field`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReleaseUnstated {
    /// The record states no release jitter.
    Jitter,
    /// The kernel's timing profile states no tick.
    Tick,
}

impl ReleaseUnstated {
    /// The name of the missing fact where it is stated: the record's
    /// `timer_jitter_ms`, or the timing profile's `tick_us`.
    #[must_use]
    pub fn field(self) -> &'static str {
        match self {
            Self::Jitter => "timer_jitter_ms",
            Self::Tick => "tick_us",
        }
    }
}

/// The release of a tick-released record (a timer) on a kernel with
/// `overheads`: its period, with [`release_jitter_us`], or the
/// [`ReleaseUnstated`] fact it is missing. `None` when the kernel's timer
/// does not release it, or it states no period.
pub fn timer_release(
    r: &crate::callback_record::CallbackRecord,
    overheads: &Overheads,
) -> Option<Result<Arrival, ReleaseUnstated>> {
    if !r.tick_released() {
        return None;
    }
    let period_us = r.period_us?;
    Some(release_jitter_us(r, overheads).map(|jitter_us| Arrival {
        period_us,
        jitter_us,
    }))
}

/// The release [`analyse`] analyses `r` with on a kernel with `overheads`,
/// built the way a schedule's core builds it: what any model of `r`'s
/// release must agree with. `None` when the analysis gives it no release (a
/// served, one-shot or unanalysable callback, or one with no period).
pub fn analysed_release(
    r: &crate::callback_record::CallbackRecord,
    overheads: &Overheads,
) -> Option<Arrival> {
    use crate::levels::{Level, LevelMember, LevelMethod, LevelPlan};
    let plan = LevelPlan {
        core: None,
        max_levels: 1,
        cap_source: "platform",
        method: LevelMethod::PerRank,
        levels: vec![Level {
            index: 0,
            priority: 0,
            threshold: 0,
            members: vec![LevelMember {
                node: r.node.clone(),
                groups: Vec::new(),
                rank: 0,
                priority: 0,
                sched_task: None,
            }],
            sched_tasks: Vec::new(),
            best_effort: Vec::new(),
        }],
        degradations: Vec::new(),
    };
    let core = core_from_levels(
        &plan,
        std::slice::from_ref(r),
        &|_| false,
        None,
        overheads.clone(),
    );
    with_tick_jitter(&core)
        .tasks
        .iter()
        .find(|t| t.name == r.callback)?
        .arrival
}

/// S3.R7: a KEEP_LAST(d) queue never overwrites an unread sample iff
/// η(R) ≤ d, the samples that can arrive while one is served. An overflow
/// is a finding (its excess is lost in a row: the m of (m, K)); a queue
/// whose depth, arrivals or R is not known is a gap.
fn queue_holds_its_backlog(me: &Task, v: &mut Verdict) {
    let depth = match me.queue {
        Queue::NotAQueue => return,
        Queue::Unstated => {
            v.gaps.push(gap(
                "queue-depth",
                &format!(
                    "the KEEP_LAST depth of `{}` is not stated (its `qos.depth`), so whether \
                     a burst overwrites unread samples is not checked",
                    me.name
                ),
            ));
            return;
        }
        // GitHub #6784 -- judged over all its streams together
        // ([`shared_queues_hold_their_backlog`]), never by one copy's own
        // arrivals against the whole depth.
        Queue::Shared { .. } => return,
        Queue::KeepLast { depth } => u64::from(depth),
    };
    let r = match response_bound(&v.outcome) {
        Some(r) => r,
        None => {
            v.gaps.push(gap(
                "queue-depth",
                "it has no response bound, so the backlog its queue must hold is not bounded",
            ));
            return;
        }
    };
    let Some(arrival) = me.arrival else {
        v.gaps.push(gap(
            "queue-depth",
            "its arrivals are not stated, so the backlog its queue must hold is not bounded",
        ));
        return;
    };
    let backlog = arrival.eta(r);
    if backlog > depth {
        v.findings.push(Finding {
            dim: "queue-depth",
            reason: format!(
                "up to {backlog} sample(s) arrive within its response time of {r} µs against \
                 a KEEP_LAST depth of {depth}: up to {} unread sample(s) in a row are \
                 overwritten",
                backlog - depth
            ),
        });
    }
}

/// The response bound a verdict states, met or missed; `None` when it has
/// none.
fn response_bound(o: &Outcome) -> Option<u64> {
    match o {
        Outcome::Meets { r_us }
        | Outcome::MeetsWeaklyHard { r_us, .. }
        | Outcome::Misses {
            r_us: Some(r_us), ..
        } => Some(*r_us),
        _ => None,
    }
}

// GitHub #6784 -- RFC-0150 S3.R7 for a shared queue.
/// S3.R7 for a KEEP_LAST(d) queue that several publishers' streams fill
/// together, each stream held by its own copy of the draining callback
/// ([`Queue::Shared`]). While the callback serves one sample, samples arrive
/// on every stream, so the backlog is Σᵢ ηᵢ(R) over the streams, with R the
/// worst response over the copies, and it must fit d. An overflow is a
/// finding on every copy; a copy with no response bound or no stated
/// arrivals, or a stream with no copy, leaves the backlog unbounded, a gap.
fn shared_queues_hold_their_backlog(tasks: &[Task], verdicts: &mut [Verdict]) {
    let mut queues: std::collections::BTreeMap<&str, Vec<usize>> =
        std::collections::BTreeMap::new();
    for (i, t) in tasks.iter().enumerate() {
        if matches!(t.queue, Queue::Shared { .. }) {
            let endpoint = t.name.split(STREAM).next().unwrap_or(&t.name);
            queues.entry(endpoint).or_default().push(i);
        }
    }
    for (endpoint, copies) in queues {
        let Queue::Shared { depth, streams } = tasks[copies[0]].queue else {
            continue;
        };
        let missing = if (copies.len() as u64) < u64::from(streams) {
            Some(format!(
                "only {} of the {streams} publishers' streams of `{endpoint}` are analysed, \
                 so the backlog its shared KEEP_LAST depth {depth} must hold is not bounded",
                copies.len()
            ))
        } else if copies.iter().any(|&i| tasks[i].arrival.is_none()) {
            Some(format!(
                "the arrivals of a stream of `{endpoint}` are not stated, so the backlog its \
                 shared KEEP_LAST depth {depth} must hold is not bounded"
            ))
        } else if copies
            .iter()
            .any(|&i| response_bound(&verdicts[i].outcome).is_none())
        {
            Some(format!(
                "a stream of `{endpoint}` has no response bound, so the backlog its shared \
                 KEEP_LAST depth {depth} must hold is not bounded"
            ))
        } else {
            None
        };
        if let Some(why) = missing {
            for &i in &copies {
                verdicts[i].gaps.push(gap("queue-depth", &why));
            }
            continue;
        }
        let r = copies
            .iter()
            .filter_map(|&i| response_bound(&verdicts[i].outcome))
            .max()
            .unwrap_or(0);
        let backlog: u64 = copies
            .iter()
            .filter_map(|&i| tasks[i].arrival)
            .map(|a| a.eta(r))
            .sum();
        let depth = u64::from(depth);
        if backlog > depth {
            let reason = format!(
                "up to {backlog} sample(s) arrive on the {} publishers' streams of `{endpoint}` \
                 within its worst response time of {r} µs against a shared KEEP_LAST depth of \
                 {depth}: up to {} unread sample(s) in a row are overwritten",
                copies.len(),
                backlog - depth
            );
            for &i in &copies {
                verdicts[i].findings.push(Finding {
                    dim: "queue-depth",
                    reason: reason.clone(),
                });
            }
        }
    }
}

/// S7.R8-wh needs every release to be a job: a sample its queue overwrites
/// is lost, a loss the miss count does not see, so a tolerance cannot admit
/// a callback whose queue can overflow (S3.R7).
fn losses_void_tolerance(v: &mut Verdict) {
    let Outcome::MeetsWeaklyHard { r_us, .. } = v.outcome else {
        return;
    };
    if v.findings.iter().any(|f| f.dim == "queue-depth") {
        v.outcome = Outcome::Misses {
            r_us: Some(r_us),
            why: format!(
                "R = {r_us} µs exceeds D; its queue can overwrite unread samples, and a lost \
                 sample is not counted against the misses its requirement tolerates"
            ),
        };
    }
}

/// The widest window K S7.R8-wh examines; the count is O(K · min(K, N)).
const MAX_MISS_WINDOW: u32 = 4_096;

/// S7.R8-wh: whether κ's misses stay within its tolerance, from R_q of
/// every job of its level-i busy period (S7.R1, direct service only).
///
/// Every miss lies in some level-i busy period. A busy period starts from
/// an idle level, where κ has no pending job and its queue is empty, so the
/// bound on its q-th job is R_q whatever came before: busy periods are
/// independent. A callback that waits for the rest of a pass keeps that:
/// the wait is in R_q of every job, the first included, whether or not the
/// pass began before the busy period (GitHub #7428). (A queue that can
/// overflow could link them and is excluded, see `losses_void_tolerance`.) A
/// missed job runs to completion, so later jobs see its whole C, as R_q
/// assumes. The critical instant alone is not the worst case for a count
/// over K jobs (Sun and Di Natale 2017), so nothing assumes that a job
/// meets unless its own R_q shows it.
fn misses_tolerated(per_job: &[u64], d: u64, me: &Task) -> Outcome {
    let worst = per_job.iter().copied().max().unwrap_or(0);
    let hard = settle(worst, d);
    if worst <= d {
        return hard;
    }
    let Some(tol) = me.miss else {
        return hard;
    };
    let refused = |more: String| Outcome::Misses {
        r_us: Some(worst),
        why: format!("R = {worst} µs exceeds D = {d} µs; {more}"),
    };
    let miss: Vec<bool> = per_job.iter().map(|&r| r > d).collect();
    let mut misses_in_k = None;
    if let Some((m, k)) = tol.in_window {
        if k == 0 {
            return refused("a tolerance over a window of zero jobs states nothing".into());
        }
        if k > MAX_MISS_WINDOW {
            return refused(format!(
                "a window of {k} jobs is above the {MAX_MISS_WINDOW} the analysis examines"
            ));
        }
        let most = most_misses_in(&miss, k as usize) as u32;
        if most > m {
            return refused(format!(
                "up to {most} of any {k} consecutive jobs miss, above the {m} tolerated"
            ));
        }
        misses_in_k = Some((most, k));
    }
    let mut consecutive = None;
    if let Some(c) = tol.consecutive {
        match longest_miss_run(&miss) {
            None => {
                return refused(format!(
                    "the first job of a busy period misses, so busy periods of one job each \
                     miss without end, above the {c} in a row tolerated"
                ));
            }
            Some(run) if run as u32 > c => {
                return refused(format!(
                    "up to {run} jobs in a row miss, above the {c} tolerated"
                ));
            }
            Some(run) => consecutive = Some(run as u32),
        }
    }
    if misses_in_k.is_none() && consecutive.is_none() {
        return hard;
    }
    Outcome::MeetsWeaklyHard {
        r_us: worst,
        misses_in_k,
        consecutive,
    }
}

/// The most misses in any `k` consecutive jobs, `miss[q]` saying whether the
/// (q+1)-th job of a busy period can miss (`R_{q+1} > D`).
///
/// K consecutive jobs are, in order, the last `t` jobs of one busy period
/// (`t` may be 0), then whole busy periods, the last of which may be cut
/// short (its first jobs: the same count as a whole busy period of that
/// many jobs). A window inside one busy period is the tail of a shorter one.
/// Each piece is bounded per job index, and every split is tried.
fn most_misses_in(miss: &[bool], k: usize) -> usize {
    let n = miss.len();
    if n == 0 {
        return 0;
    }
    if miss[0] {
        // Busy periods of one job each, every one a miss.
        return k;
    }
    let mut pre = vec![0usize; n + 1];
    for (i, &m) in miss.iter().enumerate() {
        pre[i + 1] = pre[i] + usize::from(m);
    }
    // best[x]: x jobs as busy periods from their first job.
    let mut best = vec![0usize; k + 1];
    for x in 1..=k {
        best[x] = (1..=n.min(x))
            .map(|s| pre[s] + best[x - s])
            .max()
            .unwrap_or(0);
    }
    // tail(t): the most misses among t consecutive jobs ending anywhere in a
    // busy period.
    (0..=n.min(k))
        .map(|t| {
            let tail = (t..=n).map(|s| pre[s] - pre[s - t]).max().unwrap_or(0);
            tail + best[k - t]
        })
        .max()
        .unwrap_or(0)
}

/// The most misses in a row; `None` when unbounded (the first job of a busy
/// period can miss, so busy periods of one job each miss without end). Else
/// a run cannot cross a busy period's start, whose first job meets.
fn longest_miss_run(miss: &[bool]) -> Option<usize> {
    if miss.first() == Some(&true) {
        return None;
    }
    let (mut run, mut longest) = (0usize, 0usize);
    for &m in miss {
        run = if m { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    Some(longest)
}

// GitHub #7564.
/// The slot `t` is dispatched from: its callback, for any of its streams.
fn slot_of(t: &Task) -> &str {
    t.name
        .split_once(STREAM)
        .map_or(&t.name, |(callback, _)| callback)
}

// GitHub #7564.
/// Every callback of a level where two streams share a slot that takes one
/// message per dispatch, refused: the count of passes is not proved there
/// (a job behind can start in a pass where a sibling of the waiting one, not
/// the waiting one, was served). A level whose slots each hold one stream,
/// or whose shared slots burst, is unchanged.
fn shared_slots_refused(core: &Core) -> Core {
    let mut out = core.clone();
    for t in &core.tasks {
        let shared = core
            .tasks
            .iter()
            .any(|o| o.name != t.name && o.level == t.level && slot_of(o) == slot_of(t));
        if !shared
            || core
                .tasks
                .iter()
                .filter(|o| slot_of(o) == slot_of(t))
                .all(|o| o.bursts)
        {
            continue;
        }
        for o in out
            .tasks
            .iter_mut()
            .filter(|o| o.level == t.level && o.refused.is_none())
        {
            o.refused = Some(TaskRefusal::SharedSlotUnproved(slot_of(t).to_string()));
        }
    }
    out
}

// GitHub #7449.
/// What one dispatch runs `t` with: the callback itself for a stream of a
/// subscription, else the task alone.
fn dispatch_of(t: &Task) -> &str {
    match t.name.split_once(STREAM) {
        Some((callback, _)) if t.bursts => callback,
        _ => &t.name,
    }
}

// GitHub #7449.
/// Take the bound from every callback a burst can hold up.
///
/// One dispatch of a subscription runs its callback for every message that
/// waits, and the analysis counts one per stream. That holds while each
/// stream's response, from its nominal release, is below its period: take
/// the first instant at which two messages of one stream wait together. Until
/// then every bound here holds, so the earlier message was done before a
/// period after its nominal release, and the later one is not released
/// before then. Strictly below: a message done just as the next arrives lets
/// the same dispatch take the next at once, since the drain looks at the
/// queue again after each callback (rlm `RlmProofs.Rta.no_two_waiting`).
///
/// Where it fails, no callback of the level has a bound: the burst runs ahead
/// of more urgent ones, and the bounds of the others rest on the same count.
/// Alone on its level a subscription with one publisher only delays itself,
/// message by message, as the analysis counts it. Behind the executor's server a burst also runs
/// past the budget, so every less urgent level is held up too.
fn bursts_leave_no_bound(core: &Core, verdicts: &mut [Verdict]) {
    let known = responses(verdicts);
    // The level, whether the levels below it are held up too, why, and whether
    // that only follows from another missing fact: a verdict that has no bound
    // already names the fact itself.
    let mut held: Vec<(usize, bool, String, bool)> = Vec::new();
    let mut rests: Vec<(usize, Evidence, Option<Weakest>)> = Vec::new();
    for t in core.tasks.iter().filter(|t| t.bursts) {
        let shared = core
            .tasks
            .iter()
            .any(|o| o.level == t.level && o.name != t.name);
        let over_budget = matches!(t.service, Service::ExecutorServer { .. });
        if !shared && !over_budget {
            continue;
        }
        let name = shown_callback(&t.name);
        let (why, follows) = match t.arrival {
            None => (
                format!("no least spacing of its messages is known for {name}"),
                true,
            ),
            Some(a) => {
                // Judged against its period, whatever deadline it states, and
                // strictly: one done as the next message arrives is a burst.
                let v = verdict_of(
                    core,
                    &Task {
                        d_us: Some(a.period_us.saturating_sub(1)),
                        miss: None,
                        ..t.clone()
                    },
                    &known,
                );
                match v.outcome {
                    Outcome::Meets { .. } => {
                        rests.push((t.level, v.evidence, v.weakest));
                        continue;
                    }
                    Outcome::Misses { r_us: Some(r), .. } => (
                        format!(
                            "the response time of {name} can reach {r} µs, not below its period of {} µs",
                            a.period_us
                        ),
                        false,
                    ),
                    _ => (format!("the response time of {name} has no bound"), true),
                }
            }
        };
        held.push((t.level, over_budget, why, follows));
    }
    for (t, v) in core.tasks.iter().zip(verdicts) {
        let mine = |level: &usize| *level == t.level;
        for (_, evidence, weakest) in rests.iter().filter(|(l, ..)| mine(l)) {
            if *evidence < v.evidence {
                v.evidence = *evidence;
                v.weakest = weakest.clone();
            }
        }
        let has_none = matches!(
            v.outcome,
            Outcome::Unbounded { .. } | Outcome::Refused { .. }
        );
        let whys: Vec<&str> = held
            .iter()
            .filter(|(l, below, ..)| mine(l) || (*below && t.level > *l))
            .filter(|(.., follows)| !(has_none && *follows))
            .map(|(_, _, why, _)| why.as_str())
            .collect();
        if whys.is_empty() {
            continue;
        }
        let g = gap(
            "message-burst",
            &format!(
                "several messages of one subscription can wait together, and one dispatch \
                 runs its callback for all of them before anything else of its level: {}",
                whys.join("; ")
            ),
        );
        match &mut v.outcome {
            Outcome::Unbounded { missing } => missing.push(g.clone()),
            Outcome::Refused { also_missing, .. } => also_missing.push(g.clone()),
            // Late without the burst, so late with it: still a miss, by no
            // known length.
            Outcome::Misses { r_us, why } => {
                *r_us = None;
                why.push_str("; ");
                why.push_str(&g.reason);
            }
            Outcome::Meets { .. } | Outcome::MeetsWeaklyHard { .. } => {
                v.outcome = Outcome::Unbounded {
                    missing: vec![g.clone()],
                };
            }
        }
        v.gaps.push(g);
    }
}

// GitHub #7428.
/// The most rounds [`analyse`] refines the members' bounds in.
const MEMBER_ROUNDS: usize = 3;

/// The response bound of each callback that has one, by name.
type Responses = std::collections::BTreeMap<String, Response>;

/// A callback's response bound, and what it rests on: a bound that uses it is
/// no stronger.
#[derive(Clone, Debug, PartialEq)]
struct Response {
    us: u64,
    evidence: Evidence,
    weakest: Option<Weakest>,
}

fn responses(verdicts: &[Verdict]) -> Responses {
    verdicts
        .iter()
        .filter_map(|v| {
            let r = match v.outcome {
                Outcome::Meets { r_us } | Outcome::MeetsWeaklyHard { r_us, .. } => r_us,
                Outcome::Misses { r_us, .. } => r_us?,
                _ => return None,
            };
            let r = Response {
                us: r,
                evidence: v.evidence,
                weakest: v.weakest.clone(),
            };
            Some((v.callback.clone(), r))
        })
        .collect()
}

/// `known`: the bounds an earlier round gave, empty in the first.
fn verdict_of(core: &Core, me: &Task, known: &Responses) -> Verdict {
    verdict_and_claim(core, me, known).0
}

/// [`verdict_of`], and the claim its bound makes for the proved check
/// ([`crate::rta_check`]): the terms the plain direct path charged, or why
/// the callback is not checked.
fn verdict_and_claim(core: &Core, me: &Task, known: &Responses) -> (Verdict, Claim) {
    let mut claim = Claim::NotChecked(NOT_CHECKED_NO_BOUND);
    let v = verdict_with_claim(core, me, known, &mut claim);
    (v, claim)
}

fn verdict_with_claim(core: &Core, me: &Task, known: &Responses, claim: &mut Claim) -> Verdict {
    let mut gaps = Vec::new();
    let ov = &core.overheads;
    let unstated = ov.unstated_costs();
    if !unstated.is_empty() {
        gaps.push(Gap {
            dim: "kernel-overhead",
            reason: format!(
                "the board's timing profile states no {}, so those kernel overheads are not \
                 in the bound",
                unstated
                    .iter()
                    .map(|k| format!("`{k}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        });
    }
    if core.spans_cores {
        gaps.push(gap(
            "kernel-overhead",
            "a release from another core costs an inter-processor interrupt, which the bound \
             does not charge",
        ));
        gaps.push(gap("core-interference", CORE_INTERFERENCE));
    }
    // Every job counted: release, decision, switch in. A job of a more
    // urgent level adds the preemption it causes.
    let os = ov.per_job();
    let preemption = ov.per_preemption();
    let backend: &[BackendTask] = match &core.backend {
        Some(b) => b,
        None => {
            gaps.push(gap(
                "rmw-backend",
                core.backend_unstated
                    .as_deref()
                    .unwrap_or("the RMW backend's own work is not stated"),
            ));
            &[]
        }
    };
    match &core.pass_facts {
        None => gaps.push(gap(
            "pass-facts",
            "whether an arrival waits one more pass of its level is not stated for every \
             callback (logical execution time, a narrow or gated trigger)",
        )),
        Some(levels) => {
            if let Some(why) = levels.get(&me.level) {
                gaps.push(gap("pass-facts", why));
            }
        }
    }
    if core.slot_rmw_unstated {
        gaps.push(gap(
            "slot-rmw",
            "the image's RMW is not known here, so whether its slots make an arrival \
             wait one more pass (XRCE, uORB) is not stated",
        ));
    }
    if core.tasks.iter().any(|t| t.suspension.is_none()) {
        gaps.push(gap(
            "self-suspension",
            "whether every callback waits mid-run (a synchronous call, a blocking read) \
             is not stated (`suspension` beside each path's execution-time bound), so a \
             wait is not in the bound",
        ));
    }
    if core.overheads.tick.is_none() && core.tasks.iter().any(|t| t.tick_released) {
        gaps.push(gap(
            "tick",
            "the board's timing profile states no kernel tick, so a timer release's rounding \
             to the tick (up to one tick of release jitter) is not in the bound",
        ));
    }
    // GitHub #6894: a stated tick handler with no tick period was charged
    // nothing and named nothing. A kernel with no periodic tick interrupt
    // states `tick_handler_us = 0`.
    if core.overheads.tick.is_none() && ov.tick_cost() > 0 {
        gaps.push(gap(
            "tick",
            "the board's timing profile states a tick handler but no kernel tick period \
             (`tick_us`), so the handler's interference is not in the bound; a kernel with \
             no periodic tick interrupt states `tick_handler_us = 0`",
        ));
    }
    let irqs: &[IrqSource] = match &core.interrupts {
        Some(i) => i,
        None => {
            gaps.push(gap(
                "interrupts",
                "the board's timing profile states no interrupt sources (`interrupts`), so \
                 their interference is not in the bound",
            ));
            &[]
        }
    };
    if core.rmw_locks.is_none() {
        gaps.push(gap(
            "rmw-locks",
            "the locks inside the RMW library are not stated, so blocking through them \
             (priority inversion) is not in the bound",
        ));
    }
    let order = core
        .level_order
        .get(me.level)
        .copied()
        .unwrap_or(LevelOrder::FixedPriority);
    // A callback whose release is already unbounded has no R, but every fact
    // the rest of the analysis can name about it is still its own: its locks,
    // its suspension, its interferers. So the checks below still run: every
    // missing fact is collected, so the verdict names all of them, and a
    // refusal wins over them, because stating them would not give a bound
    // (GitHub #6705, #6711).
    let mut missing: Vec<Gap> = me.unbounded.iter().cloned().collect();
    // GitHub #7443 -- a gap too, so a reader keyed on the dim still sees it.
    for why in &core.pass_unbounded {
        gaps.push(gap("pass-facts", why));
        missing.push(gap("pass-facts", why));
    }
    let verdict = |outcome: Outcome, rule: &'static str, gaps: Vec<Gap>| Verdict {
        callback: me.name.clone(),
        rule,
        outcome,
        evidence: me.evidence,
        gaps,
        findings: Vec::new(),
        runs: Vec::new(),
        weakest: None,
    };
    let refused = |r: Refusal, rule: &'static str, gaps: Vec<Gap>| {
        verdict(
            Outcome::Refused {
                construct: r.construct,
                rule: r.rule,
                also_missing: Vec::new(),
            },
            rule,
            gaps,
        )
    };
    if let Some(why) = &me.refused {
        return refused(why.refusal(&me.name), why.verdict_rule(), gaps);
    }
    if order == LevelOrder::Edf {
        let r = Refusal {
            construct: "a level ordered by earliest deadline".into(),
            rule: "the level analysis covers fixed-priority levels only",
        };
        return refused(r, "S7.R3", gaps);
    }
    let own_c = match effective_c(me) {
        Ok(c) => c,
        Err(r) => {
            gaps.push(gap("self-suspension", &r.construct));
            return refused(r, "S7.R5", gaps);
        }
    };
    // Its own stated values first: an invalid one is refused whatever else
    // is missing, since stating the rest would not give a bound.
    if me.arrival.is_some_and(|a| a.period_us == 0) {
        let r = invalid(format!("the period of `{}`", me.name), PERIOD_BACKSTOP_RULE);
        return refused(r, "S7.R5", gaps);
    }
    if let Service::KernelServer { q, p } | Service::ExecutorServer { q, p } = me.service
        && let Some(what) = bad_budget(q, p)
    {
        let r = invalid(format!("{what} of `{}`", me.name), BUDGET_RULE);
        return refused(r, "S7.R5", gaps);
    }
    if own_c.is_none() {
        missing.push(unstated_c(me));
    }
    if me.d_us.is_none() {
        missing.push(gap(
            "relative-deadline",
            &format!("`{}` states no deadline (D)", me.name),
        ));
    }
    if me.arrival.is_none() && me.service == Service::Direct && me.unbounded.is_none() {
        missing.push(gap("release", &format!("`{}` states no release", me.name)));
    }
    let (c, d) = (own_c.unwrap_or(0), me.d_us.unwrap_or(0));

    // Every other callback's load, by its relation to `me`.
    let mut evidence = me.evidence;
    // GitHub #6761 -- and what the weakest of it came from; the callback's
    // own C is `None`.
    let mut weakest: Option<Weakest> = None;
    let mut weaken = |evidence: &mut Evidence, e: Evidence, from: &dyn Fn() -> Weakest| {
        if e < *evidence {
            *evidence = e;
            weakest = Some(from());
        }
    };
    let mut before = Vec::new(); // interferes before `me` starts
    let mut preempt = Vec::new(); // and after it starts
    // For the proved check: whether each of `before` waits mid-run, and for
    // each of `preempt` the index in `before` of the same load, so a load is
    // matched by identity, never by value.
    let mut before_suspends: Vec<Option<bool>> = Vec::new();
    // And whether each of `before` is released by a fact of this image's own
    // configuration (format 5's `releases`, 241's ruling of 2026-12-26).
    let mut before_proved: Vec<ReleaseBasis> = Vec::new();
    let mut preempt_of: Vec<usize> = Vec::new();
    // Whether a callback that may block `me` waits mid-run.
    let mut blocker_suspends: Option<bool> = Some(false);
    let mut blocking = 0u64;
    // GitHub #7428 -- the same for a callback that waits for the rest of a
    // pass, whose own level is charged per pass: `before` and `blocking`
    // without its level's callbacks, and those.
    let mut outside = Vec::new();
    let mut blocking_outside = 0u64;
    let mut members = Vec::new();
    // GitHub #7449 -- a started dispatch of a subscription that several
    // publishers feed can take a message of each, so its streams block
    // together.
    let mut own_blocking: std::collections::BTreeMap<&str, u64> = Default::default();
    for o in core.tasks.iter().filter(|o| o.name != me.name) {
        let more_urgent_level = o.level < me.level;
        let same_level = o.level == me.level;
        let ahead = more_urgent_level || (same_level && o.rank <= me.rank);
        let blocks = (same_level && o.rank > me.rank)
            || (me.np_with.contains(&o.name) && o.level > me.level);
        if !ahead && !blocks {
            continue;
        }
        // Its C with its suspension counted: an interferer that waits with
        // no bound leaves no bound here either.
        let oc = match effective_c(o) {
            Ok(c) => c.unwrap_or(0),
            Err(r) => {
                gaps.push(gap("self-suspension", &r.construct));
                return refused(r, "S7.R5", gaps);
            }
        };
        // GitHub #6942: and the hand-offs it pays when it blocks on a lock.
        let charge = own_handoffs(core, &o.name, o.level)
            + if more_urgent_level {
                os + preemption
            } else {
                os
            };
        let load = match load_of(o, charge) {
            Ok(l) => l,
            Err(Stop::Missing(g)) => {
                missing.push(g);
                continue;
            }
            Err(Stop::Refused(r)) => return refused(r, "S7.R5", gaps),
        };
        weaken(&mut evidence, o.evidence, &|| Weakest::Term {
            what: shown_callback(&o.name),
        });
        if same_level {
            members.push(Member {
                c: oc + charge,
                ahead,
                period_us: o
                    .arrival
                    .filter(|_| o.service == Service::Direct)
                    .map(|a| a.period_us),
                response_us: known.get(&o.name).map(|r| r.us),
                releases: load.arrival,
            });
        }
        if blocks {
            blocker_suspends = match (blocker_suspends, suspends_of(o)) {
                (None, _) | (_, None) => None,
                (Some(a), Some(b)) => Some(a || b),
            };
            // One started job, of at most its full C (a served one too).
            if same_level {
                let run = own_blocking.entry(dispatch_of(o)).or_default();
                *run += oc + charge;
            } else {
                blocking = blocking.max(oc + charge);
                blocking_outside = blocking_outside.max(oc + charge);
            }
        } else {
            before_suspends.push(suspends_of(o));
            before_proved.push(ReleaseBasis::of(o));
            before.push(load.clone());
            if more_urgent_level {
                outside.push(load.clone());
                preempt_of.push(before.len() - 1);
                preempt.push(load);
            }
        }
    }
    blocking = own_blocking.into_values().fold(blocking, u64::max);
    let mut backend_runs: Vec<String> = Vec::new();
    for b in backend.iter().filter(|b| b.level <= me.level) {
        if b.arrival.period_us == 0 {
            return refused(
                invalid(
                    format!("the period of backend task `{}`", b.name),
                    PERIOD_BACKSTOP_RULE,
                ),
                "S7.R5",
                gaps,
            );
        }
        weaken(&mut evidence, b.evidence, &|| b.source.clone());
        if let Some(run) = &b.run {
            backend_runs.push(run.clone());
        }
        let load = Load {
            c: b.c_us + os + preemption + own_handoffs(core, &b.name, b.level),
            arrival: b.arrival,
            carry_in: 0,
        };
        before_suspends.push(Some(false));
        // Per-message work arrives with the image's messages, at a rate
        // nothing in the image bounds.
        before_proved.push(if b.periodic {
            ReleaseBasis::Proved
        } else {
            ReleaseBasis::Unproved
        });
        before.push(load.clone());
        outside.push(load.clone());
        preempt_of.push(before.len() - 1);
        preempt.push(load);
    }
    // Interrupt handlers: above every level, before κ starts and while it
    // runs. Each costs its entry and exit, not a release: a handler is not a
    // scheduled job.
    let entry_exit = us(&ov.interrupt);
    for i in irqs {
        let arrival = match i.arrival {
            Some(a) if a.period_us > 0 => a,
            Some(_) => {
                let r = invalid(
                    format!("the minimum inter-arrival time of interrupt `{}`", i.name),
                    PERIOD_RULE,
                );
                gaps.push(gap("interrupts", &r.construct));
                return refused(r, "S7.R5", gaps);
            }
            None => {
                let g = gap(
                    "interrupts",
                    &format!(
                        "interrupt `{}` states no rate, so its interference has no bound",
                        i.name
                    ),
                );
                gaps.push(g.clone());
                missing.push(g);
                continue;
            }
        };
        weaken(&mut evidence, i.evidence, &|| Weakest::Term {
            what: format!("interrupt `{}`", i.name),
        });
        let load = Load {
            c: i.c_us + entry_exit,
            arrival,
            carry_in: 0,
        };
        before_suspends.push(Some(false));
        // An interrupt's stated rate is the outside world's until the board
        // states how the image paces or enforces it, which it cannot yet.
        before_proved.push(ReleaseBasis::Unproved);
        before.push(load.clone());
        outside.push(load.clone());
        preempt_of.push(before.len() - 1);
        preempt.push(load);
    }
    // The tick handler: an interrupt at the tick period.
    if let Some((c, arrival)) = ov.tick_load() {
        let load = Load {
            c,
            arrival,
            carry_in: 0,
        };
        before_suspends.push(Some(false));
        // The image's own timer drives it.
        before_proved.push(ReleaseBasis::Proved);
        before.push(load.clone());
        outside.push(load.clone());
        preempt_of.push(before.len() - 1);
        preempt.push(load);
    }
    // GitHub #6832 -- the passes the executor's wake sources run with
    // nothing released (RFC-0150 P-wake): each firing is one more job of the
    // level it wakes, on top of the passes releases cause. An executor that
    // cannot name a wake refuses the verdict, but only once every other fact
    // is read, so the verdict lists what else is unstated under it (GitHub
    // #6820).
    //
    // Every refusal from here on waits the same way: the first found (the
    // wake's, when it refuses) is the verdict's, and every later refusal and
    // every missing fact is listed under it, so no refusal hides another or
    // a fact the user can state.
    let mut deferred: Vec<(Refusal, &'static str)> = Vec::new();
    let wake_runs = match wake::pass_wake_loads(core, me, os, preemption) {
        Ok(w) => {
            for l in w.loads {
                let load = Load {
                    c: l.c,
                    arrival: l.arrival,
                    carry_in: 0,
                };
                before_suspends.push(Some(false));
                before_proved.push(l.proved);
                before.push(load.clone());
                outside.push(load.clone());
                if l.preempts {
                    preempt_of.push(before.len() - 1);
                    preempt.push(load);
                }
            }
            for g in w.missing {
                if !gaps.contains(&g) {
                    gaps.push(g.clone());
                }
                missing.push(g);
            }
            w.runs
        }
        Err(r) => {
            deferred.push((r, "S7.R1"));
            Vec::new()
        }
    };

    // GitHub #6820 -- R3 as re-ruled by 142: each tail piece of κ's level or
    // a more urgent one is a job of its level, at its own source's rate, and
    // a pass's own work is charged once per wake of its level.
    let mut tail_runs = Vec::new();
    // GitHub #6820 (142's ruling of 2026-12-19): what κ's own job releases runs in the same
    // hold after it, so it is κ's own demand on its later jobs, never a load
    // with κ's own R as its jitter, which ratcheted each round.
    let mut own = 0u64;
    // GitHub #7796 -- the head of the pass κ's own release wakes (the
    // contract-monitor check) runs before each of κ's jobs: its own cost.
    let mut head = 0u64;
    // Whether the executor does work of its own after a pass's callbacks
    // that this bound charges: rlm's `tail` premise.
    let mut tail_work = tail::one_tail(core, me.level) > 0;
    // Every load from here on is pass work riding a release (a tick, a
    // piece, a pass's own work): each job of it is a tail, for the proved
    // check's format 4.
    let tail_from = before.len();
    for loads in [
        tail::piece_loads(core, me, os, preemption),
        tail::pass_overhead_loads(core, me),
    ] {
        match loads {
            Ok(l) => {
                if let Some(e) = l.evidence {
                    evidence = evidence.min(e);
                }
                tail_work |= !l.before.is_empty()
                    || !l.rides.is_empty()
                    || !l.preempt.is_empty()
                    || l.own > 0
                    || l.head > 0;
                outside.extend(l.before.iter().cloned());
                let base = before.len();
                before_suspends.extend(std::iter::repeat_n(
                    Some(false),
                    l.before.len() + l.rides.len(),
                ));
                before_proved.extend(l.before_proved);
                before_proved.extend(l.rides_proved);
                before.extend(l.before);
                before.extend(l.rides);
                preempt_of.extend(l.preempt_of.iter().map(|k| base + k));
                preempt.extend(l.preempt);
                for g in l.gaps {
                    if !gaps.contains(&g) {
                        gaps.push(g);
                    }
                }
                missing.extend(l.missing);
                tail_runs.extend(l.runs);
                own = own.saturating_add(l.own);
                head = head.saturating_add(l.head);
            }
            Err(r) => {
                match r.rule {
                    PERIOD_RULE | PERIOD_BACKSTOP_RULE => {}
                    _ => gaps.push(gap("self-suspension", &r.construct)),
                }
                deferred.push((r, "S7.R5"));
            }
        }
    }
    // GitHub #7796.
    let c = c.saturating_add(head);

    // GitHub #6820 -- the pass tail of a less urgent level holds the
    // executor's lock: one piece joins the run-to-completion term, a hold that
    // can last the whole tail is added to it, as an RMW lock's is (a plain
    // mutex: the waiter can lose the lock at a release).
    match tail::pass_tail_blocking(core, me) {
        Ok(None) => {}
        Ok(Some(charge)) => {
            tail_work = true;
            if let Some(e) = charge.evidence {
                weaken(&mut evidence, e, &|| Weakest::Term {
                    what: "a less urgent level's pass tail".to_string(),
                });
            }
            for b in [&mut blocking, &mut blocking_outside] {
                if charge.added {
                    *b += charge.us;
                } else {
                    *b = (*b).max(charge.us);
                }
            }
            for g in charge.gaps {
                if !gaps.contains(&g) {
                    gaps.push(g);
                }
            }
            tail_runs.extend(charge.runs);
        }
        Err(tail::TailStop::Missing(gs)) => {
            for g in gs {
                // The lock behaviour and the overheads are premises a reader
                // keys on by dim; an execution time is the verdict's own.
                if g.dim != "execution-time" {
                    gaps.push(g.clone());
                }
                missing.push(g);
            }
        }
        // GitHub #6820 -- an image built for measurement.
        Err(tail::TailStop::Measured(r)) => {
            gaps.push(gap("pass-tail-lock", &r.construct));
            deferred.push((r, "S7.R1"));
        }
        Err(tail::TailStop::Refused(r)) => {
            gaps.push(gap("self-suspension", &r.construct));
            deferred.push((r, "S7.R1"));
        }
    }

    // Blocking through the RMW library's locks.
    match rmw_lock_blocking(core, me) {
        Ok((b, lock_evidence)) => {
            if let Some(e) = lock_evidence {
                weaken(&mut evidence, e, &|| Weakest::Term {
                    what: "an RMW lock's critical section".to_string(),
                });
            }
            blocking += b;
            blocking_outside += b;
        }
        // The dim travels with the gap, so a reader keys on it and never on
        // the reason's text.
        Err((dim, Stop::Missing(g))) => {
            gaps.push(Gap { dim, ..g.clone() });
            missing.push(g);
        }
        Err((dim, Stop::Refused(r))) => {
            gaps.push(gap(dim, &r.construct));
            deferred.push((r, "S7.R1"));
        }
    }

    // GitHub #7428 -- a release can wait for the rest of the pass it comes in.
    let level = OwnLevel {
        members,
        tail: tail::one_tail(core, me.level),
        blocking: blocking_outside,
        outside,
    };
    // GitHub #7449 -- another stream of the same subscription can have used the
    // slot in the running pass, whatever this one's own spacing.
    let a_stream = core
        .tasks
        .iter()
        .any(|o| o.name != me.name && dispatch_of(o) == dispatch_of(me));
    let waits =
        level.is_shared() && (me.extra_pass || a_stream || level.reruns(me.arrival, c + os + own));
    // Its count rests on its members' own bounds ([`Member::within`]), so on
    // what those rest on, which may be in none of its own terms.
    if waits {
        for o in core.tasks.iter().filter(|o| o.level == me.level) {
            if let Some(r) = known.get(&o.name).filter(|_| o.name != me.name) {
                weaken(&mut evidence, r.evidence, &|| {
                    r.weakest.clone().unwrap_or_else(|| Weakest::Term {
                        what: shown_callback(&o.name),
                    })
                });
            }
        }
    }
    // Behind the kernel's server the wait has no rule, so it is refused, and
    // for an arrival also when the callback is alone on its level: the end of
    // the pass it waits for spends the server's supply. A timer alone there
    // keeps the bound it has: it waits for no other callback.
    let served_wait = waits || (me.extra_pass && !me.tick_released);
    if served_wait && matches!(me.service, Service::KernelServer { .. }) {
        let r = Refusal {
            construct: "a callback behind the kernel's server that waits one more pass".into(),
            rule: "the kernel server's bound assumes a job starts within its supply",
        };
        deferred.push((r, "S7.R5"));
    }
    missing.sort();
    missing.dedup();
    if !deferred.is_empty() {
        // GitHub #6820 -- the refusal found first is the verdict's; every
        // other refusal (as a `refusal` fact naming its construct and rule)
        // and every missing fact follow under it, each kept as a gap so a
        // reader keyed on its dim still sees it.
        let mut rest = deferred.into_iter();
        let (first, rule) = rest.next().expect("non-empty");
        let mut also: Vec<Gap> = rest
            .map(|(r, _)| gap("refusal", &format!("{}: {}", r.construct, r.rule)))
            .collect();
        also.extend(missing);
        for g in &also {
            if !gaps.contains(g) {
                gaps.push(g.clone());
            }
        }
        return verdict(
            Outcome::Refused {
                construct: first.construct,
                rule: first.rule,
                also_missing: also,
            },
            rule,
            gaps,
        );
    }
    if !missing.is_empty() {
        return verdict(Outcome::Unbounded { missing }, "S7.R5", gaps);
    }
    // Its own release jitter, on every path: R is measured from the nominal
    // release, as S7.R1 measures it.
    let jitter = me.arrival.map_or(0, |a| a.jitter_us);

    let (rule, outcome) = match me.service {
        Service::Direct => (
            "S7.R1",
            match if waits {
                // GitHub #7428 -- the waiting path is not mapped to rlm yet.
                *claim = Claim::NotChecked(NOT_CHECKED_WAITING);
                level.waiting_jobs(me.arrival.unwrap(), c + os, own, &preempt)
            } else {
                busy_period_found(
                    me.arrival.unwrap(),
                    c + os,
                    own,
                    blocking,
                    &before,
                    &preempt,
                )
                .map(|(per_job, found)| {
                    *claim = direct_claim(DirectTerms {
                        me,
                        c: c + os,
                        own,
                        before: &before,
                        tail_from,
                        before_suspends: &before_suspends,
                        before_proved: &before_proved,
                        preempt_of: &preempt_of,
                        preempt_len: preempt.len(),
                        blocker_suspends,
                        tail: tail_work,
                        locks: rmw_locks_unaccounted(core),
                        found,
                        r: per_job.iter().copied().max().unwrap_or(0),
                    });
                    per_job
                })
            } {
                Ok(per_job) => misses_tolerated(&per_job, d, me),
                Err(o) => o,
            },
        ),
        Service::KernelServer { q, p } => ("S7.R2", {
            *claim = Claim::NotChecked(NOT_CHECKED_KERNEL_SERVER);
            kernel_server(c, d, q, p, os, jitter, blocking, &before, &preempt)
        }),
        Service::ExecutorServer { q, p } => ("S7.R2b", {
            *claim = Claim::NotChecked(NOT_CHECKED_EXECUTOR_SERVER);
            executor_server(
                c,
                d,
                q,
                p,
                os,
                jitter,
                me.arrival.map(|a| a.period_us),
                waits.then_some(&level),
                blocking,
                &before,
                &preempt,
            )
        }),
    };
    let mut runs = ov.runs();
    runs.extend(tail_runs);
    runs.extend(wake_runs);
    runs.extend(backend_runs);
    runs.sort();
    runs.dedup();
    Verdict {
        callback: me.name.clone(),
        rule,
        outcome,
        evidence,
        gaps,
        findings: Vec::new(),
        runs,
        weakest,
    }
}

// GitHub #6307. Nothing lists a target's shared resources yet, so the reason
// names the channels every multi-core target may have.
/// What one core's analysis leaves out on an image with several.
const CORE_INTERFERENCE: &str = "the other cores slow this one down through the hardware they \
     share (caches, buses, the memory controller, DMA), which is not bounded: the bound charges \
     nothing for it, and an execution time measured with the other cores idle is optimistic";

fn gap(dim: &'static str, reason: &str) -> Gap {
    Gap {
        dim,
        reason: reason.to_string(),
    }
}

/// The level a lock holder runs at: a callback's level, or a backend task's.
// GitHub #6942.
/// What a job of `holder` (at `level`) spends per release in lock hand-offs
/// of its own: each time it blocks on a lock a less urgent holder took, the
/// holder's resume and its own resume ([`Overheads::per_handoff`]). That
/// time is charged to its blocking, and it is also processor time inside
/// the window of every level below it, the holder's included, so it is part
/// of the job's load there. Counted as its blocking term counts it: once
/// per lock under inheritance, or with no protocol stated, and once in all
/// for its ceiling (and MrsP) locks.
fn own_handoffs(core: &Core, holder: &str, level: usize) -> u64 {
    let Some(locks) = &core.rmw_locks else {
        return 0;
    };
    let (mut ceiling, mut other) = (false, 0u64);
    for lock in locks {
        let takes = lock.users.iter().any(|u| u.holder == holder);
        let lower = lock
            .users
            .iter()
            .any(|u| holder_level(core, &u.holder).is_some_and(|l| l > level));
        if !(takes && lower) {
            continue;
        }
        match lock.protocol {
            // #6327: MrsP's local part blocks as a ceiling does.
            Some(LockProtocol::Ceiling | LockProtocol::MrsP) => ceiling = true,
            // A SameLevel lock with a less urgent holder is a false claim,
            // refused where it blocks; charged here per lock, the safe side.
            Some(LockProtocol::Inheritance | LockProtocol::SameLevel) | None => other += 1,
        }
    }
    (other + u64::from(ceiling)) * core.overheads.per_handoff()
}

fn holder_level(core: &Core, holder: &str) -> Option<usize> {
    core.tasks
        .iter()
        .find(|t| t.name == holder)
        .map(|t| t.level)
        .or_else(|| {
            core.backend
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .find(|b| b.name == holder)
                .map(|b| b.level)
        })
}

/// Why a lock held across a socket write is refused.
const IO_LOCK_RULE: &str = "a critical section's length is bounded only when it does not rest on \
                            the network";

/// Why a holder whose critical section is longer than its own C is refused.
const SECTION_WITHIN_C_RULE: &str = "a critical section is part of its holder's execution, so it \
                                     is no longer than the holder's C";

/// A holder's C, its suspension counted: a callback's, or the longest of the
/// backend task's streams of that name. `None` when nothing states one.
fn holder_c(core: &Core, holder: &str) -> Option<u64> {
    if let Some(t) = core.tasks.iter().find(|t| t.name == holder) {
        return effective_c(t).ok().flatten();
    }
    core.backend
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .filter(|b| b.name == holder)
        .map(|b| b.c_us)
        .max()
}

/// Why a lock a holder nests another RMW lock under is refused.
const NESTED_LOCK_RULE: &str = "blocking through a lock is charged as its own critical sections \
                                only when no holder waits on another lock inside one";

/// A class holder's section, no longer than the member's own C: the class
/// states one section for every member, and a member cannot hold a lock
/// longer than it runs.
fn section_within_c(cs_us: u64, t: &Task) -> u64 {
    match effective_c(t) {
        Ok(Some(c)) => cs_us.min(c),
        _ => cs_us,
    }
}

/// S7.R1's blocking through the RMW library's locks, for `me`.
///
/// A lock can block `me` only when a holder at `me`'s level or more urgent
/// takes it (its ceiling reaches `me`; under inheritance, the push-through
/// case) and a holder of a less urgent level takes it too. A less urgent
/// member of `me`'s own level is already one full blocking job, so only less
/// urgent LEVELS count here. Under a ceiling protocol (and MrsP, locally)
/// `me` is blocked once in all, by the longest such critical section; under
/// inheritance once per lock, by each lock's longest. Each charged section
/// adds one hand-off's kernel cost ([`Overheads::per_handoff`]). The two are
/// added to the run-to-completion blocking rather than maxed with it: a plain
/// RMW mutex is not realized by the stack resource policy, so both can be in
/// progress when `me` arrives.
/// A lock with no stated protocol allows unbounded inversion: no bound. A
/// lock stated `SameLevel` that a less urgent level takes is an invalid fact,
/// refused naming that holder. A holder on another core is refused unless the
/// lock is MrsP. There it is expected, and what is refused is the spin it can
/// cause `me`: no rule charges it yet, and no fact can state it.
///
/// GitHub #6456: a lock whose critical section contains a socket write
/// (`io`) bounds nothing, so it refuses with the dim `rmw-lock-io` both a
/// holder (its own C rests on the network) and a callback it can block, from
/// a less urgent level or, under MrsP, from another core.
/// A holder's stated section longer than its own C is a contradiction, and
/// refuses. A charged lock's sections bound the blocking only when no holder
/// takes another RMW lock inside one ([`RmwLock::nests`]); a ceiling
/// protocol rules the chain out, so on a core whose every lock is under one
/// the premise is not needed. Stated nesting refuses, an unstated premise is
/// a missing `rmw-locks` fact. Returns the blocking and the weakest evidence of the locks it
/// charged; a refusal carries its dim.
fn rmw_lock_blocking(
    core: &Core,
    me: &Task,
) -> Result<(u64, Option<Evidence>), (&'static str, Stop)> {
    let Some(locks) = &core.rmw_locks else {
        return Ok((0, None));
    };
    if let Some(lock) = locks
        .iter()
        .find(|l| l.io && l.users.iter().any(|u| u.holder == me.name))
    {
        return Err((
            "rmw-lock-io",
            Stop::Refused(Refusal {
                construct: format!(
                    "`{}` holding RMW lock `{}` across a socket write, so its own execution \
                     time rests on the network",
                    me.name, lock.name
                ),
                rule: IO_LOCK_RULE,
            }),
        ));
    }
    let handoff = core.overheads.per_handoff();
    // GitHub #6884: with nesting, `me` can wait on a lock for a holder that
    // waits on another lock no holder at `me`'s level takes, so the second
    // section is in no term. A ceiling protocol (immediate or original, or
    // SRP) never lets a job wait inside a section, so a core whose every
    // lock is under one needs no premise; a mix does, since a ceiling lock's
    // holder can wait on an inheritance lock inside its section.
    let all_ceiling = locks
        .iter()
        .all(|l| l.protocol == Some(LockProtocol::Ceiling));
    let mut ceiling_max = 0u64;
    let mut inherit_sum = 0u64;
    let mut charged: Vec<Evidence> = Vec::new();
    for lock in locks {
        let mrsp = lock.protocol == Some(LockProtocol::MrsP);
        let mut reaches = false;
        let mut lower_cs = 0u64;
        // A less urgent holder, whatever its stated section: under an io lock
        // the stated length bounds nothing, so its existence is what blocks.
        let mut lower_holder: Option<&str> = None;
        let mut remote: Vec<&str> = Vec::new();
        for u in &lock.users {
            let Some(level) = holder_level(core, &u.holder) else {
                if mrsp {
                    remote.push(&u.holder);
                    continue;
                }
                return Err((
                    "rmw-locks",
                    Stop::Refused(invalid(
                        format!("RMW lock `{}`'s holder `{}`", lock.name, u.holder),
                        "a lock's holder is a callback or backend task on its core",
                    )),
                ));
            };
            // GitHub #6883: one of the two facts is wrong, and a C stated too
            // small under-charges every verdict the holder interferes with.
            if let Some(c) = holder_c(core, &u.holder)
                && u.cs_us > c
            {
                return Err((
                    "rmw-locks",
                    Stop::Refused(invalid(
                        format!(
                            "RMW lock `{}`'s critical section of {} µs in `{}`, whose C is {c} µs",
                            lock.name, u.cs_us, u.holder
                        ),
                        SECTION_WITHIN_C_RULE,
                    )),
                ));
            }
            if level <= me.level {
                reaches = true;
            } else if lower_holder.is_none() || u.cs_us > lower_cs {
                lower_holder = Some(&u.holder);
                lower_cs = u.cs_us;
            }
        }
        // A spin can delay `me` only when the lock reaches it: a more urgent
        // holder spins at its own priority (interference on `me`), and a less
        // urgent one spins at the ceiling, which stretches the section that
        // blocks `me` only if that ceiling reaches `me`'s level. So "remote
        // holders AND reaches" is every case a spin can delay `me`, and no
        // other.
        if !reaches || (lower_holder.is_none() && remote.is_empty()) {
            continue;
        }
        if lock.io {
            let at = if lower_holder.is_some() {
                "at a less urgent level"
            } else {
                "on another core"
            };
            return Err((
                "rmw-lock-io",
                Stop::Refused(Refusal {
                    construct: format!(
                        "RMW lock `{}` held across a socket write {at}, so the blocking it \
                         causes rests on the network",
                        lock.name
                    ),
                    rule: IO_LOCK_RULE,
                }),
            ));
        }
        if !remote.is_empty() {
            return Err((
                "rmw-locks",
                Stop::Refused(Refusal {
                    construct: format!(
                        "RMW lock `{}`, shared under MrsP with {} on another core",
                        lock.name,
                        remote
                            .iter()
                            .map(|h| format!("`{h}`"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                    rule: "the analysis does not charge the spin that waits for a holder on \
                           another core",
                }),
            ));
        }
        let Some(lower_holder) = lower_holder else {
            continue;
        };
        // #6327: a false claim whatever the section's stated length.
        if lock.protocol == Some(LockProtocol::SameLevel) {
            return Err((
                "rmw-locks",
                Stop::Refused(invalid(
                    format!(
                        "RMW lock `{}` states SameLevel, but `{lower_holder}` takes it at a \
                         less urgent level",
                        lock.name
                    ),
                    "every holder of a SameLevel lock runs at one level of one core",
                )),
            ));
        }
        if lower_cs == 0 {
            continue;
        }
        let protocol = match lock.protocol {
            Some(p) => p,
            None => {
                // Merely unstated: `protocol` has no "none" value, so stating
                // it gives a bound (GitHub #6711). Its own dim since #6327:
                // the analysable profile's "no resource with protocol `None`"
                // (RFC-0151 D15).
                return Err((
                    "lock-protocol",
                    Stop::Missing(gap(
                        "lock-protocol",
                        &format!(
                            "RMW lock `{}` is taken at its level and at a less urgent one, and \
                             states no protocol, so the priority inversion it allows has no \
                             bound",
                            lock.name
                        ),
                    )),
                ));
            }
        };
        match lock.nests {
            _ if all_ceiling => {}
            Some(false) => {}
            // No transitive rule yet: stating more would not give a bound.
            Some(true) => {
                return Err((
                    "rmw-locks",
                    Stop::Refused(Refusal {
                        construct: format!(
                            "RMW lock `{}`, under which a holder takes another RMW lock, so the \
                             blocking it causes is transitive",
                            lock.name
                        ),
                        rule: NESTED_LOCK_RULE,
                    }),
                ));
            }
            None => {
                return Err((
                    "rmw-locks",
                    Stop::Missing(gap(
                        "rmw-locks",
                        &format!(
                            "RMW lock `{}` is taken at its level and at a less urgent one, and \
                             does not state whether a holder takes another RMW lock under it \
                             (`nests`), so blocking through a lock it nests is not in the bound",
                            lock.name
                        ),
                    )),
                ));
            }
        }
        match protocol {
            // #6327: MrsP's local part blocks as a ceiling does.
            LockProtocol::Ceiling | LockProtocol::MrsP => ceiling_max = ceiling_max.max(lower_cs),
            // GitHub #6883: blocked once per lock, each time through a
            // hand-off.
            LockProtocol::Inheritance => inherit_sum += lower_cs + handoff,
            // Refused above: its less urgent holder makes the claim false.
            LockProtocol::SameLevel => {}
        }
        charged.push(lock.evidence);
    }
    // GitHub #6883: blocked once in all under a ceiling protocol, so one
    // hand-off. The original ceiling lets a job preempt a holder inside its
    // section and then block on the lock, as inheritance does; an immediate
    // ceiling does not, and there the charge covers the decision the lock's
    // release makes. A section of zero was skipped above, so a positive max
    // is a charged one.
    let ceiling = if ceiling_max > 0 {
        ceiling_max + handoff
    } else {
        0
    };
    Ok((ceiling + inherit_sum, Evidence::weakest(charged)))
}

fn settle(r: u64, d: u64) -> Outcome {
    if r <= d {
        Outcome::Meets { r_us: r }
    } else {
        Outcome::Misses {
            r_us: Some(r),
            why: format!("R = {r} µs exceeds D = {d} µs"),
        }
    }
}

fn never_lets_up() -> Outcome {
    Outcome::Misses {
        r_us: None,
        why: "the work at or above its priority never lets up within the analysis horizon".into(),
    }
}

// GitHub #7428.
/// Another callback of the level, as one that waits for the rest of a pass
/// meets it.
#[derive(Clone, Debug)]
pub(crate) struct Member {
    /// Its C and what its job costs the kernel.
    pub(crate) c: u64,
    /// Of equal or more urgent rank, so the pass that runs `me` can run it
    /// first.
    pub(crate) ahead: bool,
    /// Its period; `None` when it states no release of its own.
    pub(crate) period_us: Option<u64>,
    /// Its own response bound, from its nominal release, when one is known.
    pub(crate) response_us: Option<u64>,
    /// How its jobs are released, which bounds how many are released in a
    /// window (GitHub #7475).
    pub(crate) releases: Arrival,
}

impl Member {
    /// The most of it that runs in any window of `t`: whole jobs, and one
    /// more that the window cuts. Its job runs between its nominal release
    /// and `response_us` later, and those releases are a period apart, so the
    /// most fits when the first job runs as late as it can and the next as
    /// early (Bertogna and Cirinei 2007). `None` without its period or bound.
    fn within(&self, t: u64) -> Option<u64> {
        let (period, r) = (self.period_us.filter(|p| *p > 0)?, self.response_us?);
        let span = t.saturating_add(r.saturating_sub(self.c));
        let whole = span / period;
        Some(whole.saturating_mul(self.c) + self.c.min(span % period))
    }

    /// The most of it that runs before a job of `me` starts, `t` after the
    /// busy period does, when passes end at most `competing` times after the
    /// first in those `t` ([`OwnLevel::competing`], GitHub #7475).
    ///
    /// One of equal or more urgent rank is itself competing: the busy period
    /// starts with none of its jobs waiting, so it runs no more than the jobs
    /// it releases in the window. One behind `me` starts at most once in each
    /// pass, so at most `competing + 1` times. Either way no more than its
    /// own releases allow ([`Member::within`]).
    fn ahead_of(&self, competing: u64, t: u64) -> u64 {
        let jobs = if self.ahead {
            self.releases.eta(t)
        } else {
            competing.saturating_add(1)
        };
        let most = jobs.saturating_mul(self.c);
        self.within(t).map_or(most, |w| w.min(most))
    }

    /// How many of its jobs are released in a window of `t`.
    fn released_in(&self, t: u64) -> u64 {
        self.releases.eta(t)
    }
}

/// `me`'s own level, as a callback that can wait for the rest of a pass is
/// charged it: the executor runs each entry at most once per pass, so its
/// level is counted by passes, not by rank.
struct OwnLevel {
    members: Vec<Member>,
    /// What the end of one pass costs ([`tail::one_tail`]).
    tail: u64,
    /// Blocking from outside the level.
    blocking: u64,
    /// The load of more urgent levels, the kernel and the RMW, and the
    /// level's own work that no callback of it releases.
    outside: Vec<Load>,
}

impl OwnLevel {
    /// Whether any other callback shares its passes. Alone, a callback waits
    /// for nothing but its own pass's work, which is its own demand.
    fn is_shared(&self) -> bool {
        !self.members.is_empty()
    }

    /// Whether a release of `me` can come in the pass that already ran its
    /// job before it, so that it waits for the next one.
    ///
    /// It cannot when that pass is over before the next release. A job that
    /// did not wait runs in the pass it is released in, or in the next when
    /// that one was already in its tail. So the pass that runs it ends within
    /// `E = B + tail + C + own + tail + every member once + Σ released_by(E)`
    /// of its release. The next release comes at least `T − J` after. With
    /// `E ≤ T − J` no job waits, by induction from the first, whose slot has
    /// not run. `c` is C with the kernel's cost and its own pass's work.
    fn reruns(&self, me: Option<Arrival>, c: u64) -> bool {
        let Some(a) = me else {
            // No release of its own: a served callback.
            return true;
        };
        let gap = a.period_us.saturating_sub(a.jitter_us);
        let base = self
            .members
            .iter()
            .map(|m| m.c)
            .fold(self.blocking, u64::saturating_add)
            .saturating_add(self.tail.saturating_mul(2))
            .saturating_add(c);
        let mut e = base;
        while e <= gap {
            fixed_point_step();
            let next = base.saturating_add(
                self.outside
                    .iter()
                    .map(|l| l.released_by(e))
                    .fold(0, u64::saturating_add),
            );
            if next == e {
                return false;
            }
            e = next;
        }
        true
    }

    /// S7.R1 per job for a callback each of whose releases can wait for the
    /// rest of a pass: R_q for every job q = 1..N of the longest run of its
    /// jobs in which each is released before the one ahead of it is done.
    ///
    /// Before job q starts its own earlier jobs run, a pass's tail ends once
    /// in each pass, which is at most once more than the competing jobs
    /// released in the window, and the members run as
    /// [`Member::ahead_of`] counts them: one of equal or more urgent rank its
    /// releases in the window, one behind at most once more than the jobs
    /// that compete with `me` released in the window (rlm's count,
    /// `RlmProofs.Rta.order_of_passes`). More urgent levels are counted from
    /// the start of their busy period, in which this level does not run, as
    /// [`busy_period_jobs`] counts them.
    ///
    /// GitHub #7475: a member behind used to be charged q + 1 runs, a pass
    /// for each of `me`'s own jobs. Counted from the start of the busy
    /// period, that leaves out the passes before job q's release, which other
    /// jobs of the level drive; nano-ros's simulator saw a member behind
    /// start far more often.
    /// How many passes can end in a window of `t` from the start of the busy
    /// period, less one: the jobs that compete with `me` released in it (its
    /// own, the members' of equal or more urgent rank, and the more urgent
    /// levels'), or twice those of its own level, whichever is fewer.
    ///
    /// A member behind starts only when no more urgent level waits, so each
    /// pass after the first in which one starts is tied to a competing job of
    /// `me`'s own level, by its release or by its finish: rlm's
    /// `RlmProofs.Rta.order_of_passes_min`. A more urgent level's job counts
    /// only in the first form.
    fn competing(&self, me: Arrival, t: u64) -> u64 {
        let own_level = me.eta(t).saturating_add(
            self.members
                .iter()
                .filter(|m| m.ahead)
                .map(|m| m.released_in(t))
                .fold(0, u64::saturating_add),
        );
        let all = own_level.saturating_add(
            self.outside
                .iter()
                .map(|l| l.arrival.eta(t))
                .fold(0, u64::saturating_add),
        );
        all.min(own_level.saturating_mul(2))
    }

    fn waiting_jobs(
        &self,
        me: Arrival,
        c: u64,
        own: u64,
        preempt: &[Load],
    ) -> Result<Vec<u64>, Outcome> {
        if me.period_us == 0 {
            return Err(Outcome::Refused {
                construct: "an invalid fact: its period".into(),
                rule: PERIOD_BACKSTOP_RULE,
                also_missing: Vec::new(),
            });
        }
        let each = c.saturating_add(own).saturating_add(self.tail);
        // GitHub #6923: an overload is answered here, not by iterating to
        // the horizon. A member runs at least at the lower of the two rates
        // that bound it, and one ahead of `me` more than that by a constant
        // (its run in the last pass, or the job its response lets run late),
        // which `carry_in` says is there: at full load that is what keeps
        // the count from closing.
        //
        // GitHub #7475: passes end no more often than the competing releases
        // of `me`'s own level (`competing` counts no more than twice those),
        // so each of those brings a tail; a member behind starts no faster
        // than its own releases nor than those, and the shortest of their
        // periods stands for the second. Both only ever undercount, which
        // this test needs: an overcount would refuse a window that closes.
        let shortest = self
            .members
            .iter()
            .filter(|m| m.ahead)
            .map(|m| m.releases.period_us)
            .fold(me.period_us, u64::min)
            .max(1);
        let mut all: Vec<Load> = self.outside.clone();
        all.push(Load {
            c: each,
            arrival: me,
            carry_in: 0,
        });
        all.extend(self.members.iter().map(|m| {
            if m.ahead {
                Load {
                    c: m.c.saturating_add(self.tail),
                    arrival: m.releases,
                    carry_in: 0,
                }
            } else {
                Load {
                    c: m.c,
                    arrival: Arrival {
                        period_us: m
                            .period_us
                            .filter(|_| m.response_us.is_some())
                            .map_or(shortest, |t| t.max(shortest)),
                        jitter_us: 0,
                    },
                    // The one start more than the competing releases: at
                    // full load it is what keeps the window from closing.
                    carry_in: m.c,
                }
            }
        }));
        if never_closes(self.blocking, &all) {
            return Err(never_lets_up());
        }
        // How long the run can be.
        let mut len = self.blocking + each;
        loop {
            fixed_point_step();
            let jobs = me.eta(len);
            let competing = self.competing(me, len);
            let next = self.blocking
                + jobs.saturating_mul(c + own)
                + (competing + 1).saturating_mul(self.tail)
                + self
                    .members
                    .iter()
                    .map(|m| m.ahead_of(competing, len))
                    .sum::<u64>()
                + self.outside.iter().map(|l| l.in_window(len)).sum::<u64>();
            if next <= len {
                break;
            }
            if next > HORIZON_US {
                return Err(never_lets_up());
            }
            len = next;
        }
        let jobs = me.eta(len).max(1);
        if jobs > MAX_JOBS {
            return Err(never_lets_up());
        }
        let mut per_job = Vec::with_capacity(jobs as usize);
        for q in 0..jobs {
            let ahead = self.blocking + q * (c + own);
            // Its start: the least time all of that and the rest is done by.
            // A pass's tail ends at most once more than the competing jobs
            // released by then, as a member behind starts.
            let mut s = ahead + self.tail;
            loop {
                fixed_point_step();
                let competing = self.competing(me, s + 1);
                let next = ahead
                    + (competing + 1).saturating_mul(self.tail)
                    + self
                        .members
                        .iter()
                        .map(|m| m.ahead_of(competing, s + 1))
                        .sum::<u64>()
                    + self.outside.iter().map(|l| l.released_by(s)).sum::<u64>();
                if next <= s {
                    break;
                }
                if next > HORIZON_US {
                    return Err(never_lets_up());
                }
                s = next;
            }
            let f = finish_after(s, c, preempt)?;
            per_job.push((f + me.jitter_us).saturating_sub(q * me.period_us));
        }
        Ok(per_job)
    }
}

/// The response of a callback of `c` every `t` that can wait for the rest of a
/// pass of its band, with the band's other `members` and, above the band,
/// `above` as `(c, t, carry_in)`: what [`crate::levels::response_time`] asks
/// while it chooses the bands, with no jitter, tail or overhead. `waits`: none
/// of its releases can join a running pass. `None` in the outer option: it
/// never waits, so its rank decides; in the inner one: no bound.
pub(crate) fn band_response(
    (c, t): (u64, u64),
    waits: bool,
    members: Vec<Member>,
    above: &[(u64, u64, u64)],
) -> Option<Option<u64>> {
    let load = |&(c, t, carry_in): &(u64, u64, u64)| Load {
        c,
        arrival: Arrival {
            period_us: t,
            jitter_us: 0,
        },
        carry_in,
    };
    let outside: Vec<Load> = above.iter().map(load).collect();
    let level = OwnLevel {
        members,
        tail: 0,
        blocking: 0,
        outside: outside.clone(),
    };
    let me = Arrival {
        period_us: t,
        jitter_us: 0,
    };
    if !level.is_shared() || !(waits || level.reruns(Some(me), c)) {
        return None;
    }
    let jobs = level.waiting_jobs(me, c, 0, &outside).ok();
    Some(jobs.and_then(|r| r.into_iter().max()))
}

/// When a job of `c` that starts at `s` is done: only more urgent levels
/// preempt it once it runs.
fn finish_after(s: u64, c: u64, preempt: &[Load]) -> Result<u64, Outcome> {
    let mut f = s + c;
    loop {
        fixed_point_step();
        let next = s
            + c
            + preempt
                .iter()
                .map(|l| preempted_after_start(l, s, f))
                .sum::<u64>();
        if next == f {
            return Ok(f);
        }
        if next > HORIZON_US {
            return Err(never_lets_up());
        }
        f = next;
    }
}

// GitHub #7192: the one count that mixes the two windows, on purpose.
/// What `l` preempts a job that starts at `s` and finishes at `f` with: its
/// releases in (s, f). One at or before `s` ran ahead of the job (counted
/// by the closed `released_by`), and one at `f` comes after it is done
/// (the half-open `eta`).
fn preempted_after_start(l: &Load, s: u64, f: u64) -> u64 {
    l.arrival.eta(f).saturating_sub(l.arrival.released_by(s)) * l.c
}

/// S7.R1 per job: R_q for every job q = 1..N of the longest level-i busy
/// period. R_q bounds the q-th job of EVERY level-i busy period, not only
/// the synchronous one: a busy period starts from an idle level with at most
/// one blocking job at its start, its q-th job is released no earlier than
/// (q − 1)T − J after the start, and the synchronous arrangement maximises
/// the work ahead of it (Davis, Burns, Bril and Lukkien 2007). S7.R8-wh
/// counts misses from these.
///
/// `own` is what each job releases at its completion and runs straight after
/// it in the same hold (its pass's own work, its tick): it is in the busy
/// period and ahead of every later job, q·(C + own), but not in the job's
/// own finish.
fn busy_period_jobs(
    me: Arrival,
    c: u64,
    own: u64,
    blocking: u64,
    before: &[Load],
    preempt: &[Load],
) -> Result<Vec<u64>, Outcome> {
    busy_period_found(me, c, own, blocking, before, preempt).map(|(per_job, _)| per_job)
}

/// What [`busy_period_jobs`] found besides each job's bound, in the terms of
/// rlm's `Check.Found`: the blocking it charged, the busy period's length,
/// and each job's start and finish from the start of the busy period.
#[derive(Clone, Debug, PartialEq, Eq)]
struct BusyFound {
    blocking: u64,
    length: u64,
    starts: Vec<u64>,
    ends: Vec<u64>,
}

/// [`busy_period_jobs`], and what it found ([`BusyFound`]).
fn busy_period_found(
    me: Arrival,
    c: u64,
    own: u64,
    blocking: u64,
    before: &[Load],
    preempt: &[Load],
) -> Result<(Vec<u64>, BusyFound), Outcome> {
    if me.period_us == 0 {
        return Err(Outcome::Refused {
            construct: "an invalid fact: its period".into(),
            rule: PERIOD_BACKSTOP_RULE,
            also_missing: Vec::new(),
        });
    }
    // GitHub #6923: an overloaded level is answered here, exactly, rather
    // than by iterating to the horizon.
    let mut all = before.to_vec();
    all.push(Load {
        c: c + own,
        arrival: me,
        carry_in: 0,
    });
    if never_closes(blocking, &all) {
        return Err(never_lets_up());
    }
    // The level-i busy period.
    let mut len = blocking + c + own + before.iter().map(|l| l.c + l.carry_in).sum::<u64>();
    loop {
        fixed_point_step();
        let next = blocking
            + me.eta(len) * (c + own)
            + before.iter().map(|l| l.in_window(len)).sum::<u64>();
        if next == len {
            break;
        }
        if next > HORIZON_US {
            return Err(never_lets_up());
        }
        len = next;
    }
    let jobs = me.eta(len).max(1);
    if jobs > MAX_JOBS {
        return Err(never_lets_up());
    }
    let mut per_job = Vec::with_capacity(jobs as usize);
    let mut found = BusyFound {
        blocking,
        length: len,
        starts: Vec::with_capacity(jobs as usize),
        ends: Vec::with_capacity(jobs as usize),
    };
    for q in 0..jobs {
        // Its start: everything ahead of it released by then.
        let mut s = blocking + q * (c + own) + before.iter().map(|l| l.c + l.carry_in).sum::<u64>();
        loop {
            fixed_point_step();
            let next =
                blocking + q * (c + own) + before.iter().map(|l| l.released_by(s)).sum::<u64>();
            if next == s {
                break;
            }
            if next > HORIZON_US {
                return Err(never_lets_up());
            }
            s = next;
        }
        let f = finish_after(s, c, preempt)?;
        // Job q is released at q·T at the latest, J before at the earliest.
        per_job.push((f + me.jitter_us).saturating_sub(q * me.period_us));
        found.starts.push(s);
        found.ends.push(f);
    }
    Ok((per_job, found))
}

/// S7.R2: a callback alone behind the kernel's server. The server itself
/// must be schedulable as the periodic task (Q, P) with D = P; then
/// R = 2(P − Q) + ⌈C/Q⌉·P (its worst supply delay plus its service).
#[allow(clippy::too_many_arguments)]
fn kernel_server(
    c: u64,
    d: u64,
    q: u64,
    p: u64,
    os: u64,
    jitter: u64,
    blocking: u64,
    before: &[Load],
    preempt: &[Load],
) -> Outcome {
    match server_schedulable(q, p, os, None, blocking, before, preempt) {
        Ok(()) => settle(2 * (p - q) + c.div_ceil(q) * p + jitter, d),
        Err(o) => o,
    }
}

/// The server itself, as the periodic task (Q + overhead, P) with D = P,
/// against everything ahead of the callback (same-level work included):
/// only then does every period really supply Q. `level` is its own level when
/// each of its releases can wait for the rest of a pass.
fn server_schedulable(
    q: u64,
    p: u64,
    os: u64,
    level: Option<&OwnLevel>,
    blocking: u64,
    before: &[Load],
    preempt: &[Load],
) -> Result<(), Outcome> {
    if let Some(what) = bad_budget(q, p) {
        return Err(Outcome::Refused {
            construct: format!("an invalid fact: {what}"),
            rule: BUDGET_RULE,
            also_missing: Vec::new(),
        });
    }
    let server = Arrival {
        period_us: p,
        jitter_us: 0,
    };
    let jobs = match level {
        Some(l) => l.waiting_jobs(server, q + os, 0, preempt),
        None => busy_period_jobs(server, q + os, 0, blocking, before, preempt),
    };
    let answer = match jobs {
        Ok(r) => settle(r.iter().copied().max().unwrap_or(0), p),
        Err(o) => o,
    };
    match answer {
        Outcome::Meets { .. } => Ok(()),
        Outcome::Misses { why, .. } => Err(Outcome::Misses {
            r_us: None,
            why: format!("its server (Q = {q} µs, P = {p} µs) is not schedulable: {why}"),
        }),
        u => Err(u),
    }
}

/// S7.R2b: a callback alone behind the executor's cooperative server.
///
/// The server itself must first be schedulable as (Q, P) with D = P against
/// everything ahead of it, same-level work included: a cooperative server is
/// dispatched only when the worker picks it, so work ahead of it at its own
/// level can starve it. Then, with the job released at the later of its
/// arrival and the refill that makes the budget positive again:
///
/// - the budget is positive after at most ⌈C/Q⌉ refills (one previous job's
///   debt is below C), the first within P of the arrival;
/// - from that release the server, a sporadic task (Q, P) with D = P, gets Q
///   units within P, and it runs only κ, so κ has its first min(C, Q) units
///   by then;
/// - κ is cooperative, so the rest, C − Q, is preempted only by more urgent
///   levels: T(C − Q), with T(0) = 0.
///
/// R ≤ ⌈C/Q⌉·P + P + T(max(C − Q, 0)) + J. The debt term covers ONE previous
/// job, so κ needs a stated period no shorter than R: a κ whose jobs can
/// overlap, or whose release is unstated, is refused rather than given that
/// bound.
// #6290 -- 133's review of the bound's argument (issue comment, 2026-12-12).
#[allow(clippy::too_many_arguments)]
fn executor_server(
    c: u64,
    d: u64,
    q: u64,
    p: u64,
    os: u64,
    jitter: u64,
    period: Option<u64>,
    level: Option<&OwnLevel>,
    blocking: u64,
    before: &[Load],
    preempt: &[Load],
) -> Outcome {
    if let Err(o) = server_schedulable(q, p, os, level, blocking, before, preempt) {
        return o;
    }
    let Some(tail) = preempted_run(c.saturating_sub(q), preempt) else {
        return never_lets_up();
    };
    let r = c.div_ceil(q) * p + p + tail + jitter;
    // #6421 review: the one-job debt needs a stated period at least R. An
    // unstated release can queue jobs behind each other, so its own bound is
    // refused; its load on others is still charged by the callers.
    let Some(t) = period else {
        return Outcome::Unbounded {
            missing: vec![gap(
                "served-release",
                &format!(
                    "its release period is not stated, so its jobs can queue behind each \
                     other; the bound R = {r} µs assumes one previous job"
                ),
            )],
        };
    };
    if r > t {
        return Outcome::Refused {
            construct: format!(
                "a server whose response exceeds its period (R = {r} µs, T = {t} µs)"
            ),
            rule: "the debt term covers one previous job, so it needs R <= T",
            also_missing: Vec::new(),
        };
    }
    settle(r, d)
}

/// T(x): the time `x` of cooperative work takes once started, preempted only
/// by more urgent levels. T(0) = 0: no work left is no window, and the
/// carry-in that `in_window` adds would otherwise make the fixed point
/// non-zero. `None` when it never lets up.
fn preempted_run(x: u64, preempt: &[Load]) -> Option<u64> {
    if x == 0 {
        return Some(0);
    }
    // GitHub #6923: the same exact check as the busy period's.
    if never_closes(x, preempt) {
        return None;
    }
    // From x, below the least fixed point, so the iteration reaches it.
    let mut r = x;
    loop {
        fixed_point_step();
        let next = x + preempt.iter().map(|l| l.in_window(r)).sum::<u64>();
        if next == r {
            return Some(r);
        }
        if next > HORIZON_US {
            return None;
        }
        r = next;
    }
}

/// The S7.R2b bound before #6290, kept for the test that the current bound
/// is never looser: P + ⌈C/Q⌉·P + C + B, with the more urgent levels'
/// interference over that whole window.
#[cfg(test)]
fn executor_server_before_6290(
    c: u64,
    q: u64,
    p: u64,
    jitter: u64,
    blocking: u64,
    preempt: &[Load],
) -> u64 {
    let base = p + c.div_ceil(q) * p + c + blocking;
    let mut r = base + preempt.iter().map(|l| l.c + l.carry_in).sum::<u64>();
    loop {
        let next = base + preempt.iter().map(|l| l.in_window(r)).sum::<u64>();
        if next == r {
            return r + jitter;
        }
        r = next;
    }
}

#[cfg(test)]
mod tests {

    // GitHub #6861: the drain's cost carries its timing profile's
    // evidence into the drain's own verdict, measured only from a run.
    #[test]
    fn a_drains_verdict_carries_its_costs_evidence() {
        let drain_evidence = |evidence: TermEvidence| {
            let mut c = core(vec![task("boot", 0, 1, 2, 100, 100)]);
            charge_drain(
                &mut c,
                0,
                &Drain {
                    c: Some(Term { us: 3, evidence }),
                    fact: "zenoh.drive_io_cost".into(),
                    period_us: Some(50),
                    period_unknown: String::new(),
                    link_callback: None,
                    session_deadline_us: None,
                    session_deadline_unrated: None,
                    reconnect: Some(SessionReconnect::Off),
                },
            );
            let v = analyse(&c)
                .into_iter()
                .find(|v| v.callback == DRAIN)
                .unwrap();
            assert!(
                matches!(v.outcome, Outcome::Meets { .. }),
                "{:?}",
                v.outcome
            );
            v.evidence
        };
        assert_eq!(
            drain_evidence(TermEvidence::Measured { run: "r1".into() }),
            Evidence::Measured
        );
        assert_eq!(drain_evidence(TermEvidence::Stated), Evidence::Declared);
    }

    // GitHub #6852.
    #[test]
    fn a_drains_period_is_one_release_per_frame_of_any_session() {
        let on = |gaps: &[Option<u64>]| {
            drain_period_us(
                &gaps
                    .iter()
                    .map(|g| SessionLink {
                        session: "s".into(),
                        fact: "zenoh.drive_io_cost".into(),
                        unknown: None,
                        min_frame_gap_us: *g,
                    })
                    .collect::<Vec<_>>(),
            )
        };
        assert_eq!(on(&[Some(10)]), Some(10));
        assert_eq!(on(&[Some(2), Some(2)]), Some(1));
        // 1/3 + 1/6 = 1/2.
        assert_eq!(on(&[Some(3), Some(6)]), Some(2));
        // 1/4 + 1/6 = 5/12: 12/5 floors to 2, never rounded up.
        assert_eq!(on(&[Some(4), Some(6)]), Some(2));
        assert_eq!(on(&[]), None);
        assert_eq!(on(&[Some(4), None]), None);
        // Past u128, a bound that is never above the exact one.
        let big = [Some(u64::MAX), Some(u64::MAX - 1), Some(u64::MAX - 2)];
        assert!(on(&big).unwrap() <= u64::MAX / 3 + 1);
    }

    // GitHub #7428 -- a reopen attempt runs inside the drain, so one that
    // falls due during a pass waits for the rest of it: three boot callbacks
    // of 200 ms, then the attempt. The boot callbacks count attempts by that
    // bound: one left over from before the window, and the next, due within
    // it, are two.
    #[test]
    fn a_reopen_attempt_waits_for_the_rest_of_the_pass() {
        let mut c = core(
            ["a", "b", "c"]
                .iter()
                .enumerate()
                .map(|(rank, n)| task(n, 0, rank, 200_000, 10_000_000, 10_000_000))
                .collect(),
        );
        for t in &mut c.tasks {
            t.extra_pass = true;
        }
        charge_reconnect(
            &mut c,
            0,
            Some(&SessionReconnect::Attempt {
                base_us: 50_000,
                overhead: stated(0),
                fact: "zenoh.reconnect_overhead".into(),
                rearm_us: 1_000_000,
            }),
        );
        let v = analyse(&c);
        let r = |n: &str| match r_of(&v, n) {
            Outcome::Meets { r_us }
            | Outcome::Misses {
                r_us: Some(r_us), ..
            } => r_us,
            o => panic!("{n}: {o:?}"),
        };
        assert_eq!(r(RECONNECT), 3 * 200_000 + 50_000);
        // The attempt is rank 0, so it competes with all three: a busy period
        // starts with none of its jobs waiting, and one released by 650 ms is
        // all a 1 s re-arm allows (GitHub #7475, rlm's count). It was two
        // under the unproved count, which let one carry in. The simulator
        // reaches 650 000 exactly over a sweep of phases (nros-rt-sim's
        // `a_reopen_attempt_on_a_level_of_three_is_met_once_and_a_run_reaches_its_bound`).
        for n in ["a", "b", "c"] {
            assert_eq!(r(n), 3 * 200_000 + 50_000, "{n}: one attempt");
        }
    }

    // GitHub #7203 (241's ruling): a session's reopen attempt is a sporadic
    // job of the drain. The boot level is charged it as interference; a more
    // urgent level waits for one already started, as blocking that is the
    // most of the non-preemptive jobs and never their sum. A row nobody
    // states, or an overhead the board does not state, is a premise gap.
    #[test]
    fn a_reopen_attempt_interferes_with_the_boot_level_and_blocks_an_urgent_one() {
        let analysed = |reconnect: Option<SessionReconnect>| {
            let mut c = core(vec![
                task("urgent", 0, 0, 2, 10_000_000, 10_000_000),
                task("boot", 1, 1, 2, 10_000_000, 10_000_000),
            ]);
            charge_drain(
                &mut c,
                1,
                &Drain {
                    c: Some(Term {
                        us: 3,
                        evidence: TermEvidence::Stated,
                    }),
                    fact: "zenoh.drive_io_cost".into(),
                    period_us: Some(5_000_000),
                    period_unknown: String::new(),
                    link_callback: None,
                    session_deadline_us: None,
                    session_deadline_unrated: None,
                    reconnect,
                },
            );
            analyse(&c)
        };
        let attempt = |overhead_us: Option<u64>| SessionReconnect::Attempt {
            base_us: 200,
            overhead: overhead_us.map(|us| Term {
                us,
                evidence: TermEvidence::Stated,
            }),
            fact: "zenoh.reconnect_overhead".into(),
            rearm_us: 1_000_000,
        };
        let r = |v: &[Verdict], name: &str| match &v
            .iter()
            .find(|v| v.callback == name)
            .unwrap()
            .outcome
        {
            Outcome::Meets { r_us } => *r_us,
            o => panic!("{name}: {o:?}"),
        };
        let off = analysed(Some(SessionReconnect::Off));
        let on = analysed(Some(attempt(Some(50))));
        assert!(
            off.iter().all(|v| v.callback != RECONNECT),
            "Off charges nothing"
        );
        // One attempt of 250 µs lands in the boot callback's window.
        assert_eq!(r(&on, "boot"), r(&off, "boot") + 250);
        // The urgent callback waits for the longer of the drain (3) and the
        // attempt (250), not both.
        assert_eq!(r(&on, "urgent"), r(&off, "urgent") + 250 - 3);
        // A measured overhead does not make the sum measured: the bound is
        // derived from the build's knobs.
        let measured = analysed(Some(SessionReconnect::Attempt {
            base_us: 200,
            overhead: Some(Term {
                us: 50,
                evidence: TermEvidence::Measured { run: "r1".into() },
            }),
            fact: "zenoh.reconnect_overhead".into(),
            rearm_us: 1_000_000,
        }));
        assert_eq!(
            measured
                .iter()
                .find(|v| v.callback == RECONNECT)
                .unwrap()
                .evidence,
            Evidence::Declared
        );
        // Unstated: every callback it is charged to names the gap.
        for reconnect in [None, Some(attempt(None))] {
            let v = analysed(reconnect);
            for name in ["urgent", "boot"] {
                let Outcome::Unbounded { missing } =
                    &v.iter().find(|v| v.callback == name).unwrap().outcome
                else {
                    panic!("{name}");
                };
                assert!(
                    missing.iter().any(|g| g.dim == "session-reconnect"),
                    "{name}: {missing:?}"
                );
            }
        }
    }
    use super::*;

    fn task(name: &str, level: usize, rank: usize, c: u64, t: u64, d: u64) -> Task {
        super::test_support::task(name, level, rank, c, t, d)
    }

    fn core(tasks: Vec<Task>) -> Core {
        super::test_support::core(tasks)
    }

    fn stated(us: u64) -> Option<Term> {
        Some(Term {
            us,
            evidence: TermEvidence::Stated,
        })
    }

    fn r_of(v: &[Verdict], name: &str) -> Outcome {
        v.iter()
            .find(|x| x.callback == name)
            .unwrap()
            .outcome
            .clone()
    }

    // Golden, by hand: three callbacks, one per level, fully preemptive.
    // A (C 1, T 4), B (C 2, T 6), C (C 3, T 12). Classic RTA:
    // R_A = 1; R_B = 2 + ⌈R/4⌉·1 → 3; R_C = 3 + ⌈R/4⌉ + 2⌈R/6⌉ → 3+1+2=6,
    // 3+2+2=7, 3+2+4=9, 3+3+4=10, 3+3+4=10 → 10. Busy period at C's level:
    // 12 (U = 1/4 + 1/3 + 1/4 = 5/6), so one job of C.
    #[test]
    fn golden_one_callback_per_level_is_classic_rta() {
        let v = analyse(&core(vec![
            task("A", 0, 0, 1, 4, 4),
            task("B", 1, 0, 2, 6, 6),
            task("C", 2, 0, 3, 12, 12),
        ]));
        assert_eq!(r_of(&v, "A"), Outcome::Meets { r_us: 1 });
        assert_eq!(r_of(&v, "B"), Outcome::Meets { r_us: 3 });
        assert_eq!(r_of(&v, "C"), Outcome::Meets { r_us: 10 });
    }

    // #6459: Teper et al.'s starvation counterexample (IEEE TCAD 43(11),
    // 2024), Example 5, as levels: the mutually exclusive group {t3, t4} on
    // its own level, its own worker. t3 (C 5 ms) and t4 (C 0.1 ms), both
    // every 10 ms at one rank. t4 is bounded: at worst t3's whole job, then
    // its own, R = 5000 + 100 = 5100 us. nros-node's executor test of the
    // same name runs this set and holds the measured response to this R.
    #[test]
    fn a_mutually_exclusive_member_is_not_starved_by_two_level_workers() {
        let v = analyse(&core(vec![
            task("t3", 0, 0, 5_000, 10_000, 10_000),
            task("t4", 0, 0, 100, 10_000, 10_000),
        ]));
        assert_eq!(r_of(&v, "t4"), Outcome::Meets { r_us: 5_100 });
        assert_eq!(r_of(&v, "t3"), Outcome::Meets { r_us: 5_100 });
    }

    // #6304: a subscription whose depth nobody states is a typed gap.
    #[test]
    fn an_unstated_queue_depth_is_a_typed_gap() {
        let mut k = task("sub", 0, 0, 1, 10, 10);
        k.queue = Queue::Unstated;
        let v = analyse(&core(vec![k]));
        assert_eq!(v[0].outcome, Outcome::Meets { r_us: 1 });
        assert!(
            v[0].gaps.iter().any(|g| g.dim == "queue-depth"),
            "{:?}",
            v[0].gaps
        );
        assert!(v[0].findings.is_empty());
    }

    // #6304, S3.R7: a KEEP_LAST(d) queue holds its backlog iff η(R) ≤ d.
    // `sub` (C 1, every 4) sits below `hi` (C 6, every 10), so its response
    // spans several of its own arrivals. At d = η(R) nothing is lost; at
    // d = η(R) − 1 one sample is overwritten, and the finding says so.
    #[test]
    fn a_keep_last_queue_shallower_than_its_backlog_is_a_finding() {
        let run = |depth: u32| {
            let mut sub = task("sub", 1, 0, 1, 4, 100);
            sub.queue = Queue::KeepLast { depth };
            let v = analyse(&core(vec![task("hi", 0, 0, 6, 10, 10), sub]));
            v.into_iter().find(|x| x.callback == "sub").unwrap()
        };
        let Outcome::Meets { r_us } = run(64).outcome else {
            panic!("sub has a bound")
        };
        // ⌈R / 4⌉ with no jitter.
        let eta = r_us.div_ceil(4) as u32;
        assert!(eta > 1, "R = {r_us} spans more than one arrival");
        assert!(run(eta).findings.is_empty(), "depth η(R) holds the backlog");
        let short = run(eta - 1);
        assert_eq!(short.findings.len(), 1, "{:?}", short.findings);
        assert_eq!(short.findings[0].dim, "queue-depth");
        assert!(
            short.findings[0]
                .reason
                .contains("up to 1 unread sample(s)"),
            "{}",
            short.findings[0].reason
        );
    }

    // GitHub #6784 -- S3.R7 for a shared queue: `sub`'s KEEP_LAST queue is
    // filled by two publishers' streams, one copy of `sub` per stream (C 1,
    // every 9 each), below `hi` (C 6, every 10). The backlog is the SUM of
    // the streams' arrivals over the worst response of the copies.
    fn shared_sub(depth: u32, streams: u32) -> Vec<Verdict> {
        // A subscription's dispatch takes every message that waited, which
        // is what its streams sharing one queue are proved for (GitHub #7564).
        let copy = |name: &str| {
            // Every 9: a dispatch taking both copies' messages is done before
            // the next one arrives, which bounds the burst.
            let mut t = task(name, 1, 0, 1, 9, 100);
            t.queue = Queue::Shared { depth, streams };
            t.bursts = true;
            t
        };
        analyse(&core(vec![
            task("hi", 0, 0, 6, 10, 10),
            copy("sub"),
            copy(&format!("sub{STREAM}1")),
        ]))
        .into_iter()
        .filter(|v| v.callback.starts_with("sub"))
        .collect()
    }

    /// η(R) of one copy: what one stream alone puts in the queue.
    fn one_streams_backlog() -> u32 {
        let v = shared_sub(64, 2);
        let r = v
            .iter()
            .filter_map(|x| super::response_bound(&x.outcome))
            .max()
            .unwrap_or_else(|| panic!("the copies are bounded: {v:?}"));
        let each = r.div_ceil(9) as u32;
        assert!(each >= 1, "R = {r}");
        each
    }

    #[test]
    fn a_shared_queue_that_fits_each_stream_but_not_their_sum_is_a_finding() {
        let each = one_streams_backlog();
        // Each stream alone fits a depth of `each`; the two together do not.
        let v = shared_sub(each, 2);
        assert_eq!(v.len(), 2);
        for copy in &v {
            assert_eq!(copy.findings.len(), 1, "{:?}", copy.findings);
            assert_eq!(copy.findings[0].dim, "queue-depth");
            assert!(
                copy.findings[0].reason.contains(&format!(
                    "up to {} sample(s) arrive on the 2 publishers' streams of `sub`",
                    2 * each
                )) && copy.findings[0]
                    .reason
                    .contains(&format!("up to {each} unread sample(s)")),
                "{}",
                copy.findings[0].reason
            );
            assert!(copy.gaps.iter().all(|g| g.dim != "queue-depth"));
        }
    }

    #[test]
    fn a_shared_queue_that_holds_the_summed_backlog_has_no_gap_and_no_finding() {
        let v = shared_sub(2 * one_streams_backlog(), 2);
        for copy in &v {
            assert!(copy.findings.is_empty(), "{:?}", copy.findings);
            assert!(
                copy.gaps.iter().all(|g| g.dim != "queue-depth"),
                "{:?}",
                copy.gaps
            );
        }
    }

    // GitHub #7192 -- every η caller, pinned at a window of exactly k·T, so
    // that a later switch between the half-open count ⌈(Δ + J)/T⌉ and the
    // closed ⌊(Δ + J)/T⌋ + 1 moves a number. RFC-0150's window rule: an
    // interference sum is over a half-open window; a start time or an
    // occupancy at an instant is closed, unless the item provably leaves
    // before the window ends.
    mod windows {
        use super::{super::*, task};

        fn every_10(c: u64) -> Load {
            Load {
                c,
                arrival: Arrival {
                    period_us: 10,
                    jitter_us: 0,
                },
                carry_in: 0,
            }
        }

        // #1: interference in a busy period of length 20 is the releases
        // at 0 and 10; one at 20 opens the next window.
        #[test]
        fn interference_is_counted_over_a_half_open_window() {
            assert_eq!(every_10(1).in_window(20), 2);
            assert_eq!(every_10(1).in_window(21), 3);
        }

        // #2: a busy period that closes at exactly T holds one job; the job
        // released at T starts the next one.
        #[test]
        fn a_busy_period_of_exactly_one_period_holds_one_job() {
            let me = Arrival {
                period_us: 10,
                jitter_us: 0,
            };
            // Blocking 6 and C 4: the period is 6 + 4 = 10.
            let per_job = busy_period_jobs(me, 4, 0, 6, &[], &[]).unwrap();
            assert_eq!(per_job, [10]);
        }

        // #3: a job running over (s, f) is preempted by the releases in
        // that open interval only.
        #[test]
        fn a_job_is_preempted_by_the_releases_between_its_start_and_its_finish() {
            let l = every_10(1);
            assert_eq!(
                preempted_after_start(&l, 10, 20),
                0,
                "10 ran ahead, 20 after"
            );
            assert_eq!(preempted_after_start(&l, 10, 21), 1, "20 lands inside");
            assert_eq!(preempted_after_start(&l, 9, 20), 1, "10 lands inside");
        }

        fn reader(depth: u32) -> Task {
            let mut t = task("sub", 0, 0, 1, 4, 100);
            t.queue = Queue::KeepLast { depth };
            t
        }

        fn served_in(r_us: u64) -> Verdict {
            Verdict {
                callback: "sub".into(),
                rule: "S7.R1",
                outcome: Outcome::Meets { r_us },
                evidence: Evidence::Measured,
                gaps: Vec::new(),
                findings: Vec::new(),
                runs: Vec::new(),
                weakest: None,
            }
        }

        // #4, S3.R7: a sample leaves the queue at its reader's job start,
        // no later than its arrival + R − C. With C ≥ 1 µs (refused below
        // that) the samples a later arrival can find there arrived in
        // [a₀, a₀ + R − C], ⌊(R − C + J)/T⌋ + 1 ≤ ⌈(R + J)/T⌉ of them: the
        // half-open η(R) holds, and no schedule exceeds it. At R = 8 and
        // T = 4, η = 2: a depth of 2 holds, 1 does not.
        #[test]
        fn a_queue_holds_its_half_open_backlog_at_a_whole_number_of_periods() {
            let mut v = served_in(8);
            queue_holds_its_backlog(&reader(2), &mut v);
            assert!(v.findings.is_empty(), "{:?}", v.findings);
            let mut v = served_in(8);
            queue_holds_its_backlog(&reader(1), &mut v);
            assert_eq!(v.findings.len(), 1, "{:?}", v.findings);
        }

        // #5: the shared queue's sum, by the same argument per stream: two
        // streams every 4 over R = 8 put 2 + 2 in it.
        #[test]
        fn a_shared_queue_holds_its_half_open_backlog_at_a_whole_number_of_periods() {
            let run = |depth: u32| {
                let copy = |name: &str| {
                    let mut t = task(name, 0, 0, 1, 4, 100);
                    t.queue = Queue::Shared { depth, streams: 2 };
                    t
                };
                let tasks = [copy("sub"), copy(&format!("sub{STREAM}1"))];
                let mut v = [served_in(8), served_in(8)];
                v[1].callback = format!("sub{STREAM}1");
                shared_queues_hold_their_backlog(&tasks, &mut v);
                v[0].findings.len()
            };
            assert_eq!(run(4), 0);
            assert_eq!(run(3), 1);
        }
    }

    // The per-copy check never judges a shared queue: one copy's own
    // arrivals against the whole depth would under-check it.
    #[test]
    fn a_shared_queue_never_takes_the_per_copy_check() {
        let mut t = task("sub", 0, 0, 1, 4, 100);
        t.queue = Queue::Shared {
            depth: 1,
            streams: 2,
        };
        let mut v = Verdict {
            callback: "sub".into(),
            rule: "S7.R1",
            outcome: Outcome::Meets { r_us: 100 },
            evidence: Evidence::Measured,
            gaps: Vec::new(),
            findings: Vec::new(),
            runs: Vec::new(),
            weakest: None,
        };
        super::queue_holds_its_backlog(&t, &mut v);
        assert!(v.findings.is_empty() && v.gaps.is_empty(), "{v:?}");
    }

    // The max over the copies' R bounds every sample's wait only because the
    // copies interfere: they share a level and a rank, so each copy's
    // response charges the other's demand once per release in its window,
    // not once as a blocking job. Below `hi` (C 6, every 20) a copy (C 1,
    // every 3) waits long enough for the other copy to release several
    // times, so with both present R exceeds the lone copy's R by more than
    // one C. If the copies stopped interfering (distinct ranks, or a
    // callback's own copies kept out of `ahead`), the other copy would
    // count at most once and R would shrink without the shared check seeing
    // it.
    #[test]
    fn the_copies_of_a_shared_queue_interfere_with_one_another() {
        let copy = |name: &str| {
            let mut t = task(name, 1, 0, 1, 3, 100);
            t.queue = Queue::Shared {
                depth: 64,
                streams: 2,
            };
            t
        };
        let r = |tasks: Vec<Task>| {
            analyse(&core(tasks))
                .iter()
                .filter(|v| v.callback == "sub")
                .find_map(|v| super::response_bound(&v.outcome))
                .expect("`sub` is bounded")
        };
        let hi = || task("hi", 0, 0, 6, 20, 20);
        // GitHub #7564 -- copies that take one message per dispatch from one
        // slot are refused (the count of passes is not proved for them), so
        // the interference is measured between two tasks of one rank, which
        // is the same term.
        let alone = r(vec![hi(), copy("sub")]);
        let together = r(vec![hi(), copy("sub"), copy("sub2")]);
        assert!(
            together > alone + 1,
            "the other copy counts as interference, not one blocking job: \
             {alone} µs alone, {together} µs with it"
        );
        let refused = analyse(&core(vec![
            hi(),
            copy("sub"),
            copy(&format!("sub{STREAM}1")),
        ]));
        assert!(
            refused.iter().all(|v| v.callback == "hi"
                || matches!(&v.outcome, Outcome::Refused { rule, .. } if *rule == SHARED_SLOT_RULE)),
            "{refused:?}"
        );
    }

    #[test]
    fn a_shared_queue_with_a_stream_nobody_analyses_is_a_gap() {
        // Three streams are stated, two copies analysed.
        for copy in &shared_sub(64, 3) {
            assert!(copy.findings.is_empty());
            assert!(
                copy.gaps
                    .iter()
                    .any(|g| g.dim == "queue-depth" && g.reason.contains("only 2 of the 3")),
                "{:?}",
                copy.gaps
            );
        }
    }

    // #6304: with no response bound the backlog is not bounded: a gap, not
    // a finding.
    #[test]
    fn a_queue_with_no_response_bound_is_a_gap() {
        let mut k = task("sub", 0, 0, 1, 10, 10);
        k.c_us = None;
        k.queue = Queue::KeepLast { depth: 4 };
        let v = analyse(&core(vec![k]));
        assert!(
            names_missing(&v[0].outcome, "execution-time"),
            "{:?}",
            v[0].outcome
        );
        assert!(v[0].gaps.iter().any(|g| g.dim == "queue-depth"));
        assert!(v[0].findings.is_empty());
    }

    /// Whether `o` is unbounded and names a missing fact of `dim`.
    fn names_missing(o: &Outcome, dim: &str) -> bool {
        matches!(o, Outcome::Unbounded { missing } if missing.iter().any(|g| g.dim == dim))
    }

    fn irq(name: &str, c: u64, period: Option<u64>) -> IrqSource {
        IrqSource {
            name: name.into(),
            c_us: c,
            evidence: Evidence::Measured,
            arrival: period.map(|t| Arrival {
                period_us: t,
                jitter_us: 0,
            }),
        }
    }

    // #6301: no interrupt sources stated is a typed gap; the bound is the
    // one without them, and the verdict says so.
    #[test]
    fn a_callbacks_wait_is_the_sum_of_its_paths() {
        use Suspension::{Bounded, None as NoWait, Unbounded};
        let b = |s_us| Some(Bounded { s_us });
        assert_eq!(Suspension::sum([]), None);
        assert_eq!(Suspension::sum([Some(NoWait), Some(NoWait)]), Some(NoWait));
        assert_eq!(Suspension::sum([b(10), Some(NoWait), b(5)]), b(15));
        // One that does not say leaves the sum unstated ...
        assert_eq!(Suspension::sum([b(10), None]), None);
        // ... unless another can wait without a bound, whatever the rest say.
        assert_eq!(
            Suspension::sum([None, Some(Unbounded), b(1)]),
            Some(Unbounded)
        );
    }

    #[test]
    fn unstated_interrupts_are_a_typed_gap() {
        let mut c = core(vec![task("k", 0, 0, 2, 10, 10)]);
        c.interrupts = None;
        let v = analyse(&c);
        assert_eq!(v[0].outcome, Outcome::Meets { r_us: 2 });
        assert!(
            v[0].gaps.iter().any(|g| g.dim == "interrupts"),
            "{:?}",
            v[0].gaps
        );
    }

    // #6301: a stated interrupt is top-priority sporadic work for every
    // level. hi (C 1) with a handler of C 1 every 4: R = 1 + 1 = 2.
    // lo (level 1, C 3, T 20) also sees hi: 3 + ⌈t/4⌉ + ⌈t/10⌉ → 3 + 2 + 1
    // = 6, then ⌈6/4⌉ = 2 still: 6.
    #[test]
    fn a_stated_interrupt_interferes_with_every_level() {
        let mut c = core(vec![
            task("hi", 0, 0, 1, 10, 10),
            task("lo", 1, 0, 3, 20, 20),
        ]);
        c.interrupts = Some(vec![irq("eth-rx", 1, Some(4))]);
        let v = analyse(&c);
        assert_eq!(r_of(&v, "hi"), Outcome::Meets { r_us: 2 });
        assert_eq!(r_of(&v, "lo"), Outcome::Meets { r_us: 6 });
        assert!(
            v.iter()
                .all(|x| x.gaps.iter().all(|g| g.dim != "interrupts"))
        );
    }

    // #6301: an interrupt whose rate nobody states (a receive interrupt that
    // follows the wire) leaves no bound for any callback on the core.
    #[test]
    fn an_interrupt_with_no_stated_rate_has_no_bound() {
        let mut c = core(vec![
            task("hi", 0, 0, 1, 10, 10),
            task("lo", 1, 0, 3, 20, 20),
        ]);
        c.interrupts = Some(vec![irq("eth-rx", 1, None)]);
        for x in analyse(&c) {
            assert!(
                matches!(&x.outcome, Outcome::Unbounded { missing }
                    if missing.iter().any(|g| g.dim == "interrupts" && g.reason.contains("states no rate"))),
                "{}: {:?}",
                x.callback,
                x.outcome
            );
            assert!(x.gaps.iter().any(|g| g.dim == "interrupts"));
        }
    }

    fn suspending(name: &str, level: usize, rank: usize, c: u64, s: Suspension, t: u64) -> Task {
        let mut k = task(name, level, rank, c, t, t);
        k.suspension = Some(s);
        k
    }

    // #6302: an unstated suspension is a typed gap; the bound is the one
    // without a wait, and the verdict says so.
    #[test]
    fn an_unstated_suspension_is_a_typed_gap() {
        let mut k = task("k", 0, 0, 2, 10, 10);
        k.suspension = None;
        let v = analyse(&core(vec![k]));
        assert_eq!(v[0].outcome, Outcome::Meets { r_us: 2 });
        assert!(
            v[0].gaps.iter().any(|g| g.dim == "self-suspension"),
            "{:?}",
            v[0].gaps
        );
    }

    // #6302: a bounded wait counts as computation (suspension-oblivious):
    // in its own response (C 1 + S 3 = 4), as interference on a less urgent
    // level (lo: 2 + (1 + 2) = 5, where counting C alone gives 3), and in
    // the blocking job a less urgent member of its level costs (A is
    // blocked by B's C 2 + S 3, then runs: 6).
    #[test]
    fn a_bounded_suspension_counts_as_computation() {
        let v = analyse(&core(vec![suspending(
            "k",
            0,
            0,
            1,
            Suspension::Bounded { s_us: 3 },
            10,
        )]));
        assert_eq!(v[0].outcome, Outcome::Meets { r_us: 4 });

        let v = analyse(&core(vec![
            suspending("hi", 0, 0, 1, Suspension::Bounded { s_us: 2 }, 10),
            task("lo", 1, 0, 2, 20, 20),
        ]));
        assert_eq!(r_of(&v, "lo"), Outcome::Meets { r_us: 5 });

        let v = analyse(&core(vec![
            task("A", 0, 0, 1, 100, 100),
            suspending("B", 0, 1, 2, Suspension::Bounded { s_us: 3 }, 100),
        ]));
        assert_eq!(r_of(&v, "A"), Outcome::Meets { r_us: 6 });
    }

    // #6302: a wait with no bound leaves no bound, for itself and for any
    // callback it interferes with or blocks, with the dim on the verdict. A
    // more urgent callback it neither interferes with nor blocks keeps its
    // bound.
    #[test]
    fn an_unbounded_suspension_has_no_bound_where_it_reaches() {
        let v = analyse(&core(vec![
            task("hi", 0, 0, 1, 10, 10),
            suspending("mid", 1, 0, 1, Suspension::Unbounded, 20),
            task("lo", 2, 0, 1, 40, 40),
        ]));
        assert_eq!(r_of(&v, "hi"), Outcome::Meets { r_us: 1 });
        for name in ["mid", "lo"] {
            let x = v.iter().find(|x| x.callback == name).unwrap();
            assert!(
                matches!(&x.outcome, Outcome::Refused { construct, .. } if construct.contains("no bound on the wait")),
                "{name}: {:?}",
                x.outcome
            );
            assert!(x.gaps.iter().any(|g| g.dim == "self-suspension"), "{name}");
        }
    }

    // #6303: a lock inside the RMW library, by its users and protocol.
    fn lock(name: &str, protocol: Option<LockProtocol>, users: &[(&str, u64)]) -> RmwLock {
        RmwLock {
            name: name.into(),
            protocol,
            io: false,
            nests: Some(false),
            evidence: Evidence::Measured,
            users: users
                .iter()
                .map(|(h, cs)| LockUse {
                    holder: (*h).into(),
                    cs_us: *cs,
                })
                .collect(),
        }
    }

    // GitHub #6765: a backend stating no tasks and no locks (`tasks = []`,
    // `locks = []`) leaves neither gap; leaving them unstated keeps both.
    #[test]
    fn a_backend_stating_no_tasks_and_no_locks_leaves_neither_gap() {
        let backend_gaps = |facts: RmwFacts<'_>| {
            let mut c = core(vec![
                task("hi", 0, 0, 1, 10, 10),
                task("lo", 1, 0, 5, 50, 50),
            ]);
            facts.apply(&mut c, &[]);
            analyse(&c)
                .into_iter()
                .flat_map(|v| v.gaps)
                .map(|g| g.dim)
                .filter(|d| *d == "rmw-backend" || *d == "rmw-locks")
                .collect::<std::collections::BTreeSet<_>>()
        };
        let stated = RmwFacts {
            locks: Some(&[]),
            tasks: Some(&[]),
        };
        assert!(backend_gaps(stated).is_empty());
        assert_eq!(
            backend_gaps(RmwFacts::default())
                .into_iter()
                .collect::<Vec<_>>(),
            ["rmw-backend", "rmw-locks"]
        );
    }

    // #6303: unstated RMW locks are a gap typed `rmw-locks`; the bound is
    // the one without them, and the verdict says so.
    #[test]
    fn unstated_rmw_locks_are_a_typed_gap() {
        let mut c = core(vec![
            task("hi", 0, 0, 1, 10, 10),
            task("lo", 1, 0, 5, 50, 50),
        ]);
        c.rmw_locks = None;
        let v = analyse(&c);
        let hi = v.iter().find(|x| x.callback == "hi").unwrap();
        assert_eq!(hi.outcome, Outcome::Meets { r_us: 1 });
        assert!(
            hi.gaps.iter().any(|g| g.dim == "rmw-locks"),
            "{:?}",
            hi.gaps
        );
    }

    // #6303: under a ceiling protocol a lock shared with a less urgent level
    // blocks once, by that level's longest critical section: hi R = 1 + 3.
    // Under inheritance two such locks each block once: 1 + 3 + 2.
    #[test]
    fn an_rmw_lock_shared_with_a_less_urgent_level_blocks() {
        let tasks = vec![task("hi", 0, 0, 1, 10, 10), task("lo", 1, 0, 5, 50, 50)];
        let mut c = core(tasks.clone());
        c.rmw_locks = Some(vec![
            lock(
                "session",
                Some(LockProtocol::Ceiling),
                &[("hi", 1), ("lo", 3)],
            ),
            lock("tx", Some(LockProtocol::Ceiling), &[("hi", 1), ("lo", 2)]),
        ]);
        assert_eq!(r_of(&analyse(&c), "hi"), Outcome::Meets { r_us: 4 });
        let mut c = core(tasks);
        c.rmw_locks = Some(vec![
            lock(
                "session",
                Some(LockProtocol::Inheritance),
                &[("hi", 1), ("lo", 3)],
            ),
            lock(
                "tx",
                Some(LockProtocol::Inheritance),
                &[("hi", 1), ("lo", 2)],
            ),
        ]);
        assert_eq!(r_of(&analyse(&c), "hi"), Outcome::Meets { r_us: 6 });
    }

    fn refusal_of(v: &[Verdict], name: &str) -> String {
        match &v.iter().find(|x| x.callback == name).unwrap().outcome {
            Outcome::Refused {
                construct, rule, ..
            } => format!("{construct}: {rule}"),
            other => panic!("{name}: expected a refusal, got {other:?}"),
        }
    }

    // #6327 (RFC-0151 D13): a SameLevel lock whose holders really share a
    // level adds nothing beyond the level's own blocking.
    #[test]
    fn a_same_level_lock_held_on_one_level_adds_nothing() {
        let tasks = vec![
            task("a", 0, 0, 1, 10, 10),
            task("b", 0, 1, 2, 10, 10),
            task("lo", 1, 0, 5, 50, 50),
        ];
        let plain = analyse(&core(tasks.clone()));
        let mut c = core(tasks);
        c.rmw_locks = Some(vec![lock(
            "session",
            Some(LockProtocol::SameLevel),
            &[("a", 1), ("b", 2)],
        )]);
        let locked = analyse(&c);
        for n in ["a", "b", "lo"] {
            assert_eq!(r_of(&locked, n), r_of(&plain, n), "{n}");
        }
    }

    // #6327: a SameLevel claim a less urgent level breaks is refused,
    // naming that holder, never counted as free.
    #[test]
    fn a_false_same_level_lock_is_refused_naming_its_holder() {
        let mut c = core(vec![
            task("hi", 0, 0, 1, 10, 10),
            task("lo", 1, 0, 5, 50, 50),
        ]);
        c.rmw_locks = Some(vec![lock(
            "session",
            Some(LockProtocol::SameLevel),
            &[("hi", 1), ("lo", 3)],
        )]);
        let reason = refusal_of(&analyse(&c), "hi");
        assert!(
            reason.contains("SameLevel") && reason.contains("`lo`"),
            "{reason}"
        );
    }

    // #6327: under MrsP the local part blocks as a ceiling does (hi: 1 + 3).
    #[test]
    fn mrsp_charges_the_local_section_as_a_ceiling_does() {
        let mut c = core(vec![
            task("hi", 0, 0, 1, 10, 10),
            task("lo", 1, 0, 5, 50, 50),
        ]);
        c.rmw_locks = Some(vec![lock(
            "session",
            Some(LockProtocol::MrsP),
            &[("hi", 1), ("lo", 3)],
        )]);
        assert_eq!(r_of(&analyse(&c), "hi"), Outcome::Meets { r_us: 4 });
    }

    // #6327 with #6711: a holder on another core is expected under MrsP, but
    // nothing charges the spin that waits for it and no fact can state it, so
    // the callback it can delay is refused, never met with a gap. One the
    // lock does not reach keeps its bound.
    #[test]
    fn an_mrsp_spin_on_another_core_is_refused_where_it_reaches() {
        let mut c = core(vec![
            task("top", 0, 0, 1, 10, 10),
            task("hi", 1, 0, 1, 20, 20),
            task("lo", 2, 0, 5, 50, 50),
        ]);
        c.rmw_locks = Some(vec![lock(
            "session",
            Some(LockProtocol::MrsP),
            &[("hi", 1), ("lo", 3), ("remote", 2)],
        )]);
        let v = analyse(&c);
        let reason = refusal_of(&v, "hi");
        assert!(
            reason.contains("MrsP") && reason.contains("`remote`") && reason.contains("spin"),
            "{reason}"
        );
        let hi = v.iter().find(|x| x.callback == "hi").unwrap();
        assert!(
            hi.gaps.iter().any(|g| g.dim == "rmw-locks"),
            "{:?}",
            hi.gaps
        );
        assert!(matches!(r_of(&v, "top"), Outcome::Meets { .. }));
    }

    // #6327: a SameLevel claim is false however short the section is stated.
    #[test]
    fn a_false_same_level_lock_with_a_zero_section_is_refused() {
        let mut c = core(vec![
            task("hi", 0, 0, 1, 10, 10),
            task("lo", 1, 0, 5, 50, 50),
        ]);
        c.rmw_locks = Some(vec![lock(
            "session",
            Some(LockProtocol::SameLevel),
            &[("hi", 0), ("lo", 0)],
        )]);
        assert!(refusal_of(&analyse(&c), "hi").contains("SameLevel"));
    }

    // #6327 with #6456: a holder on another core that writes to a socket
    // under an MrsP lock makes the spin unbounded: refused, not a gap.
    #[test]
    fn an_mrsp_lock_held_remotely_across_a_socket_write_is_refused() {
        let mut c = core(vec![
            task("hi", 0, 0, 1, 10, 10),
            task("mid", 1, 0, 1, 50, 50),
        ]);
        let mut l = lock(
            "session",
            Some(LockProtocol::MrsP),
            &[("hi", 0), ("remote", 0)],
        );
        l.io = true;
        c.rmw_locks = Some(vec![l]);
        let v = analyse(&c);
        // `mid` does not take the lock, and `hi`, which does, is above it.
        let reason = refusal_of(&v, "mid");
        assert!(reason.contains("on another core"), "{reason}");
        let mid = v.iter().find(|x| x.callback == "mid").unwrap();
        assert!(mid.gaps.iter().any(|g| g.dim == "rmw-lock-io"));
    }

    // #6327: only MrsP expects a holder on another core; a ceiling or an
    // inheritance lock naming one is still refused.
    #[test]
    fn a_remote_holder_is_refused_unless_the_lock_is_mrsp() {
        for protocol in [LockProtocol::Ceiling, LockProtocol::Inheritance] {
            let mut c = core(vec![task("hi", 0, 0, 1, 10, 10)]);
            c.rmw_locks = Some(vec![lock(
                "session",
                Some(protocol),
                &[("hi", 1), ("remote", 2)],
            )]);
            let reason = refusal_of(&analyse(&c), "hi");
            assert!(
                reason.contains("`remote`") && reason.contains("on its core"),
                "{protocol:?}: {reason}"
            );
        }
    }

    // #6303: a lock no holder at or above `me`'s level takes cannot block
    // it, and the least urgent level is never blocked by a lock.
    #[test]
    fn an_rmw_lock_only_less_urgent_work_takes_does_not_block() {
        let mut c = core(vec![
            task("hi", 0, 0, 1, 10, 10),
            task("mid", 1, 0, 2, 20, 20),
            task("lo", 2, 0, 5, 50, 50),
        ]);
        c.rmw_locks = Some(vec![lock(
            "session",
            Some(LockProtocol::Ceiling),
            &[("mid", 1), ("lo", 4)],
        )]);
        let v = analyse(&c);
        assert_eq!(r_of(&v, "hi"), Outcome::Meets { r_us: 1 });
        // mid: blocked once by lo's 4, then hi preempts: 2 + 4 + 1 = 7.
        assert_eq!(r_of(&v, "mid"), Outcome::Meets { r_us: 7 });
        // lo: least urgent, no lock blocking; hi and mid preempt: 5 + 1 + 2.
        assert_eq!(r_of(&v, "lo"), Outcome::Meets { r_us: 8 });
    }

    // #6303: a backend task can hold a lock, and blocks like a callback.
    #[test]
    fn a_backend_task_holding_an_rmw_lock_blocks() {
        let mut c = core(vec![task("hi", 0, 0, 1, 10, 10)]);
        c.backend = Some(vec![BackendTask {
            name: "rx".into(),
            level: 1,
            c_us: 4,
            evidence: Evidence::Measured,
            arrival: Arrival {
                period_us: 100,
                jitter_us: 0,
            },
            run: None,
            source: Weakest::Unnamed,
            periodic: true,
        }]);
        c.rmw_locks = Some(vec![lock(
            "session",
            Some(LockProtocol::Inheritance),
            &[("hi", 1), ("rx", 3)],
        )]);
        assert_eq!(r_of(&analyse(&c), "hi"), Outcome::Meets { r_us: 4 });
    }

    // #6303: a lock with no stated protocol, shared across levels, allows
    // unbounded inversion: no bound, with the dim on the verdict. A holder
    // not on the core is no bound either.
    #[test]
    fn an_rmw_lock_with_no_protocol_has_no_bound() {
        let mut c = core(vec![
            task("hi", 0, 0, 1, 10, 10),
            task("lo", 1, 0, 5, 50, 50),
        ]);
        c.rmw_locks = Some(vec![lock("session", None, &[("hi", 1), ("lo", 3)])]);
        let v = analyse(&c);
        let hi = v.iter().find(|x| x.callback == "hi").unwrap();
        assert!(
            matches!(&hi.outcome, Outcome::Unbounded { missing }
                if missing.iter().any(|g| g.dim == "lock-protocol" && g.reason.contains("no protocol"))),
            "{:?}",
            hi.outcome
        );
        assert!(hi.gaps.iter().any(|g| g.dim == "lock-protocol"));
        // lo is the least urgent level: nothing less urgent can block it.
        assert_eq!(r_of(&v, "lo"), Outcome::Meets { r_us: 6 });
        let mut c = core(vec![task("hi", 0, 0, 1, 10, 10)]);
        c.rmw_locks = Some(vec![lock(
            "session",
            Some(LockProtocol::Ceiling),
            &[("hi", 1), ("ghost", 3)],
        )]);
        assert!(matches!(
            r_of(&analyse(&c), "hi"),
            Outcome::Refused { construct, .. } if construct.contains("an invalid fact")
        ));
    }

    // GitHub #6705: a callback whose release is already unbounded (its
    // arrivals have no bound) still gets every gap of its own: here, the io
    // lock it holds. #6711: that lock is a refusal, and a refusal wins over the
    // missing release, because stating the release would not give a bound.
    #[test]
    fn an_unbounded_release_keeps_its_gaps_and_a_refusal_wins_over_it() {
        let mut sub = task("sub", 0, 0, 1, 10, 10);
        let upstream = gap("release", "its arrivals have no bound: upstream");
        sub.unbounded = Some(upstream.clone());
        sub.arrival = None;
        let mut c = core(vec![sub, task("lo", 1, 0, 1, 40, 40)]);
        let mut l = lock("tx", Some(LockProtocol::Inheritance), &[("sub", 1)]);
        l.io = true;
        c.rmw_locks = Some(vec![l]);
        let v = analyse(&c);
        let sub = v.iter().find(|x| x.callback == "sub").unwrap();
        assert!(
            matches!(&sub.outcome, Outcome::Refused { construct, .. }
                if construct.contains("across a socket write")),
            "{:?}",
            sub.outcome
        );
        assert_eq!(sub.rule, "S7.R1");
        assert!(
            sub.gaps.iter().any(|g| g.dim == "rmw-lock-io"),
            "{:?}",
            sub.gaps
        );
        // With nothing else wrong, it has no gap it did not have before.
        c.rmw_locks = Some(vec![]);
        let v = analyse(&c);
        let sub = v.iter().find(|x| x.callback == "sub").unwrap();
        assert!(sub.gaps.iter().all(|g| g.dim != "rmw-lock-io"));
        assert_eq!(
            sub.outcome,
            Outcome::Unbounded {
                missing: vec![upstream]
            }
        );
        assert_eq!(sub.rule, "S7.R5");
    }

    // GitHub #6456: a lock held across a socket write bounds nothing. It
    // refuses its holder's own verdict (its C rests on the network), on a
    // single level as on several, and the verdict of a callback it can
    // block; the dim is `rmw-lock-io`, never `rmw-locks`.
    #[test]
    fn an_rmw_lock_held_across_a_socket_write_refuses_its_holders_and_the_blocked() {
        let io = |users: &[(&str, u64)]| {
            let mut l = lock("tx", Some(LockProtocol::Inheritance), users);
            l.io = true;
            l
        };
        let io_refused = |v: &[Verdict], name: &str| {
            let x = v.iter().find(|x| x.callback == name).unwrap();
            matches!(x.outcome, Outcome::Refused { .. })
                && x.gaps.iter().any(|g| g.dim == "rmw-lock-io")
        };
        // One level: nothing is blocked across levels, and the holder is
        // still refused.
        let mut c = core(vec![task("only", 0, 0, 1, 10, 10)]);
        c.rmw_locks = Some(vec![io(&[("only", 1)])]);
        assert!(io_refused(&analyse(&c), "only"));
        // `hi` takes no io lock but `lo` holds one that `mid` also takes:
        // `mid` is blocked through it, `lo` holds it, `hi` is untouched.
        let mut c = core(vec![
            task("hi", 0, 0, 1, 10, 10),
            task("mid", 1, 0, 1, 20, 20),
            task("lo", 2, 0, 3, 40, 40),
        ]);
        c.rmw_locks = Some(vec![io(&[("mid", 1), ("lo", 3)])]);
        let v = analyse(&c);
        assert!(io_refused(&v, "mid"));
        assert!(io_refused(&v, "lo"));
        assert_eq!(r_of(&v, "hi"), Outcome::Meets { r_us: 1 });
        // `mid` takes no lock itself, and is still blocked through one a
        // more urgent `hi` and a less urgent `lo` hold.
        let mut c = core(vec![
            task("hi", 0, 0, 1, 10, 10),
            task("mid", 1, 0, 1, 20, 20),
            task("lo", 2, 0, 3, 40, 40),
        ]);
        c.rmw_locks = Some(vec![io(&[("hi", 1), ("lo", 3)])]);
        assert!(io_refused(&analyse(&c), "mid"));
        // With every stated section 0 (as an io row states it), the
        // non-holder `mid` is still blocked: the length bounds nothing.
        let mut c = core(vec![
            task("hi", 0, 0, 1, 10, 10),
            task("mid", 1, 0, 1, 20, 20),
            task("lo", 2, 0, 3, 40, 40),
        ]);
        c.rmw_locks = Some(vec![io(&[("hi", 0), ("lo", 0)])]);
        assert!(io_refused(&analyse(&c), "mid"));
        // The same lock without `io` blocks `mid` by `lo`'s section only.
        let mut c = core(vec![
            task("mid", 0, 0, 1, 20, 20),
            task("lo", 1, 0, 3, 40, 40),
        ]);
        c.rmw_locks = Some(vec![lock(
            "tx",
            Some(LockProtocol::Inheritance),
            &[("mid", 1), ("lo", 3)],
        )]);
        assert_eq!(r_of(&analyse(&c), "mid"), Outcome::Meets { r_us: 4 });
    }

    // GitHub #6456: a charged lock's evidence caps the verdict's, the way an
    // execution time's does; one that blocks nothing leaves it alone.
    #[test]
    fn a_charged_lock_caps_the_verdicts_evidence() {
        let mut c = core(vec![
            task("hi", 0, 0, 1, 10, 10),
            task("lo", 1, 0, 3, 50, 50),
        ]);
        let mut l = lock(
            "s",
            Some(LockProtocol::Inheritance),
            &[("hi", 1), ("lo", 3)],
        );
        l.evidence = Evidence::Declared;
        c.rmw_locks = Some(vec![l]);
        let v = analyse(&c);
        let ev = |n: &str| v.iter().find(|x| x.callback == n).unwrap().evidence;
        assert_eq!(ev("hi"), Evidence::Declared);
        assert_eq!(ev("lo"), task("lo", 1, 0, 3, 50, 50).evidence);
    }

    // GitHub #6883 (the simulator's minimal case): `hi` (C 1, T 30) and
    // `lo` (C 2, T 60) share one lock, sections 1 and 2, on a kernel whose
    // release, decision, switch and CRPD are 2 µs each. The simulator saw
    // R(hi) = 14. The bound is `hi`'s own 1 + 6, `lo`'s section 2, and the
    // hand-off: `lo`'s resume (2 + 2 + 2) and the switch back to `hi`
    // (2 + 2 + 2), so 7 + 2 + 12 = 21. Under a ceiling protocol the one
    // section it charges carries the same hand-off.
    #[test]
    fn a_lock_hand_off_charges_the_holders_resume_and_the_switch_back() {
        for protocol in [LockProtocol::Inheritance, LockProtocol::Ceiling] {
            let mut c = core(vec![
                task("hi", 0, 0, 1, 30, 30),
                task("lo", 1, 0, 2, 60, 60),
            ]);
            c.overheads.release = stated(2);
            c.overheads.scheduling = stated(2);
            c.overheads.context_switch = stated(2);
            c.overheads.crpd = stated(2);
            c.rmw_locks = Some(vec![lock("s", Some(protocol), &[("hi", 1), ("lo", 2)])]);
            match r_of(&analyse(&c), "hi") {
                Outcome::Meets { r_us } => {
                    assert!(r_us >= 14, "{protocol:?}: {r_us} under the simulated 14");
                    assert_eq!(r_us, 21, "{protocol:?}");
                }
                other => panic!("{protocol:?}: {other:?}"),
            }
        }
    }

    // GitHub #6883: on a kernel that costs nothing the hand-off is free, so
    // the blocking is the section alone, as before.
    #[test]
    fn a_lock_hand_off_on_a_zero_kernel_costs_nothing() {
        let mut c = core(vec![
            task("hi", 0, 0, 1, 30, 30),
            task("lo", 1, 0, 2, 60, 60),
        ]);
        c.rmw_locks = Some(vec![lock(
            "s",
            Some(LockProtocol::Inheritance),
            &[("hi", 1), ("lo", 2)],
        )]);
        assert_eq!(r_of(&analyse(&c), "hi"), Outcome::Meets { r_us: 3 });
    }

    // GitHub #6883: a holder's stated section longer than its own C is a
    // contradiction, refused under the lock's dim; a class's one section is
    // instead cut to each member's C, since a member cannot hold the lock
    // longer than it runs.
    #[test]
    fn a_critical_section_longer_than_its_holders_c_is_refused() {
        let mut c = core(vec![
            task("hi", 0, 0, 1, 30, 30),
            task("lo", 1, 0, 1, 60, 60),
        ]);
        c.rmw_locks = Some(vec![lock(
            "s",
            Some(LockProtocol::Inheritance),
            &[("hi", 1), ("lo", 2)],
        )]);
        let v = analyse(&c);
        let hi = v.iter().find(|x| x.callback == "hi").unwrap();
        assert!(
            matches!(&hi.outcome, Outcome::Refused { construct, rule, .. }
                if construct.contains("`lo`") && *rule == SECTION_WITHIN_C_RULE),
            "{:?}",
            hi.outcome
        );
        assert!(hi.gaps.iter().any(|g| g.dim == "rmw-locks"));

        let class = RmwLockFact {
            name: "s".into(),
            protocol: Some(LockProtocol::Inheritance),
            io: false,
            nests: Some(false),
            evidence: Evidence::Declared,
            users: vec![HolderUse {
                holder: Holder::Callbacks {
                    class: CallbackClass::Callbacks,
                },
                cs_us: 5,
            }],
        };
        let cut: Vec<(String, u64)> = expand_rmw_locks(&c, std::slice::from_ref(&class))[0]
            .users
            .iter()
            .map(|u| (u.holder.clone(), u.cs_us))
            .collect();
        assert_eq!(cut, [("hi".into(), 1), ("lo".into(), 1)]);
    }

    // GitHub #6884 (the simulator's nested chain, zero kernel): `hi` (C 1),
    // `mid` (C 4) and `lo` (C 3); lock A held by `hi` 1 and `mid` 4, lock B
    // by `mid` 2 and `lo` 3, both inheritance. `mid` takes B inside A, so
    // `hi` waits on A for `mid`, which waits on B for `lo`: the simulator saw
    // R(hi) = 6, and A's own section gives 5. With nesting unstated the
    // bound is a missing fact naming A; stated, it is refused; stated
    // absent, the sections are charged as before.
    fn nested_chain(a_nests: Option<bool>) -> Core {
        let mut c = core(vec![
            task("hi", 0, 0, 1, 100, 100),
            task("mid", 1, 0, 4, 100, 100),
            task("lo", 2, 0, 3, 100, 100),
        ]);
        let mut a = lock(
            "A",
            Some(LockProtocol::Inheritance),
            &[("hi", 1), ("mid", 4)],
        );
        a.nests = a_nests;
        let b = lock(
            "B",
            Some(LockProtocol::Inheritance),
            &[("mid", 2), ("lo", 3)],
        );
        c.rmw_locks = Some(vec![a, b]);
        c
    }

    #[test]
    fn a_nested_lock_chain_has_no_bound_unless_the_lock_states_it_does_not_nest() {
        let v = analyse(&nested_chain(None));
        let hi = v.iter().find(|x| x.callback == "hi").unwrap();
        assert!(
            matches!(&hi.outcome, Outcome::Unbounded { missing }
                if missing.iter().any(|g| g.dim == "rmw-locks"
                    && g.reason.contains("`A`") && g.reason.contains("`nests`"))),
            "{:?}",
            hi.outcome
        );
        assert!(hi.gaps.iter().any(|g| g.dim == "rmw-locks"));

        let v = analyse(&nested_chain(Some(true)));
        let hi = v.iter().find(|x| x.callback == "hi").unwrap();
        assert!(
            matches!(&hi.outcome, Outcome::Refused { construct, rule, .. }
                if construct.contains("`A`") && *rule == NESTED_LOCK_RULE),
            "{:?}",
            hi.outcome
        );

        let v = analyse(&nested_chain(Some(false)));
        assert_eq!(r_of(&v, "hi"), Outcome::Meets { r_us: 5 });
    }

    // GitHub #6884: a ceiling protocol never lets a job wait inside a
    // section, so on a core whose every lock is under one the chain cannot
    // form and nesting needs no premise; one inheritance lock beside them
    // brings it back.
    #[test]
    fn a_core_whose_every_lock_is_under_a_ceiling_needs_no_nesting_premise() {
        let mut c = nested_chain(None);
        for l in c.rmw_locks.as_mut().unwrap() {
            l.protocol = Some(LockProtocol::Ceiling);
            l.nests = None;
        }
        // Blocked once in all, by the longest section that reaches it: 4.
        assert_eq!(r_of(&analyse(&c), "hi"), Outcome::Meets { r_us: 5 });
        c.rmw_locks.as_mut().unwrap()[1].protocol = Some(LockProtocol::Inheritance);
        assert!(matches!(
            r_of(&analyse(&c), "hi"),
            Outcome::Unbounded { .. }
        ));
    }

    // GitHub #6456: a stated class names every task on the core; a backend
    // task the core does not carry is left out (its work is the
    // `rmw-backend` gap), and one it carries is kept.
    #[test]
    fn a_stated_lock_expands_against_the_core() {
        let mut c = core(vec![task("a", 0, 0, 2, 10, 10), task("b", 1, 0, 2, 10, 10)]);
        let fact = RmwLockFact {
            name: "s".into(),
            protocol: Some(LockProtocol::Inheritance),
            io: false,
            nests: Some(false),
            evidence: Evidence::Declared,
            users: vec![
                HolderUse {
                    holder: Holder::Callbacks {
                        class: CallbackClass::Callbacks,
                    },
                    cs_us: 2,
                },
                HolderUse {
                    holder: Holder::Task { name: "rx".into() },
                    cs_us: 7,
                },
            ],
        };
        let holders = |c: &Core| -> Vec<(String, u64)> {
            expand_rmw_locks(c, std::slice::from_ref(&fact))[0]
                .users
                .iter()
                .map(|u| (u.holder.clone(), u.cs_us))
                .collect()
        };
        // The backend's tasks unstated: the task holder is left out.
        c.backend = None;
        assert_eq!(holders(&c), [("a".into(), 2), ("b".into(), 2)]);
        c.backend = Some(vec![BackendTask {
            name: "rx".into(),
            level: 0,
            c_us: 1,
            evidence: Evidence::Measured,
            arrival: Arrival {
                period_us: 100,
                jitter_us: 0,
            },
            run: None,
            source: Weakest::Unnamed,
            periodic: true,
        }]);
        assert_eq!(
            holders(&c),
            [("a".into(), 2), ("b".into(), 2), ("rx".into(), 7)]
        );
        // Once the backend's tasks are stated, a holder none of them is
        // stays, and the verdict refuses it by name.
        c.backend.as_mut().unwrap()[0].name = "renamed".into();
        assert_eq!(
            holders(&c),
            [("a".into(), 2), ("b".into(), 2), ("rx".into(), 7)]
        );
        c.rmw_locks = Some(expand_rmw_locks(&c, std::slice::from_ref(&fact)));
        let v = analyse(&c);
        let a = v.iter().find(|x| x.callback == "a").unwrap();
        assert!(
            matches!(&a.outcome, Outcome::Refused { construct, .. } if construct.contains("`rx`")),
            "{:?}",
            a.outcome
        );
        assert!(a.gaps.iter().any(|g| g.dim == "rmw-locks"));
    }

    // GitHub #6456: the one spelling of a lock row refuses what it does not
    // know, so a fact a reader would drop is never dropped silently.
    #[test]
    fn a_lock_row_refuses_an_unknown_key_or_value() {
        let rows = |text: &str| -> Result<Vec<RmwLockFact>, String> {
            let t: toml::Table = toml::from_str(text).unwrap();
            RmwLockFact::parse_rows(&t["locks"], "locks")
        };
        let ok = "locks = [{ name = \"tx\", protocol = \"inheritance\", io = true, \
                  evidence = \"declared\", users = [{ holder = { kind = \"callbacks\", \
                  class = \"callbacks\" }, cs_us = 0 }] }]";
        let got = rows(ok).unwrap();
        assert_eq!(
            RmwLockFact::parse_rows(&RmwLockFact::render_rows(&got), "x").unwrap(),
            got
        );
        assert_eq!(got[0].nests, None);
        let nests = rows(&ok.replace("io = true", "io = true, nests = false")).unwrap();
        assert_eq!(nests[0].nests, Some(false));
        assert_eq!(
            RmwLockFact::parse_rows(&RmwLockFact::render_rows(&nests), "x").unwrap(),
            nests
        );
        for (word, protocol) in [
            ("ceiling", LockProtocol::Ceiling),
            ("same_level", LockProtocol::SameLevel),
            ("mrsp", LockProtocol::MrsP),
        ] {
            let got = rows(&ok.replace("inheritance", word)).unwrap();
            assert_eq!(got[0].protocol, Some(protocol));
            assert_eq!(
                RmwLockFact::parse_rows(&RmwLockFact::render_rows(&got), "x").unwrap(),
                got
            );
        }
        for bad in [
            ok.replace("io = true", "io = true, color = 1"),
            ok.replace("io = true", "io = true, nests = \"no\""),
            ok.replace("\"inheritance\"", "\"priority\""),
            ok.replace("\"declared\"", "\"guessed\""),
            ok.replace("class = \"callbacks\"", "class = \"publishers\""),
            ok.replace("cs_us = 0", "cs_us = -1"),
        ] {
            assert!(rows(&bad).is_err(), "{bad}");
        }
    }

    // #6458 (S7.R8-wh). κ (C 6, T 10) on level 1 under h (C 5, T 14) on
    // level 0, U = 0.957. By hand: the level-1 busy period is 11 → 17 → 22
    // → 28, so N = 3 jobs. Job 1 starts at 5 (h first) and ends at 11.
    // Job 2 (released 10) starts at 11, is preempted by h at 14 and ends
    // at 22: R = 12. Job 3 (released 20) starts at 22 and ends at 28: R = 8.
    // Against D = 11 only the second job of a busy period misses.
    fn weakly_hard_set(tol: Option<MissTolerance>) -> Core {
        let mut k = task("k", 1, 0, 6, 10, 11);
        k.miss = tol;
        core(vec![task("h", 0, 0, 5, 14, 14), k])
    }

    fn tolerate(m: u32, k: u32) -> Option<MissTolerance> {
        Some(MissTolerance {
            in_window: Some((m, k)),
            consecutive: None,
        })
    }

    #[test]
    fn a_busy_period_bounds_each_of_its_jobs() {
        let h = Load {
            c: 5,
            arrival: Arrival {
                period_us: 14,
                jitter_us: 0,
            },
            carry_in: 0,
        };
        let per_job = busy_period_jobs(
            Arrival {
                period_us: 10,
                jitter_us: 0,
            },
            6,
            0,
            0,
            std::slice::from_ref(&h),
            std::slice::from_ref(&h),
        )
        .unwrap();
        assert_eq!(per_job, vec![11, 12, 8]);
    }

    #[test]
    fn a_hard_deadline_misses_where_a_tolerance_admits() {
        // No tolerance: the second job's 12 exceeds 11.
        assert!(matches!(
            r_of(&analyse(&weakly_hard_set(None)), "k"),
            Outcome::Misses { r_us: Some(12), .. }
        ));
        // Any 3 jobs: the second job of one busy period, then a busy period
        // of two jobs (meets, misses), so m̂ = 2 (hand DP: tail 1 + 1).
        assert_eq!(
            r_of(&analyse(&weakly_hard_set(tolerate(2, 3))), "k"),
            Outcome::MeetsWeaklyHard {
                r_us: 12,
                misses_in_k: Some((2, 3)),
                consecutive: None,
            }
        );
        // Any 10 jobs: at best one miss per two jobs, m̂ = 5.
        assert_eq!(
            r_of(&analyse(&weakly_hard_set(tolerate(5, 10))), "k"),
            Outcome::MeetsWeaklyHard {
                r_us: 12,
                misses_in_k: Some((5, 10)),
                consecutive: None,
            }
        );
    }

    #[test]
    fn a_tolerance_one_below_the_bound_is_refused() {
        // m̂ = 2 in any 3, so m = 1 is refused, naming both.
        match r_of(&analyse(&weakly_hard_set(tolerate(1, 3))), "k") {
            Outcome::Misses {
                r_us: Some(12),
                why,
            } => {
                assert!(why.contains("up to 2 of any 3"), "{why}");
                assert!(why.contains("above the 1 tolerated"), "{why}");
            }
            o => panic!("{o:?}"),
        }
        assert!(matches!(
            r_of(&analyse(&weakly_hard_set(tolerate(4, 10))), "k"),
            Outcome::Misses { .. }
        ));
    }

    #[test]
    fn misses_in_a_row_are_bounded_by_the_runs_inside_a_busy_period() {
        let run = |c| {
            weakly_hard_set(Some(MissTolerance {
                in_window: None,
                consecutive: Some(c),
            }))
        };
        // The first job meets, so a run cannot cross a busy period's start:
        // the longest run is the one miss inside it.
        assert_eq!(
            r_of(&analyse(&run(1)), "k"),
            Outcome::MeetsWeaklyHard {
                r_us: 12,
                misses_in_k: None,
                consecutive: Some(1),
            }
        );
        assert!(matches!(
            r_of(&analyse(&run(0)), "k"),
            Outcome::Misses { .. }
        ));
    }

    #[test]
    fn a_first_job_that_misses_leaves_runs_unbounded() {
        // κ alone, C 6 > D 5: every job misses; busy periods of one job
        // each repeat, so misses in a row have no bound, and any K jobs
        // can all miss.
        let mut k = task("k", 0, 0, 6, 10, 5);
        k.miss = Some(MissTolerance {
            in_window: None,
            consecutive: Some(1_000),
        });
        match r_of(&analyse(&core(vec![k.clone()])), "k") {
            Outcome::Misses { why, .. } => assert!(why.contains("without end"), "{why}"),
            o => panic!("{o:?}"),
        }
        k.miss = tolerate(9, 10);
        assert!(matches!(
            r_of(&analyse(&core(vec![k.clone()])), "k"),
            Outcome::Misses { .. }
        ));
        k.miss = tolerate(10, 10);
        assert_eq!(
            r_of(&analyse(&core(vec![k])), "k"),
            Outcome::MeetsWeaklyHard {
                r_us: 6,
                misses_in_k: Some((10, 10)),
                consecutive: None,
            }
        );
    }

    #[test]
    fn a_tolerance_is_not_counted_where_busy_periods_are_linked() {
        // GitHub #7428: a callback that waits for the rest of a pass has the
        // wait in the bound of each of its jobs, so its misses count. Alone
        // in its level it waits for nobody, so the count is the same.
        let mut c = weakly_hard_set(tolerate(2, 3));
        let joins = r_of(&analyse(&c), "k");
        c.tasks[1].extra_pass = true;
        assert_eq!(r_of(&analyse(&c), "k"), joins);
        assert!(matches!(joins, Outcome::MeetsWeaklyHard { .. }));
        // A queue that can overwrite loses samples the count does not see:
        // R 12 against T 10 is two arrivals, over a depth of 1.
        let mut c = weakly_hard_set(tolerate(2, 3));
        c.tasks[1].queue = Queue::KeepLast { depth: 1 };
        match r_of(&analyse(&c), "k") {
            Outcome::Misses { why, .. } => assert!(why.contains("overwrite"), "{why}"),
            o => panic!("{o:?}"),
        }
        // A depth that holds the backlog keeps the admission.
        c.tasks[1].queue = Queue::KeepLast { depth: 2 };
        assert!(matches!(
            r_of(&analyse(&c), "k"),
            Outcome::MeetsWeaklyHard { .. }
        ));
    }

    #[test]
    fn the_miss_count_tries_every_split_of_the_window() {
        let f = false;
        let t = true;
        // [meet, miss, meet]: windows of 1..=6 jobs.
        let got: Vec<usize> = (1..=6).map(|k| most_misses_in(&[f, t, f], k)).collect();
        assert_eq!(got, vec![1, 1, 2, 2, 3, 3]);
        // [meet, meet, miss, miss]: a whole busy period of four, or its tail
        // of two then the next one's head.
        assert_eq!(most_misses_in(&[f, f, t, t], 2), 2);
        assert_eq!(most_misses_in(&[f, f, t, t], 4), 2);
        // Tail (miss, miss) + a busy period of three (meet, meet, miss) = 3.
        assert_eq!(most_misses_in(&[f, f, t, t], 5), 3);
        assert_eq!(longest_miss_run(&[f, f, t, t]), Some(2));
        assert_eq!(longest_miss_run(&[t, f]), None);
        assert_eq!(most_misses_in(&[f, f], 7), 0);
    }

    // Golden: three in ONE level, rank order A < B < C, each arrival able to
    // join the running pass, and each period above one whole pass (6), so no
    // job is released in the pass its last one ran in. A is blocked by one
    // started job of the longest less urgent member, C (3): start s = 3,
    // R = 3 + 1 = 4 ≤ 4. B: blocked by C (3), A ahead: s = 3 + 1 = 4,
    // R = 4 + 2 = 6 > 5: misses.
    #[test]
    fn golden_one_level_runs_to_completion() {
        let v = analyse(&core(vec![
            task("A", 0, 0, 1, 10, 4),
            task("B", 0, 1, 2, 15, 5),
            task("C", 0, 2, 3, 30, 30),
        ]));
        assert_eq!(r_of(&v, "A"), Outcome::Meets { r_us: 4 });
        assert!(matches!(
            r_of(&v, "B"),
            Outcome::Misses { r_us: Some(6), .. }
        ));
    }

    // GitHub #7428, the case it reports: an urgent timer h (C 1, T 10, D 8)
    // and three less urgent subscriptions of C 4. h due just after the front
    // of a pass waits for all three: R = 3·4 + 1 = 13. It read 5, one blocking
    // job. nros-node's `no_response_exceeds_the_analysis_bound` runs this set
    // on the executor and measures 12 (its due instant is 1 ms later).
    #[test]
    fn a_timer_waits_for_the_rest_of_the_pass_it_comes_due_in() {
        let mut h = task("h", 0, 0, 1_000, 10_000, 8_000);
        h.extra_pass = true;
        let v = analyse(&core(vec![
            h,
            task("a", 0, 1, 4_000, 100_000, 100_000),
            task("b", 0, 2, 4_000, 100_000, 100_000),
            task("c", 0, 3, 4_000, 100_000, 100_000),
        ]));
        assert!(
            matches!(
                r_of(&v, "h"),
                Outcome::Misses {
                    r_us: Some(13_000),
                    ..
                }
            ),
            "{:?}",
            r_of(&v, "h")
        );
    }

    // GitHub #7428, the second case: a callback that can join a running pass
    // waits when its slot has already run in it. x (C 1, T 6) with y and z of
    // C 4 below it: x runs, then y and z take 8, and x's next release at 6
    // waits for them. At T 9 the pass (9) is over first, and x is blocked by
    // one job at most.
    #[test]
    fn a_callback_released_again_in_its_pass_waits_for_the_next() {
        let x_with = |t: u64| {
            r_of(
                &analyse(&core(vec![
                    task("x", 0, 0, 1, t, 100),
                    task("y", 0, 1, 4, 100, 100),
                    task("z", 0, 2, 4, 100, 100),
                ])),
                "x",
            )
        };
        assert_eq!(x_with(9), Outcome::Meets { r_us: 5 });
        assert_eq!(x_with(8), Outcome::Meets { r_us: 9 });
    }

    // GitHub #7428: each backlogged job waits a pass of its own. h (C 1, T 4)
    // and l (C 5, T 7) below it. The wait was charged once however many of
    // h's jobs queued behind it.
    #[test]
    fn every_backlogged_job_waits_a_pass_of_its_own() {
        let mut h = task("h", 0, 0, 1, 4, 100);
        h.extra_pass = true;
        let v = analyse(&core(vec![h, task("l", 0, 1, 5, 7, 100)]));
        // U = 1/4 + 5/7 < 1, and yet h can fall behind: one of its jobs per
        // pass of up to 6.
        match r_of(&v, "h") {
            Outcome::Meets { r_us } => assert!(r_us > 6, "R = {r_us}"),
            Outcome::Misses { .. } => {}
            o => panic!("{o:?}"),
        }
    }

    // The new analysis agrees with `levels::response_time` wherever both
    // apply (no jitter, no overhead, direct service).
    #[test]
    fn agrees_with_the_band_merging_analysis() {
        use crate::levels::{Job, response_time};
        let specs = [(1, 4, 4), (2, 6, 6), (3, 12, 12), (1, 20, 20)];
        // Bands: {0}, {1, 2}, {3}.
        let bands = [(0, 0), (1, 2), (1, 2), (3, 3)];
        let jobs: Vec<Job> = specs
            .iter()
            .enumerate()
            .map(|(i, (c, t, d))| Job {
                callback: format!("j{i}"),
                rank: i,
                c: *c,
                t: *t,
                d: *d,
                carry_in: 0,
                run: *c,
                waits: i == 1,
                bursts: false,
            })
            .collect();
        let level = [0, 1, 1, 2];
        let tasks: Vec<Task> = specs
            .iter()
            .enumerate()
            .map(|(i, (c, t, d))| {
                let mut x = task(&format!("j{i}"), level[i], i, *c, *t, *d);
                x.extra_pass = i == 1;
                x
            })
            .collect();
        let v = analyse(&core(tasks));
        let mut bounded = 0;
        for (i, (top, bottom)) in bands.iter().enumerate() {
            let old = response_time(&jobs, i, *top, *bottom);
            let new = match r_of(&v, &format!("j{i}")) {
                Outcome::Meets { r_us } => Some(r_us),
                _ => None,
            };
            assert_eq!(old, new, "job {i}");
            bounded += usize::from(new.is_some());
        }
        assert!(bounded >= 2, "the comparison is not vacuous");
    }

    // GitHub #7428 -- a callback that waits for a pass behind the kernel's
    // server gets no bound: an arrival, alone or not, and a timer that shares
    // its level. A timer alone waits for no other callback and keeps its
    // bound.
    #[test]
    fn a_callback_that_waits_behind_the_kernels_server_has_no_bound() {
        let outcome = |timer: bool, shared: bool| {
            let mut k = task("k", 0, 0, 2, 100, 100);
            k.service = Service::KernelServer { q: 2, p: 10 };
            k.extra_pass = true;
            k.tick_released = timer;
            let mut tasks = vec![k];
            if shared {
                tasks.push(task("mate", 0, 1, 1, 100, 100));
            }
            r_of(&analyse(&core(tasks)), "k")
        };
        for (timer, shared) in [(false, false), (false, true), (true, true)] {
            assert!(
                matches!(outcome(timer, shared), Outcome::Refused { .. }),
                "timer {timer}, shared {shared}: {:?}",
                outcome(timer, shared)
            );
        }
        assert!(matches!(outcome(true, false), Outcome::Meets { .. }));
    }

    // GitHub #7428 -- a callback that waits is counted with its members' own
    // response bounds, so it is no stronger than what those rest on, though
    // it meets none of it itself: here less urgent work that only the member
    // cannot preempt, with a declared C. A member's lock reaches it anyway.
    #[test]
    fn a_waiting_callback_carries_its_members_evidence() {
        let me_of = |lock_declared: bool, blocker_declared: bool| {
            let mut me = task("me", 0, 0, 1, 40, 40);
            me.extra_pass = true;
            let mut mate = task("mate", 0, 1, 2, 40, 40);
            mate.np_with = vec!["below".into()];
            let mut below = task("below", 1, 0, 3, 100, 100);
            if blocker_declared {
                below.evidence = Evidence::Declared;
            }
            let mut c = core(vec![me, mate, below]);
            let mut l = lock(
                "session",
                Some(LockProtocol::Inheritance),
                &[("mate", 1), ("below", 1)],
            );
            if lock_declared {
                l.evidence = Evidence::Declared;
            }
            c.rmw_locks = Some(vec![l]);
            let v = analyse(&c)
                .into_iter()
                .find(|v| v.callback == "me")
                .unwrap();
            assert!(matches!(v.outcome, Outcome::Meets { .. }), "{v:?}");
            (v.evidence, v.weakest)
        };
        assert_eq!(me_of(false, false), (Evidence::Measured, None));
        for (lock_declared, blocker_declared) in [(true, false), (false, true)] {
            let (evidence, weakest) = me_of(lock_declared, blocker_declared);
            assert_eq!(
                evidence,
                Evidence::Declared,
                "lock {lock_declared}, blocker {blocker_declared}"
            );
            assert!(weakest.is_some(), "it names what is weakest");
        }
    }

    /// The less urgent subscription `l` of 4 every 20, late by up to `jitter`,
    /// beside `h`, 1 every 100.
    fn beside_a_subscription(jitter_us: u64) -> Vec<Task> {
        let mut l = task("l", 0, 1, 4, 20, 100);
        l.arrival = Some(Arrival {
            period_us: 20,
            jitter_us,
        });
        l.bursts = true;
        vec![task("h", 0, 0, 1, 100, 100), l]
    }

    fn burst_gap(v: &[Verdict], name: &str) -> Option<String> {
        let v = v.iter().find(|v| v.callback == name).unwrap();
        let g = v.gaps.iter().find(|g| g.dim == "message-burst")?;
        assert!(
            matches!(
                &v.outcome,
                Outcome::Unbounded { .. }
                    | Outcome::Refused { .. }
                    | Outcome::Misses { r_us: None, .. }
            ),
            "{v:?}"
        );
        Some(g.reason.clone())
    }

    // GitHub #7449 -- one dispatch takes every message that waits, so three
    // of `l` hold up `h` for 12, not 4. No bound where two can wait together.
    // `l` responds within 1 + 4 = 5 of its release: with J ≤ 14 that is below
    // its period of 20 from the nominal one, and one message at a time holds.
    // At J = 15 it reaches 20 exactly, so one message can be done as the next
    // arrives, and the same dispatch takes that one too: no bound.
    #[test]
    fn a_subscription_whose_messages_can_wait_together_leaves_no_bound() {
        for (jitter, bounded) in [(0, true), (14, true), (15, false), (16, false), (40, false)] {
            let v = analyse(&core(beside_a_subscription(jitter)));
            if bounded {
                assert_eq!(r_of(&v, "h"), Outcome::Meets { r_us: 5 }, "J = {jitter}");
                assert_eq!(burst_gap(&v, "l"), None);
            } else {
                for n in ["h", "l"] {
                    let why = burst_gap(&v, n).unwrap_or_else(|| panic!("J = {jitter}: {v:?}"));
                    assert!(why.contains("`l`") && why.contains("period of 20"), "{why}");
                }
            }
        }
        // It is judged against its period, whatever deadline it states.
        let mut late = beside_a_subscription(0);
        late[1].d_us = None;
        assert_eq!(r_of(&analyse(&core(late)), "h"), Outcome::Meets { r_us: 5 });
        // One message a dispatch, as a service: the count holds.
        let mut one = beside_a_subscription(40);
        one[1].bursts = false;
        assert_eq!(r_of(&analyse(&core(one)), "h"), Outcome::Meets { r_us: 5 });
    }

    // Only its level: another level preempts between two messages, and alone
    // on a level it delays nobody but itself.
    #[test]
    fn a_burst_costs_only_its_own_level_its_bounds() {
        let mut tasks = beside_a_subscription(40);
        tasks[1].level = 1;
        tasks.push(task("below", 2, 0, 2, 200, 200));
        let v = analyse(&core(tasks));
        for n in ["h", "l", "below"] {
            assert_eq!(burst_gap(&v, n), None, "{n}");
            assert!(matches!(r_of(&v, n), Outcome::Meets { .. }), "{n}: {v:?}");
        }
    }

    // Behind the executor's server a burst runs past the budget, so what is
    // less urgent is held up too, and `l` states no spacing of its own.
    #[test]
    fn a_burst_behind_the_executors_budget_reaches_less_urgent_levels() {
        let mut l = task("l", 1, 0, 4, 20, 100);
        l.bursts = true;
        l.arrival = None;
        l.service = Service::ExecutorServer { q: 5, p: 20 };
        let v = analyse(&core(vec![
            task("above", 0, 0, 1, 100, 100),
            l,
            task("below", 2, 0, 2, 200, 200),
        ]));
        assert_eq!(burst_gap(&v, "above"), None);
        let why = burst_gap(&v, "below").expect("held up past the budget");
        assert!(why.contains("least spacing"), "{why}");
    }

    // A topic with two publishers is two streams of one callback, and one
    // dispatch can take a message of each: 3 + 4 ahead of `h`, not 4.
    #[test]
    fn the_streams_of_one_subscription_block_together() {
        let mut tasks = vec![task("h", 0, 0, 1, 100, 100)];
        for (name, c) in [("s".to_string(), 3), (format!("s{STREAM}1"), 4)] {
            let mut t = task(&name, 0, 1, c, 50, 50);
            t.bursts = true;
            tasks.push(t);
        }
        let v = analyse(&core(tasks.clone()));
        assert_eq!(r_of(&v, "h"), Outcome::Meets { r_us: 8 });
        // Two callbacks: one of them blocks.
        tasks[2].name = "s2".into();
        for t in &mut tasks {
            t.bursts = false;
        }
        assert_eq!(
            r_of(&analyse(&core(tasks)), "h"),
            Outcome::Meets { r_us: 5 }
        );
    }

    // Jitter: a 2 µs release jitter on A lets two of its releases land in
    // B's window where one did before. B (C 2, T 6): ⌈(R + 2)/4⌉ releases of
    // A: R = 2 + 1 = 3 → ⌈5/4⌉ = 2 → R = 4 → ⌈6/4⌉ = 2 → 4.
    #[test]
    fn jitter_adds_releases_and_its_own_jitter_to_r() {
        let mut a = task("A", 0, 0, 1, 4, 4);
        a.arrival = Some(Arrival {
            period_us: 4,
            jitter_us: 2,
        });
        let v = analyse(&core(vec![a, task("B", 1, 0, 2, 6, 6)]));
        assert_eq!(r_of(&v, "B"), Outcome::Meets { r_us: 4 });
        // A's own jitter is part of its response from its nominal release.
        assert_eq!(r_of(&v, "A"), Outcome::Meets { r_us: 3 });
    }

    // #6305, the tick: a timer release is rounded to the kernel tick, so a
    // stated 2 µs tick is the 2 µs jitter of the test above. A (C 1, T 4) is
    // timer-released. With no tick, B (C 2, T 6) gives R = 2 + 1 = 3 and A
    // R = 1; with the tick, B gives 4 and A 1 + 2 = 3, as with that jitter.
    #[test]
    fn a_stated_tick_is_release_jitter_on_every_timer() {
        let mut a = task("A", 0, 0, 1, 4, 4);
        a.tick_released = true;
        let tasks = vec![a, task("B", 1, 0, 2, 6, 6)];
        let mut c = core(tasks);
        c.overheads.tick = stated(0);
        let v = analyse(&c);
        assert_eq!(r_of(&v, "B"), Outcome::Meets { r_us: 3 });
        assert_eq!(r_of(&v, "A"), Outcome::Meets { r_us: 1 });
        c.overheads.tick = stated(2);
        let v = analyse(&c);
        assert_eq!(r_of(&v, "B"), Outcome::Meets { r_us: 4 });
        assert_eq!(r_of(&v, "A"), Outcome::Meets { r_us: 3 });
        // It adds to a jitter the timer states itself.
        c.tasks[0].arrival = Some(Arrival {
            period_us: 4,
            jitter_us: 1,
        });
        assert_eq!(r_of(&analyse(&c), "A"), Outcome::Meets { r_us: 4 });
    }

    // #6305: the tick widens only releases the kernel's timer makes. A
    // subscription's release is its input's, so the same tick leaves it alone.
    #[test]
    fn a_tick_leaves_a_release_that_is_not_a_timer_alone() {
        let mut c = core(vec![task("A", 0, 0, 1, 4, 4), task("B", 1, 0, 2, 6, 6)]);
        c.overheads.tick = stated(2);
        let v = analyse(&c);
        assert_eq!(r_of(&v, "B"), Outcome::Meets { r_us: 3 });
        assert_eq!(r_of(&v, "A"), Outcome::Meets { r_us: 1 });
    }

    // #6305: an unstated tick is a gap, never Unanalysable (RFC-0151 D8),
    // and only where a timer is on the core.
    #[test]
    fn an_unstated_tick_is_a_gap_where_a_timer_runs() {
        let tick_gap = |c: &Core| {
            analyse(c)
                .iter()
                .map(|v| v.gaps.iter().any(|g| g.dim == "tick"))
                .collect::<Vec<_>>()
        };
        let mut a = task("A", 0, 0, 1, 4, 4);
        a.tick_released = true;
        let mut c = core(vec![a, task("B", 1, 0, 2, 6, 6)]);
        assert_eq!(tick_gap(&c), [true, true], "interference reaches B too");
        assert_eq!(r_of(&analyse(&c), "B"), Outcome::Meets { r_us: 3 });
        c.overheads.tick = stated(2);
        assert_eq!(tick_gap(&c), [false, false]);
        let c = core(vec![task("A", 0, 0, 1, 4, 4), task("B", 1, 0, 2, 6, 6)]);
        assert_eq!(tick_gap(&c), [false, false], "no timer, no gap");
    }

    // S7.R2b, the case that motivated the debt rule: an 80 ms callback on a
    // 2 ms per 10 ms executor server. To a 1 ms callback per 100 ms below it,
    // it costs ⌈t/10⌉·2 + 80 in a window t, not ⌈t/10⌉·2.
    // R = 1 + 82 → 83 → 1 + 9·2 + 80 = 99 → 1 + 10·2 + 80 = 101 → 101 + ...:
    // ⌈101/10⌉ = 11 → 1 + 22 + 80 = 103 → 11 → 103.
    #[test]
    fn golden_an_executor_server_carries_in_one_job() {
        let mut s = task("served", 0, 0, 80_000, 10_000, 1_000_000);
        s.service = Service::ExecutorServer {
            q: 2_000,
            p: 10_000,
        };
        s.arrival = None;
        let v = analyse(&core(vec![s, task("low", 1, 0, 1_000, 100_000, 200_000)]));
        assert_eq!(r_of(&v, "low"), Outcome::Meets { r_us: 103_000 });
        // Its own bound needs a stated release (#6421 review): with none, its
        // jobs can queue, so its release period is a missing fact, while its
        // load above still counts.
        assert!(
            names_missing(&r_of(&v, "served"), "served-release"),
            "{:?}",
            r_of(&v, "served")
        );
        // Stated, sporadic at 1 s: ⌈80/2⌉·P + P + T(80 − 2) = 400 + 10 + 78
        // = 488 ms; the bound before was P + ⌈80/2⌉·P + C = 490 ms. A trace
        // reaches at most 400 + 80 = 480 (forty refills, then the run).
        let mut st = task("served", 0, 0, 80_000, 1_000_000, 1_000_000);
        st.service = Service::ExecutorServer {
            q: 2_000,
            p: 10_000,
        };
        assert_eq!(
            r_of(&analyse(&core(vec![st])), "served"),
            Outcome::Meets { r_us: 488_000 }
        );
        // A kernel server would cost only (Q, P): ⌈t/10⌉·2 + 1 → R = 3 ms.
        let mut k = task("served", 0, 0, 80_000, 10_000, 1_000_000);
        k.service = Service::KernelServer {
            q: 2_000,
            p: 10_000,
        };
        let v = analyse(&core(vec![k, task("low", 1, 0, 1_000, 100_000, 200_000)]));
        assert_eq!(r_of(&v, "low"), Outcome::Meets { r_us: 3_000 });
        // S7.R2: 2(P − Q) + ⌈C/Q⌉·P = 16 + 400 = 416 ms.
        assert_eq!(r_of(&v, "served"), Outcome::Meets { r_us: 416_000 });
    }

    #[test]
    fn an_absent_number_is_a_missing_fact_never_zero() {
        let mut a = task("A", 0, 0, 1, 4, 4);
        a.c_us = None;
        let v = analyse(&core(vec![a, task("B", 1, 0, 2, 6, 6)]));
        let c_of_a = gap("execution-time", "`A` states no execution time (C)");
        assert_eq!(
            r_of(&v, "A"),
            Outcome::Unbounded {
                missing: vec![c_of_a.clone()]
            }
        );
        // B names the interferer's C, the fact that would bound it.
        assert_eq!(
            r_of(&v, "B"),
            Outcome::Unbounded {
                missing: vec![c_of_a]
            }
        );
    }

    // GitHub #6711: every missing fact is named at once, so stating them all
    // gives a bound, rather than revealing the next one.
    #[test]
    fn every_missing_fact_is_named_at_once() {
        let mut a = task("A", 0, 0, 1, 4, 4);
        a.c_us = None;
        a.d_us = None;
        let mut c = core(vec![a, task("B", 1, 0, 2, 6, 6)]);
        c.interrupts = Some(vec![irq("eth-rx", 1, None)]);
        let dims = |o: Outcome| match o {
            Outcome::Unbounded { missing } => missing.iter().map(|g| g.dim).collect::<Vec<_>>(),
            o => panic!("{o:?}"),
        };
        assert_eq!(
            dims(r_of(&analyse(&c), "A")),
            ["execution-time", "interrupts", "relative-deadline"]
        );
        assert_eq!(
            dims(r_of(&analyse(&c), "B")),
            ["execution-time", "interrupts"]
        );
    }

    #[test]
    fn an_unstated_backend_or_overhead_is_a_gap_on_the_verdict() {
        let mut c = core(vec![task("A", 0, 0, 1, 4, 4)]);
        c.backend = None;
        c.overheads = Overheads::default();
        let v = analyse(&c);
        assert_eq!(v[0].gaps.len(), 2);
        assert_eq!(v[0].outcome, Outcome::Meets { r_us: 1 });
    }

    #[test]
    fn kernel_overhead_and_backend_tasks_interfere() {
        let mut c = core(vec![task("A", 1, 0, 2, 10, 10)]);
        c.overheads.release = stated(1);
        c.backend = Some(vec![BackendTask {
            name: "zenoh-read".into(),
            level: 0,
            c_us: 1,
            evidence: Evidence::Declared,
            arrival: Arrival {
                period_us: 5,
                jitter_us: 0,
            },
            run: None,
            source: Weakest::Unnamed,
            periodic: true,
        }]);
        // A: 2 + 1 overhead; the read task 1 + 1 per release.
        // R = 3 + 2 = 5 → ⌈5/5⌉ = 1 → 5.
        let v = analyse(&c);
        assert_eq!(v[0].outcome, Outcome::Meets { r_us: 5 });
        assert_eq!(v[0].evidence, Evidence::Declared, "the weakest C used");
    }

    // #6328 (RFC-0151 D9): release 1, decision 1, switch 1, CRPD 2. Every
    // job costs 3; a job of a more urgent level costs 4 more for its
    // preemption. A (C 1, T 10) above B (C 2, T 40):
    // A: R = 1 + 3 = 4. B: own 2 + 3 = 5, each A job 1 + 3 + 4 = 8;
    // R = 13 → 5 + 2·8 = 21 → 5 + 3·8 = 29 → 29.
    #[test]
    fn each_overhead_is_charged_where_it_occurs() {
        let mut c = core(vec![task("A", 0, 0, 1, 10, 10), task("B", 1, 0, 2, 40, 40)]);
        c.overheads.release = stated(1);
        c.overheads.scheduling = stated(1);
        c.overheads.context_switch = stated(1);
        c.overheads.crpd = stated(2);
        let v = analyse(&c);
        assert_eq!(r_of(&v, "A"), Outcome::Meets { r_us: 4 });
        assert_eq!(r_of(&v, "B"), Outcome::Meets { r_us: 29 });
        // One number per release (3) would have given B 5 + 3·4 = 17:
        // it under-charges the preemption-heavy callback.
        assert!(
            v.iter()
                .all(|v| v.gaps.iter().all(|g| g.dim != "kernel-overhead"))
        );
    }

    // A job of its own level runs before it, never preempts it: per job only.
    // C behind A at level 0: A 1 + 3, C 1 + 3: R = 8 (12 if A were charged a
    // preemption).
    #[test]
    fn a_job_of_its_own_level_is_not_charged_a_preemption() {
        let mut c = core(vec![task("A", 0, 0, 1, 20, 20), task("C", 0, 1, 1, 20, 20)]);
        c.overheads.release = stated(1);
        c.overheads.scheduling = stated(1);
        c.overheads.context_switch = stated(1);
        c.overheads.crpd = stated(2);
        assert_eq!(r_of(&analyse(&c), "C"), Outcome::Meets { r_us: 8 });
    }

    // The tick handler is an interrupt at the tick period, and every
    // interrupt costs its entry and exit beside its handler. A (C 1, T 20),
    // an interrupt (C 1, T 10), a tick of 5 with a handler of 1, entry and
    // exit 1: R = 1 + (1 + 1) + (1 + 1) = 5.
    #[test]
    fn the_tick_handler_and_interrupt_entry_interfere() {
        let mut c = core(vec![task("A", 0, 0, 1, 20, 20)]);
        c.interrupts = Some(vec![irq("rx", 1, Some(10))]);
        c.overheads.tick = stated(5);
        c.overheads.tick_handler = stated(1);
        c.overheads.interrupt = stated(1);
        assert_eq!(r_of(&analyse(&c), "A"), Outcome::Meets { r_us: 5 });
        // No tick stated: the handler is not charged, and the verdict names
        // the missing period instead of reading it as tickless.
        c.overheads.tick = None;
        let v = analyse(&c);
        assert_eq!(r_of(&v, "A"), Outcome::Meets { r_us: 3 });
        assert!(
            v[0].gaps
                .iter()
                .any(|g| g.dim == "tick" && g.reason.contains("`tick_us`")),
            "{:?}",
            v[0].gaps
        );
        // A kernel with no periodic tick interrupt states a zero handler:
        // nothing charged, no gap.
        c.overheads.tick_handler = stated(0);
        let v = analyse(&c);
        assert_eq!(r_of(&v, "A"), Outcome::Meets { r_us: 3 });
        assert!(
            !v[0].gaps.iter().any(|g| g.dim == "tick"),
            "{:?}",
            v[0].gaps
        );
    }

    // GitHub #6894: a two-level core whose tick handler is stated and whose
    // tick period is not. The urgent task's response is bounded without the
    // handler, and the verdict says so rather than reading the core as
    // tickless.
    #[test]
    fn a_stated_tick_handler_without_a_tick_period_is_a_named_gap() {
        let mut c = core(vec![
            task("hi", 0, 0, 1, 10, 10),
            task("lo", 1, 0, 2, 20, 20),
        ]);
        c.overheads.tick_handler = stated(1);
        c.overheads.interrupt = stated(1);
        for v in analyse(&c) {
            assert!(
                v.gaps
                    .iter()
                    .any(|g| g.dim == "tick" && g.reason.contains("`tick_us`")),
                "{}: {:?}",
                v.callback,
                v.gaps
            );
        }
    }

    // An absent term is a gap naming the key that states it; a stated zero
    // is not absent.
    #[test]
    fn an_unstated_overhead_is_a_gap_that_names_its_key() {
        let mut c = core(vec![task("A", 0, 0, 1, 4, 4)]);
        c.overheads.scheduling = None;
        c.overheads.crpd = None;
        let v = analyse(&c);
        let g: Vec<_> = v[0]
            .gaps
            .iter()
            .filter(|g| g.dim == "kernel-overhead")
            .collect();
        assert_eq!(g.len(), 1, "{g:?}");
        assert!(g[0].reason.contains("`scheduling_us`, `crpd_us`"), "{g:?}");
        assert!(!g[0].reason.contains("release_us"), "{g:?}");
        assert!(!g[0].reason.contains("tick_us"), "the tick has its own gap");
        assert_eq!(v[0].outcome, Outcome::Meets { r_us: 1 });
    }

    // A verdict that charges a measured term names its run; the IPI is not
    // charged, and on a core of a multi-core image it is a gap.
    #[test]
    fn a_measured_term_names_its_run_and_the_ipi_is_a_gap_across_cores() {
        let mut c = core(vec![task("A", 0, 0, 1, 4, 4)]);
        assert!(analyse(&c)[0].runs.is_empty(), "stated terms name no run");
        c.overheads.release = Some(Term {
            us: 1,
            evidence: TermEvidence::Measured { run: "r9".into() },
        });
        c.overheads.context_switch = Some(Term {
            us: 0,
            evidence: TermEvidence::Measured { run: "r9".into() },
        });
        let v = analyse(&c);
        assert_eq!(v[0].runs, ["r9"]);
        assert_eq!(v[0].outcome, Outcome::Meets { r_us: 2 });
        let ipi = |c: &Core| {
            analyse(c)[0]
                .gaps
                .iter()
                .any(|g| g.dim == "kernel-overhead" && g.reason.contains("inter-processor"))
        };
        assert!(!ipi(&c));
        c.spans_cores = true;
        assert!(ipi(&c), "stated or not, the IPI is not charged");
    }

    // GitHub #6307: the bound of a core among several is the bound it has
    // alone, and it says what that leaves out. A refused verdict says it too.
    #[test]
    fn a_core_among_several_says_its_interference_is_not_bounded() {
        let mut c = core(vec![task("A", 0, 0, 1, 4, 4), task("B", 1, 1, 2, 8, 8)]);
        let stated = |v: &Verdict| {
            v.gaps
                .iter()
                .filter(|g| g.dim == "core-interference" && g.reason.contains("not bounded"))
                .count()
        };
        let alone = analyse(&c);
        assert!(alone.iter().all(|v| stated(v) == 0), "{alone:?}");
        c.spans_cores = true;
        let among = analyse(&c);
        assert!(among.iter().all(|v| stated(v) == 1), "{among:?}");
        let outcomes = |v: &[Verdict]| v.iter().map(|v| v.outcome.clone()).collect::<Vec<_>>();
        assert_eq!(outcomes(&among), outcomes(&alone), "no bound moves");
        c.level_order = vec![LevelOrder::Edf];
        assert!(analyse(&c).iter().all(|v| stated(v) == 1));
    }

    #[test]
    fn an_edf_level_is_refused_until_its_test_exists() {
        let mut c = core(vec![task("A", 0, 0, 1, 4, 4)]);
        c.level_order = vec![LevelOrder::Edf];
        assert!(matches!(
            analyse(&c)[0].outcome,
            Outcome::Refused { ref construct, .. } if construct.contains("earliest deadline")
        ));
    }

    #[test]
    fn a_step_that_cannot_join_the_pass_waits_one_more_pass() {
        let mut b = task("B", 0, 1, 2, 12, 12);
        b.extra_pass = true;
        // Without: blocked by nothing, A ahead: R = 1 + 2 = 3. With the rest
        // of a pass to wait for, A can run in it or in B's own pass, and with
        // a period of 12 not in both: R = 3 still (GitHub #7428; it counted A
        // twice, for 4, before a member's own rate bounded it).
        let v = analyse(&core(vec![task("A", 0, 0, 1, 12, 12), b.clone()]));
        assert_eq!(r_of(&v, "B"), Outcome::Meets { r_us: 3 });
        // Less urgent members it would have run before now run first. Each
        // starts at most once more than the jobs competing with B released
        // before B starts (rlm's count, GitHub #7475): over the 15 µs that
        // takes, B releases two, and C's and E's own period of 12 caps each
        // at two jobs: R = 2·3 + 2·4 + 2 = 16. It counted one pass, for 9,
        // before; that count was not proved.
        let v = analyse(&core(vec![
            b,
            task("C", 0, 2, 3, 12, 12),
            task("E", 0, 3, 4, 12, 12),
        ]));
        assert_eq!(
            r_of(&v, "B"),
            Outcome::Misses {
                r_us: Some(16),
                why: "R = 16 µs exceeds D = 12 µs".into(),
            }
        );
    }

    // 133's review of #6211, item 1: the extra pass is preempted by more
    // urgent levels like any work before the job starts. Level 0: A (C 5,
    // T 6). Level 1: `me` (rank 0, C 1, D 20, extra pass) and three members
    // of C 1 behind it. A real trace runs `me` at 23–24 (level 1 only gets
    // one µs in every six), so R = 24 > 20; adding the pass after the fixed
    // point gave Meets(16). Inside it: blocking 1 + pass 3, s = 4 + 5·⌊s/6+1⌋
    // → 29, f = 30.
    #[test]
    fn the_extra_pass_is_preempted_by_more_urgent_levels() {
        let mut me = task("me", 1, 0, 1, 100, 20);
        me.extra_pass = true;
        let v = analyse(&core(vec![
            task("A", 0, 0, 5, 6, 6),
            me,
            task("B", 1, 1, 1, 100, 100),
            task("C2", 1, 2, 1, 100, 100),
            task("C3", 1, 3, 1, 100, 100),
        ]));
        match r_of(&v, "me") {
            Outcome::Misses { r_us: Some(r), .. } => assert!(r >= 24, "R = {r} is below the trace"),
            o => panic!("the traced response is 24 > D = 20, got {o:?}"),
        }
    }

    // 133's review of #6211, item 2: work ahead of an executor server at its
    // own level can starve it. A (rank 0, C 10, T 10) fills level 1, so κ
    // (rank 1, 2 µs per 10 µs) never runs; the bound alone said Meets(22).
    #[test]
    fn an_executor_server_starved_at_its_own_level_is_not_met() {
        let mut k = task("k", 1, 1, 2, 10, 30);
        k.service = Service::ExecutorServer { q: 2, p: 10 };
        k.arrival = None;
        let v = analyse(&core(vec![task("A", 1, 0, 10, 10, 10), k]));
        assert!(
            matches!(r_of(&v, "k"), Outcome::Misses { r_us: None, .. }),
            "{:?}",
            r_of(&v, "k")
        );
    }

    // #6290, 133's review, test 1: the bound is never looser than the one
    // before, on the golden case, both review cases' shapes and a preempted
    // one. Values printed so a reviewer reads them, not only the verdict.
    #[test]
    fn the_s7r2b_bound_is_never_looser_than_before() {
        let hp = |c, t| Load {
            c,
            arrival: Arrival {
                period_us: t,
                jitter_us: 0,
            },
            carry_in: 0,
        };
        // (C, Q, P, J, B, more urgent levels)
        let cases: Vec<(u64, u64, u64, u64, u64, Vec<Load>)> = vec![
            (80_000, 2_000, 10_000, 0, 0, vec![]),
            (2, 2, 10, 0, 0, vec![]),
            (5, 2, 10, 0, 1, vec![hp(1, 6)]),
            (30, 4, 20, 3, 2, vec![hp(2, 7), hp(1, 11)]),
        ];
        for (c, q, p, j, b, pre) in cases {
            let new = match executor_server(
                c,
                u64::MAX,
                q,
                p,
                0,
                j,
                Some(u64::MAX),
                None,
                b,
                &[],
                &pre,
            ) {
                Outcome::Meets { r_us } => r_us,
                o => panic!("C {c}: {o:?}"),
            };
            let old = executor_server_before_6290(c, q, p, j, b, &pre);
            println!("S7.R2b C={c} Q={q} P={p}: before {old} µs, now {new} µs");
            assert!(new <= old, "C {c}: now {new} > before {old}");
        }
    }

    // #6290, test 2: C ≤ Q is exactly 2P + J, more urgent levels or not:
    // T(0) is 0, not the carry-in the fixed point would start from.
    #[test]
    fn a_served_callback_within_its_budget_is_two_periods() {
        let hp = Load {
            c: 3,
            arrival: Arrival {
                period_us: 7,
                jitter_us: 0,
            },
            carry_in: 2,
        };
        assert_eq!(
            executor_server(2, 1_000, 2, 10, 0, 5, Some(1_000), None, 0, &[], &[hp]),
            Outcome::Meets { r_us: 25 }
        );
    }

    // #6290, test 3: the debt term covers one previous job. A κ whose period
    // is at least ⌈C/Q⌉·P (here 30) but shorter than its bound
    // (30 + 10 + 3 = 43) can arrive before the previous debt is repaid, and
    // is refused rather than given the one-job bound.
    #[test]
    fn a_served_callback_whose_jobs_overlap_is_refused() {
        let mut k = task("k", 0, 0, 5, 40, 1_000);
        k.service = Service::ExecutorServer { q: 2, p: 10 };
        let v = analyse(&core(vec![k]));
        match r_of(&v, "k") {
            Outcome::Refused { construct, .. } => {
                assert!(construct.contains("exceeds its period"), "{construct}")
            }
            o => panic!("a κ with R > T was admitted: {o:?}"),
        }
        let mut k = task("k", 0, 0, 5, 43, 1_000);
        k.service = Service::ExecutorServer { q: 2, p: 10 };
        assert_eq!(
            r_of(&analyse(&core(vec![k])), "k"),
            Outcome::Meets { r_us: 43 }
        );
    }

    // 133's review of #6211, item 3: a served callback's own release jitter
    // (where a transport delay enters) is part of its response, as on S7.R1.
    // Kernel server Q 2, P 10, C 2, J 50: 2(10 − 2) + 10 + 50 = 76 > 30.
    #[test]
    fn a_served_callback_counts_its_own_release_jitter() {
        let jittered = Some(Arrival {
            period_us: 100,
            jitter_us: 50,
        });
        let mut k = task("k", 0, 0, 2, 100, 30);
        k.service = Service::KernelServer { q: 2, p: 10 };
        k.arrival = jittered;
        assert_eq!(
            analyse(&core(vec![k]))[0].outcome,
            Outcome::Misses {
                r_us: Some(76),
                why: "R = 76 µs exceeds D = 30 µs".into()
            }
        );
        // Executor server, same numbers (#6290): ⌈2/2⌉·10 + 10 + T(0) + 50
        // = 70; the jitter is counted, as before (was 10 + 10 + 2 + 50 = 72).
        let mut e = task("e", 0, 0, 2, 100, 100);
        e.service = Service::ExecutorServer { q: 2, p: 10 };
        e.arrival = jittered;
        assert_eq!(
            analyse(&core(vec![e]))[0].outcome,
            Outcome::Meets { r_us: 70 }
        );
    }

    // 133's review of #6211, item 4: a zero period or a bad server on an
    // INTERFERING callback is refused, naming it, rather than dividing by
    // zero.
    #[test]
    fn a_zero_period_on_an_interferer_is_refused_as_an_invalid_fact() {
        let mut z = task("zero", 0, 0, 1, 4, 4);
        z.arrival = Some(Arrival {
            period_us: 0,
            jitter_us: 0,
        });
        let v = analyse(&core(vec![z, task("B", 1, 0, 2, 6, 6)]));
        assert!(
            matches!(r_of(&v, "B"), Outcome::Refused { construct, rule, .. }
                if construct.contains("`zero`") && rule == PERIOD_BACKSTOP_RULE)
        );
        let mut s = task("srv", 0, 0, 1, 4, 4);
        s.service = Service::ExecutorServer { q: 1, p: 0 };
        let v = analyse(&core(vec![s, task("B", 1, 0, 2, 6, 6)]));
        assert!(
            matches!(r_of(&v, "B"), Outcome::Refused { construct, rule, .. }
                if construct.contains("`srv`") && rule == BUDGET_RULE)
        );
    }

    #[test]
    fn overload_never_lets_up() {
        let v = analyse(&core(vec![
            task("A", 0, 0, 3, 4, 4),
            task("B", 1, 0, 2, 4, 4),
        ]));
        assert!(matches!(r_of(&v, "B"), Outcome::Misses { r_us: None, .. }));
    }

    // L7.2 sustainability: a shorter C or a longer period never raises any
    // response time (small exhaustive sweep).
    #[test]
    fn shorter_work_never_raises_a_bound() {
        let base = [(1, 5, 5, 0), (2, 8, 8, 1), (1, 9, 9, 1), (2, 20, 20, 2)];
        let build = |s: &[(u64, u64, u64, usize)]| {
            core(
                s.iter()
                    .enumerate()
                    .map(|(i, (c, t, d, l))| task(&format!("t{i}"), *l, i, *c, *t, *d))
                    .collect(),
            )
        };
        let r = |o: &Outcome| match o {
            Outcome::Meets { r_us } => *r_us,
            Outcome::Misses { r_us: Some(r), .. } => *r,
            _ => u64::MAX,
        };
        let before = analyse(&build(&base));
        for i in 0..base.len() {
            for shorter in [true, false] {
                let mut s = base;
                if shorter {
                    s[i].0 = s[i].0.saturating_sub(1).max(1);
                } else {
                    s[i].1 += 3;
                }
                let after = analyse(&build(&s));
                for (b, a) in before.iter().zip(&after) {
                    assert!(
                        r(&a.outcome) <= r(&b.outcome),
                        "{} after changing t{i}",
                        a.callback
                    );
                }
            }
        }
    }

    /// The S7 input built from one core's levels and M1.
    mod from_levels {
        use super::super::*;
        use crate::{
            callback_record::{CallbackKind, CallbackRecord, ReleaseKind, ReleaseSource, Rule},
            levels::{Level, LevelMember, LevelMethod, LevelPlan},
        };

        fn record(callback: &str, node: &str, release: ReleaseKind) -> CallbackRecord {
            CallbackRecord {
                exec_refused: None,
                suspension: None,
                callback: callback.into(),
                node: node.into(),
                kind: CallbackKind::Timer,
                rule: Rule::S1R1,
                release_rule: None,
                release,
                source: ReleaseSource::TimerRate,
                reason: None,
                period_us: Some(10_000),
                jitter_us: Some(50),
                deadline_us: Some(10_000),
                deadline_stated: false,
                miss: None,
                exec_us: Some(1_000),
                exec_evidence: None,
                budget_us: None,
                budget_period_us: None,
                inherited_from: vec![],
                service_peers: Vec::new(),
                queue_depth: None,
                queue_shared_by: None,
            }
        }

        fn plan() -> LevelPlan {
            let member = |node: &str, rank| LevelMember {
                node: node.into(),
                groups: Vec::new(),
                rank,
                priority: 0,
                sched_task: None,
            };
            let level = |index, members| Level {
                index,
                priority: 0,
                threshold: 0,
                members,
                sched_tasks: vec![],
                best_effort: vec![],
            };
            LevelPlan {
                core: Some(1),
                max_levels: 4,
                cap_source: "platform",
                method: LevelMethod::PerRank,
                levels: vec![
                    level(0, vec![member("/a", 0)]),
                    level(1, vec![member("/b", 1), member("/c", 2)]),
                ],
                degradations: vec![],
            }
        }

        fn m1() -> Vec<CallbackRecord> {
            let mut served = record("/b/srv", "/b", ReleaseKind::Served);
            served.kind = CallbackKind::Subscription;
            served.period_us = None;
            served.jitter_us = None;
            served.budget_us = Some(500);
            served.budget_period_us = Some(5_000);
            let mut lost = record("/c/in", "/c", ReleaseKind::Unanalysable);
            lost.kind = CallbackKind::Subscription;
            lost.reason = Some("no rate".into());
            vec![
                record("/a/tick", "/a", ReleaseKind::Periodic),
                record("/a/once", "/a", ReleaseKind::OneShot),
                served,
                lost,
                record("/z/tick", "/z", ReleaseKind::Periodic),
            ]
        }

        // GitHub #7428 -- a timer waits whatever the RMW and the executor
        // state; `/b/srv` is served by the executor, so its slot is gated.
        fn only_timers_wait(c: &Core) -> bool {
            c.tasks.iter().all(|t| {
                t.extra_pass
                    == (t.name.ends_with("/tick")
                        || matches!(t.service, Service::ExecutorServer { .. }))
            })
        }

        fn task<'a>(c: &'a Core, name: &str) -> &'a Task {
            c.tasks.iter().find(|t| t.name == name).unwrap()
        }

        /// A service client whose issuers are bounded has no derived
        /// response arrivals: its own verdict is refused, naming it, and the
        /// callbacks it can delay are not bounded by a least-spacing record
        /// (GitHub #6813).
        #[test]
        fn a_service_client_response_is_refused_and_its_load_is_not_bounded() {
            use crate::callback_record::{CallbackKind, ReleaseSource};
            let mut m = m1();
            m[0].kind = CallbackKind::ServiceClient;
            m[0].release = ReleaseKind::Unanalysable;
            m[0].source = ReleaseSource::Request;
            m[0].period_us = None;
            m[0].jitter_us = None;
            m[0].reason = Some("its response arrivals are not derived yet".into());
            let c = core_from_levels(&plan(), &m, &|_| false, None, Overheads::default());
            let me = m[0].callback.clone();
            assert_eq!(
                task(&c, &me).refused,
                Some(TaskRefusal::ClientResponseNotDerived)
            );
            let v = analyse(&c);
            let mine = v.iter().find(|v| v.callback == me).unwrap();
            assert!(
                matches!(&mine.outcome, Outcome::Refused { construct, rule, .. }
                    if construct.contains(&me) && *rule == CLIENT_RESPONSE_RULE),
                "{:?}",
                mine.outcome
            );
            // Every other callback of the core it can delay has no bound.
            for o in v.iter().filter(|v| v.callback != me) {
                assert!(
                    !matches!(
                        o.outcome,
                        Outcome::Meets { .. } | Outcome::MeetsWeaklyHard { .. }
                    ),
                    "{}: {:?}",
                    o.callback,
                    o.outcome
                );
            }
            // An unanalysable client whose issuers are NOT bounded keeps the
            // missing fact: source None, Unbounded, not refused.
            m[0].source = ReleaseSource::None;
            let c = core_from_levels(&plan(), &m, &|_| false, None, Overheads::default());
            assert_eq!(task(&c, &me).refused, None);
        }

        /// A callback whose cost boundary is ambiguous is refused, naming
        /// both things the boundary names; no further fact resolves it.
        #[test]
        fn an_ambiguous_cost_boundary_refuses_its_callback_naming_both() {
            let mut m = m1();
            let why = "the cost boundary `/a/tick` names both the callback `/a/tick` and a \
                       path `/a/tick` of its node";
            m[0].exec_us = None;
            m[0].exec_refused = Some(why.into());
            let c = core_from_levels(&plan(), &m, &|_| false, None, Overheads::default());
            assert_eq!(
                task(&c, "/a/tick").refused,
                Some(TaskRefusal::AmbiguousCostBoundary(why.into()))
            );
            let v = analyse(&c);
            let v = v.iter().find(|v| v.callback == "/a/tick").unwrap();
            assert!(
                matches!(&v.outcome, Outcome::Refused { construct, .. } if construct == why),
                "{:?}",
                v.outcome
            );
        }

        // GitHub #6820.
        #[test]
        fn a_level_image_with_no_stated_pass_tail_gets_no_bound() {
            let c = core_from_levels(&plan(), &m1(), &|_| false, None, Overheads::default());
            // Every member's pieces, present until observed absent.
            assert_eq!(c.tail_pieces.len(), 3 * 3);
            let v = analyse(&c);
            let urgent = v.iter().find(|v| v.callback == "/a/tick").unwrap();
            match &urgent.outcome {
                Outcome::Unbounded { missing } => {
                    assert!(
                        missing.iter().any(|g| g.dim == "pass-tail-lock"),
                        "{missing:?}"
                    )
                }
                o => panic!("a level image gets no bound it did not have: {o:?}"),
            }
            // The least urgent level has nothing below it to wait for.
            for v in v.iter().filter(|v| v.callback != "/a/tick") {
                assert!(
                    v.gaps.iter().all(|g| g.dim != "pass-tail-lock"),
                    "{}: {:?}",
                    v.callback,
                    v.gaps
                );
            }
        }

        // GitHub #6820.
        #[test]
        fn the_executor_states_the_pass_tail_for_its_whole_core() {
            let per_piece = PassTail {
                tail: TailLock::PerPiece,
                handoff: Handoff::PriorityHandoff,
            };
            let stating = |p: Option<PassTail>| ExecutorPass {
                pass_tail: p,
                ..ExecutorPass::default()
            };
            let mut c = core_from_levels(&plan(), &m1(), &|_| false, None, Overheads::default());
            let facts: ExecutorFacts = ["/a", "/b", "/c"]
                .into_iter()
                .map(|n| (n.to_string(), stating(Some(per_piece))))
                .collect();
            apply_executor_facts(&mut c, &m1(), Some(&facts));
            assert_eq!(c.pass_tail, Some(per_piece));
            // One node whose executor states nothing leaves the core unstated.
            let mut partial = facts.clone();
            partial.insert("/c".into(), stating(None));
            apply_executor_facts(&mut c, &m1(), Some(&partial));
            assert_eq!(c.pass_tail, None);
            // Two statements for one executor: the worse one.
            let mut whole = facts;
            let held = PassTail {
                tail: TailLock::WholeTail,
                handoff: Handoff::PriorityHandoff,
            };
            whole.insert("/b".into(), stating(Some(held)));
            apply_executor_facts(&mut c, &m1(), Some(&whole));
            assert_eq!(c.pass_tail, Some(held));
        }

        // GitHub #6820 R3: a component runs as one node, so its tick is
        // released by that node's callbacks.
        #[test]
        fn a_ticks_callbacks_are_its_nodes() {
            let c = core_from_levels(&plan(), &m1(), &|_| false, None, Overheads::default());
            let tick_of = |node: &str| {
                c.tail_pieces
                    .iter()
                    .find(|p| p.piece.node == node && p.piece.kind == PieceKind::Tick)
                    .map(|p| p.callbacks.clone())
                    .unwrap()
            };
            assert_eq!(tick_of("/a"), ["/a/tick", "/a/once"]);
            assert_eq!(tick_of("/b"), ["/b/srv"]);
            assert!(
                c.tail_pieces
                    .iter()
                    .filter(|p| p.piece.kind != PieceKind::Tick)
                    .all(|p| p.callbacks.is_empty())
            );
        }

        // GitHub #6820.
        fn piece_profile(
            boundaries: &[&str],
            pieces: &[(&str, crate::wcet::NodePieces)],
        ) -> crate::wcet::WcetProfile {
            crate::wcet::WcetProfile {
                cpu: "cortex-m7".into(),
                clock_hz: Some(1_000_000),
                profile: "release".into(),
                measured_at_commit: "a1b2c3d4e5f6".into(),
                counter_valid: true,
                source: "nros.wcet.measurements/1".into(),
                margin_percent: None,
                coverage: None,
                boundaries: boundaries
                    .iter()
                    .map(|k| (k.to_string(), bound_of(900)))
                    .collect(),
                pieces: pieces
                    .iter()
                    .map(|(n, p)| (n.to_string(), p.clone()))
                    .collect(),
                hooks: Default::default(),
            }
        }

        fn bound_of(cycles: u64) -> crate::wcet::BoundaryWcet {
            crate::wcet::BoundaryWcet {
                suspension: Some(Suspension::None),
                min_observed_cycles: 1,
                max_observed_cycles: 2,
                iterations: 1,
                bound_cycles: Some(cycles),
                bound_method: None,
            }
        }

        fn model_of(nodes: &[&str], paths: &[&str]) -> ros_launch_manifest_model::SystemModel {
            let mut model = ros_launch_manifest_model::SystemModel::default();
            for n in nodes {
                model
                    .structure
                    .nodes
                    .insert((*n).into(), Default::default());
            }
            for p in paths {
                model
                    .contracts
                    .node_paths
                    .insert((*p).into(), Default::default());
            }
            model
        }

        #[test]
        fn a_pieces_cost_is_read_from_the_pieces_table() {
            use crate::wcet::NodePieces;
            let model = model_of(&["/a"], &[]);
            let wcet = piece_profile(
                &[],
                &[(
                    "/a",
                    NodePieces {
                        tick: Some(bound_of(700)),
                        parameters: Some(bound_of(300)),
                        lifecycle: None,
                    },
                )],
            );
            let pieces = tail_pieces(&model, Some(&wcet));
            let of = |kind| {
                pieces
                    .iter()
                    .find(|p| p.node == "/a" && p.kind == kind)
                    .unwrap()
            };
            assert_eq!(of(PieceKind::Tick).c_us, Some(700));
            assert_eq!(of(PieceKind::Tick).suspension, Some(Suspension::None));
            assert_eq!(of(PieceKind::Tick).evidence, Some(Evidence::Declared));
            assert_eq!(of(PieceKind::Parameters).c_us, Some(300));
            assert_eq!(of(PieceKind::Lifecycle).c_us, None);
        }

        #[test]
        fn a_path_named_like_a_piece_neither_states_nor_hides_its_cost() {
            use crate::wcet::NodePieces;
            // Paths named `tick` and `x/tick`, each with a boundary bound.
            let paths = ["/b/tick", "/b/x/tick", "/b/parameters"];
            let model = model_of(&["/b"], &paths);
            let bare = tail_pieces(&model, Some(&piece_profile(&paths, &[])));
            assert!(
                bare.iter().all(|p| p.c_us.is_none()),
                "a boundary is a path's cost, never a piece's: {bare:?}"
            );
            let stated = piece_profile(
                &paths,
                &[(
                    "/b",
                    NodePieces {
                        tick: Some(bound_of(40)),
                        ..NodePieces::default()
                    },
                )],
            );
            let pieces = tail_pieces(&model, Some(&stated));
            let tick = pieces.iter().find(|p| p.kind == PieceKind::Tick).unwrap();
            assert_eq!(tick.c_us, Some(40), "the path named `tick` changes nothing");
        }

        #[test]
        fn every_core_of_a_schedule_gets_its_verdicts() {
            let mut other = plan();
            other.core = Some(0);
            other.levels.truncate(1);
            other.levels[0].members[0].node = "/z".into();
            let got = analyse_levels(
                &[plan(), other],
                &m1(),
                false,
                Some(false),
                &Overheads::default(),
                2,
                Default::default(),
                None,
                &[],
                &ReactionHook::default(),
            );
            let names = |cv: &CoreVerdicts| {
                cv.verdicts
                    .iter()
                    .map(|v| v.callback.clone())
                    .collect::<Vec<_>>()
            };
            assert_eq!(got.len(), 2);
            assert_eq!(got[0].core, Some(1));
            assert_eq!(names(&got[0]), ["/a/tick", "/b/srv", "/c/in"]);
            assert_eq!(got[1].core, Some(0));
            assert_eq!(names(&got[1]), ["/z/tick"]);
            // The same verdicts as one core analysed on its own, with the
            // cross-core release a gap on each.
            let mut alone = core_from_levels(
                &plan(),
                &m1(),
                &|_| false,
                Some(false),
                Overheads::default(),
            );
            alone.spans_cores = true;
            assert_eq!(got[0].verdicts, analyse(&alone));
            let single = analyse_levels(
                &[plan()],
                &m1(),
                false,
                Some(false),
                &Overheads::default(),
                1,
                Default::default(),
                None,
                &[],
                &ReactionHook::default(),
            );
            alone.spans_cores = false;
            assert_eq!(single[0].verdicts, analyse(&alone));
        }

        #[test]
        fn one_task_per_callback_of_the_cores_members() {
            let c = core_from_levels(
                &plan(),
                &m1(),
                &|_| false,
                Some(false),
                Overheads::default(),
            );
            let names: Vec<&str> = c.tasks.iter().map(|t| t.name.as_str()).collect();
            assert_eq!(
                names,
                ["/a/tick", "/b/srv", "/c/in"],
                "a one-shot and another core's node are out"
            );
            let a = task(&c, "/a/tick");
            assert_eq!(
                (a.level, a.rank, a.c_us, a.d_us),
                (0, 0, Some(1_000), Some(10_000))
            );
            assert_eq!(
                a.arrival,
                Some(Arrival {
                    period_us: 10_000,
                    jitter_us: 50
                })
            );
            assert_eq!(
                task(&c, "/c/in").unbounded,
                Some(gap("release", "`/c/in` has no bounded release: no rate"))
            );
            assert_eq!((task(&c, "/b/srv").level, task(&c, "/c/in").rank), (1, 2));
        }

        /// GitHub #6764: a subscription on `/s`, below a 6 ms timer hog on
        /// `/h`, with the KEEP_LAST depth `depth` its contract states.
        fn subscription_verdict(depth: Option<u32>, period_us: u64) -> Verdict {
            let member = |node: &str, rank| LevelMember {
                node: node.into(),
                groups: Vec::new(),
                rank,
                priority: 0,
                sched_task: None,
            };
            let level = |index, members| Level {
                index,
                priority: 0,
                threshold: 0,
                members,
                sched_tasks: vec![],
                best_effort: vec![],
            };
            let plan = LevelPlan {
                core: Some(0),
                max_levels: 4,
                cap_source: "platform",
                method: LevelMethod::PerRank,
                levels: vec![
                    level(0, vec![member("/h", 0)]),
                    level(1, vec![member("/s", 1)]),
                ],
                degradations: vec![],
            };
            let mut hog = record("/h/tick", "/h", ReleaseKind::Periodic);
            hog.exec_us = Some(6_000);
            let mut sub = record("/s/in", "/s", ReleaseKind::Sporadic);
            sub.kind = CallbackKind::Subscription;
            sub.rule = Rule::S1R2;
            sub.source = ReleaseSource::MinInterarrival;
            sub.period_us = Some(period_us);
            sub.jitter_us = None;
            sub.deadline_us = Some(100_000);
            sub.queue_depth = depth;
            let mut core = core_from_levels(
                &plan,
                &[hog, sub],
                &|_| false,
                Some(false),
                super::stated::overheads(Overheads::default()),
            );
            apply_tail_costs(&mut core, &super::stated::pieces(&["/h", "/s"]));
            analyse(&core)
                .into_iter()
                .find(|v| v.callback == "/s/in")
                .unwrap()
        }

        #[test]
        fn a_stated_depth_that_holds_its_backlog_leaves_no_queue_depth_gap() {
            let v = subscription_verdict(Some(1), 100_000);
            assert!(
                matches!(v.outcome, Outcome::Meets { .. }),
                "{:?}",
                v.outcome
            );
            assert!(
                !v.gaps.iter().any(|g| g.dim == "queue-depth"),
                "{:?}",
                v.gaps
            );
            assert!(v.findings.is_empty(), "{:?}", v.findings);
        }

        #[test]
        fn an_unstated_depth_keeps_the_queue_depth_gap_naming_its_endpoint() {
            let v = subscription_verdict(None, 100_000);
            let g = v
                .gaps
                .iter()
                .find(|g| g.dim == "queue-depth")
                .unwrap_or_else(|| panic!("{:?}", v.gaps));
            assert!(g.reason.contains("`/s/in`"), "{}", g.reason);
        }

        #[test]
        fn a_stated_depth_shallower_than_its_backlog_is_a_queue_depth_finding() {
            // Every 3 ms behind a 6 ms hog: R = 7 ms spans three arrivals.
            let v = subscription_verdict(Some(1), 3_000);
            assert_eq!(v.callback, "/s/in", "{v:?}");
            let f = v
                .findings
                .iter()
                .find(|f| f.dim == "queue-depth")
                .unwrap_or_else(|| panic!("{v:?}"));
            assert!(f.reason.contains("KEEP_LAST depth of 1"), "{}", f.reason);
            assert!(subscription_verdict(Some(3), 3_000).findings.is_empty());
        }

        #[test]
        fn a_served_callback_is_the_kernel_server_only_where_s6_made_it_native() {
            let native = core_from_levels(&plan(), &m1(), &|l| l == 1, None, Overheads::default());
            let srv = task(&native, "/b/srv");
            assert_eq!(srv.service, Service::KernelServer { q: 500, p: 5_000 });
            assert_eq!(
                srv.arrival, None,
                "a served callback is not released every P"
            );
            let backfill = core_from_levels(&plan(), &m1(), &|_| false, None, Overheads::default());
            assert_eq!(
                task(&backfill, "/b/srv").service,
                Service::ExecutorServer { q: 500, p: 5_000 }
            );
        }

        #[test]
        fn a_timer_is_tick_released_and_the_tick_is_the_roads() {
            let ov = Overheads {
                tick: Some(Term {
                    us: 1_000,
                    evidence: TermEvidence::Stated,
                }),
                ..Overheads::default()
            };
            let c = core_from_levels(&plan(), &m1(), &|_| false, None, ov.clone());
            assert_eq!(c.overheads, ov);
            for t in &c.tasks {
                assert_eq!(t.tick_released, t.name.ends_with("/tick"), "{}", t.name);
            }
        }

        /// A kernel whose timing profile states a 1000 µs tick.
        fn tick_1ms() -> Overheads {
            Overheads {
                tick: Some(Term {
                    us: 1_000,
                    evidence: TermEvidence::Stated,
                }),
                ..Overheads::default()
            }
        }

        /// `Ok` when `model` is the release rta analyses `r` with.
        fn agrees_with_rta(
            r: &CallbackRecord,
            ov: &Overheads,
            model: Option<Arrival>,
        ) -> Result<(), String> {
            // #6793 review: rta analyses a timer on an unstated tick without
            // it, a model outside rta has none; they agree only on a stated
            // tick.
            if r.tick_released() && ov.tick.is_none() {
                return Err("no tick stated: nothing to agree on".into());
            }
            let rta = analysed_release(r, ov);
            if model == rta {
                Ok(())
            } else {
                Err(format!("model {model:?}, rta {rta:?}"))
            }
        }

        /// T = 1500 µs, J = 0: on a 1000 µs tick, released at 0, 2000, 3000,
        /// 5000 µs.
        fn minimal_timer() -> CallbackRecord {
            let mut r = record("/a/tick", "/a", ReleaseKind::Periodic);
            r.period_us = Some(1_500);
            r.jitter_us = Some(0);
            r
        }

        #[test]
        fn a_timers_release_model_agrees_with_rtas_tick_charge() {
            let r = minimal_timer();
            let ov = tick_1ms();
            let model = timer_release(&r, &ov).expect("a timer").unwrap();
            assert_eq!(
                model,
                Arrival {
                    period_us: 1_500,
                    jitter_us: 1_000
                }
            );
            agrees_with_rta(&r, &ov, Some(model)).unwrap();
            // The longest gap T + J covers the 2000 µs a tick makes.
            assert!(model.period_us + model.jitter_us >= 2_000);
            // The mutant: the record's bare jitter fails the same check.
            let bare = Arrival {
                period_us: 1_500,
                jitter_us: r.jitter_us.unwrap(),
            };
            assert!(agrees_with_rta(&r, &ov, Some(bare)).is_err());
        }

        #[test]
        fn an_unstated_tick_is_a_missing_fact_never_zero() {
            let r = record("/a/tick", "/a", ReleaseKind::Periodic);
            let ov = Overheads::default();
            assert_eq!(timer_release(&r, &ov), Some(Err(ReleaseUnstated::Tick)));
            assert_eq!(release_jitter_us(&r, &ov), Err(ReleaseUnstated::Tick));
            assert_eq!(ReleaseUnstated::Tick.field(), "tick_us");
            // rta keeps its own: the task analysed on its own jitter, the
            // tick its own gap.
            assert_eq!(analysed_release(&r, &ov).map(|a| a.jitter_us), Some(50));
            // So the agreement check holds only on a stated tick.
            assert!(agrees_with_rta(&r, &ov, analysed_release(&r, &ov)).is_err());
            // An unstated tick does not hide an unstated jitter.
            let mut r = r;
            r.jitter_us = None;
            assert_eq!(release_jitter_us(&r, &ov), Err(ReleaseUnstated::Jitter));
        }

        #[test]
        fn only_a_tick_released_record_is_charged_the_tick() {
            let mut sub = record("/a/sub", "/a", ReleaseKind::Sporadic);
            sub.kind = CallbackKind::Subscription;
            assert!(!sub.tick_released());
            assert_eq!(release_jitter_us(&sub, &tick_1ms()), Ok(50));
            assert_eq!(release_jitter_us(&sub, &Overheads::default()), Ok(50));
            assert_eq!(timer_release(&sub, &tick_1ms()), None);
            agrees_with_rta(
                &sub,
                &tick_1ms(),
                Some(Arrival {
                    period_us: 10_000,
                    jitter_us: 50,
                }),
            )
            .unwrap();
        }

        #[test]
        fn a_timer_that_states_no_jitter_has_no_release_model() {
            let mut r = minimal_timer();
            r.jitter_us = None;
            assert_eq!(
                timer_release(&r, &tick_1ms()),
                Some(Err(ReleaseUnstated::Jitter))
            );
            assert_eq!(
                release_jitter_us(&r, &tick_1ms()),
                Err(ReleaseUnstated::Jitter)
            );
            // Nor does rta analyse it with a jitter of 0.
            agrees_with_rta(&r, &tick_1ms(), None).unwrap();
            // A missing fact, stating it gives a bound (#6711): unbounded,
            // never refused.
            let core = core_from_levels(
                &plan(),
                std::slice::from_ref(&r),
                &|_| false,
                Some(false),
                tick_1ms(),
            );
            let t = core.tasks.iter().find(|t| t.name == "/a/tick").unwrap();
            assert!(
                matches!(&t.unbounded, Some(g) if g.dim == "release"
                    && g.reason.contains("timer_jitter_ms")),
                "{:?}",
                t.unbounded
            );
        }

        #[test]
        fn every_level_on_a_core_takes_its_one_executors_pass_facts() {
            use std::collections::BTreeMap;
            let core = |facts: &ExecutorFacts| {
                let mut c = core_from_levels(
                    &plan(),
                    &m1(),
                    &|_| false,
                    Some(false),
                    Overheads::default(),
                );
                apply_executor_facts(&mut c, &m1(), Some(facts));
                c
            };
            let gap_of = |c: &Core, task: &str| {
                let v = analyse(c);
                v.iter()
                    .find(|v| v.callback == task)
                    .and_then(|v| v.gaps.iter().find(|g| g.dim == "pass-facts"))
                    .map(|g| g.reason.clone())
            };
            let plain = ExecutorPass::default();
            let let_ = ExecutorPass {
                logical_execution_time: true,
                narrow_trigger: false,
                opens_own_executor: false,
                registers_wake_source: false,
                pass_tail: None,
                pass_wake: None,
                measure_whole_tail: false,
                executor_capacity: None,
            };
            let narrow = ExecutorPass {
                logical_execution_time: true,
                narrow_trigger: true,
                opens_own_executor: false,
                registers_wake_source: false,
                pass_tail: None,
                pass_wake: None,
                measure_whole_tail: false,
                executor_capacity: None,
            };
            // Every node states the defaults: no gap, and no extra pass.
            let all: ExecutorFacts = BTreeMap::from([
                ("/a".into(), plain.clone()),
                ("/b".into(), plain.clone()),
                ("/c".into(), plain),
            ]);
            let c = core(&all);
            assert!(only_timers_wait(&c));
            assert_eq!(gap_of(&c, "/a/tick"), None);
            // The levels share the core's one executor, so logical execution
            // time set by level 1's node delays level 0 too: every arrival on
            // the core waits a pass, and none is a gap.
            assert!(c.tasks.iter().any(|t| t.level != c.tasks[0].level));
            let mut lets = all.clone();
            lets.insert("/b".into(), let_);
            let c = core(&lets);
            assert!(c.tasks.iter().all(|t| t.extra_pass));
            assert_eq!(gap_of(&c, "/a/tick"), None);
            // A narrow trigger set by level 1's node holds level 0's ready
            // callbacks back as well: every level keeps the gap and names it.
            let mut narrowed = all.clone();
            narrowed.insert("/b".into(), narrow);
            let c = core(&narrowed);
            // Its logical execution time counts too, beside the trigger.
            assert!(c.tasks.iter().all(|t| t.extra_pass));
            for task in ["/b/srv", "/a/tick"] {
                let why = gap_of(&c, task).expect("every level keeps its gap");
                assert!(why.contains("`/b`") && why.contains("trigger"), "{why}");
            }
            // A component that opened an executor of its own: its settings are
            // not attributed, and its level says why.
            let mut own = all.clone();
            own.insert(
                "/a".into(),
                ExecutorPass {
                    opens_own_executor: true,
                    ..ExecutorPass::default()
                },
            );
            let why = gap_of(&core(&own), "/a/tick").expect("level 0 keeps its gap");
            assert!(why.contains("opens an executor of its own"), "{why}");
            // GitHub #7140 -- a wake source level 1's node registered runs its
            // next-deadline function in every pass of the core's one
            // executor: every level keeps the gap and names it.
            let mut waker = all.clone();
            waker.insert(
                "/b".into(),
                ExecutorPass {
                    registers_wake_source: true,
                    ..ExecutorPass::default()
                },
            );
            let c = core(&waker);
            for task in ["/b/srv", "/a/tick"] {
                let why = gap_of(&c, task).expect("every level keeps its gap");
                assert!(
                    why.contains("`/b`") && why.contains("registers a wake source"),
                    "{why}"
                );
            }
            // A node nobody observed leaves its level unstated, by name.
            let mut missing = all;
            missing.remove("/a");
            let why = gap_of(&core(&missing), "/a/tick").expect("level 0 keeps its gap");
            assert!(
                why.contains("`/a`") && why.contains("not observed"),
                "{why}"
            );
        }

        // GitHub #7443 -- what the code was seen to set and nothing charges
        // leaves no callback of the core a bound: a trigger that holds ready
        // callbacks back, a wake source of the application's own. A setting
        // nobody saw is a premise: the number stays, with its gap.
        #[test]
        fn a_seen_setting_nothing_charges_leaves_no_bound() {
            use std::collections::BTreeMap;
            let verdicts = |b: Option<ExecutorPass>| {
                let mut c = core_from_levels(
                    &plan(),
                    &m1(),
                    &|_| false,
                    Some(false),
                    Overheads::default(),
                );
                let mut facts: ExecutorFacts = BTreeMap::from([
                    ("/a".into(), ExecutorPass::default()),
                    ("/c".into(), ExecutorPass::default()),
                ]);
                facts.extend(b.map(|b| ("/b".to_string(), b)));
                apply_executor_facts(&mut c, &m1(), Some(&facts));
                c.pass_wake = Some(PassWake {
                    complete: true,
                    unattributed: Vec::new(),
                    sources: Vec::new(),
                });
                analyse(&c)
            };
            let held = |v: &Verdict| {
                matches!(&v.outcome, Outcome::Unbounded { missing }
                    if missing.iter().any(|g| g.dim == "pass-facts" && g.reason.contains("`/b`")))
            };
            let gap = |v: &Verdict| v.gaps.iter().any(|g| g.dim == "pass-facts");
            let seen = |narrow_trigger, registers_wake_source| ExecutorPass {
                narrow_trigger,
                registers_wake_source,
                ..ExecutorPass::default()
            };
            for b in [seen(true, false), seen(false, true)] {
                let v = verdicts(Some(b.clone()));
                assert!(
                    !v.is_empty() && v.iter().all(|v| held(v) && gap(v)),
                    "{b:?}: {v:?}"
                );
            }
            let own = ExecutorPass {
                opens_own_executor: true,
                ..ExecutorPass::default()
            };
            for b in [Some(own), None] {
                let v = verdicts(b.clone());
                assert!(v.iter().all(|v| !held(v) && gap(v)), "{b:?}: {v:?}");
            }
            let v = verdicts(Some(ExecutorPass::default()));
            assert!(v.iter().all(|v| !held(v) && !gap(v)), "{v:?}");
        }

        // GitHub #7443 -- logical execution time makes every arrival wait a
        // pass whatever is not known of another node. A gap used to drop it,
        // which left the number beside the gap too small.
        #[test]
        fn a_gap_does_not_hide_logical_execution_time() {
            let mut c = core_from_levels(
                &plan(),
                &m1(),
                &|_| false,
                Some(false),
                Overheads::default(),
            );
            let facts: ExecutorFacts = [(
                "/b".to_string(),
                ExecutorPass {
                    logical_execution_time: true,
                    ..ExecutorPass::default()
                },
            )]
            .into();
            apply_executor_facts(&mut c, &m1(), Some(&facts));
            assert!(
                !c.pass_facts.as_ref().unwrap().is_empty(),
                "`/a` is not seen"
            );
            assert!(c.tasks.iter().all(|t| t.extra_pass));
        }

        #[test]
        fn a_callbacks_stated_wait_reaches_its_task() {
            let mut records = m1();
            for r in &mut records {
                r.suspension = Some(Suspension::None);
            }
            let c = core_from_levels(&plan(), &records, &|_| false, None, Overheads::default());
            assert!(
                c.tasks
                    .iter()
                    .all(|t| t.suspension == Some(Suspension::None))
            );
            assert!(
                analyse(&c)
                    .iter()
                    .all(|v| v.gaps.iter().all(|g| g.dim != "self-suspension"))
            );
            // One callback that does not say keeps the gap for the core.
            records[0].suspension = None;
            let c = core_from_levels(&plan(), &records, &|_| false, None, Overheads::default());
            assert!(
                analyse(&c)[0]
                    .gaps
                    .iter()
                    .any(|g| g.dim == "self-suspension")
            );
        }

        #[test]
        fn the_profiles_interrupt_sources_reach_every_core() {
            let stated = |interrupts| Overheads {
                interrupts,
                ..Overheads::default()
            };
            let none = core_from_levels(&plan(), &m1(), &|_| false, None, stated(Some(vec![])));
            assert!(
                analyse(&none)
                    .iter()
                    .all(|v| v.gaps.iter().all(|g| g.dim != "interrupts")),
                "a board stating none leaves no gap"
            );
            let eth = stated(Some(vec![super::irq("eth-rx", 1, Some(4))]));
            let c = core_from_levels(&plan(), &m1(), &|_| false, None, eth);
            assert_eq!(c.interrupts, Some(vec![super::irq("eth-rx", 1, Some(4))]));
            let unstated = core_from_levels(&plan(), &m1(), &|_| false, None, stated(None));
            assert!(
                analyse(&unstated)[0]
                    .gaps
                    .iter()
                    .any(|g| g.dim == "interrupts")
            );
        }

        #[test]
        fn unstated_facts_are_gaps_and_a_slot_rmw_waits_a_pass() {
            let c = core_from_levels(&plan(), &m1(), &|_| false, None, Overheads::default());
            assert!(only_timers_wait(&c));
            let gaps = &analyse(&c)[0].gaps;
            for want in [
                "backend",
                "kernel overhead",
                "RMW is not known",
                "logical execution time",
            ] {
                assert!(
                    gaps.iter().any(|g| g.reason.contains(want)),
                    "{want}: {gaps:?}"
                );
            }
            assert!(gaps.iter().any(|g| g.dim == "tick"), "{gaps:?}");
            let slot =
                core_from_levels(&plan(), &m1(), &|_| false, Some(true), Overheads::default());
            assert!(slot.tasks.iter().all(|t| t.extra_pass));
            assert!(
                !analyse(&slot)[0]
                    .gaps
                    .iter()
                    .any(|g| g.reason.contains("RMW is not known"))
            );
        }
    }

    // GitHub #6820 -- the pass tail's blocking, per the joint ruling's tests.
    // GitHub #6832.
    mod pass_wake {
        use super::*;

        fn source(
            name: &str,
            on: WakeLevel,
            effect: WakeEffect,
            period: Option<u64>,
        ) -> WakeSource {
            WakeSource {
                name: name.into(),
                on,
                effect,
                period_us: period,
                call_site: Some("spin.rs".into()),
                per_row: None,
                trigger: None,
            }
        }

        fn stating(sources: Vec<WakeSource>) -> Option<PassWake> {
            Some(PassWake {
                complete: true,
                unattributed: Vec::new(),
                sources,
            })
        }

        /// One callback of 10 µs every 1 ms on the boot level, and chores of
        /// 5 µs a pass.
        fn boot_only() -> Core {
            let mut c = core(vec![task("cb", 0, 0, 10, 1_000, 1_000)]);
            c.overheads.pass_chores = stated(5);
            c.boot_level = Some(0);
            c
        }

        fn r_us(c: &Core, name: &str) -> u64 {
            match r_of(&analyse(c), name) {
                Outcome::Meets { r_us } => r_us,
                o => panic!("{o:?}"),
            }
        }

        fn missing(c: &Core, name: &str) -> Vec<Gap> {
            match r_of(&analyse(c), name) {
                Outcome::Unbounded { missing } => missing,
                o => panic!("{o:?}"),
            }
        }

        #[test]
        fn an_unstated_statement_charges_nothing() {
            let c = boot_only();
            assert_eq!(c.pass_wake, None);
            assert_eq!(r_us(&c, "cb"), 10);
            // Stated with no turn source, it charges nothing either.
            let mut d = boot_only();
            d.pass_wake = stating(vec![source(
                "poll",
                WakeLevel::Boot,
                WakeEffect::Drain,
                Some(10_000),
            )]);
            assert_eq!(analyse(&c), analyse(&d));
        }

        // GitHub #7802.
        fn shaped(per_entry_ns: u64, per_slot_ns: u64, entries: u64, capacity: u64) -> Core {
            let mut c = boot_only();
            c.overheads.pass_chores_shape = Some(super::ChoresShape {
                per_entry_ns,
                per_slot_ns,
                measured_entries: entries,
                measured_capacity: capacity,
            });
            c.pass_wake = stating(vec![source(
                "grace",
                WakeLevel::Every,
                WakeEffect::Turn,
                Some(100),
            )]);
            c
        }

        // GitHub #7802.
        #[test]
        fn a_pass_costs_its_chores_line_over_the_executors_shape() {
            // One entry; an image that derives its capacity is built with
            // at least nros-node's default of 4 slots: 5 + ⌈(2 000 · 1 +
            // 1 000 · 4) / 1 000⌉ = 11 per pass, once in R = 10 + 11.
            assert_eq!(r_us(&shaped(2_000, 1_000, 8, 8), "cb"), 21);
            // A stated capacity of 8 charges 8 slots.
            let mut c = shaped(2_000, 1_000, 8, 8);
            c.executor_capacity = Some(8);
            assert_eq!(r_us(&c, "cb"), 10 + 5 + 2 + 8);
            // A line is rounded up, never down: 1 ns is a whole µs.
            assert_eq!(r_us(&shaped(1, 0, 8, 8), "cb"), 10 + 5 + 1);
        }

        // GitHub #7802.
        #[test]
        fn an_executor_larger_than_the_measured_shape_has_no_bound() {
            let gaps = missing(&shaped(2_000, 1_000, 0, 8), "cb");
            assert!(
                gaps.iter()
                    .any(|g| g.dim == "pass-chores-shape" && g.reason.contains("1 entries")),
                "{gaps:?}"
            );
            let mut c = shaped(2_000, 1_000, 8, 8);
            c.executor_capacity = Some(16);
            let gaps = missing(&c, "cb");
            assert!(
                gaps.iter()
                    .any(|g| g.dim == "pass-chores-shape" && g.reason.contains("capacity 16")),
                "{gaps:?}"
            );
        }

        #[test]
        fn each_firing_of_a_turn_source_is_one_pass_of_chores() {
            let mut c = boot_only();
            c.pass_wake = stating(vec![source(
                "grace",
                WakeLevel::Every,
                WakeEffect::Turn,
                Some(100),
            )]);
            // R = 10 + ⌈R / 100⌉ · 5 = 15.
            assert_eq!(r_us(&c, "cb"), 15);
            // At twice the rate, twice the passes in a longer window.
            let mut c = boot_only();
            c.tasks[0].c_us = Some(150);
            c.pass_wake = stating(vec![source(
                "grace",
                WakeLevel::Every,
                WakeEffect::Turn,
                Some(50),
            )]);
            // A pass of its own level runs to completion, so it delays `cb`
            // only before `cb` starts: one pass ahead of it, then its run.
            assert_eq!(r_us(&c, "cb"), 5 + 150);
            // A pass of a more urgent level also preempts it once it runs.
            let mut c = core(vec![
                task("urgent", 0, 0, 1, 1_000_000, 1_000_000),
                task("cb", 1, 0, 150, 1_000, 1_000),
            ]);
            c.overheads.pass_chores = stated(5);
            c.boot_level = Some(1);
            c.pass_wake = stating(vec![source(
                "grace",
                WakeLevel::Every,
                WakeEffect::Turn,
                Some(50),
            )]);
            // Before `cb` starts: the urgent job (1), and one pass of each
            // level (5 + 5). Then its 150, and the level-0 passes that preempt
            // it: ⌈176 / 50⌉ = 4, one already counted, so 3 more (15).
            assert_eq!(r_us(&c, "cb"), 1 + 5 + 5 + 150 + 15);
        }

        #[test]
        fn the_boot_levels_pass_also_pays_the_monitor_check_and_its_idle_polls() {
            let mut c = boot_only();
            c.overheads.monitor_check = stated(7);
            c.overheads.idle_poll = stated(1);
            let params = super::stated::pieces(&["/n"])
                .into_iter()
                .find(|p| p.kind == PieceKind::Parameters)
                .unwrap();
            c.tail_pieces = vec![LevelPiece {
                level: Some(0),
                piece: params,
                callbacks: Vec::new(),
            }];
            c.pass_wake = stating(vec![source(
                "grace",
                WakeLevel::Boot,
                WakeEffect::Turn,
                Some(1_000),
            )]);
            let polls = crate::executor_sizing::PARAM_SERVICE_SLOTS as u64;
            // The passes `cb`'s release and each parameter request cause
            // (#6820) are charged whether or not a source is stated, so the
            // source's own pass is what stating it adds.
            let with_source = r_us(&c, "cb");
            c.pass_wake = None;
            assert_eq!(with_source - r_us(&c, "cb"), 5 + 7 + polls);
        }

        // GitHub #7796.
        #[test]
        fn the_monitor_check_at_the_head_of_a_pass_delays_the_job_that_woke_it() {
            // The executor runs the contract-monitor check after the wait
            // returns and before it scans for ready work (`owned_prelude`,
            // `run_contract_monitors`), so the pass `cb`'s own release wakes
            // runs the check before `cb`. Each parameter request's pass is a
            // load ahead of `cb` and pays its own check too.
            let with_check = |check: u64| {
                let mut c = boot_only();
                c.overheads.monitor_check = stated(check);
                c.overheads.idle_poll = stated(0);
                let params = super::stated::pieces(&["/n"])
                    .into_iter()
                    .find(|p| p.kind == PieceKind::Parameters)
                    .unwrap();
                let streams = params.requests.len() as u64;
                c.tail_pieces = vec![LevelPiece {
                    level: Some(0),
                    piece: params,
                    callbacks: Vec::new(),
                }];
                (r_us(&c, "cb"), streams)
            };
            let (r7, streams) = with_check(7);
            let (r0, _) = with_check(0);
            assert_eq!(r7 - r0, 7 * (streams + 1));
        }

        #[test]
        fn a_boot_source_does_not_reach_a_more_urgent_level() {
            let mut c = core(vec![
                task("urgent", 0, 0, 10, 1_000, 1_000),
                task("boot", 1, 0, 10, 1_000, 1_000),
            ]);
            c.overheads.pass_chores = stated(5);
            c.boot_level = Some(1);
            c.pass_wake = stating(vec![source(
                "poll",
                WakeLevel::Boot,
                WakeEffect::Turn,
                Some(100),
            )]);
            assert_eq!(r_us(&c, "urgent"), 10);
            assert_eq!(r_us(&c, "boot"), 10 + 10 + 5);
            // On every level, the urgent level's passes reach the boot level
            // too, and the urgent level pays its own.
            c.pass_wake = stating(vec![source(
                "any",
                WakeLevel::Every,
                WakeEffect::Turn,
                Some(100),
            )]);
            assert_eq!(r_us(&c, "urgent"), 15);
            assert_eq!(r_us(&c, "boot"), 10 + 10 + 5 + 5);
        }

        #[test]
        fn a_turn_with_no_rate_is_a_wake_rate_gap_naming_its_call_site() {
            let mut c = boot_only();
            c.pass_wake = stating(vec![source(
                "wake()",
                WakeLevel::Every,
                WakeEffect::Turn,
                None,
            )]);
            let m = missing(&c, "cb");
            assert!(
                m.iter().any(|g| g.dim == "wake-rate"
                    && g.reason.contains("`wake()`")
                    && g.reason.contains("spin.rs")),
                "{m:?}"
            );
            let v = analyse(&c);
            assert!(v[0].gaps.iter().any(|g| g.dim == "wake-rate"));
        }

        #[test]
        fn an_executor_that_cannot_name_a_wake_refuses_naming_the_session() {
            let mut c = boot_only();
            c.pass_wake = Some(PassWake {
                complete: false,
                unattributed: vec!["eth0".into()],
                sources: Vec::new(),
            });
            match r_of(&analyse(&c), "cb") {
                Outcome::Refused { construct, .. } => {
                    assert!(construct.contains("`eth0`"), "{construct}");
                    assert!(construct.contains("no named source and no stated rate"));
                }
                o => panic!("{o:?}"),
            }
        }

        // GitHub #6820: the refusal waits for every other fact, so it does
        // not hide what the user can state.
        #[test]
        fn a_refused_wake_still_names_every_missing_fact() {
            let mut c = boot_only();
            c.overheads.pass_chores = None;
            c.tasks[0].c_us = None;
            c.pass_wake = Some(PassWake {
                complete: false,
                unattributed: vec!["eth0".into()],
                sources: Vec::new(),
            });
            let v = analyse(&c);
            let cb = v.iter().find(|v| v.callback == "cb").unwrap();
            let Outcome::Refused { also_missing, .. } = &cb.outcome else {
                panic!("{:?}", cb.outcome);
            };
            assert_eq!(cb.rule, "S7.R1");
            assert!(
                also_missing.iter().any(|g| g.dim == "execution-time"),
                "{also_missing:?}"
            );
            // Each is a gap too, so a reader keyed on its dim sees it.
            assert!(
                cb.gaps.iter().any(|g| g.dim == "execution-time"),
                "{:?}",
                cb.gaps
            );
            let why = cb.outcome.no_bound().unwrap();
            assert!(why.contains("also missing"), "{why}");
        }

        // GitHub #6820 (142's review of #7139): a refusal reached after the
        // wake's is listed under it, not lost, and neither hides a fact.
        #[test]
        fn a_wake_and_a_tail_piece_both_refused_are_one_verdict_naming_both() {
            let mut c = boot_only();
            c.tasks[0].c_us = None;
            c.pass_wake = Some(PassWake {
                complete: false,
                unattributed: vec!["eth0".into()],
                sources: Vec::new(),
            });
            let mut params = super::stated::pieces(&["/n"])
                .into_iter()
                .find(|p| p.kind == PieceKind::Parameters)
                .unwrap();
            params.suspension = Some(Suspension::Unbounded);
            c.tail_pieces = vec![LevelPiece {
                level: Some(0),
                piece: params,
                callbacks: Vec::new(),
            }];
            let v = analyse(&c);
            let cb = v.iter().find(|v| v.callback == "cb").unwrap();
            let Outcome::Refused {
                construct,
                also_missing,
                ..
            } = &cb.outcome
            else {
                panic!("{:?}", cb.outcome);
            };
            // The refusal found first is the verdict's: the wake's.
            assert!(construct.contains("`eth0`"), "{construct}");
            assert_eq!(cb.rule, "S7.R1");
            // The tail piece's refusal follows, as a `refusal` fact.
            assert!(
                also_missing.iter().any(
                    |g| g.dim == "refusal" && g.reason.contains("a wait mid-run with no bound")
                ),
                "{also_missing:?}"
            );
            // And an unrelated missing fact is still named.
            assert!(
                also_missing.iter().any(|g| g.dim == "execution-time"),
                "{also_missing:?}"
            );
            assert!(cb.gaps.iter().any(|g| g.dim == "refusal"), "{:?}", cb.gaps);
        }

        #[test]
        fn link_traffic_is_a_drain_or_a_turn_by_the_descriptor() {
            let link = || {
                stating(vec![source(
                    "link",
                    WakeLevel::Boot,
                    WakeEffect::Link,
                    None,
                )])
            };
            let with = |link_callback, period_us| {
                let mut c = boot_only();
                c.pass_wake = link();
                c.drain_link = Some(DrainLink {
                    link_callback,
                    period_us,
                    level: 0,
                    c_us: Some(1),
                    session_deadline_us: None,
                    session_deadline_unrated: None,
                });
                c
            };
            // Accepted: the drain charges it, no pass.
            assert_eq!(r_us(&with(Some(true), Some(100)), "cb"), 10);
            // Refused: a pass per frame.
            assert_eq!(r_us(&with(Some(false), Some(100)), "cb"), 15);
            // Refused over a link with no stated rate: unrated.
            assert!(
                missing(&with(Some(false), None), "cb")
                    .iter()
                    .any(|g| g.dim == "wake-rate")
            );
            // Unstated: a gap naming the key.
            let m = missing(&with(None, Some(100)), "cb");
            assert!(
                m.iter()
                    .any(|g| g.dim == "wake-rate" && g.reason.contains("link_callback")),
                "{m:?}"
            );
            // No drain on the core: the backend's own task reads the link.
            let mut c = boot_only();
            c.pass_wake = link();
            assert_eq!(r_us(&c, "cb"), 10);
        }

        #[test]
        fn an_unstated_chore_cost_is_named() {
            let mut c = boot_only();
            c.overheads.pass_chores = None;
            c.pass_wake = stating(vec![source(
                "grace",
                WakeLevel::Every,
                WakeEffect::Turn,
                Some(100),
            )]);
            let m = missing(&c, "cb");
            assert!(
                m.iter().any(|g| g.reason.contains("`pass_chores_us`")),
                "{m:?}"
            );
        }

        #[test]
        fn a_sessions_own_deadline_is_one_more_drain_at_its_rate() {
            let with = |session_deadline_us| {
                let mut c = boot_only();
                c.pass_wake = stating(vec![source(
                    "session deadline",
                    WakeLevel::Boot,
                    WakeEffect::SessionDeadline,
                    None,
                )]);
                c.drain_link = Some(DrainLink {
                    link_callback: Some(true),
                    period_us: Some(1_000_000),
                    session_deadline_us,
                    c_us: Some(3),
                    level: 0,
                    session_deadline_unrated: None,
                });
                c
            };
            // One drain of 3 µs ahead of `cb`, as a job of its own level.
            assert_eq!(r_us(&with(Some(100)), "cb"), 13);
            // A part the descriptor cannot rate is named beside the rated one.
            let mut part = with(Some(100));
            part.drain_link.as_mut().unwrap().session_deadline_unrated =
                Some("the lease check".into());
            let m = missing(&part, "cb");
            assert!(
                m.iter()
                    .any(|g| g.dim == "wake-rate" && g.reason.contains("the lease check")),
                "{m:?}"
            );
            let m = missing(&with(None), "cb");
            assert!(
                m.iter()
                    .any(|g| g.dim == "wake-rate" && g.reason.contains("session_deadline")),
                "{m:?}"
            );
        }

        #[test]
        fn a_route_deadline_fires_at_most_once_per_release_of_its_trigger() {
            let with_jitter = |trigger: &str, jitter_us: u64| {
                let mut input = task("/n/in", 0, 1, 10, 100, 1_000);
                input.arrival = Some(Arrival {
                    period_us: 100,
                    jitter_us,
                });
                let mut c = core(vec![task("cb", 0, 0, 10, 1_000, 1_000), input]);
                c.overheads.pass_chores = stated(5);
                c.boot_level = Some(0);
                c.pass_wake = stating(vec![WakeSource {
                    trigger: Some(trigger.into()),
                    ..source(
                        "route deadline of `/n/out`",
                        WakeLevel::Boot,
                        WakeEffect::Turn,
                        None,
                    )
                }]);
                c
            };
            let with = |trigger: &str| with_jitter(trigger, 0);
            // Rated by `/n/in`'s release, 100 µs: `/n/in` (rank 1, 10 µs)
            // blocks `cb`, one route pass (5 µs) is released before `cb`
            // starts, then `cb` runs: 10 + 5 + 10.
            assert_eq!(r_us(&with("/n/in"), "cb"), 25);
            // With the trigger's release jitter, two firings can come
            // `period - jitter` apart: at 90 µs, a second pass is released
            // before `cb` starts (⌊(15 + 90) / 100⌋ + 1 = 2): 10 + 10 + 10.
            assert_eq!(r_us(&with_jitter("/n/in", 90), "cb"), 30);
            // A trigger with no task of that name: unrated, named.
            let m = missing(&with("/n/elsewhere"), "cb");
            assert!(
                m.iter().any(
                    |g| g.dim == "wake-rate" && g.reason.contains("route deadline of `/n/out`")
                ),
                "{m:?}"
            );
        }

        #[test]
        fn a_per_row_source_not_read_against_the_model_is_a_gap() {
            let mut c = boot_only();
            c.pass_wake = stating(vec![WakeSource {
                per_row: Some(PerRow::MonitorWindow),
                ..source("monitor window", WakeLevel::Boot, WakeEffect::Turn, None)
            }]);
            let m = missing(&c, "cb");
            assert!(
                m.iter()
                    .any(|g| g.dim == "wake-rate" && g.reason.contains("contract row")),
                "{m:?}"
            );
        }

        fn row(
            fqn: &str,
            rate_milli: u32,
            route_ms: u32,
            mechanism: u8,
        ) -> crate::contract_monitors::MonitorRow {
            crate::contract_monitors::MonitorRow {
                topic: "/t".into(),
                fqn: fqn.into(),
                min_rate_hz_milli: rate_milli,
                min_rate_tolerance_us: None,
                min_rate_note: None,
                max_latency_ms: 0,
                route_trigger: String::new(),
                route_max_latency_ms: 0,
                route_deadline_ms: route_ms,
                reaction: String::new(),
                reaction_id: 0,
                mechanism,
            }
        }

        #[test]
        fn per_row_sources_are_one_per_row_and_none_without_one() {
            use crate::contract_monitors::{MECHANISM_EXECUTOR, MECHANISM_TIMER};
            let pw = PassWake {
                complete: true,
                unattributed: Vec::new(),
                sources: vec![
                    WakeSource {
                        per_row: Some(PerRow::MonitorWindow),
                        ..source("monitor window", WakeLevel::Boot, WakeEffect::Turn, None)
                    },
                    WakeSource {
                        per_row: Some(PerRow::RouteDeadline),
                        ..source("route deadline", WakeLevel::Boot, WakeEffect::Turn, None)
                    },
                    source("link", WakeLevel::Boot, WakeEffect::Link, None),
                ],
            };
            // No row: both per-row sources go, the rest stays.
            let none = resolve_rows(pw.clone(), &[], &[], &|_| None);
            assert_eq!(none.sources.len(), 1);
            assert_eq!(none.sources[0].name, "link");
            // A 10 Hz rate row: a window every 100 ms. A supervised route:
            // unrated. A row its own timer checks wakes no executor.
            let rate = row("/n/out", 10_000, 0, MECHANISM_EXECUTOR);
            let route = row("/n/cmd", 0, 50, MECHANISM_EXECUTOR);
            let timer = row("/n/aux", 10_000, 50, MECHANISM_TIMER);
            let w = resolve_rows(pw, &[&rate, &route, &timer], &[], &|_| Some("/n/in".into()));
            let by = |n: &str| w.sources.iter().find(|s| s.name == n).cloned();
            assert_eq!(
                by("monitor window of `/n/out`").and_then(|s| s.period_us),
                Some(100_000)
            );
            let r = by("route deadline of `/n/cmd`").expect("route source");
            assert_eq!(r.period_us, None);
            assert_eq!(r.per_row, None);
            assert_eq!(r.trigger.as_deref(), Some("/n/in"), "rated by its trigger");
            assert_eq!(w.sources.len(), 3, "{:?}", w.sources);
        }

        #[test]
        fn two_nodes_statements_are_their_union() {
            let a = PassWake {
                complete: true,
                unattributed: Vec::new(),
                sources: vec![source("a", WakeLevel::Boot, WakeEffect::Turn, Some(1))],
            };
            let b = PassWake {
                complete: false,
                unattributed: vec!["s".into()],
                sources: vec![
                    source("a", WakeLevel::Boot, WakeEffect::Turn, Some(1)),
                    source("b", WakeLevel::Every, WakeEffect::Drain, None),
                ],
            };
            let w = a.worst(b);
            assert!(!w.complete);
            assert_eq!(w.unattributed, ["s"]);
            assert_eq!(w.sources.len(), 2);
        }
    }

    mod pass_tail {
        use super::*;

        const WHOLE: PassTail = PassTail {
            tail: TailLock::WholeTail,
            handoff: Handoff::None,
        };
        const PER_PIECE_HANDOFF: PassTail = PassTail {
            tail: TailLock::PerPiece,
            handoff: Handoff::PriorityHandoff,
        };
        const PER_PIECE_NO_HANDOFF: PassTail = PassTail {
            tail: TailLock::PerPiece,
            handoff: Handoff::None,
        };

        fn piece(node: &str, kind: PieceKind, c: Option<u64>, level: Option<usize>) -> LevelPiece {
            LevelPiece {
                level,
                piece: TailPiece {
                    c_us: c,
                    suspension: Some(Suspension::None),
                    evidence: Some(Evidence::Measured),
                    ..TailPiece::unstated(node, kind)
                },
                callbacks: Vec::new(),
            }
        }

        /// The measured case: a 1 ms timer on the urgent level, and a less
        /// urgent level whose pass ends with two 200 ms component ticks.
        fn measured_case(lock: Option<PassTail>, d_us: u64) -> Core {
            let mut c = core(vec![task("urgent", 0, 0, 10, 1_000, d_us)]);
            c.tail_pieces = vec![
                piece("/tick1", PieceKind::Tick, Some(200_000), Some(1)),
                piece("/tick2", PieceKind::Tick, Some(200_000), Some(1)),
            ];
            c.pass_tail = lock;
            c
        }

        fn r_us(c: &Core) -> u64 {
            match r_of(&analyse(c), "urgent") {
                Outcome::Meets { r_us } => r_us,
                o => panic!("{o:?}"),
            }
        }

        fn missing(c: &Core, name: &str) -> Vec<Gap> {
            match r_of(&analyse(c), name) {
                Outcome::Unbounded { missing } => missing,
                o => panic!("{o:?}"),
            }
        }

        #[test]
        fn an_urgent_timer_never_meets_behind_two_long_ticks_held_whole() {
            for lock in [WHOLE, PER_PIECE_HANDOFF, PER_PIECE_NO_HANDOFF] {
                let o = r_of(&analyse(&measured_case(Some(lock), 1_000)), "urgent");
                assert!(matches!(o, Outcome::Misses { .. }), "{lock:?}: {o:?}");
            }
            // Against a deadline it can meet, R shows the blocking charged.
            let long = 10_000_000;
            assert!(r_us(&measured_case(Some(WHOLE), long)) >= 400_000);
            assert!(r_us(&measured_case(Some(PER_PIECE_NO_HANDOFF), long)) >= 400_000);
            let one = r_us(&measured_case(Some(PER_PIECE_HANDOFF), long));
            assert!((200_000..400_000).contains(&one), "R = {one}");
        }

        #[test]
        fn a_whole_tail_also_charges_the_callback_in_progress() {
            let mut c = measured_case(Some(WHOLE), 10_000_000);
            let base = r_us(&c);
            c.tasks
                .push(task("slow", 1, 0, 30_000, 1_000_000, 1_000_000));
            assert_eq!(r_us(&c), base + 30_000);
        }

        // GitHub #6820.
        #[test]
        fn a_measurement_build_is_refused_where_its_tail_can_block() {
            let mut c = measured_case(Some(PER_PIECE_HANDOFF), 10_000_000);
            let bounded = r_us(&c);
            c.pass_tail_measured = true;
            let v = analyse(&c);
            let why = refusal_of(&v, "urgent");
            assert!(
                why.contains("`executor.measure_whole_tail`") && why.contains("no bound"),
                "{why}"
            );
            // The same image without the knob is bounded as before.
            c.pass_tail_measured = false;
            assert_eq!(r_us(&c), bounded);
        }

        #[test]
        fn an_unstated_tail_lock_is_a_gap_never_one_piece() {
            let c = measured_case(None, 10_000_000);
            let m = missing(&c, "urgent");
            assert!(m.iter().any(|g| g.dim == "pass-tail-lock"), "{m:?}");
            let v = analyse(&c);
            assert!(
                v[0].gaps.iter().any(|g| g.dim == "pass-tail-lock"),
                "the premise is keyed by its dim: {:?}",
                v[0].gaps
            );
        }

        #[test]
        fn an_unstated_tick_cost_is_the_execution_time_gap_naming_its_node_and_kind() {
            let mut c = measured_case(Some(PER_PIECE_HANDOFF), 10_000_000);
            c.tail_pieces[0].piece.c_us = None;
            let m = missing(&c, "urgent");
            assert!(
                m.iter().any(|g| g.dim == "execution-time"
                    && g.reason.contains("the component tick on `/tick1`")
                    && g.reason.contains("`[pieces.\"/tick1\".tick]`")),
                "{m:?}"
            );
        }

        #[test]
        fn an_unstated_chores_or_idle_poll_is_named() {
            let mut c = measured_case(Some(PER_PIECE_HANDOFF), 10_000_000);
            c.tail_pieces
                .push(piece("/tick1", PieceKind::Parameters, Some(10), None));
            c.overheads.pass_chores = None;
            c.overheads.idle_poll = None;
            let m = missing(&c, "urgent");
            for key in ["`pass_chores_us`", "`idle_poll_us`"] {
                assert!(
                    m.iter()
                        .any(|g| g.dim == "kernel-overhead" && g.reason.contains(key)),
                    "{key}: {m:?}"
                );
            }
        }

        #[test]
        fn the_hold_moves_one_for_one_with_the_monitor_check_and_the_polls() {
            let mut c = measured_case(Some(PER_PIECE_HANDOFF), 10_000_000);
            // The boot level serves one node's parameter services.
            c.tail_pieces
                .push(piece("/tick1", PieceKind::Parameters, Some(10), None));
            c.boot_level = Some(1);
            let base = r_us(&c);
            c.overheads.monitor_check = stated(70);
            assert_eq!(r_us(&c), base + 70);
            c.overheads.idle_poll = stated(3);
            let polled = crate::executor_sizing::PARAM_SERVICE_SLOTS as u64;
            assert_eq!(r_us(&c), base + 70 + 3 * polled);
            // The chores are in the hold once. The urgent level's only wake
            // is `urgent`'s own, which runs after it completes.
            c.overheads.pass_chores = stated(5);
            assert_eq!(r_us(&c), base + 70 + 3 * polled + 5);
        }

        /// The measured case with the boot level, less urgent, serving one
        /// node's parameter services, and a reaction hook of `c` µs that its
        /// monitor check can call `calls` times.
        fn with_hook(calls: u32, c: Option<u64>) -> Core {
            let mut core = measured_case(Some(PER_PIECE_HANDOFF), 10_000_000);
            core.tail_pieces
                .push(piece("/tick1", PieceKind::Parameters, Some(10), None));
            core.boot_level = Some(1);
            core.reaction_hook = ReactionHook {
                c_us: c,
                evidence: Some(Evidence::Measured),
                suspension: Some(Suspension::None),
                at_check: calls,
                ..ReactionHook::default()
            };
            core
        }

        // GitHub #6820 R6.
        #[test]
        fn a_stated_reaction_hook_is_in_the_response_of_the_callbacks_its_check_blocks() {
            let base = r_us(&with_hook(0, Some(500)));
            assert_eq!(r_us(&with_hook(1, Some(500))), base + 500);
            // Held whole, the hook is in the hold all the same.
            let mut whole = with_hook(1, Some(500));
            whole.pass_tail = Some(WHOLE);
            let mut quiet = whole.clone();
            quiet.reaction_hook.at_check = 0;
            assert_eq!(r_us(&whole), r_us(&quiet) + 500);
        }

        // GitHub #6820 R6.
        #[test]
        fn two_hazards_that_can_fire_in_one_check_charge_the_hook_twice() {
            let base = r_us(&with_hook(0, Some(500)));
            assert_eq!(r_us(&with_hook(2, Some(500))), base + 2 * 500);
        }

        // GitHub #6820 R6.
        #[test]
        fn an_unstated_reaction_hook_is_a_gap_naming_it() {
            let m = missing(&with_hook(1, None), "urgent");
            assert!(
                m.iter().any(|g| g.dim == "execution-time"
                    && g.reason.contains("the reaction hook")
                    && g.reason.contains("`[hooks.reaction]`")),
                "{m:?}"
            );
            // Nothing calls it: no gap, whatever its cost.
            let quiet = analyse(&with_hook(0, None));
            assert!(
                matches!(quiet[0].outcome, Outcome::Meets { .. }),
                "{quiet:?}"
            );
        }

        /// `first` and `judge` share the urgent level, `judge` behind; `lo`
        /// is less urgent. `judge` can call the hook once after it runs.
        fn judged(c: Option<u64>) -> Core {
            let mut core = core(vec![
                task("first", 0, 0, 10, 1_000, 1_000),
                task("judge", 0, 1, 10, 1_000, 1_000),
                task("lo", 1, 0, 10, 1_000, 1_000),
            ]);
            let hook = ReactionHook {
                c_us: c,
                evidence: Some(Evidence::Measured),
                suspension: Some(Suspension::None),
                after: [("judge".to_string(), 1)].into(),
                ..ReactionHook::default()
            };
            apply_reaction_hook(&mut core, &hook);
            core
        }

        // GitHub #6820 R6.
        #[test]
        fn the_hook_after_a_callback_raises_that_callbacks_own_response() {
            let v = analyse(&judged(Some(300)));
            // Its own: first's job ahead of it, then its C and the hook.
            assert_eq!(r_of(&v, "judge"), Outcome::Meets { r_us: 10 + 310 });
            // The piece in progress `first` waits for.
            assert_eq!(r_of(&v, "first"), Outcome::Meets { r_us: 10 + 310 });
            // Its load on a less urgent level.
            assert_eq!(
                r_of(&v, "lo"),
                Outcome::Meets {
                    r_us: 10 + 310 + 10
                }
            );
            // A callback with no judged route is not charged.
            let quiet = analyse(&judged(Some(0)));
            assert_eq!(r_of(&quiet, "judge"), Outcome::Meets { r_us: 20 });
        }

        // GitHub #6820 R6.
        #[test]
        fn an_unstated_hook_after_a_callback_leaves_its_c_unstated_by_name() {
            let v = analyse(&judged(None));
            for name in ["judge", "first", "lo"] {
                let Outcome::Unbounded { missing } = r_of(&v, name) else {
                    panic!("{name}: {v:?}");
                };
                assert!(
                    missing.iter().any(|g| g.dim == "execution-time"
                        && g.reason
                            .contains("the reaction hook, which `judge` can call 1 time")
                        && g.reason.contains("`[hooks.reaction]`")),
                    "{name}: {missing:?}"
                );
            }
        }

        /// `faulter` runs under a sched context whose deadline action is
        /// `fault` (when `fault`), beside `other`, which does not.
        fn faulting(fault: bool, c: Option<u64>) -> Core {
            let mut core = core(vec![
                task("faulter", 0, 0, 10, 1_000, 1_000),
                task("other", 1, 0, 10, 1_000, 1_000),
            ]);
            let hook = ReactionHook {
                c_us: c,
                evidence: Some(Evidence::Measured),
                suspension: Some(Suspension::None),
                on_fault: if fault {
                    [("faulter".to_string(), "rt".to_string())].into()
                } else {
                    std::collections::BTreeMap::new()
                },
                ..ReactionHook::default()
            };
            apply_reaction_hook(&mut core, &hook);
            core
        }

        // GitHub #6820 R6 fix: the deadline-miss check's call.
        #[test]
        fn a_fault_deadline_action_charges_the_hook_to_its_callback() {
            let v = analyse(&faulting(true, Some(300)));
            assert_eq!(r_of(&v, "faulter"), Outcome::Meets { r_us: 310 });
            // Its load on the less urgent level carries it too.
            assert_eq!(r_of(&v, "other"), Outcome::Meets { r_us: 310 + 10 });
            // Another action: no call, nothing charged.
            let quiet = analyse(&faulting(false, Some(300)));
            assert_eq!(r_of(&quiet, "faulter"), Outcome::Meets { r_us: 10 });
        }

        // GitHub #6820 R6 fix.
        #[test]
        fn a_fault_deadline_action_with_the_hook_unstated_names_it() {
            let v = analyse(&faulting(true, None));
            let Outcome::Unbounded { missing } = r_of(&v, "faulter") else {
                panic!("{v:?}");
            };
            assert!(
                missing.iter().any(|g| g.dim == "execution-time"
                    && g.reason.contains("misses the deadline of sched task `rt`")
                    && g.reason.contains("`[hooks.reaction]`")),
                "{missing:?}"
            );
            let quiet = analyse(&faulting(false, None));
            assert!(
                matches!(r_of(&quiet, "faulter"), Outcome::Meets { .. }),
                "{quiet:?}"
            );
        }

        #[test]
        fn a_tail_blocks_only_more_urgent_levels() {
            let mut c = measured_case(None, 10_000_000);
            c.tasks.push(task("own", 1, 0, 10, 1_000_000, 1_000_000));
            // Its own level's tail is in its pass, not its blocking; nothing
            // below it has one.
            assert_eq!(r_of(&analyse(&c), "own"), Outcome::Meets { r_us: 10 + 10 });
            // A boot-only piece runs on the boot level, here the most urgent
            // one, so it blocks nobody.
            c.tail_pieces.clear();
            let mut lifecycle = piece("/x", PieceKind::Lifecycle, Some(10), None);
            for r in &mut lifecycle.piece.requests {
                r.min_interarrival_us = Some(1_000_000);
            }
            c.tail_pieces.push(lifecycle);
            c.boot_level = Some(0);
            c.pass_tail = Some(WHOLE);
            let o = r_of(&analyse(&c), "urgent");
            assert!(matches!(o, Outcome::Meets { .. }), "{o:?}");
        }

        /// `/n/a` (10 ms) and `/n/b` (20 ms) on the urgent level, both of
        /// `/n`'s component, whose tick costs `tick` µs; `lo` below them.
        /// The hold's own work costs nothing.
        fn ticking(tick: Option<u64>, callbacks: &[&str]) -> Core {
            let mut c = core(vec![
                task("/n/a", 0, 0, 10, 10_000, 10_000),
                task("/n/b", 0, 0, 10, 20_000, 20_000),
                task("lo", 1, 0, 10, 1_000_000, 1_000_000),
            ]);
            let mut p = piece("/n", PieceKind::Tick, tick, Some(0));
            p.callbacks = callbacks.iter().map(|s| s.to_string()).collect();
            c.tail_pieces = vec![p];
            c
        }

        // GitHub #6820 R3.
        #[test]
        fn a_tick_is_released_by_each_of_its_components_callbacks() {
            let c = ticking(Some(100), &["/n/a", "/n/b"]);
            let lo = c.tasks.iter().find(|t| t.name == "lo").unwrap();
            let l = tail::piece_loads(&c, lo, 0, 0).expect("bounded");
            let periods: Vec<u64> = l.before.iter().map(|x| x.arrival.period_us).collect();
            assert_eq!(periods, [10_000, 20_000], "one stream per callback");
            assert!(l.before.iter().all(|x| x.c == 100));
            // η_tick = η10 + η20: in 20 ms, 2 + 1 ticks.
            let in_20ms: u64 = l.before.iter().map(|x| x.in_window(20_000)).sum();
            assert_eq!(in_20ms, 3 * 100);
            // `lo` waits for one job of each, and one tick after each.
            assert_eq!(
                r_of(&analyse(&c), "lo"),
                Outcome::Meets {
                    r_us: 10 + 10 + 10 + 2 * 100
                }
            );
        }

        // GitHub #6820 R3: no tick period exists; a periodic need is a
        // timer callback, and that callback releases the tick.
        #[test]
        fn a_component_with_no_callback_never_ticks() {
            let c = ticking(Some(100), &[]);
            assert_eq!(
                r_of(&analyse(&c), "lo"),
                Outcome::Meets { r_us: 10 + 10 + 10 }
            );
        }

        // GitHub #6820 R3.
        #[test]
        fn a_tick_after_a_callback_with_no_release_has_none() {
            let mut c = ticking(Some(100), &["/n/a", "/n/b"]);
            c.tasks[1].arrival = None;
            let m = missing(&c, "lo");
            assert!(
                m.iter().any(|g| g.dim == "release"
                    && g.reason
                        .contains("the component tick on `/n` runs after `/n/b`, which states")),
                "{m:?}"
            );
            // Its cost unstated is its own entry's gap.
            let m = missing(&ticking(None, &["/n/a"]), "lo");
            assert!(
                m.iter()
                    .any(|g| g.dim == "execution-time"
                        && g.reason.contains("`[pieces.\"/n\".tick]`")),
                "{m:?}"
            );
        }

        // GitHub #6820 R3.
        #[test]
        fn a_parameter_request_is_sporadic_in_its_services_spacing() {
            let mut c = ticking(Some(0), &[]);
            let mut params = piece("/n", PieceKind::Parameters, Some(100), None);
            c.boot_level = Some(0);
            // Unstated: a release naming every service and its key.
            c.tail_pieces.push(params.clone());
            let m = missing(&c, "lo");
            assert!(
                m.iter().any(|g| g.dim == "release"
                    && g.reason.contains("`/n/set_parameters`")
                    && g.reason
                        .contains("`nodes.n.srv.<service>.arrival_curve.min_interarrival`")),
                "{m:?}"
            );
            // Stated: one request per service, each a second apart.
            for r in &mut params.piece.requests {
                r.min_interarrival_us = Some(1_000_000);
            }
            c.tail_pieces[1] = params;
            let polled = crate::executor_sizing::PARAM_SERVICE_SLOTS as u64;
            assert_eq!(
                r_of(&analyse(&c), "lo"),
                Outcome::Meets {
                    r_us: 10 + 10 + 10 + polled * 100
                }
            );
        }

        #[test]
        fn the_built_in_services_are_those_the_executor_pools_are_sized_for() {
            use crate::executor_sizing::{LIFECYCLE_SERVICE_SLOTS, PARAM_SERVICE_SLOTS};
            assert_eq!(PieceKind::Parameters.services().len(), PARAM_SERVICE_SLOTS);
            assert_eq!(
                PieceKind::Lifecycle.services().len(),
                LIFECYCLE_SERVICE_SLOTS
            );
            assert!(PieceKind::Tick.services().is_empty());
        }

        // GitHub #6820 (142's ruling of 2026-12-19): a tick runs in the same hold
        // straight after its callback, so it is part of that callback's job,
        // charged at the callback's own release, with no R in its jitter.
        #[test]
        fn a_tick_is_charged_at_its_callbacks_own_release() {
            let c = ticking(Some(100), &["/n/a"]);
            let lo = c.tasks.iter().find(|t| t.name == "lo").unwrap().clone();
            let a = c.tasks.iter().find(|t| t.name == "/n/a").unwrap().arrival;
            let load = tail::piece_loads(&c, &lo, 0, 0).expect("bounded");
            let arrivals: Vec<_> = load.before.iter().map(|x| Some(x.arrival)).collect();
            assert_eq!(arrivals, [a]);
            assert_eq!(load.own, 0, "`lo` releases no tick");
        }

        // GitHub #6820: the pass's own work per callback wake is part of
        // that callback's job, as its tick is.
        #[test]
        fn a_pass_work_is_charged_at_its_callbacks_own_release() {
            let mut c = ticking(Some(0), &[]);
            c.overheads.pass_chores = stated(7);
            let lo = c.tasks.iter().find(|t| t.name == "lo").unwrap().clone();
            let load = tail::pass_overhead_loads(&c, &lo).expect("bounded");
            let urgent: Vec<_> = load
                .preempt
                .iter()
                .map(|x| (x.arrival.period_us, x.arrival.jitter_us))
                .collect();
            assert_eq!(urgent, [(10_000, 0), (20_000, 0)]);
            // `lo`'s own wake is its own demand, never a load on itself.
            assert_eq!(load.own, 7);
            assert!(
                !load.before.iter().any(|x| Some(x.arrival) == lo.arrival),
                "`lo` loads itself"
            );
        }

        // GitHub #6820: what a job releases at its completion delays its
        // later jobs and never itself: job q starts after q·(C + C_pass).
        #[test]
        fn a_jobs_own_pass_work_delays_its_later_jobs_and_never_itself() {
            let me = Arrival {
                period_us: 10,
                jitter_us: 0,
            };
            let (blocking, c, pass) = (5, 6, 3);
            let per_job = busy_period_jobs(me, c, pass, blocking, &[], &[]).unwrap();
            // Job 0: blocking + C; its own pass is not in its R.
            assert_eq!(per_job[0], blocking + c);
            // Job 1: blocking + (q + 1)·C + q·C_pass, less its release at T.
            assert_eq!(per_job[1], blocking + 2 * c + pass - me.period_us);
        }

        // GitHub #6820 R3.
        #[test]
        fn a_pass_costs_its_own_work_once_per_wake_of_each_source() {
            let mut c = ticking(Some(0), &[]);
            c.boot_level = Some(0);
            c.pass_wake = Some(PassWake {
                complete: true,
                unattributed: Vec::new(),
                sources: vec![WakeSource {
                    name: "transport poll".into(),
                    on: WakeLevel::Boot,
                    effect: WakeEffect::Turn,
                    period_us: Some(5_000),
                    call_site: None,
                    per_row: None,
                    trigger: None,
                }],
            });
            let quiet = r_of(&analyse(&c), "lo");
            assert_eq!(quiet, Outcome::Meets { r_us: 30 });
            c.overheads.pass_chores = stated(7);
            // Wakes in `lo`'s window: `/n/a`, `/n/b` and the transport poll
            // on the urgent level. `lo`'s own runs after it completes.
            assert_eq!(
                r_of(&analyse(&c), "lo"),
                Outcome::Meets { r_us: 30 + 3 * 7 }
            );
            // A source with no period has no rate.
            c.pass_wake.as_mut().unwrap().sources[0].period_us = None;
            let m = missing(&c, "lo");
            assert!(
                m.iter()
                    .any(|g| g.dim == "wake-rate"
                        && g.reason.contains("wake source `transport poll`")),
                "{m:?}"
            );
        }
    }

    // GitHub #6942: a more urgent job that can block on a lock pays its
    // hand-off in the window of every level below it, the holder's too.
    #[test]
    fn a_lock_users_hand_off_is_charged_to_the_less_urgent_levels_it_interferes_with() {
        let mut c = core(vec![
            task("hi", 0, 0, 1, 100, 100),
            task("lo", 1, 0, 5, 100, 100),
        ]);
        c.overheads.context_switch = stated(1);
        // o_job = 1, o_pre = 1, o_hand = 2: lo 5 + 1, hi 1 + 1 + 1.
        assert_eq!(r_of(&analyse(&c), "lo"), Outcome::Meets { r_us: 9 });
        c.rmw_locks = Some(vec![RmwLock {
            name: "l".into(),
            protocol: Some(LockProtocol::Inheritance),
            io: false,
            nests: Some(false),
            evidence: Evidence::Measured,
            users: vec![
                LockUse {
                    holder: "hi".into(),
                    cs_us: 1,
                },
                LockUse {
                    holder: "lo".into(),
                    cs_us: 2,
                },
            ],
        }]);
        let v = analyse(&c);
        // hi blocks on lo's section: its own section and hand-off...
        assert_eq!(r_of(&v, "hi"), Outcome::Meets { r_us: 6 });
        // ...and lo's window carries hi's hand-off as well.
        assert_eq!(r_of(&v, "lo"), Outcome::Meets { r_us: 11 });
        // A lock no less urgent level takes hands nothing off.
        c.rmw_locks.as_mut().unwrap()[0].users.pop();
        assert_eq!(r_of(&analyse(&c), "lo"), Outcome::Meets { r_us: 9 });
    }

    // GitHub #6923: the exact overload check, on its own.
    #[test]
    fn an_overloaded_window_is_known_never_to_close_exactly() {
        let l = |c, t, j, carry_in| Load {
            c,
            arrival: Arrival {
                period_us: t,
                jitter_us: j,
            },
            carry_in,
        };
        // U > 1.
        assert!(never_closes(0, &[l(2, 3, 0, 0), l(1, 2, 0, 0)]));
        // U < 1, even with jitter, blocking and carry-in.
        assert!(!never_closes(5, &[l(1, 3, 4, 2), l(1, 2, 0, 0)]));
        // U = 1 exactly (1/3 + 2/3): closes with nothing extra...
        assert!(!never_closes(0, &[l(1, 3, 0, 0), l(2, 3, 0, 0)]));
        // ...and never with blocking, a carried-in job or jitter.
        assert!(never_closes(1, &[l(1, 3, 0, 0), l(2, 3, 0, 0)]));
        assert!(never_closes(0, &[l(1, 3, 0, 1), l(2, 3, 0, 0)]));
        assert!(never_closes(0, &[l(1, 3, 1, 0), l(2, 3, 0, 0)]));
        // Jitter on a load that costs nothing adds nothing.
        assert!(!never_closes(
            0,
            &[l(1, 3, 0, 0), l(2, 3, 0, 0), l(0, 5, 9, 0)]
        ));
        // A sum just above 1 that f64 rounds to exactly 1.0: 1/2 + 1/4 +
        // 1/4 + 1/2^60.
        let tiny = 1 << 60;
        assert_eq!(1.0 / 2.0 + 1.0 / 4.0 + 1.0 / 4.0 + 1.0 / (tiny as f64), 1.0);
        assert!(never_closes(
            0,
            &[
                l(1, 2, 0, 0),
                l(1, 4, 0, 0),
                l(1, 4, 0, 0),
                l(1, tiny, 0, 0)
            ]
        ));
        // Past u128, the check stands aside and the iteration decides.
        let primes = [
            4_294_967_291,
            4_294_967_279,
            4_294_967_231,
            4_294_967_197,
            4_294_967_189,
        ];
        let big: Vec<Load> = primes.iter().map(|&t| l(1, t, 0, 0)).collect();
        assert!(!never_closes(0, &big));
    }

    // GitHub #6923: the case the simulator's search timed out on. The
    // kernel overheads bring the less urgent level to U = 1 exactly, and its
    // tick-released jitter means its busy period never closes; it is
    // answered without iterating towards the horizon.
    #[test]
    fn an_overloaded_level_is_answered_without_iterating_to_the_horizon() {
        let mk = |name: &str, level, c, t, j, tick_released| {
            let mut x = task(name, level, 0, c, t, t * 4);
            x.arrival = Some(Arrival {
                period_us: t,
                jitter_us: j,
            });
            x.tick_released = tick_released;
            x
        };
        let mut c = core(vec![
            mk("t0", 0, 2, 24, 1, false),
            mk("t1", 1, 3, 9, 2, true),
        ]);
        c.overheads.release = stated(1);
        c.overheads.scheduling = stated(1);
        c.overheads.context_switch = stated(1);
        c.overheads.crpd = stated(1);
        c.overheads.tick = stated(3);
        c.overheads.tick_handler = stated(0);
        FIXED_POINT_STEPS.with(|n| n.set(0));
        let v = analyse(&c);
        let steps = FIXED_POINT_STEPS.with(std::cell::Cell::get);
        assert_eq!(r_of(&v, "t1"), never_lets_up());
        assert!(matches!(r_of(&v, "t0"), Outcome::Meets { .. }));
        assert!(steps < 100, "{steps} fixed-point steps");
    }

    // GitHub #6923: U = 1 exactly with nothing carried still closes, and
    // is iterated to its bound rather than refused.
    #[test]
    fn a_level_at_exactly_full_load_with_nothing_extra_still_has_a_bound() {
        let c = core(vec![task("hi", 0, 0, 1, 3, 3), task("lo", 1, 0, 2, 3, 3)]);
        assert_eq!(r_of(&analyse(&c), "lo"), Outcome::Meets { r_us: 3 });
        // The same level with one more microsecond of release jitter never
        // lets up.
        let mut j = c.clone();
        j.tasks[0].arrival = Some(Arrival {
            period_us: 3,
            jitter_us: 1,
        });
        assert_eq!(r_of(&analyse(&j), "lo"), never_lets_up());
    }
}
