// RFC-0150 §6.8 S7 and RFC-0151 D18; GitHub #6456 items 1 and 2, #6689.

//! The RMW backend's own tasks.
//!
//! A backend such as zenoh-pico runs its read path, lease and keep-alive on
//! a task of its own (`zpico_exec`), above every executor level. The backend
//! states each such task's work in `[[rmw.facts.tasks]]`: a set of parts,
//! each with its release and its cost. This module turns those facts into
//!
//! - the interference the task causes every callback ([`super::Core::backend`]),
//!   once every part states a cost and a bounded release; and
//! - the task's own verdict ([`backend_verdicts`]): the worst response of
//!   one job of its message work, which a hop's server-task stage reads.

use serde::Serialize;

use super::{
    Arrival, BackendTask, Core, Gap, HORIZON_US, Outcome, Queue, RmwLock, Service, Suspension,
    Task, Verdict, gap,
};
use crate::{
    callback_record::{CallbackKind, CallbackRecord, ReleaseKind},
    evidence::Evidence,
};

/// When one part of a backend task's work is released.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkRelease {
    /// On a timer of this period (a keep-alive, a lease check).
    Periodic { period_us: u64 },
    /// Once per message the image receives: its arrivals are the arrivals of
    /// the image's message-driven callbacks (a subscription's sample, a
    /// service's request, a client's response).
    PerMessage,
    /// By something no fact bounds (discovery traffic, a peer's own lease):
    /// the task's work has no bound while it is part of it.
    Unstated { why: String },
}

/// One part of a backend task's work.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BackendWork {
    pub name: String,
    pub release: WorkRelease,
    /// Its worst-case cost per job; `None` when nobody states it.
    pub c_us: Option<u64>,
    /// Whether it waits mid-run (a socket write); `None` when unstated.
    pub suspension: Option<Suspension>,
}

/// A task of the RMW backend as the backend states it (`[[rmw.facts.tasks]]`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BackendTaskFact {
    pub name: String,
    /// How its costs were obtained.
    pub evidence: Evidence,
    pub work: Vec<BackendWork>,
}

const TASK_KEYS: [&str; 3] = ["name", "evidence", "work"];
const WORK_KEYS: [&str; 5] = ["name", "release", "period_us", "c_us", "suspension"];

impl BackendTaskFact {
    /// The rows of `[[rmw.facts.tasks]]` in a backend's `nros-rmw.toml`, or of
    /// `rmw_tasks` in an image-facts file: one spelling, read here only.
    ///
    /// ```toml
    /// name = "zpico_exec"
    /// evidence = "declared"          # how the costs were obtained
    /// work = [
    ///     { name = "message", release = "per-message", c_us = 40, suspension = "none" },
    ///     { name = "keep-alive", release = "periodic", period_us = 3333000 },
    ///     { name = "discovery", release = "unstated" },
    /// ]
    /// ```
    ///
    /// An absent `c_us` or `suspension` is unstated. An unknown key is
    /// refused: a fact a reader drops would leave work out of the bound
    /// unseen.
    pub fn parse_rows(v: &toml::Value, at: &str) -> Result<Vec<BackendTaskFact>, String> {
        let rows = v
            .as_array()
            .ok_or_else(|| format!("`{at}` is not an array of task rows"))?;
        rows.iter()
            .enumerate()
            .map(|(i, row)| Self::parse_row(row, &format!("{at}[{i}]")))
            .collect()
    }

    fn parse_row(v: &toml::Value, at: &str) -> Result<BackendTaskFact, String> {
        let t = v
            .as_table()
            .ok_or_else(|| format!("`{at}` is not a table"))?;
        if let Some(k) = t.keys().find(|k| !TASK_KEYS.contains(&k.as_str())) {
            return Err(format!("`{at}.{k}` is not a backend task fact"));
        }
        let name = t
            .get("name")
            .and_then(toml::Value::as_str)
            .ok_or_else(|| format!("`{at}.name` is not a string"))?
            .to_string();
        let e = t
            .get("evidence")
            .and_then(toml::Value::as_str)
            .ok_or_else(|| format!("`{at}.evidence` is not a string"))?;
        let evidence = Evidence::ALL
            .into_iter()
            .find(|l| l.name() == e)
            .ok_or_else(|| format!("`{at}.evidence` is `{e}`, not an evidence level"))?;
        let work = t
            .get("work")
            .and_then(toml::Value::as_array)
            .ok_or_else(|| format!("`{at}.work` is not an array"))?
            .iter()
            .enumerate()
            .map(|(j, w)| parse_work(w, &format!("{at}.work[{j}]")))
            .collect::<Result<Vec<_>, String>>()?;
        if work.is_empty() {
            return Err(format!("`{at}.work` is empty: a task states its work"));
        }
        Ok(BackendTaskFact {
            name,
            evidence,
            work,
        })
    }

