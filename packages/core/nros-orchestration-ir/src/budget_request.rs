//! Each callback's budget request, β(κ) (S5.R13 to S5.R15).
//!
//! The one per-callback budget. A served input asks for its reservation; a
//! protected periodic or sporadic callback with a known cost asks for that
//! cost to be enforced (or monitored: which one is the assurance plan's
//! choice); everything else asks for nothing. How a port realizes the
//! request (a kernel reservation, executor accounting, an overrun check) is
//! S6's business, not this one's.

use ros_launch_manifest_model::SystemModel;
use serde::Serialize;
use std::collections::BTreeSet;

use crate::callback_record::{M1, ReleaseKind};

/// β(κ). Times in microseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case", tag = "kind")]
pub enum BudgetRequest {
    /// S5.R13: a served input, the reservation (Q, P).
    Reserve { q_us: u64, p_us: u64 },
    /// S5.R14: a protected callback's cost C, checked per release.
    Enforce { c_us: u64 },
    /// S5.R15: nothing to enforce.
    None,
}

/// One callback's request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CallbackBudget {
    /// The callback id, as [`crate::callback_record::CallbackRecord::callback`].
    pub callback: String,
    pub request: BudgetRequest,
}

/// β(κ) for every callback of M1, in `m1.callbacks` order.
///
/// A callback is protected when it states its deadline, or runs a path the
/// contract supervises (`supervise:`): the same two reasons the capped
/// level merge will not add blocking to it.
pub fn budget_requests(m1: &M1, model: &SystemModel) -> Vec<CallbackBudget> {
    let protected = protected_callbacks(m1, model);
    m1.callbacks
        .iter()
        .map(|r| {
            let request = match (r.release, r.budget_us, r.budget_period_us, r.exec_us) {
                (ReleaseKind::Served, Some(q_us), Some(p_us), _) => {
                    BudgetRequest::Reserve { q_us, p_us }
                }
                (ReleaseKind::Periodic | ReleaseKind::Sporadic, _, _, Some(c_us))
                    if protected.contains(&r.callback) =>
                {
                    BudgetRequest::Enforce { c_us }
                }
                _ => BudgetRequest::None,
            };
            CallbackBudget {
                callback: r.callback.clone(),
                request,
            }
        })
        .collect()
}

/// The protected callbacks of M1: each states its deadline, or runs a path
/// the contract supervises (`supervise:`).
pub fn protected_callbacks(m1: &M1, model: &SystemModel) -> BTreeSet<String> {
    let supervised = |callback: &str| {
        m1.carried(callback).any(|p| {
            model
                .contracts
                .node_paths
                .get(p)
                .is_some_and(|c| c.supervise.is_some())
        })
    };
    m1.callbacks
        .iter()
        .filter(|r| r.deadline_stated || supervised(&r.callback))
        .map(|r| r.callback.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use ros_launch_manifest_model::{
        Contracts, NodeInstance, PathContract, Structure, SubContract, SuperviseContract,
        SuperviseMechanism, SystemModel, TopicWiring,
    };
    use ros_launch_manifest_sched::EffectiveTrigger;

    use super::*;
    use crate::{
        callback_record::s1,
        wcet::{BoundaryWcet, WcetProfile},
    };

    /// `/n` with a timer stating its latency, a timer stating none, and a
    /// served subscription; a 1 MHz profile gives the timers C = 1500 µs.
    fn setup() -> (SystemModel, WcetProfile) {
        let mut m = SystemModel {
            structure: Structure::default(),
            contracts: Contracts::default(),
            ..Default::default()
        };
        m.structure.nodes.insert(
            "/n".into(),
            NodeInstance {
                scope: "/".into(),
                ..Default::default()
            },
        );
        for (path, lat) in [("tight", Some(50.0)), ("loose", None)] {
            m.contracts.node_paths.insert(
                format!("/n/{path}"),
                PathContract {
                    trigger: Some(EffectiveTrigger::Timer { rate_hz: 10.0 }),
                    max_latency_ms: lat,
                    ..Default::default()
                },
            );
        }
        m.structure.topics.insert(
            "/in".into(),
            TopicWiring {
                msg_type: "std_msgs/msg/Empty".into(),
                subscribers: vec!["/n/served".into()],
                ..Default::default()
            },
        );
        m.contracts.sub_endpoints.insert(
            "/n/served".into(),
            SubContract {
                budget_ms: Some(2.0),
                budget_period_ms: Some(100.0),
                ..Default::default()
            },
        );
        let bound = BoundaryWcet {
            suspension: None,
            min_observed_cycles: 100,
            max_observed_cycles: 1_500,
            iterations: 10,
            bound_cycles: None,
            bound_method: None,
        };
        let profile = WcetProfile {
            cpu: "cortex-m7".into(),
            clock_hz: Some(1_000_000),
            profile: "release".into(),
            measured_at_commit: "a1b2c3d4e5f6".into(),
            counter_valid: true,
            source: "nros.wcet.measurements/1".into(),
            margin_percent: Some(0.0),
            coverage: None,
            pieces: Default::default(),
            hooks: Default::default(),
            boundaries: [
                ("/n/tight".to_string(), bound.clone()),
                ("/n/loose".to_string(), bound),
            ]
            .into_iter()
            .collect(),
        };
        (m, profile)
    }

    fn request(b: &[CallbackBudget], callback: &str) -> BudgetRequest {
        b.iter()
            .find(|c| c.callback == callback)
            .unwrap_or_else(|| panic!("no {callback} in {b:?}"))
            .request
    }

    #[test]
    fn each_release_gets_its_budget_request() {
        let (m, profile) = setup();
        let b = budget_requests(&s1(&m, Some(&profile)), &m);
        assert_eq!(
            request(&b, "/n/served"),
            BudgetRequest::Reserve {
                q_us: 2_000,
                p_us: 100_000
            }
        );
        assert_eq!(
            request(&b, "/n/tight"),
            BudgetRequest::Enforce { c_us: 1_500 }
        );
        // Unprotected: nothing to enforce, though its C is known.
        assert_eq!(request(&b, "/n/loose"), BudgetRequest::None);
        // A protected callback with no C has nothing to enforce either.
        let b = budget_requests(&s1(&m, None), &m);
        assert_eq!(request(&b, "/n/tight"), BudgetRequest::None);
    }

    #[test]
    fn a_supervised_path_protects_its_callback() {
        let (mut m, profile) = setup();
        m.contracts
            .node_paths
            .get_mut("/n/loose")
            .expect("path")
            .supervise = Some(SuperviseContract {
            route_deadline_ms: 100.0,
            reaction: "stop".into(),
            mechanism: SuperviseMechanism::Timer,
        });
        let b = budget_requests(&s1(&m, Some(&profile)), &m);
        assert_eq!(
            request(&b, "/n/loose"),
            BudgetRequest::Enforce { c_us: 1_500 }
        );
    }
}
