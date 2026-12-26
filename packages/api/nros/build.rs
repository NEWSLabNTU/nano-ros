//! Build script for `nros` — phase-391 W5.
//!
//! Reads `NROS_RUNTIME_*` environment variables (or their `CONFIG_*` Kconfig
//! spellings) and generates `nros_runtime_config.rs`, included by
//! `src/config.rs`.
//!
//! # Why a knob and not a const generic
//!
//! `node_runtime` carries nine `extern "C"` sites and backs
//! `__nros_component_<pkg>_install`, the uniform cross-language
//! component-install seam. A const generic would put a type parameter on a type
//! that C and C++ consume; a baked `pub const` is invisible at the ABI. Its
//! twin `node_metadata` has ZERO `extern "C"` sites and uses const generics
//! freely — the tree already draws this line, W5 just states it.
//!
//! # Why `nros_zephyr_build::Knob` and not `env::var`
//!
//! Issue 0460: a Zephyr RUST image inherits none of the cmake `set(ENV{...})`
//! knob exports, so an `env::var` read compiles the crate default whatever
//! Kconfig said. `Knob` is the tree's one knob ladder (phase-468 W4) and its
//! second rung is `$DOTCONFIG`.
use std::{env, path::Path};

/// Issue 2051 -- write `<out_dir>/baked_session_properties.rs`: the
/// `SESSION_PROPERTIES` table `zephyr_component_main!` installs.
///
/// A Zephyr Rust west application's lane names the table `nros build` rendered
/// (`NROS_SESSION_PROPERTIES_RS`, a path --
/// `nros_orchestration_ir::session_properties::{WEST_FILE_ENV, rust_table}`,
/// spelled here because this crate's build takes no dependency for one copy);
/// every other build gets an empty table. `nros::main!` bakes its own.
fn bake_session_properties(out_dir: &str) {
    const WEST_FILE_ENV: &str = "NROS_SESSION_PROPERTIES_RS";
    // Issue 1623's rule: the VARIABLE is an input (a first run without it must
    // re-run when a later build sets it), and the FILE's content is the other.
    println!("cargo:rerun-if-env-changed={WEST_FILE_ENV}");
    let body = match env::var_os(WEST_FILE_ENV).filter(|v| !v.is_empty()) {
        Some(path) => {
            println!("cargo:rerun-if-changed={}", Path::new(&path).display());
            std::fs::read_to_string(&path).unwrap_or_else(|e| {
                panic!(
                    "{WEST_FILE_ENV} names `{}`, which cannot be read: {e}",
                    Path::new(&path).display()
                )
            })
        }
        None => {
            "pub static SESSION_PROPERTIES: [crate::__macro_support::SessionProperty; 0] = [];\n"
                .to_string()
        }
    };
    std::fs::write(Path::new(out_dir).join("baked_session_properties.rs"), body)
        .expect("write baked_session_properties.rs");
}

