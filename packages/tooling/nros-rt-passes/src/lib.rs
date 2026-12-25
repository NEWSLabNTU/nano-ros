//! The real-time compiler's lowerings and passes.
//!
//! A lowering builds a level of the intermediate representation
//! ([`nros_rt_ir`]) from the level above it. A pass is an analysis: a function
//! from the built levels, and the results of named earlier passes, to a result
//! and a list of findings. A pass reads; it never changes a level, so every
//! analysis is independent of the others' side effects and a new one is added
//! in one place, [`registry`].
//!
//! [`run`] orders the passes by level and by what each needs, runs every pass
//! whose level was built, and stores each result for the passes after it.
//! A fixed point between two computations is one pass that iterates to its own
//! stated bound, so the order never needs a cycle.

// RFC-0151 D3 and Q2 (a hand-written pass manager); #6328 PR A. The lowerings
// are today's one derivation function, viewed as levels: cutting it into one
// function per level follows in its own PR, with the same level types.

use std::{any::Any, collections::BTreeMap};

use nros_orchestration_ir::{
    CallbackGroupDecl,
    callback_record::ReleaseKind,
    derive::{
        DerivedSchedule, ImageFacts, derive_sched_tasks_in_plan_with_facts, supervised_nodes,
    },
    priority_plan::PriorityPlan,
    ros_launch_manifest_model::SystemModel,
};
pub use nros_rt_ir::{Diag, Dir, Finding, Ir, Level, Rir, Tir, chain, merge};

pub mod chains;
pub mod fixed_point;
pub mod merges;

/// One analysis.
pub struct Pass {
    /// Its name, which other passes use to read its result.
    pub name: &'static str,
    /// The level whose facts it needs. It runs only when that level was
    /// built.
    pub level: Level,
    /// The passes whose results it reads. Each must be at this pass's level
    /// or above it.
    pub needs: &'static [&'static str],
    /// The analysis. It reads the levels and the earlier results, pushes its
    /// findings, and returns its result.
    pub run: fn(&Ir, &Results, &mut Vec<Finding>) -> Box<dyn Any>,
}

/// The results of the passes that ran, by name.
#[derive(Default)]
pub struct Results {
    by_name: BTreeMap<&'static str, Box<dyn Any>>,
}

impl Results {
    /// The result of the pass `name`, when it ran and its result is a `T`.
    pub fn get<T: 'static>(&self, name: &str) -> Option<&T> {
        self.by_name.get(name).and_then(|r| r.downcast_ref::<T>())
    }

    /// The names of the passes that ran, in name order.
    pub fn names(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.by_name.keys().copied()
    }
}

impl std::fmt::Debug for Results {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_set().entries(self.names()).finish()
    }
}

/// Why a set of passes cannot be ordered. Each is a mistake in the compiler,
/// not in the user's system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OrderError {
    /// Two passes share a name.
    Duplicate(&'static str),
    /// A pass needs a pass that does not exist.
    UnknownNeed {
        pass: &'static str,
        need: &'static str,
    },
    /// A pass needs a pass at a lower level, whose facts are built after its
    /// own.
    NeedsLowerLevel {
        pass: &'static str,
        need: &'static str,
    },
    /// The passes named need each other in a cycle.
    Cycle(Vec<&'static str>),
}

impl std::fmt::Display for OrderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Duplicate(n) => write!(f, "two passes are named `{n}`"),
            Self::UnknownNeed { pass, need } => {
                write!(f, "pass `{pass}` needs `{need}`, which no pass is named")
            }
            Self::NeedsLowerLevel { pass, need } => write!(
                f,
                "pass `{pass}` needs `{need}`, which runs on a lower level, after it"
            ),
            Self::Cycle(names) => {
                write!(f, "passes need each other in a cycle: {}", names.join(", "))
            }
        }
    }
}

/// The order to run `passes` in: by level, then each pass after the passes
/// it needs, otherwise in the order given. The order is the same every time.
pub fn order(passes: &[Pass]) -> Result<Vec<usize>, OrderError> {
    let mut index: BTreeMap<&str, usize> = BTreeMap::new();
    for (i, p) in passes.iter().enumerate() {
        if index.insert(p.name, i).is_some() {
            return Err(OrderError::Duplicate(p.name));
        }
    }
    for p in passes {
        for need in p.needs {
            let Some(&j) = index.get(need) else {
                return Err(OrderError::UnknownNeed { pass: p.name, need });
            };
            if passes[j].level > p.level {
                return Err(OrderError::NeedsLowerLevel { pass: p.name, need });
            }
        }
    }
    let mut done = vec![false; passes.len()];
    let mut out = Vec::with_capacity(passes.len());
    while out.len() < passes.len() {
        // The first pass, in (level, given order), whose needs have all run.
        let next = (0..passes.len())
            .filter(|&i| !done[i])
            .filter(|&i| passes[i].needs.iter().all(|n| done[index[n]]))
            .min_by_key(|&i| (passes[i].level, i));
        match next {
            Some(i) => {
                done[i] = true;
                out.push(i);
            }
            None => {
                return Err(OrderError::Cycle(
                    (0..passes.len())
                        .filter(|&i| !done[i])
                        .map(|i| passes[i].name)
                        .collect(),
                ));
            }
        }
    }
    Ok(out)
}

/// Run `passes` on `ir`: every pass whose level was built and whose needs
/// all ran. Returns the results and the findings, in run order.
pub fn run(passes: &[Pass], ir: &Ir) -> Result<(Results, Vec<Finding>), OrderError> {
    let mut results = Results::default();
    let mut findings = Vec::new();
    for i in order(passes)? {
        let p = &passes[i];
        if !ir.built(p.level) || !p.needs.iter().all(|n| results.by_name.contains_key(n)) {
            continue;
        }
        let r = (p.run)(ir, &results, &mut findings);
        results.by_name.insert(p.name, r);
    }
    Ok((results, findings))
}

