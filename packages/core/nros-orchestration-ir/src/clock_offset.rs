//! How far apart two clocks may be when a time stamp crosses between them.
//!
//! A message's `header.stamp` is written by one clock and judged by another:
//! the contract monitors that measure an age (the epoch clock minus the
//! stamp) read the image's epoch clock against a stamp that may have been
//! written on another device, or by a node running on simulated time. The
//! measured age is then off by up to the offset between the two clocks, in
//! either direction. This module states that offset for each stamped topic an
//! image judges, as a fact with its source, so an analysis can charge it or
//! name it as a gap.
//!
//! The rule for one image and one topic:
//!
//! - **One clock** only when the stamp provably comes from this image's own
//!   epoch clock:
//!   - every node upstream of the topic (its publishers, the publishers of
//!     what they subscribe to, and so on) is a node of this image's model, on
//!     its real-time clock rather than simulated time (`use_sim_time` as
//!     resolved, parameter files included). ROS nodes conventionally forward
//!     the stamp of their input, so a topic received from outside anywhere
//!     upstream may carry an outside stamp;
//!   - and no other image of the bringup may run alongside this one. The
//!     model is one image's launch, so a sibling image running at the same
//!     time could publish any of its topics. Only images declared together
//!     in one `[image_alternatives]` group never run together.
//!
//!   Two images on the same board TYPE are never one clock: an image names a
//!   board type, not an instance.
//! - **Bounded** when the stamp may come from elsewhere and every network the
//!   image is on states a synchronisation with an offset bound. A network's
//!   `offset_bound_us` bounds the offset between any clock on it and any
//!   clock whose stamps can reach it, through a gateway or not, so the stamp
//!   is covered over whichever network it arrives; the bound is the largest
//!   of them.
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
    /// The bound, µs, on the offset between any clock on the network and any
    /// clock whose stamps can reach it, through a gateway or not. Absent: the
    /// method is named but its bound is not, so the offset is still unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset_bound_us: Option<u64>,
}

/// What a road knows about an image's clock: its networks and the images
/// that may run alongside it. Each field `None` is unknown, never empty.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClockFacts {
    /// The networks the image is on, with what each states about its clock.
    pub networks: Option<BTreeMap<String, Option<ClockSync>>>,
    /// The other images of the bringup that may run at the same time as this
    /// one: every image not declared with it in one `[image_alternatives]`
    /// group.
    pub alongside: Option<Vec<String>>,
}

/// Why a stamp on a topic may come from a clock that is not the image's own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
#[non_exhaustive]
pub enum Foreign {
    /// An upstream topic no node of the image publishes.
    Outside {
        /// The topic.
        topic: String,
    },
    /// An upstream node that runs on simulated time.
    SimTime {
        /// The node.
        node: String,
    },
    /// An upstream publisher the model names but does not describe.
    UnknownNode {
        /// The node.
        node: String,
    },
    /// Images that may run alongside this one and publish the topic too.
    Alongside {
        /// The images.
        images: Vec<String>,
    },
    /// The road does not know which images may run alongside this one.
    AlongsideUnknown,
}

impl std::fmt::Display for Foreign {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Outside { topic } => write!(f, "{topic} comes from outside the image"),
            Self::SimTime { node } => write!(f, "{node} runs on simulated time"),
            Self::UnknownNode { node } => write!(f, "{node} is not described by the model"),
            Self::Alongside { images } => write!(
                f,
                "image(s) {} may run alongside and publish it",
                images.join(", ")
            ),
            Self::AlongsideUnknown => {
                write!(f, "the build does not know which images may run alongside")
            }
        }
    }
}

/// The offset between the clock that wrote a topic's stamps and the clock
/// that judges them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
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
    /// Why it is not one clock. Empty when it is.
    pub foreign: Vec<Foreign>,
    /// The offset.
    pub bound: OffsetFact,
}

/// The crossing for each of `topics`, in their order, deduplicated.
#[must_use]
pub fn stamp_crossings<'a>(
    model: &SystemModel,
    topics: impl IntoIterator<Item = &'a str>,
    clocks: &ClockFacts,
) -> Vec<StampCrossing> {
    let mut seen = BTreeSet::new();
    topics
        .into_iter()
        .filter(|t| seen.insert(*t))
        .map(|topic| {
            let mut foreign = foreign_upstream(model, topic);
            match &clocks.alongside {
                None => foreign.push(Foreign::AlongsideUnknown),
                Some(images) if !images.is_empty() => foreign.push(Foreign::Alongside {
                    images: images.clone(),
                }),
                Some(_) => {}
            }
            let bound = if foreign.is_empty() {
                OffsetFact::OneClock
            } else {
                network_bound(&clocks.networks)
            };
            StampCrossing {
                topic: topic.to_string(),
                foreign,
                bound,
            }
        })
        .collect()
}

/// The reasons a stamp on `topic` may come from another clock, found by
/// walking upstream through the image's model.
fn foreign_upstream(model: &SystemModel, topic: &str) -> Vec<Foreign> {
    let topics = &model.structure.topics;
    let mut out = Vec::new();
    let mut visited = BTreeSet::new();
    let mut nodes_seen = BTreeSet::new();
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
            out.push(Foreign::Outside { topic: t });
            continue;
        }
        for ep in publishers {
            let node = crate::contract_monitors::row_node_fqn(ep);
            if !nodes_seen.insert(node.to_string()) {
                continue;
            }
            match model.structure.nodes.get(node) {
                None => out.push(Foreign::UnknownNode {
                    node: node.to_string(),
                }),
                Some(n) if on_sim_time(&n.resolved_params(node)) => out.push(Foreign::SimTime {
                    node: node.to_string(),
                }),
                Some(_) => {}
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
    out
}

/// Whether resolved parameters set `use_sim_time` true. A launch may write
/// the value as a string.
fn on_sim_time(params: &BTreeMap<String, ParamValue>) -> bool {
    match params.get("use_sim_time") {
        Some(ParamValue::Bool(b)) => *b,
        Some(ParamValue::Str(s)) => s.eq_ignore_ascii_case("true"),
        _ => false,
    }
}

/// The bound every one of the image's networks states, or what is missing.
fn network_bound(networks: &Option<BTreeMap<String, Option<ClockSync>>>) -> OffsetFact {
    let Some(networks) = networks else {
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
