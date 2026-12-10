//! ros-launch-manifest's conformance suite at the tag this repository pins
//! (rlm `docs/design/contract-semantics.md` 5.2, stage F6). Each case is a
//! contract and the findings its meaning entails; a pin move that changes a
//! meaning fails here instead of compiling and meaning something else.

#[test]
fn rlm_conformance_suite_holds_at_the_pinned_tag() {
    let n = ros_launch_manifest_check::conformance::run_all().unwrap_or_else(|e| panic!("{e}"));
    assert!(n > 0, "no conformance case found at the pinned tag");
}
