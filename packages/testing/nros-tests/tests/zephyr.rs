//! phase-295 W3.c — THE Zephyr native_sim example matrix consumer (RFC-0051).
//!
//! Parametrizes the hand-written per-cell zephyr families into cells of the
//! test matrix (`nros_tests::matrix`): every
//! `(ZephyrNativeSim, lang, rmw, workload, Example, Runtime)` row is ONE
//! `#[case]` of [`example_e2e`] — (rmw ∈ zenoh/cyclonedds/xrce) ×
//! (lang ∈ rust/c/cpp) × (workload ∈ pubsub/service/action), 27 cells — plus
//! the historical boot smokes as [`boot_smoke`] cells. The zephyr cyclone
//! runtime family previously split across
//! `tests/zephyr_cyclonedds_native_sim_e2e.rs` (pubsub + service e2e, rust
//! boot smokes; ex-~~`phase_118_collapse`~~) now lives HERE — one home per
//! family, that file is retired.
//!
//! Isolation, preserved 1:1 from the per-cell tests (until the phase-295 W4
//! allocator re-bake, the derivations below MIRROR the fixture bakes):
//! - **Ephemeral zenohd** (#166 / phase-286 W1): rust/cpp zenoh cells spin a
//!   per-test router; the image dials it via `-testargs --nros-locator`
//!   (`zephyr_component_main!` / `ZephyrBoard::run_components` read the
//!   override) — fully parallel.
//! - **Baked zenohd port**: C zenoh cells (+ the rust service cell) bake
//!   their router port at `west build` time —
//!   `PlatformConfig::zenohd_port_for(variant, lang)` (the allocator's
//!   7400-window with variant offset and lang stride since the phase-295
//!   W4 re-bake; the west lane computes the SAME formula).
//! - **Baked XRCE Agent port + domain**: xrce cells start a MicroXRCEAgent on
//!   `xrce_agent_port_for(variant, lang)` (2400 + offsets), matching the
//!   `CONFIG_NROS_XRCE_AGENT_PORT` bake. The port isolates only the
//!   client↔Agent hop: the Agent is a DDS participant on the domain the
//!   CLIENT names, so each xrce image also bakes its own
//!   `CONFIG_NROS_DOMAIN_ID` (`alloc::dds_domain_of` — 31–39, issue 2221).
//! - **Baked Cyclone domain**: cyclonedds cells need no router/agent — SPDP
//!   multicast discovery on the per-(variant, lang) `CONFIG_NROS_DOMAIN_ID`
//!   bake (`alloc::domain_of` — domains 22–30; pairs share, sets differ →
//!   distinct RTPS ports).
//!
//! Skip semantics are identical to the per-cell tests: no zephyr workspace /
//! missing or STALE west image (`just zephyr build-fixtures`) / missing XRCE
//! agent → `nros_tests::unmet!`. The `--seed` uniqueness (`ZephyrProcess`
//! injects one per spawn — identical native_sim entropy otherwise yields
//! identical GUIDs and discovery sees the peer as itself) and the
//! `--nros-locator` runtime-dial mechanics are unchanged.
//!
//! Bespoke tests kept below the matrix (NOT (rmw × lang × workload) cells):
//! the zephyr↔native cross-platform interop pairs (pubsub both directions +
//! bidirectional, service both directions, C++ pubsub both directions), the
//! workspace-Entry native_sim e2e (Workspace kind), and — phase-455 W4 — the
//! goal-COMPLETION rate probe, which pairs the `rust/action-server` image with
//! the NATIVE `bins/action-client-multigoal` rather than with its own
//! `action-client` example. The availability probe is retired (see below).
//!
//! Run with: `cargo nextest run -p nros-tests --test zephyr`
//! (slice a family: `-E 'binary(zephyr) and test(pubsub)'`).

use nros_tests::{
    BakedDomainHold,
    alloc::dds_domain_of,
    count_pattern,
    fixtures::{
        RequireFixture, XrceAgent, ZenohRouter, build_native_listener, build_native_service_client,
        build_native_service_server, build_native_talker, require_xrce_agent,
    },
    hold_baked_domain,
    matrix::{Lang, PlatformId, Rmw, Workload},
    output, platform,
    zephyr::{
        ZephyrPlatform, ZephyrProcess, get_prebuilt_zephyr_example,
        get_prebuilt_zephyr_workspace_entry, hold_baked_identity, require_zephyr,
    },
};
use rstest::rstest;
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

// =============================================================================
// Shared markers + helpers
// =============================================================================

/// Zephyr boot banner (printed by every native_sim image before app code).
const ZEPHYR_BOOT_BANNER: &str = "Booting Zephyr";

/// A listener is ready once its subscription exists.
///
/// phase-535 W4 — the pair images run the workspace programs, which print
/// `LISTENER_READY_MARKER` in every language. The old leaves' single-node
/// `zephyr_component_main!` printed `"Waiting for messages"` instead, and the
/// C++ workspace listener prints no such line. Bound to the shared table, never
/// respelled (phase-342 W7, issue 0481).
const NODE_READY_MARKER: &str = nros_tests::output::LISTENER_READY_MARKER;

/// Lax server-readiness prefix: matches BOTH the component-main
/// `"Waiting for messages"` marker (rust servers) and the canonical
/// `SERVICE_SERVER_READY_MARKER` (`"Waiting for service requests"`, C/C++
/// servers) — the historical per-cell service tests keyed on this prefix.
///
/// phase-342 W7 — this one is DELIBERATE, not the issue-0481 defect it
/// resembles. 0481 was about a literal that matched some binaries by accident;
/// this is a union that must match two legitimate spellings, because a zephyr
/// server cell's readiness line depends on whether the node is rust
/// (component-main) or C/C++ (the canonical server marker). One constant cannot
/// be both, so the prefix is the honest encoding of "either of these".
///
/// The real improvement is per-cell markers keyed on the cell's LANGUAGE — the
/// shape `output::ready_marker(role, lang)` already uses — which would remove
/// the union entirely. NOT done here: it changes which line each cell waits on,
/// and no zephyr tree is provisioned on this host to verify it against
/// (`third-party/zephyr` is absent; provisioning is a west init plus SDK). A
/// readiness change that cannot be run is exactly the change that fails
/// silently.
const SERVER_READY_LAX: &str = "Waiting";

fn count_zephyr_received(output: &str) -> usize {
    // All Zephyr listener fixtures (c/cpp/rust) print the canonical
    // listener sample line (Phase 198.2 normalized the rust fixture).
    output
        .lines()
        .filter(|line| line.contains(nros_tests::output::LISTENER_LOG_PREFIX))
        .count()
}

fn rmw_str(r: Rmw) -> &'static str {
    match r {
        Rmw::Zenoh => "zenoh",
        Rmw::Cyclonedds => "cyclonedds",
        Rmw::Xrce => "xrce",
        Rmw::Uorb => "uorb",
        Rmw::Local => "local",
    }
}

/// Issue 2228 — the baked identity an example image of `case` dials: one per
/// (rmw, lang, variant), the unit `zephyr-fixture-leaves.sh` bakes a domain /
/// router port / Agent port for. Both roles of a pair share it, so the key is
/// the VARIANT, never the role.
/// Issue 2221 — hold the DDS domain a baked native_sim image joins, for the
/// RMWs that put one on the RTPS bus (Cyclone; XRCE through its Agent), so a
/// native test's `unique_ros_domain_id` steps past it. Zenoh images join no
/// domain, so they hold nothing.
fn hold_baked_dds_domain(rmw: Rmw, lang: Lang, case: &str) -> Option<BakedDomainHold> {
    if !matches!(rmw, Rmw::Cyclonedds | Rmw::Xrce) {
        return None;
    }
    let workload = match case {
        "talker" | "listener" => Workload::Pubsub,
        "service-server" | "service-client" => Workload::Service,
        "action-server" | "action-client" => Workload::Action,
        other => unreachable!("no baked zephyr example image for {other:?}"),
    };
    let domain = dds_domain_of(PlatformId::ZephyrNativeSim, lang, workload, rmw);
    Some(hold_baked_domain(domain))
}

fn baked_identity_key(rmw: Rmw, lang: Lang, case: &str) -> String {
    let variant = match case {
        "talker" | "listener" => "pubsub",
        "service-server" | "service-client" => "service",
        "action-server" | "action-client" => "action",
        other => other,
    };
    format!("zephyr-{}-{}-{variant}", rmw_str(rmw), lang.as_str())
}

/// Resolve a prebuilt Zephyr native_sim example image for (lang, case, rmw).
///
/// phase-535 W4 (RFC-0122 D4) — the pairs are images of the behaviour
/// bringups now, so the case names a ROLE of the (zephyr, lang, rmw) Example
/// cell and `fixtures::workspace_image` answers which image runs it. Missing
/// OR stale images fail (`unmet!`) with the `just zephyr build-fixtures`
/// remedy — tests never build fixtures in their bodies (Phase 179.I).
fn resolve_example(lang: Lang, case: &str, rmw: Rmw) -> PathBuf {
    use nros_tests::fixtures::workspace_image::{PairRole, resolve_coord};
    let role = match case {
        "talker" => PairRole::Talker,
        "listener" => PairRole::Listener,
        "service-server" => PairRole::ServiceServer,
        "service-client" => PairRole::ServiceClient,
        "action-server" => PairRole::ActionServer,
        "action-client" => PairRole::ActionClient,
        other => unreachable!("no zephyr pair role {other:?}"),
    };
    // Issue 2313 — the Rust Cyclone pairs are images too now.
    resolve_coord(PlatformId::ZephyrNativeSim, lang, rmw, role).unwrap_or_else(|e| {
        nros_tests::unmet!(
            "zephyr {}/{case} {} image not prebuilt or stale \
             (run `just zephyr build-fixtures`): {e:?}",
            lang.as_str(),
            rmw_str(rmw)
        )
    })
}

