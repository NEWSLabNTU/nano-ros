//! The runtime's own service servers, priced from the two facts every road
//! carries.
//!
//! Issue 1743. A ROS parameter or REP-2002 lifecycle service is a served
//! endpoint like any other, so EVERY backend that caps its service servers owes
//! these slots: zenoh's queryable table, XRCE's service-server slots. The
//! application's own servers reach a build script through the descriptor's
//! `[image] service_server_queryables`, which deliberately leaves these out
//! (the producer sees the user's entities, never the runtime's). The runtime
//! half arrives as two FACTS:
//!
//! * the descriptor's `[image] infra_families` — which families are compiled
//!   in: `none`, or a `+`-joined subset of `param`, `lifecycle`, (since
//!   phase-556 W13) `rosout` and (since phase-556 W11) `clock`, in that order
//!   (`all` names every one). It arrived
//!   as ~~`NROS_DECLARED_INFRA_QUERYABLES`~~ until phase-486; the build scripts
//!   pass its tag here.
//! * the descriptor's `[image] model_nodes` — how many nodes; the parameter
//!   family registers once PER NODE (phase-426 W3), the lifecycle family once
//!   per executor. It arrived as ~~`NROS_DECLARED_NODES`~~ until phase-486 W9; the
//!   build scripts pass it here in that carrier's spelling, a decimal count.
//!
//! The arithmetic lived in `nros-zpico-build` alone, and XRCE's build had no
//! copy, so on the cargo and CMake roads an XRCE image carrying both families
//! booted against the header's 4 slots and died registering its eleventh
//! server. A second copy of the arithmetic in the XRCE build script would have
//! been issue 1025's defect (one formula, its inputs derived twice), so it
//! lives here, beside the reader both build scripts already share. What each
//! backend DOES with the number — floor, headroom, refusal — stays in that
//! backend's build (RFC-0100 D5).
//!
//! UNFLOORED, like everything in this crate (D7).

/// Service servers the ROS parameter family registers on each node.
///
/// Mirrors `nros_node::parameter_services::PARAM_SERVICE_QUERYABLES`, which a
/// build-script helper cannot read: it sees neither another crate's constants
/// nor its features. Held to the creation sites by
/// `check-infra-queryable-counts`.
pub const PARAM_SERVICE_QUERYABLES: usize = 6;

/// Service servers the REP-2002 lifecycle family registers, once per managed
/// node (issue 2553: each managed node has its own machine, RFC-0128 D1).
/// Mirrors `nros_node::lifecycle_services::LIFECYCLE_SERVICE_QUERYABLES`, held
/// the same way.
pub const LIFECYCLE_SERVICE_QUERYABLES: usize = 5;

/// phase-554 W4 (RFC-0128 D7, amended 2026-11-24) -- the zenoh QUERYABLES a
/// managed node's lifecycle family declares: ONE, shared by its five services
/// (`nros-rmw-zenoh`'s `LifecycleGroup`). The services are still five -- five
/// liveliness tokens, five request headers and rings -- so
/// [`LIFECYCLE_SERVICE_QUERYABLES`] stays the SERVER count every backend
/// prices, and only the zenoh queryable table uses this. Held to the shim by
/// `check-infra-queryable-counts`.
pub const ZENOH_LIFECYCLE_QUERYABLES: usize = 1;

/// phase-556 W13 -- the `/rosout` publishers the `rosout` family claims PER
/// NODE: the executor creates one writer for each node. VOLATILE (a
/// documented divergence from rclcpp's TRANSIENT_LOCAL), so a publisher slot
/// and a liveliness token each and nothing else; a consumer multiplies it by
/// the node count. Mirrors `nros_node::rosout::ROSOUT_PUBLISHERS`, held the
/// same way.
pub const ROSOUT_PUBLISHERS: usize = 1;

// GitHub #7833.
/// The `/parameter_events` writer the parameter family
/// creates PER NODE (issue 2493). VOLATILE. Mirrors
/// `nros_node::parameter_services::PARAM_EVENT_PUBLISHERS`, held the same way.
pub const PARAM_EVENT_PUBLISHERS: usize = 1;

// GitHub #7833.
/// The `~/transition_event` writer each lifecycle state
/// machine creates (issue 2553). VOLATILE. Mirrors
/// `nros_node::lifecycle_services::LIFECYCLE_SERVICE_PUBLISHERS`, held the same
/// way.
pub const LIFECYCLE_SERVICE_PUBLISHERS: usize = 1;

