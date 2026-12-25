//! Shared per-sched-task orchestration IR — schema + resolver.
//!
//! This leaf crate holds the small set of `system.toml` types that
//! describe scheduling sched tasks + the [`resolve_sched_tasks`] algorithm that
//! lowers them (with `[[node_overrides]]` applied) into an ordered,
//! per-RTOS **resolved sched task table**. It is depended on by BOTH:
//!
//! - the `nros` CLI (`nros-cli-core`), whose `codegen-system` bakes the
//!   resolved table into `nros-plan.json`, and
//! - the `nros::main!()` proc-macro (`nros-macros`), which resolves the
//!   same table at compile time to emit one task/`Executor` per sched task.
//!
//! Keeping the schema + resolver here is the single source of truth so
//! the build-time and codegen paths can never drift. The crate is pure
//! host code (serde + thiserror); it carries no runtime/`no_std`
//! dependencies.
//!
//! The all-default-sched-task degenerate case (no `[tasks.*]`, no callback
//! groups) resolves to a single synthesized `"default"` sched task — the
//! single-task shape that ships today.
//!
//! ## Board key mapping
//!
//! [`board_path_for`] is also kept here as the **single source of truth**
//! for the `deploy`-key → board-ZST-path mapping, consumed by both
//! `nros-macros` and `nros-cli-core`. See [`board_path_for`].

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[cfg(test)]
mod test_scratch;

// phase-296 W5.13 follow-up — the RTOS realizer + its model→MapperInput adapter
// moved here from `nros-cli-core` so BOTH consumers (the CLI's codegen-system
// AND the `nros::main!` proc-macro) can DERIVE a schedule from the contract
// layer, not just resolve authored sched tasks. No behavior change vs the old
// `nros_cli_core::orchestration::{mapper_input, rtos_realizer}` location.
/// Refuse a blocking call to a level that
/// cannot preempt the client.
// RFC-0151 D6: the driver (`nros-rt-driver`) names the model type through this crate,
// so the ros-launch-manifest tag is stated once.
pub use ros_launch_manifest_model;
/// A sched task's authored priority: a level, or `default`, the scheduler's
/// default policy (rlm v0.3.66). Re-exported so every consumer of
/// [`SchedTaskRtosSpec`] names one type.
pub use ros_launch_manifest_sched::types::{Priority, Uclamp};

/// The number a [`Priority`] sorts and allocates as. A level is itself;
/// `default` reads as 0, which on the host is what the Linux board gives a
/// sched task with no real-time level (`SCHED_OTHER`), below every
/// `SCHED_FIFO` level. On an RTOS 0 is a real level, so
/// [`resolve_sched_tasks`] refuses `default` there before anything runs at it.
pub fn priority_level(p: Priority) -> i64 {
    p.level().unwrap_or(0)
}
pub mod blocking_calls;
pub mod image_facts;
pub mod type_descriptor_sizing;
// Issue 2704 -- the runtime's own interface types, one table for both roads.
pub mod runtime_interface_types;
// issue 1676 — the contract-monitor rows, shared by the CLI's C/C++ emitters
// and the `nros::main!` proc-macro (which cannot dep `nros-cli-core`).
pub mod contract_monitors;
// GitHub #7573.
pub mod qos_deadline;
// GitHub #7749 -- the weakly-hard callbacks' miss windows.
pub mod miss_window;
// GitHub #7325 -- a model's E2E protection lowered to companion rows.
pub mod e2e_companion;
// phase-446 W6 -- the parameters each node's contract declares, in the one
// shape the C++ header renderer and the `nros::main!` expansion both read.
/// How many cores one image's kernel schedules.
pub mod cores;
pub mod declared_params;
pub mod derive;
// issue 0257 — model-derived executor callback-table sizing, shared by the
// proc-macro entry bake and the CLI's codegen-system so the two agree on the
// count, the derivation and the over-capacity diagnostic.
pub mod clock_offset;
pub mod executor_sizing;
// GitHub #7291 (rlm K34) -- a subscriber's fault reaction:
// how the violation starts its path (triggered or polled) and the hop
// `within` bounds.
pub mod fault_reaction;
/// A hazard's FTTI checked against what the image runs.
pub mod ftti_budget;
pub mod ftti_realized;
pub mod horizons;
// phase-445 W3 (RFC-0098 D3/D5/D8) — the ONE reader of what a single-package
// leaf deploys to (`<leaf>/system.toml`, with the retiring manifest keys as a
// deletable fallback), shared by the proc-macro and the CLI.
// Issue 1766 — which capability axes its `[system] features` declares, and
// what each lowers to on a Form-1 entry.
/// The entry package's name and an owned entry's adapter
/// crate name, shared by the CLI and `nros::main!`.
pub mod entry_names;
// issue 2432 - the derived schedule's callback-group INPUT and the line each
// road prints about it, in one spelling for C/C++, codegen-system and nros::main!.
pub mod entry_groups;
// Issue 2638 -- the baked text of a launch parameter value.
pub mod launch_param_text;
pub mod leaf_capabilities;
pub mod leaf_system;
// RFC-0144 D2 -- `[image.<id>] link`.
/// Preemption levels derived from the ranks,
/// the callback records and the image's cap; the response-time analysis.
pub mod levels;
// RFC-0150 S7 (phase-601 W7): response-time analysis for one core, a
// verdict per callback.
// #6457: one evidence scale, an execution time's level among them.
pub mod evidence;
pub mod link_mode;
pub mod mapper_input;
pub mod rta;
// rlm's proved check of a response-time bound (`Check.answer`), ported.
pub mod rta_check;
// #6310: how far each C can grow before a verdict changes.
pub mod sensitivity;
// phase-462 W4 -- a contract mode lowered to a variant of the monitor tables.
pub mod mode_variants;
// phase-330 W3.b — the ONE place that decides where a SystemModel is read
// from, shared by the proc-macro, `nros-build` and (via its default) cmake.
pub mod model_location;
// phase-556 W13 -- the ONE decision of which node interfaces (parameter
// services, `/rosout`) an image gets; every features reader routes through it.
pub mod node_interfaces;
// RFC-0146 D1/D2 (phase-578 W6.a) — `[image.<id>.test]`, parsed one way.
pub mod image_test;
// issue 1895 — `[system] default_launch` + `[[model]]`, parsed one way.
pub mod system_launch;
// RFC-0103 D10 (phase-497 W1) — `[network.*]` + `[image.<id>.net.<if>]`, parsed one way.
pub mod system_net;
// RFC-0118 D4/D5/D7 (phase-529 W1) — `[board|image.flash]`, `[board|image.console]`,
// `prepare` steps and command templates, parsed one way for both levels.
pub mod target_exec;
/// Target facts in a model: which target its `measured:` facts hold for
/// (rlm register K20), and the one reader of a timer path's jitter.
pub mod target_facts;
// RFC-0150 §6.3, §6.5: an IP interface's facts, `[net.<name>]`.
pub mod net_link;
// phase-601 W13 (RFC-0150 §6.3, §6.5): one delay and loss rule per transport
// component kind, and a hop's bound as the sum of its stages (S3).
pub mod guard_hops;
pub mod transport_delay;
// phase-486 W1 (RFC-0060 amendment 2026-10-10) — the nano-ros facts that do
// not belong in the SystemModel, written as `nros.toml` beside it.
pub mod overlay;
// phase-454 W7 (RFC-0100 D8) — the contract and `qos_overrides.*` are two
// statements about ONE fact, so any divergence is a build error naming both
// sites. Here rather than in the CLI because BOTH producers must ask: the
// `nros::main!` proc-macro cannot dep `nros-cli-core`, and a check on one of
// two roads is the shape issue 1199 names.
pub mod qos_agreement;
// issue 0303 — the ONE lowering of `qos_overrides.*` params into baked codes,
// shared by the CLI's entry emitters and the nros::main! proc-macro, and
// fail-loud on anything it cannot lower.
pub mod qos_override;
// phase-486 W8 — the `system.toml` tables nano-ros retired (`[deploy.*]`,
// `[param_services]`), refused by every reader with one message.
pub mod retired_tables;
// phase-516 W1a (RFC-0074 enforcement point 1) — the router `downsampling`
// rule a declared arrival curve lowers to, written beside the model.
pub mod router_rule;
// RFC-0109 D8 (phase-514 W3) — the session properties an image bakes from
// its bringup's RMW file, as the one backend-neutral text the CLI hands the
// build (`NROS_SESSION_PROPERTIES`).
pub mod session_properties;
// phase-459 W4 (issue 1427, RFC-0079) - the board's priority ADDRESS PLAN,
// which the realizer allocates a derived sched task out of. Without it `realize_rtos`
// mapped dense rank 0 onto the kernel's most urgent number, which on Zephyr
// sits above the transport threads that feed the application.
pub mod priority_plan;
// phase-521 W8 (a) (RFC-0113 D9) - the PX4 work queues a sched task maps onto.
pub mod px4;
pub mod rtos_realizer;
pub mod sidecar_slots;
// GitHub #7683 -- the launch variants a sidecar reader with no instance folds.
pub mod sidecar_variants;
// RFC-0079's table - a sched task's spin period, derived from its members' releases.
/// Each callback's budget request, β(κ) (S5).
pub mod budget_request;
/// Callback urgency projected from the path ranking (S4).
pub mod callback_rank;
/// The callback record per callback, and the
/// refusal of an unanalysable input on a safety image.
pub mod callback_record;
// phase-601 W13 (RFC-0150 §6.5): a CAN bus as one shared resource.
pub mod can_bus;
/// Core placement on a multicore target, gated by the response-time
/// analysis.
pub(crate) mod placement;
/// How each preemption level is realized on the port (S6).
pub mod realization;
// RFC-0150 S2: callbacks to groups, sched tasks and cores, and the
// exclusion and non-preemption relations.
pub mod dispatch;
pub mod spin_period;
// phase-462 W2 - the contract's `on_violation` and a sched task's `deadline_policy`
// are two statements about one fact, in `qos_agreement`'s shape. Here for the
// same reason that one is: both producers of a baked sched task table must ask, and
// the proc-macro road cannot dep `nros-cli-core`.
/// A board's timing facts (its kernel tick), beside its WCET profile.
pub mod timing_profile;
pub mod violation_agreement;
/// Declared WCETs, keyed per named measurement profile.
pub mod wcet;

// =============================================================================
// Board key → board ZST path mapping
// =============================================================================

/// Board deployment key → canonical Rust ZST path (double-colon-prefixed,
/// ready for `syn::parse_str` or direct string inclusion in generated code).
///
/// This is the **single source of truth** for the board-key → board-crate
/// mapping, consumed by BOTH:
///
/// - `nros-macros` (`nros::main!(deploy = "…")`) — wraps the returned string
///   in `syn::parse_str::<syn::Path>()` to emit a `BoardEntry` impl call, and
/// - `nros-cli-core` (`nros codegen entry --lang rust`) — includes the string
///   directly in the emitted `main.rs` body.
///
/// Adding a new board requires ONE edit here, not two. Aliases (e.g.
/// `"mps2-an385-freertos"` for `"freertos"`) are normalised here so callers
/// need no extra translation.
///
/// Keys match the board words an `[image.<id>] board` names.
/// The canonical framework names an `nros` board may declare.
///
/// The SSoT for "which entry shape does this board want". Kept as
/// strings rather than an enum because the two consumers model it differently:
/// `nros-macros` maps to an emit shape (it also has a `Zephyr`
/// variant), `nros ws check` maps to a lint matrix. What must NOT differ is
/// the accepted SET and its spelling, which is why parsing lives here.
///
/// `px4`: PX4 owns `main` and every thread, so a
/// PX4 image's entry is GENERATED C++ (one `ScheduledWorkItem` per sched task, on the
/// work queue [`px4::px4_work_queues`] picks), and `nros::main!` has no shape
/// for it — see [`CPP_ONLY_FRAMEWORKS`].
// RFC-0112 D5, phase-562 W8.
/// The list holds only values a user may CHOOSE
/// with `[image.<id>] framework`. `zephyr` left it: it is an entry shape the
/// board's platform imposes ([`ENTRY_SHAPES`]), and [`image_framework`]
/// refuses it on an image.
pub const FRAMEWORKS: &[&str] = &["owned-spin", "rtic", "px4"];

/// Frameworks in [`FRAMEWORKS`] whose entry is generated C++ only, each with
/// the reason `nros::main!` refuses it. Everything else in [`FRAMEWORKS`] has a
/// Rust emit shape (`nros-macros` holds that both ways).
// RFC-0113 D9.
// user-surface: table
pub const CPP_ONLY_FRAMEWORKS: &[(&str, &str)] = &[(
    "px4",
    "a PX4 image's entry is generated C++ (one `px4::ScheduledWorkItem` per sched task, \
     each on its own PX4 work queue), because PX4 owns `main` and every thread; \
     `nros::main!` has no PX4 shape",
)];

/// Frameworks in [`FRAMEWORKS`] whose entry registers none of the runtime's
/// parameter or lifecycle services, each with the reason. An image booting one
/// of them cannot serve the stock node interfaces, so it does not get them by
/// default ([`node_interfaces::entry_default`]); stating them is still refused
/// by `nros::main!`, never dropped. Everything else in [`FRAMEWORKS`], and every
/// entry shape in [`ENTRY_SHAPES`], registers them.
// Issue 2772: the stock default reached an RTIC image that had not opted out,
// and its own refusal then stopped the build.
// user-surface: table
pub const FRAMEWORKS_WITHOUT_NODE_SERVICES: &[(&str, &str)] = &[(
    "rtic",
    "the RTIC entry splices the nodes into a framework `#[init]` and emits neither \
     the parameter nor the lifecycle services",
)];

/// Why an image booting `name` cannot serve the runtime's parameter or
/// lifecycle services, if it cannot.
pub fn framework_without_node_services(name: &str) -> Option<&'static str> {
    FRAMEWORKS_WITHOUT_NODE_SERVICES
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, r)| *r)
}

/// Why `nros::main!` refuses `name`, if it is a C++-only framework.
pub fn cpp_only_framework_reason(name: &str) -> Option<&'static str> {
    CPP_ONLY_FRAMEWORKS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, r)| *r)
}

/// Framework names this repo ACCEPTED once and now refuses, each with what to
/// do instead. Both consumers of [`FRAMEWORKS`] ask [`retired_framework_hint`]
/// before reporting a name as unknown, so a retired name gets its reason rather
/// than a bare "not a known framework".
///
/// `embassy`: the `nros::main!` branch had no board
/// and no CI cell since `embassy-stm32f4` was removed, and what it
/// emitted relied on board methods no trait declared.
///
/// `esp32`: its one board, the ESP32-C3 under
/// QEMU, had no receive interrupt and no one-shot timer behind a wake object,
/// so an executor on it could not park; the board retired rather than keep the
/// receive-blocking wait.
// user-surface: table
pub const RETIRED_FRAMEWORKS: &[(&str, &str)] = &[
    // issue 2134.
    (
        "embassy",
        "`embassy` is no longer an `nros::main!` framework: drive the \
         executor from your own `#[embassy_executor::main]` task instead — open the \
         `Executor`, create the nodes, and loop `spin_some` with an `embassy_time` \
         yield. See book/src/background/execution-model.md",
    ),
    // RFC-0113 D5 and its coverage table; issue 1525.
    (
        "esp32",
        "`esp32` is no longer an `nros::main!` framework: its one board \
         (`esp32-c3-baremetal`) is retired because it cannot keep the real-time \
         wait promise (no receive interrupt or one-shot timer behind a wake object)",
    ),
];

/// The reason a retired framework name is refused, if `name` is one.
pub fn retired_framework_hint(name: &str) -> Option<&'static str> {
    RETIRED_FRAMEWORKS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, h)| *h)
}

/// Is `name` a framework this repo understands?
///
/// Callers use this to reject an unknown `[package.metadata.nros.board]
/// framework = "…"` LOUDLY. Before the fix an unrecognised value fell
/// through to `OwnedSpin`, which is not a diagnostic — it is a silently wrong
/// entry shape that links and then does not do what the framework was for.
pub fn is_known_framework(name: &str) -> bool {
    FRAMEWORKS.contains(&name)
}

/// Every key that selects the HOST board — its descriptor's `names`
/// (`packages/boards/linux/nros-board.toml`), and nothing else.
///
/// The host board is Linux-only, so its one name is
/// `linux`; `native` (every general-purpose host) was dropped and is refused
/// with a hint (`nros_entry_lower::retired_board_key_hint`), and `posix` is the
/// PLATFORM, no board's name. Every "is this the host?" question asks
/// [`is_host_board_key`] rather than spelling its own match: three sites once
/// spelled `"native" | "posix"` while the descriptor said otherwise.
/// `nros-cli-core/tests/board_key_table.rs` holds this list, `BOARD_PATHS`,
/// the entry family table, the sdk index's `[board.*]` keys and the
/// descriptor's `names` to one set.
pub const HOST_BOARD_KEYS: &[&str] = &["linux"];

/// Whether `key` selects the host board. See [`HOST_BOARD_KEYS`].
pub fn is_host_board_key(key: &str) -> bool {
    HOST_BOARD_KEYS.contains(&key)
}

// Issue 2852 (phase-589 W5): the host-board invariant is "posix, hosted, and
// no target triple"; a cross triple makes a Linux board a cross board.
/// The Linux boards that are NOT the host: the same runtime
/// (`nros-board-linux`, the posix platform, a hosted `main`) cross-built for
/// another target, such as `linux-aarch64-musl`. Each is one descriptor whose
/// `[[board]]` states a target triple. They are never [`is_host_board_key`]:
/// their image is not a host process.
pub const LINUX_CROSS_BOARD_KEYS: &[&str] = &["linux-aarch64-musl"];

/// Whether `key` selects a board whose runtime is `nros-board-linux`: the
/// host board or a Linux cross board.
pub fn is_linux_board_key(key: &str) -> bool {
    is_host_board_key(key) || LINUX_CROSS_BOARD_KEYS.contains(&key)
}

// RFC-0111 D2.
/// The framework a board boots when its descriptor lists none.
pub const DEFAULT_FRAMEWORK: &str = "owned-spin";