/// Poll `proc`'s accumulated output until it carries at least `min`
/// listener sample lines, or `timeout` elapses. Returns everything seen.
fn wait_for_received_count(proc: &ZephyrProcess, min: usize, timeout: Duration) -> String {
    let deadline = Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let out = proc.wait_for_pattern(output::LISTENER_LOG_PREFIX, remaining);
        if count_pattern(&out, output::LISTENER_LOG_PREFIX) >= min || Instant::now() >= deadline {
            return out;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

// =============================================================================
// Cell table types
// =============================================================================

/// How the cell's pair is isolated from its siblings. Every baked value is
/// the MIRROR of the fixture's compile-time bake until the phase-295 W4
/// allocator re-bake.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Iso {
    /// Per-test ephemeral zenohd; both images dial it at runtime via
    /// `-testargs --nros-locator` (#166 / phase-286 W1).
    EphemeralZenohd,
    /// zenohd on the image's compile-time-baked port —
    /// `ZEPHYR.zenohd_port_for(variant, lang)` (the allocator's number).
    BakedZenohd,
    /// MicroXRCEAgent on the image's baked UDP port —
    /// `ZEPHYR.xrce_agent_port_for(variant, lang)` (the allocator's number).
    /// The Agent's DDS side joins the image's baked domain (31–39), which is
    /// what keeps two xrce cells apart on RTPS (issue 2221).
    BakedXrceAgent,
    /// Nothing to spawn: Cyclone SPDP multicast on the baked
    /// per-(variant, lang) `CONFIG_NROS_DOMAIN_ID` (allocator domains 22–30).
    BakedCycloneDomain,
}

/// Server-side corroboration for action cells (preserved per-cell from the
/// pre-consolidation asserts).
#[derive(Copy, Clone, Debug)]
enum ServerCheck {
    /// The server must have received/executed the goal
    /// (`ACTION_GOAL_REQUEST_PREFIX` or `ACTION_EXECUTING_MARKER`).
    GoalReceived,
    /// The server must have completed the goal
    /// (`ACTION_GOAL_SUCCEEDED_MARKER`).
    GoalSucceeded,
}

/// One (rmw × lang × workload) Zephyr native_sim matrix cell.
struct Cell {
    rmw: Rmw,
    lang: Lang,
    workload: Workload,
    iso: Iso,
    /// Server/listener readiness marker waited on before the peer starts.
    ready_marker: &'static str,
    ready_secs: u64,
    /// Whether a missed readiness marker panics (some historical cells
    /// tolerated it and let the client-side wait carry the failure).
    ready_fatal: bool,
    /// Extra settle after readiness (xrce action: the Agent needs time to
    /// propagate the server's CREATE_REPLIER ack under load).
    post_ready_ms: u64,
    /// Client/listener success window.
    window_secs: u64,
    /// Pubsub only: minimum delivered sample lines.
    min_received: usize,
    /// Action only: the client must also log feedback frames.
    require_feedback: bool,
    /// Action only: server-side corroboration.
    server_check: Option<ServerCheck>,
    /// Provenance / nuance — folded into failure messages so a red cell
    /// still names the seam it pins.
    note: &'static str,
}

impl Cell {
    fn id(&self) -> String {
        format!(
            "{}/{}/{:?}",
            rmw_str(self.rmw),
            self.lang.as_str(),
            self.workload
        )
    }
}

/// Isolation guards — held for the whole cell (Drop tears them down).
#[allow(dead_code)] // held for Drop, never read
enum IsoGuard {
    Router(ZenohRouter),
    Agent(XrceAgent),
    None,
}

/// Start the cell's isolation resource. Returns the guard plus the runtime
/// locator to dial (ephemeral cells only — baked cells' images carry their
/// endpoint at compile time).
fn setup_isolation(cell: &Cell) -> (IsoGuard, Option<String>) {
    let variant = cell
        .workload
        .as_test_variant()
        .expect("example cells use the classic pubsub/service/action variants");
    let lang = cell.lang.as_test_lang();
    match cell.iso {
        Iso::EphemeralZenohd => {
            let router = nros_tests::fixtures::or_unmet(ZenohRouter::start_unique());
            let locator = router.locator();
            eprintln!("[{}] ephemeral zenohd on {locator}", cell.id());
            (IsoGuard::Router(router), Some(locator))
        }
        Iso::BakedZenohd => {
            // Baked router port — the allocator's number, which is also
            // the fixture's locator bake.
            let port = platform::ZEPHYR.zenohd_port_for(variant, lang);
            let router = nros_tests::fixtures::or_unmet(ZenohRouter::start(port));
            eprintln!("[{}] zenohd on baked port {port}", cell.id());
            (IsoGuard::Router(router), None)
        }
        Iso::BakedXrceAgent => {
            // Baked Agent port (matches the `CONFIG_NROS_XRCE_AGENT_PORT`
            // west bake — `just/zephyr.just` — until the W4 re-bake).
            let port = platform::ZEPHYR.xrce_agent_port_for(variant, lang);
            let agent = XrceAgent::start(port).expect("Failed to start XRCE Agent");
            eprintln!("[{}] XRCE Agent on baked port {port}", cell.id());
            (IsoGuard::Agent(agent), None)
        }
        Iso::BakedCycloneDomain => {
            // Cyclone SPDP multicast on the baked per-(variant, lang)
            // allocator domain (22–30) — nothing to spawn.
            (IsoGuard::None, None)
        }
    }
}

/// Boot a native_sim image, dialing `locator` when the cell is ephemeral.
fn start_image(bin: &Path, locator: &Option<String>, what: &str) -> ZephyrProcess {
    match locator {
        Some(loc) => ZephyrProcess::start_with_locator(bin, ZephyrPlatform::NativeSim, loc),
        None => ZephyrProcess::start(bin, ZephyrPlatform::NativeSim),
    }
    .unwrap_or_else(|e| panic!("Failed to start {what}: {e:?}"))
}

/// Issue 1424 — read each image's heap verdict while it is still ALIVE.
///
/// Read before the kill (a killed process has no memory to read) and SCORED
/// after the workload's own assertion (`assert_heap_verdicts`), so a cell that
/// failed to deliver keeps that as its headline rather than reporting a heap
/// number for a run that never did its work.
fn heap_verdicts(procs: [(&str, &mut ZephyrProcess); 2]) -> Vec<(String, Result<String, String>)> {
    procs
        .into_iter()
        .map(|(role, p)| (role.to_string(), p.heap_headroom()))
        .collect()
}

/// Every image in the cell kept the headroom `read-boot-report.py
/// --heap-headroom` requires over its MEASURED platform-heap peak, or the cell
/// fails naming `CONFIG_NROS_MEMORY_HEAP_BYTES` and the value to raise it to.
fn assert_heap_verdicts(cell: &Cell, verdicts: Vec<(String, Result<String, String>)>) {
    let mut refused = Vec::new();
    for (role, v) in verdicts {
        match v {
            Ok(line) => eprintln!("[{}] {role}: {line}", cell.id()),
            Err(why) => refused.push(format!("{role}: {why}")),
        }
    }
    assert!(
        refused.is_empty(),
        "[{}] the platform heap gate refused — {}:\n{}",
        cell.id(),
        cell.note,
        refused.join("\n")
    );
}

// =============================================================================
// The parametrized matrix consumer — 27 (rmw × lang × workload) cells
// =============================================================================

/// One Zephyr native_sim example cell: boot the in-image pair against the
/// cell's isolation resource and prove the workload contract. Case names
/// carry `<rmw>_<lang>_<workload>_e2e` so the `.config/nextest.toml` groups
/// can slice by family (e.g. `test(xrce)`, `test(zenoh_cpp_service_e2e)`).
#[rstest]
// ── zenoh ────────────────────────────────────────────────────────────────
#[case::zenoh_rust_pubsub_e2e(Cell {
    rmw: Rmw::Zenoh, lang: Lang::Rust, workload: Workload::Pubsub,
    iso: Iso::EphemeralZenohd,
    ready_marker: NODE_READY_MARKER, ready_secs: 30, ready_fatal: true,
    post_ready_ms: 0, window_secs: 40, min_received: 1,
    require_feedback: false, server_check: None,
    note: "ex test_zephyr_talker_to_listener_e2e — zenoh-pico session over NSOS; \
           readiness poll replaced the Phase 89.12 fixed-sleep flake",
})]
#[case::zenoh_c_pubsub_e2e(Cell {
    rmw: Rmw::Zenoh, lang: Lang::C, workload: Workload::Pubsub,
    iso: Iso::BakedZenohd,
    ready_marker: NODE_READY_MARKER, ready_secs: 30, ready_fatal: true,
    post_ready_ms: 0, window_secs: 30, min_received: 1,
    require_feedback: false, server_check: None,
    note: "ex test_zephyr_c_talker_to_listener_e2e (Phase 183.1 closed the zephyr/c hole)",
})]
#[case::zenoh_cpp_pubsub_e2e(Cell {
    rmw: Rmw::Zenoh, lang: Lang::Cpp, workload: Workload::Pubsub,
    iso: Iso::EphemeralZenohd,
    ready_marker: NODE_READY_MARKER, ready_secs: 30, ready_fatal: true,
    post_ready_ms: 0, window_secs: 40, min_received: 3,
    require_feedback: false, server_check: None,
    note: "ex test_zephyr_cpp_talker_to_listener_e2e — ≥3 deliveries (historical margin)",
})]
#[case::zenoh_rust_service_e2e(Cell {
    rmw: Rmw::Zenoh, lang: Lang::Rust, workload: Workload::Service,
    iso: Iso::BakedZenohd,
    ready_marker: SERVER_READY_LAX, ready_secs: 30, ready_fatal: false,
    post_ready_ms: 0, window_secs: 30, min_received: 0,
    require_feedback: false, server_check: None,
    note: "ex test_zephyr_rust_service_e2e (Phase 183.3 — rust had pubsub+action but \
           no service); baked port 7466",
})]
#[case::zenoh_c_service_e2e(Cell {
    rmw: Rmw::Zenoh, lang: Lang::C, workload: Workload::Service,
    iso: Iso::BakedZenohd,
    ready_marker: SERVER_READY_LAX, ready_secs: 30, ready_fatal: false,
    post_ready_ms: 0, window_secs: 30, min_received: 0,
    require_feedback: false, server_check: None,
    note: "ex test_zephyr_c_service_server_to_client_e2e (Phase 183.1)",
})]
#[case::zenoh_cpp_service_e2e(Cell {
    rmw: Rmw::Zenoh, lang: Lang::Cpp, workload: Workload::Service,
    iso: Iso::EphemeralZenohd,
    ready_marker: SERVER_READY_LAX, ready_secs: 30, ready_fatal: false,
    post_ready_ms: 0, window_secs: 30, min_received: 0,
    require_feedback: false, server_check: None,
    note: "ex test_zephyr_cpp_service_server_to_client_e2e — one-shot AddTwoIntsClient \
           (a single reply is the whole contract)",
})]
#[case::zenoh_rust_action_e2e(Cell {
    rmw: Rmw::Zenoh, lang: Lang::Rust, workload: Workload::Action,
    iso: Iso::EphemeralZenohd,
    ready_marker: output::ACTION_SERVER_READY_MARKER, ready_secs: 60, ready_fatal: true,
    post_ready_ms: 0, window_secs: 150, min_received: 0,
    require_feedback: true, server_check: Some(ServerCheck::GoalReceived),
    note: "ex test_zephyr_action_e2e — 3 queryable declarations serialize at ~10 s each \
           on zenoh-pico (Phase 160.C), hence the 60 s readiness + 150 s client budget",
})]
#[case::zenoh_c_action_e2e(Cell {
    rmw: Rmw::Zenoh, lang: Lang::C, workload: Workload::Action,
    iso: Iso::BakedZenohd,
    ready_marker: output::ACTION_SERVER_READY_MARKER, ready_secs: 30, ready_fatal: true,
    post_ready_ms: 0, window_secs: 60, min_received: 0,
    require_feedback: false, server_check: None,
    note: "ex test_zephyr_c_action_server_to_client_e2e — un-ignored 2026-07-12 after the \
           stale readiness-marker false diagnosis (the #174 class)",
})]
#[case::zenoh_cpp_action_e2e(Cell {
    rmw: Rmw::Zenoh, lang: Lang::Cpp, workload: Workload::Action,
    iso: Iso::EphemeralZenohd,
    ready_marker: output::ACTION_SERVER_READY_MARKER, ready_secs: 60, ready_fatal: true,
    post_ready_ms: 0, window_secs: 90, min_received: 0,
    require_feedback: false, server_check: Some(ServerCheck::GoalSucceeded),
    note: "ex test_zephyr_cpp_action_server_to_client_e2e — client needs ~25 s to reach \
           send_goal (3 service-client declarations, Phase 160.C)",
})]
// ── cyclonedds (SPDP multicast; baked allocator domains 22–30) ───────────
#[case::cyclonedds_rust_pubsub_e2e(Cell {
    rmw: Rmw::Cyclonedds, lang: Lang::Rust, workload: Workload::Pubsub,
    iso: Iso::BakedCycloneDomain,
    ready_marker: NODE_READY_MARKER, ready_secs: 30, ready_fatal: false,
    post_ready_ms: 0, window_secs: 20, min_received: 1,
    require_feedback: false, server_check: None,
    note: "ex zephyr_cyclonedds_native_sim_e2e::test_zephyr_rust_cyclonedds_pubsub_e2e — \
           NSOS getifaddrs + IP_ADD_MEMBERSHIP forwarding + per-spawn --seed (identical \
           GUID prefixes otherwise stall SPDP)",
})]
#[case::cyclonedds_c_pubsub_e2e(Cell {
    rmw: Rmw::Cyclonedds, lang: Lang::C, workload: Workload::Pubsub,
    iso: Iso::BakedCycloneDomain,
    ready_marker: NODE_READY_MARKER, ready_secs: 30, ready_fatal: false,
    post_ready_ms: 0, window_secs: 20, min_received: 1,
    require_feedback: false, server_check: None,
    note: "ex zephyr_cyclonedds_native_sim_e2e::test_zephyr_c_cyclonedds_pubsub_e2e — the \
           C CMake generates the Cyclone dds_topic_descriptor_t the nros C codegen omits",
})]
#[case::cyclonedds_cpp_pubsub_e2e(Cell {
    rmw: Rmw::Cyclonedds, lang: Lang::Cpp, workload: Workload::Pubsub,
    iso: Iso::BakedCycloneDomain,
    ready_marker: NODE_READY_MARKER, ready_secs: 30, ready_fatal: false,
    post_ready_ms: 0, window_secs: 20, min_received: 1,
    require_feedback: false, server_check: None,
    note: "ex zephyr_cyclonedds_native_sim_e2e::test_zephyr_cpp_cyclonedds_pubsub_e2e — \
           16 MiB malloc arena + NSOS offload overlay parity with the Rust image",
})]
#[case::cyclonedds_rust_service_e2e(Cell {
    rmw: Rmw::Cyclonedds, lang: Lang::Rust, workload: Workload::Service,
    iso: Iso::BakedCycloneDomain,
    ready_marker: SERVER_READY_LAX, ready_secs: 30, ready_fatal: false,
    post_ready_ms: 0, window_secs: 20, min_received: 0,
    require_feedback: false, server_check: None,
    note: "ex zephyr_cyclonedds_native_sim_e2e::test_zephyr_rust_cyclonedds_service_e2e — \
           pins the backend service_type_name trailing-underscore strip",
})]
#[case::cyclonedds_c_service_e2e(Cell {
    rmw: Rmw::Cyclonedds, lang: Lang::C, workload: Workload::Service,
    iso: Iso::BakedCycloneDomain,
    ready_marker: SERVER_READY_LAX, ready_secs: 30, ready_fatal: false,
    post_ready_ms: 0, window_secs: 20, min_received: 0,
    require_feedback: false, server_check: None,
    note: "ex zephyr_cyclonedds_native_sim_e2e::test_zephyr_c_cyclonedds_service_e2e — \
           Phase 171.0.a volatile-reader-match fix (client wrote before the match)",
})]
#[case::cyclonedds_cpp_service_e2e(Cell {
    rmw: Rmw::Cyclonedds, lang: Lang::Cpp, workload: Workload::Service,
    iso: Iso::BakedCycloneDomain,
    ready_marker: SERVER_READY_LAX, ready_secs: 30, ready_fatal: false,
    post_ready_ms: 0, window_secs: 20, min_received: 0,
    require_feedback: false, server_check: None,
    note: "ex zephyr_cyclonedds_native_sim_e2e::test_zephyr_cpp_cyclonedds_service_e2e",
})]
#[case::cyclonedds_rust_action_e2e(Cell {
    rmw: Rmw::Cyclonedds, lang: Lang::Rust, workload: Workload::Action,
    iso: Iso::BakedCycloneDomain,
    ready_marker: output::ACTION_SERVER_READY_MARKER, ready_secs: 30, ready_fatal: true,
    post_ready_ms: 0, window_secs: 90, min_received: 0,
    require_feedback: false, server_check: Some(ServerCheck::GoalReceived),
    note: "ex test_zephyr_dds_rs_action_e2e",
})]
#[case::cyclonedds_c_action_e2e(Cell {
    rmw: Rmw::Cyclonedds, lang: Lang::C, workload: Workload::Action,
    iso: Iso::BakedCycloneDomain,
    ready_marker: output::ACTION_SERVER_READY_MARKER, ready_secs: 60, ready_fatal: true,
    post_ready_ms: 0, window_secs: 60, min_received: 0,
    require_feedback: false, server_check: Some(ServerCheck::GoalSucceeded),
    note: "ex test_zephyr_dds_c_action_e2e — Cyclone-on-Zephyr declares action entities \
           at ~10 s each, hence the 60 s readiness window",
})]
#[case::cyclonedds_cpp_action_e2e(Cell {
    rmw: Rmw::Cyclonedds, lang: Lang::Cpp, workload: Workload::Action,
    iso: Iso::BakedCycloneDomain,
    ready_marker: output::ACTION_SERVER_READY_MARKER, ready_secs: 60, ready_fatal: true,
    post_ready_ms: 0, window_secs: 60, min_received: 0,
    require_feedback: false, server_check: Some(ServerCheck::GoalSucceeded),
    note: "ex test_zephyr_dds_cpp_action_e2e",
})]
// ── xrce (MicroXRCEAgent on the baked per-(variant, lang) port) ──────────
#[case::xrce_rust_pubsub_e2e(Cell {
    rmw: Rmw::Xrce, lang: Lang::Rust, workload: Workload::Pubsub,
    iso: Iso::BakedXrceAgent,
    ready_marker: NODE_READY_MARKER, ready_secs: 30, ready_fatal: false,
    post_ready_ms: 0, window_secs: 30, min_received: 1,
    require_feedback: false, server_check: None,
    note: "ex test_zephyr_xrce_rust_talker_listener",
})]
#[case::xrce_c_pubsub_e2e(Cell {
    rmw: Rmw::Xrce, lang: Lang::C, workload: Workload::Pubsub,
    iso: Iso::BakedXrceAgent,
    ready_marker: NODE_READY_MARKER, ready_secs: 30, ready_fatal: false,
    post_ready_ms: 0, window_secs: 30, min_received: 1,
    require_feedback: false, server_check: None,
    note: "ex test_zephyr_xrce_c_talker_listener — pins the C talker's immediate \
           XRCE output-stream flush after publish",
})]
#[case::xrce_cpp_pubsub_e2e(Cell {
    rmw: Rmw::Xrce, lang: Lang::Cpp, workload: Workload::Pubsub,
    iso: Iso::BakedXrceAgent,
    ready_marker: NODE_READY_MARKER, ready_secs: 30, ready_fatal: false,
    post_ready_ms: 0, window_secs: 30, min_received: 1,
    require_feedback: false, server_check: None,
    note: "ex test_zephyr_xrce_cpp_talker_listener (Phase 96.1) — needs distinct XRCE \
           session_names per cpp process (shared-key hash collided as one client)",
})]
#[case::xrce_rust_service_e2e(Cell {
    rmw: Rmw::Xrce, lang: Lang::Rust, workload: Workload::Service,
    iso: Iso::BakedXrceAgent,
    ready_marker: SERVER_READY_LAX, ready_secs: 30, ready_fatal: false,
    post_ready_ms: 0, window_secs: 30, min_received: 0,
    require_feedback: false, server_check: None,
    note: "ex test_zephyr_xrce_rust_service_e2e (Phase 95.A)",
})]
#[case::xrce_c_service_e2e(Cell {
    rmw: Rmw::Xrce, lang: Lang::C, workload: Workload::Service,
    iso: Iso::BakedXrceAgent,
    ready_marker: SERVER_READY_LAX, ready_secs: 30, ready_fatal: false,
    post_ready_ms: 0, window_secs: 30, min_received: 0,
    require_feedback: false, server_check: None,
    note: "ex test_zephyr_xrce_c_service_e2e (Phase 183.1)",
})]
#[case::xrce_cpp_service_e2e(Cell {
    rmw: Rmw::Xrce, lang: Lang::Cpp, workload: Workload::Service,
    iso: Iso::BakedXrceAgent,
    ready_marker: SERVER_READY_LAX, ready_secs: 30, ready_fatal: false,
    post_ready_ms: 0, window_secs: 30, min_received: 0,
    require_feedback: false, server_check: None,
    note: "ex test_zephyr_xrce_cpp_service_e2e (Phase 96.1)",
})]
#[case::xrce_rust_action_e2e(Cell {
    rmw: Rmw::Xrce, lang: Lang::Rust, workload: Workload::Action,
    iso: Iso::BakedXrceAgent,
    ready_marker: output::ACTION_SERVER_READY_MARKER, ready_secs: 30, ready_fatal: true,
    post_ready_ms: 1500, window_secs: 60, min_received: 0,
    require_feedback: true, server_check: None,
    note: "ex test_zephyr_xrce_rust_action_e2e — the 1500 ms settle lets the Agent \
           propagate the server's CREATE_REPLIER ack under full-suite load",
})]
#[case::xrce_c_action_e2e(Cell {
    rmw: Rmw::Xrce, lang: Lang::C, workload: Workload::Action,
    iso: Iso::BakedXrceAgent,
    ready_marker: output::ACTION_SERVER_READY_MARKER, ready_secs: 30, ready_fatal: true,
    post_ready_ms: 0, window_secs: 60, min_received: 0,
    require_feedback: false, server_check: None,
    note: "ex test_zephyr_xrce_c_action_e2e (Phase 183.1)",
})]
#[case::xrce_cpp_action_e2e(Cell {
    rmw: Rmw::Xrce, lang: Lang::Cpp, workload: Workload::Action,
    iso: Iso::BakedXrceAgent,
    ready_marker: output::ACTION_SERVER_READY_MARKER, ready_secs: 30, ready_fatal: false,
    post_ready_ms: 0, window_secs: 60, min_received: 0,
    require_feedback: false, server_check: None,
    note: "ex test_zephyr_xrce_cpp_action_e2e — this Fibonacci server completes with a \
           result and streams NO feedback (result-only gate; the #164 marker class)",
})]
fn example_e2e(#[case] cell: Cell) {
    require_zephyr();
    if matches!(cell.iso, Iso::BakedXrceAgent) {
        require_xrce_agent();
    }

    let (first_role, second_role) = match cell.workload {
        Workload::Pubsub => ("listener", "talker"),
        Workload::Service => ("service-server", "service-client"),
        Workload::Action => ("action-server", "action-client"),
        other => unreachable!("no zephyr example cell for {other:?}"),
    };
    // Resolve BOTH images before spawning anything (skip fast + cleanly).
    let first_bin = resolve_example(cell.lang, first_role, cell.rmw);
    let second_bin = resolve_example(cell.lang, second_role, cell.rmw);

    // Issue 2228 — no other test may run these images' baked identity while
    // this pair is on it, or the listener counts a talker that is not ours.
    // Declared before both processes, so it is dropped after them.
    let _identity = hold_baked_identity(&baked_identity_key(cell.rmw, cell.lang, first_role));
    // Issue 2221 — taken after the identity hold, in the same order as
    // `boot_smoke`, so two tests waiting on both cannot hold one each.
    let _domain = hold_baked_dds_domain(cell.rmw, cell.lang, first_role);
    let (_iso_guard, locator) = setup_isolation(&cell);

    // Subscriber/server first, so its declarations are live before the
    // talker/client starts (Phase 89.12 flake class).
    let first = start_image(&first_bin, &locator, first_role);
    let ready_out = first.wait_for_pattern(cell.ready_marker, Duration::from_secs(cell.ready_secs));
    if cell.ready_fatal && !ready_out.contains(cell.ready_marker) {
        // issue 0557 / phase-358 W5 — lead with the GUEST's error when it has
        // one. "didn't reach readiness within 60 s" is true and is the wrong
        // headline for a boot that died immediately: the marker was never
        // going to arrive, and the reader starts investigating latency instead
        // of the `run_components failed rc=-100` four lines up. Same shape as
        // issue 0445 one layer out — a self-explaining verdict standing in
        // front of the real result.
        let verdict = match nros_tests::output::first_guest_failure(&ready_out) {
            Some(line) => format!(
                "FAILED AT BOOT: {line}\n  (readiness marker `{}` never arrived; \
                 the {} s wait observed the failure, it did not cause it)",
                cell.ready_marker, cell.ready_secs
            ),
            None => format!(
                "didn't reach readiness (`{}`) within {} s",
                cell.ready_marker, cell.ready_secs
            ),
        };
        panic!(
            "[{}] {first_role} {verdict} — {}.\nOutput:\n{}",
            cell.id(),
            cell.note,
            ready_out
        );
    }
    let mut first = first;
    if cell.post_ready_ms > 0 {
        std::thread::sleep(Duration::from_millis(cell.post_ready_ms));
    }

    let mut second = start_image(&second_bin, &locator, second_role);
    let window = Duration::from_secs(cell.window_secs);

    match cell.workload {
        Workload::Pubsub => {
            let listener_out = wait_for_received_count(&first, cell.min_received, window);
            let heap = heap_verdicts([(first_role, &mut first), (second_role, &mut second)]);
            second.kill();
            first.kill();
            eprintln!("[{}] listener output:\n{listener_out}", cell.id());
            let n = count_zephyr_received(&listener_out);
            assert!(
                n >= cell.min_received,
                "[{}] listener received {n} sample(s), expected ≥{} — {}.\nOutput:\n{}",
                cell.id(),
                cell.min_received,
                cell.note,
                listener_out
            );
            assert_heap_verdicts(&cell, heap);
        }
        Workload::Service => {
            let client_out =
                second.wait_for_pattern(nros_tests::output::SERVICE_RESULT_PREFIX, window);
            let heap = heap_verdicts([(first_role, &mut first), (second_role, &mut second)]);
            let server_out = first
                .wait_for_output(Duration::from_secs(3))
                .unwrap_or_default();
            second.kill();
            first.kill();
            eprintln!("[{}] service client output:\n{client_out}", cell.id());
            eprintln!("[{}] service server output:\n{server_out}", cell.id());
            assert!(
                client_out.contains(nros_tests::output::SERVICE_RESULT_PREFIX),
                "[{}] service client got no reply — {}.\nClient:\n{}\nServer:\n{}",
                cell.id(),
                cell.note,
                client_out,
                server_out
            );
            assert_heap_verdicts(&cell, heap);
        }
        Workload::Action => {
            let client_out =
                second.wait_for_pattern(nros_tests::output::ACTION_RESULT_PREFIX, window);
            let heap = heap_verdicts([(first_role, &mut first), (second_role, &mut second)]);
            let server_out = first
                .wait_for_output(Duration::from_secs(5))
                .unwrap_or_default();
            second.kill();
            first.kill();
            eprintln!("[{}] action client output:\n{client_out}", cell.id());
            eprintln!("[{}] action server output:\n{server_out}", cell.id());

            assert!(
                client_out.contains(nros_tests::output::ACTION_RESULT_PREFIX),
                "[{}] action client never received the result — {}.\nClient:\n{}\nServer:\n{}",
                cell.id(),
                cell.note,
                client_out,
                server_out
            );
            if cell.require_feedback {
                let feedback =
                    count_pattern(&client_out, nros_tests::output::ACTION_FEEDBACK_PREFIX);
                assert!(
                    feedback > 0,
                    "[{}] action client completed but streamed no feedback — {}.\nClient:\n{}",
                    cell.id(),
                    cell.note,
                    client_out
                );
            }
            match cell.server_check {
                Some(ServerCheck::GoalReceived) => {
                    assert!(
                        server_out.contains(nros_tests::output::ACTION_GOAL_REQUEST_PREFIX)
                            || server_out.contains(nros_tests::output::ACTION_EXECUTING_MARKER),
                        "[{}] action server never logged the goal — {}.\nServer:\n{}",
                        cell.id(),
                        cell.note,
                        server_out
                    );
                }
                Some(ServerCheck::GoalSucceeded) => {
                    assert!(
                        server_out.contains(nros_tests::output::ACTION_GOAL_SUCCEEDED_MARKER),
                        "[{}] action server never completed the goal — {}.\nServer:\n{}",
                        cell.id(),
                        cell.note,
                        server_out
                    );
                }
                None => {}
            }
            assert_heap_verdicts(&cell, heap);
        }
        other => unreachable!("no zephyr example cell for {other:?}"),
    }
}