/// phase-556 W11 -- the `/clock` subscriptions the `clock` family (the
/// `sim_time` capability) claims, once per EXECUTOR: the subscription the
/// `use_sim_time` reconciliation creates when the parameter goes true. It is
/// RESERVED whenever the family is on, because `ros2 param set` can flip the
/// parameter at any time. A callback slot, an arena entry, a session
/// subscriber and a liveliness token. Mirrors
/// `nros_node::time_source::CLOCK_SUBSCRIPTIONS`, held the same way.
pub const CLOCK_SUBSCRIPTIONS: usize = 1;

/// Issue 1429 — the ONE predicate for "did this carrier state anything".
///
/// A carrier can arrive EMPTY from a CI `env:` block or a `cmake -E env VAR=`,
/// and an empty string states nothing. Every rule below goes through this, so
/// none of them can panic on `Some("")` while its sibling tolerates it.
pub fn stated(v: Option<&str>) -> Option<&str> {
    v.filter(|s| !s.trim().is_empty())
}

/// How many nodes carry the parameter family: `[image] model_nodes`, floored at
/// one (the executor's own `nodes.len().max(1)`), and one when undeclared —
/// the pre-phase-426 number.
///
/// # Panics
/// On a value that is not a count. A malformed declaration must not silently
/// become "undeclared": that is the shape issue 0827 measured, where a value
/// reads as applied and is not.
pub fn declared_nodes(nodes: Option<&str>) -> usize {
    match stated(nodes) {
        Some(v) => match v.trim().parse::<usize>() {
            Ok(n) => n.max(1),
            // phase-426 W3: parameter services are registered per node.
            Err(_) => panic!(
                "the model's node count {v:?} is not a count. It is the number of \
                 nodes the entry's model declares, and the ROS parameter \
                 services are registered once PER NODE: give a whole number."
            ),
        },
        None => 1,
    }
}

/// The runtime's node-interface families an image carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Families {
    /// The ROS parameter services (and `/parameter_events`).
    pub param: bool,
    /// The REP-2002 lifecycle services (and `~/transition_event`).
    pub lifecycle: bool,
    /// The `/rosout` publisher (phase-556 W13).
    pub rosout: bool,
    /// The `/clock` subscription `use_sim_time` creates (phase-556 W11).
    pub clock: bool,
}

impl Families {
    /// Every family: what an UNDECLARED image is priced as.
    pub const ALL: Families = Families {
        param: true,
        lifecycle: true,
        rosout: true,
        clock: true,
    };

    /// No family.
    pub const NONE: Families = Families {
        param: false,
        lifecycle: false,
        rosout: false,
        clock: false,
    };
}

/// Which families an `[image] infra_families` tag names, or `None` when it
/// states nothing.
///
/// # Panics
/// On a spelling that is not `none`, `all` or a `+`-joined subset of
/// `param`, `lifecycle`, `rosout`, `clock`. The producer writes exactly those
/// (`InfraFamilies::tag`), so anything else is a broken carrier, and sizing
/// from a guess about it is how a pool comes out short.
pub fn declared_families(infra: Option<&str>) -> Option<Families> {
    let tag = stated(infra)?.trim();
    let bad = || -> ! {
        panic!(
            "infra_families = {tag:?} is not one of `none`, `all` or a `+`-joined \
             subset of param, lifecycle, rosout, clock."
        )
    };
    match tag {
        "none" => return Some(Families::NONE),
        "all" => return Some(Families::ALL),
        _ => {}
    }
    let mut f = Families::NONE;
    for word in tag.split('+') {
        let slot = match word {
            "param" => &mut f.param,
            "lifecycle" => &mut f.lifecycle,
            "rosout" => &mut f.rosout,
            "clock" => &mut f.clock,
            _ => bad(),
        };
        if *slot {
            bad();
        }
        *slot = true;
    }
    Some(f)
}

