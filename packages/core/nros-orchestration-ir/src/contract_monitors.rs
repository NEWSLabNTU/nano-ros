//! The contract-monitor rows a resolved `SystemModel` bakes, in
//! ONE place both producers read.
//!
//! A contracted publisher (`min_rate_hz`, a node
//! path's `max_latency_ms`) and a contracted subscriber (`max_latency_ms`,
//! `max_outage_ms`) each
//! become one row of the executor's monitor tables. The CLI's C and C++ entry
//! emitters bake these rows; the `nros::main!` proc-macro bakes the same rows
//! into the Rust entry. They lived in `nros-cli-core`, which the proc-macro
//! cannot depend on, so the Rust road had no rows at all and its
//! `system_monitors.rs` was baked and never installed. Here, the two roads
//! cannot derive two different tables.

use ros_launch_manifest_model::SystemModel;

/// A model a contract row cannot be derived from — a contracted endpoint the
/// wiring does not place on any topic.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ContractRowError(pub String);

/// One contracted-publisher monitor row extracted from the model
/// (the consumer side of the baked monitor table).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct MonitorRow {
    /// Topic FQN (the wiring name the publisher creates).
    pub topic: String,
    /// Endpoint ref (`<node FQN>/<endpoint>`), the violation report key.
    pub fqn: String,
    /// Declared publisher guarantee, milli-Hz. 0 = no rate contract
    /// (latency-only row).
    pub min_rate_hz_milli: u32,
    /// The rate's tolerance, µs: the largest release jitter of the timer
    /// paths that output this endpoint, as the model states it for this
    /// target (rlm contract-semantics 4.3 `min_rate`, register K14). The
    /// executor judges every gap against `1 / min_rate` plus it. `None` when
    /// no producing timer states a jitter: the rate is unverified there and
    /// never judged with a default.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub min_rate_tolerance_us: Option<u32>,
    /// Why [`min_rate_tolerance_us`](Self::min_rate_tolerance_us) leaves out
    /// what the analysis charges, when it does: a timer path's release is the
    /// stated jitter plus one kernel tick, and with no `tick_us` in the image's
    /// timing profile the tolerance is the jitter alone; never a tick value
    /// guessed. `None` when nothing is left out. Kept on the row for
    /// inspection only: no build output prints it, and the report of the
    /// missing tick is the response-time analysis's `tick` premise, which
    /// names the same fact. The executor's row does not carry it.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub min_rate_note: Option<String>,
    /// W3b.5 — node-path budget (ms) for paths whose output is this
    /// endpoint (`contracts.node_paths`). 0 = no latency contract.
    #[serde(skip_serializing_if = "is_zero", default)]
    pub max_latency_ms: u32,
    /// phase10-B3 -- the wiring topic of the INPUT that triggers the
    /// tightest input-triggered node path whose output is this endpoint
    /// (its first input), or empty for none.
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub route_trigger: String,
    /// phase10-B3 -- that path's `max_latency_ms`, judged from the take of
    /// the trigger to this output (`route-latency-runtime`). 0 = none.
    #[serde(skip_serializing_if = "is_zero", default)]
    pub route_max_latency_ms: u32,
    /// The route's SUPERVISED deadline (ms) from the take of the
    /// trigger (`route-deadline-runtime`: the executor reports a take still
    /// unanswered at `take + route_deadline_ms` and calls its reaction hook).
    /// 0 = not supervised, the default: a model that states no supervision
    /// bakes exactly the row it baked before.
    #[serde(skip_serializing_if = "is_zero", default)]
    pub route_deadline_ms: u32,
    /// The reaction the deadline starts: the contract's path
    /// ref, or empty for none.
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub reaction: String,
    /// The id the reaction hook receives for [`Self::reaction`]:
    /// 1-based over the model's distinct reaction refs in sorted order
    /// ([`reaction_ids`]); 0 = none.
    #[serde(skip_serializing_if = "is_zero_u16", default)]
    pub reaction_id: u16,
    /// [`MECHANISM_EXECUTOR`] or [`MECHANISM_TIMER`].
    #[serde(skip_serializing_if = "is_zero_u8", default)]
    pub mechanism: u8,
}

/// [`MonitorRow::mechanism`]: checked in the executor's spin loop.
pub const MECHANISM_EXECUTOR: u8 = 0;
/// [`MonitorRow::mechanism`]: an independent timer outside the
/// executor.
pub const MECHANISM_TIMER: u8 = 1;

/// The mechanism a contract names (`executor` | `timer`), as the
/// row's code. Anything else is refused by the caller.
#[must_use]
pub fn mechanism_code(name: &str) -> Option<u8> {
    match name {
        "executor" => Some(MECHANISM_EXECUTOR),
        "timer" => Some(MECHANISM_TIMER),
        _ => None,
    }
}

/// The route supervision one output carries: its deadline (ms),
/// the reaction path ref, and the mechanism code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteSupervision {
    pub deadline_ms: u32,
    pub reaction: String,
    pub mechanism: u8,
}

/// The reaction table: every distinct reaction ref the rows name,
/// sorted, with the id the hook receives for it (1-based). The generated
/// entries print it beside the rows, so a hook can map an id back to the
/// path the contract named.
#[must_use]
pub fn reaction_ids(rows: &[MonitorRow]) -> Vec<(u16, String)> {
    let mut refs: Vec<&str> = rows
        .iter()
        .filter(|r| !r.reaction.is_empty())
        .map(|r| r.reaction.as_str())
        .collect();
    refs.sort_unstable();
    refs.dedup();
    refs.into_iter()
        .enumerate()
        .map(|(i, r)| ((i + 1).min(u16::MAX as usize) as u16, r.to_string()))
        .collect()
}

/// The reaction table for a whole MODEL: every route's
/// supervised `reaction`, every hazard reaction path that states a
/// `safe_state` and every reaction a requested deadline releases, sorted, numbered as [`reaction_ids`] numbers them.
///
/// One id space for routes and hazards, and one per model rather than per
/// executor table, so the id a hook receives names the same path whichever
/// executor reports it and whichever rule (`route-deadline-runtime` or
/// `hazard-detected`) asks for it. A model with no hazard numbers exactly
/// the refs it numbered before: the supervised rows' reactions.
#[must_use]
pub fn model_reaction_ids(model: &SystemModel) -> Vec<(u16, String)> {
    let mut refs: Vec<String> = model
        .contracts
        .node_paths
        .values()
        .filter_map(|p| p.supervise.as_ref())
        .map(|s| s.reaction.clone())
        .filter(|r| !r.is_empty())
        .collect();
    for (key, h) in &model.contracts.hazards {
        if let Ok(Some(r)) = crate::ftti_budget::reaction_path(model, key, h)
            && reaction_safe_state(model, &r).is_some()
        {
            refs.push(r.key.to_string());
        }
    }
    // GitHub #7582 -- a reaction a requested deadline releases, which a C/C++
    // image's reaction hook receives when the subscriber states no handler.
    refs.extend(
        crate::ftti_budget::qos_deadline_handlers(model)
            .into_iter()
            .map(|h| h.reaction_path),
    );
    refs.sort_unstable();
    refs.dedup();
    refs.into_iter()
        .enumerate()
        .map(|(i, r)| ((i + 1).min(u16::MAX as usize) as u16, r))
        .collect()
}

/// Number every row's reaction by [`reaction_ids`].
pub fn assign_reaction_ids(rows: &mut [MonitorRow]) {
    let ids = reaction_ids(rows);
    for r in rows.iter_mut() {
        r.reaction_id = ids
            .iter()
            .find(|(_, name)| *name == r.reaction)
            .map_or(0, |(id, _)| *id);
    }
}

/// phase-503 W5 -- the supervision a node path's `max_latency` states
/// (`contracts.node_paths.<key>.supervise`, play_launch phase 93), as the row
/// carries it. `None` when the path states none. A deadline that rounds to 0 ms
/// is refused: 0 is the row's "not supervised", so it would silently drop the
/// supervision the contract asked for.
fn route_supervision_of(
    path_ref: &str,
    p: &ros_launch_manifest_model::PathContract,
) -> Result<Option<RouteSupervision>, ContractRowError> {
    use ros_launch_manifest_model::SuperviseMechanism;
    let Some(s) = &p.supervise else {
        return Ok(None);
    };
    let deadline_ms = s.route_deadline_ms.round().max(0.0).min(u32::MAX as f64) as u32;
    if deadline_ms == 0 {
        return Err(ContractRowError(format!(
            "SystemModel: node path '{path_ref}' is supervised with a route_deadline_ms of \
             {} -- a deadline under 0.5 ms cannot be supervised",
            s.route_deadline_ms
        )));
    }
    Ok(Some(RouteSupervision {
        deadline_ms,
        reaction: s.reaction.clone(),
        mechanism: match s.mechanism {
            SuperviseMechanism::Executor => MECHANISM_EXECUTOR,
            SuperviseMechanism::Timer => MECHANISM_TIMER,
        },
    }))
}

/// Attach supervision to the rows by output endpoint ref. A row
/// whose route is not stated in `sup` is left unsupervised; a supervision for
/// an output with no route row is refused, since nothing would watch it.
/// Reaction ids are (re)assigned over the whole table.
///
/// [`monitor_rows`] feeds it from the model's `supervise:` on each
/// input-triggered node path.
pub fn apply_route_supervision(
    rows: &mut [MonitorRow],
    sup: &std::collections::BTreeMap<String, RouteSupervision>,
) -> Result<(), ContractRowError> {
    for (out, s) in sup {
        let Some(row) = rows
            .iter_mut()
            .find(|r| &r.fqn == out && r.route_max_latency_ms > 0)
        else {
            return Err(ContractRowError(format!(
                "SystemModel: supervised route output '{out}' has no input-triggered \
                 node path with max_latency_ms -- nothing to supervise"
            )));
        };
        row.route_deadline_ms = s.deadline_ms;
        row.reaction = s.reaction.clone();
        row.mechanism = s.mechanism;
    }
    assign_reaction_ids(rows);
    Ok(())
}

