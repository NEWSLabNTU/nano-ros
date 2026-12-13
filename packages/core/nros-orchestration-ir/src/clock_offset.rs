//! How far apart two clocks may be when a time stamp crosses between them.
//!
//! A message's `header.stamp` is written by one clock and judged by another:
//! the contract monitors that measure an age (the epoch clock minus the stamp) read the
//! image's epoch clock against a stamp that may have been written on another
//! device, or by a node running on simulated time. The measured age is then
//! off by up to the offset between the two clocks, in either direction. This
//! module states that offset for each stamped topic an image judges, as a
//! fact with its source, so an analysis can charge it or name it as a gap.
//!
//! The rule for one image and one topic:
//!
//! - **One clock** only when the stamp provably comes from this image's own
//!   epoch clock: every node upstream of the topic (the publishers, the
//!   publishers of what they subscribe to, and so on) runs in this image, and
//!   none of them runs on simulated time. A topic that some node upstream
//!   receives from outside the image may carry an outside stamp, because ROS
//!   nodes conventionally forward the stamp of their input. Two images on the
//!   same board TYPE are never one clock: an image names a board type, not
//!   an instance.
//! - **Bounded** when the stamp may come from outside and every network the
//!   image is on states a synchronisation with an offset bound. The bound is
//!   the largest of them, since the stamp may arrive over any.
//! - **Unstated** otherwise, naming what is missing. Never zero.

// RFC-0150 S8.R5r's clock-offset term and S7.R6's per-crossing fact; #6308.

use std::collections::{BTreeMap, BTreeSet};

use ros_launch_manifest_model::{ParamValue, SystemModel};
use serde::{Deserialize, Serialize};

/// How a network synchronises its devices' clocks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClockMethod {
    /// IEEE 802.1AS (gPTP) or another PTP profile.
    Gptp,
    /// NTP.
    Ntp,
    /// No synchronisation: the devices' clocks are independent.
    None,
}

impl ClockMethod {
    /// The word used in `[network.<n>.clock] sync`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Gptp => "gptp",
            Self::Ntp => "ntp",
            Self::None => "none",
        }
    }
}

/// `[network.<name>.clock]` in a board network file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClockSync {
    /// How the devices on the network are synchronised.
    pub sync: ClockMethod,
    /// The bound on the offset between any two clocks on the network, µs.
    /// Absent: the method is named but its bound is not, so the offset is
    /// still unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset_bound_us: Option<u64>,
}

/// The offset between the clock that wrote a topic's stamps and the clock
/// that judges them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub enum OffsetFact {
    /// Both are this image's epoch clock: the offset is zero.
    OneClock,
    /// Bounded by the synchronisation of the image's networks.
    Bounded {
        /// The bound, µs.
        us: u64,
        /// Where it comes from: each network and its method.
        source: String,
    },
    /// Nobody states a bound.
    Unstated {
        /// What is missing, and where to state it.
        why: String,
    },
}

impl OffsetFact {
    /// The bound, µs, when there is one.
    #[must_use]
    pub fn us(&self) -> Option<u64> {
        match self {
            Self::OneClock => Some(0),
            Self::Bounded { us, .. } => Some(*us),
            Self::Unstated { .. } => None,
        }
    }
}

/// One stamped topic an image judges, and the offset its stamps carry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct StampCrossing {
    /// The topic.
    pub topic: String,
    /// The nodes upstream of it that run in another image or on simulated
    /// time: why it is not one clock. Empty when it is.
    pub foreign: Vec<String>,
    /// The offset.
    pub bound: OffsetFact,
}

/// The networks an image is on, with what each states about its clock.
/// `None`: the road does not know the image's networks.
pub type ImageClocks = Option<BTreeMap<String, Option<ClockSync>>>;

/// The crossing for each of `topics`, in their order, deduplicated.
#[must_use]
pub fn stamp_crossings<'a>(
    model: &SystemModel,
    topics: impl IntoIterator<Item = &'a str>,
    clocks: &ImageClocks,
) -> Vec<StampCrossing> {
    let mut seen = BTreeSet::new();
    topics
        .into_iter()
        .filter(|t| seen.insert(*t))
        .map(|topic| {
            let foreign = foreign_upstream(model, topic);
            let bound = if foreign.is_empty() {
                OffsetFact::OneClock
            } else {
                network_bound(clocks)
            };
            StampCrossing {
                topic: topic.to_string(),
                foreign,
                bound,
            }
        })
        .collect()
}

/// The reasons a stamp on `topic` may come from another clock: an upstream
/// topic nobody in the image publishes (`<topic> (from outside the image)`),
/// or an upstream node on simulated time (`<node> (simulated time)`).
fn foreign_upstream(model: &SystemModel, topic: &str) -> Vec<String> {
    let topics = &model.structure.topics;
    let mut out = BTreeSet::new();
    let mut visited = BTreeSet::new();
    let mut stack = vec![topic.to_string()];
    while let Some(t) = stack.pop() {
        if !visited.insert(t.clone()) {
            continue;
        }
        let publishers = topics
            .get(&t)
            .map(|w| w.publishers.as_slice())
            .unwrap_or(&[]);
        if publishers.is_empty() {
            out.insert(format!("{t} (from outside the image)"));
            continue;
        }
        for ep in publishers {
            let node = crate::contract_monitors::row_node_fqn(ep);
            if on_sim_time(model, node) {
                out.insert(format!("{node} (simulated time)"));
            }
            // Everything the publishing node takes in may be the stamp it
            // forwards.
            for (input, w) in topics {
                if w.subscribers
                    .iter()
                    .any(|s| crate::contract_monitors::row_node_fqn(s) == node)
                {
                    stack.push(input.clone());
                }
            }
        }
    }
    out.into_iter().collect()
}

/// Whether `node` reads simulated time: `use_sim_time` set true.
fn on_sim_time(model: &SystemModel, node: &str) -> bool {
    model
        .structure
        .nodes
        .get(node)
        .and_then(|n| n.params.get("use_sim_time"))
        .is_some_and(|v| matches!(v, ParamValue::Bool(true)))
}

/// The bound every one of the image's networks states, or what is missing.
fn network_bound(clocks: &ImageClocks) -> OffsetFact {
    let Some(networks) = clocks else {
        return OffsetFact::Unstated {
            why: "the build does not know the image's networks".into(),
        };
    };
    if networks.is_empty() {
        return OffsetFact::Unstated {
            why: "the image states no network, so nothing bounds the offset to the clock that \
                  wrote the stamp"
                .into(),
        };
    }
    let mut max = 0;
    let mut source = Vec::new();
    for (name, clock) in networks {
        match clock {
            None => {
                return OffsetFact::Unstated {
                    why: format!("network `{name}` states no `[network.{name}.clock]`"),
                };
            }
            Some(ClockSync {
                sync: ClockMethod::None,
                ..
            }) => {
                return OffsetFact::Unstated {
                    why: format!("network `{name}` synchronises no clocks (`sync = \"none\"`)"),
                };
            }
            Some(ClockSync {
                sync,
                offset_bound_us: None,
            }) => {
                return OffsetFact::Unstated {
                    why: format!(
                        "network `{name}` names `sync = \"{}\"` but no `offset_bound_us`",
                        sync.as_str()
                    ),
                };
            }
            Some(ClockSync {
                sync,
                offset_bound_us: Some(us),
            }) => {
                max = max.max(*us);
                source.push(format!("network `{name}` ({}, {us} us)", sync.as_str()));
            }
        }
    }
    OffsetFact::Bounded {
        us: max,
        source: source.join(", "),
    }
}

#[cfg(test)]
mod tests;
