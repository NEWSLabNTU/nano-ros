// RFC-0155 D13 and D17, GitHub #6878.
//! A discrete-event simulator of one core's schedule: the independent model
//! an adversarial search checks the response-time analysis against.
//!
//! It reads the same [`Core`] the analysis reads (`rta::analyse`) and nothing
//! else of it: no term, no formula, no helper of `rta` is called here, so a
//! defect in the analysis is not copied into its checker. What it implements
//! instead is the scheduling the analysis *claims* to bound, mechanically:
//!
//! - **levels** are fixed priority, 0 the most urgent, with preemption
//!   between them; inside a level one worker runs its callbacks to
//!   completion, by rank, then in registration order. While a level's job is
//!   started and unfinished (running, preempted or blocked on a lock) no
//!   other job of that level starts: the worker is one thread;
//! - **passes** (GitHub #7428): a level's worker works in passes, as
//!   `Executor::spin_once` does. Each callback starts at most once per pass.
//!   A release joins the running pass, except a callback's whose releases
//!   cannot (`extra_pass`: a timer, a slot no arrival is attributed to),
//!   which are seen only at the front of a pass. A pass is over when nothing
//!   in it is left to run;
//! - **bursts** (GitHub #7449): one dispatch of a subscription (`bursts`)
//!   runs its callback for every message that waits, before anything else of
//!   its level. The streams of one subscription (one per publisher) are one
//!   callback: one dispatch a pass takes the waiting messages of all;
//! - **`np_with`**: a callback does not preempt a less urgent callback it
//!   names;
//! - **backend tasks** run at their level, above that level's callbacks and
//!   preempting them;
//! - **interrupts** (the board's sources and the kernel tick) run above
//!   everything;
//! - **kernel overheads** are events, not terms: a job pays release,
//!   scheduling decision and context switch before it runs; a preempted job
//!   pays a decision, a switch back and the cache reload when it resumes; an
//!   interrupt pays its entry and exit beside its handler; the tick handler
//!   runs at every tick;
//! - **releases**: a job falls due at its nominal release plus an
//!   adversarial delay within the stated jitter, and a tick-released one is
//!   made ready at the next tick, mechanically. Its response is measured
//!   from the NOMINAL release, as the analysis measures it;
//! - **RMW locks**: each holder's job holds each of its locks for one
//!   section inside its own execution (a section is part of the holder's C,
//!   never time added to it), placed and sized by the adversary within the
//!   stated `cs_us`, nested when the adversary chooses (never under a lock
//!   stated not to nest, `nests = false`). A job that finds its
//!   lock held blocks, and its worker with it. Under `Inheritance` the holder
//!   runs at the most urgent priority of the jobs it blocks, transitively;
//!   under `Ceiling` it runs at the lock's ceiling (the most urgent holder's
//!   priority) while it holds it; a lock with no protocol is a plain mutex.
//!
//! What it does not model yet is refused by [`simulate`] with the construct
//! named ([`Unsupported`]), never run as if absent: servers, suspension and
//! EDF levels.
//!
//! The adversary's choices are a [`Scenario`]: per entity, a phase, a delay
//! per job within its jitter, an execution time per job within `[0, C]` and
//! where its lock sections fall. [`oracle`] compares a run with the
//! analysis's verdicts.

use std::collections::BTreeMap;

use nros_orchestration_ir::rta::{
    Core, LevelOrder, LockProtocol, STREAM, Service, Suspension, Task, Term,
};

pub mod oracle;

/// Where one lock section of a job falls, in per-mille.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Section {
    /// Its start, as a fraction of the room the job's execution leaves
    /// before it (`exec − len`).
    pub offset_permille: u16,
    /// Its length, as a fraction of the stated `cs_us`.
    pub len_permille: u16,
}

/// What the adversary chooses for one released entity (a callback, a backend
/// task, an interrupt source).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Choices {
    /// The first nominal release, in `[0, T)`.
    pub phase_us: u64,
    /// Per job, a delay after the nominal release, clamped to the stated
    /// jitter; cycled when shorter than the run. Empty: no delay.
    pub delay_us: Vec<u64>,
    /// Per job, its execution time in per-mille of C (clamped to 1000);
    /// cycled. Empty: every job takes its full C.
    pub exec_permille: Vec<u16>,
    /// Per job and per lock the entity holds (in the core's lock order),
    /// where the section falls; cycled. Empty: every section is its full
    /// `cs_us`, at the start of the job.
    pub sections: Vec<Section>,
    /// Every section of a job starts at the first one's offset, so they
    /// nest (the longest outermost).
    pub nest: bool,
}