fn main() {
    let out_dir = env::var("OUT_DIR").unwrap();

    refuse_size_markers_outside_the_probe();

    publish_probe_features();

    // phase-427 W9 — `Context::baked()` (`src/init.rs`) reads
    // `option_env!("NROS_ENTRY_LOCATOR")` / `option_env!("NROS_ENTRY_DOMAIN_ID")` in THIS
    // crate, so this crate's build has to carry them. A leaf's `cargo:rustc-env`
    // never reaches a dependency's compilation (the reason the leaf bakes for
    // itself), and on Zephyr the values come from Kconfig, not the process
    // environment; the same helper the leaves call re-exports
    // `CONFIG_NROS_LOCATOR` / `CONFIG_NROS_DOMAIN_ID` from `$DOTCONFIG`
    // — the issue-0460 channel the knobs below already rely on. Off Zephyr it
    // is a no-op beyond the `rerun-if-env-changed` lines, which is what makes
    // a process-environment bake (the FreeRTOS / ThreadX fixture lanes export
    // `NROS_ENTRY_DOMAIN_ID`) re-compile this crate rather than reuse a stale object.
    nros_zephyr_build::bake_nros_config();

    // Issue 2051 -- the session properties a bringup's RMW file lowers to
    // (RFC-0109 D8), as the static table `zephyr_component_main!` installs.
    bake_session_properties(&out_dir);

    // GitHub #7708 -- the action runtime is linked only into an image that
    // can use it. Its two declaration arms in `ExecutorSink::create_entity`
    // are reached through a dyn vtable, so LTO keeps every action server and
    // client path (about 16 KiB of flash on thumbv7m) in an image that
    // declares none. Off only when the sizing descriptor STATES zero action
    // servers and zero action clients; no descriptor, or a refused count,
    // keeps actions, as the pools are sized.
    println!("cargo:rustc-check-cfg=cfg(nros_actions)");
    if actions_built() {
        println!("cargo:rustc-cfg=nros_actions");
    }

    // phase-400 W6 — the `[knobs.runtime]` platform/board rungs, resolved once.
    // `None` when no lane named a platform, and the builtins below then stand.
    //
    // phase-391 emits the consts from these numbers and sizes the arena from
    // them; it does not decide their VALUES. This is where a platform or board
    // gets to, without an env var on the shell that happened to run the build.
    let rungs = nros_platform_config::platform_config::BuildRungs::from_build_env()
        .map(|r| r.runtime_rungs())
        .unwrap_or_default();

    // Component pool slots. `register_node::<C>()` is a runtime call so the
    // COUNT is not known at compile time, but the BOUND is — which is all a
    // static pool needs. Mirrors `NROS_EXECUTOR_MAX_NODES` (default 4) one
    // layer down; 4 leaves room for the multi-component entries codegen emits
    // without charging a single-node image for slots it never fills.
    let max_components = env_usize("NROS_RUNTIME_MAX_COMPONENTS", rungs.max_components, 4);

    // Per-slot byte budget for the type-erased `TypedSlot<C>`. A BYTE budget
    // rather than a type, because the pool is heterogeneous (`TypedSlot<C>` is
    // generic over `C`) and the FFI seam cannot name a generic. A component
    // whose slot does not fit is a registration error, not a compile error.
    let component_slot_bytes = env_usize(
        "NROS_RUNTIME_COMPONENT_SLOT_BYTES",
        rungs.component_slot_bytes,
        512,
    );

    // phase-391 W5.3b — instances of ONE component class the macro-emitted
    // per-class store can hold. Multi-instance is real: the launch path bakes
    // one identity per plan node and can name the same class twice. 2 covers
    // the pair case without charging every class for more; install past the
    // cap is a Full-style registration error, not silent reuse.
    //
    // Issue 3025 -- and the DERIVED count is the descriptor's `[image]
    // class_instances`: how many nodes of one package the launch tree starts.
    // A stated value (env, Kconfig, the board rung) still wins, but one below
    // the count is refused here -- the instance past it could never register
    // -- by the same rule the C component table uses.
    let stated_class_instances = nros_zephyr_build::knob("NROS_RUNTIME_MAX_CLASS_INSTANCES")
        .rung(rungs.max_class_instances)
        .stated();
    let max_class_instances = nros_sizing_descriptor::class_instances::resolve(
        stated_class_instances,
        described_class_instances(),
        "NROS_RUNTIME_MAX_CLASS_INSTANCES",
    )
    .unwrap_or_else(|e| panic!("{e}"));

    // phase-391 W5 regression fix — entity-registry slots per COMPONENT CELL.
    // The first heapless conversion borrowed the metadata twin's 32, which is
    // per-PLAN-shaped: it made every cell ~20 KB up front (4 registries x 32 x
    // ~152 B) — 4 components ate ~80 KiB of the 128 KiB bare-metal arena.
    // 8 is per-component-shaped (a component declaring more than 8 entities of
    // ONE KIND is rare and gets a loud registration error + this knob).
    //
    // Issue 1130 -- the image's DECLARED answer is a rung of its own, BELOW
    // the platform/board one and above the builtin: a derived value is a
    // default, never an override, so env / Kconfig / a board that states the
    // knob all still win. It is the largest single kind in any one component
    // (`nros_cli_core::entity_inventory`), carried by `corrosion_set_env_vars`
    // from a CMake image; a cargo leaf's sidecar writes the knob itself.
    // The Zephyr RESOLVER road carries no such fact and wants no Kconfig
    // symbol: a Zephyr entry is a CMake image, so it already receives the
    // declared fact here, and a CONFIG_ spelling would be a second rung for
    // one number -- issue 0460's shape, with the halves free to disagree.
    // Zero is legal: an image whose components create none of the five cell
    // kinds carries empty registries.
    //
    // Issue 1655 -- that declared fact is the sizing descriptor's `[image]
    // cell_entities` now (composed where `derive` counts it, folded by D12 on a
    // multi-entry runtime). The ~~`NROS_DECLARED_RUNTIME_MAX_CELL_ENTITIES`~~
    // carrier that used to deliver it retired once the knob diff with it
    // dropped was zero on three images; the cargo-leaf road still writes the
    // knob itself, which is the env rung above.
    let max_cell_entities = env_usize(
        "NROS_RUNTIME_MAX_CELL_ENTITIES",
        rungs.max_cell_entities.or(described_cell_entities()),
        8,
    );

    // The emitted rustdoc carries no design ids (issue 2551); the component
    // pool is phase-391 W5's.
    let contents = format!(
        "/// Component pool slots (set via `NROS_RUNTIME_MAX_COMPONENTS`, default 4).\n\
         ///\n\
         /// The bound the static component pool is sized to; a\n\
         /// `register_node` past it fails rather than growing a `Vec`.\n\
         pub const MAX_COMPONENTS: usize = {max_components};\n\
         \n\
         /// Per-slot storage for a type-erased `TypedSlot<C>`, in bytes\n\
         /// (set via `NROS_RUNTIME_COMPONENT_SLOT_BYTES`, default 512).\n\
         pub const COMPONENT_SLOT_BYTES: usize = {component_slot_bytes};\n\
         \n\
         /// Instances of one component class the per-class store holds:\n\
         /// derived from how many nodes of one package the image's launch\n\
         /// tree starts, else 2. Stating `NROS_RUNTIME_MAX_CLASS_INSTANCES`\n\
         /// wins, but a value below the derived count is a build error.\n\
         pub const MAX_CLASS_INSTANCES: usize = {max_class_instances};\n\
         \n\
         /// Entity-registry slots per component cell, PER KIND\n\
         /// (set via `NROS_RUNTIME_MAX_CELL_ENTITIES`, default 8).\n\
         pub const MAX_CELL_ENTITIES: usize = {max_cell_entities};\n"
    );
    std::fs::write(Path::new(&out_dir).join("nros_runtime_config.rs"), contents).unwrap();
}