// RFC-0112 D5, phase-562 W8.
/// Entry shapes a board's PLATFORM imposes, which no image chooses.
///
/// A Zephyr board's descriptor says `entry_kind = "zephyr-staticlib"`: Zephyr
/// owns `main`, so the entry is a `rust_main` staticlib export whatever the
/// image says. `nros::main!` still dispatches on the shape, but it reads it
/// from the BOARD ([`BoardBoot::entry_shape`]), never from the image's
/// `framework`. The shapes an image chooses are [`IMAGE_ENTRY_SHAPES`].
pub const ENTRY_SHAPES: &[&str] = &["zephyr"];

// GitHub #7640 (RFC-0032 §3, RFC-0113 D1).
/// Entry shapes an IMAGE chooses, with `[image.<id>] entry_shape`, each
/// refused where the board cannot boot it ([`image_entry_shape`]). The other
/// half of the entry-shape table: [`ENTRY_SHAPES`] are the ones a board's
/// platform imposes.
///
/// `start-stop`: the image is a staticlib inside a host process that owns
/// `main`, its exit and its signals, and it exports `nros_app_start` /
/// `nros_app_stop` instead of a `main`. nano-ros still owns its sched-task
/// threads (Shape A), so it composes only with `owned-spin`. A board boots
/// it when its descriptor lists it in `entry_shapes`.
pub const IMAGE_ENTRY_SHAPES: &[&str] = &["start-stop"];

/// The entry shape an image chose, checked against what the board boots.
///
/// `declared` is `[image.<id>] entry_shape`; `framework` is the image's
/// resolved framework or board-imposed shape ([`image_framework`]);
/// `board_shapes` is the board descriptor's `entry_shapes`, `None` when no
/// descriptor reached the caller. `Ok(None)` when the image names none.
pub fn image_entry_shape(
    declared: Option<&str>,
    framework: &str,
    board_shapes: Option<&[&str]>,
) -> Result<Option<&'static str>, String> {
    let Some(d) = declared.map(str::trim).filter(|d| !d.is_empty()) else {
        return Ok(None);
    };
    let Some(shape) = IMAGE_ENTRY_SHAPES.iter().copied().find(|s| *s == d) else {
        let imposed = if ENTRY_SHAPES.contains(&d) {
            " (the board's platform decides that one; an image never states it)"
        } else {
            ""
        };
        return Err(format!(
            "`entry_shape = \"{d}\"` is not an entry shape an image chooses{imposed}. Known: {}",
            IMAGE_ENTRY_SHAPES.join(", ")
        ));
    };
    if framework != DEFAULT_FRAMEWORK {
        return Err(format!(
            "`entry_shape = \"{shape}\"` runs nano-ros's own sched-task threads inside a host \
             process, so it composes with `framework = \"{DEFAULT_FRAMEWORK}\"` only; this image \
             boots `{framework}`"
        ));
    }
    let Some(board_shapes) = board_shapes else {
        return Err(format!(
            "`entry_shape = \"{shape}\"`: no board descriptor reached this step (`{BOARD_DESCRIPTOR_ENV}` \
             is unset), so whether the board boots it is unknown. `nros build` names it."
        ));
    };
    if !board_shapes.contains(&shape) {
        return Err(format!(
            "`entry_shape = \"{shape}\"`: this board cannot boot it (its descriptor's \
             `entry_shapes` does not list it). It boots: {}",
            if board_shapes.is_empty() {
                "no image-chosen entry shape".to_string()
            } else {
                board_shapes.join(", ")
            }
        ));
    }
    Ok(Some(shape))
}

// RFC-0111 D1.
/// Names an image may not write as its `framework` because the board decides
/// them: the [`ENTRY_SHAPES`], and `esp32`, the entry shape of a
/// board that has since retired.
const BOARD_DECIDED: &[&str] = &["zephyr", "esp32"];

/// What a board says about how its images boot, as [`image_framework`] reads
/// it.
///
/// The CLI builds it from the board descriptor (`frameworks`, and
/// `entry_kind = "zephyr-staticlib"` for the Zephyr shape). `nros::main!` has
/// no descriptor and builds it from what it already reads: the board key's
/// family (`nros_entry_lower`, which `nros-cli-core/tests/board_key_table.rs`
/// holds to every descriptor's `entry_kind` and `frameworks`) and, for an
/// out-of-tree board, the crate's `NROS_BOARD_FRAMEWORK`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BoardBoot<'a> {
    // RFC-0111 D2.
    /// The frameworks the board can boot, first = the default.
    /// Empty means `[DEFAULT_FRAMEWORK]`, as for a descriptor with no
    /// `frameworks` key.
    pub frameworks: &'a [&'a str],
    /// The entry shape the board's platform imposes, if any
    /// ([`ENTRY_SHAPES`]). When set, the board decides and the image states
    /// no `framework`.
    pub entry_shape: Option<&'a str>,
}

/// Board WORDS that still carry a framework choice inside the word, each with
/// the framework list the word stands for.
///
/// TRANSITIONAL: deleted when the word retires. `rtic-mps2-an385` is still one
/// of the mps2-an385 bare-metal descriptor's `names`. The descriptor lists
/// `frameworks = ["owned-spin", "rtic"]`, so the canonical spelling is
/// `board = "mps2-an385-baremetal"` + `framework = "rtic"`, which every
/// in-tree RTIC image now uses; an image that still writes the old word reads
/// it as a one-framework board that boots RTIC, so it does not change
/// behaviour. It is the last framework fact keyed on a board word.
//
// phase-562: W4 migrated the images, W5 deletes this table, the word's row in
// `BOARD_PATHS` and its descriptor name, and adds the refusal (RFC-0111 D4).
pub const TRANSITIONAL_FRAMEWORK_KEYS: &[(&str, &[&str])] = &[("rtic-mps2-an385", &["rtic"])];

impl<'a> BoardBoot<'a> {
    /// The boot facts of the board an image names by `key`, given the list its
    /// descriptor (or, out of tree, its crate) states and the entry shape its
    /// platform imposes. A key in [`TRANSITIONAL_FRAMEWORK_KEYS`] replaces the
    /// list. That step goes when the table does.
    #[must_use]
    pub fn for_key(key: &str, frameworks: &'a [&'a str], entry_shape: Option<&'a str>) -> Self {
        let frameworks = TRANSITIONAL_FRAMEWORK_KEYS
            .iter()
            .find(|(k, _)| *k == key)
            .map_or(frameworks, |(_, list)| *list);
        BoardBoot {
            frameworks,
            entry_shape,
        }
    }
}

// RFC-0111 D2/D3 (phase-562 W3).
/// The boot facts a board DESCRIPTOR file states (`frameworks`,
/// `entry_types`), read from the file itself.
///
/// The CLI reads the same two keys through its typed descriptor. This reader
/// is for a consumer that has the descriptor FILE and not the CLI, which is
/// `nros::main!`: the cargo road hands every image its board descriptor as
/// [`BOARD_DESCRIPTOR_ENV`]. `nros-cli-core/tests/board_key_table.rs` holds the
/// two readers to one answer over every shipped descriptor, so the descriptor
/// stays the one place the list is written.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DescriptorBoot {
    /// `frameworks`, in order (first = the default). Empty when the key is
    /// absent, which [`image_framework`] reads as `[DEFAULT_FRAMEWORK]`.
    pub frameworks: Vec<String>,
    /// `entry_types`: framework -> the board crate's type for it.
    pub entry_types: BTreeMap<String, String>,
    // GitHub #7640.
    /// `entry_shapes`: the image-chosen entry shapes ([`IMAGE_ENTRY_SHAPES`])
    /// the board boots. Empty when the key is absent.
    pub entry_shapes: Vec<String>,
    // Issue 3049 -- read so an out-of-tree board has a family at all.
    /// `platform`: the software platform (`zephyr`, `freertos`, …). It is
    /// what decides the board's RTOS family, for an in-tree board and an
    /// out-of-tree one alike, never the in-tree key list.
    pub platform: Option<String>,
    // GitHub #7058.
    /// `[board.sched] priorities`: how many priorities the board's kernel
    /// has, when the descriptor states it.
    pub priorities: Option<u16>,
}

/// The environment variable naming an image's board descriptor file on the
/// cargo road (a `relative = true` `[env]` row the CLI writes).
pub const BOARD_DESCRIPTOR_ENV: &str = "NROS_BOARD_TOML";

impl DescriptorBoot {
    /// Read the `[[board]]` entry of a descriptor file that answers to `key`.
    ///
    /// The entry is matched by `names`; a file with exactly one `[[board]]`
    /// answers for any key (the CLI already chose this file for the image).
    /// `Ok(None)` when no entry matches. A key of the wrong type is an error,
    /// never a silent default.
    pub fn read(text: &str, key: &str) -> Result<Option<Self>, String> {
        const NOT_LIST: &str = "`frameworks` is not a list of strings";
        const NOT_TABLE: &str = "`entry_types` is not a table of strings";
        let doc: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
        let boards: Vec<&toml::Table> = doc
            .get("board")
            .and_then(toml::Value::as_array)
            .map(|a| a.iter().filter_map(toml::Value::as_table).collect())
            .unwrap_or_default();
        let answers = |b: &toml::Table| {
            b.get("names")
                .and_then(toml::Value::as_array)
                .is_some_and(|ns| ns.iter().any(|n| n.as_str() == Some(key)))
        };
        let board = match boards.iter().copied().find(|b| answers(b)) {
            Some(b) => b,
            None if boards.len() == 1 => boards[0],
            None => return Ok(None),
        };
        let mut out = DescriptorBoot::default();
        if let Some(v) = board.get("frameworks") {
            for f in v.as_array().ok_or(NOT_LIST)? {
                out.frameworks.push(f.as_str().ok_or(NOT_LIST)?.to_string());
            }
        }
        if let Some(v) = board.get("entry_types") {
            for (fw, ty) in v.as_table().ok_or(NOT_TABLE)? {
                out.entry_types
                    .insert(fw.clone(), ty.as_str().ok_or(NOT_TABLE)?.to_string());
            }
        }
        if let Some(v) = board.get("entry_shapes") {
            const NOT_SHAPES: &str = "`entry_shapes` is not a list of strings";
            for f in v.as_array().ok_or(NOT_SHAPES)? {
                out.entry_shapes
                    .push(f.as_str().ok_or(NOT_SHAPES)?.to_string());
            }
        }
        if let Some(v) = board.get("platform") {
            out.platform = Some(v.as_str().ok_or("`platform` is not a string")?.to_string());
        }
        if let Some(v) = board.get("sched").and_then(|s| s.get("priorities")) {
            out.priorities = Some(
                v.as_integer()
                    .and_then(|n| u16::try_from(n).ok())
                    .filter(|n| *n > 0)
                    .ok_or("`[board.sched] priorities` is not a positive count")?,
            );
        }
        Ok(Some(out))
    }

    /// `entry_shapes` as a borrowed list, for [`image_entry_shape`].
    #[must_use]
    pub fn entry_shape_list(&self) -> Vec<&str> {
        self.entry_shapes.iter().map(String::as_str).collect()
    }

    /// `frameworks` as the borrowed list [`BoardBoot::for_key`] takes.
    #[must_use]
    pub fn framework_list(&self) -> Vec<&str> {
        self.frameworks.iter().map(String::as_str).collect()
    }
}

/// The board type an image of board `key` names for `framework`: the
/// descriptor's `entry_types` row for that framework, in the crate
/// [`board_path_for`] names, else [`board_path_for`]'s own type. `None` for a
/// key the table does not know.
///
/// A board keeps one [`BOARD_PATHS`] row. A board that boots two frameworks
/// with two types states the type per framework in its descriptor
/// (`entry_types = { owned-spin = "Mps2An385", rtic = "RticMps2An385" }`).
#[must_use]
pub fn board_type_for(
    key: &str,
    framework: &str,
    entry_types: &BTreeMap<String, String>,
) -> Option<String> {
    let path = board_path_for(key)?;
    match entry_types.get(framework) {
        None => Some(path.to_string()),
        Some(ty) => {
            let (krate, _) = path.rsplit_once("::")?;
            Some(format!("{krate}::{}", ty.trim()))
        }
    }
}

/// The entry framework, or platform entry shape, an image boots. This is the
/// ONE answer to "which framework": the proc-macro, the CLI's
/// entry-surface features and the Rust entry pack all ask it.
///
/// - The board imposes a shape ([`BoardBoot::entry_shape`]): that shape, and a
///   `framework` the image states is refused, because the board decides.
/// - Otherwise an absent `declared` gets the board's first framework.
/// - `zephyr` and `esp32` are refused saying the board decides them; a retired name gets its reason
///   ([`RETIRED_FRAMEWORKS`]); an unknown name lists [`FRAMEWORKS`]; a known
///   name the board does not boot lists the board's frameworks.
///
/// Returns the canonical `'static` spelling.
pub fn image_framework(
    declared: Option<&str>,
    board: &BoardBoot<'_>,
) -> Result<&'static str, String> {
    let declared = declared.map(str::trim).filter(|d| !d.is_empty());
    if let Some(shape) = board.entry_shape {
        let Some(shape) = ENTRY_SHAPES.iter().copied().find(|s| *s == shape) else {
            return Err(format!(
                "the board states entry shape `{shape}`, which this version of nano-ros has \
                 no entry for. Known entry shapes: {}",
                ENTRY_SHAPES.join(", ")
            ));
        };
        if let Some(d) = declared {
            return Err(format!(
                "`framework = \"{d}\"`: this board's platform decides its entry shape \
                 (`{shape}`), so an image on it states no `framework`. Remove the line."
            ));
        }
        return Ok(shape);
    }
    let mut list: Vec<&'static str> = Vec::new();
    for f in board.frameworks {
        let canon = FRAMEWORKS.iter().copied().find(|k| k == f).ok_or_else(|| {
            format!(
                "the board lists `{f}` among its frameworks, which is not a framework an \
                 image can boot. Known frameworks: {}",
                FRAMEWORKS.join(", ")
            )
        })?;
        list.push(canon);
    }
    if list.is_empty() {
        list.push(DEFAULT_FRAMEWORK);
    }
    let Some(d) = declared else {
        return Ok(list[0]);
    };
    if BOARD_DECIDED.contains(&d) {
        let retired = retired_framework_hint(d)
            .map(|h| format!(" ({h})"))
            .unwrap_or_default();
        return Err(format!(
            "`framework = \"{d}\"` is not a framework an image chooses: the board decides \
             it, from its platform{retired}. Remove the line. This board boots: {}",
            list.join(", ")
        ));
    }
    if let Some(hint) = retired_framework_hint(d) {
        return Err(format!("`framework = \"{d}\"`: {hint}"));
    }
    let Some(canon) = FRAMEWORKS.iter().copied().find(|k| *k == d) else {
        return Err(format!(
            "`framework = \"{d}\"` is not a known framework. Known frameworks: {}",
            FRAMEWORKS.join(", ")
        ));
    };
    if !list.contains(&canon) {
        return Err(format!(
            "`framework = \"{d}\"`: this board does not boot it. It boots: {}",
            list.join(", ")
        ));
    }
    Ok(canon)
}

