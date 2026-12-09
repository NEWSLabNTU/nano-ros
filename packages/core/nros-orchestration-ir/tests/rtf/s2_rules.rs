//! One test per RFC-0150 S2 rule, named by its id.

use std::collections::BTreeMap;

use nros_orchestration_ir::{
    callback_record::{Rule, s1},
    dispatch::{Dispatch, GroupType, M2, TaskRef, np, s2, s2_with_groups},
};

use crate::spec::{InputSpec, ModelSpec, NodeSpec, PathSpec};

fn m2(spec: &ModelSpec) -> M2 {
    let model = spec.model();
    let m1 = s1(&model, None);
    s2_with_groups(&m1, &model, &spec.dispatch_target(), &spec.groups())
}

fn get<'a>(m: &'a M2, cb: &str) -> &'a Dispatch {
    m.dispatch
        .get(cb)
        .unwrap_or_else(|| panic!("no dispatch for {cb}: {:#?}", m.dispatch))
}

/// A node with a timer and two bounded inputs.
fn node() -> NodeSpec {
    NodeSpec::new("/n")
        .path(PathSpec::timer("tick", 10.0))
        .input(InputSpec::sub("a", "/a").min_interarrival(10.0))
        .input(InputSpec::sub("b", "/b").min_interarrival(10.0))
}

#[test]
fn s2_r1_a_declared_group_holds_its_members() {
    let spec = ModelSpec::new().node(node().group("g", false, None, &["a", "tick"]));
    let m = m2(&spec);
    let a = get(&m, "/n/a");
    assert_eq!(
        (a.group.as_str(), a.group_type),
        ("/n/g", GroupType::MutuallyExclusive)
    );
    assert!(a.rules.contains(&Rule::S2R1));
    assert_eq!(get(&m, "/n/tick").group, "/n/g");
}

#[test]
fn s2_r2_a_callback_in_no_declared_group_is_in_the_node_default_group() {
    let spec = ModelSpec::new().node(node().group("g", true, None, &["a"]));
    let m = m2(&spec);
    let b = get(&m, "/n/b");
    assert_eq!(
        (b.group.as_str(), b.group_type),
        ("/n/default", GroupType::MutuallyExclusive)
    );
    assert!(b.rules.contains(&Rule::S2R2));
    // The model alone cannot attribute a callback to a group: `s2` puts
    // every callback in its node's default group.
    let model = spec.model();
    let plain = s2(&s1(&model, None), &model, &spec.dispatch_target());
    assert!(
        plain
            .dispatch
            .values()
            .all(|d| d.rules.contains(&Rule::S2R2))
    );
}

#[test]
fn s2_r3_a_group_bound_to_an_authored_task_is_pinned_there() {
    let spec = ModelSpec::new()
        .node(node().group("g", false, Some("ctrl"), &["a"]))
        .task("ctrl", None);
    let a = get(&m2(&spec), "/n/a").clone();
    assert_eq!(a.task, TaskRef::Authored("ctrl".to_string()));
    assert!(a.rules.contains(&Rule::S2R3));
}

#[test]
fn s2_r4_an_unbound_group_on_a_deriving_image_gets_the_derived_task() {
    let spec = ModelSpec::new().node(node().group("g", false, None, &["a"]));
    let a = get(&m2(&spec), "/n/a").clone();
    assert_eq!(a.task, TaskRef::Derived);
    assert!(a.rules.contains(&Rule::S2R4));
}

#[test]
fn s2_r5_no_binding_and_no_derivation_degrades_to_the_default_task() {
    // No groups at all: the image derives nothing.
    let spec = ModelSpec::new().node(node());
    let m = m2(&spec);
    let a = get(&m, "/n/a");
    assert_eq!(a.task, TaskRef::Default);
    assert!(a.rules.contains(&Rule::S2R5));
    assert!(m.degradations.iter().any(|d| d.subject == "/n/a"
        && d.rule == Rule::S2R5
        && d.reason.contains("no task binding")));
}

#[test]
fn s2_r6_a_stated_core_on_an_affinity_target_is_kept() {
    let spec = ModelSpec::new()
        .node(node().group("g", false, Some("ctrl"), &["a"]))
        .task("ctrl", Some(3))
        .target("zephyr", true);
    let a = get(&m2(&spec), "/n/a").clone();
    assert_eq!(a.core, Some(3));
    assert!(a.rules.contains(&Rule::S2R6));
}