/// The compiler's passes.
pub fn registry() -> &'static [Pass] {
    &[
        OUT_OF_ANALYSIS,
        MERGE_SEMANTICS,
        FIXED_POINT,
        RTA,
        CHAIN_COMPOSE,
        PREMISES,
        HOP_BOUNDS,
        FTTI_REALIZED,
        HORIZONS,
    ]
}

// RFC-0154 D3 and D11: `merge-semantics` at L2 (#6648).
/// M3 to M5 on every merge of the timing level: [`merges::merge_semantics`].
/// Its result is each merge's release, a
/// `Vec<(`[`nros_rt_ir::merge::CallbackRef`]`, `[`nros_rt_ir::merge::Released`]`)>`
/// in merge order.
pub const MERGE_SEMANTICS: Pass = Pass {
    name: "merge-semantics",
    level: Level::Timing,
    needs: &[],
    run: |ir, _, findings| Box::new(merges::merge_semantics(&ir.tir, findings)),
};

/// The callbacks that run once: the steady-state analysis does not cover
/// them, so each is reported. Its result is their names, in record order.
pub const OUT_OF_ANALYSIS: Pass = Pass {
    name: "out-of-analysis",
    level: Level::Timing,
    needs: &[],
    run: |ir, _, findings| {
        let mut once = Vec::new();
        for r in &ir.tir.callback_records {
            if r.release == ReleaseKind::OneShot {
                findings.push(Finding {
                    diag: Diag::RtOutOfAnalysis,
                    subject: r.callback.clone(),
                    message: "it runs once, so it is out of the steady-state analysis".to_string(),
                    help: None,
                });
                once.push(r.callback.clone());
            }
        }
        Box::new(once)
    },
};

// RFC-0154 D7, #6649.
/// The arrivals and response times of the image, iterated to their joint
/// fixed point ([`fixed_point::iterate`]). Its result is an
/// `Option<`[`fixed_point::FixedPoint`]`>`: every round's releases, and the
/// last round's verdicts, which `rta` hands on. An image whose timing level
/// states no merge runs one round.
///
/// A path whose release becomes unbounded in the iteration (an upstream path
/// is not shown to meet its deadline or has no bound, or a synchronised release lacks a fact only the
/// iteration needs) is `RtPremiseUnstated` under `merge-release`, naming each
/// fact that would bound it, where a callback that runs it carries a
/// requirement. One already unbounded on the timing level is reported there,
/// by `merge-semantics`.
pub const FIXED_POINT: Pass = Pass {
    name: "fixed-point",
    level: Level::Realized,
    needs: &[],
    run: |ir, _, findings| {
        use nros_rt_ir::merge::Released;
        let Some(fp) = fixed_point::iterate(ir) else {
            return Box::new(None::<fixed_point::FixedPoint>);
        };
        let carries = &ir.tir.m1.carries;
        let required = |path: &str| {
            ir.tir.callback_records.iter().any(|r| {
                (r.deadline_stated || r.miss.is_some())
                    && (r.callback == path || carries.contains(&(r.callback.clone(), path.into())))
            })
        };
        for m in &ir.tir.merges {
            let Some(Released::Missing { facts }) = fp.release_of(&m.callback) else {
                continue;
            };
            if matches!(m.release(), Released::Missing { .. }) {
                continue;
            }
            let path = fixed_point::key(&m.callback);
            if !required(&path) {
                continue;
            }
            findings.push(Finding {
                diag: Diag::RtPremiseUnstated,
                subject: path,
                message: format!(
                    "[merge-release] the path's release from its inputs has no bound once \
                     response times are counted, so its response is not bounded: {}",
                    facts
                        .iter()
                        .map(fixed_point::describe)
                        .collect::<Vec<_>>()
                        .join("; ")
                ),
                help: help_for("merge-release"),
            });
        }
        // GitHub #6812 -- a release derived later is reported here, not at
        // S1: a sampled subscription whose arrivals the iteration could not
        // bound has no bounded release, as an unanalysable input at S1 has,
        // under the same code, on every image whether or not anything it
        // delays states a requirement. On a safety image the driver also
        // re-makes S1's refusal of it, which no `[lints]` table lowers.
        // GitHub #6814 -- and a service client's response, whose arrivals
        // follow its issuers and its server.
        for (r, base) in fp.records.iter().filter_map(|r| {
            let base = ir
                .tir
                .callback_records
                .iter()
                .find(|b| b.callback == r.callback && b.release_derived_later())?;
            (r.release == ReleaseKind::Unanalysable).then_some((r, base))
        }) {
            let client =
                base.kind == nros_orchestration_ir::callback_record::CallbackKind::ServiceClient;
            findings.push(Finding {
                diag: Diag::RtUnboundedRelease,
                subject: r.callback.clone(),
                message: format!(
                    "[unanalysable] {}, and {}",
                    if client {
                        "this service client's responses follow its issuers' releases, the \
                         server's response and the reply"
                    } else {
                        "this sampled subscription takes its in-image publishers' releases"
                    },
                    r.reason.as_deref().unwrap_or("its arrivals have no bound")
                ),
                help: Some(if client {
                    DERIVED_RESPONSE_HELP
                } else {
                    DERIVED_RELEASE_HELP
                }),
            });
        }
        Box::new(Some(fp))
    },
};

/// What bounds a sampled subscription whose in-image publishers' releases
/// reach it with no bound.
const DERIVED_RELEASE_HELP: &str = "bound what reaches it: have a path of its node read it, and \
     bound the response of each path that publishes its topic; or declare \
     `arrival_curve: { min_interarrival: <duration> }` (or `max_rate`) on the subscription";