/// Whether this image links the action runtime: `false` only when the sizing
/// descriptor states both action counts, and both are 0.
fn actions_built() -> bool {
    let Some(desc) = nros_sizing_descriptor::from_build_env().unwrap_or_else(|e| panic!("{e}"))
    else {
        return true;
    };
    let servers = desc.image.action_server_entities().stated().copied();
    let clients = desc.image.action_client_entities().stated().copied();
    !matches!((servers, clients), (Some(0), Some(0)))
}

// Issue 3025.
/// `[image] class_instances` from the descriptor this build was
/// named, or `None` (no descriptor, or the field refused/absent).
///
/// A descriptor that is named and cannot be read PANICS, as in every other
/// consumer: sizing from a literal while a user believes they supplied numbers
/// is the silent default RFC-0100 D6 forbids. The rebuild edge is on the
/// file's CONTENT, placed by `load_for_build_script` (issue 0491: never on the
/// path variable's text).
fn described_class_instances() -> Option<usize> {
    let desc = nros_sizing_descriptor::from_build_env().unwrap_or_else(|e| panic!("{e}"))?;
    desc.image.class_instances().stated().copied()
}

// Issue 1655.
/// `[image] cell_entities`, the same way.
fn described_cell_entities() -> Option<usize> {
    let desc = nros_sizing_descriptor::from_build_env().unwrap_or_else(|e| panic!("{e}"))?;
    desc.image.cell_entities().stated().copied()
}

