//! The `local` backend's storage sizes, read from an image's sizing
//! descriptor. `build.rs` includes this file, and so does
//! `tests/build_sizing.rs`, which checks it without a build.

use nros_sizing_descriptor::{EndpointKind, Fact, SizingDescriptor};

/// The sizes the backend's statics are declared with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Sizes {
    pub(crate) publishers: usize,
    pub(crate) subscriptions: usize,
    pub(crate) service_servers: usize,
    pub(crate) service_clients: usize,
    /// Every subscription's ring holds this many samples; a subscription asking
    /// for more is refused at creation, never clamped.
    pub(crate) depth: usize,
    pub(crate) tl_publishers: usize,
    pub(crate) tl_depth: usize,
    /// Bytes one sample slot holds: the largest serialized sample any endpoint
    /// of the image publishes, sends or replies with.
    pub(crate) slot_bytes: usize,
}

/// The sizes of a build that belongs to no image. Big enough for the crate's
/// own tests; an image never sees them.
pub(crate) const DEVELOPMENT: Sizes = Sizes {
    publishers: 16,
    subscriptions: 16,
    service_servers: 8,
    service_clients: 8,
    depth: 10,
    tl_publishers: 4,
    tl_depth: 4,
    slot_bytes: 512,
};

/// ROS's default KEEP_LAST depth, which every subscription the runtime itself
/// creates (an action's feedback and status, `/clock`) asks for. Those have no
/// descriptor row, so a ring must hold at least this many when the image has
/// such subscriptions.
const RUNTIME_SUBSCRIPTION_DEPTH: usize = 10;

pub(crate) fn need<T: Copy>(what: &str, f: Fact<T>) -> T {
    match f {
        Fact::Stated(v) => v,
        Fact::Refused(why) => panic!(
            "nros-rmw-local: the sizing descriptor refuses `{what}` ({why}); the local backend \
             sizes its storage from it and has no builtin to fall back on"
        ),
        Fact::Absent => panic!(
            "nros-rmw-local: the sizing descriptor states no `{what}`; run `nros configure` so \
             the image's descriptor is complete"
        ),
    }
}

/// The transient-local publishers: the shared rule's count, and zero for an
/// image with no endpoint row that states no publisher and no action server.
/// The rule reads rows, so with none it has nothing to count; but every
/// latched publisher is a publisher or an action server's `status`, so an
/// image stating zero of both has none.
// GitHub #7847.
fn transient_local_publishers(d: &SizingDescriptor) -> Fact<usize> {
    match nros_sizing_descriptor::transient_local_publishers(d) {
        Fact::Absent
            if d.image.publisher_count() == Fact::Stated(0)
                && d.image.action_server_entities() == Fact::Stated(0) =>
        {
            Fact::Stated(0)
        }
        f => f,
    }
}

/// The sizes `d` states, or a panic naming the first fact it does not.
pub(crate) fn from_descriptor(d: &SizingDescriptor) -> Sizes {
    use nros_sizing_descriptor::infra::{
        infra_publishers_with, infra_service_servers_with, service_client_slots,
    };
    let img = &d.image;
    let publishers = need("[image] publisher_count", img.publisher_count());
    let subscriptions = need("[image] subscriber_count", img.subscriber_count());
    // The application's servers (an action server's three included), plus the
    // runtime's own parameter and lifecycle servers.
    let app_servers = need(
        "[image] service_server_queryables",
        img.service_server_queryables(),
    );
    let families = img.infra_families().stated().map(|f| f.tag().to_string());
    let nodes = img.model_nodes().stated().map(usize::to_string);
    let lifecycle = img.lifecycle_nodes().stated().map(usize::to_string);
    let runtime_servers =
        infra_service_servers_with(families.as_deref(), nodes.as_deref(), lifecycle.as_deref());
    // GitHub #7833 -- `publisher_count` leaves out the runtime's own writers
    // (`/rosout`, `/parameter_events`, `~/transition_event`); each takes a
    // publisher slot here.
    let runtime_publishers =
        infra_publishers_with(families.as_deref(), nodes.as_deref(), lifecycle.as_deref());
    let service_clients = service_client_slots(img).unwrap_or_else(|| {
        panic!(
            "nros-rmw-local: the sizing descriptor states no `[image] service_client_entities` \
             and `action_client_entities`; run `nros configure`"
        )
    });

    // The ring depth: the deepest subscription row, and at least ROS's default
    // when the runtime creates subscriptions of its own (rows < count).
    let rows = d
        .endpoints
        .iter()
        .filter(|e| e.kind == EndpointKind::Subscription)
        .count();
    let mut depth = match nros_sizing_descriptor::max_subscription_depth(d) {
        Fact::Stated(v) => v,
        Fact::Absent => 0,
        Fact::Refused(why) => panic!(
            "nros-rmw-local: a subscription's depth is not stated ({why}); the local backend \
             gives every subscription a ring of that depth, so state it in the contract \
             (`depth`, with KEEP_LAST)"
        ),
    };
    if subscriptions > rows {
        depth = depth.max(RUNTIME_SUBSCRIPTION_DEPTH);
    }

    let tl_publishers = need("transient_local_publishers", transient_local_publishers(d));
    let tl_depth = if tl_publishers == 0 {
        0
    } else {
        need(
            "transient_local_retain_depth",
            nros_sizing_descriptor::transient_local_retain_depth(d),
        )
    };

    // The slot: the largest sample any row sends or receives. A row whose type
    // has no bound stops the build, naming it.
    let mut slot_bytes = 0usize;
    for e in &d.endpoints {
        let mut take = |what: &str, f: Fact<usize>| match f {
            Fact::Stated(v) => slot_bytes = slot_bytes.max(v),
            Fact::Absent => {}
            Fact::Refused(why) => panic!(
                "nros-rmw-local: {:?} `{}` ({}) has no {what} ({why}); the local backend holds \
                 each sample in a slot sized to the largest one, so the contract must state a \
                 maximum for this type",
                e.kind, e.topic, e.type_name
            ),
        };
        take("serialized-size bound", e.wire_bound_bytes());
        if matches!(
            e.kind,
            EndpointKind::ServiceClient | EndpointKind::ActionClient
        ) {
            take("reply bound", e.reply_bound_bytes());
        }
    }

    Sizes {
        publishers: publishers + runtime_publishers,
        subscriptions,
        service_servers: app_servers + runtime_servers,
        service_clients,
        depth,
        tl_publishers,
        tl_depth,
        slot_bytes: slot_bytes.max(1),
    }
}