/// Every board key the Rust pack resolves, the board ZST it names, and whether
/// an entry built for it links `std`.
///
/// A TABLE rather than a `match`, so the key set is data: the
/// proc-macro's "Known boards" message is derived from it rather than
/// hand-written beside it, and `nros-cli-core/tests/board_key_table.rs` checks
/// every key here against `nros_entry_lower::BOARD_KEYS` (the key → family
/// table) so the two cannot disagree about which RTOS a key names. The ZST
/// PATH stays here: it is Rust-pack spelling, not a neutral fact.
///
/// The third column is `links_std`, a COLUMN and not a second
/// table so that a new key cannot be added without answering the question.
/// It restates, for the two Rust producers, what the board descriptor already
/// says as `entry_kind`: `hosted-main` ⟺ the entry crate is an ordinary hosted
/// binary that links libstd, while `board-run` / `zephyr-staticlib` ⟺
/// `builder::entry` writes `#![no_std]` at the top of the entry TU. A `false`
/// row therefore means "an emitter may not name a `std::` path in this entry",
/// which is a stronger statement than any `target_os` predicate can make:
/// `no_std` is orthogonal to the target OS, so a bare `cargo build` of such a leaf
/// for the HOST still has no `std` in its crate root. That was a real bug:
/// `nros::main!` emitted the hosted spin helpers into a bare-metal leaf and the
/// leaf could not be compiled by hand at all.
/// `nros-cli-core/tests/board_key_table.rs` checks the column against the
/// descriptors' `entry_kind`, so the two cannot drift.
///
/// Rows, grouped:
/// - FreeRTOS — MPS2-AN385 Cortex-M3, and the POSIX port (`freertos-posix`).
///   The board ZST impls `BoardEntry`.
/// - NuttX: ONE crate, two witnesses. Both keys resolve to the
///   SAME ZST: the board marker only selects trait impls, and those never
///   differed between arm virt and rv-virt (the arch delta is defconfig +
///   toolchain DATA). The keys stay distinct because they select the
///   `[[board]]` descriptor — and therefore the target triple — not the type.
/// - Zephyr: Zephyr owns `main`; the board ZST implements no
///   `BoardEntry`, and its network wait is an inherent method (the
///   ~~`NetworkWait`~~ trait was removed). The proc-macro routes through
///   `Framework::Zephyr` and emits a `rust_main` staticlib export.
/// - RTIC: the RTIC entry surface moved INTO
///   `nros-board-mps2-an385` (its `rtic` feature); the ZST kept its name. The
///   deploy key stays distinct because the two entry shapes are distinct — this
///   one routes through the RTIC framework emit.
/// - Bare metal: pure (no-RTOS) MPS2-AN385 direct-exec board.
///   Board ZST impls `nros_platform::BoardEntry`. Distinct from the RTIC
///   row, which routes through the RTIC framework emit.
///
/// The three STM32F4 keys (`stm32f4`, `rtic-stm32f4`,
/// `embassy-stm32f4`) left with their board crates. Unlike W6.a's RTIC
/// key, no key survives: the ZSTs are gone, not moved, so an
/// entry naming one must fail to resolve rather than silently pick another
/// board. Out-of-tree replacements supply their own `board_crate` — see
/// `book/src/extending/add-a-board.md`.
pub const BOARD_PATHS: &[(&str, &str, bool)] = &[
    // The host board's descriptor `names`, exactly: see [`HOST_BOARD_KEYS`].
    ("linux", "::nros_board_linux::LinuxBoard", true),
    // The Linux cross boards: see [`LINUX_CROSS_BOARD_KEYS`].
    ("linux-aarch64-musl", "::nros_board_linux::LinuxBoard", true),
    (
        "freertos",
        "::nros_board_mps2_an385_freertos::Mps2An385",
        false,
    ),
    (
        "mps2-an385-freertos",
        "::nros_board_mps2_an385_freertos::Mps2An385",
        false,
    ),
    // phase-548 W1 — the FreeRTOS POSIX port, a host process. `false` for
    // issue 1759's reason (threadx-linux below): the entry is `#![no_std]` +
    // `#![no_main]` (`entry_kind = "board-run"`) and glibc's crt0 calls the
    // C-ABI `main` the macro emits. Before this row the key missed, and the
    // platform word `freertos` above answered with the mps2 crate.
    (
        "freertos-posix",
        "::nros_board_freertos_posix::FreertosPosix",
        false,
    ),
    // #6203 — the MPS3-AN536 (Cortex-R52) twin, both of its descriptor names.
    // Until then the keys were C/C++-only: the board crate implemented none of
    // the board traits, so a Rust image on it failed in the generated entry.
    (
        "mps3-an536-freertos",
        "::nros_board_mps3_an536_freertos::Mps3An536",
        false,
    ),
    (
        "an536",
        "::nros_board_mps3_an536_freertos::Mps3An536",
        false,
    ),
    // issue 1759 — `false` although it builds for the HOST triple: the entry is
    // `#![no_std]` + `#![no_main]` (descriptor `entry_kind = "board-run"`), glibc's
    // crt0 calls the C-ABI `main` the macro emits, and nothing links libstd. The
    // triple is not the question; whether the entry CRATE has `std` is.
    (
        "threadx-linux",
        "::nros_board_threadx_linux::ThreadxLinux",
        false,
    ),
    // Issue 1902 — `threadx-riscv64` is the descriptor's own name for this
    // board; the catalog accepted it and both entry tables lacked it.
    (
        "threadx-riscv64",
        "::nros_board_threadx_qemu_riscv64::ThreadxQemuRiscv64",
        false,
    ),
    // `threadx-qemu-riscv64` was a key for this ZST until issue 2101: it named
    // the emulator (RFC-0093 R3), and `nros::main!` refuses it naming
    // `rv-virt-threadx` (`nros_entry_lower::RETIRED_BOARD_KEYS`).
    (
        "rv-virt-threadx",
        "::nros_board_threadx_qemu_riscv64::ThreadxQemuRiscv64",
        false,
    ),
    // NuttX is `target_os = "nuttx"` and the family is `no_std` since
    // phase-359 W7 — the entry leaves carry `#![no_std]` + `#![no_main]` and
    // the macro emits the C-ABI `main` directly, because libstd's `lang_start`
    // is no longer there to wrap a Rust one.
    ("nuttx", "::nros_board_nuttx_qemu::NuttxQemu", false),
    (
        "qemu-armv7a-nuttx",
        "::nros_board_nuttx_qemu::NuttxQemu",
        false,
    ),
    ("nuttx-riscv", "::nros_board_nuttx_qemu::NuttxQemu", false),
    ("rv-virt-nuttx", "::nros_board_nuttx_qemu::NuttxQemu", false),
    // `links_std` is FALSE even though native_sim compiles for the host
    // triple: the entry is a `#![no_std]` staticlib (Zephyr owns `main`), and
    // `zephyr/CMakeLists.txt` appending `,std` to the feature list makes `std`
    // REACHABLE, never present in the crate root. Issue 0589 is the other half
    // of the same fact.
    //
    // ONE key for this board. `native_sim/native/64` was a second one from
    // phase-445 W5 until issue 1519: it is Zephyr's id for the board, not a
    // nano-ros one, so no `[image.*] board` may author it (`nros build`
    // refuses it, naming `zephyr`) and a key for it here would be a second
    // opinion that still accepted it.
    ("zephyr", "::nros_board_zephyr::ZephyrBoard", false),
    // Issue 2177 — every other Zephyr board descriptor that states a Rust
    // target (`[board.zephyr] rust_target`). `ZephyrBoard` is board-agnostic:
    // Zephyr owns boot, the net stack and drivers, so the key only routes the
    // entry onto the Zephyr emit branch. Without these a Rust image on
    // `mps2-an385-zephyr` was refused as an unknown board.
    (
        "mps2-an385-zephyr",
        "::nros_board_zephyr::ZephyrBoard",
        false,
    ),
    ("qemu-cortex-a53", "::nros_board_zephyr::ZephyrBoard", false),
    ("fvp-aemv8r-smp", "::nros_board_zephyr::ZephyrBoard", false),
    // Issue 2631 -- the S32Z270 RTU0 R52 on Zephyr.
    (
        "s32z270-rtu0-zephyr",
        "::nros_board_zephyr::ZephyrBoard",
        false,
    ),
    // phase-524 W3 — the Nucleo-F767ZI, the Renode-twinned book board.
    (
        "nucleo-f767zi-zephyr",
        "::nros_board_zephyr::ZephyrBoard",
        false,
    ),
    // phase-524 W3 -- the Pico W, a hardware-only board.
    (
        "rpi-pico-w-zephyr",
        "::nros_board_zephyr::ZephyrBoard",
        false,
    ),
    // A `qemu-` prefixed second key for this ZST existed until issue 1902:
    // no descriptor named it, so no image could select it.
    (
        "rtic-mps2-an385",
        "::nros_board_mps2_an385::RticMps2An385",
        false,
    ),
    // `qemu-mps2-an385` was a key for this ZST until issue 2063: it named the
    // emulator (RFC-0093 R3), and `nros::main!` refuses it naming
    // `mps2-an385-baremetal` (`nros_entry_lower::RETIRED_BOARD_KEYS`).
    ("mps2-an385", "::nros_board_mps2_an385::Mps2An385", false),
    // phase-517 W2 — the board's `nros setup` key (its descriptor's
    // `cmake_module`, which the catalog answers to), so an image may author
    // the word `nros setup` provisions.
    (
        "mps2-an385-baremetal",
        "::nros_board_mps2_an385::Mps2An385",
        false,
    ),
];

/// The board ZST the Rust pack names for `key`, or `None` for a key it does
/// not know. See [`BOARD_PATHS`].
pub fn board_path_for(key: &str) -> Option<&'static str> {
    BOARD_PATHS
        .iter()
        .find(|(k, _, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, path, _)| *path)
}

/// Does an entry built for board `key` link `std`? `None` for a key this table
/// does not know.
///
/// A caller that EMITS entry code asks this before writing any
/// `std::` path: `false` means the entry crate is `#![no_std]` (the board
/// descriptor's `entry_kind` is `board-run` or `zephyr-staticlib`), so `std`
/// is not in its crate root on ANY target. No `target_os` guard saves it: a
/// `#![no_std]` leaf still compiles for the HOST when nobody passed `--target`,
/// and the hosted arm of such a guard is then live with no `std` behind it.
///
/// `None` is deliberately NOT `false`: an out-of-tree board reaches the
/// proc-macro through `NROS_BOARD_FRAMEWORK` with no key in this table, and
/// silently dropping its `fn main()` would be a link error minutes later
/// instead of the compile error a real mismatch deserves. Callers read `None`
/// as "assume hosted", which is what they did before this column existed.
#[must_use]
pub fn board_entry_links_std(key: &str) -> Option<bool> {
    BOARD_PATHS
        .iter()
        .find(|(k, _, _)| *k == key)
        .map(|(_, _, links_std)| *links_std)
}

/// The keys of [`BOARD_PATHS`], comma-separated: the "known boards" list both
/// Rust producers print when they refuse a key. One spelling, because
/// `nros::main!` and the CLI's Rust renderer refuse the same keys.
pub fn board_path_keys_csv() -> String {
    board_path_keys().collect::<Vec<_>>().join(", ")
}

/// The keys of [`BOARD_PATHS`], in table order.
pub fn board_path_keys() -> impl Iterator<Item = &'static str> {
    BOARD_PATHS.iter().map(|(key, _, _)| *key)
}

// =============================================================================
// system.toml schema (sched task subset)
// =============================================================================

/// Read a µs-valued `[tasks.*]` duration key: a duration string WITH a unit
/// (`spin_period = "1000us"`, `"2ms"`), nothing else.
///
/// `system.toml` `[tasks.*]` has TWO parsers — this struct and the resolver's
/// `ros_launch_manifest_sched::TaskPlatformSpec` (see the drift note on
/// `SchedTaskRtosSpec`). rlm v0.3.0 (play_launch phase 96 W2.2) removed the
/// deprecated `_us` spellings and the leniency that read a bare number as µs,
/// so this mirror refuses both too: the legacy key is an `unknown field`
/// (`deny_unknown_fields`, whose message lists the canonical names), and a bare
/// number is refused by rlm's own strict `Duration` reader with a message
/// asking for a unit. A mirror that stayed lenient would again let the
/// narrower-or-wider parser define what a user may write.
///
/// Parsing delegates to rlm's `Duration` so this crate never grows a SECOND
/// duration parser that could disagree with the resolver's. The value is
/// still stored as µs, like every other field here: the key governs what a
/// user WRITES, not our internal IR, and the model→IR boundary already
/// converts the same way (`as_micros`, `sched_task_from_model`).
fn opt_micros_u64<'de, D>(d: D) -> Result<Option<u64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let Some(v) =
        <Option<ros_launch_manifest_types::duration::Duration> as Deserialize>::deserialize(d)?
    else {
        return Ok(None);
    };
    let exact = v.as_micros_f64();
    if exact < 0.0 {
        return Err(serde::de::Error::custom(format!(
            "`{v}` is negative; scheduling durations must be >= 0"
        )));
    }
    if exact.fract() != 0.0 {
        return Err(serde::de::Error::custom(format!(
            "`{v}` is not a whole number of microseconds — this field is baked \
             into the RTOS task as µs, so it would silently become `{}us`. \
             Write it in µs or coarser (`us`, `ms`, `s`).",
            v.as_micros()
        )));
    }
    Ok(Some(v.as_micros()))
}

/// Write a µs field back in the form [`opt_micros_u64`] reads: a duration
/// string with a unit. A bare number would not round-trip through the strict
/// reader.
fn ser_opt_micros_u64<S>(v: &Option<u64>, s: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    match v {
        Some(us) => s.serialize_str(&format!("{us}us")),
        None => s.serialize_none(),
    }
}

/// `[tasks.<name>]` — a symbolic priority sched task. Carries the
/// RTOS-agnostic `spin_period` plus a per-RTOS sub-table
/// (`[tasks.<name>.<rtos>]`) giving the concrete priority/stack for each target.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SchedTaskDef {
    #[serde(
        default,
        rename = "spin_period",
        deserialize_with = "opt_micros_u64",
        serialize_with = "ser_opt_micros_u64",
        skip_serializing_if = "Option::is_none"
    )]
    pub spin_period_us: Option<u64>,
    // Phase 256 W4 (decision A) — the RTOS-AGNOSTIC real-time policy a callback
    // group runs under (absorbed from the retired `[[scheduling.contexts]]`
    // overlay). Per-RTOS placement (priority/stack) stays in the `<rtos>`
    // sub-tables; these describe HOW it is scheduled, identically on every RTOS.
    // All optional → a plain priority sched task (today's shape) is byte-identical.
    /// Scheduling class — the plan's `SchedClass` (snake_case): `"best_effort"` |
    /// `"real_time"` (default for a priority sched task) | `"time_triggered"` |
    /// `"interrupt"`. The W4.2 codegen lowering validates + maps it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class: Option<String>,
    /// Callback period (µs) for `periodic` / `time_triggered`.
    #[serde(
        default,
        rename = "period",
        deserialize_with = "opt_micros_u64",
        serialize_with = "ser_opt_micros_u64",
        skip_serializing_if = "Option::is_none"
    )]
    pub period_us: Option<u64>,
    /// Execution-time budget (µs) — EDF/sporadic.
    #[serde(
        default,
        rename = "budget",
        deserialize_with = "opt_micros_u64",
        serialize_with = "ser_opt_micros_u64",
        skip_serializing_if = "Option::is_none"
    )]
    pub budget_us: Option<u64>,
    /// Relative deadline (µs) — EDF.
    #[serde(
        default,
        rename = "deadline",
        deserialize_with = "opt_micros_u64",
        serialize_with = "ser_opt_micros_u64",
        skip_serializing_if = "Option::is_none"
    )]
    pub deadline_us: Option<u64>,
    /// On deadline miss — the plan's `DeadlinePolicy` (snake_case): `"ignore"`
    /// (default) | `"warn"` | `"skip"` | `"fault"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline_policy: Option<String>,
    /// CPU core to pin the sched task to (SMP); `None` ⇒ unpinned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub core: Option<u32>,
    /// `above = "transport"`: the sched task is
    /// allocated above the port's reserved transport band. rlm's
    /// `ReservedBand`, a closed set, so a misspelt band is a parse error here
    /// as it is in rlm's reader. A system fact, so it lives on the head, never
    /// in a `<rtos>` sub-table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub above: Option<ros_launch_manifest_sched::ReservedBand>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub freertos: Option<SchedTaskRtosSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zephyr: Option<SchedTaskRtosSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threadx: Option<SchedTaskRtosSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nuttx: Option<SchedTaskRtosSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub posix: Option<SchedTaskRtosSpec>,
    // phase-562 W10.
    /// An RTIC image's level: its RTIC software-task
    /// priority. Only the derivation fills it (`install_placement`); the launch
    /// model has no `rtic` sub-table to author one from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rtic: Option<SchedTaskRtosSpec>,
}

/// `[tasks.<name>.<rtos>]` — concrete per-RTOS task knobs. One shape for all
/// RTOSes. `priority` is a level (an `i64`, to admit Zephyr's negative coop
/// priorities) or `default`, the scheduler's default policy: on the host that
/// is `SCHED_OTHER`, and on an RTOS [`resolve_sched_tasks`] refuses it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SchedTaskRtosSpec {
    pub priority: Priority,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stack_bytes: Option<u32>,
    /// ThreadX preemption threshold (ignored on other RTOSes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preempt_threshold: Option<i64>,
    /// Round-robin time slice in µs: time-slicing among same-priority
    /// sched tasks. ThreadX-only today (bake-validated); `None` = FIFO-until-block.
    #[serde(
        default,
        rename = "time_slice",
        deserialize_with = "opt_micros_u64",
        serialize_with = "ser_opt_micros_u64",
        skip_serializing_if = "Option::is_none"
    )]
    pub time_slice_us: Option<u64>,
    /// POSIX scheduler class (e.g. `"SCHED_FIFO"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sched_class: Option<String>,
    // Issue 0380: a mirror narrower than the resolver's defines what users
    // can write, so this one carries every key `TaskPlatformSpec` has.
    /// Linux placement keys rlm v0.3.66 added to `TaskPlatformSpec`: a CPU set
    /// (`cpus`, beside the one-CPU `core`), a `nice` value for a
    /// default-policy task, and a utilisation clamp. They parse, so the
    /// schema stays as wide as the resolver's. No board applies them yet, so
    /// [`resolve_sched_tasks`] refuses a sched task that states one rather
    /// than run it without.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpus: Option<Vec<u32>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nice: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uclamp: Option<Uclamp>,

    // phase-330 W1.a (RFC-0063) — PLATFORM-SCOPED policy dims.
    //
    // `SchedTaskDef` already carries `core`/`deadline_us`/`budget_us`/`period_us` as
    // GENERIC heads applying to every platform. These are the per-platform
    // overrides, and the distinction is the point: a generic head turns the
    // policy on EVERYWHERE, while a sub-table entry engages one kernel's
    // mechanism and lowers to `None` elsewhere. A generic `budget_us` flips
    // every executor into cooperative sporadic gating; `[tasks.high.nuttx]
    // .budget_us` engages only NuttX's SCHED_SPORADIC.
    //
    // Their ABSENCE here is why issue 0380 happened: this struct is the schema
    // `system.toml` is parsed against, so a scoped dim could not be written in
    // the inputs and lived only in the committed model YAML — a file whose
    // documented maintenance procedure is "delete and re-resolve". The shared
    // `ros_launch_manifest_sched::TaskPlatformSpec`, which the resolver parses
    // the SAME `[tasks.*]` block into, has had these all along: two mirrors
    // drifted and the narrower one defined what users could write.
    /// CPU core to pin this sched task's RTOS task to on THIS platform (SMP).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub core: Option<u32>,
    /// Relative deadline (µs) on THIS platform, tighter than the generic head.
    #[serde(
        default,
        rename = "deadline",
        deserialize_with = "opt_micros_u64",
        serialize_with = "ser_opt_micros_u64",
        skip_serializing_if = "Option::is_none"
    )]
    pub deadline_us: Option<u64>,
    /// Sporadic execution budget (µs) on THIS platform; pairs with `period_us`.
    #[serde(
        default,
        rename = "budget",
        deserialize_with = "opt_micros_u64",
        serialize_with = "ser_opt_micros_u64",
        skip_serializing_if = "Option::is_none"
    )]
    pub budget_us: Option<u64>,
    /// Sporadic replenishment period (µs) on THIS platform.
    #[serde(
        default,
        rename = "period",
        deserialize_with = "opt_micros_u64",
        serialize_with = "ser_opt_micros_u64",
        skip_serializing_if = "Option::is_none"
    )]
    pub period_us: Option<u64>,
}

