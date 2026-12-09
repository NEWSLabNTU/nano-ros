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

/// RFC-0150 §3.1 worked example: a timer chain. A camera timer (S1.R1,
/// Periodic with release jitter) feeds a detector whose input states its
/// `min_interarrival` (S1.R4) and a planner whose input has only its topic's
/// rate (S1.R5). Each callback carries one path, so its deadline is that
/// path's `max_latency` and its cost that path's bound; every callback lands
/// in a declared group on a derived task (S2.R1, S2.R4), except the planner,
/// whose code declares no group: its node's default group (S2.R2), which the
/// derivation does not cover, so it degrades to the default task (S2.R5).
pub fn timer_chain() -> ModelSpec {
    ModelSpec::new()
        .node(
            NodeSpec::new("/camera")
                .path(
                    PathSpec::timer("grab", 30.0)
                        .jitter(2.0)
                        .outputs(&["img"])
                        .max_latency(10.0),
                )
                .group("cam", false, None, &["grab"]),
        )
        .node(
            NodeSpec::new("/detect")
                .input(InputSpec::sub("img", "/image").min_interarrival(33.0))
                .path(
                    PathSpec::on("detect", &["img"])
                        .outputs(&["det"])
                        .max_latency(40.0),
                )
                .group("vision", false, None, &["img"]),
        )
        .node(
            NodeSpec::new("/plan")
                .input(InputSpec::sub("det", "/detections").topic_rate(30.0))
                .path(PathSpec::on("plan", &["det"]).max_latency(60.0)),
        )
        .exec("/camera/grab", 800)
        .exec("/detect/detect", 9_000)
        .exec("/plan/plan", 4_000)
        .target("zephyr", true)
}

/// RFC-0150 §3.1 worked example: a sync chain. One `sync:` path fuses two
/// inputs, so each input's callback carries it (S1.R2) and each costs the
/// whole fused path; the lidar is bounded by its topic's rate (S1.R5), the
/// IMU by its own `max_rate` (S1.R5, which wins over a topic rate). The
/// fused output feeds a controller whose input states `min_interarrival`.
/// The fusion node's group is reentrant, still exclusive within its task
/// (S2.R9).
pub fn sync_chain() -> ModelSpec {
    ModelSpec::new()
        .node(
            NodeSpec::new("/fuse")
                .input(InputSpec::sub("lidar", "/scan").topic_rate(10.0))
                .input(
                    InputSpec::sub("imu", "/imu")
                        .max_rate(100.0)
                        .topic_rate(200.0),
                )
                .path(
                    PathSpec::on("fuse", &["lidar", "imu"])
                        .sync()
                        .outputs(&["pose"])
                        .max_latency(50.0),
                )
                .group("sensors", true, None, &["lidar", "imu"]),
        )
        .node(
            NodeSpec::new("/ctrl")
                .input(InputSpec::sub("pose", "/pose").min_interarrival(100.0))
                .path(PathSpec::on("steer", &["pose"]).max_latency(20.0))
                .group("loop", false, None, &["pose"]),
        )
        .exec("/fuse/fuse", 3_000)
        .exec("/ctrl/steer", 700)
        .target("zephyr", true)
}

/// RFC-0150 §3.1 worked example: a service round trip. A 5 Hz timer issues
/// requests on a client, whose response callback inherits the timer's
/// release (S1.R7); the server's input is bounded by its `min_interarrival`
/// (S1.R4) and its deadline is its `max_response`, tighter than the path's
/// `max_latency`.
pub fn service_round_trip() -> ModelSpec {
    ModelSpec::new()
        .node(
            NodeSpec::new("/mission")
                .path(PathSpec::timer("tick", 5.0).outputs(&["ask"]))
                .client("ask", "/route")
                .group("mission", false, None, &["tick", "ask"]),
        )
        .node(
            NodeSpec::new("/router")
                .input(
                    InputSpec::server("route", "/route")
                        .min_interarrival(200.0)
                        .max_response(25.0),
                )
                .path(PathSpec::on("answer", &["route"]).max_latency(80.0))
                .group("srv", false, None, &["route"]),
        )
        .exec("/mission/tick", 150)
        .exec("/router/answer", 6_000)
        .target("zephyr", true)
}