// GitHub #6814.
/// What bounds a service client's response whose issuers or server reach it
/// with no bound.
const DERIVED_RESPONSE_HELP: &str = "bound what reaches it: bound the response of each path \
     that issues its requests, and run its service's server in this image with a bounded \
     response (a server in another image is not analysed)";

/// The response time of every callback on every core: the realized level's
/// task set per core, analysed on the arrivals `fixed-point` settled on. Its
/// result is a `Vec<`[`nros_orchestration_ir::rta::CoreVerdicts`]`>`, one per
/// core, so every callback the dispatch level places has a verdict on every
/// image, single-core included. It reports no findings: the verdicts are read
/// by the passes and views after it.
pub const RTA: Pass = Pass {
    name: "rta",
    level: Level::Realized,
    needs: &["fixed-point"],
    run: |_, results, _| {
        Box::new(
            results
                .get::<Option<fixed_point::FixedPoint>>("fixed-point")
                .and_then(Option::as_ref)
                .map(|fp| fp.verdicts.clone())
                .unwrap_or_default(),
        )
    },
};

// RFC-0154 D1, D4 and D5 (#6650).
/// Every event chain's input routes, bounded on the arrivals and response
/// times `fixed-point` settled on ([`chains::compose`]). Its result is a
/// `Vec<`[`nros_rt_ir::chain::verdict::RouteVerdict`]`>` in route order. An
/// unbounded route is `RtChainUnbounded`, naming every missing fact; a route
/// with a construct the composition cannot bound is `RtChainUnanalysable`;
/// a bounded route above its chain's `max_latency` is `RtChainMisses`.
pub const CHAIN_COMPOSE: Pass = Pass {
    name: "chain-compose",
    level: Level::Realized,
    needs: &["fixed-point"],
    run: |ir, results, findings| {
        let routes = results
            .get::<Option<fixed_point::FixedPoint>>("fixed-point")
            .and_then(Option::as_ref)
            .map(|fp| chains::compose(ir, fp))
            .unwrap_or_default();
        // A verdict that does not follow from its segments (a bound resting
        // on a missing term) is the compiler's bug, reported as a level
        // validator reports one.
        for r in &routes {
            if let Err(what) = r.check() {
                findings.push(Finding {
                    diag: Diag::RtLevelInvalid,
                    subject: r.chain.clone(),
                    message: format!(
                        "route {} of event chain `{}`: {what}",
                        r.input_route_index + 1,
                        r.chain
                    ),
                    help: None,
                });
            }
        }
        chains::report(&routes, findings);
        Box::new(routes)
    },
};

/// What the response-time analysis left out, where it matters: one finding
/// per kind of gap on the image, naming the callbacks whose requirement (a
/// stated deadline or a tolerated miss pattern) rests on it. A callback's
/// verdict carries the gaps of everything that interferes with it, so the
/// interferers' unstated facts reach the callbacks they delay.
///
/// It reads the `rta` result and never changes it: a finding a lint level
/// silences still leaves its gap in that result, so a view or a later pass
/// sees every gap whatever the lints. Its result is the kinds it reported,
/// in name order.
pub const PREMISES: Pass = Pass {
    name: "premises",
    level: Level::Realized,
    needs: &["rta"],
    run: |ir, results, findings| {
        use nros_orchestration_ir::rta::{CoreVerdicts, Outcome};
        // #6328 B2: one finding per (image, gap kind), requirement-bearing
        // verdicts only; placement's per-dim records moved here.
        let Some(cores) = results.get::<Vec<CoreVerdicts>>("rta") else {
            return Box::new(Vec::<&'static str>::new());
        };
        let records: BTreeMap<&str, &nros_orchestration_ir::callback_record::CallbackRecord> = ir
            .tir
            .callback_records
            .iter()
            .map(|r| (r.callback.as_str(), r))
            .collect();
        let required = |callback: &str| {
            records
                .get(callback)
                .is_some_and(|r| r.deadline_stated || r.miss.is_some())
        };
        // A served callback with a valid budget and no release of its own:
        // its own response is not bounded, its load on the others is.
        let served_unstated = |callback: &str| {
            records.get(callback).is_some_and(|r| {
                r.release == ReleaseKind::Served
                    && r.period_us.is_none()
                    && matches!(
                        (r.budget_us, r.budget_period_us),
                        (Some(q), Some(p)) if q > 0 && q <= p
                    )
            })
        };
        // Work with no core runs on every core as interference beside placed
        // work, and one core's analysis does not bound its migration.
        let floating =
            cores.iter().any(|c| c.core.is_none()) && cores.iter().any(|c| c.core.is_some());
        // dim -> (reasons, callbacks), each deduplicated and ordered.
        type Kind = (
            std::collections::BTreeSet<String>,
            std::collections::BTreeSet<String>,
        );
        let mut gaps: BTreeMap<&'static str, Kind> = BTreeMap::new();
        let mut losses: BTreeMap<&'static str, Kind> = BTreeMap::new();
        for v in cores.iter().flat_map(|c| &c.verdicts) {
            if !required(&v.callback) {
                continue;
            }
            let add = |map: &mut BTreeMap<&'static str, Kind>, dim, reason: String| {
                let e = map.entry(dim).or_default();
                e.0.insert(reason);
                e.1.insert(v.callback.clone());
            };
            for g in &v.gaps {
                add(&mut gaps, g.dim, g.reason.clone());
            }
            if served_unstated(&v.callback) && matches!(v.outcome, Outcome::Unbounded { .. }) {
                add(
                    &mut gaps,
                    "served-release",
                    format!(
                        "`{}` is served by a budget and states no release of its own, so its \
                         own response is not bounded (its load on the others is)",
                        v.callback
                    ),
                );
            }
            // #6457: a bound resting on a C stated by hand is a premise.
            if matches!(v.outcome, Outcome::Meets { .. })
                && v.evidence < nros_orchestration_ir::evidence::Evidence::Measured
            {
                // GitHub #6761 -- named by what it came from, so the remedy
                // points at the fact to strengthen.
                let reason = match &v.weakest {
                    None => format!(
                        "`{}`'s bound uses an execution time at `{}` evidence, stated by hand \
                         rather than measured on the target or bounded by a tool",
                        v.callback, v.evidence
                    ),
                    Some(from @ nros_orchestration_ir::rta::Weakest::BackendTask { .. }) => {
                        format!(
                            "`{}`'s bound charges {from} at `{}` evidence, the backend's own \
                         host figure; state its cost measured on this board in the timing \
                         profile the image selects (`[timing.profiles.<p>.rmw.<backend>] \
                         tasks`)",
                            v.callback, v.evidence
                        )
                    }
                    Some(from) => format!(
                        "`{}`'s bound charges {from} at `{}` evidence, stated by hand rather \
                         than measured on the target or bounded by a tool",
                        v.callback, v.evidence
                    ),
                };
                add(&mut gaps, "execution-time-evidence", reason);
            }
            if floating {
                add(
                    &mut gaps,
                    "floating-work",
                    "authored work with no core runs on every core here, as interference; its \
                     migration cost and the global queue's order are not stated, and its own \
                     response is not bounded by one core's analysis"
                        .to_string(),
                );
            }
            for f in &v.findings {
                add(&mut losses, f.dim, f.reason.clone());
            }
        }
        let mut reported = Vec::new();
        let mut emit = |dim: &'static str, (reasons, callbacks): Kind, what: &str| {
            findings.push(Finding {
                diag: diag_for(dim).unwrap_or(Diag::RtPremiseUnstated),
                subject: "<system>".to_string(),
                message: format!(
                    "[{dim}] the response-time analysis {what}, under the requirement of {}: {}",
                    callbacks
                        .iter()
                        .map(|c| format!("`{c}`"))
                        .collect::<Vec<_>>()
                        .join(", "),
                    reasons.into_iter().collect::<Vec<_>>().join("; ")
                ),
                help: help_for(dim),
            });
            reported.push(dim);
        };
        for (dim, kind) in gaps {
            emit(dim, kind, "left this out");
        }
        for (dim, kind) in losses {
            emit(dim, kind, "shows a loss");
        }
        reported.sort_unstable();
        reported.dedup();
        Box::new(reported)
    },
};