/// One run's adversarial choices, by entity name, and how long it runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scenario {
    /// Jobs released at or after this nominal time are not released.
    pub horizon_us: u64,
    /// By callback, backend task or interrupt-source name. An entity not
    /// listed is released at phase 0 with no delay and its full C: the
    /// critical instant.
    pub choices: BTreeMap<String, Choices>,
}

/// One job's life.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Job {
    pub nominal_us: u64,
    pub ready_us: u64,
    /// When it first had the CPU.
    pub start_us: u64,
    pub finish_us: u64,
}

impl Job {
    /// Its response time, from the nominal release.
    #[must_use]
    pub fn response_us(&self) -> u64 {
        self.finish_us - self.nominal_us
    }
}

/// A run: each callback's finished jobs, in release order. A job still
/// running at the end of the run is not listed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Trace {
    pub jobs: BTreeMap<String, Vec<Job>>,
    /// The run stopped with work still waiting on a lock nobody would
    /// release (a deadlock the adversary's nesting made): no response of the
    /// stuck jobs is listed, and a reader must not read the trace as clean.
    pub deadlocked: bool,
}

impl Trace {
    /// A callback's largest observed response, `None` when no job finished.
    #[must_use]
    pub fn max_response_us(&self, callback: &str) -> Option<u64> {
        self.jobs.get(callback)?.iter().map(Job::response_us).max()
    }

    /// The passes before job `k` of `callback`, as `rta`'s count for a level
    /// that waits sees them (GitHub #7475): `q`, how many of the callback's
    /// own jobs were made ready in its busy interval before job `k`, and the
    /// most jobs any one callback in `behind` started in that interval before
    /// job `k` did, and how many jobs of the callback or of one in `ahead`
    /// were made ready in the interval by the time job `k` started. rlm
    /// proves the starts are at most one more than that last count
    /// (`RlmProofs.Rta.order_of_passes`), which `waiting_jobs` charges since
    /// GitHub #7475; it charged `q + 1` before. `None` when job `k` did not
    /// finish.
    ///
    /// The busy interval is the callback's own: it runs back from job `k`'s
    /// ready instant to the last instant at which every job of the callback
    /// or of a callback in `ahead`, made ready before it, had finished. Jobs
    /// still running at the end of the run are not listed, so name only
    /// callbacks whose jobs all finished before job `k` started.
    #[must_use]
    pub fn passes_before(
        &self,
        callback: &str,
        k: usize,
        ahead: &[&str],
        behind: &[&str],
    ) -> Option<(u64, u64, u64)> {
        let own = self.jobs.get(callback)?;
        let job = own.get(k)?;
        let urgent: Vec<&Job> = ahead
            .iter()
            .filter_map(|a| self.jobs.get(*a))
            .flatten()
            .chain(own.iter())
            .collect();
        let mut from = job.ready_us;
        while let Some(earlier) = urgent
            .iter()
            .filter(|j| j.ready_us < from && j.finish_us > from)
            .map(|j| j.ready_us)
            .min()
        {
            from = earlier;
        }
        let q = own
            .iter()
            .filter(|j| j.ready_us >= from && j.ready_us < job.ready_us)
            .count() as u64;
        let starts = behind
            .iter()
            .filter_map(|b| self.jobs.get(*b))
            .map(|jobs| {
                jobs.iter()
                    .filter(|j| j.start_us >= from && j.start_us < job.start_us)
                    .count() as u64
            })
            .max()
            .unwrap_or(0);
        let competing = urgent
            .iter()
            .filter(|j| j.ready_us >= from && j.ready_us <= job.start_us)
            .count() as u64;
        Some((q, starts, competing))
    }
}

/// A construct of the core the simulator has no semantics for yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unsupported(pub String);

impl std::fmt::Display for Unsupported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the simulator does not model {}", self.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    Interrupt,
    Backend { level: usize },
    Callback { level: usize, rank: usize },
}

