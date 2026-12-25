//! A SystemModel's deadline-released reactions, lowered to the table a
//! generated entry installs ([`render_qos_deadline_rs`]): for each row of
//! [`crate::ftti_budget::qos_deadline_handlers`] on a node this image builds,
//! the subscription's topic, the reaction callback the missed deadline
//! dispatches and the deadline. The runtime keeps a deadline for each
//! subscription a row names (`nros_node::qos_deadline`), so a deadline is kept
//! exactly where the analysis charges one.
//!
//! The reaction callback is the reaction path's name on its node: a node's
//! path and the callback that runs it share a name.
// GitHub #7573.

use ros_launch_manifest_model::SystemModel;

use crate::contract_monitors::RenderPaths;

/// One deadline-released reaction, as the runtime matches it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct QosDeadlineRuntimeRow {
    /// The subscriber's node FQN.
    pub node_fqn: String,
    /// The topic the subscriber's endpoint is wired to, fully resolved.
    pub topic: String,
    /// The reaction callback's name on the node.
    pub reaction: String,
    /// The requested deadline, microseconds (at least 1).
    pub deadline_us: u64,
    /// The reaction's id in the model's reaction table
    /// ([`crate::contract_monitors::model_reaction_ids`]).
    pub reaction_id: u16,
}

/// The rows for the nodes `keep` admits (by FQN). A row whose endpoint has no
/// topic in the model's wiring is left out: no subscription opens it.
#[must_use]
pub fn runtime_rows(
    model: &SystemModel,
    keep: impl Fn(&str) -> bool,
) -> Vec<QosDeadlineRuntimeRow> {
    let ids = crate::contract_monitors::model_reaction_ids(model);
    crate::ftti_budget::qos_deadline_handlers(model)
        .into_iter()
        .filter(|h| keep(&h.node_fqn))
        .filter_map(|h| {
            let topic = model
                .structure
                .topics
                .iter()
                .find(|(_, w)| w.subscribers.contains(&h.sub_endpoint))
                .map(|(t, _)| t.clone())?;
            let reaction = h
                .reaction_path
                .strip_prefix(h.node_fqn.as_str())
                .and_then(|p| p.strip_prefix('/'))
                .unwrap_or(&h.reaction_path)
                .to_string();
            let deadline_us = ((h.deadline_ms * 1000.0).ceil() as u64).max(1);
            let reaction_id = ids
                .iter()
                .find(|(_, r)| *r == h.reaction_path)
                .map_or(0, |(id, _)| *id);
            Some(QosDeadlineRuntimeRow {
                node_fqn: h.node_fqn,
                topic,
                reaction,
                deadline_us,
                reaction_id,
            })
        })
        .collect()
}

/// Render the table and its installer for a generated Rust entry:
/// `NROS_QOS_DEADLINES` and `nros_install_qos_deadlines()`, to call before any
/// subscription is created. No rows render nothing.
#[must_use]
pub fn render_qos_deadline_rs(rows: &[QosDeadlineRuntimeRow], paths: RenderPaths) -> String {
    if rows.is_empty() {
        return String::new();
    }
    let q = paths.qos_deadline;
    let mut out = String::from(
        "// GENERATED: the subscriptions whose requested deadline releases a reaction.\n",
    );
    out.push_str(&format!(
        "pub static NROS_QOS_DEADLINES: {q}::QosDeadlineTable = {q}::QosDeadlineTable {{\n    rows: &[\n"
    ));
    for r in rows {
        out.push_str(&format!(
            "        {q}::QosDeadlineRow {{ node_fqn: {:?}, topic: {:?}, reaction: {:?}, deadline_us: {}, reaction_id: {} }},\n",
            r.node_fqn, r.topic, r.reaction, r.deadline_us, r.reaction_id
        ));
    }
    out.push_str("    ],\n};\n");
    out.push_str(&format!(
        "pub fn nros_install_qos_deadlines() {{\n    {q}::set_qos_deadline_table(&NROS_QOS_DEADLINES);\n}}\n"
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ros_launch_manifest_model::{DetectMechanism, OnViolationContract, Qos, TopicWiring};

    fn model() -> SystemModel {
        let mut m = SystemModel::default();
        m.structure.topics.insert(
            "/heartbeat".into(),
            TopicWiring {
                msg_type: "std_msgs/msg/Empty".into(),
                publishers: vec!["/beat/out".into()],
                subscribers: vec!["/watch/heartbeat".into()],
                ..Default::default()
            },
        );
        let c = m
            .contracts
            .sub_endpoints
            .entry("/watch/heartbeat".into())
            .or_default();
        c.qos = Some(Qos {
            deadline_ms: Some(30.5),
            ..Default::default()
        });
        c.on_violation = Some(OnViolationContract {
            on: vec![],
            reaction: "/watch/on_heartbeat_lost".into(),
            within_ms: None,
            mechanism: DetectMechanism::Qos,
        });
        m
    }

    #[test]
    fn a_row_carries_its_topic_reaction_callback_and_deadline() {
        let rows = runtime_rows(&model(), |_| true);
        assert_eq!(
            rows,
            [QosDeadlineRuntimeRow {
                node_fqn: "/watch".into(),
                topic: "/heartbeat".into(),
                reaction: "on_heartbeat_lost".into(),
                deadline_us: 30_500,
                reaction_id: 1,
            }]
        );
        assert!(
            runtime_rows(&model(), |n| n != "/watch").is_empty(),
            "not built here"
        );
        let rs = render_qos_deadline_rs(&rows, RenderPaths::NROS);
        assert!(rs.contains(
            "::nros::qos_deadline::QosDeadlineRow { node_fqn: \"/watch\", topic: \"/heartbeat\", \
             reaction: \"on_heartbeat_lost\", deadline_us: 30500, reaction_id: 1 }"
        ), "{rs}");
        assert!(
            rs.contains("set_qos_deadline_table(&NROS_QOS_DEADLINES)"),
            "{rs}"
        );
        assert!(render_qos_deadline_rs(&[], RenderPaths::NROS).is_empty());
    }
}
