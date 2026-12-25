//! Phase 212.N.9 entry-poc lib — companion to `src/main.rs`.
//!
//! Exposes the `pub fn register(runtime)` symbol the
//! `nros::main!()` no-arg form emits as
//! `::entry_poc::register(runtime)?;`.
//!
//! The body is **intentionally empty** — this POC verifies the
//! macro emit + the Board boot path reach user code without needing
//! a live zenohd / executor. The actual `register()` symbol is
//! defined by the `nros::node!()` macro below; we provide an
//! `EntryPoc` that satisfies the trait but creates no real
//! subscriptions so `cargo build && ./target/debug/entry-poc`
//! exits 0 with no running RMW broker. Production Entry pkgs would
//! declare real nodes here.

#![no_std]

use nros::{
    Callback, CallbackCtx, Component, ExecutableNode, Logger, NodeContext, NodeResult, TickCtx,
    log_info,
};

static LOGGER: Logger = Logger::new("entry_poc");

pub struct EntryPoc;

impl Component for EntryPoc {
    const NAME: &'static str = "entry_poc";

    // issue 0857 — the cell registries this class fills, exactly: (publishers,
    // service servers, service clients, action clients, action servers). Undeclared
    // means `NROS_RUNTIME_MAX_CELL_ENTITIES` per kind, in `.bss`, twice over.
    const ENTITY_BOUNDS: nros::EntityBounds = nros::EntityBounds::exact(0, 0, 0, 0, 0);

    fn register(_ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        // No node / publisher / subscription — keeps the POC's
        // exit-0 contract under the no-zenohd CI environment.
        Ok(())
    }
}

impl ExecutableNode for EntryPoc {
    type State = ();
    // phase-521 W6 — no `tick`, so the entry may park past 10 ms.
    const HAS_TICK: bool = false;
    fn init() -> Self::State {}
    fn on_callback(_state: &mut Self::State, _cb: Callback<'_>, _ctx: &mut CallbackCtx<'_>) {}

    // GitHub #7659 -- a generated host image runs this at a clean stop (a
    // termination signal), census feature and all; the test watches for the
    // line (`nros_tests::output::ENTRY_POC_SHUTDOWN_MARKER`).
    fn on_shutdown(_state: &mut Self::State, _ctx: &mut TickCtx<'_>) {
        log_info!(&LOGGER, "entry_poc on_shutdown ran");
    }
}

nros::node!(EntryPoc);