impl Class {
    /// Smaller is more urgent: interrupts, then per level its backend tasks,
    /// then its callbacks.
    fn urgency(self) -> usize {
        match self {
            Class::Interrupt => 0,
            Class::Backend { level } => 2 * level + 1,
            Class::Callback { level, .. } => 2 * level + 2,
        }
    }
}

#[derive(Clone, Debug)]
struct Entity {
    name: String,
    class: Class,
    c_us: u64,
    period_us: u64,
    jitter_us: u64,
    tick_released: bool,
    /// The callbacks it does not preempt (callbacks only).
    np_with: Vec<String>,
    /// Its releases are seen only at the front of a pass (callbacks only).
    front_only: bool,
    /// One dispatch of it runs every job of it that waits (callbacks only).
    bursts: bool,
    /// The callback it is, for a task of the core: a subscription's streams
    /// (one per publisher) are one callback, and share its slot.
    slot: usize,
    choices: Choices,
    /// Whether it is a callback whose jobs the trace records.
    recorded: bool,
    /// What one of its jobs costs besides its own C before it runs.
    prefix_us: u64,
    /// The locks it holds, with each section's stated length.
    locks: Vec<(usize, u64)>,
}

#[derive(Clone, Copy, Debug)]
struct Lock {
    protocol: Option<LockProtocol>,
    /// The most urgent holder's urgency.
    ceiling: usize,
    /// The stated premise: `Some(false)` means no holder takes another lock
    /// while it holds this one, so the adversary never nests under it.
    nests: Option<bool>,
}

#[derive(Clone, Debug)]
struct Live {
    entity: usize,
    nominal_us: u64,
    ready_us: u64,
    /// Kernel work owed before the body continues (the prefix, then each
    /// resume's).
    overhead_us: u64,
    /// The body's length and how much of it has run.
    body_us: u64,
    done_us: u64,
    /// (lock, start, end) in body coordinates.
    sections: Vec<(usize, u64, u64)>,
    held: Vec<usize>,
    blocked_on: Option<usize>,
    /// Release order, for FIFO at equal rank.
    seq: u64,
    started: bool,
    start_us: u64,
    /// It was there at the front of its level's running pass.
    scanned: bool,
}

fn us(t: Option<&Term>) -> u64 {
    t.map_or(0, |t| t.us)
}

/// Run `core` under `scenario`.
///
/// # Errors
///
/// [`Unsupported`] naming the first construct the simulator does not model.
pub fn simulate(core: &Core, scenario: &Scenario) -> Result<Trace, Unsupported> {
    let (entities, locks) = entities(core, scenario)?;
    let releases = releases(&entities, &locks, core, scenario.horizon_us);
    Ok(run(&entities, &locks, &releases, core))
}

/// The index of the first task of `t`'s callback: `t`'s own, or its first
/// stream's.
fn slot_of(tasks: &[Task], t: &Task) -> usize {
    let callback = |t: &Task| t.name.split(STREAM).next().map(str::to_owned);
    tasks
        .iter()
        .position(|o| callback(o) == callback(t))
        .unwrap_or(usize::MAX)
}