/// One callback group and the sched task it runs on.
///
/// Authored as `[[component]] group_tasks = { <id> = "<sched_task>" }` in
/// `system.toml` or, at the default sched task, by the cmake
/// `CALLBACK_GROUPS` keyword. Its original spelling — a node manifest's
/// `callback_groups = [{ id, tier }]` — is retired and refused at parse.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CallbackGroupDecl {
    /// Logical id within the node (e.g. `"ctrl_loop"`, `"telemetry"`).
    pub id: String,
    /// `"MutuallyExclusive"` (default) or `"Reentrant"`. v1 treats every group
    /// as mutually-exclusive within its sched task; the field is recorded for
    /// the future multi-worker executor.
    #[serde(default = "default_cbg_type")]
    pub r#type: String,
    /// Symbolic sched task name resolved against the system's `[tasks.*]`.
    /// Read under its retired manifest spelling `tier` too, so the refusal of
    /// that form can spell the `group_tasks` line that replaces it.
    #[serde(default = "default_sched_task_name", alias = "tier")]
    pub sched_task: String,
}

fn default_cbg_type() -> String {
    "MutuallyExclusive".to_string()
}

fn default_sched_task_name() -> String {
    DEFAULT_SCHED_TASK.to_string()
}

/// `[[node_overrides]]` row — reassigns a node's callback groups to sched tasks
/// at deploy time without touching the node package.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeOverride {
    /// Node instance name (matches a `[[component]].name`).
    pub name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub callback_groups: Vec<CallbackGroupOverride>,
}

/// A single `id → sched_task` reassignment inside a `[[node_overrides]]`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CallbackGroupOverride {
    pub id: String,
    /// Authored as `task` (rlm's word); `tier` is read as well.
    #[serde(rename = "task", alias = "tier")]
    pub sched_task: String,
}

// =============================================================================
// resolved sched task table
// =============================================================================

/// The synthesized sched task used when a callback group names no sched task (or none are
/// declared at all). It needs no `[tasks.default]` table.
pub const DEFAULT_SCHED_TASK: &str = "default";

/// The group id that names a node's DEFAULT callback group: every callback
/// the code creates in no named group. Every node has one, so binding it is a
/// statement about the node, not a member list: `[[component]] group_tasks =
/// { default = "<task>" }` places a whole node, which is the only binding a
/// node registered through the stock ament macros can carry, since they
/// declare no `CALLBACK_GROUPS`. A bare-fqn key in the model's bindings means
/// the same thing.
// GitHub #7692.
pub const DEFAULT_CALLBACK_GROUP: &str = "default";

/// Install an ALLOCATED `[tasks.<name>.<rtos>]` on a sched task whose
/// head the AUTHOR wrote.
///
/// One spelling for all three roads that patch a sched task table
/// (`codegen-system`, `codegen entry`, `nros::main!`), because the only reason
/// this is a separate step from [`sched_task_from_model`] is that the head facts stay
/// authored while the address is allocated.
///
/// Never overwrites. `derive::placement_is_unauthored` rule 2 only produces a
/// placement for a sched task that authors NONE, so an occupied slot here would mean
/// the precedence was computed against a different table than the one being
/// patched — and the authored value has to survive that bug rather than be
/// replaced by it.
pub fn install_placement(def: &mut SchedTaskDef, target_rtos: &str, spec: SchedTaskRtosSpec) {
    let slot = match target_rtos {
        "zephyr" => &mut def.zephyr,
        "freertos" => &mut def.freertos,
        "threadx" => &mut def.threadx,
        "nuttx" => &mut def.nuttx,
        "posix" | "native" => &mut def.posix,
        "rtic" => &mut def.rtic,
        _ => return,
    };
    if slot.is_none() {
        *slot = Some(spec);
    }
}

/// The derivation's input shape from a bare list of group ids, in
/// ONE spelling.
///
/// A source that states WHICH groups a node has and nothing about where they
/// run — the cmake `CALLBACK_GROUPS` keyword, on either road — arrives as ids.
/// Every id binds to [`DEFAULT_SCHED_TASK`], which is the shape
/// [`derive::derive_sched_tasks_from_contracts`] keys on (its rule 4). Both roads
/// built this map by hand, four lines each and identical:
/// `orchestration::sched_task_resolver::collect_callback_groups` for the bake and
/// `codegen::entry::derive_entry_sched_tasks` for the entry. The second copy arrived
/// one wave after the first, which is how a class recurs (CLAUDE.md: one shared
/// helper, never a second spelling).
pub fn groups_at_default_sched_task<I>(ids: I) -> Vec<CallbackGroupDecl>
where
    I: IntoIterator,
    I::Item: AsRef<str>,
{
    ids.into_iter()
        .map(|id| CallbackGroupDecl {
            id: id.as_ref().to_string(),
            r#type: default_cbg_type(),
            sched_task: DEFAULT_SCHED_TASK.to_string(),
        })
        .collect()
}

/// One resolved sched task: a concrete RTOS task to emit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedSchedTask {
    pub name: String,
    /// RTOS-specific numeric priority (the spawn-call value).
    pub priority: i64,
    pub stack_bytes: Option<u32>,
    pub spin_period_us: Option<u64>,
    pub preempt_threshold: Option<i64>,
    /// Round-robin time slice in µs; ThreadX-only (bake-validated).
    pub time_slice_us: Option<u64>,
    pub sched_class: Option<String>,
    // Phase 256 W4 — the RTOS-agnostic real-time policy (from `SchedTaskDef`), carried
    // through so the planner can lower a sched task to a `PlanSchedContext` (the home the
    // retired `[[scheduling.contexts]]` overlay used to fill).
    pub class: Option<String>,
    pub period_us: Option<u64>,
    pub budget_us: Option<u64>,
    pub deadline_us: Option<u64>,
    pub deadline_policy: Option<String>,
    pub core: Option<u32>,
    /// `(node_name, callback_group_id)` pairs assigned to this sched task, sorted.
    pub members: Vec<(String, String)>,
}

// GitHub #7056.
/// A node whose callback groups run on more than one sched task
/// ([`ResolvedSchedTaskTable::group_split_nodes`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupSplitNode {
    /// The node's bare name, as the table names its members.
    pub node: String,
    /// `(group, sched task)`, one per binding, in table order.
    pub bindings: Vec<(String, String)>,
}

impl GroupSplitNode {
    /// The bindings as "`group` -> `task`", comma-separated.
    pub fn describe_bindings(&self) -> String {
        self.bindings
            .iter()
            .map(|(g, t)| format!("`{g}` -> `{t}`"))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// The ordered sched task table for one deploy target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedSchedTaskTable {
    /// Sched tasks ordered by RAW numeric `priority`, DESCENDING. The system owner
    /// authors numbers in the target RTOS's own direction and v1 does not
    /// invert (see `resolve_sched_tasks`), so `sched_tasks[0]` — the BOOT sched task every
    /// `run_sched_tasks` runs first — is the semantically-HIGHEST sched task only on
    /// bigger-number-wins RTOSes (posix/FreeRTOS/NuttX). On
    /// lower-number-wins RTOSes (Zephyr, ThreadX) `sched_tasks[0]` is the
    /// LOWEST-priority sched task (deliberate, comments must not
    /// claim otherwise).
    pub sched_tasks: Vec<ResolvedSchedTask>,
}

impl ResolvedSchedTaskTable {
    /// True when this is the single-task degenerate case (one sched task, the
    /// synthesized `default`). Codegen uses this to skip multi-task scaffolding.
    pub fn is_single_sched_task(&self) -> bool {
        self.sched_tasks.len() == 1 && self.sched_tasks[0].name == DEFAULT_SCHED_TASK
    }

    // GitHub #6664 -- RFC-0150 S2.R5.
    /// Where a node's callbacks run.
    ///
    /// A node some sched task names a group of is bound there (its first such
    /// task; a node bound on two tasks is [`Self::has_group_split_node`]'s
    /// case). A node no task names has no task binding: its callbacks are in
    /// its default group, which runs on the default task, the boot sched task
    /// `sched_tasks[0]` (`run_sched_tasks` runs it first), and the placement is
    /// reported. It is never registered on EVERY task, which installed the
    /// component once per task and overflowed its class store, failing the
    /// boot as `NodeRegister`; nor on NO task, which dropped it unseen.
    pub fn placement_of(&self, node: &str) -> NodePlacement {
        self.sched_tasks
            .iter()
            .position(|t| t.members.iter().any(|(n, _)| n == node))
            .map_or(
                NodePlacement {
                    task: 0,
                    bound: false,
                },
                |task| NodePlacement { task, bound: true },
            )
    }

    /// True when at least one node has callback groups on MORE THAN ONE sched task
    /// (the callback-group sched-context capability: `group_tasks = { ctrl = "high",
    /// telem = "low" }`). Such a node cannot be expressed by the run_sched_tasks
    /// shape (per-sched-task executors construct whole nodes), so entry codegen must
    /// keep the single-executor sched-context path (`bind_group_sched`) for
    /// the plan.
    pub fn has_group_split_node(&self) -> bool {
        !self.group_split_nodes().is_empty()
    }

    /// Every node whose callback groups the table puts on more than one sched
    /// task, by node name, each with its `(group, sched task)` bindings in table
    /// order. Empty when no node splits.
    ///
    /// The one answer behind [`Self::has_group_split_node`], the Rust entry's
    /// refusal and the C/C++ entry's single-executor warning, so the three name
    /// the same nodes and the same bindings.
    // GitHub #7056.
    pub fn group_split_nodes(&self) -> Vec<GroupSplitNode> {
        let mut bindings_of: BTreeMap<&str, Vec<(String, String)>> = BTreeMap::new();
        for sched_task in &self.sched_tasks {
            for (node, group) in &sched_task.members {
                bindings_of
                    .entry(node.as_str())
                    .or_default()
                    .push((group.clone(), sched_task.name.clone()));
            }
        }
        bindings_of
            .into_iter()
            .filter(|(_, b)| b.iter().any(|(_, t)| *t != b[0].1))
            .map(|(node, bindings)| GroupSplitNode {
                node: node.to_string(),
                bindings,
            })
            .collect()
    }
}

// GitHub #6664.
/// The sched task a node runs on, from
/// [`ResolvedSchedTaskTable::placement_of`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NodePlacement {
    /// Index into [`ResolvedSchedTaskTable::sched_tasks`].
    pub task: usize,
    /// `false`: no task names a group of the node, so it runs on the default
    /// (boot) task, `task == 0`, and the placement must be reported ("no task
    /// binding").
    pub bound: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SchedTaskResolveError {
    #[error(
        "callback group `{node}/{group}` names sched task `{sched_task}`, which has no `[tasks.{sched_task}]` definition"
    )]
    UnknownSchedTask {
        node: String,
        group: String,
        sched_task: String,
    },
    /// issue 1426 — a sched task that names NO platform at all is not this error: it
    /// is an allocation request, and [`derive::placement_is_unauthored`] rule 2
    /// fills its placement from the contract. This variant is reached when the
    /// sched task DOES author placement, for other targets, and the author has to say
    /// which of the two they meant.
    #[error(
        // RFC-0079
        "sched task `{sched_task}` has no `[tasks.{sched_task}.{rtos}]` sub-table for the target RTOS. \
         It does carry a sub-table for another platform, so its priority is AUTHORED \
         and this target was left out - add `[tasks.{sched_task}.{rtos}]`, or remove every \
         platform sub-table to have the priority allocated from the contract instead. \
         (If no member of this sched task carries a rate in the contract, there \
         is nothing to allocate from either.)"
    )]
    MissingRtosSpec { sched_task: String, rtos: String },
    /// Issue 1285 follow-up. The target board has no RTOS family (sched task key
    /// `""`, `nros_entry_lower::NO_RTOS_SCHED_TASK_KEY`). This is its own variant
    /// because `MissingRtosSpec` would print `[tasks.x.]` and advise adding a
    /// sub-table that does not exist.
    #[error(
        "sched task `{sched_task}` is declared, but the target board has no RTOS family, so there \
         is no `[tasks.{sched_task}.<rtos>]` sub-table to read and no task to run the sched task \
         on. Sched tasks need a board whose platform is an RTOS or the host."
    )]
    NoRtosFamily { sched_task: String },
    #[error("`[[node_overrides]]` targets node `{node}` which is not a component in the system")]
    UnknownOverrideNode { node: String },
    /// `priority: default` names the scheduler's default policy. On the host
    /// that is `SCHED_OTHER`, which the Linux board already gives a sched task
    /// with no real-time level. No RTOS port carries "the priority the
    /// scheduler would give" to a sched task's thread yet, and reading it as a
    /// level would run the sched task at whatever number was picked.
    #[error(
        "sched task `{sched_task}` states `priority: default` for `{rtos}`, which names the \
         scheduler's default policy. Only the host target has one (`SCHED_OTHER`); on an \
         RTOS every sched task runs at a level. State the level in \
         `[tasks.{sched_task}.{rtos}] priority`."
    )]
    DefaultPriorityOnRtos { sched_task: String, rtos: String },
    /// A placement key the resolver parses and no nano-ros board applies yet.
    #[error(
        "sched task `{sched_task}` states `{key}` in `[tasks.{sched_task}.{rtos}]`, which no \
         nano-ros board applies yet. Running the sched task without it would ignore what was \
         written, so remove it, or use `core` and a priority level instead."
    )]
    UnappliedPlacementKey {
        sched_task: String,
        rtos: String,
        key: &'static str,
    },
}

/// Pick a sched task's per-RTOS spec by target name.
pub(crate) fn rtos_spec<'a>(def: &'a SchedTaskDef, rtos: &str) -> Option<&'a SchedTaskRtosSpec> {
    match rtos {
        "freertos" => def.freertos.as_ref(),
        "zephyr" => def.zephyr.as_ref(),
        "threadx" => def.threadx.as_ref(),
        "nuttx" => def.nuttx.as_ref(),
        "posix" | "native" => def.posix.as_ref(),
        "rtic" => def.rtic.as_ref(),
        _ => None,
    }
}

/// Resolve a system's sched tasks against the per-node callback groups for one
/// target RTOS.
///
/// Inputs are the decomposed `system.toml` pieces so both the CLI (which
/// holds a full `SystemToml`) and the proc-macro (which parses a leaner
/// view) can call this without sharing the whole config type:
/// - `sched_tasks` — the `[tasks.*]` table.
/// - `node_overrides` — the `[[node_overrides]]` rows.
/// - `component_names` — the system's component *instance* names, used to
///   validate override targets.
/// - `callback_groups` — component-instance-name → its declared groups
///   (`[[component]] group_tasks`, or the cmake `CALLBACK_GROUPS` keyword).
pub fn resolve_sched_tasks(
    sched_tasks: &BTreeMap<String, SchedTaskDef>,
    node_overrides: &[NodeOverride],
    component_names: &BTreeSet<&str>,
    callback_groups: &BTreeMap<String, Vec<CallbackGroupDecl>>,
    target_rtos: &str,
) -> Result<ResolvedSchedTaskTable, SchedTaskResolveError> {
    // Per-node group→sched task overrides from the system.
    let mut overrides: BTreeMap<(&str, &str), &str> = BTreeMap::new();
    for ov in node_overrides {
        if !component_names.contains(ov.name.as_str()) {
            return Err(SchedTaskResolveError::UnknownOverrideNode {
                node: ov.name.clone(),
            });
        }
        for cg in &ov.callback_groups {
            overrides.insert((ov.name.as_str(), cg.id.as_str()), cg.sched_task.as_str());
        }
    }

    // (node, group) → effective sched task (override wins over the node's declaration).
    let mut members_by_sched_task: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    for (node, groups) in callback_groups {
        for g in groups {
            let sched_task = overrides
                .get(&(node.as_str(), g.id.as_str()))
                .copied()
                .unwrap_or(g.sched_task.as_str());
            members_by_sched_task
                .entry(sched_task.to_string())
                .or_default()
                .push((node.clone(), g.id.clone()));
        }
    }

    // Phase 273 W4 (RFC-0047): the v1 node-pinned-to-sched-task rule is lifted.
    // A single node may now have callback groups in different sched tasks (sub-node
    // sched-task binding). Each group is individually bound to its sched context via
    // bind_group_sched; the caller is responsible for thread-safety when groups
    // in different sched tasks run concurrently (RFC-0047 §3).

    // Degenerate: nothing declared → a single synthesized default sched task.
    if members_by_sched_task.is_empty() {
        return Ok(ResolvedSchedTaskTable {
            sched_tasks: vec![default_sched_task(Vec::new())],
        });
    }

    let mut out = Vec::with_capacity(members_by_sched_task.len());
    for (name, mut members) in members_by_sched_task {
        members.sort();
        if name == DEFAULT_SCHED_TASK && !sched_tasks.contains_key(DEFAULT_SCHED_TASK) {
            // The default sched task needs no `[tasks.default]` table.
            out.push(default_sched_task(members));
            continue;
        }
        let def = sched_tasks.get(&name).ok_or_else(|| {
            let (node, group) = members.first().cloned().unwrap_or_default();
            SchedTaskResolveError::UnknownSchedTask {
                node,
                group,
                sched_task: name.clone(),
            }
        })?;
        let spec = rtos_spec(def, target_rtos).ok_or_else(|| {
            // Issue 1285 follow-up — `""` is the sched task key of a board with NO
            // RTOS family, not a sub-table someone forgot to write.
            if target_rtos.is_empty() {
                SchedTaskResolveError::NoRtosFamily {
                    sched_task: name.clone(),
                }
            } else {
                SchedTaskResolveError::MissingRtosSpec {
                    sched_task: name.clone(),
                    rtos: target_rtos.to_string(),
                }
            }
        })?;
        for (key, stated) in [
            ("cpus", spec.cpus.is_some()),
            ("nice", spec.nice.is_some()),
            ("uclamp", spec.uclamp.is_some()),
        ] {
            if stated {
                return Err(SchedTaskResolveError::UnappliedPlacementKey {
                    sched_task: name,
                    rtos: target_rtos.to_string(),
                    key,
                });
            }
        }
        // The host's default policy is what the Linux board already gives a
        // sched task whose level is 0 or below (`apply_sched_task_priority`).
        let priority = match spec.priority {
            Priority::Level(p) => p,
            Priority::Default if matches!(target_rtos, "posix" | "native") => 0,
            Priority::Default => {
                return Err(SchedTaskResolveError::DefaultPriorityOnRtos {
                    sched_task: name,
                    rtos: target_rtos.to_string(),
                });
            }
        };
        out.push(ResolvedSchedTask {
            name,
            priority,
            stack_bytes: spec.stack_bytes,
            spin_period_us: def.spin_period_us,
            preempt_threshold: spec.preempt_threshold,
            time_slice_us: spec.time_slice_us,
            sched_class: spec.sched_class.clone(),
            class: def.class.clone(),
            period_us: def.period_us,
            budget_us: def.budget_us,
            deadline_us: def.deadline_us,
            deadline_policy: def.deadline_policy.clone(),
            core: def.core,
            members,
        });
    }

    // Highest RTOS priority first. (The system owner authors numbers correct for
    // the target RTOS's direction; v1 does not invert.)
    out.sort_by(|a, b| b.priority.cmp(&a.priority).then(a.name.cmp(&b.name)));
    Ok(ResolvedSchedTaskTable { sched_tasks: out })
}