/// Issue 2553 -- how many REP-2002 state machines the image registers.
///
/// One per managed node (`[image] lifecycle_nodes`, RFC-0128 D1), and at least
/// one when the lifecycle family is on: an image whose bringup turns the
/// family on while its model marks no node (a feature switch, an owned entry)
/// keeps the pre-2553 price of one machine. Zero when the family is off.
/// Undeclared families are priced present, as everywhere here.
///
/// # Panics
/// On a `lifecycle_nodes` value that is not a count, as [`declared_nodes`].
pub fn lifecycle_machines(infra: Option<&str>, lifecycle_nodes: Option<&str>) -> usize {
    let on = declared_families(infra).unwrap_or(Families::ALL).lifecycle;
    let marked = match stated(lifecycle_nodes) {
        Some(v) => v.trim().parse::<usize>().unwrap_or_else(|_| {
            panic!(
                "the model's managed-node count {v:?} is not a count. It is the number \
                 of nodes the model marks lifecycle; each registers its own five \
                 lifecycle services: give a whole number."
            )
        }),
        None => 0,
    };
    if marked > 0 { marked } else { usize::from(on) }
}

/// The service servers the runtime registers on the image's behalf, from the
/// two facts.
///
/// UNDECLARED families are assumed PRESENT: over-reserving costs RAM, while
/// under-reserving is a registration failure at boot (issue 0460). A consumer
/// that must not take that direction (a FLOOR it refuses on) checks
/// [`stated`] itself before calling.
pub fn infra_service_servers(infra: Option<&str>, nodes: Option<&str>) -> usize {
    infra_service_servers_with(infra, nodes, None)
}

/// [`infra_service_servers`] with the managed-node count (issue 2553): the
/// lifecycle family costs its five servers per [`lifecycle_machines`].
pub fn infra_service_servers_with(
    infra: Option<&str>,
    nodes: Option<&str>,
    lifecycle_nodes: Option<&str>,
) -> usize {
    let Families { param, .. } = declared_families(infra).unwrap_or(Families::ALL);
    let params = if param {
        PARAM_SERVICE_QUERYABLES * declared_nodes(nodes)
    } else {
        0
    };
    params + LIFECYCLE_SERVICE_QUERYABLES * lifecycle_machines(infra, lifecycle_nodes)
}

// GitHub #7833.
/// The publishers the runtime creates on the image's behalf,
/// from the same facts as [`infra_service_servers_with`]: `/rosout` and
/// `/parameter_events` once per node when their families are on, and
/// `~/transition_event` once per lifecycle machine.
///
/// The descriptor's `[image] publisher_count` leaves these out on purpose
/// (issue 2956: zenoh backs them with liveliness tokens, not publisher slots),
/// so a backend that gives every publisher a table slot adds this to it.
/// Undeclared families are priced present, as everywhere here.
pub fn infra_publishers_with(
    infra: Option<&str>,
    nodes: Option<&str>,
    lifecycle_nodes: Option<&str>,
) -> usize {
    let Families { param, rosout, .. } = declared_families(infra).unwrap_or(Families::ALL);
    let per_node =
        usize::from(param) * PARAM_EVENT_PUBLISHERS + usize::from(rosout) * ROSOUT_PUBLISHERS;
    per_node * declared_nodes(nodes)
        + LIFECYCLE_SERVICE_PUBLISHERS * lifecycle_machines(infra, lifecycle_nodes)
}

/// phase-554 W4 -- the zenoh QUERYABLES the runtime's families declare: the
/// parameter family's servers (one queryable each) plus
/// [`ZENOH_LIFECYCLE_QUERYABLES`] per lifecycle machine.
pub fn infra_zenoh_queryables_with(
    infra: Option<&str>,
    nodes: Option<&str>,
    lifecycle_nodes: Option<&str>,
) -> usize {
    infra_service_servers_with(infra, nodes, lifecycle_nodes)
        - lifecycle_attached_servers(infra, lifecycle_nodes)
}

/// phase-554 W4 -- lifecycle service servers that ATTACH to their node's zenoh
/// queryable instead of declaring one: four per machine. A zenoh image's
/// request headers number its queryables plus these.
pub fn lifecycle_attached_servers(infra: Option<&str>, lifecycle_nodes: Option<&str>) -> usize {
    (LIFECYCLE_SERVICE_QUERYABLES - ZENOH_LIFECYCLE_QUERYABLES)
        * lifecycle_machines(infra, lifecycle_nodes)
}

