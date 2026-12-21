//! Refuse a blocking call to a level that
//! cannot preempt the client.
//!
//! A callback that sends a request and waits for the response holds its
//! worker until the server has run. The server's callback can run only on a
//! worker that may preempt the client's:
//!
//! - **The client's own level:** the server waits for the worker the client
//!   holds. A deadlock.
//! - **A less urgent level** (or a different level at the same kernel
//!   priority, which preempts nothing): the client waits for work it would
//!   otherwise preempt, and every level in between delays the server. A
//!   priority inversion bounded by all of that work.
//! - **A more urgent level:** the server preempts the client and answers.
//!   Allowed.
//!
//! The contract says how a client waits (rlm v0.1.69): `cli.<e>.call:
//! blocking | async`, and `actions.<a>.call` for each client the action lists
//! (`Contracts::cli_endpoints`, `Contracts::action_cli_endpoints`).
//!
//! - **`blocking`** to an equal or less urgent level is refused by name.
//! - **`async`** (send now, take the response on a later release) is never
//!   checked: the sender never waits.
//! - **Unstated** is not `async`. A call with no `call:` to an equal or less
//!   urgent level is REPORTED, never refused, so a contract written before
//!   the key keeps building and says what it would take to check it.
//!
//! An `async` client that states no `timeout` is a separate finding
//! ([`unbounded_calls`]): nothing waits for its reply, so a request nobody
//! answers stays open and the code is never told.
//!
//! **What a level is here.** Until the level runners land a
//! level is a sched task of the image's resolved sched task table: one thread at the
//! sched task's priority. A single-executor image (no table, or the one synthesized
//! `default` sched task) is one level. A node of a multi-sched-task image that no sched task
//! holds has an unknown level: a call it makes or serves is reported, not
//! refused. A server outside the image (no level here at all) is a call
//! across images, which no worker of this one holds: not checked.
//!
//! Every sched task member is a bare node name (the component instance name the
//! three bake roads key their tables by); a contract endpoint ref
//! `"<node FQN>/<endpoint>"` is matched by the last segment of its node FQN.

use std::collections::{BTreeMap, BTreeSet};

use ros_launch_manifest_model::{CallMode, CliContract, ServiceWiring, SystemModel};

use crate::ResolvedSchedTaskTable;

/// One level a node's callbacks run on.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LevelRef {
    /// The sched task's name (`default` for a single-executor image).
    pub name: String,
    /// The sched task's kernel priority, in the RTOS's own direction.
    pub priority: i64,
}

/// Where each node of one image runs: the levels of its callback groups.
#[derive(Clone, Debug, Default)]
pub struct ImageLevels {
    by_node: BTreeMap<String, BTreeSet<LevelRef>>,
    /// Image members whose level is not known (a multi-sched-task image that
    /// places none of their groups).
    unplaced: BTreeSet<String>,
    low_number_is_high: bool,
}

impl ImageLevels {
    /// A single-executor image: every member on one level.
    pub fn one_level<'a>(members: impl IntoIterator<Item = &'a str>) -> Self {
        let level = LevelRef {
            name: crate::DEFAULT_SCHED_TASK.to_string(),
            priority: 0,
        };
        Self {
            by_node: members
                .into_iter()
                .map(|m| (m.to_string(), BTreeSet::from([level.clone()])))
                .collect(),
            unplaced: BTreeSet::new(),
            low_number_is_high: false,
        }
    }

    /// From the image's resolved sched task table: until P9 each sched task is a level.
    /// `members` is every node of the image (bare names); one the table does
    /// not hold is unplaced, unless the table has one sched task, which then holds
    /// the whole image.
    pub fn from_sched_tasks<'a>(
        table: &ResolvedSchedTaskTable,
        low_number_is_high: bool,
        members: impl IntoIterator<Item = &'a str>,
    ) -> Self {
        if table.sched_tasks.len() <= 1 {
            let mut one = Self::one_level(members);
            if let Some(t) = table.sched_tasks.first() {
                let level = LevelRef {
                    name: t.name.clone(),
                    priority: t.priority,
                };
                for levels in one.by_node.values_mut() {
                    *levels = BTreeSet::from([level.clone()]);
                }
                for (node, _) in &t.members {
                    one.by_node
                        .insert(node.clone(), BTreeSet::from([level.clone()]));
                }
            }
            return one;
        }
        let mut by_node: BTreeMap<String, BTreeSet<LevelRef>> = BTreeMap::new();
        for t in &table.sched_tasks {
            for (node, _group) in &t.members {
                by_node.entry(node.clone()).or_default().insert(LevelRef {
                    name: t.name.clone(),
                    priority: t.priority,
                });
            }
        }
        let unplaced = members
            .into_iter()
            .filter(|m| !by_node.contains_key(*m))
            .map(str::to_string)
            .collect();
        Self {
            by_node,
            unplaced,
            low_number_is_high,
        }
    }

    /// True when `a` preempts `b`: a different level at a strictly more
    /// urgent kernel priority.
    fn preempts(&self, a: &LevelRef, b: &LevelRef) -> bool {
        a.name != b.name
            && if self.low_number_is_high {
                a.priority < b.priority
            } else {
                a.priority > b.priority
            }
    }
}