// RFC-0150 §6.8 and S8.R5r's L, RFC-0151 D8; #6597.
/// Every guard topic's hop bound: the realized level's hops
/// (`Rir::guard_hops`) with the response times the `rta` verdicts give. Its
/// result is a `Vec<`[`nros_orchestration_ir::guard_hops::ResolvedHop`]`>`,
/// which `ftti-realized` reads as each detection's `L`. It reports nothing
/// itself: a gap is reported where a requirement rests on it.
///
/// A publisher released by its inputs is taken at its settled release from
/// the fixed point ([`fixed_point::settled_release`]), so its output jitter
/// carries every upstream response time; a timer keeps its record's.
pub const HOP_BOUNDS: Pass = Pass {
    name: "hop-bounds",
    level: Level::Realized,
    // `rta`'s verdicts are the fixed point's; the publishers' settled
    // releases come from the fixed point itself (GitHub #6718).
    needs: &["fixed-point", "rta"],
    run: |ir, results, _findings| {
        use nros_orchestration_ir::{guard_hops::resolve_hops_settled, rta::CoreVerdicts};
        let (Some(rir), Some(cores)) = (&ir.rir, results.get::<Vec<CoreVerdicts>>("rta")) else {
            return Box::new(Vec::<nros_orchestration_ir::guard_hops::ResolvedHop>::new());
        };
        let fp = results
            .get::<Option<fixed_point::FixedPoint>>("fixed-point")
            .and_then(Option::as_ref);
        Box::new(resolve_hops_settled(&rir.guard_hops, cores, &|callback| {
            fixed_point::settled_release(ir, fp, callback)
        }))
    },
};