/// Tripwire: the case list above must track the matrix (RFC-0051 W1 SSoT).
/// A new `(ZephyrNativeSim, Example, Runtime)` cell that `consumer_of` gives
/// this file means a new `#[case]` in [`example_e2e`]; a retired one means
/// removing one. Update BOTH. It counts the cells ASSIGNED here, not every
/// native_sim Example cell: the Logging example is `logging_smoke`'s
/// (phase-511 A5), and a platform-wide count read that as a missing case.
#[test]
fn example_e2e_case_count_tracks_matrix() {
    use nros_tests::matrix::{Consumer, Kind, PlatformId, consumer_of, runtime_cells};
    let n = runtime_cells()
        .filter(|c| {
            matches!(c.platform, PlatformId::ZephyrNativeSim)
                && matches!(c.kind, Kind::Example)
                && consumer_of(c) == Some(Consumer::Zephyr)
        })
        .count();
    assert_eq!(
        n, 27,
        "the matrix declares {n} (ZephyrNativeSim, Example, Runtime) cells but example_e2e \
         carries 27 #[case]s — add/remove the matching case AND update this tripwire"
    );
}

// =============================================================================
// Boot smokes — image boots + initializes on native_sim, no peer/no router
// =============================================================================

/// What the smoke proves, preserved from the pre-consolidation tests.
#[derive(Copy, Clone, Debug)]
enum SmokeProof {
    /// The image boots and prints the Zephyr banner / nros init output.
    /// Connection failures are EXPECTED (no router/agent is started).
    Banner,
    /// The image boots AND its talker publishes (cyclone participant init —
    /// Phase 11W.10 asserts a real publish line, not just the banner).
    TalkerPublishes,
    /// The image boots AND its subscription reaches the wait state.
    ListenerReady,
}

