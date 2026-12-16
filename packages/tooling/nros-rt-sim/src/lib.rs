//! A discrete-event simulator of one core's schedule: the independent model
//! RFC-0155 D13's adversarial search checks the response-time analysis
//! against (GitHub #6878).
//!
//! It reads the same [`Core`] the analysis reads (`rta::analyse`) and nothing
//! else of it: no term, no formula, no helper of `rta` is called here, so a
//! defect in the analysis is not copied into its checker. What it implements
//! instead is the scheduling the analysis *claims* to bound, mechanically:
//!
//! - **levels** are fixed priority, 0 the most urgent, with preemption
//!   between them; inside a level one worker runs its callbacks to
//!   completion, by rank, first in first out at equal rank. A started job of
//!   a level finishes before any other job of that level starts;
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
//!   from the NOMINAL release, as the analysis measures it.
//!
//! What it does not model yet is refused by [`simulate`] with the construct
//! named ([`Unsupported`]), never run as if absent: servers, RMW locks,
//! `extra_pass`, suspension and EDF levels.
//!
//! The adversary's choices are a [`Scenario`]: per entity, a phase, a delay
//! per job within its jitter and an execution time per job within `[0, C]`.
//! [`oracle::soundness`] compares a run with the analysis's verdicts.

use std::collections::BTreeMap;

use nros_orchestration_ir::rta::{Core, Service, Suspension, Term};

pub mod oracle;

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
}

impl Trace {
    /// A callback's largest observed response, `None` when no job finished.
    #[must_use]
    pub fn max_response_us(&self, callback: &str) -> Option<u64> {
        self.jobs.get(callback)?.iter().map(Job::response_us).max()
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

/// Who runs, most urgent first: interrupts, then per level its backend
/// tasks, then its callbacks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Class {
    Interrupt,
    Backend { level: usize },
    Callback { level: usize, rank: usize },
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
    choices: Choices,
    /// Whether it is a callback whose jobs the trace records.
    recorded: bool,
    /// What one of its jobs costs besides its own C before it runs.
    prefix_us: u64,
}

#[derive(Clone, Debug)]
struct Live {
    entity: usize,
    nominal_us: u64,
    ready_us: u64,
    remaining_us: u64,
    /// Release order, for FIFO at equal rank.
    seq: u64,
    started: bool,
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
    let entities = entities(core, scenario)?;
    let releases = releases(&entities, core, scenario.horizon_us);
    Ok(run(&entities, releases, core))
}

fn entities(core: &Core, scenario: &Scenario) -> Result<Vec<Entity>, Unsupported> {
    let o = &core.overheads;
    let per_job =
        us(o.release.as_ref()) + us(o.scheduling.as_ref()) + us(o.context_switch.as_ref());
    let pick = |name: &str| scenario.choices.get(name).cloned().unwrap_or_default();
    if core
        .level_order
        .contains(&nros_orchestration_ir::rta::LevelOrder::Edf)
    {
        return Err(Unsupported("an EDF level".into()));
    }
    if core.rmw_locks.as_ref().is_some_and(|l| !l.is_empty()) {
        return Err(Unsupported("RMW locks".into()));
    }
    let mut out = Vec::new();
    for t in &core.tasks {
        if t.service != Service::Direct {
            return Err(Unsupported(format!("`{}`'s server", t.name)));
        }
        if t.extra_pass {
            return Err(Unsupported(format!("`{}`'s extra pass", t.name)));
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
            choices: pick(&t.name),
            recorded: true,
            prefix_us: per_job,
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
            choices: pick(&b.name),
            recorded: false,
            prefix_us: per_job,
        });
    }
    let irq_entry = us(o.interrupt.as_ref());
    let irqs = core.interrupts.iter().flatten();
    for i in irqs {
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
            choices: pick(&i.name),
            recorded: false,
            prefix_us: irq_entry,
        });
    }
    if let (Some(tick), Some(h)) = (o.tick.as_ref(), o.tick_handler.as_ref()) {
        if tick.us > 0 {
            out.push(Entity {
                name: "\u{0}tick".into(),
                class: Class::Interrupt,
                c_us: h.us,
                period_us: tick.us,
                jitter_us: 0,
                tick_released: false,
                np_with: vec![],
                choices: Choices::default(),
                recorded: false,
                prefix_us: 0,
            });
        }
    }
    if out.iter().any(|e| e.period_us == 0) {
        return Err(Unsupported("a release with period 0".into()));
    }
    Ok(out)
}