fn is_zero(v: &u32) -> bool {
    *v == 0
}

fn is_zero_u16(v: &u16) -> bool {
    *v == 0
}

fn is_zero_u8(v: &u8) -> bool {
    *v == 0
}

/// The `min_rate` tolerance of publisher `ep_ref`, µs: the largest release
/// jitter over the timer paths that output it, the reading rlm's own
/// conformance judge makes when it resolves a `min_rate` trace case. `None`
/// when no such path states a jitter. A path triggered by an input is no
/// timer and contributes nothing ([`crate::target_facts::timer_jitter_ms`]).
/// When two timer paths produce the endpoint and only one states a jitter,
/// the stated one is the tolerance: rlm's judge reduces over the stated
/// jitters the same way, and the other path does not make the rate
/// unverified.
///
/// A timer path's release is the one the analysis charges
/// ([`crate::rta::tick_released_jitter_us`]): its jitter plus one kernel tick,
/// `tick_us`. With no tick stated the tolerance stays the jitter alone, and
/// the second value says so (GitHub #6791): a gap of T + J + tick may then
/// alarm though the analysis allows it. A safety image cannot reach that
/// case: its analysis reports the missing tick as an `rt-premise` gap, which a
/// safety image denies.
fn rate_tolerance_us(
    model: &SystemModel,
    ep_ref: &str,
    tick_us: Option<u64>,
) -> (Option<u32>, Option<String>) {
    let Some(j_us) = model
        .contracts
        .node_paths
        .iter()
        .filter(|(_, p)| p.output.iter().any(|o| o == ep_ref))
        .filter_map(|(path_ref, _)| crate::target_facts::timer_jitter_ms(model, path_ref))
        .reduce(f64::max)
        .map(|ms| (ms * 1000.0).round().max(0.0).min(u32::MAX as f64) as u64)
    else {
        return (None, None);
    };
    let clamp = |us: u64| us.min(u32::MAX as u64) as u32;
    match crate::rta::tick_released_jitter_us(j_us, tick_us) {
        Ok(us) => (Some(clamp(us)), None),
        Err(missing) => (
            Some(clamp(j_us)),
            Some(format!(
                "the tolerance is the release jitter alone: the timing profile states no \
                 `{}`, so a timer's rounding to the kernel tick is not in it",
                missing.field()
            )),
        ),
    }
}

/// W3b.5 — one contracted-subscriber row (`sub_endpoints.max_latency_ms` /
/// `max_outage_ms`, rlm contract-semantics 4.3 since v0.3.48).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct AgeRow {
    /// Topic FQN (the wiring name the subscriber creates).
    pub topic: String,
    /// Endpoint ref, the violation report key.
    pub fqn: String,
    /// Declared one-hop latency bound, publish to take, ms, as the executor
    /// judges it at run time. 0 = not judged there: none declared, or the
    /// subscriber's link states clocks that are not comparable
    /// (`synced: false`), where every take counts as on time and the bound is
    /// judged statically only.
    pub max_latency_ms: u32,
    /// Declared outage bound, ms: the longest interval with no on-time take,
    /// from the subscription's creation. 0 = none.
    pub max_outage_ms: u32,
    /// The target's discovery allowance (`Meta::discovery_allowance_ms`), ms,
    /// added to the first outage interval only. 0 on a row with no outage
    /// bound, or when the target states none.
    pub discovery_allowance_ms: u32,
    /// The contract's `deadline` for this endpoint (its own
    /// `qos:` block, else the topic's), in the wire's milliseconds. 0 = none.
    /// The executor judges it only where the subscription's backend cannot.
    pub deadline_ms: u32,
    /// The subscriber states a `fault_reaction` (`on_violation`), which makes
    /// it a hazard's detector. An outage breach is reported either way (rlm
    /// 4.3: `max_outage` is a silence bound by definition); only a reacting
    /// subscriber's row is a hazard guard member (register K16). Read by the
    /// build only: the executor's row does not carry it.
    pub detector: bool,
}

/// Extract the publisher rate-monitor rows: every `pub_endpoints` entry
/// with `min_rate_hz`, joined to the topic whose wiring lists it as a
/// publisher. A contracted endpoint with NO owning topic in the wiring is
/// a model inconsistency — fail loud.
pub fn monitor_rows(model: &SystemModel) -> Result<Vec<MonitorRow>, ContractRowError> {
    monitor_rows_with_tick(model, None)
}

// GitHub #6791.
/// [`monitor_rows`] on a kernel whose tick is `tick_us` (the image's timing
/// profile's `tick_us`): a timer-produced rate's tolerance then includes the
/// tick, as the analysis charges it. [`monitor_rows`] is this with no tick
/// stated.
///
/// # Errors
///
/// As [`monitor_rows`].
pub fn monitor_rows_with_tick(
    model: &SystemModel,
    tick_us: Option<u64>,
) -> Result<Vec<MonitorRow>, ContractRowError> {
    use std::collections::BTreeMap;
    // fqn -> (min_rate_milli, max_latency_ms); node_paths may add
    // latency-only rows for endpoints without a rate contract.
    let mut by_fqn: BTreeMap<String, (u32, u32)> = BTreeMap::new();
    for (ep_ref, c) in &model.contracts.pub_endpoints {
        let Some(min) = c.min_rate_hz else { continue };
        by_fqn.insert(
            ep_ref.clone(),
            (
                (min * 1000.0).round().max(0.0).min(u32::MAX as f64) as u32,
                0,
            ),
        );
    }
    // phase-462 W3b -- a hazard's reaction is observed when its `safe_state`
    // publisher publishes, so that publisher needs a counter cell even when it
    // promises no rate: a count-only row (no rate, no latency) judges nothing
    // and gives the observer the count it reads.
    for (sink, _) in hazard_sinks(model) {
        by_fqn.entry(sink).or_insert((0, 0));
    }
    // phase-82 follow-up: a path may name a service CLIENT in its output
    // (the reaction walk follows that edge across the service). A call is
    // not a publisher: it has no rate promise and no owning topic, so it
    // gets no monitor row rather than tripping the owning-topic check below.
    let service_clients: std::collections::BTreeSet<&String> = model
        .structure
        .services
        .values()
        .flat_map(|s| s.client.iter())
        .collect();
    // phase10-B3 -- output fqn -> (route budget, trigger topic): the
    // tightest input-triggered path that names the output.
    // phase-503 W5 -- plus that path's supervision, when it states one.
    let mut routes: BTreeMap<String, (u32, String, Option<RouteSupervision>)> = BTreeMap::new();
    // W3b.5 — node-path budgets attach to the path's OUTPUT endpoints.
    for (path_ref, p) in &model.contracts.node_paths {
        let Some(lat) = p.max_latency_ms else {
            continue;
        };
        let lat = lat.round().max(0.0).min(u32::MAX as f64) as u32;
        if lat == 0 {
            continue;
        }
        if p.output.is_empty() {
            return Err(ContractRowError(format!(
                "SystemModel: node path '{path_ref}' declares max_latency_ms but \
                 lists no output endpoint — inconsistent model"
            )));
        }
        // phase10-B3 -- an input-triggered path is a route from the take of
        // its input to its output. A path with several inputs is judged from
        // its first, the one the contract names first.
        let trigger_topic = p.input.first().and_then(|input| {
            model
                .structure
                .topics
                .iter()
                .find(|(_, w)| w.subscribers.iter().any(|s| s == input))
                .map(|(t, _)| t.clone())
        });
        // phase-503 W5 -- `supervise:` on the path's `max_latency` (phase 93):
        // the deadline, the reaction path id and the mechanism the route row
        // carries to the executor.
        let supervision = route_supervision_of(path_ref, p)?;
        for out in &p.output {
            if service_clients.contains(out) {
                continue;
            }
            let e = by_fqn.entry(out.clone()).or_insert((0, 0));
            e.1 = e.1.max(lat);
            if let Some(topic) = &trigger_topic {
                let r =
                    routes
                        .entry(out.clone())
                        .or_insert((lat, topic.clone(), supervision.clone()));
                if lat < r.0 {
                    *r = (lat, topic.clone(), supervision.clone());
                }
            } else if supervision.is_some() {
                return Err(ContractRowError(format!(
                    "SystemModel: node path '{path_ref}' is supervised but its trigger \
                     input is on no topic in structure.topics -- no route to supervise"
                )));
            }
        }
    }
    let mut rows = Vec::new();
    let mut sup: BTreeMap<String, RouteSupervision> = BTreeMap::new();
    for (ep_ref, (min_milli, lat_ms)) in by_fqn {
        let topic = model
            .structure
            .topics
            .iter()
            .find(|(_, w)| w.publishers.iter().any(|p| p == &ep_ref))
            .map(|(t, _)| t.clone());
        let Some(topic) = topic else {
            return Err(ContractRowError(format!(
                "SystemModel: contracted publisher '{ep_ref}' has no \
                 owning topic in structure.topics — inconsistent model"
            )));
        };
        let (route_max_latency_ms, route_trigger, supervision) =
            routes.remove(&ep_ref).unwrap_or_default();
        if let Some(s) = supervision {
            sup.insert(ep_ref.clone(), s);
        }
        let (min_rate_tolerance_us, min_rate_note) = if min_milli > 0 {
            rate_tolerance_us(model, &ep_ref, tick_us)
        } else {
            (None, None)
        };
        rows.push(MonitorRow {
            topic,
            fqn: ep_ref,
            min_rate_hz_milli: min_milli,
            min_rate_tolerance_us,
            min_rate_note,
            max_latency_ms: lat_ms,
            route_trigger,
            route_max_latency_ms,
            route_deadline_ms: 0,
            reaction: String::new(),
            reaction_id: 0,
            mechanism: 0,
        });
    }
    apply_route_supervision(&mut rows, &sup)?;
    // phase-462 W3c -- renumber in the MODEL's id space, which hazards share.
    let ids = model_reaction_ids(model);
    for r in rows.iter_mut() {
        r.reaction_id = ids
            .iter()
            .find(|(_, name)| *name == r.reaction)
            .map_or(0, |(id, _)| *id);
    }
    Ok(rows)
}

