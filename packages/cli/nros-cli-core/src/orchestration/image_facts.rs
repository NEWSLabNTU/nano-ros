//! #6319 -- facts about an image that the scheduling derivation needs and may
//! not look up itself.
//!
//! The derivation lives in a core crate, and a core crate names no backend
//! (RFC-0071). Whether an arrival waits one more executor pass (RFC-0150
//! S7.R2b) is a property of the backend's dispatch, so the backend states it
//! in its `nros-rmw.toml` (`[rmw.facts] arrival_waits_a_pass`). This module is
//! the road side that resolves the image's RMW through the index and asks for
//! the fact by key, on the same pattern as `service_facts`. A backend that
//! does not state it, an RMW the index cannot resolve, or an image whose RMW
//! is not known all give `None`, which the analysis reports as a gap: unknown
//! is never read as either answer.

use nros_orchestration_ir::derive::ImageFacts;

/// The `[rmw.facts]` key for whether an arrival waits one more pass.
pub const ARRIVAL_WAITS_A_PASS: &str = "arrival_waits_a_pass";

/// The facts for an image on `rmw`, resolved through `rmws`.
pub fn image_facts(
    rmws: &crate::orchestration::rmw_index::RmwIndex,
    rmw: Option<&str>,
) -> ImageFacts {
    image_facts_with(rmw, |name| {
        rmws.resolve(name).ok()?.states_fact(ARRIVAL_WAITS_A_PASS)
    })
}

/// [`image_facts`] with the fact lookup injected, for tests.
pub fn image_facts_with(
    rmw: Option<&str>,
    arrival_waits_a_pass: impl Fn(&str) -> Option<bool>,
) -> ImageFacts {
    ImageFacts {
        arrival_waits_a_pass: rmw.filter(|r| !r.is_empty()).and_then(arrival_waits_a_pass),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_rmw_or_an_unstated_fact_is_none() {
        assert_eq!(
            image_facts_with(None, |_| Some(true)).arrival_waits_a_pass,
            None
        );
        assert_eq!(
            image_facts_with(Some(""), |_| Some(true)).arrival_waits_a_pass,
            None
        );
        assert_eq!(
            image_facts_with(Some("acme"), |_| None).arrival_waits_a_pass,
            None
        );
        assert_eq!(
            image_facts_with(Some("acme"), |_| Some(false)).arrival_waits_a_pass,
            Some(false)
        );
    }

    /// The in-tree backends' own descriptors, through the real index: the
    /// slot-dispatching ones wait a pass, the queueing ones do not.
    #[test]
    fn the_in_tree_backends_state_the_fact() {
        let idx = cargo_nano_ros::rmw_resolver::test_support::in_tree_index();
        let fact = |rmw| image_facts(&idx, Some(rmw)).arrival_waits_a_pass;
        assert_eq!(fact("xrce"), Some(true));
        assert_eq!(fact("uorb"), Some(true));
        assert_eq!(fact("zenoh"), Some(false));
        assert_eq!(fact("cyclonedds"), Some(false));
        assert_eq!(fact("no-such-rmw"), None);
    }
}
