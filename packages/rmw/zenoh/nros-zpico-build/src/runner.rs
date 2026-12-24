//! Build script for zpico-sys
//!
//! This builds:
//! 1. zenoh-pico C library (via CMake for native, sources for embedded)
//! 2. The zpico C layer (zpico.c)
//! 3. Generates C header from Rust FFI declarations (cbindgen)

use std::{
    env,
    path::{Path, PathBuf},
};

// Phase 149.5 — the shared manifest/policy parser, now in
// `nros-board-build` (GitHub #6842). Re-import as local module aliases so every
// `manifest::*` / `policy::*` reference below stays unchanged.
use nros_board_build::{manifest, platform_config, policy};

use policy::{LinkFeatures, LinkPolicy};

use crate::{
    add_zenoh_pico_core_sources, apply_arch, has_picolibc_specs, is_embedded_target, platform_arch,
    read_symbol_size,
};

type ShimConfig = crate::ShimConfig;
type ZenohBufferConfig = crate::ZenohBufferConfig;

// The parameter and lifecycle families' service-server counts, and the parsers
// for the two facts that say which are compiled in and on how many nodes. Issue
// 1743 moved them to `nros_sizing_descriptor::infra` so the XRCE build prices
// the same servers with the same arithmetic: this crate held the only copy, and
// XRCE's service-server slots had none. Still a mirror of `nros-node`'s
// constants, held to the creation sites by `check-infra-queryable-counts`. See
// phase-392 W5.
use nros_sizing_descriptor::infra::{
    CLOCK_SUBSCRIPTIONS, Families, PARAM_SERVICE_QUERYABLES, ROSOUT_PUBLISHERS, declared_families,
    declared_nodes, per_node_term_is_unknown, stated,
};
#[cfg(test)]
use nros_sizing_descriptor::infra::{LIFECYCLE_SERVICE_QUERYABLES, ZENOH_LIFECYCLE_QUERYABLES};

/// Publishers the REP-2002 lifecycle family claims (`~/transition_event`),
/// mirroring `nros_node::lifecycle_services::LIFECYCLE_SERVICE_PUBLISHERS`.
/// Issue 1713: a publisher costs no queryable, but it does cost a liveliness
/// token. Held to the definition by `check-infra-queryable-counts`, like the
/// two above.
const LIFECYCLE_SERVICE_PUBLISHERS: usize = 1;

/// Publishers the ROS parameter family claims PER NODE (`/parameter_events`,
/// one per node since issue 2493, as stock), mirroring
/// `nros_node::parameter_services::PARAM_EVENT_PUBLISHERS` (issue 2023). A
/// liveliness token each, no queryable; held like the one above. The shim
/// backs every node's writer with one zenoh publisher, so the token is what
/// each node costs here, not a publisher slot.
const PARAM_EVENT_PUBLISHERS: usize = 1;

/// The configured name's node token. The session no longer declares it at
/// open (RFC-0128 D8, phase-554 W3); a direct-API image's entities announce
/// under that name, so the slot stays, erring high by one for an image that
/// declares its nodes. Mirrors
/// `nros_cli_core::entity_inventory::PRIMARY_NODE_LIVELINESS_TOKENS`.
const PRIMARY_NODE_LIVELINESS_TOKENS: usize = 1;

/// Issue 1713 -- the liveliness pool's budget for application entities the
/// image does not describe: the pre-1713 default for the WHOLE pool, so an
/// image that describes nothing keeps at least what it always had.
const UNDECLARED_LIVELINESS: usize = 16;

/// Headroom for a build that declares nothing.
///
/// This is the pre-phase-392-W5 embedded budget, kept EXACTLY so an undeclared
/// embedded image sizes as it always did. W5.f retires it together with the
/// hosted guess once every image declares; until then it is the fallback, not
/// the answer.
const UNDECLARED_HEADROOM: usize = 8;

/// The queryable table of a HOSTED build that declares nothing: the
/// historical hosted guess, room for every runtime service on a few nodes plus
/// the application's own. A literal because nothing here knows the answer;
/// RAM on a host is cheap, a short table is a service that never appears.
const HOSTED_UNDECLARED_QUERYABLES: usize = 32;

/// RTOS `target_os` values that are NOT hosted, however much they name
/// themselves (issue 1028).
///
/// These targets have a `target_os` and even a `target_family = "unix"`, so the
/// obvious test — `target_os != "none"` — reads them as Linux-class hosts.
///
/// This list is the SSoT for the question and `check-rtos-target-os` holds two
/// other answers to it: every triple this tree names must resolve to a
/// `target_os` accounted for HERE, and every `cfg` predicate asking the hosted
/// question must name the reachable subset (a `cfg` cannot call a function, so
/// it has to re-spell the answer — `nros-macros` and `nros-rmw-zenoh`'s
/// `effective_client_locator` both do).
///
/// The third answer in this crate is [`crate::is_embedded_target`], which takes
/// the TRIPLE rather than the `target_os` and already names `nuttx`. It is a
/// different input for a different decision (which C toolchain and sysroot to
/// use), not a duplicate — but if you are about to write a fourth, it is one of
/// these two.
const RTOS_TARGET_OS: &[&str] = &["nuttx", "espidf", "horizon", "vita", "psp"];

/// "Is this a hosted target?" and "does `target_os` have a value?" are
/// different questions, and NuttX is the counterexample that proves it.
///
/// issue 1028 — `armv7a-nuttx-eabihf` reports `target_os = "nuttx"` and
/// `target_family = "unix"`, so `target_os != "none"` classified an RTOS as
/// hosted and handed it the 32-slot queryable budget written for Linux.
/// MEASURED on `examples/qemu-armv7a-nuttx/cpp/action-client`, an image that opens
/// ZERO queryables: `SERVICE_BUFFERS` was 142,336 B of `.bss` (32 x 4,448)
/// against 35,584 B at the embedded budget. Harmless at qemu-virt's 126 MB;
/// not harmless on a real part.
///
/// `target_os = "none"` still means bare-metal, so it stays unhosted; this only
/// adds the RTOSes that DO name themselves.
fn target_os_is_hosted(target_os: Option<&str>) -> bool {
    match target_os {
        None | Some("none") => false,
        Some(os) => !RTOS_TARGET_OS.contains(&os),
    }
}

#[cfg(test)]
mod hosted_tests {
    use super::*;

    /// phase-484 W8 — the tx/wire env accessor answers only for the name it
    /// is asked. Answering for a RETIRED spelling with the row's Kconfig value
    /// made `knob_env` refuse every Zephyr C image with `CONFIG_NROS_ZENOH_TX_BATCH=y`
    /// (measured on native_sim c/talker) although nothing set the old name.
    #[test]
    fn the_env_accessor_never_answers_for_a_retired_spelling() {
        let retired = "ZPICO_TX_BATCH"; // a retired spelling of NROS_ZENOH_TX_BATCH
        assert_eq!(kconfig_fallback_str(retired), None);
    }

    #[test]
    fn an_rtos_that_names_itself_is_not_hosted() {
        // issue 1028's exact regression: this returned `true` and cost 106,752 B.
        assert!(!target_os_is_hosted(Some("nuttx")));
        assert!(!target_os_is_hosted(Some("espidf")));
    }

    #[test]
    fn bare_metal_and_absent_stay_unhosted() {
        assert!(!target_os_is_hosted(Some("none")));
        assert!(!target_os_is_hosted(None));
    }

    #[test]
    fn real_hosts_are_still_hosted() {
        // The arm this predicate exists to serve must keep working, or the fix
        // trades one wrong budget for another.
        assert!(target_os_is_hosted(Some("linux")));
        assert!(target_os_is_hosted(Some("macos")));
        assert!(target_os_is_hosted(Some("windows")));
    }
}

/// phase-486 — `[image] infra_families`, the runtime's own service families,
/// from the named descriptor, in the four spellings the retired
/// ~~`NROS_DECLARED_INFRA_QUERYABLES`~~ carrier used (the rules below keep their
/// one parser, `nros_sizing_descriptor::infra`). `None` -- no descriptor, or
/// the field absent -- is that carrier's absence: assume both families when
/// SIZING, and do not check a FLOOR.
fn described_infra_families() -> Option<String> {
    let desc = nros_sizing_descriptor::from_build_env().unwrap_or_else(|e| panic!("{e}"))?;
    desc.image
        .infra_families()
        .stated()
        .map(|f| f.tag().to_string())
}

// Issue 1429 — `stated`, the ONE predicate for "did this carrier state
// anything", is pure, so the RULES below
// are total on their own terms. Since issue 1743 it is
// `nros_sizing_descriptor::infra::stated`, so the XRCE build reads an empty
// carrier exactly as this one does.

/// The queryable-table default, from the declaration when there is one.
///
/// phase-392 W5.d — `SERVICE_BUFFERS` is `ZPICO_MAX_SESSIONS *
/// ZPICO_MAX_QUERYABLES` service buffers, so this number is 4,504 bytes of
/// static RAM per slot. It used to be `if hosted { 32 } else { 8 }`: a literal
/// picked for headroom because nothing here knew the answer, costing a native
/// talker 144,128 bytes for services it does not have.
///
/// The application's own count is the sizing descriptor's `[image]
/// service_server_queryables` (issue 1655); it used to arrive as the
/// ~~`NROS_DECLARED_SERVICE_SERVERS`~~ carrier, retired by issue 1649. The infrastructure counts are added
/// HERE rather than by whoever computes that figure, because codegen sees the
/// user's entities and never the runtime's: deriving the total from the app's
/// service count alone is issue 0460's defect exactly.
///
/// The descriptor's `[image] infra_families` says whether those runtime
/// services are compiled in. Absent, both are assumed present — the safe direction, since
/// over-reserving wastes RAM while under-reserving fails at boot.
///
/// With no declaration at all this returns the historical embedded budget and
/// says nothing; W5.e turns that case into a build-time failure, which needs
/// the hand-written-`main` question settled first (phase-392 W5, Open).
fn resolve_queryable_default() -> QueryableSizing {
    // WATCH what we READ. Both were consumed here and neither was declared, so
    // cargo had no reason to re-run this script when a declaration changed: an
    // entry that gained or lost a service server kept its previously-sized
    // tables until something ELSE forced a rebuild. The sizing then reads as
    // applied while being stale — the shape issue 0491 documents for path
    // variables, here with no watch at all.
    //
    // It also makes the knob untestable by hand: setting either variable and
    // rebuilding produces a byte-identical image, which is exactly how this was
    // found.
    // The infrastructure families and the node count come from the sizing
    // descriptor since phase-486 (their `NROS_DECLARED_*` carriers retired);
    // the descriptor file's content edge (`load_for_build_script`) re-runs this
    // script when either moves.
    // phase-426 W3 — the parameter services are PER NODE, so the image's node
    // count is a term in this pool. phase-486 W9 retired its carrier
    // (~~`NROS_DECLARED_NODES`~~) onto the descriptor's `[image] model_nodes`; the
    // descriptor file's content edge (`load_for_build_script`) re-runs this
    // script when it moves.
    // Issue 1649 -- the application's service-server count and the
    // transient-local count come from the sizing DESCRIPTOR only; the two
    // `NROS_DECLARED_*` carriers that used to be watched here were retired
    // (zero-diff with them dropped on every road that carried them).
    // Issue 1655 -- the application's count, DESCRIPTOR FIRST: `[image]
    // service_server_queryables` is the same derivation the carrier delivers,
    // and `nros-rmw-zenoh` reads it in the same order, so the table and the
    // builtin share it is subtracted from agree on one number.
    //
    // BUT ONLY BESIDE A STATED INFRASTRUCTURE TERM. `queryable_floor_from`
    // reads an absent infra as "assume every runtime service is present" --
    // right for a table it SIZES, wrong for a floor it REFUSES on. Taking the
    // descriptor's app count with no infra fact turned a floor of 0 into "app
    // + every param/lifecycle service" and refused a talker image at 1 slot
    // against a floor of 12 (measured, `examples/workspaces/cpp` zephyr,
    // before the families reached the descriptor). Since phase-486 every road
    // that names a descriptor states the families, the Zephyr west road
    // included, so the floor is what the image declares.
    let infra = described_infra_families();
    let declared = app_count_from(infra.as_deref(), described_service_server_queryables);
    let nodes = described_model_nodes();
    let tl = transient_local_publishers();
    QueryableSizing {
        default: queryable_default_from(
            declared.as_deref(),
            infra.as_deref(),
            nodes.as_deref(),
            tl,
            target_os_is_hosted(std::env::var("CARGO_CFG_TARGET_OS").as_deref().ok()),
        ),
        floor: queryable_floor_from(declared.as_deref(), infra.as_deref(), nodes.as_deref(), tl),
        declared: declared.is_some() || infra.is_some(),
        // phase-554 W4 -- only a DECLARED table prices lifecycle at one
        // queryable per machine; a budget counts every server as one.
        lifecycle_attached_servers: if declared.is_some() || infra.is_some() {
            nros_sizing_descriptor::infra::lifecycle_attached_servers(
                infra.as_deref(),
                described_lifecycle_nodes().as_deref(),
            )
        } else {
            0
        },
        param_nodes: declared_nodes(nodes.as_deref()),
        transient_local_publishers: tl,
    }
}

/// phase-455 W5 / issue 1341 — **a TRANSIENT_LOCAL publisher IS a queryable.**
///
/// It retains its last sample and declares a queryable on
/// `<keyexpr>/@adv/pub/<zid>/<eid>/_` so a late-joining subscriber's history
/// query can reach it, exactly as a service server declares one for its
/// requests. Before this term the slot was un-budgeted, and the failure landed
/// where issue 0460 says it must not: the native Rust action-server fixture
/// declares three service servers and no infrastructure, derived
/// `ZPICO_MAX_QUERYABLES = 3`, and died at boot with
///
/// ```text
/// qos: publisher '…/_action/status/…' asked for TRANSIENT_LOCAL and its cache
/// queryable could not be declared (Full)
/// ```
///
/// The count is NOT derived here. It is
/// `nros_sizing_descriptor::transient_local_publishers`, the same function
/// `nros-rmw-zenoh` sizes its retention pool with — one publisher, two pools,
/// and issue 1025 is what two derivations of one number cost.
///
/// The rebuild edge is on the descriptor's CONTENT, placed by
/// `load_for_build_script`; there is deliberately no `rerun-if-env-changed` on
/// the PATH variable (issue 0491).
///
/// A REFUSED count contributes its WORST CASE and says so (issue 1572,
/// RFC-0100 D6). It used to contribute zero, which is the unsafe direction:
/// the refusal is about a publisher whose durability nobody stated, and if
/// that publisher is latched its cache queryable is exactly the slot the zero
/// withheld -- `Full` at boot. The worst case counts every such publisher as
/// transient-local, so the table cannot fall short of the image.
///
/// # Issue 1378 — the descriptor is only ONE of the two roads here
///
/// When issue 1378 was filed, `NROS_SIZING_DESCRIPTOR` was written for a
/// single-package CARGO leaf and nothing else. phase-454 W14 and phase-457
/// W0.b gave a cmake entry and a standalone cmake leaf producers too, but a
/// Zephyr west entry and a multi-entry cmake configure still name NO descriptor
/// to cargo (issue 1407), so the declared road below is still the only one
/// there. Before either, this term was live on the Rust road and dead on the
/// C/C++ one — which is the whole of the asymmetry issue 1378 opens with.
/// Measured 2026-09-20:
/// `examples/qemu-armv7a-nuttx/{c,cpp}/action-server` are the only two leaves
/// in the tree that DECLARE their entities, `nros ws entity-facts --leaf`
/// answered ~~`SERVICE_SERVERS=3 / INFRA=none`~~ for both, the table was sized to
/// exactly those three, and the `/status` cache queryable was the fourth.
/// Every other action leaf declares nothing, falls to the undeclared budget of
/// eight, and boots on the headroom — so the images that described themselves
/// were the ones that failed.
///
/// That road's carrier was ~~`NROS_DECLARED_TL_PUBLISHERS`~~, composed from the
/// same rule. Issue 1649 retired it: every road names a descriptor now, and
/// dropping the carrier was zero-diff on each (cmake, the Zephyr west road,
/// the standalone NuttX leaves, the cargo workspace image). With no descriptor
/// the term is zero, as for an image that declares no transient-local
/// publisher.
fn transient_local_publishers() -> usize {
    // A named descriptor that cannot be read is the producer's bug, and the
    // zenoh crate one layer over panics on the same condition. Matching it
    // here keeps one failure for one cause.
    let desc = nros_sizing_descriptor::from_build_env().unwrap_or_else(|e| panic!("{e}"));
    let Some(desc) = desc else {
        return 0;
    };
    match nros_sizing_descriptor::transient_local_publishers(&desc) {
        nros_sizing_descriptor::Fact::Stated(n) => n,
        nros_sizing_descriptor::Fact::Absent => 0,
        nros_sizing_descriptor::Fact::Refused(reason) => {
            // Issue 1572 -- the worst case over the SAME rows, never zero.
            let bound =
                nros_sizing_descriptor::transient_local_publishers_bound(&desc).unwrap_or(0);
            // Reported by the descriptor's writer
            // (`nros_sizing_descriptor::defaults`, issue 2270), not here.
            let _ = reason;
            bound
        }
    }
}

/// Issue 1655 -- which answer the application's queryable count takes: the
/// descriptor's, ONLY beside a stated infrastructure term, else none. A rule
/// over values so the west-road case is testable in-process (see the comment
/// at the call site for why the pairing matters). Issue 1649 retired the
/// ~~`NROS_DECLARED_SERVICE_SERVERS`~~ carrier that answered where the descriptor
/// did not: every road that carried it names a descriptor, and the drop was
/// zero-diff on each.
fn app_count_from(
    infra: Option<&str>,
    described: impl FnOnce() -> Option<usize>,
) -> Option<String> {
    if stated(infra).is_some() {
        described().map(|n| n.to_string())
    } else {
        None
    }
}

/// Issue 1655 -- `[image] service_server_queryables` from the named
/// descriptor, or `None` (no descriptor, or the field refused/absent -- the
/// carrier answers then). A named descriptor that cannot be read panics, as
/// [`transient_local_publishers`] does one function up.
fn described_service_server_queryables() -> Option<usize> {
    let desc = nros_sizing_descriptor::from_build_env().unwrap_or_else(|e| panic!("{e}"))?;
    desc.image.service_server_queryables().stated().copied()
}

/// phase-486 W9 -- `[image] model_nodes`, the count the parameter services are
/// registered over, from the named descriptor. `None` (no descriptor, or the
/// field absent) is read by [`declared_nodes`] as ONE node, which is what the
/// retired ~~`NROS_DECLARED_NODES`~~ carrier's absence meant. Spelled as the
/// carrier's text so the rules below keep their one parser.
fn described_model_nodes() -> Option<String> {
    let desc = nros_sizing_descriptor::from_build_env().unwrap_or_else(|e| panic!("{e}"))?;
    desc.image.model_nodes().stated().map(usize::to_string)
}

/// What the queryable table was sized from, and what it may not go below.
struct QueryableSizing {
    /// The size to use when nothing overrides it.
    default: usize,
    /// The DERIVED lower bound: slots the image provably needs before the
    /// application declares anything. See [`queryable_floor_from`].
    floor: usize,
    /// Whether any part of this came from a declaration.
    declared: bool,
    /// phase-554 W4 -- lifecycle servers sharing their node's queryable.
    lifecycle_attached_servers: usize,
    /// phase-426 W3 — how many nodes the parameter services were sized for.
    /// Carried so the refusal message can SHOW the multiplication rather than
    /// hand the reader a total and let them work backwards.
    param_nodes: usize,
    /// phase-455 W5 — how many of the floor's slots are transient-local
    /// PUBLISHERS rather than service servers. Carried for the refusal message,
    /// because "a service server IS a queryable" is no longer the whole rule and
    /// a reader counting their service servers against the number would come up
    /// short by exactly this.
    transient_local_publishers: usize,
}

/// The slots this image PROVABLY needs, as opposed to the ones it is budgeted.
///
/// phase-392 W5.f — `ZPICO_MAX_QUERYABLES` stops being the primary input and
/// becomes an override, and an override has to be checked rather than trusted.
/// But the check must compare against something DERIVED: [`queryable_default_from`]
/// adds [`UNDECLARED_HEADROOM`] whenever the application count is unavailable,
/// and refusing a build for being under a guess would be the same defect one
/// level up.
///
/// The infrastructure cost is not a guess. An image compiled with the ROS
/// parameter services claims [`PARAM_SERVICE_QUERYABLES`] slots at boot, with
/// the REP-2002 lifecycle services [`LIFECYCLE_SERVICE_QUERYABLES`], and a
/// declared application service server claims one each. Below that sum the
/// image cannot start, which is issue 0460 exactly: an 8-slot table against
/// eleven infrastructure queryables, discovered at boot as a bare
/// `ServiceServerCreationFailed`. That is now a BUILD failure, where the
/// person who set the knob is standing.
///
/// Undeclared images have a floor of zero: nothing is known, so nothing is
/// provable, and the historical budgets apply unchecked.
fn queryable_floor_from(
    declared: Option<&str>,
    infra: Option<&str>,
    nodes: Option<&str>,
    transient_local_publishers: usize,
) -> usize {
    // Issue 1429 — `stated` FIRST, because the test below is `is_none()`: an
    // empty carrier is not a declaration, and reading it as one makes this
    // return an infrastructure floor for an image that declared nothing.
    let (declared, infra) = (stated(declared), stated(infra));
    if declared.is_none() && infra.is_none() {
        return 0;
    }
    let app = declared
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(0);
    app + infra_zenoh_queryables(infra, nodes) + transient_local_publishers
}

// phase-426 W3 — `declared_nodes`: how many nodes claim a set of parameter
// services. `[image] model_nodes` is a COUNT of the model's nodes; absent is
// ONE (the pre-W3 number), and a malformed value panics rather than falling
// back. Shared since issue 1743 (`nros_sizing_descriptor::infra`).

/// phase-392 W5.f — `ZPICO_MAX_QUERYABLES` as a CHECKED override.
///
/// Two mechanisms deciding one number is how this phase's other defects were
/// born, so the knob stops being an independent opinion: below the derived
/// floor it is refused, and below the budgeted default it is reported.
///
/// The two levels are not the same claim and must not be conflated. The FLOOR
/// is provable — an image carrying the parameter and lifecycle services claims
/// eleven slots before the application declares anything, so a smaller table
/// cannot boot. The DEFAULT adds [`UNDECLARED_HEADROOM`] for an application
/// count nothing can supply yet; being under THAT is a plausible problem, not a
/// certain one, and refusing a build over a guess is the defect this wave
/// exists to remove.
///
/// This is issue 0460 caught one stage earlier. The queryable table
/// defaulted to 8 on Zephyr, and an entry enabling both service
/// families needs eleven: that image used to build cleanly and die at boot with
/// a bare `ServiceServerCreationFailed`.
fn check_queryable_override(requested: usize, sizing: &QueryableSizing) {
    if !sizing.declared {
        return;
    }
    if requested < sizing.floor {
        // issue 0460; phase-392 W5.f, phase-426 W3, phase-455 W5
        panic!(
            "NROS_ZENOH_MAX_QUERYABLES={requested} is below this image's DERIVED floor of \
             {}.\n  \
             A service server IS a zenoh queryable. This image declares the \
             infrastructure services and application service servers that claim those \
             slots at boot, so a smaller table cannot start — it fails with \
             `ServiceServerCreationFailed` and no explanation.\n  \
             The ROS parameter services are registered once PER NODE, \
             so a {}-node image carrying them claims {} slots for those alone.\n  \
             {} of the floor is TRANSIENT_LOCAL PUBLISHERS, not service servers: such \
             a publisher retains its last sample and declares a \
             cache queryable to serve it to a late joiner, and an action server has \
             one for its `/status` whether or not anything declared it. Counting \
             service servers alone comes up short by exactly that.\n  \
             The table is derived from the demand: raise \
             `[image.<id>.knobs.entity] max_queryables` (CONFIG_NROS_ENTITY_MAX_QUERYABLES \
             on Zephyr), opt the image out of the stock node interfaces with \
             `node_interfaces = \"none\"` in its `system.toml` (every image carries the \
             parameter services and `/rosout` unless it does), or stop declaring the \
             services the image does not have.",
            sizing.floor,
            sizing.param_nodes,
            PARAM_SERVICE_QUERYABLES * sizing.param_nodes,
            sizing.transient_local_publishers
        );
    }
    if requested < sizing.default {
        // phase-392 W5.f
        println!(
            "cargo:warning=NROS_ZENOH_MAX_QUERYABLES={requested} is under the budgeted {} \
             ({} provably claimed at boot, plus {} of headroom for application service \
             servers the model does not describe). It will boot; an application \
             declaring more than {} service servers will not.",
            sizing.default,
            sizing.floor,
            sizing.default - sizing.floor,
            requested.saturating_sub(sizing.floor),
        );
    }
}