/// W3b.5 — extract the subscriber rows: every `sub_endpoints` entry with
/// `max_latency_ms` or `max_outage_ms`, joined to the topic whose wiring
/// lists it as a subscriber. Orphans fail loud (same rule as the publisher
/// join).
///
/// And every one whose contract states a `deadline`, so a
/// backend that cannot judge it hands it to the outage rule rather than
/// refusing it at boot.
pub fn age_rows(model: &SystemModel) -> Result<Vec<AgeRow>, ContractRowError> {
    let mut rows = Vec::new();
    let allowance = model
        .meta
        .discovery_allowance_ms
        .map_or(0, contract_ms_to_row);
    for (ep_ref, c) in &model.contracts.sub_endpoints {
        let deadline = contract_deadline_ms(model, ep_ref, c);
        if c.max_latency_ms.is_none() && c.max_outage_ms.is_none() && deadline == 0 {
            continue;
        }
        let what = if c.max_outage_ms.is_some() {
            "max_outage_ms"
        } else if c.max_latency_ms.is_some() {
            "max_latency_ms"
        } else {
            "deadline"
        };
        let topic = model
            .structure
            .topics
            .iter()
            .find(|(_, w)| w.subscribers.iter().any(|p| p == ep_ref))
            .map(|(t, _)| t.clone());
        let Some(topic) = topic else {
            return Err(ContractRowError(format!(
                "SystemModel: contracted subscriber '{ep_ref}' ({what}) has no \
                 owning topic in structure.topics — inconsistent model"
            )));
        };
        let max_outage_ms = c.max_outage_ms.map_or(0, contract_ms_to_row);
        let max_latency_ms = if latency_judged_at_run_time(model, ep_ref, c)? {
            c.max_latency_ms.map_or(0, contract_ms_to_row)
        } else {
            0
        };
        // A row left with nothing to judge at run time (only a latency bound,
        // over a link whose clocks are not synced, and no deadline) would take
        // a slot of the executor's monitor table and never fire. Its bound is
        // still the static check's; the image bakes nothing for it.
        if max_latency_ms == 0 && max_outage_ms == 0 && deadline == 0 {
            continue;
        }
        rows.push(AgeRow {
            topic,
            fqn: ep_ref.clone(),
            max_latency_ms,
            max_outage_ms,
            discovery_allowance_ms: if max_outage_ms == 0 { 0 } else { allowance },
            deadline_ms: deadline,
            detector: c.on_violation.is_some(),
        });
    }
    rows.sort_by(|a, b| a.fqn.cmp(&b.fqn));
    Ok(rows)
}

/// A contract duration in ms as a row's `u32` ms: rounded, and never 0, since
/// 0 is the row's "none".
fn contract_ms_to_row(ms: f64) -> u32 {
    ms.round().max(1.0).min(u32::MAX as f64) as u32
}

/// Whether a subscriber's `max_latency` can be judged at run time: publish
/// and take must be on comparable clocks (rlm 4.3 `sub.max_latency`). A
/// subscriber whose hop names a link whose clocks are not synced is judged
/// statically only; one with no link is on the image's own clocks, and the
/// executor judges it wherever its epoch source reads the stamp's clock.
///
/// A link name `contracts.links` does not state is refused, never read as
/// "not synced": that default would silently drop the run-time latency
/// check for a typo.
fn latency_judged_at_run_time(
    model: &SystemModel,
    ep_ref: &str,
    c: &ros_launch_manifest_model::SubContract,
) -> Result<bool, ContractRowError> {
    match &c.link {
        None => Ok(true),
        Some(link) => match model.contracts.links.get(link) {
            Some(l) => Ok(l.synced),
            None => Err(ContractRowError(format!(
                "SystemModel: contracted subscriber '{ep_ref}' names link '{link}', \
                 which contracts.links does not state — name a link the contract \
                 declares under `links:`, or drop `link:` for a hop on this image's \
                 own clocks"
            ))),
        },
    }
}

/// phase-462 W5b -- a subscriber's contract `deadline` in the wire's
/// milliseconds: the endpoint's own `qos:` statement, else its topic's (the
/// same fact one level up, as `qos_agreement` reads it), converted by the
/// rule the runtime uses. 0 when neither states one.
fn contract_deadline_ms(
    model: &SystemModel,
    ep_ref: &str,
    c: &ros_launch_manifest_model::SubContract,
) -> u32 {
    let own = c.qos.as_ref().and_then(|q| q.deadline_ms);
    let topic = || {
        model
            .structure
            .topics
            .iter()
            .find(|(_, w)| w.subscribers.iter().any(|p| p == ep_ref))
            .and_then(|(t, _)| model.contracts.topics.get(t))
            .and_then(|t| t.qos.as_ref())
            .and_then(|q| q.deadline_ms)
    };
    own.or_else(topic)
        .and_then(crate::qos_override::contract_ms_to_wire_ms)
        .unwrap_or(0)
}

/// The safe state a hazard's reaction commands. A reaction that is a node
/// path states it there; a reaction that is a scope path -- the shape
/// play_launch resolves every contract to -- has none of its own: the safe
/// state is on the node path whose `emits` publishes one of the scope path's
/// outputs (the node at the reaction's sink). When several do, the one with
/// the largest settle, so the hazard is charged the slowest. Reading only
/// the reaction path's own left `settle_ms` 0 and the hazard with no sink
/// for every resolved model (play_launch phase 91 E10's test found it).
pub(crate) fn reaction_safe_state<'m>(
    model: &'m SystemModel,
    r: &crate::ftti_budget::ResolvedReaction<'m>,
) -> Option<&'m ros_launch_manifest_model::SafeStateContract> {
    if let Some(ss) = &r.path.safe_state {
        return Some(ss);
    }
    if !model.contracts.event_chains.contains_key(r.key) {
        return None;
    }
    model
        .contracts
        .node_paths
        .values()
        .filter_map(|p| p.safe_state.as_ref())
        .filter(|ss| {
            r.path.output.iter().any(|t| {
                model
                    .structure
                    .topics
                    .get(t)
                    .is_some_and(|w| w.publishers.contains(&ss.emits))
            })
        })
        .max_by(|a, b| {
            a.settle_ms
                .unwrap_or(0.0)
                .total_cmp(&b.settle_ms.unwrap_or(0.0))
                .then_with(|| b.emits.cmp(&a.emits))
        })
}

/// phase-462 W3b -- every hazard's `safe_state` publisher in this model, with
/// its `settle_ms` (0 when none), keyed by endpoint ref; the safe state is
/// [`reaction_safe_state`]'s. A
/// hazard whose reaction does not resolve is skipped here: that refusal is
/// [`crate::ftti_budget`]'s, raised on both bake roads before anything bakes.
fn hazard_sinks(model: &SystemModel) -> std::collections::BTreeMap<String, u32> {
    let mut out = std::collections::BTreeMap::new();
    for (key, h) in &model.contracts.hazards {
        let Ok(Some(r)) = crate::ftti_budget::reaction_path(model, key, h) else {
            continue;
        };
        if let Some(ss) = reaction_safe_state(model, &r) {
            let settle = ss
                .settle_ms
                .unwrap_or(0.0)
                .round()
                .max(0.0)
                .min(u32::MAX as f64) as u32;
            out.insert(ss.emits.clone(), settle);
        }
    }
    out
}

/// One guard member, as a row of THIS table set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum MonitorMemberRow {
    /// Index into the age rows.
    Age(usize),
    /// Index into the rate/latency rows.
    Rate(usize),
}

/// One guard of a [`HazardRow`].
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct HazardMonitorRow {
    /// Faults only when every member has.
    pub all_of: bool,
    /// The members, each a row of this table set.
    pub members: Vec<MonitorMemberRow>,
}

/// One contracted hazard, lowered onto one executor's
/// monitor tables (the observer reads those rows' verdicts).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct HazardRow {
    /// `contracts.hazards` key.
    pub key: String,
    /// `ftti_ms`, rounded; 0 = none declared.
    pub ftti_ms: u32,
    /// The reacting path's `safe_state.settle_ms`; 0 = none.
    pub settle_ms: u32,
    /// The monitors, members resolved to rows.
    pub monitors: Vec<HazardMonitorRow>,
    /// Rate-row index of the `safe_state` publisher, when this table set has it.
    pub sink: Option<usize>,
    /// The id the reaction hook receives on `hazard-detected`
    /// ([`model_reaction_ids`]), or 0 when the reacting path states no
    /// `safe_state`: then there is no safe-state entry to start.
    pub reaction_id: u16,
    /// The hazard's ladder, top
    /// rung first ([`hazard_rungs`]). Empty: no rung route is monitored.
    pub rungs: Vec<HazardRungRow>,
    /// rlm v0.3.13 -- the safety requirement the hazard traces to
    /// (`contracts.hazards.<h>.requirement`), as `id` or `id (source)`; empty
    /// when the contract states none. Carried into the baked table as a
    /// comment beside the hazard, so a `hazard-*` report (keyed by
    /// [`Self::key`]) can be traced to the requirement without the model.
    /// The executor's report itself is unchanged.
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub requirement: String,
}

/// rlm v0.3.13 -- `requirement`'s text as the bake carries it: `id`, or
/// `id (source)`; empty for none.
#[must_use]
pub fn requirement_text(h: &ros_launch_manifest_model::HazardContract) -> String {
    match &h.requirement {
        None => String::new(),
        Some(r) => match r.source.as_deref() {
            Some(src) if !src.is_empty() => format!("{} ({src})", r.id),
            _ => r.id.clone(),
        },
    }
}