struct Smoke {
    rmw: Rmw,
    lang: Lang,
    case: &'static str,
    proof: SmokeProof,
}

/// One boot-smoke cell: start the image with NO isolation resource and
/// assert it initializes per the cell's [`SmokeProof`]. Case names end in
/// `_boots` so the nextest e2e filters never capture them.
#[rstest]
// zenoh rust (the historical `test_zephyr_*_smoke` six-pack).
#[case::zenoh_rust_talker_boots(Smoke { rmw: Rmw::Zenoh, lang: Lang::Rust, case: "talker", proof: SmokeProof::Banner })]
#[case::zenoh_rust_listener_boots(Smoke { rmw: Rmw::Zenoh, lang: Lang::Rust, case: "listener", proof: SmokeProof::Banner })]
#[case::zenoh_rust_service_server_boots(Smoke { rmw: Rmw::Zenoh, lang: Lang::Rust, case: "service-server", proof: SmokeProof::Banner })]
#[case::zenoh_rust_service_client_boots(Smoke { rmw: Rmw::Zenoh, lang: Lang::Rust, case: "service-client", proof: SmokeProof::Banner })]
#[case::zenoh_rust_action_server_boots(Smoke { rmw: Rmw::Zenoh, lang: Lang::Rust, case: "action-server", proof: SmokeProof::Banner })]
#[case::zenoh_rust_action_client_boots(Smoke { rmw: Rmw::Zenoh, lang: Lang::Rust, case: "action-client", proof: SmokeProof::Banner })]
// xrce cpp (Phase 95.C — the examples block in nros::init without an agent,
// so the banner proves the binary linked + booted clean).
#[case::xrce_cpp_talker_boots(Smoke { rmw: Rmw::Xrce, lang: Lang::Cpp, case: "talker", proof: SmokeProof::Banner })]
#[case::xrce_cpp_listener_boots(Smoke { rmw: Rmw::Xrce, lang: Lang::Cpp, case: "listener", proof: SmokeProof::Banner })]
// cyclonedds cpp + c (Phase 95.D/95.E).
#[case::cyclonedds_cpp_talker_boots(Smoke { rmw: Rmw::Cyclonedds, lang: Lang::Cpp, case: "talker", proof: SmokeProof::Banner })]
#[case::cyclonedds_cpp_listener_boots(Smoke { rmw: Rmw::Cyclonedds, lang: Lang::Cpp, case: "listener", proof: SmokeProof::Banner })]
#[case::cyclonedds_cpp_service_server_boots(Smoke { rmw: Rmw::Cyclonedds, lang: Lang::Cpp, case: "service-server", proof: SmokeProof::Banner })]
#[case::cyclonedds_cpp_service_client_boots(Smoke { rmw: Rmw::Cyclonedds, lang: Lang::Cpp, case: "service-client", proof: SmokeProof::Banner })]
#[case::cyclonedds_c_talker_boots(Smoke { rmw: Rmw::Cyclonedds, lang: Lang::C, case: "talker", proof: SmokeProof::Banner })]
#[case::cyclonedds_c_listener_boots(Smoke { rmw: Rmw::Cyclonedds, lang: Lang::C, case: "listener", proof: SmokeProof::Banner })]
#[case::cyclonedds_c_service_server_boots(Smoke { rmw: Rmw::Cyclonedds, lang: Lang::C, case: "service-server", proof: SmokeProof::Banner })]
#[case::cyclonedds_c_service_client_boots(Smoke { rmw: Rmw::Cyclonedds, lang: Lang::C, case: "service-client", proof: SmokeProof::Banner })]
// cyclonedds rust (ex zephyr_cyclonedds_native_sim_e2e boot smokes —
// Phase 11W.9/.10: participant init proven by a real publish / wait state).
#[case::cyclonedds_rust_talker_boots(Smoke { rmw: Rmw::Cyclonedds, lang: Lang::Rust, case: "talker", proof: SmokeProof::TalkerPublishes })]
#[case::cyclonedds_rust_listener_boots(Smoke { rmw: Rmw::Cyclonedds, lang: Lang::Rust, case: "listener", proof: SmokeProof::ListenerReady })]
fn boot_smoke(#[case] smoke: Smoke) {
    require_zephyr();
    let bin = resolve_example(smoke.lang, smoke.case, smoke.rmw);
    let id = format!(
        "{}/{}/{}",
        rmw_str(smoke.rmw),
        smoke.lang.as_str(),
        smoke.case
    );
    // Issue 2228 — a smoke boots the same image on the same baked identity as
    // the e2e cell of its variant; hold it so the two never share a bus.
    let _identity = hold_baked_identity(&baked_identity_key(smoke.rmw, smoke.lang, smoke.case));
    let _domain = hold_baked_dds_domain(smoke.rmw, smoke.lang, smoke.case);
    if smoke.rmw == Rmw::Cyclonedds {
        assert_registers_cyclonedds(&bin, &id);
    }
    let mut p = ZephyrProcess::start(&bin, ZephyrPlatform::NativeSim)
        .unwrap_or_else(|e| panic!("Failed to start {id}: {e:?}"));

    match smoke.proof {
        SmokeProof::Banner => {
            let out = p.wait_for_pattern(ZEPHYR_BOOT_BANNER, Duration::from_secs(10));
            p.kill();
            eprintln!("[{id}] output:\n{out}");
            assert!(
                out.contains(ZEPHYR_BOOT_BANNER) || out.contains("nros"),
                "[{id}] failed to boot — no initialization output:\n{out}"
            );
        }
        SmokeProof::TalkerPublishes => {
            // 1 Hz timer — first publish lands ~1.1 s in; allow margin.
            let out = p.wait_for_pattern(output::TALKER_LOG_PREFIX, Duration::from_secs(10));
            p.kill();
            eprintln!("[{id}] output:\n{out}");
            assert!(
                out.contains(ZEPHYR_BOOT_BANNER) || out.contains("nros"),
                "[{id}] failed to print init banner:\n{out}"
            );
            output::assert_talker(&out, 1);
        }
        SmokeProof::ListenerReady => {
            let out = p.wait_for_pattern(NODE_READY_MARKER, Duration::from_secs(10));
            p.kill();
            eprintln!("[{id}] output:\n{out}");
            assert!(
                out.contains(NODE_READY_MARKER),
                "[{id}] did not reach the subscription wait state:\n{out}"
            );
        }
    }
}