fn entities(core: &Core, scenario: &Scenario) -> Result<(Vec<Entity>, Vec<Lock>), Unsupported> {
    let o = &core.overheads;
    let per_job =
        us(o.release.as_ref()) + us(o.scheduling.as_ref()) + us(o.context_switch.as_ref());
    let pick = |name: &str| scenario.choices.get(name).cloned().unwrap_or_default();
    if core.level_order.contains(&LevelOrder::Edf) {
        return Err(Unsupported("an EDF level".into()));
    }
    let mut out = Vec::new();
    for t in &core.tasks {
        if t.service != Service::Direct {
            return Err(Unsupported(format!("`{}`'s server", t.name)));
        }
        if !matches!(t.suspension, Some(Suspension::None)) {
            return Err(Unsupported(format!("`{}`'s suspension", t.name)));
        }
        // A callback with no C or no release has no bound to check and
        // nothing to run; its load is the analysis's problem, not a run's.
        let (Some(c), Some(a)) = (t.c_us, t.arrival) else {
            return Err(Unsupported(format!("`{}` with no C or release", t.name)));
        };
        out.push(Entity {
            name: t.name.clone(),
            class: Class::Callback {
                level: t.level,
                rank: t.rank,
            },
            c_us: c,
            period_us: a.period_us,
            jitter_us: a.jitter_us,
            tick_released: t.tick_released,
            np_with: t.np_with.clone(),
            front_only: t.extra_pass,
            bursts: t.bursts,
            slot: slot_of(&core.tasks, t),
            choices: pick(&t.name),
            recorded: true,
            prefix_us: per_job,
            locks: vec![],
        });
    }
    for b in core.backend.iter().flatten() {
        out.push(Entity {
            name: b.name.clone(),
            class: Class::Backend { level: b.level },
            c_us: b.c_us,
            period_us: b.arrival.period_us,
            jitter_us: b.arrival.jitter_us,
            tick_released: false,
            np_with: vec![],
            front_only: false,
            bursts: false,
            slot: usize::MAX,
            choices: pick(&b.name),
            recorded: false,
            prefix_us: per_job,
            locks: vec![],
        });
    }
    let irq_entry = us(o.interrupt.as_ref());
    for i in core.interrupts.iter().flatten() {
        let Some(a) = i.arrival else {
            return Err(Unsupported(format!("interrupt `{}` with no rate", i.name)));
        };
        out.push(Entity {
            name: i.name.clone(),
            class: Class::Interrupt,
            c_us: i.c_us,
            period_us: a.period_us,
            jitter_us: a.jitter_us,
            tick_released: false,
            np_with: vec![],
            front_only: false,
            bursts: false,
            slot: usize::MAX,
            choices: pick(&i.name),
            recorded: false,
            prefix_us: irq_entry,
            locks: vec![],
        });
    }
    if let (Some(tick), Some(h)) = (o.tick.as_ref(), o.tick_handler.as_ref())
        && tick.us > 0
    {
        out.push(Entity {
            name: "\u{0}tick".into(),
            class: Class::Interrupt,
            c_us: h.us,
            period_us: tick.us,
            jitter_us: 0,
            tick_released: false,
            np_with: vec![],
            front_only: false,
            bursts: false,
            slot: usize::MAX,
            choices: Choices::default(),
            recorded: false,
            prefix_us: 0,
            locks: vec![],
        });
    }
    if out.iter().any(|e| e.period_us == 0) {
        return Err(Unsupported("a release with period 0".into()));
    }
    let mut locks = Vec::new();
    for l in core.rmw_locks.iter().flatten() {
        let id = locks.len();
        let mut ceiling = usize::MAX;
        for u in &l.users {
            if let Some(e) = out.iter_mut().find(|e| e.name == u.holder) {
                ceiling = ceiling.min(e.class.urgency());
                e.locks.push((id, u.cs_us));
            }
        }
        locks.push(Lock {
            protocol: l.protocol,
            ceiling,
            nests: l.nests,
        });
    }
    Ok((out, locks))
}

struct Release {
    ready_us: u64,
    entity: usize,
    nominal_us: u64,
    body_us: u64,
    sections: Vec<(usize, u64, u64)>,
}

/// A job's lock sections in body coordinates, from the adversary's choices.
///
/// A job holding a lock whose premise says no holder takes another lock
/// under it (`nests: Some(false)`) keeps its sections apart: each moves to
/// start no earlier than the one before ends, cut at the body's end. That
/// also forbids nesting under its other locks, which asks less of the
/// adversary than the premise allows, never more.
fn sections(e: &Entity, locks: &[Lock], job: usize, body_us: u64) -> Vec<(usize, u64, u64)> {
    let ch = &e.choices;
    let mut out = Vec::new();
    let mut nest_at = None;
    for (n, &(lock, cs)) in e.locks.iter().enumerate() {
        let s = if ch.sections.is_empty() {
            Section {
                offset_permille: 0,
                len_permille: 1000,
            }
        } else {
            ch.sections[(job * e.locks.len() + n) % ch.sections.len()]
        };
        // Part of the holder's C: never longer than what the job runs.
        let len = (cs * u64::from(s.len_permille.min(1000)))
            .div_ceil(1000)
            .min(body_us);
        let start = match (ch.nest, nest_at) {
            (true, Some(at)) => at,
            _ => ((body_us - len) * u64::from(s.offset_permille.min(1000))) / 1000,
        };
        if ch.nest && nest_at.is_none() {
            nest_at = Some(start);
        }
        let end = (start + len).min(body_us);
        // An empty section never contends.
        if end > start {
            out.push((lock, start, end));
        }
    }
    // Nested properly: outer first and longest.
    out.sort_by_key(|&(lock, s, e)| (s, std::cmp::Reverse(e), lock));
    if out.len() > 1 && out.iter().any(|&(l, _, _)| locks[l].nests == Some(false)) {
        let mut free = 0;
        out = out
            .into_iter()
            .filter_map(|(lock, s, e)| {
                let e = (e - s + s.max(free)).min(body_us);
                let s = s.max(free);
                (e > s).then(|| {
                    free = e;
                    (lock, s, e)
                })
            })
            .collect();
    }
    out
}

