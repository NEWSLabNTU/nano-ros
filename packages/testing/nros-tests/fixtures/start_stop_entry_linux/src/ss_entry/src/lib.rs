//! GitHub #7640 fixture — the start/stop entry. `system.toml` states
//! `[image.ss] entry_shape = "start-stop"`, so `nros::main!` emits no `main`:
//! it exports `nros_app_start` / `nros_app_stop`, and `host/host.c` links this
//! archive and calls them.

nros::main!(launch = "ss_bringup");