    /// The rows as one TOML value, in the spelling [`Self::parse_rows`] reads.
    pub fn render_rows(rows: &[BackendTaskFact]) -> toml::Value {
        let int = |n: u64| toml::Value::from(i64::try_from(n).unwrap_or(i64::MAX));
        let row = |f: &BackendTaskFact| {
            let mut t = toml::Table::new();
            t.insert("name".into(), f.name.clone().into());
            t.insert("evidence".into(), f.evidence.name().into());
            let work = f
                .work
                .iter()
                .map(|w| {
                    let mut wt = toml::Table::new();
                    wt.insert("name".into(), w.name.clone().into());
                    match &w.release {
                        WorkRelease::Periodic { period_us } => {
                            wt.insert("release".into(), "periodic".into());
                            wt.insert("period_us".into(), int(*period_us));
                        }
                        WorkRelease::PerMessage => {
                            wt.insert("release".into(), "per-message".into());
                        }
                        // The reason is the backend's comment, not a fact.
                        WorkRelease::Unstated { .. } => {
                            wt.insert("release".into(), "unstated".into());
                        }
                    }
                    if let Some(c) = w.c_us {
                        wt.insert("c_us".into(), int(c));
                    }
                    if let Some(s) = w.suspension {
                        wt.insert("suspension".into(), s.to_toml());
                    }
                    toml::Value::Table(wt)
                })
                .collect::<Vec<_>>();
            t.insert("work".into(), work.into());
            toml::Value::Table(t)
        };
        toml::Value::Array(rows.iter().map(row).collect())
    }
}

fn parse_work(v: &toml::Value, at: &str) -> Result<BackendWork, String> {
    let t = v
        .as_table()
        .ok_or_else(|| format!("`{at}` is not a table"))?;
    if let Some(k) = t.keys().find(|k| !WORK_KEYS.contains(&k.as_str())) {
        return Err(format!("`{at}.{k}` is not a backend work fact"));
    }
    let uint = |k: &str| -> Result<Option<u64>, String> {
        t.get(k)
            .map(|v| {
                v.as_integer()
                    .and_then(|n| u64::try_from(n).ok())
                    .ok_or_else(|| format!("`{at}.{k}` is not a non-negative integer"))
            })
            .transpose()
    };
    let name = t
        .get("name")
        .and_then(toml::Value::as_str)
        .ok_or_else(|| format!("`{at}.name` is not a string"))?
        .to_string();
    let period = uint("period_us")?;
    let release = match t.get("release").and_then(toml::Value::as_str) {
        Some("periodic") => match period {
            Some(0) => return Err(format!("`{at}.period_us` is zero")),
            Some(period_us) => WorkRelease::Periodic { period_us },
            None => return Err(format!("`{at}` is periodic and states no `period_us`")),
        },
        Some(r @ ("per-message" | "unstated")) => {
            if period.is_some() {
                return Err(format!("`{at}.period_us` is set on `{r}` work"));
            }
            if r == "per-message" {
                WorkRelease::PerMessage
            } else {
                WorkRelease::Unstated {
                    why: format!("its `{name}` work states no release"),
                }
            }
        }
        other => {
            return Err(format!(
                "`{at}.release` is {other:?}, expected `periodic`, `per-message` or `unstated`"
            ));
        }
    };
    let suspension = t
        .get("suspension")
        .map(|v| Suspension::from_toml(v, &format!("{at}.suspension")))
        .transpose()?;
    Ok(BackendWork {
        name,
        release,
        c_us: uint("c_us")?,
        suspension,
    })
}

/// Whether a callback runs once per message the backend receives.
fn message_driven(r: &CallbackRecord) -> bool {
    matches!(
        r.kind,
        CallbackKind::Subscription
            | CallbackKind::ServiceServer
            | CallbackKind::ServiceClient
            | CallbackKind::ActionServer
            | CallbackKind::ActionClient
    )
}