fn releases(entities: &[Entity], locks: &[Lock], core: &Core, horizon_us: u64) -> Vec<Release> {
    let tick = core.overheads.tick.as_ref().map_or(0, |t| t.us);
    let mut out = Vec::new();
    for (i, e) in entities.iter().enumerate() {
        let ch = &e.choices;
        let mut k = 0usize;
        loop {
            let nominal = (ch.phase_us % e.period_us) + (k as u64) * e.period_us;
            if nominal >= horizon_us {
                break;
            }
            let delay = if ch.delay_us.is_empty() {
                0
            } else {
                ch.delay_us[k % ch.delay_us.len()].min(e.jitter_us)
            };
            let mut ready = nominal + delay;
            if e.tick_released && tick > 0 {
                ready = ready.div_ceil(tick) * tick;
            }
            let permille = if ch.exec_permille.is_empty() {
                1000
            } else {
                u64::from(ch.exec_permille[k % ch.exec_permille.len()].min(1000))
            };
            let body = (e.c_us * permille).div_ceil(1000);
            out.push(Release {
                ready_us: ready,
                entity: i,
                nominal_us: nominal,
                body_us: body,
                sections: sections(e, locks, k, body),
            });
            k += 1;
        }
    }
    out.sort_by_key(|r| (r.ready_us, r.entity, r.nominal_us));
    out
}

struct Sim<'a> {
    entities: &'a [Entity],
    locks: &'a [Lock],
    /// Every live job: ready, running, preempted or blocked.
    jobs: Vec<Live>,
    /// Index into `jobs` of the running one.
    running: Option<usize>,
    holder: Vec<Option<usize>>,
    /// Per entity: whether it already ran in its level's running pass.
    ran: Vec<bool>,
    /// Per level: the slot whose dispatch still has waiting jobs to run.
    burst: BTreeMap<usize, usize>,
}

