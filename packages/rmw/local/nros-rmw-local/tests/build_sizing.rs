//! The storage sizes `build.rs` reads from an image's sizing descriptor
//! (`build_sizing.rs`, which `build.rs` includes), checked without a build.
// GitHub #7847.

#[path = "../build_sizing.rs"]
#[allow(dead_code)]
mod sizing;

use nros_sizing_descriptor::{Basis, InfraFamilies, SizingDescriptor, Status};
use sizing::from_descriptor;

/// A descriptor stating every count the backend reads as zero, with no
/// endpoint row: an image whose program registers no ROS entity.
fn no_entities() -> SizingDescriptor {
    let mut d = SizingDescriptor::new("img", Status::Derived, Basis::Closure);
    d.image
        .set_publisher_count(Some(0))
        .set_subscriber_count(Some(0))
        .set_service_server_queryables(Some(0))
        .set_service_client_entities(Some(0))
        .set_action_client_entities(Some(0))
        .set_action_server_entities(Some(0))
        .set_infra_families(Some(InfraFamilies::None));
    d
}

fn panics(d: SizingDescriptor) -> String {
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let r = std::panic::catch_unwind(move || from_descriptor(&d));
    std::panic::set_hook(hook);
    let e = r.expect_err("the descriptor should not size");
    e.downcast_ref::<String>()
        .cloned()
        .or_else(|| e.downcast_ref::<&str>().map(|s| (*s).to_string()))
        .unwrap_or_default()
}

#[test]
fn an_image_that_states_no_entity_sizes_every_pool_empty() {
    let s = from_descriptor(&no_entities());
    assert_eq!(
        (
            s.publishers,
            s.subscriptions,
            s.service_servers,
            s.service_clients,
            s.depth,
            s.tl_publishers,
            s.tl_depth,
        ),
        (0, 0, 0, 0, 0, 0, 0)
    );
    // A slot of zero bytes is no array at all; the floor sits here.
    assert_eq!(s.slot_bytes, 1);
}

#[test]
fn an_absent_count_still_stops_the_build() {
    let mut d = no_entities();
    d.image.set_publisher_count(None);
    let e = panics(d);
    assert!(e.contains("publisher_count"), "{e}");
}

#[test]
fn an_absent_action_server_count_leaves_the_latched_publishers_unknown() {
    // With no row and no statement about action servers, nothing says the
    // image has no latched `status` publisher.
    let mut d = no_entities();
    d.image.set_action_server_entities(None);
    let e = panics(d);
    assert!(e.contains("transient_local_publishers"), "{e}");
}