/// One rung of a hazard's ladder, lowered onto an
/// executor's tables.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct HazardRungRow {
    /// The rung's name (`contracts.hazards.<h>.degradation_levels[].level`,
    /// `rungs[].rung` before rlm v0.3.3): for comments, and the
    /// level `hazard-level-runtime` names when the ladder is on this rung.
    pub name: String,
    /// The baked mode id of the mode the rung is ([`crate::mode_variants::mode_ids`]);
    /// `None` when the rung is not a mode (a single-path reaction).
    pub mode: Option<u16>,
    /// Rate-row index of a publisher on one of the rung's `output` topics, when
    /// this table set has one.
    pub row: Option<usize>,
    /// The rung's `route_ms`, rounded UP; 0 when play_launch charged none.
    pub route_ms: u32,
    /// 0 rung, 1 window, 2 floor (rlm `LevelRole`: level, dwell, mrc; the executor's
    /// `RUNG_ROLE_*`).
    pub role: u8,
    /// The guard members (of this hazard's lowered monitors) that belong to the
    /// rung's `starts_at` node: the route clock starts at their detection.
    /// Empty when `starts_at` is not one of the guard's detectors here.
    pub starts_at: Vec<MonitorMemberRow>,
}

/// The node FQN of an endpoint ref (`<node FQN>/<endpoint>`).
fn endpoint_node(fqn: &str) -> &str {
    fqn.rsplit_once('/').map_or("", |(n, _)| n)
}

/// The hazard's ladder as rows of this table set:
/// every rung the model lists (top first; a rung the fault removes is not
/// listed), each with the mode it is, the row that observes its output, its
/// route and the guard members that are its `starts_at` node's detectors.
///
/// The executor judges the ACTIVE rung: the top one, or the one whose mode it
/// is in when the fault comes or falls to while the fault holds.
pub fn hazard_rungs(
    model: &SystemModel,
    key: &str,
    h: &ros_launch_manifest_model::HazardContract,
    monitors: &[HazardMonitorRow],
    rows: &[MonitorRow],
    ages: &[AgeRow],
) -> Vec<HazardRungRow> {
    use ros_launch_manifest_model::LevelRole;
    let ids = crate::mode_variants::mode_ids(model);
    let scope = key.rsplit_once('/').map_or("", |(s, _)| s);
    h.degradation_levels
        .iter()
        .map(|r| {
            let scoped = format!("{scope}/{}", r.level);
            let mode = ids
                .iter()
                .find(|(name, _)| *name == scoped || *name == r.level)
                .map(|(_, id)| *id);
            let row = rows.iter().position(|m| r.output.contains(&m.topic));
            let route_ms = r
                .route_ms
                .filter(|v| v.is_finite() && *v > 0.0)
                .map_or(0, |v| v.ceil().min(u32::MAX as f64) as u32);
            let role = match r.role {
                LevelRole::Level => 0,
                LevelRole::Dwell => 1,
                LevelRole::Mrc => 2,
            };
            let mut starts_at: Vec<MonitorMemberRow> = Vec::new();
            if let Some(node) = r.starts_at.as_deref() {
                for m in monitors.iter().flat_map(|g| &g.members) {
                    let fqn = match m {
                        MonitorMemberRow::Age(i) => ages.get(*i).map(|a| a.fqn.as_str()),
                        MonitorMemberRow::Rate(i) => rows.get(*i).map(|r| r.fqn.as_str()),
                    };
                    if fqn.is_some_and(|f| endpoint_node(f) == node) && !starts_at.contains(m) {
                        starts_at.push(*m);
                    }
                }
            }
            HazardRungRow {
                name: r.level.clone(),
                mode,
                row,
                route_ms,
                role,
                starts_at,
            }
        })
        .collect()
}

/// The rows of `rows`/`ages` that detect a fault on `topic`: every age row on
/// it whose subscriber reacts (`silence-runtime`).
///
/// A publisher's `min_rate` is never a hazard's detector, and neither is a
/// subscriber's age bound without a `fault_reaction` (rlm contract-semantics
/// 4.3, register K16), so no rate row and no non-reacting age row is a member.
fn topic_members(topic: &str, _rows: &[MonitorRow], ages: &[AgeRow]) -> Vec<MonitorMemberRow> {
    ages.iter()
        .enumerate()
        // A deadline-only row detects nothing the build can count on: it
        // judges only where the backend cannot, which is a run-time fact.
        .filter(|(_, a)| a.topic == topic && a.max_outage_ms > 0 && a.detector)
        .map(|(i, _)| MonitorMemberRow::Age(i))
        .collect()
}

/// The endpoints the MODEL contracts a detector on for `topic`, on whichever
/// board or tier: subscribers with a `max_outage_ms` and a `fault_reaction`
/// (K16).
fn topic_detectors_in_model(model: &SystemModel, topic: &str) -> Vec<String> {
    let Some(w) = model.structure.topics.get(topic) else {
        return Vec::new();
    };
    w.subscribers
        .iter()
        .filter(|s| {
            model
                .contracts
                .sub_endpoints
                .get(*s)
                .is_some_and(|c| c.max_outage_ms.is_some() && c.on_violation.is_some())
        })
        .cloned()
        .collect()
}

/// The hazards this table set observes, as rows indexing it.
///
/// `rows` / `ages` are the tables ONE executor installs (already sliced to the
/// nodes it runs). A hazard is lowered here only when every guard topic the
/// model monitors at all is monitored by THIS set, so one executor sees the
/// whole hazard and no hazard is observed twice by two executors that each see
/// part of it. A guard topic nothing monitors anywhere is left out (no
/// executor could see it, which `ftti_budget` reports as unobserved); for an
/// `all_of` guard that leaves the guard unable to fault, so it is dropped.
/// A hazard left with no guard is not lowered.
///
/// The rows a guard can name are omission evidence: an age row's
/// silence lease and a rate row's short window both say "nothing arrived",
/// never "what arrived says the fault". A hazard whose `on:` names no class
/// they detect (`reported` alone, a value fault such as a `when:` predicate,
/// or `late`) is therefore not lowered: observed through the silence row it
/// would be DETECTED whenever the guard went quiet, which is another hazard's
/// fault, and never when its own fault came. `ftti_budget` already reports
/// such a hazard's classes as unobserved on the image.
pub fn hazard_rows(model: &SystemModel, rows: &[MonitorRow], ages: &[AgeRow]) -> Vec<HazardRow> {
    let sinks = hazard_sinks(model);
    let ids = model_reaction_ids(model);
    let mut out = Vec::new();
    'hazard: for (key, h) in &model.contracts.hazards {
        if !silence_observes(h) {
            continue;
        }
        let mut monitors = Vec::new();
        for g in &h.monitors {
            let mut members = Vec::new();
            let mut whole = true;
            for topic in &g.members {
                let in_model = topic_detectors_in_model(model, topic);
                let held = |fqn: &String| {
                    ages.iter().any(|a| &a.fqn == fqn) || rows.iter().any(|r| &r.fqn == fqn)
                };
                if !in_model.iter().all(held) {
                    // Monitored, at least in part, by another executor's table.
                    continue 'hazard;
                }
                let here = topic_members(topic, rows, ages);
                if here.is_empty() {
                    // Nothing anywhere watches this topic.
                    whole = false;
                    continue;
                }
                if g.all_of {
                    // One detector per member keeps "every member faulted"
                    // meaning every TOPIC; the age row is the faster one.
                    members.push(here[0]);
                } else {
                    members.extend(here);
                }
            }
            if members.is_empty() || (g.all_of && !whole) {
                continue;
            }
            monitors.push(HazardMonitorRow {
                all_of: g.all_of,
                members,
            });
        }
        if monitors.is_empty() {
            continue;
        }
        let reaction = crate::ftti_budget::reaction_path(model, key, h)
            .ok()
            .flatten();
        let safe_state = reaction
            .as_ref()
            .and_then(|r| reaction_safe_state(model, r));
        let emits = safe_state.map(|s| s.emits.as_str());
        let reaction_id = reaction
            .filter(|_| safe_state.is_some())
            .and_then(|r| ids.iter().find(|(_, name)| name == r.key))
            .map_or(0, |(id, _)| *id);
        let rungs = hazard_rungs(model, key, h, &monitors, rows, ages);
        out.push(HazardRow {
            key: key.clone(),
            ftti_ms: h
                .ftti_ms
                .map_or(0, |v| v.round().max(0.0).min(u32::MAX as f64) as u32),
            settle_ms: emits.and_then(|e| sinks.get(e).copied()).unwrap_or(0),
            monitors,
            sink: emits.and_then(|e| rows.iter().position(|r| r.fqn == e)),
            reaction_id,
            rungs,
            requirement: requirement_text(h),
        });
    }
    out
}

/// issue 2214 -- whether the omission evidence the guard rows carry can
/// detect `h`'s fault: its `on:` is empty (every class) or names `omission`
/// or `loss`.
fn silence_observes(h: &ros_launch_manifest_model::HazardContract) -> bool {
    use ros_launch_manifest_model::FaultKind;
    h.on.is_empty()
        || h.on
            .iter()
            .any(|k| matches!(k, FaultKind::Omission | FaultKind::Loss))
}

/// A guard member as the Rust literal the baked table names.
fn member_ref(m: &MonitorMemberRow) -> String {
    match m {
        MonitorMemberRow::Age(r) => format!("HazardMonitorRef::Age({r}u16)"),
        MonitorMemberRow::Rate(r) => format!("HazardMonitorRef::Rate({r}u16)"),
    }
}