/// The arrivals of the image's messages, one stream per message-driven
/// callback (`records` is the whole image's: a backend task serves every
/// core). `Err` names the first callback whose arrivals are not bounded.
fn message_streams(records: &[CallbackRecord]) -> Result<Vec<(String, Arrival)>, String> {
    records
        .iter()
        .filter(|r| message_driven(r))
        .map(
            |r| match (r.release, r.period_us, super::stated_jitter_us(r)) {
                // GitHub #6786: the jitter is read through the one helper.
                (ReleaseKind::Periodic | ReleaseKind::Sporadic, Some(t), Some(jitter_us))
                    if t > 0 =>
                {
                    Ok((
                        r.callback.clone(),
                        Arrival {
                            period_us: t,
                            jitter_us,
                        },
                    ))
                }
                (_, Some(_), None) => Err(format!(
                    "{} states no release jitter (`timer_jitter_ms`)",
                    super::shown_callback(&r.callback)
                )),
                // A record already marked unanalysable says why itself (its
                // arrivals have no bound upstream, say).
                _ => Err(match (&r.release, &r.reason) {
                    (ReleaseKind::Unanalysable, Some(why)) => {
                        format!("{}: {why}", super::shown_callback(&r.callback))
                    }
                    _ => format!(
                        "{} states no least spacing of its messages",
                        super::shown_callback(&r.callback)
                    ),
                }),
            },
        )
        .collect()
}

/// One job stream of a backend task: a part of its work and the release it
/// takes (a periodic part once, a per-message part once per stream).
struct Stream<'f> {
    task: &'f BackendTaskFact,
    work: &'f BackendWork,
    /// The callback whose messages release it, for per-message work.
    of: Option<String>,
    arrival: Result<Arrival, String>,
}

fn streams<'f>(facts: &'f [BackendTaskFact], records: &[CallbackRecord]) -> Vec<Stream<'f>> {
    let messages = message_streams(records);
    let mut out = Vec::new();
    for task in facts {
        for work in &task.work {
            match &work.release {
                WorkRelease::Periodic { period_us } => out.push(Stream {
                    task,
                    work,
                    of: None,
                    arrival: Ok(Arrival {
                        period_us: *period_us,
                        jitter_us: 0,
                    }),
                }),
                WorkRelease::Unstated { why } => out.push(Stream {
                    task,
                    work,
                    of: None,
                    arrival: Err(why.clone()),
                }),
                WorkRelease::PerMessage => match &messages {
                    Ok(ms) => out.extend(ms.iter().map(|(cb, a)| Stream {
                        task,
                        work,
                        of: Some(cb.clone()),
                        arrival: Ok(*a),
                    })),
                    Err(why) => out.push(Stream {
                        task,
                        work,
                        of: None,
                        arrival: Err(format!("its `{}` work: {why}", work.name)),
                    }),
                },
            }
        }
    }
    out
}

/// The interference the stated backend tasks cause every callback: one row
/// per job stream, above every level. `Err` names the first part the bound
/// cannot charge (an unstated cost, an unbounded release, a suspension that
/// is unstated or unbounded), which leaves the backend's work a gap rather
/// than charged as zero.
///
/// A part that suspends mid-job interferes like one whose release jitter
/// grows by its suspension (it can resume late and run back to back with
/// its next job), so a bounded suspension is added to the row's jitter.
pub fn backend_rows(
    facts: &[BackendTaskFact],
    records: &[CallbackRecord],
) -> Result<Vec<BackendTask>, String> {
    streams(facts, records)
        .into_iter()
        .map(|s| {
            let arrival = s
                .arrival
                .map_err(|why| format!("backend task `{}`: {why}", s.task.name))?;
            let c_us = s.work.c_us.ok_or_else(|| {
                format!(
                    "backend task `{}` states no cost for its `{}` work",
                    s.task.name, s.work.name
                )
            })?;
            let suspended = match s.work.suspension {
                Some(Suspension::None) => 0,
                Some(Suspension::Bounded { s_us }) => s_us,
                Some(Suspension::Unbounded) => {
                    return Err(format!(
                        "backend task `{}`: its `{}` work waits without a bound (a socket \
                         write), so its interference has none",
                        s.task.name, s.work.name
                    ));
                }
                None => {
                    return Err(format!(
                        "backend task `{}` does not state whether its `{}` work waits mid-run",
                        s.task.name, s.work.name
                    ));
                }
            };
            Ok(BackendTask {
                name: s.task.name.clone(),
                // Above every executor level: it preempts them all.
                level: 0,
                c_us,
                evidence: s.task.evidence,
                arrival: Arrival {
                    period_us: arrival.period_us,
                    jitter_us: arrival.jitter_us + suspended,
                },
            })
        })
        .collect()
}

/// Fill `core`'s backend from the stated tasks: the rows when every part can
/// be charged, otherwise `None` with the reason, which every verdict then
/// reports as its `rmw-backend` gap.
pub fn apply_backend(
    core: &mut Core,
    facts: Option<&[BackendTaskFact]>,
    records: &[CallbackRecord],
) {
    match facts.map(|f| backend_rows(f, records)) {
        None => {
            core.backend = None;
            core.backend_unstated = None;
        }
        Some(Ok(rows)) => {
            core.backend = Some(rows);
            core.backend_unstated = None;
        }
        Some(Err(why)) => {
            core.backend = None;
            core.backend_unstated = Some(why);
        }
    }
}