// RFC-0150 S8.R5r, #6311.
/// Every hazard's FTTI on the latencies this image realizes: the declared
/// budgets on TIR re-totalled with the `rta`
/// verdicts and the realized level's facts. Its result is a
/// `Vec<`[`nros_orchestration_ir::ftti_realized::RealizedFtti`]`>`, one per
/// hazard, each term with its source, which a view prints as the breakdown.
///
/// - A provable miss (every term bounded, a judged total over its deadline)
///   is an `RtFttiRealized` finding.
/// - A term whose verdict has no bound is `RtFttiRealized` too, in its "not
///   shown" voice, naming the verdict.
/// - An unstated fact is `RtPremiseUnstated` with its own dimension, as the
///   `premises` pass reports the analysis's gaps, so the same lint governs it.
pub const FTTI_REALIZED: Pass = Pass {
    name: "ftti-realized",
    level: Level::Realized,
    needs: &["rta", "hop-bounds"],
    run: |ir, results, findings| {
        use nros_orchestration_ir::{
            ftti_realized::{Fact, Inputs, RealizedFtti, realize},
            rta::CoreVerdicts,
        };
        let (Some(dir), Some(rir), Some(cores)) =
            (&ir.dir, &ir.rir, results.get::<Vec<CoreVerdicts>>("rta"))
        else {
            return Box::new(Vec::<RealizedFtti>::new());
        };
        let hops = results
            .get::<Vec<nros_orchestration_ir::guard_hops::ResolvedHop>>("hop-bounds")
            .map_or(&[][..], Vec::as_slice);
        let inputs = Inputs {
            carries: &ir.tir.m1.carries,
            records: &ir.tir.callback_records,
            verdicts: cores,
            plans: &dir.levels,
            kernel_budget: rir.kernel_budget,
            arrival_waits_a_pass: rir.arrival_waits_a_pass,
            deadline_detection: rir.deadline_detection,
            overheads: &rir.overheads,
            n_cores: rir.cores.n_cores.unwrap_or(1),
            rmw: rir.rmw(),
            executors: rir.executors.as_ref(),
            tail: &ir.tir.tail,
            reaction_hook: &ir.tir.reaction_hook,
            clock_offsets: &rir.clock_offsets,
            hops,
        };
        let realized: Vec<RealizedFtti> =
            ir.tir.hazards.iter().map(|b| realize(b, &inputs)).collect();
        for r in &realized {
            for (level, term, fact) in r.missing() {
                let at = level
                    .map(|l| format!(" at level `{l}`"))
                    .unwrap_or_default();
                match fact {
                    Fact::Unstated { dim, reason } => findings.push(Finding {
                        diag: Diag::RtPremiseUnstated,
                        subject: r.hazard.clone(),
                        message: format!("[{dim}] the realized FTTI{at} rests on it: {reason}"),
                        help: help_for(dim),
                    }),
                    Fact::Unbounded { subject, why } => findings.push(Finding {
                        diag: Diag::RtFttiRealized,
                        subject: r.hazard.clone(),
                        message: format!(
                            "the FTTI is not shown{at}: its {term} term has no bound, \
                             `{subject}`: {why}"
                        ),
                        help: None,
                    }),
                    Fact::Known { .. } | Fact::NotApplicable { .. } => {}
                }
            }
            for j in r.misses() {
                let l = &r.levels[j.row];
                findings.push(Finding {
                    diag: Diag::RtFttiRealized,
                    subject: r.hazard.clone(),
                    message: format!(
                        "level `{}` needs {:.3} ms against its {} of {:.3} ms on the realized \
                         latencies: {}",
                        l.level,
                        j.total_ms,
                        match j.deadline {
                            nros_orchestration_ir::ftti_budget::Deadline::Ftti => "ftti",
                            nros_orchestration_ir::ftti_budget::Deadline::Within => "within",
                        },
                        j.deadline_ms,
                        breakdown(r, j.row)
                    ),
                    help: None,
                });
            }
        }
        Box::new(realized)
    },
};

// RFC-0150 S7.R11 and S7.R12, #6309.
/// When the steady-state verdicts begin: the start-up horizon, and one
/// horizon per contract mode the image may switch into. Its result is a
/// `Vec<`[`nros_orchestration_ir::horizons::Horizon`]`>`, start-up first,
/// each term with its source.
///
/// An unstated fact is `RtPremiseUnstated` under `startup` or `mode-change`,
/// as `premises` reports the analysis's own gaps, and like them only on an
/// image with a requirement (a stated deadline or a miss tolerance): the
/// horizon is the onset of a guarantee, and an image that asks for none has
/// nothing to begin. The horizon itself is in the result either way. A
/// callback without a bounded verdict (it is not shown to meet its deadline, is unbounded or refused, or has no
/// verdict at all) leaves a horizon unbounded, and is named under the same
/// dimension, so a horizon is never silently missing. A callback that runs
/// once is out of the analysis by design, and neither horizon counts it.
pub const HORIZONS: Pass = Pass {
    name: "horizons",
    level: Level::Realized,
    needs: &["rta"],
    run: |ir, results, findings| {
        use nros_orchestration_ir::{
            ftti_realized::Fact,
            horizons::{Horizon, mode_change, startup},
            rta::CoreVerdicts,
        };
        let (Some(rir), Some(cores)) = (&ir.rir, results.get::<Vec<CoreVerdicts>>("rta")) else {
            return Box::new(Vec::<Horizon>::new());
        };
        let records = &ir.tir.callback_records;
        let sched: Vec<(String, Option<u64>)> = rir
            .realized
            .iter()
            .map(|n| (n.name.clone(), n.period_us))
            .collect();
        let mut horizons = vec![startup(&rir.startup, &ir.tir.managed, records, cores)];
        horizons.extend(
            ir.tir
                .modes
                .iter()
                .map(|m| mode_change(m, &sched, records, cores)),
        );
        // #6328 B2: findings only where some verdict carries a requirement.
        let required = records
            .iter()
            .any(|r| r.deadline_stated || r.miss.is_some());
        for h in horizons.iter().filter(|_| required) {
            let what = match &h.mode {
                None => "the start-up horizon".to_string(),
                Some(m) => format!("the horizon of a switch into mode `{m}`"),
            };
            let dim = if h.mode.is_some() {
                "mode-change"
            } else {
                "startup"
            };
            for (term, fact) in h.missing() {
                match fact {
                    Fact::Unstated { dim, reason } => findings.push(Finding {
                        diag: Diag::RtPremiseUnstated,
                        subject: "<system>".to_string(),
                        message: format!(
                            "[{dim}] {what} rests on its {term} term, so the steady-state \
                             verdicts are not shown to begin: {reason}"
                        ),
                        help: help_for(dim),
                    }),
                    Fact::Unbounded { subject, why } => findings.push(Finding {
                        diag: Diag::RtPremiseUnstated,
                        subject: subject.clone(),
                        message: format!(
                            "[{dim}] {what} has no bound on its {term} term, so the \
                             steady-state verdicts are not shown to begin: `{subject}`: {why}"
                        ),
                        help: Some(HORIZON_VERDICT_HELP),
                    }),
                    Fact::Known { .. } | Fact::NotApplicable { .. } => {}
                }
            }
        }
        Box::new(horizons)
    },
};