/// phase-462 W3b -- the baked hazard table, as Rust: one `HazardCell` static
/// per row, the guard member slices, `NROS_HAZARDS`, and nothing when there
/// are no rows. Appended to the monitor include by
/// [`render_monitor_rs_full`].
fn render_hazards_rs(hazards: &[HazardRow], paths: RenderPaths) -> String {
    let mut out = String::new();
    if hazards.is_empty() {
        out.push_str(&format!(
            "pub static NROS_HAZARDS: &[{m}::HazardSpec] = &[];\n",
            m = paths.monitor
        ));
        return out;
    }
    out.push_str(&format!(
        "use {m}::{{HazardMonitorRef, HazardMonitorSpec, HazardCell, HazardSpec}};\n\n",
        m = paths.monitor
    ));
    for (i, h) in hazards.iter().enumerate() {
        out.push_str(&format!(
            "static NROS_HAZARD_CELL_{i}: HazardCell = HazardCell::new();\n"
        ));
        out.push_str(&format!(
            "const NROS_HAZARD_MONITORS_{i}: &[HazardMonitorSpec] = &[\n"
        ));
        for g in &h.monitors {
            let members: Vec<String> = g.members.iter().map(member_ref).collect();
            out.push_str(&format!(
                "    HazardMonitorSpec {{ all_of: {a}, members: &[{m}] }},\n",
                a = g.all_of,
                m = members.join(", ")
            ));
        }
        out.push_str("];\n");
    }
    out.push_str("\npub static NROS_HAZARDS: &[HazardSpec] = &[\n");
    for (i, h) in hazards.iter().enumerate() {
        let sink = match h.sink {
            Some(r) => format!("{r}u16"),
            None => format!("{m}::NO_SINK", m = paths.monitor),
        };
        let rungs: Vec<String> = h
            .rungs
            .iter()
            .map(|r| {
                let mode = match r.mode {
                    Some(id) => format!("{id}u16"),
                    None => format!("{m}::NO_MODE", m = paths.monitor),
                };
                let row = match r.row {
                    Some(i) => format!("{i}u16"),
                    None => format!("{m}::NO_SINK", m = paths.monitor),
                };
                let starts_at: Vec<String> = r.starts_at.iter().map(member_ref).collect();
                format!(
                    "{m}::RungSpec {{ mode: {mode}, output_row: {row}, route_ms: {rt}u32, \
                     role: {role}u8, level: {lv:?}, starts_at: &[{sa}] }}",
                    m = paths.monitor,
                    rt = r.route_ms,
                    role = r.role,
                    lv = r.name,
                    sa = starts_at.join(", "),
                )
            })
            .collect();
        if !h.requirement.is_empty() {
            out.push_str(&format!(
                "    // requirement: {}\n",
                h.requirement.replace(['\n', '\r'], " ")
            ));
        }
        out.push_str(&format!(
            "    HazardSpec {{ key: {k:?}, ftti_ms: {f}u32, settle_ms: {st}u32, \
             monitors: NROS_HAZARD_MONITORS_{i}, sink: {sink}, reaction_id: {ri}u16, \
             rungs: &[{rungs}], cell: &NROS_HAZARD_CELL_{i} }},\n",
            k = h.key,
            f = h.ftti_ms,
            st = h.settle_ms,
            ri = h.reaction_id,
            rungs = rungs.join(", "),
        ));
    }
    out.push_str("];\n");
    out
}

/// Render the baked Rust monitor-table include
/// (`nros-system/system_monitors.rs`): one `PubMonitorCell` static per
/// contracted publisher + the `MONITORS` spec table + an installer the
/// generated entry calls before entity creation. Empty rows → an empty
/// table (DCE'd — the zero-cost gate).
pub fn render_monitor_rs(rows: &[MonitorRow], ages: &[AgeRow]) -> String {
    render_monitor_rs_at(rows, ages, RenderPaths::NROS_NODE)
}

/// [`render_monitor_rs`] with the type paths stated.
pub fn render_monitor_rs_at(rows: &[MonitorRow], ages: &[AgeRow], paths: RenderPaths) -> String {
    render_monitor_rs_full(rows, ages, &[], paths)
}

/// [`render_monitor_rs_at`] plus the hazard table: the installer
/// also calls `set_hazard_table(NROS_HAZARDS)`, after the two monitor tables
/// whose rows the hazards index.
pub fn render_monitor_rs_full(
    rows: &[MonitorRow],
    ages: &[AgeRow],
    hazards: &[HazardRow],
    paths: RenderPaths,
) -> String {
    let mut out = String::new();
    // RFC-0052 W3b.4/.5, phase-296 N1.
    out.push_str(
        "// GENERATED by `nros dev codegen system --model`.\n\
         // One PubMonitorCell per contracted publisher (+ one SubMonitorCell per age\n\
         // contract) + the executor monitor tables. Include from the entry; call\n\
         // `nros_install_monitors(&mut executor)` BEFORE entity creation (node-side\n\
         // attachment is auto-seeded from the executor at create_node).\n",
    );
    out.push_str(&format!(
        "use {m}::{{AgeMonitorSpec, MonitorSpec, PubMonitorCell, SubMonitorCell}};\n\n",
        m = paths.monitor
    ));
    for (i, _r) in rows.iter().enumerate() {
        out.push_str(&format!(
            "static NROS_MONITOR_CELL_{i}: PubMonitorCell = PubMonitorCell::new();\n"
        ));
    }
    for (i, _r) in ages.iter().enumerate() {
        out.push_str(&format!(
            "static NROS_AGE_CELL_{i}: SubMonitorCell = SubMonitorCell::new();\n"
        ));
    }
    out.push('\n');
    out.push_str(&render_spec_tables(
        rows,
        ages,
        "NROS_MONITORS",
        "NROS_AGE_MONITORS",
    ));
    // phase-496 W1 (issue 1471) -- the executor watches at most
    // `MAX_MONITORS` / `MAX_AGE_MONITORS` rows, and the spin loop inspects only
    // that many. A table past either is a COMPILE error here that names the
    // knob, never a table that boots with its tail unwatched. Both knobs derive
    // from these same row counts, so this fires only when a stated value is
    // below the contract. An empty table cannot overflow and gets no assert
    // (`0 <= N` is clippy's deny-level `absurd_extreme_comparisons`).
    for (n, bound, knob, what) in [
        (
            rows.len(),
            "MAX_MONITORS",
            "NROS_EXECUTOR_MAX_MONITORS",
            "rate/latency",
        ),
        (
            ages.len(),
            "MAX_AGE_MONITORS",
            "NROS_EXECUTOR_MAX_AGE_MONITORS",
            "age",
        ),
    ] {
        if n == 0 {
            continue;
        }
        out.push_str(&format!(
            "const _: () = assert!(\n    {n} <= {m}::{bound},\n    \
             \"this contract bakes {n} {what} monitor rows, more than the executor watches: \
             raise {knob} (it derives from the contract when nothing states it)\"\n);\n",
            m = paths.monitor
        ));
    }
    out.push('\n');
    if hazards.is_empty() {
        out.push_str(
            &format!(
                "pub fn nros_install_monitors(executor: &mut {e}<'_>) {{\n    executor.set_monitor_table(NROS_MONITORS);\n    executor.set_age_table(NROS_AGE_MONITORS);\n}}\n",
                e = paths.executor
            ),
        );
        return out;
    }
    out.push_str(&render_hazards_rs(hazards, paths));
    out.push('\n');
    out.push_str(
        &format!(
            "pub fn nros_install_monitors(executor: &mut {e}<'_>) {{\n    executor.set_monitor_table(NROS_MONITORS);\n    executor.set_age_table(NROS_AGE_MONITORS);\n    executor.set_hazard_table(NROS_HAZARDS);\n}}\n",
            e = paths.executor
        ),
    );
    out
}

/// The two `pub static` spec tables over `rows` / `ages`, naming the cells
/// [`render_monitor_rs_full`] declares (`NROS_MONITOR_CELL_<i>` /
/// `NROS_AGE_CELL_<i>`, by row index). One spelling, so a phase-462 W4 mode
/// variant ([`crate::mode_variants`]) is the base's text with its numbers.
pub(crate) fn render_spec_tables(
    rows: &[MonitorRow],
    ages: &[AgeRow],
    monitors_name: &str,
    ages_name: &str,
) -> String {
    let mut out = format!("pub static {monitors_name}: &[MonitorSpec] = &[\n");
    for (i, r) in rows.iter().enumerate() {
        out.push_str(&format!(
            "    MonitorSpec {{ topic: {t:?}, fqn: {f:?}, min_rate_hz_milli: {m}u32, \
             min_rate_tolerance_us: {tol}, max_latency_ms: {l}u32, route_trigger: {rt:?}, route_max_latency_ms: {rl}u32, \
             route_deadline_ms: {rd}u32, reaction_id: {ri}u16, mechanism: {mc}u8, \
             cell: &NROS_MONITOR_CELL_{i} }},\n",
            t = r.topic,
            f = r.fqn,
            m = r.min_rate_hz_milli,
            tol = match r.min_rate_tolerance_us {
                Some(us) => format!("Some({us}u32)"),
                None => "None".to_string(),
            },
            l = r.max_latency_ms,
            rt = r.route_trigger,
            rl = r.route_max_latency_ms,
            rd = r.route_deadline_ms,
            ri = r.reaction_id,
            mc = r.mechanism,
        ));
    }
    out.push_str("];\n\n");
    out.push_str(&format!("pub static {ages_name}: &[AgeMonitorSpec] = &[\n"));
    for (i, r) in ages.iter().enumerate() {
        out.push_str(&format!(
            "    AgeMonitorSpec {{ topic: {t:?}, fqn: {f:?}, max_latency_ms: {l}u32, \
             max_outage_ms: {o}u32, discovery_allowance_ms: {da}u32, \
             deadline_ms: {d}u32, cell: &NROS_AGE_CELL_{i} }},\n",
            t = r.topic,
            f = r.fqn,
            l = r.max_latency_ms,
            o = r.max_outage_ms,
            da = r.discovery_allowance_ms,
            d = r.deadline_ms,
        ));
    }
    out.push_str("];\n\n");
    out
}