/// How a client's server stands against it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Relation {
    /// The server runs on the client's own level: a blocking call deadlocks.
    SameLevel { level: String },
    /// The server's level cannot preempt the client's: a blocking call is a
    /// priority inversion.
    NotMoreUrgent {
        client_level: String,
        client_priority: i64,
        server_level: String,
        server_priority: i64,
    },
    /// One side's level is not known (a node no sched task of a multi-sched-task image
    /// holds).
    Unplaced { node: String },
}

/// One client/server pair the check has something to say about.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct CallFinding {
    /// `"service"` or `"action"`.
    pub kind: &'static str,
    /// The client endpoint ref.
    pub client: String,
    /// The server endpoint ref.
    pub server: String,
    /// The client's stated call mode; `None` when unstated.
    pub call: Option<CallModeName>,
    pub relation: Relation,
}

/// [`CallMode`] with an order, for [`CallFinding`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum CallModeName {
    Blocking,
}

impl CallFinding {
    /// One line naming the pair, where each side runs, and what fixes it.
    pub fn render(&self) -> String {
        let what = match &self.relation {
            Relation::SameLevel { level } => format!(
                "both run on level `{level}`, so a blocking call deadlocks (the server \
                 cannot run while the client holds the level's worker)"
            ),
            Relation::NotMoreUrgent {
                client_level,
                client_priority,
                server_level,
                server_priority,
            } => format!(
                "the server's level `{server_level}` (priority {server_priority}) cannot \
                 preempt the client's `{client_level}` (priority {client_priority}), so a \
                 blocking call is a priority inversion bounded by all the work in between"
            ),
            Relation::Unplaced { node } => format!(
                "node `{node}` is on no level of this image's sched task table, so the call \
                 cannot be checked"
            ),
        };
        match (&self.call, &self.relation) {
            (Some(CallModeName::Blocking), _) => format!(
                "{} client `{}` calls `{}` with `call: blocking`: {what}. Make the call \
                 `async` (send now, take the response on a later release), or run the \
                 server at a more urgent level",
                self.kind, self.client, self.server
            ),
            (None, Relation::Unplaced { .. }) => format!(
                "{} client `{}` calls `{}`: {what}",
                self.kind, self.client, self.server
            ),
            (None, _) => format!(
                "{} client `{}` calls `{}` and states no `call:`: {what} if it waits. State \
                 `call: async` or `call: blocking` on the client so the build can check it",
                self.kind, self.client, self.server
            ),
        }
    }
}

/// The refusal [`check_model`] returns: every blocking call whose server
/// cannot preempt the client.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[error("{}", render_refusal(refused))]
pub struct BlockingCallRefused {
    pub refused: Vec<CallFinding>,
}

fn render_refusal(refused: &[CallFinding]) -> String {
    // RFC-0108 D8.3.
    let mut s = format!(
        "{} blocking call(s) wait for a server at a level that cannot \
         preempt the client:",
        refused.len()
    );
    for f in refused {
        s.push_str("\n  - ");
        s.push_str(&f.render());
    }
    s
}

/// The node part of an endpoint ref, as a bare name.
fn bare_node(endpoint: &str) -> &str {
    let node = endpoint.rsplit_once('/').map_or(endpoint, |(n, _)| n);
    node.rsplit('/').next().unwrap_or(node)
}