/// A client no path issues requests on: its inherited set is empty, so its
/// release is Unanalysable (S1.R7) and, on an image nothing supervises, a
/// reported degradation rather than a refusal.
pub fn orphan_client() -> ModelSpec {
    ModelSpec::new()
        .node(
            NodeSpec::new("/probe")
                .path(PathSpec::timer("tick", 1.0))
                .client("ping", "/ping"),
        )
        .target("zephyr", true)
}

/// RFC-0150 §7.2 worked example: a path with two inputs and no `sync:`. It is
/// one path released by each input's callback, so both callbacks carry it,
/// each with its own release: one bounded by `min_interarrival` (S1.R4), one
/// with no bound at all (S1.R6), which on an unsupervised image is a
/// degradation.
pub fn multi_input_no_sync() -> ModelSpec {
    ModelSpec::new()
        .node(
            NodeSpec::new("/mux")
                .input(InputSpec::sub("auto", "/cmd_auto").min_interarrival(20.0))
                .input(InputSpec::sub("teleop", "/cmd_teleop"))
                .path(
                    PathSpec::on("select", &["auto", "teleop"])
                        .outputs(&["cmd"])
                        .max_latency(10.0),
                ),
        )
        .exec("/mux/select", 120)
        .target("zephyr", true)
}

/// RFC-0150 §7.1 worked example: one callback carrying paths of two chains.
/// A state input runs both a steering path (10 ms) and a logging path
/// (100 ms): the callback's deadline is the tighter of the two and its cost
/// the sum, because one release runs every carried path once (L1.3, L1.4).
pub fn shared_callback_two_chains() -> ModelSpec {
    ModelSpec::new()
        .node(
            NodeSpec::new("/hub")
                .input(InputSpec::sub("state", "/state").min_interarrival(10.0))
                .path(
                    PathSpec::on("steer", &["state"])
                        .outputs(&["cmd"])
                        .max_latency(10.0),
                )
                .path(
                    PathSpec::on("log", &["state"])
                        .outputs(&["rec"])
                        .max_latency(100.0),
                )
                .group("hub", false, None, &["state"]),
        )
        .exec("/hub/steer", 400)
        .exec("/hub/log", 200)
        .target("zephyr", true)
}

/// `safety_refusal` without `supervise:`: the same unbounded input is a
/// reported degradation, never a refusal (RFC-0150 §3.1, the refusal).
pub fn safety_refusal_unsupervised() -> ModelSpec {
    ModelSpec::new()
        .node(
            NodeSpec::new("/guard")
                .input(InputSpec::sub("cmd", "/cmd"))
                .path(PathSpec::timer("watch", 50.0).max_latency(15.0))
                .path(PathSpec::on("apply", &["cmd"])),
        )
        .target("zephyr", true)
}

/// A supervised image with three unanalysable callbacks of three kinds: an
/// unbounded input (S1.R6), an action server (S1.R8) and an aperiodic path
/// (S1.R10). The refusal lists every one, each with its rule and the keys
/// that would bound it, not only the first.
pub fn safety_refusal_every_callback() -> ModelSpec {
    ModelSpec::new()
        .node(
            NodeSpec::new("/arm")
                .input(InputSpec::sub("goal", "/goal"))
                .path(
                    PathSpec::timer("servo", 1000.0)
                        .max_latency(1.0)
                        .supervise(1.0),
                )
                .path(PathSpec::on("plan", &["goal"]))
                .path(PathSpec::new("estop", Trigger::Aperiodic))
                .action("move", "/move", true),
        )
        .exec("/arm/servo", 90)
        .target("zephyr", true)
}

/// Every fixture with its name, the golden file's stem.
pub fn all() -> Vec<(&'static str, ModelSpec)> {
    vec![
        ("timer_fan_out", timer_fan_out()),
        ("mixed_releases", mixed_releases()),
        ("safety_refusal", safety_refusal()),
        ("timer_chain", timer_chain()),
        ("sync_chain", sync_chain()),
        ("service_round_trip", service_round_trip()),
        ("orphan_client", orphan_client()),
        ("multi_input_no_sync", multi_input_no_sync()),
        ("shared_callback_two_chains", shared_callback_two_chains()),
        ("safety_refusal_unsupervised", safety_refusal_unsupervised()),
        (
            "safety_refusal_every_callback",
            safety_refusal_every_callback(),
        ),
    ]
}