/// Where the rendered Rust names the monitor types and the executor.
///
/// The CLI bake writes a file the entry `include!`s with `nros-node` in scope
/// ([`RenderPaths::NROS_NODE`]); the `nros::main!` expansion reaches only the
/// `nros` umbrella ([`RenderPaths::NROS`]). The text is otherwise identical,
/// which is the point: one renderer, two roots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderPaths {
    /// Path of the module holding `MonitorSpec`, `AgeMonitorSpec`, the two
    /// cells and `MAX_MONITORS` / `MAX_AGE_MONITORS`.
    pub monitor: &'static str,
    /// Path of the `Executor` type.
    pub executor: &'static str,
    /// Path of the module holding the E2E companion table
    /// (`CompanionTable`, `CompanionTopic`, `ENABLED`, `set_companion_table`).
    pub companion: &'static str,
    /// Path of the module holding the deadline-released reactions table
    /// (`QosDeadlineTable`, `QosDeadlineRow`, `set_qos_deadline_table`).
    // GitHub #7573.
    pub qos_deadline: &'static str,
}

impl RenderPaths {
    /// `nros-node`'s own paths — the baked `system_monitors.rs`.
    pub const NROS_NODE: Self = Self {
        monitor: "::nros_node::executor::monitor",
        executor: "::nros_node::executor::Executor",
        companion: "::nros_node::companion",
        qos_deadline: "::nros_node::qos_deadline",
    };
    /// The `nros` umbrella's re-exports — the `nros::main!` expansion.
    pub const NROS: Self = Self {
        monitor: "::nros::monitor",
        executor: "::nros::Executor",
        companion: "::nros::companion",
        qos_deadline: "::nros::qos_deadline",
    };
}

/// The endpoint ref's node half (`/ns/node/endpoint` -> `/ns/node`), the key a
/// per-executor slice keeps a row by. ONE spelling — the C/C++ lowering and the
/// `nros::main!` tier slice both ask it.
#[must_use]
pub fn row_node_fqn(endpoint_ref: &str) -> &str {
    endpoint_ref
        .rsplit_once('/')
        .map(|(node, _)| node)
        .unwrap_or("")
}

#[cfg(test)]
mod route_supervision_tests {
    use super::*;
    use std::collections::BTreeMap;

    fn row(fqn: &str, route_ms: u32) -> MonitorRow {
        MonitorRow {
            topic: format!("{fqn}_topic"),
            fqn: fqn.into(),
            min_rate_hz_milli: 0,
            min_rate_tolerance_us: None,
            min_rate_note: None,
            max_latency_ms: 0,
            route_trigger: if route_ms > 0 {
                "/in".into()
            } else {
                String::new()
            },
            route_max_latency_ms: route_ms,
            route_deadline_ms: 0,
            reaction: String::new(),
            reaction_id: 0,
            mechanism: 0,
        }
    }

    fn sup(deadline_ms: u32, reaction: &str, mechanism: &str) -> RouteSupervision {
        RouteSupervision {
            deadline_ms,
            reaction: reaction.into(),
            mechanism: mechanism_code(mechanism).expect("a mechanism"),
        }
    }

    /// phase-503 -- supervision lands on the route rows by output, reaction
    /// ids number the distinct reactions in sorted order from 1, and a row
    /// with no supervision stays as it was.
    #[test]
    fn supervision_attaches_and_numbers_reactions() {
        let mut rows = vec![row("/h/a", 149), row("/h/b", 149), row("/h/c", 149)];
        let mut s = BTreeMap::new();
        s.insert("/h/a".to_string(), sup(149, "/h/stop_now", "timer"));
        s.insert("/h/b".to_string(), sup(200, "/h/comfortable", "executor"));
        apply_route_supervision(&mut rows, &s).expect("applied");
        assert_eq!(
            reaction_ids(&rows),
            [
                (1, "/h/comfortable".to_string()),
                (2, "/h/stop_now".to_string())
            ]
        );
        assert_eq!(
            (
                rows[0].route_deadline_ms,
                rows[0].reaction_id,
                rows[0].mechanism
            ),
            (149, 2, MECHANISM_TIMER)
        );
        assert_eq!(
            (
                rows[1].route_deadline_ms,
                rows[1].reaction_id,
                rows[1].mechanism
            ),
            (200, 1, MECHANISM_EXECUTOR)
        );
        assert_eq!(rows[2], row("/h/c", 149), "unsupervised: unchanged");
        assert_eq!(mechanism_code("watchdog"), None);
    }

    /// A supervision for an output with no route row has nothing to watch.
    #[test]
    fn supervision_without_a_route_is_refused() {
        let mut rows = vec![row("/h/a", 0)];
        let mut s = BTreeMap::new();
        s.insert("/h/a".to_string(), sup(149, "/h/stop_now", "timer"));
        let err = apply_route_supervision(&mut rows, &s)
            .unwrap_err()
            .to_string();
        assert!(err.contains("/h/a"), "{err}");
    }

    /// An unsupervised row serialises exactly as it did before the fields.
    #[test]
    fn unsupervised_row_serialises_unchanged() {
        let json = serde_json::to_string(&row("/h/a", 149)).expect("json");
        assert!(!json.contains("route_deadline_ms"), "{json}");
        assert!(!json.contains("reaction"), "{json}");
        assert!(!json.contains("mechanism"), "{json}");
    }
}

#[cfg(test)]
mod hazard_row_tests {
    use super::*;
    use crate::ftti_budget::tests::{AGE_100, AGE_100_NO_REACTION, HAZARD, model_yaml, parse};

    /// The handler's stop path states a `safe_state` on `/handler/stop`.
    const SAFE_STATE: &str = "      safe_state:\n        emits: /handler/stop\n        \
                              settle_ms: 30.0\n";

    fn lowered(age: &str, hazard: &str) -> (Vec<MonitorRow>, Vec<AgeRow>, Vec<HazardRow>) {
        let m = parse(&model_yaml(age, SAFE_STATE, hazard, ""));
        let rows = monitor_rows(&m).expect("rows");
        let ages = age_rows(&m).expect("ages");
        let hz = hazard_rows(&m, &rows, &ages);
        (rows, ages, hz)
    }

    /// rlm v0.3.13 -- a hazard's `requirement` reaches the baked table as a
    /// comment beside its `HazardSpec`, and a hazard with none bakes exactly
    /// the text it baked before (the negative control).
    #[test]
    fn a_requirement_is_carried_beside_its_hazard() {
        let base = format!("{HAZARD}      ftti_ms: 500.0\n");
        let traced =
            format!("{base}      requirement:\n        id: SR-12\n        source: hara.xlsx\n");
        let (rows, ages, hz) = lowered(AGE_100, &traced);
        assert_eq!(hz[0].requirement, "SR-12 (hara.xlsx)");
        let rs = render_monitor_rs_full(&rows, &ages, &hz, RenderPaths::NROS_NODE);
        assert!(
            rs.contains("    // requirement: SR-12 (hara.xlsx)\n    HazardSpec {"),
            "{rs}"
        );

        let (rows, ages, plain) = lowered(AGE_100, &base);
        assert!(plain[0].requirement.is_empty());
        let before = render_monitor_rs_full(&rows, &ages, &plain, RenderPaths::NROS_NODE);
        assert!(!before.contains("requirement"), "{before}");
        let mut stripped = hz.clone();
        stripped[0].requirement.clear();
        assert_eq!(
            render_monitor_rs_full(&rows, &ages, &stripped, RenderPaths::NROS_NODE),
            before,
            "the requirement changes nothing but its comment"
        );
    }

    /// phase-534 W3 (acceptance) -- a model saved before rlm v0.3.9 (schema
    /// 3: a hazard's `guards`, a subscriber's `ingress`, trigger kind
    /// `spontaneous`) lowers to the same monitor and hazard tables, and the
    /// same router rule, as the same system written as schema 4. The
    /// negative control drops the hazard's monitored topic and the tables
    /// change.
    #[test]
    fn a_schema_3_model_lowers_to_the_same_tables_as_schema_4() {
        let render =
            |version: u32, monitors: &str, curve: &str, kind: &str, member: &str| {
                let yaml = model_yaml(
                &format!("{AGE_100}      {curve}: {{ rate_hz: 50.0, burst: 4 }}\n"),
                &format!("{SAFE_STATE}      trigger: {{ kind: {kind} }}\n"),
                &format!(
                    "      {monitors}:\n        - members: [{member}]\n      on: omission\n      \
                     reaction: /handler/stop_path\n      ftti_ms: 500.0\n"
                ),
                "",
            )
            .replacen("meta:\n  version: 1\n", &format!("meta:\n  version: {version}\n"), 1);
                let m = parse(&yaml);
                let rows = monitor_rows(&m).expect("rows");
                let ages = age_rows(&m).expect("ages");
                let hz = hazard_rows(&m, &rows, &ages);
                (
                    render_monitor_rs_full(&rows, &ages, &hz, RenderPaths::NROS_NODE),
                    crate::router_rule::topic_rates(&m),
                )
            };
        let old = render(3, "guards", "ingress", "spontaneous", "/scan");
        let new = render(4, "monitors", "arrival_curve", "aperiodic", "/scan");
        assert!(
            old.0.contains("monitors: NROS_HAZARD_MONITORS_0"),
            "{}",
            old.0
        );
        assert_eq!(
            old.1.len(),
            1,
            "the arrival curve lowers to one router rule"
        );
        assert_eq!(old, new);
        let other = render(4, "monitors", "arrival_curve", "aperiodic", "/stop");
        assert_ne!(
            other.0, new.0,
            "the tables must move with the monitored topic"
        );
    }

    /// phase-462 W5b -- a contract `deadline` with no age bound still gets a
    /// row, carrying the deadline in wire milliseconds and no age bound, and it
    /// is NOT a hazard guard member: whether it judges anything depends on the
    /// backend, which the build does not know.
    #[test]
    fn a_contract_deadline_alone_gets_an_age_row_that_guards_nothing() {
        let (_, ages, hz) = lowered(
            "      qos:\n        deadline_ms: 50.0\n",
            &format!("{HAZARD}      ftti_ms: 500.0\n"),
        );
        assert_eq!(ages.len(), 1);
        assert_eq!((ages[0].max_outage_ms, ages[0].deadline_ms), (0, 50));
        assert!(
            hz.iter()
                .flat_map(|h| &h.monitors)
                .flat_map(|g| &g.members)
                .all(|m| !matches!(m, MonitorMemberRow::Age(_))),
            "{hz:?}"
        );
    }