fn findings_for(
    kind: &'static str,
    wiring: &ServiceWiring,
    calls: &BTreeMap<String, CliContract>,
    levels: &ImageLevels,
    out: &mut BTreeSet<CallFinding>,
) {
    for client in &wiring.client {
        let call = match calls.get(client).and_then(|c| c.call) {
            Some(CallMode::Async) => continue,
            Some(CallMode::Blocking) => Some(CallModeName::Blocking),
            None => None,
        };
        let cnode = bare_node(client);
        for server in &wiring.server {
            let snode = bare_node(server);
            let push = |relation: Relation, out: &mut BTreeSet<CallFinding>| {
                out.insert(CallFinding {
                    kind,
                    client: client.clone(),
                    server: server.clone(),
                    call,
                    relation,
                });
            };
            for node in [cnode, snode] {
                if levels.unplaced.contains(node) {
                    push(
                        Relation::Unplaced {
                            node: node.to_string(),
                        },
                        out,
                    );
                }
            }
            let (Some(cl), Some(sl)) = (levels.by_node.get(cnode), levels.by_node.get(snode))
            else {
                continue;
            };
            for c in cl {
                for s in sl {
                    if c.name == s.name {
                        push(
                            Relation::SameLevel {
                                level: c.name.clone(),
                            },
                            out,
                        );
                    } else if !levels.preempts(s, c) {
                        push(
                            Relation::NotMoreUrgent {
                                client_level: c.name.clone(),
                                client_priority: c.priority,
                                server_level: s.name.clone(),
                                server_priority: s.priority,
                            },
                            out,
                        );
                    }
                }
            }
        }
    }
}

/// The blocking-call rule over one image. `Err` names every `call: blocking` whose
/// server runs at the client's own level or one that cannot preempt it.
/// `Ok` carries the reports: each client with no stated call to such a
/// server, and each call a node with no known level makes or serves.
pub fn check_model(
    model: &SystemModel,
    levels: &ImageLevels,
) -> Result<Vec<CallFinding>, BlockingCallRefused> {
    let mut found = BTreeSet::new();
    for w in model.structure.services.values() {
        findings_for(
            "service",
            w,
            &model.contracts.cli_endpoints,
            levels,
            &mut found,
        );
    }
    for w in model.structure.actions.values() {
        findings_for(
            "action",
            w,
            &model.contracts.action_cli_endpoints,
            levels,
            &mut found,
        );
    }
    let (refused, reports): (Vec<_>, Vec<_>) = found.into_iter().partition(|f| {
        f.call == Some(CallModeName::Blocking) && !matches!(f.relation, Relation::Unplaced { .. })
    });
    if refused.is_empty() {
        Ok(reports)
    } else {
        Err(BlockingCallRefused { refused })
    }
}

/// Why nothing bounds how long a call's result can be missing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum UnboundedReason {
    /// The client states `call: async` and no `timeout`: a request nobody
    /// answers stays open for as long as the RMW backend keeps it.
    AsyncWithoutTimeout,
}

/// One service client whose call has no declared bound. It states a fact: the
/// road that asked decides whether to warn or to refuse
/// ([`refuse_if_supervised`]).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct UnboundedCall {
    /// The client node's fully qualified name.
    pub node: String,
    /// The client endpoint ref, `"<node FQN>/<endpoint>"`.
    pub client: String,
    /// The service it calls.
    pub service: String,
    pub reason: UnboundedReason,
    /// An image that supervises a deadline refuses this kind.
    pub refused_when_supervised: bool,
}

impl UnboundedCall {
    /// One line naming the client, what goes wrong, and the key that fixes it.
    pub fn render(&self) -> String {
        let endpoint = self
            .client
            .rsplit('/')
            .next()
            .unwrap_or(self.client.as_str());
        match self.reason {
            UnboundedReason::AsyncWithoutTimeout => format!(
                "service client `{}` calls `{}` with `call: async` and states no `timeout`: a \
                 request nobody answers stays open until the RMW backend gives it up, and \
                 nothing bounds when the code learns it. State `cli.{endpoint}.timeout` on node \
                 `{}` in the contract",
                self.client, self.service, self.node
            ),
        }
    }
}