/// The name of one job stream of `task`, as a task of its own analysis.
fn stream_name(task: &str, work: &str, of: Option<&str>) -> String {
    match of {
        Some(cb) => format!("{task}: {work} of {}", super::shown_callback(cb)),
        None => format!("{task}: {work}"),
    }
}

/// One verdict per stated backend task, named for the task (`zpico_exec`):
/// the worst response, from its release, of one job of its message work
/// (of all its work when it has none), on the core `core` describes.
///
/// The task runs above every executor level, and its own jobs run one at a
/// time in release order, so each stream is analysed as a member of one
/// level above the callbacks, all of equal rank. The core's callbacks move
/// one level down: they never preempt it, and reach it only through the RMW
/// locks they share with it (inheritance, so once per lock), which the
/// stated lock facts charge. Other backend tasks interfere as they do with a
/// callback. Its response has no deadline of its own, so it is judged
/// against the analysis horizon: a `Meets` carries R.
///
/// The verdict is the task's against THIS core's callbacks as lock holders.
/// On an image of several cores every core's analysis carries one; while
/// nothing states which core the task runs on, a reader takes the worst of
/// them.
pub fn backend_verdicts(
    core: &Core,
    facts: &[BackendTaskFact],
    records: &[CallbackRecord],
    locks: Option<&[super::RmwLockFact]>,
) -> Vec<Verdict> {
    let all = streams(facts, records);
    facts
        .iter()
        .map(|task| {
            let mine: Vec<&Stream> = all.iter().filter(|s| s.task.name == task.name).collect();
            if let Some(s) = mine.iter().find(|s| s.arrival.is_err()) {
                let why = s.arrival.clone().unwrap_err();
                return unbounded(task, why, "rmw-backend");
            }
            let mut c = core.clone();
            for t in &mut c.tasks {
                // Below it: they reach it only through the locks. Their own
                // suspensions and tick rounding are theirs, not its.
                t.level += 1;
                t.suspension = Some(Suspension::None);
                t.tick_released = false;
                t.unbounded = None;
            }
            c.level_order.insert(0, super::LevelOrder::FixedPriority);
            for s in &mine {
                c.tasks.push(Task {
                    refused: None,
                    name: stream_name(&task.name, &s.work.name, s.of.as_deref()),
                    level: 0,
                    rank: 0,
                    c_us: s.work.c_us,
                    suspension: s.work.suspension,
                    queue: Queue::NotAQueue,
                    evidence: task.evidence,
                    arrival: s.arrival.clone().ok(),
                    d_us: Some(HORIZON_US),
                    miss: None,
                    service: Service::Direct,
                    unbounded: None,
                    np_with: Vec::new(),
                    extra_pass: false,
                    tick_released: matches!(s.work.release, WorkRelease::Periodic { .. }),
                    c_unstated: None,
                });
            }
            // The other tasks' streams interfere; its own are members.
            let others: Vec<BackendTaskFact> = facts
                .iter()
                .filter(|f| f.name != task.name)
                .cloned()
                .collect();
            apply_backend(&mut c, Some(&others), records);
            c.pass_facts = Some(std::collections::BTreeMap::new());
            // GitHub #6820 -- a backend task never takes the executor's lock,
            // so no pass tail blocks it.
            c.tail_pieces.clear();
            c.slot_rmw_unstated = false;
            c.rmw_locks = locks.map(|l| own_locks(&c, l, &task.name));
            let judged: Vec<&Stream> = if mine.iter().any(|s| s.of.is_some()) {
                mine.iter().copied().filter(|s| s.of.is_some()).collect()
            } else {
                mine.clone()
            };
            let names: Vec<String> = judged
                .iter()
                .map(|s| stream_name(&task.name, &s.work.name, s.of.as_deref()))
                .collect();
            let verdicts: Vec<Verdict> = super::analyse(&c)
                .into_iter()
                .filter(|v| names.contains(&v.callback))
                .collect();
            worst(task, verdicts)
        })
        .collect()
}

