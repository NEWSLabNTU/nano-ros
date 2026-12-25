//! Callback urgency from the path ranking (S4).
//!
//! rlm ranks PATHS (`chain_aware_rank`), because a path is the causal unit
//! a chain drains toward its sink. The executor dispatches CALLBACKS. This
//! module is the projection between them: a callback is as urgent as the
//! most urgent path it runs ([`crate::callback_rank::callback_ranks`]), and its node is bound at
//! its most urgent callback's rank ([`crate::callback_rank::runtime_bound_ranks`]) until the
//! runtime binds a rank per callback.
//!
//! The rules, by id:
//!
//! - **S4.R1** a callback that runs ranked paths (and, for a client
//!   response, is issued by ranked paths) takes the most urgent of their
//!   ranks;
//! - **S4.R2** a callback with no ranked path but a STATED deadline (a
//!   server whose only timing key is `max_response`, which rlm does not
//!   rank) is ranked locally by rlm's own non-chain order — criticality,
//!   then the deadline as the budget — and tagged [`crate::callback_rank::RankSource::Local`];
//! - **S4.R3** anything else is background, after every ranked callback;
//! - **S4.R4** the ranks are renumbered densely, 0 the most urgent, equal
//!   values one rank. This is the one normalisation: the realizer's node
//!   ranks are read from it, never re-derived from the plan.

use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
};

use ros_launch_manifest_sched::{Criticality, EffectiveTrigger, MapperInput, RankedPlan};
use serde::Serialize;

use crate::callback_record::M1;

/// Which rule gave a callback its urgency.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RankSource {
    /// S4.R1: the most urgent ranked path it runs or is issued by.
    Path,
    /// S4.R2: no ranked path; placed by rlm's non-chain order from its
    /// stated deadline.
    Local,
    /// S4.R3: nothing ranks it; it runs after every ranked callback.
    Background,
}

impl RankSource {
    pub fn as_str(self) -> &'static str {
        match self {
            RankSource::Path => "path",
            RankSource::Local => "local",
            RankSource::Background => "background",
        }
    }
}

/// One callback's urgency.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CallbackRank {
    /// The callback id, as [`crate::callback_record::CallbackRecord::callback`].
    pub callback: String,
    /// The node FQN.
    pub node: String,
    /// u(κ): the dense urgency, 0 the most urgent. Every background
    /// callback shares the number after the last ranked one.
    pub urgency: u8,
    pub source: RankSource,
}

fn criticality_rank(c: Option<Criticality>) -> u8 {
    match c {
        Some(Criticality::High) => 0,
        Some(Criticality::Medium) => 1,
        Some(Criticality::Low) => 2,
        None => 3,
    }
}

/// rlm's non-chain sort key: the node's criticality bucket, then the
/// path's time budget (a timer's period, an input path's `max_latency`).
#[derive(Clone, Copy, Debug, PartialEq)]
struct NonChainKey {
    criticality: u8,
    budget_ms: f64,
}

impl NonChainKey {
    fn cmp(&self, o: &NonChainKey) -> Ordering {
        self.criticality.cmp(&o.criticality).then_with(|| {
            self.budget_ms
                .partial_cmp(&o.budget_ms)
                .unwrap_or(Ordering::Equal)
        })
    }
}

/// The rank slots in urgency order. A chain's fine groups come first, in
/// the plan's order (rlm emits every chain item before the non-chain
/// remainder); the non-chain groups follow, each with its key, so a local
/// rank can be placed among them.
struct Slots {
    /// fine_group → slot index.
    of_group: BTreeMap<usize, usize>,
    /// The non-chain slots' keys, in slot order: `(slot, key)`.
    non_chain: Vec<(usize, NonChainKey)>,
    count: usize,
}