#[test]
fn s2_r7_a_stated_core_without_affinity_degrades_to_the_boot_core() {
    let spec = ModelSpec::new()
        .node(node().group("g", false, Some("ctrl"), &["a"]))
        .task("ctrl", Some(3))
        .target("freertos", false);
    let m = m2(&spec);
    let a = get(&m, "/n/a");
    assert_eq!(a.core, Some(0));
    assert!(a.rules.contains(&Rule::S2R7));
    assert!(
        m.degradations
            .iter()
            .any(|d| d.rule == Rule::S2R7 && d.reason.contains("placement not realized"))
    );
}

#[test]
fn s2_r8_a_mutually_exclusive_group_excludes_its_members_pairwise() {
    let spec = ModelSpec::new().node(node().group("g", false, None, &["a", "b", "tick"]));
    let m = m2(&spec);
    assert_eq!(m.excl.len(), 6);
    assert!(m.excl.contains(&("/n/a".to_string(), "/n/b".to_string())));
    assert!(m.excl.contains(&("/n/b".to_string(), "/n/a".to_string())));
    assert!(get(&m, "/n/a").rules.contains(&Rule::S2R8));
}

#[test]
fn s2_r9_a_reentrant_group_is_treated_as_exclusive() {
    let spec = ModelSpec::new().node(node().group("g", true, None, &["a", "b"]));
    let m = m2(&spec);
    assert_eq!(get(&m, "/n/a").group_type, GroupType::Reentrant);
    assert!(m.excl.contains(&("/n/a".to_string(), "/n/b".to_string())));
    assert!(get(&m, "/n/b").rules.contains(&Rule::S2R9));
}

#[test]
fn s2_r10_same_level_and_core_is_non_preemptive() {
    // Three callbacks in three groups, so only S2.R10 can relate them.
    let spec = ModelSpec::new().node(node().group("ga", false, None, &["a"]).group(
        "gb",
        false,
        None,
        &["b"],
    ));
    let m = m2(&spec);
    let levels = BTreeMap::from([
        ("/n/a".to_string(), 1u8),
        ("/n/b".to_string(), 1u8),
        ("/n/tick".to_string(), 0u8),
    ]);
    let rel = np(&m, &levels);
    assert!(rel.contains(&("/n/a".to_string(), "/n/b".to_string())));
    assert!(rel.contains(&("/n/b".to_string(), "/n/a".to_string())));
    assert!(!rel.iter().any(|(x, y)| x == "/n/tick" || y == "/n/tick"));
}

#[test]
fn s2_r11_an_exclusive_less_urgent_callback_blocks() {
    let spec = ModelSpec::new().node(node().group("g", false, None, &["a", "b"]));
    let m = m2(&spec);
    let levels = BTreeMap::from([("/n/a".to_string(), 0u8), ("/n/b".to_string(), 2u8)]);
    let rel = np(&m, &levels);
    // a (more urgent) can be blocked by b, never the other way.
    assert!(rel.contains(&("/n/a".to_string(), "/n/b".to_string())));
    assert!(!rel.contains(&("/n/b".to_string(), "/n/a".to_string())));
}

/// L2.1: every callback has exactly one group and one task.
#[test]
fn s2_one_home_every_callback_dispatched_once() {
    let spec = crate::fixtures::timer_fan_out();
    let model = spec.model();
    let m1 = s1(&model, None);
    let m = s2_with_groups(&m1, &model, &spec.dispatch_target(), &spec.groups());
    let ids: Vec<&String> = m1.callbacks.iter().map(|c| &c.callback).collect();
    assert_eq!(m.dispatch.keys().collect::<Vec<_>>(), ids);
    for d in m.dispatch.values() {
        let group_rules = d
            .rules
            .iter()
            .filter(|r| matches!(r, Rule::S2R1 | Rule::S2R2))
            .count();
        let task_rules = d
            .rules
            .iter()
            .filter(|r| matches!(r, Rule::S2R3 | Rule::S2R4 | Rule::S2R5))
            .count();
        assert_eq!((group_rules, task_rules), (1, 1), "{d:#?}");
    }
}
