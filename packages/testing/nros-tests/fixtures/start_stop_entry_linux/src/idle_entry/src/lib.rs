//! GitHub #7640 fixture — the idle start/stop entry: `idle_bringup` declares
//! no sched tasks, so the image runs as one synthesized task with no cadence.

nros::main!(launch = "idle_bringup");