/// What to do when a horizon is unbounded by one callback's verdict.
const HORIZON_VERDICT_HELP: &str = "bound the callback the reason names: its own response-time \
     verdict says why it is not shown to meet its deadline or what it lacks (a stated release, an execution time, a level that \
     places its node); a callback that runs only at start-up can be declared to run once";

/// One level's realized terms, µs, in breakdown order.
fn breakdown(r: &nros_orchestration_ir::ftti_realized::RealizedFtti, row: usize) -> String {
    let us = |f: &nros_orchestration_ir::ftti_realized::Fact| {
        f.us().map_or("?".to_string(), |v| v.to_string())
    };
    let l = &r.levels[row];
    let mut parts = Vec::new();
    if let Some(d) = &r.detection {
        for (name, f) in d.terms() {
            // g is inside the check's response; shown, not added.
            let note = if name == "granularity" {
                " (in check)"
            } else {
                ""
            };
            parts.push(format!("{name} {} us{note}", us(f)));
        }
    }
    parts.push(format!("waited {} us", us(&l.waited)));
    parts.push(format!("release {} us", us(&l.release)));
    parts.push(format!("response {} us", us(&l.response)));
    parts.push(format!("settle {} us", l.settle_us));
    parts.join(", ")
}

/// Lower one image to its levels: the derived schedule the roads render, and
/// the levels the passes read. Every level is built from the same derivation,
/// so an analysis and the generated code describe one schedule.
pub fn lower(
    model: &SystemModel,
    rtos: &str,
    callback_groups: &BTreeMap<String, Vec<CallbackGroupDecl>>,
    plan: &PriorityPlan,
    facts: &ImageFacts,
) -> (DerivedSchedule, Ir) {
    let schedule = derive_sched_tasks_in_plan_with_facts(model, rtos, callback_groups, plan, facts);
    // The derivation's own timing records, so a pass reads the C it ranked
    // with.
    // The hazards' declared budgets, for the realized FTTI check. A model
    // `ftti_budget` refuses is refused by every road before it gets here
    // (`ftti_budget::check_model`), so an error leaves no hazard to realize.
    let hazards = nros_orchestration_ir::ftti_budget::hazard_budgets(model).unwrap_or_default();
    let ir_hazards = hazards.clone();
    // The modes the image may switch into, and its managed nodes, for the
    // horizons (RFC-0150 S7.R11, S7.R12).
    let modes = nros_orchestration_ir::mode_variants::mode_names(model);
    let managed = model
        .structure
        .nodes
        .iter()
        .filter(|(_, n)| n.lifecycle)
        .map(|(fqn, _)| fqn.clone())
        .collect();
    // RFC-0154 D3: the merges and the chains' input routes (#6648).
    let overheads = facts
        .timing
        .as_ref()
        .map(nros_orchestration_ir::timing_profile::TimingProfile::overheads)
        .unwrap_or_default();
    let (merges, routes) = merges::lower(model, &schedule.m1, &overheads, merges::ROUTES);
    let tir = Tir::new(schedule.m1.clone(), schedule.callback_records.clone())
        .with_hazards(hazards)
        .with_modes(modes, managed)
        .with_merges(merges, routes)
        .with_writes(merges::writes(model))
        .with_tail(schedule.tail.clone())
        .with_reaction_hook(schedule.reaction_hook.clone());
    let dir = Dir::new(
        schedule.levels.clone(),
        schedule.callback_ranks.clone(),
        schedule.budget_requests.clone(),
    );
    let caps = nros_orchestration_ir::rtos_realizer::sched_caps_for(rtos);
    let rir = Rir::new(
        schedule.realized.clone(),
        schedule.realization.clone(),
        schedule.cores.clone(),
    )
    .with_kernel(
        caps.reservation,
        facts.arrival_waits_a_pass,
        overheads.clone(),
        facts.rmw_locks.clone(),
    )
    .with_rmw_tasks(facts.rmw_tasks.clone())
    .with_deadline_detection(facts.deadline_detection)
    .with_rmw_write(facts.rmw_write.clone())
    // GitHub #6861: costed by the board's timing profile, as the overheads are.
    .with_session_drive(facts.session_drive_costed())
    // GitHub #6820: the port's lock handoff, which holds only on one core.
    .with_executors(facts.executors.as_ref().map(|c| {
        let mut by_node = nros_orchestration_ir::rta::with_port_handoff(
            &nros_orchestration_ir::rta::executors_by_node(model, c),
            nros_orchestration_ir::rta::port_handoff_applies(
                caps.same_core_lock_handoff,
                schedule.cores.n_cores,
            ),
        );
        // GitHub #6820: an image built for measurement holds its lock across
        // the whole tail, which the probe does not report.
        if facts.measure_whole_tail {
            for pass in by_node.values_mut() {
                pass.measure_whole_tail = true;
            }
        }
        // GitHub #7802: the image's executor capacity, which the probe, a
        // host build, does not report.
        for pass in by_node.values_mut() {
            pass.executor_capacity = facts.executor_capacity;
        }
        by_node
    }))
    .with_clock_offsets(stamped_topics_offsets(model, &ir_hazards, facts))
    // #6597: a sibling image, or one the road cannot rule out, may publish
    // any guard topic, as the clock offset reads it.
    .with_guard_hops(nros_orchestration_ir::guard_hops::lower(
        model,
        &ir_hazards,
        &schedule.callback_records,
        &schedule.m1.carries,
        facts.transport.as_ref(),
        &overheads,
        facts
            .clocks
            .alongside
            .as_ref()
            .is_none_or(|a| !a.is_empty()),
    ))
    .with_startup(facts.startup.clone());
    let safety = !supervised_nodes(model).is_empty();
    (schedule, Ir::new(safety, tir, Some(dir), Some(rir)))
}

