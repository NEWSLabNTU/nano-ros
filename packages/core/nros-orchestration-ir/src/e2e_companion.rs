//! A SystemModel's E2E protection, lowered to what a nano-ros image does with
//! it: the topics it receives or sends as companion frames, each with its Data
//! ID.
//!
//! The contract states a topic's Data ID (`topics.<t>.e2e: { data_id }`); the
//! target's platform file states how it is carried
//! (`realization.topics.<t>.e2e: { carrier: companion | native }`). For each
//! protected topic this image subscribes to or publishes:
//!
//! - `companion` is a row of the table [`render_companion_rs`] bakes, which
//!   the generated entry installs (`nros_node::companion`) before any
//!   subscription or publisher is created. A subscription receives the
//!   topic's frames; a publisher sends every sample on the topic and, as a
//!   frame, on its companion topic;
//! - `native` (nano-ros's own E2E header carrying the contract's Data ID) is
//!   refused: a per-endpoint Data ID is not wired yet, and a protected topic
//!   is never received unprotected;
//! - no carrier is refused (`e2e-carrier-unstated`), as play_launch refuses it.
//!
//! A subscriber that states `e2e: required` on a topic with no Data ID is
//! refused too.
// GitHub #7325; publishers since GitHub #7382.

use crate::contract_monitors::{ContractRowError, RenderPaths, row_node_fqn};

/// What a companion frame adds to the message it carries, which every
/// subscription on a companion topic is sized for; the runtime's own number
/// (`nros_rmw::companion_layout`), so the build and the run agree.
// GitHub #7556.
pub use nros_rmw::companion_layout::RECEIVE_OVERHEAD_BYTES;
use ros_launch_manifest_model::{E2eCarrier, SystemModel};

/// One topic this image receives or sends as companion frames.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct CompanionRow {
    /// The original topic, fully resolved.
    pub topic: String,
    /// The Data ID its frames carry.
    pub data_id: u16,
    /// A subscriber of this image on the topic states `e2e: required`.
    pub required: bool,
    /// What a plain subscription on the topic gets at registration: always
    /// [`PlainLevel::DenyWithoutSink`] for a [`Self::required`] row, otherwise the
    /// image's level for `e2e-plain-subscription` once the road applies it
    /// ([`apply_plain_level`]); [`PlainLevel::Warn`] until then.
    pub plain: PlainLevel,
}

/// What a plain subscription on a companion topic gets (one registered without
/// the safety form, so its callback is never told about a refused frame): the
/// runtime's `PlainSubscription`, which a generated table states per row.
// GitHub #7556 follow-up (manager ruling 2026-12-23): NROS-0067.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PlainLevel {
    /// Created; a warning is logged once.
    #[default]
    Warn,
    /// Refused at registration.
    Deny,
    /// Created, with nothing logged.
    Allow,
    /// Created only if the image has installed its fault sink by then, so
    /// every withheld or refused sample is reported; refused otherwise. What
    /// a row a subscriber requires gets, whatever the image's lint level.
    DenyWithoutSink,
}

impl PlainLevel {
    /// The C table's value (`RCLC_E2E_COMPANION_PLAIN_*`): `0` warn, `1`
    /// deny, `2` allow, `3` deny without a sink.
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::Warn => 0,
            Self::Deny => 1,
            Self::Allow => 2,
            Self::DenyWithoutSink => 3,
        }
    }

    /// The runtime's variant name (`PlainSubscription::<name>`).
    #[must_use]
    pub const fn rust_variant(self) -> &'static str {
        match self {
            Self::Warn => "Warn",
            Self::Deny => "Deny",
            Self::Allow => "Allow",
            Self::DenyWithoutSink => "DenyWithoutSink",
        }
    }
}

/// Set every row a subscriber does not require to `level`, the image's level
/// for `e2e-plain-subscription` (after its `[lints]` table and the safety
/// profile). A required row keeps [`PlainLevel::DenyWithoutSink`]: the
/// subscriber's own statement is not a lint the image can lower.
pub fn apply_plain_level(rows: &mut [CompanionRow], level: PlainLevel) {
    // GitHub #7719 (user ruling 2026-12-25) -- a plain subscription is never
    // handed a repeated or late message, and every frame that is not valid
    // reaches the image's fault sink. So on a required row it stands exactly
    // when that sink is installed: the runtime checks it at registration.
    for r in rows.iter_mut().filter(|r| !r.required) {
        r.plain = level;
    }
}