    /// The negative control: an age bound and a deadline share one row, and a
    /// contract that states neither gets none.
    #[test]
    fn a_deadline_rides_the_age_row_and_no_contract_means_no_row() {
        let (_, ages, _) = lowered(
            "      max_outage_ms: 100.0\n      qos:\n        deadline_ms: 40.0\n",
            HAZARD,
        );
        assert_eq!(ages.len(), 1);
        assert_eq!((ages[0].max_outage_ms, ages[0].deadline_ms), (100, 40));
        let (_, none, _) = lowered("      qos:\n        depth: 1\n", HAZARD);
        assert!(none.is_empty(), "{none:?}");
    }

    // GitHub #6791.
    /// A timer-produced rate's tolerance is the release the analysis charges:
    /// the timer's jitter plus one kernel tick, when the image's timing
    /// profile states the tick. With no tick it stays the jitter alone, and
    /// the row says the tick is left out; a tick is never invented.
    #[test]
    fn a_rate_rows_tolerance_adds_the_stated_kernel_tick() {
        let timer =
            "      trigger:\n        kind: timer\n        value:\n          rate_hz: 50.0\n";
        let model = parse(
            &model_yaml(
                AGE_100,
                &format!("{timer}      timer_jitter_ms: 2.5\n"),
                HAZARD,
                "",
            )
            .replace(
                "pub_endpoints:\n",
                "pub_endpoints:\n    /handler/stop:\n      min_rate_hz: 50.0\n",
            ),
        );
        let stop = |tick: Option<u64>| {
            monitor_rows_with_tick(&model, tick)
                .unwrap()
                .into_iter()
                .find(|r| r.fqn == "/handler/stop")
                .unwrap()
        };
        let ticked = stop(Some(1_000));
        assert_eq!(
            ticked.min_rate_tolerance_us,
            Some(3_500),
            "J 2.5 ms + a 1 ms tick"
        );
        assert_eq!(ticked.min_rate_note, None);
        let unticked = stop(None);
        assert_eq!(
            unticked.min_rate_tolerance_us,
            Some(2_500),
            "no tick: J alone, as before"
        );
        let note = unticked.min_rate_note.expect("the missing tick is noted");
        assert!(note.contains("`tick_us`"), "{note}");
        assert_eq!(
            monitor_rows(&model).unwrap(),
            monitor_rows_with_tick(&model, None).unwrap()
        );
        // A row with no producing jitter stays unverified whatever the tick.
        let scan = monitor_rows_with_tick(&model, Some(1_000))
            .unwrap()
            .into_iter()
            .find(|r| r.fqn == "/sensor/scan")
            .unwrap();
        assert_eq!(
            (scan.min_rate_tolerance_us, scan.min_rate_note),
            (None, None)
        );
    }

    /// K14 (#6636): a `min_rate` row's tolerance is the release jitter of the
    /// timer path that produces it, in µs, and is rendered on the spec. A
    /// producer that states no jitter leaves the rate unverified (`None`).
    #[test]
    fn a_rate_row_takes_its_producing_timers_jitter() {
        let timer =
            "      trigger:\n        kind: timer\n        value:\n          rate_hz: 50.0\n";
        let with_rate = |extra: &str| {
            model_yaml(AGE_100, &format!("{timer}{extra}"), HAZARD, "").replace(
                "pub_endpoints:\n",
                "pub_endpoints:\n    /handler/stop:\n      min_rate_hz: 50.0\n",
            )
        };
        let rows = monitor_rows(&parse(&with_rate("      timer_jitter_ms: 2.5\n"))).unwrap();
        let stop = rows.iter().find(|r| r.fqn == "/handler/stop").unwrap();
        assert_eq!(
            (stop.min_rate_hz_milli, stop.min_rate_tolerance_us),
            (50_000, Some(2_500))
        );
        let text = render_monitor_rs(&rows, &[]);
        assert!(
            text.contains("min_rate_tolerance_us: Some(2500u32)"),
            "{text}"
        );
        let scan = rows.iter().find(|r| r.fqn == "/sensor/scan").unwrap();
        assert_eq!(
            scan.min_rate_tolerance_us, None,
            "no producing path: unverified"
        );

        let rows = monitor_rows(&parse(&with_rate(""))).unwrap();
        let stop = rows.iter().find(|r| r.fqn == "/handler/stop").unwrap();
        assert_eq!(
            stop.min_rate_tolerance_us, None,
            "no jitter stated: unverified"
        );
        assert!(render_monitor_rs(&rows, &[]).contains("min_rate_tolerance_us: None"));

        // A path the input triggers is no timer: a jitter it carries is not
        // the rate's tolerance.
        let by_input = model_yaml(AGE_100, "      timer_jitter_ms: 7.0\n", HAZARD, "").replace(
            "pub_endpoints:\n",
            "pub_endpoints:\n    /handler/stop:\n      min_rate_hz: 50.0\n",
        );
        let rows = monitor_rows(&parse(&by_input)).unwrap();
        let stop = rows.iter().find(|r| r.fqn == "/handler/stop").unwrap();
        assert_eq!(
            stop.min_rate_tolerance_us, None,
            "a subscription path: unverified"
        );
    }

    /// K16 (#6636, amended by #6880): an outage bound without a
    /// `fault_reaction` still gets its row, and the executor reports its
    /// outage (a silence bound is always a finding), but it starts no
    /// reaction, so it detects no hazard and a hazard guarded only by it is
    /// not lowered.
    #[test]
    fn a_non_reacting_outage_row_detects_nothing() {
        let (_, ages, hz) = lowered(
            AGE_100_NO_REACTION,
            &format!("{HAZARD}      ftti_ms: 500.0\n"),
        );
        assert_eq!(ages.len(), 1);
        assert!(!ages[0].detector);
        assert!(hz.is_empty(), "{hz:?}");
        let rendered = render_monitor_rs(&[], &ages);
        assert!(rendered.contains("max_outage_ms: 100u32"), "{rendered}");
        assert!(
            !rendered.contains("detector"),
            "the executor's row carries no detector: {rendered}"
        );
    }

    /// A guard topic with both an age and a rate contract is watched by the
    /// reacting age row alone: a publisher's `min_rate` is never a hazard's
    /// detector (K16). The safe-state publisher gets a count-only row and is
    /// the sink.
    #[test]
    fn a_hazard_lowers_onto_the_rows_that_watch_its_guard() {
        let (rows, ages, hz) = lowered(AGE_100, &format!("{HAZARD}      ftti_ms: 500.0\n"));
        assert_eq!(hz.len(), 1);
        let h = &hz[0];
        assert_eq!(
            (h.key.as_str(), h.ftti_ms, h.settle_ms),
            ("demo.launch.xml/scan_lost", 500, 30)
        );
        assert!(
            rows.iter().any(|r| r.fqn == "/sensor/scan"),
            "the rate row still exists"
        );
        assert_eq!(h.monitors[0].members, vec![MonitorMemberRow::Age(0)]);
        assert_eq!(ages[0].fqn, "/handler/scan");
        assert!(ages[0].detector, "the subscriber reacts");
        // phase-462 W3c -- the stop path states a safe_state, so the hazard
        // carries its reaction id, in the model's one id space (no supervised
        // route here, so it is the only reaction: id 1).
        assert_eq!(h.reaction_id, 1);
        assert_eq!(
            model_reaction_ids(&parse(&model_yaml(AGE_100, SAFE_STATE, HAZARD, ""))).len(),
            1
        );
        let sink = h.sink.expect("sink row");
        assert_eq!(rows[sink].fqn, "/handler/stop");
        assert_eq!(
            (rows[sink].min_rate_hz_milli, rows[sink].max_latency_ms),
            (0, 20),
            "the sink row carries no rate promise (its latency is the path's own)"
        );
    }

    /// The shape play_launch resolves a contract to: the hazard reacts by a
    /// SCOPE path, and the safe state is on the node path at its sink. The
    /// hazard takes that node path's settle and publisher, and the scope path
    /// is its reaction. Before, both read the scope path's own safe state,
    /// which it never has, and the row baked settle 0 and no sink.
    #[test]
    fn a_scope_path_reaction_takes_the_safe_state_at_its_sink() {
        let lowered_scope = |output: &str| {
            let yaml = model_yaml(
                AGE_100,
                SAFE_STATE,
                "      monitors:\n        - members: [/scan]\n      on: omission\n      \
                 reaction: demo.launch.xml/stop\n      ftti_ms: 500.0\n",
                "",
            )
            .replace(
                "\n  hazards:\n",
                &format!(
                    "\n  scope_paths:\n    demo.launch.xml/stop:\n      input: [/scan]\n      \
                     output: [{output}]\n      max_latency_ms: 50.0\n  hazards:\n"
                ),
            );
            let m = parse(&yaml);
            let rows = monitor_rows(&m).expect("rows");
            let ages = age_rows(&m).expect("ages");
            let hz = hazard_rows(&m, &rows, &ages);
            (m, rows, hz)
        };
        let (m, rows, hz) = lowered_scope("/stop");
        let h = &hz[0];
        assert_eq!(h.settle_ms, 30, "{h:?}");
        assert_eq!(rows[h.sink.expect("sink row")].fqn, "/handler/stop");
        let ids = model_reaction_ids(&m);
        assert_eq!(ids, vec![(1, "demo.launch.xml/stop".to_string())]);
        assert_eq!(h.reaction_id, 1);
        // The negative control: a scope path ending where no safe state is
        // published has nothing at its sink.
        let (m, _, hz) = lowered_scope("/scan");
        assert_eq!(
            (hz[0].settle_ms, hz[0].sink, hz[0].reaction_id),
            (0, None, 0)
        );
        assert!(model_reaction_ids(&m).is_empty());
    }