fn default_sched_task(members: Vec<(String, String)>) -> ResolvedSchedTask {
    ResolvedSchedTask {
        name: DEFAULT_SCHED_TASK.to_string(),
        priority: 0,
        stack_bytes: None,
        spin_period_us: None,
        preempt_threshold: None,
        time_slice_us: None,
        sched_class: None,
        class: None,
        period_us: None,
        budget_us: None,
        deadline_us: None,
        deadline_policy: None,
        core: None,
        members,
    }
}

// =============================================================================
// platform-applicability validation (RFC-0052 / phase-296 W2)
// =============================================================================

/// Which level runner a worker frame is for. A spawned level
/// runs its own setup (`open_level`, the members' registration) on its own
/// stack before its first pass, and that setup, not any later pass, is the
/// stack's peak; the C-ABI runner (every C and C++ entry) and the Rust board
/// runner (`nros::main!`) reach different depths there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LevelRunner {
    /// The C-ABI level runner (`nros_cpp_level_*`), sized by the C headers.
    C,
    /// The Rust board crates' level runner, sized by [`derive_level_stacks`].
    Rust,
}

/// The worker frame a LEVEL's stack carries above its largest
/// member's: the level's own setup and loop, the executor pass and the
/// transport drive under it. `None` on a host (`posix`), whose threads'
/// stacks are the process's to map.
///
/// FreeRTOS and NuttX are measured (QEMU, the `realtime-c` and
/// `realtime-rust` workspaces' spawned `high` level, the stack high-water
/// mark after setup and again after 300 and 3,000 passes, rounded up to the
/// next KiB): FreeRTOS C 9,448 B, Rust 46,840 B; NuttX C 10,384 B, Rust
/// 32,384 B. No pass went deeper than setup. Zephyr is measured too (issue
/// 2065): the C runner on the S32K344 island's two spawned levels (setup
/// 12,464 B, steady 6,920 B), the Rust runner on `realtime-rust`'s
/// `derived_bringup` on mps2/an385 under QEMU (setup 50,968 B debug,
/// 47,456 B release; steady 5,952 B), the frame the larger profile's.
/// ThreadX keeps a 4,096 B estimate: its Linux port runs its threads on
/// host pthreads with no stack checking.
///
/// The C values are the headers' defaults
/// (`<rclc/detail/sched_task_memory_<rtos>.h>`), which `mem-report --levels`
/// checks against; a test keeps them equal.
pub fn level_worker_frame_bytes(rtos: &str, runner: LevelRunner) -> Option<u32> {
    match runner {
        LevelRunner::C => match rtos {
            "freertos" => Some(10 * 1024),
            "nuttx" => Some(11 * 1024),
            "zephyr" => Some(13 * 1024),
            "threadx" => Some(4096),
            _ => None,
        },
        // The widest target's frame: what a caller that cannot name the
        // target's pointer width must assume.
        LevelRunner::Rust => rust_level_frame_bytes(rtos, None),
    }
}

// GitHub #6753.
/// The Rust runner's worker frame for a target whose pointers
/// are `pointer_bytes` wide, or `None` where nothing was MEASURED for it:
/// a level that needs the frame then refuses to derive
/// ([`derive_level_stacks_for`]) rather than guess.
///
/// Each value is the measured setup peak plus 10 %, rounded up to 8 bytes
/// (the stack-floor table's margin), of the DEBUG build, because the
/// derivation cannot see the profile and debug is the deeper one:
///
/// - Zephyr, 32-bit: `realtime-rust` `derived_bringup` on mps2/an385 under
///   QEMU, setup 50,968 B debug (47,456 B release), so 56,072 B.
/// - Zephyr, 64-bit: `realtime-rust` `demo_bringup` on the FVP
///   `fvp_aemv8r_aarch64/smp` (ASI, 2026-12-15), setup 71,666 B debug
///   (26,176 B release; 26,228 B release on `qemu_cortex_a53/smp`), so
///   78,840 B. The same at poll maximums 3 to 1024: a zenoh level does not
///   park in `zsock_poll`.
/// - FreeRTOS and NuttX, 32-bit: the measurements above (46,840 B and
///   32,384 B, rounded up to the next KiB then).
/// - Not measured, so `None`: ThreadX (its Linux port runs threads on host
///   pthreads, which nothing can measure) and every 64-bit FreeRTOS or NuttX
///   target. `pointer_bytes` of `None` means "unknown": the widest measured
///   frame where the port has one.
pub fn rust_level_frame_bytes(rtos: &str, pointer_bytes: Option<u32>) -> Option<u32> {
    match (rtos, pointer_bytes) {
        ("zephyr", Some(4)) => Some(56_072),
        ("zephyr", Some(8) | None) => Some(78_840),
        ("freertos", Some(4) | None) => Some(47 * 1024),
        ("nuttx", Some(4) | None) => Some(32 * 1024),
        _ => None,
    }
}

// GitHub #6753.
/// The stack a Rust level needs when NONE of its members
/// states one: the Rust frame plus the per-callback default. Such a level
/// runs on the PORT's default stack, and this is what that default must hold.
///
/// The sweep, port by port (each pinned by a test):
/// - Zephyr: the level runs on a slot of the shim's pool, because an image
///   with an MPU stack guard accepts only kernel stack objects. The slot was
///   `CONFIG_NROS_ZEPHYR_SCHED_TASK_STACK_BYTES` (16 KiB, the C runner's
///   size), and every Rust level overflowed it during setup on hardware
///   targets. It is now at least `CONFIG_NROS_ZEPHYR_RUST_LEVEL_STACK_BYTES`,
///   whose Kconfig defaults are this value (`+ 3,072 B`, the C knob's
///   per-callback default), per pointer width.
/// - FreeRTOS: 256 KiB (`<rclc/detail/sched_task_memory_freertos.h>`).
/// - NuttX: 64 KiB (`NUTTX_SCHED_TASK_STACK_DEFAULT_BYTES`).
/// - ThreadX: the board's app stack (512 KiB on the QEMU RISC-V board,
///   64 KiB on Linux).
pub fn rust_no_member_level_stack_bytes(rtos: &str, pointer_bytes: Option<u32>) -> Option<u32> {
    const ZEPHYR_PER_CALLBACK_DEFAULT: u32 = 16_384 - 13_312;
    match rtos {
        "zephyr" => rust_level_frame_bytes(rtos, pointer_bytes)
            .map(|frame| frame + ZEPHYR_PER_CALLBACK_DEFAULT),
        _ => rust_level_frame_bytes(rtos, pointer_bytes),
    }
}

/// Whether `rtos` is an RTOS port whose level threads take a derived stack.
/// Every other target is a host, whose threads' stacks are the process's to
/// map.
fn rtos_with_level_stacks(rtos: &str) -> bool {
    matches!(rtos, "freertos" | "nuttx" | "zephyr" | "threadx")
}

/// Derive the stack of every sched task (level) that authors none
/// from its members: the largest `member_stacks` entry among the sched task's
/// members (`system.toml [[component]] stack_bytes`, keyed by component name)
/// plus the Rust runner's [`rust_level_frame_bytes`]. A sched task none of
/// whose members states a stack keeps `None`, the port's default, which holds
/// [`rust_no_member_level_stack_bytes`] on every port; an authored
/// `stack_bytes` is the expert override.
/// The Rust pack's spelling of the C headers' `NROS_LEVEL_STACK_BYTES(member)`.
/// `pointer_bytes` is the target's, `None` when unknown. Returns how many sched
/// tasks were derived, or why a level cannot be (no measured frame).
pub fn derive_level_stacks(
    table: &mut ResolvedSchedTaskTable,
    member_stacks: &BTreeMap<String, u32>,
    rtos: &str,
    pointer_bytes: Option<u32>,
) -> Result<usize, String> {
    derive_level_stacks_for(table, member_stacks, rtos, LevelRunner::Rust, pointer_bytes)
}

// Issues 2732, 2784.
/// [`derive_level_stacks`] for a named runner's worker frame. The ONE
/// implementation: `nros::main!` calls it through [`derive_level_stacks`]
/// (the Rust runner), and the CLI calls it to state the stacks an image's
/// entry allocates (the ThreadX byte pool counts the spawned ones, and the
/// stack-floor check walks each), so the two can differ only in their
/// INPUTS, never in the rule.
pub fn derive_level_stacks_for(
    table: &mut ResolvedSchedTaskTable,
    member_stacks: &BTreeMap<String, u32>,
    rtos: &str,
    runner: LevelRunner,
    pointer_bytes: Option<u32>,
) -> Result<usize, String> {
    if !rtos_with_level_stacks(rtos) {
        return Ok(0);
    }
    let frame = match runner {
        LevelRunner::C => level_worker_frame_bytes(rtos, runner),
        LevelRunner::Rust => rust_level_frame_bytes(rtos, pointer_bytes),
    };
    let mut derived = 0;
    for sched_task in &mut table.sched_tasks {
        if sched_task.stack_bytes.is_some() {
            continue;
        }
        let member = sched_task
            .members
            .iter()
            .filter_map(|(node, _)| member_stacks.get(node).copied())
            .max();
        let bytes = match member {
            Some(m) => {
                let Some(frame) = frame else {
                    return Err(format!(
                        "sched task `{}`: a member states its stack, but nothing measured the \
                         Rust level runner's own frame on {rtos}{}, so the level's stack cannot \
                         be derived; state `stack_bytes` on the sched task",
                        sched_task.name,
                        pointer_bytes
                            .map(|p| format!(" ({}-bit)", p * 8))
                            .unwrap_or_default()
                    ));
                };
                Some(m.saturating_add(frame))
            }
            None => None,
        };
        if let Some(b) = bytes {
            sched_task.stack_bytes = Some(b);
            derived += 1;
        }
    }
    Ok(derived)
}

// GitHub #7058 -- FreeRTOS clamped such a task to its top priority, and said
// so only in the boot log.
/// Refuse a sched task whose priority the target kernel does not have.
/// `board` is the count the image's board states (`[board.sched]
/// priorities`). `Ok` carries what to warn: a priority past the count nano-ros
/// assumes, on a board that states none.
///
/// # Errors
/// The first task whose priority the kernel does not have.
pub fn check_sched_task_priorities(
    table: &ResolvedSchedTaskTable,
    target_rtos: &str,
    board: Option<u16>,
) -> Result<Vec<String>, String> {
    use priority_plan::{Priority, PriorityPlan};
    let mut warnings = Vec::new();
    for t in &table.sched_tasks {
        let (name, p) = (&t.name, t.priority);
        match PriorityPlan::judge(target_rtos, p, board) {
            Priority::Fits => {}
            Priority::OutOfRange { top } => {
                let whose = match (target_rtos, board) {
                    ("freertos" | "threadx", Some(n)) => format!(
                        "this board's {target_rtos} kernel has {n} priorities (`[board.sched] \
                         priorities` in its nros-board.toml)"
                    ),
                    _ => format!("the {target_rtos} kernel's priorities end there"),
                };
                return Err(format!(
                    "sched task `{name}` states priority {p}, which is not one of 0 to {top}: \
                     {whose}. This image runs {} sched tasks; tasks that need not preempt one \
                     another may share a priority",
                    table.sched_tasks.len()
                ));
            }
            Priority::PastTheAssumed { top } => warnings.push(format!(
                "sched task `{name}` states priority {p}. A {target_rtos} kernel as nano-ros's \
                 own boards configure it ends at {top}, and this board does not state how many \
                 its kernel has, so the build assumes it has priority {p}. State the count in the \
                 board's nros-board.toml: `[board.sched] priorities = <count>`"
            )),
        }
    }
    Ok(warnings)
}