/// phase-400 W6 — `rung` is the platform/board answer from `[knobs.runtime]`,
/// and it sits between the Kconfig rung and the crate builtin. `Knob::rung`
/// is what places it there: env and `$DOTCONFIG` still win above it, and the
/// builtin applies only where no descriptor spoke. (phase-468 W4 — it used to
/// be passed as the ladder's DEFAULT, which put it in the same place and said
/// so nowhere.)
fn env_usize(name: &str, rung: Option<usize>, default: usize) -> usize {
    nros_zephyr_build::knob(name).rung(rung).resolve(default)
}

/// Hand the size probe the features this build resolved, for this crate and
/// for each direct dependency that publishes its own (`DEP_<LINKS>_FEATURES`).
///
/// `nros-c` and `nros-cpp` size their opaque buffers with a probe that builds
/// this crate again in a nested cargo (`nros-sizes-build`). The features their
/// own manifests name miss what feature unification adds: another crate in the
/// same graph, a dev-dependency included, can turn on `rosout` here or
/// `safety-e2e` in `nros-rmw-cffi`, and the linked types then outgrow the
/// probed ones. Only a crate's own build script sees its unified features, so
/// each dependency publishes them as `links` metadata and this script joins
/// them, as `feat` for this crate and `<dependency>/feat` for a dependency,
/// into `DEP_NROS_PROBE_FEATURES` for the probe to read. A dependency's links
/// key is its crate name with `-` spelled `_`.
fn publish_probe_features() {
    let mut out: Vec<String> = Vec::new();
    for (key, value) in env::vars() {
        if let Some(feature) = key.strip_prefix("CARGO_FEATURE_") {
            if value == "1" {
                out.push(feature.to_ascii_lowercase());
            }
        } else if let Some(dep) = key
            .strip_prefix("DEP_")
            .and_then(|rest| rest.strip_suffix("_FEATURES"))
        {
            let krate = dep.to_ascii_lowercase().replace('_', "-");
            out.extend(
                value
                    .split(',')
                    .filter(|f| !f.is_empty())
                    .map(|f| format!("{krate}/{f}")),
            );
        }
    }
    out.sort();
    println!("cargo:probe_features={}", out.join(","));
}

/// The variable the size probe's nested cargo sets, and nothing else does.
/// Its other spelling is `nros_sizes_build::PROBE_BUILD_ENV`;
/// `check-size-markers-unlinked` asserts the two agree.
const PROBE_BUILD_ENV: &str = "NROS_SIZES_PROBE_BUILD";

/// Issue 1765 — `ffi-size-markers` is for the size probe's OWN build of this
/// crate, never for one that is linked.
///
/// The markers are zero-filled statics whose byte size IS the measured number
/// (`src/sizes.rs`), so an image that links them carries the sum of every
/// probed size in flash: 111,252 B of a 587,256 B FreeRTOS C zenoh talker, and
/// 327,784 B of the AN536 Cyclone C++ entry once its parameter store is carved.
/// The probe builds `nros` in a separate target directory and marks that
/// build with `NROS_SIZES_PROBE_BUILD=1`; any other build that turns the
/// feature on (a dep-site, a `--features` flag, a cmake `FEATURES` list, a
/// whole-workspace unification) stops here instead of shipping the bytes.
fn refuse_size_markers_outside_the_probe() {
    println!("cargo:rerun-if-env-changed={PROBE_BUILD_ENV}");
    let markers = env::var_os("CARGO_FEATURE_FFI_SIZE_MARKERS").is_some();
    let probe = env::var(PROBE_BUILD_ENV).is_ok_and(|v| v == "1");
    if markers && !probe {
        panic!(
            // issue 1765.
            "nros: feature `ffi-size-markers` is enabled outside the size probe \
.\n\
             The markers exist to be MEASURED by the probe's own nested build \
             (`nros-sizes-build`, which sets {PROBE_BUILD_ENV}=1); in a linked \
             image they are zero-filled flash the size of every probed type. \
             Remove `ffi-size-markers` from the dep-site or `--features` that \
             enabled it."
        );
    }
}