/// Every service client of the image whose call has no declared bound.
///
/// Only a stated `call: async` is judged. A `blocking` client waits a default
/// when it states no timeout, and an unstated one is [`check_model`]'s report.
/// An action's contract has no client timeout to state.
pub fn unbounded_calls(model: &SystemModel, levels: &ImageLevels) -> Vec<UnboundedCall> {
    let mut found = BTreeSet::new();
    for (service, wiring) in &model.structure.services {
        for client in &wiring.client {
            let node = bare_node(client);
            let in_image = levels.by_node.contains_key(node) || levels.unplaced.contains(node);
            let unbounded = model
                .contracts
                .cli_endpoints
                .get(client)
                .is_some_and(|c| c.call == Some(CallMode::Async) && c.timeout_ms.is_none());
            if in_image && unbounded {
                found.insert(UnboundedCall {
                    node: client
                        .rsplit_once('/')
                        .map_or(client.as_str(), |(n, _)| n)
                        .to_string(),
                    client: client.clone(),
                    service: service.clone(),
                    reason: UnboundedReason::AsyncWithoutTimeout,
                    refused_when_supervised: true,
                });
            }
        }
    }
    found.into_iter().collect()
}

/// The refusal [`refuse_if_supervised`] returns.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[error("{}", render_unbounded_refusal(supervised, refused))]
pub struct UnboundedCallsRefused {
    /// The node FQNs whose contract supervises a deadline.
    pub supervised: BTreeSet<String>,
    pub refused: Vec<UnboundedCall>,
}

fn render_unbounded_refusal(supervised: &BTreeSet<String>, refused: &[UnboundedCall]) -> String {
    let mut s = format!(
        "this image supervises a deadline (`supervise:` on {}), and nothing bounds how long the \
         result of {} service call(s) can be missing:",
        supervised
            .iter()
            .map(|n| format!("`{n}`"))
            .collect::<Vec<_>>()
            .join(", "),
        refused.len()
    );
    for f in refused {
        s.push_str("\n  - ");
        s.push_str(&f.render());
    }
    s
}