/// Reject sched task knobs the SELECTED target cannot honor — a bake-time error,
/// never a silent ignore (the domain-0 lesson). Shared by the CLI codegen
/// path and the `nros::main!` proc-macro so both bakes agree.
///
/// Rules (the RTOS mapper's rejection table):
/// - `preempt_threshold` in the selected sub-table → ThreadX only.
/// - `sched_class` in the selected sub-table → POSIX-family targets only
///   (`posix`/`native`/`nuttx`).
/// - `class = "interrupt"` → rejected (v1).
/// - `class = "time_triggered"` without `period_us` → rejected.
pub fn validate_sched_task_platform_applicability(
    table: &ResolvedSchedTaskTable,
    target_rtos: &str,
) -> Result<(), String> {
    let posix_family = matches!(target_rtos, "posix" | "native" | "nuttx");
    for t in &table.sched_tasks {
        if t.preempt_threshold.is_some() && target_rtos != "threadx" {
            return Err(format!(
                "sched task '{}': preempt_threshold is ThreadX-only, but the selected \
                 target is '{target_rtos}' — remove it from [tasks.{}.{target_rtos}] \
                 (other platforms' sub-tables may keep theirs)",
                t.name, t.name
            ));
        }
        // #0266 — time_slice_us has a per-thread consumer only on ThreadX
        // (`tx_thread_create` slice param); the other RTOSes' time-slicing is a
        // GLOBAL kernel config, not a per-sched-task knob, so a per-sched-task value there
        // would be a silent drop. Reject until a per-platform consumer lands.
        if t.time_slice_us.is_some() && target_rtos != "threadx" {
            return Err(format!(
                // issue #0266
                "sched task '{}': time_slice_us is ThreadX-only today (per-thread \
                 round-robin), but the selected target is '{target_rtos}' — remove \
                 it from [tasks.{}.{target_rtos}] (other RTOSes' time-slicing is a \
                 global kernel config, not a per-sched-task knob)",
                t.name, t.name
            ));
        }
        if t.sched_class.is_some() && !posix_family {
            return Err(format!(
                "sched task '{}': sched_class applies to POSIX-family targets only, \
                 but the selected target is '{target_rtos}'",
                t.name
            ));
        }
        // phase-302 W4 (issue 0264) — sched_class has NO runtime consumer on
        // any platform (nuttx hardcodes SCHED_FIFO); a value would be a
        // silently-dead knob. Reject until a consumer lands (phase-162).
        if t.sched_class.is_some() {
            return Err(format!(
                // issue 0264
                "sched task '{}': sched_class is accepted by no runtime yet (nuttx runs \
                 SCHED_FIFO regardless) — remove it until a consumer \
                 lands",
                t.name
            ));
        }
        match t.class.as_deref() {
            Some("interrupt") => {
                return Err(format!(
                    // RFC-0052 v1
                    "sched task '{}': class = \"interrupt\" is not supported; drop `class` or pick another",
                    t.name
                ));
            }
            Some("time_triggered") if t.period_us.is_none() => {
                return Err(format!(
                    "sched task '{}': class = \"time_triggered\" requires period_us",
                    t.name
                ));
            }
            _ => {}
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// RFC-0052 — SystemModel → orchestration-ir sched task conversion.
//
// The resolved model's sched task schema (`ros_launch_manifest_sched::TaskDef`)
// differs from this crate's `SchedTaskDef` in two deliberate seams; conversion is
// the contract. Both the CLI's `codegen-system --model` and the
// `nros::main!(model = …)` proc-macro call this, so the mapping has ONE home.
// ---------------------------------------------------------------------------

fn rtos_spec_from_model(spec: &ros_launch_manifest_sched::TaskPlatformSpec) -> SchedTaskRtosSpec {
    SchedTaskRtosSpec {
        priority: spec.priority,
        stack_bytes: spec.stack_bytes,
        preempt_threshold: spec.preempt_threshold,
        time_slice_us: spec.time_slice.map(|d| d.as_micros()),
        sched_class: spec.sched_class.clone(),
        cpus: spec.cpus.clone(),
        nice: spec.nice,
        uclamp: spec.uclamp,
        // phase-330 W1.a — these four were DROPPED here, because this crate's
        // `SchedTaskRtosSpec` had nowhere to put them. This is the ONE conversion
        // from the resolved model into the IR the proc-macro and
        // `codegen-system` consume, so a field missing here is a scoped dim
        // that silently never reaches the runtime.
        core: spec.core,
        deadline_us: spec.deadline.map(|d| d.as_micros()),
        budget_us: spec.budget.map(|d| d.as_micros()),
        period_us: spec.period.map(|d| d.as_micros()),
    }
}

/// Convert one resolved-model sched task into the orchestration-ir shape for a
/// target RTOS.
///
/// Two seams (the schemas differ here on purpose):
/// - `core` lives per-platform in the model but at the sched task head in the ir —
///   hoisted from the SELECTED target's sub-table.
/// - a per-platform `deadline_us` override (model) tightens the generic head
///   deadline.
pub fn sched_task_from_model(
    t: &ros_launch_manifest_sched::TaskDef,
    target_rtos: &str,
) -> SchedTaskDef {
    let selected = t.platform(target_rtos);
    SchedTaskDef {
        spin_period_us: t.spin_period.map(|d| d.as_micros()),
        class: t.class.clone(),
        period_us: selected
            .and_then(|sp| sp.period)
            .or(t.period)
            .map(|d| d.as_micros()),
        budget_us: selected
            .and_then(|sp| sp.budget)
            .or(t.budget)
            .map(|d| d.as_micros()),
        deadline_us: selected
            .and_then(|s| s.deadline)
            .or(t.deadline)
            .map(|d| d.as_micros()),
        // phase-296 W5.9 — per-platform sporadic override (NuttX
        // SCHED_SPORADIC): the SELECTED platform's budget/period hoist into
        // this bake's head, so one platform's kernel sporadic server engages
        // without a generic head budget flipping every other platform's
        // executor into cooperative Sporadic gating.
        deadline_policy: t.deadline_policy.clone(),
        core: selected.and_then(|s| s.core),
        above: t.above,
        freertos: t.freertos.as_ref().map(rtos_spec_from_model),
        zephyr: t.zephyr.as_ref().map(rtos_spec_from_model),
        threadx: t.threadx.as_ref().map(rtos_spec_from_model),
        nuttx: t.nuttx.as_ref().map(rtos_spec_from_model),
        posix: t.posix.as_ref().map(rtos_spec_from_model),
        // The model has no `rtic` sub-table; only the derivation fills one.
        rtic: None,
    }
}

#[cfg(test)]
mod entry_shape_tests {
    use super::{DescriptorBoot, image_entry_shape};

    /// GitHub #7640 -- an image chooses `start-stop`; the board's descriptor
    /// must list it, the framework must be `owned-spin`, and no descriptor is
    /// a refusal, never a guess.
    #[test]
    fn start_stop_is_chosen_by_the_image_and_refused_where_the_board_cannot_boot_it() {
        let linux: &[&str] = &["start-stop"];
        assert_eq!(image_entry_shape(None, "owned-spin", None), Ok(None));
        assert_eq!(
            image_entry_shape(Some("start-stop"), "owned-spin", Some(linux)),
            Ok(Some("start-stop"))
        );
        let e = image_entry_shape(Some("start-stop"), "owned-spin", Some(&[])).unwrap_err();
        assert!(e.contains("cannot boot it"), "{e}");
        let e = image_entry_shape(Some("start-stop"), "owned-spin", None).unwrap_err();
        assert!(e.contains("NROS_BOARD_TOML"), "{e}");
        let e = image_entry_shape(Some("start-stop"), "rtic", Some(linux)).unwrap_err();
        assert!(e.contains("owned-spin"), "{e}");
        let e = image_entry_shape(Some("zephyr"), "owned-spin", Some(linux)).unwrap_err();
        assert!(e.contains("platform decides"), "{e}");
        let e = image_entry_shape(Some("spin-once"), "owned-spin", Some(linux)).unwrap_err();
        assert!(e.contains("Known: start-stop"), "{e}");
    }

    #[test]
    fn a_descriptor_states_its_entry_shapes() {
        let d = DescriptorBoot::read(
            "[[board]]\nnames = [\"linux\"]\nentry_shapes = [\"start-stop\"]\n",
            "linux",
        )
        .unwrap()
        .unwrap();
        assert_eq!(d.entry_shape_list(), ["start-stop"]);
        assert!(DescriptorBoot::read("[[board]]\nentry_shapes = 1\n", "x").is_err());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Issue 1435 — two keys that name the SAME board ZST must want the same
    /// entry shape.
    ///
    /// A board's framework is a property of the BOARD, so a board reached by
    /// two names cannot want one framework under one name and another under
    /// the other. That is what `native_sim/native/64` did: it was added
    /// to [`BOARD_PATHS`] as the zephyr board's second name and not to the
    /// key → framework table of the day, so it read `owned-spin` and both Rust
    /// producers would have emitted `<ZephyrBoard as BoardEntry>::run`.
    ///
    /// The only framework fact keyed on a board WORD now is
    /// [`TRANSITIONAL_FRAMEWORK_KEYS`]; the Zephyr shape comes from the
    /// board's family, which `nros-cli-core/tests/board_key_table.rs` holds to
    /// the descriptors. So this asks the resolver with the key's facts alone
    /// and checks that no transitional row splits one ZST.
    #[test]
    fn every_key_of_one_board_zst_wants_one_framework() {
        use std::collections::BTreeMap;
        let mut by_zst: BTreeMap<&str, Vec<(&str, &str)>> = BTreeMap::new();
        for key in board_path_keys() {
            let zst = board_path_for(key).expect("a key from the table is in the table");
            let fw = image_framework(None, &BoardBoot::for_key(key, &[], None))
                .expect("a key with no descriptor list resolves");
            by_zst.entry(zst).or_default().push((key, fw));
        }
        // The table is a many-to-one map, so this only means something if some
        // ZST really is reached by two names.
        let shared = by_zst.values().filter(|ks| ks.len() > 1).count();
        assert!(
            shared >= 3,
            "only {shared} board ZST(s) are named twice — this test compares \
             almost nothing"
        );
        for (zst, keys) in &by_zst {
            let (first_key, first_fw) = keys[0];
            for &(key, fw) in &keys[1..] {
                assert_eq!(
                    fw, first_fw,
                    "`{zst}` is named by `{first_key}` (framework `{first_fw}`) \
                     and by `{key}` (framework `{fw}`). A framework is a \
                     property of the BOARD (issue 1435)."
                );
            }
        }
    }

    // RFC-0111 D2.
    /// An image that states no `framework` gets the board's
    /// FIRST listed framework, and a board listing none boots `owned-spin`.
    #[test]
    fn an_absent_framework_is_the_boards_first() {
        let two = BoardBoot {
            frameworks: &["rtic", "owned-spin"],
            entry_shape: None,
        };
        assert_eq!(image_framework(None, &two), Ok("rtic"));
        let two = BoardBoot {
            frameworks: &["owned-spin", "rtic"],
            entry_shape: None,
        };
        assert_eq!(image_framework(None, &two), Ok("owned-spin"));
        assert_eq!(image_framework(Some("rtic"), &two), Ok("rtic"));
        let none = BoardBoot {
            frameworks: &[],
            entry_shape: None,
        };
        assert_eq!(image_framework(None, &none), Ok(DEFAULT_FRAMEWORK));
    }

    // RFC-0111 D2.
    /// A known framework the board does not boot is refused,
    /// and the refusal names what the board does boot.
    #[test]
    fn a_framework_outside_the_boards_list_is_refused_naming_the_list() {
        let board = BoardBoot {
            frameworks: &["owned-spin"],
            entry_shape: None,
        };
        let err = image_framework(Some("rtic"), &board).unwrap_err();
        assert!(
            err.contains("does not boot") && err.contains("It boots: owned-spin"),
            "{err}"
        );
        let err = image_framework(Some("rtc"), &board).unwrap_err();
        assert!(
            err.contains("not a known framework") && err.contains("owned-spin, rtic, px4"),
            "{err}"
        );
    }

    // RFC-0112 D5, RFC-0111 D1, phase-562 W8.
    /// `zephyr` is no framework a
    /// user may write: it is out of [`FRAMEWORKS`], and an image naming it is
    /// told the board decides it, on a Zephyr board and on any other.
    #[test]
    fn zephyr_is_refused_because_the_board_decides_it() {
        assert!(!is_known_framework("zephyr"));
        let plain = BoardBoot {
            frameworks: &[],
            entry_shape: None,
        };
        let err = image_framework(Some("zephyr"), &plain).unwrap_err();
        assert!(err.contains("the board decides"), "{err}");
        let err = image_framework(Some("esp32"), &plain).unwrap_err();
        assert!(err.contains("the board decides"), "{err}");
        let zephyr = BoardBoot {
            frameworks: &[],
            entry_shape: Some("zephyr"),
        };
        let err = image_framework(Some("zephyr"), &zephyr).unwrap_err();
        assert!(err.contains("platform decides its entry shape"), "{err}");
    }

    // RFC-0112 D5.
    /// The Zephyr entry shape comes from the BOARD: an image
    /// that states nothing on a board whose platform imposes the shape gets
    /// that shape, not the board's first framework.
    #[test]
    fn the_zephyr_shape_is_the_boards() {
        let zephyr = BoardBoot {
            frameworks: &["owned-spin"],
            entry_shape: Some("zephyr"),
        };
        assert_eq!(image_framework(None, &zephyr), Ok("zephyr"));
        let unknown = BoardBoot {
            frameworks: &[],
            entry_shape: Some("vxworks"),
        };
        assert!(image_framework(None, &unknown).is_err());
    }

    // phase-562 W2; W5 removes the transitional word.
    /// Until the transitional table goes, the board word `rtic-mps2-an385` still
    /// resolves RTIC, whatever list the descriptor it belongs to states; the
    /// plain word of the same descriptor stays direct-exec.
    #[test]
    fn the_transitional_rtic_word_still_resolves_rtic() {
        let owned: &[&str] = &["owned-spin"];
        assert_eq!(
            image_framework(None, &BoardBoot::for_key("rtic-mps2-an385", owned, None)),
            Ok("rtic")
        );
        assert_eq!(
            image_framework(
                None,
                &BoardBoot::for_key("mps2-an385-baremetal", owned, None)
            ),
            Ok("owned-spin")
        );
    }

    const TWO_FRAMEWORK_DESCRIPTOR: &str = "[[board]]\n\
        names = [\"mps2-an385-baremetal\", \"rtic-mps2-an385\"]\n\
        frameworks = [\"owned-spin\", \"rtic\"]\n\
        entry_types = { owned-spin = \"Mps2An385\", rtic = \"RticMps2An385\" }\n";

    /// A board that lists two frameworks boots the first with no `framework`
    /// and the second when the image names it, read from the descriptor file.
    #[test]
    fn a_two_framework_descriptor_boots_the_first_by_default_and_the_named_one() {
        let boot = DescriptorBoot::read(TWO_FRAMEWORK_DESCRIPTOR, "mps2-an385-baremetal")
            .unwrap()
            .expect("the board answers to its name");
        assert_eq!(boot.frameworks, ["owned-spin", "rtic"]);
        let list = boot.framework_list();
        let board = BoardBoot::for_key("mps2-an385-baremetal", &list, None);
        assert_eq!(image_framework(None, &board), Ok("owned-spin"));
        assert_eq!(image_framework(Some("rtic"), &board), Ok("rtic"));
        assert_eq!(
            image_framework(Some("owned-spin"), &board),
            Ok("owned-spin")
        );
        let err = image_framework(Some("px4"), &board).unwrap_err();
        assert!(err.contains("owned-spin, rtic"), "{err}");
        // The transitional word still means RTIC only.
        let board = BoardBoot::for_key("rtic-mps2-an385", &list, None);
        assert_eq!(image_framework(None, &board), Ok("rtic"));
    }

    /// The type follows the framework through `entry_types`, in the crate the
    /// board's one `BOARD_PATHS` row names; a board with no row keeps its own.
    #[test]
    fn the_board_type_follows_the_framework_through_entry_types() {
        let boot = DescriptorBoot::read(TWO_FRAMEWORK_DESCRIPTOR, "mps2-an385-baremetal")
            .unwrap()
            .unwrap();
        let ty = |key, fw| board_type_for(key, fw, &boot.entry_types);
        assert_eq!(
            ty("mps2-an385-baremetal", "owned-spin").as_deref(),
            Some("::nros_board_mps2_an385::Mps2An385")
        );
        assert_eq!(
            ty("mps2-an385-baremetal", "rtic").as_deref(),
            Some("::nros_board_mps2_an385::RticMps2An385")
        );
        assert_eq!(
            ty("rtic-mps2-an385", "rtic").as_deref(),
            Some("::nros_board_mps2_an385::RticMps2An385")
        );
        assert_eq!(
            board_type_for("linux", "owned-spin", &BTreeMap::new()).as_deref(),
            Some("::nros_board_linux::LinuxBoard")
        );
        assert_eq!(
            board_type_for("zigos", "owned-spin", &BTreeMap::new()),
            None
        );
    }

    /// A descriptor with no `frameworks` reads as an empty list (the default);
    /// a file of several boards answers only for a name it lists; a mistyped
    /// value is an error, never a silent default.
    #[test]
    fn the_descriptor_reader_matches_by_name_and_refuses_a_mistyped_list() {
        let one = DescriptorBoot::read("[[board]]\nnames = [\"x\"]\n", "other")
            .unwrap()
            .expect("a one-board file answers for its image");
        assert!(one.frameworks.is_empty() && one.entry_types.is_empty());
        let two = "[[board]]\nnames = [\"a\"]\nframeworks = [\"rtic\"]\n\
                   [[board]]\nnames = [\"b\"]\n";
        assert_eq!(
            DescriptorBoot::read(two, "a").unwrap().unwrap().frameworks,
            ["rtic"]
        );
        assert!(
            DescriptorBoot::read(two, "b")
                .unwrap()
                .unwrap()
                .frameworks
                .is_empty()
        );
        assert_eq!(DescriptorBoot::read(two, "c").unwrap(), None);
        assert!(DescriptorBoot::read("[[board]]\nframeworks = \"rtic\"\n", "x").is_err());
        assert!(DescriptorBoot::read("[[board]]\nentry_types = [\"rtic\"]\n", "x").is_err());
    }

    /// A retired framework is refused with its reason, not as a typo.
    #[test]
    fn a_retired_framework_is_refused_with_its_reason() {
        let plain = BoardBoot {
            frameworks: &[],
            entry_shape: None,
        };
        let err = image_framework(Some("embassy"), &plain).unwrap_err();
        assert!(err.contains("spin_some"), "{err}");
    }

    /// Mirror-drift guard: every field of the shared-schema sched task must survive
    /// `sched_task_from_model`. If either schema grows a field, this test is the
    /// tripwire — extend the conversion AND this fixture together.
    #[test]
    fn sched_task_from_model_covers_every_field() {
        use ros_launch_manifest_sched::{TaskDef as ModelTaskDef, TaskPlatformSpec};
        use ros_launch_manifest_types::duration::Duration;
        let model_sched_task = ModelTaskDef {
            class: Some("real_time".to_string()),
            deadline: Some(Duration::from_micros(2000)),
            period: Some(Duration::from_micros(1000)),
            budget: Some(Duration::from_micros(500)),
            deadline_policy: Some("skip".to_string()),
            spin_period: Some(Duration::from_micros(250)),
            above: Some(ros_launch_manifest_sched::ReservedBand::Transport),
            posix: Some(TaskPlatformSpec {
                priority: crate::Priority::Level(80),
                cpus: None,
                nice: None,
                uclamp: None,
                stack_bytes: Some(65536),
                core: Some(2),
                sched_class: Some("SCHED_FIFO".to_string()),
                preempt_threshold: None,
                deadline: Some(Duration::from_micros(1500)), // per-platform tighten
                budget: Some(Duration::from_micros(400)),    // per-platform sporadic override
                period: Some(Duration::from_micros(900)),
                time_slice: None,
            }),
            freertos: Some(TaskPlatformSpec {
                priority: crate::Priority::Level(5),
                cpus: None,
                nice: None,
                uclamp: None,
                stack_bytes: Some(32768),
                core: None,
                sched_class: None,
                preempt_threshold: None,
                deadline: None,
                budget: None,
                period: None,
                time_slice: None,
            }),
            zephyr: None,
            threadx: Some(TaskPlatformSpec {
                priority: crate::Priority::Level(4),
                cpus: None,
                nice: None,
                uclamp: None,
                stack_bytes: None,
                core: Some(1),
                sched_class: None,
                preempt_threshold: Some(4),
                deadline: None,
                budget: None,
                period: None,
                time_slice: Some(Duration::from_micros(2000)),
            }),
            nuttx: None,
        };

        // Selected target = posix: head core + deadline hoist from posix.
        let ir = sched_task_from_model(&model_sched_task, "posix");
        assert_eq!(ir.spin_period_us, Some(250));
        assert_eq!(ir.class.as_deref(), Some("real_time"));
        assert_eq!(ir.period_us, Some(900), "per-platform sporadic period wins");
        assert_eq!(ir.budget_us, Some(400), "per-platform sporadic budget wins");
        assert_eq!(ir.deadline_us, Some(1500), "per-platform override wins");
        assert_eq!(ir.deadline_policy.as_deref(), Some("skip"));
        assert_eq!(ir.core, Some(2), "core hoisted from selected platform");
        assert_eq!(
            ir.above,
            Some(ros_launch_manifest_sched::ReservedBand::Transport)
        );

        // Non-selected sub-table values must NOT leak: freertos declares no
        // sporadic override, so its bake keeps the GENERIC head budget/period.
        let ir_f = sched_task_from_model(&model_sched_task, "freertos");
        assert_eq!(ir_f.period_us, Some(1000), "head period stands");
        assert_eq!(ir_f.budget_us, Some(500), "head budget stands");
        let posix = ir.posix.as_ref().unwrap();
        assert_eq!(posix.priority, 80);
        assert_eq!(posix.stack_bytes, Some(65536));
        assert_eq!(posix.sched_class.as_deref(), Some("SCHED_FIFO"));
        let tx = ir.threadx.as_ref().unwrap();
        assert_eq!(tx.priority, 4);
        assert_eq!(tx.preempt_threshold, Some(4));
        assert_eq!(tx.time_slice_us, Some(2000));
        assert_eq!(ir.freertos.as_ref().unwrap().stack_bytes, Some(32768));
        assert!(ir.zephyr.is_none() && ir.nuttx.is_none());

        // Selected target = threadx: its core hoists; head deadline stands.
        let ir_tx = sched_task_from_model(&model_sched_task, "threadx");
        assert_eq!(ir_tx.core, Some(1));
        assert_eq!(ir_tx.deadline_us, Some(2000));
    }

    fn names<'a>(items: &'a [&'a str]) -> BTreeSet<&'a str> {
        items.iter().copied().collect()
    }

    fn cbg(id: &str, sched_task: &str) -> CallbackGroupDecl {
        CallbackGroupDecl {
            id: id.to_string(),
            r#type: "MutuallyExclusive".to_string(),
            sched_task: sched_task.to_string(),
        }
    }

    fn posix_sched_task(priority: i64, spin: Option<u64>, stack: Option<u32>) -> SchedTaskDef {
        SchedTaskDef {
            spin_period_us: spin,
            posix: Some(SchedTaskRtosSpec {
                priority: Priority::Level(priority),
                cpus: None,
                nice: None,
                uclamp: None,
                stack_bytes: stack,
                preempt_threshold: None,
                time_slice_us: None,
                sched_class: None,
                core: None,
                deadline_us: None,
                budget_us: None,
                period_us: None,
            }),
            ..Default::default()
        }
    }

    /// issue 0636 — the sort direction is LOAD-BEARING for two boards, and
    /// nothing pinned it.
    ///
    /// `resolve_sched_tasks` returns highest RAW priority FIRST, and the system owner
    /// authors numbers correct for the target RTOS's direction (v1 does not
    /// invert). Three boards no longer care: NuttX, Linux and FreeRTOS choose
    /// their boot sched task with `nros_platform::boot_sched_task_index`, which computes
    /// the least urgent sched task from the priorities and the kernel's direction.
    ///
    /// ThreadX and Zephyr still take `sched_tasks[0]`, and that is correct ONLY
    /// because both are smaller-number-wins kernels and this sort is
    /// DESCENDING — so `sched_tasks[0]` is the numerically-largest, i.e. the least
    /// urgent. Their chain-spawn walks `&sched_tasks[1..]`, so making the index
    /// computed there is a restructure rather than a one-line change; pinning
    /// the property they depend on is the cheaper half and it is the half that
    /// was missing.
    ///
    /// If this sort ever became ascending, those three boards would follow it
    /// correctly and these two would silently boot the MOST urgent sched task —
    /// reintroducing 0636's starvation on exactly the two kernels that have no
    /// `SchedTaskPriority` cell. That is a coincidence holding up a fix, so it is
    /// stated here as an assertion.
    #[test]
    fn resolve_sched_tasks_returns_highest_priority_first() {
        let mut sched_tasks = BTreeMap::new();
        sched_tasks.insert("low".to_string(), posix_sched_task(70, None, None));
        sched_tasks.insert("high".to_string(), posix_sched_task(80, None, None));
        sched_tasks.insert("mid".to_string(), posix_sched_task(75, None, None));
        let mut cbgs = BTreeMap::new();
        cbgs.insert(
            "n".to_string(),
            vec![cbg("a", "high"), cbg("b", "mid"), cbg("c", "low")],
        );

        let table = resolve_sched_tasks(&sched_tasks, &[], &names(&["n"]), &cbgs, "posix").unwrap();
        let order: Vec<i64> = table.sched_tasks.iter().map(|t| t.priority).collect();
        assert_eq!(
            order,
            vec![80, 75, 70],
            "resolve_sched_tasks must return highest RAW priority first — ThreadX and \
             Zephyr take sched_tasks[0] as the boot sched task and depend on it being the \
             LEAST urgent, which on those smaller-number-wins kernels is only \
             true while this order is descending (issue 0636)"
        );
    }

    /// rlm v0.3.66: `priority: default` is the scheduler's default policy.
    /// The host runs it as the Linux board runs any sched task with no
    /// real-time level (0, below every `SCHED_FIFO` level); an RTOS has no
    /// such policy, so the same table is refused there rather than run at a
    /// level nobody wrote.
    #[test]
    fn a_default_priority_runs_on_the_host_and_is_refused_on_an_rtos() {
        let mut bg = posix_sched_task(0, None, None);
        bg.posix.as_mut().unwrap().priority = Priority::Default;
        bg.freertos = bg.posix.clone();
        let mut sched_tasks = BTreeMap::new();
        sched_tasks.insert("bg".to_string(), bg);
        sched_tasks.insert("rt".to_string(), {
            let mut t = posix_sched_task(10, None, None);
            t.freertos = t.posix.clone();
            t
        });
        let mut cbgs = BTreeMap::new();
        cbgs.insert("n".to_string(), vec![cbg("a", "bg"), cbg("b", "rt")]);

        let host = resolve_sched_tasks(&sched_tasks, &[], &names(&["n"]), &cbgs, "posix").unwrap();
        let order: Vec<(&str, i64)> = host
            .sched_tasks
            .iter()
            .map(|t| (t.name.as_str(), t.priority))
            .collect();
        assert_eq!(order, [("rt", 10), ("bg", 0)]);

        let err =
            resolve_sched_tasks(&sched_tasks, &[], &names(&["n"]), &cbgs, "freertos").unwrap_err();
        assert_eq!(
            err,
            SchedTaskResolveError::DefaultPriorityOnRtos {
                sched_task: "bg".into(),
                rtos: "freertos".into(),
            }
        );
    }

    /// rlm v0.3.66's `cpus`, `nice` and `uclamp` parse (the mirror is as wide
    /// as the resolver's), and a sched task that states one is refused, since
    /// no board applies them yet.
    #[test]
    fn a_placement_key_no_board_applies_is_refused() {
        for key in ["cpus", "nice", "uclamp"] {
            let mut t = posix_sched_task(10, None, None);
            let spec = t.posix.as_mut().unwrap();
            match key {
                "cpus" => spec.cpus = Some(vec![0, 1]),
                "nice" => spec.nice = Some(5),
                _ => spec.uclamp = Some(Uclamp::default()),
            }
            let mut sched_tasks = BTreeMap::new();
            sched_tasks.insert("rt".to_string(), t);
            let mut cbgs = BTreeMap::new();
            cbgs.insert("n".to_string(), vec![cbg("a", "rt")]);
            let err =
                resolve_sched_tasks(&sched_tasks, &[], &names(&["n"]), &cbgs, "posix").unwrap_err();
            assert_eq!(
                err,
                SchedTaskResolveError::UnappliedPlacementKey {
                    sched_task: "rt".into(),
                    rtos: "posix".into(),
                    key,
                }
            );
        }
        let parsed: SchedTaskRtosSpec =
            toml::from_str("priority = \"default\"\nnice = 5\ncpus = [0, 1]\n").unwrap();
        assert_eq!(parsed.priority, Priority::Default);
        assert_eq!(parsed.nice, Some(5));
        assert_eq!(parsed.cpus, Some(vec![0, 1]));
    }

    /// Phase 256 W4 (decision A) — a `[tasks.<name>]` carrying the RTOS-agnostic
    /// real-time policy parses, and `resolve_sched_tasks` carries those fields onto the
    /// `ResolvedSchedTask` (the data the planner lowers to a `PlanSchedContext`).
    #[test]
    fn sched_task_carries_rt_policy_fields() {
        let def = SchedTaskDef {
            spin_period_us: Some(1000),
            class: Some("time_triggered".to_string()),
            period_us: Some(20000),
            budget_us: Some(5000),
            deadline_us: Some(18000),
            deadline_policy: Some("fault".to_string()),
            core: Some(1),
            posix: Some(SchedTaskRtosSpec {
                priority: crate::Priority::Level(80),
                cpus: None,
                nice: None,
                uclamp: None,
                stack_bytes: Some(8192),
                preempt_threshold: None,
                time_slice_us: None,
                sched_class: None,
                core: None,
                deadline_us: None,
                budget_us: None,
                period_us: None,
            }),
            ..Default::default()
        };

        let mut sched_tasks = BTreeMap::new();
        sched_tasks.insert("control".to_string(), def);
        let mut cbgs = BTreeMap::new();
        cbgs.insert("control_node".to_string(), vec![cbg("loop", "control")]);
        let table =
            resolve_sched_tasks(&sched_tasks, &[], &names(&["control_node"]), &cbgs, "posix")
                .unwrap();

        let t = &table.sched_tasks[0];
        assert_eq!(t.name, "control");
        assert_eq!(t.priority, 80); // per-RTOS placement
        assert_eq!(t.class.as_deref(), Some("time_triggered")); // agnostic policy
        assert_eq!(t.period_us, Some(20000));
        assert_eq!(t.budget_us, Some(5000));
        assert_eq!(t.deadline_us, Some(18000));
        assert_eq!(t.deadline_policy.as_deref(), Some("fault"));
        assert_eq!(t.core, Some(1));
    }

    /// A duration this IR cannot represent must be REFUSED, not floored.
    ///
    /// `Duration` is nanoseconds and every field here is µs, so `as_micros()`
    /// floors. v0.1.11 is what made that gap reachable: before it, the field
    /// NAME carried the unit, so sub-µs could not be written at all. Now
    /// `deadline = "500ns"` is expressible and would floor to `Some(0)` — a
    /// deadline of ZERO, which is a different statement from no deadline, and
    /// arrived at silently. That is the same "a written value becomes a
    /// different value" class the unit-in-the-value change exists to remove.
    ///
    /// Both spellings of a representable value must still be accepted, or this
    /// guard would be a migration blocker rather than a truncation guard.
    #[test]
    fn durations_finer_than_a_microsecond_are_refused_not_floored() {
        let parse = |src: &str| toml::from_str::<SchedTaskDef>(src);

        for src in [
            r#"deadline = "500ns""#,  // would floor to 0
            r#"deadline = "1500ns""#, // would floor to 1, off by a third
            r#"spin_period = "1ns""#,
        ] {
            let err = parse(src).expect_err(&format!("{src} must be refused"));
            let msg = err.to_string();
            assert!(
                msg.contains("not a whole number of microseconds"),
                "the error must name the reason, got: {msg}"
            );
        }

        // Negative is the other unrepresentable case: `as_micros()` clamps at 0,
        // so it would land on the same silently-wrong zero.
        let err = parse(r#"deadline = "-5us""#).expect_err("negative must be refused");
        assert!(err.to_string().contains("negative"), "got: {err}");

        // Representable values keep working, in every spelling.
        assert_eq!(parse(r#"deadline = "1us""#).unwrap().deadline_us, Some(1));
        assert_eq!(
            parse(r#"deadline = "2ms""#).unwrap().deadline_us,
            Some(2000)
        );
        assert_eq!(parse(r#"deadline = "0us""#).unwrap().deadline_us, Some(0));
    }

    /// Only the canonical spelling of a `[tasks.*]` duration key parses, and
    /// only with a unit: rlm v0.3.0 (play_launch phase 96 W2.2) removed the
    /// deprecated `_us` keys and the leniency that read a bare number as µs.
    ///
    /// This is the drift guard for the OTHER mirror. `system.toml` `[tasks.*]`
    /// is parsed twice — here, and by the resolver's
    /// `ros_launch_manifest_sched::TaskPlatformSpec`. When rlm renamed these
    /// keys, only the resolver learned the new spelling, so a user writing the
    /// documented form hit `unknown field` from THIS parser while the resolver
    /// accepted it. Now that rlm refuses the old forms, this mirror must refuse
    /// them as well, or it would define a wider language than the resolver.
    #[test]
    fn sched_task_duration_keys_refuse_legacy_spellings_and_bare_numbers() {
        let canonical: SchedTaskDef = toml::from_str(
            r#"
            spin_period = "250us"
            deadline = "2ms"
            period = "1000us"
            budget = "500us"
            [posix]
            priority = 80
            time_slice = "2000us"
            deadline = "1500us"
            budget = "400us"
            period = "900us"
            "#,
        )
        .expect("canonical spelling must parse");
        assert_eq!(canonical.spin_period_us, Some(250));
        assert_eq!(canonical.deadline_us, Some(2000));
        assert_eq!(canonical.period_us, Some(1000));
        assert_eq!(canonical.budget_us, Some(500));
        let posix = canonical.posix.as_ref().expect("posix sub-table");
        assert_eq!(posix.time_slice_us, Some(2000));
        assert_eq!(posix.deadline_us, Some(1500));
        assert_eq!(posix.budget_us, Some(400));
        assert_eq!(posix.period_us, Some(900));

        // Every legacy `_us` key is an unknown field, on the head and in a
        // per-RTOS sub-table, and the refusal names the canonical key.
        for (src, canonical_key) in [
            ("spin_period_us = 250", "spin_period"),
            ("deadline_us = 2000", "deadline"),
            ("period_us = 1000", "period"),
            ("budget_us = 500", "budget"),
            ("[posix]\npriority = 80\ntime_slice_us = 2000", "time_slice"),
            ("[posix]\npriority = 80\ndeadline_us = 1500", "deadline"),
            ("[posix]\npriority = 80\nbudget_us = 400", "budget"),
            ("[posix]\npriority = 80\nperiod_us = 900", "period"),
        ] {
            let err = toml::from_str::<SchedTaskDef>(src)
                .expect_err(&format!("legacy `{src}` must be refused"))
                .to_string();
            assert!(err.contains("unknown field"), "{src}: {err}");
            assert!(
                err.contains(&format!("`{canonical_key}`")),
                "{src}: the refusal must list the canonical key, got: {err}"
            );
        }

        // A bare number under a canonical key is refused with a message asking
        // for a unit: reading it as µs (or ms) is the silent 1000x this guards.
        for src in [
            "spin_period = 250",
            "deadline = 2000",
            "period = 1000.0",
            "budget = 500",
            "[posix]\npriority = 80\ntime_slice = 2000",
            "[posix]\npriority = 80\nperiod = 900",
        ] {
            let err = toml::from_str::<SchedTaskDef>(src)
                .expect_err(&format!("bare `{src}` must be refused"))
                .to_string();
            assert!(err.contains("unit"), "{src}: {err}");
        }
    }

    /// A parsed sched task serializes back to the form the strict reader accepts.
    #[test]
    fn sched_task_durations_round_trip_with_units() {
        let src = r#"
            spin_period = "250us"
            deadline = "2ms"
            [posix]
            priority = 80
            time_slice = "2000us"
        "#;
        let sched_task: SchedTaskDef = toml::from_str(src).unwrap();
        let text = toml::to_string(&sched_task).unwrap();
        assert!(text.contains(r#"spin_period = "250us""#), "{text}");
        assert!(!text.contains("_us"), "{text}");
        assert_eq!(toml::from_str::<SchedTaskDef>(&text).unwrap(), sched_task);
    }

    #[test]
    fn no_groups_degenerates_to_single_default_sched_task() {
        let table = resolve_sched_tasks(
            &BTreeMap::new(),
            &[],
            &names(&["control_node", "telem_node"]),
            &BTreeMap::new(),
            "posix",
        )
        .unwrap();
        assert!(table.is_single_sched_task());
        assert_eq!(table.sched_tasks[0].name, DEFAULT_SCHED_TASK);
    }

    #[test]
    fn groups_with_no_sched_task_table_use_default() {
        let mut cbgs = BTreeMap::new();
        cbgs.insert("control_node".to_string(), vec![cbg("loop", "default")]);
        let table = resolve_sched_tasks(
            &BTreeMap::new(),
            &[],
            &names(&["control_node"]),
            &cbgs,
            "posix",
        )
        .unwrap();
        assert!(table.is_single_sched_task());
        assert_eq!(
            table.sched_tasks[0].members,
            vec![("control_node".to_string(), "loop".to_string())]
        );
    }

    #[test]
    fn resolves_two_sched_tasks_ordered_by_priority() {
        let mut sched_tasks = BTreeMap::new();
        sched_tasks.insert(
            "high".to_string(),
            posix_sched_task(80, Some(1000), Some(8192)),
        );
        sched_tasks.insert("low".to_string(), posix_sched_task(10, None, None));
        let mut cbgs = BTreeMap::new();
        cbgs.insert("control_node".to_string(), vec![cbg("ctrl", "high")]);
        cbgs.insert("telem_node".to_string(), vec![cbg("telem", "low")]);
        let table = resolve_sched_tasks(
            &sched_tasks,
            &[],
            &names(&["control_node", "telem_node"]),
            &cbgs,
            "posix",
        )
        .unwrap();
        assert_eq!(table.sched_tasks.len(), 2);
        assert_eq!(table.sched_tasks[0].name, "high"); // highest priority first
        assert_eq!(table.sched_tasks[0].priority, 80);
        assert_eq!(table.sched_tasks[0].spin_period_us, Some(1000));
        assert_eq!(table.sched_tasks[1].name, "low");
    }

    // GitHub #7058.
    /// Six partitions with a priority each do not fit a kernel of 8: the first
    /// one past its top is refused, naming the count. The same priorities on a
    /// vendor kernel of 32 build, and on a board that states no count they
    /// build with a warning naming the assumption.
    #[test]
    fn a_priority_is_judged_by_the_count_the_board_states() {
        let table = |priorities: &[i64]| ResolvedSchedTaskTable {
            sched_tasks: priorities
                .iter()
                .map(|&p| ResolvedSchedTask {
                    name: format!("t{p}"),
                    priority: p,
                    ..default_sched_task(Vec::new())
                })
                .collect(),
        };
        let judge = |rtos, priorities: &[i64], board| {
            check_sched_task_priorities(&table(priorities), rtos, board)
        };
        let six = [10, 8, 6, 5, 4, 3];
        let said = judge("freertos", &six, Some(8)).unwrap_err();
        for part in [
            "`t10`",
            "priority 10",
            "8 priorities",
            "0 to 7",
            "[board.sched]",
            "6 sched",
        ] {
            assert!(said.contains(part), "no {part:?} in: {said}");
        }
        assert_eq!(
            judge("freertos", &six, Some(32)),
            Ok(vec![]),
            "a vendor kernel of 32"
        );
        let warned = judge("freertos", &six, None).unwrap();
        assert_eq!(warned.len(), 2, "{warned:?}");
        for part in ["`t10`", "priority 10", "assume", "[board.sched] priorities"] {
            assert!(warned[0].contains(part), "no {part:?} in: {warned:?}");
        }
        // A board with fewer is held to its own count too.
        assert!(judge("freertos", &[5], Some(5)).is_err());
        // Both ends of each default range fit, and a negative one never does.
        for (rtos, top) in [
            ("freertos", 7),
            ("threadx", 31),
            ("nuttx", 255),
            ("posix", 99),
        ] {
            assert_eq!(judge(rtos, &[top, 1, 0], None), Ok(vec![]), "{rtos}");
            assert!(
                judge(rtos, &[-1], None).is_err(),
                "{rtos} has no priority -1"
            );
        }
        // NuttX's and Linux's counts are the kernel's own, whatever a board says.
        assert!(judge("nuttx", &[256], Some(300)).is_err());
        assert!(judge("posix", &[100], None).is_err());
        // Zephyr's range is the image's own, and negative ones are cooperative.
        assert_eq!(judge("zephyr", &[40, -1], None), Ok(vec![]));
    }

    /// Phase 273 W4 (RFC-0047): a single node is now ALLOWED to have callback
    /// groups in different sched tasks (sub-node sched-task binding). The old v1 NodeSpansSchedTasks
    /// error is lifted. Both groups must appear in the resolved sched task table.
    #[test]
    fn node_spanning_sched_tasks_is_allowed() {
        let mut sched_tasks = BTreeMap::new();
        sched_tasks.insert("high".to_string(), posix_sched_task(80, None, None));
        sched_tasks.insert("low".to_string(), posix_sched_task(10, None, None));
        let mut cbgs = BTreeMap::new();
        cbgs.insert(
            "sub_node".to_string(),
            vec![cbg("ctrl", "high"), cbg("telem", "low")],
        );
        let table =
            resolve_sched_tasks(&sched_tasks, &[], &names(&["sub_node"]), &cbgs, "posix").unwrap();
        // Both groups resolved: high sched task contains (sub_node, ctrl), low sched task contains (sub_node, telem).
        let high = table.sched_tasks.iter().find(|t| t.name == "high").unwrap();
        let low = table.sched_tasks.iter().find(|t| t.name == "low").unwrap();
        assert!(
            high.members
                .contains(&("sub_node".to_string(), "ctrl".to_string())),
            "ctrl group must be in high sched task"
        );
        assert!(
            low.members
                .contains(&("sub_node".to_string(), "telem".to_string())),
            "telem group must be in low sched task"
        );
    }

    #[test]
    fn node_override_moves_a_group_to_another_sched_task() {
        let mut sched_tasks = BTreeMap::new();
        sched_tasks.insert("high".to_string(), posix_sched_task(80, None, None));
        sched_tasks.insert("low".to_string(), posix_sched_task(10, None, None));
        let overrides = vec![NodeOverride {
            name: "telem_node".to_string(),
            callback_groups: vec![CallbackGroupOverride {
                id: "telem".to_string(),
                sched_task: "low".to_string(),
            }],
        }];
        let mut cbgs = BTreeMap::new();
        cbgs.insert("control_node".to_string(), vec![cbg("ctrl", "high")]);
        cbgs.insert("telem_node".to_string(), vec![cbg("telem", "high")]);
        let table = resolve_sched_tasks(
            &sched_tasks,
            &overrides,
            &names(&["control_node", "telem_node"]),
            &cbgs,
            "posix",
        )
        .unwrap();
        let low = table.sched_tasks.iter().find(|t| t.name == "low").unwrap();
        assert_eq!(
            low.members,
            vec![("telem_node".to_string(), "telem".to_string())]
        );
    }

    #[test]
    fn unknown_sched_task_errors() {
        let mut cbgs = BTreeMap::new();
        cbgs.insert("control_node".to_string(), vec![cbg("ctrl", "ludicrous")]);
        let err = resolve_sched_tasks(
            &BTreeMap::new(),
            &[],
            &names(&["control_node"]),
            &cbgs,
            "posix",
        )
        .unwrap_err();
        assert!(matches!(
            err,
            SchedTaskResolveError::UnknownSchedTask { .. }
        ));
    }

    #[test]
    fn missing_rtos_spec_errors() {
        let mut sched_tasks = BTreeMap::new();
        sched_tasks.insert(
            "high".to_string(),
            SchedTaskDef {
                // only freertos declared; resolving for posix must fail.
                freertos: Some(SchedTaskRtosSpec {
                    priority: crate::Priority::Level(5),
                    cpus: None,
                    nice: None,
                    uclamp: None,
                    stack_bytes: None,
                    preempt_threshold: None,
                    time_slice_us: None,
                    sched_class: None,
                    core: None,
                    deadline_us: None,
                    budget_us: None,
                    period_us: None,
                }),
                ..Default::default()
            },
        );
        let mut cbgs = BTreeMap::new();
        cbgs.insert("control_node".to_string(), vec![cbg("ctrl", "high")]);
        let err = resolve_sched_tasks(&sched_tasks, &[], &names(&["control_node"]), &cbgs, "posix")
            .unwrap_err();
        assert!(matches!(err, SchedTaskResolveError::MissingRtosSpec { .. }));
    }

    #[test]
    fn override_on_unknown_node_errors() {
        let overrides = vec![NodeOverride {
            name: "ghost".to_string(),
            callback_groups: vec![],
        }];
        let err = resolve_sched_tasks(
            &BTreeMap::new(),
            &overrides,
            &names(&["control_node"]),
            &BTreeMap::new(),
            "posix",
        )
        .unwrap_err();
        assert!(matches!(
            err,
            SchedTaskResolveError::UnknownOverrideNode { .. }
        ));
    }

    // -------------------------------------------------------------------------
    // board_path_for tests
    // -------------------------------------------------------------------------

    /// All primary (canonical) board keys must resolve to a non-None path.
    #[test]
    fn known_boards_resolve() {
        let known = [
            "linux",
            "freertos",
            "mps2-an385-freertos",
            "threadx-linux",
            "threadx-riscv64",
            "rv-virt-threadx",
            "nuttx",
            "qemu-armv7a-nuttx",
            "nuttx-riscv",
            "rv-virt-nuttx",
            "zephyr",
            "rtic-mps2-an385",
            "mps2-an385-baremetal",
            "mps2-an385",
        ];
        for key in known {
            assert!(
                board_path_for(key).is_some(),
                "board_path_for({key:?}) returned None — missing from the table"
            );
        }
    }

    /// Unknown keys must return None (not silently fall back).
    #[test]
    fn unknown_board_returns_none() {
        assert!(board_path_for("totally-unknown-rtos").is_none());
        // `posix` is a platform, and no board's name; `native` was dropped
        // (phase-500 W1).
        assert!(board_path_for("posix").is_none());
        assert!(board_path_for("native").is_none());
    }

    /// `freertos` must map to the FreeRTOS board, not LinuxBoard.
    #[test]
    fn freertos_key_maps_to_freertos_board() {
        for key in ["freertos", "mps2-an385-freertos"] {
            let path = board_path_for(key).expect("freertos keys must resolve");
            assert!(
                path.contains("nros_board_mps2_an385_freertos"),
                "key {key:?} resolved to {path:?} — expected mps2_an385_freertos"
            );
            assert!(
                !path.contains("LinuxBoard"),
                "key {key:?} fell back to LinuxBoard — bug in table"
            );
        }
    }

    /// `zephyr` must map to `ZephyrBoard` (not the old incorrect `Zephyr` name).
    #[test]
    fn zephyr_key_maps_to_zephyr_board() {
        let path = board_path_for("zephyr").expect("zephyr must resolve");
        assert!(
            path.contains("ZephyrBoard"),
            "zephyr resolved to {path:?} — expected ZephyrBoard"
        );
    }
}

#[cfg(test)]
mod applicability_tests {
    use super::*;

    fn table(t: ResolvedSchedTask) -> ResolvedSchedTaskTable {
        ResolvedSchedTaskTable {
            sched_tasks: vec![t],
        }
    }

    fn base() -> ResolvedSchedTask {
        ResolvedSchedTask {
            name: "rt".into(),
            priority: 5,
            stack_bytes: None,
            spin_period_us: None,
            preempt_threshold: None,
            time_slice_us: None,
            sched_class: None,
            class: None,
            period_us: None,
            budget_us: None,
            deadline_us: None,
            deadline_policy: None,
            core: None,
            members: vec![],
        }
    }

    #[test]
    fn preempt_threshold_rejected_off_threadx() {
        let mut t = base();
        t.preempt_threshold = Some(4);
        assert!(validate_sched_task_platform_applicability(&table(t.clone()), "threadx").is_ok());
        let err = validate_sched_task_platform_applicability(&table(t), "zephyr").unwrap_err();
        assert!(err.contains("ThreadX-only"), "{err}");
    }

    #[test]
    fn sched_class_posix_family_only() {
        let mut t = base();
        t.sched_class = Some("SCHED_FIFO".into());
        // phase-302 W4 (issue 0264): sched_class has no runtime consumer, so
        // it now rejects EVERYWHERE — posix-family included — until one
        // lands. The off-family arm keeps its distinct family message.
        for family in ["posix", "native", "nuttx", "freertos"] {
            assert!(validate_sched_task_platform_applicability(&table(t.clone()), family).is_err());
        }
    }

    #[test]
    fn core_accepted_everywhere_consumers_exist() {
        // phase-302 W2 originally rejected `core` on threadx/posix — then
        // 296-W5.13 landed BOTH consumers (sched_setaffinity on posix,
        // tx_thread_smp_core_exclude on threadx) while the wave was in
        // flight, so every sched-task platform now has a kernel-applied or
        // loud-fallback consumer and the pin is accepted everywhere.
        let mut t = base();
        t.core = Some(1);
        for ok in ["zephyr", "nuttx", "freertos", "threadx", "posix", "native"] {
            assert!(validate_sched_task_platform_applicability(&table(t.clone()), ok).is_ok());
        }
    }

    #[test]
    fn interrupt_class_and_periodless_tt_rejected() {
        let mut t = base();
        t.class = Some("interrupt".into());
        assert!(validate_sched_task_platform_applicability(&table(t), "posix").is_err());
        let mut t2 = base();
        t2.class = Some("time_triggered".into());
        assert!(validate_sched_task_platform_applicability(&table(t2.clone()), "posix").is_err());
        t2.period_us = Some(1000);
        assert!(validate_sched_task_platform_applicability(&table(t2), "posix").is_ok());
    }

    /// Issue 2019 -- a sched task that authors no stack takes its largest stated
    /// member's plus the worker frame; an authored one and a host keep theirs.
    #[test]
    fn a_level_derives_its_stack_from_its_largest_member() {
        let mut urgent = base();
        urgent.name = "urgent".into();
        urgent.members = vec![("a".into(), "g".into()), ("b".into(), "g".into())];
        let mut lazy = base();
        lazy.name = "lazy".into();
        lazy.members = vec![("c".into(), "g".into())];
        let mut authored = base();
        authored.name = "authored".into();
        authored.stack_bytes = Some(9000);
        authored.members = vec![("a".into(), "g".into())];
        let stacks: BTreeMap<String, u32> =
            [("a".to_string(), 2048), ("b".to_string(), 6144)].into();
        let mut t = ResolvedSchedTaskTable {
            sched_tasks: vec![urgent.clone(), lazy.clone(), authored.clone()],
        };
        assert_eq!(
            derive_level_stacks(&mut t, &stacks, "zephyr", Some(4)),
            Ok(1)
        );
        assert_eq!(t.sched_tasks[0].stack_bytes, Some(6144 + 56_072));
        assert_eq!(
            t.sched_tasks[1].stack_bytes, None,
            "no member states one: the port's default, which holds the Rust frame"
        );
        assert_eq!(
            t.sched_tasks[2].stack_bytes,
            Some(9000),
            "the authored override wins"
        );
        let mut host = ResolvedSchedTaskTable {
            sched_tasks: vec![urgent, lazy],
        };
        assert_eq!(
            derive_level_stacks(&mut host, &stacks, "posix", Some(8)),
            Ok(0)
        );
        assert_eq!(host.sched_tasks[0].stack_bytes, None);
        assert_eq!(host.sched_tasks[1].stack_bytes, None);
    }

    /// GitHub #6753 -- the Rust runner's frame is per pointer width, from
    /// measured debug peaks; an unknown width takes the widest; a port with no
    /// measurement refuses a member-stated level instead of guessing.
    #[test]
    fn the_rust_pack_derives_over_the_measured_rust_frame_per_width() {
        let mut urgent = base();
        urgent.name = "urgent".into();
        urgent.members = vec![("a".into(), "g".into())];
        let stacks: BTreeMap<String, u32> = [("a".to_string(), 2048)].into();
        for (rtos, width, frame) in [
            ("freertos", Some(4), 48_128),
            ("nuttx", Some(4), 32_768),
            ("zephyr", Some(4), 56_072),
            ("zephyr", Some(8), 78_840),
            ("zephyr", None, 78_840),
        ] {
            let mut t = table(urgent.clone());
            assert_eq!(derive_level_stacks(&mut t, &stacks, rtos, width), Ok(1));
            assert_eq!(
                t.sched_tasks[0].stack_bytes,
                Some(2048 + frame),
                "{rtos} {width:?}"
            );
        }
        for (rtos, width) in [
            ("threadx", Some(8)),
            ("nuttx", Some(8)),
            ("freertos", Some(8)),
        ] {
            let mut t = table(urgent.clone());
            let err = derive_level_stacks(&mut t, &stacks, rtos, width).unwrap_err();
            assert!(
                err.contains("nothing measured") && err.contains("stack_bytes"),
                "{rtos}: {err}"
            );
        }
        assert_eq!(level_worker_frame_bytes("posix", LevelRunner::C), None);
    }

    /// GitHub #6753 -- the sweep: a Rust level whose members state no stack
    /// runs on its port's default, and every port's default holds the Rust
    /// frame plus the per-callback default. Zephyr's is the pool slot's
    /// Kconfig default, read here so the two cannot drift apart.
    #[test]
    fn every_ports_default_holds_a_rust_level_with_no_member_stacks() {
        let need = |rtos, w| rust_no_member_level_stack_bytes(rtos, w).unwrap();
        assert!(
            262_144 >= need("freertos", Some(4)),
            "sched_task_memory_freertos.h"
        );
        assert!(
            65_536 >= need("nuttx", Some(4)),
            "NUTTX_SCHED_TASK_STACK_DEFAULT_BYTES"
        );
        let kconfig =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../zephyr/Kconfig");
        let text = std::fs::read_to_string(&kconfig)
            .unwrap_or_else(|e| panic!("{}: {e}", kconfig.display()));
        let defaults: Vec<String> = text
            .lines()
            .skip_while(|l| l.trim() != "config NROS_ZEPHYR_RUST_LEVEL_STACK_BYTES")
            .skip(1)
            .take_while(|l| !l.trim().starts_with("config "))
            .filter_map(|l| l.trim().strip_prefix("default ").map(str::to_string))
            .collect();
        assert_eq!(
            defaults,
            [
                format!("{} if 64BIT", need("zephyr", Some(8))),
                need("zephyr", Some(4)).to_string(),
            ],
            "CONFIG_NROS_ZEPHYR_RUST_LEVEL_STACK_BYTES's defaults"
        );
        assert!(
            16_384 < rust_level_frame_bytes("zephyr", Some(4)).unwrap(),
            "the defect"
        );
    }

    /// Issue 2732 -- the runner-named derivation is the one rule: the macro's
    /// `derive_level_stacks` is its Rust case, and a C runner gets the C
    /// frame (and keeps the header's default for a level whose members
    /// state nothing).
    #[test]
    fn the_runner_named_derivation_is_the_macros_rule() {
        let mut urgent = base();
        urgent.name = "urgent".into();
        urgent.members = vec![("a".into(), "g".into())];
        let stacks: BTreeMap<String, u32> = [("a".to_string(), 2048)].into();
        for rtos in ["freertos", "nuttx", "zephyr"] {
            let mut by_macro = table(urgent.clone());
            let mut by_cli = table(urgent.clone());
            derive_level_stacks(&mut by_macro, &stacks, rtos, Some(4)).unwrap();
            derive_level_stacks_for(&mut by_cli, &stacks, rtos, LevelRunner::Rust, Some(4))
                .unwrap();
            assert_eq!(by_macro, by_cli, "{rtos}");
            let mut by_c = table(urgent.clone());
            derive_level_stacks_for(&mut by_c, &stacks, rtos, LevelRunner::C, Some(4)).unwrap();
            assert_eq!(
                by_c.sched_tasks[0].stack_bytes,
                level_worker_frame_bytes(rtos, LevelRunner::C).map(|f| 2048 + f),
                "{rtos}"
            );
            let mut none_c = table(base());
            derive_level_stacks_for(&mut none_c, &stacks, rtos, LevelRunner::C, Some(4)).unwrap();
            assert_eq!(none_c.sched_tasks[0].stack_bytes, None, "{rtos}");
        }
    }

    /// Issue 2019 -- the C runner's frames here are the C headers' defaults,
    /// which size every C and C++ entry's levels and which `mem-report
    /// --levels` checks against: the three must not drift apart.
    #[test]
    fn the_c_runner_frames_match_the_c_headers() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../api/nros-c/include/rclc/detail");
        for (rtos, macro_name) in [
            ("freertos", "NROS_FREERTOS_LEVEL_WORKER_FRAME"),
            ("nuttx", "NROS_NUTTX_LEVEL_WORKER_FRAME"),
            ("zephyr", "NROS_LEVEL_WORKER_FRAME_"),
        ] {
            let path = dir.join(format!("sched_task_memory_{rtos}.h"));
            let text = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let prefix = format!("#define {macro_name} ");
            let value: u32 = text
                .lines()
                .filter_map(|l| l.trim().strip_prefix(prefix.as_str()))
                .map(|v| v.trim().trim_end_matches('u').parse().expect("a number"))
                .next_back()
                .unwrap_or_else(|| panic!("{} defines no {macro_name}", path.display()));
            assert_eq!(
                level_worker_frame_bytes(rtos, LevelRunner::C),
                Some(value),
                "{rtos}: the header's {macro_name}"
            );
        }
        // Issue 2065 -- on Zephyr the header's fallback stands in for the
        // Kconfig default, which is what an image actually gets.
        let kconfig =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../zephyr/Kconfig");
        let text = std::fs::read_to_string(&kconfig)
            .unwrap_or_else(|e| panic!("{}: {e}", kconfig.display()));
        let default: u32 = text
            .lines()
            .skip_while(|l| l.trim() != "config NROS_ZEPHYR_LEVEL_WORKER_FRAME_BYTES")
            .find_map(|l| l.trim().strip_prefix("default "))
            .expect("NROS_ZEPHYR_LEVEL_WORKER_FRAME_BYTES states a default")
            .trim()
            .parse()
            .expect("a number");
        assert_eq!(
            level_worker_frame_bytes("zephyr", LevelRunner::C),
            Some(default),
            "zephyr: CONFIG_NROS_ZEPHYR_LEVEL_WORKER_FRAME_BYTES's default"
        );
    }
}