/// The clock offset of every stamped topic the image judges: each lateness
/// detector's guard topic and each subscription whose `max_latency` is judged
/// at run time, in that order.
fn stamped_topics_offsets(
    model: &SystemModel,
    hazards: &[nros_orchestration_ir::ftti_budget::HazardBudget],
    facts: &ImageFacts,
) -> Vec<nros_orchestration_ir::clock_offset::StampCrossing> {
    let late = hazards
        .iter()
        .filter_map(|h| h.detection.as_ref())
        .filter(|d| d.rule == "late-take-runtime")
        .map(|d| d.topic.clone());
    // A model whose age rows do not lower is refused by every road first.
    let aged = nros_orchestration_ir::contract_monitors::age_rows(model)
        .unwrap_or_default()
        .into_iter()
        .filter(|a| a.max_latency_ms > 0)
        .map(|a| a.topic);
    let topics: Vec<String> = late.chain(aged).collect();
    nros_orchestration_ir::clock_offset::stamp_crossings(
        model,
        topics.iter().map(String::as_str),
        &facts.clocks,
    )
}

/// What to state or change to clear a finding of this dimension. Users meet
/// these on a safety image as a stopped build, so each names the fact and
/// where it goes, not only what is wrong.
#[must_use]
pub fn help_for(dim: &str) -> Option<&'static str> {
    Some(match dim {
        "kernel-overhead" => {
            "state each kernel overhead the reason names in the timing profile this image \
             selects (`release_us`, `scheduling_us`, `context_switch_us`, `tick_handler_us`, \
             `interrupt_us`, `crpd_us`, and the executor's `pass_chores_us` and `idle_poll_us` \
             under `[timing.profiles.<name>]` in `system.toml`); a release from another core is \
             not charged yet, so accept that one for the image"
        }
        "core-interference" => {
            "no fact clears this yet: nothing bounds what the other cores cost this one. Run the \
             image on one core, or accept the gap for this image and show by other means that \
             the interference is mitigated"
        }
        "pass-tail-lock" => {
            "the executor that runs the image states how it holds its lock across the work at \
             the end of a pass (released per piece or held whole, and whether a release hands \
             the lock to the most urgent waiter); until the executor states it, a level image \
             has no bound here: run the image's work on one level per core, or accept the gap"
        }
        "wake-rate" => {
            "state the period of the wake source the reason names, where its requester is \
             configured (the RMW's polling or keepalive knob, or the monitor row's period)"
        }
        // GitHub #7573.
        "deadline-detection" => {
            "state where the RMW backend restarts a subscription's QoS deadline, \
             `deadline_anchored_at_arrival = true` (stamped at arrival in the executor's \
             clock) or `false` (restarted at the take) under `[rmw.facts]` in its \
             `nros-rmw.toml`, or accept the gap for this image"
        }
        "tick" => {
            "state the kernel's tick period, `tick_us`, in the timing profile this image \
             selects: `[timing.profiles.<name>]` and `[timing.select]` in `system.toml`"
        }
        "interrupts" => {
            "state the board's interrupt sources in the timing profile this image selects, one \
             `[[timing.profiles.<name>.interrupts]]` row each (`name`, `handler_us`, \
             `min_interarrival_us`), or `interrupts = []` for a board with none"
        }
        "rmw-backend" => {
            "state the RMW backend's own work, its tasks' costs and releases, in its \
             `nros-rmw.toml` `[rmw.realtime]`"
        }
        "rmw-locks" => {
            "state each RMW lock's protocol and longest hold, measured through the platform's \
             mutex functions, or run the RMW executor-polled so its locks are not shared \
             across priorities"
        }
        "lock-protocol" => {
            "state the protocol of the lock the reason names (`inheritance` or `ceiling`) and its \
             longest hold, measured through the platform's mutex functions, in the RMW's \
             descriptor; or run the RMW executor-polled so the lock is not shared across \
             priorities"
        }
        "core-count" => {
            "state how many cores one image's kernel schedules in the board descriptor, \
             `[board.sched] cores = <n>` (on Zephyr the image's `CONFIG_MP_MAX_NUM_CPUS` states \
             it too)"
        }
        "cores-host" => {
            "a host image is not a real-time target: run the image on a board that states its \
             cores for a bound that holds, or accept the note with `[lints] rt-cores-host = \
             \"allow\"`"
        }
        "rmw-lock-io" => {
            "this is configuration, not a fact to state: no hold time bounds a socket write. \
             Build the RMW in a mode whose lock facts no longer mark the lock as held across \
             the write (for zenoh, batching with the split tx lock: `zenoh.tx_batch` and \
             `zenoh.tx_split_lock`), or run the RMW executor-polled; else accept the gap for \
             this image"
        }
        "slot-rmw" => {
            "state whether an arrival waits one more pass, `arrival_waits_a_pass` under the RMW \
             backend's `[rmw.facts]` in its `nros-rmw.toml`"
        }
        "pass-facts" => {
            "remove what the reason names when it is a trigger other than the default one or a \
             wake source the code registers, because no stated fact bounds either; otherwise \
             state whether an arrival waits one more pass of its level for each callback the \
             reason names: its trigger's semantics in the contract"
        }
        "message-burst" => {
            "make the response time of the subscription the reason names at most its period, so \
             that two of its messages never wait together: a larger `min_interarrival` in its \
             `arrival_curve`, less jitter, or shorter callbacks beside it; or give the callbacks \
             it holds up a level of their own"
        }
        "merge-release" => {
            "state the facts the reason names: each input's rate or arrival bound in the \
             contract (`rate`, `arrival_curve: { min_interarrival }`, `max_rate`, `min_rate`), \
             or the path's `sync:` settings; a publisher not shown to meet its deadline releases \
             nothing bounded downstream, so bound it first"
        }
        "topic-rate" => {
            "bound each publisher the reason names, so its release has a least spacing: a \
             timer's `rate`, or its inputs' `arrival_curve: { min_interarrival }` or \
             `max_rate`; or drop the topic's stated `rate`, which the image's own publishers \
             decide"
        }
        "served-release" => {
            "state the served callback's own release on its input in the contract: \
             `arrival_curve: { min_interarrival }` or `max_rate`"
        }
        "self-suspension" => {
            "state whether each path the callback runs waits mid-run, beside its bound in \
             `[wcet.profiles.<name>.boundaries]`: `suspension = \"none\"`, \
             `suspension = { s_us = N }` for its longest wait in all, or `\"unbounded\"`; or \
             remove the blocking call"
        }
        "queue-depth" => {
            "state the input's queue depth (QoS `depth`) and the arrival bound that sizes it"
        }
        "floating-work" => "pin each authored sched task the reason names to a core",
        "level-order" => {
            "the searched level order moved this node from its chain-aware rank to keep every \
             deadline, and its chains are not checked against the new order; raise the node's \
             contract priority to place it there yourself, so the chain-aware order holds"
        }
        "priority" => {
            "configure the kernel with priorities above the transport, or drop \
             `above = \"transport\"` from the sched task"
        }
        "deadline" => {
            "use a kernel with deadline ordering (Zephyr orders equal priorities by deadline), \
             or accept deadline-monotonic priority for this image"
        }
        "execution-time-evidence" => {
            "bound the execution time in the board's WCET profile: measure it on the target \
             with a stated margin, or name the tool that bounded it"
        }
        "execution-time-headroom" => {
            "bound the execution time the reason names, or make it cheaper, or give a \
             longer deadline or a more urgent level to the callback first not shown to meet \
             its deadline"
        }
        "transport-delay" => {
            // #6597: the hop's components come from the RMW profile and the
            // link profile; the road that resolves them is #6597's second part.
            "state the components the reason names: the RMW's transmit and receive components \
             in its `[rmw.realtime]` profile (`tx`, `rx`, and `local` for a sample published in \
             the same image), and the link's in its `nros-link.toml`; until the road resolves \
             them for this image, accept it with `[lints] rt-premise = \"warn\"` and a comment \
             naming #6597"
        }
        "wake-granularity" => {
            "state the kernel's tick period, `tick_us` (on a tickless kernel or a hosted port, \
             the finest wake its park can express), in the timing profile this image selects"
        }
        "clock-offset" => {
            "state how the clocks of the image's networks are synchronised and the bound on \
             their offset, `[network.<name>.clock] sync = \"gptp\"` (or `\"ntp\"`) and \
             `offset_bound_us`, in the board network file; or have the stamp written in this \
             image, on its epoch clock rather than simulated time"
        }
        "monitor-check-cost" => {
            "state the contract-monitor check's cost, `monitor_check_us`, in the timing profile \
             this image selects: measure it on the board, or state it with its source"
        }
        "startup" => {
            "state the RMW's start-up, `session_us` and `discovery_us` under \
             `[rmw.realtime.startup]` in its `nros-rmw.toml`, and, for an image with a managed \
             node, `lifecycle_activation_us` under `[image.<id>.startup]` in `system.toml`"
        }
        "mode-change" => {
            "give every sched task of the image a period, so the next spin at which it enters a \
             mode is bounded"
        }
        "budget" => "give the served callback a level of its own, or use a kernel server",
        "placement" => "pin the nodes the reason names to cores, or use a port with core affinity",
        "cores" => "make the board descriptor's core count match the image's build",
        "sched_task" | "no_task_binding" => {
            "bind the group to a sched task, `[tasks.<name>]`, on a target with an RTOS family"
        }
        _ => return None,
    })
}