impl Sim<'_> {
    fn base(&self, j: usize) -> usize {
        self.entities[self.jobs[j].entity].class.urgency()
    }

    /// Its urgency now: raised by the ceilings of the ceiling-protocol
    /// locks it holds and, transitively, by the jobs blocked on its
    /// inheritance-protocol locks.
    fn effective(&self, j: usize) -> usize {
        let mut eff: Vec<usize> = (0..self.jobs.len()).map(|i| self.base(i)).collect();
        for (i, l) in self.jobs.iter().enumerate() {
            for &h in &l.held {
                if self.locks[h].protocol == Some(LockProtocol::Ceiling) {
                    eff[i] = eff[i].min(self.locks[h].ceiling);
                }
            }
        }
        // Inheritance, to a fixed point: chains are at most as long as the
        // job set.
        for _ in 0..self.jobs.len() {
            let mut moved = false;
            for (w, l) in self.jobs.iter().enumerate() {
                let Some(lock) = l.blocked_on else { continue };
                if self.locks[lock].protocol != Some(LockProtocol::Inheritance) {
                    continue;
                }
                if let Some(h) = self.holder[lock]
                    && eff[w] < eff[h]
                {
                    eff[h] = eff[w];
                    moved = true;
                }
            }
            if !moved {
                break;
            }
        }
        eff[j]
    }

    fn level_of(&self, j: usize) -> Option<usize> {
        match self.entities[self.jobs[j].entity].class {
            Class::Callback { level, .. } => Some(level),
            _ => None,
        }
    }

    /// Whether `j`, not started, can start in its level's running pass.
    fn in_pass(&self, j: usize) -> bool {
        let l = &self.jobs[j];
        !self.ran[l.entity] && (l.scanned || !self.entities[l.entity].front_only)
    }

    /// End the pass of every level that has nothing left to run in it, and
    /// see what waits as the next one's front does.
    fn turn_passes(&mut self) {
        let mut levels: Vec<usize> = self
            .entities
            .iter()
            .filter_map(|e| match e.class {
                Class::Callback { level, .. } => Some(level),
                _ => None,
            })
            .collect();
        levels.sort_unstable();
        levels.dedup();
        for level in levels {
            if self.burst.contains_key(&level) {
                continue;
            }
            let mine: Vec<usize> = (0..self.jobs.len())
                .filter(|&j| self.level_of(j) == Some(level))
                .collect();
            if mine
                .iter()
                .any(|&j| self.jobs[j].started || self.in_pass(j))
            {
                continue;
            }
            for (e, ran) in self.entities.iter().zip(&mut self.ran) {
                if matches!(e.class, Class::Callback { level: l, .. } if l == level) {
                    *ran = false;
                }
            }
            for j in mine {
                self.jobs[j].scanned = true;
            }
        }
    }

    /// Whether `j` may run now: not blocked, and not a callback whose level's
    /// worker is busy with another started job or whose turn is another pass.
    fn eligible(&self, j: usize) -> bool {
        let l = &self.jobs[j];
        if l.blocked_on.is_some() {
            return false;
        }
        let Class::Callback { level, .. } = self.entities[l.entity].class else {
            return true;
        };
        if let Some(&e) = self.burst.get(&level) {
            return self.entities[l.entity].slot == e;
        }
        l.started
            || (self.in_pass(j)
                && !self.jobs.iter().any(|o| {
                    o.started
                        && matches!(self.entities[o.entity].class,
                        Class::Callback { level: ol, .. } if ol == level)
                }))
    }

    fn key(&self, j: usize) -> (usize, bool, usize, usize, u64) {
        let l = &self.jobs[j];
        let (rank, slot) = match self.entities[l.entity].class {
            Class::Callback { rank, .. } => (rank, self.entities[l.entity].slot),
            _ => (0, 0),
        };
        (self.effective(j), !l.started, rank, slot, l.seq)
    }

    fn preempts(&self, new: usize, running: usize) -> bool {
        let (n, r) = (
            &self.entities[self.jobs[new].entity],
            &self.entities[self.jobs[running].entity],
        );
        if matches!(n.class, Class::Callback { .. })
            && matches!(r.class, Class::Callback { .. })
            && n.np_with.contains(&r.name)
        {
            return false;
        }
        self.effective(new) < self.effective(running)
    }

    fn best(&self, except: Option<usize>) -> Option<usize> {
        (0..self.jobs.len())
            .filter(|&j| Some(j) != except && self.eligible(j))
            .min_by_key(|&j| self.key(j))
    }
}

