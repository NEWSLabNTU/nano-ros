//! The DECLARED-QoS rule: what happens when the QoS a registration asks for and
//! the QoS its contract declares disagree.
//!
//! ONE rule with two readers. The executor applies it to every registration at
//! run time (`nros_node::declared_qos::honour` / `honour_publisher`), and the
//! build applies it to the QoS the metadata probe recorded, when it joins the
//! probe's endpoints with the contract (the CLI's `contract_join`). A
//! registration the build accepts is therefore one the executor accepts, and a
//! registration the executor refuses is refused before the image exists.
//!
//! It lives here because the policies it ranks are this crate's types, and
//! both readers already depend on this crate.

use crate::{QoSDurabilityPolicy, QoSReliabilityPolicy};

/// How much a reliability ASKS FOR: the order the declared-QoS rule reads
/// "stronger" in. `None` is "states no opinion" -- `SystemDefault` hands the
/// choice to the middleware and `Unknown` is a read-back sentinel nobody
/// requests. `BestAvailable` defers to the graph at creation, which is no
/// fixed opinion either, so a declared value is free to settle it.
pub fn reliability_rank(r: QoSReliabilityPolicy) -> Option<u8> {
    match r {
        QoSReliabilityPolicy::BestEffort => Some(0),
        QoSReliabilityPolicy::Reliable => Some(1),
        QoSReliabilityPolicy::SystemDefault
        | QoSReliabilityPolicy::Unknown
        | QoSReliabilityPolicy::BestAvailable => None,
    }
}

/// How much a durability ASKS FOR. See [`reliability_rank`].
pub fn durability_rank(d: QoSDurabilityPolicy) -> Option<u8> {
    match d {
        QoSDurabilityPolicy::Volatile => Some(0),
        QoSDurabilityPolicy::TransientLocal => Some(1),
        QoSDurabilityPolicy::SystemDefault
        | QoSDurabilityPolicy::Unknown
        | QoSDurabilityPolicy::BestAvailable => None,
    }
}

/// Which side of a match an endpoint is on.
///
/// It decides ONE thing: which direction of a POLICY disagreement
/// [`policy_verdict`] may take. Depth is not a matched policy and is treated
/// the same on both sides ([`depth_refused`]). Reliability and durability are
/// request-vs-offered (RxO) matched, and the tolerant direction is OPPOSITE for
/// the two roles: a reader may ask for LESS than a writer offers, a writer may
/// offer MORE than a reader asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Subscription,
    Publisher,
}

impl Role {
    /// The role's noun, for a diagnostic.
    pub fn noun(self) -> &'static str {
        match self {
            Role::Subscription => "subscription",
            Role::Publisher => "publisher",
        }
    }

    /// Why a [`PolicyVerdict::Refuse`] refuses, in a diagnostic's words.
    pub fn refusal_reason(self) -> &'static str {
        match self {
            Role::Subscription => "widen what the code narrowed",
            Role::Publisher => {
                "weaken the offer below the call site's, and a reader asking for it stops matching"
            }
        }
    }
}

/// What the declared-QoS rule does with one POLICY column that disagrees.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyVerdict {
    /// Take the declaration and report the divergence.
    Take,
    /// Take the declaration silently: the call site stated no opinion.
    TakeSilently,
    /// Refuse the registration.
    Refuse,
}

/// THE rule for a policy disagreement, for both roles, in rank space (`None`
/// is "no opinion" -- see [`reliability_rank`]).
///
/// * **Subscription** -- refuse when the code asked for LESS than was declared
///   (taking would widen what the code narrowed); otherwise take, which lowers
///   the request into what the build reserved and is the direction RxO
///   tolerates for a reader.
/// * **Publisher** -- refuse when the code asked for MORE than was declared.
///   Taking would WEAKEN the offer below what the code asked, so a reader that
///   requests what the code offered stops matching -- an incompatible-QoS pair
///   never delivers -- while keeping the ask rides storage the build did not
///   reserve: a `transient_local` writer is a zenoh queryable slot plus its
///   retained samples, and a `reliable` one is XRCE's reliable stream history,
///   both counted from the declaration. Otherwise take: RAISING a writer's
///   offer keeps every reader that matched the lower one, and it is what the
///   build reserved.
///
/// So the two roles share the asymmetry's REASON -- never ride storage the
/// build did not reserve, never silently break a match -- and get opposite
/// directions from it, because RxO is directional.
pub fn policy_verdict(role: Role, asked: Option<u8>, declared: Option<u8>) -> PolicyVerdict {
    let (Some(asked), Some(declared)) = (asked, declared) else {
        return PolicyVerdict::TakeSilently;
    };
    let refuse = match role {
        Role::Subscription => asked < declared,
        Role::Publisher => asked > declared,
    };
    if refuse {
        PolicyVerdict::Refuse
    } else {
        PolicyVerdict::Take
    }
}

/// The DEPTH half of the rule, the same for both roles: a declared depth
/// DEEPER than the one asked is refused (taking it would widen a queue the
/// code narrowed); a shallower one is taken, because the build reserved the
/// declared number.
pub fn depth_refused(asked: u32, declared: u32) -> bool {
    declared > asked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_two_roles_refuse_in_opposite_directions() {
        let (lo, hi) = (Some(0), Some(1));
        assert_eq!(
            policy_verdict(Role::Subscription, lo, hi),
            PolicyVerdict::Refuse
        );
        assert_eq!(
            policy_verdict(Role::Subscription, hi, lo),
            PolicyVerdict::Take
        );
        assert_eq!(
            policy_verdict(Role::Publisher, hi, lo),
            PolicyVerdict::Refuse
        );
        assert_eq!(policy_verdict(Role::Publisher, lo, hi), PolicyVerdict::Take);
        assert_eq!(
            policy_verdict(Role::Publisher, None, hi),
            PolicyVerdict::TakeSilently
        );
    }

    #[test]
    fn only_a_deeper_declaration_refuses_the_depth() {
        assert!(depth_refused(1, 5));
        assert!(!depth_refused(10, 1));
        assert!(!depth_refused(5, 5));
    }
}
