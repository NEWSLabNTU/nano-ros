//! proptest generators: small `ModelSpec` images with every trigger kind,
//! every release key (or none), clients, actions, groups of both types with
//! and without task bindings, tasks with and without cores, a partial
//! execution-time profile and the occasional `supervise:`, plus per-path
//! ranks and per-callback level pins for the group-level step.
//!
//! Sizes stay small (at most 4 nodes, 4 paths and 3 inputs a node) so a
//! case runs in well under a millisecond. Every reference a generated spec
//! makes resolves: a path's inputs are endpoints of its node, its outputs
//! are its node's clients, a group's task is a declared task. The model
//! grammar refuses the rest before the derivation runs.

use std::collections::BTreeMap;

use proptest::{collection::vec, prelude::*};

use crate::spec::{
    ActionSpec, ClientSpec, GroupSpec, InputSpec, ModelSpec, NodeSpec, PathSpec, TaskSpec, Trigger,
};

/// One generated image, with the inputs the group-level step reads.
#[derive(Clone, Debug)]
pub struct Case {
    pub spec: ModelSpec,
    /// `"<node>/<path>"` -> its rank, 0 the most urgent.
    pub path_ranks: BTreeMap<String, u8>,
    /// Callback id -> an authored level.
    pub pins: BTreeMap<String, u8>,
}

/// An input endpoint before naming: server or subscription, and which
/// release key it states (0 none, 1 reservation, 2 min_interarrival,
/// 3 max_rate, 4 topic rate; subscriptions only for 3 and 4).
#[derive(Clone, Debug)]
struct RawInput {
    server: bool,
    key: u8,
    value: u8,
    max_response: Option<u8>,
}

#[derive(Clone, Debug)]
struct RawPath {
    /// 0 timer, 1 single input, 2 multi input, 3 once, 4 aperiodic,
    /// 5 unclassified.
    trigger: u8,
    hz: u8,
    jitter: Option<u8>,
    /// Selects the inputs (a bitmask over the node's input endpoints and
    /// clients).
    inputs: u8,
    sync: bool,
    /// A bitmask over the node's clients.
    outputs: u8,
    max_latency: Option<u8>,
    supervise: bool,
    wcet: Option<u16>,
    rank: Option<u8>,
}

#[derive(Clone, Debug)]
struct RawGroup {
    reentrant: bool,
    task: Option<u8>,
    /// A bitmask over the node's callback local names.
    members: u16,
}

#[derive(Clone, Debug)]
struct RawNode {
    inputs: Vec<RawInput>,
    clients: Vec<u8>,
    actions: Vec<bool>,
    paths: Vec<RawPath>,
    groups: Vec<RawGroup>,
    /// Pins, by index into the node's callback local names.
    pins: Vec<(u8, u8)>,
}

fn raw_input() -> impl Strategy<Value = RawInput> {
    (
        any::<bool>(),
        0u8..5,
        1u8..=50,
        proptest::option::of(1u8..=30),
    )
        .prop_map(|(server, key, value, max_response)| RawInput {
            server,
            key,
            value,
            max_response,
        })
}

fn raw_path() -> impl Strategy<Value = RawPath> {
    (
        (0u8..6, 0u8..5, proptest::option::of(0u8..=5), any::<u8>()),
        (any::<bool>(), any::<u8>(), proptest::option::of(1u8..=100)),
        (
            prop::bool::weighted(0.1),
            proptest::option::of(1u16..=2_000),
            proptest::option::of(0u8..=6),
        ),
    )
        .prop_map(
            |(
                (trigger, hz, jitter, inputs),
                (sync, outputs, max_latency),
                (supervise, wcet, rank),
            )| RawPath {
                trigger,
                hz,
                jitter,
                inputs,
                sync,
                outputs,
                max_latency,
                supervise,
                wcet,
                rank,
            },
        )
}

fn raw_group() -> impl Strategy<Value = RawGroup> {
    (any::<bool>(), proptest::option::of(0u8..4), any::<u16>()).prop_map(
        |(reentrant, task, members)| RawGroup {
            reentrant,
            task,
            members,
        },
    )
}