fn slots(ranked: &RankedPlan, input: &MapperInput) -> Slots {
    let key_of = |node: &str, path: &str| -> Option<NonChainKey> {
        let n = input.nodes.iter().find(|n| n.name == node)?;
        let p = n.paths.iter().find(|p| p.name == path)?;
        let budget_ms = match &p.effective_trigger {
            EffectiveTrigger::Timer { .. } => p.effective_trigger.period_ms(),
            EffectiveTrigger::Input(_) => p.max_latency_ms,
            _ => None,
        }?;
        Some(NonChainKey {
            criticality: criticality_rank(n.criticality),
            budget_ms,
        })
    };
    let mut of_group = BTreeMap::new();
    let mut non_chain = Vec::new();
    let mut count = 0usize;
    for it in &ranked.items {
        if of_group.contains_key(&it.fine_group) {
            continue;
        }
        of_group.insert(it.fine_group, count);
        // A non-chain item has no chain scope and always a tie group.
        if it.coarse_group.is_none()
            && it.tie_group.is_some()
            && let Some(k) = key_of(&it.node, &it.path)
        {
            non_chain.push((count, k));
        }
        count += 1;
    }
    Slots {
        of_group,
        non_chain,
        count,
    }
}

/// u(κ) for every callback of M1 (S4.R1 to S4.R4).
///
/// `input` is the mapper input `ranked` was computed from; it supplies the
/// criticality and the budgets rlm's non-chain order sorts by. The result is
/// in `m1.callbacks` order.
pub fn callback_ranks(ranked: &RankedPlan, input: &MapperInput, m1: &M1) -> Vec<CallbackRank> {
    let records = &m1.callbacks;
    let s = slots(ranked, input);
    // r(p): the most urgent slot of any item of p.
    let mut path_slot: BTreeMap<String, usize> = BTreeMap::new();
    for it in &ranked.items {
        let slot = s.of_group[&it.fine_group];
        path_slot
            .entry(format!("{}/{}", it.node, it.path))
            .and_modify(|cur| *cur = (*cur).min(slot))
            .or_insert(slot);
    }
    let outputs: BTreeMap<String, &[String]> = input
        .nodes
        .iter()
        .flat_map(|n| {
            n.paths
                .iter()
                .map(move |p| (format!("{}/{}", n.name, p.name), p.outputs.as_slice()))
        })
        .collect();
    let criticality = |node: &str| {
        criticality_rank(
            input
                .nodes
                .iter()
                .find(|n| n.name == node)
                .and_then(|n| n.criticality),
        )
    };

    // u₀ as a sortable position: slot `s` is `2s + 1`; `2s` lies just
    // before it (after slot `s - 1`), which is where a local rank goes when
    // it sorts between two slots.
    let mut sources: Vec<RankSource> = Vec::with_capacity(records.len());
    let mut position: Vec<Option<usize>> = Vec::with_capacity(records.len());
    for r in records {
        // carried(κ), and for a client response the paths of its issuers
        // (S1.R7's I) that name the client among their outputs.
        let issued = r
            .inherited_from
            .iter()
            .flat_map(|i| m1.carried(i))
            .filter(|k| outputs.get(*k).is_some_and(|o| o.contains(&r.callback)));
        let best = m1
            .carried(&r.callback)
            .chain(issued)
            .filter_map(|k| path_slot.get(k).copied())
            .min();
        if let Some(slot) = best {
            sources.push(RankSource::Path);
            position.push(Some(2 * slot + 1));
            continue;
        }
        if r.deadline_stated
            && let Some(d_us) = r.deadline_us
        {
            let key = NonChainKey {
                criticality: criticality(&r.node),
                budget_ms: d_us as f64 / 1000.0,
            };
            // The first non-chain slot this key does not sort after: an
            // equal key joins it (rlm's tie collapse), a smaller one goes
            // just before it. Past every one: after the last slot.
            let pos = match s
                .non_chain
                .iter()
                .find(|(_, k)| key.cmp(k) != Ordering::Greater)
            {
                Some((slot, k)) if key.cmp(k) == Ordering::Equal => 2 * slot + 1,
                Some((slot, _)) => 2 * slot,
                None => 2 * s.count,
            };
            sources.push(RankSource::Local);
            position.push(Some(pos));
            continue;
        }
        sources.push(RankSource::Background);
        position.push(None);
    }

    // S4.R4: one dense renumbering.
    let distinct: BTreeSet<usize> = position.iter().flatten().copied().collect();
    let dense: BTreeMap<usize, u8> = distinct
        .iter()
        .enumerate()
        .map(|(i, p)| (*p, u8::try_from(i).unwrap_or(u8::MAX)))
        .collect();
    let background = u8::try_from(distinct.len()).unwrap_or(u8::MAX);
    records
        .iter()
        .zip(sources)
        .zip(position)
        .map(|((r, source), pos)| CallbackRank {
            callback: r.callback.clone(),
            node: r.node.clone(),
            urgency: pos.map_or(background, |p| dense[&p]),
            source,
        })
        .collect()
}