/// What the runtime's own service families (`[image] infra_families`) cost,
/// in slots.
///
/// ONE parser, shared by the default and the floor: two readings of the same
/// spelling is how a sizing rule and its check come to disagree.
fn infra_queryables(infra: Option<&str>, nodes: Option<&str>) -> usize {
    // phase-426 W3 — the parameter family is PER NODE and the lifecycle family
    // is not: `register_parameter_services` publishes one set under each node's
    // own FQN, `register_lifecycle_services` one set on the executor.
    // Undeclared infrastructure is assumed PRESENT: over-reserving costs RAM,
    // under-reserving fails at boot with an exhausted table.
    //
    // Issue 1743 — the arithmetic is the SHARED one, so XRCE's service-server
    // slots and this queryable table cannot price the same servers differently.
    //
    // Issue 2553 -- the lifecycle family per STATE MACHINE: one per managed
    // node the descriptor counts (`[image] lifecycle_nodes`), one when it
    // counts none.
    nros_sizing_descriptor::infra::infra_service_servers_with(
        infra,
        nodes,
        described_lifecycle_nodes().as_deref(),
    )
}

/// phase-554 W4 -- what the runtime's families cost in QUERYABLES, which is
/// [`infra_queryables`] (their service servers) less the four lifecycle
/// services per machine that attach to their node's one queryable
/// (`nros-rmw-zenoh`'s `LifecycleGroup`, RFC-0128 D7). The liveliness pool
/// keeps the server count: every service still declares its own token.
fn infra_zenoh_queryables(infra: Option<&str>, nodes: Option<&str>) -> usize {
    nros_sizing_descriptor::infra::infra_zenoh_queryables_with(
        infra,
        nodes,
        described_lifecycle_nodes().as_deref(),
    )
}

/// Issue 2553 -- `[image] lifecycle_nodes`, the managed-node count the
/// lifecycle family is priced over, from the named descriptor. `None` (no
/// descriptor, or the field absent) prices one machine when the family is on.
fn described_lifecycle_nodes() -> Option<String> {
    let desc = nros_sizing_descriptor::from_build_env().unwrap_or_else(|e| panic!("{e}"))?;
    desc.image.lifecycle_nodes().stated().map(usize::to_string)
}

/// phase-462 W6b -- the read-task budget the sizing descriptor states,
/// `(frames, rest_us)`: derived from the contract's declared subscriber
/// ingress. `None` -- no descriptor, or a refused field (no subscriber declares
/// ingress) -- is no budget. `from_build_env` emits the descriptor's own rerun
/// edge.
fn described_rx_task_budget() -> Option<(usize, usize)> {
    let desc = nros_sizing_descriptor::from_build_env().unwrap_or_else(|e| panic!("{e}"))?;
    let frames = *desc.image.rx_task_budget_frames().stated()?;
    let rest_us = *desc.image.rx_task_budget_rest_us().stated()?;
    Some((frames, rest_us))
}

/// Issue 1713 -- the liveliness pool, completed from the declared facts the
/// way [`resolve_queryable_default`] completes the queryable table.
///
/// Every token this session declares (`shim/session.rs`): the session's own
/// node, one per node NAME, and one per publisher, subscriber, service server
/// and service client. The parameter and lifecycle families are servers and a
/// publisher like any other, so an image carrying them on two nodes needs
/// 6 x 2 + 5 + 1 tokens before its application declares anything -- and the
/// pool was a flat 16 on every road but Zephyr's, which is how
/// `linux_rust_qos` lost eight of its parameter services to `Full`.
fn resolve_liveliness_default() -> usize {
    // The same three inputs, watched the same way, as the queryable table;
    // `from_build_env` emits the descriptor's own rerun edge.
    let infra = described_infra_families();
    let desc = nros_sizing_descriptor::from_build_env().unwrap_or_else(|e| panic!("{e}"));
    let nodes = desc
        .as_ref()
        .and_then(|d| d.image.model_nodes().stated().map(usize::to_string));
    let entities = desc
        .as_ref()
        .and_then(|d| d.image.entity_liveliness_tokens().stated().copied());
    let components = desc
        .as_ref()
        .and_then(|d| d.image.node_count().stated().copied());
    liveliness_default_from(
        entities,
        components,
        infra.as_deref(),
        nodes.as_deref(),
        target_os_is_hosted(std::env::var("CARGO_CFG_TARGET_OS").as_deref().ok()),
    )
}

/// [`resolve_liveliness_default`]'s rule, with the environment lifted out.
///
/// * `entities` -- `[image] entity_liveliness_tokens`, the application's
///   entities. Absent: [`UNDECLARED_LIVELINESS`], the old whole-pool default,
///   so this can only GROW a pool nothing described.
/// * `components` -- `[image] node_count`, one node per component.
/// * `infra` / `nodes` -- the `NROS_DECLARED_*` facts, read by the SAME
///   parsers the queryable table uses, so the two pools cannot disagree about
///   which families an image carries or on how many nodes.
///
/// Nothing declared at all keeps [`UNDECLARED_LIVELINESS`] exactly on an
/// embedded target: no fact, no claim, the historical pool. A HOSTED target
/// that declares nothing assumes the runtime's own families present, exactly
/// as its queryable table does (issue 2482): the same rule, priced through the
/// same terms, with nothing stated.
fn liveliness_default_from(
    entities: Option<usize>,
    components: Option<usize>,
    infra: Option<&str>,
    nodes: Option<&str>,
    hosted: bool,
) -> usize {
    let infra = stated(infra);
    // Issue 2482 -- archived issue 1713 kept the flat 16 for an undeclared
    // image, which held while every hosted image with a parameter family
    // reached here with its families stated. An owned entry (its own `main`, no
    // launch) has no model and stated nothing, so a two-node parameter image
    // got 16 tokens against the 17 it declares and its seventeenth service had
    // no graph token. The queryable table had answered this case since
    // phase-392 W5 (hosted 32, infrastructure assumed present); this is the
    // same answer for the liveliness pool, from the same terms.
    let undeclared = if hosted {
        liveliness_with_runtime(None, components, None, None)
    } else {
        UNDECLARED_LIVELINESS
    };
    if entities.is_none() && infra.is_none() {
        return undeclared;
    }
    let derived = liveliness_with_runtime(entities, components, infra, nodes);
    // The families are stated but the node count is not: the per-node term
    // priced one node, so never below the undeclared budget.
    if per_node_term_is_unknown(infra, nodes) {
        derived.max(undeclared)
    } else {
        derived
    }
}

/// [`liveliness_default_from`]'s arithmetic: the session's node, a token per
/// node NAME, the runtime families' servers and publishers, and the
/// application's entities (or [`UNDECLARED_LIVELINESS`] for them). An absent
/// `infra` prices every family present.
fn liveliness_with_runtime(
    entities: Option<usize>,
    components: Option<usize>,
    infra: Option<&str>,
    nodes: Option<&str>,
) -> usize {
    // Undeclared infrastructure is assumed PRESENT, as for the queryable
    // table: a short liveliness pool is a silent graph outage (issue 0283),
    // an over-long one is a few bytes a slot.
    // The SHARED parser, so this pool and the queryable table cannot read one
    // `infra_families` tag two ways.
    let Families {
        param,
        lifecycle,
        rosout,
        clock,
    } = declared_families(infra).unwrap_or(Families::ALL);
    // One token per node NAME: the larger of the components and the model's
    // nodes (the parameter family is per node), plus the executor's when the
    // lifecycle family registers under it. Errs high by one where the
    // executor shares a component's name -- the inventory's rule.
    let nodes_here = components.unwrap_or(1).max(declared_nodes(nodes));
    let node_names = nodes_here + usize::from(lifecycle);
    // Issue 2553 -- one `transition_event` per state machine.
    let machines = if lifecycle {
        nros_sizing_descriptor::infra::lifecycle_machines(
            infra,
            described_lifecycle_nodes().as_deref(),
        )
    } else {
        0
    };
    let runtime = infra_queryables(infra, nodes)
        + LIFECYCLE_SERVICE_PUBLISHERS * machines
        // Issue 2493 -- each node's `/parameter_events` writer's token.
        + if param {
            PARAM_EVENT_PUBLISHERS * nodes_here
        } else {
            0
        }
        // phase-556 W13 -- each node's `/rosout` writer's token.
        + if rosout {
            ROSOUT_PUBLISHERS * nodes_here
        } else {
            0
        }
        // phase-556 W11 -- the executor's `/clock` subscription's token,
        // reserved whenever the family is on (`use_sim_time` can go true at
        // runtime, and the subscription is created then).
        + if clock { CLOCK_SUBSCRIPTIONS } else { 0 };
    PRIMARY_NODE_LIVELINESS_TOKENS
        + node_names
        + runtime
        + entities.unwrap_or(UNDECLARED_LIVELINESS)
}

/// The rule, with the environment lifted out so it can be tested.
///
/// A build script reading env directly is untestable in-process (env is
/// global), which is how a sizing rule ends up verified by reading.
fn queryable_default_from(
    declared: Option<&str>,
    infra: Option<&str>,
    nodes: Option<&str>,
    transient_local_publishers: usize,
    hosted: bool,
) -> usize {
    // Issue 1429 — `stated` at the boundary. An empty carrier reaching the
    // `Some` arm below panicked on an empty ~~`NROS_DECLARED_SERVICE_SERVERS`~~
    // ("is not a count"), which is the sibling of the panic that took the C/C++ templates
    // down and differs only in which road happened to abstain.
    let (declared, infra) = (stated(declared), stated(infra));
    let app = match declared {
        Some(v) => match v.trim().parse::<usize>() {
            Ok(n) => n,
            // A malformed declaration must not silently become "undeclared":
            // that is the `.max(1)` shape issue 0827 measured, where a value
            // reads as applied and is not.
            // phase-392 W5
            Err(_) => panic!(
                "the declared service-server count {v:?} is not a count. It is the \
                 number of service servers the entry declares, from the sizing \
                 descriptor's `[image] service_server_queryables`."
            ),
        },
        // phase-392 W5.b1 — the model answered the INFRASTRUCTURE half and not
        // the application half, which is the normal case and not a broken
        // channel: `ros-launch-manifest` models service wiring, but the
        // resolver only emits it when the launch inputs describe endpoints,
        // and a plain `<node>` element does not — wiring comes from an AUTHORED
        // `<stem>.contract.yaml` beside the launch file (issue 0973). Measured
        // 2026-09-06: 109 of the tree's 114 resolvable models are that shape,
        // the other 5 having a contract. `nros ws entity-facts` therefore ABSTAINS
        // rather than reporting a zero it cannot support — reporting 0 for a
        // node called `add_server` would size the table to the infrastructure
        // alone and exhaust it at registration.
        //
        // So: keep the app headroom, but stop paying for infrastructure the
        // image demonstrably does not carry. On a native talker that is 32 -> 8
        // slots, which is most of the pool.
        None if infra.is_some() => UNDECLARED_HEADROOM,
        // Nothing was delivered at all — no model, no cmake seam, a bare
        // `cargo build`. The historical budgets, unchanged. W5.f retires both
        // once every image declares; that needs the hand-written-`main`
        // question settled first (phase-392 W5, Open).
        None => return undeclared_queryables(hosted),
    };

    let per_node_unknown = per_node_term_is_unknown(infra, nodes);
    let infra = infra_zenoh_queryables(infra, nodes);

    // A table of zero would make every service-server registration fail, so an
    // entry declaring none still gets one slot rather than a pool nothing can
    // index.
    let derived = core::cmp::max(app + infra + transient_local_publishers, 1);
    // Issue 2482 -- the families are stated and the node count is not (an
    // owned entry creates its nodes in its own code), so the per-node term
    // above priced ONE node. Never below what the same image would get had it
    // stated nothing.
    if per_node_unknown {
        derived.max(undeclared_queryables(hosted))
    } else {
        derived
    }
}

/// The queryable table of a build that states nothing about its services.
fn undeclared_queryables(hosted: bool) -> usize {
    if hosted {
        HOSTED_UNDECLARED_QUERYABLES
    } else {
        UNDECLARED_HEADROOM
    }
}

#[cfg(test)]
mod queryable_default_tests {
    use super::*;

    /// phase-392 W5.f — the floor is DERIVED, and it is not the default.
    #[test]
    fn the_floor_counts_only_what_is_provably_claimed() {
        // Undeclared: nothing is known, so nothing is provable.
        assert_eq!(queryable_floor_from(None, None, None, 0), 0);
        // Infrastructure declared absent: an image that declares nothing still
        // needs nothing, even though its BUDGET is 8.
        assert_eq!(queryable_floor_from(None, Some("none"), None, 0), 0);
        assert_eq!(queryable_default_from(None, Some("none"), None, 0, true), 8);
        // Both service families: seven slots claimed at boot (six parameter
        // services and one shared lifecycle queryable, phase-554 W4). Issue 0460
        // discovered eleven at runtime against a table of 8, before the share.
        assert_eq!(
            queryable_floor_from(None, Some("param+lifecycle"), None, 0),
            PARAM_SERVICE_QUERYABLES + ZENOH_LIFECYCLE_QUERYABLES
        );
        // A declared application count is provable too — it is what the model
        // says the image will create.
        assert_eq!(
            queryable_floor_from(Some("2"), Some("lifecycle"), None, 0),
            3
        );
    }

    /// Issue 1655 -- the descriptor's application count is taken only beside
    /// a STATED infrastructure term. The Zephyr west road names a descriptor
    /// and carries neither carrier; taking the count there made the floor
    /// "app + every runtime service" (the absent-infra reading) and refused a
    /// talker at 1 slot against 12. Measured red before the pairing rule.
    #[test]
    fn the_descriptor_app_count_needs_the_infra_term_beside_it() {
        // cmake / leaf road: infra stated -> the descriptor answers.
        assert_eq!(
            app_count_from(Some("none"), || Some(4)).as_deref(),
            Some("4")
        );
        // ...and nothing where the descriptor has nothing (issue 1649: no
        // carrier is left to fall back on).
        assert_eq!(app_count_from(Some("none"), || None).as_deref(), None);
        // West road: no infra fact -> NO app count, so the floor stays the
        // undeclared 0 it always was there.
        let app = app_count_from(None, || Some(0));
        assert_eq!(app, None);
        assert_eq!(queryable_floor_from(app.as_deref(), None, None, 1), 0);
        // The value that refused the image, for the record: the descriptor's
        // 0 beside an absent infra term floors at every runtime service.
        assert!(queryable_floor_from(Some("0"), None, None, 1) > 1);
    }

    fn sizing(declared: Option<&str>, infra: Option<&str>) -> QueryableSizing {
        sizing_for(declared, infra, None)
    }

    fn sizing_for(
        declared: Option<&str>,
        infra: Option<&str>,
        nodes: Option<&str>,
    ) -> QueryableSizing {
        sizing_for_tl(declared, infra, nodes, 0)
    }

    /// phase-455 W5 — [`sizing_for`] with the transient-local publisher term,
    /// which is the one input that does not arrive as an env string.
    fn sizing_for_tl(
        declared: Option<&str>,
        infra: Option<&str>,
        nodes: Option<&str>,
        tl: usize,
    ) -> QueryableSizing {
        QueryableSizing {
            default: queryable_default_from(declared, infra, nodes, tl, true),
            floor: queryable_floor_from(declared, infra, nodes, tl),
            declared: declared.is_some() || infra.is_some(),
            lifecycle_attached_servers: 0,
            param_nodes: declared_nodes(nodes),
            transient_local_publishers: tl,
        }
    }

    /// phase-455 W5 / issue 1341 — **a transient-local publisher is a
    /// queryable, and the action-server fixture is the image that proved it.**
    ///
    /// `examples/linux/rust/action-server` declares three service servers and
    /// no infrastructure, so before this term it derived a table of 3 — exactly
    /// the three action services — and the `/status` publisher's cache
    /// queryable was the fourth. Measured on 2026-09-13: the image built clean
    /// and died at boot with `asked for TRANSIENT_LOCAL and its cache queryable
    /// could not be declared (Full)`, which is issue 0460's shape on a
    /// publisher instead of on a service server.
    ///
    /// The action server contributes its TL publisher through the
    /// `action_server` endpoint row rather than a publisher row, because
    /// nothing declares `<action>/_action/status`.
    #[test]
    fn a_transient_local_publisher_takes_a_queryable_slot() {
        let without = sizing_for_tl(Some("3"), Some("none"), None, 0);
        let with = sizing_for_tl(Some("3"), Some("none"), None, 1);
        assert_eq!(without.floor, 3, "three declared service servers");
        assert_eq!(
            with.floor, 4,
            "the transient-local publisher's cache queryable is a fourth slot"
        );
        assert_eq!(without.default, 3);
        assert_eq!(
            with.default, 4,
            "the BUDGET moves with the floor too, or the derived default itself \
             cannot boot the image"
        );
    }

    /// Issue 1429 — an EMPTY carrier is ABSENT, on every declared-fact reader.
    ///
    /// The carrier is three-valued and an empty string is none of the three, so
    /// it used to reach the arm that demands a count and panic the build:
    ///
    /// ```text
    /// NROS_DECLARED_TL_PUBLISHERS="" is neither a count nor `refused`.
    /// ```
    ///
    /// That killed `check-template-copy-out` on `main` — the three C/C++
    /// workspace templates, which is every template a user copies out that
    /// builds a workspace. It is ABSENT rather than malformed because a blank
    /// variable carries no claim: there is nothing to tell apart from "nobody
    /// said", and `0` — the legitimate answer this could be confused with — has
    /// its own spelling, asserted right below.
    ///
    /// Whitespace counts as empty for the same reason a count is `trim`ed: a
    /// carrier composed by a shell or a cmake list can pick one up, and the
    /// value is still nothing.
    #[test]
    fn an_empty_declared_carrier_states_nothing_and_is_not_a_build_failure() {
        // (The transient-local carrier this test opened on retired with issue
        // 1649.) The node carrier has the same panic on the same road:
        // ~~`NROS_ENTITY_NODES_MAX`~~ was emitted through the identical cmake idiom.
        assert_eq!(
            declared_nodes(Some("")),
            declared_nodes(None),
            "an empty node carrier must read exactly as an absent one"
        );
        assert_eq!(declared_nodes(Some("\t")), declared_nodes(None));
        // And the whole sizing rule stays computable with every carrier blank,
        // which is the state the failing configure actually delivered.
        assert_eq!(
            queryable_default_from(Some(""), Some(""), Some(""), 0, true),
            queryable_default_from(None, None, None, 0, true),
            "a configure that emits four valueless carriers sizes as an \
             undeclared image, not as a build failure"
        );
    }

    /// The refusal has to reach the reader through this term as well, or
    /// someone who set the knob from a service-server count gets no explanation
    /// for the difference.
    #[test]
    #[should_panic(expected = "TRANSIENT_LOCAL PUBLISHERS")]
    fn a_knob_below_the_transient_local_term_is_refused_and_says_so() {
        check_queryable_override(3, &sizing_for_tl(Some("3"), Some("none"), None, 1));
    }

    /// phase-426 W3 — the parameter family is PER NODE, so the floor is too.
    #[test]
    fn the_parameter_family_costs_six_slots_per_node() {
        // One node: the number issue 0460 discovered at runtime, unchanged.
        assert_eq!(
            queryable_floor_from(None, Some("param+lifecycle"), Some("1"), 0),
            PARAM_SERVICE_QUERYABLES + ZENOH_LIFECYCLE_QUERYABLES
        );
        // Undeclared node count IS one — an image nobody described keeps the
        // pool it had.
        assert_eq!(
            queryable_floor_from(None, Some("param+lifecycle"), None, 0),
            queryable_floor_from(None, Some("param+lifecycle"), Some("1"), 0)
        );
        // Three nodes: 18 for the parameter services plus the executor's five
        // lifecycle services. The lifecycle family does NOT multiply — it is
        // still one set on the executor.
        assert_eq!(
            queryable_floor_from(None, Some("param+lifecycle"), Some("3"), 0),
            3 * PARAM_SERVICE_QUERYABLES + ZENOH_LIFECYCLE_QUERYABLES
        );
        assert_eq!(
            queryable_floor_from(None, Some("lifecycle"), Some("3"), 0),
            ZENOH_LIFECYCLE_QUERYABLES,
            "an image with no parameter services pays nothing for its nodes"
        );
        assert_eq!(
            queryable_floor_from(Some("0"), Some("param"), Some("2"), 0),
            12
        );
    }

    /// phase-426 W3's second acceptance criterion, at the layer that enforces
    /// it: a three-node image on the Zephyr Kconfig default of 8 fails the
    /// BUILD, and the message names the knob.
    #[test]
    #[should_panic(expected = "CONFIG_NROS_ENTITY_MAX_QUERYABLES")]
    fn a_three_node_image_on_the_default_table_is_refused_at_build_time() {
        check_queryable_override(8, &sizing_for(None, Some("param"), Some("3")));
    }

    /// The same image at its derived floor builds. Tight, not wrong.
    #[test]
    fn a_three_node_image_at_its_floor_is_accepted() {
        check_queryable_override(18, &sizing_for(None, Some("param"), Some("3")));
    }

    /// A TWO-node image is already over the default of 8 — which is the whole
    /// reason the ceiling had to become a build question rather than a boot
    /// one.
    #[test]
    #[should_panic(expected = "DERIVED floor")]
    fn even_two_nodes_do_not_fit_the_default_table() {
        check_queryable_override(8, &sizing_for(None, Some("param"), Some("2")));
    }

    #[test]
    #[should_panic(expected = "node count")]
    fn a_malformed_node_count_is_not_silently_one() {
        declared_nodes(Some("several"));
    }

    #[test]
    #[should_panic(expected = "below this image's DERIVED floor")]
    fn an_override_under_the_derived_floor_is_refused() {
        // An entry carrying both service families claims seven at boot (six
        // parameter services, one shared lifecycle queryable); six is issue
        // 0460's build, caught at build time instead of at boot.
        check_queryable_override(6, &sizing(None, Some("param+lifecycle")));
    }

    #[test]
    fn an_override_at_the_floor_is_accepted() {
        // Exactly enough to boot. It is tight, not wrong.
        check_queryable_override(7, &sizing(None, Some("param+lifecycle")));
    }

    #[test]
    fn an_override_under_the_budget_is_only_reported() {
        // 12 against a budgeted 15, of which 7 is provable and 8 is headroom
        // for an application count no model here supplies. Refusing this would
        // be refusing a build for being under a guess.
        check_queryable_override(12, &sizing(None, Some("param+lifecycle")));
    }

    #[test]
    fn an_undeclared_image_is_not_checked_at_all() {
        // Nothing was declared, so nothing is known — the historical budgets
        // apply and any override is the caller's business, exactly as before.
        check_queryable_override(1, &sizing(None, None));
    }

    /// phase-392 W5.b1 — the half the model CAN answer, on its own.
    ///
    /// This is the shape every resolved model in the tree produces: the
    /// infrastructure flags are known (they are `execution.features`), the
    /// application's own service-server count is not (no resolver here emits
    /// layer-1 wiring). The app term stays a labelled headroom constant; the
    /// infrastructure term becomes exact.
    #[test]
    fn infra_declared_without_an_app_count_still_drops_the_hosted_guess() {
        // A native talker: no parameter services, no lifecycle. 32 -> 8.
        assert_eq!(
            queryable_default_from(None, Some("none"), None, 0, true),
            UNDECLARED_HEADROOM
        );
        // An image that carries both: the headroom PLUS what they cost.
        assert_eq!(
            queryable_default_from(None, Some("param+lifecycle"), Some("1"), 0, true),
            UNDECLARED_HEADROOM + PARAM_SERVICE_QUERYABLES + ZENOH_LIFECYCLE_QUERYABLES
        );
        // And it is the same number on an embedded target: the hosted/embedded
        // sniff decides nothing once the declaration arrives.
        assert_eq!(
            queryable_default_from(None, Some("none"), None, 0, false),
            queryable_default_from(None, Some("none"), None, 0, true)
        );
    }