/// The stated locks against the task's own analysis. A class holder is
/// every callback (each one level below the task), a task holder named for
/// `task` is each of its own streams, and another task is kept by name
/// while the core states the backend (as [`super::expand_rmw_locks`] keeps
/// it). Built from the facts, never by renaming `expand_rmw_locks`' output:
/// that drops a task holder while the backend is unstated, and the task's
/// own use is what makes a lock block it at all.
fn own_locks(core: &Core, facts: &[super::RmwLockFact], task: &str) -> Vec<RmwLock> {
    let prefix = format!("{task}: ");
    let is_stream = |t: &&Task| t.name.starts_with(&prefix);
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
                .flat_map(|u| -> Vec<super::LockUse> {
                    // A class (every callback, or each of this task's own
                    // streams) states one section for every member, so each
                    // member's is no longer than its own C.
                    let members = |keep: &dyn Fn(&&Task) -> bool| {
                        core.tasks
                            .iter()
                            .filter(keep)
                            .map(|t| super::LockUse {
                                holder: t.name.clone(),
                                cs_us: super::section_within_c(u.cs_us, t),
                            })
                            .collect()
                    };
                    match &u.holder {
                        super::Holder::Callbacks { .. } => members(&|t| !is_stream(t)),
                        super::Holder::Task { name } if name == task => members(&is_stream),
                        super::Holder::Task { name } => match &core.backend {
                            None => Vec::new(),
                            Some(_) => vec![super::LockUse {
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

/// A stream's release is a missing fact: an unstated release, or arrivals
/// with no bound upstream.
fn unbounded(task: &BackendTaskFact, why: String, dim: &'static str) -> Verdict {
    let g = gap(dim, &format!("backend task `{}`: {why}", task.name));
    Verdict {
        callback: task.name.clone(),
        rule: "S7.R5",
        outcome: Outcome::Unbounded {
            missing: vec![g.clone()],
        },
        evidence: task.evidence,
        gaps: vec![g],
        findings: Vec::new(),
        runs: Vec::new(),
    }
}

/// The task's verdict from its streams': the first without a bound, else
/// the largest R. Gaps and runs are the union.
fn worst(task: &BackendTaskFact, verdicts: Vec<Verdict>) -> Verdict {
    let mut gaps: Vec<Gap> = verdicts.iter().flat_map(|v| v.gaps.clone()).collect();
    gaps.sort();
    gaps.dedup();
    let mut runs: Vec<String> = verdicts.iter().flat_map(|v| v.runs.clone()).collect();
    runs.sort();
    runs.dedup();
    let evidence = verdicts
        .iter()
        .map(|v| v.evidence)
        .min()
        .unwrap_or(task.evidence);
    let r_of = |v: &Verdict| match v.outcome {
        Outcome::Meets { r_us } | Outcome::MeetsWeaklyHard { r_us, .. } => Some(r_us),
        _ => None,
    };
    let pick = verdicts
        .iter()
        .find(|v| r_of(v).is_none())
        .or_else(|| verdicts.iter().max_by_key(|v| r_of(v)));
    let (rule, outcome) = match pick {
        None => (
            "S7.R5",
            Outcome::Unbounded {
                missing: vec![gap(
                    "rmw-backend",
                    &format!(
                        "backend task `{}` states no work this core analyses",
                        task.name
                    ),
                )],
            },
        ),
        Some(v) => (
            v.rule,
            match &v.outcome {
                // Judged against the horizon, so a miss is a response that
                // never settles: no bound, as `never_lets_up` reports one.
                Outcome::Misses { why, .. } => Outcome::Misses {
                    r_us: None,
                    why: format!("`{}`: no bound within the horizon: {why}", v.callback),
                },
                o => o.clone(),
            },
        ),
    };
    Verdict {
        callback: task.name.clone(),
        rule,
        outcome,
        evidence,
        gaps,
        findings: Vec::new(),
        runs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        callback_record::{ReleaseSource, Rule},
        rta::{CallbackClass, Holder, HolderUse, LockProtocol, Overheads, RmwLockFact, analyse},
    };

    fn rec(callback: &str, kind: CallbackKind, period_us: Option<u64>) -> CallbackRecord {
        CallbackRecord {
            exec_refused: None,
            suspension: None,
            callback: callback.into(),
            node: "/n".into(),
            kind,
            rule: Rule::S1R1,
            release_rule: None,
            release: if kind == CallbackKind::Timer {
                ReleaseKind::Periodic
            } else {
                ReleaseKind::Sporadic
            },
            source: ReleaseSource::TimerRate,
            reason: None,
            period_us,
            jitter_us: Some(0),
            deadline_us: period_us,
            deadline_stated: true,
            exec_us: Some(100),
            exec_evidence: None,
            budget_us: None,
            budget_period_us: None,
            inherited_from: vec![],
            queue_depth: None,
            queue_shared_by: None,
            miss: None,
        }
    }

    fn cb_task(name: &str, period_us: u64, c_us: u64) -> Task {
        Task {
            refused: None,
            name: name.into(),
            level: 0,
            rank: 0,
            c_us: Some(c_us),
            suspension: Some(Suspension::None),
            queue: Queue::NotAQueue,
            evidence: Evidence::Measured,
            arrival: Some(Arrival {
                period_us,
                jitter_us: 0,
            }),
            d_us: Some(period_us),
            miss: None,
            service: Service::Direct,
            unbounded: None,
            np_with: Vec::new(),
            extra_pass: false,
            tick_released: false,
            c_unstated: None,
        }
    }

    fn core(tasks: Vec<Task>) -> Core {
        Core {
            tasks,
            level_order: vec![],
            backend: Some(vec![]),
            backend_unstated: None,
            overheads: Overheads::zero(),
            spans_cores: false,
            pass_facts: Some(std::collections::BTreeMap::new()),
            slot_rmw_unstated: false,
            rmw_locks: Some(vec![]),
            interrupts: Some(vec![]),
            pass_tail: None,
            tail_pieces: Vec::new(),
            boot_level: None,
            drain_link: None,
            pass_wake: None,
            reaction_hook: Default::default(),
            completions: Default::default(),
        }
    }

    fn work(name: &str, release: WorkRelease, c_us: Option<u64>) -> BackendWork {
        BackendWork {
            name: name.into(),
            release,
            c_us,
            suspension: Some(Suspension::None),
        }
    }

    /// `zpico_exec`: 10 µs a message, a 5 µs keep-alive every 10 ms.
    fn exec() -> BackendTaskFact {
        BackendTaskFact {
            name: "zpico_exec".into(),
            evidence: Evidence::Measured,
            work: vec![
                work("message", WorkRelease::PerMessage, Some(10)),
                work(
                    "keep-alive",
                    WorkRelease::Periodic { period_us: 10_000 },
                    Some(5),
                ),
            ],
        }
    }

    fn r_of(v: &Verdict) -> u64 {
        match v.outcome {
            Outcome::Meets { r_us } => r_us,
            ref o => panic!("expected a bound, got {o:?} ({:?})", v.gaps),
        }
    }

    #[test]
    fn a_task_row_refuses_what_it_does_not_read() {
        let parse = |s: &str| {
            let v: toml::Table = toml::from_str(&format!("t = [{s}]")).unwrap();
            BackendTaskFact::parse_rows(&v["t"], "t")
        };
        let ok = parse(
            r#"{ name = "x", evidence = "declared", work = [{ name = "m", release = "per-message" }] }"#,
        )
        .unwrap();
        assert_eq!(ok[0].work[0].c_us, None, "an absent cost is unstated");
        for (row, says) in [
            (
                r#"{ name = "x", evidence = "declared", work = [], extra = 1 }"#,
                "`t[0].extra` is not a backend task fact",
            ),
            (
                r#"{ name = "x", evidence = "declared", work = [] }"#,
                "is empty",
            ),
            (
                r#"{ name = "x", evidence = "declared", work = [{ name = "k", release = "periodic" }] }"#,
                "states no `period_us`",
            ),
            (
                r#"{ name = "x", evidence = "declared", work = [{ name = "k", release = "periodic", period_us = 0 }] }"#,
                "is zero",
            ),
            (
                r#"{ name = "x", evidence = "declared", work = [{ name = "m", release = "per-message", period_us = 5 }] }"#,
                "is set on `per-message` work",
            ),
            (
                r#"{ name = "x", evidence = "declared", work = [{ name = "m", release = "sometimes" }] }"#,
                "`t[0].work[0].release`",
            ),
            (
                r#"{ name = "x", evidence = "declared", work = [{ name = "m", release = "per-message", cost = 3 }] }"#,
                "`t[0].work[0].cost` is not a backend work fact",
            ),
        ] {
            let err = parse(row).unwrap_err();
            assert!(err.contains(says), "{row}: {err}");
        }
    }

    #[test]
    fn every_stream_is_charged_or_the_backend_stays_a_named_gap() {
        let recs = [
            rec("/n/sub_a", CallbackKind::Subscription, Some(1_000)),
            rec("/n/srv", CallbackKind::ServiceServer, Some(2_000)),
            rec("/n/tick", CallbackKind::Timer, Some(500)),
        ];
        // A row per message stream and per periodic part; a timer is no
        // message.
        let rows = backend_rows(&[exec()], &recs).unwrap();
        let periods: Vec<u64> = rows.iter().map(|r| r.arrival.period_us).collect();
        assert_eq!(periods, [1_000, 2_000, 10_000]);
        assert!(rows.iter().all(|r| r.name == "zpico_exec" && r.level == 0));

        let mut no_cost = exec();
        no_cost.work[1].c_us = None;
        let err = backend_rows(&[no_cost], &recs).unwrap_err();
        assert!(err.contains("no cost for its `keep-alive` work"), "{err}");

        let mut c = core(vec![cb_task("/n/tick", 500, 100)]);
        let mut unbounded = recs.to_vec();
        unbounded[0].period_us = None;
        apply_backend(&mut c, Some(&[exec()]), &unbounded);
        assert_eq!(c.backend, None);
        let v = &analyse(&c)[0];
        let g = v.gaps.iter().find(|g| g.dim == "rmw-backend").unwrap();
        assert!(
            g.reason.contains("`/n/sub_a` states no least spacing"),
            "{}",
            g.reason
        );
    }

    #[test]
    fn a_part_that_waits_mid_run_is_charged_with_its_wait_or_not_at_all() {
        let recs = [rec("/n/sub_a", CallbackKind::Subscription, Some(1_000))];
        let mut t = exec();
        t.work[1].suspension = Some(Suspension::Unbounded);
        let mut c = core(vec![cb_task("/n/tick", 10_000, 100)]);
        apply_backend(&mut c, Some(&[t.clone()]), &recs);
        assert_eq!(c.backend, None);
        let why = c.backend_unstated.as_deref().unwrap();
        assert!(
            why.contains("`keep-alive` work waits without a bound"),
            "{why}"
        );

        t.work[1].suspension = None;
        let err = backend_rows(&[t.clone()], &recs).unwrap_err();
        assert!(err.contains("whether its `keep-alive` work waits"), "{err}");

        // A bounded wait is release jitter: the keep-alive can land twice in
        // one window it would otherwise hit once.
        t.work[1].suspension = Some(Suspension::Bounded { s_us: 9_950 });
        let rows = backend_rows(&[t.clone()], &recs).unwrap();
        assert_eq!(rows[1].arrival.jitter_us, 9_950);
        apply_backend(&mut c, Some(&[t]), &recs);
        // 100 + 10 + two keep-alives (5 each).
        assert_eq!(r_of(&analyse(&c)[0]), 120);
    }

    #[test]
    fn an_unanalysable_message_callback_gives_its_own_reason() {
        let mut r = rec("/n/sub_a", CallbackKind::Subscription, None);
        r.release = ReleaseKind::Unanalysable;
        r.reason = Some("its arrivals have no bound: upstream".into());
        let err = backend_rows(&[exec()], &[r]).unwrap_err();
        assert!(
            err.contains("`/n/sub_a`: its arrivals have no bound: upstream"),
            "{err}"
        );
    }

    #[test]
    fn a_stated_backend_preempts_every_callback() {
        let recs = [rec("/n/sub_a", CallbackKind::Subscription, Some(1_000))];
        let mut c = core(vec![cb_task("/n/tick", 10_000, 100)]);
        apply_backend(&mut c, Some(&[exec()]), &recs);
        // 100 + one keep-alive (5) + one message (10): the window is under
        // the message spacing.
        assert_eq!(r_of(&analyse(&c)[0]), 115);
    }

    #[test]
    fn the_task_serves_its_own_work_in_release_order() {
        let recs = [
            rec("/n/sub_a", CallbackKind::Subscription, Some(1_000)),
            rec("/n/sub_b", CallbackKind::Subscription, Some(1_000)),
        ];
        let c = core(vec![cb_task("/n/tick", 10_000, 100)]);
        let v = backend_verdicts(&c, &[exec()], &recs, Some(&[]));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].callback, "zpico_exec");
        // Its own message, the other stream's, and a keep-alive: the
        // callback below never runs ahead of it.
        assert_eq!(r_of(&v[0]), 25, "{:#?}", v[0]);
    }

    #[test]
    fn a_callback_split_per_publisher_releases_the_task_once_per_stream() {
        // The fixed point splits a subscription into one record per
        // publisher of its topic; each is a stream of messages for the task.
        let split = format!("/n/sub_a{}1", super::super::STREAM);
        let recs = [
            rec("/n/sub_a", CallbackKind::Subscription, Some(1_000)),
            rec(&split, CallbackKind::Subscription, Some(1_000)),
        ];
        let c = core(vec![cb_task("/n/tick", 10_000, 100)]);
        let v = backend_verdicts(&c, &[exec()], &recs, Some(&[]));
        assert_eq!(r_of(&v[0]), 25, "{:#?}", v[0]);
        // A reason names the stream as a reader would, never by the
        // separator the split records carry.
        let mut r = rec(&split, CallbackKind::Subscription, None);
        r.release = ReleaseKind::Unanalysable;
        r.reason = Some("its arrivals have no bound: upstream".into());
        let err = backend_rows(&[exec()], &[r]).unwrap_err();
        assert!(err.contains("`/n/sub_a` (stream 1): its arrivals"), "{err}");
        assert!(!err.contains('\u{0}'), "{err:?}");
    }

    fn lock(name: &str, io: bool, users: &[(Holder, u64)]) -> RmwLockFact {
        RmwLockFact {
            name: name.into(),
            protocol: Some(LockProtocol::Inheritance),
            io,
            nests: Some(false),
            evidence: Evidence::Measured,
            users: users
                .iter()
                .map(|(holder, cs_us)| HolderUse {
                    holder: holder.clone(),
                    cs_us: *cs_us,
                })
                .collect(),
        }
    }

    fn callbacks() -> Holder {
        Holder::Callbacks {
            class: CallbackClass::Callbacks,
        }
    }

    fn exec_holder() -> Holder {
        Holder::Task {
            name: "zpico_exec".into(),
        }
    }

    #[test]
    fn a_callback_holding_a_lock_it_shares_blocks_the_task_once() {
        let recs = [rec("/n/sub_a", CallbackKind::Subscription, Some(1_000))];
        let c = core(vec![cb_task("/n/tick", 10_000, 100)]);
        let shared = [lock(
            "session",
            false,
            &[(callbacks(), 7), (exec_holder(), 3)],
        )];
        let v = backend_verdicts(&c, &[exec()], &recs, Some(&shared));
        assert_eq!(r_of(&v[0]), 15 + 7, "{:#?}", v[0]);
        // A lock the task never takes cannot block it.
        let theirs = [lock("theirs", false, &[(callbacks(), 7)])];
        let v = backend_verdicts(&c, &[exec()], &recs, Some(&theirs));
        assert_eq!(r_of(&v[0]), 15, "{:#?}", v[0]);
    }

    #[test]
    fn a_socket_write_under_a_lock_it_takes_bounds_nothing() {
        let recs = [rec("/n/sub_a", CallbackKind::Subscription, Some(1_000))];
        let c = core(vec![cb_task("/n/tick", 10_000, 100)]);
        let tx = [lock("tx", true, &[(callbacks(), 0), (exec_holder(), 0)])];
        let v = backend_verdicts(&c, &[exec()], &recs, Some(&tx));
        assert!(
            matches!(v[0].outcome, Outcome::Refused { .. }),
            "{:#?}",
            v[0]
        );
        assert!(
            v[0].gaps.iter().any(|g| g.dim == "rmw-lock-io"),
            "{:#?}",
            v[0]
        );
    }

    #[test]
    fn work_no_fact_bounds_leaves_the_task_without_a_verdict() {
        let recs = [rec("/n/sub_a", CallbackKind::Subscription, Some(1_000))];
        let c = core(vec![]);
        let mut t = exec();
        t.work.push(work(
            "discovery",
            WorkRelease::Unstated {
                why: "its `discovery` work states no release".into(),
            },
            Some(4),
        ));
        let v = backend_verdicts(&c, &[t], &recs, Some(&[]));
        let Outcome::Unbounded { missing } = &v[0].outcome else {
            panic!("{:#?}", v[0]);
        };
        assert!(
            missing
                .iter()
                .any(|g| g.reason.contains("`discovery` work states no release")),
            "{missing:?}"
        );
        assert!(v[0].gaps.iter().any(|g| g.dim == "rmw-backend"));

        // Nor does a cost nobody stated.
        let mut t = exec();
        t.work[0].c_us = None;
        let v = backend_verdicts(&c, &[t], &recs, Some(&[]));
        let Outcome::Unbounded { missing } = &v[0].outcome else {
            panic!("{:#?}", v[0]);
        };
        assert!(
            missing.iter().any(|g| g.dim == "execution-time"),
            "{missing:?}"
        );
    }

    #[test]
    fn another_backend_task_interferes_with_it() {
        let recs = [rec("/n/sub_a", CallbackKind::Subscription, Some(1_000))];
        let flush = BackendTaskFact {
            name: "zpico_flush".into(),
            evidence: Evidence::Measured,
            work: vec![work(
                "flush",
                WorkRelease::Periodic { period_us: 50_000 },
                Some(20),
            )],
        };
        let c = core(vec![]);
        let v = backend_verdicts(&c, &[exec(), flush], &recs, Some(&[]));
        assert_eq!(v[0].callback, "zpico_exec");
        assert_eq!(r_of(&v[0]), 15 + 20, "{:#?}", v[0]);
        assert_eq!(v[1].callback, "zpico_flush");
        assert_eq!(r_of(&v[1]), 20 + 15, "{:#?}", v[1]);
    }
}