/// Refuse `found` on an image whose contract supervises a deadline (a path
/// carrying `supervise:`), as an unanalysable callback is refused there. On
/// any other image the road warns about each instead.
pub fn refuse_if_supervised(
    model: &SystemModel,
    found: &[UnboundedCall],
) -> Result<(), UnboundedCallsRefused> {
    let refused: Vec<_> = found
        .iter()
        .filter(|f| f.refused_when_supervised)
        .cloned()
        .collect();
    let supervised = crate::derive::supervised_nodes(model);
    if refused.is_empty() || supervised.is_empty() {
        return Ok(());
    }
    Err(UnboundedCallsRefused {
        supervised,
        refused,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ResolvedSchedTask;

    fn sched_task(name: &str, priority: i64, members: &[&str]) -> ResolvedSchedTask {
        ResolvedSchedTask {
            name: name.to_string(),
            priority,
            stack_bytes: None,
            spin_period_us: None,
            preempt_threshold: None,
            time_slice_us: None,
            sched_class: None,
            class: None,
            period_us: None,
            budget_us: None,
            deadline_us: None,
            deadline_policy: None,
            core: None,
            members: members
                .iter()
                .map(|m| (m.to_string(), "g".to_string()))
                .collect(),
        }
    }

    /// Zephyr-direction table (lower number more urgent): `hi` at 5 holds
    /// `handler` and `peer`; `lo` at 8 holds `operator`.
    fn levels() -> ImageLevels {
        let table = ResolvedSchedTaskTable {
            sched_tasks: vec![
                sched_task("lo", 8, &["operator"]),
                sched_task("hi", 5, &["handler", "peer"]),
            ],
        };
        ImageLevels::from_sched_tasks(&table, true, ["handler", "peer", "operator"])
    }

    /// `handler` calls a server on `operator` (less urgent) and one on
    /// `peer` (its own level); `operator` calls one on `handler` (more
    /// urgent). Each client's call mode is `call`.
    fn model(call: Option<CallMode>) -> SystemModel {
        let mut m = SystemModel::default();
        for (svc, server, client) in [
            ("/down", "/s/operator/down", "/s/handler/down"),
            ("/same", "/s/peer/same", "/s/handler/same"),
            ("/up", "/s/handler/up", "/s/operator/up"),
        ] {
            m.structure.services.insert(
                svc.to_string(),
                ServiceWiring {
                    srv_type: "x/srv/T".to_string(),
                    server: vec![server.to_string()],
                    client: vec![client.to_string()],
                },
            );
            if call.is_some() {
                m.contracts.cli_endpoints.insert(
                    client.to_string(),
                    CliContract {
                        call,
                        ..Default::default()
                    },
                );
            }
        }
        m
    }

    /// A blocking call to a less urgent level and one to the client's own
    /// level are refused, each by name; the call up to a more urgent level
    /// passes.
    #[test]
    fn a_blocking_call_to_an_equal_or_less_urgent_level_is_refused() {
        let err = check_model(&model(Some(CallMode::Blocking)), &levels()).unwrap_err();
        assert_eq!(err.refused.len(), 2, "{err}");
        let msg = err.to_string();
        assert!(
            msg.contains("`/s/handler/down` calls `/s/operator/down`"),
            "{msg}"
        );
        assert!(msg.contains("priority inversion"), "{msg}");
        assert!(
            msg.contains("`/s/handler/same` calls `/s/peer/same`"),
            "{msg}"
        );
        assert!(msg.contains("deadlocks"), "{msg}");
        assert!(!msg.contains("/s/operator/up"), "{msg}");
    }

    /// The same pairs with `call: async` pass, and report nothing.
    #[test]
    fn an_async_call_passes() {
        assert_eq!(
            check_model(&model(Some(CallMode::Async)), &levels()),
            Ok(vec![])
        );
    }

    /// Give `client` a declared timeout.
    fn with_timeout(m: &mut SystemModel, client: &str) {
        m.contracts
            .cli_endpoints
            .get_mut(client)
            .unwrap()
            .timeout_ms = Some(100.0);
    }

    /// An async client with no `timeout` is reported by name, with the key to
    /// write; one that states it, one of another image, and a client that is
    /// not async are not.
    #[test]
    fn an_async_client_without_a_timeout_is_reported() {
        let mut m = model(Some(CallMode::Async));
        with_timeout(&mut m, "/s/handler/down");
        let got = unbounded_calls(&m, &levels());
        assert_eq!(refuse_if_supervised(&m, &got), Ok(()));
        assert_eq!(got[0].node, "/s/handler");
        assert_eq!(got[0].service, "/same");
        assert_eq!(
            got.iter().map(|f| f.client.as_str()).collect::<Vec<_>>(),
            ["/s/handler/same", "/s/operator/up"]
        );
        let line = got[0].render();
        assert!(
            line.contains("State `cli.same.timeout` on node `/s/handler`"),
            "{line}"
        );
        let other_image = ImageLevels::one_level(["peer"]);
        assert_eq!(unbounded_calls(&m, &other_image), []);
        for call in [None, Some(CallMode::Blocking)] {
            assert_eq!(unbounded_calls(&model(call), &levels()), []);
        }
    }

    /// On an image that supervises a deadline the same clients are refused,
    /// naming the supervised node; with every timeout stated it builds.
    #[test]
    fn an_async_client_without_a_timeout_is_refused_on_a_supervised_image() {
        let mut m = model(Some(CallMode::Async));
        m.contracts.node_paths.insert(
            "/s/peer/react".to_string(),
            ros_launch_manifest_model::PathContract {
                supervise: Some(ros_launch_manifest_model::SuperviseContract {
                    route_deadline_ms: 30.0,
                    reaction: "/s/peer/stop".to_string(),
                    mechanism: ros_launch_manifest_model::SuperviseMechanism::Timer,
                }),
                ..Default::default()
            },
        );
        with_timeout(&mut m, "/s/handler/down");
        with_timeout(&mut m, "/s/handler/same");
        let err = refuse_if_supervised(&m, &unbounded_calls(&m, &levels())).unwrap_err();
        assert_eq!(err.refused.len(), 1, "{err}");
        let msg = err.to_string();
        assert!(msg.contains("`supervise:` on `/s/peer`"), "{msg}");
        assert!(msg.contains("`/s/operator/up` calls `/up`"), "{msg}");
        with_timeout(&mut m, "/s/operator/up");
        assert_eq!(unbounded_calls(&m, &levels()), []);
    }

    /// With no `call:` stated the pairs are reported, never refused.
    #[test]
    fn an_unstated_call_is_reported_not_refused() {
        let reports = check_model(&model(None), &levels()).expect("unstated never refuses");
        assert_eq!(
            reports
                .iter()
                .map(|f| f.client.as_str())
                .collect::<Vec<_>>(),
            ["/s/handler/down", "/s/handler/same"]
        );
        assert!(reports[0].render().contains("states no `call:`"));
    }

    /// A single-executor image is one level: any blocking call inside it deadlocks,
    /// and a server outside the image is not checked.
    #[test]
    fn a_single_executor_image_is_one_level() {
        let one = ImageLevels::one_level(["handler", "peer", "operator"]);
        let err = check_model(&model(Some(CallMode::Blocking)), &one).unwrap_err();
        assert_eq!(err.refused.len(), 3);
        assert!(
            err.refused
                .iter()
                .all(|f| matches!(f.relation, Relation::SameLevel { .. }))
        );
        let outside = ImageLevels::one_level(["handler", "peer"]);
        let err = check_model(&model(Some(CallMode::Blocking)), &outside).unwrap_err();
        assert_eq!(err.refused.len(), 1, "only handler -> peer is in the image");
    }

    /// The direction follows the kernel: on a bigger-number-wins kernel the
    /// same priorities invert which call is refused. Two sched tasks at one
    /// priority preempt nothing, so that call is refused too.
    #[test]
    fn urgency_follows_the_kernels_direction() {
        let table = ResolvedSchedTaskTable {
            sched_tasks: vec![
                sched_task("lo", 8, &["operator"]),
                sched_task("hi", 5, &["handler", "peer"]),
            ],
        };
        let posix = ImageLevels::from_sched_tasks(&table, false, ["handler", "peer", "operator"]);
        let err = check_model(&model(Some(CallMode::Blocking)), &posix).unwrap_err();
        let clients: Vec<_> = err.refused.iter().map(|f| f.client.as_str()).collect();
        assert_eq!(clients, ["/s/handler/same", "/s/operator/up"]);
        let flat = ResolvedSchedTaskTable {
            sched_tasks: vec![
                sched_task("a", 5, &["operator"]),
                sched_task("b", 5, &["handler", "peer"]),
            ],
        };
        let flat = ImageLevels::from_sched_tasks(&flat, true, ["handler", "peer", "operator"]);
        assert_eq!(
            check_model(&model(Some(CallMode::Blocking)), &flat)
                .unwrap_err()
                .refused
                .len(),
            3
        );
    }

    /// An action client is checked the same way, from
    /// `action_cli_endpoints`; a node no sched task holds is reported.
    #[test]
    fn an_action_client_is_checked_and_an_unplaced_node_reported() {
        let mut m = SystemModel::default();
        m.structure.actions.insert(
            "/go".to_string(),
            ServiceWiring {
                srv_type: "x/action/Go".to_string(),
                server: vec!["/s/operator/go".to_string()],
                client: vec!["/s/handler/go".to_string(), "/s/stray/go".to_string()],
            },
        );
        m.contracts.action_cli_endpoints.insert(
            "/s/handler/go".to_string(),
            CliContract {
                call: Some(CallMode::Blocking),
                ..Default::default()
            },
        );
        let table = ResolvedSchedTaskTable {
            sched_tasks: vec![
                sched_task("lo", 8, &["operator"]),
                sched_task("hi", 5, &["handler"]),
            ],
        };
        let lv = ImageLevels::from_sched_tasks(&table, true, ["handler", "operator", "stray"]);
        let err = check_model(&m, &lv).unwrap_err();
        assert_eq!(err.refused.len(), 1);
        assert!(err.to_string().contains("action client `/s/handler/go`"));
        m.contracts.action_cli_endpoints.clear();
        let reports = check_model(&m, &lv).unwrap();
        assert!(
            reports
                .iter()
                .any(|f| matches!(&f.relation, Relation::Unplaced { node } if node == "stray")),
            "{reports:?}"
        );
    }
}
