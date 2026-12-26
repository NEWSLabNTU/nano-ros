//! A component's device stages reach the census once each.
//!
//! A stage is declared to the node's metadata as a device callback, and its
//! slot is counted where the executor writes it. Under the probe only the
//! declaration records; on a live executor only the slot does. So a census run
//! of a component that opens two stages holds two device rows, not four.

use core::ffi::c_void;

use nros::{
    Callback, CallbackCtx, Component, ComponentSlotStorage, EntityBounds, ExecutableNode,
    NodeContext, NodeOptions, NodeResult,
};
use nros_device::{
    PortCell, Raw, WorkerHandle,
    mock::{MockControl, MockMode, MockWorker},
};

// The posix C port DEFINES the `nros_platform_*` symbols the executor calls.
extern crate nros_platform_cffi as _;

/// The `"kind"` of every row of every node's `"timers"` array, in order.
fn timer_kinds(json: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (at, _) in json.match_indices("\"timers\":[") {
        let rest = &json[at + "\"timers\":[".len()..];
        // The array ends at the first `]` at depth 0.
        let mut depth = 0i32;
        let mut end = rest.len();
        for (i, c) in rest.char_indices() {
            match c {
                '{' | '[' => depth += 1,
                '}' => depth -= 1,
                ']' if depth == 0 => {
                    end = i;
                    break;
                }
                ']' => depth -= 1,
                _ => {}
            }
        }
        out.extend(
            rest[..end]
                .split("\"kind\":\"")
                .skip(1)
                .map(|s| s.split('"').next().unwrap_or("").to_owned()),
        );
    }
    assert!(json.contains("\"timers\":["), "no timers array: {json}");
    out
}

static CTRL: MockControl = MockControl::new(MockMode::Immediate);
static NPU: PortCell<MockWorker> = PortCell::new(MockWorker::new(&CTRL));
static NPU0: WorkerHandle<Raw> = WorkerHandle::new(&NPU);
static CTRL1: MockControl = MockControl::new(MockMode::Immediate);
static NPU1: PortCell<MockWorker> = PortCell::new(MockWorker::new(&CTRL1));
static NPU10: WorkerHandle<Raw> = WorkerHandle::new(&NPU1);

/// Two stages, one per device.
struct TwoStages;

impl Component for TwoStages {
    const NAME: &'static str = "two_stages";
    const ENTITY_BOUNDS: EntityBounds = EntityBounds::knob_caps().with_extensions(2);

    fn register(ctx: &mut NodeContext<'_>) -> NodeResult<()> {
        ctx.create_node(NodeOptions::new("cam"))?;
        let npu = nros_device::worker(ctx, &NPU0)?;
        nros_device::stage::<Raw>(ctx, npu, "detector", "on_detected")?;
        let npu = nros_device::worker(ctx, &NPU10)?;
        nros_device::stage::<Raw>(ctx, npu, "tracker", "on_tracked")
    }
}

impl ExecutableNode for TwoStages {
    type State = ();
    fn init() -> Self::State {}
    fn on_callback(_: &mut (), _: Callback<'_>, _: &mut CallbackCtx<'_>) {}
}

const M: usize = nros::config::MAX_CELL_ENTITIES;
type Store = ComponentSlotStorage<TwoStages, 1, M, M, M, M, M, M, 2>;

#[test]
fn a_census_run_counts_each_stage_once() {
    let _ = nros_rmw_metadata::nros_rmw_metadata_register();
    nros::metadata_mode::reset();
    nros::metadata_mode::listen_for_registrations();

    let config = nros::ExecutorConfig::new("").rmw("metadata");
    let mut executor = nros::Executor::open(&config).expect("the metadata backend must open");
    static STORE: Store = Store::new();
    // SAFETY: the test's live executor, valid for the call.
    let ret = unsafe {
        nros::__macro::install_node_typed_in((&raw mut executor).cast::<c_void>(), &STORE)
    };
    assert_eq!(ret, 0, "install the component");

    let export = nros::node_metadata::SourceMetadataExport::new("fixture_pkg", "two_stages")
        .executable("two_stages")
        .language("rust");
    let json = nros::metadata_mode::to_json(&export).expect("serialize");
    assert_eq!(
        timer_kinds(&json),
        vec!["device", "device"],
        "one device row per stage: {json}"
    );
}