fn raw_node() -> impl Strategy<Value = RawNode> {
    (
        vec(raw_input(), 0..=3),
        vec(any::<u8>(), 0..=2),
        vec(any::<bool>(), 0..=1),
        vec(raw_path(), 0..=4),
        vec(raw_group(), 0..=2),
        vec((any::<u8>(), 0u8..=6), 0..=2),
    )
        .prop_map(|(inputs, clients, actions, paths, groups, pins)| RawNode {
            inputs,
            clients,
            actions,
            paths,
            groups,
            pins,
        })
}

const HZ: [f64; 5] = [0.0, 1.0, 10.0, 50.0, 100.0];

/// The local names of `n`'s callbacks: its inputs, clients, actions and
/// non-input paths, in that order.
fn callback_locals(n: &NodeSpec) -> Vec<String> {
    let mut out: Vec<String> = n.inputs.iter().map(|i| i.name.clone()).collect();
    out.extend(n.clients.iter().map(|c| c.name.clone()));
    out.extend(n.actions.iter().map(|a| a.name.clone()));
    out.extend(
        n.paths
            .iter()
            .filter(|p| !matches!(p.trigger, Trigger::Input(_)))
            .map(|p| p.name.clone()),
    );
    out
}

fn build(raw: Vec<RawNode>, tasks: Vec<Option<u8>>, target: bool, affinity: bool) -> Case {
    let mut spec = ModelSpec::new();
    spec.target = if target { "zephyr" } else { "freertos" }.to_string();
    spec.affinity = affinity;
    spec.tasks = tasks
        .iter()
        .enumerate()
        .map(|(i, core)| TaskSpec {
            name: format!("t{i}"),
            core: core.map(u32::from),
        })
        .collect();
    let mut path_ranks = BTreeMap::new();
    let mut pins = BTreeMap::new();
    // Every server's service, so a client can call one.
    let mut services: Vec<String> = Vec::new();
    for (ni, rn) in raw.iter().enumerate() {
        for (ii, ri) in rn.inputs.iter().enumerate() {
            if ri.server {
                services.push(format!("/s_{ni}_{ii}"));
            }
        }
    }

    for (ni, rn) in raw.into_iter().enumerate() {
        let fqn = format!("/n{ni}");
        let mut node = NodeSpec::new(&fqn);
        for (ii, ri) in rn.inputs.iter().enumerate() {
            let name = format!("i{ii}");
            let v = f64::from(ri.value);
            let mut input = if ri.server {
                InputSpec::server(&name, &format!("/s_{ni}_{ii}"))
            } else {
                InputSpec::sub(&name, &format!("/t_{ni}_{ii}"))
            };
            input = match (ri.key, ri.server) {
                (1, _) => input.reservation(v / 10.0, v * 2.0),
                (2, _) => input.min_interarrival(v),
                (3, false) => input.max_rate(v),
                (4, false) => input.topic_rate(v),
                _ => input,
            };
            if ri.server
                && let Some(r) = ri.max_response
            {
                input = input.max_response(f64::from(r));
            }
            node.inputs.push(input);
        }
        for (ci, pick) in rn.clients.iter().enumerate() {
            // Mostly a served service; sometimes one nobody serves.
            let service = if services.is_empty() || pick % 4 == 0 {
                format!("/x_{ni}_{ci}")
            } else {
                services[usize::from(*pick) % services.len()].clone()
            };
            node.clients.push(ClientSpec {
                name: format!("c{ci}"),
                service,
            });
        }
        for (ai, server) in rn.actions.iter().enumerate() {
            node.actions.push(ActionSpec {
                name: format!("a{ai}"),
                action: format!("/a_{ni}_{ai}"),
                server: *server,
            });
        }
        // A path's input may be an input endpoint or a client response.
        let endpoints: Vec<String> = node
            .inputs
            .iter()
            .map(|i| i.name.clone())
            .chain(node.clients.iter().map(|c| c.name.clone()))
            .collect();
        for (pi, rp) in rn.paths.iter().enumerate() {
            let name = format!("p{pi}");
            let picked: Vec<String> = endpoints
                .iter()
                .enumerate()
                .filter(|(i, _)| rp.inputs & (1 << i) != 0)
                .map(|(_, e)| e.clone())
                .collect();
            let trigger = match rp.trigger {
                0 => Trigger::Timer {
                    hz: HZ[usize::from(rp.hz)],
                    jitter_ms: rp.jitter.map(f64::from),
                },
                1 if !endpoints.is_empty() => Trigger::Input(vec![
                    endpoints[usize::from(rp.inputs) % endpoints.len()].clone(),
                ]),
                2 if picked.len() >= 2 => Trigger::Input(picked),
                2 if !endpoints.is_empty() => Trigger::Input(vec![endpoints[0].clone()]),
                3 => Trigger::Once,
                4 => Trigger::Aperiodic,
                5 => Trigger::Unclassified,
                // An input trigger on a node with no endpoint: a timer.
                _ => Trigger::Timer {
                    hz: 10.0,
                    jitter_ms: None,
                },
            };
            let multi = matches!(&trigger, Trigger::Input(e) if e.len() >= 2);
            let mut p = PathSpec::new(&name, trigger);
            p.outputs = node
                .clients
                .iter()
                .enumerate()
                .filter(|(i, _)| rp.outputs & (1 << i) != 0)
                .map(|(_, c)| c.name.clone())
                .collect();
            p.max_latency_ms = rp.max_latency.map(f64::from);
            p.sync = multi && rp.sync;
            if rp.supervise {
                p.supervise = Some(rp.max_latency.map_or(50.0, f64::from));
            }
            let key = format!("{fqn}/{name}");
            if let Some(c) = rp.wcet {
                spec.wcet_us.insert(key.clone(), u64::from(c));
            }
            if let Some(r) = rp.rank {
                path_ranks.insert(key, r);
            }
            node.paths.push(p);
        }
        let locals = callback_locals(&node);
        for (gi, rg) in rn.groups.iter().enumerate() {
            node.groups.push(GroupSpec {
                id: format!("g{gi}"),
                reentrant: rg.reentrant,
                task: rg
                    .task
                    .filter(|t| usize::from(*t) < tasks.len())
                    .map(|t| format!("t{t}")),
                members: locals
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| *i < 16 && rg.members & (1 << i) != 0)
                    .map(|(_, l)| l.clone())
                    .collect(),
            });
        }
        if !locals.is_empty() {
            for (which, level) in &rn.pins {
                let l = &locals[usize::from(*which) % locals.len()];
                pins.insert(format!("{fqn}/{l}"), *level);
            }
        }
        spec.nodes.push(node);
    }
    Case {
        spec,
        path_ranks,
        pins,
    }
}

/// A generated image.
pub fn case() -> impl Strategy<Value = Case> {
    (
        vec(raw_node(), 1..=4),
        vec(proptest::option::of(0u8..4), 0..=3),
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(|(nodes, tasks, target, affinity)| build(nodes, tasks, target, affinity))
}

/// `spec` with every declaration order reversed: nodes, paths, endpoints,
/// tasks, each path's input and output lists. Group order is kept: the
/// first declared group wins a callback two groups name (S2.R1), so it is
/// meaning, not layout.
pub fn reversed(spec: &ModelSpec) -> ModelSpec {
    let mut s = spec.clone();
    s.nodes.reverse();
    s.tasks.reverse();
    for n in &mut s.nodes {
        n.paths.reverse();
        n.inputs.reverse();
        n.clients.reverse();
        n.actions.reverse();
        for p in &mut n.paths {
            p.outputs.reverse();
            if let Trigger::Input(e) = &mut p.trigger {
                e.reverse();
            }
        }
        for g in &mut n.groups {
            g.members.reverse();
        }
    }
    s
}