/// The code for a degradation of this dimension, `None` for a dimension
/// nothing maps yet (the driver's test `every_dimension_has_a_code` keeps that set
/// empty).
#[must_use]
pub fn diag_for(dim: &str) -> Option<Diag> {
    Some(match dim {
        "unanalysable" => Diag::RtUnboundedRelease,
        "out_of_analysis" => Diag::RtOutOfAnalysis,
        "feasibility" | "utilization" => Diag::RtDeadlineInfeasible,
        "level" | "level-cap" => Diag::RtLevelMerged,
        "priority" | "deadline" | "budget" | "placement" | "cores" | "sched_task"
        | "no_task_binding" => Diag::RtNotRealized,
        "kernel-overhead" | "core-interference" | "rmw-backend" | "pass-facts"
        | "message-burst" | "slot-rmw" | "floating-work" | "served-release" | "merge-release"
        | "topic-rate" | "rmw-locks" | "rmw-lock-io" | "queue-depth" | "level-order" | "tick"
        | "transport-delay" | "wake-granularity" | "monitor-check-cost" | "clock-offset"
        | "startup" | "mode-change" | "wake-rate" | "session-reconnect" | "core-count"
        | "deadline-detection" => Diag::RtPremiseUnstated,
        // GitHub #6307: the host board's count is its machine's.
        "cores-host" => Diag::RtCoresHostDecided,
        // GitHub #6327 (RFC-0151 D15): the analysable profile's restrictions,
        // each its own lint in the group `nros::analysable`.
        "interrupts" => Diag::RtProfileInterrupts,
        "self-suspension" => Diag::RtProfileSuspension,
        "lock-protocol" => Diag::RtProfileLockProtocol,
        "pass-tail-lock" => Diag::RtProfilePassLock,
        "execution-time-evidence" => Diag::RtEvidenceWeak,
        "execution-time-headroom" => Diag::RtHeadroomTight,
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