    /// An unknown infrastructure spelling is a BROKEN CHANNEL, not an unknown
    /// feature — the descriptor's `InfraFamilies` vocabulary holds the
    /// family subsets and refuses any other spelling at parse.
    #[test]
    #[should_panic(expected = "infra_families")]
    fn an_unknown_infra_spelling_panics_even_without_an_app_count() {
        queryable_default_from(None, Some("safety"), None, 0, true);
    }

    /// Issue 2482 -- the owned-entry road states the families and refuses the
    /// node count. The per-node term then priced one node, so the table is
    /// never below the budget the same image gets stating nothing.
    #[test]
    fn a_stated_param_family_with_an_unknown_node_count_keeps_the_undeclared_budget() {
        let two_nodes = 2 * PARAM_SERVICE_QUERYABLES;
        let hosted = queryable_default_from(None, Some("param"), None, 0, true);
        assert_eq!(hosted, queryable_default_from(None, None, None, 0, true));
        assert!(hosted >= two_nodes + UNDECLARED_HEADROOM);
        // Embedded keeps its derivation: the undeclared budget is smaller.
        assert_eq!(
            queryable_default_from(None, Some("param"), None, 0, false),
            UNDECLARED_HEADROOM + PARAM_SERVICE_QUERYABLES
        );
        // Lifecycle alone has no per-node term, so nothing is guessed.
        assert_eq!(
            queryable_default_from(None, Some("lifecycle"), None, 0, true),
            UNDECLARED_HEADROOM + ZENOH_LIFECYCLE_QUERYABLES
        );
    }

    #[test]
    fn undeclared_keeps_the_historical_budgets() {
        assert_eq!(queryable_default_from(None, None, None, 0, true), 32);
        assert_eq!(
            queryable_default_from(None, None, None, 0, false),
            UNDECLARED_HEADROOM
        );
    }

    #[test]
    fn a_declaration_beats_the_hosted_guess() {
        // The talker case: no services, no infrastructure. Measured at 4,504
        // bytes of SERVICE_BUFFERS against 144,128 for the guess.
        assert_eq!(
            queryable_default_from(Some("0"), Some("none"), None, 0, true),
            1
        );
    }

    #[test]
    fn infrastructure_is_added_here_not_by_the_declarer() {
        // Issue 0460: codegen sees the user's entities and never the runtime's.
        assert_eq!(
            queryable_default_from(Some("0"), Some("param+lifecycle"), Some("1"), 0, true),
            7
        );
        assert_eq!(
            queryable_default_from(Some("2"), Some("param+lifecycle"), Some("1"), 0, true),
            9
        );
        assert_eq!(
            queryable_default_from(Some("2"), Some("param"), Some("1"), 0, true),
            8
        );
        assert_eq!(
            queryable_default_from(Some("2"), Some("lifecycle"), None, 0, true),
            3
        );
    }

    #[test]
    fn unknown_infrastructure_is_assumed_present() {
        // Over-reserving wastes RAM; under-reserving fails at boot.
        assert_eq!(queryable_default_from(Some("0"), None, None, 0, true), 7);
    }

    #[test]
    fn the_hosted_split_stops_mattering_once_declared() {
        assert_eq!(
            queryable_default_from(Some("3"), Some("none"), None, 0, true),
            queryable_default_from(Some("3"), Some("none"), None, 0, false)
        );
    }

    #[test]
    #[should_panic(expected = "is not a count")]
    fn a_malformed_count_is_not_silently_undeclared() {
        queryable_default_from(Some("lots"), Some("none"), None, 0, true);
    }

    #[test]
    #[should_panic(expected = "is not one of")]
    fn an_unknown_infrastructure_spelling_is_refused() {
        queryable_default_from(Some("0"), Some("params"), None, 0, true);
    }
}

/// Issue 1713 -- the liveliness pool, completed from the declared facts.
#[cfg(test)]
mod liveliness_default_tests {
    use super::*;

    /// The tokens `linux_rust_qos` declares, counted in the issue from the
    /// shim's creation calls: the session's node, two node names, three
    /// application endpoints, the parameter family on both nodes, the
    /// lifecycle family's five servers and its `transition_event` publisher,
    /// and (issues 2023, 2493) each node's `/parameter_events` writer.
    const NATIVE_RUST_QOS_TOKENS: usize = 1 + 2 + 3 + 6 * 2 + 5 + 1 + 2;

    #[test]
    fn a_param_and_lifecycle_image_on_two_nodes_is_not_short() {
        // The facts that image's sidecar carries; it names no descriptor
        // (its bringup has no contract), so the application half is the
        // undeclared budget.
        let got = liveliness_default_from(None, None, Some("param+lifecycle"), Some("2"), false);
        assert!(
            got >= NATIVE_RUST_QOS_TOKENS,
            "derived {got} tokens for an image that declares {NATIVE_RUST_QOS_TOKENS}"
        );
    }

    /// The negative control: the same image with NO facts on an EMBEDDED
    /// target is the old flat default, and the same assertion rejects it -- which is the eight
    /// `declare failed (Full)` lines the issue measured.
    #[test]
    fn negative_control_the_undeclared_default_is_short_for_that_image() {
        let got = liveliness_default_from(None, None, None, None, false);
        assert_eq!(got, UNDECLARED_LIVELINESS);
        assert!(got < NATIVE_RUST_QOS_TOKENS);
        assert_eq!(
            NATIVE_RUST_QOS_TOKENS - got,
            8 + 2 * PARAM_EVENT_PUBLISHERS,
            "the issue's eight lost services, plus each node's /parameter_events writer"
        );
    }

    /// With a descriptor the count is EXACT, not a budget: the same image
    /// described down to its three endpoints derives its 25 tokens plus the
    /// one the lifecycle node name errs high by when it shares a component's.
    #[test]
    fn a_described_image_is_counted_exactly() {
        let got =
            liveliness_default_from(Some(3), Some(2), Some("param+lifecycle"), Some("2"), false);
        assert_eq!(got, NATIVE_RUST_QOS_TOKENS + 1);
    }

    #[test]
    fn each_family_costs_its_own_tokens() {
        let base = liveliness_default_from(Some(2), Some(1), Some("none"), Some("1"), false);
        assert_eq!(
            base,
            1 + 1 + 2,
            "session node + one node name + two entities"
        );
        let param = liveliness_default_from(Some(2), Some(1), Some("param"), Some("1"), false);
        // six servers and one `/parameter_events` writer per node.
        assert_eq!(
            param - base,
            PARAM_SERVICE_QUERYABLES + PARAM_EVENT_PUBLISHERS
        );
        let lc = liveliness_default_from(Some(2), Some(1), Some("lifecycle"), Some("1"), false);
        // five servers, the `transition_event` publisher, the executor's node.
        assert_eq!(
            lc - base,
            LIFECYCLE_SERVICE_QUERYABLES + LIFECYCLE_SERVICE_PUBLISHERS + 1
        );
        // The parameter family is per NODE.
        let two = liveliness_default_from(Some(2), Some(2), Some("param"), Some("2"), false);
        assert_eq!(
            two - param,
            1 + PARAM_SERVICE_QUERYABLES + PARAM_EVENT_PUBLISHERS
        );
        // phase-556 W13 -- `/rosout`: one writer's token per node, no server,
        // no node name.
        let rosout = liveliness_default_from(Some(2), Some(1), Some("rosout"), Some("1"), false);
        assert_eq!(rosout - base, ROSOUT_PUBLISHERS);
        let stock =
            liveliness_default_from(Some(2), Some(1), Some("param+rosout"), Some("1"), false);
        assert_eq!(stock - param, ROSOUT_PUBLISHERS);
        let two_bare = liveliness_default_from(Some(2), Some(2), Some("none"), Some("2"), false);
        let two_rosout =
            liveliness_default_from(Some(2), Some(2), Some("rosout"), Some("2"), false);
        assert_eq!(two_rosout - two_bare, 2 * ROSOUT_PUBLISHERS);
        // phase-556 W11 -- `/clock`: one subscription's token per EXECUTOR,
        // however many nodes, no server, no node name.
        let clock = liveliness_default_from(Some(2), Some(1), Some("clock"), Some("1"), false);
        assert_eq!(clock - base, CLOCK_SUBSCRIPTIONS);
        let two_clock = liveliness_default_from(Some(2), Some(2), Some("clock"), Some("2"), false);
        assert_eq!(two_clock - two_bare, CLOCK_SUBSCRIPTIONS);
    }

    #[test]
    fn undeclared_infrastructure_is_assumed_present() {
        assert_eq!(
            liveliness_default_from(Some(2), Some(1), None, None, false),
            liveliness_default_from(
                Some(2),
                Some(1),
                Some("param+lifecycle+rosout+clock"),
                Some("1"),
                false
            )
        );
    }

    #[test]
    fn a_fact_never_shrinks_an_undescribed_pool() {
        assert!(
            liveliness_default_from(None, None, Some("none"), Some("1"), false)
                >= UNDECLARED_LIVELINESS
        );
    }

    /// Issue 2482 -- the tokens a two-node owned image declares
    /// (`param-two-node-talker`): the session's node, two node names, a
    /// publisher on each, the parameter family on both nodes and each node's
    /// `/parameter_events` writer (issue 2493).
    const TWO_NODE_PARAM_TOKENS: usize = 1 + 2 + 2 + 6 * 2 + 2 * PARAM_EVENT_PUBLISHERS;

    /// Issue 2482 -- a HOSTED image that states nothing (an owned entry with
    /// no model) prices the runtime's families present, as its queryable
    /// table does. The flat 16 lost `/beta`'s seventeenth token.
    #[test]
    fn a_hosted_undeclared_image_prices_the_runtime_families() {
        let got = liveliness_default_from(None, None, None, None, true);
        assert!(
            got >= TWO_NODE_PARAM_TOKENS,
            "derived {got} tokens for an image that declares {TWO_NODE_PARAM_TOKENS}"
        );
        // The same terms as a stated image with every family, nothing less.
        assert_eq!(
            got,
            liveliness_default_from(
                None,
                None,
                Some("param+lifecycle+rosout+clock"),
                Some("1"),
                true
            )
        );
        // Negative control: the embedded budget is still the flat pool, and it
        // is exactly what was short.
        let embedded = liveliness_default_from(None, None, None, None, false);
        assert_eq!(embedded, UNDECLARED_LIVELINESS);
        assert!(embedded < TWO_NODE_PARAM_TOKENS);
    }

    /// Issue 2482 -- the owned-entry descriptor states `infra_families` and
    /// refuses `model_nodes`; the per-node term then priced one node, so the
    /// pool is never below the undeclared budget.
    #[test]
    fn a_stated_family_with_an_unknown_node_count_is_never_below_undeclared() {
        let hosted = liveliness_default_from(None, None, Some("param"), None, true);
        assert!(hosted >= liveliness_default_from(None, None, None, None, true));
        assert!(hosted >= TWO_NODE_PARAM_TOKENS);
        // A stated count is exact again: no undeclared floor.
        let counted = liveliness_default_from(Some(2), Some(2), Some("param"), Some("2"), true);
        assert_eq!(counted, TWO_NODE_PARAM_TOKENS);
    }
}

fn shim_config_from_env() -> ShimConfig {
    // issue 0406 — these tables are STATIC arrays in the C shim, so every slot
    // costs RAM whether or not it is used. 8 is an embedded budget, and it was
    // applied to hosted targets too, where the same RAM argument does not hold.
    //
    // A service server IS a queryable, and the runtime registers its own
    // before the application declares anything — so on a hosted target the
    // 8-slot table overflowed at boot and every entry in
    // `examples/workspaces/features` died with a bare
    // `Transport(ServiceServerCreationFailed)`.
    //
    // Hosted targets get headroom; everything [`target_os_is_hosted`] calls
    // embedded keeps the embedded budget exactly as before. That predicate is
    // NOT `target_os != "none"` — issue 1028 measured that spelling handing
    // NuttX the 32-slot Linux budget. Override with the env var on either side.
    //
    // issue 0827 — this comment used to say "(6)" and "(6)" and "needs
    // twelve". Lifecycle is FIVE, so it is eleven, and "twelve" propagated
    // from here into other prose. The counts are now
    // `nros_node::parameter_services::PARAM_SERVICE_QUERYABLES` and
    // `nros_node::lifecycle_services::LIFECYCLE_SERVICE_QUERYABLES`, beside
    // the code that creates them. This crate cannot READ them — a build script
    // sees neither another crate's constants nor its features — which is
    // exactly why `32` below is a guess rather than a derivation, and why it
    // costs a hosted image 144,128 bytes of service buffers whether or not it
    // has a single service. Replacing the guess needs the declaration to reach
    // here from the resolved model; see issue 0827.
    let sizing = resolve_queryable_default();
    let max_queryables = env_usize("NROS_ZENOH_MAX_QUERYABLES", sizing.default);
    check_queryable_override(max_queryables, &sizing);
    ShimConfig {
        // issue 1199 — the DECLARED road supplies the default when cmake
        // derived one. FLOORED HERE and not at the producer: these two size
        // fixed C arrays in `zpico.c`, where zero is not a smaller pool but a
        // `#error` (issue 1015), while the same derived counts reach pools
        // where zero IS the answer and is worth 33,296 bytes a slot (issue
        // 1033). The derivation publishes DEMAND; the floor belongs to the
        // consumer that names the knob, and on this road that is here. A named
        // `ZPICO_MAX_*` still outranks both.
        //
        // Issue 1655 -- the descriptor's `[image] publisher_count` /
        // `subscriber_count`: the same `derive`, on every road that names a
        // descriptor. Their `NROS_DECLARED_*` carriers RETIRED onto these
        // fields (issue 1649). Floored as the carriers were.
        max_publishers: env_usize(
            "NROS_ZENOH_MAX_PUBLISHERS",
            described_floored(nros_sizing_descriptor::Image::publisher_count).unwrap_or(8),
        ),
        max_subscribers: env_usize(
            "NROS_ZENOH_MAX_SUBSCRIBERS",
            described_floored(nros_sizing_descriptor::Image::subscriber_count).unwrap_or(8),
        ),
        max_queryables,
        queryable_table_declared: sizing.declared,
        lifecycle_attached_servers: sizing.lifecycle_attached_servers,
        // Issue 1713 -- DERIVED from the declared facts, like the queryable
        // table above; it was a flat 16 that two nodes' parameter services
        // alone (12) all but filled. A named knob still wins, as everywhere.
        max_liveliness: env_usize("NROS_ZENOH_MAX_LIVELINESS", resolve_liveliness_default()),
        // phase-412 — the graph cache, which had NO cargo-lane producer at all.
        // Default matches the C `#ifndef` fallback exactly: the two must agree,
        // because a build that goes through cargo now states the number and one
        // that does not still falls through to the literal in `zpico.c`.
        graph_cache_size: resolve_graph_cache_size(),
        // The BUILTIN; `resolve_graph_discovery` overwrites it once the link
        // policy is applied (search `shim_config.graph_discovery =`), because
        // the derived rung needs the FINAL link set, which is not known here.
        graph_discovery: true,
        // The BUILTIN, overwritten from the link set like `graph_discovery`.
        point_to_point_peer: false,
        matched_only_wire: false,
        max_pending_gets: env_usize("NROS_ZENOH_MAX_PENDING_GETS", 4),
        max_sessions: env_usize("NROS_ZENOH_MAX_SESSIONS", 1),
        // phase-400 W6 — BUILTINS, like the tx pair below: these five are
        // ladder knobs now, and `resolve_wire` overwrites them where the rungs
        // are known (search `shim_config.get_reply_buf_size =`). Reading the
        // environment twice is what `check-knob-single-reader` forbids.
        get_reply_buf_size: 4096,
        get_poll_interval_ms: 10,
        // phase-400 W8 — the BUILTINS, not a second env read. These two are
        // ladder knobs, and the resolved values overwrite them below (search
        // `shim_config.tx_batch =`), so reading the environment here was dead
        // work that only looked authoritative. It is exactly the second reader
        // `check-knob-single-reader` forbids: harmless while the overwrite
        // stays put, a silent disagreement the moment it moves.
        tx_batch: platform_config::BUILTIN_TX_BATCH,
        tx_batch_flush_ms: platform_config::BUILTIN_TX_FLUSH_MS as usize,
        // Defaults MIRROR the `#define` fallbacks in
        // `zpico-sys/c/zpico/zpico.c` (16 / 16). A different number here would
        // not be a tuning choice, it would be the two lanes disagreeing.
        read_task_priority: env_usize("NROS_ZENOH_READ_PRIORITY", 16),
    }
}

/// Read buffer config from environment variables with platform-appropriate defaults.
fn zenoh_buffer_config_from_env(posix: bool) -> ZenohBufferConfig {
    // Phase 204.7 — `NROS_LINK_IP=0` (a serial-only node) gates the IP link
    // C off; rerun the build script when it changes.
    println!("cargo:rerun-if-env-changed=NROS_LINK_IP");
    // Issue 2096 / 2452 — the CAN / ISO-TP / custom knobs `LinkFeatures::from_env` reads
    // (`nros_board_build::policy::LINK_BUILD_KNOBS`, one row each).
    println!(
        "cargo:rerun-if-env-changed={}",
        nros_board_build::policy::LINK_CAN_KNOB
    );
    println!(
        "cargo:rerun-if-env-changed={}",
        nros_board_build::policy::LINK_ISOTP_KNOB
    );
    println!(
        "cargo:rerun-if-env-changed={}",
        nros_board_build::policy::LINK_CUSTOM_KNOB
    );
    let link = LinkFeatures::from_env();
    let (default_frag, default_batch_uni, default_batch_multi) = if posix {
        (65535, 65535, 8192)
    } else if link.serial {
        (2048, 1500, 1024)
    } else {
        (2048, 1024, 1024)
    };

    ZenohBufferConfig {
        // phase-400 W6 — the computed per-platform BUILTINS. `resolve_wire`
        // takes them as its `defaults` and applies the rungs above them, so the
        // transport still picks the starting number and a descriptor can still
        // override it.
        frag_max_size: default_frag,
        batch_unicast_size: default_batch_uni,
        batch_multicast_size: default_batch_multi,
        // Resolved by the wire ladder below, where a stated rung is visible.
        rx_task_budget: None,
    }
}

/// A knob's value as a STRING: explicit env, else Kconfig, else `None`.
///
/// The tx trio is resolved through a board-toml ladder that takes an
/// `Option<String>` per knob rather than a default, so it needs this shape
/// instead of [`env_usize`]. Same ladder, same precedence — and the same
/// pairing table, which since phase-468 W4 lives in `nros-zephyr-build` rather
/// than once per reading crate.
///
/// It is also `resolve_tx`'s general env front-end, so it is called with names
/// that are not knobs at all (`NROS_BOARD`, `NROS_BOARD_TOML`). `Knob` handles
/// those by deriving a `CONFIG_` key no `.config` declares, which is a miss.
///
/// phase-484 W8 — it answers for the name it is ASKED, never for a retired
/// spelling of the same row: `knob(name)` resolves the whole row (env, then
/// Kconfig), so asked for a retired spelling it would hand back the row's
/// Kconfig value, and `knob_env`'s retirement probe would read that as "the
/// retired spelling is set" and refuse a build nobody misconfigured. The
/// canonical read below still refuses a retired spelling that IS set, against
/// the real environment.
fn kconfig_fallback_str(name: &str) -> Option<String> {
    if nros_zephyr_build::retired_spelling_refusal(name).is_some() {
        return None;
    }
    nros_zephyr_build::knob(name).stated_str()
}

/// Issue 1655 / 1649 — a STATED `[image]` count off the descriptor this build
/// was named, floored for a C array.
///
/// `None` when no descriptor is named or the fact is not stated: "no answer",
/// never "zero". The distinction matters because zero is a legal derived DEMAND
/// -- it is the floor that makes it illegal as a SIZE here (the C arrays these
/// size `#error` at zero, issue 1015), and only here. The `NROS_DECLARED_*`
/// carriers this used to fall back to RETIRED onto the descriptor (issue 1649).
///
/// The floor is 1, the same constant `c_array_pool_floor` applies on the leaf
/// road (`leaf_entity_env.rs`), stated rather than shared because the two roads
/// floor at different boundaries: the sidecar writes the knob name itself and
/// must floor before writing, while this one is handed a demand to interpret.
fn described_floored(
    fact: fn(&nros_sizing_descriptor::Image) -> nros_sizing_descriptor::Fact<usize>,
) -> Option<usize> {
    let desc = nros_sizing_descriptor::from_build_env().unwrap_or_else(|e| panic!("{e}"))?;
    fact(&desc.image).stated().map(|v| (*v).max(1))
}

/// Bytes one cached liveliness keyexpr costs: the keyexpr plus its separator.
///
/// MEASURED, not modelled. `zpico.c` records it: "A ROS 2 liveliness keyexpr
/// runs ~140 bytes. Measured against a host running one stock `talker` plus the
/// ROS 2 daemon, the domain carried 222 tokens — ~31 KB". The cache stores them
/// NUL-separated with no index and no per-entry struct, so the only overhead
/// beyond the text is the one separator byte (`zpico_graph_set_apply`).
const GRAPH_KEYEXPR_BYTES: usize = 141;

/// The graph cache, sized from a CAPABILITY the operator states.
///
/// phase-412 — this knob is not derivable and never will be: the cache holds a
/// liveliness keyexpr for every entity of every node ON THE DOMAIN, remote
/// included, so no inventory of this image can answer it. The W2 table says so
/// and the census classifies it `sizing` for that reason.
///
/// What was still wrong is that the only way to state it was in BYTES, which is
/// not the thing an operator knows. They know roughly how many nodes and
/// endpoints share the domain. `NROS_ZENOH_GRAPH_MAX_ENTITIES` takes that count and
/// does the arithmetic; `ZPICO_GRAPH_CACHE_SIZE` still wins when someone wants
/// to name the bytes directly, so nothing that set it changes.
///
/// Shape follows `resolve_queryable_default` one function up — the tree's
/// existing precedent for a bound that is stated rather than derived. There is
/// no derived FLOOR here, and that is the honest difference: a queryable floor
/// is provable from the image's own declaration, and nothing about the peer
/// graph is.
///
/// UNDER-SIZING IS NOT A SMALLER CACHE. Overflow is counted, never truncated
/// (`zpico_graph_set_apply`), and a non-zero `dropped` makes `service_is_ready`
/// answer `Unsupported` — "cannot say" — which every caller reads as "keep
/// waiting". `for_each_entity` discards the count entirely, so `ros2 node list`
/// and the count verbs under-report with no signal at all. Being generous here
/// costs `.bss`; being short costs a hang and a wrong graph answer.
/// Bytes needed to cache `entities` liveliness keyexprs.
///
/// Pure, with the environment lifted out, so the arithmetic is testable without
/// a build — the shape the CLI's retired ~~`facts_from_model`~~ used.
///
/// Floored at one keyexpr: `zpico.c` refuses a cache under 1 byte with an
/// `#error` (issue 1015), and a stated 0 is a claim about the DOMAIN ("no other
/// entities"), never a request for a zero-length buffer. This image's own
/// entities are in that domain, so 0 is not reachable in practice anyway.
fn graph_cache_bytes_for(entities: usize) -> usize {
    entities
        .saturating_mul(GRAPH_KEYEXPR_BYTES)
        .max(GRAPH_KEYEXPR_BYTES)
}