    /// play_launch phase 96 W4.2 -- every rung the model lists reaches the
    /// row, top first: its mode id, the row observing its output (none for a
    /// topic no row publishes), its route rounded up (0 when none), its role,
    /// and the guard members of its `starts_at` node. The rendered spec
    /// carries them.
    #[test]
    fn the_ladder_reaches_the_row_rung_by_rung() {
        let yaml = model_yaml(
            AGE_100,
            SAFE_STATE,
            &format!(
                "{HAZARD}      ftti_ms: 500.0\n      rungs:\n{}",
                concat!(
                    "        - rung: comfort\n",
                    "          role: window\n",
                    "          route_ms: 4.0\n",
                    "          starts_at: /handler\n",
                    "          output: [/elsewhere]\n",
                    "        - rung: stop\n",
                    "          role: floor\n",
                    "          route_ms: 7.5\n",
                    "          starts_at: /nobody\n",
                    "          output: [/stop]\n",
                )
            ),
            "",
        )
        .replace(
            "\n  hazards:\n",
            "\n  modes:\n    demo.launch.xml/comfort: {}\n    demo.launch.xml/stop: {}\n  hazards:\n",
        );
        let m = parse(&yaml);
        let rows = monitor_rows(&m).expect("rows");
        let ages = age_rows(&m).expect("ages");
        let hz = hazard_rows(&m, &rows, &ages);
        let r = &hz[0].rungs;
        assert_eq!(r.len(), 2, "{r:?}");
        assert_eq!(
            (
                r[0].name.as_str(),
                r[0].mode,
                r[0].row,
                r[0].route_ms,
                r[0].role
            ),
            ("comfort", Some(1), None, 4, 1)
        );
        // `/handler` owns the guard's age row 0, so the window rung's clock
        // starts at its detection; `/nobody` detects nothing here.
        assert_eq!(r[0].starts_at, vec![MonitorMemberRow::Age(0)]);
        let stop_row = rows.iter().position(|x| x.topic == "/stop").unwrap();
        assert_eq!(
            (r[1].mode, r[1].row, r[1].route_ms, r[1].role),
            (Some(2), Some(stop_row), 8, 2)
        );
        assert!(r[1].starts_at.is_empty());
        let text = render_monitor_rs_full(&rows, &ages, &hz, RenderPaths::NROS_NODE);
        assert!(
            text.contains(&format!(
                "RungSpec {{ mode: 2u16, output_row: {stop_row}u16, route_ms: 8u32, role: 2u8, \
                 level: \"stop\", starts_at: &[] }}"
            )),
            "{text}"
        );
        assert!(
            text.contains("starts_at: &[HazardMonitorRef::Age(0u16)]"),
            "{text}"
        );

        // No rungs at all (a model before play_launch phase 96).
        let (rows, ages, hz) = lowered(AGE_100, HAZARD);
        assert!(hz[0].rungs.is_empty());
        let text = render_monitor_rs_full(&rows, &ages, &hz, RenderPaths::NROS_NODE);
        assert!(text.contains("rungs: &[]"), "{text}");
    }

    /// A table set holding only part of a hazard's monitors does not lower
    /// it: another executor sees the rest, and two partial observers would
    /// report one hazard twice.
    #[test]
    fn a_hazard_split_across_tables_is_not_lowered_here() {
        let m = parse(&model_yaml(AGE_100, SAFE_STATE, HAZARD, ""));
        let rows = monitor_rows(&m).expect("rows");
        // This executor runs only the sensor: the age row is elsewhere.
        assert!(hazard_rows(&m, &rows, &[]).is_empty());
    }

    /// issue 2214 -- a hazard on a reported (value) fault is not lowered onto
    /// the silence and rate rows of its guard topic: they detect omission, so
    /// they would detect the stream going quiet and call it this hazard. One
    /// that also names omission still lowers.
    #[test]
    fn a_reported_fault_is_not_lowered_onto_the_silence_row() {
        let reported = HAZARD.replace("on: omission", "on: reported");
        let (_, _, hz) = lowered(AGE_100, &format!("{reported}      ftti_ms: 500.0\n"));
        assert!(hz.is_empty(), "{hz:?}");
        let late = HAZARD.replace("on: omission", "on: late");
        let (_, _, hz) = lowered(AGE_100, &format!("{late}      ftti_ms: 500.0\n"));
        assert!(hz.is_empty(), "{hz:?}");
        let both = HAZARD.replace("on: omission", "on: [omission, reported]");
        let (_, _, hz) = lowered(AGE_100, &format!("{both}      ftti_ms: 500.0\n"));
        assert_eq!(hz.len(), 1, "{hz:?}");
    }

    /// A model with no hazard renders exactly what it rendered before W3b.
    #[test]
    fn no_hazard_renders_the_old_include() {
        let rows = Vec::new();
        let ages = Vec::new();
        assert_eq!(
            render_monitor_rs(&rows, &ages),
            render_monitor_rs_full(&rows, &ages, &[], RenderPaths::NROS_NODE)
        );
        assert!(!render_monitor_rs(&rows, &ages).contains("set_hazard_table"));
    }

    /// The rendered include installs the hazard table after the rows it reads.
    #[test]
    fn the_installer_sets_the_hazard_table_last() {
        let (rows, ages, hz) = lowered(AGE_100, HAZARD);
        let text = render_monitor_rs_full(&rows, &ages, &hz, RenderPaths::NROS_NODE);
        assert!(
            text.contains("static NROS_HAZARD_CELL_0: HazardCell = HazardCell::new();"),
            "{text}"
        );
        assert!(text.contains("HazardMonitorRef::Age(0u16)"), "{text}");
        let age = text.find("set_age_table").unwrap();
        let hzd = text.find("set_hazard_table(NROS_HAZARDS)").unwrap();
        assert!(hzd > age, "{text}");
    }
}

#[cfg(test)]
mod sub_row_tests {
    use super::*;
    use ros_launch_manifest_model::{LinkContract, SubContract, TopicWiring};

    fn model(sub: SubContract) -> SystemModel {
        let mut m = SystemModel::default();
        m.structure.topics.insert(
            "/scan".to_string(),
            TopicWiring {
                msg_type: "sensor_msgs/msg/LaserScan".to_string(),
                publishers: vec![],
                subscribers: vec!["/det/scan".to_string()],
                ..Default::default()
            },
        );
        m.contracts
            .sub_endpoints
            .insert("/det/scan".to_string(), sub);
        m
    }

    /// #6880 (rlm 4.3 `sub.max_latency`): a latency bound is judged at run
    /// time only where publish and take are on comparable clocks. A hop over
    /// a link whose clocks are not synced keeps its bound for the static
    /// check and bakes 0, which the executor reads as "every take is on time";
    /// the outage bound bakes either way.
    #[test]
    fn latency_is_baked_only_where_the_clocks_compare() {
        let sub = |link: Option<&str>| SubContract {
            max_latency_ms: Some(20.0),
            max_outage_ms: Some(100.0),
            link: link.map(str::to_string),
            ..Default::default()
        };
        let local = age_rows(&model(sub(None))).unwrap();
        assert_eq!((local[0].max_latency_ms, local[0].max_outage_ms), (20, 100));

        let mut m = model(sub(Some("wifi")));
        m.contracts.links.insert(
            "wifi".to_string(),
            LinkContract {
                max_transport_ms: 15.0,
                synced: false,
                ..Default::default()
            },
        );
        let unsynced = age_rows(&m).unwrap();
        assert_eq!(
            (unsynced[0].max_latency_ms, unsynced[0].max_outage_ms),
            (0, 100)
        );

        m.contracts.links.get_mut("wifi").unwrap().synced = true;
        assert_eq!(age_rows(&m).unwrap()[0].max_latency_ms, 20);
    }

    /// A subscriber naming a link the contract does not declare is refused,
    /// naming the link; it is never read as an unsynced link, which would drop
    /// the run-time latency check without a word.
    #[test]
    fn a_link_the_contract_does_not_declare_is_refused() {
        let m = model(SubContract {
            max_latency_ms: Some(20.0),
            max_outage_ms: Some(100.0),
            link: Some("wfi".to_string()),
            ..Default::default()
        });
        let err = age_rows(&m).unwrap_err();
        assert!(
            err.0.contains("'/det/scan'") && err.0.contains("'wfi'"),
            "{err:?}"
        );
    }

    /// A latency-only subscriber over an unsynced link, with no deadline, has
    /// nothing the executor could judge, so it bakes no row and takes no slot.
    #[test]
    fn a_row_with_nothing_to_judge_at_run_time_is_not_baked() {
        let mut m = model(SubContract {
            max_latency_ms: Some(20.0),
            link: Some("wifi".to_string()),
            ..Default::default()
        });
        m.contracts.links.insert(
            "wifi".to_string(),
            LinkContract {
                max_transport_ms: 15.0,
                synced: false,
                ..Default::default()
            },
        );
        assert!(age_rows(&m).unwrap().is_empty());
        m.contracts.links.get_mut("wifi").unwrap().synced = true;
        assert_eq!(age_rows(&m).unwrap()[0].max_latency_ms, 20);
    }

    /// #6880: the target's discovery allowance rides every outage row, and no
    /// other; a row with neither bound nor deadline is not baked.
    #[test]
    fn the_discovery_allowance_rides_the_outage_rows() {
        let mut m = model(SubContract {
            max_outage_ms: Some(100.0),
            ..Default::default()
        });
        m.meta.discovery_allowance_ms = Some(2_000.0);
        assert_eq!(age_rows(&m).unwrap()[0].discovery_allowance_ms, 2_000);

        let mut m = model(SubContract {
            max_latency_ms: Some(20.0),
            ..Default::default()
        });
        m.meta.discovery_allowance_ms = Some(2_000.0);
        let latency_only = age_rows(&m).unwrap();
        assert_eq!(
            (
                latency_only[0].max_outage_ms,
                latency_only[0].discovery_allowance_ms
            ),
            (0, 0)
        );

        assert!(age_rows(&model(SubContract::default())).unwrap().is_empty());
    }
}