/// The companion rows of `model` for the image whose nodes `keep` admits (by
/// node FQN, `/ns/node`; the model spans the whole system): one per protected
/// topic with a subscriber or a publisher on a kept node and carrier
/// `companion`, in topic order. Refuses such a topic whose carrier is `native` or unstated, and an
/// `e2e: required` subscriber of a kept node on an unprotected topic.
pub fn companion_rows(
    model: &SystemModel,
    keep: impl Fn(&str) -> bool,
) -> Result<Vec<CompanionRow>, ContractRowError> {
    let mut required_topics = std::collections::BTreeSet::new();
    for (ep_ref, c) in &model.contracts.sub_endpoints {
        if !c.e2e_required || !keep(row_node_fqn(ep_ref)) {
            continue;
        }
        let topic = model
            .structure
            .topics
            .iter()
            .find(|(_, w)| w.subscribers.iter().any(|p| p == ep_ref))
            .map(|(t, _)| t.as_str());
        let protected = topic
            .and_then(|t| model.contracts.topics.get(t))
            .is_some_and(|tc| tc.e2e.is_some());
        if !protected {
            return Err(ContractRowError(format!(
                "SystemModel: subscriber '{ep_ref}' requires E2E protection (`e2e: required`), \
                 and its topic{} states no Data ID (`topics.<t>.e2e: {{ data_id }}`)",
                topic.map(|t| format!(" '{t}'")).unwrap_or_default()
            )));
        }
        if let Some(t) = topic {
            required_topics.insert(t.to_string());
        }
    }
    let mut rows = Vec::new();
    for (topic, tc) in &model.contracts.topics {
        let Some(e2e) = tc.e2e else { continue };
        // GitHub #7382 -- a kept publisher sends the topic's frames as well as
        // the topic, so a published topic is a row as a subscribed one is.
        let here = model.structure.topics.get(topic).is_some_and(|w| {
            w.subscribers
                .iter()
                .chain(&w.publishers)
                .any(|ep| keep(row_node_fqn(ep)))
        });
        if !here {
            continue;
        }
        match e2e.carrier {
            Some(E2eCarrier::Companion) => {
                let required = required_topics.contains(topic);
                rows.push(CompanionRow {
                    topic: topic.clone(),
                    data_id: e2e.data_id,
                    required,
                    plain: if required {
                        PlainLevel::DenyWithoutSink
                    } else {
                        PlainLevel::Warn
                    },
                });
            }
            Some(E2eCarrier::Native) => {
                return Err(ContractRowError(format!(
                    "SystemModel: topic '{topic}' is protected (Data ID {:#06x}) with carrier \
                     `native`, and nano-ros does not carry a contract's Data ID in its own E2E \
                     header yet; state `carrier: companion` in this target's platform file \
                     (`realization.topics.<t>.e2e`)",
                    e2e.data_id
                )));
            }
            None => {
                return Err(ContractRowError(format!(
                    "SystemModel: topic '{topic}' is protected (Data ID {:#06x}) and this \
                     target's platform file states no carrier (e2e-carrier-unstated); state \
                     `realization.topics.<t>.e2e: {{ carrier: companion }}`",
                    e2e.data_id
                )));
            }
        }
    }
    Ok(rows)
}

/// Refuse, on a road that installs no companion table (`road` names it), a
/// model in which this image subscribes to or publishes a companion-carried
/// topic: built there, a subscription would open the original topic and wait
/// for samples the stock publisher sends only as frames, and a publisher would
/// send no frame for a protected receiver to check. Carries
/// [`companion_rows`]' refusals too.
///
/// "This image" is the nodes the model places here
/// ([`crate::overlay::placed_here`]), the same nodes the road builds: a
/// companion topic only a node placed elsewhere uses is not this road's
/// refusal.
pub fn refuse_unwired(model: &SystemModel, road: &str) -> Result<(), ContractRowError> {
    // GitHub #7458 -- the nodes this road builds, not the whole system.
    let rows = companion_rows(model, |n| crate::overlay::placed_here(model, n))?;
    match rows.first() {
        None => Ok(()),
        Some(r) => Err(ContractRowError(format!(
            "SystemModel: this image receives or sends {} topic(s) as E2E companion frames \
             (first: '{}', Data ID {:#06x}), and the {road} road does not install a \
             companion table; build the image with a generated entry (`nros::main!`, \
             or a C/C++ `nano_ros_entry`), which installs it",
            rows.len(),
            r.topic,
            r.data_id
        ))),
    }
}

