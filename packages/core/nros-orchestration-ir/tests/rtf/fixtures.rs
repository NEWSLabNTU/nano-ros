//! Named example images. Each has a golden outcome in `golden/<name>.yaml`.

use crate::spec::{InputSpec, ModelSpec, NodeSpec, PathSpec, Trigger};

/// A sensor timer feeding a filter and a logger, a client its timer issues
/// requests on, one declared group pinned to an authored task on core 1, and
/// one left unbound for the derivation.
pub fn timer_fan_out() -> ModelSpec {
    ModelSpec::new()
        .node(
            NodeSpec::new("/sensor")
                .path(
                    PathSpec::timer("tick", 10.0)
                        .jitter(1.0)
                        .outputs(&["out", "ask"]),
                )
                .client("ask", "/calibrate"),
        )
        .node(
            NodeSpec::new("/filter")
                .input(InputSpec::sub("in", "/scan").min_interarrival(100.0))
                .path(
                    PathSpec::on("filter", &["in"])
                        .outputs(&["out"])
                        .max_latency(20.0),
                )
                .group("ctrl", false, Some("ctrl"), &["in"]),
        )
        .node(
            NodeSpec::new("/logger")
                .input(InputSpec::sub("log", "/filtered").topic_rate(20.0))
                .input(
                    InputSpec::server("calibrate", "/calibrate")
                        .min_interarrival(500.0)
                        .max_response(5.0),
                )
                .path(PathSpec::on("record", &["log"]))
                .path(PathSpec::on("answer", &["calibrate"]))
                .group("io", false, None, &["log", "calibrate"]),
        )
        .task("ctrl", Some(1))
        .exec("/sensor/tick", 300)
        .exec("/filter/filter", 1_200)
        .exec("/logger/record", 50)
        .target("zephyr", true)
}

/// Every release kind once, on a target without core affinity: a served
/// input, a rate-bounded one, an unbounded one, a one-shot loader, an
/// aperiodic path, an action server, and a reentrant group of two.
pub fn mixed_releases() -> ModelSpec {
    ModelSpec::new()
        .node(
            NodeSpec::new("/n")
                .input(InputSpec::sub("served", "/a").reservation(2.0, 50.0))
                .input(InputSpec::sub("capped", "/b").max_rate(4.0))
                .input(InputSpec::sub("free", "/c"))
                .path(
                    PathSpec::on("fuse", &["served", "capped"])
                        .sync()
                        .max_latency(30.0),
                )
                .path(PathSpec::new("load", Trigger::Once))
                .path(PathSpec::new("poke", Trigger::Aperiodic))
                .action("move", "/move", true)
                .group("io", true, Some("io"), &["served", "capped"]),
        )
        .task("io", Some(2))
        .target("freertos", false)
}

/// A safety image (a path carries `supervise:`) with an unbounded input:
/// refused, naming the keys that would bound it.
pub fn safety_refusal() -> ModelSpec {
    ModelSpec::new()
        .node(
            NodeSpec::new("/guard")
                .input(InputSpec::sub("cmd", "/cmd"))
                .path(
                    PathSpec::timer("watch", 50.0)
                        .max_latency(15.0)
                        .supervise(15.0),
                )
                .path(PathSpec::on("apply", &["cmd"])),
        )
        .target("zephyr", true)
}

/// Every fixture with its name, the golden file's stem.
pub fn all() -> Vec<(&'static str, ModelSpec)> {
    vec![
        ("timer_fan_out", timer_fan_out()),
        ("mixed_releases", mixed_releases()),
        ("safety_refusal", safety_refusal()),
    ]
}