fn resolve_graph_cache_size() -> usize {
    // Through `env_usize`, not a bare `env::var`: that helper is what consults
    // `$DOTCONFIG` for this knob's Kconfig symbol, so a Zephyr image gets
    // `CONFIG_NROS_ZENOH_GRAPH_MAX_ENTITIES` for free. Reading the environment
    // directly would have given the knob a Kconfig entry that reaches the C
    // lane and not this one — issue 0460's shape, and the exact defect this
    // phase keeps finding.
    //
    // 0 is the "not stated" spelling, matching the Kconfig default: a domain
    // with zero entities does not exist (this image's own are on it), so the
    // value is free to mean absence.
    let from_entities = match env_usize("NROS_ZENOH_GRAPH_MAX_ENTITIES", 0) {
        0 => None,
        n => Some(graph_cache_bytes_for(n)),
    };
    // The byte knob outranks the capability, and its default matches the C
    // `#ifndef` fallback exactly: a build that goes through cargo states the
    // number and one that does not falls through to the literal in `zpico.c`.
    // The two must agree or the same source compiles to two sizes.
    env_usize(
        "NROS_ZENOH_GRAPH_CACHE_BYTES",
        from_entities.unwrap_or(65536),
    )
}

/// D9 -- `ZPICO_GRAPH_DISCOVERY` over the ladder: the environment, then the
/// `.config` (`CONFIG_NROS_ZENOH_GRAPH_DISCOVERY`, through the pairing table),
/// then the value DERIVED from this build's links, then the builtin `1` the
/// C shim also defaults to.
///
/// The derived rung is the only one that can turn the cache off without anyone
/// asking, so it SAYS so, once per build script run: a graph query that answers
/// `Unsupported` on a board is a surprise unless the build told someone why.
fn resolve_graph_discovery(link: &LinkFeatures) -> bool {
    let stated = nros_zephyr_build::knob("NROS_ZENOH_GRAPH_DISCOVERY").stated();
    match stated {
        Some(v) => v != 0,
        None => {
            let derived = crate::graph_discovery_derived(link);
            if !derived {
                println!(
                    "cargo:warning=nros: NROS_ZENOH_GRAPH_DISCOVERY=0 DERIVED from this build's \
                     links (serial/CAN only, no IP link): no liveliness subscriber and no \
                     graph cache. Set NROS_ZENOH_GRAPH_DISCOVERY=1 to keep them."
                );
            }
            derived
        }
    }
}

/// Read a usize knob: explicit env var, else Zephyr Kconfig, else `default`.
///
/// phase-468 W4 — this used to consult a `KCONFIG_KNOBS` table held by THIS
/// crate and fall back to an env-only read for a knob with no row, which is
/// issue 1490's trap: a knob the file mentions, resolving nothing. The Kconfig
/// symbol belongs to the knob's row, and a knob with no Kconfig symbol at all
/// (`ZPICO_MAX_SESSIONS`, `ZPICO_BATCH_MULTICAST_SIZE`) simply misses a
/// derived key nothing declares.
///
/// phase-581 W7 (RFC-0140 D3) -- the zenoh pools are CARRIERS of the entity
/// demand (`entity.max_*`) and have no Kconfig symbol, so each reads the
/// stated demand below its own forwarded value ([`pool_floor`]).
fn env_usize(name: &str, default: usize) -> usize {
    let knob = nros_zephyr_build::knob(name);
    match pool_floor(name) {
        Some(floor) => knob.from_demand(floor).resolve(default),
        None => knob.resolve(default),
    }
}

/// The minimum of a zenoh pool this crate sizes from the entity demand, or
/// `None` for a knob that is no pool carrier.
///
/// The FLOOR belongs to the pool, never to the shared derivation (issues
/// 1015/1033): these four size fixed C arrays in `zpico.c`, where zero is not a
/// smaller pool but a `#error`, so a demand of 0 is a pool of 1. The pending
/// gets table is never derived; a stated 0 reaches `zpico.c`'s own
/// `#if ZPICO_MAX_PENDING_GETS < 1` refusal unchanged.
fn pool_floor(name: &str) -> Option<usize> {
    match name {
        "NROS_ZENOH_MAX_PUBLISHERS"
        | "NROS_ZENOH_MAX_SUBSCRIBERS"
        | "NROS_ZENOH_MAX_QUERYABLES"
        | "NROS_ZENOH_MAX_LIVELINESS" => Some(1),
        "NROS_ZENOH_MAX_PENDING_GETS" => Some(0),
        _ => None,
    }
}

/// phase-349 W2b — the zenoh backend descriptor that holds zenoh-pico's
/// `[port.<platform>]` rows. Resolved from the repo root, the same anchor as
/// the platform search path (issue 1558), never from the caller's manifest dir.
pub(crate) fn zenoh_port_rows_file(repo_root: &Path) -> PathBuf {
    repo_root.join("packages/rmw/zenoh/nros-rmw-zenoh/nros-rmw.toml")
}

/// Phase 136.6 — every port row's `include` must name a directory under
/// `zenoh-pico/src/` holding at least one `.c` file or subdirectory. Returns
/// the directories to watch, or the first violation as a message naming the
/// platform and the key.
pub(crate) fn check_port_includes(
    manifest: &manifest::PlatformManifest,
    zenoh_pico_src: &Path,
) -> Result<Vec<PathBuf>, String> {
    let mut watch = Vec::new();
    for name in manifest.platform.keys() {
        let resolved = manifest
            .for_platform(name)
            .map_err(|e| format!("zenoh port rows: resolve {name}: {e}"))?;
        for include in &resolved.include {
            let dir = zenoh_pico_src.join(include);
            if !dir.is_dir() {
                return Err(format!(
                    "[port.{name}] `include = \"{include}\"` does not resolve to a \
                     directory under zenoh-pico/src/ (expected: {})",
                    dir.display()
                ));
            }
            let has_c_file = std::fs::read_dir(&dir)
                .map(|entries| {
                    entries.flatten().any(|e| {
                        e.path().extension().is_some_and(|x| x == "c")
                            || e.file_type().map(|t| t.is_dir()).unwrap_or(false)
                    })
                })
                .unwrap_or(false);
            if !has_c_file {
                return Err(format!(
                    "[port.{name}] `include = \"{include}\"` resolves to {} but \
                     contains no .c files or subdirs",
                    dir.display()
                ));
            }
            watch.push(dir);
        }
    }
    Ok(watch)
}

/// Generate a zenoh-pico config header in OUT_DIR based on Cargo link-* features.
///
/// This replaces the hardcoded `zenoh_generic_config.h` with a generated version
/// where `Z_FEATURE_LINK_*` values are derived from Cargo features and buffer
/// sizes are read from environment variables with platform-appropriate defaults.
/// phase-290 — tx flags arrive RESOLVED through the RFC-0049 ladder
/// (builtin < platform toml < board toml < env) instead of raw env reads,
/// so the platform default (e.g. zephyr batch-on) reaches the ABI-gating
/// `Z_FEATURE_*` header while an explicit env `0` still wins.
fn generate_config_header(
    out_dir: &Path,
    link: &LinkFeatures,
    buf: &ZenohBufferConfig,
    tx_batch: bool,
    tx_split_lock: bool,
    matched_only_wire: bool,
    local_queryable: bool,
) {
    let config_dir = out_dir.join("zenoh-config");
    std::fs::create_dir_all(&config_dir).unwrap();
    let header = crate::config_header(
        link,
        buf,
        env::var("CARGO_FEATURE_UNSTABLE_ZENOH_API").is_ok(),
        tx_batch,
        tx_split_lock,
        matched_only_wire,
        local_queryable,
    );
    std::fs::write(config_dir.join("zenoh_generic_config.h"), header).unwrap();
}