/// Every job's (ready, entity, nominal, demand), sorted by ready time.
fn releases(entities: &[Entity], core: &Core, horizon_us: u64) -> Vec<(u64, usize, u64, u64)> {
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
            let exec = (e.c_us * permille).div_ceil(1000);
            out.push((ready, i, nominal, exec + e.prefix_us));
            k += 1;
        }
    }
    out.sort_by_key(|&(ready, i, nominal, _)| (ready, i, nominal));
    out
}

/// Whether `new` may preempt `running`.
fn preempts(new: &Entity, running: &Entity) -> bool {
    match (new.class, running.class) {
        (Class::Interrupt, Class::Interrupt) => false,
        (Class::Interrupt, _) => true,
        (_, Class::Interrupt) => false,
        (Class::Backend { level: n }, Class::Backend { level: r }) => n < r,
        (Class::Backend { level: n }, Class::Callback { level: r, .. }) => n <= r,
        (Class::Callback { level: n, .. }, Class::Backend { level: r }) => n < r,
        (Class::Callback { level: n, .. }, Class::Callback { level: r, .. }) => {
            n < r && !new.np_with.contains(&running.name)
        }
    }
}

/// The dispatch key: most urgent first; within a level a started job of a
/// callback finishes before another starts (run to completion), then rank,
/// then release order.
fn key(e: &Entity, l: &Live) -> (u8, usize, u8, bool, usize, u64) {
    match e.class {
        Class::Interrupt => (0, 0, 0, !l.started, 0, l.seq),
        Class::Backend { level } => (1, level, 0, !l.started, 0, l.seq),
        Class::Callback { level, rank } => (1, level, 1, !l.started, rank, l.seq),
    }
}

fn run(entities: &[Entity], releases: Vec<(u64, usize, u64, u64)>, core: &Core) -> Trace {
    let o = &core.overheads;
    let resume_us = us(o.scheduling.as_ref()) + us(o.context_switch.as_ref()) + us(o.crpd.as_ref());
    let mut trace = Trace::default();
    let mut ready: Vec<Live> = Vec::new();
    let mut running: Option<Live> = None;
    let mut now = 0u64;
    let mut next = 0usize;
    let mut seq = 0u64;
    loop {
        // Admit every release due now.
        while next < releases.len() && releases[next].0 <= now {
            let (r, entity, nominal, demand) = releases[next];
            ready.push(Live {
                entity,
                nominal_us: nominal,
                ready_us: r,
                remaining_us: demand,
                seq,
                started: false,
            });
            seq += 1;
            next += 1;
        }
        // Preempt the running job if a ready one may.
        if let Some(cur) = running.take() {
            let best = ready
                .iter()
                .enumerate()
                .filter(|(_, l)| preempts(&entities[l.entity], &entities[cur.entity]))
                .min_by_key(|(_, l)| key(&entities[l.entity], l))
                .map(|(i, _)| i);
            match best {
                Some(i) => {
                    let mut preempted = cur;
                    // It pays a decision, the switch back and the reload
                    // when it resumes; interrupts return without a switch.
                    if entities[ready[i].entity].class != Class::Interrupt {
                        preempted.remaining_us += resume_us;
                    }
                    ready.push(preempted);
                    let mut chosen = ready.swap_remove(i);
                    chosen.started = true;
                    running = Some(chosen);
                }
                None => running = Some(cur),
            }
        }
        if running.is_none() {
            if let Some(i) = ready
                .iter()
                .enumerate()
                .min_by_key(|(_, l)| key(&entities[l.entity], l))
                .map(|(i, _)| i)
            {
                let mut chosen = ready.swap_remove(i);
                chosen.started = true;
                running = Some(chosen);
            }
        }
        let next_release = releases.get(next).map(|r| r.0);
        match (&mut running, next_release) {
            (None, None) => break,
            (None, Some(t)) => now = t,
            (Some(cur), nr) => {
                let done = now + cur.remaining_us;
                if nr.is_some_and(|t| t < done) {
                    let t = nr.unwrap_or(done);
                    cur.remaining_us -= t - now;
                    now = t;
                } else {
                    now = done;
                    let finished = running.take().expect("running");
                    let e = &entities[finished.entity];
                    if e.recorded {
                        trace.jobs.entry(e.name.clone()).or_default().push(Job {
                            nominal_us: finished.nominal_us,
                            ready_us: finished.ready_us,
                            finish_us: now,
                        });
                    }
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