/// Issue 2482 -- is the PER-NODE term of [`infra_service_servers`] a guess?
///
/// True when the parameter family is stated ON and the node count is not
/// stated. [`declared_nodes`] then prices ONE node, which is the small
/// direction: an owned entry (its own `main`, no launch) states its families
/// in `system.toml` but creates its nodes in its own code, so nothing before
/// the build counts them. Measured: a two-node owned image priced as one lost
/// `/beta`'s parameter services on both zenoh (liveliness) and XRCE (service
/// slots). A consumer seeing `true` must not size below its own UNDECLARED
/// budget -- the number it would use had the families not been stated at all.
pub fn per_node_term_is_unknown(infra: Option<&str>, nodes: Option<&str>) -> bool {
    declared_families(infra).is_some_and(|f| f.param) && stated(nodes).is_none()
}

/// Service clients an action CLIENT opens: `send_goal`, `cancel_goal` and
/// `get_result`.
///
/// Mirrors `nros_node::executor::action::ACTION_CLIENT_SERVICE_CLIENTS`, held
/// the same way as the two above.
pub const ACTION_CLIENT_SERVICE_CLIENTS: usize = 3;

/// The service clients the image opens, from what it declares: one per
/// declared service client plus [`ACTION_CLIENT_SERVICE_CLIENTS`] per action
/// client. `None` unless BOTH counts are stated.
///
/// Issue 1033 left XRCE's client slots the one stated cap of its three because
/// "the raw count would under-size an action client". The multiplier is that
/// count's missing term. It is the same sum the entity inventory prices the
/// zenoh liveliness pool from, so the two backends cannot count one image's
/// clients differently (issue 1025's rule). The runtime opens no service client
/// of its own, so there is no runtime half to add.
///
/// UNFLOORED (D7): an image with no clients needs 0.
pub fn service_client_slots(image: &crate::Image) -> Option<usize> {
    let clients = *image.service_client_entities().stated()?;
    let actions = *image.action_client_entities().stated()?;
    Some(clients + actions * ACTION_CLIENT_SERVICE_CLIENTS)
}

#[cfg(test)]
mod tests {
    use super::*;

    // GitHub #7833.
    #[test]
    fn each_family_costs_its_own_publishers() {
        assert_eq!(infra_publishers_with(Some("none"), Some("2"), None), 0);
        // `/parameter_events` per node.
        assert_eq!(infra_publishers_with(Some("param"), Some("2"), None), 2);
        // `/rosout` per node.
        assert_eq!(infra_publishers_with(Some("rosout"), Some("3"), None), 3);
        // `~/transition_event` per machine, not per node.
        assert_eq!(
            infra_publishers_with(Some("lifecycle"), Some("3"), Some("2")),
            2
        );
        // The stock image of #7833: two nodes, parameters and rosout.
        assert_eq!(
            infra_publishers_with(Some("param+rosout+clock"), Some("2"), None),
            4
        );
        // Undeclared families are priced present.
        assert_eq!(infra_publishers_with(None, Some("1"), None), 3);
    }

    #[test]
    fn an_action_client_costs_three_service_clients() {
        let mut img = crate::Image::default();
        assert_eq!(service_client_slots(&img), None, "nothing stated");
        img.set_service_client_entities(Some(2));
        assert_eq!(service_client_slots(&img), None, "half stated");
        img.set_action_client_entities(Some(1));
        assert_eq!(service_client_slots(&img), Some(5));
        img.set_service_client_entities(Some(0));
        img.set_action_client_entities(Some(0));
        assert_eq!(service_client_slots(&img), Some(0), "unfloored");
    }

    #[test]
    fn each_family_costs_its_own_servers() {
        assert_eq!(infra_service_servers(Some("none"), None), 0);
        assert_eq!(infra_service_servers(Some("param"), None), 6);
        assert_eq!(infra_service_servers(Some("lifecycle"), None), 5);
        // The issue-1743 image: both families on one node -- eleven.
        assert_eq!(
            infra_service_servers(Some("param+lifecycle"), Some("1")),
            11
        );
        assert_eq!(infra_service_servers(Some("all"), None), 11);
    }

