//! Sizes the `local` backend's static storage from the image's sizing
//! descriptor (RFC-0100 D4/D5): the entity tables, the subscription ring depth,
//! the transient-local caches and the sample slot width.
//!
//! Three outcomes, the same as every other descriptor consumer:
//!
//! * **No descriptor** (`NROS_SIZING_DESCRIPTOR` unset): a workspace, unit-test
//!   or clippy build of this crate, which belongs to no image. It gets the
//!   development sizes below and says so with a `cargo:warning`. An image built
//!   by `nros build` always names its descriptor.
//! * **A descriptor that states every fact this backend needs**: the sizes come
//!   from it, and nothing else.
//! * **A descriptor that refuses a needed fact**: the build stops and names the
//!   fact (or the endpoint), never a builtin (RFC-0100 D6). A type with no
//!   serialized-size bound, an unbounded string say, is such a refusal: state a
//!   maximum for it in the contract.
// GitHub #7695.

use nros_sizing_descriptor::{EndpointKind, Fact, SizingDescriptor};
use std::fmt::Write as _;

/// The sizes the backend's statics are declared with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Sizes {
    publishers: usize,
    subscriptions: usize,
    service_servers: usize,
    service_clients: usize,
    /// Every subscription's ring holds this many samples; a subscription asking
    /// for more is refused at creation, never clamped.
    depth: usize,
    tl_publishers: usize,
    tl_depth: usize,
    /// Bytes one sample slot holds: the largest serialized sample any endpoint
    /// of the image publishes, sends or replies with.
    slot_bytes: usize,
}

/// The sizes of a build that belongs to no image. Big enough for the crate's
/// own tests; an image never sees them.
const DEVELOPMENT: Sizes = Sizes {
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

fn need<T: Copy>(what: &str, f: Fact<T>) -> T {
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

fn from_descriptor(d: &SizingDescriptor) -> Sizes {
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

    let tl_publishers = need(
        "transient_local_publishers",
        nros_sizing_descriptor::transient_local_publishers(d),
    );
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

fn render(s: &Sizes, source: &str) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "// Generated by nros-rmw-local's build.rs from {source}."
    );
    for (name, v) in [
        ("MAX_PUBS", s.publishers),
        ("MAX_SUBS", s.subscriptions),
        ("MAX_SRVS", s.service_servers),
        ("MAX_CLIS", s.service_clients),
        ("DEPTH", s.depth),
        ("MAX_TL_PUBS", s.tl_publishers),
        ("TL_DEPTH", s.tl_depth),
        ("SLOT_BYTES", s.slot_bytes),
    ] {
        let _ = writeln!(out, "pub const {name}: usize = {v};");
    }
    out
}

fn self_test() {
    // The rendering names every constant the library includes.
    let text = render(&DEVELOPMENT, "a test");
    for name in [
        "MAX_PUBS",
        "MAX_SUBS",
        "MAX_SRVS",
        "MAX_CLIS",
        "DEPTH",
        "MAX_TL_PUBS",
        "TL_DEPTH",
        "SLOT_BYTES",
    ] {
        assert!(
            text.contains(&format!("pub const {name}: usize = ")),
            "nros-rmw-local build.rs self-test: `{name}` is not rendered"
        );
    }
    // A refused fact stops the build rather than defaulting. The panic is the
    // expected outcome, so its message is not printed.
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let refused = std::panic::catch_unwind(|| need::<usize>("x", Fact::Refused("why".into())));
    std::panic::set_hook(hook);
    assert!(
        refused.is_err(),
        "nros-rmw-local build.rs self-test: a refused fact must stop the build"
    );
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    self_test();
    let desc =
        nros_sizing_descriptor::from_build_env().unwrap_or_else(|e| panic!("nros-rmw-local: {e}"));
    let (sizes, source) = match &desc {
        Some(d) => (from_descriptor(d), "the image's sizing descriptor"),
        None => {
            println!(
                "cargo:warning=nros-rmw-local: no sizing descriptor (NROS_SIZING_DESCRIPTOR is \
                 unset), so this build uses the development sizes; an image built by `nros \
                 build` names its descriptor"
            );
            (DEVELOPMENT, "the development sizes (no sizing descriptor)")
        }
    };
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    std::fs::write(out.join("sizes.rs"), render(&sizes, source)).expect("write sizes.rs");
}
