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
pub use nros_rt_ir::{Diag, Dir, Finding, Ir, Level, Rir, Tir};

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
    &[OUT_OF_ANALYSIS, RTA]
}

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

/// The response time of every callback on every core: the realized level's
/// task set per core, analysed. Its result is a
/// `Vec<`[`nros_orchestration_ir::rta::CoreVerdicts`]`>`, one per core, so
/// every callback the dispatch level places has a verdict on every image,
/// single-core included. It reports no findings yet: the verdicts are read by
/// the passes and views after it.
pub const RTA: Pass = Pass {
    name: "rta",
    level: Level::Realized,
    needs: &[],
    run: |ir, _, _| {
        let (Some(dir), Some(rir)) = (&ir.dir, &ir.rir) else {
            return Box::new(Vec::<nros_orchestration_ir::rta::CoreVerdicts>::new());
        };
        Box::new(nros_orchestration_ir::rta::analyse_levels(
            &dir.levels,
            &ir.tir.callback_records,
            rir.kernel_budget,
            rir.arrival_waits_a_pass,
            &rir.overheads,
            rir.cores.n_cores.unwrap_or(1),
        ))
    },
};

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
    let tir = Tir::new(schedule.m1.clone(), schedule.callback_records.clone());
    let dir = Dir::new(
        schedule.levels.clone(),
        schedule.callback_ranks.clone(),
        schedule.budget_requests.clone(),
    );
    let overheads = facts
        .timing
        .as_ref()
        .map(nros_orchestration_ir::timing_profile::TimingProfile::overheads)
        .unwrap_or_default();
    let rir = Rir::new(
        schedule.realized.clone(),
        schedule.realization.clone(),
        schedule.cores.clone(),
    )
    .with_kernel(
        nros_orchestration_ir::rtos_realizer::sched_caps_for(rtos).reservation,
        facts.arrival_waits_a_pass,
        overheads,
    );
    let safety = !supervised_nodes(model).is_empty();
    (schedule, Ir::new(safety, tir, Some(dir), Some(rir)))
}

#[cfg(test)]
mod tests;