/// Render the companion table and its installer for the generated entry:
/// `NROS_COMPANION_TOPICS`, a compile-time assertion that the build can
/// receive and send companion frames, and `nros_install_companions()`, to
/// call before any subscription or publisher is created. No rows render nothing, so an image with no
/// protected topic names no companion item.
pub fn render_companion_rs(rows: &[CompanionRow], paths: RenderPaths) -> String {
    if rows.is_empty() {
        return String::new();
    }
    let c = paths.companion;
    let mut out = String::new();
    out.push_str(
        "// GENERATED: the topics this image receives or sends as E2E companion frames.\n",
    );
    out.push_str(&format!(
        "pub static NROS_COMPANION_TOPICS: {c}::CompanionTable = {c}::CompanionTable {{\n    topics: &[\n"
    ));
    for r in rows {
        // The default level renders bare, so an image with no lint opinion
        // reads as it always has.
        let plain = match r.plain {
            PlainLevel::Warn => String::new(),
            other => format!(
                ".with_plain({c}::PlainSubscription::{})",
                other.rust_variant()
            ),
        };
        out.push_str(&format!(
            "        {c}::CompanionTopic::new({:?}, {:#06x}){plain},\n",
            r.topic, r.data_id
        ));
    }
    out.push_str("    ],\n};\n");
    out.push_str(&format!(
        "const _: () = assert!(\n    {c}::ENABLED,\n    \"this contract protects {n} topic(s) this image uses with E2E companion frames: \
         build with the `safety-e2e` feature\"\n);\n",
        n = rows.len()
    ));
    out.push_str(&format!(
        "pub fn nros_install_companions() {{\n    {c}::set_companion_table(&NROS_COMPANION_TOPICS);\n}}\n"
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ros_launch_manifest_model::{E2eContract, TopicContract, TopicWiring};

    /// Every node but the publisher's (`/planner`): this image subscribes.
    fn companion_rows_all(m: &SystemModel) -> Result<Vec<CompanionRow>, ContractRowError> {
        companion_rows(m, |n| n != "/planner")
    }

    fn model(carrier: Option<E2eCarrier>, subscribed: bool) -> SystemModel {
        let mut m = SystemModel::default();
        m.structure.topics.insert(
            "/planning/trajectory".into(),
            TopicWiring {
                msg_type: "autoware_planning_msgs/msg/Trajectory".into(),
                publishers: vec!["/planner/out".into()],
                subscribers: if subscribed {
                    vec!["/control/controller/trajectory".into()]
                } else {
                    vec![]
                },
                ..Default::default()
            },
        );
        m.contracts.topics.insert(
            "/planning/trajectory".into(),
            TopicContract {
                e2e: Some(E2eContract {
                    data_id: 0x0101,
                    carrier,
                }),
                ..Default::default()
            },
        );
        m
    }

    #[test]
    fn a_subscribed_companion_topic_is_a_row() {
        let rows = companion_rows_all(&model(Some(E2eCarrier::Companion), true)).unwrap();
        assert_eq!(
            rows,
            vec![CompanionRow {
                topic: "/planning/trajectory".into(),
                data_id: 0x0101,
                required: false,
                plain: PlainLevel::Warn,
            }]
        );
    }

    #[test]
    fn a_topic_this_image_only_publishes_is_a_row() {
        let rows = companion_rows(&model(Some(E2eCarrier::Companion), false), |n| {
            n == "/planner"
        })
        .unwrap();
        assert_eq!(
            rows,
            vec![CompanionRow {
                topic: "/planning/trajectory".into(),
                data_id: 0x0101,
                required: false,
                plain: PlainLevel::Warn,
            }]
        );
    }

    #[test]
    fn a_topic_no_kept_node_uses_is_not_a_row() {
        let rows =
            companion_rows(&model(Some(E2eCarrier::Companion), true), |n| n == "/other").unwrap();
        assert!(rows.is_empty());
    }

    #[test]
    fn a_subscriber_on_another_image_is_not_this_images_row() {
        let m = model(Some(E2eCarrier::Native), true);
        let rows = companion_rows(&m, |n| n != "/control/controller" && n != "/planner").unwrap();
        assert!(
            rows.is_empty(),
            "nor is its native carrier this image's refusal"
        );
    }

    #[test]
    fn a_road_without_the_table_refuses_a_companion_topic() {
        let mut m = model(Some(E2eCarrier::Companion), true);
        m.structure
            .topics
            .get_mut("/planning/trajectory")
            .unwrap()
            .publishers
            .clear();
        let e = refuse_unwired(&m, "C entry").unwrap_err();
        assert!(e.0.contains("C entry road"), "{}", e.0);
        assert!(
            !e.0.contains("  "),
            "a run of spaces in the message: {}",
            e.0
        );
        m.structure
            .topics
            .get_mut("/planning/trajectory")
            .unwrap()
            .subscribers
            .clear();
        assert!(refuse_unwired(&m, "C entry").is_ok());
        // A publisher alone is refused there too: it would send no frame.
        m.structure
            .topics
            .get_mut("/planning/trajectory")
            .unwrap()
            .publishers
            .push("/planner/out".into());
        assert!(refuse_unwired(&m, "C entry").is_err());
    }

    /// A node the model places elsewhere is not this road's: its companion
    /// topic refuses nothing here, and one placed here still refuses.
    // GitHub #7458.
    #[test]
    fn a_road_without_the_table_refuses_only_for_the_nodes_placed_here() {
        use ros_launch_manifest_model::Deploy;
        let mut m = model(Some(E2eCarrier::Companion), true);
        m.structure
            .topics
            .get_mut("/planning/trajectory")
            .unwrap()
            .publishers
            .clear();
        // The subscriber's node is placed elsewhere: this image has another.
        m.execution
            .deploy
            .insert("/other".into(), Deploy::default());
        assert!(
            refuse_unwired(&m, "C entry").is_ok(),
            "refused for a node placed elsewhere"
        );
        // Placed here, it is refused again.
        m.execution
            .deploy
            .insert("/control/controller".into(), Deploy::default());
        let e = refuse_unwired(&m, "C entry").unwrap_err();
        assert!(
            e.0.contains("this image receives or sends 1 topic"),
            "{}",
            e.0
        );
    }

    #[test]
    fn a_companion_topic_published_and_subscribed_here_is_one_row() {
        let rows = companion_rows(&model(Some(E2eCarrier::Companion), true), |_| true).unwrap();
        assert_eq!(rows.len(), 1);
    }

    #[test]
    fn a_native_carrier_on_a_published_topic_is_refused() {
        let e = companion_rows(&model(Some(E2eCarrier::Native), false), |n| n == "/planner")
            .unwrap_err();
        assert!(e.0.contains("carrier `native`"), "{}", e.0);
    }

    #[test]
    fn native_and_unstated_carriers_are_refused() {
        let e = companion_rows_all(&model(Some(E2eCarrier::Native), true)).unwrap_err();
        assert!(e.0.contains("carrier `native`"), "{}", e.0);
        let e = companion_rows_all(&model(None, true)).unwrap_err();
        assert!(e.0.contains("e2e-carrier-unstated"), "{}", e.0);
    }

    #[test]
    fn a_required_subscriber_on_an_unprotected_topic_is_refused() {
        let mut m = model(Some(E2eCarrier::Companion), true);
        m.contracts
            .topics
            .get_mut("/planning/trajectory")
            .unwrap()
            .e2e = None;
        m.contracts
            .sub_endpoints
            .entry("/control/controller/trajectory".into())
            .or_default()
            .e2e_required = true;
        let e = companion_rows_all(&m).unwrap_err();
        assert!(e.0.contains("e2e: required"), "{}", e.0);
    }

    /// GitHub #7556 follow-up, #7719 ruling -- a row a kept subscriber
    /// requires admits a plain subscription only with the fault sink
    /// installed, whatever the image's lint level; any other row
    /// takes the level the road applies, and renders it only when it is not
    /// the default.
    #[test]
    fn a_required_row_needs_the_sink_and_others_take_the_image_level() {
        let mut m = model(Some(E2eCarrier::Companion), true);
        let mut rows = companion_rows_all(&m).unwrap();
        assert_eq!(rows[0].plain, PlainLevel::Warn);
        assert!(!rows[0].required);
        assert!(
            !render_companion_rs(&rows, RenderPaths::NROS).contains("with_plain"),
            "the default level renders bare"
        );
        apply_plain_level(&mut rows, PlainLevel::Allow);
        assert!(
            render_companion_rs(&rows, RenderPaths::NROS)
                .contains(".with_plain(::nros::companion::PlainSubscription::Allow)")
        );

        m.contracts
            .sub_endpoints
            .entry("/control/controller/trajectory".into())
            .or_default()
            .e2e_required = true;
        let mut rows = companion_rows_all(&m).unwrap();
        assert!(rows[0].required);
        assert_eq!(rows[0].plain, PlainLevel::DenyWithoutSink);
        apply_plain_level(&mut rows, PlainLevel::Allow);
        assert_eq!(
            rows[0].plain,
            PlainLevel::DenyWithoutSink,
            "a lint level cannot lower it"
        );
        assert!(
            render_companion_rs(&rows, RenderPaths::NROS)
                .contains(".with_plain(::nros::companion::PlainSubscription::DenyWithoutSink)")
        );
        assert_eq!(PlainLevel::Deny.as_u8(), 1);
        assert_eq!(PlainLevel::DenyWithoutSink.as_u8(), 3);
    }

    #[test]
    fn rows_render_a_table_an_assertion_and_an_installer() {
        let rows = companion_rows_all(&model(Some(E2eCarrier::Companion), true)).unwrap();
        let rs = render_companion_rs(&rows, RenderPaths::NROS);
        assert!(
            rs.contains("::nros::companion::CompanionTopic::new(\"/planning/trajectory\", 0x0101)"),
            "{rs}"
        );
        assert!(rs.contains("::nros::companion::ENABLED"), "{rs}");
        assert!(
            rs.contains("set_companion_table(&NROS_COMPANION_TOPICS)"),
            "{rs}"
        );
        assert_eq!(render_companion_rs(&[], RenderPaths::NROS), "");
    }
}