    #[test]
    fn the_lifecycle_family_is_priced_per_managed_node() {
        // Issue 2553 -- three launch-marked managed nodes run three machines.
        assert_eq!(
            infra_service_servers_with(Some("lifecycle"), None, Some("3")),
            3 * LIFECYCLE_SERVICE_QUERYABLES
        );
        // The family on, no node marked: one machine, the pre-2553 price.
        assert_eq!(
            infra_service_servers_with(Some("lifecycle"), None, Some("0")),
            5
        );
        assert_eq!(infra_service_servers_with(Some("lifecycle"), None, None), 5);
        // A marked node registers its machine even if the switch is off.
        assert_eq!(lifecycle_machines(Some("param"), Some("2")), 2);
        assert_eq!(lifecycle_machines(Some("none"), None), 0);
        // Undeclared families: priced present, at least one machine.
        assert_eq!(lifecycle_machines(None, None), 1);
    }

    #[test]
    fn the_parameter_family_is_per_node_and_lifecycle_is_not() {
        assert_eq!(
            infra_service_servers(Some("param+lifecycle"), Some("3")),
            18 + 5
        );
        assert_eq!(infra_service_servers(Some("lifecycle"), Some("3")), 5);
        // Zero nodes is floored at the executor's own one.
        assert_eq!(infra_service_servers(Some("param"), Some("0")), 6);
    }

    #[test]
    fn undeclared_is_the_large_direction_and_empty_is_undeclared() {
        assert_eq!(infra_service_servers(None, None), 11);
        assert_eq!(infra_service_servers(Some(""), Some(" ")), 11);
        assert_eq!(declared_families(Some("  ")), None);
    }

    #[test]
    fn the_per_node_term_is_unknown_only_for_a_stated_param_family_without_nodes() {
        assert!(per_node_term_is_unknown(Some("param"), None));
        assert!(per_node_term_is_unknown(Some("param+lifecycle"), Some(" ")));
        assert!(!per_node_term_is_unknown(Some("param"), Some("2")));
        // Lifecycle is once per executor: no per-node term to guess.
        assert!(!per_node_term_is_unknown(Some("lifecycle"), None));
        assert!(!per_node_term_is_unknown(Some("none"), None));
        // Nothing stated is the UNDECLARED road, which each consumer already
        // prices at its own budget.
        assert!(!per_node_term_is_unknown(None, None));
    }

    /// phase-556 W13 -- `rosout` joins the families: any `+`-joined subset
    /// parses, a repeated or unknown word refuses, and `rosout` claims no
    /// service server.
    #[test]
    fn rosout_is_a_family_and_claims_no_server() {
        let f = declared_families(Some("param+lifecycle+rosout")).unwrap();
        assert_eq!(
            f,
            Families {
                clock: false,
                ..Families::ALL
            }
        );
        let r = declared_families(Some("rosout")).unwrap();
        assert!(r.rosout && !r.param && !r.lifecycle);
        assert_eq!(declared_families(Some("all")), Some(Families::ALL));
        assert_eq!(infra_service_servers(Some("rosout"), None), 0);
        assert_eq!(infra_service_servers(Some("param+rosout"), Some("2")), 12);
        assert!(!per_node_term_is_unknown(Some("rosout"), None));
    }

    /// phase-556 W11 -- `clock` joins the families: it parses alone and in
    /// the four-word subset, `all` includes it, and it claims no service
    /// server and no per-node term (one subscription per executor).
    #[test]
    fn clock_is_a_family_and_claims_no_server() {
        let f = declared_families(Some("param+lifecycle+rosout+clock")).unwrap();
        assert_eq!(f, Families::ALL);
        let c = declared_families(Some("clock")).unwrap();
        assert!(c.clock && !c.param && !c.lifecycle && !c.rosout);
        assert!(!declared_families(Some("param+rosout")).unwrap().clock);
        assert_eq!(infra_service_servers(Some("clock"), None), 0);
        assert_eq!(infra_service_servers(Some("param+clock"), Some("2")), 12);
        assert!(!per_node_term_is_unknown(Some("clock"), None));
    }

    #[test]
    #[should_panic(expected = "infra_families")]
    fn a_repeated_family_word_refuses() {
        declared_families(Some("param+param"));
    }

    #[test]
    #[should_panic(expected = "infra_families")]
    fn an_unknown_family_word_refuses() {
        infra_service_servers(Some("params"), None);
    }

    #[test]
    #[should_panic(expected = "node count")]
    fn a_node_count_that_is_not_a_count_refuses() {
        declared_nodes(Some("several"));
    }
}
