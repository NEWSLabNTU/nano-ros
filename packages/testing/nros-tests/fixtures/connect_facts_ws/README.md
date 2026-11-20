# connect_facts_ws

Test fixture for issue 2714: on the `linux` board, a domain and locator the
image's `system.toml` states are the baked rung, below `$ROS_DOMAIN_ID` /
`$NROS_LOCATOR`, and the environment overriding a stated value warns at boot.
One bringup per language (C, C++, Rust), each with a `<lang>_stated` image (its own domain and a
locator) and a `<lang>_unstated` one (`[system]`'s required `domain_id = 0`, no
locator). Consumed by `packages/testing/nros-tests/tests/host_connect_facts.rs`.

Phase-581 W12 adds a third image per bringup, `<lang>_identity`, for the
identity rows (RFC-0140 D9, issue 2739): it states its node's name and
namespace in `launch/identity.launch.xml`, its backend in `[system] rmw`, and
its session mode and endpoint in `rmw/peer.json5` (`mode: "peer"`, which this
build cannot run, so the boot shows which mode it used). `launch/system.launch.xml`
is the launch the `[[component]]` row would synthesise, authored because a
bringup with a `launch/` directory gets no synthesised one.