pub fn run() {
    // RFC-0110 D2 — a RETIRED knob (the zenoh lease-task priority) has no
    // reader left to refuse it on, so every zenoh build asks the registry once:
    // set, it stops the build naming why, instead of being silently ignored.
    nros_zephyr_build::refuse_retired_knobs();

    // Issue 1005 — THIS crate's sources are an input to every build that calls
    // `run()`, and until now nothing said so. Cargo tracks the dependency
    // correctly through its own unit graph, so an edit here does rebuild the
    // consumer; what was missing is a `rerun-if-changed` PATH, and the fixture
    // staleness probe reads exactly that recorded path list
    // (`zpico_recorded_inputs`). The consequence was measured: `Z_TRANSPORT_LEASE_MS`
    // moved 10_000 -> 60_000 on 2026-08-30 (issue 0906) and every FreeRTOS
    // fixture in the tree still baked 10000 ten days later while the probe
    // reported FRESH -- a known, measured, delivery-breaking value behind a
    // green verdict.
    //
    // Emitted HERE and not from each consuming `build.rs` on purpose. The whole
    // build-script implementation lives in this crate (`zpico-sys/build.rs` is
    // a three-line shim), so a future consumer inherits the input declaration
    // instead of having to remember it -- and "every consumer remembers" is the
    // property that already failed.
    //
    // `env!` binds THIS crate's manifest dir at ITS compile time, which is what
    // makes the path right no matter who calls `run()`. Watching a PATH is the
    // safe direction: cargo reads a `rerun-if-changed` back from the stored
    // output and never re-resolves it, unlike `rerun-if-env-changed` on a path
    // VALUE (issue 0491).
    println!("cargo:rerun-if-changed={}/src", env!("CARGO_MANIFEST_DIR"));

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let target = env::var("TARGET").unwrap_or_default();
    // 192.3: first-party include located via env (default in sdk-env.just),
    // not a build.rs walk-up — used in the platform-gated C-build paths below.
    //
    // issue 0491 — watched by CONTENT, never fingerprinted as an env STRING:
    // cargo compares that value textually, and an example leaf spells it
    // `relative = true` (one spelling per leaf) while `just` exports it
    // absolute, so rows sharing one `--target-dir` re-ran this script forever.
    nros_build_paths::watch_path(&nros_build_paths::nros_platform_cffi_include());

    // Phase 136.1 — parse the canonical platform manifest. Resolve
    // every declared platform so a typo or broken `inherits` chain
    // surfaces as a hard build error, not a runtime surprise after
    // 136.3 plugs the data into cc-rs.
    //
    // phase-290 (RFC-0049) — the central `zenoh_platforms.toml` is retired.
    // Each platform package directory carries `nros-platform.toml` with
    // `[capabilities]` + `[knobs]` + the platform's C-build half; zenoh-pico's
    // own per-platform block is a `[port.<platform>]` row in this backend's
    // descriptor since phase-349 W2b (keys verbatim).
    // Precedence: `NROS_PLATFORMS_DIR` (tree override) > the in-tree default.
    // The selector is a PATH, so it is not fingerprinted as a string (issue
    // 0491) — the manifest FILES it selects are watched by `rerun-if-changed`.
    //
    // phase-412 — ~~`ZPICO_PLATFORMS_TOML`~~, a single-FILE override of the retired
    // central manifest, used to outrank it. Nothing set it: the drift-gate test
    // it was added for moved to `NROS_PLATFORMS_DIR`, and a second override for
    // the same job is a second authority that silently wins. Deleted rather
    // than kept as an out-of-tree hook `NROS_PLATFORMS_DIR` already is.
    // phase-400 W1 — a SEARCH PATH, not one directory.
    //
    // This used to be `manifest_dir.join("../../../../config")`, a single
    // hardcoded root. When the descriptors moved beside their crates
    // (`packages/platform/nros-platform-<x>/`) that path still resolved — to a
    // directory that no longer held them — so every platform silently fell back
    // to builtins. A wrong image, no diagnostic: exactly the silent-fallback
    // failure phase-400 W8 exists to prevent, and it would have shipped.
    //
    // `NROS_PLATFORMS_DIR` keeps working as an explicit single-root override by
    // being placed FIRST in the path; it is no longer the only way in.
    // issue 1558 — `manifest_dir` here is the CALLER's (this is a library run
    // from a consumer's build script), so `../../../..` was right only while
    // every consumer sat exactly four levels deep. The comment above says a
    // future consumer inherits this declaration; with a hop count it would
    // inherit a wrong root, and phase-400 W1 measured what that costs — a walk
    // that still resolves, to a directory that no longer holds the
    // descriptors, and every platform falls back to builtins with no
    // diagnostic.
    let repo_root = nros_build_paths::repo_root();
    let platform_search_path = platform_config::PlatformsTree::default_search_path(
        &repo_root,
        env::var("NROS_PLATFORMS_DIR").ok().as_deref(),
    );

    let (platform_manifest, platforms_tree) = {
        let tree = platform_config::PlatformsTree::load_search_path(&platform_search_path)
            .unwrap_or_else(|e| panic!("platform search path: {e}"));
        if tree.names().next().is_none() {
            panic!(
                "no nros-platform.toml found on the platform search path: {}. \
                     A silently empty tree resolves every knob to a builtin and produces a \
                     wrong image with no diagnostic, so this is fatal rather than a warning.",
                platform_search_path
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join(":")
            );
        }
        // Watch every root, not just the one a descriptor happens to live
        // in today: moving a file between roots must invalidate the build.
        // issue 0966 — emit only the manifests that EXIST.
        //
        // This is a cross product of (search roots) x (platform names), and
        // a given platform's manifest lives under exactly ONE root: with
        // `packages/platform` and `config` both on the path, `bare-metal`
        // (which lives in `config/`) also produced
        // `packages/platform/bare-metal/nros-platform.toml`, which does not
        // exist. Cargo treats a MISSING `rerun-if-changed` input as
        // permanently dirty, so that one path recompiled `zpico-sys` and
        // everything above it on EVERY invocation — silently, because the
        // build always succeeded, it was just never fresh
        // (`stale: missing .../packages/platform/bare-metal/nros-platform.toml`
        // under `CARGO_LOG=cargo::core::compiler::fingerprint=info`).
        // Same class as issue 0490.
        //
        // The trade in filtering: a manifest CREATED later under a
        // higher-priority root does not by itself trigger a rebuild. Cargo
        // cannot watch a nonexistent path without being permanently dirty,
        // so watching what exists is the only stable option, and authoring a
        // new platform descriptor is a deliberate act that comes with other
        // edits. `PlatformsTree` does not record which root each name was
        // loaded from; if it ever does, watch exactly those instead.
        // issue 1494 — the shared enumerator, not a copy of it.
        for manifest in platform_config::platform_descriptor_files(&platform_search_path) {
            println!("cargo:rerun-if-changed={}", manifest.display());
        }
        // phase-349 W2b — zenoh-pico's per-platform port rows live in THIS
        // backend's descriptor (`[port.<platform>]`), not in the platform
        // files: a platform names no backend (RFC-0072 §9). One file, in-tree,
        // beside the backend crate; watched by CONTENT like the platform files.
        let ports_file = zenoh_port_rows_file(&repo_root);
        println!("cargo:rerun-if-changed={}", ports_file.display());
        let ports = manifest::load_port_rows(&ports_file)
            .unwrap_or_else(|e| panic!("zenoh port rows: {e}"));
        let m = tree
            .as_platform_manifest(&ports)
            .unwrap_or_else(|e| panic!("{}: {e}", ports_file.display()));
        (m, Some(tree))
    };
    for name in platform_manifest.platform.keys() {
        platform_manifest
            .for_platform(name)
            .unwrap_or_else(|e| panic!("nros-platform.toml: resolve {name}: {e}"));
    }

    // Phase 136.6 (partial) — source-list drift gate. For every
    // platform, verify each `include` root names a real directory
    // under `zenoh-pico/src/` and contains at least one `.c` file.
    // Catches submodule bumps that rename / delete dirs and typos
    // in the port rows. phase-349 W2b moved the check into
    // `check_port_includes`, whose unit test is the negative control.
    let zenoh_pico_src = zenoh_pico_dir(&manifest_dir).join("src");
    if zenoh_pico_src.exists() {
        match check_port_includes(&platform_manifest, &zenoh_pico_src) {
            Ok(dirs) => {
                for dir in dirs {
                    println!("cargo:rerun-if-changed={}", dir.display());
                }
            }
            Err(e) => panic!("{e}"),
        }
    }

    // Check which platform backend to use
    let mut use_posix = env::var("CARGO_FEATURE_POSIX").is_ok();
    let use_zephyr = env::var("CARGO_FEATURE_ZEPHYR").is_ok();
    let use_bare_metal = env::var("CARGO_FEATURE_BARE_METAL").is_ok();
    let use_freertos = env::var("CARGO_FEATURE_FREERTOS").is_ok();
    let use_nuttx = env::var("CARGO_FEATURE_NUTTX").is_ok();
    let use_threadx = env::var("CARGO_FEATURE_THREADX").is_ok();

    // Phase 128.D — auto-derive `platform-posix` from `target_os` when
    // no explicit platform feature was selected. The POSIX path is
    // the only one a `cargo build` on a hosted target can infer
    // unambiguously; the embedded RTOSes still disambiguate by enabling
    // the matching feature. NOTE this used to say they "all share
    // `target_os = "none"`" — issue 1028: NuttX does not
    // (`armv7a-nuttx-eabihf` is `target_os = "nuttx"`,
    // `target_family = "unix"`). The inference below is safe anyway
    // because it is an ALLOWLIST of hosts rather than a `!= "none"`
    // test, which is exactly the shape 1028 wanted everywhere. The hosts on the
    // list below no longer need an explicit `platform-posix` feature in
    // their `Cargo.toml`. NOTE the list is Linux / *BSD / Android and does
    // NOT include macOS — this comment used to claim macOS as an
    // auto-detected POSIX host while the `matches!` never named it, so a
    // macOS build still has to pass the feature explicitly.
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let auto_posix = matches!(
        target_os.as_str(),
        "linux" | "freebsd" | "netbsd" | "openbsd" | "android"
    );
    let any_explicit =
        use_posix || use_zephyr || use_bare_metal || use_freertos || use_nuttx || use_threadx;
    if !any_explicit && auto_posix {
        use_posix = true;
    }

    // Issue 0919 — the question the alias TU needs answered is "is a platform
    // RESOLVED?", not "did the consumer name one?". `any_explicit` answers the
    // second, and is computed BEFORE the inference above, so it stays false on
    // a hosted target that resolved POSIX by inference. Gating code generation
    // on it therefore configured zenoh-pico FOR POSIX and then declined to emit
    // the platform forwarders that configuration requires.
    //
    // The result is 16 undefined symbols at LINK time in a consumer —
    // `z_sleep_ms`, `z_malloc`, `_z_mutex_*` — reported against whatever binary
    // happened to link zpico, with nothing pointing back at the crate that made
    // the decision. It took `host-tests` red on main and eight local routes that
    // did not reproduce, because reproducing it needs a graph where zpico is
    // present WITHOUT `platform-posix`: the entry depends on `nros-rmw-zenoh`
    // directly (so `platform-aliases` is on by default) while the board it goes
    // through selects only another RMW, so nothing enables the platform feature.
    //
    // A build that reaches here with no platform at all is a different case and
    // still not the alias TU's business: `backend_count` below rejects it.
    let platform_resolved =
        use_posix || use_zephyr || use_bare_metal || use_freertos || use_nuttx || use_threadx;

    // Count enabled backends
    let backend_count = [
        use_posix,
        use_zephyr,
        use_bare_metal,
        use_freertos,
        use_nuttx,
        use_threadx,
    ]
    .iter()
    .filter(|&&b| b)
    .count();

    if backend_count == 0 {
        // No backend selected — build only enough to regenerate `zpico.h`
        // (cbindgen) and the size probe. Reached on plain `cargo doc`,
        // `cargo check --workspace`, etc. — perfectly normal, so emit
        // an `eprintln!` instead of `cargo:warning` (the latter surfaces
        // as a yellow `warning: …` line on every workspace build).
        eprintln!("zpico-sys: no platform backend selected; minimal build (header-only).");
    }

    if backend_count > 1 {
        panic!(
            "Only one platform backend can be selected at a time \
             (posix, zephyr, bare-metal, freertos, nuttx, or threadx)"
        );
    }

    // Read link-* features for bare-metal protocol selection
    let link_features = LinkFeatures::from_env();

    // Phase 100.4 — surface the IVC link feature as a cfg so
    // `zpico-platform-shim` can gate its `mod ivc_helpers` block on
    // `#[cfg(feature = "link_ivc")]` without depending on the cargo
    // feature flag transitively. Mirrors the `zpico_backend` pattern
    // used a few hundred lines below.
    if link_features.ivc {
        println!("cargo:rustc-cfg=feature=\"link-ivc\"");
    }
    println!("cargo:rustc-check-cfg=cfg(feature, values(\"link-ivc\"))");

    // Paths
    let zenoh_pico_src = zenoh_pico_dir(&manifest_dir);
    let c_dir = manifest_dir.join("c");
    let include_dir = c_dir.join("include");
    let use_system = env::var("CARGO_FEATURE_SYSTEM_ZENOHPICO").is_ok();

    // system-zenohpico is not supported for embedded targets — embedded builds need
    // the smoltcp platform layer compiled into the same archive as zenoh-pico.
    if use_system && is_embedded_target(&target) {
        panic!(
            "system-zenohpico is not supported for embedded targets ({}). \
             Embedded builds require the smoltcp platform layer to be compiled \
             together with zenoh-pico from the submodule.",
            target
        );
    }

    // Check if zenoh-pico submodule is present (not needed with system-zenohpico)
    if !use_system && !zenoh_pico_src.join("include").exists() {
        // #0390
        panic!(
            "zenoh-pico source not provisioned at {:?}. Run: nros setup --source \
             zenoh-pico (or git submodule update --init \
             packages/rmw/zenoh/zpico-sys/zenoh-pico).",
            zenoh_pico_src
        );
    }

    // phase-400 W2a — the committed `zpico.h` is an INPUT to the C shim
    // compiled below, so its rebuild edge is unconditional; only the drift
    // COMPARISON is behind the feature.
    println!(
        "cargo:rerun-if-changed={}",
        include_dir.join("zpico.h").display()
    );
    #[cfg(feature = "cbindgen-drift-check")]
    generate_header(&manifest_dir, &include_dir);

    // phase-290 — pick the manifest platform up front so the RFC-0049 knob
    // ladder (builtin < platform toml < board toml < env) can resolve before
    // the ABI-gating config header is generated.
    // issue 0529 — `zephyr` was missing here, and every Zephyr target matches
    // `is_embedded_target()`, so the resolver returned None and the ladder fell
    // to builtins for the ONE platform file that carries `[knobs.zenoh.tx]`.
    //
    // No behaviour change today: `build_c_shim` is skipped on Zephyr (below), so
    // the config header these knobs feed has no consumer, and the C lane gets
    // the same values from Kconfig via `nros_rmw_zenoh.cmake`. This makes the
    // resolver TOTAL over the platforms that have a config file, so the next
    // knob added to that table is not silently ignored.
    let platform_name = if use_threadx {
        Some("threadx")
    } else if use_nuttx {
        Some("nuttx")
    } else if use_freertos {
        Some("freertos")
    } else if use_zephyr {
        Some("zephyr")
    } else if use_bare_metal {
        Some("bare-metal")
    } else if !is_embedded_target(&target) && !use_system {
        Some("posix")
    } else {
        None
    };

    // phase-290 — resolve the zenoh.tx knob set through the ladder. Board
    // deltas ride `NROS_BOARD_TOML` (a board package's nros-board.toml path,
    // exported by the build orchestration when a board is in play). In
    // legacy single-file mode (~~`ZPICO_PLATFORMS_TOML`~~) there is no knob
    // layer — env-only, byte-identical to pre-290.
    // `NROS_BOARD_TOML` is a PATH (issue 0491): the file it names is watched
    // with `rerun-if-changed` where it is loaded, a few lines below.
    // issue 0682 — the peer-mode build input. `multicast_transport_enabled()`
    // reads the env DIRECTLY rather than through `env_usize`, so it does not
    // emit its own rebuild edge; without this line the three C `#define`s and
    // `ZPICO_PEER_MODE_SUPPORTED` would keep whatever the last build baked, and
    // `just test-zpico-peer` would silently test the client-mode shim.
    println!(
        "cargo:rerun-if-env-changed={}",
        crate::MULTICAST_TRANSPORT_ENV
    );
    for knob in ["batch", "split_lock", "flush_ms"] {
        platform_config::watch_knob_env(platform_config::tx_env_key(knob));
    }
    // issue 0460 — the same env-or-Kconfig ladder the sized knobs use, so the
    // tx trio is not one more thing a Zephyr RUST image reads as "unset".
    let env_get = |name: &str| kconfig_fallback_str(name);
    // phase-400 W6 — loaded ONCE and shared by both zenoh tenants (`tx` and
    // `wire`). It used to live inside the tx arm; a second `load` for the wire
    // knobs would parse the same file twice and could disagree with itself if
    // one call site ever grew an option the other did not.
    // `NROS_BOARD` rides beside `NROS_BOARD_TOML` from the same seam
    // (`nros board-facts`) and names WHICH `[[board]]` when a file declares
    // several — `packages/boards/nros-board-nuttx` declares two that differ in
    // ISA, so a file-level answer would be issue 0606 one table over. Read
    // BEFORE the load: the capabilities below are per-entry.
    println!("cargo:rerun-if-env-changed=NROS_BOARD");
    let board_name = env_get("NROS_BOARD");
    let board_knobs = env_get("NROS_BOARD_TOML").map(|path| {
        let p = PathBuf::from(&path);
        println!("cargo:rerun-if-changed={}", p.display());
        // phase-484 W8 — a descriptor on the retired `[board.knobs]` is
        // refused by the load, naming the top-level `[knobs]`.
        platform_config::BoardKnobsFile::load_for_board(&p, board_name.as_deref())
            .unwrap_or_else(|e| panic!("{path}: {e}"))
    });
    let tx_knobs = match (&platforms_tree, platform_name) {
        (Some(tree), Some(name)) => {
            let mut tx = tree
                .resolve_tx(
                    "zenoh",
                    name,
                    board_knobs.as_ref().map(|b| b.knobs.tx_for("zenoh")),
                    &env_get,
                )
                .unwrap_or_else(|e| panic!("nros-platform.toml: {e}"));
            for w in tree
                .capability_check(name, &mut tx)
                .unwrap_or_else(|e| panic!("nros-platform.toml: {e}"))
            {
                println!("cargo:warning={w}");
            }
            tx
        }
        _ => {
            // Legacy / unknown-platform fallback: the env front-end over the
            // builtins, resolved by the ONE implementation of that rule.
            //
            // phase-400 W8 — this used to re-read the three knobs here, which
            // made each of them have two readers that could disagree, and
            // reported `KnobSource::Env` even for a value that came from a
            // builtin. `check-knob-single-reader` now derives its list from the
            // census, which is how the pair was found.
            platform_config::tx_env_only(&env_get)
        }
    };

    // Read buffer config with platform-appropriate defaults
    // NuttX is POSIX-compatible, use same defaults as posix.
    // ThreadX uses NetX Duo BSD sockets, treat as posix-like for buffer defaults.
    let mut buf_config = zenoh_buffer_config_from_env(use_posix || use_nuttx || use_threadx);

    // Read shim slot counts from ZPICO_MAX_* env vars and generate Rust consts
    let mut shim_config = shim_config_from_env();
    // Issue 1704 — publish the session-pool size on the `links = "zpico"`
    // channel (`DEP_ZPICO_MAX_SESSIONS` in a direct dependent's build script).
    // `nros-rmw-zenoh` turns it into the `zpico_multi_session` cfg, so a test
    // that needs two sessions in one process is COMPILED as ignored where the
    // pool is 1 rather than running and skipping — the value is a build input,
    // and only this script knows the resolved one (default included).
    println!("cargo:max_sessions={}", shim_config.max_sessions);
    // phase-290 — the env reads inside shim_config_from_env are the raw
    // top-rung values; overwrite the tx pair with the ladder-resolved ones.
    shim_config.tx_batch = tx_knobs.batch.value;
    shim_config.tx_batch_flush_ms = tx_knobs.flush_ms.value as usize;
    // phase-400 W6 — the zenoh WIRE sizes, same ladder. The builtins are the
    // values `shim_config_from_env` just computed from the platform's
    // transport, so a board that says nothing keeps the transport-appropriate
    // number and a board that speaks outranks it.
    {
        // RFC-0074 / phase-462 W6a — the read-task budget's frame builtin states
        // NOTHING (0 here is never baked: only a rung whose source is not
        // `Builtin` reaches `RxTaskBudget::from_knobs`).
        const RX_TASK_BUDGET_REST_US_BUILTIN: usize = 1000;
        let wire_defaults: [(&'static str, usize); 7] = [
            ("batch_unicast_bytes", buf_config.batch_unicast_size),
            ("batch_multicast_bytes", buf_config.batch_multicast_size),
            ("frag_max_bytes", buf_config.frag_max_size),
            ("get_reply_buffer_bytes", shim_config.get_reply_buf_size),
            ("get_poll_interval_ms", shim_config.get_poll_interval_ms),
            ("rx_task_budget_frames", 0),
            ("rx_task_budget_rest_us", RX_TASK_BUDGET_REST_US_BUILTIN),
        ];
        for key in platform_config::WIRE_KNOBS {
            platform_config::watch_knob_env(platform_config::wire_env_key(key));
        }
        let resolved = match (&platforms_tree, platform_name) {
            (Some(tree), Some(name)) => tree
                .resolve_wire(
                    name,
                    board_knobs.as_ref().map(|b| &b.knobs.zenoh),
                    &env_get,
                    &wire_defaults,
                )
                .unwrap_or_else(|e| panic!("nros-platform.toml: {e}")),
            // No platform named: the env front-end over the computed builtins,
            // which is what an out-of-tree consumer and a plain `cargo build`
            // get.
            _ => wire_defaults
                .iter()
                .map(|(name, builtin)| {
                    let key = platform_config::wire_env_key(name);
                    // The source is reported as it is, not as `Builtin`: the
                    // read-task budget bakes only what a rung STATED.
                    let (value, source) = match platform_config::knob_env(&env_get, key)
                        .and_then(|v| v.trim().parse::<usize>().ok())
                    {
                        Some(v) => (v, platform_config::KnobSource::Env),
                        None => (*builtin, platform_config::KnobSource::Builtin),
                    };
                    (
                        *name,
                        platform_config::ResolvedUsize {
                            value,
                            source,
                            env_key: Some(key),
                        },
                    )
                })
                .collect(),
        };
        let mut rx_budget_frames: Option<usize> = None;
        let mut rx_budget_rest_us = RX_TASK_BUDGET_REST_US_BUILTIN;
        let mut rx_budget_rest_us_stated = false;
        let mut frag_stated = false;
        for (name, r) in resolved {
            match name {
                "rx_task_budget_frames" => {
                    if r.source != platform_config::KnobSource::Builtin {
                        rx_budget_frames = Some(r.value);
                    }
                }
                "rx_task_budget_rest_us" => {
                    rx_budget_rest_us_stated = r.source != platform_config::KnobSource::Builtin;
                    rx_budget_rest_us = r.value;
                }
                "batch_unicast_bytes" => buf_config.batch_unicast_size = r.value,
                "batch_multicast_bytes" => buf_config.batch_multicast_size = r.value,
                "frag_max_bytes" => {
                    frag_stated = r.source != platform_config::KnobSource::Builtin;
                    buf_config.frag_max_size = r.value;
                }
                "get_reply_buffer_bytes" => shim_config.get_reply_buf_size = r.value,
                "get_poll_interval_ms" => shim_config.get_poll_interval_ms = r.value,
                other => unreachable!("unknown wire knob `{other}`"),
            }
        }
        // phase-462 W6b -- the budget DERIVED from the contract's declared
        // subscriber ingress, from the sizing descriptor (`[image]
        // rx_task_budget_*`). Per knob, a rung BELOW every stated one -- an
        // env, board or platform value still wins -- the same ladder the
        // Zephyr resolver applies (`_nros_resolve_derivable_knob`, once per
        // knob). A refused or absent field is no budget: the unbounded task.
        if let Some((frames, rest_us)) = described_rx_task_budget() {
            if rx_budget_frames.is_none() {
                rx_budget_frames = Some(frames);
            }
            if !rx_budget_rest_us_stated {
                rx_budget_rest_us = rest_us;
            }
        }
        buf_config.rx_task_budget =
            crate::RxTaskBudget::from_knobs(rx_budget_frames, rx_budget_rest_us)
                .unwrap_or_else(|e| panic!("{e}"));
        // Issue 2853 (user ruling 2026-11-24) -- on a HOSTED POSIX build the
        // reassembly ceiling is derived from the image's receive class, as a
        // rung below every stated value: the buffer comes from the process
        // heap, not a sized arena, so issue 1368's reason to leave it underived
        // does not hold here. Embedded builds keep 1368's refusal
        // (`nros_sizing_descriptor::receive_ceiling`'s module doc).
        if use_posix && !use_zephyr && !frag_stated {
            let desc = nros_sizing_descriptor::from_build_env().unwrap_or_else(|e| panic!("{e}"));
            let stated = nros_sizing_descriptor::receive_ceiling::stated_receive(
                desc.as_ref(),
                &|name, derived| nros_zephyr_build::receive_knob(name).rung(derived).stated(),
            );
            if let Some(frag) = nros_sizing_descriptor::receive_ceiling::hosted_frag_max(
                stated.need,
                buf_config.frag_max_size,
                buf_config.batch_unicast_size,
            ) {
                buf_config.frag_max_size = frag;
            }
        }
    }
    // Issue 1368 — publish the reassembly ceiling this script bakes into
    // zenoh-pico (`Z_FRAG_MAX_SIZE` / `Z_BATCH_UNICAST_SIZE`) on the `links =
    // "zpico"` channel, so `nros-rmw-zenoh` can compare its receive class
    // against it (`DEP_ZPICO_FRAG_MAX_SIZE`). NOT on Zephyr: there the cmake
    // module compiles zenoh-pico with the value IT resolved, and the configure
    // runs the same comparison (`_nros_rx_ceiling`). Publishing this script's
    // number there would check a ceiling the image does not have.
    if !use_zephyr {
        println!("cargo:frag_max_size={}", buf_config.frag_max_size);
        println!("cargo:batch_unicast_size={}", buf_config.batch_unicast_size);
    }

    // Phase 134.3 — `zenoh_generic_config.h` is the single source of
    // truth for every `Z_FEATURE_LINK_*` flag. Apply the per-platform
    // `LinkPolicy` once here, generate the canonical header, and every
    // build path below reads it (cc-rs via `ZENOH_GENERIC` + include
    // path; CMake via the same — see 134.4 below).
    let link_policy = if use_posix {
        LinkPolicy::posix()
    } else if use_freertos {
        // Phase 146.2 — FreeRTOS has no serial / raweth / TLS
        // backend; force them off so the upstream "Serial not
        // supported" `#error` doesn't fire and the alias TU
        // doesn't have to stub `_z_*_serial_internal`.
        LinkPolicy::freertos_lwip()
    } else if use_nuttx {
        // Phase 146.2 — NuttX has no serial / raweth / TLS
        // backend either. Same shape as freertos_lwip().
        LinkPolicy::nuttx()
    } else if use_threadx {
        // Phase 146.2 — ThreadX uses platform_aliases.c for
        // network ops (no serial wrapper there); force serial
        // off to skip building zenoh-pico's serial.c against
        // undefined `_z_*_serial_internal` symbols.
        LinkPolicy::threadx()
    } else {
        LinkPolicy::passthrough()
    };
    // issue 1143 — the BOARD rung. The chain above answers "which network
    // backend does this PLATFORM's system TU set provide", which is the right
    // question for a family and the wrong one for a member of it: the FreeRTOS
    // family holds both an lwIP board and (phase-418) a mailbox-only one, and
    // before this the second could not be expressed at all —
    // `LinkPolicy::ivc_only()` had existed, correct and unreachable, since the
    // SPE board left.
    //
    // The fact is `capabilities.ip_stack` (RFC-0086), resolved through the
    // RFC-0049 ladder with the board's own `[capabilities]` over its
    // platform's. Absent leaves the platform policy exactly as it was, so a
    // build with no `NROS_BOARD_TOML` — a plain `cargo build -p zpico-sys`, an
    // out-of-tree consumer — is byte-identical to before. See
    // `LinkPolicy::for_board` for why `supported_netstacks = []` is NOT the
    // predicate: four in-tree boards declare it and all four have sockets.
    // `board_name` (`NROS_BOARD`) is read above, beside the file it selects in.
    let board_capabilities = match (&platforms_tree, platform_name) {
        (Some(tree), Some(name)) => tree
            .capabilities_with_board(name, board_knobs.as_ref(), board_name.as_deref())
            .unwrap_or_else(|e| panic!("nros-board.toml capabilities: {e}")),
        _ => std::collections::BTreeMap::new(),
    };
    let link_policy = LinkPolicy::for_board(link_policy, &board_capabilities);
    let link_features = link_features.apply(&link_policy);
    shim_config.graph_discovery = resolve_graph_discovery(&link_features);
    shim_config.point_to_point_peer = crate::point_to_point_peer_derived(&link_features);
    // RFC-0125 D2 — the knob's one reader on the cargo road. Stated or off;
    // there is no derivation (phase-563 W2 keeps it opt-in per image).
    shim_config.matched_only_wire = nros_zephyr_build::knob("NROS_RMW_MATCHED_ONLY_WIRE")
        .stated()
        .is_some_and(|v| v != 0);
    // On the `links = "zpico"` channel (`DEP_ZPICO_MATCHED_ONLY_WIRE`), as
    // `max_sessions` is: `nros-rmw-zenoh` turns it into the
    // `zpico_matched_only_wire` cfg its acceptance tests are gated on.
    println!(
        "cargo:matched_only_wire={}",
        u8::from(shim_config.matched_only_wire)
    );
    // Written once the link policy is applied, so every link-derived constant
    // in it (`ZPICO_POINT_TO_POINT_PEER_SUPPORTED`) is this build's.
    std::fs::write(out_dir.join("shim_constants.rs"), shim_config.rust_consts()).unwrap();
    generate_config_header(
        &out_dir,
        &link_features,
        &buf_config,
        tx_knobs.batch.value,
        tx_knobs.split_lock.value,
        shim_config.matched_only_wire,
        // GitHub #7641 -- the knob's one reader on this road, shared with the
        // boot record in nros-node.
        nros_zephyr_build::rmw_local_queryable(),
    );

    // Phase 136.4 — manifest-driven unified consumer. The TOML
    // declares every per-platform datum (defines, required env
    // vars, include paths, extra sources, arch profile, compile
    // settings, pic). Drop the five per-RTOS Rust functions in
    // favour of a single `build_zenoh_pico_unified` that consumes
    // `ResolvedPlatform` + `[arch.*]`.
    let interp_ctx = manifest::InterpContext {
        nros: &manifest_dir,
        out: &out_dir,
        src: &zenoh_pico_src.join("src"),
    };
    // phase-290 — platform_name computed above (knob resolution).
    //
    // issue 0541 — `!use_zephyr`, because `platform_name` gates TWO things and
    // #0529 only reasoned about one. That change made the name total over the
    // platforms with a config file (right, for the knob ladder) and argued "no
    // behaviour change today: `build_c_shim` is skipped on Zephyr" — true, and
    // beside the point: this call is not the shim, it is the whole vendored
    // zenoh-pico C build. Before #0529 Zephyr resolved to `None` and cargo
    // compiled NO zenoh-pico C; after it, cargo compiled the core with the
    // Zephyr platform header and died on
    //
    //     zenoh-pico/system/platform/zephyr.h:18:10:
    //       fatal error: version.h: No such file or directory
    //
    // `version.h` is GENERATED by the Zephyr build, and on Zephyr the C sources
    // belong to the cmake module (`zpico-zephyr`), which supplies the generated
    // include dirs via `zephyr_include_directories`. The cargo lane has no such
    // path and must not build them — it never did.
    if let Some(name) = platform_name.filter(|_| !use_zephyr) {
        let resolved = platform_manifest
            .for_platform(name)
            .unwrap_or_else(|e| panic!("nros-platform.toml: {e}"));
        // issue 0534 — a platform whose own build system compiles zenoh-pico
        // declares `compiled_by = "platform"`, and cargo must not compile it:
        // its vendored `system/<platform>/*.c` can need headers that only that
        // build system generates (Zephyr's `version.h`). The block is still
        // resolved above — the knobs, defines and includes it carries are read
        // by the drift gate and document the external build.
        if resolved.compiled_by == manifest::CompiledBy::Cargo {
            build_zenoh_pico_unified(
                &resolved,
                &platform_manifest.arch,
                &interp_ctx,
                &zenoh_pico_src,
                &out_dir,
                &target,
                &link_features,
                &shim_config,
                &board_capabilities,
                use_freertos,
            );
        }
    }

    // POSIX still needs the separate C shim build below (shim is
    // not included in extra_sources for posix). Native: link system
    // libs that the manifest doesn't model yet (per-target).
    if !is_embedded_target(&target) && !use_threadx {
        let zenoh_pico_include = if use_system {
            use_system_zenoh_pico()
        } else {
            // Native zenoh-pico include dir for the shim. The
            // unified consumer compiled the static archive; shim
            // build below pulls public headers.
            zenoh_pico_src.join("include")
        };
        if !use_system {
            if target.contains("linux") {
                // issue 2844 — not for a musl TARGET, whose libc.a carries
                // pthread and whose sysroot ships no libpthread.a.
                nros_cc_flags::libc_libs::link_thread_libs(&["pthread"]);
            } else if target.contains("windows") {
                println!("cargo:rustc-link-lib=ws2_32");
            }
        }
        if backend_count > 0 && !use_zephyr && !use_freertos && !use_nuttx && !use_threadx {
            build_c_shim(
                &c_dir,
                &include_dir,
                &zenoh_pico_include,
                &out_dir,
                use_posix,
                use_bare_metal,
                &target,
                &link_features,
                &shim_config,
            );
        }
    }
    // For Zephyr: C code is built by Zephyr's build system, not Cargo.
    // For no-backend: nothing to build (minimal configuration for header generation).

    // Set cfg flags for Rust code
    if use_posix {
        println!("cargo:rustc-cfg=zpico_backend=\"posix\"");
    } else if use_zephyr {
        println!("cargo:rustc-cfg=zpico_backend=\"zephyr\"");
    } else if use_bare_metal {
        println!("cargo:rustc-cfg=zpico_backend=\"bare-metal\"");
    } else if use_freertos {
        println!("cargo:rustc-cfg=zpico_backend=\"freertos\"");
    } else if use_nuttx {
        println!("cargo:rustc-cfg=zpico_backend=\"nuttx\"");
    } else if use_threadx {
        println!("cargo:rustc-cfg=zpico_backend=\"threadx\"");
    }

    // Phase 160 — probe vendor `_z_sys_net_*_t` sizes BEFORE the alias
    // TU compile so the resulting `net_type_sizes.txt` can be read at
    // alias-TU configure time. Moved earlier than the historical
    // location (post-Rust-cfg block below) so the
    // `_Static_assert(sizeof(nros_zp_alias_*_t) == VENDOR_SIZE)` drift
    // guards inside `platform_aliases.c` actually evaluate; without
    // this reorder the file doesn't exist when alias_build runs the
    // first time after a clean and `#if defined(...)` silently
    // suppresses the assert.
    // issue 1966 — the ONE `[arch.*]` profile every zenoh-pico C compile of
    // this image applies: the library (`build_zenoh_pico_unified`), both alias
    // TUs and the size probe. `for_platform` failing here is not swallowed
    // into "no profile" for the library — it panicked above already.
    let image_arch = platform_name
        .and_then(|name| platform_manifest.for_platform(name).ok())
        .and_then(|resolved| {
            platform_arch(
                &resolved.name,
                &resolved.arch,
                &platform_manifest.arch,
                &target,
            )
        });
    // issue 2342 — the probe measures the socket type the LIBRARY compiles,
    // so it takes the library's own `when`-gated defines: on FreeRTOS those
    // pick the platform header (lwIP, host sockets or mailbox-only), and a
    // probe that hardcoded the lwIP arm measured a header the image never
    // includes (and could not compile it without lwIP at all).
    let probe_conditional_defines: Vec<(String, Option<String>)> = platform_name
        .and_then(|name| platform_manifest.for_platform(name).ok())
        .map(|resolved| {
            resolved
                .defines_conditional
                .iter()
                .filter(|c| {
                    manifest::matches(
                        &c.when,
                        &target,
                        is_embedded_target(&target),
                        &board_capabilities,
                    )
                })
                .map(|c| (c.name.clone(), c.value.clone()))
                .collect()
        })
        .unwrap_or_default();
    if backend_count > 0 && !use_zephyr {
        probe_net_type_sizes(
            &c_dir,
            &zenoh_pico_src.join("include"),
            &out_dir,
            image_arch,
            use_bare_metal,
            use_freertos,
            use_nuttx,
            use_threadx,
            &probe_conditional_defines,
        );
    }

    // Phase 128.D.3 — opt-in alias TU that maps z_*/_z_get_time_*
    // symbols to the canonical nros_platform_* ABI. Compiled only
    // when the `platform-aliases` feature is selected; downstream
    // pairs it with disabling the matching symbols in
    // zpico-platform-shim or relies on `--allow-multiple-definition`
    // for one-cycle co-existence.
    // Phase 154 — FreeRTOS pulls vendor `system/freertos/system.c` +
    // `system/freertos/lwip/network.c` which already provide `z_malloc`
    // / `_z_task_*` / `_z_open_tcp` / etc. with the matching small-
    // socket-struct ABI. Compiling the alias TU on top would emit
    // duplicate symbols at link. Skip on FreeRTOS — vendor src is
    // the single source of truth there.
    //
    // Phase 214.G — gate alias TU emission on an *explicit* platform
    // feature. The TU emits ~30 `_z_*` forwarders that reference
    // canonical `nros_platform_*` symbols (`nros_platform_mutex_*`,
    // `nros_platform_condvar_*`, `nros_platform_time_*`, …). Those
    // symbols come from a paired provider crate that the consumer
    // pulls when it selects a platform — `nros-platform-cffi`'s
    // `posix-c-port` for POSIX hosts, RTOS-specific equivalents
    // elsewhere. Without an explicit platform feature, no provider
    // is guaranteed to be on the link line and the alias TU lands a
    // wall of `undefined symbol: nros_platform_*` errors at every
    // workspace test binary that pulls `zpico-sys` transitively
    // (the `cargo test --workspace` link failure that motivated this
    // gate). Auto-posix (the `target_os = "linux" | "macos" | …`
    // path above) is a build-script convenience for `cargo check` /
    // `cargo build` of `zpico-sys` itself — it does NOT imply the
    // downstream test target enabled `nros-platform/platform-posix`,
    // so it must NOT trigger alias-TU emission. Consumers that want
    // the alias TU keep enabling a platform feature on
    // `nros-rmw-zenoh` / `zpico-sys` (the existing contract); their
    // dep tree carries `nros-platform-cffi/posix-c-port` to satisfy
    // the forwarders. Standalone `cargo test -p zpico-sys` and
    // workspace `--workspace` builds without an explicit feature
    // now get a header-only `zpico-sys` rlib that links anywhere
    // (the resulting rlib must not be loaded at runtime — that's
    // already the same contract the no-backend-selected path emits
    // above).
    // phase-230 1c + Wave 2 (RFC-0034) — FreeRTOS scalar-only alias TU. The
    // full alias path below is gated `!use_freertos` because its net + task +
    // mutex/condvar sections collide with FreeRTOS's vendored
    // `system/freertos/*` primitives (the reason FreeRTOS was excluded). The
    // scalar-only mode emits the `z_malloc`/`z_realloc`/`z_free` (1c) +
    // `z_sleep_*` + `z_random_*` (Wave 2) forwarders → `nros_platform_*`; the
    // vendored copies are guarded out by
    // `Z_FEATURE_NROS_PLATFORM_{ALLOC,SLEEP,RANDOM}` (Step 6.5 on the
    // zenoh-pico build), so exactly these land on the link. Clock/time + the
    // opaque services stay vendored. Same `CARGO_FEATURE_PLATFORM_ALIASES`
    // opt-in keeps the guard + alias coupled.
    if env::var_os("CARGO_FEATURE_PLATFORM_ALIASES").is_some() && use_freertos && platform_resolved
    {
        let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
        let nros_platform_cffi_include = nros_build_paths::nros_platform_cffi_include();
        let mut alias_build = cc::Build::new();
        // issue 0383 — implicit-function-declaration / int-conversion as errors.
        nros_cc_flags::strict_decls(&mut alias_build);
        alias_build
            .file(manifest_dir.join("c/zpico/platform_aliases.c"))
            .include(&nros_platform_cffi_include)
            .include(manifest_dir.join("c/zpico"))
            .define("NROS_ZP_ALIAS_SCALAR_ONLY", None)
            .warnings(true);
        let target_os_for_alias = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
        if target_os_for_alias == "none" {
            alias_build.flag("-ffreestanding");
        }
        // Match zpico.c's `[arch.*]` float-ABI / march / mabi so
        // platform_aliases.o lands in the same archive without an ABI clash.
        if let Some(arch) = image_arch {
            apply_arch(arch, &mut alias_build, &out_dir);
        }
        // issue 1599 — the compiler names what it read (alias TU + headers).
        nros_cc_flags::header_deps::track_header_deps(&mut alias_build);
        nros_cc_flags::compile_commands::compile(&mut alias_build, "zpico_platform_aliases");
        nros_cc_flags::header_deps::emit_header_deps(&out_dir);
    }

    if env::var_os("CARGO_FEATURE_PLATFORM_ALIASES").is_some() && !use_freertos && platform_resolved
    {
        let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
        let nros_platform_cffi_include = nros_build_paths::nros_platform_cffi_include();
        let mut alias_build = cc::Build::new();
        // issue 0383 — implicit-function-declaration / int-conversion as errors.
        nros_cc_flags::strict_decls(&mut alias_build);
        // issue 1906 — the condvar wrapper returns zenoh-pico's own result
        // codes (`Z_ETIMEDOUT`), so it reads them from
        // `zenoh-pico/utils/result.h` rather than restating the numbers.
        // That header includes only `<stdint.h>`. Under `system-zenohpico`
        // the prefix was already validated (and its link lines emitted) by
        // `use_system_zenoh_pico`, so only its include dir is taken here.
        let zenoh_pico_include = if use_system {
            nros_build_paths::env_path("ZENOH_PICO_DIR")
                .map(|d| d.join("include"))
                .unwrap_or_else(|| zenoh_pico_src.join("include"))
        } else {
            zenoh_pico_src.join("include")
        };
        alias_build
            .file(manifest_dir.join("c/zpico/platform_aliases.c"))
            .include(&nros_platform_cffi_include)
            .include(manifest_dir.join("c/zpico"))
            .include(&zenoh_pico_include)
            // Issue 2389 — the network section's `_z_tcp_write` reads the
            // write-stall bound (`Z_TRANSPORT_TX_WAIT_BEFORE_CLOSE`) from the
            // same generated header zenoh-pico compiles with, never a copy.
            .include(out_dir.join("zenoh-config"))
            // Phase 129.D — `NROS_PLATFORM_ALIASES` unlocks the
            // alias TU's clock-variant + network wrappers, which
            // depend on the generic `z_clock_t = uint64_t` typedef
            // and the canonical `_z_sys_net_*` opaque layouts in
            // `nros_zenoh_generic_platform.h`.
            .define("NROS_PLATFORM_ALIASES", None)
            .warnings(true);
        // Phase 160 (ESP32 talker fix, supersedes Phase 156 / 159 /
        // 160.C ~~`USES_UNIX`~~ skip-list) — alias TU's network section is
        // only safe to emit on bare-metal. Every other platform pulls a
        // vendor `system/<rtos>/network.c` into `extra_sources` that
        // provides `_z_open_tcp` / `_z_send_tcp` / etc. with the
        // per-platform `_z_sys_net_{socket,endpoint}_t` layout (4-byte
        // `int _fd` on unix.h, struct embedding `TX_THREAD *` on
        // threadx, etc.). The alias TU's generic 16/32-byte opaque
        // layouts have a DIFFERENT pass-by-value ABI on RV32 (hidden
        // pointer vs. inline registers), so even when symbol resolution
        // picks the vendor copy at link time, any cross-call into the
        // alias TU breaks the calling convention. Worst case (ESP32-C3
        // bare-metal): vendor TX (`link/unicast/tcp.c`) compiles
        // against bare-metal/platform.h's 6-byte endpoint and passes
        // it inline in a1/a2; alias TU's `_z_open_tcp` tail-calls
        // `nros_platform_tcp_open` treating a1 as a pointer →
        // `lhu a2, 2(a1)` faults with a1 = 10.0.2.2 (the IP value).
        // Same class of bug closed NuttX (`rclc_support_init -> -4`)
        // in Phase 159. Emit the network section ONLY for bare-metal;
        // every other platform's vendor network.c is the single source
        // of truth and the alias TU stays out of the link.
        if use_threadx {
            // Phase 160 follow-up — threadx uses NROS_PLATFORM_ALIASES
            // (vendor sees the 16/32-byte opaque struct from
            // `nros_zenoh_generic_platform.h`); alias TU emits its
            // network section with the same opaque shape so the
            // by-value pass uses hidden-pointer ABI consistently on
            // both sides. POSIX/NuttX/Zephyr/FreeRTOS bring their own
            // vendor `system/<rtos>/network.c` and stay out of both
            // gates; bare-metal uses the small-struct gate below.
            alias_build.define("NROS_ZP_ALIAS_OPAQUE_NET", None);
        }
        if use_bare_metal {
            alias_build.define("NROS_ZP_ALIAS_BARE_METAL_NET", None);

            // Phase 160 — feed vendor-side `_z_sys_net_socket_t` /
            // `_z_sys_net_endpoint_t` sizes (extracted by `size_probe.c`
            // against the vendor `bare-metal/platform.h`) into the alias
            // TU as preprocessor constants so a `_Static_assert` inside
            // `platform_aliases.c` traps any silent ABI drift between
            // the alias TU's local typedefs and the vendor's. The
            // probe writes `net_type_sizes.txt` (line 985 above) on
            // every bare-metal build; missing file means the probe
            // fell into the warning fallback and we deliberately omit
            // the defines so the static assert is skipped (the
            // fallback already screams).
            let sizes_file = out_dir.join("net_type_sizes.txt");
            if let Ok(contents) = std::fs::read_to_string(&sizes_file) {
                let mut lines = contents.lines();
                let (socket_size, endpoint_size) = (
                    lines.next().and_then(|s| s.trim().parse::<usize>().ok()),
                    lines.next().and_then(|s| s.trim().parse::<usize>().ok()),
                );
                if let (Some(ss), Some(es)) = (socket_size, endpoint_size) {
                    alias_build
                        .define("NROS_ZP_VENDOR_NET_SOCKET_SIZE", ss.to_string().as_str())
                        .define("NROS_ZP_VENDOR_NET_ENDPOINT_SIZE", es.to_string().as_str());
                }
            }
        }
        // Phase 146.1 — ThreadX's `c/platform/threadx/task.c`
        // already provides every `_z_task_*` symbol because the
        // `_z_task_t` layout embeds a `TX_THREAD` struct. Skip the
        // generic alias-TU versions so both TUs can land in the
        // same archive without a duplicate-symbol link error.
        if use_threadx {
            alias_build.define("NROS_PLATFORM_ALIASES_SKIP_TASK", None);
        }
        // RFC-0110 — zenoh-pico 1.9's executor needs the task-identity trio.
        // On POSIX the vendor header is `unix.h` (`_z_task_id_t` is
        // `pthread_t`) and the alias TU's tasks are pthreads, so the alias TU
        // spells the trio with pthread itself. NuttX has the same types but
        // compiles this TU without NuttX's headers (no `pthread_self` in
        // scope), so its trio lives in `nuttx_task_id.c`, which sees them. Every
        // other multi-thread port provides it beside its own `_z_task_init`.
        if use_posix {
            alias_build.define("NROS_ZP_ALIAS_PTHREAD_TASK_ID", None);
        }
        // Issue 2094 — this TU's clock is `uint64_t` ms (the generic header),
        // and NuttX's zenoh-pico TUs see `unix.h`, where `z_clock_t` is a
        // `struct timespec`. The two shapes do not even share a calling
        // convention, so every executor wake-up landed at stack garbage and a
        // quiet link lost its session at the lease. `nuttx_clock.c` (a
        // manifest `extra_sources` entry) owns the clock and
        // `_z_condvar_wait_until` there.
        if use_nuttx {
            alias_build.define("NROS_PLATFORM_ALIASES_SKIP_CLOCK", None);
        }
        // issue 1636 — Zephyr compiles its OWN zenoh-pico system ABI in C
        // (`zephyr/nros_zenoh_zephyr_system.c`, POSIX-shaped types). The
        // generic time/clock/task/mutex/condvar wrappers here were a second
        // definition of all 33 of those symbols, which only
        // `--allow-multiple-definition` let link (first one wins). Skip them.
        if use_zephyr {
            alias_build.define("NROS_PLATFORM_ALIASES_SKIP_SYSTEM", None);
        }
        // Phase 129.D — bare-metal cross targets
        // (`target_os = "none"`) often lack a usable newlib on the
        // host (`#include <stdint.h>` falls into gcc's own header
        // which does `#include_next` expecting newlib).
        // `-ffreestanding` tells gcc to use its own freestanding
        // `<stdint.h>` / `<stddef.h>`, which is all the alias TU
        // actually needs.
        let target_os_for_alias = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
        if target_os_for_alias == "none" {
            alias_build.flag("-ffreestanding");
        }
        // Apply the same `[arch.*]` cflags the manifest hands to
        // zpico.c, so platform_aliases.o uses the matching float-ABI
        // / march / mabi / mcmodel. Without this, riscv64gc targets
        // (ThreadX-RV64) hit `cannot link object files with different
        // floating-point ABI` — rustc emits lp64d while cc-rs picks
        // the bare-metal toolchain default (lp64).
        if let Some(arch) = image_arch {
            apply_arch(arch, &mut alias_build, &out_dir);
        }
        // issue 1599 — the compiler names what it read (alias TU + headers).
        nros_cc_flags::header_deps::track_header_deps(&mut alias_build);
        nros_cc_flags::compile_commands::compile(&mut alias_build, "zpico_platform_aliases");
        nros_cc_flags::header_deps::emit_header_deps(&out_dir);
    }

    // Rerun triggers.
    //
    // issue 1599 — every C file a compile here READ (the shim's `c/` sources and
    // headers, zenoh-pico's headers, a platform header from
    // `packages/platform/*`, a board include dir) is declared from the
    // compiler's own depfiles (`emit_header_deps` after each compile), so the
    // hand list of `c/` files that stood here is gone: it named what its author
    // knew, and missed every header reached from outside those paths.
    //
    // Watch the SOURCE tree, not a list of files (issue 0911).
    //
    // This used to name five zenoh-pico sources out of the several hundred the
    // build actually compiles. Everything else — protocol, transport, codec,
    // collections, the link implementations — had no rebuild edge, so patching
    // one of them changed nothing: cargo saw no watched input move, skipped the
    // build script, and the test ran against a binary without the edit. That
    // does not fail; it produces a green run whose conclusion is about code that
    // was never compiled. It cost a full measure-fix-measure cycle in issue 0899
    // and nearly produced a "the fix does not work" verdict about a fix that had
    // never been built.
    //
    // `cargo:rerun-if-changed` accepts a directory and cargo walks it. Since
    // issue 1599 the depfiles name every file a compile READ, so this line is
    // kept for one job the depfiles cannot do: `zenoh-sources.txt` selects
    // sources by DIRECTORY GLOB, so a `.c` ADDED under a selected directory is
    // a new member no depfile can have named. (`zenoh-pico/include` is gone —
    // a header matters only once something includes it, and that includer is
    // in a depfile.)
    println!(
        "cargo:rerun-if-changed={}",
        zenoh_pico_src.join("src").display()
    );
    println!("cargo:rerun-if-changed=c/zenoh-pico-version.h.in");
    println!(
        "cargo:rerun-if-changed={}",
        zenoh_pico_src.join("version.txt").display()
    );
    println!("cargo:rerun-if-changed=src/ffi.rs");
    println!("cargo:rerun-if-changed=src/lib.rs");
    println!("cargo:rerun-if-changed=cbindgen.toml");
    // issue 0491 — `FREERTOS_DIR` / `LWIP_DIR` / `FREERTOS_CONFIG_DIR` /
    // `NUTTX_DIR` name DIRECTORIES and are not fingerprinted as strings; the
    // headers this shim compiles against are declared per file above. The PORT
    // is a name, so it stays.
    println!("cargo:rerun-if-env-changed=FREERTOS_PORT");

    // Phase 160 — probe moved to before alias-TU compile (see
    // comment above `probe_net_type_sizes` call earlier in this
    // function).
}

/// Probe the sizes of `_z_sys_net_socket_t` and `_z_sys_net_endpoint_t` from C headers.
///
/// Compiles `c/size_probe.c` with the same platform defines as zenoh-pico and
/// reads the symbol sizes out of the resulting archive.
///
/// The result is published through ONE carrier: `<OUT_DIR>/net_type_sizes.txt`,
/// two decimal lines. Its only reader is this same crate — the bare-metal alias
/// TU above reads it back and turns the two numbers into
/// `NROS_ZP_VENDOR_NET_SOCKET_SIZE` / `NROS_ZP_VENDOR_NET_ENDPOINT_SIZE`, which
/// arm a `_Static_assert` in `platform_aliases.c`. Delete that reader and this
/// probe has no consumer at all, so delete the probe with it rather than
/// leaving the file to be written for nobody.
///
/// **Not** `cargo:SOCKET_SIZE` / `cargo:ENDPOINT_SIZE` DEP variables, and not a
/// `cargo:rustc-env=ZPICO_NET_SIZES_FILE`. Both were aimed at
/// `zpico-platform-shim`, a crate phase-129.D deleted; they were still being
/// emitted, and this doc comment still described them as the live path, which
/// is what issue 1213 was filed for. Removed in phase-451 W2.
///
/// The absent-file case is deliberate and must stay: when the probe fails it
/// warns and writes NOTHING, so the reader above omits the defines and the
/// static assert is skipped. Writing guessed sizes there would arm an assert
/// against a number nobody measured.
#[allow(clippy::too_many_arguments)]
fn probe_net_type_sizes(
    c_dir: &Path,
    zenoh_pico_include: &Path,
    out_dir: &Path,
    arch: Option<&manifest::ArchEntry>,
    use_bare_metal: bool,
    use_freertos: bool,
    use_nuttx: bool,
    use_threadx: bool,
    conditional_defines: &[(String, Option<String>)],
) {
    let mut build = cc::Build::new();
    // issue 0383 — implicit-function-declaration / int-conversion as errors.
    nros_cc_flags::strict_decls(&mut build);
    build.file(c_dir.join("size_probe.c"));
    // issue 1966 — the library's own `[arch.*]` profile (cflags, picolibc
    // sysroot, errno override, RISC-V compiler), applied exactly as
    // `build_zenoh_pico_unified` applies it. The probe measures the types
    // the library is compiled with, so it must be compiled the same way.
    // It used to carry per-triple flags of its own — four arms that copied
    // four profiles, and none on FreeRTOS, so `armv8r-none-eabihf` got
    // cc-rs's `-mfloat-abi=hard` with no `-mfpu` and gcc refused it.
    if let Some(arch) = arch {
        apply_arch(arch, &mut build, out_dir);
    }
    build.include(zenoh_pico_include);
    // Issue 0135 — the ZENOH_GENERIC branches below used to find
    // <zenoh_generic_config.h> via the stale c/platform copy (deleted);
    // give every probe the OUT_DIR-generated config the library uses.
    build.include(out_dir.join("zenoh-config"));
    // Issue 0626 — the platform headers now name `nros_platform_task_attr_t`
    // for `z_task_attr_t`, so the probe needs `<nros/platform.h>` like every
    // other TU that includes them. The probe measures the NET types, but it
    // reaches them through the same platform header, so its include set has to
    // match — it failed with `nros/platform.h: No such file or directory` on
    // the ThreadX cross build until this was added.
    build.include(nros_build_paths::nros_platform_cffi_include());

    // Set the same platform defines as the main build so platform.h selects
    // the correct platform header (unix.h, freertos/lwip.h, void.h, etc.)
    if use_bare_metal {
        // bare-metal: ZENOH_GENERIC → zenoh_generic_platform.h → bare-metal/platform.h
        build.define("ZENOH_GENERIC", None);
        let platform_dir = c_dir.join("platform");
        build.include(&platform_dir);
    } else if use_freertos {
        // issue 2342 — the platform header is whichever arm the library's
        // `when`-gated defines chose (see the caller). None resolved means no
        // board rung was read (a plain `cargo build -p zpico-sys`), which has
        // always meant the lwIP arm.
        let lwip = conditional_defines.is_empty()
            || conditional_defines
                .iter()
                .any(|(name, _)| name == "ZENOH_FREERTOS_LWIP");
        if conditional_defines.is_empty() {
            build.define("ZENOH_FREERTOS_LWIP", None);
        }
        for (name, value) in conditional_defines {
            build.define(name, value.as_deref());
        }
        if conditional_defines
            .iter()
            .any(|(name, _)| name == "ZP_SYSTEM_PLATFORM_HEADER")
        {
            build.include(c_dir.join("platform/freertos-host"));
        }
        // FreeRTOS headers needed (and lwIP's on the lwIP arm)
        // phase-471 W6 — every path here through `nros_build_paths::env_path`;
        // phase-484 W2c — the source TREES through `locate::try_source`, the
        // one ladder (env override, store, checkout), so no export is needed.
        // This block decides which headers the ABI PROBE compiles against, and
        // the board crates that compile the real thing already re-root: a raw
        // read here means the probe measured one checkout's `FreeRTOSConfig.h`
        // while the build used another's, which is the 0135 split the probe
        // exists to prevent.
        if let Ok(dir) = nros_build_paths::locate::try_source("freertos-kernel") {
            build.include(dir.join("include"));
            // phase-349 W3 — FREERTOS_PORT is upstream's enum, not a path:
            // the same resolver the port row's `{freertos_port_dir}` token
            // uses, so the probe and the build cannot disagree on the port.
            if let Ok(port) = env::var("FREERTOS_PORT") {
                match nros_build_paths::freertos_port::resolve(&dir, &port) {
                    Ok(r) => {
                        build.include(r.dir);
                    }
                    Err(e) => panic!("zpico-sys size_probe: {e}"),
                }
            }
        }
        if let Some(dir) = nros_build_paths::env_path("FREERTOS_CONFIG_DIR") {
            build.include(dir);
            // Issue 2687 — the board's config includes the family's by name.
            build.include(nros_build_paths::freertos_family_config_dir());
        }
        if lwip && let Ok(lwip) = nros_build_paths::locate::try_source("lwip") {
            build.include(lwip.join("src/include"));
        }
    } else if use_nuttx {
        build.define("ZENOH_NUTTX", None);
        // Issue 1039 — this used to be `ZENOH_LINUX`, defined ALONGSIDE
        // ZENOH_NUTTX so that the six `#if defined(ZENOH_LINUX)` arms in
        // zenoh-pico's `src/system/unix/system.c` would compile: NuttX ships
        // `<sys/random.h>` and `getrandom()`, and the NuttX arm they shadow
        // opens `/dev/urandom`, a device node a NuttX configuration is not
        // obliged to provide.
        //
        // The arm was right and the NAME was wrong. Reaching a capability by
        // asserting a platform makes the image claim to BE Linux for every
        // OTHER guard that tests the same macro, which is why dropping the
        // define was not a one-line change: three guards in
        // `system/common/platform.c` (`<arpa/inet.h>` and the two endpoint
        // helpers) were being reached through it too, and NuttX has no
        // endpoint implementation of its own to fall back to.
        //
        // Those guards now name NuttX, the randomness arms test
        // `ZENOH_HAS_GETRANDOM`, and this says what the port actually has.
        // Proven equivalent, not assumed: `gcc -E -P` output for
        // `system/unix/system.c`, `system/common/platform.c` and
        // `system/unix/network.c` is byte-identical before and after, so every
        // NuttX image compiles the code it compiled before.
        //
        // Still worth knowing: the six `ZENOH_NUTTX` randomness arms remain
        // DEAD in our builds, because we do define the capability. They are
        // now REACHABLE — a NuttX port without `getrandom()` selects them by
        // omitting this define — which they were not before.
        build.define("ZENOH_HAS_GETRANDOM", None);
        // Issue 0551 — the SHARED tree's `include/` is not a guaranteed compile
        // input. `build-nuttx.sh`'s snapshot short-circuit says so in as many
        // words ("this path guarantees the SNAPSHOT, never the tree"): when the
        // key matches it skips the build entirely and leaves `$NUTTX_DIR`
        // holding whichever arch was configured LAST — or, after any
        // `make olddefconfig`, holding no generated `nuttx/config.h` at all,
        // since that target runs `clean_context` which deletes it.
        //
        // That is issue 0525's rule, and this was its sixth site: the gate
        // greps for a receiver NAMED nuttx, and here the binding is `dir`.
        if let Ok(dir) = nros_build_paths::locate::try_source("nuttx-kernel") {
            build.include(nros_build_paths::nuttx_include_root(&dir));
        }
    } else if use_threadx {
        build.define("ZENOH_GENERIC", None);
        build.define("ZENOH_THREADX", None);
        let platform_dir = c_dir.join("platform");
        build.include(&platform_dir);

        // ThreadX platform.h includes `tx_api.h` which pulls in ThreadX
        // kernel headers + a port-specific `tx_port.h`. Without these
        // the probe compile fails and we fall back to the hardcoded
        // 16/8 default — which silently skews the pass-by-value ABI
        // of `_z_sys_net_socket_t` at the FFI boundary (the Rust
        // shim ends up reading garbage from the wrong registers).
        //
        // Mirror the include set the main build uses for ThreadX.
        let target = env::var("TARGET").unwrap_or_default();
        if let Ok(threadx_dir) = nros_build_paths::locate::try_source("threadx") {
            build.include(threadx_dir.join("common/inc"));
            // Pick the port-specific header matching the target arch.
            if target.contains("riscv64") {
                build.include(threadx_dir.join("ports/risc-v64/gnu/inc"));
            } else if !is_embedded_target(&target) {
                build.include(threadx_dir.join("ports/linux/gnu/inc"));
            }
        }
        if let Some(dir) = nros_build_paths::env_path("THREADX_CONFIG_DIR") {
            build.include(dir);
        }
        if let Ok(netx_dir) = nros_build_paths::locate::try_source("threadx-netxduo") {
            build.include(netx_dir.join("common/inc"));
            build.include(netx_dir.join("addons/BSD"));
            if !is_embedded_target(&target) {
                build.include(netx_dir.join("ports/linux/gnu/inc"));
            }
        }
        if let Some(dir) = nros_build_paths::env_path("NETX_CONFIG_DIR") {
            build.include(dir);
        }
    } else {
        // POSIX: zenoh-pico auto-detects ZENOH_LINUX/ZENOH_MACOS from target
        let target = env::var("TARGET").unwrap_or_default();
        if target.contains("linux") {
            build.define("ZENOH_LINUX", None);
        }
    }

    // Generated config header (for Z_FEATURE_LINK_TCP etc.)
    let generated_config_dir = out_dir.join("zenoh-config");
    if generated_config_dir.exists() {
        build.include(&generated_config_dir);
    }

    // Compile to a separate static library (may fail on targets without
    // C standard library headers, e.g. RISC-V without picolibc)
    build.cargo_metadata(false); // Don't emit link flags
    // issue 1599 — size_probe.c and every header it reaches. On failure there
    // is no object, so no depfile; the declaration happens on success below.
    nros_cc_flags::header_deps::track_header_deps(&mut build);
    let probe = build.try_compile("size_probe");
    if probe.is_ok() {
        nros_cc_flags::header_deps::emit_header_deps(out_dir);
    }
    if let Err(e) = probe {
        // Probe failure means the `_z_sys_net_socket_t` /
        // `_z_sys_net_endpoint_t` sizes are UNKNOWN. Guessing them skews the
        // pass-by-value FFI ABI (the Rust shim reads its opaque buffer from
        // the wrong call-site registers) and the runtime failure mode is a
        // silent `Transport(ConnectionFailed)` at session open (zero-length
        // send, no read) — the issue-0135 mismatched-TU class, reintroduced
        // dynamically. Issue 0207: on CROSS targets there is no defensible
        // guess, so fail the build loudly instead of shipping a corrupt ABI.
        //
        // To diagnose: rerun `cargo build` with `-vv` to see the underlying
        // `cc::try_compile` error, and add the missing include path to
        // `probe_net_type_sizes` for that backend.
        let target = env::var("TARGET").unwrap_or_default();
        let host = env::var("HOST").unwrap_or_default();
        if target != host {
            panic!(
                "zpico-sys size_probe failed for cross target {target} ({e}); \
                 the _z_sys_net_socket_t/_z_sys_net_endpoint_t sizes cannot be \
                 guessed — a wrong size silently corrupts the pass-by-value \
                 FFI ABI (Transport(ConnectionFailed) at session open). \
                 Rerun with `cargo build -vv` for the compiler error and fix \
                 the probe's include paths for this backend."
            );
        }
        // Host-native fallback only: the historical defaults match the
        // glibc/macOS layouts the probe was derived from; keep the warning
        // so a host layout change is still visible.
        println!(
            "cargo:warning=zpico-sys size_probe failed on host target ({e}); \
             no net_type_sizes.txt written, so the vendor-layout static assert \
             is skipped for this build"
        );
        return;
    }

    // Read symbol sizes from the compiled archive using llvm-nm.
    // The probe C file defines arrays whose lengths equal sizeof(type).
    let archive = out_dir.join("libsize_probe.a");
    let rustc_sysroot = env::var("RUSTC_SYSROOT").ok();
    let host = env::var("HOST").unwrap_or_default();
    let socket_size = read_symbol_size(
        &archive,
        "__nros_sizeof_net_socket",
        rustc_sysroot.as_deref(),
        &host,
    );
    let endpoint_size = read_symbol_size(
        &archive,
        "__nros_sizeof_net_endpoint",
        rustc_sysroot.as_deref(),
        &host,
    );

    // The one carrier. Read back by the bare-metal alias TU in this crate, which
    // turns the two numbers into `NROS_ZP_VENDOR_NET_*_SIZE` defines for a
    // `_Static_assert` against the vendor layout. See this function's doc
    // comment for what used to be emitted here and why it is gone.
    let sizes_file = out_dir.join("net_type_sizes.txt");
    std::fs::write(&sizes_file, format!("{}\n{}\n", socket_size, endpoint_size)).unwrap();
}

/// The vendored zenoh-pico tree — RFC-0103 D5 / phase-484 W3c: through the one
/// ladder (a local edit in the checkout submodule, the store copy at the pin,
/// the checkout), so the cargo lane and the Zephyr module
/// (`zephyr/cmake/nros_rmw_zenoh.cmake`) compile the same tree. Falls back to
/// zpico-sys's own submodule directory, so the presence check names the remedy.
fn zenoh_pico_dir(manifest_dir: &Path) -> PathBuf {
    nros_build_paths::locate::try_source("zenoh-pico")
        .unwrap_or_else(|_| manifest_dir.join("zenoh-pico"))
}

/// `zpico-sys/c/zpico/nros_zp_condvar_slice.h` — the one spelling of the
/// FreeRTOS condvar wait slice (phase-502 W2).
///
/// issue 1923 — the header is OUR source, so it is joined onto
/// `CARGO_MANIFEST_DIR` of `zpico-sys` (`interp.nros`), the same base
/// `zenoh-sources.txt` and `platform_aliases.c` are read from. It used to be
/// `zenoh_pico_src.parent()`, which assumes zenoh-pico is the submodule
/// INSIDE `zpico-sys`; `zenoh_pico_dir` answers the SDK store
/// (`~/.nros/sources/zenoh-pico/<pin>`) ahead of an unedited submodule, so
/// every FreeRTOS build on a host whose store holds the pin panicked reading
/// `<store>/c/zpico/...`. Where zenoh-pico came from says nothing about where
/// nano-ros's own C lives.
fn condvar_slice_header(interp: &manifest::InterpContext<'_>) -> PathBuf {
    interp.nros.join("c/zpico/nros_zp_condvar_slice.h")
}

/// The `NROS_ZP_CONDVAR_SLICE_MS` value in `slice_h`, without its `u` suffix.
fn condvar_slice_ms(slice_h: &Path) -> String {
    let text = std::fs::read_to_string(slice_h)
        .unwrap_or_else(|e| panic!("read {}: {e}", slice_h.display()));
    text.lines()
        .find_map(|l| l.trim().strip_prefix("#define NROS_ZP_CONDVAR_SLICE_MS"))
        .map(|v| v.trim().trim_end_matches('u').to_string())
        .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
        .unwrap_or_else(|| {
            panic!(
                "{}: no `#define NROS_ZP_CONDVAR_SLICE_MS <ms>u`",
                slice_h.display()
            )
        })
}

/// Compare the committed `zpico.h` against a fresh cbindgen render and warn on
/// drift.
///
/// phase-400 W2a — the whole body is behind `cbindgen-drift-check` and off by
/// default. Since issue 0452 this writes nothing, so with the feature off the
/// build simply uses the committed header, exactly as it did with the feature
/// on; what is lost is the early warning, not the check
/// (`check-cbindgen-headers` is unconditional and hard-fails).
#[cfg(feature = "cbindgen-drift-check")]
fn generate_header(manifest_dir: &Path, include_dir: &Path) {
    // Create include directory if needed
    if !include_dir.exists() {
        std::fs::create_dir_all(include_dir).unwrap_or_else(|e| {
            println!("cargo:warning=Failed to create include directory: {e}");
        });
    }

    let output_file = include_dir.join("zpico.h");
    let config_file = manifest_dir.join("cbindgen.toml");

    // Load cbindgen config
    let config = cbindgen::Config::from_file(&config_file).unwrap_or_else(|e| {
        println!("cargo:warning=Failed to load cbindgen config: {e}");
        cbindgen::Config::default()
    });

    // Generate header
    let mut header = Vec::new();
    let result = cbindgen::Builder::new()
        .with_crate(manifest_dir)
        .with_config(config)
        .generate();

    match result {
        Ok(bindings) => {
            bindings.write(&mut header);
            let header_str = String::from_utf8_lossy(&header);

            // Post-process: remove lines starting with "extern " and collapse blank lines
            let processed = crate::post_process_header(&header_str);

            if !crate::is_plausible_generated_header(&processed) {
                println!(
                    "cargo:warning=cbindgen generated an incomplete zpico.h; keeping existing header"
                );
                return;
            }

            // Issue 0452 — this header is COMMITTED, and a build must not write
            // the source tree. It used to: a per-pid temp plus an atomic rename,
            // which made ONE writer safe but still meant every build could dirty
            // the worktree when the graph resolved a different cbindgen patch
            // release. Now the build only COMPARES; `just regen-c-headers` is
            // the single writer, and `check-cbindgen-headers` is the gate.
            //
            // The whole reason the race machinery existed — N parallel cargo
            // invocations, one per example/target-dir, all rebuilding zpico-sys
            // against this same source-tree path — is gone with the write.
            let existing = std::fs::read(&output_file).ok();
            if existing.as_deref() != Some(processed.as_bytes()) {
                println!(
                    // issue 0452.
                    "cargo:warning={} is STALE against this crate's sources — run \
                     `just regen-c-headers` and commit the result. \
                     The build used the committed copy.",
                    output_file.display()
                );
            }
        }
        Err(e) => {
            println!("cargo:warning=cbindgen failed: {e}");
        }
    }
}

/// Use a pre-built zenoh-pico from `ZENOH_PICO_DIR` (system-zenohpico
/// feature). Expects a CMake install prefix layout:
///   $ZENOH_PICO_DIR/lib/libzenohpico.a
///   $ZENOH_PICO_DIR/include/zenoh-pico.h
fn use_system_zenoh_pico() -> PathBuf {
    // issue 1560 site 3 — through `env_path`, which is the ONE implementation
    // of issue 1280's three-valued rule. In practice this names a user's own
    // install prefix, i.e. the "outside any checkout" arm that `reroot_foreign`
    // deliberately leaves alone — so this changes no answer anyone has today.
    // It is written anyway because RFC-0101 D3 is a rule about the CALL, not
    // about which value happens to arrive: a rule with a "when it would not
    // have mattered anyway" arm cannot be checked.
    //
    // `ZENOH_PICO_DIR` has no `just/sdk-env.just` row — there is no in-repo
    // default to export — which is exactly why phase-471 W3's gate could not
    // see this site.
    //
    // `ZENOH_PICO_DIR` is a PATH, so its SPELLING is not fingerprinted
    // (issue 0491); the two files the prefix is actually consumed as are
    // watched instead.
    let dir = nros_build_paths::env_path("ZENOH_PICO_DIR").unwrap_or_else(|| {
        panic!(
            "ZENOH_PICO_DIR environment variable is required when system-zenohpico feature is enabled.\n\
             Set it to the CMake install prefix of your zenoh-pico build, e.g.:\n\
             ZENOH_PICO_DIR=/path/to/zenoh-pico-install cargo build --features system-zenohpico"
        );
    });
    let lib_path = dir.join("lib").join("libzenohpico.a");
    let header_path = dir.join("include").join("zenoh-pico.h");
    println!("cargo:rerun-if-changed={}", lib_path.display());
    println!("cargo:rerun-if-changed={}", header_path.display());
    if !lib_path.exists() {
        panic!(
            "ZENOH_PICO_DIR={}: expected static library at {}\n\
             Build zenoh-pico with: cmake --build <build> && cmake --install <build>",
            dir.display(),
            lib_path.display()
        );
    }
    if !header_path.exists() {
        panic!(
            "ZENOH_PICO_DIR={}: expected version header at {}\n\
             Build zenoh-pico with: cmake --build <build> && cmake --install <build>",
            dir.display(),
            header_path.display()
        );
    }
    println!(
        "cargo:rustc-link-search=native={}",
        dir.join("lib").display()
    );
    println!("cargo:rustc-link-lib=static=zenohpico");
    let target = env::var("TARGET").unwrap_or_default();
    if target.contains("linux") {
        // issue 2844 — not for a musl TARGET (see the native branch in `run`).
        nros_cc_flags::libc_libs::link_thread_libs(&["pthread"]);
    } else if target.contains("windows") {
        println!("cargo:rustc-link-lib=ws2_32");
    }
    println!(
        "cargo:warning=Using system zenoh-pico from {}. \
         Ensure it was built with compatible Z_FEATURE_* flags \
         (Z_FEATURE_INTEREST=1, Z_FEATURE_MATCHING=1).",
        dir.display()
    );
    dir.join("include")
}

/// Build the C shim library
///
/// issue 0899 / 0902 — opt-in DWARF for the vendored C, `NROS_ZENOH_DEBUG=1`.
///
/// cc-rs takes `-g` from cargo's `DEBUG`, which comes from the profile — and the
/// C/C++ example path builds through corrosion, which pins its own profile, so
/// neither `NROS_CARGO_PROFILE` nor `CMAKE_BUILD_TYPE` nor a `debug =` on a
/// carve-out reaches it (all three measured: the build still reports
/// `profile [optimized]`). The result was a debugger that could name
/// `_z_wbuf_put` and nothing inside it — no line numbers, no `ptype`.
///
/// This is deliberately an ENV knob rather than a profile change: it is a
/// debugging session's tool, and turning it on by default would put DWARF for a
/// vendored library into every embedded image that links it.
fn zpico_debug_requested() -> bool {
    matches!(
        crate::env_refusing_retired("NROS_ZENOH_DEBUG").as_deref(),
        Ok("1") | Ok("true")
    )
}

/// Note: For Zephyr, C code is built by Zephyr's build system, not here.
#[allow(clippy::too_many_arguments)]
fn build_c_shim(
    c_dir: &Path,
    include_dir: &Path,
    zenoh_pico_include: &Path,
    out_dir: &Path,
    use_posix: bool,
    use_bare_metal: bool,
    target: &str,
    link: &LinkFeatures,
    shim: &ShimConfig,
) {
    let mut build = cc::Build::new();
    // issue 0383 — implicit-function-declaration / int-conversion as errors.
    nros_cc_flags::strict_decls(&mut build);

    // Include paths
    //
    // Issue 0135 — the generated zenoh config MUST come first and the shim
    // MUST compile with `ZENOH_GENERIC`, exactly like the zenoh-pico library
    // TUs built by `build_zenoh_pico_unified`. `z_get_options_t` (and other
    // public structs) change LAYOUT with `Z_FEATURE_LOCAL_QUERYABLE` /
    // `Z_FEATURE_LOCAL_SUBSCRIBER`; a shim TU falling back to the in-tree
    // `zenoh-pico/config.h` defaults while the library uses the generated
    // header is an ABI mismatch: the library's `z_get` read the shim's
    // `opts.target` (`Z_QUERY_TARGET_ALL` = 1) as `opts.allowed_destination`
    // (`Z_LOCALITY_SESSION_LOCAL` = 1), so every cross-process query was
    // silently downgraded to session-local and never reached the router.
    build.include(out_dir.join("zenoh-config"));
    build.define("ZENOH_GENERIC", None);
    build.include(include_dir);
    build.include(zenoh_pico_include);
    // Phase 154 — `zpico.c` now `#include <nros/platform_net.h>` from
    // `nros-platform-cffi`. The unified (embedded) builder picks the
    // path up via the manifest's `include_paths`; the legacy
    // `build_c_shim` path (POSIX + bare-metal) still needs it added
    // explicitly so `cargo check --workspace` on the host doesn't
    // fail with `nros/platform_net.h: No such file or directory`.
    build.include(nros_build_paths::nros_platform_cffi_include());

    // Core shim source
    build.file(c_dir.join("zpico/zpico.c"));

    // Platform-specific configuration
    if use_posix {
        #[cfg(target_os = "linux")]
        build.define("ZENOH_LINUX", None);
        // The same value the library build gets (`build_zenoh_pico_unified`)
        // — the generated header's `#ifndef Z_FEATURE_MULTI_THREAD` fallback
        // is 0, so without this the shim would flip single-threaded while the
        // library runs multi-threaded (same ABI-divergence class as #135).
        build.define("Z_FEATURE_MULTI_THREAD", crate::posix_multi_thread_define());
        build.define("ZENOH_DEBUG", "0");
    } else if use_bare_metal {
        let platform_dir = c_dir.join("platform");

        // Include platform headers
        build.include(&platform_dir);

        // Platform defines — link features from Cargo features.
        //
        // Phase 132 — `NROS_ZENOH_NO_SMOLTCP=1` lets a consumer (the
        // serial-only board crate, an XRCE-over-UART firmware, …)
        // opt out of compiling the smoltcp glue into `zpico.c`.
        // Phase 128 retired the per-transport Cargo features that
        // used to gate this; without an override the embedded build
        // always pulls smoltcp because `LinkFeatures::from_env()`
        // hardcodes tcp/udp = true. Serial-only firmware links
        // against `ZPICO_SERIAL` instead and never provides the
        // `smoltcp_init` / `smoltcp_cleanup` symbols.
        let opt_out_smoltcp = crate::env_refusing_retired("NROS_ZENOH_NO_SMOLTCP").is_ok();
        let has_network = (link.tcp || link.udp_unicast || link.udp_multicast) && !opt_out_smoltcp;
        if has_network {
            build.define("ZPICO_SMOLTCP", None);
        }
        if link.serial && !has_network {
            build.define("ZPICO_SERIAL", None);
        }
        // ZENOH_GENERIC is set unconditionally above (issue 0135).
        build.define("Z_FEATURE_MULTI_THREAD", "0");
        // Phase 134.4 — every `Z_FEATURE_LINK_*` / `Z_FEATURE_RAWETH_*`
        // / `Z_FEATURE_UNSTABLE_API` value
        // lives in `<out_dir>/zenoh-config/zenoh_generic_config.h`,
        // generated by `generate_config_header` from the resolved
        // `LinkFeatures + LinkPolicy`. The compile units that need
        // them `#include "zenoh-pico/config.h"` which dispatches into
        // our header under `ZENOH_GENERIC`. NO `Z_FEATURE_LINK_*`
        // literals scattered through `build.rs`.
        let _ = link;

        // ARM cross-compilation flags
        if target.contains("thumbv7em") {
            build
                .flag("-mcpu=cortex-m4")
                .flag("-mthumb")
                .flag("-mfpu=fpv4-sp-d16")
                .flag("-mfloat-abi=hard");
        }

        // RISC-V cross-compilation flags (ESP32-C3)
        if target.contains("riscv32imc") {
            // issue 0399 — pick the riscv cross-compiler explicitly. Without
            // this, cc-rs derives `riscv32-unknown-elf-gcc` from the triple —
            // a name nothing installs — and the shim build dies on a host
            // provisioned exactly as documented (`nros setup` ships
            // `riscv-none-elf-gcc`). `detect_riscv_compiler` walks
            // `RISCV_GCC_CANDIDATES`, which now includes it. Mirrors the
            // manifest-driven lib path (`apply_arch` → `detect_riscv_compiler`).
            crate::detect_riscv_compiler(&mut build);
            build.flag("-march=rv32imc").flag("-mabi=ilp32");

            // picolibc provides C standard library headers (stdint.h, etc.)
            // for the detected riscv cross toolchain
            if has_picolibc_specs() {
                build.flag("--specs=picolibc.specs");
            }
        }
    }

    // Pass shim slot counts as -D flags so zpico.c gets them
    shim.apply_to_cc(&mut build);

    build.opt_level(2);
    if zpico_debug_requested() {
        build.debug(true);
    }
    nros_cc_flags::header_deps::track_header_deps(&mut build);
    nros_cc_flags::compile_commands::compile(&mut build, "zpico");
    nros_cc_flags::header_deps::emit_header_deps(out_dir);
}

/// Phase 136.4 — unified zenoh-pico cc-rs builder, driven by the
/// resolved platform: the zenoh `[port.<platform>]` row joined with the
/// platform's own `arch_profiles` / `compile` / `required_env` (phase-349 W2b).
/// Replaces the five per-RTOS functions (`build_zenoh_pico_{embedded,
/// orin_spe, freertos, nuttx, threadx}` — historical names) and the POSIX
/// ~~`build_zenoh_pico_native`~~ body. Per-platform deltas all come from
/// the manifest: defines, required env vars, include paths
/// (interpolated `{env:VAR}` / `{nros}` / `{src}` / `{out}`),
/// conditional include paths (`when.target_match` /
/// `when.target_not` / `when.if_env`), extra C sources (with
/// `if_env` and `with_define` modifiers), the `[arch.*]` profile
/// (cflags + picolibc / errno-override / riscv-compiler hooks),
/// compile settings, and the `pic` flag.
#[allow(clippy::too_many_arguments)]
fn build_zenoh_pico_unified(
    plat: &manifest::ResolvedPlatform,
    arch_table: &std::collections::BTreeMap<String, manifest::ArchEntry>,
    interp: &manifest::InterpContext<'_>,
    zenoh_pico_src: &Path,
    out_dir: &Path,
    target: &str,
    link: &LinkFeatures,
    shim: &ShimConfig,
    caps: &std::collections::BTreeMap<String, bool>,
    freertos: bool,
) {
    let is_embedded = is_embedded_target(target);
    // Step 1 — validate required env vars (loud panic with help).
    for req in &plat.required_env {
        // issue 1143 — an SDK is required only where this build uses it. A
        // FreeRTOS board with no netstack must not have to invent an
        // `LWIP_DIR` before its build will start.
        if !manifest::matches(&req.when, target, is_embedded, caps) {
            continue;
        }
        let val = env::var(&req.name).unwrap_or_else(|_| {
            panic!("{} not set. {}", req.name, req.help);
        });
        if let Some(subdir) = &req.validate_subdir {
            let path = PathBuf::from(&val).join(subdir);
            if !path.exists() {
                panic!(
                    "{}={}: missing {} (expected at {}). {}",
                    req.name,
                    val,
                    subdir,
                    path.display(),
                    req.help
                );
            }
        }
    }

    let mut build = cc::Build::new();
    // issue 0383 — implicit-function-declaration / int-conversion as errors.
    // This is the zenoh-pico library compile: the TWO calls that made 0383 a
    // real outage (then ~~`_z_open_serial_from_*`~~, now `_z_serial_open_from_*`, and
    // `_z_open_custom`) are in this tree.
    nros_cc_flags::strict_decls(&mut build);

    // Step 2 — version header (shared with embedded path).
    let version_include_dir = out_dir.join("zenoh-pico-version");
    generate_embedded_version_header(zenoh_pico_src, &version_include_dir);

    // Step 3 — arch profile (cflags + sysroot / errno-override /
    // riscv-cc probe). Platform's `arch` is now a Vec (Phase 148);
    // walk entries in order and apply the first whose `target_match`
    // hits the build target. Multi-arch platforms (bare-metal across
    // cortex-m3 + riscv32imc) thus map to the right profile per
    // target instead of being hard-coded to one arch.
    if let Some(arch) = platform_arch(&plat.name, &plat.arch, arch_table, target) {
        apply_arch(arch, &mut build, out_dir);
    }

    // Step 4 — core sources + per-platform extra C files.
    //
    // phase-420 W9 — the vendored source selection is READ, not written here.
    // `zpico-sys/zenoh-sources.txt` is the one list; `zephyr/cmake/
    // nros_rmw_zenoh.cmake` reads the same file. `interp.nros` is
    // `CARGO_MANIFEST_DIR` of `zpico-sys` (see `manifest::InterpContext`), so
    // this is a direct join and not a `.parent()` walk — the shape that came
    // out doubled in phase-321 W2.d and that no grep for "../" can find.
    add_zenoh_pico_core_sources(
        &mut build,
        zenoh_pico_src,
        &interp.nros.join("zenoh-sources.txt"),
        &plat.name,
    );
    for extra in &plat.extra_sources {
        // issue 1143 — the `when` gate, composed with `if_env` (both must
        // pass). An empty matcher is always true, which is every row that
        // predates it.
        if !manifest::matches(&extra.when, target, is_embedded, caps) {
            continue;
        }
        if let Some(env_var) = &extra.if_env {
            if env::var(env_var).is_err() {
                continue;
            }
            println!("cargo:rerun-if-env-changed={env_var}");
        }
        let path_str = manifest::interpolate(&extra.path, interp).unwrap_or_else(|e| {
            panic!(
                "zenoh port row `[port.{}]` extra_sources `{}`: {e}",
                plat.name, extra.path
            )
        });
        build.file(&path_str);
        if let Some(def) = &extra.with_define {
            let value = def.get(1).map(|s| s.as_str());
            build.define(&def[0], value);
        }
    }

    // Step 5 — include paths (unconditional + conditional).
    let zenoh_config_dir = out_dir.join("zenoh-config");
    build
        .include(&zenoh_config_dir)
        .include(zenoh_pico_src.join("include"))
        .include(&version_include_dir);
    build.include(nros_build_paths::nros_platform_cffi_include());
    for raw in &plat.include_paths {
        let path = manifest::interpolate(raw, interp).unwrap_or_else(|e| {
            panic!(
                "zenoh port row `[port.{}]` include_paths `{raw}`: {e}",
                plat.name
            )
        });
        // issue 0491 — these paths interpolate `{env:…}` PATH variables, whose
        // CONTENT is the real build input. Watched here; the variables'
        // spellings are not fingerprinted (a leaf spells one directory once
        // per leaf, `just` spells it absolute, and the two flipped every
        // ThreadX row's zpico-sys build script on every probe).
        nros_build_paths::watch_path(std::path::Path::new(&path));
        build.include(&path);
    }
    for cond in &plat.include_paths_conditional {
        if !manifest::matches(&cond.when, target, is_embedded, caps) {
            continue;
        }
        let path = manifest::interpolate(&cond.path, interp).unwrap_or_else(|e| {
            panic!(
                "zenoh port row `[port.{}]` conditional include `{}`: {e}",
                plat.name, cond.path
            )
        });
        // issue 0491 — see the unconditional loop above.
        nros_build_paths::watch_path(std::path::Path::new(&path));
        build.include(&path);
    }

    // Step 6 — defines (unconditional, key=value, env-derived).
    //
    // #189 — the Phase-132 serial-only opt-out, restored post-manifest-
    // migration. Phase 136.4 moved the bare-metal compile from
    // `build_c_shim` (which honored `NROS_ZENOH_NO_SMOLTCP`) into this manifest
    // path, whose `[platform.bare-metal] defines` hardcode `ZPICO_SMOLTCP`
    // — so every serial-only firmware compiled the smoltcp spin branch,
    // whose clock (`smoltcp_clock_now_ms`) is frozen without a smoltcp
    // iface: `zpico_spin_once(10)` could only return on router traffic
    // (~2.5 s keepalives) and the no_std executor credits just the
    // requested 10 ms per spin, so timers never came due (serial pubsub
    // published 0 forever). With the opt-out set and a serial-only link
    // set, swap in `ZPICO_SERIAL` — the branch built for exactly this.
    let opt_out_smoltcp = crate::env_refusing_retired("NROS_ZENOH_NO_SMOLTCP").is_ok();
    let serial_only = link.serial && !(link.tcp || link.udp_unicast || link.udp_multicast);
    for define in &plat.defines {
        if define == "ZPICO_SMOLTCP" && opt_out_smoltcp && serial_only {
            build.define("ZPICO_SERIAL", None);
            continue;
        }
        build.define(define, None);
    }
    // issue 1143 — `when`-gated defines. This is how the FreeRTOS family
    // picks its zenoh-pico platform header: `ZENOH_FREERTOS_LWIP` selects
    // `freertos/lwip.h`, whose `_z_sys_net_socket_t` is `{ int _socket; }` and
    // which `#include`s `lwip/sockets.h`; a board with no IP stack takes
    // `ZENOH_ORIN_SPE` and the placeholder socket instead. One define, one
    // socket ABI, every TU in the archive agreeing — the 0135 rule.
    for cond in &plat.defines_conditional {
        if !manifest::matches(&cond.when, target, is_embedded, caps) {
            continue;
        }
        build.define(&cond.name, cond.value.as_deref());
    }
    for (key, value) in &plat.defines_kv {
        build.define(key, value.as_str());
    }
    // RFC-0151 D18, #6456: POSIX's threading mode is the `zenoh.multi_thread`
    // knob, so the port's manifest states no `Z_FEATURE_MULTI_THREAD` and this
    // is the one place the library gets it. The shim reads the same helper
    // (`build_c_shim`), so the two cannot disagree (the issue 0135 rule).
    if plat.name == "posix" {
        build.define("Z_FEATURE_MULTI_THREAD", crate::posix_multi_thread_define());
    }
    for (key, env_def) in &plat.defines_env {
        let value = env::var(&env_def.env).unwrap_or_else(|_| env_def.default.clone());
        build.define(key, value.as_str());
        println!("cargo:rerun-if-env-changed={}", env_def.env);
    }

    // Step 6.5 — phase-230 1c (RFC-0034): scalar-alloc funnel guard.
    // When the consumer pulls the memory-only alias TU (the `platform-aliases`
    // feature) AND this is the FreeRTOS unified build, define
    // `Z_FEATURE_NROS_PLATFORM_ALLOC` so `system/freertos/system.c` drops its
    // vendored `z_malloc`/`z_realloc`/`z_free` (→ `pvPortMalloc`). The
    // alias TU then supplies them as `nros_platform_alloc`/`_realloc`/
    // `_dealloc` forwarders — one heap funnel, one stats counter. Coupled to
    // `CARGO_FEATURE_PLATFORM_ALIASES`: a serial-only node that drops
    // `platform-aliases` (via `default-features = false`) gets neither the
    // guard nor the alias, so the vendored heap stays intact (no undefined
    // `z_malloc`). The matching memory-only alias compile lives in the alias
    // gate below.
    if env::var_os("CARGO_FEATURE_PLATFORM_ALIASES").is_some()
        && env::var_os("CARGO_FEATURE_FREERTOS").is_some()
    {
        build.define("Z_FEATURE_NROS_PLATFORM_ALLOC", None);
        // phase-230 Wave 2 — extend the scalar funnel to sleep + random
        // (clock/time stay vendored: `z_clock_t` is FreeRTOS's `TickType_t`).
        // The scalar alias TU emits the matching forwarders (see the
        // `NROS_ZP_ALIAS_SCALAR_ONLY` compile below).
        build.define("Z_FEATURE_NROS_PLATFORM_SLEEP", None);
        build.define("Z_FEATURE_NROS_PLATFORM_RANDOM", None);
        // phase-575 W3: the WALL clock too (`z_time_*`, zenoh timestamps) ->
        // `nros_platform_time_now_ns`, so the image's C library needs no
        // gettimeofday or <sys/time.h> (TI Arm Clang's has neither). The
        // fork's `nano-ros` patch line guards the vendored body.
        build.define("Z_FEATURE_NROS_PLATFORM_TIME", None);
    }
    // phase-502 W2 (issue 1196): bound the vendored FreeRTOS `_z_condvar_wait`
    // to one slice, reported as a spurious wake. Every other platform reaches
    // the alias shim's bounded wait; FreeRTOS keeps zenoh-pico's own condvar
    // (an opaque-struct service, RFC-0034 D2), so the bound is a patch on the
    // fork's `nano-ros` branch behind this guard. Not coupled to
    // `platform-aliases`: it changes no symbol, only how long one wait blocks.
    if env::var_os("CARGO_FEATURE_FREERTOS").is_some() {
        build.define("Z_FEATURE_NROS_BOUNDED_CONDVAR_WAIT", None);
        // The slice has ONE spelling, `NROS_ZP_CONDVAR_SLICE_MS` in
        // `zpico-sys/c/zpico/nros_zp_condvar_slice.h`, which the alias shim and
        // Zephyr's system file include. The fork cannot include our header, so
        // its `Z_NROS_CONDVAR_WAIT_SLICE_MS` is handed the value read from it.
        let slice_h = condvar_slice_header(interp);
        println!("cargo:rerun-if-changed={}", slice_h.display());
        let ms = condvar_slice_ms(&slice_h);
        build.define(
            "Z_NROS_CONDVAR_WAIT_SLICE_MS",
            Some(format!("{ms}u").as_str()),
        );
    }

    // Step 7 — TLS / mbedtls. Manifest sets `mbedtls` to
    // `pkg-config` / `vendored` / `none`; bare-metal vendored path
    // pulls in the in-tree mbedTLS submodule's sources.
    if link.tls {
        match plat.mbedtls.as_deref() {
            Some("pkg-config") => {
                let pc_dir = out_dir.join("pkgconfig");
                generate_mbedtls_pc_files(&pc_dir);
                let existing = env::var("PKG_CONFIG_PATH").unwrap_or_default();
                let new_path = if existing.is_empty() {
                    pc_dir.display().to_string()
                } else {
                    format!("{}:{existing}", pc_dir.display())
                };
                // SAFETY: build scripts are single-threaded.
                unsafe { env::set_var("PKG_CONFIG_PATH", &new_path) };
                let lib = pkg_config::Config::new()
                    .cargo_metadata(true)
                    .probe("mbedtls")
                    .expect("mbedtls discovery via pkg-config failed");
                for include in &lib.include_paths {
                    build.include(include);
                }
            }
            Some("vendored") | None => {
                // Bare-metal default — pull vendor sources.
                // RFC-0103 D5 — located like zenoh-pico (store-first, a local
                // edit outranks it), falling back to zpico-sys's submodule so
                // the presence check below names the remedy.
                let mbedtls_dir =
                    nros_build_paths::locate::try_source("mbedtls").unwrap_or_else(|_| {
                        PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("mbedtls")
                    });
                let mbedtls_include = mbedtls_dir.join("include");
                let mbedtls_library = mbedtls_dir.join("library");
                if !mbedtls_include.exists() {
                    // #0390
                    panic!(
                        "mbedTLS source not provisioned at {:?}. Run: nros setup \
                         --source mbedtls (or git submodule update --init).",
                        mbedtls_include
                    );
                }
                build.include(&mbedtls_include);
                build.define("MBEDTLS_CONFIG_FILE", "\"mbedtls_config.h\"");
                let excluded = ["net_sockets.c", "timing.c", "threading.c", "psa_its_file.c"];
                if let Ok(entries) = std::fs::read_dir(&mbedtls_library) {
                    for entry in entries.flatten() {
                        let path = entry.path();
                        if path.extension().is_some_and(|ext| ext == "c") {
                            let fname = path.file_name().unwrap().to_str().unwrap();
                            if !excluded.contains(&fname) {
                                build.file(&path);
                            }
                        }
                    }
                }
            }
            Some("none") | Some(_) => {}
        }
    }

    // Step 8 — shim slot counts.
    shim.apply_to_cc(&mut build);

    // Step 9 — compile settings (opt_level / warnings / cflags).
    // Phase 204.9 — `opt_level` is numeric (`2`) or a string (`"s"`/`"z"`
    // for size); the size forms map to cc-rs `opt_level_str`.
    match &plat.compile.opt_level {
        Some(manifest::OptLevel::Num(level)) => {
            build.opt_level(*level);
        }
        Some(manifest::OptLevel::Str(level)) => {
            build.opt_level_str(level);
        }
        None => {}
    }
    if zpico_debug_requested() {
        build.debug(true);
    }
    if let Some(w) = plat.compile.warnings {
        build.warnings(w);
    } else {
        // Default warnings off across the manifest-driven path —
        // mirrors what every per-RTOS function used to set.
        build.warnings(false);
    }
    for flag in &plat.compile.cflags {
        build.flag(flag);
    }

    // Step 10 — PIC override (NuttX flat builds).
    if let Some(pic) = plat.pic {
        build.pic(pic);
    }

    // Step 11 — `link` field consumed by the policy layer earlier;
    // touch here so it doesn't go cold under the borrow checker.
    let _ = link;

    // issue 1599 — zenoh-pico is the largest C compile in an image group, and
    // the pair pins the compiler, so it no longer goes through sccache. That
    // was MEASURED to cost nothing worth keeping: sccache's key includes the
    // absolute OUT_DIR paths on these command lines, so a fresh target dir (a
    // new fixture group, a CI checkout) hit 8 of 134 C compiles and the
    // wrapper's overhead made the build script SLOWER (23.8 s vs 16.4 s); only
    // a re-run in the SAME target dir hit (10.6 s vs 13.8 s). Issue 1599's
    // resolution has the table.
    // Issue 3034 -- zenoh-pico allocates kernel objects in its own memory
    // (`xTaskCreateStatic`, the recursive mutexes), so every TU here states the
    // static object sizes it sees, and a FreeRTOSConfig.h view that differs
    // from the kernel's fails the image's link instead of overrunning at run
    // time. The kernel's TU states its own (`kernel_layout_definition`). The
    // shim rides in this build on FreeRTOS, so it is covered too.
    if freertos {
        nros_board_build::freertos_build::require_kernel_layout(&mut build);
    }
    nros_cc_flags::header_deps::track_header_deps(&mut build);
    nros_cc_flags::compile_commands::compile(&mut build, "zenohpico");
    // GitHub #6795 -- zenoh-pico's FreeRTOS backend calls the kernel
    // (`xEventGroupSetBits` in `src/system/freertos/system.c`) and the platform
    // port (`nros_platform_random_u32` and the other scalar funnels), and the
    // board crate that bundles both is linked BEFORE this crate. The edge puts
    // them after us, platform then kernel, so the link no longer depends on
    // which members something earlier happened to pull.
    if freertos {
        nros_board_build::freertos_build::link_board_archives_after_users();
    }
    nros_cc_flags::header_deps::emit_header_deps(out_dir);

    // Step 12 — register additional rerun-if-env-changed hooks.
    for var in &plat.rerun_if_env_changed {
        println!("cargo:rerun-if-env-changed={var}");
    }
}

/// Generate pkg-config `.pc` files for mbedTLS.
///
/// Ubuntu's `libmbedtls-dev` doesn't ship `.pc` files, but zenoh-pico's
/// CMakeLists.txt uses `pkg_check_modules` to discover mbedTLS. We generate
/// minimal `.pc` files pointing to the system library paths so CMake can
/// find the installed libraries.
fn generate_mbedtls_pc_files(pc_dir: &Path) {
    std::fs::create_dir_all(pc_dir).unwrap();

    // issue 0399 (mbedtls half) — these .pc files are FABRICATED by us, so
    // `pkg_config::probe("mbedtls")` cannot fail: it reads back what we just
    // wrote and reports the library present whether or not it is installed.
    // The .pc hardcodes `includedir=/usr/include`, so on a host without the
    // dev package the build sails past discovery and dies ~40 lines later in a
    // vendored TU:
    //
    //     zenoh-pico/include/zenoh-pico/system/link/tls.h:30:10:
    //         fatal error: mbedtls/entropy.h: No such file or directory
    //
    // which reads as a broken vendored tree, not a missing system package.
    // Check the header we are about to promise before promising it.
    if !Path::new("/usr/include/mbedtls/entropy.h").exists() {
        panic!(
            "TLS is enabled but mbedTLS headers are missing \
             (/usr/include/mbedtls/entropy.h). Install the dev package:\n\
             \n    Debian/Ubuntu:  sudo apt-get install libmbedtls-dev\n\
             \n    Arch:           sudo pacman -S mbedtls\n\
             \n    Fedora:         sudo dnf install mbedtls-devel\n\
             \nor build without the `link-tls` feature."
        );
    }

    // Detect library directory (multi-arch on Debian/Ubuntu)
    let lib_dir = if Path::new("/usr/lib/x86_64-linux-gnu/libmbedtls.so").exists() {
        "/usr/lib/x86_64-linux-gnu"
    } else if Path::new("/usr/lib/aarch64-linux-gnu/libmbedtls.so").exists() {
        "/usr/lib/aarch64-linux-gnu"
    } else {
        "/usr/lib"
    };

    for (name, pc) in crate::mbedtls_pc_files(lib_dir) {
        std::fs::write(pc_dir.join(format!("{name}.pc")), pc).unwrap();
    }
}

/// Generate zenoh-pico version header for embedded builds.
fn generate_embedded_version_header(zenoh_pico_src: &Path, include_dir: &Path) {
    std::fs::create_dir_all(include_dir).unwrap();

    let version_file = zenoh_pico_src.join("version.txt");
    let version = std::fs::read_to_string(version_file)
        .unwrap_or_else(|_| "0.0.0".to_string())
        .trim()
        .to_string();

    let template = include_str!("../../zpico-sys/c/zenoh-pico-version.h.in");
    let header = crate::embedded_version_header(&version, template);

    std::fs::write(include_dir.join("zenoh-pico.h"), header).unwrap();
}

#[cfg(test)]
mod platform_watch_tests {
    use nros_board_build::platform_config::platform_descriptor_files as platform_manifests_to_watch;
    use std::path::PathBuf;

    /// A unique scratch dir, without a `tempfile` dev-dependency: adding one
    /// would move `Cargo.lock`, and a lockfile moves only when a dev means it.
    fn scratch(tag: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("nros-platform-watch-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn write_manifest(dir: &PathBuf) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let m = dir.join("nros-platform.toml");
        std::fs::write(&m, "[platform.nuttx]\n").unwrap();
        m
    }

    /// The layout that was being missed: a platform PACKAGE directory is
    /// `nros-platform-<name>`, not `<name>`. Reconstructing
    /// `root/<name>/nros-platform.toml` produced a path that never existed, so
    /// the `is_file()` filter silently dropped every manifest under
    /// `packages/platform/` — and editing one changed nothing until an
    /// unrelated rebuild.
    #[test]
    fn a_platform_package_dir_is_watched_though_not_named_for_the_platform() {
        let root = scratch("pkg");

        // The shape that broke: directory name != platform name.
        let pkg = write_manifest(&root.join("nros-platform-nuttx"));
        // The shape that already worked, kept so the fix is not a swap.
        let cfg = write_manifest(&root.join("nuttx"));
        // No manifest: must NOT be watched — cargo treats a missing
        // `rerun-if-changed` input as permanently dirty (issue 0966).
        std::fs::create_dir_all(root.join("nros-platform-empty")).unwrap();

        let watched = platform_manifests_to_watch(std::slice::from_ref(&root));
        assert!(
            watched.contains(&pkg),
            "the `nros-platform-<name>` manifest must be watched — the case the \
             old reconstruction missed. got: {watched:?}"
        );
        assert!(watched.contains(&cfg), "got: {watched:?}");
        assert_eq!(watched.len(), 2, "only manifests that EXIST: {watched:?}");

        let _ = std::fs::remove_dir_all(&root);
    }

    /// A search PATH may name roots that are absent; normal, must not panic.
    #[test]
    fn a_missing_search_root_is_skipped() {
        let root = scratch("absent");
        let gone = root.join("not-here");
        assert!(platform_manifests_to_watch(std::slice::from_ref(&gone)).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Documents the old bug directly: the reconstructed path does not exist
    /// for a package directory, which is why the watch was silent.
    #[test]
    fn the_old_reconstruction_would_have_found_nothing() {
        let root = scratch("recon");
        write_manifest(&root.join("nros-platform-nuttx"));

        let reconstructed = root.join("nuttx").join("nros-platform.toml");
        assert!(
            !reconstructed.is_file(),
            "if this exists, the regression this test documents is gone"
        );
        assert_eq!(
            platform_manifests_to_watch(std::slice::from_ref(&root)).len(),
            1
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod graph_cache_capability_tests {
    use super::{GRAPH_KEYEXPR_BYTES, graph_cache_bytes_for};

    /// The number an operator states is a COUNT, and the bytes follow from the
    /// measurement `zpico.c` records — 222 tokens took ~31 KB on a host domain,
    /// i.e. ~140 bytes each plus the NUL separator.
    #[test]
    fn a_stated_entity_count_becomes_its_measured_byte_cost() {
        assert_eq!(graph_cache_bytes_for(1), GRAPH_KEYEXPR_BYTES);
        assert_eq!(graph_cache_bytes_for(60), 60 * GRAPH_KEYEXPR_BYTES);
        // The host-scale measurement the 65536 default was sized for.
        assert_eq!(graph_cache_bytes_for(222), 222 * GRAPH_KEYEXPR_BYTES);
        assert!(
            graph_cache_bytes_for(222) < 65536,
            "the measured host domain must fit inside the historical default, \
             or the default was never sized for what its own comment cites"
        );
    }

    /// Zero is a claim about the DOMAIN, not a request for a zero-length
    /// buffer, and `zpico.c` refuses a cache under one byte with an `#error`
    /// (issue 1015). The floor belongs here, at the consumer that names the
    /// knob, exactly as it does for the two C-array pools.
    #[test]
    fn zero_entities_is_floored_rather_than_refused() {
        assert_eq!(graph_cache_bytes_for(0), GRAPH_KEYEXPR_BYTES);
    }

    /// A count large enough to overflow `usize` must saturate rather than wrap
    /// — wrapping would hand `zpico.c` a SMALL number for a huge claim, which
    /// is the one direction that under-sizes silently.
    #[test]
    fn an_absurd_count_saturates_instead_of_wrapping() {
        assert_eq!(graph_cache_bytes_for(usize::MAX), usize::MAX);
    }
}

#[cfg(test)]
mod condvar_slice_header_tests {
    use super::{condvar_slice_header, condvar_slice_ms, manifest};
    use std::path::{Path, PathBuf};

    /// `zpico-sys`'s manifest dir, which is what `interp.nros` is at build time.
    fn zpico_sys() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../zpico-sys")
            .canonicalize()
            .expect("zpico-sys sits beside nros-zpico-build")
    }

    /// The shape issue 1923 broke on: zenoh-pico resolved from the SDK store,
    /// OUTSIDE `zpico-sys`. The store dir is a scratch path that holds no
    /// `c/zpico`, exactly like `~/.nros/sources/zenoh-pico` — so any
    /// derivation from the zenoh-pico location finds nothing.
    #[test]
    fn the_slice_header_is_found_when_zenoh_pico_comes_from_the_store() {
        let nros = zpico_sys();
        let store = std::env::temp_dir().join(format!(
            "nros-condvar-slice-store-{}/zenoh-pico",
            std::process::id()
        ));
        let src = store.join("src");
        let out = store.join("out");
        let interp = manifest::InterpContext {
            nros: &nros,
            out: &out,
            src: &src,
        };
        let h = condvar_slice_header(&interp);
        assert!(
            h.is_file(),
            "the slice header must resolve under zpico-sys whatever zenoh-pico's \
             location; got {}",
            h.display()
        );
        assert!(
            h.starts_with(&nros),
            "{} not under {}",
            h.display(),
            nros.display()
        );
        let ms = condvar_slice_ms(&h);
        assert!(ms.parse::<u32>().unwrap() > 0, "slice {ms}");
    }

    /// The in-tree submodule shape answers the SAME file — the fix moved the
    /// base, it did not trade one layout for the other.
    #[test]
    fn the_submodule_shape_answers_the_same_header() {
        let nros = zpico_sys();
        let src = nros.join("zenoh-pico/src");
        let store_src = std::env::temp_dir().join("nros-condvar-slice-elsewhere/src");
        let out = std::env::temp_dir();
        let a = condvar_slice_header(&manifest::InterpContext {
            nros: &nros,
            out: &out,
            src: &src,
        });
        let b = condvar_slice_header(&manifest::InterpContext {
            nros: &nros,
            out: &out,
            src: &store_src,
        });
        assert_eq!(a, b);
    }
}

#[cfg(test)]
mod port_include_drift_tests {
    use super::*;

    fn manifest_with(include: &str) -> manifest::PlatformManifest {
        let mut platform = std::collections::BTreeMap::new();
        platform.insert(
            "posix".to_string(),
            manifest::PlatformEntry {
                include: vec![include.to_string()],
                ..Default::default()
            },
        );
        manifest::PlatformManifest {
            platform,
            arch: Default::default(),
        }
    }

    /// phase-349 W2b — the drift gate's negative control, as a unit test. It
    /// used to be a build-stage fixture that shadowed the posix platform file
    /// through `NROS_PLATFORMS_DIR`; the `include` it corrupted lives in the
    /// zenoh descriptor's port rows now, which that override cannot reach, and
    /// a second override for one file is what phase-412 deleted.
    #[test]
    fn the_drift_gate_fires_on_an_include_that_is_not_under_zenoh_pico_src() {
        let src = std::env::temp_dir().join(format!("nros-zpico-drift-{}", std::process::id()));
        let common = src.join("system/common");
        std::fs::create_dir_all(&common).unwrap();
        std::fs::write(common.join("platform.c"), "").unwrap();
        std::fs::create_dir_all(src.join("system/empty")).unwrap();

        let ok = check_port_includes(&manifest_with("system/common"), &src)
            .expect("a real include passes");
        assert_eq!(ok, vec![common.clone()]);

        let err = check_port_includes(&manifest_with("system/unixx"), &src)
            .expect_err("a typo'd include must fail");
        assert!(
            err.contains("[port.posix]") && err.contains("system/unixx"),
            "{err}"
        );

        let err = check_port_includes(&manifest_with("system/empty"), &src)
            .expect_err("an include with no sources must fail");
        assert!(err.contains("no .c files"), "{err}");

        std::fs::remove_dir_all(&src).unwrap();
    }

    /// The real zenoh rows join onto the real platform tree, and every platform
    /// that compiles zenoh-pico through cargo names at least one `include` for
    /// the gate to check. The check against the real zenoh-pico tree itself
    /// runs in `build.rs` on every build; this test needs no submodule.
    #[test]
    fn the_real_port_rows_give_the_drift_gate_something_to_check() {
        let repo = nros_build_paths::repo_root();
        let tree = platform_config::PlatformsTree::load_search_path(
            &platform_config::PlatformsTree::default_search_path(&repo, None),
        )
        .expect("the real platform search path loads");
        let rows = manifest::load_port_rows(&zenoh_port_rows_file(&repo))
            .expect("the zenoh [port.*] rows parse");
        let m = tree.as_platform_manifest(&rows).expect("rows join");
        let with_include = m
            .platform
            .keys()
            .filter(|n| !m.for_platform(n).unwrap().include.is_empty())
            .count();
        assert!(
            with_include >= 7,
            "only {with_include} platforms name an include"
        );
    }
}
