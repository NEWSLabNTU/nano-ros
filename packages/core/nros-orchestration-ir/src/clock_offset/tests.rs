use super::*;

/// `/drv` publishes `/cmd` from nothing it takes in; `/sensor` publishes
/// `/scan` from `/raw`, which nobody in the image publishes; `/sim` publishes
/// `/odom` on simulated time.
fn model(sim_params: &str) -> SystemModel {
    let node = |name: &str, extra: &str| {
        format!(
            "    /{name}:\n      scope: demo.launch.xml\n      pkg: demo\n      exec: {name}\n      \
             node_name: {name}\n      namespace: /\n{extra}"
        )
    };
    let yaml = format!(
        "meta:\n  version: 1\nstructure:\n  scopes:\n    demo.launch.xml:\n      \
         file: demo.launch.xml\n  nodes:\n{}{}{}{}  topics:\n    \
         /cmd:\n      type: std_msgs/msg/Header\n      pub: [/drv/cmd]\n      sub: [/handler/cmd]\n    \
         /raw:\n      type: std_msgs/msg/Header\n      sub: [/sensor/raw]\n    \
         /scan:\n      type: std_msgs/msg/Header\n      pub: [/sensor/scan]\n      sub: [/handler/scan]\n    \
         /odom:\n      type: std_msgs/msg/Header\n      pub: [/sim/odom]\n      sub: [/handler/odom]\n",
        node("drv", ""),
        node("sensor", ""),
        node("sim", sim_params),
        node("handler", ""),
    );
    SystemModel::from_yaml_str(&yaml).expect("fixture parses")
}

fn clocks(rows: &[(&str, Option<ClockSync>)]) -> ImageClocks {
    Some(
        rows.iter()
            .map(|(n, c)| (n.to_string(), c.clone()))
            .collect(),
    )
}

fn gptp(us: u64) -> Option<ClockSync> {
    Some(ClockSync {
        sync: ClockMethod::Gptp,
        offset_bound_us: Some(us),
    })
}

/// A stamp written in the image by a node that takes nothing in is the
/// image's own clock; one forwarded from outside is not, and takes the
/// network's bound, the largest over every network the image is on.
#[test]
fn a_stamp_from_outside_takes_the_networks_bound() {
    let m = model("");
    let c = clocks(&[("ctrl", gptp(5)), ("sensors", gptp(20))]);
    let x = stamp_crossings(&m, ["/cmd", "/scan", "/cmd"], &c);
    assert_eq!(x.len(), 2, "deduplicated: {x:?}");
    assert_eq!(x[0].bound, OffsetFact::OneClock);
    assert!(x[0].foreign.is_empty());
    assert_eq!(x[1].topic, "/scan");
    assert_eq!(x[1].foreign, ["/raw (from outside the image)"]);
    assert_eq!(x[1].bound.us(), Some(20));
}

/// Simulated time is another clock even inside the image.
#[test]
fn a_node_on_simulated_time_is_another_clock() {
    let c = clocks(&[("ctrl", gptp(5))]);
    let x = stamp_crossings(&model(""), ["/odom"], &c);
    assert_eq!(x[0].bound, OffsetFact::OneClock);
    let sim = model("      params:\n        use_sim_time: true\n");
    let x = stamp_crossings(&sim, ["/odom"], &c);
    assert_eq!(x[0].foreign, ["/sim (simulated time)"]);
    assert_eq!(x[0].bound.us(), Some(5));
}

/// A missing bound is named, never zero: no networks known, none stated, a
/// network without a clock table, `sync = "none"`, or a method with no bound.
#[test]
fn an_unbounded_crossing_names_what_is_missing() {
    let m = model("");
    let why = |c: ImageClocks| match &stamp_crossings(&m, ["/scan"], &c)[0].bound {
        OffsetFact::Unstated { why } => why.clone(),
        b => panic!("{b:?}"),
    };
    assert!(why(None).contains("does not know"));
    assert!(why(Some(BTreeMap::new())).contains("states no network"));
    assert!(why(clocks(&[("ctrl", gptp(5)), ("lan", None)])).contains("`lan`"));
    assert!(
        why(clocks(&[(
            "lan",
            Some(ClockSync {
                sync: ClockMethod::None,
                offset_bound_us: Some(1),
            })
        )]))
        .contains("synchronises no clocks")
    );
    assert!(
        why(clocks(&[(
            "lan",
            Some(ClockSync {
                sync: ClockMethod::Ntp,
                offset_bound_us: None,
            })
        )]))
        .contains("no `offset_bound_us`")
    );
}

/// The board network file's table parses, and refuses a key it does not know.
#[test]
fn the_clock_table_parses_from_a_network_file() {
    let n: crate::system_net::NetworkDef = toml::from_str(
        "subnet = \"192.168.50.0/24\"\n[clock]\nsync = \"gptp\"\noffset_bound_us = 2\n",
    )
    .unwrap();
    assert_eq!(n.clock, gptp(2));
    assert!(
        toml::from_str::<crate::system_net::NetworkDef>(
            "subnet = \"192.168.50.0/24\"\n[clock]\nsync = \"gptp\"\nbound = 2\n"
        )
        .is_err()
    );
}
