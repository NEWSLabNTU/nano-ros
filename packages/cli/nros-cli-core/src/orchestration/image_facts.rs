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

use crate::orchestration::cargo_metadata_schema::{
    SystemToml, TimingProfile, TimingSelectionError,
};

/// The `[rmw.facts]` key for whether an arrival waits one more pass.
pub const ARRIVAL_WAITS_A_PASS: &str = "arrival_waits_a_pass";

/// The facts for an image on `rmw`, resolved through `rmws`, with the
/// timing profile it selects ([`timing_profile`]): its tick and kernel
/// overheads.
pub fn image_facts(
    rmws: &crate::orchestration::rmw_index::RmwIndex,
    rmw: Option<&str>,
    timing: Option<&TimingProfile>,
    lifecycle_activation_us: Option<u64>,
) -> ImageFacts {
    // #6309 -- the backend's start-up bounds, and the image's activation.
    let (session_us, discovery_us) = rmw
        .filter(|r| !r.is_empty())
        .and_then(|name| rmws.resolve(name).ok())
        .map_or((None, None), |r| r.startup_us());
    ImageFacts {
        timing: timing.cloned(),
        startup: nros_orchestration_ir::horizons::StartupFacts {
            session_us,
            discovery_us,
            lifecycle_activation_us,
        },
        ..image_facts_with(rmw, |name| {
            rmws.resolve(name).ok()?.states_fact(ARRIVAL_WAITS_A_PASS)
        })
    }
}

/// #6305 -- the timing profile `image` on `board` selects in `sys`, or
/// `None` when the road does not know the image or its board, or the image
/// selects none. A selection that names no profile, one that cannot be
/// believed, or another board's is an error.
pub fn timing_profile<'a>(
    sys: &'a SystemToml,
    image: Option<&str>,
    board: Option<&str>,
) -> Result<Option<&'a TimingProfile>, TimingSelectionError> {
    match (image, board) {
        (Some(image), Some(board)) => sys.timing_profile_for_image(image, board),
        _ => Ok(None),
    }
}

/// #6309 -- the activation time `image` states for its managed nodes,
/// `[image.<id>.startup] lifecycle_activation_us` over `[image_defaults]`.
pub fn lifecycle_activation_us(sys: &SystemToml, image: Option<&str>) -> Option<u64> {
    sys.image_for(image?)?.startup?.lifecycle_activation_us
}

/// [`image_facts`] with the fact lookup injected, for tests.
pub fn image_facts_with(
    rmw: Option<&str>,
    arrival_waits_a_pass: impl Fn(&str) -> Option<bool>,
) -> ImageFacts {
    ImageFacts {
        arrival_waits_a_pass: rmw.filter(|r| !r.is_empty()).and_then(arrival_waits_a_pass),
        timing: None,
        startup: Default::default(),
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

    /// #6305 -- the tick is the selected profile's, checked against the
    /// image's board; an image that selects none, or a road that does not
    /// know the image, has none.
    #[test]
    fn the_tick_is_the_selected_profiles_on_its_own_board() {
        let sys: SystemToml = toml::from_str(
            "[system]\nname = \"s\"\nrmw = \"zenoh\"\ndomain_id = 0\n\
             [timing.profiles.p]\nboard = \"mps2-an385\"\nsource = \"stated\"\ntick_us = 1000\n\
             [timing.select]\ntalker = \"p\"\nghost = \"nope\"\n",
        )
        .unwrap();
        let idx = cargo_nano_ros::rmw_resolver::test_support::in_tree_index();
        let tick = |image, board| {
            timing_profile(&sys, image, board).map(|p| {
                image_facts(&idx, Some("zenoh"), p, None)
                    .timing
                    .and_then(|t| t.tick_us)
            })
        };
        assert_eq!(tick(Some("talker"), Some("mps2-an385")), Ok(Some(1000)));
        assert_eq!(tick(Some("listener"), Some("mps2-an385")), Ok(None));
        assert_eq!(tick(None, Some("mps2-an385")), Ok(None));
        assert!(matches!(
            tick(Some("talker"), Some("native")),
            Err(TimingSelectionError::OtherBoard { .. })
        ));
        assert!(matches!(
            tick(Some("ghost"), Some("native")),
            Err(TimingSelectionError::UnknownProfile { .. })
        ));
    }

    /// The in-tree backends' own descriptors, through the real index: the
    /// slot-dispatching ones wait a pass, the queueing ones do not.
    #[test]
    fn the_in_tree_backends_state_the_fact() {
        let idx = cargo_nano_ros::rmw_resolver::test_support::in_tree_index();
        let fact = |rmw| image_facts(&idx, Some(rmw), None, None).arrival_waits_a_pass;
        assert_eq!(fact("xrce"), Some(true));
        assert_eq!(fact("uorb"), Some(true));
        assert_eq!(fact("zenoh"), Some(false));
        assert_eq!(fact("cyclonedds"), Some(false));
        assert_eq!(fact("no-such-rmw"), None);
    }

    /// #6309 -- the image's activation comes from `[image.<id>.startup]`,
    /// over `[image_defaults]`; an image that states none has none.
    #[test]
    fn the_lifecycle_activation_is_the_images_over_its_defaults() {
        let sys: SystemToml = toml::from_str(
            "[system]\nname = \"d\"\nrmw = \"zenoh\"\ndomain_id = 0\n\
             [image_defaults.startup]\nlifecycle_activation_us = 50000\n\
             [image.a]\nboard = \"linux\"\n\
             [image.b]\nboard = \"linux\"\n[image.b.startup]\nlifecycle_activation_us = 9000\n",
        )
        .unwrap();
        assert_eq!(lifecycle_activation_us(&sys, Some("a")), Some(50_000));
        assert_eq!(lifecycle_activation_us(&sys, Some("b")), Some(9_000));
        assert_eq!(lifecycle_activation_us(&sys, None), None);
        let bare: SystemToml = toml::from_str(
            "[system]\nname = \"d\"\nrmw = \"zenoh\"\ndomain_id = 0\n[image.a]\nboard = \"linux\"\n",
        )
        .unwrap();
        assert_eq!(lifecycle_activation_us(&bare, Some("a")), None);
        // No in-tree backend states its start-up yet, so the horizon is a gap
        // for every image until one does.
        let idx = cargo_nano_ros::rmw_resolver::test_support::in_tree_index();
        let f = image_facts(&idx, Some("zenoh"), None, Some(1));
        assert_eq!(
            (
                f.startup.session_us,
                f.startup.discovery_us,
                f.startup.lifecycle_activation_us
            ),
            (None, None, Some(1))
        );
    }
}