/// phase-531 W6 — a Zephyr Cyclone image registers its backend through the
/// nano-ros module's C hook, and `--gc-sections` drops both the hook and
/// `nros_rmw_cyclonedds_register` from an image whose Rust entry never calls
/// it. That image links and boots, then fails at `Executor::open` with "no RMW
/// backend is registered"; reading the symbol table names the cause before the
/// run does. (`nm` reads the prebuilt artifact; nothing is compiled here.)
///
/// Issue 2664 — on native_sim this now covers ONE half of that family: rustc's
/// staticlib dead-code elimination, which leaves the export out of the archive
/// itself. native_sim's relocatable pre-link no longer garbage-collects (its
/// `.eh_frame` came out unindexable), so the image holds whatever the archives
/// hold, and a register entry only the LINK would drop stays. That half, an
/// unreferenced entry dropped by `--gc-sections`, is asserted on the mps2
/// image instead (`zephyr_cortex_m_qemu.rs`, `assert_registers_zenoh`), one
/// garbage-collected link like a real board's.
fn assert_registers_cyclonedds(bin: &std::path::Path, id: &str) {
    let out = std::process::Command::new("nm")
        .arg("--defined-only")
        .arg(bin)
        .output()
        .unwrap_or_else(|e| panic!("[{id}] cannot run `nm` on {}: {e}", bin.display()));
    assert!(
        out.status.success(),
        "[{id}] `nm {}` failed: {}",
        bin.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    let table = String::from_utf8_lossy(&out.stdout);
    for sym in ["nros_app_register_backends", "nros_rmw_cyclonedds_register"] {
        assert!(
            table
                .lines()
                .any(|l| l.split_whitespace().last() == Some(sym)),
            "[{id}] {} defines no `{sym}`: the image cannot register its Cyclone \
             backend, so it will boot with an empty RMW registry",
            bin.display()
        );
    }
}

// =============================================================================
// Availability probe (bespoke — informational)
// =============================================================================

// ~~`test_zephyr_availability_checks`~~ removed. Its own last line said what was
// wrong with it — "These are informational - don't fail if Zephyr isn't set
// up" — which is a description of something that is not a test: it printed the
// workspace path and one boolean and asserted nothing, so it reported PASS with
// Zephyr entirely absent. `zephyr_workspace_path()` / `is_zephyr_available()`
// stay load-bearing as the `unmet!` guards on the real Zephyr tests, where a
// `false` stops the run. Forbidden repo-wide by `check-no-vacuous-tests`.

// =============================================================================
// Bespoke: Zephyr ↔ native cross-platform pubsub (rust) — NOT
// (rmw × lang × workload) cells: each pairs a Zephyr image with a NATIVE
// process (Interop-shaped, single-platform matrix cells can't express it).
// =============================================================================

/// Test: Zephyr talker → Native listener communication
///
/// Tests that a Zephyr talker can send messages to a native Rust listener.
#[test]
fn test_zephyr_to_native_e2e() {
    require_zephyr();

    // #166 / phase-286 W1 — per-test ephemeral zenohd + locator override (both
    // the native listener via NROS_LOCATOR and the Zephyr talker via
    // `-testargs --nros-locator` dial THIS router), so this test no longer needs
    // the fixed per-(variant,lang) port and can run parallel with its siblings.
    eprintln!("Starting per-test zenohd router (ephemeral, #166)...");
    let router = nros_tests::fixtures::or_unmet(ZenohRouter::start_unique());
    let locator = router.locator();
    eprintln!("zenohd locator: {locator}");

    // Build native listener
    let listener_path = build_native_listener().require("native-rs-listener");

    // Get Zephyr talker
    let zephyr_binary = resolve_example(Lang::Rust, "talker", Rmw::Zenoh);
    eprintln!("Zephyr talker binary: {}", zephyr_binary.display());

    // Start native listener connecting to zenohd
    use nros_tests::process::ManagedProcess;
    use std::process::Command;

    let mut listener_cmd = Command::new(listener_path);
    // Both native and Zephyr NSOS processes connect to zenohd on localhost
    listener_cmd
        .env("NROS_LOCATOR", &locator)
        .env("RUST_LOG", "info");
    let mut listener = ManagedProcess::spawn_image(listener_cmd, "native-rs-listener")
        .expect("Failed to start listener");

    listener
        .wait_for_output_pattern(
            nros_tests::output::LISTENER_READY_MARKER,
            Duration::from_secs(5),
        )
        .expect("native listener did not become ready");

    // Start Zephyr talker
    eprintln!("Starting Zephyr talker...");
    let mut zephyr =
        ZephyrProcess::start_with_locator(&zephyr_binary, ZephyrPlatform::NativeSim, &locator)
            .expect("Failed to start Zephyr talker");

    // Wait for communication
    eprintln!("Waiting for Zephyr → Native communication...");

    // Wait for the listener's first SAMPLE line — `collect_until` reads stderr
    // too (where env_logger writes), returns as soon as the marker lands, and
    // kills nothing.
    //
    // issue 1026 — this was `wait_for_all_output(40s)`, which has no stop
    // condition and KILLS at the deadline, so it always ran the full 40 s and
    // the window was the listener's lifetime rather than a bound on the wait.
    // 40 s is still the right cap: on a slow native_sim host the Zephyr
    // talker's zenoh-pico session setup + first publish lands ~20 s after boot
    // (issue 0017).
    //
    // Bound stated: FIRST delivery only. This cell cannot see a session that
    // lapses after the first sample — for that, count samples across a lease
    // interval, which is what issue 1013 put on the RTOS pubsub cell.
    let listener_output = listener.collect_until(
        nros_tests::output::LISTENER_LOG_PREFIX,
        Duration::from_secs(40),
    );

    // Get Zephyr output for debugging
    let zephyr_output = zephyr
        .wait_for_output(Duration::from_secs(1))
        .unwrap_or_default();

    // Kill processes
    zephyr.kill();
    drop(listener);
    drop(router);

    eprintln!("\n=== Zephyr output ===\n{}", zephyr_output);
    eprintln!("\n=== Native listener output ===\n{}", listener_output);

    // Strict delivery check: the native listener must log at least one
    // real sample line (not setup text like "Waiting for Int32 ...").
    let received_count = count_pattern(&listener_output, nros_tests::output::LISTENER_LOG_PREFIX);
    let zephyr_transport_err = zephyr_output.contains("Transport(ConnectionFailed)")
        || zephyr_output.contains("z_publisher_put failed")
        || zephyr_output.contains("Failed to publish");

    if received_count >= 1 {
        eprintln!(
            "\nSUCCESS: Native listener received {} messages from Zephyr talker",
            received_count
        );
    } else if zephyr_transport_err {
        panic!(
            "Zephyr talker transport failed — check zenoh-pico session setup. \
             Listener received 0 messages."
        );
    } else {
        panic!(
            "No messages delivered from Zephyr talker to native listener. \
             Listener received 0 sample lines."
        );
    }
}

/// Test: Native talker → Zephyr listener communication
///
/// Tests that a native Rust talker can send messages to a Zephyr listener.
/// This is the reverse direction of `test_zephyr_to_native_e2e`.
#[test]
fn test_native_to_zephyr_e2e() {
    require_zephyr();

    // #166 / phase-286 W1 — per-test ephemeral zenohd + locator override.
    eprintln!("Starting per-test zenohd router (ephemeral, #166)...");
    let router = nros_tests::fixtures::or_unmet(ZenohRouter::start_unique());
    let locator = router.locator();
    eprintln!("zenohd locator: {locator}");

    // Build native talker
    let talker_path = build_native_talker().require("native-rs-talker");

    // Get Zephyr listener
    let zephyr_binary = resolve_example(Lang::Rust, "listener", Rmw::Zenoh);
    eprintln!("Zephyr listener binary: {}", zephyr_binary.display());

    // Start Zephyr listener first (so it subscribes before talker publishes)
    eprintln!("Starting Zephyr listener...");
    let mut zephyr =
        ZephyrProcess::start_with_locator(&zephyr_binary, ZephyrPlatform::NativeSim, &locator)
            .expect("Failed to start Zephyr listener");

    let _ = zephyr.wait_for_pattern(NODE_READY_MARKER, Duration::from_secs(30));

    // Start native talker connecting to zenohd
    use nros_tests::process::ManagedProcess;
    use std::process::Command;

    let mut talker_cmd = Command::new(talker_path);
    // Both connect to zenohd on localhost
    talker_cmd
        .env("NROS_LOCATOR", &locator)
        .env("RUST_LOG", "info");
    let mut talker = ManagedProcess::spawn_image(talker_cmd, "native-rs-talker")
        .expect("Failed to start talker");

    // Wait for communication
    eprintln!("Waiting for Native → Zephyr communication...");

    // Wait for the Zephyr listener's first SAMPLE line. 40 s: its zenoh-pico
    // subscription setup is slow on a slow native_sim host (issue 0017); the
    // fast native talker only delivers once the subscriber is declared.
    //
    // issue 1026 — `wait_for_output` here was a terminal drain that killed the
    // image at the deadline, so the timeout was the guest's lifetime; on the
    // failure path it also short-circuited on markers this cell never asserts.
    // `wait_for_pattern` waits on the CONDITION, returns the accumulated
    // output either way, and leaves the image running for the `zephyr.kill()`
    // below.
    //
    // Bound stated: FIRST delivery only — nothing after the first received
    // sample is observed (issue 1013 is the counting shape).
    let zephyr_output = zephyr.wait_for_pattern(
        nros_tests::output::LISTENER_LOG_PREFIX,
        Duration::from_secs(40),
    );

    // Get native talker output for debugging
    let talker_output = talker
        .wait_for_all_output(Duration::from_secs(1))
        .unwrap_or_default();

    // Kill processes
    zephyr.kill();
    drop(talker);
    drop(router);

    eprintln!("\n=== Native talker output ===\n{}", talker_output);
    eprintln!("\n=== Zephyr listener output ===\n{}", zephyr_output);

    // Strict delivery check: the Zephyr listener must log at least one
    // canonical sample line (all c/cpp/rust fixtures, 198.2).
    let received_count = count_zephyr_received(&zephyr_output);
    let zephyr_transport_err = zephyr_output.contains("Transport(ConnectionFailed)")
        || zephyr_output.contains("z_declare_subscriber failed")
        || zephyr_output.contains("Failed to create subscriber");
    let talker_published = talker_output.contains(nros_tests::output::TALKER_LOG_PREFIX);

    if received_count >= 1 {
        eprintln!(
            "\nSUCCESS: Zephyr listener received {} messages from native talker",
            received_count
        );
    } else if zephyr_transport_err {
        panic!(
            "Zephyr listener transport failed — check zenoh-pico session setup. \
             Listener received 0 messages."
        );
    } else if !talker_published {
        panic!("Native talker did not publish — check talker output for errors");
    } else {
        panic!(
            "Native talker published but Zephyr listener received 0 messages. \
             Check Zephyr output for subscription/session errors."
        );
    }
}

// Issue 2779 -- the Zephyr twin of `interop_e2e`'s reopen phase (issue 2774).
/// A Zephyr listener whose router dies and comes back on the same port reopens
/// its session and receives again, without being restarted.
///
/// Zephyr reads TCP through zenoh-pico's `tcp_zephyr.c`. Before the fix a
/// router that went away without zenoh's CLOSE left that read returning 0
/// ("nothing yet") forever, so the session never closed and never reopened:
/// samples stopped at the outage and did not resume. The native talker on the
/// same router reopens through `tcp_posix.c`, so a sample after the restart can
/// only reach the listener over a session it reopened.
#[test]
fn test_zephyr_listener_reopens_after_its_router_restarts() {
    require_zephyr();

    let mut router = nros_tests::fixtures::or_unmet(ZenohRouter::start_unique());
    let locator = router.locator();

    let talker_path = build_native_talker().require("native-rs-talker");
    let zephyr_binary = resolve_example(Lang::Rust, "listener", Rmw::Zenoh);

    let mut zephyr =
        ZephyrProcess::start_with_locator(&zephyr_binary, ZephyrPlatform::NativeSim, &locator)
            .expect("Failed to start Zephyr listener");
    let _ = zephyr.wait_for_pattern(NODE_READY_MARKER, Duration::from_secs(30));

    use nros_tests::process::ManagedProcess;
    use std::process::Command;
    let mut talker_cmd = Command::new(talker_path);
    talker_cmd
        .env("NROS_LOCATOR", &locator)
        .env("NROS_SESSION_MODE", "client")
        .env("RUST_LOG", "info");
    let mut talker = ManagedProcess::spawn_image(talker_cmd, "native-rs-talker")
        .expect("Failed to start talker");

    let before = zephyr.wait_for_pattern(output::LISTENER_LOG_PREFIX, Duration::from_secs(40));
    assert!(
        count_zephyr_received(&before) >= 1,
        "the Zephyr listener received nothing before the outage, so the reopen \
         cannot be judged.\nZephyr output:\n{before}"
    );

    // The outage: the router is KILLED (SIGKILL, no grace), so no zenoh CLOSE
    // reaches the listener's session and only its TCP connection ending says
    // the router is gone. A graceful stop let the router CLOSE the session,
    // and the cell then passed on the unfixed tcp_zephyr.c too (the negative
    // control on newslab-241). It stays down past a few talker periods and
    // comes back on the same port.
    router.kill_hard();
    std::thread::sleep(Duration::from_secs(3));
    let at_outage = count_zephyr_received(
        &zephyr.wait_for_pattern("\u{0}never printed\u{0}", Duration::from_millis(100)),
    );
    std::thread::sleep(Duration::from_secs(2));
    router.restart().expect("restart the router on its port");

    // Reopen: zenoh-pico retries the session about once a second; the talker
    // publishes once a second. 60 s covers both on a loaded native_sim host.
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut after = String::new();
    while Instant::now() < deadline {
        after = zephyr.wait_for_pattern("\u{0}never printed\u{0}", Duration::from_millis(500));
        if count_zephyr_received(&after) > at_outage {
            break;
        }
    }
    let talker_output = talker.collect_until("\u{0}never printed\u{0}", Duration::from_secs(1));
    zephyr.kill();
    drop(talker);
    drop(router);

    let resumed = count_zephyr_received(&after);
    assert!(
        resumed > at_outage,
        "the Zephyr listener received {at_outage} sample(s) up to the outage and none \
         in the 60 s after its router came back: its session did not reopen. A read \
         that hands the router's close up as 0 polls the dead socket forever \
         (issue 2779).\nZephyr output:\n{after}\nNative talker output:\n{talker_output}"
    );
}

/// Test: Bidirectional Native ↔ Zephyr communication
///
/// Tests that communication works in both directions simultaneously:
/// - Native talker → Zephyr listener
/// - Zephyr talker → Native listener
///
/// This test verifies that the bridge network and zenohd can handle
/// multiple clients and bidirectional traffic.
#[test]
fn test_bidirectional_native_zephyr_e2e() {
    require_zephyr();

    // #166 / phase-286 W1 — per-test ephemeral zenohd + locator override (all
    // four peers dial THIS router: natives via NROS_LOCATOR, Zephyr images via
    // `-testargs --nros-locator`).
    eprintln!("Starting per-test zenohd router (ephemeral, #166)...");
    let router = nros_tests::fixtures::or_unmet(ZenohRouter::start_unique());
    let locator = router.locator();
    eprintln!("zenohd locator: {locator}");

    // Build all binaries
    let native_talker_path = build_native_talker().require("native-rs-talker");
    let native_listener_path = build_native_listener().require("native-rs-listener");
    let zephyr_talker_binary = resolve_example(Lang::Rust, "talker", Rmw::Zenoh);
    let zephyr_listener_binary = resolve_example(Lang::Rust, "listener", Rmw::Zenoh);

    eprintln!("Native talker: {}", native_talker_path.display());
    eprintln!("Native listener: {}", native_listener_path.display());
    eprintln!("Zephyr talker: {}", zephyr_talker_binary.display());
    eprintln!("Zephyr listener: {}", zephyr_listener_binary.display());

    use nros_tests::process::ManagedProcess;
    use std::process::Command;

    // Start listeners first (both native and Zephyr)
    eprintln!("Starting listeners...");

    let mut native_listener_cmd = Command::new(native_listener_path);
    native_listener_cmd
        .env("NROS_LOCATOR", &locator)
        .env("RUST_LOG", "info");
    let mut native_listener =
        ManagedProcess::spawn_image(native_listener_cmd, "native-rs-listener")
            .expect("Failed to start native listener");

    // Note: Running multiple Zephyr processes simultaneously can cause issues
    // due to TAP interface conflicts. For this test, we use a staggered approach.
    let mut zephyr_listener = ZephyrProcess::start_with_locator(
        &zephyr_listener_binary,
        ZephyrPlatform::NativeSim,
        &locator,
    )
    .expect("Failed to start Zephyr listener");

    native_listener
        .wait_for_output_pattern(
            nros_tests::output::LISTENER_READY_MARKER,
            Duration::from_secs(5),
        )
        .expect("native listener did not become ready");
    let _ = zephyr_listener.wait_for_pattern(NODE_READY_MARKER, Duration::from_secs(30));

    // Start talkers
    eprintln!("Starting talkers...");

    let mut native_talker_cmd = Command::new(native_talker_path);
    native_talker_cmd
        .env("NROS_LOCATOR", &locator)
        .env("RUST_LOG", "info");
    let mut native_talker = ManagedProcess::spawn_image(native_talker_cmd, "native-rs-talker")
        .expect("Failed to start native talker");

    let mut zephyr_talker = ZephyrProcess::start_with_locator(
        &zephyr_talker_binary,
        ZephyrPlatform::NativeSim,
        &locator,
    )
    .expect("Failed to start Zephyr talker");

    eprintln!("Waiting for bidirectional communication...");
    // 45 s: both directions gate on a slow native_sim Zephyr endpoint (issue
    // #17) — the native listener waits on the slow Zephyr talker's first
    // publish (~20 s after boot), and the Zephyr listener's own subscription
    // setup is slow before the fast native talker's samples land.
    let native_ready_output = native_listener
        .wait_for_output_count(
            nros_tests::output::LISTENER_LOG_PREFIX,
            1,
            Duration::from_secs(45),
        )
        .unwrap_or_default();
    let _ = zephyr_listener.wait_for_pattern(
        nros_tests::output::LISTENER_LOG_PREFIX,
        Duration::from_secs(45),
    );

    // Collect outputs
    let native_remaining = native_listener
        .wait_for_all_output(Duration::from_secs(2))
        .unwrap_or_default();
    let native_listener_output = format!("{native_ready_output}{native_remaining}");
    let zephyr_listener_output = zephyr_listener
        .wait_for_output(Duration::from_secs(2))
        .unwrap_or_default();
    let native_talker_output = native_talker
        .wait_for_all_output(Duration::from_secs(1))
        .unwrap_or_default();
    let zephyr_talker_output = zephyr_talker
        .wait_for_output(Duration::from_secs(1))
        .unwrap_or_default();

    // Kill all processes
    zephyr_talker.kill();
    zephyr_listener.kill();
    drop(native_talker);
    drop(native_listener);
    drop(router);

    eprintln!("\n=== Native talker output ===\n{}", native_talker_output);
    eprintln!("\n=== Zephyr talker output ===\n{}", zephyr_talker_output);
    eprintln!(
        "\n=== Native listener output ===\n{}",
        native_listener_output
    );
    eprintln!(
        "\n=== Zephyr listener output ===\n{}",
        zephyr_listener_output
    );

    // Strict delivery counts: match only real sample lines, not setup
    // text like "Waiting for Int32 messages ...". All fixtures log the
    // canonical sample line (198.2).
    let native_received_count = count_pattern(
        &native_listener_output,
        nros_tests::output::LISTENER_LOG_PREFIX,
    );
    let zephyr_received_count = count_zephyr_received(&zephyr_listener_output);

    eprintln!("\n=== Results ===");
    eprintln!(
        "Direction 1 (Zephyr → Native): {} messages received",
        native_received_count
    );
    eprintln!(
        "Direction 2 (Native → Zephyr): {} messages received",
        zephyr_received_count
    );

    match (native_received_count >= 1, zephyr_received_count >= 1) {
        (true, true) => {
            eprintln!("\nSUCCESS: Bidirectional communication works!");
        }
        (true, false) => panic!(
            "Zephyr → Native works ({} msgs), Native → Zephyr failed (0 msgs)",
            native_received_count
        ),
        (false, true) => panic!(
            "Native → Zephyr works ({} msgs), Zephyr → Native failed (0 msgs)",
            zephyr_received_count
        ),
        (false, false) => {
            panic!("Bidirectional communication failed — 0 messages in both directions")
        }
    }
}

// =============================================================================
// Bespoke: Zephyr ↔ native cross-platform service (rust)
// =============================================================================

/// Test: Native service server + Zephyr service client
///
/// Tests cross-platform service communication with native server and Zephyr client.
#[test]
fn test_native_server_zephyr_client() {
    require_zephyr();

    // Start zenohd router
    // #166 / phase-286 W1 slice 4 — per-test ephemeral zenohd + locator override.
    eprintln!("Starting per-test zenohd router (ephemeral, #166)...");
    let router = nros_tests::fixtures::or_unmet(ZenohRouter::start_unique());
    let locator = router.locator();
    eprintln!("zenohd locator: {locator}");

    // Build native service server
    let server_path = build_native_service_server().require("native-rs-service-server");

    // Get Zephyr service client
    let zephyr_binary = resolve_example(Lang::Rust, "service-client", Rmw::Zenoh);
    eprintln!("Zephyr client binary: {}", zephyr_binary.display());

    // Start native service server first
    use nros_tests::process::ManagedProcess;
    use std::process::Command;

    let mut server_cmd = Command::new(server_path);
    server_cmd
        .env("NROS_LOCATOR", &locator)
        .env("RUST_LOG", "info");
    let mut server = ManagedProcess::spawn_image(server_cmd, "native-rs-service-server")
        .expect("Failed to start native service server");

    server
        .wait_for_output_pattern(
            nros_tests::output::SERVICE_SERVER_READY_MARKER,
            Duration::from_secs(5),
        )
        .expect("native service server did not become ready");

    if !server.is_running() {
        let output = server
            .wait_for_all_output(Duration::from_secs(1))
            .unwrap_or_default();
        eprintln!("[FAIL] Native service server exited early");
        eprintln!("Output: {}", output);
        panic!("Native service server failed to start");
    }

    // Start Zephyr service client
    eprintln!("Starting Zephyr service client...");
    let mut zephyr =
        ZephyrProcess::start_with_locator(&zephyr_binary, ZephyrPlatform::NativeSim, &locator)
            .expect("Failed to start Zephyr service client");

    // Wait for service communication
    eprintln!("Waiting for Native server ↔ Zephyr client communication...");

    // Wait for Zephyr output
    let zephyr_output = zephyr
        .wait_for_output(Duration::from_secs(10))
        .unwrap_or_default();

    // Get native server output
    let server_output = server
        .wait_for_all_output(Duration::from_secs(2))
        .unwrap_or_default();

    // Kill processes
    zephyr.kill();
    drop(server);
    drop(router);

    eprintln!("\n=== Native server output ===\n{}", server_output);
    eprintln!("\n=== Zephyr client output ===\n{}", zephyr_output);

    // Check Zephyr client status
    // "Session opened" or "Service client ready" or "Sending:" all indicate connection
    let zephyr_connected = zephyr_output.contains("Session opened")
        || zephyr_output.contains("Service client ready")
        || zephyr_output.contains("Sending:");
    let zephyr_sent_request = zephyr_output.contains("Sending request")
        || zephyr_output.contains("Request:")
        || zephyr_output.contains("Sending:");
    let zephyr_got_response = zephyr_output.contains(nros_tests::output::SERVICE_RESULT_PREFIX);

    // Check native server status
    let server_received = server_output
        .contains(nros_tests::output::SERVICE_INCOMING_REQUEST_MARKER)
        || server_output.contains("Received request")
        || server_output.contains("Request:");

    if zephyr_got_response {
        let response_count =
            count_pattern(&zephyr_output, nros_tests::output::SERVICE_RESULT_PREFIX);
        eprintln!(
            "\nSUCCESS: Zephyr client received {} responses from native server",
            response_count
        );
    } else if zephyr_connected && zephyr_sent_request {
        panic!(
            "Zephyr service E2E failed — client sent requests but all timed out.\n\
             Server received request: {}\n\
             This indicates a zenoh queryable discovery issue. Verify:\n\
             - Zephyr binary rebuilt after CMakeLists.txt changes: `just zephyr build-fixtures`\n\
             - zenohd running on bridge IP and reachable from both native and Zephyr processes",
            server_received
        );
    } else if !zephyr_connected {
        panic!(
            "Zephyr service E2E failed — client did not connect to zenohd.\n\
             Verify:\n\
             - Zephyr binary up to date: run `just zephyr build-fixtures`\n\
             - zenohd reachable on the baked allocator port (NSOS forwards sockets to host loopback)"
        );
    } else {
        panic!(
            "Zephyr service E2E failed — incomplete communication.\n\
             Zephyr connected: {}, sent request: {}, got response: {}, server received: {}",
            zephyr_connected, zephyr_sent_request, zephyr_got_response, server_received
        );
    }
}

/// Test: Zephyr service server + Native service client
///
/// Tests cross-platform service communication with Zephyr server and native client.
#[test]
fn test_zephyr_server_native_client() {
    require_zephyr();

    // Start zenohd router
    eprintln!("Starting zenohd router...");
    // #166 / phase-286 W1 slice 4 — per-test ephemeral zenohd + locator override.
    let router = nros_tests::fixtures::or_unmet(ZenohRouter::start_unique());
    let locator = router.locator();
    eprintln!("zenohd locator: {locator}");

    // Build native service client
    let client_path = build_native_service_client().require("native-rs-service-client");

    // Get Zephyr service server
    let zephyr_binary = resolve_example(Lang::Rust, "service-server", Rmw::Zenoh);
    eprintln!("Zephyr server binary: {}", zephyr_binary.display());

    // Start Zephyr service server first
    eprintln!("Starting Zephyr service server...");
    let mut zephyr =
        ZephyrProcess::start_with_locator(&zephyr_binary, ZephyrPlatform::NativeSim, &locator)
            .expect("Failed to start Zephyr service server");

    let _ = zephyr.wait_for_pattern(
        nros_tests::output::SERVICE_SERVER_READY_MARKER,
        Duration::from_secs(30),
    );

    // Start native service client
    use nros_tests::process::ManagedProcess;
    use std::process::Command;

    let mut client_cmd = Command::new(client_path);
    client_cmd
        .env("NROS_LOCATOR", &locator)
        .env("RUST_LOG", "info");
    let mut client = ManagedProcess::spawn_image(client_cmd, "native-rs-service-client")
        .expect("Failed to start native service client");

    // Get outputs
    let client_output = client
        .wait_for_output_count(
            nros_tests::output::SERVICE_RESULT_PREFIX,
            1,
            Duration::from_secs(30),
        )
        .unwrap_or_default();
    let zephyr_output = zephyr
        .wait_for_output(Duration::from_secs(2))
        .unwrap_or_default();

    // Kill processes
    zephyr.kill();
    drop(client);
    drop(router);

    eprintln!("\n=== Zephyr server output ===\n{}", zephyr_output);
    eprintln!("\n=== Native client output ===\n{}", client_output);

    // Check Zephyr server status. Reaching the readiness marker implies the
    // session opened + the service was declared (you cannot wait for service
    // requests without a session), so readiness IS the connection signal — the
    // old literal `"Session opened"` grep is stale (the example never prints it).
    let zephyr_ready = zephyr_output.contains(nros_tests::output::SERVICE_SERVER_READY_MARKER);
    let zephyr_connected = zephyr_ready;
    let zephyr_received =
        zephyr_output.contains(nros_tests::output::SERVICE_INCOMING_REQUEST_MARKER);
    let zephyr_replied = zephyr_output.contains("a: ");

    // Check native client status
    let client_got_response = client_output.contains(nros_tests::output::SERVICE_RESULT_PREFIX);

    if client_got_response {
        let response_count =
            count_pattern(&client_output, nros_tests::output::SERVICE_RESULT_PREFIX);
        eprintln!(
            "\nSUCCESS: Native client received {} responses from Zephyr server",
            response_count
        );
        if zephyr_replied {
            eprintln!("  - Zephyr server processed and replied to requests");
        }
    } else if zephyr_connected && zephyr_ready && !zephyr_received {
        panic!("Zephyr server ready but didn't receive requests");
    } else if !zephyr_connected {
        panic!("Zephyr server failed to connect to zenohd");
    } else {
        panic!(
            "Service communication failed:\n  zephyr_connected={}\n  zephyr_ready={}\n  zephyr_received={}\n  zephyr_replied={}\n  client_response={}",
            zephyr_connected, zephyr_ready, zephyr_received, zephyr_replied, client_got_response
        );
    }
}

// =============================================================================
// Bespoke: Zephyr ↔ native cross-platform pubsub (cpp)
// =============================================================================

/// Test: Zephyr C++ talker → native Rust listener (cross-platform)
#[test]
fn test_zephyr_cpp_talker_to_native_listener() {
    require_zephyr();

    // #166 / phase-286 W1 slice 2 — per-test ephemeral zenohd + locator override.
    let router = nros_tests::fixtures::or_unmet(ZenohRouter::start_unique());
    let locator = router.locator();
    // Build native Rust listener
    let native_listener = build_native_listener()
        .require("native listener")
        .to_path_buf();

    // Build Zephyr C++ talker
    let talker_binary = resolve_example(Lang::Cpp, "talker", Rmw::Zenoh);

    // Start native listener first (connects to zenohd)
    let mut listener_cmd = std::process::Command::new(&native_listener);
    listener_cmd.env("NROS_LOCATOR", &locator);
    listener_cmd.env("RUST_LOG", "info");
    let mut listener =
        nros_tests::fixtures::ManagedProcess::spawn_image(listener_cmd, "native-listener")
            .expect("Failed to start native listener");

    listener
        .wait_for_output_pattern(
            nros_tests::output::LISTENER_READY_MARKER,
            Duration::from_secs(5),
        )
        .expect("native listener did not become ready");

    // Start Zephyr C++ talker
    let mut talker =
        ZephyrProcess::start_with_locator(&talker_binary, ZephyrPlatform::NativeSim, &locator)
            .unwrap();

    // Wait for 2 messages: this test asserts `received_count >= 2` below, so
    // waiting for only 1 returned as soon as the first arrived and captured a
    // single sample line, failing deterministically. The Zephyr C++
    // talker publishes repeatedly (~every 2.5 s after a 5 s warm-up), so 2
    // messages arrive well within the 30 s budget.
    let listener_output = listener
        .wait_for_output_count(
            nros_tests::output::LISTENER_LOG_PREFIX,
            2,
            Duration::from_secs(30),
        )
        .unwrap_or_default();
    let talker_output = talker
        .wait_for_output(Duration::from_secs(2))
        .unwrap_or_default();

    eprintln!("\n=== Native listener output ===\n{}", listener_output);
    eprintln!("\n=== Zephyr C++ talker output ===\n{}", talker_output);

    let received_count = count_pattern(&listener_output, nros_tests::output::LISTENER_LOG_PREFIX);

    if received_count >= 2 {
        eprintln!(
            "\nSUCCESS: Native listener received {} messages from Zephyr C++ talker",
            received_count
        );
    } else if output::parse_talker(&talker_output).published_count > 0 {
        panic!(
            "Talker published but listener got only {} messages (expected >= 2)",
            received_count
        );
    } else {
        panic!(
            "Cross-platform C++ talker→native listener test failed (received {})",
            received_count
        );
    }
}

/// Test: native Rust talker → Zephyr C++ listener (cross-platform)
#[test]
fn test_native_talker_to_zephyr_cpp_listener() {
    require_zephyr();

    // #166 / phase-286 W1 slice 2 — per-test ephemeral zenohd + locator override.
    let router = nros_tests::fixtures::or_unmet(ZenohRouter::start_unique());
    let locator = router.locator();
    // Build native Rust talker
    let native_talker = build_native_talker().require("native talker").to_path_buf();

    // Build Zephyr C++ listener
    let listener_binary = resolve_example(Lang::Cpp, "listener", Rmw::Zenoh);

    // Start Zephyr listener first; wait for its subscription-ready
    // output marker so the native talker doesn't race a still-booting
    // subscriber (Phase 89.12 flake).
    let listener =
        ZephyrProcess::start_with_locator(&listener_binary, ZephyrPlatform::NativeSim, &locator)
            .unwrap();
    let listener_ready = listener.wait_for_pattern(NODE_READY_MARKER, Duration::from_secs(30));
    if !listener_ready.contains(NODE_READY_MARKER) {
        panic!(
            "Zephyr C++ listener didn't reach readiness within 30 s.\nOutput:\n{}",
            listener_ready
        );
    }
    let mut listener = listener;

    // Start native talker (connects to zenohd)
    let mut talker_cmd = std::process::Command::new(&native_talker);
    talker_cmd.env("NROS_LOCATOR", &locator);
    talker_cmd.env("RUST_LOG", "info");
    let mut talker = nros_tests::fixtures::ManagedProcess::spawn_image(talker_cmd, "native-talker")
        .expect("Failed to start native talker");

    // Probe for the 3rd sample line on the Zephyr side (early-exits
    // instead of the old 8 s+3 s blind sleep that couldn't keep
    // up with parallel-load variance).
    let _ = listener.wait_for_pattern(
        nros_tests::output::listener_line(3).as_str(),
        Duration::from_secs(30),
    );

    let talker_output = talker
        .wait_for_all_output(Duration::from_secs(2))
        .unwrap_or_default();
    let listener_output = listener
        .wait_for_output(Duration::from_secs(2))
        .unwrap_or_default();

    eprintln!("\n=== Native talker output ===\n{}", talker_output);
    eprintln!("\n=== Zephyr C++ listener output ===\n{}", listener_output);

    let received_count = count_pattern(&listener_output, nros_tests::output::LISTENER_LOG_PREFIX);

    if received_count >= 2 {
        eprintln!(
            "\nSUCCESS: Zephyr C++ listener received {} messages from native talker",
            received_count
        );
    } else if talker_output.contains(nros_tests::output::TALKER_LOG_PREFIX) {
        panic!(
            "Talker published but Zephyr got only {} messages (expected >= 2)",
            received_count
        );
    } else {
        panic!(
            "Cross-platform native talker→C++ listener test failed (received {})",
            received_count
        );
    }
}

// =============================================================================
// Bespoke: Zephyr workspace Entry E2E (Phase 225.P) — a WORKSPACE-kind cell
// (`(ZephyrNativeSim, Rust, Zenoh, EntryPubsub)` observes via an external
// native listener), not an example cell.
//
// The workspace Entry (`examples/workspaces/rust`'s `[image.zephyr]`, whose
// west application `nros build` GENERATES since phase-470 W5.a) is the
// Zephyr sibling of the native / FreeRTOS / ThreadX workspace Entries: a
// SINGLE Zephyr application that hosts the whole launch-defined node set —
// talker AND listener — in one process via
// `nros::main!(launch = "demo_bringup:system.launch.xml")`. Built by the
// 225.P west lane into `build-ws-rs-entry-zenoh` and resolved here through
// `get_prebuilt_zephyr_workspace_entry()`.
//
// Single-session caveat: zenoh does NOT loop a session's own publications
// back to a subscriber in that same session, so the Entry's in-process
// listener cannot observe the in-process talker. We therefore assert
// delivery to a SECOND, EXTERNAL native listener — the same shape as the
// single-node Zephyr rust pubsub E2E — which is a real cross-process
// pub/sub observation through generated `std_msgs/String` on `/chatter`.
// =============================================================================

/// Zephyr workspace Entry boots on native_sim, brings up its launch node set
/// (talker + listener in one process), and its `/chatter` publications are
/// delivered cross-process to an external native listener.
#[test]
fn test_zephyr_workspace_entry_native_sim_e2e() {
    require_zephyr();

    // Resolve the prebuilt workspace-Entry binary. Tests never build
    // fixtures in-body; a missing/stale image fails fast with a
    // `just zephyr build-fixtures` hint.
    let entry_binary = get_prebuilt_zephyr_workspace_entry().expect(
        "Failed to resolve prebuilt Zephyr workspace Entry — \
         run `just zephyr build-fixtures` first",
    );
    eprintln!("Workspace Entry binary: {}", entry_binary.display());

    // #166 / phase-286 W1 — per-test ephemeral zenohd + locator override. The
    // ws-runtime Entry now reads `-testargs --nros-locator=<loc>` (the generated
    // `rust_main` prefers it over the baked locator, mirroring
    // `zephyr_component_main!`), so this test dials its own ephemeral router
    // instead of the shared baked rust-pubsub port — no longer serial.
    eprintln!("Starting per-test zenohd router (ephemeral port)...");
    let router = nros_tests::fixtures::or_unmet(ZenohRouter::start_unique());
    let locator = router.locator();
    eprintln!("zenohd started on {locator}");

    // Build + start an EXTERNAL native listener on the same locator. The
    // Entry's talker publishes `/chatter`; this listener is the observable
    // delivery endpoint (the Entry's own in-process listener sees nothing —
    // no same-session zenoh loopback).
    // The ws demo Entry's `talker_pkg` is the ROS 2 tutorial talker
    // (phase-535 W0.b): std_msgs/String on /chatter. The observer is the
    // standalone tutorial listener, which subscribes the same type (the type
    // is baked into the wire keyexpr). Until phase-535 the talker published
    // Int32 and this was `bins/int32-sink`.
    //
    // HARD FAILURE, not a skip (issue 1124): the row (`native-rust-listener`)
    // `serves` this cell's coordinate (`zephyr,rust,zenoh`), so the lane that
    // runs this test builds it, and out-of-lane never reaches this arm.
    let listener_path = nros_tests::fixtures::build_native_listener()
        .require("native Rust listener (row `native-rust-listener`)")
        .to_path_buf();
    use nros_tests::process::ManagedProcess;
    use std::process::Command;
    let mut listener_cmd = Command::new(listener_path);
    listener_cmd
        .env("NROS_LOCATOR", &locator)
        .env("RUST_LOG", "info");
    let mut listener = ManagedProcess::spawn_image(listener_cmd, "native-rs-listener")
        .expect("Failed to start listener");
    listener
        .wait_for_output_pattern(
            nros_tests::output::LISTENER_READY_MARKER,
            Duration::from_secs(5),
        )
        .expect("native listener did not become ready");

    // Boot the single-process Entry (talker + listener). `ZephyrProcess::Drop`
    // kills it, so no manual teardown is required on an early panic.
    eprintln!("Starting Zephyr workspace Entry...");
    let mut entry =
        ZephyrProcess::start_with_locator(&entry_binary, ZephyrPlatform::NativeSim, &locator)
            .expect("Failed to start Zephyr workspace Entry");

    // The external listener must log at least one real sample line.
    // Timeout is generous: on a slow native_sim host the Entry's zenoh-pico
    // session setup + first publish lands ~20 s after boot (steady-state
    // cadence then tracks the ~2.5 s lease keepalive).
    //
    // issue 1026 — was `wait_for_all_output(40s)`, which has no stop condition
    // and kills at the deadline, so the window WAS the listener's lifetime and
    // the cell always paid the full 40 s. `collect_until` waits on the sample
    // line the assertion names.
    //
    // Bound stated: FIRST cross-process delivery only. Whether the Entry keeps
    // publishing past that (the lease-lapse question of issue 1013) is not
    // observed here.
    let listener_output = listener.collect_until(
        nros_tests::output::LISTENER_LOG_PREFIX,
        Duration::from_secs(40),
    );
    let entry_output = entry
        .wait_for_output(Duration::from_secs(1))
        .unwrap_or_default();

    entry.kill();
    drop(listener);
    drop(router);

    eprintln!("\n=== Workspace Entry output ===\n{entry_output}");
    eprintln!("\n=== Native listener output ===\n{listener_output}");

    let received = count_pattern(&listener_output, nros_tests::output::LISTENER_LOG_PREFIX);
    assert!(
        received >= 1,
        "Workspace Entry talker delivered no messages to the external native \
         listener (0 sample lines). The Entry boots talker+listener in one \
         process; cross-process delivery on `/chatter` is the asserted signal.\n\
         Entry output:\n{entry_output}\nListener output:\n{listener_output}",
    );

    eprintln!(
        "SUCCESS: workspace Entry talker delivered {received} message(s) to the external listener"
    );
}

// =============================================================================
// Bespoke: the goal-COMPLETION rate on NSOS — issue 0902 / phase-455 W4.
//
// NOT an (rmw × lang × workload) cell: it pairs the Zephyr `action-server`
// image with a NATIVE probe binary (`bins/action-client-multigoal`) rather
// than with its own `action-client` example, which is the same shape as the
// zephyr↔native pairs above and cannot be expressed as a single-platform
// matrix cell.
// =============================================================================

/// issue 0902 / phase-455 W4 — W2's completion-rate probe, on `native_sim`.
///
/// W2 asks, on the native host lane: does every ACCEPTED goal come back with a
/// RESULT, and did the server's zenoh reply-slot table refuse anything? This
/// asks the same two questions of an image that is a **Zephyr build with its
/// own allocator and thread model** rather than a host process — which is the
/// only thing it adds, and the reason it is worth a cell.
///
/// The pair is the Zephyr `rust/action-server` image (the SERVER, so the
/// queryable and its reply-slot table are inside the image) and the native
/// `action-client-multigoal` probe, both dialling one ephemeral `rmw_zenohd`.
/// The probe is the fixture W2 extended, unchanged and re-aimed: `sent`,
/// `completed` and `result_missing` mean here exactly what they mean there.
///
/// ## What it asserts, and why each is a statement rather than a sample
///
/// * `completed == sent` — every accepted goal's RESULT came back. 0902's
///   shape is "accepted, executed, status published, no result, for ever",
///   which an acceptance-only client cannot see.
/// * `reply-slot: refusals=0`, read from INSIDE the image. The counter lives
///   in the C shim of the process that owns the queryable, so no client can
///   read it; the example reports it from `tick()` on a cadence (phase-455
///   W4). A build with no zenoh shim prints `n/a no-zenoh-shim` and this
///   assertion is RED — the safe value is never printed by a probe that could
///   not measure.
///
/// The RATE is EVIDENCE, printed whatever the verdict, never the assertion:
/// issue 0902's own words are that a 20–90 % spread with no observable cause
/// is not measurable as a gate.
///
/// ## The conditions, kept from W2
///
/// An idle SOAK with the session live (0902's countdown is spent by elapsed
/// time, not by goal traffic) and three peer up/down cycles BEFORE the goals
/// fly (liveliness reaches the server's queryable through the same callback as
/// a real request). Both are the probe's own knobs, so this cell configures
/// rather than reimplements them.
///
/// ## What this does NOT witness
///
/// **Not a device.** `native_sim/native/64` reaches the router over HOST
/// kernel sockets (NSOS) — no RTOS network stack is in the path, a correction
/// `interop.rs:330-335` already had to make once about this platform. What is
/// genuinely different from the native lane is the Zephyr kernel, its
/// picolibc allocator and its thread model, which is what the image half of
/// this pair is for.
///
/// **Not a reply-slot LEAK gate**, for the reason issue 1332 measured on the
/// native lane: nothing on a loopback, multicast-off router sends the server
/// the DECLINED queries that feed the leak, so the counter cannot move here
/// either. `just linux test-reply-slot-decline` is the control that can.
#[test]
fn zephyr_rust_zenoh_action_goal_completion_rate() {
    use nros_tests::{
        fixtures::{
            ManagedProcess, Rmw as FixtureRmw, build_action_client_multigoal, require_zenohd,
        },
        output::{MULTIGOAL_SUMMARY_PREFIX, REPLY_SLOT_REPORT_PREFIX, multigoal_summary_field},
    };
    use std::process::Command;

    require_zephyr();
    require_zenohd();

    /// Below the server's goal table, so every goal is accepted and the
    /// equality below is about RESULTS rather than about rejections.
    const GOALS: usize = 3;
    /// Elapsed time with the session live, ON TOP of the peer churn. 0902's
    /// own soak was 100 s; this is the affordable end of the same condition,
    /// and matches W2's native probe so the two numbers compare.
    const SOAK_MS: u64 = 10_000;

    // phase-535 W4 — the LEAF, not the workspace image: only the leaf's
    // server prints the `reply-slot: refusals=` heartbeat this cell reads.
    let server_bin =
        get_prebuilt_zephyr_example("zephyr-rs-action-server", ZephyrPlatform::NativeSim)
            .unwrap_or_else(|e| {
                nros_tests::unmet!(
                    "zephyr rust/action-server zenoh leaf not prebuilt or stale \
                 (run `just zephyr build-fixtures`): {e:?}"
                )
            });
    let client_bin = build_action_client_multigoal(FixtureRmw::Zenoh)
        .require("action-client-multigoal (zenoh)")
        .to_path_buf();

    let router = nros_tests::fixtures::or_unmet(ZenohRouter::start_unique());
    let locator = router.locator();
    eprintln!("[w4] router: {} ({})", locator, router.launch_line());

    let mut server =
        ZephyrProcess::start_with_locator(&server_bin, ZephyrPlatform::NativeSim, &locator)
            .expect("Failed to start the Zephyr action-server image");

    // 60 s, as the sibling zenoh action cell budgets it: zenoh-pico serializes
    // this image's queryable declarations. MEASURED 2026-09-18 on this host at
    // ~4.2 s, so the budget is headroom, not the expected cost.
    let boot = server.wait_for_pattern(
        nros_tests::output::ACTION_SERVER_READY_MARKER,
        Duration::from_secs(60),
    );
    if !boot.contains(nros_tests::output::ACTION_SERVER_READY_MARKER) {
        // issue 0557 — lead with the GUEST's own error when it has one; a boot
        // that died at node declaration is not a slow boot.
        let verdict = match nros_tests::output::first_guest_failure(&boot) {
            Some(line) => format!("FAILED AT BOOT: {line}"),
            None => "never reached readiness within 60 s".to_string(),
        };
        server.kill();
        panic!("[w4] zephyr rust zenoh action-server {verdict}.\nServer:\n{boot}");
    }

    /* The peer that probes: a second node brought UP and DOWN against the live
     * image, three times, BEFORE the goals fly. `NROS_MULTIGOAL_GOALS=0` makes
     * it a pure graph participant, so what reaches the image's queryable is
     * discovery and liveliness — the traffic issue 0902 says consumes the
     * reply slots.
     *
     * Sequential, not concurrent, and W2 measured why: peers running ALONGSIDE
     * the goal sends overrun the server's 4-deep request ring and every
     * `send_goal` times out, which measures the ring rather than the slots. */
    for cycle in 0..3 {
        let mut peer_cmd = Command::new(&client_bin);
        peer_cmd.env("NROS_LOCATOR", &locator);
        // `info`: the summary line this loop waits for is an `info!`, so a
        // quieter peer is a precondition that can only ever fail.
        peer_cmd.env("RUST_LOG", "info");
        peer_cmd.env("NROS_MULTIGOAL_GOALS", "0");
        peer_cmd.env("NROS_MULTIGOAL_SOAK_MS", "1000");
        let mut peer = ManagedProcess::spawn_image(peer_cmd, format!("multigoal-peer-{cycle}"))
            .expect("Failed to start the liveliness peer");
        let peer_out = peer.collect_until(MULTIGOAL_SUMMARY_PREFIX, Duration::from_secs(30));
        assert!(
            peer_out.contains(MULTIGOAL_SUMMARY_PREFIX),
            "[w4] liveliness peer {cycle} never reached its summary line, so the graph churn \
             this cell depends on did not happen and a green below would prove nothing. \
             Peer output:\n{peer_out}"
        );
        drop(peer);
    }

    let mut client_cmd = Command::new(&client_bin);
    client_cmd.env("NROS_LOCATOR", &locator);
    client_cmd.env("RUST_LOG", "info");
    client_cmd.env("NROS_MULTIGOAL_GOALS", GOALS.to_string());
    client_cmd.env("NROS_MULTIGOAL_SOAK_MS", SOAK_MS.to_string());
    let mut client = ManagedProcess::spawn_image(client_cmd, "action-client-multigoal")
        .expect("Failed to start the multi-goal probe");

    // Generous on purpose: the soak, then GOALS handshakes, then GOALS results
    // against an image that computes each sequence inline. A budget near the
    // honest duration turns a loaded host into a fake reproduction of the very
    // defect under test.
    let client_out = client.collect_until(MULTIGOAL_SUMMARY_PREFIX, Duration::from_secs(180));

    // One more image heartbeat after the probe is done, so the count read below
    // covers the whole run rather than most of it.
    let server_out = server
        .wait_for_output(Duration::from_secs(3))
        .unwrap_or_default();
    server.kill();
    drop(router);

    eprintln!("[w4] probe output:\n{client_out}");

    let summary = client_out
        .lines()
        .find(|l| l.contains(MULTIGOAL_SUMMARY_PREFIX))
        .unwrap_or_else(|| {
            panic!(
                "[w4] the multi-goal probe printed no summary line, so this run has no \
                 completion rate at all. Probe output:\n{client_out}\nServer:\n{server_out}"
            )
        });

    let accepted = multigoal_summary_field(summary, "accepted=");
    let completed = multigoal_summary_field(summary, "completed=");
    let sent = multigoal_summary_field(summary, "sent=");
    let result_missing = multigoal_summary_field(summary, "result_missing=");

    let refusal_line = server_out
        .lines()
        .rfind(|l| l.contains(REPLY_SLOT_REPORT_PREFIX))
        .unwrap_or_else(|| {
            panic!(
                "[w4] the Zephyr image printed no `{REPLY_SLOT_REPORT_PREFIX}` heartbeat, so \
                 the W1 counter was never read and this run says NOTHING about reply-slot \
                 exhaustion on NSOS — which is half the point of the cell. An image built \
                 before phase-455 W4 does not print it; rebuild with \
                 `just zephyr build-one rust/action-server zenoh`. Server output:\n{server_out}"
            )
        });

    // EVIDENCE, printed whatever the verdict.
    println!(
        "phase-455 W4 evidence (zephyr native_sim/native/64): completed {completed}/{sent} \
         after a {SOAK_MS} ms soak with 3 peer up/down cycles; image says \
         `{}`",
        refusal_line.trim()
    );

    assert_eq!(
        accepted,
        GOALS,
        "[w4] expected all {GOALS} goals accepted (below the server's goal table), got \
         {accepted}. Zero accepted with zero rejected means every `send_goal` TIMED OUT, \
         which is a different failure from a goal the image refused. Image reply-slot line: \
         `{}`.\nProbe:\n{client_out}\nServer:\n{server_out}",
        refusal_line.trim()
    );
    assert_eq!(
        completed,
        sent,
        "[w4] issue 0902: {result_missing} of {sent} accepted goals never returned a RESULT \
         from the native_sim image. That is the defect's exact shape — accepted, executed, \
         and then nothing. Read the image's reply-slot line (`{}`) to tell an exhausted \
         reply table from a slow image.\nProbe:\n{client_out}\nServer:\n{server_out}",
        refusal_line.trim()
    );
    assert!(
        refusal_line.contains(&format!("{REPLY_SLOT_REPORT_PREFIX}0")),
        "[w4] the image refused at least one reply-slot allocation during this run: `{}`. \
         Every request after a refusal is accepted and can never be answered (issue 0902). \
         `n/a no-zenoh-shim` means this image links no zenoh shim, so it could never have \
         answered and the run proves nothing.\nServer:\n{server_out}",
        refusal_line.trim()
    );
}

/// RFC-0051 §7c (phase-510 W3) — the cases this file runs are exactly the
/// Runtime cells `matrix::consumer_of` assigns to it. Fixture-free: a cell
/// added, retiered or reassigned without this list moving is a red here.
#[test]
fn cases_bound_to_matrix_cells() {
    use nros_tests::matrix::{
        Consumer, Kind as K, Lang as L, PlatformId as P, Rmw as R, Workload as W,
        assert_consumer_cases,
    };
    assert_consumer_cases(
        Consumer::Zephyr,
        &[
            (
                P::ZephyrNativeSim,
                L::C,
                R::Cyclonedds,
                W::Action,
                K::Example,
            ),
            (
                P::ZephyrNativeSim,
                L::C,
                R::Cyclonedds,
                W::Pubsub,
                K::Example,
            ),
            (
                P::ZephyrNativeSim,
                L::C,
                R::Cyclonedds,
                W::Service,
                K::Example,
            ),
            (P::ZephyrNativeSim, L::C, R::Xrce, W::Action, K::Example),
            (P::ZephyrNativeSim, L::C, R::Xrce, W::Pubsub, K::Example),
            (P::ZephyrNativeSim, L::C, R::Xrce, W::Service, K::Example),
            (P::ZephyrNativeSim, L::C, R::Zenoh, W::Action, K::Example),
            (P::ZephyrNativeSim, L::C, R::Zenoh, W::Pubsub, K::Example),
            (P::ZephyrNativeSim, L::C, R::Zenoh, W::Service, K::Example),
            (
                P::ZephyrNativeSim,
                L::Cpp,
                R::Cyclonedds,
                W::Action,
                K::Example,
            ),
            (
                P::ZephyrNativeSim,
                L::Cpp,
                R::Cyclonedds,
                W::Pubsub,
                K::Example,
            ),
            (
                P::ZephyrNativeSim,
                L::Cpp,
                R::Cyclonedds,
                W::Service,
                K::Example,
            ),
            (P::ZephyrNativeSim, L::Cpp, R::Xrce, W::Action, K::Example),
            (P::ZephyrNativeSim, L::Cpp, R::Xrce, W::Pubsub, K::Example),
            (P::ZephyrNativeSim, L::Cpp, R::Xrce, W::Service, K::Example),
            (P::ZephyrNativeSim, L::Cpp, R::Zenoh, W::Action, K::Example),
            (P::ZephyrNativeSim, L::Cpp, R::Zenoh, W::Pubsub, K::Example),
            (P::ZephyrNativeSim, L::Cpp, R::Zenoh, W::Service, K::Example),
            (
                P::ZephyrNativeSim,
                L::Rust,
                R::Cyclonedds,
                W::Action,
                K::Example,
            ),
            (
                P::ZephyrNativeSim,
                L::Rust,
                R::Cyclonedds,
                W::Pubsub,
                K::Example,
            ),
            (
                P::ZephyrNativeSim,
                L::Rust,
                R::Cyclonedds,
                W::Service,
                K::Example,
            ),
            (P::ZephyrNativeSim, L::Rust, R::Xrce, W::Action, K::Example),
            (P::ZephyrNativeSim, L::Rust, R::Xrce, W::Pubsub, K::Example),
            (P::ZephyrNativeSim, L::Rust, R::Xrce, W::Service, K::Example),
            (P::ZephyrNativeSim, L::Rust, R::Zenoh, W::Action, K::Example),
            (
                P::ZephyrNativeSim,
                L::Rust,
                R::Zenoh,
                W::EntryPubsub,
                K::Workspace,
            ),
            (P::ZephyrNativeSim, L::Rust, R::Zenoh, W::Pubsub, K::Example),
            (
                P::ZephyrNativeSim,
                L::Rust,
                R::Zenoh,
                W::Service,
                K::Example,
            ),
        ],
    );
}