/// The rank the runtime binds a node at while it binds one rank per node:
/// the least u(κ) over the node's ranked callbacks, renumbered densely
/// across nodes (0 the most urgent). A node whose every callback is
/// background has no entry, exactly as a node rlm does not rank had none.
///
/// The realizer allocates priorities from these, the levels band them, and
/// the response-time analysis uses them for every callback of the node, so
/// the analysis never assumes a callback runs at an urgency the runtime
/// does not give it.
pub fn runtime_bound_ranks(ranks: &[CallbackRank]) -> BTreeMap<String, usize> {
    let mut least: BTreeMap<&str, u8> = BTreeMap::new();
    for r in ranks.iter().filter(|r| r.source != RankSource::Background) {
        least
            .entry(r.node.as_str())
            .and_modify(|u| *u = (*u).min(r.urgency))
            .or_insert(r.urgency);
    }
    let distinct: BTreeSet<u8> = least.values().copied().collect();
    least
        .into_iter()
        .map(|(n, u)| {
            let dense = distinct.iter().position(|d| *d == u).unwrap_or(0);
            (n.to_string(), dense)
        })
        .collect()
}

/// [`runtime_bound_ranks`] for a caller that holds only the plan: every
/// ranked path taken as its own callback (S4.R1 alone). With the callback
/// records in hand use [`callback_ranks`], which also places the callbacks
/// rlm does not rank (S4.R2); over the paths rlm does rank the two agree.
pub fn plan_node_ranks(ranked: &RankedPlan) -> BTreeMap<String, usize> {
    let mut slot_of: BTreeMap<usize, usize> = BTreeMap::new();
    for it in &ranked.items {
        let next = slot_of.len();
        slot_of.entry(it.fine_group).or_insert(next);
    }
    let ranks: Vec<CallbackRank> = ranked
        .items
        .iter()
        .map(|it| CallbackRank {
            callback: format!("{}/{}", it.node, it.path),
            node: it.node.clone(),
            urgency: u8::try_from(slot_of[&it.fine_group]).unwrap_or(u8::MAX),
            source: RankSource::Path,
        })
        .collect();
    runtime_bound_ranks(&ranks)
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use ros_launch_manifest_model::{
        Contracts, NodeInstance, PathContract, ServiceWiring, SrvContract, Structure, SystemModel,
        TopicContract, TopicWiring,
    };
    use ros_launch_manifest_sched::{EffectiveTrigger, chain_aware_rank};

    use super::*;
    use crate::{
        callback_record::s1, mapper_input::mapper_input_from_model, priority_plan::PriorityPlan,
        rtos_realizer::sched_caps_for,
    };

    /// A model of timer paths `(node, path, rate_hz, max_latency_ms)` and
    /// servers `(node, endpoint, max_response_ms)` whose one path states no
    /// latency (so rlm does not rank it).
    fn model(
        timers: &[(&str, &str, f64, Option<f64>)],
        servers: &[(&str, &str, f64)],
    ) -> SystemModel {
        let mut m = SystemModel {
            structure: Structure::default(),
            contracts: Contracts::default(),
            ..Default::default()
        };
        let add_node = |m: &mut SystemModel, n: &str| {
            m.structure.nodes.insert(
                format!("/{n}"),
                NodeInstance {
                    scope: "/".into(),
                    ..Default::default()
                },
            );
        };
        for (n, p, hz, lat) in timers {
            add_node(&mut m, n);
            m.contracts.node_paths.insert(
                format!("/{n}/{p}"),
                PathContract {
                    trigger: Some(EffectiveTrigger::Timer { rate_hz: *hz }),
                    max_latency_ms: *lat,
                    ..Default::default()
                },
            );
        }
        for (n, ep, resp) in servers {
            add_node(&mut m, n);
            let ep_ref = format!("/{n}/{ep}");
            m.structure.services.insert(
                format!("/{ep}"),
                ServiceWiring {
                    srv_type: "std_srvs/srv/Trigger".into(),
                    server: vec![ep_ref.clone()],
                    client: vec![],
                    ..Default::default()
                },
            );
            m.contracts.srv_endpoints.insert(
                ep_ref.clone(),
                SrvContract {
                    max_response_ms: Some(*resp),
                    ..Default::default()
                },
            );
            m.contracts.node_paths.insert(
                format!("/{n}/on_{ep}"),
                PathContract {
                    input: vec![ep_ref.clone()],
                    trigger: Some(EffectiveTrigger::Input(vec![ep_ref])),
                    ..Default::default()
                },
            );
        }
        m
    }

    /// Add a subscription `/<node>/<ep>` on a topic of `rate_hz`, feeding
    /// one input path per `(path, max_latency_ms)`.
    fn add_sub(
        m: &mut SystemModel,
        node: &str,
        ep: &str,
        rate_hz: f64,
        paths: &[(String, Option<f64>)],
    ) {
        m.structure.nodes.insert(
            format!("/{node}"),
            NodeInstance {
                scope: "/".into(),
                ..Default::default()
            },
        );
        let ep_ref = format!("/{node}/{ep}");
        let topic = format!("/topic_{node}_{ep}");
        m.structure.topics.insert(
            topic.clone(),
            TopicWiring {
                msg_type: "std_msgs/msg/Empty".into(),
                subscribers: vec![ep_ref.clone()],
                ..Default::default()
            },
        );
        m.contracts.topics.insert(
            topic,
            TopicContract {
                rate_hz: Some(rate_hz),
                ..Default::default()
            },
        );
        for (p, lat) in paths {
            m.contracts.node_paths.insert(
                format!("/{node}/{p}"),
                PathContract {
                    input: vec![ep_ref.clone()],
                    trigger: Some(EffectiveTrigger::Input(vec![ep_ref.clone()])),
                    max_latency_ms: *lat,
                    ..Default::default()
                },
            );
        }
    }

    fn ranks_of(m: &SystemModel) -> Vec<CallbackRank> {
        let input = mapper_input_from_model(m);
        let ranked = chain_aware_rank(&input);
        callback_ranks(&ranked, &input, &s1(m, None))
    }

    fn u(ranks: &[CallbackRank], callback: &str) -> (u8, RankSource) {
        let r = ranks
            .iter()
            .find(|r| r.callback == callback)
            .unwrap_or_else(|| panic!("no callback {callback} in {ranks:?}"));
        (r.urgency, r.source)
    }

    /// #6064: a node's callbacks are ranked from their own paths. `/a` runs
    /// a 100 Hz and a 1 Hz loop, `/b` a 10 Hz one. Ranked per node, `/a`'s
    /// slow loop rode at `/a`'s urgency, ahead of `/b`.
    #[test]
    fn each_callback_takes_its_own_paths_rank() {
        let m = model(
            &[
                ("a", "fast", 100.0, None),
                ("a", "slow", 1.0, None),
                ("b", "mid", 10.0, None),
            ],
            &[],
        );
        let r = ranks_of(&m);
        assert_eq!(u(&r, "/a/fast"), (0, RankSource::Path));
        assert_eq!(u(&r, "/b/mid"), (1, RankSource::Path));
        assert_eq!(u(&r, "/a/slow"), (2, RankSource::Path));
        // The runtime binds the node at its most urgent callback, which is
        // the rank the node had before.
        let nodes = runtime_bound_ranks(&r);
        assert_eq!(nodes["/a"], 0);
        assert_eq!(nodes["/b"], 1);
        let input = mapper_input_from_model(&m);
        assert_eq!(nodes, plan_node_ranks(&chain_aware_rank(&input)));
    }

    /// A server whose only timing key is `max_response` is placed by rlm's
    /// own non-chain order, with the response bound as its budget: before,
    /// between, after, and tied with the timers.
    #[test]
    fn a_deadline_only_server_is_ranked_locally() {
        let timers = [("t", "fast", 10.0, None), ("v", "slow", 1.0, None)];
        for (resp, want_srv, want_fast, want_slow) in [
            (5.0, 0, 1, 2),
            (500.0, 1, 0, 2),
            (5000.0, 2, 0, 1),
            (100.0, 0, 0, 1),
        ] {
            let r = ranks_of(&model(&timers, &[("s", "serve", resp)]));
            assert_eq!(
                u(&r, "/s/serve"),
                (want_srv, RankSource::Local),
                "max_response {resp}"
            );
            assert_eq!(u(&r, "/t/fast").0, want_fast, "max_response {resp}");
            assert_eq!(u(&r, "/v/slow").0, want_slow, "max_response {resp}");
        }
    }

    /// A callback with no ranked path and no stated deadline runs after
    /// every ranked one, and its node gets no runtime rank.
    #[test]
    fn a_callback_nothing_ranks_is_background() {
        let mut m = model(&[("t", "tick", 10.0, None)], &[("s", "serve", 5.0)]);
        m.contracts.srv_endpoints.clear();
        let r = ranks_of(&m);
        assert_eq!(u(&r, "/t/tick"), (0, RankSource::Path));
        assert_eq!(u(&r, "/s/serve"), (1, RankSource::Background));
        assert!(!runtime_bound_ranks(&r).contains_key("/s"));
    }

    /// A client response is as urgent as the most urgent path that issues
    /// its requests, even when no path runs on the response itself.
    #[test]
    fn a_client_response_takes_its_issuers_rank() {
        let mut m = model(&[("c", "tick", 50.0, None), ("d", "slow", 1.0, None)], &[]);
        m.structure.services.insert(
            "/ask".into(),
            ServiceWiring {
                srv_type: "std_srvs/srv/Trigger".into(),
                server: vec![],
                client: vec!["/d/ask".into()],
                ..Default::default()
            },
        );
        // The fast path of `/c` cannot issue on `/d`'s client; `/d/slow` does.
        m.contracts
            .node_paths
            .get_mut("/d/slow")
            .expect("path")
            .output
            .push("/d/ask".into());
        let r = ranks_of(&m);
        assert_eq!(u(&r, "/c/tick"), (0, RankSource::Path));
        assert_eq!(u(&r, "/d/slow"), (1, RankSource::Path));
        assert_eq!(u(&r, "/d/ask"), (1, RankSource::Path));
    }

    /// Only the issuer's paths that name the client count: a subscription
    /// running a tight path and a slow one that issues the request gives the
    /// response the slow path's rank.
    #[test]
    fn a_client_response_ignores_its_issuers_other_paths() {
        let mut m = model(&[("t", "mid", 10.0, None)], &[]);
        add_sub(
            &mut m,
            "d",
            "sub",
            100.0,
            &[("tight".into(), Some(2.0)), ("issue".into(), Some(400.0))],
        );
        m.structure.services.insert(
            "/ask".into(),
            ServiceWiring {
                srv_type: "std_srvs/srv/Trigger".into(),
                server: vec![],
                client: vec!["/d/ask".into()],
                ..Default::default()
            },
        );
        m.contracts
            .node_paths
            .get_mut("/d/issue")
            .expect("path")
            .output
            .push("/d/ask".into());
        let r = ranks_of(&m);
        assert_eq!(u(&r, "/d/sub"), (0, RankSource::Path));
        assert_eq!(u(&r, "/t/mid"), (1, RankSource::Path));
        assert_eq!(u(&r, "/d/ask"), (2, RankSource::Path));
    }

    /// A small deterministic generator (xorshift), so the property tests
    /// need no dependency and replay from the seed they print.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn pick<T: Copy>(&mut self, xs: &[T]) -> T {
            xs[(self.next() % xs.len() as u64) as usize]
        }
    }

    const NAMES: [&str; 6] = ["a", "b", "c", "d", "e", "f"];
    const RATES: [f64; 6] = [1.0, 5.0, 10.0, 20.0, 50.0, 100.0];
    const LATENCIES: [Option<f64>; 4] = [None, Some(2.0), Some(30.0), Some(400.0)];
    const RESPONSES: [f64; 4] = [3.0, 50.0, 100.0, 2000.0];

    fn generated(seed: u64) -> SystemModel {
        let mut g = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let n_nodes = 2 + (g.next() % 5) as usize;
        let mut timers: Vec<(String, String, f64, Option<f64>)> = Vec::new();
        let mut servers: Vec<(String, String, f64)> = Vec::new();
        for n in &NAMES[..n_nodes] {
            for p in 0..1 + g.next() % 3 {
                timers.push((
                    n.to_string(),
                    format!("p{p}"),
                    g.pick(&RATES),
                    g.pick(&LATENCIES),
                ));
            }
            if g.next().is_multiple_of(3) {
                servers.push((n.to_string(), format!("srv_{n}"), g.pick(&RESPONSES)));
            }
        }
        let t: Vec<(&str, &str, f64, Option<f64>)> = timers
            .iter()
            .map(|(n, p, r, l)| (n.as_str(), p.as_str(), *r, *l))
            .collect();
        let s: Vec<(&str, &str, f64)> = servers
            .iter()
            .map(|(n, e, r)| (n.as_str(), e.as_str(), *r))
            .collect();
        let mut m = model(&t, &s);
        // Subscriptions feeding one to three input paths, so a callback can
        // carry paths of different ranks.
        for n in &NAMES[..n_nodes] {
            if g.next().is_multiple_of(2) {
                let paths: Vec<(String, Option<f64>)> = (0..1 + g.next() % 3)
                    .map(|k| (format!("in{k}"), g.pick(&LATENCIES)))
                    .collect();
                let rate = g.pick(&RATES);
                add_sub(&mut m, n, "sub", rate, &paths);
            }
        }
        m
    }

    /// L4.1, L4.2, L4.4: a path-ranked callback is exactly as urgent as its
    /// most urgent path, the order of the paths is kept, and the urgencies
    /// are dense.
    #[test]
    fn the_projection_keeps_order_and_is_dense() {
        for seed in 1..=300u64 {
            let m = generated(seed);
            let input = mapper_input_from_model(&m);
            let ranked = chain_aware_rank(&input);
            let m1 = s1(&m, None);
            let records = &m1.callbacks;
            let ranks = callback_ranks(&ranked, &input, &m1);
            // The plan's slot of each path, then each callback's best.
            let mut slot: BTreeMap<usize, usize> = BTreeMap::new();
            for it in &ranked.items {
                let n = slot.len();
                slot.entry(it.fine_group).or_insert(n);
            }
            let path_slot: BTreeMap<String, usize> = ranked
                .items
                .iter()
                .map(|it| (format!("{}/{}", it.node, it.path), slot[&it.fine_group]))
                .collect();
            let best: Vec<Option<usize>> = records
                .iter()
                .map(|r| {
                    m1.carried(&r.callback)
                        .filter_map(|k| path_slot.get(k).copied())
                        .min()
                })
                .collect();
            for i in 0..records.len() {
                for j in 0..records.len() {
                    if let (Some(a), Some(b)) = (best[i], best[j]) {
                        assert_eq!(
                            a.cmp(&b),
                            ranks[i].urgency.cmp(&ranks[j].urgency),
                            "seed {seed}: {} vs {}",
                            records[i].callback,
                            records[j].callback
                        );
                    }
                }
                // Every ranked path's callback is path-ranked.
                assert_eq!(
                    best[i].is_some(),
                    ranks[i].source == RankSource::Path,
                    "seed {seed}: {}",
                    records[i].callback
                );
            }
            let used: BTreeSet<u8> = ranks
                .iter()
                .filter(|r| r.source != RankSource::Background)
                .map(|r| r.urgency)
                .collect();
            let want: BTreeSet<u8> = (0..u8::try_from(used.len()).unwrap()).collect();
            assert_eq!(used, want, "seed {seed}: urgencies are not dense");
            if let Some(bg) = ranks.iter().find(|r| r.source == RankSource::Background) {
                assert_eq!(usize::from(bg.urgency), used.len(), "seed {seed}");
            }
        }
    }

    /// L4.3: with nothing ranked locally, the node ranks the runtime binds
    /// are the node ranks the plan alone gives, so binding per node at the
    /// least u changes no node's urgency.
    #[test]
    fn the_runtime_bound_rank_is_the_node_rank() {
        for seed in 1..=300u64 {
            let m = generated(seed);
            let input = mapper_input_from_model(&m);
            let ranked = chain_aware_rank(&input);
            let ranks = callback_ranks(&ranked, &input, &s1(&m, None));
            if ranks.iter().any(|r| r.source == RankSource::Local) {
                continue;
            }
            let nodes = runtime_bound_ranks(&ranks);
            assert_eq!(nodes, plan_node_ranks(&ranked), "seed {seed}");
            let used: BTreeSet<usize> = nodes.values().copied().collect();
            assert_eq!(
                used,
                (0..used.len()).collect(),
                "seed {seed}: node ranks are not dense"
            );
        }
    }

    /// The transport lift never inverts the derived order: among the nodes
    /// it lifts, and among the nodes it leaves, a more urgent runtime rank
    /// never ends at a less urgent priority, on any target, with a pool wide
    /// enough or one that compresses.
    #[test]
    fn the_transport_lift_never_inverts_the_order() {
        for target in ["zephyr", "freertos", "threadx", "nuttx"] {
            let caps = sched_caps_for(target);
            let plan = PriorityPlan::for_target(target);
            for seed in 1..=150u64 {
                let m = generated(seed);
                let input = mapper_input_from_model(&m);
                let ranked = chain_aware_rank(&input);
                let ranks = callback_ranks(&ranked, &input, &s1(&m, None));
                let node_rank = runtime_bound_ranks(&ranks);
                let mut realized =
                    crate::rtos_realizer::realize_rtos_ranked(&node_rank, &input, &caps, &plan)
                        .nodes;
                let mut g = Rng(seed | 1);
                let lift: BTreeSet<String> = realized
                    .iter()
                    .filter(|_| g.next().is_multiple_of(2))
                    .map(|n| n.name.clone())
                    .collect();
                let mut degradations = Vec::new();
                crate::derive::lift_above_transport(
                    &mut realized,
                    &lift,
                    &BTreeSet::new(),
                    &plan,
                    caps.low_number_is_high,
                    &mut degradations,
                );
                let more_urgent = |a: i64, b: i64| {
                    if caps.low_number_is_high {
                        a < b
                    } else {
                        a > b
                    }
                };
                for x in &realized {
                    for y in &realized {
                        let same_side = lift.contains(&x.name) == lift.contains(&y.name);
                        if same_side && node_rank[&x.name] < node_rank[&y.name] {
                            assert!(
                                !more_urgent(y.priority, x.priority),
                                "{target} seed {seed}: {} (rank {}) at {} below {} (rank {}) at {}",
                                x.name,
                                node_rank[&x.name],
                                x.priority,
                                y.name,
                                node_rank[&y.name],
                                y.priority
                            );
                        }
                    }
                }
                // The seeded ranks (after the lift) keep the same order.
                let seeded: BTreeMap<String, u8> =
                    crate::levels::node_ranks(&realized, caps.low_number_is_high)
                        .into_iter()
                        .collect();
                for x in &realized {
                    for y in &realized {
                        let same_side = lift.contains(&x.name) == lift.contains(&y.name);
                        if same_side && node_rank[&x.name] < node_rank[&y.name] {
                            assert!(seeded[&x.name] <= seeded[&y.name], "{target} seed {seed}");
                        }
                    }
                }
            }
        }
    }
}