fn run(entities: &[Entity], locks: &[Lock], releases: &[Release], core: &Core) -> Trace {
    let o = &core.overheads;
    let resume_us = us(o.scheduling.as_ref()) + us(o.context_switch.as_ref()) + us(o.crpd.as_ref());
    let mut sim = Sim {
        entities,
        locks,
        jobs: Vec::new(),
        running: None,
        holder: vec![None; locks.len()],
        ran: vec![false; entities.len()],
        burst: BTreeMap::new(),
    };
    let mut trace = Trace::default();
    let mut now = 0u64;
    let mut next = 0usize;
    let mut seq = 0u64;
    loop {
        while next < releases.len() && releases[next].ready_us <= now {
            let r = &releases[next];
            sim.jobs.push(Live {
                entity: r.entity,
                nominal_us: r.nominal_us,
                ready_us: r.ready_us,
                overhead_us: entities[r.entity].prefix_us,
                body_us: r.body_us,
                done_us: 0,
                sections: r.sections.clone(),
                held: vec![],
                blocked_on: None,
                seq,
                started: false,
                start_us: 0,
                scanned: false,
            });
            seq += 1;
            next += 1;
        }
        sim.turn_passes();
        // Dispatch: keep the running job unless a ready one preempts it, or
        // it blocked.
        let cur = sim.running.filter(|&c| sim.jobs[c].blocked_on.is_none());
        let pick = match cur {
            Some(c) => match sim.best(Some(c)) {
                Some(b) if sim.preempts(b, c) => {
                    if entities[sim.jobs[b].entity].class != Class::Interrupt {
                        sim.jobs[c].overhead_us += resume_us;
                    }
                    Some(b)
                }
                _ => Some(c),
            },
            None => sim.best(None),
        };
        sim.running = pick;
        if let Some(j) = pick {
            if !sim.jobs[j].started {
                sim.jobs[j].start_us = now;
            }
            sim.jobs[j].started = true;
            let e = &entities[sim.jobs[j].entity];
            if matches!(e.class, Class::Callback { .. }) {
                for (o, ran) in entities.iter().zip(&mut sim.ran) {
                    *ran |= o.slot == e.slot;
                }
            }
        }
        let next_release = releases.get(next).map(|r| r.ready_us);
        let Some(j) = pick else {
            match next_release {
                Some(t) => {
                    now = t;
                    continue;
                }
                None => {
                    trace.deadlocked = !sim.jobs.is_empty();
                    break;
                }
            }
        };
        // At a section start whose lock it does not hold yet: take it or
        // block.
        if sim.jobs[j].overhead_us == 0 {
            let at = sim.jobs[j].done_us;
            let want = sim.jobs[j]
                .sections
                .iter()
                .find(|&&(l, s, _)| s == at && !sim.jobs[j].held.contains(&l))
                .map(|&(l, ..)| l);
            if let Some(l) = want {
                match sim.holder[l] {
                    None => {
                        sim.holder[l] = Some(j);
                        sim.jobs[j].held.push(l);
                        continue;
                    }
                    Some(h) if h != j => {
                        sim.jobs[j].blocked_on = Some(l);
                        sim.running = None;
                        continue;
                    }
                    Some(_) => {}
                }
            }
        }
        // Run until the next event.
        let live = &sim.jobs[j];
        let step = if live.overhead_us > 0 {
            live.overhead_us
        } else {
            let at = live.done_us;
            live.sections
                .iter()
                .flat_map(|&(_, s, e)| [s, e])
                .filter(|&b| b > at)
                .min()
                .unwrap_or(live.body_us)
                .min(live.body_us)
                - at
        };
        let step = match next_release {
            Some(t) if t < now + step => t - now,
            _ => step,
        };
        now += step;
        let live = &mut sim.jobs[j];
        if live.overhead_us > 0 {
            live.overhead_us -= step;
        } else {
            live.done_us += step;
        }
        // Release every section that ended here.
        if live.overhead_us == 0 {
            let at = live.done_us;
            let ended: Vec<usize> = live
                .sections
                .iter()
                .filter(|&&(_, _, e)| e == at)
                .map(|&(l, ..)| l)
                .filter(|l| live.held.contains(l))
                .collect();
            for l in ended {
                sim.jobs[j].held.retain(|&h| h != l);
                sim.holder[l] = None;
                for w in &mut sim.jobs {
                    if w.blocked_on == Some(l) {
                        w.blocked_on = None;
                    }
                }
            }
        }
        let live = &sim.jobs[j];
        if live.overhead_us == 0 && live.done_us == live.body_us {
            let finished = sim.jobs.remove(j);
            sim.running = None;
            let e = &entities[finished.entity];
            if let Class::Callback { level, .. } = e.class {
                sim.burst.remove(&level);
                if e.bursts && sim.jobs.iter().any(|l| entities[l.entity].slot == e.slot) {
                    sim.burst.insert(level, e.slot);
                }
            }
            if e.recorded {
                trace.jobs.entry(e.name.clone()).or_default().push(Job {
                    nominal_us: finished.nominal_us,
                    ready_us: finished.ready_us,
                    start_us: finished.start_us,
                    finish_us: now,
                });
            }
            // Indices above `j` moved down by one.
            for h in &mut sim.holder {
                if let Some(x) = h
                    && *x > j
                {
                    *x -= 1;
                }
            }
        }
    }
    for jobs in trace.jobs.values_mut() {
        jobs.sort_by_key(|j| j.nominal_us);
    }
    trace
}

#[cfg(test)]
mod tests;
